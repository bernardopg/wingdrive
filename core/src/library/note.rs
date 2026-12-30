//! # Notes about folders that are not finished
//!
//! Some folders say nothing about themselves after a crash. The hidden folder of a backup
//! can be on any disk. The folder of a new library is empty for a moment, and then looks
//! like the mount point of a disk that is not there, which has to stay. The daemon
//! therefore writes a note into its data folder before it creates one of them, and
//! deletes it when the folder is finished or tells for itself what it is.
//!
//! Only one daemon at a time uses a data folder. At the start of the next one the writer
//! of every note is gone, also when the folder itself is shared with other computers.

use super::backup::STAGING_PREFIX;

use std::{
	io,
	path::{Path, PathBuf},
};
use tokio::io::AsyncWriteExt;
use tracing::{info, warn};
use uuid::Uuid;

const NOTES_DIR: &str = "unfinished";

/// Lies in the data folder until it is dropped.
pub(super) struct Note(PathBuf);

impl Note {
	/// Without a note, a crash would only leave the folder behind. So a full data disk
	/// does not stop a backup to another one.
	pub(super) async fn write(data_dir: &Path, folder: &Path) -> Option<Self> {
		Self::try_write(data_dir, folder)
			.await
			.inspect_err(|e| warn!("A crash would leave {:?} behind: {}", folder, e))
			.ok()
	}

	async fn try_write(data_dir: &Path, folder: &Path) -> io::Result<Self> {
		let notes = data_dir.join(NOTES_DIR);
		tokio::fs::create_dir_all(&notes).await?;
		let note = Self(notes.join(format!("{}.json", Uuid::new_v4())));
		let mut file = tokio::fs::File::create_new(&note.0).await?;
		file.write_all(&serde_json::to_vec(&std::path::absolute(folder)?)?)
			.await?;
		file.flush().await?;
		file.sync_all().await?;
		Ok(note)
	}
}

impl Drop for Note {
	fn drop(&mut self) {
		let _ = std::fs::remove_file(&self.0);
	}
}

/// Removes the folders that the last daemon with this data folder could not finish.
///
/// For the start, before anything writes a note. A folder on a disk that is not there
/// keeps its note for a later start.
pub(crate) async fn clean_up(data_dir: &Path) {
	let Ok(mut notes) = tokio::fs::read_dir(data_dir.join(NOTES_DIR)).await else {
		return;
	};
	while let Ok(Some(note)) = notes.next_entry().await {
		let note = note.path();
		let folder: Option<PathBuf> = tokio::fs::read(&note)
			.await
			.ok()
			.and_then(|contents| serde_json::from_slice(&contents).ok());
		let done = match folder {
			Some(folder) => remove(&folder).await,
			// Cut before it had the path, and the folder comes after the note.
			None => Ok(true),
		};
		match done {
			Ok(true) => {
				let _ = tokio::fs::remove_file(&note).await;
			}
			Ok(false) => {}
			Err(e) => warn!("Failed to remove the folder in {:?}: {}", note, e),
		}
	}
}

/// Returns `false` while nobody can say whether the folder is still there.
async fn remove(folder: &Path) -> io::Result<bool> {
	let name = folder.file_name().and_then(|name| name.to_str());
	let removed = if name.is_some_and(|name| name.starts_with(STAGING_PREFIX)) {
		tokio::fs::remove_dir_all(folder).await
	} else if crate::branding::is_library_dir_name(folder) {
		// Only while it is empty. Everything in it says what it is.
		tokio::fs::remove_dir(folder).await
	} else {
		return Ok(true);
	};
	match removed {
		Ok(()) => {
			info!("Removed {:?}, which a crash left unfinished", folder);
			Ok(true)
		}
		Err(e) if e.kind() == io::ErrorKind::NotFound => {
			tokio::fs::try_exists(folder.parent().unwrap_or(folder)).await
		}
		Err(e)
			if matches!(
				e.kind(),
				io::ErrorKind::DirectoryNotEmpty | io::ErrorKind::ResourceBusy
			) =>
		{
			Ok(true)
		}
		Err(e) => Err(e),
	}
}
