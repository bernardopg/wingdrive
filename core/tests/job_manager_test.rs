//! Job manager lifecycle with a job type this test controls.
//!
//! Real jobs (indexing, copies) finish at a speed set by the disk, so pause, resume and
//! failure tests built on them race the work. `CountingJob` counts steps at a fixed pace
//! and can hold at a step until the test releases it, so every transition here happens
//! at a known point. The job registers through `inventory` the same way `#[derive(Job)]`
//! registers core jobs, which lets the restart tests resume it from the jobs database.

use std::{
	collections::HashMap,
	path::{Path, PathBuf},
	sync::{Arc, Mutex, OnceLock},
	time::Duration,
};

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use tempfile::TempDir;
use tokio::sync::{broadcast, mpsc, oneshot, watch, Notify};
use wing_core::{
	infra::job::{
		context::{CheckpointHandler, JobContext},
		database::JobDb,
		error::{JobError, JobResult},
		executor::JobExecutor,
		handle::{JobHandle, JobUpdate},
		output::JobOutput,
		progress::Progress,
		traits::{DynJob, Job, JobHandler},
		types::{ErasedJob, JobId, JobPriority, JobRegistration, JobStatus},
	},
	library::Library,
	Core,
};

const COUNTING_JOB: &str = "test_counting_job";
const ONE_SHOT_JOB: &str = "test_one_shot_job";

/// Releases a job held at a step. Keyed by name so parallel tests do not share gates.
fn gate(name: &str) -> Arc<Notify> {
	static GATES: OnceLock<Mutex<HashMap<String, Arc<Notify>>>> = OnceLock::new();
	GATES
		.get_or_init(Default::default)
		.lock()
		.unwrap()
		.entry(name.to_string())
		.or_default()
		.clone()
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct CountingJob {
	total: u32,
	done: u32,
	step_ms: u64,
	/// Fail with this message once `done` reaches `fail_at`.
	fail_at: Option<u32>,
	/// Wait on `gate` once `done` reaches `hold_at`, then go on.
	hold_at: Option<u32>,
	gate: String,
	held: bool,
	dedup: Option<String>,
	/// The step `on_resume` found when the job resumed.
	resumed_at: Option<u32>,
}

impl Job for CountingJob {
	const NAME: &'static str = COUNTING_JOB;
	const RESUMABLE: bool = true;
	const DESCRIPTION: Option<&'static str> = Some("Counts steps for job manager tests");
}

impl DynJob for CountingJob {
	fn job_name(&self) -> &'static str {
		COUNTING_JOB
	}

	fn dedup_key(&self) -> Option<String> {
		self.dedup.clone()
	}
}

#[async_trait]
impl JobHandler for CountingJob {
	type Output = JobOutput;

	async fn run(&mut self, ctx: JobContext<'_>) -> JobResult<JobOutput> {
		while self.done < self.total {
			ctx.check_interrupt().await?;
			if self.hold_at == Some(self.done) && !self.held {
				self.held = true;
				// Wait for the gate, still answering pause and cancel requests.
				let gate = gate(&self.gate);
				loop {
					ctx.check_interrupt().await?;
					if tokio::time::timeout(Duration::from_millis(10), gate.notified())
						.await
						.is_ok()
					{
						break;
					}
				}
				if self.fail_at == Some(self.done) {
					return Err(JobError::execution(format!("failed at step {}", self.done)));
				}
				continue;
			}
			tokio::time::sleep(Duration::from_millis(self.step_ms)).await;
			self.done += 1;
			ctx.increment_items(1).await;
			ctx.progress(Progress::count(self.done as usize, self.total as usize));
		}
		ctx.log(format!("counted {} steps", self.done));
		Ok(JobOutput::Custom(serde_json::json!({
			"done": self.done,
			"resumed_at": self.resumed_at,
		})))
	}

	fn is_resuming(&self) -> bool {
		self.done > 0
	}

	async fn on_resume(&mut self, ctx: &JobContext<'_>) -> JobResult {
		self.resumed_at = Some(self.done);
		ctx.progress(Progress::indeterminate(format!("resumed at {}", self.done)));
		Ok(())
	}
}

/// A job that cannot continue after a restart.
#[derive(Debug, Default, Serialize, Deserialize)]
struct OneShotJob {
	step_ms: u64,
	steps: u32,
}

impl Job for OneShotJob {
	const NAME: &'static str = ONE_SHOT_JOB;
	const RESUMABLE: bool = false;
}

impl DynJob for OneShotJob {
	fn job_name(&self) -> &'static str {
		ONE_SHOT_JOB
	}
}

#[async_trait]
impl JobHandler for OneShotJob {
	type Output = JobOutput;

	async fn run(&mut self, ctx: JobContext<'_>) -> JobResult<JobOutput> {
		for step in 0..self.steps {
			ctx.check_interrupt().await?;
			tokio::time::sleep(Duration::from_millis(self.step_ms)).await;
			ctx.progress(Progress::count(step as usize + 1, self.steps as usize));
		}
		Ok(JobOutput::Success)
	}
}

/// Expands to what `#[derive(Job)]` generates inside the core.
macro_rules! erased_job {
	($job:ty) => {
		impl ErasedJob for $job {
			fn create_executor(
				self: Box<Self>,
				job_id: JobId,
				job_name: String,
				library: Arc<Library>,
				job_db: Arc<JobDb>,
				status_tx: watch::Sender<JobStatus>,
				progress_tx: mpsc::UnboundedSender<Progress>,
				broadcast_tx: broadcast::Sender<Progress>,
				checkpoint_handler: Arc<dyn CheckpointHandler>,
				output_handle: Arc<tokio::sync::Mutex<Option<Result<JobOutput, JobError>>>>,
				networking: Option<Arc<wing_core::service::network::NetworkingService>>,
				volume_manager: Option<Arc<wing_core::volume::VolumeManager>>,
				job_logging_config: Option<wing_core::config::JobLoggingConfig>,
				job_logs_dir: Option<PathBuf>,
				persistence_complete_tx: Option<oneshot::Sender<()>>,
				should_persist: bool,
			) -> Box<dyn wing_task_system::Task<JobError>> {
				Box::new(JobExecutor::new(
					*self,
					job_id,
					job_name,
					library,
					job_db,
					status_tx,
					progress_tx,
					broadcast_tx,
					checkpoint_handler,
					output_handle,
					networking,
					volume_manager,
					job_logging_config,
					job_logs_dir,
					persistence_complete_tx,
					should_persist,
				))
			}

			fn serialize_state(&self) -> Result<Vec<u8>, JobError> {
				rmp_serde::to_vec(self).map_err(|e| JobError::serialization(e.to_string()))
			}
		}

		inventory::submit! {
			JobRegistration {
				name: <$job as Job>::NAME,
				resumable: <$job as Job>::RESUMABLE,
				schema_fn: <$job as Job>::schema,
				create_fn: |data| {
					let job: $job = serde_json::from_value(data)?;
					Ok(Box::new(job))
				},
				deserialize_fn: |data| {
					let job: $job = rmp_serde::from_slice(data)?;
					Ok(Box::new(job))
				},
				deserialize_dyn_fn: |data| {
					let job: $job = rmp_serde::from_slice(data)?;
					Ok(Box::new(job))
				},
			}
		}
	};
}

erased_job!(CountingJob);
erased_job!(OneShotJob);

type TestResult = Result<(), Box<dyn std::error::Error + Send + Sync>>;

async fn start_core(dir: &Path) -> Result<Core, Box<dyn std::error::Error + Send + Sync>> {
	tokio::fs::create_dir_all(dir).await?;
	Core::new(dir.to_path_buf()).await
}

async fn new_library(
	core: &Core,
	name: &str,
) -> Result<Arc<Library>, Box<dyn std::error::Error + Send + Sync>> {
	Ok(core
		.libraries
		.create_library(name, None, core.context.clone())
		.await?)
}

/// Polls `check` every 20 ms until it returns true or `timeout` passes.
async fn wait_until<F, Fut>(what: &str, timeout: Duration, mut check: F)
where
	F: FnMut() -> Fut,
	Fut: std::future::Future<Output = bool>,
{
	let deadline = tokio::time::Instant::now() + timeout;
	while !check().await {
		assert!(
			tokio::time::Instant::now() < deadline,
			"timed out waiting for {what}"
		);
		tokio::time::sleep(Duration::from_millis(20)).await;
	}
}

/// Waits for a count progress update of at least `at_least` and returns its value.
async fn wait_for_count(progress: &mut broadcast::Receiver<Progress>, at_least: usize) -> usize {
	tokio::time::timeout(Duration::from_secs(20), async {
		loop {
			match progress.recv().await {
				Ok(Progress::Count { current, .. }) if current >= at_least => return current,
				Ok(_) | Err(broadcast::error::RecvError::Lagged(_)) => {}
				Err(broadcast::error::RecvError::Closed) => panic!("progress channel closed"),
			}
		}
	})
	.await
	.expect("job reported no progress")
}

/// Waits for the message `on_resume` sends and returns the step the job resumed at.
async fn wait_for_resume(progress: &mut broadcast::Receiver<Progress>) -> u32 {
	tokio::time::timeout(Duration::from_secs(20), async {
		loop {
			match progress.recv().await {
				Ok(Progress::Indeterminate(message)) => {
					if let Some(step) = message.strip_prefix("resumed at ") {
						return step.parse().expect("step number");
					}
				}
				Ok(_) | Err(broadcast::error::RecvError::Lagged(_)) => {}
				Err(broadcast::error::RecvError::Closed) => panic!("progress channel closed"),
			}
		}
	})
	.await
	.expect("job did not resume")
}

/// Reads the step count and resume point from a `CountingJob` output.
fn counted(output: &JobOutput) -> (u32, Option<u32>) {
	let JobOutput::Custom(value) = output else {
		panic!("unexpected output {output:?}");
	};
	let done = value["done"].as_u64().expect("done") as u32;
	let resumed_at = value["resumed_at"].as_u64().map(|step| step as u32);
	(done, resumed_at)
}

/// The job state the executor saved when the job paused.
async fn persisted_state(library: &Library, id: JobId) -> Option<CountingJob> {
	let row = library.jobs().database().get_job(id).await.ok()??;
	rmp_serde::from_slice(&row.state).ok()
}

async fn job_status(library: &Library, id: JobId) -> Option<JobStatus> {
	library
		.jobs()
		.get_job_info(id.0)
		.await
		.ok()
		.flatten()
		.map(|info| info.status)
}

fn counting(total: u32, step_ms: u64) -> CountingJob {
	CountingJob {
		total,
		step_ms,
		..Default::default()
	}
}

#[tokio::test]
async fn completed_job_is_recorded_with_its_progress() -> TestResult {
	let temp = TempDir::new()?;
	let core = start_core(&temp.path().join("core")).await?;
	let library = new_library(&core, "Job Complete").await?;
	let jobs = library.jobs();

	assert!(jobs.list_job_types().contains(&COUNTING_JOB));
	let schema = jobs
		.get_job_schema(COUNTING_JOB)
		.expect("schema registered");
	assert!(schema.resumable);
	assert_eq!(
		schema.description,
		Some("Counts steps for job manager tests")
	);
	assert!(jobs.get_job_schema("no_such_job").is_none());

	let handle = jobs.dispatch(counting(5, 5)).await?;
	let id = handle.id();
	let mut updates = handle.subscribe();
	let output = handle.wait().await?;
	assert_eq!(counted(&output), (5, None));
	assert_eq!(handle.status(), JobStatus::Completed);

	// The stream saw progress or the final status before it ended.
	let first = tokio::time::timeout(Duration::from_secs(5), updates.next()).await?;
	assert!(first.is_some());

	wait_until("completed row", Duration::from_secs(10), || async {
		job_status(&library, id).await == Some(JobStatus::Completed)
	})
	.await;
	let info = jobs.get_job_info(id.0).await?.expect("job row");
	assert_eq!(info.name, COUNTING_JOB);
	assert!(info.completed_at.is_some());
	assert!(info.error_message.is_none());

	let completed = jobs.list_jobs(Some(JobStatus::Completed)).await?;
	assert!(completed.iter().any(|job| job.id == id.0));
	assert!(jobs.list_jobs(None).await?.iter().any(|job| job.id == id.0));

	core.shutdown().await?;
	Ok(())
}

#[tokio::test]
async fn failed_job_reports_its_error_to_waiters_subscribers_and_history() -> TestResult {
	let temp = TempDir::new()?;
	let core = start_core(&temp.path().join("core")).await?;
	let library = new_library(&core, "Job Failure").await?;
	let jobs = library.jobs();

	let gate_name = "failure";
	let handle = jobs
		.dispatch(CountingJob {
			total: 10,
			step_ms: 1,
			hold_at: Some(2),
			fail_at: Some(2),
			gate: gate_name.into(),
			..Default::default()
		})
		.await?;
	let id = handle.id();
	let mut progress = handle.subscribe_progress();
	wait_for_count(&mut progress, 2).await;

	// The job now waits at step 2, so this subscriber is in place before it fails.
	let mut updates = handle.subscribe();
	gate(gate_name).notify_one();

	let error = handle.wait().await.expect_err("the job fails");
	assert!(
		error.to_string().contains("failed at step 2"),
		"wait returned {error}"
	);

	let reported = tokio::time::timeout(Duration::from_secs(5), async {
		loop {
			match updates.next().await {
				Some(JobUpdate::Failed(error)) => return error,
				Some(_) => continue,
				None => panic!("update stream ended before the failure"),
			}
		}
	})
	.await?;
	assert!(
		reported.to_string().contains("failed at step 2"),
		"subscriber saw {reported}"
	);

	wait_until("failed row", Duration::from_secs(10), || async {
		job_status(&library, id).await == Some(JobStatus::Failed)
	})
	.await;
	let info = jobs.get_job_info(id.0).await?.expect("job row");
	assert!(info
		.error_message
		.as_deref()
		.is_some_and(|message| message.contains("failed at step 2")));

	// A failed job can be neither paused nor resumed.
	assert!(jobs.pause_job(id).await.is_err());
	assert!(jobs.resume_job(id).await.is_err());
	core.shutdown().await?;
	Ok(())
}

#[tokio::test]
async fn paused_job_resumes_where_it_stopped() -> TestResult {
	let temp = TempDir::new()?;
	let core = start_core(&temp.path().join("core")).await?;
	let library = new_library(&core, "Job Pause").await?;
	let jobs = library.jobs();

	let handle = jobs.dispatch(counting(60, 10)).await?;
	let id = handle.id();
	let mut progress = handle.subscribe_progress();
	wait_for_count(&mut progress, 3).await;

	// Resuming a running job is rejected.
	assert!(matches!(
		jobs.resume_job(id).await,
		Err(JobError::InvalidState(_))
	));
	assert!(jobs
		.list_running_jobs()
		.await
		.iter()
		.any(|job| job.id == id.0));

	jobs.pause_job(id).await?;
	assert_eq!(handle.status(), JobStatus::Paused);
	assert!(matches!(
		jobs.pause_job(id).await,
		Err(JobError::InvalidState(_))
	));
	wait_until("paused row", Duration::from_secs(10), || async {
		job_status(&library, id).await == Some(JobStatus::Paused)
	})
	.await;

	// The executor saves the job state once the job reaches its interruption point.
	wait_until("saved pause state", Duration::from_secs(10), || async {
		persisted_state(&library, id)
			.await
			.is_some_and(|state| state.done >= 3)
	})
	.await;
	let paused_at = persisted_state(&library, id).await.unwrap().done;

	jobs.resume_job(id).await?;
	assert_eq!(wait_for_resume(&mut progress).await, paused_at);
	assert_eq!(counted(&handle.wait().await?), (60, Some(paused_at)));

	wait_until("completed row", Duration::from_secs(10), || async {
		job_status(&library, id).await == Some(JobStatus::Completed)
	})
	.await;
	core.shutdown().await?;
	Ok(())
}

#[tokio::test]
async fn cancelled_job_stops_and_leaves_no_row() -> TestResult {
	let temp = TempDir::new()?;
	let core = start_core(&temp.path().join("core")).await?;
	let library = new_library(&core, "Job Cancel").await?;
	let jobs = library.jobs();

	let handle = jobs.dispatch(counting(10_000, 5)).await?;
	let id = handle.id();
	let mut progress = handle.subscribe_progress();
	wait_for_count(&mut progress, 1).await;

	jobs.cancel_job(id).await?;
	assert_eq!(handle.status(), JobStatus::Cancelled);
	assert!(matches!(handle.wait().await, Err(JobError::Interrupted)));
	assert!(jobs.get_job_info(id.0).await?.is_none());
	assert!(jobs.get_job(id).await.is_none());

	// The job is gone, so a second cancel and a pause find nothing.
	assert!(matches!(
		jobs.cancel_job(id).await,
		Err(JobError::NotFound(_))
	));
	assert!(matches!(
		jobs.pause_job(id).await,
		Err(JobError::NotFound(_))
	));
	assert!(matches!(
		jobs.resume_job(JobId::new()).await,
		Err(JobError::NotFound(_))
	));
	core.shutdown().await?;
	Ok(())
}

#[tokio::test]
async fn jobs_dispatch_by_name_priority_and_dedup_key() -> TestResult {
	let temp = TempDir::new()?;
	let core = start_core(&temp.path().join("core")).await?;
	let library = new_library(&core, "Job Dispatch").await?;
	let jobs = library.jobs();

	let by_name = jobs
		.dispatch_by_name(
			COUNTING_JOB,
			serde_json::json!({
				"total": 3, "done": 0, "step_ms": 1, "fail_at": null, "hold_at": null,
				"gate": "", "held": false, "dedup": null, "resumed_at": null
			}),
		)
		.await?;
	assert_eq!(counted(&by_name.wait().await?), (3, None));

	assert!(matches!(
		jobs.dispatch_by_name("not_a_registered_job", serde_json::json!({}))
			.await,
		Err(JobError::NotFound(_))
	));
	assert!(jobs
		.dispatch_by_name(COUNTING_JOB, serde_json::json!({ "total": "many" }))
		.await
		.is_err());

	// Two dispatches with the same key are one job.
	let gate_name = "dedup";
	let first = jobs
		.dispatch_with_priority(
			CountingJob {
				total: 2,
				step_ms: 1,
				hold_at: Some(0),
				gate: gate_name.into(),
				dedup: Some("same-work".into()),
				..Default::default()
			},
			JobPriority::HIGH,
			None,
		)
		.await?;
	let second = jobs
		.dispatch(CountingJob {
			total: 2,
			step_ms: 1,
			dedup: Some("same-work".into()),
			..Default::default()
		})
		.await?;
	assert_eq!(first.id(), second.id());

	gate(gate_name).notify_one();
	assert_eq!(counted(&first.wait().await?), (2, None));
	core.shutdown().await?;
	Ok(())
}

/// Runs a resumable and a non-resumable job, shuts the core down mid-run and starts it
/// again on the same data folder. Returns the new core, its library and both job IDs.
async fn interrupt_with_restart(
	data_dir: &Path,
	name: &str,
) -> Result<(Core, Arc<Library>, JobId, JobId), Box<dyn std::error::Error + Send + Sync>> {
	let core = start_core(data_dir).await?;
	let library = new_library(&core, name).await?;
	let library_id = library.id();
	let jobs = library.jobs().clone();

	// The job holds at step 3 until shutdown pauses it, however long shutdown takes.
	let resumable = jobs
		.dispatch(CountingJob {
			total: 80,
			step_ms: 10,
			hold_at: Some(3),
			gate: format!("restart-{name}"),
			..Default::default()
		})
		.await?;
	let one_shot = jobs
		.dispatch(OneShotJob {
			step_ms: 10,
			steps: 10_000,
		})
		.await?;
	let mut progress = resumable.subscribe_progress();
	wait_for_count(&mut progress, 3).await;
	let mut one_shot_progress = one_shot.subscribe_progress();
	wait_for_count(&mut one_shot_progress, 1).await;
	let (resumable_id, one_shot_id) = (resumable.id(), one_shot.id());

	core.shutdown().await?;
	drop((resumable, one_shot, jobs));
	drop(library);
	drop(core);

	let core = start_core(data_dir).await?;
	let library = core
		.libraries
		.get_library(library_id)
		.await
		.ok_or("library not reopened after restart")?;
	Ok((core, library, resumable_id, one_shot_id))
}

#[tokio::test]
async fn interrupted_jobs_are_settled_on_restart_and_resume_by_request() -> TestResult {
	let temp = TempDir::new()?;
	let (core, library, resumable, one_shot) =
		interrupt_with_restart(&temp.path().join("core"), "Job Restart").await?;
	let jobs = library.jobs();

	assert_eq!(
		job_status(&library, resumable).await,
		Some(JobStatus::Paused)
	);
	let one_shot_info = jobs.get_job_info(one_shot.0).await?.expect("one-shot row");
	assert_eq!(one_shot_info.status, JobStatus::Failed);
	assert!(one_shot_info
		.error_message
		.as_deref()
		.is_some_and(|message| message.contains("not resumable")));
	assert!(jobs
		.list_jobs(Some(JobStatus::Paused))
		.await?
		.iter()
		.any(|job| job.id == resumable.0));

	// A failed job cannot be resumed.
	assert!(matches!(
		jobs.resume_job(one_shot).await,
		Err(JobError::InvalidState(_))
	));

	let saved = persisted_state(&library, resumable)
		.await
		.expect("shutdown saved the job state");
	assert!(saved.done >= 3, "saved state says {} steps", saved.done);

	jobs.resume_job(resumable).await?;
	let handle: JobHandle = jobs.get_job(resumable).await.expect("resumed job is live");
	// The job picked up the saved count instead of starting over.
	assert_eq!(counted(&handle.wait().await?), (80, Some(saved.done)));
	// The handle resolves before the manager records the final status, so wait for it.
	wait_until("completed job info", Duration::from_secs(10), || async {
		matches!(
			jobs.get_job_info(resumable.0).await,
			Ok(Some(info)) if info.status == JobStatus::Completed
		)
	})
	.await;
	wait_until("completed row", Duration::from_secs(10), || async {
		job_status(&library, resumable).await == Some(JobStatus::Completed)
	})
	.await;
	core.shutdown().await?;
	Ok(())
}

#[tokio::test]
async fn resume_after_load_runs_paused_resumable_jobs() -> TestResult {
	let temp = TempDir::new()?;
	let (core, library, resumable, one_shot) =
		interrupt_with_restart(&temp.path().join("core"), "Job Auto Resume").await?;
	let jobs = library.jobs();

	let saved = persisted_state(&library, resumable)
		.await
		.expect("shutdown saved the job state");

	jobs.resume_interrupted_jobs_after_load().await?;
	let handle = jobs.get_job(resumable).await.expect("resumed job is live");
	assert_eq!(counted(&handle.wait().await?), (80, Some(saved.done)));
	wait_until("completed row", Duration::from_secs(10), || async {
		job_status(&library, resumable).await == Some(JobStatus::Completed)
	})
	.await;
	// The non-resumable job stays failed; resuming does not run it again.
	assert_eq!(
		job_status(&library, one_shot).await,
		Some(JobStatus::Failed)
	);
	core.shutdown().await?;
	Ok(())
}
