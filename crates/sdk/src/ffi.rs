//! Low-level FFI bindings to WingDrive host functions
//!
//! This module is internal - extension developers should use the high-level API.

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
pub fn register_job_with_host(job_name: &str, export_fn: &str, resumable: bool) -> Result<(), ()> {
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
