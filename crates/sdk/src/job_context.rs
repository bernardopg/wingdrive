//! Job execution context for extensions
//!
//! Provides the same capabilities as core jobs: progress, checkpoints, metrics, etc.
//! `run_export` is the body of every export that `#[job]` generates. It lives here and
//! not in the macro, so the macro only adapts the signature of the job function.

use std::future::Future;
use std::pin::pin;
use std::task::{Context, Poll, Waker};

use serde::{de::DeserializeOwned, Serialize};

use crate::types::{Error, Result};

// The host binds these calls to the job that it started, so none of them names a job.
#[link(wasm_import_module = "wingdrive")]
extern "C" {
	fn job_report_progress(progress: f32, message_ptr: *const u8, message_len: usize);
	fn job_checkpoint(state_ptr: *const u8, state_len: usize) -> i32;
	fn job_check_interrupt() -> i32;
	fn job_add_warning(message_ptr: *const u8, message_len: usize);
	fn job_increment_bytes(bytes: u64);
	fn job_increment_items(count: u64);
}

/// Runs a job function for the host and returns its exit code.
///
/// Called only by the exports that `#[job]` generates. The pointers come from the
/// host, which wrote the job context and the state into memory it got from
/// `wasm_alloc`. An interrupted job saves its state here, so a job function only
/// has to return [`Error::Interrupted`].
///
/// # Safety
///
/// Each pointer and length must name memory that holds for the whole call.
#[doc(hidden)]
pub unsafe fn run_export<S>(
	ctx_ptr: u32,
	ctx_len: u32,
	state_ptr: u32,
	state_len: u32,
	run: impl FnOnce(&JobContext, &mut S) -> Result<()>,
) -> i32
where
	S: Serialize + DeserializeOwned + Default,
{
	std::panic::set_hook(Box::new(|panic| {
		crate::ffi::report_failure(&panic.to_string())
	}));

	let ctx_json = unsafe { host_str(ctx_ptr, ctx_len) };
	let state_json = unsafe { host_str(state_ptr, state_len) };
	let result = ctx_json.and_then(|ctx_json| {
		let ctx = JobContext::from_params(ctx_json)?;
		let mut state = match state_json?.trim() {
			"" | "null" => S::default(),
			json => serde_json::from_str(json)
				.map_err(|e| Error::Deserialization(format!("job state: {e}")))?,
		};
		let result = run(&ctx, &mut state);
		if matches!(result, Err(Error::Interrupted)) {
			ctx.checkpoint(&state)?;
		}
		result
	});

	match result {
		Ok(()) => JobResult::Completed,
		Err(Error::Interrupted) => JobResult::Interrupted,
		Err(e) => {
			let message = e.to_string();
			crate::ffi::report_failure(&message);
			JobResult::Failed(message)
		}
	}
	.to_exit_code()
}

unsafe fn host_str<'a>(ptr: u32, len: u32) -> Result<&'a str> {
	if len == 0 {
		return Ok("");
	}
	let bytes = unsafe { std::slice::from_raw_parts(ptr as *const u8, len as usize) };
	std::str::from_utf8(bytes).map_err(|e| Error::Deserialization(e.to_string()))
}

/// Runs an async job function to its end.
///
/// Every host call answers before it returns, so a job never has to wait and one
/// poll is enough. A future that is still pending waits for something that nothing
/// in the guest can finish.
#[doc(hidden)]
pub fn block_on<T>(future: impl Future<Output = Result<T>>) -> Result<T> {
	match pin!(future).poll(&mut Context::from_waker(Waker::noop())) {
		Poll::Ready(result) => result,
		Poll::Pending => Err(Error::OperationFailed(
			"the job awaited something that never completes in an extension".into(),
		)),
	}
}

/// Context for job execution
///
/// Provides access to all job capabilities: progress, checkpoints, metrics, etc.
pub struct JobContext {
	job_id: [u8; 16],     // UUID bytes
	library_id: [u8; 16], // UUID bytes
}

impl JobContext {
	/// Create job context from parameters passed by Core
	pub fn from_params(ctx_json: &str) -> Result<Self> {
		let ctx: JobContextParams = serde_json::from_str(ctx_json)
			.map_err(|e| crate::types::Error::Deserialization(e.to_string()))?;

		// Parse UUIDs from strings
		let job_id = parse_uuid(&ctx.job_id)?;
		let library_id = parse_uuid(&ctx.library_id)?;

		Ok(Self { job_id, library_id })
	}

	/// Get job ID as bytes
	pub fn job_id_bytes(&self) -> &[u8; 16] {
		&self.job_id
	}

	/// Get library ID as bytes
	pub fn library_id_bytes(&self) -> &[u8; 16] {
		&self.library_id
	}

	/// Report progress (0.0 to 1.0)
	pub fn report_progress(&self, progress: f32, message: &str) {
		unsafe {
			job_report_progress(progress, message.as_ptr(), message.len());
		}
	}

	/// Save checkpoint with current state
	///
	/// The host writes the newest state at most every 250 ms, and always before a
	/// job pauses, so calling this often is cheap.
	pub fn checkpoint<S: Serialize>(&self, state: &S) -> Result<()> {
		let state_bytes = serde_json::to_vec(state)
			.map_err(|e| crate::types::Error::Serialization(e.to_string()))?;

		let result = unsafe { job_checkpoint(state_bytes.as_ptr(), state_bytes.len()) };

		if result == 0 {
			Ok(())
		} else {
			Err(crate::types::Error::OperationFailed(
				"Checkpoint failed".into(),
			))
		}
	}

	/// Check if job should pause or cancel
	/// Returns true if interrupted
	pub fn check_interrupt_sync(&self) -> bool {
		unsafe { job_check_interrupt() != 0 }
	}

	/// Check for interruption (async version)
	///
	/// Pass its error on with `?`. The host pauses or stops the job then.
	pub async fn check_interrupt(&self) -> crate::types::Result<()> {
		if self.check_interrupt_sync() {
			Err(crate::types::Error::Interrupted)
		} else {
			Ok(())
		}
	}

	/// Add a warning (non-fatal issue)
	pub fn add_warning(&self, message: &str) {
		unsafe {
			job_add_warning(message.as_ptr(), message.len());
		}
	}

	/// Track bytes processed (for metrics)
	pub fn increment_bytes(&self, bytes: u64) {
		unsafe {
			job_increment_bytes(bytes);
		}
	}

	/// Track items processed (for metrics)
	pub fn increment_items(&self, count: u64) {
		unsafe {
			job_increment_items(count);
		}
	}

	/// Access VDFS operations (includes data model CRUD)
	pub fn vdfs(&self) -> crate::vdfs::VdfsContext {
		crate::vdfs::VdfsContext
	}

	/// Access AI operations (machine learning inference)
	pub fn ai(&self) -> crate::ai::AiContext {
		crate::ai::AiContext
	}

	/// Access AI model registry (register ML models on install)
	pub fn ai_models(&self) -> crate::ai::AiModelRegistry {
		crate::ai::AiModelRegistry
	}

	/// Alias for ai_models() (for backward compatibility)
	pub fn models(&self) -> crate::ai::AiModelRegistry {
		self.ai_models()
	}

	/// Run a task (for job composition)
	pub async fn run<F, A, R, Fut>(&self, _task: F, _args: A) -> crate::types::Result<R>
	where
		F: Fn(crate::tasks::TaskContext, A) -> Fut,
		Fut: std::future::Future<Output = crate::tasks::TaskResult<R>>,
	{
		panic!("Execute task with checkpoint")
	}

	/// Report progress
	pub fn progress(&self, progress: crate::types::Progress) {
		match progress {
			crate::types::Progress::Indeterminate(msg) => {
				self.report_progress(0.0, &msg);
			}
			crate::types::Progress::Simple { fraction, message } => {
				self.report_progress(fraction, &message);
			}
			crate::types::Progress::Complete(msg) => {
				self.report_progress(1.0, &msg);
			}
		}
	}

	/// Check if sidecar exists
	pub fn sidecar_exists(
		&self,
		content_uuid: uuid::Uuid,
		kind: &str,
	) -> crate::types::Result<bool> {
		panic!("WASM host call")
	}

	/// Save sidecar
	pub async fn save_sidecar<T: serde::Serialize>(
		&self,
		content_uuid: uuid::Uuid,
		kind: &str,
		extension_id: &str,
		data: &T,
	) -> crate::types::Result<()> {
		panic!("WASM host call")
	}

	/// Access agent memory
	pub fn memory(&self) -> crate::agent::MemoryHandle<()> {
		panic!("Access agent memory")
	}

	/// Access extension config
	pub fn config<C>(&self) -> &C {
		panic!("Access config")
	}

	/// Send notification
	pub fn notify(&self) -> crate::agent::NotificationBuilder {
		crate::agent::NotificationBuilder::default()
	}

	/// Log a message
	pub fn log(&self, message: &str) {
		crate::ffi::log_info(message);
	}

	/// Log an error
	pub fn log_error(&self, message: &str) {
		crate::ffi::log_error(message);
	}
}

/// Parameters passed from Core to WASM job
#[derive(serde::Deserialize)]
struct JobContextParams {
	job_id: String,
	library_id: String,
}

/// Job execution result
pub enum JobResult {
	Completed,
	Interrupted,
	Failed(String),
}

impl JobResult {
	/// The code a job export returns to the host
	pub fn to_exit_code(&self) -> i32 {
		match self {
			JobResult::Completed => 0,
			JobResult::Interrupted => 1,
			JobResult::Failed(_) => 2,
		}
	}
}

fn parse_uuid(s: &str) -> Result<[u8; 16]> {
	// Simple UUID parsing (hyphen-separated hex)
	let s = s.replace("-", "");
	if s.len() != 32 {
		return Err(crate::types::Error::InvalidInput("Invalid UUID".into()));
	}

	let mut bytes = [0u8; 16];
	for i in 0..16 {
		let byte_str = &s[i * 2..i * 2 + 2];
		bytes[i] = u8::from_str_radix(byte_str, 16)
			.map_err(|_| crate::types::Error::InvalidInput("Invalid UUID hex".into()))?;
	}

	Ok(bytes)
}
