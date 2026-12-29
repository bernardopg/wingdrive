//! # Library lock
//!
//! `core::library::lock` lets one process at a time have a library open. A second
//! one would repair the running jobs of the first as if they had crashed, and
//! delete the files it is still writing.
//!
//! The operating system keeps the lock, on `.winglibrary.lock`: `flock` on Unix,
//! a share mode on Windows. The kernel lets go of it when the process ends, however
//! that happens. A lock that can be taken therefore has no owner, and neither the
//! age of the file nor its PID needs a guess. A heartbeat would need one: it cannot
//! tell a dead owner from one on a suspended computer or a slow disk, and after a
//! crash the library would stay closed until it times out.
//!
//! The file also names its owner. Error messages use that, and it decides in the
//! two cases without a kernel lock: a file of a WingDrive version that only wrote
//! the file, and a filesystem that has no locks.

use super::error::{LibraryError, Result};
use crate::device::get_current_device_id;

use serde::{Deserialize, Serialize};
use std::{
	fs::File,
	io::{self, Seek, SeekFrom, Write},
	path::{Path, PathBuf},
	time::{Duration, Instant},
};
use tracing::warn;
use uuid::Uuid;

#[cfg(unix)]
#[path = "lock/unix.rs"]
mod platform;
#[cfg(windows)]
#[path = "lock/windows.rs"]
mod platform;

pub(super) const LOCK_FILENAME: &str = ".winglibrary.lock";

/// How long a lock that is taken is tried again before the library counts as in use.
///
/// Others can have the file for a moment without owning the library: `is_locked`, a
/// virus scanner, or a child that a killed daemon had just forked.
const PATIENCE: Duration = Duration::from_millis(500);
const RETRY_INTERVAL: Duration = Duration::from_millis(25);

/// Information stored in the lock file
#[derive(Debug, Serialize, Deserialize)]
pub struct LockInfo {
	/// ID of the device holding the lock
	pub device_id: Uuid,

	/// Process ID
	pub process_id: u32,

	/// When the lock was acquired
	pub acquired_at: crate::timestamp::Timestamp,

	/// Optional description (e.g., "indexing", "backup")
	pub description: Option<String>,

	/// Random ID of the process run that took the lock. A container starts its
	/// server as PID 1 every time, so the PID alone made the previous run's lock
	/// look held by the new one and the library failed to load after a restart.
	#[serde(default)]
	pub instance_id: Option<Uuid>,

	/// The owner has a kernel lock on the file. Whoever can take that lock knows
	/// that the owner is gone, whatever program has its PID now.
	#[serde(default)]
	pub os_lock: bool,
}

impl LockInfo {
	fn of_this_run(os_lock: bool) -> Self {
		Self {
			device_id: get_current_device_id(),
			process_id: std::process::id(),
			acquired_at: crate::timestamp::Timestamp::now(),
			description: None,
			instance_id: Some(process_instance_id()),
			os_lock,
		}
	}

	fn is_of_this_run(&self) -> bool {
		self.process_id == std::process::id() && self.instance_id == Some(process_instance_id())
	}

	fn write(&self, mut file: &File) -> io::Result<()> {
		let json = serde_json::to_string_pretty(self)?;
		file.set_len(0)?;
		file.seek(SeekFrom::Start(0))?;
		file.write_all(json.as_bytes())?;
		file.sync_all()
	}
}

/// This process run's ID, written into the locks it takes.
fn process_instance_id() -> Uuid {
	static INSTANCE: std::sync::OnceLock<Uuid> = std::sync::OnceLock::new();
	*INSTANCE.get_or_init(Uuid::new_v4)
}

/// A lock that prevents concurrent access to a library
pub struct LibraryLock {
	/// Path to the lock file
	path: PathBuf,

	/// The open file that carries the lock, until `release`
	file: Option<File>,
}

impl LibraryLock {
	/// Takes the lock, or fails with `AlreadyInUse` while another process has it.
	///
	/// It waits up to `PATIENCE`, and for as long as a network filesystem does not
	/// answer, so async code calls it through `spawn_blocking`.
	pub fn acquire(library_path: &Path) -> Result<Self> {
		let acquired = Self::acquire_with(library_path, platform::attempt);
		if matches!(acquired, Err(LibraryError::AlreadyInUse)) {
			let owner = Self::read_lock_info(library_path).ok().flatten();
			warn!(
				process_id = owner.map(|owner| owner.process_id),
				"{} is in use",
				library_path.display()
			);
		}
		acquired
	}

	/// Takes the lock if nobody has it, and logs nothing if somebody does.
	///
	/// For a caller that asks again and again. Like `acquire`, it can wait for a network
	/// filesystem.
	pub(super) fn acquire_if_free(library_path: &Path) -> Result<Option<Self>> {
		if Self::is_locked(library_path) {
			return Ok(None);
		}
		match Self::acquire_with(library_path, platform::attempt) {
			Ok(lock) => Ok(Some(lock)),
			Err(LibraryError::AlreadyInUse) => Ok(None),
			Err(e) => Err(e),
		}
	}

	/// `attempt` returns `None` while someone else has the file. Its flag marks the
	/// last try, where a file that is still unreadable counts as damaged.
	fn acquire_with(
		library_path: &Path,
		attempt: impl Fn(&Path, bool) -> io::Result<Option<File>>,
	) -> Result<Self> {
		let path = library_path.join(LOCK_FILENAME);
		let deadline = Instant::now() + PATIENCE;
		loop {
			let last = Instant::now() >= deadline;
			let file = attempt(&path, last).map_err(|e| {
				io::Error::new(e.kind(), format!("Cannot lock {}: {e}", path.display()))
			})?;
			if let Some(file) = file {
				return Ok(Self {
					path,
					file: Some(file),
				});
			}

			let owner = Self::read_lock_info(library_path).ok().flatten();
			// This process keeps its libraries open, so waiting for itself is pointless.
			if last || owner.is_some_and(|owner| owner.is_of_this_run()) {
				return Err(LibraryError::AlreadyInUse);
			}
			std::thread::sleep(RETRY_INTERVAL);
		}
	}

	/// The library stays where it is, but the path to it that the lock was taken with goes
	/// away. Without this, `release` would not find its file.
	pub(super) fn moved_to(&mut self, library_path: &Path) {
		self.path = library_path.join(LOCK_FILENAME);
	}

	/// Whether a process has the library open, this one included.
	///
	/// Like `acquire`, it can wait for a network filesystem.
	pub fn is_locked(library_path: &Path) -> bool {
		platform::is_locked(&library_path.join(LOCK_FILENAME)).unwrap_or(false)
	}

	/// Try to read lock information (for debugging)
	pub fn read_lock_info(library_path: &Path) -> Result<Option<LockInfo>> {
		match std::fs::read_to_string(library_path.join(LOCK_FILENAME)) {
			Ok(contents) => Ok(Some(serde_json::from_str(&contents)?)),
			Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
			Err(e) => Err(e.into()),
		}
	}

	/// Explicitly release the lock (for use during shutdown)
	/// This is called during library shutdown to ensure the lock is released
	/// even if there are lingering Arc references
	pub fn release(&mut self) {
		// Taken, so that dropping the lock later leaves the next owner's file alone.
		if let Some(file) = self.file.take() {
			platform::release(file, &self.path);
		}
	}
}

impl Drop for LibraryLock {
	fn drop(&mut self) {
		self.release();
	}
}

#[cfg(test)]
#[path = "lock/tests.rs"]
mod tests;
