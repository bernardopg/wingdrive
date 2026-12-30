//! # Job Life Cycle
//!
//! The only place that changes the state of a live job. The states, the ways between them and
//! what each one reports are a table in `docs/core/jobs.mdx`.
//!
//! Three parties move a job: the executor when it starts or stops for a pause, the supervisor
//! in the job manager when the task is over, and a person who pauses, resumes or cancels. A
//! transition checks the state it starts from and reports itself under one lock, so two of them
//! cannot both start from the same state, and their rows, log lines and events come in the same
//! order. The lock covers one job and is never held while someone waits for the job.

use std::{
	future::Future,
	sync::{
		atomic::{AtomicBool, Ordering},
		Arc,
	},
};

use tokio::sync::{mpsc, watch, Mutex};
use tokio_util::sync::CancellationToken;
use tracing::{debug, error, info, warn};
use uuid::Uuid;
use wing_task_system::{ExecStatus, TaskRemoteController};

use super::{
	database::{jobs::Model as Row, JobDb},
	error::{JobError, JobResult},
	handle::JobHandle,
	logger::FileJobLogger,
	output::JobOutput,
	progress::Progress,
	reporter::{Destination, ProgressReporter},
	types::{Interruption, JobId, JobStatus},
};
use crate::infra::event::{Event, EventBus};

/// Where a live job is. `JobStatus` is what everyone else sees of it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
	/// The task waits for a worker.
	Queued,
	/// Paused before a worker took the task, which is still in the queue. It parks itself when
	/// its turn comes.
	Held,
	Running,
	/// Asked to pause, and not stopped yet.
	Pausing {
		/// Whether the job knows that this is a pause. It keeps what it needs to go on then, so
		/// a cancel waits until it has stopped.
		told: bool,
	},
	/// The task system keeps the task until a resume.
	Paused,
	Cancelling,
	/// Nothing of the job runs in this process any more.
	Ended(JobStatus),
}

impl Phase {
	fn is_pausing(self) -> bool {
		matches!(self, Self::Pausing { .. })
	}
}

/// What became of a request to cancel.
#[derive(Debug)]
enum Asked {
	/// The job ends now. With its row, which that deletes.
	First(Option<Row>),
	/// Someone else asked before.
	Again,
	/// Ask again when the job has stopped for its pause.
	Later,
}

/// How the task of a job ended.
#[derive(Debug)]
pub(super) enum Outcome {
	Completed,
	Failed(JobError),
	Cancelled,
}

/// What a life cycle needs to know about its job.
pub(super) struct Identity {
	pub id: JobId,
	pub name: String,
	pub device_id: Uuid,
	/// Whether the job has a row.
	pub persists: bool,
	/// Whether clients hear of the job.
	pub emits: bool,
}

/// The state of one job from its dispatch to its end.
pub struct Lifecycle {
	id: JobId,
	name: String,
	device_id: Uuid,
	db: Option<Arc<JobDb>>,
	events: Option<Arc<EventBus>>,
	log: Option<Arc<FileJobLogger>>,
	progress: ProgressReporter,
	output: Arc<Mutex<Option<JobResult<JobOutput>>>>,
	status: watch::Sender<JobStatus>,
	phase: watch::Sender<Phase>,
	cancelled: CancellationToken,
	/// Whether the job knows that it was cancelled.
	told_cancel: AtomicBool,
	/// Held for one transition.
	transition: Mutex<()>,
	/// Held for a whole pause or resume, which puts these requests in the order of their arrival.
	requests: Mutex<()>,
}

impl Lifecycle {
	/// The life of a job that was just dispatched, the handle to it, and where it sends its
	/// progress.
	pub(super) fn new(
		identity: Identity,
		db: Arc<JobDb>,
		events: Arc<EventBus>,
		log: Option<Arc<FileJobLogger>>,
	) -> (Arc<Self>, JobHandle, mpsc::UnboundedSender<Progress>) {
		let Identity {
			id,
			name,
			device_id,
			persists,
			emits,
		} = identity;
		let db = persists.then_some(db);
		let events = emits.then_some(events);
		let (status, status_rx) = watch::channel(JobStatus::Queued);
		let (handles, progress_rx) = tokio::sync::broadcast::channel(100);
		let (progress_tx, reports) = mpsc::unbounded_channel();
		let output = Arc::default();
		let progress = ProgressReporter::start(
			Destination {
				id,
				name: name.clone(),
				device_id,
				db: db.clone(),
				events: events.clone(),
				handles,
			},
			reports,
		);
		let handle = JobHandle::new(
			id,
			name.clone(),
			Arc::default(),
			status_rx,
			progress_rx,
			Arc::clone(&output),
		);
		let life = Arc::new(Self {
			id,
			name,
			device_id,
			db,
			events,
			log,
			progress,
			output,
			status,
			phase: watch::channel(Phase::Queued).0,
			cancelled: CancellationToken::new(),
			told_cancel: AtomicBool::new(false),
			transition: Mutex::new(()),
			requests: Mutex::new(()),
		});
		(life, handle, progress_tx)
	}

	pub(super) fn log(&self) -> Option<Arc<FileJobLogger>> {
		self.log.clone()
	}

	pub(super) fn status(&self) -> watch::Receiver<JobStatus> {
		self.status.subscribe()
	}

	pub(super) fn latest_progress(&self) -> Option<Progress> {
		self.progress.latest()
	}

	fn phase(&self) -> Phase {
		*self.phase.borrow()
	}

	/// Whether clients hear of the job.
	pub(super) fn emits(&self) -> bool {
		self.events.is_some()
	}

	/// Whether the job has a row.
	pub(super) fn persists(&self) -> bool {
		self.db.is_some()
	}

	/// Why the job was interrupted. `None` when nobody asked it to stop.
	///
	/// A job asks when it has to know whether to clean up, and the answer holds. A cancel that
	/// comes after `Pause` ends the job like one that is paused already: what the job kept is
	/// cleaned up by `JobManager::clean_up`, once nothing of the job runs any more.
	pub(crate) fn interruption(&self) -> Option<Interruption> {
		let mut why = None;
		// Under the lock of the channel, so that the answer and a cancel cannot cross. Nobody
		// waits for this change.
		self.phase.send_if_modified(|phase| {
			why = match phase {
				Phase::Pausing { told } => {
					*told = true;
					Some(Interruption::Pause)
				}
				Phase::Cancelling => {
					self.told_cancel.store(true, Ordering::Release);
					Some(Interruption::Cancel)
				}
				_ => None,
			};
			false
		});
		why
	}

	/// Returns once someone cancels the job.
	pub(super) async fn cancelled(&self) {
		self.cancelled.cancelled().await;
	}

	fn write_log(&self, level: &str, line: &str) {
		if let Some(log) = &self.log {
			if let Err(e) = log.log(level, line) {
				debug!(job = %self.id, "Failed to write the job log: {e}");
			}
		}
	}

	fn emit(&self, event: impl FnOnce(String, String, Uuid) -> Event) {
		if let Some(events) = &self.events {
			events.emit(event(
				self.id.to_string(),
				self.name.clone(),
				self.device_id,
			));
		}
	}

	/// Runs `write` on the row of the job, if it has one. The job goes on when that fails: what
	/// it does matters more than its record, and a restart settles rows that are out of date.
	async fn row<F>(&self, write: impl FnOnce(Arc<JobDb>) -> F)
	where
		F: Future<Output = JobResult<()>>,
	{
		if let Some(db) = &self.db {
			if let Err(e) = write(Arc::clone(db)).await {
				error!(job = %self.id, "Failed to record the state of a job: {e}");
			}
		}
	}

	/// New to running. Called by the executor when a worker takes the task. When the job must
	/// not run, this is what its task has to return.
	pub(super) async fn start(&self) -> Result<(), ExecStatus> {
		let _one = self.transition.lock().await;
		match self.phase() {
			Phase::Queued => {}
			Phase::Held => {
				// Everything about this pause was reported when it was asked for.
				self.phase.send_replace(Phase::Paused);
				return Err(ExecStatus::Paused);
			}
			_ => return Err(ExecStatus::Canceled),
		}
		let id = self.id;
		self.row(async |db| db.update_status(id, JobStatus::Running).await)
			.await;
		info!(job = %self.id, name = %self.name, "Job started");
		self.write_log("INFO", &format!("Started {}", self.name));
		self.status.send_replace(JobStatus::Running);
		self.emit(|job_id, job_type, device_id| Event::JobStarted {
			job_id,
			job_type,
			device_id,
		});
		self.phase.send_replace(Phase::Running);
		Ok(())
	}

	pub(super) async fn set_output(&self, output: JobOutput) {
		*self.output.lock().await = Some(Ok(output));
	}

	/// Pause under way to paused. Called by the executor when the job stopped for an
	/// interruption, with a way to get the state that the job continues from. Returns what the
	/// task has to return.
	pub(super) async fn stopped(
		&self,
		state: impl FnOnce() -> JobResult<Vec<u8>>,
	) -> JobResult<ExecStatus> {
		self.progress.flush().await;
		let _one = self.transition.lock().await;
		if !self.phase().is_pausing() {
			return Ok(ExecStatus::Canceled);
		}
		let state = if self.persists() {
			Some(state()?)
		} else {
			None
		};
		self.report_pause(state).await;
		self.phase.send_replace(Phase::Paused);
		Ok(ExecStatus::Paused)
	}

	async fn report_pause(&self, state: Option<Vec<u8>>) {
		let (id, progress) = (self.id, self.progress.latest());
		self.row(async |db| db.record_pause(id, state, progress.as_ref()).await)
			.await;
		info!(job = %self.id, name = %self.name, "Job paused");
		self.write_log("INFO", "Paused");
		self.status.send_replace(JobStatus::Paused);
		self.emit(|job_id, _, device_id| Event::JobPaused { job_id, device_id });
	}

	async fn wait_for(&self, reached: impl Fn(Phase) -> bool) -> Phase {
		let mut phases = self.phase.subscribe();
		let phase = *phases
			.wait_for(|phase| reached(*phase))
			.await
			.expect("the sender lives in self");
		phase
	}

	/// Pauses the job. Returns when it has stopped, or an error when it ended instead.
	pub(super) async fn pause(&self, task: &TaskRemoteController) -> JobResult<()> {
		let _turn = self.requests.lock().await;
		{
			let _one = self.transition.lock().await;
			match self.phase() {
				Phase::Queued => {
					self.report_pause(None).await;
					self.phase.send_replace(Phase::Held);
					return Ok(());
				}
				Phase::Running => {
					self.status.send_replace(JobStatus::Paused);
					self.phase.send_replace(Phase::Pausing { told: false });
				}
				_ => return Err(self.refuse("pause")),
			}
		}
		let (asked, stopped) =
			tokio::join!(task.pause(), self.wait_for(|phase| !phase.is_pausing()));
		if let Err(e) = asked {
			warn!(job = %self.id, "The task system did not pause a job: {e}");
		}
		if stopped == Phase::Paused {
			Ok(())
		} else {
			Err(self.refuse("pause"))
		}
	}

	/// Resumes the job. It is new again: it runs when a worker takes it.
	pub(super) async fn resume(&self, task: &TaskRemoteController) -> JobResult<()> {
		// A pause that is under way has this until the job stopped.
		let _turn = self.requests.lock().await;
		let parked = {
			let _one = self.transition.lock().await;
			let parked = match self.phase() {
				Phase::Paused => true,
				Phase::Held => false,
				_ => return Err(self.refuse("resume")),
			};
			let id = self.id;
			self.row(async |db| db.record_resume(id).await).await;
			self.report_resume();
			self.phase.send_replace(Phase::Queued);
			parked
		};
		if parked {
			task.resume()
				.await
				.map_err(|e| JobError::task_system(format!("Failed to resume the job: {e}")))?;
		}
		Ok(())
	}

	/// Tells the clients of a new job, so that their lists have it while it waits for a worker.
	pub(super) fn report_queued(&self) {
		self.emit(|job_id, job_type, device_id| Event::JobQueued {
			job_id,
			job_type,
			device_id,
		});
	}

	/// Paused to new, for a job whose row says so already.
	pub(super) fn report_resume(&self) {
		info!(job = %self.id, name = %self.name, "Job resumed");
		self.write_log("INFO", "Resumed");
		self.status.send_replace(JobStatus::Queued);
		self.emit(|job_id, _, device_id| Event::JobResumed { job_id, device_id });
	}

	/// Cancels the job and returns when it has ended. Returns an error when it ended in another
	/// way first.
	///
	/// Returns the row of the job when the job itself did not hear of the cancel, because it
	/// waited for a worker, was paused, or never asked. The caller cleans up then. Only the
	/// first request gets it, so that nothing is cleaned up twice.
	pub(super) async fn cancel(&self, task: &TaskRemoteController) -> JobResult<Option<Row>> {
		let row = loop {
			match self.ask_to_cancel().await? {
				Asked::First(row) => break row,
				Asked::Again => break None,
				Asked::Later => {
					self.wait_for(|phase| !phase.is_pausing()).await;
				}
			}
		};
		// Stops a job that may be dropped. Any other one gets the interruption below.
		self.cancelled.cancel();
		let (asked, ()) = tokio::join!(task.cancel(), self.ended());
		if let Err(e) = asked {
			debug!(job = %self.id, "The task system did not cancel a job: {e}");
		}
		if self.phase() == Phase::Ended(JobStatus::Cancelled) {
			Ok(row.filter(|_| !self.told_cancel.load(Ordering::Acquire)))
		} else {
			Err(self.refuse("cancel"))
		}
	}

	/// Anything but over to cancelled, except while the job stops for a pause that it knows of.
	async fn ask_to_cancel(&self) -> JobResult<Asked> {
		let _one = self.transition.lock().await;
		match self.phase() {
			Phase::Ended(_) => return Err(self.refuse("cancel")),
			Phase::Cancelling => return Ok(Asked::Again),
			_ => {}
		}
		// The job can ask why it was interrupted at any moment, also right now.
		let cancels = self.phase.send_if_modified(|phase| {
			let later = matches!(phase, Phase::Pausing { told: true });
			if !later {
				*phase = Phase::Cancelling;
			}
			!later
		});
		if !cancels {
			return Ok(Asked::Later);
		}
		// The end of the job deletes the row, and waits for this transition.
		let row = match &self.db {
			Some(db) => db.get_job(self.id).await.unwrap_or_else(|e| {
				error!(job = %self.id, "Failed to read the row of a cancelled job: {e}");
				None
			}),
			None => None,
		};
		Ok(Asked::First(row))
	}

	/// Returns when nothing of the job runs any more.
	pub(super) async fn ended(&self) {
		self.wait_for(|phase| matches!(phase, Phase::Ended(_)))
			.await;
	}

	/// The last transition. Called by the supervisor when the task is over. `forget` takes the
	/// job out of the list of live jobs: a client reads the list when it hears of the end, and
	/// nothing would come after that to correct a list that still has the job.
	pub(super) async fn end(&self, outcome: Outcome, forget: impl Future<Output = ()>) {
		self.progress.flush().await;
		let _one = self.transition.lock().await;
		let id = self.id;
		let progress = self.progress.latest();
		let cancelled_by_request = self.phase() == Phase::Cancelling;
		let outcome = match outcome {
			// What stops a job for a cancel can look like an error to the job.
			Outcome::Failed(e) if cancelled_by_request => {
				self.write_log("WARN", &format!("Stopped with an error: {e}"));
				Outcome::Cancelled
			}
			outcome => outcome,
		};
		let status = match &outcome {
			Outcome::Completed => {
				let output = self.output.lock().await.clone();
				let done = output
					.and_then(Result::ok)
					.and_then(|output| output.as_progress());
				self.row(async |db| {
					db.delete_checkpoint(id).await?;
					db.update_status_and_progress(id, JobStatus::Completed, done.as_ref(), None)
						.await
				})
				.await;
				info!(job = %id, name = %self.name, "Job completed");
				self.write_log("INFO", "Completed");
				JobStatus::Completed
			}
			Outcome::Failed(e) => {
				*self.output.lock().await = Some(Err(e.clone()));
				let reason = Some(e.to_string());
				self.row(async |db| {
					db.update_status_and_progress(id, JobStatus::Failed, progress.as_ref(), reason)
						.await
				})
				.await;
				error!(job = %id, name = %self.name, "Job failed: {e}");
				self.write_log("ERROR", &format!("Failed: {e}"));
				JobStatus::Failed
			}
			Outcome::Cancelled => {
				self.row(async |db| {
					if cancelled_by_request {
						// It cannot continue, so nothing is kept to restart it.
						return db.delete_job(id).await;
					}
					// The job gave up by itself, for example because what it waited for ended.
					db.delete_checkpoint(id).await?;
					db.update_status_and_progress(id, JobStatus::Cancelled, progress.as_ref(), None)
						.await
				})
				.await;
				info!(job = %id, name = %self.name, "Job cancelled");
				self.write_log("INFO", "Cancelled");
				JobStatus::Cancelled
			}
		};
		forget.await;
		let output = self.output.lock().await.clone();
		self.status.send_replace(status);
		self.emit(|job_id, job_type, device_id| match outcome {
			Outcome::Completed => Event::JobCompleted {
				job_id,
				job_type,
				device_id,
				output: output.and_then(Result::ok).unwrap_or(JobOutput::Success),
			},
			Outcome::Failed(e) => Event::JobFailed {
				job_id,
				job_type,
				device_id,
				error: e.to_string(),
			},
			Outcome::Cancelled => Event::JobCancelled {
				job_id,
				job_type,
				device_id,
			},
		});
		self.phase.send_replace(Phase::Ended(status));
	}

	/// The process stops and the job does not. Its row says from where it goes on.
	pub(super) async fn leave(&self, forget: impl Future<Output = ()>) {
		let _one = self.transition.lock().await;
		forget.await;
		let status = *self.status.borrow();
		self.phase.send_replace(Phase::Ended(status));
	}

	fn refuse(&self, request: &str) -> JobError {
		let state = match self.phase() {
			Phase::Cancelling => "cancelled".to_string(),
			_ => self.status.borrow().to_string(),
		};
		JobError::invalid_state(format!("Cannot {request} a job that is {state}"))
	}
}

#[cfg(test)]
mod tests {
	use sea_orm::{ActiveModelTrait, ActiveValue::Set};

	use super::*;
	use crate::infra::job::database::{init_database, jobs};

	/// A job with a row that was asked to pause and has not stopped yet.
	struct Pausing {
		life: Arc<Lifecycle>,
		_channels: (JobHandle, mpsc::UnboundedSender<Progress>),
		_dir: tempfile::TempDir,
	}

	impl Pausing {
		async fn new() -> Self {
			let dir = tempfile::tempdir().unwrap();
			let db = init_database(&dir.path().join("jobs.db")).await.unwrap();
			let id = JobId::new();
			jobs::ActiveModel {
				id: Set(id.to_string()),
				name: Set("test".to_string()),
				state: Set(b"as dispatched".to_vec()),
				status: Set(JobStatus::Running.to_string()),
				priority: Set(0),
				created_at: Set(crate::timestamp::Timestamp::now()),
				..Default::default()
			}
			.insert(&db)
			.await
			.unwrap();
			let identity = Identity {
				id,
				name: "test".to_string(),
				device_id: Uuid::nil(),
				persists: true,
				emits: false,
			};
			let (life, handle, progress) =
				Lifecycle::new(identity, Arc::new(JobDb::new(db)), Arc::default(), None);
			life.status.send_replace(JobStatus::Paused);
			life.phase.send_replace(Phase::Pausing { told: false });
			Self {
				life,
				_channels: (handle, progress),
				_dir: dir,
			}
		}

		async fn stops(&self) -> ExecStatus {
			let state = || Ok(b"as it stopped".to_vec());
			self.life.stopped(state).await.unwrap()
		}
	}

	#[tokio::test]
	async fn a_job_learns_that_its_pause_became_a_cancel() {
		let job = Pausing::new().await;
		let Asked::First(Some(row)) = job.life.ask_to_cancel().await.unwrap() else {
			panic!("the job did not know of its pause yet");
		};
		assert_eq!(row.state, b"as dispatched");
		assert!(!job.life.told_cancel.load(Ordering::Acquire));

		assert_eq!(job.life.interruption(), Some(Interruption::Cancel));
		// What the job cleaned up now, nobody else cleans up.
		assert!(job.life.told_cancel.load(Ordering::Acquire));
		assert!(matches!(job.stops().await, ExecStatus::Canceled));
	}

	#[tokio::test]
	async fn a_cancel_after_the_answer_waits_until_the_job_is_paused() {
		let job = Pausing::new().await;
		assert_eq!(job.life.interruption(), Some(Interruption::Pause));
		let asked = job.life.ask_to_cancel().await.unwrap();
		assert!(matches!(asked, Asked::Later), "{asked:?}");
		// The answer holds while the job stops.
		assert_eq!(job.life.interruption(), Some(Interruption::Pause));
		assert!(matches!(job.stops().await, ExecStatus::Paused));

		// Whoever cancels now cleans up, with the state that the job stopped in.
		let Asked::First(Some(row)) = job.life.ask_to_cancel().await.unwrap() else {
			panic!("the job is paused");
		};
		assert_eq!(row.state, b"as it stopped");
		assert!(!job.life.told_cancel.load(Ordering::Acquire));
		// And nobody else does it once more.
		let asked = job.life.ask_to_cancel().await.unwrap();
		assert!(matches!(asked, Asked::Again), "{asked:?}");
	}

	#[tokio::test]
	async fn nobody_interrupted_a_job_that_runs() {
		let job = Pausing::new().await;
		job.life.phase.send_replace(Phase::Running);
		assert_eq!(job.life.interruption(), None);
	}
}
