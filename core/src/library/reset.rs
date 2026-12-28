//! # Deleting all libraries
//!
//! A reset deletes the libraries folder of a data folder. Another computer or container
//! can share that folder and have a library in it open, so each one is deleted under its
//! own lock, like by hand, and one in use stays. The daemon and `wing restart --reset`,
//! which runs while no daemon does, both come here.

use super::{
	config::LibraryConfig,
	error::{LibraryError, Result},
	folder,
};

use std::{io::ErrorKind, path::Path};
use tracing::warn;

/// Deletes the libraries folder and returns the names of the libraries that stay, because
/// another process has them open.
///
/// If the folder is a link, only the link goes. If a disk is mounted there, the empty
/// folder stays. The caller has none of the libraries open.
pub async fn delete_libraries(folder: &Path) -> Result<Vec<String>> {
	match tokio::fs::symlink_metadata(folder).await {
		Ok(metadata) if metadata.is_symlink() => {
			// Windows deletes a link to a folder like a folder.
			if let Err(e) = tokio::fs::remove_file(folder).await {
				tokio::fs::remove_dir(folder).await.map_err(|_| e)?;
			}
			return Ok(Vec::new());
		}
		Err(e) if e.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
		metadata => metadata?,
	};
	// Another process can put something there meanwhile, but not all the time.
	let mut tries = 0;
	loop {
		let kept = delete_unused(folder).await?;
		if !kept.is_empty() {
			return Ok(kept);
		}
		tries += 1;
		match folder::unless_gone_or_mounted(tokio::fs::remove_dir(folder).await) {
			Ok(()) => return Ok(kept),
			Err(e) if e.kind() == ErrorKind::DirectoryNotEmpty && tries < 10 => {}
			Err(e) => return Err(e.into()),
		}
	}
}

async fn delete_unused(folder: &Path) -> Result<Vec<String>> {
	let mut kept = Vec::new();
	let mut entries = tokio::fs::read_dir(folder).await?;
	while let Some(entry) = entries.next_entry().await? {
		let path = entry.path();
		if !crate::branding::is_library_dir_name(&path) {
			if entry.file_name() == folder::LOST_AND_FOUND {
				continue;
			}
			if entry.file_type().await?.is_dir() {
				tokio::fs::remove_dir_all(&path).await?;
			} else {
				tokio::fs::remove_file(&path).await?;
			}
			continue;
		}
		match folder::lock(&path).await {
			Ok(lock) => folder::delete(&path, lock).await?,
			Err(LibraryError::AlreadyInUse) => {
				let name = match LibraryConfig::load(&path.join("library.json")).await {
					Ok(config) => config.name,
					// Another process creates it or deletes it.
					Err(_) => path
						.file_stem()
						.unwrap_or_default()
						.to_string_lossy()
						.into_owned(),
				};
				warn!("{:?} stays, because another process has it open", path);
				kept.push(name);
			}
			Err(e) => return Err(e),
		}
	}
	kept.sort();
	Ok(kept)
}
