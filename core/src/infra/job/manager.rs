//! Job manager for scheduling and executing jobs
//! The job manager has its own database in the library directory, not the global library database.

use super::{
	context::CheckpointHandler,
	database::{self, JobDb},
	error::{JobError, JobResult},
	executor::{JobExecutor, JobExecutorState},
	handle::JobHandle,
	lifecycle::{Identity, Lifecycle, Outcome},
	logger::FileJobLogger,
	progress::Progress,
	registry::REGISTRY,
	traits::{DynJob, Job, JobHandler},
	types::{ActionContextInfo, ErasedJob, JobId, JobInfo, JobPriority, JobStatus},
};
use crate::infra::action::context::ActionContext;
#[cfg(feature = "wasm")]
use crate::infra::extension::WasmJob;
use crate::{
	context::CoreContext,
	infra::event::Event,
	library::{DeviceNames, Library},
};
use async_trait::async_trait;

use sea_orm::{ActiveModelTrait, ActiveValue::Set, EntityTrait};
use std::{collections::HashMap, future::Future, path::PathBuf, sync::Arc, time::Duration};
use tokio::sync::{Mutex, MutexGuard, RwLock};
use tracing::{debug, error, info, warn};
use uuid::Uuid;
use wing_task_system::{
	Task, TaskDispatcher, TaskHandle, TaskRemoteController, TaskStatus, TaskSystem, TaskSystemError,
};

/// The progress a listing shows for a job.
///
/// A job's last progress report comes before its final step, so a finished
/// indexer read 99% and a finished thumbnail job 0%. A completed job is done.
fn shown_progress(status: JobStatus, progress: f32) -> f32 {
	if status == JobStatus::Completed {
		1.0
	} else {
		progress
	}
}

/// Manages job execution for a library.
pub struct JobManager {
	db: Arc<JobDb>,
	dispatcher: Arc<TaskSystem<JobError>>,
	/// Never locked while someone waits for a job: a request takes its job out and lets go.
	live_jobs: Arc<LiveJobs>,
	/// Held from before the row of a new job is written, or an old one is read, until the job is
	/// in `live_jobs`. Whoever finds a row without a live job takes this first and looks again, so
	/// no job runs without its row, twice, or next to an equal one.
	///
	/// A job takes it too when it dispatches another one from its `run`. So nothing that waits for
	/// a job may happen while it is held: only writes to the job database, lookups, and handing the
	/// task to the queue of a worker.
	launches: Mutex<()>,
	context: Arc<CoreContext>,
	library_id: uuid::Uuid,
	/// Transfer jobs the last process left running, found by
	/// `reconcile_interrupted_jobs` and resumed by
	/// `resume_transfers_interrupted_by_restart` once cloud volumes are mounted.
	interrupted_transfers: std::sync::Mutex<Vec<JobId>>,
}

/// How long a shutdown waits for jobs to reach a point where they can pause.
const PAUSE_TIMEOUT: Duration = Duration::from_secs(30);
/// How long a shutdown waits after that until the workers are gone.
const STOP_TIMEOUT: Duration = Duration::from_secs(10);

/// Job types that continue by themselves after a restart or crash stopped
/// them. Other resumable jobs wait as paused until the user resumes them.
const AUTO_RESUME_AFTER_RESTART: &[&str] = &[
	"file_copy",
	"cloud_sync",
	"google_photos_upload",
	"google_photos_import",
	"redundancy_protect",
	"wingdrop_send",
];

type LiveJobs = RwLock<HashMap<JobId, Arc<LiveJob>>>;

/// A job that waits, runs or is paused in this process.
struct LiveJob {
	handle: JobHandle,
	life: Arc<Lifecycle>,
	task: TaskRemoteController,
	/// (name, dedup_key) identifies live work; a second dispatch of the same
	/// pair reuses this job instead of duplicating it.
	dedup_key: Option<String>,
	/// Location the job works on; see `Job::location_scope`.
	location_scope: Option<Uuid>,
	action_context: Option<ActionContext>,
}

impl LiveJob {
	async fn pause(self: Arc<Self>) -> JobResult<()> {
		to_the_end(async move { self.life.pause(&self.task).await }).await
	}

	async fn resume(self: Arc<Self>) -> JobResult<()> {
		to_the_end(async move { self.life.resume(&self.task).await }).await
	}

	/// See `Lifecycle::cancel`.
	async fn cancel(self: Arc<Self>) -> JobResult<Option<database::jobs::Model>> {
		to_the_end(async move { self.life.cancel(&self.task).await }).await
	}

	/// The part of its last progress that is done, from 0 to 1.
	fn progress(&self) -> f32 {
		self.life
			.latest_progress()
			.and_then(|progress| progress.as_percentage())
			.unwrap_or(0.0)
	}
}

/// Carries out a request also when whoever made it stops waiting. A client can close its
/// connection at any moment, and half a pause would leave a job that nobody can resume.
async fn to_the_end<T: Send + 'static>(
	request: impl Future<Output = JobResult<T>> + Send + 'static,
) -> JobResult<T> {
	tokio::spawn(request).await.map_err(JobError::task_system)?
}

/// Waits until the task of a job is over, in whatever way, and makes the last transition.
async fn supervise(
	job: Arc<LiveJob>,
	task: TaskHandle<JobError>,
	live_jobs: Arc<LiveJobs>,
	context: Arc<CoreContext>,
	library_id: Uuid,
) {
	let id = job.handle.id;
	let forget = async move {
		live_jobs.write().await.remove(&id);
	};
	let outcome = match task.await {
		Ok(TaskStatus::Done(_)) => Outcome::Completed,
		Ok(TaskStatus::Error(e)) => Outcome::Failed(e),
		Ok(TaskStatus::Canceled | TaskStatus::ForcedAbortion) => Outcome::Cancelled,
		Ok(TaskStatus::Shutdown(task)) => {
			// The task keeps the library open in memory, password included.
			drop(task);
			job.life.leave(forget).await;
			return;
		}
		Err(TaskSystemError::TaskJoin(_)) => {
			Outcome::Failed(JobError::ExecutionFailed("the job crashed".into()))
		}
		Err(e) => Outcome::Failed(JobError::task_system(e)),
	};
	let completed = matches!(outcome, Outcome::Completed);
	job.life.end(outcome, forget).await;

	if completed && job.life.emits() && job.life.persists() {
		let Some(library) = context.libraries().await.get_library(library_id).await else {
			return;
		};
		match library.recalculate_statistics().await {
			Ok(()) => debug!(job = %id, "Updated the library statistics after a job"),
			Err(e) => warn!(job = %id, "Failed to update the library statistics: {e}"),
		}
	}
}

/// A job on its way to the task system.
struct Launch {
	id: JobId,
	name: String,
	dedup_key: Option<String>,
	location_scope: Option<Uuid>,
	action_context: Option<ActionContext>,
	persists: bool,
	emits: bool,
	/// Whether it continues from its row.
	resumed: bool,
}

/// Whether the job of a stored row can continue. `None` for a job type that this build does
/// not know.
///
/// The registry holds the job types of the core. A job of an extension is stored under the
/// name that the extension gave it, and its row tells whether it can continue: at startup no
/// extension is loaded yet that could answer.
fn row_resumable(job_name: &str, state: &[u8]) -> Option<bool> {
	#[cfg(feature = "wasm")]
	if let Some(job) = WasmJob::from_row(job_name, state) {
		return Some(job.resumable);
	}
	#[cfg(not(feature = "wasm"))]
	let _ = state;
	REGISTRY.resumable(job_name)
}

/// Restores the job of a stored row. `names` are those of its library.
fn job_from_row(
	job_name: &str,
	state: &[u8],
	names: &DeviceNames,
) -> JobResult<Box<dyn ErasedJob>> {
	#[cfg(feature = "wasm")]
	if let Some(job) = WasmJob::from_row(job_name, state) {
		return Ok(Box::new(job));
	}
	names.read_saved(|| REGISTRY.deserialize_job(job_name, state))?
}

/// Job logs untouched for this long are deleted when the library opens. Every
/// job writes its own file and nothing removed them before.
const JOB_LOG_RETENTION: std::time::Duration = std::time::Duration::from_secs(7 * 24 * 60 * 60);

fn prune_job_logs(logs_dir: &std::path::Path) {
	let Ok(entries) = std::fs::read_dir(logs_dir) else {
		return;
	};
	let Some(cutoff) = std::time::SystemTime::now().checked_sub(JOB_LOG_RETENTION) else {
		return;
	};
	for entry in entries.flatten() {
		let path = entry.path();
		let stale = entry
			.metadata()
			.and_then(|metadata| metadata.modified())
			.is_ok_and(|modified| modified < cutoff);
		if stale && path.extension().is_some_and(|ext| ext == "log") {
			if let Err(e) = std::fs::remove_file(&path) {
				warn!("Failed to remove old job log {}: {}", path.display(), e);
			}
		}
	}
}

impl JobManager {
	/// Create a new job manager
	pub async fn new(
		data_dir: PathBuf,
		context: Arc<CoreContext>,
		library_id: uuid::Uuid,
	) -> JobResult<Self> {
		Self::new_with_password(data_dir, context, library_id, None).await
	}

	pub(crate) async fn new_with_password(
		data_dir: PathBuf,
		context: Arc<CoreContext>,
		library_id: uuid::Uuid,
		password: Option<&crate::infra::db::cipher::LibraryPassword>,
	) -> JobResult<Self> {
		// Initialize job database at library root
		let job_db_path = data_dir.join("jobs.db");
		let db = database::init_database_with_password(&job_db_path, password).await?;

		let logs_dir = data_dir.join("logs");
		tokio::task::spawn_blocking(move || prune_job_logs(&logs_dir));

		let db = Arc::new(JobDb::new(db));
		// The rows of older versions can hold gigabytes, and nobody waits for this.
		let finished = Arc::clone(&db);
		tokio::spawn(async move {
			match finished
				.prune_finished(crate::timestamp::Timestamp::now())
				.await
			{
				Ok(0) => {}
				Ok(removed) => info!("Forgot {removed} jobs that finished long ago"),
				Err(e) => warn!("Cannot remove old jobs: {e}"),
			}
		});

		// Create task system
		let dispatcher = TaskSystem::new();

		let manager = Self {
			db,
			dispatcher: Arc::new(dispatcher),
			live_jobs: Arc::default(),
			launches: Mutex::new(()),
			context,
			library_id,
			interrupted_transfers: std::sync::Mutex::new(Vec::new()),
		};

		Ok(manager)
	}

	/// Initialize job manager (without resuming jobs)
	pub async fn initialize(&self) -> JobResult<()> {
		info!("Job manager initialized for library {}", self.library_id);
		Ok(())
	}

	/// Resume interrupted jobs - should be called after library is fully loaded
	pub async fn resume_interrupted_jobs_after_load(&self) -> JobResult<()> {
		info!("Resuming interrupted jobs for library {}", self.library_id);
		if let Err(e) = self.resume_interrupted_jobs().await {
			error!("Failed to resume interrupted jobs: {}", e);
		}
		Ok(())
	}

	/// Settles job rows a previous process left running or queued.
	///
	/// Rows still marked running made the UI show them as active forever.
	/// Resumable jobs become paused, so the user can resume them, and the rest
	/// are recorded as failed. Transfers in `AUTO_RESUME_AFTER_RESTART` that
	/// were running (not paused by the user) are remembered for
	/// `resume_transfers_interrupted_by_restart`.
	pub async fn reconcile_interrupted_jobs(&self) -> JobResult<()> {
		use sea_orm::{ColumnTrait, QueryFilter};
		// Paused rows are included: shutdown pauses every running job, and a
		// paused job that cannot resume would otherwise stay paused for good.
		let stale = database::jobs::Entity::find()
			.filter(database::jobs::Column::Status.is_in([
				JobStatus::Running.to_string(),
				JobStatus::Queued.to_string(),
				JobStatus::Paused.to_string(),
			]))
			.all(self.db.conn())
			.await?;
		let mut names = None;
		for record in stale {
			let Ok(job_id) = record.id.parse::<Uuid>().map(JobId) else {
				continue;
			};
			if record.name == "file_copy" {
				if let Some(status) =
					crate::ops::files::copy::verified::interrupted(self.db.conn(), job_id).await?
				{
					if status == JobStatus::Completed {
						self.db.update_status(job_id, status).await?;
					} else {
						self.db
							.mark_failed(
								job_id,
								"Interrupted copy needs review. No writes were repeated.",
							)
							.await?;
					}
					continue;
				}
			}
			let resumable = row_resumable(&record.name, &record.state);
			if resumable == Some(true) {
				// Now and not when somebody resumes it: after another change of the names, the
				// address can have one meaning again, and it can be the wrong one.
				let known = match names.take() {
					Some(known) => known,
					None => DeviceNames::of_library(&self.context, Some(self.library_id)).await?,
				};
				let read = job_from_row(&record.name, &record.state, &known);
				names = Some(known);
				if let Err(ambiguous @ JobError::AmbiguousDevice(_)) = read {
					self.mark_unresumed(job_id, &ambiguous.to_string()).await;
					continue;
				}
			}
			match resumable {
				Some(true) if record.status == JobStatus::Paused.to_string() => {}
				Some(true) => {
					if AUTO_RESUME_AFTER_RESTART.contains(&record.name.as_str()) {
						self.interrupted_transfers
							.lock()
							.unwrap_or_else(|e| e.into_inner())
							.push(job_id);
					}
					info!(job = %job_id, name = %record.name, "Interrupted job left paused");
					if let Err(e) = self.db.update_status(job_id, JobStatus::Paused).await {
						error!(job = %job_id, %e, "could not pause interrupted job, row left stale");
					}
				}
				Some(false) => {
					self.mark_unresumed(job_id, "interrupted by restart; not resumable")
						.await
				}
				None => {
					self.mark_unresumed(
						job_id,
						&format!("job type '{}' unknown to this build", record.name),
					)
					.await
				}
			}
		}
		Ok(())
	}

	/// Resumes the transfers a restart or crash stopped in the middle.
	///
	/// Call it after cloud volumes are mounted, so a copy to Drive or OneDrive
	/// finds its volume. A job the user paused before the restart stays paused.
	pub async fn resume_transfers_interrupted_by_restart(&self) {
		let jobs = std::mem::take(
			&mut *self
				.interrupted_transfers
				.lock()
				.unwrap_or_else(|e| e.into_inner()),
		);
		for job_id in jobs {
			match self.resume_job(job_id).await {
				Ok(()) => info!(job = %job_id, "Resumed transfer interrupted by restart"),
				Err(e) => warn!(job = %job_id, %e, "Could not resume interrupted transfer"),
			}
		}
	}

	/// Dispatch a job for execution
	pub async fn dispatch<J>(&self, job: J) -> JobResult<JobHandle>
	where
		J: Job + JobHandler + DynJob,
	{
		self.dispatch_with_priority(job, JobPriority::NORMAL, None)
			.await
	}

	/// Dispatch a job by name and parameters (useful for APIs)
	pub async fn dispatch_by_name(
		&self,
		job_name: &str,
		params: serde_json::Value,
	) -> JobResult<JobHandle> {
		self.dispatch_by_name_with_priority(job_name, params, JobPriority::NORMAL)
			.await
	}

	/// Dispatch a job by name with specific priority
	pub async fn dispatch_by_name_with_priority(
		&self,
		job_name: &str,
		params: serde_json::Value,
		priority: JobPriority,
	) -> JobResult<JobHandle> {
		// Try core job registry first
		if REGISTRY.has_job(job_name) {
			// Create job instance from core registry
			let erased_job = REGISTRY.create_job(job_name, params)?;
			return self
				.dispatch_erased_job(job_name, erased_job, priority, None)
				.await;
		}

		// Check if it's an extension job (contains colon)
		#[cfg(feature = "wasm")]
		if job_name.contains(':') {
			// Try extension job registry
			if let Some(plugin_manager) = self.context.get_plugin_manager().await {
				let job_registry = plugin_manager.read().await.job_registry();

				if job_registry.has_job(job_name) {
					// Extract state JSON from params
					let state_json = serde_json::to_string(&params).map_err(|e| {
						JobError::serialization(format!("Failed to serialize params: {}", e))
					})?;

					// Create WasmJob from registry
					let wasm_job = job_registry
						.create_wasm_job(job_name, state_json)
						.map_err(|e| JobError::NotFound(e))?;

					// Box as ErasedJob and dispatch with the extension job name
					let erased_job = Box::new(wasm_job) as Box<dyn ErasedJob>;
					return self
						.dispatch_erased_job(job_name, erased_job, priority, None)
						.await;
				}
			}
		}

		// Job not found in either registry
		Err(JobError::NotFound(format!(
			"Job type '{}' not registered",
			job_name
		)))
	}

	/// Settings for a job's log file, or `None` when it must not have one.
	///
	/// The file is plain text next to the job database and names the files a job
	/// works on. A protected library encrypts those names, and its own job
	/// history keeps errors and results, so its jobs write no log file.
	fn file_logging(&self, library: &Library) -> Option<crate::config::JobLoggingConfig> {
		if library.is_protected() {
			return None;
		}
		Some(self.context.job_logging()).filter(|config| config.enabled)
	}

	/// Dispatches a job whose type is known by name only.
	async fn dispatch_erased_job(
		&self,
		job_name: &str,
		job: Box<dyn ErasedJob>,
		priority: JobPriority,
		action_context: Option<ActionContext>,
	) -> JobResult<JobHandle> {
		let launch = Launch {
			id: JobId::new(),
			name: job_name.to_string(),
			dedup_key: None,
			location_scope: job.location_scope(),
			action_context,
			persists: job.should_persist(),
			emits: job.should_emit_events(),
			resumed: false,
		};
		let state = launch.persists.then(|| job.serialize_state()).transpose()?;
		let launching = self.launches.lock().await;
		if let Some(state) = state {
			self.insert_row(&launching, &launch, state, priority)
				.await?;
		}
		self.launch(&launching, launch, |state| job.create_executor(state))
			.await
	}

	async fn insert_row(
		&self,
		_launching: &MutexGuard<'_, ()>,
		job: &Launch,
		state: Vec<u8>,
		priority: JobPriority,
	) -> JobResult<()> {
		let action_context = job
			.action_context
			.as_ref()
			.map(rmp_serde::to_vec)
			.transpose()
			.map_err(JobError::serialization)?;
		database::jobs::ActiveModel {
			id: Set(job.id.to_string()),
			name: Set(job.name.clone()),
			state: Set(state),
			status: Set(JobStatus::Queued.to_string()),
			priority: Set(priority.0),
			progress_type: Set(None),
			progress_data: Set(None),
			parent_job_id: Set(None),
			created_at: Set(crate::timestamp::Timestamp::now()),
			started_at: Set(None),
			completed_at: Set(None),
			paused_at: Set(None),
			error_message: Set(None),
			warnings: Set(None),
			non_critical_errors: Set(None),
			metrics: Set(None),
			action_context: Set(action_context),
			action_type: Set(job
				.action_context
				.as_ref()
				.map(|context| context.action_type.clone())),
		}
		.insert(self.db.conn())
		.await?;
		Ok(())
	}

	fn device_id(&self) -> Uuid {
		self.context
			.device_manager
			.device_id()
			.unwrap_or_else(|_| Uuid::nil())
	}

	fn open_log(&self, library: &Library, job: &Launch) -> Option<Arc<FileJobLogger>> {
		let config = self
			.file_logging(library)
			.filter(|config| job.persists || config.log_ephemeral_jobs)?;
		let path = library.job_logs_dir().join(format!("{}.log", job.id));
		match FileJobLogger::new(job.id, path, config) {
			Ok(log) => Some(Arc::new(log)),
			Err(e) => {
				error!(job = %job.id, "Failed to open the job log: {e}");
				None
			}
		}
	}

	/// Puts a job into the task system, new or resumed. The only way for a job to become live,
	/// so that all of them have a log, report alike and end in `supervise`.
	async fn launch(
		&self,
		_launching: &MutexGuard<'_, ()>,
		job: Launch,
		task: impl FnOnce(JobExecutorState) -> Box<dyn Task<JobError>> + Send,
	) -> JobResult<JobHandle> {
		let library = self
			.context
			.libraries()
			.await
			.get_library(self.library_id)
			.await
			.ok_or_else(|| {
				JobError::invalid_state(format!("Library {} not found", self.library_id))
			})?;
		info!(
			job = %job.id,
			name = %job.name,
			action = job.action_context.as_ref().map(|context| context.action_type.as_str()),
			persists = job.persists,
			resumed = job.resumed,
			"Dispatching job"
		);

		let (life, handle, progress_tx) = Lifecycle::new(
			Identity {
				id: job.id,
				name: job.name.clone(),
				device_id: self.device_id(),
				persists: job.persists,
				emits: job.emits,
			},
			self.db.clone(),
			self.context.events.clone(),
			self.open_log(&library, &job),
		);
		self.context
			.job_owners
			.record(job.id, library.sharing_gate());
		if job.resumed {
			life.report_resume();
		} else {
			life.report_queued();
		}

		let task = task(JobExecutorState {
			job_id: job.id,
			job_name: job.name,
			life: Arc::clone(&life),
			library,
			progress_tx,
			checkpoint_handler: Arc::new(DbCheckpointHandler {
				db: self.db.clone(),
			}),
			networking: self.context.get_networking().await,
			volume_manager: Some(self.context.volume_manager.clone()),
		});
		let task = self
			.dispatcher
			.get_dispatcher()
			.dispatch_boxed(task)
			.await
			.map_err(JobError::task_system)?;

		let live = Arc::new(LiveJob {
			handle: handle.clone(),
			life,
			task: task.remote_controller(),
			dedup_key: job.dedup_key,
			location_scope: job.location_scope,
			action_context: job.action_context,
		});
		self.live_jobs
			.write()
			.await
			.insert(job.id, Arc::clone(&live));
		// Started last: it takes the job out of the list again.
		tokio::spawn(supervise(
			live,
			task,
			Arc::clone(&self.live_jobs),
			self.context.clone(),
			self.library_id,
		));
		Ok(handle)
	}

	/// Dispatch a job with specific priority and optional action context
	pub async fn dispatch_with_priority<J>(
		&self,
		job: J,
		priority: JobPriority,
		action_context: Option<ActionContext>,
	) -> JobResult<JobHandle>
	where
		J: Job + JobHandler + DynJob,
	{
		let dedup_key = job.dedup_key();
		let state = job
			.should_persist()
			.then(|| rmp_serde::to_vec(&job))
			.transpose()
			.map_err(JobError::serialization)?;
		let launching = self.launches.lock().await;
		// The same work dispatched twice is one job. Checked against live
		// jobs before anything is persisted, so a re-track cannot stack a
		// second indexer over a walk already running.
		if let Some(key) = dedup_key.as_deref() {
			for existing in self.live_jobs().await {
				if existing.handle.job_name == J::NAME
					&& existing.dedup_key.as_deref() == Some(key)
					&& !existing.handle.status().is_terminal()
				{
					info!(
						job = %existing.handle.id,
						name = J::NAME,
						key,
						"dispatch deduplicated onto the live job"
					);
					return Ok(existing.handle.clone());
				}
			}
		}

		let launch = Launch {
			id: JobId::new(),
			name: J::NAME.to_string(),
			dedup_key,
			location_scope: job.location_scope(),
			action_context,
			persists: job.should_persist(),
			emits: job.should_emit_events(),
			resumed: false,
		};
		if let Some(state) = state {
			self.insert_row(&launching, &launch, state, priority)
				.await?;
		}
		self.launch(&launching, launch, |state| {
			Box::new(JobExecutor::new(job, state))
		})
		.await
	}

	async fn live_jobs(&self) -> Vec<Arc<LiveJob>> {
		self.live_jobs.read().await.values().cloned().collect()
	}

	async fn live_job(&self, id: JobId) -> Option<Arc<LiveJob>> {
		self.live_jobs.read().await.get(&id).cloned()
	}

	/// Get a handle to a running job
	pub async fn get_job(&self, id: JobId) -> Option<JobHandle> {
		self.live_job(id).await.map(|job| job.handle.clone())
	}

	/// List all available job types
	pub fn list_job_types(&self) -> Vec<&'static str> {
		REGISTRY.job_names()
	}

	/// Get schema for a job type
	pub fn get_job_schema(&self, job_name: &str) -> Option<super::types::JobSchema> {
		REGISTRY.get_schema(job_name)
	}

	/// Get read-only access to the job database for queries
	pub fn database(&self) -> &super::database::JobDb {
		&self.db
	}

	/// List currently running jobs from memory (for live monitoring)
	pub async fn list_running_jobs(&self) -> Vec<JobInfo> {
		let device_id = self.device_id();
		let mut job_infos = Vec::new();

		for job in self.live_jobs().await {
			let status = job.handle.status();

			// Only include active jobs (running or paused) that should emit events
			// Background jobs (run_in_background=true) have should_emit_events=false
			if status.is_active() && job.life.emits() {
				// Create JobInfo from in-memory state
				job_infos.push(JobInfo {
					id: job.handle.id.0,
					name: format!("Job {}", job.handle.id), // Use job ID as name for now
					device_id,
					status,
					progress: shown_progress(status, job.progress()),
					created_at: crate::timestamp::Timestamp::now(), // Running jobs use current time as fallback
					started_at: Some(crate::timestamp::Timestamp::now()), // Running jobs have started
					completed_at: None,
					error_message: None,
					parent_job_id: None,
					action_type: None,
					action_context: None,
				});
			}
		}

		job_infos
	}

	/// List all jobs with a specific status (unified query)
	pub async fn list_jobs(&self, status: Option<JobStatus>) -> JobResult<Vec<JobInfo>> {
		use sea_orm::QueryFilter;

		let device_id = self.device_id();

		// First, get running jobs from memory for accurate real-time status
		let mut all_jobs = Vec::new();

		// Collect job IDs that are in memory
		let mut in_memory_ids = std::collections::HashSet::new();

		for job in self.live_jobs().await {
			let job_id = job.handle.id;
			let current_status = job.handle.status();

			in_memory_ids.insert(job_id.0.to_string());

			// Silent jobs (ephemeral browsing, background reindex) never emit a
			// completion event, so a client that lists one can never clear it.
			if !job.life.emits() {
				continue;
			}

			// Check if status matches filter
			if let Some(filter_status) = status {
				if current_status != filter_status {
					continue;
				}
			}

			// Get job data from in-memory struct (for non-persisted jobs) or database
			let (job_name, action_type, action_context) = if let Some(ctx) = &job.action_context {
				// Use in-memory action_context (for ephemeral volume jobs)
				let action_context_info = ActionContextInfo {
					action_type: ctx.action_type.clone(),
					initiated_at: ctx.initiated_at,
					initiated_by: ctx.initiated_by.clone(),
					action_input: ctx.action_input.clone().into(),
					context: ctx.context.clone().into(),
				};
				(
					job.handle.job_name.clone(),
					Some(ctx.action_type.clone()),
					Some(action_context_info),
				)
			} else {
				// Fall back to database query for persisted jobs
				match database::jobs::Entity::find_by_id(job_id.0.to_string())
					.into_partial_model::<database::jobs::ListRow>()
					.one(self.db.conn())
					.await?
				{
					Some(db_job) => {
						let action_context = if let Some(context_data) = &db_job.action_context {
							match rmp_serde::from_slice::<
								crate::infra::action::context::ActionContext,
							>(context_data)
							{
								Ok(ctx) => Some(ActionContextInfo {
									action_type: ctx.action_type.clone(),
									initiated_at: ctx.initiated_at,
									initiated_by: ctx.initiated_by.clone(),
									action_input: ctx.action_input.into(),
									context: ctx.context.into(),
								}),
								Err(_) => None,
							}
						} else {
							None
						};
						(db_job.name, db_job.action_type, action_context)
					}
					None => (job.handle.job_name.clone(), None, None),
				}
			};

			all_jobs.push(JobInfo {
				id: job_id.0,
				name: job_name,
				device_id,
				status: current_status,
				progress: shown_progress(current_status, job.progress()),
				created_at: crate::timestamp::Timestamp::now(), // Running jobs use current time as fallback
				started_at: Some(crate::timestamp::Timestamp::now()), // Running jobs have started
				completed_at: None,
				error_message: None,
				parent_job_id: None,
				action_type,
				action_context,
			});
		}

		// Now query database for jobs not in memory
		let mut query = database::jobs::Entity::find();

		if let Some(status) = status {
			use sea_orm::ColumnTrait;
			query = query.filter(database::jobs::Column::Status.eq(status.to_string()));
		}

		let db_jobs = query
			.into_partial_model::<database::jobs::ListRow>()
			.all(self.db.conn())
			.await?;

		// Add database jobs that aren't in memory
		for j in db_jobs {
			// Skip if already in memory (memory takes precedence)
			if in_memory_ids.contains(&j.id) {
				continue;
			}

			let id = match j.id.parse::<Uuid>() {
				Ok(id) => id,
				Err(_) => continue,
			};

			let status = match j.status.as_str() {
				"queued" => JobStatus::Queued,
				"running" => JobStatus::Running,
				"paused" => JobStatus::Paused,
				"completed" => JobStatus::Completed,
				"failed" => JobStatus::Failed,
				"cancelled" => JobStatus::Cancelled,
				_ => continue,
			};

			// Parse progress from database
			let progress = if let Some(progress_data) = &j.progress_data {
				rmp_serde::from_slice::<Progress>(progress_data)
					.ok()
					.and_then(|p| p.as_percentage())
					.unwrap_or(0.0)
			} else {
				0.0
			};

			// Parse action context from database
			let action_context = if let Some(context_data) = &j.action_context {
				match rmp_serde::from_slice::<crate::infra::action::context::ActionContext>(
					context_data,
				) {
					Ok(ctx) => Some(ActionContextInfo {
						action_type: ctx.action_type.clone(),
						initiated_at: ctx.initiated_at,
						initiated_by: ctx.initiated_by.clone(),
						action_input: ctx.action_input.into(),
						context: ctx.context.into(),
					}),
					Err(_) => None,
				}
			} else {
				None
			};

			all_jobs.push(JobInfo {
				id,
				name: j.name,
				device_id,
				status,
				progress: shown_progress(status, progress),
				created_at: j.created_at,
				started_at: j.started_at,
				completed_at: j.completed_at,
				error_message: j.error_message,
				parent_job_id: j.parent_job_id.and_then(|s| s.parse::<Uuid>().ok()),
				action_type: j.action_type,
				action_context,
			});
		}

		Ok(all_jobs)
	}

	/// Get detailed information about a specific job
	pub async fn get_job_info(&self, id: Uuid) -> JobResult<Option<JobInfo>> {
		let device_id = self.device_id();

		if let Some(live) = self.live_job(JobId(id)).await {
			let status = live.handle.status();

			// For running jobs, we also need the job name from database
			let job_name = match database::jobs::Entity::find_by_id(id.to_string())
				.into_partial_model::<database::jobs::ListRow>()
				.one(self.db.conn())
				.await?
			{
				Some(db_job) => db_job.name,
				None => format!("Job {}", id), // Fallback if not in DB
			};

			return Ok(Some(JobInfo {
				id,
				name: job_name,
				device_id,
				status,
				progress: shown_progress(status, live.progress()),
				created_at: crate::timestamp::Timestamp::now(), // Running jobs use current time as fallback
				started_at: Some(crate::timestamp::Timestamp::now()), // Running jobs have started
				completed_at: None,                             // Running jobs aren't completed yet
				error_message: None,
				parent_job_id: None, // TODO: Get from DB if needed
				action_type: None,
				action_context: None,
			}));
		}

		let job = database::jobs::Entity::find_by_id(id.to_string())
			.into_partial_model::<database::jobs::ListRow>()
			.one(self.db.conn())
			.await?;

		Ok(job.and_then(|j| {
			let id = j.id.parse::<Uuid>().ok()?;
			let status = match j.status.as_str() {
				"queued" => JobStatus::Queued,
				"running" => JobStatus::Running,
				"paused" => JobStatus::Paused,
				"completed" => JobStatus::Completed,
				"failed" => JobStatus::Failed,
				"cancelled" => JobStatus::Cancelled,
				_ => return None,
			};

			let progress = if let Some(progress_data) = &j.progress_data {
				rmp_serde::from_slice::<Progress>(progress_data)
					.ok()
					.and_then(|p| p.as_percentage())
					.unwrap_or(0.0)
			} else {
				0.0
			};

			Some(JobInfo {
				id,
				name: j.name,
				device_id,
				status,
				progress: shown_progress(status, progress),
				created_at: j.created_at,
				started_at: j.started_at,
				completed_at: j.completed_at,
				error_message: j.error_message,
				parent_job_id: j.parent_job_id.and_then(|s| s.parse::<Uuid>().ok()),
				action_type: j.action_type,
				action_context: None, // TODO: Parse action context from j.action_context
			})
		}))
	}

	/// Resume interrupted jobs from the last run
	/// Reconcile every job row left over from the previous process.
	///
	/// The contract: after this returns, a row that says Running has a live
	/// task behind it, and everything else says what actually happened to it.
	/// A resumable job resumes; anything that cannot (unknown type, not
	/// resumable, corrupt state, failed dispatch) is marked failed with the
	/// reason, never left claiming to run. Queued rows are included, since a
	/// queue does not survive the process that held it.
	async fn resume_interrupted_jobs(&self) -> JobResult<()> {
		info!(
			library = %self.library_id,
			"Reconciling job rows left over from the previous process"
		);

		use sea_orm::{ColumnTrait, QueryFilter};
		let interrupted = database::jobs::Entity::find()
			.filter(database::jobs::Column::Status.is_in([
				JobStatus::Running.to_string(),
				JobStatus::Paused.to_string(),
				JobStatus::Queued.to_string(),
			]))
			.all(self.db.conn())
			.await?;

		if !interrupted.is_empty() {
			info!("{} interrupted job rows to reconcile", interrupted.len());
		}
		for row in interrupted {
			let Ok(job_id) = row.id.parse::<Uuid>().map(JobId) else {
				continue;
			};
			let launching = self.launches.lock().await;
			if self.live_job(job_id).await.is_some() {
				continue;
			}
			match row_resumable(&row.name, &row.state) {
				None => {
					self.mark_unresumed(
						job_id,
						&format!("job type '{}' unknown to this build", row.name),
					)
					.await;
					continue;
				}
				Some(false) => {
					self.mark_unresumed(job_id, "interrupted by restart; not resumable")
						.await;
					continue;
				}
				Some(true) => {}
			}
			if let Err(e) = self.launch_row(&launching, job_id, row).await {
				self.mark_unresumed(job_id, &format!("interrupted by restart; {e}"))
					.await;
			}
		}

		Ok(())
	}

	/// Lets a stored job continue in this process.
	async fn launch_row(
		&self,
		launching: &MutexGuard<'_, ()>,
		id: JobId,
		row: database::jobs::Model,
	) -> JobResult<()> {
		let names = DeviceNames::of_library(&self.context, Some(self.library_id)).await?;
		let job = job_from_row(&row.name, &row.state, &names)?;
		debug!(job = %id, bytes = row.state.len(), "Loaded the state of a stored job");
		self.db.record_resume(id).await?;
		let launch = Launch {
			id,
			name: row.name,
			dedup_key: None,
			location_scope: job.location_scope(),
			action_context: row
				.action_context
				.and_then(|context| rmp_serde::from_slice(&context).ok()),
			persists: true,
			// Only jobs that clients hear of have a row.
			emits: true,
			resumed: true,
		};
		let launched = self
			.launch(launching, launch, |state| job.create_executor(state))
			.await;
		if launched.is_err() {
			self.db.update_status(id, JobStatus::Paused).await?;
		}
		launched.map(drop)
	}

	/// Close the book on a row the process cannot continue. Failed with a
	/// reason is the honest state: the work did not finish, nothing is doing
	/// it, and re-dispatching it is the caller's decision to make.
	async fn mark_unresumed(&self, job_id: JobId, reason: &str) {
		warn!(job = %job_id, reason, "job could not be resumed");
		if let Err(e) = self.db.mark_failed(job_id, reason).await {
			error!(job = %job_id, %e, "could not record the failure, row left stale");
		}
	}

	/// Pauses a live job and returns when it has stopped, which takes as long as the job needs
	/// to reach its next check for an interruption.
	///
	/// A new job is paused without having run. A job that ends before its next check is not
	/// paused, and this returns an error.
	pub async fn pause_job(&self, job_id: JobId) -> JobResult<()> {
		match self.live_job(job_id).await {
			Some(job) => job.pause().await,
			None => Err(JobError::NotFound(format!("Job {job_id} not found"))),
		}
	}

	/// Cancels a job and deletes its row. Returns when nothing of the job runs any more.
	///
	/// Works on live jobs and on rows that a previous process left. A job that has completed or
	/// failed keeps its row, also when it did so while the cancel was on its way, and this
	/// returns an error.
	pub async fn cancel_job(&self, job_id: JobId) -> JobResult<()> {
		let mut job = self.live_job(job_id).await;
		if job.is_none() {
			let launching = self.launches.lock().await;
			// Someone can have resumed it meanwhile.
			job = self.live_job(job_id).await;
			if job.is_none() {
				let row = self.cancel_row(job_id).await?;
				drop(launching);
				self.clean_up(&row).await;
				return Ok(());
			}
		}
		let Some(job) = job else { return Ok(()) };

		if let Some(row) = job.cancel().await? {
			self.clean_up(&row).await;
		}
		Ok(())
	}

	/// Does what a cancelled job would have done itself, had anything of it been running. A pause
	/// keeps what a resume needs, for example a part of the files on another device. A job that
	/// never ran has left nothing.
	async fn clean_up(&self, row: &database::jobs::Model) {
		use crate::ops::{files::copy::FileCopyJob, network::WingdropSendJob};

		if row.started_at.is_none() {
			return;
		}
		if row.name == WingdropSendJob::NAME {
			WingdropSendJob::cancel_paused(&self.context, &row.state);
		} else if row.name == FileCopyJob::NAME {
			let library = self.context.libraries().await;
			let library = library.get_library(self.library_id).await;
			if let (Some(library), Ok(id)) = (library, uuid::Uuid::parse_str(&row.id)) {
				FileCopyJob::cancel_paused(&library, JobId(id), &row.state).await;
			}
		}
	}

	/// Cancels a job that no live job stands for, and returns the row that it had.
	async fn cancel_row(&self, job_id: JobId) -> JobResult<database::jobs::Model> {
		let row = self
			.db
			.get_job(job_id)
			.await?
			.ok_or_else(|| JobError::NotFound(format!("Job {job_id} not found")))?;
		if row
			.status
			.parse::<JobStatus>()
			.is_ok_and(|status| status.is_terminal())
		{
			return Err(JobError::invalid_state(format!(
				"Cannot cancel a job that is {}",
				row.status
			)));
		}
		self.db.delete_job(job_id).await?;
		info!(job = %job_id, name = %row.name, "Cancelled a job that was not running");
		self.context.events.emit(Event::JobCancelled {
			job_id: job_id.to_string(),
			job_type: row.name.clone(),
			device_id: self.device_id(),
		});
		Ok(row)
	}

	pub(crate) async fn has_active_indexer(&self, id: Uuid) -> bool {
		self.live_jobs().await.iter().any(|job| {
			job.location_scope == Some(id)
				&& job.handle.job_name == "indexer"
				&& !job.handle.status().is_terminal()
		})
	}

	/// Cancel the live jobs that work on a location.
	///
	/// Called before the location is removed, so its walk and thumbnail
	/// batches stop instead of writing rows for entries that are gone.
	/// Returns how many jobs were cancelled.
	pub async fn cancel_location_jobs(&self, location_id: Uuid) -> usize {
		let mut cancelled = 0;
		for job in self.live_jobs().await {
			if job.location_scope != Some(location_id) || job.handle.status().is_terminal() {
				continue;
			}
			let job_id = job.handle.id;
			match self.cancel_job(job_id).await {
				Ok(()) => cancelled += 1,
				Err(e) => warn!(
					"Failed to cancel job {} of location {}: {}",
					job_id, location_id, e
				),
			}
		}
		cancelled
	}

	/// Refuses to resume a job whose extension is not loaded. The job would fail at once and
	/// lose its checkpoint; refused, it stays paused until the extension is back.
	#[cfg(feature = "wasm")]
	async fn require_extension(&self, job_name: &str) -> JobResult<()> {
		let Some(extension) = WasmJob::extension_of(job_name) else {
			return Ok(());
		};
		if let Some(plugin_manager) = self.context.get_plugin_manager().await {
			if plugin_manager.read().await.is_loaded(extension).await {
				return Ok(());
			}
		}
		Err(JobError::invalid_state(format!(
			"Load the extension '{extension}' before you resume this job"
		)))
	}

	/// Resumes a paused job. It is new again and runs when a worker takes it.
	///
	/// A pause that is under way is waited for. A job that this process did not run continues
	/// from its row.
	pub async fn resume_job(&self, job_id: JobId) -> JobResult<()> {
		if let Some(job) = self.live_job(job_id).await {
			return self.resume_live(job).await;
		}
		let launching = self.launches.lock().await;
		// Someone else can have resumed it meanwhile.
		if let Some(job) = self.live_job(job_id).await {
			drop(launching);
			return self.resume_live(job).await;
		}
		let row = self
			.db
			.get_job(job_id)
			.await?
			.ok_or_else(|| JobError::NotFound(format!("Job {job_id} not found")))?;
		if row.status != JobStatus::Paused.to_string() {
			return Err(JobError::invalid_state(format!(
				"Cannot resume a job that is {}",
				row.status
			)));
		}
		#[cfg(feature = "wasm")]
		self.require_extension(&row.name).await?;
		let job_type = row.name.clone();
		let result = self.launch_row(&launching, job_id, row).await;
		if let Err(error @ JobError::AmbiguousDevice(_)) = &result {
			let error = error.to_string();
			self.mark_unresumed(job_id, &error).await;
			self.context.events.emit(Event::JobFailed {
				job_id: job_id.to_string(),
				job_type,
				device_id: crate::device::get_current_device_id(),
				error,
			});
		}
		result
	}

	async fn resume_live(&self, job: Arc<LiveJob>) -> JobResult<()> {
		#[cfg(feature = "wasm")]
		self.require_extension(&job.handle.job_name).await?;
		job.resume().await
	}

	/// Pauses every job, stops the workers and closes the job database.
	///
	/// A job that does not pause in time is left as it is. Its row says that it runs, so the
	/// next start treats it like one that a crash stopped.
	pub async fn shutdown(&self) -> JobResult<()> {
		info!("Shutting down job manager");

		// All at once, new jobs included: the workers that become free would start them.
		let jobs = self.live_jobs().await;
		info!("Pausing {} jobs before shutdown", jobs.len());
		let paused = futures::future::join_all(jobs.into_iter().map(|job| async move {
			let (id, name) = (job.handle.id, job.handle.job_name.clone());
			match tokio::time::timeout(PAUSE_TIMEOUT, job.pause()).await {
				Ok(Ok(())) => Some((id, name)),
				Ok(Err(e)) => {
					debug!(job = %id, "Nothing to pause for the shutdown: {e}");
					None
				}
				Err(_) => {
					warn!(job = %id, name, "A job did not stop within {PAUSE_TIMEOUT:?}");
					None
				}
			}
		}))
		.await;
		let paused_for_shutdown = paused
			.into_iter()
			.flatten()
			.filter(|(_, name)| AUTO_RESUME_AFTER_RESTART.contains(&name.as_str()))
			.map(|(id, _)| id);

		// The workers give the paused tasks back, and the supervisors record how the last jobs
		// ended before the database closes.
		let jobs = self.live_jobs().await;
		let stopped = async {
			self.dispatcher.shutdown().await;
			futures::future::join_all(jobs.iter().map(|job| job.life.ended())).await;
		};
		if tokio::time::timeout(STOP_TIMEOUT, stopped).await.is_err() {
			warn!("Timed out waiting for task workers to stop");
		}
		// A resume reads the job from the database.
		self.live_jobs.write().await.clear();

		// The shutdown paused these transfers, not the user: mark them running again
		// so the next start resumes them, like after a crash. Other jobs stay paused.
		for job_id in paused_for_shutdown {
			if let Err(e) = self.db.update_status(job_id, JobStatus::Running).await {
				warn!(job = %job_id, %e, "Could not mark job as interrupted by shutdown");
			}
		}

		// Close database connection properly
		info!("Closing job database connection");

		// First, checkpoint the WAL file to merge it back into the main database
		use sea_orm::{ConnectionTrait, Statement};
		if let Err(e) = self
			.db
			.conn()
			.execute_raw(Statement::from_string(
				sea_orm::DatabaseBackend::Sqlite,
				"PRAGMA wal_checkpoint(TRUNCATE)",
			))
			.await
		{
			warn!("Failed to checkpoint job database WAL file: {}", e);
		} else {
			info!("Job database WAL file checkpointed successfully");
		}

		if let Err(e) = crate::infra::db::close_with_timeout(self.db.conn().clone()).await {
			warn!("Failed to close job database connection: {}", e);
		} else {
			info!("Job database connection closed successfully");
		}

		Ok(())
	}
}

/// Checkpoint handler that uses the job database
struct DbCheckpointHandler {
	db: Arc<JobDb>,
}

#[async_trait]
impl CheckpointHandler for DbCheckpointHandler {
	async fn save_checkpoint(&self, job_id: JobId, data: Option<Vec<u8>>) -> JobResult<()> {
		use database::checkpoint;

		let checkpoint = checkpoint::ActiveModel {
			job_id: Set(job_id.to_string()),
			checkpoint_data: Set(data.unwrap_or_default()),
			created_at: Set(crate::timestamp::Timestamp::now()),
		};

		// Insert or update
		match checkpoint.clone().insert(self.db.conn()).await {
			Ok(model) => model,
			Err(_) => checkpoint.update(self.db.conn()).await?,
		};

		Ok(())
	}

	async fn load_checkpoint(&self, job_id: JobId) -> JobResult<Option<Vec<u8>>> {
		use database::checkpoint;

		let checkpoint = checkpoint::Entity::find_by_id(job_id.to_string())
			.one(self.db.conn())
			.await?;

		Ok(checkpoint.map(|c| c.checkpoint_data))
	}

	async fn delete_checkpoint(&self, job_id: JobId) -> JobResult<()> {
		self.db.delete_checkpoint(job_id).await
	}
}

#[cfg(test)]
mod shown_progress_tests {
	use super::*;

	#[test]
	fn a_completed_job_shows_all_of_its_progress() {
		assert_eq!(shown_progress(JobStatus::Completed, 0.0), 1.0);
		assert_eq!(shown_progress(JobStatus::Completed, 0.99), 1.0);
		assert_eq!(shown_progress(JobStatus::Running, 0.4), 0.4);
		assert_eq!(shown_progress(JobStatus::Failed, 0.4), 0.4);
	}
}
