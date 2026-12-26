//! # WASM Jobs
//!
//! Runs a job of an extension. The guest gets a blocking thread, because it is synchronous
//! code that the host cannot suspend, and the async side supervises it: it passes a pause or
//! a cancel to the guest, forwards its progress and log, and stores its checkpoints.

use std::{sync::Arc, time::Duration};

use serde::{Deserialize, Serialize};
use tokio::{runtime::Handle, time::MissedTickBehavior};
use wing_task_system::InterruptionKind;

use super::{
	guest::{GuestError, EXIT_COMPLETED, EXIT_FAILED, EXIT_INTERRUPTED},
	job_control::{JobControl, JobReport, LogLevel},
};
use crate::infra::job::prelude::*;

/// How often the reports of the guest are collected. A crash loses at most the checkpoints
/// of this interval.
const REPORT_INTERVAL: Duration = Duration::from_millis(250);

/// Generic job for executing WASM extension jobs
#[derive(Debug, Serialize, Deserialize, Job)]
pub struct WasmJob {
	/// Extension ID
	pub extension_id: String,

	/// WASM export function name (e.g., "execute_test_counter")
	pub export_fn: String,

	/// The state the guest starts from, as JSON. Follows its checkpoints, so a paused
	/// job is stored with the state it continues from.
	pub state_json: String,

	/// Whether the job may continue after a restart.
	pub resumable: bool,
}

impl WasmJob {
	/// Reads a stored job. `None` when the name is not one of an extension job, which
	/// always has the form `<extension id>:<job name>`.
	pub(crate) fn from_row(job_name: &str, state: &[u8]) -> Option<Self> {
		Self::extension_of(job_name)?;
		rmp_serde::from_slice(state).ok()
	}

	/// The extension that a job name belongs to.
	pub(crate) fn extension_of(job_name: &str) -> Option<&str> {
		job_name.split_once(':').map(|(extension, _)| extension)
	}

	/// Passes on what the guest reported, and returns the reason it gave for a failure.
	async fn forward(
		&mut self,
		ctx: &JobContext<'_>,
		report: JobReport,
	) -> JobResult<Option<String>> {
		for (level, line) in report.lines {
			match level {
				LogLevel::Debug => ctx.log_debug(line),
				LogLevel::Info => ctx.log(line),
				LogLevel::Warning => ctx.log(format!("Warning: {line}")),
				LogLevel::Error => ctx.log(format!("Error: {line}")),
			}
		}
		if report.dropped_lines > 0 {
			ctx.log(format!("{} log lines dropped", report.dropped_lines));
		}
		if report.items > 0 {
			ctx.increment_items(report.items).await;
		}
		if report.bytes > 0 {
			ctx.increment_bytes(report.bytes).await;
		}
		if let Some((percentage, message)) = report.progress {
			ctx.progress(Progress::generic(GenericProgress::new(
				percentage, "Running", message,
			)));
		}
		if let Some(state) = report.state {
			ctx.save_state(&state).await?;
			self.state_json = state;
		}
		Ok(report.failure)
	}
}

impl Job for WasmJob {
	const NAME: &'static str = "wasm_job";
	const RESUMABLE: bool = true;
	const VERSION: u32 = 1;
	const DESCRIPTION: Option<&'static str> = Some("Execute WASM extension job");
}

impl crate::infra::job::traits::DynJob for WasmJob {
	fn job_name(&self) -> &'static str {
		Self::NAME
	}
}

/// Stops the guest when the supervising future is dropped, since nothing would collect its
/// reports or pass it a cancel any more.
struct StopOnDrop(Arc<JobControl>);

impl Drop for StopOnDrop {
	fn drop(&mut self) {
		self.0.request_stop(InterruptionKind::Cancel);
	}
}

#[async_trait::async_trait]
impl JobHandler for WasmJob {
	type Output = JobOutput;

	async fn run(&mut self, ctx: JobContext<'_>) -> JobResult<Self::Output> {
		let plugin_manager = ctx
			.library()
			.core_context()
			.get_plugin_manager()
			.await
			.ok_or_else(|| JobError::ExecutionFailed("PluginManager not initialized".into()))?;

		// A crash leaves the job row as it was dispatched, so the checkpoint is newer.
		if let Some(state) = ctx.load_state::<String>().await? {
			self.state_json = state;
		}

		let control = Arc::new(JobControl::default());
		let run = plugin_manager
			.read()
			.await
			.prepare_job(
				&self.extension_id,
				&self.export_fn,
				ctx.library().id(),
				control.clone(),
			)
			.await
			.map_err(|e| JobError::ExecutionFailed(e.to_string()))?;
		let context_json = serde_json::json!({
			"job_id": ctx.id().to_string(),
			"library_id": ctx.library().id().to_string(),
		})
		.to_string();
		let state_json = self.state_json.clone();

		let _stop_on_drop = StopOnDrop(control.clone());
		let mut guest = tokio::task::spawn_blocking(move || run.call(&context_json, &state_json));
		let mut ticks = tokio::time::interval(REPORT_INTERVAL);
		ticks.set_missed_tick_behavior(MissedTickBehavior::Delay);
		let mut interrupted = false;

		let outcome = loop {
			tokio::select! {
				outcome = &mut guest => {
					break outcome
						.map_err(|e| JobError::ExecutionFailed(format!("the guest thread failed: {e}")))?;
				}
				kind = async { ctx.interrupter.await }, if !interrupted => {
					interrupted = true;
					control.request_stop(kind);
				}
				_ = ticks.tick() => {
					let report = control.take_report();
					if let Some(reason) = self.forward(&ctx, report).await? {
						// Kept for the end, when the guest has returned.
						control.report().failure.get_or_insert(reason);
					}
				}
			}
		};
		let reason = self.forward(&ctx, control.take_report()).await?;

		match outcome {
			Ok(EXIT_COMPLETED) => Ok(JobOutput::Success),
			// The guest was asked to stop, so how it stopped does not matter. The job goes on
			// from its last checkpoint when it was a pause.
			outcome if interrupted => {
				if let Err(stop) = outcome {
					ctx.log(format!("The guest did not end by itself: {stop}"));
				}
				Err(JobError::Interrupted)
			}
			Ok(EXIT_INTERRUPTED) => Err(JobError::ExecutionFailed(
				"the guest stopped without being asked to".into(),
			)),
			Ok(EXIT_FAILED) => Err(JobError::ExecutionFailed(
				reason.unwrap_or_else(|| "the guest gave no reason".into()),
			)),
			Ok(code) => Err(JobError::ExecutionFailed(format!(
				"the guest returned the unknown exit code {code}"
			))),
			// A panic is a trap that says nothing. The guest reported its text before.
			Err(GuestError::Trapped(trap)) => {
				Err(JobError::ExecutionFailed(reason.unwrap_or(trap)))
			}
			Err(GuestError::Stopped(stop)) => Err(JobError::ExecutionFailed(stop)),
		}
	}
}
