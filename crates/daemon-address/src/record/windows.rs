//! # Lock of a daemon record on Windows
//!
//! The daemon keeps the file open and shares it only for reading, so nobody else can open it for
//! writing or delete it. A byte-range lock would keep the clients from reading the port.

use std::{fs::File, io, os::windows::fs::OpenOptionsExt, path::Path};

use windows_sys::Win32::{
	Foundation::ERROR_SHARING_VIOLATION,
	Storage::FileSystem::{FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE},
};

use super::Writer;

/// `None` while someone else has the file. The flag says that it is locked, which always works.
pub(super) fn try_lock(path: &Path) -> io::Result<Option<(File, bool)>> {
	let opened = File::options()
		.read(true)
		.write(true)
		.create(true)
		.truncate(false)
		.share_mode(FILE_SHARE_READ)
		.open(path);
	match opened {
		Ok(file) => Ok(Some((file, true))),
		Err(error) if is_taken(&error) => Ok(None),
		Err(error) => Err(error),
	}
}

pub(super) fn writer(path: &Path) -> io::Result<Writer> {
	let opened = File::options()
		.write(true)
		.share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)
		.open(path);
	match opened {
		Ok(_) => Ok(Writer::Gone),
		Err(error) if is_taken(&error) => Ok(Writer::Runs),
		Err(error) if error.kind() == io::ErrorKind::NotFound => Err(error),
		// A client may only be allowed to read it.
		Err(_) => Ok(Writer::Unknown),
	}
}

/// The file goes with its last handle.
pub(super) fn unlock(_file: &File) {}

fn is_taken(error: &io::Error) -> bool {
	error.raw_os_error() == Some(ERROR_SHARING_VIOLATION as i32)
}
