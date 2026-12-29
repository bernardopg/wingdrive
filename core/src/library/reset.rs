//! # Deleting all libraries
//!
//! A reset deletes the libraries folder of a data folder. Another computer or container
//! can share that folder and have a library in it open, so each one is deleted under its
//! own lock, like by hand, and one in use stays. The daemon and `wing restart --reset`,
//! which runs while no daemon does, both come here.
//!
//! One library that cannot be deleted does not stop the rest. A reset that ends in the
//! middle would leave the settings and the pairings, which go last, and nobody
//! could tell what is still there.

use super::{
	config::LibraryConfig,
	error::{LibraryError, Result},
	folder,
};

use std::{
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

/// Deletes the libraries folder and says what stays.
///
/// If the folder is a link, only the link goes. If a disk is mounted there, the empty
/// folder stays. The caller has none of the libraries open.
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
		delete_unused(folder, remaining).await?;
		if !remaining.is_empty() {
			return Ok(());
		}
		tries += 1;
		match folder::unless_gone_or_mounted(tokio::fs::remove_dir(folder).await) {
			Err(e) if e.kind() == ErrorKind::DirectoryNotEmpty && tries < 10 => {}
			removed => return Ok(removed?),
		}
	}
}

async fn delete_unused(folder: &Path, remaining: &mut Remaining) -> Result<()> {
	let mut entries = tokio::fs::read_dir(folder).await?;
	while let Some(entry) = entries.next_entry().await? {
		let path = entry.path();
		if entry.file_name() == folder::LOST_AND_FOUND {
			continue;
		}
		let deleted = if crate::branding::is_library_dir_name(&path) {
			delete_library(&path).await
		} else {
			delete_other(&entry).await.map_err(LibraryError::IoError)
		};
		match deleted {
			Ok(()) => {}
			Err(LibraryError::AlreadyInUse) => {
				warn!("{:?} stays, because another process has it open", path);
				remaining.in_use.push(name(&path).await);
			}
			Err(e) => {
				warn!("Failed to delete {:?}: {}", path, e);
				remaining.failed.push((path, e));
			}
		}
	}
	Ok(())
}

async fn delete_library(path: &Path) -> Result<()> {
	if folder::remove_dangling_link(path).await? {
		return Ok(());
	}
	let lock = folder::lock(path).await?;
	folder::delete(path, lock).await
}

async fn delete_other(entry: &tokio::fs::DirEntry) -> std::io::Result<()> {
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
