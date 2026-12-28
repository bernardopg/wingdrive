//! # Lock of a daemon record on Unix
//!
//! `flock` belongs to the open file. The file is never removed, so its name always leads to the
//! file that is locked.

use std::{
	fs::{File, TryLockError},
	io,
	path::Path,
};

use tracing::warn;

use super::Writer;

/// `None` while someone else has the lock. The flag says whether there is a lock at all.
pub(super) fn try_lock(path: &Path) -> io::Result<Option<(File, bool)>> {
	let file = File::options()
		.read(true)
		.write(true)
		.create(true)
		.truncate(false)
		.open(path)?;
	match file.try_lock() {
		Ok(()) => Ok(Some((file, true))),
		Err(error) if is_taken(&error) => Ok(None),
		Err(TryLockError::Error(error)) if is_unsupported(&error) => {
			warn!(
				"The filesystem of {} has no file locks. Two daemons that use this folder do not \
				 notice each other before they open a library",
				path.display()
			);
			Ok(Some((file, false)))
		}
		Err(error) => Err(error.into()),
	}
}

pub(super) fn writer(path: &Path) -> io::Result<Writer> {
	Ok(match File::open(path)?.try_lock_shared() {
		Ok(()) => Writer::Gone,
		Err(error) if is_taken(&error) => Writer::Runs,
		Err(_) => Writer::Unknown,
	})
}

/// Closing is not enough while a child that was just forked shares the open file.
pub(super) fn unlock(file: &File) {
	let _ = file.unlock();
}

fn is_taken(error: &TryLockError) -> bool {
	match error {
		TryLockError::WouldBlock => true,
		// Linux passes on the refusal of an SMB server as EACCES, and a signal can end
		// the wait for a server.
		TryLockError::Error(error) => matches!(
			error.kind(),
			io::ErrorKind::PermissionDenied | io::ErrorKind::Interrupted
		),
	}
}

fn is_unsupported(error: &io::Error) -> bool {
	[libc::ENOLCK, libc::ENOSYS, libc::ENOTSUP, libc::EOPNOTSUPP]
		.iter()
		.any(|code| error.raw_os_error() == Some(*code))
		|| error.kind() == io::ErrorKind::Unsupported
}
