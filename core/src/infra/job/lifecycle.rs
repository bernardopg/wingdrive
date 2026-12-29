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

use std::{future::Future, sync::Arc};

use tokio::sync::{mpsc, watch, Mutex};
use tokio_util::sync::CancellationToken;
use tracing::{debug, error, info, warn};
use uuid::Uuid;
use wing_task_system::{ExecStatus, TaskRemoteController};

use super::{
	database::JobDb,
	error::{JobError, JobResult},
	handle::JobHandle,
	logger::FileJobLogger,
	output::JobOutput,
	progress::Progress,
	reporter::{Destination, ProgressReporter},
	types::{JobId, JobStatus},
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
	/// Asked to pause, and not at its next check yet.
	Pausing,
	/// The task system keeps the task until a resume.
	Paused,
	Cancelling {
		/// See `Lifecycle::cancel`.
		heard: bool,
	},
	/// Nothing of the job runs in this process any more.
	Ended(JobStatus),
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
		if self.phase() != Phase::Pausing {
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
					// The job reads this to tell a pause from a cancel once it is interrupted.
					self.status.send_replace(JobStatus::Paused);
					self.phase.send_replace(Phase::Pausing);
				}
				_ => return Err(self.refuse("pause")),
			}
		}
		let (asked, stopped) =
			tokio::join!(task.pause(), self.wait_for(|phase| phase != Phase::Pausing));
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
	/// Says whether the job itself heard of the cancel and could act on it, for example tell
	/// another device. Only a running job does. Of a job that waits for a worker or is paused
	/// nothing runs, and one that was asked to pause takes any interruption for that pause.
	pub(super) async fn cancel(&self, task: &TaskRemoteController) -> JobResult<bool> {
		let heard = {
			let _one = self.transition.lock().await;
			let heard = match self.phase() {
				Phase::Ended(_) => return Err(self.refuse("cancel")),
				Phase::Cancelling { heard } => heard,
				Phase::Running => true,
				Phase::Queued | Phase::Held | Phase::Pausing | Phase::Paused => false,
			};
			self.phase.send_replace(Phase::Cancelling { heard });
			heard
		};
		// Stops a job that may be dropped. Any other one gets the interruption below.
		self.cancelled.cancel();
		let (asked, ()) = tokio::join!(task.cancel(), self.ended());
		if let Err(e) = asked {
			debug!(job = %self.id, "The task system did not cancel a job: {e}");
		}
		if self.phase() == Phase::Ended(JobStatus::Cancelled) {
			Ok(heard)
		} else {
			Err(self.refuse("cancel"))
		}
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
		let cancelled_by_request = matches!(self.phase(), Phase::Cancelling { .. });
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
			Phase::Cancelling { .. } => "cancelled".to_string(),
			_ => self.status.borrow().to_string(),
		};
		JobError::invalid_state(format!("Cannot {request} a job that is {state}"))
	}
}
