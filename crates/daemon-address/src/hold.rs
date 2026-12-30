//! # Work on a data folder without its daemon
//!
//! Whoever deletes or moves the files of an instance has to know that its daemon has ended, and
//! that no other one starts in the meantime. Both follow from the lock that every daemon holds.

use std::{
	io,
	path::{Path, PathBuf},
	time::{Duration, Instant},
};

use thiserror::Error;

use crate::record::{Lock, LockError};

/// Keeps every daemon away from a data folder until it is dropped.
///
/// A daemon of version 3.20 or earlier does not look at the lock.
pub struct Hold(pub(crate) Lock);

#[derive(Debug, Error)]
pub enum HoldError {
	#[error("The WingDrive daemon{} still uses {}", process(.process_id), .data_dir.display())]
	InUse {
		data_dir: PathBuf,
		process_id: Option<u32>,
	},
	#[error("The filesystem of {} has no file locks, so nothing shows whether a daemon uses it", .data_dir.display())]
	NoLocks { data_dir: PathBuf },
	#[error("Cannot lock {}: {source}", .data_dir.display())]
	Io {
		data_dir: PathBuf,
		source: io::Error,
	},
}

pub(crate) fn process(id: &Option<u32>) -> String {
	id.map(|id| format!(" (process {id})")).unwrap_or_default()
}

impl Hold {
	/// The folder that nobody else works on.
	pub fn data_dir(&self) -> &Path {
		self.0.data_dir()
	}

	/// Waits up to `limit` for the daemon of `data_dir` to end. The record of its port stays
	/// for the next start.
	pub async fn take(data_dir: &Path, limit: Duration) -> Result<Self, HoldError> {
		let data_dir = data_dir.to_path_buf();
		let folder = data_dir.clone();
		let deadline = Instant::now() + limit;
		let taken = tokio::task::spawn_blocking(move || loop {
			match Lock::hold(&folder) {
				Err(LockError::Taken(_)) if Instant::now() < deadline => {}
				result => return result,
			}
		})
		.await
		.unwrap_or_else(|error| Err(LockError::Io(io::Error::other(error))));
		match taken {
			Ok(lock) if lock.is_locked() => Ok(Self(lock)),
			Ok(_) => Err(HoldError::NoLocks { data_dir }),
			Err(LockError::Taken(process_id)) => Err(HoldError::InUse {
				data_dir,
				process_id,
			}),
			Err(LockError::Io(source)) => Err(HoldError::Io { data_dir, source }),
		}
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::{instance_data_dir, recorded_address, Claim, Listen};

	const SOON: Duration = Duration::from_millis(100);

	#[tokio::test]
	async fn a_hold_waits_for_the_daemon_and_keeps_the_next_one_away() {
		let base = tempfile::tempdir().unwrap();
		let folder = instance_data_dir(base.path(), Some("held"));
		let start = || Claim::take(&folder, Listen::Instance("held".into()));
		let daemon = start().await.unwrap();
		let address = daemon.address().to_string();
		let error = Hold::take(&folder, SOON).await.err().unwrap();
		assert!(matches!(error, HoldError::InUse { .. }), "{error}");
		assert_eq!(recorded_address(&folder).as_deref(), Some(address.as_str()));

		let ending = tokio::spawn(async move {
			tokio::time::sleep(SOON).await;
			drop(daemon);
		});
		let hold = Hold::take(&folder, Duration::from_secs(10)).await.unwrap();
		assert!(ending.is_finished());
		assert_eq!(recorded_address(&folder), None);
		assert!(start().await.is_err());

		drop(hold);
		assert_eq!(start().await.unwrap().address(), address);
	}

	#[tokio::test]
	async fn a_hold_creates_no_folder_and_writes_through_no_link() {
		let base = tempfile::tempdir().unwrap();
		let missing = base.path().join("missing");
		assert!(Hold::take(&missing, SOON).await.is_err());
		assert!(!missing.exists());

		#[cfg(unix)]
		{
			let outside = base.path().join("outside");
			std::fs::write(&outside, "keep").unwrap();
			let folder = base.path().join("folder");
			std::fs::create_dir(&folder).unwrap();
			std::os::unix::fs::symlink(&outside, folder.join("daemon.lock")).unwrap();
			assert!(Hold::take(&folder, SOON).await.is_err());
			assert_eq!(std::fs::read_to_string(&outside).unwrap(), "keep");
		}
	}
}
