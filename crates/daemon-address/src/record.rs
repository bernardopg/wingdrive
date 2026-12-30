//! # Record of a daemon's port
//!
//! `daemon.lock` in the data folder names the port of its daemon. The daemon holds a lock on the
//! file for as long as it runs, of the kind that `core::library::lock` uses: `flock` on Unix, a
//! share mode on Windows. The kernel lets go of it however the process ends, so a lock that can
//! be taken belongs to nobody, and what the file says is history.
//!
//! The file stays when the daemon stops. The next one reads its port there and asks for it again,
//! and the other instances leave that port alone in the meantime.

use std::{
	fs::File,
	io::{self, Read, Seek, SeekFrom, Write},
	path::{Path, PathBuf},
	time::Instant,
};

use serde::{Deserialize, Serialize};
use tracing::warn;

use crate::{loopback, PATIENCE, RETRY_INTERVAL};

#[cfg(unix)]
#[path = "record/unix.rs"]
mod platform;
#[cfg(windows)]
#[path = "record/windows.rs"]
mod platform;

pub(crate) const FILE_NAME: &str = "daemon.lock";

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Record {
	/// Whose port this is. A copy of a data folder brings the file along, but not the port.
	pub instance: Option<String>,
	/// The port of the last start, and of this one once `is_taken`.
	pub port: Option<u16>,
	/// The daemon with this process ID has `port`. It may not listen yet.
	pub is_taken: bool,
	pub process_id: u32,
}

impl Record {
	fn read(mut file: &File) -> Option<Self> {
		let mut text = String::new();
		file.seek(SeekFrom::Start(0)).ok()?;
		file.read_to_string(&mut text).ok()?;
		serde_json::from_str(&text).ok()
	}

	/// Replaces what `file` says.
	///
	/// Only a failure to clear it is an error, because a port of an earlier run must not stay.
	/// On a full disk the file ends up empty. The daemon then still starts, so that somebody can
	/// free space with it, and clients find it on the port of its name.
	fn write(&self, mut file: &File) -> io::Result<()> {
		let json = serde_json::to_string_pretty(self)?;
		file.set_len(0)?;
		file.seek(SeekFrom::Start(0))?;
		if let Err(error) = file.write_all(json.as_bytes()) {
			warn!("Cannot record the port of this daemon: {error}");
		}
		Ok(())
	}

	pub fn taken_port(&self) -> Option<u16> {
		self.port.filter(|_| self.is_taken)
	}
}

/// Whether the daemon that wrote a record still runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Writer {
	Runs,
	Gone,
	/// The lock says nothing, for example on a filesystem without locks. The daemon has to.
	Unknown,
}

/// The record in `data_dir` and whether it is current.
///
/// The lock is looked at first. A daemon that starts gets the lock before it replaces the port
/// of an earlier run, so the other order could take the old port for the new one.
pub(crate) fn read(data_dir: &Path) -> Option<(Record, Writer)> {
	let path = data_dir.join(FILE_NAME);
	let writer = platform::writer(&path).ok()?;
	let record = Record::read(&File::open(path).ok()?).unwrap_or_default();
	Some((record, writer))
}

/// The port that the instance in `data_dir` had last, also while it is stopped.
pub(crate) fn last_port(data_dir: &Path) -> Option<u16> {
	let record = Record::read(&File::open(data_dir.join(FILE_NAME)).ok()?)?;
	// The folder's name tells an instance from a copy of another one.
	let is_original = record.instance.as_deref() == data_dir.file_name()?.to_str();
	record.port.filter(|_| is_original)
}

/// The address that the running daemon of `data_dir` has taken. It listens there once its core
/// is open.
///
/// `None` when no daemon runs, when it still chooses its port, when it is of a version that
/// writes no record, and on a filesystem without locks.
pub fn recorded_address(data_dir: &Path) -> Option<String> {
	match read(data_dir)? {
		(record, Writer::Runs) => record.taken_port().map(loopback),
		_ => None,
	}
}

pub(crate) enum LockError {
	/// The daemon with this process ID has the data folder, when the file says so.
	Taken(Option<u32>),
	Io(io::Error),
}

/// The hold on a data folder, until it is dropped.
pub(crate) struct Lock {
	file: File,
	path: PathBuf,
	record: Record,
	/// Whether the record is this process's to change.
	is_owner: bool,
}

/// What `Lock` is taken for.
enum Purpose<'a> {
	/// To run the daemon of this instance.
	Daemon(Option<&'a str>),
	/// To keep daemons away. The record goes on as it was.
	Maintenance,
}

impl Lock {
	/// Takes the lock of `data_dir`, and the record that the last daemon left there.
	///
	/// It waits up to `PATIENCE`, and for as long as a network filesystem does not answer, so
	/// async code calls it through `spawn_blocking`.
	pub fn take(data_dir: &Path, instance: Option<&str>) -> Result<Self, LockError> {
		std::fs::create_dir_all(data_dir).map_err(LockError::Io)?;
		Self::take_for(data_dir, Purpose::Daemon(instance))
	}

	/// Takes the lock of `data_dir`, which must exist, without being its daemon.
	pub fn hold(data_dir: &Path) -> Result<Self, LockError> {
		Self::take_for(data_dir, Purpose::Maintenance)
	}

	fn take_for(data_dir: &Path, purpose: Purpose<'_>) -> Result<Self, LockError> {
		let path = data_dir.join(FILE_NAME);
		// The record is written in place, so a link would send it out of the folder.
		if path.is_symlink() {
			return Err(LockError::Io(io::Error::new(
				io::ErrorKind::InvalidInput,
				format!("{} is a link", path.display()),
			)));
		}
		let deadline = Instant::now() + PATIENCE;
		let (file, is_locked) = loop {
			if let Some(opened) = platform::try_lock(&path).map_err(LockError::Io)? {
				break opened;
			}
			if Instant::now() >= deadline {
				let owner = File::open(&path).ok().and_then(|file| Record::read(&file));
				return Err(LockError::Taken(
					owner.map(|owner| owner.process_id).filter(|id| *id != 0),
				));
			}
			std::thread::sleep(RETRY_INTERVAL);
		};
		let last = Record::read(&file).unwrap_or_default();
		let (instance, port) = match purpose {
			Purpose::Maintenance => (last.instance, last.port),
			Purpose::Daemon(instance) => (
				instance.map(str::to_string),
				last.port.filter(|_| last.instance.as_deref() == instance),
			),
		};
		let lock = Self {
			file,
			path,
			record: Record {
				instance,
				port,
				is_taken: false,
				process_id: std::process::id(),
			},
			is_owner: is_locked,
		};
		// Before anything else, because the lock already vouches for what the file says. Without
		// one, the file can still be the record of a running daemon.
		if is_locked {
			lock.save().map_err(LockError::Io)?;
		}
		Ok(lock)
	}

	pub fn data_dir(&self) -> &Path {
		self.path.parent().unwrap_or(&self.path)
	}

	pub fn instance(&self) -> Option<&str> {
		self.record.instance.as_deref()
	}

	/// Whether the filesystem keeps other processes away.
	pub fn is_locked(&self) -> bool {
		self.is_owner
	}

	/// The port of the last start of this instance.
	pub fn last_port(&self) -> Option<u16> {
		self.record.port
	}

	/// Tells the clients that this daemon has `port`.
	pub fn publish(&mut self, port: u16) -> io::Result<()> {
		self.record.port = Some(port);
		self.record.is_taken = true;
		self.is_owner = true;
		self.save()
	}

	fn save(&self) -> io::Result<()> {
		self.record.write(&self.file)
	}
}

impl Drop for Lock {
	fn drop(&mut self) {
		self.record.is_taken = false;
		if self.is_owner {
			if let Err(error) = self.save() {
				// The lock goes away below, and nobody trusts the file without it.
				warn!("Cannot write {}: {error}", self.path.display());
			}
		}
		platform::unlock(&self.file);
	}
}

#[cfg(test)]
#[path = "record/tests.rs"]
mod tests;
