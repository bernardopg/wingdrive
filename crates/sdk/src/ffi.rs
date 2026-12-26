//! Low-level FFI bindings to WingDrive host functions
//!
//! This module is internal - extension developers should use the high-level API.

use crate::types::{Error, Result};

// Import WingDrive host functions
#[link(wasm_import_module = "wingdrive")]
extern "C" {
	fn wingdrive_log(level: u32, msg_ptr: *const u8, msg_len: usize);
	fn register_job(
		job_name_ptr: *const u8,
		job_name_len: u32,
		export_fn_ptr: *const u8,
		export_fn_len: u32,
		resumable: u32,
	) -> i32;
	fn job_fail(msg_ptr: *const u8, msg_len: usize);
	fn vdfs_open(path_ptr: *const u8, path_len: usize) -> i64;
	fn vdfs_size(handle: i64) -> i64;
	fn vdfs_read(handle: i64, offset: u64, buf_ptr: *mut u8, buf_len: usize) -> i64;
	fn vdfs_close(handle: i64) -> i64;
	fn wingdrive_call(
		method_ptr: *const u8,
		method_len: usize,
		payload_ptr: *const u8,
		payload_len: usize,
	) -> i64;
	fn take_response(buf_ptr: *mut u8, buf_len: usize) -> i64;
}

/// Longest error text that is fetched from the host.
const MAX_ERROR_BYTES: usize = 4 * 1024;

/// Turns the answer of a host call into a result. A negative one is an error code, and its
/// text waits at the host.
fn answered(answer: i64) -> Result<u64> {
	u64::try_from(answer).map_err(|_| {
		let mut text = vec![0; MAX_ERROR_BYTES];
		let len = unsafe { take_response(text.as_mut_ptr(), text.len()) };
		text.truncate(usize::try_from(len).unwrap_or(0));
		let text = String::from_utf8_lossy(&text).into_owned();
		match answer {
			-1 => Error::PermissionDenied(text),
			-2 => Error::NotFound,
			-3 => Error::ExpiredHandle,
			-4 => Error::InvalidInput(text),
			_ => Error::OperationFailed(text),
		}
	})
}

pub(crate) fn open_file(path: &str) -> Result<i64> {
	answered(unsafe { vdfs_open(path.as_ptr(), path.len()) }).map(|handle| handle as i64)
}

pub(crate) fn file_size(handle: i64) -> Result<u64> {
	answered(unsafe { vdfs_size(handle) })
}

pub(crate) fn read_file(handle: i64, offset: u64, buffer: &mut [u8]) -> Result<usize> {
	answered(unsafe { vdfs_read(handle, offset, buffer.as_mut_ptr(), buffer.len()) })
		.map(|read| read as usize)
}

pub(crate) fn close_file(handle: i64) {
	// Closing fails only for a handle that is closed already.
	unsafe { vdfs_close(handle) };
}

/// Calls an operation of WingDrive with a JSON payload and returns its JSON answer.
///
/// The host allows only operations that it can tie to the granted folders, see
/// `core/src/infra/extension/README.md`.
pub fn call(method: &str, payload: &serde_json::Value) -> Result<serde_json::Value> {
	let payload = payload.to_string();
	let size = answered(unsafe {
		wingdrive_call(
			method.as_ptr(),
			method.len(),
			payload.as_ptr(),
			payload.len(),
		)
	})?;
	let mut answer = vec![0; size as usize];
	answered(unsafe { take_response(answer.as_mut_ptr(), answer.len()) })?;
	serde_json::from_slice(&answer).map_err(|e| Error::Deserialization(e.to_string()))
}

/// Log a message (info level)
pub fn log_info(message: &str) {
	unsafe {
		wingdrive_log(1, message.as_ptr(), message.len());
	}
}

/// Log a message (debug level)
pub fn log_debug(message: &str) {
	unsafe {
		wingdrive_log(0, message.as_ptr(), message.len());
	}
}

/// Log a message (warn level)
pub fn log_warn(message: &str) {
	unsafe {
		wingdrive_log(2, message.as_ptr(), message.len());
	}
}

/// Log a message (error level)
pub fn log_error(message: &str) {
	unsafe {
		wingdrive_log(3, message.as_ptr(), message.len());
	}
}

/// Tells the host why the job failed.
///
/// The exit code of a job export has no room for a text, and a panic only
/// reaches the host as an `unreachable` trap.
pub fn report_failure(message: &str) {
	unsafe {
		job_fail(message.as_ptr(), message.len());
	}
}

/// Makes a panic tell its message before it traps. Runs first in every generated export.
#[doc(hidden)]
pub fn report_panics() {
	std::panic::set_hook(Box::new(|panic| report_failure(&panic.to_string())));
}

/// Reserves guest memory for the arguments the host passes to an export.
///
/// Returns null when the size is not positive or the memory is exhausted. The
/// host reports both, so this must not panic.
#[no_mangle]
pub extern "C" fn wasm_alloc(size: i32) -> *mut u8 {
	match guest_layout(size) {
		Some(layout) => unsafe { std::alloc::alloc(layout) },
		None => std::ptr::null_mut(),
	}
}

/// Free memory allocated by wasm_alloc
#[no_mangle]
pub unsafe extern "C" fn wasm_free(ptr: *mut u8, size: i32) {
	if let Some(layout) = guest_layout(size).filter(|_| !ptr.is_null()) {
		unsafe { std::alloc::dealloc(ptr, layout) };
	}
}

fn guest_layout(size: i32) -> Option<std::alloc::Layout> {
	let size = usize::try_from(size).ok().filter(|size| *size > 0)?;
	std::alloc::Layout::from_size_align(size, 1).ok()
}

/// Register a job with the extension system
///
/// Called automatically by #[extension] macro during plugin_init()
pub fn register_job_with_host(
	job_name: &str,
	export_fn: &str,
	resumable: bool,
) -> std::result::Result<(), ()> {
	let result = unsafe {
		register_job(
			job_name.as_ptr(),
			job_name.len() as u32,
			export_fn.as_ptr(),
			export_fn.len() as u32,
			if resumable { 1 } else { 0 },
		)
	};

	if result == 0 {
		Ok(())
	} else {
		Err(())
	}
}
