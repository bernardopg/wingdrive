//! # Staged receives
//!
//! A file received from a peer is written to a hidden sibling of its
//! destination and renamed into place only after the sender's completion
//! message has been checked against it. The final path then holds either the
//! complete, verified file or whatever was there before, never a truncated
//! one. The staging name comes from the local copy's `partial_path`, so a
//! partial looks the same whichever path wrote it, and staying in the
//! destination's directory keeps the rename on one filesystem.
//!
//! A file of an accepted Wingdrop keeps its partial when its transfer stops,
//! as the sender may continue it. The drop owns that partial and removes it
//! with everything else when it ends, see `service::wingdrop::resume`.
//!
//! Other peer transfers do not resume: a broken transfer is sent again from the
//! first byte under a new transfer id. A partial therefore has no use once its
//! transfer stops. Dropping a `StagedReceive` that was never committed removes
//! its partial, which covers errors, cancelled jobs and closed streams. A
//! process that is killed runs no destructors, so each partial is also named in
//! a journal entry under the data directory, and `sweep` removes what those
//! entries name on the next start.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use tokio::fs;
use tracing::{debug, warn};
use uuid::Uuid;

use crate::ops::files::copy::{
	landing::Landing,
	strategy::{new_partial, partial_path, PARTIAL_PREFIX},
};
use crate::service::wingdrop::{WingdropState, WriteGrant};

/// Directory under the data directory that names every open partial.
pub(crate) const JOURNAL_DIR: &str = "receiving";

/// A partial file for one receive, removed unless it is committed.
pub(crate) struct StagedReceive {
	partial: PathBuf,
	journal_entry: Option<PathBuf>,
	settled: bool,
	/// The Wingdrop that keeps the partial instead of removing it here
	owner: Option<(Arc<WingdropState>, WriteGrant)>,
}

impl StagedReceive {
	/// Create an empty, exclusively opened partial beside `destination`.
	///
	/// The journal entry is written before the partial exists, so a kill
	/// between the two leaves an entry naming nothing rather than a partial
	/// nothing names.
	pub(crate) async fn create(
		destination: &Path,
		journal_dir: Option<&Path>,
	) -> std::io::Result<Self> {
		if let Some(parent) = destination.parent() {
			fs::create_dir_all(parent).await?;
		}
		let partial = partial_path(destination);

		let journal_entry = match journal_dir {
			Some(dir) => {
				fs::create_dir_all(dir).await?;
				let entry = dir.join(Uuid::new_v4().simple().to_string());
				fs::write(&entry, partial.to_string_lossy().as_bytes()).await?;
				Some(entry)
			}
			None => None,
		};

		let created = fs::OpenOptions::from(new_partial()).open(&partial).await;
		if let Err(e) = created {
			// Nothing was created under the name, so nothing may be removed.
			if let Some(entry) = journal_entry {
				let _ = fs::remove_file(entry).await;
			}
			return Err(e);
		}

		Ok(Self {
			partial,
			journal_entry,
			settled: false,
			owner: None,
		})
	}

	/// The partial of a file of an accepted Wingdrop, continued when its sender
	/// asked for that.
	pub(crate) async fn of_wingdrop(
		state: Arc<WingdropState>,
		grant: WriteGrant,
	) -> std::io::Result<Self> {
		tokio::task::spawn_blocking(move || {
			let partial = state.open_partial(&grant).map_err(std::io::Error::other)?;
			Ok(Self {
				partial,
				journal_entry: None,
				settled: false,
				owner: Some((state, grant)),
			})
		})
		.await
		.map_err(std::io::Error::other)?
	}

	/// Where the received bytes are written until the commit.
	pub(crate) fn path(&self) -> &Path {
		&self.partial
	}

	/// Flush the partial to disk and rename it over `destination`.
	///
	/// Call this only after the size and hash have been verified: the rename
	/// replaces whatever is at the destination.
	pub(crate) async fn commit(self, destination: &Path) -> std::io::Result<()> {
		self.publish(destination, true).await
	}

	/// Moves a verified file of a folder to the place that `landing` has for it, and returns
	/// that place.
	pub(crate) async fn land(
		mut self,
		landing: &mut Landing,
		destination: &Path,
	) -> std::io::Result<PathBuf> {
		self.sync().await?;
		let place = landing.publish(&self.partial, destination).await?;
		self.settle().await;
		Ok(place)
	}

	/// Writes the complete file to the disk, with the permissions it keeps.
	async fn sync(&self) -> std::io::Result<()> {
		#[cfg(unix)]
		{
			let partial = self.partial.clone();
			let opened = tokio::task::spawn_blocking(move || give_usual_permissions(&partial))
				.await
				.map_err(std::io::Error::other)?;
			if let Err(error) = opened {
				// The content is complete and verified, and its owner can read it.
				warn!(path = %self.partial.display(), %error, "A received file stays private");
			}
		}
		fs::OpenOptions::new()
			.write(true)
			.open(&self.partial)
			.await?
			.sync_all()
			.await
	}

	async fn settle(&mut self) {
		self.settled = true;
		if let Some(entry) = self.journal_entry.take() {
			let _ = fs::remove_file(entry).await;
		}
	}

	/// A verified pull must preserve a file created after its conflict check.
	pub(crate) async fn publish(
		mut self,
		destination: &Path,
		replace: bool,
	) -> std::io::Result<()> {
		self.sync().await?;
		if replace {
			rename_replace(&self.partial, destination).await?;
		} else {
			let path = self.partial.clone();
			let target = destination.to_owned();
			tokio::task::spawn_blocking(move || {
				tempfile::TempPath::try_from_path(path)?
					.persist_noclobber(target)
					.map_err(|e| e.error)
			})
			.await
			.map_err(std::io::Error::other)??;
		}
		self.settle().await;
		Ok(())
	}
}

impl Drop for StagedReceive {
	fn drop(&mut self) {
		if let Some((state, grant)) = self.owner.take() {
			if !self.settled {
				state.close_partial(&grant);
			}
			return;
		}
		let partial = (!self.settled).then(|| std::mem::take(&mut self.partial));
		let entry = self.journal_entry.take();
		if partial.is_none() && entry.is_none() {
			return;
		}
		// Unlinking can stall on slow or network storage, so it runs on the
		// blocking pool. A cleanup that never runs, because the runtime shut
		// down first, keeps its journal entry for the next start's sweep.
		match tokio::runtime::Handle::try_current() {
			Ok(runtime) => {
				runtime.spawn_blocking(move || discard(partial, entry));
			}
			Err(_) => discard(partial, entry),
		}
	}
}

/// Gives a partial the permissions that any new file gets in its folder.
///
/// The sender does not tell the ones of its file. The usual ones come from the umask of the
/// process, which cannot be read without changing it, or from the ACL of the folder, so a new file
/// has to show them.
#[cfg(unix)]
fn give_usual_permissions(partial: &Path) -> std::io::Result<()> {
	let sample = partial_path(partial);
	let usual = std::fs::File::create_new(&sample)
		.and_then(|file| file.metadata())
		.map(|metadata| metadata.permissions());
	let _ = std::fs::remove_file(&sample);
	let usual = usual?;
	// A disk without permissions shows the same for every file, and can refuse to change them.
	if std::fs::metadata(partial)?.permissions() != usual {
		std::fs::set_permissions(partial, usual)?;
	}
	Ok(())
}

pub(crate) async fn rename_replace(source: &Path, destination: &Path) -> std::io::Result<()> {
	#[cfg(windows)]
	{
		let source = source.to_path_buf();
		let destination = destination.to_path_buf();
		tokio::task::spawn_blocking(move || rename_replace_windows(&source, &destination))
			.await
			.map_err(std::io::Error::other)?
	}
	#[cfg(not(windows))]
	{
		fs::rename(source, destination).await
	}
}

#[cfg(windows)]
fn rename_replace_windows(source: &Path, destination: &Path) -> std::io::Result<()> {
	use std::os::windows::ffi::OsStrExt;
	use windows_sys::Win32::Storage::FileSystem::{
		MoveFileExW, MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH,
	};

	fn wide(path: &Path) -> Vec<u16> {
		path.as_os_str()
			.encode_wide()
			.chain(std::iter::once(0))
			.collect()
	}

	let from = wide(source);
	let to = wide(destination);
	// SAFETY: pointers are NUL-terminated wide strings valid for the call.
	let ok = unsafe {
		MoveFileExW(
			from.as_ptr(),
			to.as_ptr(),
			MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
		)
	};
	if ok == 0 {
		Err(std::io::Error::last_os_error())
	} else {
		Ok(())
	}
}

/// Remove an unfinished partial, then the journal entry that names it.
///
/// The entry outlives a failed removal so the next start's sweep retries it
/// once the filesystem answers again.
fn discard(partial: Option<PathBuf>, entry: Option<PathBuf>) {
	if let Some(partial) = partial {
		if let Err(e) = std::fs::remove_file(&partial) {
			if e.kind() != std::io::ErrorKind::NotFound {
				warn!(
					path = %partial.display(),
					error = %e,
					"Failed to remove an unfinished receive"
				);
				return;
			}
		}
	}
	if let Some(entry) = entry {
		let _ = std::fs::remove_file(entry);
	}
}

/// Remove the partials that receives killed with their process left behind.
///
/// Run this before the handler accepts transfers, so it never races a
/// receive that has just written its entry. An entry that names anything
/// other than a staging file is dropped without touching the file, so a
/// corrupt journal cannot delete a user's data.
pub(crate) async fn sweep(journal_dir: &Path) {
	let mut entries = match fs::read_dir(journal_dir).await {
		Ok(entries) => entries,
		Err(e) if e.kind() == std::io::ErrorKind::NotFound => return,
		Err(e) => {
			warn!(dir = %journal_dir.display(), error = %e, "Failed to read the receive journal");
			return;
		}
	};
	while let Ok(Some(entry)) = entries.next_entry().await {
		let entry_path = entry.path();
		if let Ok(named) = fs::read_to_string(&entry_path).await {
			let partial = PathBuf::from(named);
			if is_staging_name(&partial) {
				match fs::remove_file(&partial).await {
					Ok(()) => debug!(path = %partial.display(), "Removed an abandoned receive"),
					Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
					Err(e) => {
						// Keep the entry so the next start tries again.
						warn!(
							path = %partial.display(),
							error = %e,
							"Failed to remove an abandoned receive"
						);
						continue;
					}
				}
			}
		}
		let _ = fs::remove_file(&entry_path).await;
	}
}

/// Whether a file has the name this module gives its partials.
pub(crate) fn is_staging_name(path: &Path) -> bool {
	path.file_name()
		.and_then(|name| name.to_str())
		.and_then(|name| name.strip_prefix(PARTIAL_PREFIX))
		.is_some_and(|id| id.len() == 32 && Uuid::parse_str(id).is_ok())
}

#[cfg(test)]
pub(crate) mod tests {
	use super::*;

	/// Wait for a drop's cleanup, which runs on the blocking pool.
	pub(crate) async fn eventually(what: &str, check: impl Fn() -> bool) {
		for _ in 0..200 {
			if check() {
				return;
			}
			tokio::time::sleep(std::time::Duration::from_millis(10)).await;
		}
		panic!("timed out waiting for {}", what);
	}

	#[tokio::test]
	async fn uncommitted_receive_removes_its_partial() {
		let dir = tempfile::tempdir().unwrap();
		let journal = dir.path().join("journal");
		let destination = dir.path().join("file.bin");

		let staged = StagedReceive::create(&destination, Some(&journal))
			.await
			.unwrap();
		let partial = staged.path().to_path_buf();
		assert!(partial.exists());
		drop(staged);

		eventually("the partial and its journal entry to go", || {
			!partial.exists() && std::fs::read_dir(&journal).unwrap().count() == 0
		})
		.await;
		assert!(!destination.exists());
	}

	#[tokio::test]
	async fn verified_pull_preserves_a_late_destination() {
		let dir = tempfile::tempdir().unwrap();
		let destination = dir.path().join("file.bin");
		let staged = StagedReceive::create(&destination, None).await.unwrap();
		fs::write(staged.path(), b"received").await.unwrap();
		fs::write(&destination, b"local").await.unwrap();
		assert_eq!(
			staged
				.publish(&destination, false)
				.await
				.unwrap_err()
				.kind(),
			std::io::ErrorKind::AlreadyExists
		);
		assert_eq!(fs::read(destination).await.unwrap(), b"local");
	}

	#[tokio::test]
	async fn commit_replaces_destination_and_clears_journal() {
		let dir = tempfile::tempdir().unwrap();
		let journal = dir.path().join("journal");
		let destination = dir.path().join("file.bin");
		std::fs::write(&destination, b"old").unwrap();

		let staged = StagedReceive::create(&destination, Some(&journal))
			.await
			.unwrap();
		std::fs::write(staged.path(), b"new contents").unwrap();
		assert_eq!(std::fs::read(&destination).unwrap(), b"old");
		staged.commit(&destination).await.unwrap();

		assert_eq!(std::fs::read(&destination).unwrap(), b"new contents");
		// Only the destination and the journal directory remain.
		assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 2);
		assert_eq!(std::fs::read_dir(&journal).unwrap().count(), 0);
	}

	/// The permissions of a file the way `ls` shows them.
	#[cfg(unix)]
	pub(crate) fn mode(path: &Path) -> u32 {
		use std::os::unix::fs::PermissionsExt;
		std::fs::metadata(path).unwrap().permissions().mode() & 0o777
	}

	/// The defect: everyone could read a file while it arrived, also one that is private on the
	/// device that sent it.
	#[cfg(unix)]
	#[tokio::test]
	async fn a_file_is_private_while_it_arrives_and_a_usual_one_after() {
		let dir = tempfile::tempdir().unwrap();
		let destination = dir.path().join("file.bin");
		let staged = StagedReceive::create(&destination, None).await.unwrap();
		std::fs::write(staged.path(), b"private").unwrap();
		assert_eq!(mode(staged.path()), 0o600);
		staged.commit(&destination).await.unwrap();

		let usual = dir.path().join("usual");
		std::fs::write(&usual, b"").unwrap();
		assert_eq!(mode(&destination), mode(&usual));
		// Nothing else stays behind.
		assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 2);
	}

	#[tokio::test]
	async fn sweep_removes_partials_a_killed_receive_left() {
		let dir = tempfile::tempdir().unwrap();
		let journal = dir.path().join("journal");
		let destination = dir.path().join("file.bin");

		let staged = StagedReceive::create(&destination, Some(&journal))
			.await
			.unwrap();
		let partial = staged.path().to_path_buf();
		// A killed process runs no destructors.
		std::mem::forget(staged);
		assert!(partial.exists());

		sweep(&journal).await;

		assert!(!partial.exists());
		assert_eq!(std::fs::read_dir(&journal).unwrap().count(), 0);
	}

	#[tokio::test]
	async fn sweep_leaves_files_that_are_not_partials() {
		let dir = tempfile::tempdir().unwrap();
		let journal = dir.path().join("journal");
		std::fs::create_dir_all(&journal).unwrap();
		let precious = dir.path().join("precious.txt");
		std::fs::write(&precious, b"keep").unwrap();
		std::fs::write(journal.join("entry"), precious.to_string_lossy().as_bytes()).unwrap();

		sweep(&journal).await;

		assert_eq!(std::fs::read(&precious).unwrap(), b"keep");
		assert_eq!(std::fs::read_dir(&journal).unwrap().count(), 0);
	}
}
