//! Runs WASM extensions in a real Core.
//!
//! `test-extension` is the committed build of `extensions/test-extension` and shows that the
//! SDK works. Guests that misbehave are written as WebAssembly text in the test, because the
//! SDK exists to keep an extension from doing what they do.

#![allow(dead_code)]

use std::{
	future::Future,
	panic::{catch_unwind, resume_unwind, AssertUnwindSafe},
	path::{Path, PathBuf},
	sync::{mpsc, Arc},
	time::Duration,
};

use serde_json::{json, Value};
use tokio::sync::{broadcast, RwLock};
use wing_core::{
	infra::{
		event::{Event, EventSubscriber},
		extension::PluginManager,
		job::{error::JobError, types::JobId},
	},
	library::Library,
	Core,
};

/// No test waits longer than this for anything.
pub const PATIENCE: Duration = Duration::from_secs(60);

pub async fn in_time<T>(what: &str, future: impl Future<Output = T>) -> T {
	tokio::time::timeout(PATIENCE, future)
		.await
		.unwrap_or_else(|_| panic!("timed out: {what}"))
}

/// Runs a test on a runtime with one thread, and ends even when a guest does not.
///
/// `#[tokio::test]` waits for its blocking threads, so a guest that is not stopped would keep a
/// failed test from ending. And when a guest blocks the runtime itself, its timers stop too and
/// no timeout fires. Another thread ends the process then.
pub fn run(test: impl Future<Output = ()>) {
	let (done, ended) = mpsc::channel::<()>();
	std::thread::spawn(move || {
		if ended.recv_timeout(PATIENCE * 3) == Err(mpsc::RecvTimeoutError::Timeout) {
			eprintln!("the test runtime is blocked");
			std::process::abort();
		}
	});
	let runtime = tokio::runtime::Builder::new_current_thread()
		.enable_all()
		.build()
		.unwrap();
	let result = catch_unwind(AssertUnwindSafe(|| runtime.block_on(test)));
	runtime.shutdown_timeout(Duration::from_secs(5));
	drop(done);
	if let Err(panic) = result {
		resume_unwind(panic);
	}
}

pub struct Host {
	pub core: Arc<Core>,
	pub library: Arc<Library>,
	data: PathBuf,
}

impl Host {
	pub async fn start(data: &Path) -> Self {
		let core = in_time("start the core", Core::new(data.to_path_buf()))
			.await
			.expect("core starts");
		let library = in_time("find the default library", async {
			loop {
				if let Some(library) = core.libraries.list().await.first() {
					break library.clone();
				}
				tokio::time::sleep(Duration::from_millis(20)).await;
			}
		})
		.await;
		Self {
			core: Arc::new(core),
			library,
			data: data.to_path_buf(),
		}
	}

	pub async fn stop(self) {
		in_time("stop the core", self.core.shutdown())
			.await
			.expect("core stops");
	}

	pub fn plugins(&self) -> &Arc<RwLock<PluginManager>> {
		self.core.plugin_manager.as_ref().expect("plugin manager")
	}

	/// Copies `extensions/test-extension` into the data directory.
	pub fn install_test_extension(&self) {
		let source = Path::new(env!("CARGO_MANIFEST_DIR"))
			.parent()
			.unwrap()
			.join("extensions")
			.join("test-extension");
		let manifest = std::fs::read(source.join("manifest.json")).unwrap();
		self.install(
			"test-extension",
			&serde_json::from_slice(&manifest).unwrap(),
			&std::fs::read(source.join("test_extension.wasm")).unwrap(),
		);
	}

	pub fn install(&self, folder: &str, manifest: &Value, wasm: &[u8]) {
		let folder = self.data.join("extensions").join(folder);
		std::fs::create_dir_all(&folder).unwrap();
		std::fs::write(folder.join("manifest.json"), manifest.to_string()).unwrap();
		std::fs::write(folder.join(manifest["wasm_file"].as_str().unwrap()), wasm).unwrap();
	}

	/// Installs and loads a guest written as WebAssembly text. Its job is `<id>:run`.
	pub async fn load_guest(&self, id: &str, permissions: Value, wat: &str) {
		self.install(id, &manifest(id, permissions), wat.as_bytes());
		self.load(id).await;
	}

	pub async fn load(&self, id: &str) {
		in_time("load the extension", async {
			self.plugins().read().await.load_plugin(id).await
		})
		.await
		.expect("extension loads");
	}

	pub async fn dispatch(&self, job: &str, state: Value) -> RunningJob {
		let events = self.core.events.subscribe();
		let handle = self
			.library
			.jobs()
			.dispatch_by_name(job, state)
			.await
			.expect("job dispatches");
		self.follow(handle.id(), events)
	}

	/// Runs a job to its end. Returns its last progress message, or its error.
	pub async fn run(&self, job: &str, state: Value) -> Result<String, String> {
		self.dispatch(job, state).await.finish().await
	}

	/// Resumes a job and follows it. It may be over before the call returns.
	///
	/// `pause_job` returns when the job knows about the pause, and the task system finds the
	/// task only once the guest has stopped. So this tries again until then.
	pub async fn resume(&self, id: JobId) -> Result<RunningJob, JobError> {
		let events = self.core.events.subscribe();
		in_time("resume the job", async {
			loop {
				match self.library.jobs().resume_job(id).await {
					Err(JobError::Other(error)) if error.contains("task not found") => {
						tokio::time::sleep(Duration::from_millis(20)).await;
					}
					result => return result,
				}
			}
		})
		.await?;
		Ok(self.follow(id, events))
	}

	fn follow(&self, id: JobId, events: EventSubscriber) -> RunningJob {
		RunningJob {
			id,
			events,
			log: self.library.job_logs_dir().join(format!("{id}.log")),
		}
	}

	/// Cancels a job and waits until its guest returned, which is when its task ends.
	pub async fn cancel(&self, id: JobId) {
		in_time("cancel the job", self.library.jobs().cancel_job(id))
			.await
			.expect("job cancels");
	}
}

pub struct RunningJob {
	pub id: JobId,
	pub log: PathBuf,
	events: EventSubscriber,
}

/// The guest's own message in a progress event. A job that was resumed from the database
/// has it only in the text form of its progress.
fn message(event: Event) -> Result<String, Box<Event>> {
	match event {
		Event::JobProgress {
			generic_progress: Some(progress),
			..
		} => Ok(progress.message),
		Event::JobProgress {
			message: Some(message),
			..
		} => Ok(message),
		other => Err(Box::new(other)),
	}
}

impl RunningJob {
	async fn next_event(&mut self) -> Event {
		let id = self.id.to_string();
		in_time("an event of the job", async {
			loop {
				let event = match self.events.recv().await {
					Ok(event) => event,
					Err(broadcast::error::RecvError::Lagged(_)) => continue,
					Err(broadcast::error::RecvError::Closed) => panic!("the event bus closed"),
				};
				if let Event::JobProgress { job_id, .. }
				| Event::JobCompleted { job_id, .. }
				| Event::JobFailed { job_id, .. }
				| Event::JobCancelled { job_id, .. } = &event
				{
					if *job_id == id {
						return event;
					}
				}
			}
		})
		.await
	}

	/// The message of the next progress report.
	pub async fn progress(&mut self) -> String {
		message(self.next_event().await)
			.unwrap_or_else(|end| panic!("the job ended before it reported progress: {end:?}"))
	}

	/// The last progress message, or the error of the job.
	///
	/// The message comes from the log of the job. The event bus skips progress that arrives
	/// within 100 ms or together with the end. A job that was resumed after a restart has no
	/// log, so its message is empty.
	pub async fn finish(&mut self) -> Result<String, String> {
		loop {
			match self.next_event().await {
				Event::JobProgress { .. } => {}
				Event::JobCompleted { .. } => break,
				Event::JobFailed { error, .. } => return Err(error),
				other => panic!("unexpected end of the job: {other:?}"),
			}
		}
		let log = std::fs::read_to_string(&self.log).unwrap_or_default();
		let last = log.lines().rfind(|line| line.contains(" PROGRESS "));
		Ok(last
			.and_then(|line| line.split_once(&format!("{}: ", self.id)))
			.and_then(|(_, message)| message.rsplit_once(" - "))
			.map(|(message, _)| message.to_string())
			.unwrap_or_default())
	}
}

pub fn manifest(id: &str, permissions: Value) -> Value {
	json!({
		"id": id,
		"name": id,
		"version": "0.1.0",
		"description": "Test guest",
		"author": "WingDrive",
		"homepage": null,
		"wasm_file": "guest.wasm",
		"permissions": permissions,
	})
}

/// A guest with one job, `run`. `body` runs in it with the parameters `$ctx`, `$ctx_len`,
/// `$state` and `$state_len`, the locals `$i` and `$handle`, and must leave the exit code.
/// `data` holds data segments. Addresses from 1024 to 65536 are free for both.
pub fn guest(data: &str, body: &str) -> String {
	format!(
		r#"(module
	(import "wingdrive" "register_job"
		(func $register_job (param i32 i32 i32 i32 i32) (result i32)))
	(import "wingdrive" "wingdrive_log" (func $log (param i32 i32 i32)))
	(import "wingdrive" "job_report_progress" (func $progress (param f32 i32 i32)))
	(import "wingdrive" "job_checkpoint" (func $checkpoint (param i32 i32) (result i32)))
	(import "wingdrive" "job_check_interrupt" (func $check_interrupt (result i32)))
	(import "wingdrive" "job_fail" (func $fail (param i32 i32)))
	(memory (export "memory") 2)
	(data (i32.const 16) "run")
	{data}
	(global $heap (mut i32) (i32.const 65536))
	(func (export "wasm_alloc") (param $size i32) (result i32)
		(global.get $heap)
		(global.set $heap (i32.add (global.get $heap) (local.get $size))))
	(func (export "plugin_init") (result i32)
		(call $register_job
			(i32.const 16) (i32.const 3) (i32.const 16) (i32.const 3) (i32.const 1)))
	(func (export "run")
		(param $ctx i32) (param $ctx_len i32) (param $state i32) (param $state_len i32)
		(result i32)
		(local $i i32) (local $handle i64)
		{body}))"#
	)
}
