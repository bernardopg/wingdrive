//! The life of a job, transition by transition.
//!
//! `docs/core/jobs.mdx` has the table of states. Each test makes some of its rows, or lets two
//! requests meet in one order. `StageJob` does nothing by itself: the test orders each step and
//! hears what the job did, so no order here depends on how fast something is.

#[macro_use]
#[path = "helpers/erased_job.rs"]
mod erased_job;

use std::{
	collections::HashMap,
	future::Future,
	path::{Path, PathBuf},
	sync::{Arc, Mutex, OnceLock},
	time::{Duration, Instant},
};

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use tempfile::TempDir;
use tokio::sync::mpsc;
use wing_core::{
	config::AppConfig,
	domain::addressing::WingPath,
	infra::{
		event::Event,
		job::{
			context::JobContext,
			error::{JobError, JobResult},
			generic_progress::GenericProgress,
			handle::JobHandle,
			output::JobOutput,
			progress::Progress,
			traits::{DynJob, Job, JobHandler},
			types::{Interruption, JobId, JobStatus},
		},
	},
	library::Library,
	ops::files::copy::{action::FileConflictResolution, CopyOptions, FileCopyJob},
	Core,
};

/// Far longer than anything here takes. Reaching it means that something never happens.
const PATIENCE: Duration = Duration::from_secs(20);

/// What a test tells a `StageJob` to do next.
#[derive(Debug)]
enum Order {
	Progress(f32),
	/// This many progress reports, with a pause after each hundred when it is not zero.
	Burst(u32, Duration),
	Log(String),
	/// Dispatches another job, on this stage.
	Dispatch(String),
	/// Takes a pause or a cancel, and works on until the next order.
	TakeInterrupt,
	/// Asks why it was interrupted.
	AskWhy,
	/// Stops for the interruption it took.
	Stop,
	Finish,
	Fail(&'static str),
	Panic,
}

/// What a `StageJob` tells its test.
#[derive(Debug, PartialEq)]
enum Said {
	Started,
	Interrupted,
	Why(Option<Interruption>),
	Done,
}

struct Stage {
	orders: mpsc::UnboundedSender<Order>,
	next_order: tokio::sync::Mutex<mpsc::UnboundedReceiver<Order>>,
	says: mpsc::UnboundedSender<Said>,
	said: tokio::sync::Mutex<mpsc::UnboundedReceiver<Said>>,
}

/// The stage of a job, by name. It outlives a restart of the core.
fn stage(name: &str) -> Arc<Stage> {
	static STAGES: OnceLock<Mutex<HashMap<String, Arc<Stage>>>> = OnceLock::new();
	STAGES
		.get_or_init(Default::default)
		.lock()
		.unwrap()
		.entry(name.to_string())
		.or_insert_with(|| {
			let (orders, next_order) = mpsc::unbounded_channel();
			let (says, said) = mpsc::unbounded_channel();
			Arc::new(Stage {
				orders,
				next_order: next_order.into(),
				says,
				said: said.into(),
			})
		})
		.clone()
}

impl Stage {
	fn order(&self, order: Order) {
		self.orders.send(order).unwrap();
	}

	async fn hears(&self, expected: Said) {
		let said = within("the job to answer", async {
			self.said.lock().await.recv().await.unwrap()
		});
		assert_eq!(said.await, expected);
	}

	/// Whether the job said anything since the last question.
	async fn is_silent(&self) -> bool {
		self.said.lock().await.try_recv().is_err()
	}
}

#[derive(Debug, Serialize, Deserialize)]
struct StageJob {
	stage: String,
	#[serde(default)]
	key: Option<String>,
}

impl Job for StageJob {
	const NAME: &'static str = "test_stage_job";
}

impl DynJob for StageJob {
	fn job_name(&self) -> &'static str {
		Self::NAME
	}

	fn dedup_key(&self) -> Option<String> {
		self.key.clone()
	}
}

fn progress(fraction: f32) -> Progress {
	Progress::generic(GenericProgress::new(fraction, "Rehearsal", "Playing"))
}

#[async_trait]
impl JobHandler for StageJob {
	type Output = JobOutput;

	async fn run(&mut self, ctx: JobContext<'_>) -> JobResult<JobOutput> {
		let stage = stage(&self.stage);
		let mut orders = stage.next_order.lock().await;
		stage.says.send(Said::Started).unwrap();
		loop {
			match orders.recv().await.unwrap() {
				Order::Progress(fraction) => ctx.progress(progress(fraction)),
				Order::Burst(steps, pause) => {
					for step in 1..=steps {
						ctx.progress(progress(step as f32 / steps as f32));
						if step % 100 == 0 {
							tokio::time::sleep(pause).await;
						}
					}
				}
				Order::Log(line) => ctx.log(line),
				Order::Dispatch(stage) => {
					let child = StageJob { stage, key: None };
					ctx.library().jobs().dispatch(child).await?;
				}
				Order::TakeInterrupt => {
					while ctx.check_interrupt().await.is_ok() {
						tokio::time::sleep(Duration::from_millis(1)).await;
					}
					stage.says.send(Said::Interrupted).unwrap();
					continue;
				}
				Order::AskWhy => {
					stage.says.send(Said::Why(ctx.interruption())).unwrap();
					continue;
				}
				Order::Stop => return Err(JobError::Interrupted),
				Order::Finish => return Ok(JobOutput::Success),
				Order::Fail(reason) => return Err(JobError::execution(reason)),
				Order::Panic => panic!("ordered by the test"),
			}
			stage.says.send(Said::Done).unwrap();
		}
	}
}

erased_job!(StageJob);

async fn within<T>(what: &str, future: impl Future<Output = T>) -> T {
	tokio::time::timeout(PATIENCE, future)
		.await
		.unwrap_or_else(|_| panic!("waited in vain for {what}"))
}

/// Lets every task that can go on do so, until all of them wait for the job.
async fn settle() {
	for _ in 0..200 {
		tokio::task::yield_now().await;
	}
}

/// Collects the events of every job.
struct Events(Arc<Mutex<Vec<(String, String)>>>);

impl Events {
	fn collect(core: &Core) -> Self {
		let seen = Arc::new(Mutex::new(Vec::new()));
		let mut events = core.events.subscribe();
		let sink = seen.clone();
		tokio::spawn(async move {
			while let Ok(event) = events.recv().await {
				let (id, text) = match event {
					Event::JobStarted { job_id, .. } => (job_id, "started".to_string()),
					Event::JobProgress {
						job_id,
						progress,
						generic_progress,
						..
					} => {
						let phase = generic_progress.map_or_else(
							|| "no phase".to_string(),
							|generic| format!("{}, {}", generic.phase, generic.message),
						);
						(job_id, format!("{progress:.2} {phase}"))
					}
					Event::JobPaused { job_id, .. } => (job_id, "paused".to_string()),
					Event::JobResumed { job_id, .. } => (job_id, "resumed".to_string()),
					Event::JobCompleted { job_id, .. } => (job_id, "completed".to_string()),
					Event::JobFailed { job_id, error, .. } => (job_id, format!("failed: {error}")),
					Event::JobCancelled { job_id, .. } => (job_id, "cancelled".to_string()),
					_ => continue,
				};
				sink.lock().unwrap().push((id, text));
			}
		});
		Self(seen)
	}

	fn of(&self, id: JobId) -> Vec<String> {
		let id = id.to_string();
		let seen = self.0.lock().unwrap();
		seen.iter()
			.filter(|(job, _)| *job == id)
			.map(|(_, text)| text.clone())
			.collect()
	}

	/// The events of a job once `last` arrived.
	async fn until(&self, id: JobId, last: &str) -> Vec<String> {
		within(&format!("the event '{last}'"), async {
			while self
				.of(id)
				.last()
				.is_none_or(|seen| !seen.starts_with(last))
			{
				tokio::time::sleep(Duration::from_millis(5)).await;
			}
		})
		.await;
		self.of(id)
	}
}

/// The event of a progress report, as `Events` writes it.
fn at(fraction: f32) -> String {
	format!("{fraction:.2} Rehearsal, Playing")
}

struct Fixture {
	core: Core,
	library: Arc<Library>,
	events: Events,
	name: String,
	temp: TempDir,
}

fn config(data_dir: &Path) -> AppConfig {
	let mut config = AppConfig::default_with_dir(data_dir.to_path_buf());
	config.services.networking_enabled = false;
	config
}

async fn start_core(data_dir: PathBuf, config: AppConfig) -> Core {
	tokio::fs::create_dir_all(&data_dir).await.unwrap();
	Core::new_with_config(data_dir, Some(config), None)
		.await
		.unwrap()
}

impl Fixture {
	async fn new(name: &str) -> Self {
		Self::with_config(name, |_| {}).await
	}

	async fn with_config(name: &str, change: impl FnOnce(&mut AppConfig)) -> Self {
		let temp = TempDir::new().unwrap();
		let data_dir = temp.path().join("core");
		let mut config = config(&data_dir);
		change(&mut config);
		let core = start_core(data_dir, config).await;
		let library = core.libraries.list().await[0].clone();
		Self {
			events: Events::collect(&core),
			core,
			library,
			name: name.to_string(),
			temp,
		}
	}

	/// Dispatches a job. It has started when its stage says so.
	async fn dispatch(&self, actor: &str) -> (JobHandle, Arc<Stage>) {
		let stage_name = format!("{}/{actor}", self.name);
		let handle = self
			.library
			.jobs()
			.dispatch(StageJob {
				stage: stage_name.clone(),
				key: None,
			})
			.await
			.unwrap();
		(handle, stage(&stage_name))
	}

	async fn start(&self, actor: &str) -> (JobHandle, Arc<Stage>) {
		let (handle, stage) = self.dispatch(actor).await;
		stage.hears(Said::Started).await;
		(handle, stage)
	}

	/// Occupies every worker, so that the next job stays in the queue.
	async fn occupy_workers(&self) -> Vec<(JobHandle, Arc<Stage>)> {
		let workers = std::thread::available_parallelism().map_or(1, |cores| cores.get() / 2);
		let mut busy = Vec::new();
		for worker in 0..workers.max(1) {
			busy.push(self.start(&format!("worker {worker}")).await);
		}
		busy
	}

	fn request(
		&self,
		id: JobId,
		request: Request,
	) -> tokio::task::JoinHandle<Result<(), JobError>> {
		let jobs = self.library.jobs().clone();
		tokio::spawn(async move {
			match request {
				Request::Pause => jobs.pause_job(id).await,
				Request::Resume => jobs.resume_job(id).await,
				Request::Cancel => jobs.cancel_job(id).await,
			}
		})
	}

	/// Asks for a pause and returns when the job took it but has not stopped for it yet.
	async fn pause_under_way(
		&self,
		id: JobId,
		stage: &Stage,
	) -> tokio::task::JoinHandle<Result<(), JobError>> {
		stage.order(Order::TakeInterrupt);
		let pause = self.request(id, Request::Pause);
		stage.hears(Said::Interrupted).await;
		settle().await;
		pause
	}

	/// The status and the error in the row of a job.
	async fn row(&self, id: JobId) -> Option<(String, Option<String>)> {
		let row = self.library.jobs().database().get_job(id).await.unwrap()?;
		Some((row.status, row.error_message))
	}

	async fn status_in_row(&self, id: JobId) -> Option<String> {
		self.row(id).await.map(|(status, _)| status)
	}

	/// The log file of a job without its time stamps, progress lines left out.
	fn log(&self, id: JobId) -> Vec<String> {
		let path = self.library.job_logs_dir().join(format!("{id}.log"));
		let text = std::fs::read_to_string(path).unwrap_or_default();
		text.lines()
			.filter_map(|line| line.split_once("] "))
			.map(|(_, line)| line.replace(&format!(" {id}"), ""))
			.filter(|line| !line.starts_with("PROGRESS"))
			.collect()
	}

	/// Ends the core and starts it again on the same data.
	async fn restart(self) -> Self {
		let Self {
			core,
			library,
			name,
			temp,
			..
		} = self;
		let library_id = library.id();
		within("the core to stop", core.shutdown()).await.unwrap();
		drop((library, core));
		let data_dir = temp.path().join("core");
		let config = config(&data_dir);
		let core = start_core(data_dir, config).await;
		let library = core.libraries.get_library(library_id).await.unwrap();
		Self {
			events: Events::collect(&core),
			core,
			library,
			name,
			temp,
		}
	}

	async fn finish(self) {
		within("the core to stop", self.core.shutdown())
			.await
			.unwrap();
	}
}

#[derive(Clone, Copy, Debug)]
enum Request {
	Pause,
	Resume,
	Cancel,
}

async fn answer(
	what: &str,
	request: tokio::task::JoinHandle<Result<(), JobError>>,
) -> Result<(), JobError> {
	within(what, request).await.unwrap()
}

#[tokio::test]
async fn a_job_reports_its_whole_life() {
	let f = Fixture::new("life").await;
	let (handle, stage) = f.start("job").await;
	let id = handle.id();
	assert_eq!(f.status_in_row(id).await.as_deref(), Some("running"));

	// Nothing follows this report, so it arrives only when the first one is not held back.
	stage.order(Order::Progress(0.25));
	assert_eq!(f.events.until(id, "0.25").await, ["started", &at(0.25)]);

	stage.hears(Said::Done).await;
	let pause = f.pause_under_way(id, &stage).await;
	stage.order(Order::Stop);
	answer("the pause", pause).await.unwrap();
	assert_eq!(handle.status(), JobStatus::Paused);
	assert_eq!(f.status_in_row(id).await.as_deref(), Some("paused"));

	f.library.jobs().resume_job(id).await.unwrap();
	stage.hears(Said::Started).await;
	stage.order(Order::Progress(1.0));
	stage.order(Order::Finish);
	within("the job to end", handle.wait()).await.unwrap();
	assert_eq!(f.status_in_row(id).await.as_deref(), Some("completed"));
	assert_eq!(
		f.events.until(id, "completed").await,
		[
			"started",
			&at(0.25),
			"paused",
			"resumed",
			"started",
			&at(1.0),
			"completed"
		]
	);
	assert_eq!(
		f.log(id),
		[
			"INFO: Started test_stage_job",
			"INFO: Paused",
			"INFO: Resumed",
			"INFO: Started test_stage_job",
			"INFO: Completed"
		]
	);
	f.finish().await;
}

#[tokio::test]
async fn the_last_progress_comes_right_before_every_end() {
	let f = Fixture::new("last progress").await;
	for (end, last) in [
		("finish", "completed"),
		("fail", "failed"),
		("cancel", "cancelled"),
		("pause", "paused"),
	] {
		let (handle, stage) = f.start(end).await;
		let id = handle.id();
		for step in [0.1, 0.2, 0.3] {
			stage.order(Order::Progress(step));
			stage.hears(Said::Done).await;
		}
		match end {
			"finish" => stage.order(Order::Finish),
			"fail" => stage.order(Order::Fail("out of paper")),
			_ => {
				stage.order(Order::TakeInterrupt);
				stage.order(Order::Stop);
				let request = if end == "pause" {
					Request::Pause
				} else {
					Request::Cancel
				};
				answer(end, f.request(id, request)).await.unwrap();
			}
		}
		let seen = f.events.until(id, last).await;
		assert_eq!(seen[..2], ["started", &at(0.1)], "{end}: {seen:?}");
		assert_eq!(seen[seen.len() - 2], at(0.3), "{end}: {seen:?}");
		let times = seen.iter().filter(|event| **event == at(0.3)).count();
		assert_eq!(times, 1, "{end}: {seen:?}");
	}
	f.finish().await;
}

#[tokio::test]
async fn a_job_of_50_ms_sends_its_first_and_its_last_progress() {
	let f = Fixture::new("50 ms").await;
	let (handle, stage) = f.dispatch("job").await;
	stage.order(Order::Burst(500, Duration::from_millis(10)));
	stage.order(Order::Finish);
	let seen = f.events.until(handle.id(), "completed").await;
	assert_eq!(seen[1], at(1.0 / 500.0), "{seen:?}");
	assert_eq!(seen[seen.len() - 2], at(1.0), "{seen:?}");
	f.finish().await;
}

#[tokio::test]
async fn a_job_with_100000_steps_does_not_flood_the_clients() {
	let f = Fixture::new("100000 steps").await;
	let (handle, stage) = f.start("job").await;
	let began = Instant::now();
	stage.order(Order::Burst(100_000, Duration::from_millis(1)));
	stage.hears(Said::Done).await;
	stage.order(Order::Finish);
	let seen = f.events.until(handle.id(), "completed").await;
	let took = began.elapsed();
	let events = seen.len() - 2;
	println!("100000 steps in {took:?} sent {events} progress events");
	assert_eq!(seen[1], at(0.0), "{seen:?}");
	assert_eq!(seen[seen.len() - 2], at(1.0), "{seen:?}");
	// One at once, one per 100 ms, and the last.
	let limit = 2 + took.as_millis() as usize / 100;
	assert!(events <= limit, "{events} events in {took:?}");
	f.finish().await;
}

/// Pause, then resume while the job still works on its last step.
#[tokio::test]
async fn a_resume_waits_for_a_pause_under_way() {
	let f = Fixture::new("resume waits").await;
	let (handle, stage) = f.start("job").await;
	let id = handle.id();
	let pause = f.pause_under_way(id, &stage).await;
	let resume = f.request(id, Request::Resume);
	settle().await;
	assert!(!resume.is_finished(), "the job has not stopped yet");
	stage.order(Order::Stop);
	answer("the pause", pause).await.unwrap();
	answer("the resume", resume).await.unwrap();
	stage.hears(Said::Started).await;
	stage.order(Order::Finish);
	within("the job to end", handle.wait()).await.unwrap();
	assert_eq!(
		f.events.until(id, "completed").await,
		["started", "paused", "resumed", "started", "completed"]
	);
	f.finish().await;
}

/// A pause returns only when the job stopped, so the resume that follows it finds it paused.
#[tokio::test]
async fn pause_followed_at_once_by_resume_continues_the_job() {
	let f = Fixture::new("pause then resume").await;
	let (handle, stage) = f.start("job").await;
	let jobs = f.library.jobs();
	for _ in 0..20 {
		stage.order(Order::TakeInterrupt);
		stage.order(Order::Stop);
		within("the pause", jobs.pause_job(handle.id()))
			.await
			.unwrap();
		within("the resume", jobs.resume_job(handle.id()))
			.await
			.unwrap();
		stage.hears(Said::Interrupted).await;
		stage.hears(Said::Started).await;
	}
	stage.order(Order::Finish);
	within("the job to end", handle.wait()).await.unwrap();
	f.finish().await;
}

/// Pause against the end of the job, and a resume that waits for that pause: the job reaches its
/// end before its next check.
#[tokio::test]
async fn a_job_that_ends_during_a_pause_is_not_paused() {
	let f = Fixture::new("end during pause").await;
	for (order, status, event) in [
		(Order::Finish, "completed", "completed"),
		(Order::Fail("out of paper"), "failed", "failed"),
	] {
		let (handle, stage) = f.start(status).await;
		let id = handle.id();
		let pause = f.request(id, Request::Pause);
		settle().await;
		let resume = f.request(id, Request::Resume);
		settle().await;
		stage.order(order);
		for (request, waiting) in [("the pause", pause), ("the resume", resume)] {
			let refused = answer(request, waiting).await;
			assert!(
				matches!(refused, Err(JobError::InvalidState(_))),
				"{request}: {refused:?}"
			);
		}
		let seen = f.events.until(id, event).await;
		settle().await;
		assert_eq!(f.events.of(id), seen, "something came after the end");
		assert_eq!(seen.len(), 2, "{seen:?}");
		assert_eq!(f.status_in_row(id).await.as_deref(), Some(status));
		// A resume that comes now finds a job that is over.
		let refused = f.library.jobs().resume_job(id).await;
		assert!(
			matches!(refused, Err(JobError::InvalidState(_))),
			"{refused:?}"
		);
	}
	f.finish().await;
}

/// Cancel against a pause: before the job stopped for the pause, and after.
#[tokio::test]
async fn a_cancel_ends_a_job_that_pauses_or_is_paused() {
	let f = Fixture::new("cancel and pause").await;

	let (handle, stage) = f.start("under way").await;
	let id = handle.id();
	let pause = f.pause_under_way(id, &stage).await;
	let cancel = f.request(id, Request::Cancel);
	settle().await;
	stage.order(Order::Stop);
	answer("the cancel", cancel).await.unwrap();
	let refused = answer("the pause", pause).await;
	assert!(
		matches!(refused, Err(JobError::InvalidState(_))),
		"{refused:?}"
	);
	assert_eq!(handle.status(), JobStatus::Cancelled);
	assert_eq!(
		f.events.until(id, "cancelled").await,
		["started", "cancelled"]
	);
	assert_eq!(f.row(id).await, None);
	assert_eq!(f.log(id).last().unwrap(), "INFO: Cancelled");

	let (handle, stage) = f.start("paused").await;
	let id = handle.id();
	stage.order(Order::TakeInterrupt);
	stage.order(Order::Stop);
	answer("the pause", f.request(id, Request::Pause))
		.await
		.unwrap();
	answer("the cancel", f.request(id, Request::Cancel))
		.await
		.unwrap();
	assert_eq!(handle.status(), JobStatus::Cancelled);
	assert_eq!(
		f.events.until(id, "cancelled").await,
		["started", "paused", "cancelled"]
	);
	assert_eq!(f.row(id).await, None);
	f.finish().await;
}

/// Cancel against a pause: a job that has not asked yet hears of the cancel, and one that knows
/// of its pause may keep what it needs to go on, and is cancelled when it has stopped.
#[tokio::test]
async fn a_job_knows_whether_it_was_paused_or_cancelled() {
	let f = Fixture::new("why").await;
	let (handle, stage) = f.start("not asked yet").await;
	let id = handle.id();
	stage.order(Order::AskWhy);
	stage.hears(Said::Why(None)).await;
	let pause = f.pause_under_way(id, &stage).await;
	let cancel = f.request(id, Request::Cancel);
	settle().await;
	stage.order(Order::AskWhy);
	stage.hears(Said::Why(Some(Interruption::Cancel))).await;
	stage.order(Order::Stop);
	answer("the cancel", cancel).await.unwrap();
	answer("the pause", pause).await.unwrap_err();
	assert_eq!(
		f.events.until(id, "cancelled").await,
		["started", "cancelled"]
	);

	let (handle, stage) = f.start("asked").await;
	let id = handle.id();
	let pause = f.pause_under_way(id, &stage).await;
	stage.order(Order::AskWhy);
	stage.hears(Said::Why(Some(Interruption::Pause))).await;
	let cancel = f.request(id, Request::Cancel);
	settle().await;
	stage.order(Order::AskWhy);
	stage.hears(Said::Why(Some(Interruption::Pause))).await;
	assert!(!cancel.is_finished(), "the job still runs");
	stage.order(Order::Stop);
	answer("the cancel", cancel).await.unwrap();
	// It was paused for a moment. Whether the pause sees that is open.
	let _ = answer("the pause", pause).await;
	assert_eq!(handle.status(), JobStatus::Cancelled);
	assert_eq!(
		f.events.until(id, "cancelled").await,
		["started", "paused", "cancelled"]
	);
	assert_eq!(f.row(id).await, None);
	f.finish().await;
}

/// Only its row knows of a copy that was paused before a restart. A cancel still puts back what
/// the copy was to replace.
#[tokio::test]
async fn a_paused_copy_is_taken_back_after_a_restart() {
	const FILES: usize = 300;

	let f = Fixture::new("paused copy").await;
	let (from, to) = (f.temp.path().join("from"), f.temp.path().join("to"));
	let (folder, place) = (from.join("photos"), to.join("photos"));
	std::fs::create_dir_all(&folder).unwrap();
	std::fs::create_dir_all(&to).unwrap();
	std::fs::write(&place, "the old file").unwrap();
	for file in 0..FILES {
		std::fs::write(
			folder.join(format!("{file:03}")),
			vec![file as u8; 64 << 10],
		)
		.unwrap();
	}
	let copy = FileCopyJob::from_paths(vec![WingPath::local(&folder)], WingPath::local(&to))
		.with_options(CopyOptions {
			overwrite: true,
			conflict_resolution: Some(FileConflictResolution::Overwrite),
			..Default::default()
		});
	let handle = f.library.jobs().dispatch(copy).await.unwrap();
	let id = handle.id();
	within("the first files", async {
		while !std::fs::read_dir(&place).is_ok_and(|files| files.count() > 2) {
			tokio::time::sleep(Duration::from_millis(1)).await;
		}
	})
	.await;
	answer("the pause", f.request(id, Request::Pause))
		.await
		.unwrap();
	assert!(place.is_dir(), "a pause keeps what arrived");
	drop(handle);

	let f = f.restart().await;
	assert_eq!(f.status_in_row(id).await.as_deref(), Some("paused"));
	answer("the cancel", f.request(id, Request::Cancel))
		.await
		.unwrap();
	assert_eq!(std::fs::read_to_string(&place).unwrap(), "the old file");
	assert_eq!(std::fs::read_dir(&to).unwrap().count(), 1);
	assert_eq!(f.row(id).await, None);
	f.finish().await;
}

/// Cancel against the end of the job: the job finishes before it notices the cancel.
#[tokio::test]
async fn a_cancel_that_comes_too_late_keeps_the_result() {
	let f = Fixture::new("late cancel").await;
	let (handle, stage) = f.start("job").await;
	let id = handle.id();
	let cancel = f.request(id, Request::Cancel);
	settle().await;
	stage.order(Order::Finish);
	let refused = answer("the cancel", cancel).await;
	assert!(
		matches!(refused, Err(JobError::InvalidState(_))),
		"{refused:?}"
	);
	assert_eq!(
		f.events.until(id, "completed").await,
		["started", "completed"]
	);
	assert_eq!(f.status_in_row(id).await.as_deref(), Some("completed"));

	// A job that stumbles over its cancel was cancelled. It did not fail.
	let (handle, stage) = f.start("stumbles").await;
	let id = handle.id();
	let cancel = f.request(id, Request::Cancel);
	settle().await;
	stage.order(Order::Fail("the encoder was killed"));
	answer("the cancel", cancel).await.unwrap();
	assert_eq!(
		f.events.until(id, "cancelled").await,
		["started", "cancelled"]
	);
	assert_eq!(f.row(id).await, None);
	f.finish().await;
}

/// Cancel against resume: the resume waits for a pause, and the cancel arrives last.
#[tokio::test]
async fn a_cancel_wins_over_a_resume_that_waits() {
	let f = Fixture::new("cancel and resume").await;
	let (handle, stage) = f.start("job").await;
	let id = handle.id();
	let pause = f.pause_under_way(id, &stage).await;
	let resume = f.request(id, Request::Resume);
	settle().await;
	let cancel = f.request(id, Request::Cancel);
	settle().await;
	stage.order(Order::Stop);
	answer("the cancel", cancel).await.unwrap();
	answer("the pause", pause).await.unwrap_err();
	answer("the resume", resume).await.unwrap_err();
	settle().await;
	assert_eq!(f.events.of(id), ["started", "cancelled"]);
	assert!(stage.is_silent().await, "the cancelled job ran again");

	// The other order: a job that was resumed and waits for a worker.
	let (handle, stage) = f.start("resumed").await;
	let id = handle.id();
	stage.order(Order::TakeInterrupt);
	stage.order(Order::Stop);
	answer("the pause", f.request(id, Request::Pause))
		.await
		.unwrap();
	stage.hears(Said::Interrupted).await;
	let busy = f.occupy_workers().await;
	answer("the resume", f.request(id, Request::Resume))
		.await
		.unwrap();
	answer("the cancel", f.request(id, Request::Cancel))
		.await
		.unwrap();
	assert_eq!(
		f.events.until(id, "cancelled").await,
		["started", "paused", "resumed", "cancelled"]
	);
	assert_eq!(f.row(id).await, None);
	for (worker, stage) in busy {
		stage.order(Order::Finish);
		within("a worker to end", worker.wait()).await.unwrap();
	}
	settle().await;
	assert!(stage.is_silent().await, "the cancelled job ran again");
	f.finish().await;
}

/// Resume against pause: the resumed job waits for a worker when the next pause arrives.
#[tokio::test]
async fn a_resumed_job_can_be_paused_before_it_starts() {
	let f = Fixture::new("resume and pause").await;
	let (handle, stage) = f.start("job").await;
	let id = handle.id();
	stage.order(Order::TakeInterrupt);
	stage.order(Order::Stop);
	answer("the pause", f.request(id, Request::Pause))
		.await
		.unwrap();
	stage.hears(Said::Interrupted).await;
	let busy = f.occupy_workers().await;
	answer("the resume", f.request(id, Request::Resume))
		.await
		.unwrap();
	assert_eq!(handle.status(), JobStatus::Queued, "no worker has it yet");
	answer("the second pause", f.request(id, Request::Pause))
		.await
		.unwrap();
	assert_eq!(handle.status(), JobStatus::Paused);
	assert_eq!(f.status_in_row(id).await.as_deref(), Some("paused"));

	// With free workers it still does not run, until it is resumed.
	for (worker, stage) in busy {
		stage.order(Order::Finish);
		within("a worker to end", worker.wait()).await.unwrap();
	}
	settle().await;
	assert!(stage.is_silent().await, "the paused job ran");
	answer("the second resume", f.request(id, Request::Resume))
		.await
		.unwrap();
	stage.hears(Said::Started).await;
	stage.order(Order::Finish);
	within("the job to end", handle.wait()).await.unwrap();
	assert_eq!(
		f.events.until(id, "completed").await,
		[
			"started",
			"paused",
			"resumed",
			"paused",
			"resumed",
			"started",
			"completed"
		]
	);
	f.finish().await;
}

#[tokio::test]
async fn a_new_job_can_be_cancelled_or_paused_before_it_starts() {
	let f = Fixture::new("new").await;
	let busy = f.occupy_workers().await;
	let (cancelled, cancelled_stage) = f.dispatch("cancelled").await;
	let (paused, paused_stage) = f.dispatch("paused").await;
	let jobs = f.library.jobs();
	within("the cancel", jobs.cancel_job(cancelled.id()))
		.await
		.unwrap();
	assert_eq!(f.events.until(cancelled.id(), "cancelled").await.len(), 1);
	assert_eq!(f.row(cancelled.id()).await, None);
	assert_eq!(f.log(cancelled.id()), ["INFO: Cancelled"]);

	within("the pause", jobs.pause_job(paused.id()))
		.await
		.unwrap();
	assert_eq!(
		f.status_in_row(paused.id()).await.as_deref(),
		Some("paused")
	);
	for (worker, stage) in busy {
		stage.order(Order::Finish);
		within("a worker to end", worker.wait()).await.unwrap();
	}
	settle().await;
	assert!(cancelled_stage.is_silent().await);
	assert!(paused_stage.is_silent().await);
	within("the resume", jobs.resume_job(paused.id()))
		.await
		.unwrap();
	paused_stage.hears(Said::Started).await;
	paused_stage.order(Order::Finish);
	within("the job to end", paused.wait()).await.unwrap();
	f.finish().await;
}

/// The same request twice: the second pause and resume find nothing to do, and a second
/// cancel waits for the same end.
#[tokio::test]
async fn equal_requests_do_not_disturb_each_other() {
	let f = Fixture::new("twice").await;
	let (handle, stage) = f.start("job").await;
	let id = handle.id();
	let first = f.pause_under_way(id, &stage).await;
	let second = f.request(id, Request::Pause);
	settle().await;
	stage.order(Order::Stop);
	answer("the first pause", first).await.unwrap();
	answer("the second pause", second).await.unwrap_err();
	let first = f.request(id, Request::Resume);
	let second = f.request(id, Request::Resume);
	let resumed = [
		answer("the first resume", first).await,
		answer("the second resume", second).await,
	];
	assert!(resumed[0].is_ok() && resumed[1].is_err(), "{resumed:?}");
	stage.hears(Said::Started).await;
	let first = f.request(id, Request::Cancel);
	let second = f.request(id, Request::Cancel);
	settle().await;
	stage.order(Order::TakeInterrupt);
	stage.order(Order::Stop);
	answer("the first cancel", first).await.unwrap();
	answer("the second cancel", second).await.unwrap();
	assert_eq!(
		f.events.until(id, "cancelled").await,
		["started", "paused", "resumed", "started", "cancelled"]
	);
	f.finish().await;
}

/// A job that takes its time to stop delays the request that waits for it, and nothing else.
#[tokio::test]
async fn other_jobs_go_on_while_one_is_stopping() {
	let f = Fixture::new("no lock").await;
	for request in [Request::Pause, Request::Cancel] {
		let (slow, slow_stage) = f.start(&format!("slow {request:?}")).await;
		let waiting = f.request(slow.id(), request);
		settle().await;
		assert!(!waiting.is_finished());

		let jobs = f.library.jobs();
		let (other, stage) = within("a new job", f.start(&format!("other {request:?}"))).await;
		let listed = within("the list of jobs", jobs.list_jobs(None))
			.await
			.unwrap();
		assert!(listed.iter().any(|job| job.id == slow.id().0));
		within("the running jobs", jobs.list_running_jobs()).await;
		let info = within("one job", jobs.get_job_info(slow.id().0)).await;
		assert!(info.unwrap().is_some());
		stage.order(Order::TakeInterrupt);
		stage.order(Order::Stop);
		within("the pause of another job", jobs.pause_job(other.id()))
			.await
			.unwrap();
		within("the cancel of another job", jobs.cancel_job(other.id()))
			.await
			.unwrap();
		assert!(!waiting.is_finished());

		slow_stage.order(Order::TakeInterrupt);
		slow_stage.order(Order::Stop);
		answer("the slow job", waiting).await.unwrap();
	}
	f.finish().await;
}

#[tokio::test]
async fn a_job_that_panics_has_failed() {
	let f = Fixture::new("panic").await;
	let (handle, stage) = f.start("job").await;
	stage.order(Order::Panic);
	within("the job to end", handle.wait()).await.unwrap_err();
	let seen = f.events.until(handle.id(), "failed").await;
	assert_eq!(seen.len(), 2, "{seen:?}");
	let (status, error) = f.row(handle.id()).await.unwrap();
	assert_eq!(status, "failed");
	assert!(error.is_some());
	assert!(f.library.jobs().get_job(handle.id()).await.is_none());
	f.finish().await;
}

/// JOB-004: such a job wrote no log, and its events had no phase.
#[tokio::test]
async fn a_job_resumed_after_a_restart_reports_like_a_new_one() {
	let f = Fixture::new("restart").await;
	let (handle, stage) = f.start("job").await;
	let id = handle.id();
	stage.order(Order::Log("before the restart".into()));
	stage.hears(Said::Done).await;
	stage.order(Order::TakeInterrupt);
	stage.order(Order::Stop);
	let f = f.restart().await;
	stage.hears(Said::Interrupted).await;
	assert_eq!(f.status_in_row(id).await.as_deref(), Some("paused"));

	f.library.jobs().resume_job(id).await.unwrap();
	stage.hears(Said::Started).await;
	stage.order(Order::Log("after the restart".into()));
	stage.order(Order::Progress(0.5));
	stage.order(Order::Progress(1.0));
	stage.order(Order::Finish);
	assert_eq!(
		f.events.until(id, "completed").await,
		["resumed", "started", &at(0.5), &at(1.0), "completed"]
	);
	assert_eq!(
		f.log(id),
		[
			"INFO: Started test_stage_job",
			"INFO: before the restart",
			"INFO: Paused",
			"INFO: Resumed",
			"INFO: Started test_stage_job",
			"INFO: after the restart",
			"INFO: Completed"
		]
	);
	f.finish().await;
}

/// Resume against resume and cancel, for a job that only has a row.
#[tokio::test]
async fn a_stored_job_continues_once() {
	let f = Fixture::new("stored").await;
	let (resumed, stage) = f.start("resumed").await;
	let (cancelled, cancelled_stage) = f.start("cancelled").await;
	for stage in [&stage, &cancelled_stage] {
		stage.order(Order::TakeInterrupt);
		stage.order(Order::Stop);
	}
	let (resumed, cancelled) = (resumed.id(), cancelled.id());
	let f = f.restart().await;
	stage.hears(Said::Interrupted).await;
	cancelled_stage.hears(Said::Interrupted).await;

	let requests = [Request::Resume, Request::Resume].map(|request| f.request(resumed, request));
	let mut accepted = 0;
	for request in requests {
		accepted += usize::from(answer("a resume", request).await.is_ok());
	}
	assert_eq!(accepted, 1);
	stage.hears(Said::Started).await;
	stage.order(Order::Finish);
	f.events.until(resumed, "completed").await;
	assert!(stage.is_silent().await, "the job ran twice");

	// The cancel ends the job whether the resume was first or not.
	let resume = f.request(cancelled, Request::Resume);
	let cancel = f.request(cancelled, Request::Cancel);
	cancelled_stage.order(Order::TakeInterrupt);
	cancelled_stage.order(Order::Stop);
	let _ = answer("the resume", resume).await;
	answer("the cancel", cancel).await.unwrap();
	f.events.until(cancelled, "cancelled").await;
	assert_eq!(f.row(cancelled).await, None);
	f.finish().await;
}

/// The same work, asked for twice at the same moment, is one job.
#[tokio::test]
async fn equal_dispatches_at_the_same_moment_are_one_job() {
	let f = Fixture::new("dedup").await;
	let jobs = f.library.jobs();
	for round in 0..100 {
		let stage_name = format!("dedup/{round}");
		let dispatch = || {
			jobs.dispatch(StageJob {
				stage: stage_name.clone(),
				key: Some(stage_name.clone()),
			})
		};
		let (first, second) = tokio::join!(dispatch(), dispatch());
		let (first, second) = (first.unwrap(), second.unwrap());
		assert_eq!(first.id(), second.id(), "round {round}");
		let rows = jobs.list_jobs(None).await.unwrap().len();
		assert_eq!(rows, round + 1, "round {round}");
		let stage = stage(&stage_name);
		stage.hears(Said::Started).await;
		stage.order(Order::Finish);
		within("the job to end", first.wait()).await.unwrap();
	}
	f.finish().await;
}

/// Cancel against the start of a job, dispatched as a value and by its name: a client sees the row
/// of a new job at once, and can cancel it before the task system knows the job.
#[tokio::test]
async fn a_job_that_is_cancelled_on_its_way_to_a_worker_does_not_run() {
	let f = Fixture::new("cancel at start").await;
	let jobs = f.library.jobs();
	for round in 0..200 {
		// For a job that starts before its cancel arrives.
		let actor = format!("round {round}");
		let stage = stage(&format!("{}/{actor}", f.name));
		stage.order(Order::TakeInterrupt);
		stage.order(Order::Stop);
		let cancel = async {
			loop {
				if let Some(job) = jobs.list_jobs(None).await.unwrap().first() {
					let id = JobId(job.id);
					return (id, jobs.cancel_job(id).await);
				}
				tokio::task::yield_now().await;
			}
		};
		let dispatch = async {
			if round % 2 == 0 {
				return f.dispatch(&actor).await.0;
			}
			let job = serde_json::json!({ "stage": format!("{}/{actor}", f.name) });
			jobs.dispatch_by_name(StageJob::NAME, job).await.unwrap()
		};
		let (handle, (id, cancelled)) =
			within("the cancel", async { tokio::join!(dispatch, cancel) }).await;
		cancelled.unwrap();
		assert_eq!(handle.id(), id);
		f.events.until(id, "cancelled").await;
		settle().await;
		let seen = f.events.of(id);
		assert!(
			seen == ["cancelled"] || seen == ["started", "cancelled"],
			"round {round}: {seen:?}"
		);
		assert_eq!(handle.status(), JobStatus::Cancelled, "round {round}");
		assert!(jobs.get_job(id).await.is_none(), "round {round}");
		assert_eq!(f.row(id).await, None);
	}
	f.finish().await;
}

/// Whoever makes a job live holds a lock for a moment. It must not be held by anyone who waits
/// for a job, because that job may need the lock to dispatch another one.
#[tokio::test]
async fn a_job_dispatches_another_while_others_wait_for_it() {
	let f = Fixture::new("child").await;
	let (parent, stage) = f.start("parent").await;
	let pause = f.pause_under_way(parent.id(), &stage).await;
	let resume = f.request(parent.id(), Request::Resume);
	let cancel = f.request(parent.id(), Request::Cancel);
	settle().await;
	let (other, other_stage) = within("another job", f.start("other")).await;

	stage.order(Order::Dispatch("child/child".into()));
	stage.hears(Said::Done).await;
	stage.order(Order::Stop);
	answer("the cancel", cancel).await.unwrap();
	answer("the pause", pause).await.unwrap_err();
	answer("the resume", resume).await.unwrap_err();

	// The child can be in the queue of the worker of either job.
	other_stage.order(Order::Finish);
	within("the other job", other.wait()).await.unwrap();
	let child = self::stage("child/child");
	child.hears(Said::Started).await;
	child.order(Order::Finish);
	f.finish().await;
}

/// A shutdown pauses the running jobs, which frees their workers for the jobs in the queue.
#[tokio::test]
async fn a_shutdown_keeps_the_jobs_that_did_not_start() {
	let f = Fixture::new("shutdown").await;
	let busy = f.occupy_workers().await;
	let (waiting, stage) = f.dispatch("waiting").await;
	let id = waiting.id();
	stage.order(Order::TakeInterrupt);
	stage.order(Order::Stop);
	for (_, stage) in &busy {
		stage.order(Order::TakeInterrupt);
		stage.order(Order::Stop);
	}
	drop((busy, waiting));
	let f = f.restart().await;
	assert_eq!(f.status_in_row(id).await.as_deref(), Some("paused"));
	f.library.jobs().cancel_job(id).await.unwrap();
	assert_eq!(f.events.until(id, "cancelled").await, ["cancelled"]);
	f.finish().await;
}

/// A list of jobs is read again at this event. Without it, a job that waits for a worker was
/// missing from the list until one was free.
#[tokio::test]
async fn a_new_job_is_announced_while_it_waits_for_a_worker() {
	let f = Fixture::new("announced").await;
	let busy = f.occupy_workers().await;
	let mut events = f.core.events.subscribe();
	let (waiting, stage) = f.dispatch("waiting").await;
	let id = waiting.id().to_string();
	let announced = within("the new job", async {
		loop {
			match events.recv().await.unwrap() {
				Event::JobQueued {
					job_id, job_type, ..
				} if job_id == id => return job_type,
				Event::JobStarted { job_id, .. } if job_id == id => panic!("started first"),
				_ => {}
			}
		}
	})
	.await;
	assert_eq!(announced, StageJob::NAME);
	let listed = f.library.jobs().list_jobs(Some(JobStatus::Queued)).await;
	assert!(listed.unwrap().iter().any(|job| job.id.to_string() == id));

	stage.order(Order::Finish);
	for (_, stage) in &busy {
		stage.order(Order::Finish);
	}
	f.events.until(waiting.id(), "completed").await;
	f.finish().await;
}

/// Every start turned the logs on again, whatever the setting said.
#[tokio::test]
async fn jobs_write_no_log_while_logs_are_turned_off() {
	let f = Fixture::with_config("no log", |config| config.job_logging.enabled = false).await;
	let run = async |actor: &str| {
		let (handle, stage) = f.start(actor).await;
		stage.order(Order::Finish);
		f.events.until(handle.id(), "completed").await;
		let logs = f.library.job_logs_dir();
		logs.join(format!("{}.log", handle.id())).exists()
	};
	assert!(!run("silent").await);

	// The setting counts for the next job, without a restart.
	let mut logging = f.core.context.job_logging();
	logging.enabled = true;
	f.core.context.set_job_logging(logging);
	assert!(run("logged").await);
	f.finish().await;
}

#[tokio::test]
async fn a_job_that_logs_without_end_keeps_its_file_below_the_limit() {
	const LIMIT: u64 = 16 * 1024;
	let f = Fixture::with_config("endless log", |config| {
		config.job_logging.max_file_size = LIMIT;
	})
	.await;
	let (handle, stage) = f.start("job").await;
	let id = handle.id();
	let path = f.library.job_logs_dir().join(format!("{id}.log"));
	for line in 0..2_000 {
		stage.order(Order::Log(format!("line {line}")));
		stage.hears(Said::Done).await;
		let size = std::fs::metadata(&path).unwrap().len();
		assert!(size <= LIMIT, "{size} bytes after line {line}");
	}
	stage.order(Order::Finish);
	f.events.until(id, "completed").await;
	let log = f.log(id);
	assert_eq!(
		log[..2],
		["INFO: Started test_stage_job", "INFO: line 0"],
		"the beginning is gone"
	);
	assert_eq!(
		log[log.len() - 2..],
		["INFO: line 1999", "INFO: Completed"],
		"the newest part is gone"
	);
	f.finish().await;
}
