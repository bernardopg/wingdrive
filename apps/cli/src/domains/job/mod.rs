mod args;

use anyhow::Result;
use clap::Subcommand;

use crate::ui::create_simple_progress;
use crate::util::prelude::*;

use crate::context::Context;
use wing_core::ops::{
	jobs::{
		control::{
			cancel::{JobCancelInput, JobCancelOutput},
			pause::{JobPauseInput, JobPauseOutput},
			resume::{JobResumeInput, JobResumeOutput},
		},
		info::output::JobInfoOutput,
		list::output::JobListOutput,
	},
	libraries::list::query::ListLibrariesQuery,
};

use self::args::*;

#[derive(Subcommand, Debug)]
pub enum JobCmd {
	/// List jobs
	List(JobListArgs),
	/// Job info
	Info(JobInfoArgs),
	/// Monitor jobs with real-time progress
	Monitor(JobMonitorArgs),
	/// Pause a job
	Pause(JobControlArgs),
	/// Resume a job
	Resume(JobControlArgs),
	/// Cancel a job
	Cancel(JobControlArgs),
	/// List jobs running on paired devices
	Remote {
		/// Only this paired device
		#[arg(long)]
		device: Option<uuid::Uuid>,
	},
	/// List running and paused jobs in the current library
	Active,
}

pub async fn run(ctx: &Context, cmd: JobCmd) -> Result<()> {
	match cmd {
		JobCmd::List(args) => {
			let libs: Vec<wing_core::ops::libraries::list::output::LibraryInfo> = execute_core_query!(
				ctx,
				wing_core::ops::libraries::list::query::ListLibrariesInput {
					include_stats: false
				}
			);
			if libs.is_empty() {
				println!("No libraries found");
				return Ok(());
			}

			// Jobs live in each library's job manager; list them all as one document.
			let mut out = JobListOutput { jobs: Vec::new() };
			for lib in libs {
				let library_jobs: JobListOutput = execute_query_in!(ctx, args.to_input(), lib.id);
				out.jobs.extend(library_jobs.jobs);
			}
			print_output!(ctx, &out, |o: &JobListOutput| {
				for j in &o.jobs {
					println!(
						"- {} {} {} {:?}",
						j.id,
						j.name,
						(j.progress * 100.0) as u32,
						j.status
					);
					if let Some(error) = &j.error_message {
						println!("  {error}");
					}
				}
			});
		}
		JobCmd::Info(args) => {
			let libs: Vec<wing_core::ops::libraries::list::output::LibraryInfo> = execute_core_query!(
				ctx,
				wing_core::ops::libraries::list::query::ListLibrariesInput {
					include_stats: false
				}
			);
			let _lib = libs
				.get(0)
				.ok_or_else(|| anyhow::anyhow!("No libraries found"))?;

			let out: Option<JobInfoOutput> = execute_query!(ctx, args.to_input());
			print_output!(ctx, &out, |o: &Option<JobInfoOutput>| {
				match o {
					Some(j) => {
						println!(
							"{} {} {}% {:?}",
							j.id,
							j.name,
							(j.progress * 100.0) as u32,
							j.status
						);
						if let Some(error) = &j.error_message {
							println!("  {error}");
						}
					}
					None => println!("Job not found"),
				}
			});
		}
		JobCmd::Monitor(args) => {
			run_job_monitor(ctx, args).await?;
		}
		JobCmd::Pause(args) => {
			let input = JobPauseInput::new(args.job_id);
			let out: JobPauseOutput = execute_action!(ctx, input);
			print_output!(ctx, &out, |o: &JobPauseOutput| {
				if o.success {
					println!("Job {} paused successfully", o.job_id);
				}
			});
			if !out.success {
				anyhow::bail!("Failed to pause job {}", out.job_id);
			}
		}
		JobCmd::Resume(args) => {
			let input = JobResumeInput::new(args.job_id);
			let out: JobResumeOutput = execute_action!(ctx, input);
			print_output!(ctx, &out, |o: &JobResumeOutput| {
				if o.success {
					println!("Job {} resumed successfully", o.job_id);
				}
			});
			if !out.success {
				anyhow::bail!("Failed to resume job {}", out.job_id);
			}
		}
		JobCmd::Cancel(args) => {
			let input = JobCancelInput::new(args.job_id);
			let out: JobCancelOutput = execute_action!(ctx, input);
			print_output!(ctx, &out, |o: &JobCancelOutput| {
				if o.success {
					println!("Job {} cancelled successfully", o.job_id);
				}
			});
			if !out.success {
				anyhow::bail!("Failed to cancel job {}", out.job_id);
			}
		}
		JobCmd::Remote {
			device: Some(device_id),
		} => {
			use wing_core::ops::jobs::remote_list::{
				output::RemoteJobsForDeviceOutput, query::RemoteJobsForDeviceInput,
			};
			let out: RemoteJobsForDeviceOutput =
				execute_core_query!(ctx, RemoteJobsForDeviceInput { device_id });
			print_output!(ctx, &out, |o: &RemoteJobsForDeviceOutput| {
				if o.jobs.is_empty() {
					println!("No job activity reported by {device_id}");
				}
				for j in &o.jobs {
					print_remote_job(j);
				}
			});
		}
		JobCmd::Active => {
			use wing_core::ops::jobs::active::{ActiveJobsInput, ActiveJobsOutput};
			let out: ActiveJobsOutput = execute_query!(ctx, ActiveJobsInput {});
			print_output!(ctx, &out, |o: &ActiveJobsOutput| {
				println!("{} running, {} paused", o.running_count, o.paused_count);
				for j in &o.jobs {
					println!(
						"- {} {} {:?} {}%",
						j.id,
						j.name,
						j.status,
						(j.progress * 100.0) as u32
					);
				}
			});
		}
		JobCmd::Remote { device: None } => {
			use wing_core::ops::jobs::remote_list::{
				output::RemoteJobsAllDevicesOutput, query::RemoteJobsAllDevicesInput,
			};
			let out: RemoteJobsAllDevicesOutput =
				execute_core_query!(ctx, RemoteJobsAllDevicesInput {});
			print_output!(ctx, &out, |o: &RemoteJobsAllDevicesOutput| {
				if o.jobs_by_device.is_empty() {
					println!("No remote job activity (paired devices report jobs as they run)");
					return;
				}
				for jobs in o.jobs_by_device.values() {
					let Some(device_name) = jobs.first().map(|j| j.device_name.as_str()) else {
						continue;
					};
					println!("{device_name}:");
					for j in jobs {
						print_remote_job(j);
					}
				}
			});
		}
	}
	Ok(())
}

/// Run the job monitor with either TUI or simple progress bars
async fn run_job_monitor(ctx: &Context, args: JobMonitorArgs) -> Result<()> {
	use std::time::Duration;
	use tokio::time::sleep;

	if args.simple {
		// Simple progress bar mode
		run_simple_job_monitor(ctx, args).await
	} else {
		// Full TUI mode
		run_tui_job_monitor(ctx, args).await
	}
}

/// Run simple progress bar monitoring with real-time events
async fn run_simple_job_monitor(ctx: &Context, args: JobMonitorArgs) -> Result<()> {
	use std::collections::HashMap;
	use wing_core::infra::daemon::types::EventFilter;
	use wing_core::infra::event::Event;

	println!("Monitoring jobs (real-time mode) - Press Ctrl+C to exit");
	println!("═══════════════════════════════════════════════════════");

	// Subscribe to job events
	let event_types = vec![
		"JobProgress".to_string(),
		"JobStarted".to_string(),
		"JobCompleted".to_string(),
		"JobFailed".to_string(),
		"JobCancelled".to_string(),
		"JobPaused".to_string(),
		"JobResumed".to_string(),
	];

	let filter = args.job_id.map(|job_id| EventFilter {
		library_id: None,
		job_id: Some(job_id.to_string()),
		device_id: None,
		resource_type: None,
		path_scope: None,
		include_descendants: None,
	});

	// Try to subscribe to events, fall back to polling if not supported
	match ctx.core.subscribe_events(event_types, filter).await {
		Ok(mut event_stream) => {
			println!("Connected to real-time event stream");

			let mut progress_bars = HashMap::new();

			// Preload currently running jobs so we see in-progress jobs that started earlier
			let libs: Vec<wing_core::ops::libraries::list::output::LibraryInfo> = execute_query!(
				ctx,
				wing_core::ops::libraries::list::query::ListLibrariesInput {
					include_stats: false
				}
			);

			for lib in libs {
				let input = JobListArgs {
					status: args.status.clone(),
				}
				.to_input();
				let job_list: wing_core::ops::jobs::list::output::JobListOutput =
					execute_query_in!(ctx, input, lib.id);

				for job in job_list.jobs {
					// If monitoring a specific job, skip others
					if let Some(target_id) = args.job_id {
						if job.id != target_id {
							continue;
						}
					}

					// Only show non-terminal jobs
					if !job.status.is_terminal() && !progress_bars.contains_key(&job.id.to_string())
					{
						let pb = crate::ui::create_simple_progress(&job.name, 100);
						pb.set_message(format!(
							"{} [{}] - Resuming...",
							job.name,
							&job.id.to_string()[..8]
						));
						pb.set_position((job.progress * 100.0) as u64);
						progress_bars.insert(job.id.to_string(), pb);
					}
				}
			}

			// Listen for events
			while let Some(event) = event_stream.recv().await {
				match event {
					Event::JobStarted {
						job_id, job_type, ..
					} => {
						println!(
							"Job started: {} [{}]",
							job_type,
							crate::domains::events::short_job_id(&job_id)
						);
						let pb = crate::ui::create_simple_progress(&job_type, 100);
						pb.set_message(format!(
							"{} [{}] - Starting...",
							job_type,
							crate::domains::events::short_job_id(&job_id)
						));
						progress_bars.insert(job_id, pb);
					}

					Event::JobProgress {
						job_id,
						job_type,
						progress,
						message,
						..
					} => {
						// If we connected mid-job, create a bar on first progress event
						let pb = progress_bars.entry(job_id.clone()).or_insert_with(|| {
							let pb = crate::ui::create_simple_progress(&job_type, 100);
							pb.set_message(format!(
								"{} [{}] - Starting...",
								job_type,
								crate::domains::events::short_job_id(&job_id)
							));
							pb
						});

						let msg = message.unwrap_or_else(|| "Processing...".to_string());
						pb.set_message(format!(
							"{} [{}] - {}",
							job_type,
							crate::domains::events::short_job_id(&job_id),
							msg
						));
						pb.set_position((progress * 100.0) as u64);
					}

					Event::JobCompleted {
						job_id, job_type, ..
					} => {
						if let Some(pb) = progress_bars.get(&job_id) {
							pb.finish_with_message(format!(
								"{} [{}] - Completed",
								job_type,
								crate::domains::events::short_job_id(&job_id)
							));
							progress_bars.remove(&job_id);
						}
						println!(
							"Job completed: {} [{}]",
							job_type,
							crate::domains::events::short_job_id(&job_id)
						);
					}

					Event::JobFailed {
						job_id,
						job_type,
						error,
						..
					} => {
						if let Some(pb) = progress_bars.get(&job_id) {
							pb.finish_with_message(format!(
								"{} [{}] - Failed",
								job_type,
								crate::domains::events::short_job_id(&job_id)
							));
							progress_bars.remove(&job_id);
						}
						println!(
							"Job failed: {} [{}] - {}",
							job_type,
							crate::domains::events::short_job_id(&job_id),
							error
						);
					}

					Event::JobCancelled {
						job_id, job_type, ..
					} => {
						if let Some(pb) = progress_bars.get(&job_id) {
							pb.finish_with_message(format!(
								"{} [{}] - Cancelled",
								job_type,
								crate::domains::events::short_job_id(&job_id)
							));
							progress_bars.remove(&job_id);
						}
						println!(
							"Job cancelled: {} [{}]",
							job_type,
							crate::domains::events::short_job_id(&job_id)
						);
					}

					Event::JobPaused { job_id, .. } => {
						if let Some(pb) = progress_bars.get(&job_id) {
							pb.set_message(format!(
								"Job paused [{}]",
								crate::domains::events::short_job_id(&job_id)
							));
						}
						println!(
							"Job paused: [{}]",
							crate::domains::events::short_job_id(&job_id)
						);
					}

					Event::JobResumed { job_id, .. } => {
						if let Some(pb) = progress_bars.get(&job_id) {
							pb.set_message(format!(
								"️ Job resumed [{}]",
								crate::domains::events::short_job_id(&job_id)
							));
						}
						println!(
							"️ Job resumed: [{}]",
							crate::domains::events::short_job_id(&job_id)
						);
					}

					_ => {} // Ignore other events
				}
			}
		}

		Err(_) => {
			// Fall back to polling mode
			println!("Real-time events not available, using polling mode");
			run_polling_job_monitor(ctx, args).await?;
		}
	}

	Ok(())
}

/// Fallback polling-based job monitoring
async fn run_polling_job_monitor(ctx: &Context, args: JobMonitorArgs) -> Result<()> {
	use crate::ui::create_simple_progress;
	use std::collections::HashMap;
	use std::time::Duration;
	use tokio::time::sleep;

	let mut progress_bars = HashMap::new();
	let refresh_duration = Duration::from_secs(args.refresh);

	loop {
		// Get current jobs
		let libs: Vec<wing_core::ops::libraries::list::output::LibraryInfo> = execute_core_query!(
			ctx,
			wing_core::ops::libraries::list::query::ListLibrariesInput {
				include_stats: false
			}
		);

		if libs.is_empty() {
			println!("No libraries found");
			break;
		}

		for lib in libs {
			let input = JobListArgs {
				status: args.status.clone(),
			}
			.to_input();

			let job_list: JobListOutput = execute_query_in!(ctx, input, lib.id);

			for job in job_list.jobs {
				if let Some(target_id) = args.job_id {
					if job.id != target_id {
						continue;
					}
				}

				// Update or create progress bar
				if !progress_bars.contains_key(&job.id) {
					let pb = create_simple_progress(&job.name, 100);
					progress_bars.insert(job.id, pb);
				}

				if let Some(pb) = progress_bars.get(&job.id) {
					pb.set_position((job.progress * 100.0) as u64);

					if job.status.is_terminal() {
						pb.finish_with_message(format!(
							"{} {} - {}",
							crate::ui::job_status_icon(job.status),
							job.name,
							job.status
						));
						progress_bars.remove(&job.id);
					}
				}
			}
		}

		sleep(refresh_duration).await;
	}

	Ok(())
}

/// Run TUI job monitor
async fn run_tui_job_monitor(_ctx: &Context, _args: JobMonitorArgs) -> Result<()> {
	println!("TUI Job Monitor");
	println!("TUI implementation is being refined. Use --simple for now:");
	println!("  wing job monitor --simple");
	Ok(())
}

fn print_remote_job(j: &wing_core::service::network::remote_job_cache::RemoteJobState) {
	let progress = j
		.progress
		.map(|p| format!(" {}%", (p * 100.0) as u32))
		.unwrap_or_default();
	println!(
		"- {} {} {:?}{}{}",
		j.job_id,
		j.job_type,
		j.status,
		progress,
		j.message
			.as_deref()
			.map(|m| format!(" — {m}"))
			.unwrap_or_default()
	);
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::tests::rpc::scripted::Script;
	use serde_json::json;

	const LIBRARY: &str = "550e8400-e29b-41d4-a716-446655440000";
	const TARGET: &str = "550e8400-e29b-41d4-a716-446655440010";
	const OTHER: &str = "550e8400-e29b-41d4-a716-446655440011";

	fn job(id: &str, name: &str, status: &str) -> serde_json::Value {
		json!({"id":id,"name":name,"device_id":LIBRARY,"status":status,"progress":0.5,
			"action_type":null,"action_context":null,"created_at":"2026-01-01T00:00:00Z",
			"started_at":null,"completed_at":null})
	}

	fn monitor_args(job_id: Option<&str>) -> JobMonitorArgs {
		JobMonitorArgs {
			job_id: job_id.map(|id| id.parse().unwrap()),
			status: Some("running".into()),
			refresh: 0,
			simple: true,
		}
	}

	/// The polling monitor reads each library's jobs until no library is left; the daemon
	/// lists one library once, then none.
	#[tokio::test]
	async fn polling_monitor_reads_jobs_of_each_library_until_none_is_left() {
		for job_id in [None, Some(TARGET)] {
			let daemon = Script::default()
				.ok(
					"query:libraries.list",
					json!([{ "id": LIBRARY, "name": "isolated", "path": "fixture", "stats": null }]),
				)
				.ok("query:libraries.list", json!([]))
				.ok(
					"query:jobs.list",
					json!({"jobs":[job(TARGET, "indexer", "completed"), job(OTHER, "thumbnails", "running")]}),
				)
				.start()
				.await;
			let dir = tempfile::tempdir().unwrap();
			let ctx = Context::new(
				wing_core::client::CoreClient::new(daemon.addr.clone()),
				crate::context::OutputFormat::Human,
				dir.path().to_path_buf(),
				daemon.addr.clone(),
			)
			.unwrap();
			tokio::time::timeout(
				std::time::Duration::from_secs(10),
				run_polling_job_monitor(&ctx, monitor_args(job_id)),
			)
			.await
			.expect("the monitor stops once no library is left")
			.unwrap();
			let listings = daemon.payloads("query:jobs.list");
			assert_eq!(listings.len(), 1);
			assert_eq!(listings[0]["status"], "running");
			assert_eq!(daemon.payloads("query:libraries.list").len(), 2);
		}
	}

	#[tokio::test]
	async fn polling_monitor_reports_a_daemon_error() {
		let daemon = Script::default().start().await;
		let dir = tempfile::tempdir().unwrap();
		let ctx = Context::new(
			wing_core::client::CoreClient::new(daemon.addr.clone()),
			crate::context::OutputFormat::Human,
			dir.path().to_path_buf(),
			daemon.addr.clone(),
		)
		.unwrap();
		assert!(run_polling_job_monitor(&ctx, monitor_args(None))
			.await
			.is_err());
	}
}
