//! # Deleting all libraries
//!
//! A reset deletes the libraries folder of a data folder. Another computer or container
//! can share that folder and have a library in it open, so each one is deleted under its
//! own lock, like by hand, and one in use stays. The daemon and `wing stop --reset`,
//! which runs while no daemon does, both come here.
//!
//! One library that cannot be deleted does not stop the rest. A reset that ends in the
//! middle would leave the settings and the pairings, which go last, and nobody
//! could tell what is still there.

use super::{
	backup::STAGING_PREFIX,
	config::LibraryConfig,
	error::{LibraryError, Result},
	folder,
};

use std::{
	ffi::OsStr,
	io::ErrorKind,
	path::{Path, PathBuf},
};
use tracing::warn;

/// What is still in the libraries folder.
#[derive(Debug, Default)]
pub struct Remaining {
	/// Names of the libraries that another process has open
	pub in_use: Vec<String>,
	/// What could not be deleted, and why
	pub failed: Vec<(PathBuf, LibraryError)>,
}

impl Remaining {
	pub fn is_empty(&self) -> bool {
		self.in_use.is_empty() && self.failed.is_empty()
	}
}

/// Deletes the libraries in a libraries folder, and the folder, and says what stays.
///
/// What WingDrive did not put there stays too, without a word. If the folder is a link,
/// only the link goes. If a disk is mounted there, the empty folder stays. The caller has
/// none of the libraries open.
pub async fn delete_libraries(folder: &Path) -> Remaining {
	let mut remaining = Remaining::default();
	if let Err(e) = delete_folder(folder, &mut remaining).await {
		remaining.failed.push((folder.to_path_buf(), e));
	}
	remaining.in_use.sort();
	remaining
		.failed
		.sort_by(|(one, _), (other, _)| one.cmp(other));
	remaining
}

async fn delete_folder(folder: &Path, remaining: &mut Remaining) -> Result<()> {
	match tokio::fs::symlink_metadata(folder).await {
		Ok(metadata) if metadata.is_symlink() => return Ok(folder::unlink(folder).await?),
		Err(e) if e.kind() == ErrorKind::NotFound => return Ok(()),
		metadata => metadata?,
	};
	// Another process can put something there meanwhile, but not all the time.
	let mut tries = 0;
	loop {
		let has_other_files = delete_unused(folder, remaining).await?;
		if has_other_files || !remaining.is_empty() {
			return Ok(());
		}
		tries += 1;
		match folder::unless_gone_or_mounted(tokio::fs::remove_dir(folder).await) {
			Err(e) if e.kind() == ErrorKind::DirectoryNotEmpty && tries < 10 => {}
			removed => return Ok(removed?),
		}
	}
}

/// Returns whether something of somebody else is in the folder.
async fn delete_unused(folder: &Path, remaining: &mut Remaining) -> Result<bool> {
	let mut has_other_files = false;
	let mut entries = tokio::fs::read_dir(folder).await?;
	while let Some(entry) = entries.next_entry().await? {
		let path = entry.path();
		let deleted = if crate::branding::is_library_dir_name(&path) {
			delete_library(&path).await
		} else if is_unfinished(&entry.file_name()) {
			delete_unfinished(&entry)
				.await
				.map_err(LibraryError::IoError)
		} else {
			// The other one is of the disk, not of a person.
			has_other_files |= entry.file_name() != folder::LOST_AND_FOUND;
			continue;
		};
		match deleted {
			Ok(()) => {}
			Err(LibraryError::AlreadyInUse) => {
				warn!("{:?} stays, because another process has it open", path);
				remaining.in_use.push(name(&path).await);
			}
			Err(e) => remaining.failed.push((path, e)),
		}
	}
	Ok(has_other_files)
}

async fn delete_library(path: &Path) -> Result<()> {
	if folder::remove_dangling_link(path).await? {
		return Ok(());
	}
	let lock = folder::lock(path).await?;
	folder::delete(path, lock).await
}

/// A hidden folder in which a backup or, up to version 3.20, a restored library was built. A
/// crash left it, and it has a whole library in it.
fn is_unfinished(name: &OsStr) -> bool {
	name.to_str().is_some_and(|name| {
		[STAGING_PREFIX, ".wing-restore-"]
			.iter()
			.any(|prefix| name.starts_with(prefix))
	})
}

async fn delete_unfinished(entry: &tokio::fs::DirEntry) -> std::io::Result<()> {
	if entry.file_type().await?.is_dir() {
		tokio::fs::remove_dir_all(entry.path()).await
	} else {
		folder::unlink(&entry.path()).await
	}
}

async fn name(path: &Path) -> String {
	match LibraryConfig::load(&path.join("library.json")).await {
		Ok(config) => config.name,
		// Another process creates it or deletes it.
		Err(_) => path
			.file_stem()
			.unwrap_or_default()
			.to_string_lossy()
			.into_owned(),
	}
}
