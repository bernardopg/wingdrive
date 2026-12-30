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
//! A folder can also be a link to another disk, or the mount point of one. Of a link only
//! the link is deleted: what is behind it can belong to somebody else. A mount point stays
//! behind as an empty folder.
//!
//! Building the library in a hidden folder and renaming that one would need no marker.
//! But Windows does not rename a folder while a file in it is open, such as the lock.

use super::{
	backup::{sync_dir, CONFIG_FILENAME},
	config::LibraryConfig,
	error::{LibraryError, Result},
	lock::{LibraryLock, LOCK_FILENAME},
	note::Note,
	LIBRARY_EXTENSION,
};

use std::{
	fs, io,
	path::{Path, PathBuf},
	time::{Duration, Instant, SystemTime},
};

/// In a library that is not finished. It becomes the `library.json`.
const CREATING: &str = ".winglibrary.creating";
/// In a library that is being deleted. It was the `library.json`.
const DELETING: &str = ".winglibrary.deleting";

/// In the root folder of an ext4 disk. Only root can delete it, and it belongs to the disk.
pub(super) const LOST_AND_FOUND: &str = "lost+found";

/// How long a file that cannot be deleted is tried again. A task that is about to end can
/// still add one, and on Windows a virus scanner can keep one open for a moment.
const PATIENCE: Duration = Duration::from_secs(2);
const RETRY_INTERVAL: Duration = Duration::from_millis(50);

/// What a folder with the extension of a library is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum State {
	/// No folder, or one whose disk is mounted and has nothing on it.
	Nothing,
	/// The mount point of a disk that is not there, a link to one, or a library that
	/// another process is about to create. Nothing in it tells which, so it is never
	/// deleted. Only a [`Note`] knows that a crash of this daemon left it.
	Empty,
	/// Somebody creates or deletes it, or a crash ended that.
	Unfinished,
	/// A library, which can be damaged.
	Library,
}

pub(super) async fn state(path: &Path) -> io::Result<State> {
	let mut entries = match tokio::fs::read_dir(path).await {
		Ok(entries) => entries,
		Err(e) if e.kind() == io::ErrorKind::NotFound => {
			// A link to nowhere is there, although nothing is behind it.
			return Ok(match tokio::fs::symlink_metadata(path).await {
				Ok(metadata) if metadata.is_symlink() => State::Empty,
				_ => State::Nothing,
			});
		}
		Err(e) => return Err(e),
	};
	let (mut has_marker, mut has_lock, mut has_other) = (false, false, false);
	while let Some(entry) = entries.next_entry().await? {
		let name = entry.file_name();
		if name == CONFIG_FILENAME {
			return Ok(State::Library);
		}
		if name == LOST_AND_FOUND {
			continue;
		}
		has_marker |= name == CREATING || name == DELETING;
		has_lock |= name == LOCK_FILENAME;
		has_other |= name != LOCK_FILENAME;
	}
	Ok(match (has_marker, has_lock, has_other) {
		(true, ..) | (_, true, false) => State::Unfinished,
		(false, false, false) if is_mounted(path) => State::Nothing,
		(false, false, false) => State::Empty,
		(false, _, true) => State::Library,
	})
}

/// Whether a disk is mounted on the folder. A bind mount of the same disk looks like none.
#[cfg(unix)]
fn is_mounted(path: &Path) -> bool {
	use std::os::unix::fs::MetadataExt;
	// The disk is mounted where a link leads to, and the link can be on another disk.
	let Ok(path) = fs::canonicalize(path) else {
		return false;
	};
	let device = |path: &Path| fs::metadata(path).map(|metadata| metadata.dev()).ok();
	path.parent()
		.and_then(device)
		.zip(device(&path))
		.is_some_and(|(parent, own)| parent != own)
}

/// Windows mounts a disk on a folder through a link, and only a link to nowhere is empty.
#[cfg(not(unix))]
fn is_mounted(_path: &Path) -> bool {
	false
}

/// How much is in a folder. If it is not the same a moment later, somebody still copies
/// the library there.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct Contents {
	entries: u64,
	bytes: u64,
	newest: Option<SystemTime>,
	/// The first path that this user may not look at. The rest still tells whether the
	/// copy goes on.
	pub(super) unreadable: Option<(PathBuf, io::ErrorKind)>,
}

/// `NotFound` means that something went away during the look, so it is not a quiet folder.
pub(super) async fn contents(path: &Path) -> io::Result<Contents> {
	let path = path.to_path_buf();
	tokio::task::spawn_blocking(move || contents_blocking(path))
		.await
		.map_err(io::Error::other)?
}

fn contents_blocking(path: PathBuf) -> io::Result<Contents> {
	let mut found = Contents::default();
	let mut pending = vec![path];
	while let Some(folder) = pending.pop() {
		let entries = match fs::read_dir(&folder) {
			Err(e) if e.kind() != io::ErrorKind::NotFound => {
				found.unreadable.get_or_insert((folder, e.kind()));
				continue;
			}
			entries => entries?,
		};
		for entry in entries {
			let entry = entry?;
			let name = entry.file_name();
			// Others take the lock for a moment to see whether it is free, and only root can
			// look into the other one.
			if name == LOCK_FILENAME || name == LOST_AND_FOUND {
				continue;
			}
			let metadata = match entry.metadata() {
				Err(e) if e.kind() != io::ErrorKind::NotFound => {
					found.unreadable.get_or_insert((entry.path(), e.kind()));
					continue;
				}
				metadata => metadata?,
			};
			found.entries += 1;
			found.newest = found.newest.max(metadata.modified().ok());
			if metadata.is_dir() {
				pending.push(entry.path());
			} else {
				found.bytes += metadata.len();
			}
		}
	}
	Ok(found)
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
/// never build in the same one. Until its marker is there, a note in `data_dir` says that
/// the empty folder is ours.
pub(super) async fn create(
	base: &Path,
	name: &str,
	data_dir: &Path,
) -> Result<(PathBuf, LibraryLock)> {
	let mut number = 0;
	for _ in 0..1000 {
		let path = numbered(base, name, number);
		// `create_dir` decides, but a note must not name a folder that was there before.
		if tokio::fs::symlink_metadata(&path).await.is_ok() {
			number += 1;
			continue;
		}
		let _note = Note::write(data_dir, &path).await;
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

/// Like `publish`, with a config that is already written, under a name of its own in the
/// folder.
pub(super) async fn publish_file(path: &Path, config: &str) -> Result<()> {
	tokio::fs::rename(path.join(config), path.join(CREATING)).await?;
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
	let path = &without_trailing_separator(path);
	if is_link(path).await? {
		return remove_link(path, lock).await;
	}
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
	let path = &without_trailing_separator(path);
	if is_link(path).await? {
		return remove_link(path, lock).await;
	}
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
	Ok(unless_gone_or_mounted(tokio::fs::remove_dir(path).await)?)
}

/// `link/` is the folder behind the link, and `link` is the link.
fn without_trailing_separator(path: &Path) -> PathBuf {
	path.components().collect()
}

/// Whether the folder of a library is a symbolic link, or a junction on Windows.
async fn is_link(path: &Path) -> io::Result<bool> {
	Ok(tokio::fs::symlink_metadata(path).await?.is_symlink())
}

/// Deletes a link to nowhere, such as to a disk that is not there. `false` when `path` is
/// something else. There is no lock to take behind it.
pub(super) async fn remove_dangling_link(path: &Path) -> io::Result<bool> {
	let path = &without_trailing_separator(path);
	if !is_link(path).await? || tokio::fs::try_exists(path).await? {
		return Ok(false);
	}
	unlink(path).await?;
	Ok(true)
}

/// Windows deletes a link to a folder like a folder.
pub(super) async fn unlink(path: &Path) -> io::Result<()> {
	if let Err(e) = tokio::fs::remove_file(path).await {
		tokio::fs::remove_dir(path).await.map_err(|_| e)?;
	}
	Ok(())
}

/// Deletes the link to a library and leaves the library as it is, without the lock file.
async fn remove_link(path: &Path, mut lock: LibraryLock) -> Result<()> {
	lock.moved_to(&tokio::fs::canonicalize(path).await?);
	unlink(path).await?;
	// After the link, so that nobody opens the library through it in between.
	drop(lock);
	Ok(())
}

/// Deletes a folder that is not a library. The lock goes with its last file.
pub(super) async fn remove(path: &Path, lock: LibraryLock) -> Result<()> {
	let path = path.to_path_buf();
	tokio::task::spawn_blocking(move || remove_with(&path, lock, |path| fs::remove_dir(path)))
		.await
		.map_err(io::Error::other)?
}

fn remove_with(
	path: &Path,
	mut lock: LibraryLock,
	remove_dir: impl Fn(&Path) -> io::Result<()>,
) -> Result<()> {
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
		let Err(e) = unless_gone_or_mounted(remove_dir(path)) else {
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

/// A folder where a disk is mounted cannot be deleted. Without its files it is not a
/// library any more, so it can stay.
pub(super) fn unless_gone_or_mounted(removed: io::Result<()>) -> io::Result<()> {
	match ignore_missing(removed) {
		Err(e) if e.kind() == io::ErrorKind::ResourceBusy => Ok(()),
		removed => removed,
	}
}

fn remove_contents(path: &Path) -> io::Result<()> {
	for entry in leftovers(path)? {
		let path = entry.path();
		let removed = if entry.file_type()?.is_dir() {
			fs::remove_dir_all(&path)
		} else {
			// Windows deletes a link to a folder like a folder.
			fs::remove_file(&path).or_else(|e| fs::remove_dir(&path).map_err(|_| e))
		};
		ignore_missing(removed)?;
	}
	if leftovers(path)?.is_empty() {
		Ok(())
	} else {
		Err(io::ErrorKind::DirectoryNotEmpty.into())
	}
}

/// Everything except the files that keep others out until the end, and what is of the disk.
fn leftovers(path: &Path) -> io::Result<Vec<fs::DirEntry>> {
	let mut found = Vec::new();
	let entries = match fs::read_dir(path) {
		Ok(entries) => entries,
		Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(found),
		Err(e) => return Err(e),
	};
	for entry in entries {
		let entry = entry?;
		let name = entry.file_name();
		if ![LOCK_FILENAME, CREATING, DELETING, LOST_AND_FOUND]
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
