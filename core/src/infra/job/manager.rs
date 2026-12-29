//! Job manager for scheduling and executing jobs
//! The job manager has its own database in the library directory, not the global library database.

use super::{
	context::CheckpointHandler,
	database::{self, JobDb},
	error::{JobError, JobResult},
	executor::JobExecutor,
	handle::JobHandle,
	output::JobOutput,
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
	infra::event::{Event, EventBus},
	library::{DeviceNames, Library},
};
use async_trait::async_trait;

use sea_orm::{ActiveModelTrait, ActiveValue::Set, DatabaseConnection, EntityTrait, QuerySelect};
use std::{collections::HashMap, path::PathBuf, sync::Arc};
use tokio::sync::{broadcast, mpsc, watch, Mutex, RwLock};
use tracing::{debug, error, info, warn};
use uuid::Uuid;
use wing_task_system::{TaskDispatcher, TaskHandle, TaskSystem};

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

async fn failure_reason(handle: &JobHandle) -> String {
	handle
		.failure()
		.await
		.map(|error| error.to_string())
		.unwrap_or_else(|| "Job failed".to_string())
}

/// Manages job execution for a library.
pub struct JobManager {
	db: Arc<JobDb>,
	dispatcher: Arc<TaskSystem<JobError>>,
	running_jobs: Arc<RwLock<HashMap<JobId, RunningJob>>>,
	shutdown_tx: watch::Sender<bool>,
	context: Arc<CoreContext>,
	library_id: uuid::Uuid,
	/// Transfer jobs the last process left running, found by
	/// `reconcile_interrupted_jobs` and resumed by
	/// `resume_transfers_interrupted_by_restart` once cloud volumes are mounted.
	interrupted_transfers: std::sync::Mutex<Vec<JobId>>,
}

/// Job types that continue by themselves after a restart or crash stopped
/// them. Other resumable jobs wait as paused until the user resumes them.
const AUTO_RESUME_AFTER_RESTART: &[&str] = &[
	"file_copy",
	"cloud_sync",
	"google_photos_upload",
	"google_photos_import",
	"wingdrop_send",
];

struct RunningJob {
	handle: JobHandle,
	/// (name, dedup_key) identifies live work; a second dispatch of the same
	/// pair reuses this job instead of duplicating it.
	dedup_key: Option<String>,
	/// Location the job works on; see `Job::location_scope`.
	location_scope: Option<Uuid>,
	task_handle: TaskHandle<JobError>,
	status_tx: watch::Sender<JobStatus>,
	latest_progress: Arc<Mutex<Option<Progress>>>,
	persistence_complete_rx: Option<tokio::sync::oneshot::Receiver<()>>,
	job_name: String,
	action_context: Option<crate::infra::action::context::ActionContext>,
	should_emit_events: bool,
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

		// Create task system
		let dispatcher = TaskSystem::new();

		let (shutdown_tx, _) = watch::channel(false);

		let manager = Self {
			db: Arc::new(JobDb::new(db)),
			dispatcher: Arc::new(dispatcher),
			running_jobs: Arc::new(RwLock::new(HashMap::new())),
			shutdown_tx,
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
		self.context.job_logging_config.clone()
	}

	/// Helper method to dispatch an erased job (extracted from dispatch_by_name)
	async fn dispatch_erased_job(
		&self,
		job_name: &str,
		erased_job: Box<dyn ErasedJob>,
		priority: JobPriority,
		action_context: Option<ActionContext>,
	) -> JobResult<JobHandle> {
		let job_id = JobId::new();
		let should_persist = erased_job.should_persist();
		let should_emit_events = erased_job.should_emit_events();

		info!(
			"Dispatching job {} ({}): {} [persist: {}, emit_events: {}]",
			job_id, job_name, job_name, should_persist, should_emit_events
		);

		// Only persist to database if the job should be persisted
		if should_persist {
			// Serialize job state for database
			let state = erased_job.serialize_state()?;

			// Create database record
			let job_model = database::jobs::ActiveModel {
				id: Set(job_id.to_string()),
				name: Set(job_name.to_string()),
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
				action_context: Set(None),
				action_type: Set(None),
			};

			job_model.insert(self.db.conn()).await?;
		}

		// Create channels
		let (status_tx, status_rx) = watch::channel(JobStatus::Queued);
		let (progress_tx, progress_rx) = mpsc::unbounded_channel::<Progress>();
		let (broadcast_tx, broadcast_rx) = broadcast::channel::<Progress>(100);

		// Create storage for latest progress
		let latest_progress = Arc::new(Mutex::new(None));

		// Create progress forwarding task
		let broadcast_tx_clone = broadcast_tx.clone();
		let latest_progress_clone = latest_progress.clone();
		let event_bus = self.context.events.clone();
		let job_id_clone = job_id.clone();
		let job_type_str = job_name.to_string();
		let should_emit_events_clone = should_emit_events;
		let device_id = self
			.context
			.device_manager
			.device_id()
			.unwrap_or_else(|_| uuid::Uuid::nil());
		tokio::spawn(async move {
			let mut progress_rx: mpsc::UnboundedReceiver<Progress> = progress_rx;
			let mut last_emit = std::time::Instant::now();
			let throttle_duration = std::time::Duration::from_millis(100);

			while let Some(progress) = progress_rx.recv().await {
				*latest_progress_clone.lock().await = Some(progress.clone());
				let _ = broadcast_tx_clone.send(progress.clone());

				// Skip event emission for background jobs
				if !should_emit_events_clone {
					continue;
				}

				// Throttle JobProgress events to prevent flooding the event bus
				let now = std::time::Instant::now();
				if now.duration_since(last_emit) < throttle_duration {
					continue;
				}
				last_emit = now;

				// Emit enhanced progress event
				use crate::infra::event::Event;

				// Extract generic progress data if available
				let generic_progress = match &progress {
					Progress::Structured(value) => {
						// Try to deserialize CopyProgress and convert to GenericProgress
						if let Ok(copy_progress) = serde_json::from_value::<
							crate::ops::files::copy::CopyProgress,
						>(value.clone())
						{
							use crate::infra::job::generic_progress::ToGenericProgress;
							Some(copy_progress.to_generic_progress())
						} else {
							None
						}
					}
					Progress::Generic(gp) => Some(gp.clone()),
					_ => None,
				};

				event_bus.emit(Event::JobProgress {
					job_id: job_id_clone.to_string(),
					job_type: job_type_str.to_string(),
					device_id,
					progress: progress.as_percentage().unwrap_or(0.0) as f64,
					message: Some(progress.to_string()),
					generic_progress,
				});
			}
		});

		// Get library from context using stored library_id
		let library = self
			.context
			.libraries()
			.await
			.get_library(self.library_id)
			.await
			.ok_or_else(|| {
				JobError::invalid_state(&format!("Library {} not found", self.library_id))
			})?;

		// Get services from context
		let networking = self.context.get_networking().await;
		let volume_manager = Some(self.context.volume_manager.clone());

		// Clone status_rx for cleanup task
		let status_rx_cleanup = status_rx.clone();

		// Create handle
		let handle = JobHandle {
			id: job_id,
			job_name: job_name.to_string(),
			task_handle: Arc::new(Mutex::new(None)),
			status_rx,
			progress_rx: broadcast_rx,
			output: Arc::new(Mutex::new(None)),
		};

		// Create persistence completion channel
		let (persistence_complete_tx, persistence_complete_rx) = tokio::sync::oneshot::channel();

		// Only enable job file logging for persistent jobs (or if explicitly configured)
		let job_logging_config = self
			.file_logging(&library)
			.filter(|config| should_persist || config.log_ephemeral_jobs);

		self.context
			.job_owners
			.record(job_id, library.sharing_gate());
		// Create executor using the erased job
		let location_scope = erased_job.location_scope();
		let executor = erased_job.create_executor(
			job_id,
			job_name.to_string(),
			library.clone(),
			self.db.clone(),
			status_tx.clone(),
			progress_tx,
			broadcast_tx,
			Arc::new(DbCheckpointHandler {
				db: self.db.clone(),
			}),
			handle.output.clone(),
			networking,
			volume_manager,
			job_logging_config,
			Some(library.job_logs_dir()),
			Some(persistence_complete_tx),
			should_persist,
		);

		// Dispatch to task system
		let task_handle = self
			.dispatcher
			.get_dispatcher()
			.dispatch_boxed(executor)
			.await;

		match task_handle {
			Ok(handle_result) => {
				// Track running job
				// Clone latest_progress for monitoring task before moving into RunningJob
				let latest_progress_for_monitor = latest_progress.clone();

				self.running_jobs.write().await.insert(
					job_id,
					RunningJob {
						handle: handle.clone(),
						task_handle: handle_result,
						status_tx: status_tx.clone(),
						latest_progress,
						persistence_complete_rx: Some(persistence_complete_rx),
						job_name: job_name.to_string(),
						dedup_key: None,
						location_scope,
						action_context: action_context.clone(),
						should_emit_events,
					},
				);

				// Spawn a task to monitor job completion and clean up
				let running_jobs = self.running_jobs.clone();
				let job_id_clone = job_id.clone();
				let event_bus = self.context.events.clone();
				let failure_handle = handle.clone();
				let job_type_str = job_name.to_string();
				let library_id_clone = self.library_id;
				let context = self.context.clone();
				let device_id = self
					.context
					.device_manager
					.device_id()
					.unwrap_or_else(|_| uuid::Uuid::nil());
				tokio::spawn(async move {
					info!("Started cleanup monitor for job {}", job_id_clone);
					let mut status_monitor = status_rx_cleanup;
					while status_monitor.changed().await.is_ok() {
						let status = *status_monitor.borrow();
						info!("Job {} status changed to: {:?}", job_id_clone, status);
						match status {
							JobStatus::Running => {
								// Gated like every terminal event below. A job
								// that announces a start it will never announce
								// an end for leaves a row in the client that
								// nothing can clear.
								if should_emit_events {
									event_bus.emit(Event::JobStarted {
										job_id: job_id_clone.to_string(),
										job_type: job_type_str.to_string(),
										device_id,
									});
									info!("Emitted JobStarted event for job {}", job_id_clone);
								}
							}
							JobStatus::Completed => {
								// Read the output, then stop being a running job,
								// *then* announce it. Clients refetch the job list
								// when they see the completion, so a job still in
								// the map at that moment comes back in the answer
								// and nothing further arrives to clear it.
								let output = {
									let jobs = running_jobs.read().await;
									if let Some(job) = jobs.get(&job_id_clone) {
										job.handle
											.output
											.lock()
											.await
											.clone()
											.unwrap_or(Ok(JobOutput::Success))
									} else {
										Ok(JobOutput::Success)
									}
								};
								running_jobs.write().await.remove(&job_id_clone);

								if should_emit_events {
									// Emit final progress event if one exists (may have been throttled)
									if let Some(final_progress) =
										latest_progress_for_monitor.lock().await.as_ref()
									{
										let generic_progress = match final_progress {
											Progress::Structured(value) => {
												// Try to deserialize CopyProgress and convert to GenericProgress
												if let Ok(copy_progress) = serde_json::from_value::<
													crate::ops::files::copy::CopyProgress,
												>(
													value.clone()
												) {
													use crate::infra::job::generic_progress::ToGenericProgress;
													Some(copy_progress.to_generic_progress())
												} else {
													None
												}
											}
											Progress::Generic(gp) => Some(gp.clone()),
											_ => None,
										};

										event_bus.emit(Event::JobProgress {
											job_id: job_id_clone.to_string(),
											job_type: job_type_str.to_string(),
											device_id,
											progress: final_progress.as_percentage().unwrap_or(0.0)
												as f64,
											message: Some(final_progress.to_string()),
											generic_progress,
										});
									}

									// Emit completion event with the job's output
									event_bus.emit(Event::JobCompleted {
										job_id: job_id_clone.to_string(),
										job_type: job_type_str.to_string(),
										device_id,
										output: output.unwrap_or(JobOutput::Success),
									});

									if should_persist {
										// Trigger library statistics recalculation after job completion
										let library_id_for_stats = library_id_clone;
										let context_for_stats = context.clone();
										tokio::spawn(async move {
											if let Some(library) = context_for_stats
												.libraries()
												.await
												.get_library(library_id_for_stats)
												.await
											{
												if let Err(e) =
													library.recalculate_statistics().await
												{
													warn!(
														library_id = %library_id_for_stats,
														job_id = %job_id_clone,
														error = %e,
														"Failed to trigger library statistics recalculation after job completion"
													);
												} else {
													debug!(
														library_id = %library_id_for_stats,
														job_id = %job_id_clone,
														"Triggered library statistics recalculation after job completion"
													);
												}
											}
										});
									}
								}

								info!(
									"Job {} completed and removed from running jobs",
									job_id_clone
								);
								break;
							}
							JobStatus::Failed => {
								// Emit event for all jobs
								if should_emit_events {
									event_bus.emit(Event::JobFailed {
										job_id: job_id_clone.to_string(),
										job_type: job_type_str.to_string(),
										device_id,
										error: failure_reason(&failure_handle).await,
									});
								}
								// Remove from running jobs
								running_jobs.write().await.remove(&job_id_clone);
								info!("Job {} failed and removed from running jobs", job_id_clone);
								break;
							}
							JobStatus::Cancelled => {
								// Emit event for all jobs
								if should_emit_events {
									event_bus.emit(Event::JobCancelled {
										job_id: job_id_clone.to_string(),
										job_type: job_type_str.to_string(),
										device_id,
									});
								}
								// Remove from running jobs
								running_jobs.write().await.remove(&job_id_clone);
								info!(
									"Job {} cancelled and removed from running jobs",
									job_id_clone
								);
								break;
							}
							_ => {} // Continue monitoring for other status changes
						}
					}
				});

				Ok(handle)
			}
			Err(e) => Err(JobError::task_system(format!("{:?}", e))),
		}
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
		// The same work dispatched twice is one job. Checked against live
		// jobs before anything is persisted, so a re-track cannot stack a
		// second indexer over a walk already running.
		let dedup_key = job.dedup_key();
		if let Some(key) = dedup_key.as_deref() {
			let running = self.running_jobs.read().await;
			for existing in running.values() {
				if existing.job_name == J::NAME
					&& existing.dedup_key.as_deref() == Some(key)
					&& !existing.handle.status().is_terminal()
				{
					info!(
						job = %existing.handle.id,
						name = J::NAME,
						key,
						"dispatch deduplicated onto the live job"
					);
					return Ok(existing.handle.resubscribe(&existing.status_tx));
				}
			}
		}

		let job_id = JobId::new();
		let location_scope = job.location_scope();
		let should_persist = job.should_persist();
		let should_emit_events = job.should_emit_events();

		if let Some(ref ctx) = action_context {
			info!(
				"Dispatching job {}: {} (from action: {}) [persist: {}]",
				job_id,
				J::NAME,
				ctx.action_type,
				should_persist
			);
		} else {
			info!(
				"Dispatching job {}: {} [persist: {}]",
				job_id,
				J::NAME,
				should_persist
			);
		}

		// Only persist to database if the job should be persisted
		if should_persist {
			// Serialize job state
			let state =
				rmp_serde::to_vec(&job).map_err(|e| JobError::serialization(format!("{}", e)))?;

			// Serialize action context if provided
			let serialized_action_context = if let Some(ref ctx) = action_context {
				Some(
					rmp_serde::to_vec(ctx)
						.map_err(|e| JobError::serialization(format!("{}", e)))?,
				)
			} else {
				None
			};

			// Create database record
			let job_model = database::jobs::ActiveModel {
				id: Set(job_id.to_string()),
				name: Set(J::NAME.to_string()),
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
				action_context: Set(serialized_action_context),
				action_type: Set(action_context.as_ref().map(|ctx| ctx.action_type.clone())),
			};

			job_model.insert(self.db.conn()).await?;
		}

		// Create channels
		let (status_tx, status_rx) = watch::channel(JobStatus::Queued);
		let (progress_tx, progress_rx) = mpsc::unbounded_channel::<Progress>();
		let (broadcast_tx, broadcast_rx) = broadcast::channel::<Progress>(100);

		// Create storage for latest progress
		let latest_progress = Arc::new(Mutex::new(None));

		// Create progress forwarding task with batching and throttling
		let broadcast_tx_clone = broadcast_tx.clone();
		let latest_progress_clone = latest_progress.clone();
		let event_bus = self.context.events.clone();
		let job_id_clone = job_id.clone();
		let job_type_str = J::NAME;
		let job_db_clone = self.db.clone();
		let should_emit_events_clone = should_emit_events;
		let device_id = self
			.context
			.device_manager
			.device_id()
			.unwrap_or_else(|_| uuid::Uuid::nil());

		tokio::spawn(async move {
			let mut progress_rx: mpsc::UnboundedReceiver<Progress> = progress_rx;
			let mut last_db_update = std::time::Instant::now();
			let mut last_event_emit = std::time::Instant::now();
			const DB_UPDATE_INTERVAL: std::time::Duration = std::time::Duration::from_secs(2);
			const EVENT_EMIT_INTERVAL: std::time::Duration = std::time::Duration::from_millis(100);

			while let Some(progress) = progress_rx.recv().await {
				// Store latest progress
				*latest_progress_clone.lock().await = Some(progress.clone());

				// Forward progress from mpsc to broadcast
				// Ignore errors if no one is listening
				let _ = broadcast_tx_clone.send(progress.clone());

				// Database persistence (only for non-ephemeral jobs)
				if should_persist {
					if last_db_update.elapsed() >= DB_UPDATE_INTERVAL {
						if let Err(e) = job_db_clone.update_progress(job_id_clone, &progress).await
						{
							debug!("Failed to persist job progress to database: {}", e);
						}
						last_db_update = std::time::Instant::now();
					}
				}

				// Event emission (for both persistent and volume indexing jobs)
				if !should_emit_events_clone {
					continue;
				}

				// Throttle event emission to prevent flooding
				if last_event_emit.elapsed() < EVENT_EMIT_INTERVAL {
					continue;
				}
				last_event_emit = std::time::Instant::now();

				// Emit enhanced progress event
				use crate::infra::event::Event;

				// Extract generic progress data if available
				let generic_progress = match &progress {
					Progress::Structured(value) => {
						// Try to deserialize CopyProgress and convert to GenericProgress
						if let Ok(copy_progress) = serde_json::from_value::<
							crate::ops::files::copy::CopyProgress,
						>(value.clone())
						{
							use crate::infra::job::generic_progress::ToGenericProgress;
							Some(copy_progress.to_generic_progress())
						} else {
							None
						}
					}
					Progress::Generic(gp) => Some(gp.clone()),
					_ => None,
				};

				event_bus.emit(Event::JobProgress {
					job_id: job_id_clone.to_string(),
					job_type: job_type_str.to_string(),
					device_id,
					progress: progress.as_percentage().unwrap_or(0.0) as f64,
					message: Some(progress.to_string()),
					generic_progress,
				});
			}

			// Final progress update when channel closes
			if should_persist {
				if let Some(final_progress) = &*latest_progress_clone.lock().await {
					if let Err(e) = job_db_clone
						.update_progress(job_id_clone, final_progress)
						.await
					{
						debug!("Failed to persist final job progress to database: {}", e);
					}
				}
			}
		});

		// Get library from context using stored library_id
		let library = self
			.context
			.libraries()
			.await
			.get_library(self.library_id)
			.await
			.ok_or_else(|| {
				JobError::invalid_state(&format!("Library {} not found", self.library_id))
			})?;

		// Get services from context
		let networking = self.context.get_networking().await;
		let volume_manager = Some(self.context.volume_manager.clone());

		// Clone status_rx for cleanup task
		let status_rx_cleanup = status_rx.clone();

		// Create handle
		let handle = JobHandle {
			id: job_id,
			job_name: J::NAME.to_string(),
			task_handle: Arc::new(Mutex::new(None)),
			status_rx,
			progress_rx: broadcast_rx,
			output: Arc::new(Mutex::new(None)),
		};

		// Create persistence completion channel
		let (persistence_complete_tx, persistence_complete_rx) = tokio::sync::oneshot::channel();

		// Only enable job file logging for persistent jobs (or if explicitly configured)
		let job_logging_config = self
			.file_logging(&library)
			.filter(|config| should_persist || config.log_ephemeral_jobs);

		self.context
			.job_owners
			.record(job_id, library.sharing_gate());
		// Create executor
		let executor = JobExecutor::new(
			job,
			job_id,
			J::NAME.to_string(),
			library.clone(),
			self.db.clone(),
			status_tx.clone(),
			progress_tx,
			broadcast_tx,
			Arc::new(DbCheckpointHandler {
				db: self.db.clone(),
			}),
			handle.output.clone(),
			networking,
			volume_manager,
			job_logging_config,
			Some(library.job_logs_dir()),
			Some(persistence_complete_tx),
			should_persist,
		);

		// Dispatch to task system
		let task_handle = self.dispatcher.dispatch(executor).await;

		match task_handle {
			Ok(handle_result) => {
				// We don't store the task handle in JobHandle anymore
				// since it's already stored in RunningJob

				// Track running job
				self.running_jobs.write().await.insert(
					job_id,
					RunningJob {
						handle: handle.clone(),
						task_handle: handle_result,
						status_tx: status_tx.clone(),
						latest_progress: latest_progress.clone(),
						persistence_complete_rx: Some(persistence_complete_rx),
						job_name: J::NAME.to_string(),
						dedup_key: dedup_key.clone(),
						location_scope,
						action_context: action_context.clone(),
						should_emit_events,
					},
				);

				// Spawn a task to monitor job completion and clean up
				let running_jobs = self.running_jobs.clone();
				let job_id_clone = job_id.clone();
				let event_bus = self.context.events.clone();
				let failure_handle = handle.clone();
				let job_type_str = J::NAME;
				let library_id_clone = self.library_id;
				let context = self.context.clone();
				let latest_progress_for_monitor = latest_progress.clone();
				let device_id = self
					.context
					.device_manager
					.device_id()
					.unwrap_or_else(|_| uuid::Uuid::nil());
				tokio::spawn(async move {
					info!("Started cleanup monitor for job {}", job_id_clone);
					let mut status_monitor = status_rx_cleanup;
					while status_monitor.changed().await.is_ok() {
						let status = *status_monitor.borrow();
						info!("Job {} status changed to: {:?}", job_id_clone, status);
						match status {
							JobStatus::Running => {
								// Gated like every terminal event below. A job
								// that announces a start it will never announce
								// an end for leaves a row in the client that
								// nothing can clear.
								if should_emit_events {
									event_bus.emit(Event::JobStarted {
										job_id: job_id_clone.to_string(),
										job_type: job_type_str.to_string(),
										device_id,
									});
									info!("Emitted JobStarted event for job {}", job_id_clone);
								}
							}
							JobStatus::Completed => {
								// Read the output, then stop being a running job,
								// *then* announce it. Clients refetch the job list
								// when they see the completion, so a job still in
								// the map at that moment comes back in the answer
								// and nothing further arrives to clear it.
								let output = {
									let jobs = running_jobs.read().await;
									if let Some(job) = jobs.get(&job_id_clone) {
										job.handle
											.output
											.lock()
											.await
											.clone()
											.unwrap_or(Ok(JobOutput::Success))
									} else {
										Ok(JobOutput::Success)
									}
								};
								running_jobs.write().await.remove(&job_id_clone);

								if should_emit_events {
									// Emit final progress event if one exists (may have been throttled)
									if let Some(final_progress) =
										latest_progress_for_monitor.lock().await.as_ref()
									{
										let generic_progress = match final_progress {
											Progress::Structured(value) => {
												// Try to deserialize CopyProgress and convert to GenericProgress
												if let Ok(copy_progress) = serde_json::from_value::<
													crate::ops::files::copy::CopyProgress,
												>(
													value.clone()
												) {
													use crate::infra::job::generic_progress::ToGenericProgress;
													Some(copy_progress.to_generic_progress())
												} else {
													None
												}
											}
											Progress::Generic(gp) => Some(gp.clone()),
											_ => None,
										};

										event_bus.emit(Event::JobProgress {
											job_id: job_id_clone.to_string(),
											job_type: job_type_str.to_string(),
											device_id,
											progress: final_progress.as_percentage().unwrap_or(0.0)
												as f64,
											message: Some(final_progress.to_string()),
											generic_progress,
										});
									}

									// Emit completion event with the job's output
									event_bus.emit(Event::JobCompleted {
										job_id: job_id_clone.to_string(),
										job_type: job_type_str.to_string(),
										device_id,
										output: output.unwrap_or(JobOutput::Success),
									});
									if should_persist {
										// Trigger library statistics recalculation after job completion
										let library_id_for_stats = library_id_clone;
										let context_for_stats = context.clone();
										tokio::spawn(async move {
											if let Some(library) = context_for_stats
												.libraries()
												.await
												.get_library(library_id_for_stats)
												.await
											{
												if let Err(e) =
													library.recalculate_statistics().await
												{
													warn!(
														library_id = %library_id_for_stats,
														job_id = %job_id_clone,
														error = %e,
														"Failed to trigger library statistics recalculation after job completion"
													);
												} else {
													debug!(
														library_id = %library_id_for_stats,
														job_id = %job_id_clone,
														"Triggered library statistics recalculation after job completion"
													);
												}
											}
										});
									}
								}

								info!(
									"Job {} completed and removed from running jobs",
									job_id_clone
								);
								break;
							}
							JobStatus::Failed => {
								// Emit event for all jobs
								if should_emit_events {
									event_bus.emit(Event::JobFailed {
										job_id: job_id_clone.to_string(),
										job_type: job_type_str.to_string(),
										device_id,
										error: failure_reason(&failure_handle).await,
									});
								}
								// Remove from running jobs
								running_jobs.write().await.remove(&job_id_clone);
								info!("Job {} failed and removed from running jobs", job_id_clone);
								break;
							}
							JobStatus::Cancelled => {
								// Emit event for all jobs
								if should_emit_events {
									event_bus.emit(Event::JobCancelled {
										job_id: job_id_clone.to_string(),
										job_type: job_type_str.to_string(),
										device_id,
									});
								}
								// Remove from running jobs
								running_jobs.write().await.remove(&job_id_clone);
								info!(
									"Job {} cancelled and removed from running jobs",
									job_id_clone
								);
								break;
							}
							_ => {} // Continue monitoring for other status changes
						}
					}
				});

				Ok(handle)
			}
			Err(e) => Err(JobError::task_system(format!("{:?}", e))),
		}
	}

	/// Get a handle to a running job
	pub async fn get_job(&self, id: JobId) -> Option<JobHandle> {
		self.running_jobs
			.read()
			.await
			.get(&id)
			.map(|j| j.handle.clone())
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
		let device_id = self
			.context
			.device_manager
			.device_id()
			.unwrap_or_else(|_| uuid::Uuid::nil());
		let running_jobs = self.running_jobs.read().await;
		let mut job_infos = Vec::new();

		for (job_id, running_job) in running_jobs.iter() {
			let handle = &running_job.handle;
			let status = handle.status();

			// Only include active jobs (running or paused) that should emit events
			// Background jobs (run_in_background=true) have should_emit_events=false
			if status.is_active() && running_job.should_emit_events {
				// Get latest progress
				let progress_percentage =
					if let Some(progress) = running_job.latest_progress.lock().await.as_ref() {
						progress.as_percentage().unwrap_or(0.0)
					} else {
						0.0
					};

				// Create JobInfo from in-memory state
				let job_info = JobInfo {
					id: job_id.0,
					name: format!("Job {}", job_id), // Use job ID as name for now
					device_id,
					status,
					progress: shown_progress(status, progress_percentage),
					created_at: crate::timestamp::Timestamp::now(), // Running jobs use current time as fallback
					started_at: Some(crate::timestamp::Timestamp::now()), // Running jobs have started
					completed_at: None,
					error_message: None,
					parent_job_id: None,
					action_type: None,
					action_context: None,
				};

				job_infos.push(job_info);
			}
		}

		job_infos
	}

	/// List all jobs with a specific status (unified query)
	pub async fn list_jobs(&self, status: Option<JobStatus>) -> JobResult<Vec<JobInfo>> {
		use sea_orm::QueryFilter;

		let device_id = self
			.context
			.device_manager
			.device_id()
			.unwrap_or_else(|_| uuid::Uuid::nil());

		// First, get running jobs from memory for accurate real-time status
		let mut all_jobs = Vec::new();
		let running_jobs_map = self.running_jobs.read().await;

		// Collect job IDs that are in memory
		let mut in_memory_ids = std::collections::HashSet::new();

		for (job_id, running_job) in running_jobs_map.iter() {
			let handle = &running_job.handle;
			let current_status = handle.status();

			in_memory_ids.insert(job_id.0.to_string());

			// Silent jobs (ephemeral browsing, background reindex) never emit a
			// completion event, so a client that lists one can never clear it.
			if !running_job.should_emit_events {
				continue;
			}

			// Check if status matches filter
			if let Some(filter_status) = status {
				if current_status != filter_status {
					continue;
				}
			}

			// Get latest progress from memory
			let progress_percentage =
				if let Some(progress) = running_job.latest_progress.lock().await.as_ref() {
					progress.as_percentage().unwrap_or(0.0)
				} else {
					0.0
				};

			// Get job data from in-memory struct (for non-persisted jobs) or database
			let (job_name, action_type, action_context) = if let Some(ctx) =
				&running_job.action_context
			{
				// Use in-memory action_context (for ephemeral volume jobs)
				let action_context_info = ActionContextInfo {
					action_type: ctx.action_type.clone(),
					initiated_at: ctx.initiated_at,
					initiated_by: ctx.initiated_by.clone(),
					action_input: ctx.action_input.clone().into(),
					context: ctx.context.clone().into(),
				};
				(
					running_job.job_name.clone(),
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
					None => (running_job.job_name.clone(), None, None),
				}
			};

			let error_message = match current_status {
				JobStatus::Failed => Some(failure_reason(handle).await),
				_ => None,
			};
			all_jobs.push(JobInfo {
				id: job_id.0,
				name: job_name,
				device_id,
				status: current_status,
				progress: shown_progress(current_status, progress_percentage),
				created_at: crate::timestamp::Timestamp::now(), // Running jobs use current time as fallback
				started_at: Some(crate::timestamp::Timestamp::now()), // Running jobs have started
				completed_at: None,
				error_message,
				parent_job_id: None,
				action_type,
				action_context,
			});
		}
		drop(running_jobs_map);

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
		let device_id = self
			.context
			.device_manager
			.device_id()
			.unwrap_or_else(|_| uuid::Uuid::nil());
		let job_id = JobId(id);

		if let Some(running_job) = self.running_jobs.read().await.get(&job_id) {
			let handle = &running_job.handle;
			let status = handle.status();

			// Get latest progress from memory
			let progress = if let Some(progress) = running_job.latest_progress.lock().await.as_ref()
			{
				progress.as_percentage().unwrap_or(0.0)
			} else {
				0.0
			};

			// For running jobs, we also need the job name from database
			let job_name = match database::jobs::Entity::find_by_id(id.to_string())
				.into_partial_model::<database::jobs::ListRow>()
				.one(self.db.conn())
				.await?
			{
				Some(db_job) => db_job.name,
				None => format!("Job {}", id), // Fallback if not in DB
			};

			let error_message = match status {
				JobStatus::Failed => Some(failure_reason(handle).await),
				_ => None,
			};
			return Ok(Some(JobInfo {
				id,
				name: job_name,
				device_id,
				status,
				progress: shown_progress(status, progress),
				created_at: crate::timestamp::Timestamp::now(), // Running jobs use current time as fallback
				started_at: Some(crate::timestamp::Timestamp::now()), // Running jobs have started
				completed_at: None,                             // Running jobs aren't completed yet
				error_message: None,                            // TODO: Get from handle if failed
				parent_job_id: None,                            // TODO: Get from DB if needed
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
		let names = DeviceNames::of_library(&self.context, Some(self.library_id)).await?;
		for job_record in interrupted {
			if let Ok(job_id) = job_record.id.parse::<Uuid>().map(JobId) {
				match row_resumable(&job_record.name, &job_record.state) {
					None => {
						self.mark_unresumed(
							job_id,
							&format!("job type '{}' unknown to this build", job_record.name),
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

				info!("Resuming job {}: {}", job_id, job_record.name);
				match job_from_row(&job_record.name, &job_record.state, &names) {
					Ok(erased_job) => {
						debug!("Successfully deserialized job {}", job_id);
						info!(
							"RESUME_STATE_LOAD: Job {} successfully deserialized {} bytes of state",
							job_id,
							job_record.state.len()
						);
						// Create channels for the resumed job
						let (status_tx, status_rx) = watch::channel(JobStatus::Paused);
						let (progress_tx, progress_rx) = mpsc::unbounded_channel::<Progress>();
						let (broadcast_tx, broadcast_rx) = broadcast::channel::<Progress>(100);

						let latest_progress = Arc::new(Mutex::new(None));

						// Create progress forwarding task with event bus emission
						let broadcast_tx_clone = broadcast_tx.clone();
						let latest_progress_clone = latest_progress.clone();
						let event_bus = self.context.events.clone();
						let job_id_clone = job_id;
						let job_type_str = job_record.name.clone();
						let job_db_clone = self.db.clone();
						let device_id = self
							.context
							.device_manager
							.device_id()
							.unwrap_or_else(|_| uuid::Uuid::nil());
						tokio::spawn(async move {
							let mut progress_rx: mpsc::UnboundedReceiver<Progress> = progress_rx;
							let mut last_db_update = std::time::Instant::now();
							let mut last_event_emit = std::time::Instant::now();
							const DB_UPDATE_INTERVAL: std::time::Duration =
								std::time::Duration::from_secs(2);
							const EVENT_EMIT_INTERVAL: std::time::Duration =
								std::time::Duration::from_millis(100);

							while let Some(progress) = progress_rx.recv().await {
								// Store latest progress
								*latest_progress_clone.lock().await = Some(progress.clone());

								// Forward progress from mpsc to broadcast
								let _ = broadcast_tx_clone.send(progress.clone());

								// Persist progress to database with throttling
								if last_db_update.elapsed() >= DB_UPDATE_INTERVAL {
									if let Err(e) =
										job_db_clone.update_progress(job_id_clone, &progress).await
									{
										debug!("Failed to persist job progress to database: {}", e);
									}
									last_db_update = std::time::Instant::now();
								}

								// Throttle event emission to prevent flooding
								if last_event_emit.elapsed() < EVENT_EMIT_INTERVAL {
									continue;
								}
								last_event_emit = std::time::Instant::now();

								// Emit enhanced progress event
								use crate::infra::event::Event;

								// Extract generic progress data if available
								let generic_progress = match &progress {
									Progress::Structured(value) => {
										// Try to deserialize CopyProgress and convert to GenericProgress
										if let Ok(copy_progress) = serde_json::from_value::<
											crate::ops::files::copy::CopyProgress,
										>(
											value.clone()
										) {
											use crate::infra::job::generic_progress::ToGenericProgress;
											Some(copy_progress.to_generic_progress())
										} else {
											None
										}
									}
									Progress::Generic(gp) => Some(gp.clone()),
									_ => None,
								};

								event_bus.emit(Event::JobProgress {
									job_id: job_id_clone.to_string(),
									job_type: job_type_str.to_string(),
									device_id,
									progress: progress.as_percentage().unwrap_or(0.0) as f64,
									message: Some(progress.to_string()),
									generic_progress,
								});
							}

							// Final progress update when channel closes
							if let Some(final_progress) = &*latest_progress_clone.lock().await {
								if let Err(e) = job_db_clone
									.update_progress(job_id_clone, final_progress)
									.await
								{
									debug!(
										"Failed to persist final job progress to database: {}",
										e
									);
								}
							}
						});

						// Get library from context using stored library_id
						let library = self
							.context
							.libraries()
							.await
							.get_library(self.library_id)
							.await
							.ok_or_else(|| {
								JobError::invalid_state(&format!(
									"Library {} not found",
									self.library_id
								))
							})?;

						// Get services from context
						let networking = self.context.get_networking().await;
						let volume_manager = Some(self.context.volume_manager.clone());

						// Create handle
						let job_name = job_record.name.clone();
						let handle = JobHandle {
							id: job_id,
							job_name: job_name.clone(),
							task_handle: Arc::new(Mutex::new(None)),
							status_rx,
							progress_rx: broadcast_rx,
							output: Arc::new(Mutex::new(None)),
						};

						// Create persistence completion channel
						let (persistence_complete_tx, persistence_complete_rx) =
							tokio::sync::oneshot::channel();

						let job_logging_config = self.file_logging(&library);
						self.context
							.job_owners
							.record(job_id, library.sharing_gate());
						// Create executor using the erased job
						// Resumed jobs are always persistent (loaded from database)
						let location_scope = erased_job.location_scope();
						let executor = erased_job.create_executor(
							job_id,
							job_name,
							library,
							self.db.clone(),
							status_tx.clone(),
							progress_tx,
							broadcast_tx,
							Arc::new(DbCheckpointHandler {
								db: self.db.clone(),
							}),
							handle.output.clone(),
							networking,
							volume_manager,
							job_logging_config,
							self.context.job_logs_dir.clone(),
							Some(persistence_complete_tx),
							true,
						);

						// Dispatch to task system
						match self
							.dispatcher
							.get_dispatcher()
							.dispatch_boxed(executor)
							.await
						{
							Ok(task_handle) => {
								// Track running job
								// Clone latest_progress for monitoring task before moving into RunningJob
								let latest_progress_for_monitor = latest_progress.clone();

								// Deserialize action context from database if available
								let action_context =
									if let Some(context_data) = &job_record.action_context {
										rmp_serde::from_slice::<
											crate::infra::action::context::ActionContext,
										>(context_data)
										.ok()
									} else {
										None
									};

								self.running_jobs.write().await.insert(
									job_id,
									RunningJob {
										handle: handle.clone(),
										task_handle,
										status_tx: status_tx.clone(),
										latest_progress,
										persistence_complete_rx: Some(persistence_complete_rx),
										job_name: job_record.name.clone(),
										dedup_key: None,
										location_scope,
										action_context,
										should_emit_events: true, // Resumed jobs were persisted, so they should emit events
									},
								);

								// Spawn a task to monitor resumed job completion and clean up
								let running_jobs = self.running_jobs.clone();
								let job_id_clone = job_id.clone();
								let event_bus = self.context.events.clone();
								let failure_handle = handle.clone();
								let job_type_str = job_record.name.to_string();
								let library_id_clone = self.library_id;
								let context = self.context.clone();
								let device_id = self
									.context
									.device_manager
									.device_id()
									.unwrap_or_else(|_| uuid::Uuid::nil());
								tokio::spawn(async move {
									let mut status_rx = status_tx.subscribe();
									while status_rx.changed().await.is_ok() {
										let status = *status_rx.borrow();
										match status {
											JobStatus::Running => {
												// Emit JobStarted event for resumed jobs
												event_bus.emit(Event::JobStarted {
													job_id: job_id_clone.to_string(),
													job_type: job_type_str.to_string(),
													device_id,
												});
												info!(
													"Emitted JobStarted event for resumed job {}",
													job_id_clone
												);
											}
											JobStatus::Completed => {
												// Get the final output from the handle
												let output = {
													let jobs = running_jobs.read().await;
													if let Some(job) = jobs.get(&job_id_clone) {
														job.handle
															.output
															.lock()
															.await
															.clone()
															.unwrap_or(Ok(JobOutput::Success))
													} else {
														Ok(JobOutput::Success)
													}
												};

												// Emit completion event
												event_bus.emit(Event::JobCompleted {
													job_id: job_id_clone.to_string(),
													job_type: job_type_str.clone(),
													device_id,
													output: output.unwrap_or(JobOutput::Success),
												});

												// Trigger library statistics recalculation after job completion
												let library_id_for_stats = library_id_clone;
												let context_for_stats = context.clone();
												tokio::spawn(async move {
													if let Some(library) = context_for_stats
														.libraries()
														.await
														.get_library(library_id_for_stats)
														.await
													{
														if let Err(e) =
															library.recalculate_statistics().await
														{
															warn!(
																library_id = %library_id_for_stats,
																job_id = %job_id_clone,
																error = %e,
																"Failed to trigger library statistics recalculation after resumed job completion"
															);
														} else {
															debug!(
																library_id = %library_id_for_stats,
																job_id = %job_id_clone,
																"Triggered library statistics recalculation after resumed job completion"
															);
														}
													}
												});

												// Remove from running jobs
												running_jobs.write().await.remove(&job_id_clone);
												info!("Resumed job {} completed and removed from running jobs", job_id_clone);
												break;
											}
											JobStatus::Failed => {
												// Emit failure event
												event_bus.emit(Event::JobFailed {
													job_id: job_id_clone.to_string(),
													job_type: job_type_str.clone(),
													device_id,
													error: failure_reason(&failure_handle).await,
												});
												// Remove from running jobs
												running_jobs.write().await.remove(&job_id_clone);
												info!("Resumed job {} failed and removed from running jobs", job_id_clone);
												break;
											}
											JobStatus::Cancelled => {
												// Emit cancellation event
												event_bus.emit(Event::JobCancelled {
													job_id: job_id_clone.to_string(),
													job_type: job_type_str.clone(),
													device_id,
												});
												// Remove from running jobs
												running_jobs.write().await.remove(&job_id_clone);
												info!("Resumed job {} cancelled and removed from running jobs", job_id_clone);
												break;
											}
											_ => {} // Continue monitoring for other status changes
										}
									}
								});

								// Update status to Running after successful dispatch
								debug!(
									"Attempting to update resumed job {} status to Running",
									job_id
								);
								if let Some(running_job) =
									self.running_jobs.read().await.get(&job_id)
								{
									if let Err(e) = running_job.status_tx.send(JobStatus::Running) {
										warn!("Failed to update resumed job status: {}", e);
									} else {
										debug!(
											"Successfully sent Running status to job {}",
											job_id
										);
									}
								} else {
									debug!("Job {} not found in running_jobs when trying to update status", job_id);
								}

								// Update database status
								debug!(
									"Attempting to update database status for job {} to Running",
									job_id
								);
								use sea_orm::{ActiveModelTrait, ActiveValue::Set};
								let mut job_model = database::jobs::ActiveModel {
									id: Set(job_id.to_string()),
									status: Set(JobStatus::Running.to_string()),
									paused_at: Set(None),
									..Default::default()
								};
								if let Err(e) = job_model.update(self.db.conn()).await {
									warn!("Failed to update resumed job status in database: {}", e);
								} else {
									debug!("Successfully updated database status for job {} to Running", job_id);
								}

								info!("Successfully resumed job {}: {}", job_id, job_record.name);
							}
							Err(e) => {
								error!("Failed to dispatch resumed job {}: {:?}", job_id, e);
								self.mark_unresumed(
									job_id,
									&format!("interrupted by restart; dispatch failed: {e:?}"),
								)
								.await;
							}
						}
					}
					Err(e) => {
						error!("Failed to deserialize job {} for resumption: {}", job_id, e);
						self.mark_unresumed(
							job_id,
							&format!("interrupted by restart; state unreadable: {e}"),
						)
						.await;
					}
				}
			}
		}

		Ok(())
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

	/// Pause a running job
	pub async fn pause_job(&self, job_id: JobId) -> JobResult<()> {
		let device_id = self
			.context
			.device_manager
			.device_id()
			.unwrap_or_else(|_| uuid::Uuid::nil());
		let running_jobs = self.running_jobs.read().await;

		if let Some(running_job) = running_jobs.get(&job_id) {
			// Check if job is in a pausable state
			let current_status = running_job.handle.status();
			if current_status != JobStatus::Running {
				return Err(JobError::invalid_state(&format!(
					"Cannot pause job in {:?} state",
					current_status
				)));
			}

			// Update status to Paused FIRST (before triggering interrupt)
			running_job
				.status_tx
				.send(JobStatus::Paused)
				.map_err(|e| JobError::Other(format!("Failed to update status: {}", e).into()))?;

			// Trigger the actual task interruption through the task system
			if let Err(e) = running_job.task_handle.pause().await {
				warn!("Failed to pause task for job {}: {}", job_id, e);
				// Reset status back to Running if task pause failed
				let _ = running_job.status_tx.send(JobStatus::Running);
				return Err(JobError::Other(
					format!("Failed to pause task: {}", e).into(),
				));
			}

			// Update database
			use sea_orm::{ActiveModelTrait, ActiveValue::Set};
			let mut job_model = database::jobs::ActiveModel {
				id: Set(job_id.to_string()),
				status: Set(JobStatus::Paused.to_string()),
				paused_at: Set(Some(crate::timestamp::Timestamp::now())),
				..Default::default()
			};
			job_model.update(self.db.conn()).await?;

			// Emit pause event
			self.context.events.emit(Event::JobPaused {
				job_id: job_id.to_string(),
				device_id,
			});

			info!("Job {} paused successfully", job_id);
			Ok(())
		} else {
			Err(JobError::NotFound(format!("Job {} not found", job_id)))
		}
	}

	/// Cancel a running job and remove it from the database
	/// Works on both in-memory jobs and stale database entries
	pub async fn cancel_job(&self, job_id: JobId) -> JobResult<()> {
		use database::jobs;

		let running_job = {
			let mut running_jobs = self.running_jobs.write().await;
			if let Some(running_job) = running_jobs.get(&job_id) {
				let current_status = running_job.handle.status();
				if current_status.is_terminal() {
					return Err(JobError::invalid_state(&format!(
						"Cannot cancel job in {:?} state",
						current_status
					)));
				}

				running_job.task_handle.cancel().await.map_err(|error| {
					JobError::Other(format!("Failed to cancel job {job_id}: {error}"))
				})?;
			}
			running_jobs.remove(&job_id)
		};
		let is_in_memory = running_job.is_some();
		let was_paused = running_job
			.as_ref()
			.is_some_and(|job| job.handle.status() == JobStatus::Paused);

		if let Some(running_job) = running_job {
			// The task acknowledges the request at an interruption point.
			// Wait for it to finish before deleting rows it can still write.
			let status = running_job.task_handle.await.map_err(|error| {
				JobError::Other(format!(
					"Failed waiting for cancelled job {job_id}: {error}"
				))
			})?;
			if matches!(status, wing_task_system::TaskStatus::Canceled) {
				// A queued job can be cancelled before its executor starts.
				running_job.status_tx.send_if_modified(|status| {
					if status.is_terminal() {
						return false;
					}
					*status = JobStatus::Cancelled;
					true
				});
			}
		}

		// Check if job exists in database
		let db_job = jobs::Entity::find_by_id(job_id.to_string())
			.one(self.db.conn())
			.await?;

		// Nothing of a paused job runs, so it cannot tell the receiver itself.
		if let Some(job) = db_job.as_ref().filter(|job| {
			job.name == crate::ops::network::WingdropSendJob::NAME
				&& (was_paused || !is_in_memory && job.status == JobStatus::Paused.to_string())
		}) {
			crate::ops::network::WingdropSendJob::cancel_paused(&self.context, &job.state);
		}

		// Delete from database if it exists
		if db_job.is_some() {
			let result = jobs::Entity::delete_by_id(job_id.to_string())
				.exec(self.db.conn())
				.await?;

			if result.rows_affected == 0 {
				return Err(JobError::NotFound(format!(
					"Job {} not found in database",
					job_id
				)));
			}
		}

		// If job wasn't in memory OR database, it doesn't exist
		if !is_in_memory && db_job.is_none() {
			return Err(JobError::NotFound(format!("Job {} not found", job_id)));
		}

		info!(
			"Job {} cancelled (in memory: {}, in db: {})",
			job_id,
			is_in_memory,
			db_job.is_some()
		);
		Ok(())
	}

	pub(crate) async fn has_active_indexer(&self, id: Uuid) -> bool {
		self.running_jobs.read().await.values().any(|job| {
			job.location_scope == Some(id)
				&& job.job_name == "indexer"
				&& !job.handle.status().is_terminal()
		})
	}

	/// Cancel the live jobs that work on a location.
	///
	/// Called before the location is removed, so its walk and thumbnail
	/// batches stop instead of writing rows for entries that are gone.
	/// Returns how many jobs were cancelled.
	pub async fn cancel_location_jobs(&self, location_id: Uuid) -> usize {
		let job_ids: Vec<JobId> = {
			let running_jobs = self.running_jobs.read().await;
			running_jobs
				.iter()
				.filter(|(_, job)| {
					job.location_scope == Some(location_id) && !job.handle.status().is_terminal()
				})
				.map(|(id, _)| *id)
				.collect()
		};

		let mut cancelled = 0;
		for job_id in job_ids {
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

	/// Resume a paused job
	pub async fn resume_job(&self, job_id: JobId) -> JobResult<()> {
		// First check if job exists in running jobs
		let job_info = {
			let running_jobs = self.running_jobs.read().await;
			if let Some(running_job) = running_jobs.get(&job_id) {
				// Check if job is paused
				let current_status = running_job.handle.status();
				if current_status != JobStatus::Paused {
					return Err(JobError::invalid_state(&format!(
						"Cannot resume job in {:?} state",
						current_status
					)));
				}
				#[cfg(feature = "wasm")]
				self.require_extension(&running_job.job_name).await?;
				None // Job is already in memory, just needs status update
			} else {
				// Job might be in database but not in memory
				drop(running_jobs);

				// Load job from database
				let job_record = database::jobs::Entity::find_by_id(job_id.to_string())
					.one(self.db.conn())
					.await?
					.ok_or_else(|| JobError::NotFound(format!("Job {} not found", job_id)))?;

				// Check if job is paused
				if job_record.status != JobStatus::Paused.to_string() {
					return Err(JobError::invalid_state(&format!(
						"Cannot resume job in {} state",
						job_record.status
					)));
				}
				#[cfg(feature = "wasm")]
				self.require_extension(&job_record.name).await?;

				// Deserialize action context from database if available
				let action_context = if let Some(context_data) = &job_record.action_context {
					rmp_serde::from_slice::<crate::infra::action::context::ActionContext>(
						context_data,
					)
					.ok()
				} else {
					None
				};

				Some((
					job_record.name.clone(),
					job_record.state.clone(),
					action_context,
				))
			}
		};

		// If job was not in memory, recreate and dispatch it
		if let Some((job_name, job_state, action_context)) = job_info {
			// Deserialize job from binary data
			info!(
				"RESUME_STATE_LOAD: Job {} loading {} bytes of state from database (manual resume)",
				job_id,
				job_state.len()
			);
			let names = DeviceNames::of_library(&self.context, Some(self.library_id)).await?;
			let erased_job = match job_from_row(&job_name, &job_state, &names) {
				Err(ambiguous @ JobError::AmbiguousDevice(_)) => {
					// It never can continue, so it does not stay paused.
					let error = ambiguous.to_string();
					self.mark_unresumed(job_id, &error).await;
					self.context.events.emit(Event::JobFailed {
						job_id: job_id.to_string(),
						job_type: job_name,
						device_id: crate::device::get_current_device_id(),
						error,
					});
					return Err(ambiguous);
				}
				read => read?,
			};
			info!("RESUME_STATE_LOAD: Job {} successfully deserialized {} bytes of state (manual resume)",
				job_id, job_state.len());

			// Update database status to Running
			use sea_orm::{ActiveModelTrait, ActiveValue::Set};
			let mut job_model = database::jobs::ActiveModel {
				id: Set(job_id.to_string()),
				status: Set(JobStatus::Running.to_string()),
				paused_at: Set(None),
				..Default::default()
			};
			job_model.update(self.db.conn()).await?;

			// Create channels
			let (status_tx, status_rx) = watch::channel(JobStatus::Running);
			let (progress_tx, progress_rx) = mpsc::unbounded_channel::<Progress>();
			let (broadcast_tx, broadcast_rx) = broadcast::channel::<Progress>(100);

			let latest_progress = Arc::new(Mutex::new(None));

			// Create progress forwarding task
			let broadcast_tx_clone = broadcast_tx.clone();
			let latest_progress_clone = latest_progress.clone();
			let event_bus = self.context.events.clone();
			let job_id_clone = job_id.clone();
			let job_type_str = job_name.clone();
			let device_id = self
				.context
				.device_manager
				.device_id()
				.unwrap_or_else(|_| uuid::Uuid::nil());
			tokio::spawn(async move {
				let mut progress_rx: mpsc::UnboundedReceiver<Progress> = progress_rx;
				let mut last_emit = std::time::Instant::now();
				let throttle_duration = std::time::Duration::from_millis(100);

				while let Some(progress) = progress_rx.recv().await {
					*latest_progress_clone.lock().await = Some(progress.clone());
					let _ = broadcast_tx_clone.send(progress.clone());

					// Throttle JobProgress events to prevent flooding the event bus
					let now = std::time::Instant::now();
					if now.duration_since(last_emit) < throttle_duration {
						continue;
					}
					last_emit = now;

					// Emit progress event
					event_bus.emit(Event::JobProgress {
						job_id: job_id_clone.to_string(),
						job_type: job_type_str.to_string(),
						device_id,
						progress: progress.as_percentage().unwrap_or(0.0) as f64,
						message: Some(progress.to_string()),
						generic_progress: None,
					});
				}
			});

			// Get library from context
			let library = self
				.context
				.libraries()
				.await
				.get_library(self.library_id)
				.await
				.ok_or_else(|| {
					JobError::invalid_state(&format!("Library {} not found", self.library_id))
				})?;

			// Get services from context
			let networking = self.context.get_networking().await;
			let volume_manager = Some(self.context.volume_manager.clone());

			// Create handle
			let handle = JobHandle {
				id: job_id,
				job_name: job_name.clone(),
				task_handle: Arc::new(Mutex::new(None)),
				status_rx,
				progress_rx: broadcast_rx,
				output: Arc::new(Mutex::new(None)),
			};

			// Create persistence completion channel
			let (persistence_complete_tx, persistence_complete_rx) =
				tokio::sync::oneshot::channel();

			let job_logging_config = self.file_logging(&library);
			self.context
				.job_owners
				.record(job_id, library.sharing_gate());
			// Create executor
			// Resumed jobs are always persistent (loaded from database)
			let location_scope = erased_job.location_scope();
			let executor = erased_job.create_executor(
				job_id,
				job_name.clone(),
				library,
				self.db.clone(),
				status_tx.clone(),
				progress_tx,
				broadcast_tx,
				Arc::new(DbCheckpointHandler {
					db: self.db.clone(),
				}),
				handle.output.clone(),
				networking,
				volume_manager,
				job_logging_config,
				self.context.job_logs_dir.clone(),
				Some(persistence_complete_tx),
				true,
			);

			// Dispatch to task system
			let task_handle = self
				.dispatcher
				.get_dispatcher()
				.dispatch_boxed(executor)
				.await
				.map_err(|e| JobError::task_system(format!("Failed to dispatch: {:?}", e)))?;

			// Track running job
			self.running_jobs.write().await.insert(
				job_id,
				RunningJob {
					handle: handle.clone(),
					task_handle,
					status_tx: status_tx.clone(),
					latest_progress,
					persistence_complete_rx: Some(persistence_complete_rx),
					job_name: job_name.clone(),
					dedup_key: None,
					location_scope,
					action_context,
					should_emit_events: true, // Manually resumed jobs were persisted, so they should emit events
				},
			);

			// Spawn cleanup monitor
			let running_jobs = self.running_jobs.clone();
			let job_id_clone = job_id.clone();
			let event_bus = self.context.events.clone();
			let failure_handle = handle.clone();
			let job_type_str = job_name.clone();
			let library_id_clone = self.library_id;
			let context = self.context.clone();
			let device_id = self
				.context
				.device_manager
				.device_id()
				.unwrap_or_else(|_| uuid::Uuid::nil());
			tokio::spawn(async move {
				let mut status_rx = status_tx.subscribe();
				while status_rx.changed().await.is_ok() {
					let status = *status_rx.borrow();
					match status {
						JobStatus::Completed => {
							let output = {
								let jobs = running_jobs.read().await;
								if let Some(job) = jobs.get(&job_id_clone) {
									job.handle
										.output
										.lock()
										.await
										.clone()
										.unwrap_or(Ok(JobOutput::Success))
								} else {
									Ok(JobOutput::Success)
								}
							};
							event_bus.emit(Event::JobCompleted {
								job_id: job_id_clone.to_string(),
								job_type: job_type_str.clone(),
								device_id,
								output: output.unwrap_or(JobOutput::Success),
							});

							// Trigger library statistics recalculation after job completion
							let library_id_for_stats = library_id_clone;
							let context_for_stats = context.clone();
							tokio::spawn(async move {
								if let Some(library) = context_for_stats
									.libraries()
									.await
									.get_library(library_id_for_stats)
									.await
								{
									if let Err(e) = library.recalculate_statistics().await {
										warn!(
											library_id = %library_id_for_stats,
											job_id = %job_id_clone,
											error = %e,
											"Failed to trigger library statistics recalculation after resumed job completion"
										);
									} else {
										debug!(
											library_id = %library_id_for_stats,
											job_id = %job_id_clone,
											"Triggered library statistics recalculation after resumed job completion"
										);
									}
								}
							});

							running_jobs.write().await.remove(&job_id_clone);
							info!("Resumed job {} completed", job_id_clone);
							break;
						}
						JobStatus::Failed => {
							event_bus.emit(Event::JobFailed {
								job_id: job_id_clone.to_string(),
								job_type: job_type_str.clone(),
								device_id,
								error: failure_reason(&failure_handle).await,
							});
							running_jobs.write().await.remove(&job_id_clone);
							info!("Resumed job {} failed", job_id_clone);
							break;
						}
						JobStatus::Cancelled => {
							event_bus.emit(Event::JobCancelled {
								job_id: job_id_clone.to_string(),
								job_type: job_type_str.clone(),
								device_id,
							});
							running_jobs.write().await.remove(&job_id_clone);
							info!("Resumed job {} cancelled", job_id_clone);
							break;
						}
						_ => {}
					}
				}
			});

			// Emit resume event
			let device_id = self
				.context
				.device_manager
				.device_id()
				.unwrap_or_else(|_| uuid::Uuid::nil());
			self.context.events.emit(Event::JobResumed {
				job_id: job_id.to_string(),
				device_id,
			});

			info!("Job {} resumed from database", job_id);
		} else {
			// Job is already in memory, just update status
			let device_id = self
				.context
				.device_manager
				.device_id()
				.unwrap_or_else(|_| uuid::Uuid::nil());
			let mut running_jobs = self.running_jobs.write().await;
			if let Some(running_job) = running_jobs.get_mut(&job_id) {
				// Pausing parked the task in the task system; without this the
				// status said running while nothing ran and the job never finished.
				running_job
					.task_handle
					.resume()
					.await
					.map_err(|e| JobError::Other(format!("Failed to resume task: {}", e).into()))?;

				running_job
					.status_tx
					.send(JobStatus::Running)
					.map_err(|e| {
						JobError::Other(format!("Failed to update status: {}", e).into())
					})?;

				// Update database
				use sea_orm::{ActiveModelTrait, ActiveValue::Set};
				let mut job_model = database::jobs::ActiveModel {
					id: Set(job_id.to_string()),
					status: Set(JobStatus::Running.to_string()),
					paused_at: Set(None),
					..Default::default()
				};
				job_model.update(self.db.conn()).await?;

				// Emit resume event
				self.context.events.emit(Event::JobResumed {
					job_id: job_id.to_string(),
					device_id,
				});

				info!("Job {} resumed", job_id);
			}
		}

		Ok(())
	}

	/// Shutdown the job manager
	pub async fn shutdown(&self) -> JobResult<()> {
		info!("Shutting down job manager");

		// First, pause all running jobs
		let job_ids: Vec<JobId> = self.running_jobs.read().await.keys().copied().collect();

		info!("Pausing {} running jobs before shutdown", job_ids.len());
		let mut paused_for_shutdown = Vec::new();
		for job_id in &job_ids {
			// Check if job is still running before pausing
			if let Some(running_job) = self.running_jobs.read().await.get(job_id) {
				let status = running_job.handle.status();
				let auto_resumes =
					AUTO_RESUME_AFTER_RESTART.contains(&running_job.job_name.as_str());
				if status == JobStatus::Running {
					info!("Pausing job {} for shutdown", job_id);
					match self.pause_job(*job_id).await {
						Ok(()) if auto_resumes => paused_for_shutdown.push(*job_id),
						Ok(()) => {}
						Err(e) => {
							warn!("Failed to pause job {} during shutdown: {}", job_id, e);
							// Continue with shutdown even if pause fails
						}
					}
				}
			}
		}

		// Signal shutdown
		let _ = self.shutdown_tx.send(true);

		// Wait for all jobs to finish pausing
		let start_time = tokio::time::Instant::now();
		let timeout = std::time::Duration::from_secs(30); // Increased timeout for large jobs
		let mut last_logged_count = 0;

		loop {
			let running_jobs = self.running_jobs.read().await;
			let total_count = running_jobs.len();

			// Count jobs that are actually still running (not paused)
			let still_running_count = running_jobs
				.values()
				.filter(|job| {
					let status = job.handle.status();
					status == JobStatus::Running
				})
				.count();

			if still_running_count == 0 {
				info!(
					"All jobs have been paused or stopped (total jobs: {}, still running: {})",
					total_count, still_running_count
				);
				break;
			}

			// Log progress every 5 seconds or when count changes
			if still_running_count != last_logged_count || start_time.elapsed().as_secs() % 5 == 0 {
				info!("Waiting for {} jobs to pause... ({:.1}s elapsed) (total jobs: {}, still running: {})",
					still_running_count, start_time.elapsed().as_secs_f32(), total_count, still_running_count);
				last_logged_count = still_running_count;
			}

			if start_time.elapsed() > timeout {
				warn!(
					"Timeout waiting for {} jobs to stop after {}s - forcing shutdown",
					still_running_count,
					timeout.as_secs()
				);

				// Log which jobs are still running
				for (job_id, running_job) in running_jobs.iter() {
					let status = running_job.handle.status();
					if status == JobStatus::Running {
						warn!("Job {} still running with status: {:?}", job_id, status);
					} else {
						info!(
							"Job {} has status: {:?} (not blocking shutdown)",
							job_id, status
						);
					}
				}
				break;
			}

			drop(running_jobs); // Release the lock before sleeping
			tokio::time::sleep(std::time::Duration::from_millis(500)).await;
		}

		// Wait for all paused jobs to complete state persistence
		info!("Waiting for job state persistence to complete...");
		let persistence_start_time = tokio::time::Instant::now();
		let persistence_timeout = std::time::Duration::from_secs(10); // Shorter timeout for persistence

		// Collect all persistence receivers
		let mut persistence_receivers = Vec::new();
		{
			let mut running_jobs = self.running_jobs.write().await;
			for (job_id, running_job) in running_jobs.iter_mut() {
				if let Some(rx) = running_job.persistence_complete_rx.take() {
					persistence_receivers.push((*job_id, rx));
				}
			}
		}

		info!(
			"Waiting for {} jobs to complete state persistence",
			persistence_receivers.len()
		);

		// Wait for all persistence operations to complete
		for (job_id, rx) in persistence_receivers {
			tokio::select! {
				result = rx => {
					match result {
						Ok(()) => {
							info!("Job {} completed state persistence", job_id);
						}
						Err(_) => {
							warn!("Job {} persistence channel closed without signal", job_id);
						}
					}
				}
				_ = tokio::time::sleep(persistence_timeout) => {
					warn!("Timeout waiting for job {} state persistence after {}s",
						job_id, persistence_timeout.as_secs());
					break;
				}
			}
		}

		let persistence_elapsed = persistence_start_time.elapsed();
		info!(
			"State persistence completed in {:.2}s",
			persistence_elapsed.as_secs_f32()
		);

		// Paused tasks still own completion senders until their workers shut down.
		if tokio::time::timeout(persistence_timeout, self.dispatcher.shutdown())
			.await
			.is_err()
		{
			warn!("Timed out waiting for task workers to stop");
		}

		// A paused job keeps its task, and the task keeps the library open in
		// memory, password included. A resume reads the job from the database.
		self.running_jobs.write().await.clear();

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
		use database::checkpoint;

		checkpoint::Entity::delete_by_id(job_id.to_string())
			.exec(self.db.conn())
			.await?;

		Ok(())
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
