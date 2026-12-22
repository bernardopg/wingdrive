//! Library lock implementation to prevent concurrent access

use super::error::{LibraryError, Result};
use crate::device::get_current_device_id;

use serde::{Deserialize, Serialize};
use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};
use uuid::Uuid;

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

	/// The open file handle (keeps the lock active)
	_file: File,
}

impl LibraryLock {
	/// Attempt to acquire a lock on the library
	pub fn acquire(library_path: &Path) -> Result<Self> {
		let lock_path = library_path.join(".winglibrary.lock");

		// Try to create the lock file exclusively
		match OpenOptions::new()
			.write(true)
			.create_new(true)
			.open(&lock_path)
		{
			Ok(mut file) => {
				// Write lock information
				let lock_info = LockInfo {
					device_id: get_current_device_id(),
					process_id: std::process::id(),
					acquired_at: crate::timestamp::Timestamp::now(),
					description: None,
					instance_id: Some(process_instance_id()),
				};

				let json = serde_json::to_string_pretty(&lock_info)?;
				file.write_all(json.as_bytes())?;
				file.sync_all()?;

				Ok(Self {
					path: lock_path,
					_file: file,
				})
			}
			Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
				// Lock file exists, check if it's stale
				if Self::is_lock_stale(&lock_path)? {
					// Remove stale lock and try again
					std::fs::remove_file(&lock_path)?;

					// Recursive call to try again
					Self::acquire(library_path)
				} else {
					Err(LibraryError::AlreadyInUse)
				}
			}
			Err(e) => Err(e.into()),
		}
	}

	/// Check if a lock file is stale (older than 1 hour or process no longer running)
	pub fn is_lock_stale(lock_path: &Path) -> Result<bool> {
		let metadata = std::fs::metadata(lock_path)?;
		let modified = metadata.modified()?;
		let age = SystemTime::now()
			.duration_since(modified)
			.unwrap_or(Duration::ZERO);

		// Consider lock stale if older than 1 hour
		if age > Duration::from_secs(3600) {
			return Ok(true);
		}

		// Also check if the process is still running
		if let Ok(contents) = std::fs::read_to_string(lock_path) {
			if let Ok(lock_info) = serde_json::from_str::<LockInfo>(&contents) {
				// Our own PID with another run's ID: an earlier run that had the same
				// PID (a restarted container) left it behind.
				if lock_info.process_id == std::process::id()
					&& lock_info.instance_id != Some(process_instance_id())
				{
					return Ok(true);
				}

				// Check if process is still running
				if !is_process_running(lock_info.process_id) {
					return Ok(true);
				}

				// Windows hands the PID of a killed daemon to the next program that
				// starts, often within seconds. A process created after the lock was
				// taken cannot be its owner.
				#[cfg(windows)]
				if process_start_time(lock_info.process_id)
					.is_some_and(|started| started > lock_info.acquired_at + START_TIME_TOLERANCE)
				{
					return Ok(true);
				}
			}
		}

		Ok(false)
	}

	/// Try to read lock information (for debugging)
	pub fn read_lock_info(library_path: &Path) -> Result<Option<LockInfo>> {
		let lock_path = library_path.join(".winglibrary.lock");

		if !lock_path.exists() {
			return Ok(None);
		}

		let contents = std::fs::read_to_string(lock_path)?;
		let info: LockInfo = serde_json::from_str(&contents)?;

		Ok(Some(info))
	}

	/// Explicitly release the lock (for use during shutdown)
	/// This is called during library shutdown to ensure the lock is released
	/// even if there are lingering Arc references
	pub fn release(&mut self) {
		let _ = std::fs::remove_file(&self.path);
	}
}

/// Check if a process is still running.
///
/// A crashed daemon that its parent never waited on stays a zombie: `ps`
/// still lists it, but it holds nothing and will never release the lock.
/// Linux exposes the state directly, so zombies count as gone.
#[cfg(target_os = "linux")]
fn is_process_running(pid: u32) -> bool {
	match std::fs::read_to_string(format!("/proc/{pid}/stat")) {
		Ok(stat) => process_state_is_alive(&stat),
		Err(_) => false,
	}
}

/// Reads the state field of a /proc/<pid>/stat line. The command name is in
/// parentheses and may itself contain spaces or parentheses, so the state is
/// the first field after the last ')'.
#[cfg(any(target_os = "linux", test))]
fn process_state_is_alive(stat: &str) -> bool {
	let Some(rest) = stat.rfind(')').map(|i| &stat[i + 1..]) else {
		return true;
	};
	!matches!(
		rest.trim_start().chars().next(),
		Some('Z') | Some('X') | Some('x')
	)
}

/// Check if a process is still running (Unix-specific implementation)
#[cfg(all(unix, not(target_os = "linux")))]
fn is_process_running(pid: u32) -> bool {
	use std::process::Command;

	match Command::new("ps").arg("-p").arg(pid.to_string()).output() {
		Ok(output) => output.status.success(),
		Err(_) => false,
	}
}

/// Check if a process is still running (Windows implementation)
///
/// Asks the kernel instead of parsing `tasklist`, whose "no tasks" message is
/// localized and wraps onto two lines on Portuguese Windows. A process that
/// refuses access is alive, and a handle that outlives its process reports an
/// exit code, so neither case holds a stale lock.
#[cfg(windows)]
fn is_process_running(pid: u32) -> bool {
	use windows_sys::Win32::Foundation::{
		CloseHandle, GetLastError, ERROR_ACCESS_DENIED, STILL_ACTIVE,
	};
	use windows_sys::Win32::System::Threading::{
		GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
	};

	unsafe {
		let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
		if handle.is_null() {
			return GetLastError() == ERROR_ACCESS_DENIED;
		}
		let mut exit_code = 0u32;
		let queried = GetExitCodeProcess(handle, &mut exit_code) != 0;
		CloseHandle(handle);
		!queried || exit_code == STILL_ACTIVE as u32
	}
}

/// Slack for the comparison between a process start time and the lock timestamp,
/// which come from two different clock reads.
#[cfg(windows)]
const START_TIME_TOLERANCE: ::time::Duration = ::time::Duration::seconds(2);

/// When the process with this PID was created, or `None` when it cannot be queried.
#[cfg(windows)]
fn process_start_time(pid: u32) -> Option<crate::timestamp::Timestamp> {
	use windows_sys::Win32::Foundation::{CloseHandle, FILETIME};
	use windows_sys::Win32::System::Threading::{
		GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
	};

	// 100 ns intervals between 1601-01-01 (the FILETIME epoch) and 1970-01-01.
	const UNIX_EPOCH_IN_FILETIME: i64 = 116_444_736_000_000_000;
	let empty = FILETIME {
		dwLowDateTime: 0,
		dwHighDateTime: 0,
	};
	let (mut created, mut exited, mut kernel, mut user) = (empty, empty, empty, empty);

	// SAFETY: the handle is checked before use and closed before returning, and every
	// out-pointer refers to a FILETIME that lives until the call returns.
	let queried = unsafe {
		let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
		if handle.is_null() {
			return None;
		}
		let queried =
			GetProcessTimes(handle, &mut created, &mut exited, &mut kernel, &mut user) != 0;
		CloseHandle(handle);
		queried
	};
	if !queried {
		return None;
	}

	let ticks = (i64::from(created.dwHighDateTime) << 32) | i64::from(created.dwLowDateTime);
	let since_unix_epoch = ticks - UNIX_EPOCH_IN_FILETIME;
	crate::timestamp::Timestamp::from_timestamp(
		since_unix_epoch.div_euclid(10_000_000),
		(since_unix_epoch.rem_euclid(10_000_000) * 100) as u32,
	)
}

impl Drop for LibraryLock {
	fn drop(&mut self) {
		// Clean up the lock file when the lock is dropped
		let _ = std::fs::remove_file(&self.path);
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use tempfile::TempDir;

	#[test]
	fn zombie_and_dead_processes_do_not_hold_the_lock() {
		assert!(process_state_is_alive("4242 (wing-daemon) S 1 4242"));
		assert!(process_state_is_alive("4242 (odd) name) R 1 4242"));
		assert!(!process_state_is_alive("4242 (wing-daemon) Z 1 4242"));
		assert!(!process_state_is_alive("4242 (wing-daemon) X 1 4242"));
	}

	#[cfg(target_os = "linux")]
	#[test]
	fn reaped_child_is_not_running_but_a_live_one_is() {
		let mut child = std::process::Command::new("sleep")
			.arg("30")
			.spawn()
			.unwrap();
		assert!(is_process_running(child.id()));
		child.kill().unwrap();
		// Before wait() the child is a zombie and must already count as gone.
		std::thread::sleep(std::time::Duration::from_millis(200));
		assert!(!is_process_running(child.id()));
		child.wait().unwrap();
		assert!(!is_process_running(child.id()));
	}

	#[cfg(windows)]
	#[test]
	fn exited_child_is_not_running_but_a_live_one_is() {
		let mut child = std::process::Command::new("ping")
			.args(["-n", "30", "127.0.0.1"])
			.stdout(std::process::Stdio::null())
			.spawn()
			.unwrap();
		assert!(is_process_running(child.id()));
		child.kill().unwrap();
		child.wait().unwrap();
		// `child` still holds its handle, so the PID resolves to an exited process.
		assert!(!is_process_running(child.id()));
	}

	#[cfg(windows)]
	#[test]
	fn lock_held_by_a_dead_process_is_stale() {
		let mut child = std::process::Command::new("ping")
			.args(["-n", "30", "127.0.0.1"])
			.stdout(std::process::Stdio::null())
			.spawn()
			.unwrap();
		let dead_pid = child.id();
		child.kill().unwrap();
		child.wait().unwrap();
		drop(child);

		let temp_dir = TempDir::new().unwrap();
		let lock_path = temp_dir.path().join(".winglibrary.lock");
		let lock_info = LockInfo {
			device_id: Uuid::new_v4(),
			process_id: dead_pid,
			acquired_at: crate::timestamp::Timestamp::now(),
			description: None,
			instance_id: None,
		};
		std::fs::write(&lock_path, serde_json::to_string(&lock_info).unwrap()).unwrap();

		assert!(LibraryLock::is_lock_stale(&lock_path).unwrap());
	}

	/// Windows reuses the PID of a killed daemon for the next program that starts.
	/// A live process created after the lock was taken is not the owner of the lock.
	#[cfg(windows)]
	#[test]
	fn lock_whose_pid_now_belongs_to_a_newer_process_is_stale() {
		let mut child = std::process::Command::new("ping")
			.args(["-n", "30", "127.0.0.1"])
			.stdout(std::process::Stdio::null())
			.spawn()
			.unwrap();

		let temp_dir = TempDir::new().unwrap();
		let lock_path = temp_dir.path().join(".winglibrary.lock");
		let write_lock = |acquired_at| {
			let lock_info = LockInfo {
				device_id: Uuid::new_v4(),
				process_id: child.id(),
				acquired_at,
				description: None,
				instance_id: None,
			};
			std::fs::write(&lock_path, serde_json::to_string(&lock_info).unwrap()).unwrap();
		};

		write_lock(crate::timestamp::Timestamp::now() - ::time::Duration::minutes(5));
		let taken_before_the_process_started = LibraryLock::is_lock_stale(&lock_path).unwrap();
		write_lock(crate::timestamp::Timestamp::now());
		let taken_by_the_running_process = LibraryLock::is_lock_stale(&lock_path).unwrap();

		child.kill().unwrap();
		child.wait().unwrap();

		assert!(taken_before_the_process_started);
		assert!(!taken_by_the_running_process);
	}

	/// A restarted container runs its server as PID 1 again: a lock an earlier
	/// run left with that PID must not keep the library from loading.
	#[test]
	fn lock_from_an_earlier_run_with_our_pid_is_stale() {
		let temp_dir = TempDir::new().unwrap();
		let library_path = temp_dir.path().join("test.winglibrary");
		std::fs::create_dir_all(&library_path).unwrap();
		let lock_path = library_path.join(".winglibrary.lock");

		for instance_id in [None, Some(Uuid::new_v4())] {
			let lock_info = LockInfo {
				device_id: Uuid::new_v4(),
				process_id: std::process::id(),
				acquired_at: crate::timestamp::Timestamp::now(),
				description: None,
				instance_id,
			};
			std::fs::write(&lock_path, serde_json::to_string(&lock_info).unwrap()).unwrap();
			assert!(LibraryLock::is_lock_stale(&lock_path).unwrap());
		}

		let _lock = LibraryLock::acquire(&library_path).unwrap();
		assert!(!LibraryLock::is_lock_stale(&lock_path).unwrap());
	}

	#[test]
	fn test_library_lock() {
		let temp_dir = TempDir::new().unwrap();
		let library_path = temp_dir.path().join("test.winglibrary");
		std::fs::create_dir_all(&library_path).unwrap();

		// First lock should succeed
		let _lock1 = LibraryLock::acquire(&library_path).unwrap();

		// Second lock should fail
		match LibraryLock::acquire(&library_path) {
			Err(LibraryError::AlreadyInUse) => {}
			_ => panic!("Expected AlreadyInUse error"),
		}

		// Lock file should exist
		assert!(library_path.join(".winglibrary.lock").exists());
	}

	#[test]
	fn test_lock_cleanup() {
		let temp_dir = TempDir::new().unwrap();
		let library_path = temp_dir.path().join("test.winglibrary");
		std::fs::create_dir_all(&library_path).unwrap();

		{
			let _lock = LibraryLock::acquire(&library_path).unwrap();
			assert!(library_path.join(".winglibrary.lock").exists());
		}

		// Lock file should be cleaned up after drop
		assert!(!library_path.join(".winglibrary.lock").exists());
	}
}
