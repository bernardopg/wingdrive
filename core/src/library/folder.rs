//! # A library folder that is created or deleted
//!
//! Another daemon can watch the same libraries folder, and a crash can end a creation
//! or a deletion at any point. A folder therefore counts as a library only while it has
//! a `library.json`. A new library gets that file last and a deleted one loses it first,
//! each time by one rename. In between, a marker takes the place of the file, and the
//! library lock tells whether somebody is still at work.
//!
//! A marker without an owner is what a crash left, and whoever finds it finishes the
//! deletion. A folder that has neither the marker nor the `library.json` can be a
//! damaged library, so it is never touched.
//!
//! Building the library in a hidden folder and renaming that one would need no marker.
//! But Windows does not rename a folder while a file in it is open, such as the lock.

use super::{
	backup::{sync_dir, CONFIG_FILENAME},
	config::LibraryConfig,
	error::{LibraryError, Result},
	lock::{LibraryLock, LOCK_FILENAME},
	LIBRARY_EXTENSION,
};

use std::{
	fs, io,
	path::{Path, PathBuf},
	time::{Duration, Instant},
};

/// In a library that is not finished. It becomes the `library.json`.
const CREATING: &str = ".winglibrary.creating";
/// In a library that is being deleted. It was the `library.json`.
const DELETING: &str = ".winglibrary.deleting";

/// How long a file that cannot be deleted is tried again. A task that is about to end can
/// still add one, and on Windows a virus scanner can keep one open for a moment.
const PATIENCE: Duration = Duration::from_secs(2);
const RETRY_INTERVAL: Duration = Duration::from_millis(50);

/// What a folder with the extension of a library is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum State {
	Missing,
	/// A library that somebody is about to create, or the mount point of a disk that is
	/// not there. It is never deleted, because nothing says that WingDrive made it.
	Empty,
	/// Somebody creates or deletes it, or a crash ended that.
	Unfinished,
	/// A library, which can be damaged.
	Library,
}

pub(super) async fn state(path: &Path) -> io::Result<State> {
	let mut entries = match tokio::fs::read_dir(path).await {
		Ok(entries) => entries,
		Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(State::Missing),
		Err(e) => return Err(e),
	};
	let (mut has_marker, mut has_lock, mut has_other) = (false, false, false);
	while let Some(entry) = entries.next_entry().await? {
		let name = entry.file_name();
		if name == CONFIG_FILENAME {
			return Ok(State::Library);
		}
		has_marker |= name == CREATING || name == DELETING;
		has_lock |= name == LOCK_FILENAME;
		has_other |= name != LOCK_FILENAME;
	}
	Ok(match (has_marker, has_lock, has_other) {
		(true, ..) | (_, true, false) => State::Unfinished,
		(false, false, false) => State::Empty,
		(false, _, true) => State::Library,
	})
}

/// Takes the library lock, which can wait for the server of a network filesystem.
pub(super) async fn lock(path: &Path) -> Result<LibraryLock> {
	let path = path.to_path_buf();
	tokio::task::spawn_blocking(move || LibraryLock::acquire(&path))
		.await
		.map_err(io::Error::other)?
}

/// The folder for a library called `name`, or with a number if that one is taken.
fn numbered(base: &Path, name: &str, number: usize) -> PathBuf {
	base.join(match number {
		0 => format!("{name}.{LIBRARY_EXTENSION}"),
		_ => format!("{name} {number}.{LIBRARY_EXTENSION}"),
	})
}

/// Creates the folder of a new library and locks it before anything else is in it.
///
/// Only one process can create a folder, so two daemons that share the libraries folder
/// never build in the same one.
pub(super) async fn create(base: &Path, name: &str) -> Result<(PathBuf, LibraryLock)> {
	let mut number = 0;
	for _ in 0..1000 {
		let path = numbered(base, name, number);
		match tokio::fs::create_dir(&path).await {
			Ok(()) => {}
			Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
				number += 1;
				continue;
			}
			Err(e) => return Err(e.into()),
		}
		let lock = match lock(&path).await {
			Ok(lock) => lock,
			// Another daemon that starts saw the lock file alone and took it for a leftover.
			Err(LibraryError::IoError(e)) if e.kind() == io::ErrorKind::NotFound => continue,
			Err(e) => {
				let _ = tokio::fs::remove_dir(&path).await;
				return Err(e);
			}
		};
		if let Err(e) = tokio::fs::File::create_new(path.join(CREATING)).await {
			drop(lock);
			let _ = tokio::fs::remove_dir(&path).await;
			return Err(e.into());
		}
		return Ok((path, lock));
	}
	Err(LibraryError::Other(
		"Could not find unique library name".to_string(),
	))
}

/// Makes a library out of a folder that is complete, in one step for everybody who looks.
pub(super) async fn publish(path: &Path, config: &LibraryConfig) -> Result<()> {
	let marker = path.join(CREATING);
	config.save(&marker).await?;
	finish(path).await
}

/// Fills a new folder with the complete library in `staging`, which is on the same
/// filesystem, and publishes it.
pub(super) async fn move_in(path: &Path, staging: &Path) -> Result<()> {
	let mut entries = tokio::fs::read_dir(staging).await?;
	while let Some(entry) = entries.next_entry().await? {
		let name = entry.file_name();
		let to = if name == CONFIG_FILENAME {
			path.join(CREATING)
		} else {
			path.join(name)
		};
		tokio::fs::rename(entry.path(), to).await?;
	}
	finish(path).await
}

async fn finish(path: &Path) -> Result<()> {
	tokio::fs::rename(path.join(CREATING), path.join(CONFIG_FILENAME)).await?;
	// A power cut could otherwise bring the marker back after the library was in use, and
	// the next start would delete it.
	sync_dir(path).await;
	Ok(())
}

/// Deletes a library, whose lock the caller has.
pub(super) async fn delete(path: &Path, lock: LibraryLock) -> Result<()> {
	let marker = path.join(DELETING);
	match tokio::fs::rename(path.join(CONFIG_FILENAME), &marker).await {
		Err(e) if e.kind() == io::ErrorKind::NotFound => {
			tokio::fs::File::create(&marker).await?;
		}
		renamed => renamed?,
	}
	sync_dir(path).await;
	remove(path, lock).await
}

/// Deletes the `Unfinished` folder that a crash left. The caller has its lock.
pub(super) async fn remove_leftover(path: &Path, lock: LibraryLock) -> Result<()> {
	let marker = path.join(DELETING);
	// A network filesystem can show a listing from before the library was finished. The
	// server decides about a rename, and then there is no marker to rename.
	let is_marked = match tokio::fs::rename(path.join(CREATING), &marker).await {
		Ok(()) => true,
		Err(e) if e.kind() == io::ErrorKind::NotFound => {
			match tokio::fs::File::open(&marker).await {
				Ok(_) => true,
				Err(e) if e.kind() == io::ErrorKind::NotFound => false,
				Err(e) => return Err(e.into()),
			}
		}
		Err(e) => return Err(e.into()),
	};
	if is_marked {
		return remove(path, lock).await;
	}
	drop(lock);
	// Refuses a folder that has more in it than the lock file.
	Ok(tokio::fs::remove_dir(path).await?)
}

/// Deletes a folder that is not a library. The lock goes with its last file.
pub(super) async fn remove(path: &Path, lock: LibraryLock) -> Result<()> {
	let path = path.to_path_buf();
	tokio::task::spawn_blocking(move || remove_blocking(&path, lock))
		.await
		.map_err(io::Error::other)?
}

fn remove_blocking(path: &Path, mut lock: LibraryLock) -> Result<()> {
	let deadline = Instant::now() + PATIENCE;
	loop {
		while let Err(e) = remove_contents(path) {
			if Instant::now() >= deadline {
				return Err(e.into());
			}
			std::thread::sleep(RETRY_INTERVAL);
		}
		for marker in [CREATING, DELETING] {
			ignore_missing(fs::remove_file(path.join(marker)))?;
		}
		// Windows deletes the lock file when its owner closes it, and never before.
		drop(lock);
		let Err(e) = ignore_missing(fs::remove_dir(path)) else {
			return Ok(());
		};
		// Something new is in the folder. With the marker it stays a leftover, which the
		// next start removes if this does not.
		fs::File::create(path.join(DELETING))?;
		if Instant::now() >= deadline {
			return Err(e.into());
		}
		std::thread::sleep(RETRY_INTERVAL);
		lock = LibraryLock::acquire(path)?;
	}
}

fn ignore_missing(removed: io::Result<()>) -> io::Result<()> {
	match removed {
		Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
		removed => removed,
	}
}

fn remove_contents(path: &Path) -> io::Result<()> {
	for entry in contents(path)? {
		let path = entry.path();
		let removed = if entry.file_type()?.is_dir() {
			fs::remove_dir_all(&path)
		} else {
			// Windows deletes a link to a folder like a folder.
			fs::remove_file(&path).or_else(|e| fs::remove_dir(&path).map_err(|_| e))
		};
		ignore_missing(removed)?;
	}
	if contents(path)?.is_empty() {
		Ok(())
	} else {
		Err(io::ErrorKind::DirectoryNotEmpty.into())
	}
}

/// Everything except the files that keep others out until the end.
fn contents(path: &Path) -> io::Result<Vec<fs::DirEntry>> {
	let mut found = Vec::new();
	let entries = match fs::read_dir(path) {
		Ok(entries) => entries,
		Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(found),
		Err(e) => return Err(e),
	};
	for entry in entries {
		let entry = entry?;
		let name = entry.file_name();
		if ![LOCK_FILENAME, CREATING, DELETING]
			.iter()
			.any(|kept| name == *kept)
		{
			found.push(entry);
		}
	}
	Ok(found)
}

#[cfg(test)]
#[path = "folder/tests.rs"]
mod tests;
