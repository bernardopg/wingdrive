//! # Host Functions
//!
//! The calls that a guest can make, imported by it from the module `wingdrive`. Each one
//! belongs to the invocation whose [`PluginEnv`] it receives, so a guest never names the
//! extension, the job or the library it acts for.
//!
//! The guest runs on a blocking thread, which is why these functions may wait for disks and
//! async operations. An error that a guest can handle, such as a denied path, comes back as
//! a negative code. A guest that breaks the interface or passes a limit is stopped with a
//! [`HostStop`].

use std::{
	path::Path,
	sync::Arc,
	time::{Duration, Instant},
};

use thiserror::Error;
use tokio::runtime::Handle;
use uuid::Uuid;
use wasmer::{FunctionEnvMut, Memory};

use super::{
	bridge,
	job_control::{JobControl, LogLevel},
	job_registry::ExtensionJobRegistry,
	limits::{FuelGauge, ResourceLimits},
	permissions::{CallRate, ExtensionPermissions},
	vdfs::{Vdfs, VdfsError},
};

/// Longest text kept of a log line, a progress message or an error.
const MAX_MESSAGE_BYTES: u32 = 4 * 1024;
/// Longest path, method or payload.
const MAX_ARGUMENT_BYTES: u32 = 1024 * 1024;
const MAX_STATE_BYTES: u32 = 16 * 1024 * 1024;
pub(super) const LOG_LINES_PER_MINUTE: usize = 600;
/// Job types that one extension can register.
const MAX_JOBS: usize = 100;

/// How long `plugin_init` may take.
const INIT_TIME: Duration = Duration::from_secs(30);
/// How long the host still answers a guest that was asked to stop.
const STOP_TIME: Duration = Duration::from_secs(5);

/// The permission to open and read files.
const READ_FILES: &str = "vdfs.read";

/// A reason to stop the guest at a host call. The guest sees a trap.
#[derive(Debug, Error)]
pub(super) enum HostStop {
	#[error("the guest passed memory that it does not own: {len} bytes at {ptr}")]
	BadPointer { ptr: u32, len: u32 },
	#[error("the guest passed text that is not UTF-8")]
	NotText,
	#[error("the guest passed {len} bytes where {limit} are allowed")]
	ArgumentTooLarge { len: u32, limit: u32 },
	#[error("{0} is only allowed in a job")]
	OutsideJob(&'static str),
	#[error("register_job is only allowed while the extension loads")]
	OutsideInit,
	#[error("the extension registers more than {MAX_JOBS} jobs")]
	TooManyJobs,
	#[error("the extension passed its limit of {0} calls in a minute")]
	CallRate(usize),
	#[error("the guest passed its limit of {limit} bytes for one answer, with {len}")]
	ResponseTooLarge { len: usize, limit: usize },
	#[error("plugin_init took longer than {} seconds", INIT_TIME.as_secs())]
	InitTooSlow,
	#[error("the guest did not stop when it was asked to")]
	IgnoredStop,
}

/// The job that an invocation runs, and what it may read for it.
pub(super) struct JobScope {
	pub control: Arc<JobControl>,
	pub library_id: Uuid,
	pub vdfs: Vdfs,
}

/// What the host knows about one invocation of a guest.
pub(super) struct PluginEnv {
	pub extension_id: String,
	pub core_context: Arc<crate::context::CoreContext>,
	pub api_dispatcher: Arc<crate::infra::api::ApiDispatcher>,
	pub permissions: ExtensionPermissions,
	pub limits: ResourceLimits,
	pub runtime: Handle,
	pub job_registry: Arc<ExtensionJobRegistry>,
	/// `None` while the extension loads.
	pub job: Option<JobScope>,
	pub started: Instant,
	pub log_rate: CallRate,
	/// The answer of the last call, until the guest takes it, with the grant it was read
	/// under. The text of an error belongs to no grant.
	pub response: Option<(Vec<u8>, Option<u64>)>,
	/// `None` until the module is instantiated, so a `start` function cannot use the host.
	pub memory: Option<Memory>,
	pub fuel: Option<Arc<FuelGauge>>,
}

type Env<'a> = FunctionEnvMut<'a, PluginEnv>;

/// Runs before every call. A job that nobody asked to stop gets its fuel back, so fuel
/// bounds the time between two calls and not the length of a job. `plugin_init` and a guest
/// that should stop get none, and only have the time set for them.
fn enter(env: &mut Env, call: &'static str) -> Result<(), HostStop> {
	let (data, mut store) = env.data_and_store_mut();
	let Some(job) = &data.job else {
		return if data.started.elapsed() > INIT_TIME {
			Err(HostStop::InitTooSlow)
		} else {
			Ok(())
		};
	};
	match job.control.stopping_for() {
		Some(time) if time > STOP_TIME => {
			tracing::warn!(extension = %data.extension_id, call, "Stopped a guest that ignored a request to stop");
			Err(HostStop::IgnoredStop)
		}
		Some(_) => Ok(()),
		None => {
			if let Some(fuel) = &data.fuel {
				fuel.refill(&mut store);
			}
			Ok(())
		}
	}
}

impl PluginEnv {
	fn job(&mut self, call: &'static str) -> Result<&mut JobScope, HostStop> {
		self.job.as_mut().ok_or(HostStop::OutsideJob(call))
	}

	/// Counts a call that reads, and checks that the manifest names it.
	fn authorize(&self, method: &str) -> Result<Result<(), VdfsError>, HostStop> {
		self.permissions.count_call().map_err(HostStop::CallRate)?;
		Ok(if self.permissions.can_call(method) {
			Ok(())
		} else {
			Err(VdfsError::Denied(format!(
				"the manifest does not ask for '{method}'"
			)))
		})
	}

	/// Turns a result into the number that the guest gets, and keeps the text of an error.
	fn answer(&mut self, result: Result<i64, VdfsError>) -> i64 {
		result.unwrap_or_else(|error| {
			tracing::debug!(extension = %self.extension_id, %error, "Refused a call of a guest");
			self.response = Some((error.to_string().into_bytes(), None));
			error.code().into()
		})
	}
}

/// Checks that a range belongs to the guest, before the host allocates or does any work for
/// it. The sum of two `u32` cannot overflow a `u64`.
fn check_range(env: &Env, ptr: u32, len: u32) -> Result<(), HostStop> {
	let owned = env
		.data()
		.memory
		.as_ref()
		.map_or(0, |memory| memory.view(env).data_size());
	if u64::from(ptr) + u64::from(len) <= owned {
		Ok(())
	} else {
		Err(HostStop::BadPointer { ptr, len })
	}
}

fn read_bytes(env: &Env, ptr: u32, len: u32) -> Result<Vec<u8>, HostStop> {
	check_range(env, ptr, len)?;
	let bad_pointer = || HostStop::BadPointer { ptr, len };
	let memory = env.data().memory.as_ref().ok_or_else(bad_pointer)?;
	let mut bytes = vec![0; len as usize];
	memory
		.view(env)
		.read(ptr.into(), &mut bytes)
		.map_err(|_| bad_pointer())?;
	Ok(bytes)
}

fn read_text(env: &Env, ptr: u32, len: u32, limit: u32) -> Result<String, HostStop> {
	if len > limit {
		return Err(HostStop::ArgumentTooLarge { len, limit });
	}
	String::from_utf8(read_bytes(env, ptr, len)?).map_err(|_| HostStop::NotText)
}

/// Reads a text for people. A long one is cut instead of refused.
fn read_message(env: &Env, ptr: u32, len: u32) -> Result<String, HostStop> {
	check_range(env, ptr, len)?;
	let bytes = read_bytes(env, ptr, len.min(MAX_MESSAGE_BYTES))?;
	Ok(String::from_utf8_lossy(&bytes).into_owned())
}

/// Copies an answer into a buffer that `check_range` accepted. Nothing arrives when the
/// grant it was read under is gone.
fn deliver(
	env: &mut Env,
	ptr: u32,
	bytes: &[u8],
	grant_id: Option<u64>,
) -> Result<Result<(), VdfsError>, HostStop> {
	let (data, store) = env.data_and_store_mut();
	let len = bytes.len() as u32;
	let bad_pointer = || HostStop::BadPointer { ptr, len };
	let view = data.memory.as_ref().ok_or_else(bad_pointer)?.view(&store);
	let copy = || {
		view.write(ptr.into(), bytes)
			.map_err(|_| HostStop::BadPointer { ptr, len })
	};
	match (grant_id, &data.job) {
		(None, _) => copy().map(Ok),
		(Some(grant_id), Some(job)) => match job.vdfs.deliver(grant_id, copy) {
			Ok(copied) => copied.map(Ok),
			Err(error) => Ok(Err(error)),
		},
		(Some(_), None) => Ok(Err(VdfsError::Expired)),
	}
}

/// Writes a line to the log of the job, or to the daemon log while the extension loads.
pub(super) fn wingdrive_log(mut env: Env, level: u32, ptr: u32, len: u32) -> Result<(), HostStop> {
	enter(&mut env, "wingdrive_log")?;
	let message = read_message(&env, ptr, len)?;
	let level = match level {
		0 => LogLevel::Debug,
		2 => LogLevel::Warning,
		3 => LogLevel::Error,
		_ => LogLevel::Info,
	};
	log(env.data_mut(), level, message);
	Ok(())
}

fn log(env: &mut PluginEnv, level: LogLevel, message: String) {
	let within_rate = env.log_rate.take();
	let extension = &env.extension_id;
	match (&env.job, level) {
		(Some(job), _) if !within_rate => job.control.report().dropped_lines += 1,
		(Some(job), level) => job.control.report().lines.push((level, message)),
		(None, _) if !within_rate => {}
		(None, LogLevel::Debug) => tracing::debug!(%extension, "{message}"),
		(None, LogLevel::Info) => tracing::info!(%extension, "{message}"),
		(None, LogLevel::Warning) => tracing::warn!(%extension, "{message}"),
		(None, LogLevel::Error) => tracing::error!(%extension, "{message}"),
	}
}

pub(super) fn job_report_progress(
	mut env: Env,
	progress: f32,
	ptr: u32,
	len: u32,
) -> Result<(), HostStop> {
	enter(&mut env, "job_report_progress")?;
	let message = read_message(&env, ptr, len)?;
	let job = env.data_mut().job("job_report_progress")?;
	let progress = if progress.is_nan() { 0.0 } else { progress };
	job.control.report().progress = Some((progress, message));
	Ok(())
}

/// Keeps the state of the job, as JSON. The job writes it to the database.
pub(super) fn job_checkpoint(mut env: Env, ptr: u32, len: u32) -> Result<i32, HostStop> {
	enter(&mut env, "job_checkpoint")?;
	let state = read_text(&env, ptr, len, MAX_STATE_BYTES)?;
	env.data_mut().job("job_checkpoint")?.control.report().state = Some(state);
	Ok(0)
}

/// Answers 0 to go on, 1 when the job is being paused and 2 when it is being cancelled.
pub(super) fn job_check_interrupt(mut env: Env) -> Result<i32, HostStop> {
	enter(&mut env, "job_check_interrupt")?;
	Ok(env
		.data_mut()
		.job("job_check_interrupt")?
		.control
		.stop_code())
}

pub(super) fn job_add_warning(mut env: Env, ptr: u32, len: u32) -> Result<(), HostStop> {
	enter(&mut env, "job_add_warning")?;
	let message = read_message(&env, ptr, len)?;
	env.data_mut().job("job_add_warning")?;
	log(env.data_mut(), LogLevel::Warning, message);
	Ok(())
}

pub(super) fn job_increment_bytes(mut env: Env, bytes: u64) -> Result<(), HostStop> {
	enter(&mut env, "job_increment_bytes")?;
	let mut report = env.data_mut().job("job_increment_bytes")?.control.report();
	report.bytes = report.bytes.saturating_add(bytes);
	Ok(())
}

pub(super) fn job_increment_items(mut env: Env, items: u64) -> Result<(), HostStop> {
	enter(&mut env, "job_increment_items")?;
	let mut report = env.data_mut().job("job_increment_items")?.control.report();
	report.items = report.items.saturating_add(items);
	Ok(())
}

/// Tells why the job fails, before the export returns its exit code or traps.
pub(super) fn job_fail(mut env: Env, ptr: u32, len: u32) -> Result<(), HostStop> {
	enter(&mut env, "job_fail")?;
	let message = read_message(&env, ptr, len)?;
	match &env.data().job {
		Some(job) => job.control.report().failure = Some(message),
		None => log(env.data_mut(), LogLevel::Error, message),
	}
	Ok(())
}

/// Opens a file for reading and answers with its handle, which ends with the invocation.
pub(super) fn vdfs_open(mut env: Env, ptr: u32, len: u32) -> Result<i64, HostStop> {
	enter(&mut env, "vdfs_open")?;
	let path = read_text(&env, ptr, len, MAX_ARGUMENT_BYTES)?;
	let data = env.data_mut();
	data.job("vdfs_open")?;
	let result = match data.authorize(READ_FILES)? {
		Ok(()) => data.job("vdfs_open")?.vdfs.open(Path::new(&path)),
		Err(denied) => Err(denied),
	};
	Ok(data.answer(result))
}

/// Answers with the size that the file had when it was opened.
pub(super) fn vdfs_size(mut env: Env, handle: i64) -> Result<i64, HostStop> {
	enter(&mut env, "vdfs_size")?;
	let data = env.data_mut();
	let size = data.job("vdfs_size")?.vdfs.size(handle);
	Ok(data.answer(size.map(|size| i64::try_from(size).unwrap_or(i64::MAX))))
}

/// Reads into a buffer of the guest and answers with the number of bytes, 0 at the end of
/// the file.
pub(super) fn vdfs_read(
	mut env: Env,
	handle: i64,
	offset: u64,
	ptr: u32,
	len: u32,
) -> Result<i64, HostStop> {
	enter(&mut env, "vdfs_read")?;
	check_range(&env, ptr, len)?;
	let limit = env.data().limits.response_bytes;
	let len = len as usize;
	if len > limit {
		return Err(HostStop::ResponseTooLarge { len, limit });
	}
	let data = env.data_mut();
	data.job("vdfs_read")?;
	let read = match data.authorize(READ_FILES)? {
		Ok(()) => data.job("vdfs_read")?.vdfs.read(handle, offset, len),
		Err(denied) => Err(denied),
	};
	let result = match read {
		Ok((bytes, grant_id)) => {
			deliver(&mut env, ptr, &bytes, Some(grant_id))?.map(|()| bytes.len() as i64)
		}
		Err(error) => Err(error),
	};
	Ok(env.data_mut().answer(result))
}

pub(super) fn vdfs_close(mut env: Env, handle: i64) -> Result<i64, HostStop> {
	enter(&mut env, "vdfs_close")?;
	let data = env.data_mut();
	let closed = data.job("vdfs_close")?.vdfs.close(handle);
	Ok(data.answer(closed.map(|()| 0)))
}

/// Runs an operation of the Wire registry in the library of the job, and answers with the
/// size of its JSON answer. The guest fetches it with `take_response`.
pub(super) fn wingdrive_call(
	mut env: Env,
	method_ptr: u32,
	method_len: u32,
	payload_ptr: u32,
	payload_len: u32,
) -> Result<i64, HostStop> {
	enter(&mut env, "wingdrive_call")?;
	let method = read_text(&env, method_ptr, method_len, MAX_ARGUMENT_BYTES)?;
	let payload = read_text(&env, payload_ptr, payload_len, MAX_ARGUMENT_BYTES)?;
	let data = env.data_mut();
	data.job("wingdrive_call")?;
	let allowed = data.authorize(&method)?;
	let (core_context, runtime) = (data.core_context.clone(), data.runtime.clone());
	let api_dispatcher = data.api_dispatcher.clone();
	let job = data.job("wingdrive_call")?;
	let result = allowed.and_then(|()| {
		runtime.block_on(bridge::call(
			core_context,
			&api_dispatcher,
			&job.vdfs,
			job.library_id,
			&method,
			&payload,
		))
	});
	let result = match result {
		Ok((answer, grant_id)) => {
			let (len, limit) = (answer.len(), data.limits.response_bytes);
			if len > limit {
				return Err(HostStop::ResponseTooLarge { len, limit });
			}
			data.response = Some((answer, Some(grant_id)));
			Ok(len as i64)
		}
		Err(error) => Err(error),
	};
	Ok(data.answer(result))
}

/// Copies the answer of the last call, or the text of its error, into a buffer of the guest
/// and forgets it. Answers with its size, which may be larger than the buffer.
pub(super) fn take_response(mut env: Env, ptr: u32, len: u32) -> Result<i64, HostStop> {
	enter(&mut env, "take_response")?;
	check_range(&env, ptr, len)?;
	let Some((bytes, grant_id)) = env.data_mut().response.take() else {
		return Ok(0);
	};
	let copied = &bytes[..bytes.len().min(len as usize)];
	let result = deliver(&mut env, ptr, copied, grant_id)?.map(|()| bytes.len() as i64);
	Ok(env.data_mut().answer(result))
}

/// Registers a job type under `<extension id>:<job name>`. Answers 0, or 1 when the
/// extension already has a job of that name.
pub(super) fn register_job(
	mut env: Env,
	name_ptr: u32,
	name_len: u32,
	export_ptr: u32,
	export_len: u32,
	resumable: u32,
) -> Result<i32, HostStop> {
	enter(&mut env, "register_job")?;
	if env.data().job.is_some() {
		return Err(HostStop::OutsideInit);
	}
	let name = read_text(&env, name_ptr, name_len, MAX_MESSAGE_BYTES)?;
	let export = read_text(&env, export_ptr, export_len, MAX_MESSAGE_BYTES)?;
	let env = env.data();
	let jobs = env.job_registry.list_jobs_for_extension(&env.extension_id);
	if jobs.len() >= MAX_JOBS {
		return Err(HostStop::TooManyJobs);
	}
	let registered =
		env.job_registry
			.register(env.extension_id.clone(), name, export, resumable != 0);
	match registered {
		Ok(()) => Ok(0),
		Err(error) => {
			tracing::error!(extension = %env.extension_id, "Failed to register job: {error}");
			Ok(1)
		}
	}
}
