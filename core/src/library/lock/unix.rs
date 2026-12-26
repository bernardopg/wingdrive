//! # Library lock on Unix
//!
//! `flock` belongs to the open file, not to its name, and the file goes away when a
//! library closes. Whoever gets the lock must therefore check that the name still
//! leads to the same file. If it does not, somebody else can lock the new one.

use super::LockInfo;
use crate::device::get_current_device_id;

use std::{
	fs::{self, File, TryLockError},
	io::{self, Read, Seek, SeekFrom},
	os::unix::fs::MetadataExt,
	path::Path,
};
use tracing::warn;

pub(super) fn attempt(path: &Path, last: bool) -> io::Result<Option<File>> {
	attempt_with(path, last, File::try_lock)
}

pub(super) fn attempt_with(
	path: &Path,
	last: bool,
	try_lock: impl Fn(&File) -> Result<(), TryLockError>,
) -> io::Result<Option<File>> {
	let mut options = File::options();
	options.read(true).write(true);
	let (file, created, writable) = match options.clone().create_new(true).open(path) {
		Ok(file) => (file, true, true),
		Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
			// The file of another user may only allow reading, which is enough to lock it.
			let opened = match options.open(path) {
				Err(e) if e.kind() == io::ErrorKind::PermissionDenied => {
					File::open(path).map(|file| (file, false, false))
				}
				opened => opened.map(|file| (file, false, true)),
			};
			match opened {
				Ok(opened) => opened,
				// Its owner just released it.
				Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
				Err(e) => return Err(e),
			}
		}
		Err(e) => return Err(e),
	};

	let os_lock = match try_lock(&file) {
		Ok(()) => true,
		Err(e) if is_taken(&e) => return Ok(None),
		Err(TryLockError::Error(e)) if is_unsupported(&e) => false,
		Err(e) => return Err(e.into()),
	};
	if !is_same_file(&file, path) {
		return Ok(None);
	}
	if !created {
		match read_info(&file) {
			Some(owner) if is_running(&owner, &file, os_lock) => return Ok(None),
			Some(owner) if owner.device_id != get_current_device_id() => warn!(
				device_id = %owner.device_id,
				"Another device left {} behind. If it still has the library open, close it there: \
				 this filesystem may not share locks between computers",
				path.display()
			),
			Some(_) => {}
			// A version that takes no kernel lock may be about to write it.
			None if !last => return Ok(None),
			None => {}
		}
		if !os_lock || !writable {
			// Creating the file is what only one process can do without a kernel lock.
			return match fs::remove_file(path) {
				Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
				_ => attempt_with(path, last, try_lock),
			};
		}
	}

	if !os_lock {
		warn!(
			"The filesystem of {} has no file locks. WingDrive notices another process of this \
			 computer that opens the library, but not one on another computer or in a container",
			path.display()
		);
	}
	if let Err(e) = LockInfo::of_this_run(os_lock).write(&file) {
		if !os_lock {
			let _ = fs::remove_file(path);
			return Err(e);
		}
		// The kernel lock protects the library, and the text only names its owner.
		warn!("Cannot write {}: {e}", path.display());
	}
	Ok(Some(file))
}

pub(super) fn is_locked(path: &Path) -> io::Result<bool> {
	let file = File::open(path)?;
	let is_free = match file.try_lock_shared() {
		Ok(()) => true,
		Err(e) if is_taken(&e) => return Ok(true),
		Err(_) => false,
	};
	Ok(read_info(&file).is_some_and(|owner| is_running(&owner, &file, is_free)))
}

pub(super) fn release(file: File, path: &Path) {
	// Before the lock goes, so that nobody can lock a file that is about to be removed.
	if is_same_file(&file, path) {
		let _ = fs::remove_file(path);
	}
	// Closing is not enough while a child that was just forked shares the open file.
	let _ = file.unlock();
}

fn is_taken(error: &TryLockError) -> bool {
	match error {
		TryLockError::WouldBlock => true,
		// Linux passes on the refusal of an SMB server as EACCES, and a signal can end
		// the wait for a server.
		TryLockError::Error(e) => matches!(
			e.kind(),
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

/// `None` when the file is empty or damaged, as a crash or a full disk leaves it.
fn read_info(mut file: &File) -> Option<LockInfo> {
	let mut contents = String::new();
	file.seek(SeekFrom::Start(0)).ok()?;
	file.read_to_string(&mut contents).ok()?;
	serde_json::from_str(&contents).ok()
}

fn is_same_file(file: &File, path: &Path) -> bool {
	match (file.metadata(), fs::metadata(path)) {
		(Ok(a), Ok(b)) => (a.dev(), a.ino()) == (b.dev(), b.ino()),
		_ => false,
	}
}

/// Whether the owner that the lock file names still runs.
///
/// `is_free` says that this process got the kernel lock. Where it cannot ask for one,
/// an owner that has it looks the same as an owner without.
fn is_running(owner: &LockInfo, file: &File, is_free: bool) -> bool {
	if owner.os_lock && is_free {
		return false;
	}
	// Our own PID with another run's ID: an earlier run that had the same PID (a
	// restarted container) left the file behind.
	if owner.process_id == std::process::id() {
		return owner.is_of_this_run();
	}
	has_open(owner.process_id, file)
}

/// Whether a process has the lock file open, as every version does while it owns it.
///
/// That a process with this PID exists proves nothing. After a restart it can be any
/// program, and the library would stay closed for as long as that one runs.
#[cfg(any(target_os = "linux", target_os = "android"))]
fn has_open(pid: u32, file: &File) -> bool {
	let process = Path::new("/proc").join(pid.to_string());
	match fs::read_dir(process.join("fd")) {
		Ok(descriptors) => descriptors.flatten().any(|descriptor| {
			let descriptor = descriptor.path();
			// By name first: following a descriptor can wait for a dead network mount.
			fs::read_link(&descriptor)
				.is_ok_and(|target| target.to_string_lossy().contains(super::LOCK_FILENAME))
				&& is_same_file(file, &descriptor)
		}),
		// The files of another user's process are private, its name is not.
		Err(e) if e.kind() == io::ErrorKind::PermissionDenied => {
			fs::read_to_string(process.join("stat")).is_ok_and(|stat| is_live_wingdrive(&stat))
		}
		Err(_) => false,
	}
}

/// Reads name and state from a /proc/<pid>/stat line. The name is in parentheses and
/// can contain some itself. A zombie is still listed, but it holds nothing.
#[cfg(any(target_os = "linux", target_os = "android"))]
pub(super) fn is_live_wingdrive(stat: &str) -> bool {
	let (Some(start), Some(end)) = (stat.find('('), stat.rfind(')')) else {
		return false;
	};
	is_wingdrive(&stat[start + 1..end])
		&& !stat[end + 1..].trim_start().starts_with(['Z', 'X', 'x'])
}

/// These systems have no portable list of open files, so the name of the program decides.
#[cfg(not(any(target_os = "linux", target_os = "android")))]
fn has_open(pid: u32, _file: &File) -> bool {
	std::process::Command::new("ps")
		.args(["-o", "comm=", "-p", &pid.to_string()])
		.output()
		.is_ok_and(|output| {
			let program = String::from_utf8_lossy(&output.stdout);
			Path::new(program.trim())
				.file_name()
				.is_some_and(|name| is_wingdrive(&name.to_string_lossy()))
		})
}

/// `wing`, `wing-daemon`, `wing-server` and `WingDrive`.
fn is_wingdrive(program: &str) -> bool {
	program.to_ascii_lowercase().starts_with("wing")
}
