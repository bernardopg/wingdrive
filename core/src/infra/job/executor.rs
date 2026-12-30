//! # Job Executor
//!
//! Runs one job as a task of the task system. `Lifecycle` decides whether a job that a worker
//! took may run, and records what its result means; this module only does the work in between.

use super::{
	context::{CheckpointHandler, JobContext},
	error::JobError,
	lifecycle::Lifecycle,
	progress::Progress,
	traits::JobHandler,
	types::{JobId, JobMetrics},
};
use crate::library::Library;
use async_trait::async_trait;
use std::sync::Arc;
use tokio::sync::{mpsc, Mutex};
use tracing::debug;
use wing_task_system::{ExecStatus, Interrupter, Task, TaskId, TaskOutput};

/// Executor that wraps a job for task system execution
pub struct JobExecutor<J: JobHandler> {
	job: J,
	state: JobExecutorState,
}

/// What a job needs to run, made by the job manager for each launch.
pub struct JobExecutorState {
	pub(super) job_id: JobId,
	pub(super) job_name: String,
	pub(super) life: Arc<Lifecycle>,
	pub(super) library: Arc<Library>,
	pub(super) progress_tx: mpsc::UnboundedSender<Progress>,
	pub(super) checkpoint_handler: Arc<dyn CheckpointHandler>,
	pub(super) networking: Option<Arc<crate::service::network::NetworkingService>>,
	pub(super) volume_manager: Option<Arc<crate::volume::VolumeManager>>,
}

impl<J: JobHandler> JobExecutor<J> {
	/// A task that runs `job`.
	pub fn new(job: J, state: JobExecutorState) -> Self {
		Self { job, state }
	}

	async fn work(&mut self, ctx: JobContext<'_>) -> Result<J::Output, JobError> {
		// Whether there is something to continue is known to the job only.
		if self.job.is_resuming() {
			debug!(job = %self.state.job_id, "Calling on_resume");
			self.job.on_resume(&ctx).await?;
		}
		if matches!(
			self.state.job_name.as_str(),
			"indexer" | "file_copy" | "move_files"
		) {
			super::budget::CURRENT
				.scope(super::budget::Budget::start().await, self.job.run(ctx))
				.await
		} else {
			self.job.run(ctx).await
		}
	}
}

#[async_trait]
impl<J: JobHandler> Task<JobError> for JobExecutor<J> {
	fn id(&self) -> TaskId {
		TaskId::from(self.state.job_id.0)
	}

	fn with_priority(&self) -> bool {
		// TODO: Get from job priority
		false
	}

	async fn run(&mut self, interrupter: &Interrupter) -> Result<ExecStatus, JobError> {
		let life = Arc::clone(&self.state.life);
		if let Err(status) = life.start().await {
			return Ok(status);
		}
		let ctx = JobContext {
			id: self.state.job_id,
			library: self.state.library.clone(),
			interrupter,
			progress_tx: self.state.progress_tx.clone(),
			metrics: Arc::new(Mutex::new(JobMetrics::default())),
			checkpoint_handler: self.state.checkpoint_handler.clone(),
			child_handles: Arc::new(Mutex::new(Vec::new())),
			networking: self.state.networking.clone(),
			volume_manager: self.state.volume_manager.clone(),
			file_logger: life.log(),
			life: Arc::clone(&life),
		};
		let result = tokio::select! {
			// A job that is done keeps its result, also when a cancel arrives in the same moment.
			biased;
			result = self.work(ctx) => result,
			() = life.cancelled(), if J::CANCEL_BY_DROP => Err(JobError::Interrupted),
		};
		match result {
			Ok(output) => {
				life.set_output(output.into()).await;
				Ok(ExecStatus::Done(TaskOutput::Empty))
			}
			Err(e) if e.is_interrupted() => {
				life.stopped(|| {
					rmp_serde::to_vec(&self.job).map_err(|e| JobError::serialization(e))
				})
				.await
			}
			Err(e) => Err(e),
		}
	}
}
