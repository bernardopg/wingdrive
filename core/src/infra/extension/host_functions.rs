//! # Host Functions
//!
//! The calls that a guest can make, imported by it from the module `wingdrive`. Each one
//! belongs to the invocation whose [`PluginEnv`] it receives, so a guest never names the
//! job or the extension it acts for.
//!
//! The guest runs on a blocking thread, which is why these functions may wait for async
//! operations. A guest that breaks the interface is stopped with a [`HostStop`]: it is
//! broken, and going on would only hide that.

use std::sync::Arc;

use thiserror::Error;
use tokio::runtime::Handle;
use uuid::Uuid;
use wasmer::{FunctionEnvMut, Memory, MemoryView, WasmPtr};

use super::{
	job_control::{JobControl, LogLevel},
	job_registry::ExtensionJobRegistry,
	permissions::ExtensionPermissions,
};

/// Longest text kept of a log line, a progress message or an error.
const MAX_MESSAGE_BYTES: u32 = 4 * 1024;

/// A reason to stop the guest at a host call. The guest sees a trap.
#[derive(Debug, Error)]
pub(super) enum HostStop {
	#[error("the guest passed memory that it does not own: {len} bytes at {ptr}")]
	BadPointer { ptr: u32, len: u32 },
	#[error("the guest passed text that is not UTF-8")]
	NotText,
	#[error("{0} is only allowed in a job")]
	OutsideJob(&'static str),
	#[error("register_job is only allowed while the extension loads")]
	OutsideInit,
}

/// What the host knows about one invocation of a guest.
pub(super) struct PluginEnv {
	pub extension_id: String,
	pub core_context: Arc<crate::context::CoreContext>,
	pub api_dispatcher: Arc<crate::infra::api::ApiDispatcher>,
	pub permissions: ExtensionPermissions,
	pub runtime: Handle,
	pub job_registry: Arc<ExtensionJobRegistry>,
	/// The job that this invocation runs. `None` while the extension loads.
	pub job: Option<Arc<JobControl>>,
	/// `None` until the module is instantiated, so a `start` function cannot use the host.
	pub memory: Option<Memory>,
}

impl PluginEnv {
	fn job(&self, call: &'static str) -> Result<&JobControl, HostStop> {
		self.job.as_deref().ok_or(HostStop::OutsideJob(call))
	}
}

/// THE MAIN HOST FUNCTION - Generic Wire RPC
///
/// This is the ONLY function WASM extensions need to call WingDrive operations.
/// It routes calls to the existing Wire operation registry.
///
/// # Arguments
/// - `method_ptr`, `method_len`: Wire method string (e.g., "query:ai.ocr")
/// - `library_id_ptr`: 0 for None, or pointer to 16 UUID bytes
/// - `payload_ptr`, `payload_len`: JSON payload string
///
/// # Returns
/// Pointer to result JSON string in WASM memory (or 0 on error)
pub(super) fn wingdrive_call(
	mut env: FunctionEnvMut<PluginEnv>,
	method_ptr: WasmPtr<u8>,
	method_len: u32,
	library_id_ptr: u32,
	payload_ptr: WasmPtr<u8>,
	payload_len: u32,
) -> u32 {
	let (plugin_env, mut store) = env.data_and_store_mut();

	// Get memory view from environment
	let Some(memory) = plugin_env.memory.clone() else {
		return 0;
	};
	let memory_view = memory.view(&store);

	// 1. Read method string from WASM memory
	let method = match read_string_from_wasm(&memory_view, method_ptr, method_len) {
		Ok(m) => m,
		Err(e) => {
			tracing::error!("Failed to read method string: {}", e);
			return 0;
		}
	};

	// 2. Read library_id (0 = None)
	let library_id = if library_id_ptr == 0 {
		None
	} else {
		match read_uuid_from_wasm(&memory_view, WasmPtr::new(library_id_ptr)) {
			Ok(uuid) => Some(uuid),
			Err(e) => {
				tracing::error!("Failed to read library UUID: {}", e);
				return 0;
			}
		}
	};

	// 3. Read payload JSON
	let payload_str = match read_string_from_wasm(&memory_view, payload_ptr, payload_len) {
		Ok(s) => s,
		Err(e) => {
			tracing::error!("Failed to read payload: {}", e);
			return 0;
		}
	};

	let payload_json: serde_json::Value = match serde_json::from_str(&payload_str) {
		Ok(json) => json,
		Err(e) => {
			tracing::error!("Failed to parse payload JSON: {}", e);
			return write_error_to_memory(&memory, &mut store, &format!("Invalid JSON: {}", e));
		}
	};

	// 4. Permission check
	let auth_result = plugin_env
		.runtime
		.block_on(plugin_env.permissions.authorize(&method, library_id));

	if let Err(e) = auth_result {
		tracing::warn!(
			extension = %plugin_env.extension_id,
			method = %method,
			"Permission denied: {}",
			e
		);
		return write_error_to_memory(&memory, &mut store, &format!("Permission denied: {}", e));
	}

	tracing::debug!(
		extension = %plugin_env.extension_id,
		method = %method,
		library_id = ?library_id,
		"Extension calling operation"
	);

	// 5. Call operation handlers directly (same as execute_json_operation does)
	let result = plugin_env.runtime.block_on(async {
		// Create base session
		let base_session = match plugin_env.api_dispatcher.create_base_session() {
			Ok(s) => s,
			Err(e) => return Err(e),
		};

		// Try library queries
		if let Some(handler) = crate::infra::wire::registry::LIBRARY_QUERIES.get(method.as_str()) {
			let lib_id = library_id.ok_or_else(|| "Library ID required".to_string())?;
			let session = base_session.with_library(lib_id);
			return handler(plugin_env.core_context.clone(), session, payload_json).await;
		}

		// Try core queries
		if let Some(handler) = crate::infra::wire::registry::CORE_QUERIES.get(method.as_str()) {
			return handler(plugin_env.core_context.clone(), base_session, payload_json).await;
		}

		// Try library actions
		if let Some(handler) = crate::infra::wire::registry::LIBRARY_ACTIONS.get(method.as_str()) {
			let lib_id = library_id.ok_or_else(|| "Library ID required".to_string())?;
			let session = base_session.with_library(lib_id);
			return handler(plugin_env.core_context.clone(), session, payload_json).await;
		}

		// Try core actions
		if let Some(handler) = crate::infra::wire::registry::CORE_ACTIONS.get(method.as_str()) {
			return handler(plugin_env.core_context.clone(), payload_json).await;
		}

		Err(format!("Unknown method: {}", method))
	});

	// 6. Write result to WASM memory
	match result {
		Ok(json) => write_json_to_memory(&memory, &mut store, &json),
		Err(e) => {
			tracing::error!("Operation failed: {}", e);
			write_error_to_memory(&memory, &mut store, &e)
		}
	}
}

fn read_string_from_wasm(
	memory_view: &MemoryView,
	ptr: WasmPtr<u8>,
	len: u32,
) -> Result<String, Box<dyn std::error::Error>> {
	let bytes = ptr
		.slice(memory_view, len)
		.and_then(|slice| slice.read_to_vec())
		.map_err(|e| format!("Failed to read from WASM memory: {:?}", e))?;

	String::from_utf8(bytes).map_err(|e| e.into())
}

fn read_uuid_from_wasm(
	memory_view: &MemoryView,
	ptr: WasmPtr<u8>,
) -> Result<Uuid, Box<dyn std::error::Error>> {
	let bytes = ptr
		.slice(memory_view, 16)
		.and_then(|slice| slice.read_to_vec())
		.map_err(|e| format!("Failed to read UUID from WASM memory: {:?}", e))?;

	let uuid_bytes: [u8; 16] = bytes
		.try_into()
		.map_err(|_| "Invalid UUID bytes (expected 16 bytes)")?;

	Ok(Uuid::from_bytes(uuid_bytes))
}

fn write_json_to_memory(
	memory: &Memory,
	store: &mut wasmer::StoreMut,
	json: &serde_json::Value,
) -> u32 {
	let json_str = match serde_json::to_string(json) {
		Ok(s) => s,
		Err(e) => {
			tracing::error!("Failed to serialize JSON: {}", e);
			return 0; // NULL indicates error
		}
	};

	let bytes = json_str.as_bytes();

	// Try to call guest's allocator function
	// WASM module must export: fn wasm_alloc(size: i32) -> i32
	let alloc_result = memory
		.view(&store)
		.data_size() // Just check memory exists for now
		.checked_sub(bytes.len() as u64);

	if alloc_result.is_none() {
		tracing::error!("Not enough WASM memory for result");
		return 0;
	}

	// For now, write to a fixed offset (will implement proper allocator later)
	// This is a simplification for testing - production needs guest allocator
	let result_offset = 65536u32; // Start at 64KB

	let memory_view = memory.view(&store);
	let wasm_ptr = WasmPtr::<u8>::new(result_offset);

	if let Ok(slice) = wasm_ptr.slice(&memory_view, bytes.len() as u32) {
		if let Err(e) = slice.write_slice(bytes) {
			tracing::error!("Failed to write to WASM memory: {:?}", e);
			return 0;
		}
	} else {
		tracing::error!("Failed to get WASM memory slice");
		return 0;
	}

	result_offset
}

fn write_error_to_memory(memory: &Memory, store: &mut wasmer::StoreMut, error: &str) -> u32 {
	let error_json = serde_json::json!({ "error": error });
	write_json_to_memory(memory, store, &error_json)
}

/// Copies guest memory. The slice checks the range before anything is allocated.
fn read_bytes(env: &FunctionEnvMut<PluginEnv>, ptr: u32, len: u32) -> Result<Vec<u8>, HostStop> {
	let bad_pointer = || HostStop::BadPointer { ptr, len };
	let memory = env.data().memory.as_ref().ok_or_else(bad_pointer)?;
	WasmPtr::<u8>::new(ptr)
		.slice(&memory.view(env), len)
		.and_then(|slice| slice.read_to_vec())
		.map_err(|_| bad_pointer())
}

fn read_text(env: &FunctionEnvMut<PluginEnv>, ptr: u32, len: u32) -> Result<String, HostStop> {
	String::from_utf8(read_bytes(env, ptr, len)?).map_err(|_| HostStop::NotText)
}

/// Reads a text for people. A long one is cut instead of refused.
fn read_message(env: &FunctionEnvMut<PluginEnv>, ptr: u32, len: u32) -> Result<String, HostStop> {
	let bytes = read_bytes(env, ptr, len.min(MAX_MESSAGE_BYTES))?;
	Ok(String::from_utf8_lossy(&bytes).into_owned())
}

/// Writes a line to the log of the job, or to the daemon log while the extension loads.
pub(super) fn wingdrive_log(
	env: FunctionEnvMut<PluginEnv>,
	level: u32,
	ptr: u32,
	len: u32,
) -> Result<(), HostStop> {
	let message = read_message(&env, ptr, len)?;
	let env = env.data();
	let level = match level {
		0 => LogLevel::Debug,
		2 => LogLevel::Warning,
		3 => LogLevel::Error,
		_ => LogLevel::Info,
	};
	let extension = &env.extension_id;
	match (&env.job, level) {
		(Some(job), level) => job.log(level, message),
		(None, LogLevel::Debug) => tracing::debug!(%extension, "{message}"),
		(None, LogLevel::Info) => tracing::info!(%extension, "{message}"),
		(None, LogLevel::Warning) => tracing::warn!(%extension, "{message}"),
		(None, LogLevel::Error) => tracing::error!(%extension, "{message}"),
	}
	Ok(())
}

pub(super) fn job_report_progress(
	env: FunctionEnvMut<PluginEnv>,
	progress: f32,
	ptr: u32,
	len: u32,
) -> Result<(), HostStop> {
	let message = read_message(&env, ptr, len)?;
	let job = env.data().job("job_report_progress")?;
	let progress = if progress.is_nan() { 0.0 } else { progress };
	job.report().progress = Some((progress, message));
	Ok(())
}

/// Keeps the state of the job, as JSON. The job writes it to the database.
pub(super) fn job_checkpoint(
	env: FunctionEnvMut<PluginEnv>,
	ptr: u32,
	len: u32,
) -> Result<i32, HostStop> {
	let state = read_text(&env, ptr, len)?;
	env.data().job("job_checkpoint")?.report().state = Some(state);
	Ok(0)
}

/// Answers 0 to go on, 1 when the job is being paused and 2 when it is being cancelled.
pub(super) fn job_check_interrupt(env: FunctionEnvMut<PluginEnv>) -> Result<i32, HostStop> {
	Ok(env.data().job("job_check_interrupt")?.stop_code())
}

pub(super) fn job_add_warning(
	env: FunctionEnvMut<PluginEnv>,
	ptr: u32,
	len: u32,
) -> Result<(), HostStop> {
	let message = read_message(&env, ptr, len)?;
	env.data()
		.job("job_add_warning")?
		.log(LogLevel::Warning, message);
	Ok(())
}

pub(super) fn job_increment_bytes(
	env: FunctionEnvMut<PluginEnv>,
	bytes: u64,
) -> Result<(), HostStop> {
	let mut report = env.data().job("job_increment_bytes")?.report();
	report.bytes = report.bytes.saturating_add(bytes);
	Ok(())
}

pub(super) fn job_increment_items(
	env: FunctionEnvMut<PluginEnv>,
	items: u64,
) -> Result<(), HostStop> {
	let mut report = env.data().job("job_increment_items")?.report();
	report.items = report.items.saturating_add(items);
	Ok(())
}

/// Tells why the job fails, before the export returns its exit code or traps.
pub(super) fn job_fail(env: FunctionEnvMut<PluginEnv>, ptr: u32, len: u32) -> Result<(), HostStop> {
	let message = read_message(&env, ptr, len)?;
	match &env.data().job {
		Some(job) => job.report().failure = Some(message),
		None => {
			tracing::error!(extension = %env.data().extension_id, "Extension failed to load: {message}")
		}
	}
	Ok(())
}

/// Registers a job type under `<extension id>:<job name>`. Answers 0, or 1 when the
/// extension already has a job of that name.
pub(super) fn register_job(
	env: FunctionEnvMut<PluginEnv>,
	name_ptr: u32,
	name_len: u32,
	export_ptr: u32,
	export_len: u32,
	resumable: u32,
) -> Result<i32, HostStop> {
	if env.data().job.is_some() {
		return Err(HostStop::OutsideInit);
	}
	let name = read_text(&env, name_ptr, name_len)?;
	let export = read_text(&env, export_ptr, export_len)?;
	let env = env.data();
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
