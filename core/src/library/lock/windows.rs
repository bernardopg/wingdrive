//! # Library lock on Windows
//!
//! The owner keeps the file open and shares it only for reading, so nobody else can
//! open it for writing or delete it. Older versions keep theirs open for writing too,
//! so their libraries are refused the same way. A byte-range lock would stop neither
//! an older version from deleting the file nor let others read who the owner is.

use super::LockInfo;

use std::{
	fs::{File, OpenOptions},
	io,
	os::windows::fs::OpenOptionsExt,
	path::Path,
};
use tracing::warn;
use windows_sys::Win32::{
	Foundation::ERROR_SHARING_VIOLATION,
	Storage::FileSystem::{FILE_FLAG_DELETE_ON_CLOSE, FILE_SHARE_READ},
};

fn exclusive() -> OpenOptions {
	let mut options = File::options();
	options.read(true).write(true).share_mode(FILE_SHARE_READ);
	options
}

fn is_taken(error: &io::Error) -> bool {
	error.raw_os_error() == Some(ERROR_SHARING_VIOLATION as i32)
}

pub(super) fn attempt(path: &Path, last: bool) -> io::Result<Option<File>> {
	// Windows removes the file with the last handle, also for a process that was killed.
	let opened = exclusive()
		.create(true)
		.truncate(false)
		.custom_flags(FILE_FLAG_DELETE_ON_CLOSE)
		.open(path);
	let file = match opened {
		Ok(file) => file,
		Err(e) if is_taken(&e) => return Ok(None),
		// A file on its way out answers like this until everyone has closed it.
		Err(e) if e.kind() == io::ErrorKind::PermissionDenied && !last => return Ok(None),
		Err(e) => return Err(e),
	};
	if let Err(e) = LockInfo::of_this_run(true).write(&file) {
		// The open file protects the library, and the text only names its owner.
		warn!("Cannot write {}: {e}", path.display());
	}
	Ok(Some(file))
}

pub(super) fn is_locked(path: &Path) -> io::Result<bool> {
	match exclusive().open(path) {
		Ok(_) => Ok(false),
		Err(e) if is_taken(&e) => Ok(true),
		Err(e) => Err(e),
	}
}

pub(super) fn release(file: File, _path: &Path) {
	drop(file);
}
