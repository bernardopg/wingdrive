//! Change handler for responding to filesystem events.
//!
//! This module provides the `ChangeHandler` trait and shared logic for
//! processing filesystem changes. Both persistent (database) and ephemeral
//! (in-memory) handlers implement this trait.

use super::types::{ChangeConfig, ChangeType, EntryRef};
use crate::ops::indexing::presence::{is_away, is_on_away_disk};
use crate::ops::indexing::rules::{build_default_ruler, RuleToggles, RulerDecision};
use crate::ops::indexing::state::{DirEntry, EntryKind};
use anyhow::Result;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// Returned by [`ChangeHandler::create`] when the new entry's parent directory
/// is not in the index. Creating the entry anyway would leave it without a
/// parent, outside every location, where removing the location never reaches it.
#[derive(Debug, thiserror::Error)]
#[error("parent directory {} is not indexed", .0.display())]
pub struct ParentNotIndexed(pub PathBuf);

/// Whether `error` says that a path is not there. Any other error says nothing about the path: a
/// failing disk and a share that dropped answer with one for files they still hold.
pub(crate) fn is_missing(error: &std::io::Error) -> bool {
	matches!(
		error.kind(),
		std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
	)
}

/// True when `error` comes from a path that disappeared, which is routine for
/// temporary files deleted right after they are created.
fn is_not_found(error: &anyhow::Error) -> bool {
	error.chain().any(|cause| {
		cause
			.downcast_ref::<std::io::Error>()
			.is_some_and(|io| io.kind() == std::io::ErrorKind::NotFound)
	})
}

/// Abstracts storage operations for filesystem change handling.
///
/// Both persistent (database) and ephemeral (in-memory) handlers implement
/// this trait, allowing the same change processing logic to work with both
/// storage backends.
#[async_trait::async_trait]
pub trait ChangeHandler: Send + Sync {
	/// Find an entry by its full filesystem path.
	async fn find_by_path(&self, path: &Path) -> Result<Option<EntryRef>>;

	/// Find an entry by inode (for move detection).
	async fn find_by_inode(&self, inode: u64) -> Result<Option<EntryRef>>;

	/// Create a new entry from filesystem metadata.
	async fn create(&mut self, metadata: &DirEntry, parent_path: &Path) -> Result<EntryRef>;

	/// Update an existing entry's metadata.
	///
	/// Returns whether the size or the time is another one. The entry then has no content identity
	/// until [`Self::run_processors`] hashes the file again.
	async fn update(&mut self, entry: &EntryRef, metadata: &DirEntry) -> Result<bool>;

	/// Move an entry from old path to new path.
	async fn move_entry(
		&mut self,
		entry: &EntryRef,
		old_path: &Path,
		new_path: &Path,
		new_parent_path: &Path,
	) -> Result<()>;

	/// Delete an entry and all its descendants.
	async fn delete(&mut self, entry: &EntryRef) -> Result<()>;

	/// Run post-create/modify processors (thumbnails, content hash).
	/// No-op for ephemeral handlers.
	async fn run_processors(&self, entry: &EntryRef, is_new: bool) -> Result<()>;

	/// Emit appropriate events for UI updates.
	async fn emit_change_event(&self, entry: &EntryRef, change_type: ChangeType) -> Result<()>;
	/// Emit a move to subscribers of both directories.
	async fn emit_move_event(&self, entry: &EntryRef, _old_path: &Path) -> Result<()> {
		self.emit_change_event(entry, ChangeType::Moved).await
	}

	/// Handle directory recursion after creation.
	/// Persistent: spawns indexer job. Ephemeral: inline shallow index.
	async fn handle_new_directory(&self, path: &Path) -> Result<()>;
}

/// Check if a path exists, distinguishing between "doesn't exist" and "can't access".
///
/// Critical for preventing false deletions when volumes go offline.
pub async fn path_exists_safe(
	path: &Path,
	backend: Option<&Arc<dyn crate::volume::VolumeBackend>>,
) -> Result<bool> {
	use crate::volume::error::VolumeError;

	if let Some(backend) = backend {
		match backend.exists(path).await {
			Ok(exists) => Ok(exists),
			Err(VolumeError::NotMounted(_)) => {
				tracing::warn!(
					"Volume not mounted when checking path existence: {}",
					path.display()
				);
				Err(anyhow::anyhow!(
					"Volume not mounted, cannot verify path existence"
				))
			}
			Err(VolumeError::Io(ref e)) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
			Err(VolumeError::Io(io_err)) => {
				tracing::warn!(
					"IO error when checking path existence for {}: {}",
					path.display(),
					io_err
				);
				Err(anyhow::anyhow!(
					"IO error, volume may be offline: {}",
					io_err
				))
			}
			Err(e) => {
				tracing::warn!(
					"Volume error when checking path existence for {}: {}",
					path.display(),
					e
				);
				Err(e.into())
			}
		}
	} else {
		match tokio::fs::try_exists(path).await {
			Ok(exists) => Ok(exists),
			Err(e) => {
				tracing::warn!(
					"Cannot verify path existence for {} (volume may be offline): {}",
					path.display(),
					e
				);
				Err(anyhow::anyhow!("Cannot access path: {}", e))
			}
		}
	}
}

/// Evaluates indexing rules to determine if a path should be skipped.
pub async fn should_filter_path(
	path: &Path,
	rule_toggles: RuleToggles,
	location_root: &Path,
	backend: Option<&Arc<dyn crate::volume::VolumeBackend>>,
) -> Result<bool> {
	let ruler = build_default_ruler(rule_toggles, location_root, path).await;

	struct SimpleMetadata {
		is_dir: bool,
	}
	impl crate::ops::indexing::rules::MetadataForIndexerRules for SimpleMetadata {
		fn is_dir(&self) -> bool {
			self.is_dir
		}
	}

	// A rule such as `**/target` matches the directory, not what lies under
	// it. The indexer never descends into a rejected directory, so an event
	// below one (a build writing `target/debug/...`) is filtered the same way.
	let directory = SimpleMetadata { is_dir: true };
	for ancestor in path
		.ancestors()
		.skip(1)
		.take_while(|ancestor| ancestor.starts_with(location_root) && *ancestor != location_root)
	{
		if let Ok(RulerDecision::Reject) = ruler.evaluate_path(ancestor, &directory).await {
			tracing::debug!(
				"Filtered path under rejected directory {}: {}",
				ancestor.display(),
				path.display()
			);
			return Ok(true);
		}
	}

	let metadata = if let Some(backend) = backend {
		backend
			.metadata(path)
			.await
			.map_err(|e| anyhow::anyhow!("Failed to get metadata via backend: {}", e))?
	} else {
		let fs_meta = tokio::fs::metadata(path).await?;
		crate::volume::backend::RawMetadata {
			kind: if fs_meta.is_dir() {
				EntryKind::Directory
			} else if fs_meta.is_symlink() {
				EntryKind::Symlink
			} else {
				EntryKind::File
			},
			size: fs_meta.len(),
			modified: fs_meta.modified().ok(),
			created: fs_meta.created().ok(),
			accessed: fs_meta.accessed().ok(),
			inode: None,
			permissions: None,
			revision: None,
		}
	};

	let simple_meta = SimpleMetadata {
		is_dir: metadata.kind == EntryKind::Directory,
	};

	match ruler.evaluate_path(path, &simple_meta).await {
		Ok(RulerDecision::Reject) => {
			tracing::debug!("Filtered path by indexing rules: {}", path.display());
			Ok(true)
		}
		Ok(RulerDecision::Accept) => Ok(false),
		Err(e) => {
			tracing::warn!("Error evaluating rules for {}: {}", path.display(), e);
			Ok(false)
		}
	}
}

/// Extracts filesystem metadata into a DirEntry.
pub async fn build_dir_entry(
	path: &Path,
	backend: Option<&Arc<dyn crate::volume::VolumeBackend>>,
) -> Result<DirEntry> {
	use crate::ops::indexing::database_storage::DatabaseStorage;

	let meta = DatabaseStorage::extract_metadata(path, backend).await?;
	Ok(DirEntry {
		path: meta.path,
		kind: meta.kind,
		size: meta.size,
		modified: meta.modified,
		created: meta.created,
		inode: meta.inode,
	})
}

/// Apply a batch of filesystem changes using the provided handler.
///
/// Processes events in the correct order: removes first, then renames,
/// creates, and finally modifies.
/// SQLite reports write conflicts between pooled connections as "database is
/// locked" (including SQLITE_BUSY_SNAPSHOT, which `busy_timeout` does not
/// wait on). The handlers are idempotent, so retrying is safe.
fn is_db_busy(err: &anyhow::Error) -> bool {
	let msg = format!("{err:#}");
	msg.contains("database is locked") || msg.contains("database is busy")
}

const BUSY_RETRIES: u32 = 4;

/// Runs one change handler call, retrying with backoff while SQLite is busy.
macro_rules! retry_busy {
	($call:expr) => {{
		let mut attempt = 0;
		loop {
			match $call.await {
				Err(e) if attempt < BUSY_RETRIES && is_db_busy(&e) => {
					attempt += 1;
					tokio::time::sleep(std::time::Duration::from_millis(25 << attempt)).await;
				}
				result => break result,
			}
		}
	}};
}

pub async fn apply_batch<H: ChangeHandler>(
	handler: &mut H,
	events: Vec<wing_fs_watcher::FsEvent>,
	config: &ChangeConfig<'_>,
) -> Result<()> {
	use wing_fs_watcher::FsEventKind;

	if events.is_empty() {
		return Ok(());
	}

	let mut creates = Vec::new();
	let mut modifies = Vec::new();
	let mut removes = Vec::new();
	let mut renames = Vec::new();

	for event in events {
		match event.kind {
			FsEventKind::Create => creates.push(event.path),
			FsEventKind::Modify => modifies.push(event.path),
			FsEventKind::Remove => removes.push(event.path),
			FsEventKind::Rename { from, to } => renames.push((from, to)),
			// The files left with their disk. Whoever watches the path reacts to that.
			FsEventKind::Unmount => {}
		}
	}

	// Deduplicate
	creates.sort();
	creates.dedup();
	modifies.sort();
	modifies.dedup();
	removes.sort();
	removes.dedup();

	tracing::debug!(
		"Processing batch: {} creates, {} modifies, {} removes, {} renames",
		creates.len(),
		modifies.len(),
		removes.len(),
		renames.len()
	);

	// Process in order: removes, renames, creates, modifies
	for path in removes {
		if let Err(e) = retry_busy!(handle_remove(handler, &path, config)) {
			tracing::error!("Failed to handle remove for {}: {}", path.display(), e);
		}
	}

	for (from, to) in renames {
		if let Err(e) = retry_busy!(handle_rename(handler, &from, &to, config)) {
			tracing::error!(
				"Failed to handle rename from {} to {}: {}",
				from.display(),
				to.display(),
				e
			);
		}
	}

	for path in creates {
		if let Err(e) = retry_busy!(handle_create(handler, &path, config)) {
			log_change_error("create", &path, &e).await;
		}
	}

	for path in modifies {
		if let Err(e) = retry_busy!(handle_modify(handler, &path, config)) {
			log_change_error("modify", &path, &e).await;
		}
	}

	Ok(())
}

/// Inodes can be reused or shared. Only a missing path of the same kind can
/// be the old name of this entry.
async fn find_move_source<H: ChangeHandler>(
	handler: &H,
	metadata: &DirEntry,
	config: &ChangeConfig<'_>,
) -> Result<Option<EntryRef>> {
	let Some(inode) = metadata.inode else {
		return Ok(None);
	};
	let Some(existing) = handler.find_by_inode(inode).await? else {
		return Ok(None);
	};
	if existing.path == metadata.path
		|| existing.kind != metadata.kind
		// Every filesystem numbers its own inodes, so a file elsewhere can share the number of
		// one whose disk is away.
		|| is_on_away_disk(&existing.path, config.away)
		|| existing.path == config.location_root
		|| !existing.path.starts_with(config.location_root)
		|| !matches!(
			path_exists_safe(&existing.path, config.volume_backend).await,
			Ok(false)
		) {
		return Ok(None);
	}
	Ok(Some(existing))
}

/// Moves an entry to the path where its file is now.
///
/// An edit just before the move was reported under the old name, where no file is any more, so the
/// size and time are looked at here.
async fn move_to<H: ChangeHandler>(
	handler: &mut H,
	entry: EntryRef,
	path: &Path,
	metadata: &DirEntry,
) -> Result<()> {
	let folder = path.parent().unwrap_or(Path::new("/"));
	handler
		.move_entry(&entry, &entry.path, path, folder)
		.await?;
	let moved = EntryRef {
		path: path.to_path_buf(),
		..entry.clone()
	};
	if !moved.is_directory() && handler.update(&moved, metadata).await? {
		handler.run_processors(&moved, false).await?;
	}
	handler.emit_move_event(&moved, &entry.path).await
}

/// Handle a create event.
pub async fn handle_create<H: ChangeHandler>(
	handler: &mut H,
	path: &Path,
	config: &ChangeConfig<'_>,
) -> Result<()> {
	tracing::debug!("Create: {}", path.display());

	match path_exists_safe(path, config.volume_backend).await {
		Ok(true) => {}
		Ok(false) => {
			tracing::debug!("Path no longer exists, skipping create: {}", path.display());
			return Ok(());
		}
		Err(e) => {
			tracing::warn!(
				"Skipping create event for inaccessible path {}: {}",
				path.display(),
				e
			);
			return Ok(());
		}
	}

	if should_filter_path(
		path,
		config.rule_toggles.clone(),
		config.location_root,
		config.volume_backend,
	)
	.await?
	{
		tracing::debug!("Skipping filtered path: {}", path.display());
		return Ok(());
	}

	let metadata = match build_dir_entry(path, config.volume_backend).await {
		Ok(metadata) => metadata,
		Err(e) if is_not_found(&e) => {
			tracing::debug!(
				"Path vanished before indexing, skipping create: {}",
				path.display()
			);
			return Ok(());
		}
		Err(e) => return Err(e),
	};

	if handler.find_by_path(path).await?.is_some() {
		tracing::debug!(
			"Entry already exists at path {}, treating as modify",
			path.display()
		);
		return handle_modify(handler, path, config).await;
	}

	if let Some(existing) = find_move_source(handler, &metadata, config).await? {
		tracing::debug!(
			"Detected inode-based move: {} -> {}",
			existing.path.display(),
			path.display()
		);
		return move_to(handler, existing, path, &metadata).await;
	}

	let parent_path = path.parent().unwrap_or(Path::new("/"));
	let entry = match handler.create(&metadata, parent_path).await {
		Ok(entry) => entry,
		// A concurrent Create event for the same path won the insert; the unique
		// index rejected this one, so the entry already exists.
		Err(e)
			if format!("{e:#}")
				.to_lowercase()
				.contains("unique constraint") =>
		{
			tracing::debug!("Entry created concurrently, skipping: {}", path.display());
			return Ok(());
		}
		Err(e) if e.downcast_ref::<ParentNotIndexed>().is_some() => {
			tracing::debug!("Skipping create for {}: {e}", path.display());
			return Ok(());
		}
		Err(e) => return Err(e),
	};

	if entry.is_directory() {
		handler.handle_new_directory(path).await?;
	} else {
		handler.run_processors(&entry, true).await?;
	}

	handler
		.emit_change_event(&entry, ChangeType::Created)
		.await?;

	Ok(())
}

/// Handle a modify event.
pub async fn handle_modify<H: ChangeHandler>(
	handler: &mut H,
	path: &Path,
	config: &ChangeConfig<'_>,
) -> Result<()> {
	tracing::debug!("Modify: {}", path.display());

	match path_exists_safe(path, config.volume_backend).await {
		Ok(true) => {}
		Ok(false) => {
			tracing::debug!("Path no longer exists, skipping modify: {}", path.display());
			return Ok(());
		}
		Err(e) => {
			tracing::warn!(
				"Skipping modify event for inaccessible path {}: {}",
				path.display(),
				e
			);
			return Ok(());
		}
	}

	if should_filter_path(
		path,
		config.rule_toggles.clone(),
		config.location_root,
		config.volume_backend,
	)
	.await?
	{
		tracing::debug!("Skipping filtered path: {}", path.display());
		return Ok(());
	}

	let metadata = match build_dir_entry(path, config.volume_backend).await {
		Ok(metadata) => metadata,
		Err(e) if is_not_found(&e) => {
			tracing::debug!(
				"Path vanished before indexing, skipping modify: {}",
				path.display()
			);
			return Ok(());
		}
		Err(e) => return Err(e),
	};

	// An entry already indexed at this path wins over an inode match elsewhere:
	// moving that stale entry here would collide on (parent_id, name). The
	// indexer drops the stale one when it rescans its missing path.
	let at_path = handler.find_by_path(path).await?;
	if at_path.is_none() {
		if let Some(existing) = find_move_source(handler, &metadata, config).await? {
			tracing::debug!(
				"Detected inode-based move during modify: {} -> {}",
				existing.path.display(),
				path.display()
			);
			return move_to(handler, existing, path, &metadata).await;
		}
	}

	if let Some(entry) = at_path {
		handler.update(&entry, &metadata).await?;

		if !entry.is_directory() {
			handler.run_processors(&entry, false).await?;
		}

		handler
			.emit_change_event(&entry, ChangeType::Modified)
			.await?;
	} else {
		tracing::debug!(
			"Entry not found for path, skipping modify: {}",
			path.display()
		);
	}

	Ok(())
}

/// Handle a remove event.
///
/// The root of a location stays whatever happens to its folder: only the user removes a location,
/// and its row goes with the root entry. An entry whose disk is away stays too.
pub async fn handle_remove<H: ChangeHandler>(
	handler: &mut H,
	path: &Path,
	config: &ChangeConfig<'_>,
) -> Result<()> {
	tracing::debug!("Remove: {}", path.display());

	if path == config.location_root {
		tracing::info!("Kept the root of a location: {}", path.display());
		return Ok(());
	}
	if is_away(path, config.away) {
		tracing::info!("Kept entries of a disk that is away: {}", path.display());
		return Ok(());
	}

	if let Some(entry) = handler.find_by_path(path).await? {
		handler.delete(&entry).await?;
		handler
			.emit_change_event(&entry, ChangeType::Deleted)
			.await?;
		tracing::debug!("Deleted entry for path: {}", path.display());
	} else {
		tracing::debug!(
			"Entry not found for path, skipping remove: {}",
			path.display()
		);
	}

	Ok(())
}

/// Handle a rename event.
pub async fn handle_rename<H: ChangeHandler>(
	handler: &mut H,
	from: &Path,
	to: &Path,
	config: &ChangeConfig<'_>,
) -> Result<()> {
	tracing::debug!("Rename: {} -> {}", from.display(), to.display());

	match path_exists_safe(to, config.volume_backend).await {
		Ok(true) => {}
		Ok(false) => {
			tracing::debug!(
				"Destination path doesn't exist, skipping rename: {}",
				to.display()
			);
			return Ok(());
		}
		Err(e) => {
			tracing::warn!(
				"Skipping rename event for inaccessible destination {}: {}",
				to.display(),
				e
			);
			return Ok(());
		}
	}

	if should_filter_path(
		to,
		config.rule_toggles.clone(),
		config.location_root,
		config.volume_backend,
	)
	.await?
	{
		tracing::debug!(
			"Destination path is filtered, removing entry: {}",
			to.display()
		);
		return handle_remove(handler, from, config).await;
	}

	// The name moved, the disk that was mounted under it did not.
	let source = if is_on_away_disk(from, config.away) {
		None
	} else {
		handler.find_by_path(from).await?
	};
	if let Some(entry) = source {
		// A new version took the place of a file, as when an editor saves or a download ends. The
		// entry that has the name keeps it, as in a scan, with its tags and collections.
		let replaced = handler.find_by_path(to).await?;
		if !entry.is_directory()
			&& replaced.is_some_and(|old| old.uuid != entry.uuid && !old.is_directory())
		{
			// A swap can put another file at the source before the watcher reads the batch.
			match path_exists_safe(from, config.volume_backend).await {
				Ok(false) => handle_remove(handler, from, config).await?,
				Ok(true) => handle_modify(handler, from, config).await?,
				Err(error) => {
					tracing::warn!(?from, %error, "Keeping the inaccessible source entry")
				}
			}
			return handle_modify(handler, to, config).await;
		}
		let metadata = build_dir_entry(to, config.volume_backend).await?;
		move_to(handler, entry, to, &metadata).await?;
		tracing::debug!("Moved entry {} -> {}", from.display(), to.display());
	} else {
		// The source was never indexed, e.g. a temp folder created and renamed
		// in the same batch (renames run before creates), so index the target.
		tracing::debug!(
			"Entry not found for old path {}, indexing {} as new",
			from.display(),
			to.display()
		);
		return handle_create(handler, to, config).await;
	}

	Ok(())
}

/// Logs a failed create or modify. A temporary file that was deleted before the handler read it
/// is the normal life of a temporary file, so it only shows at debug level.
async fn log_change_error(kind: &str, path: &Path, error: &impl std::fmt::Display) {
	if tokio::fs::symlink_metadata(path).await.is_err() {
		tracing::debug!("Skipped {kind} for {}: it no longer exists", path.display());
	} else {
		tracing::error!("Failed to handle {kind} for {}: {}", path.display(), error);
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	/// A build writing under `target/` creates paths that `**/target` does
	/// not match by themselves; they are filtered because the indexer never
	/// enters `target` either.
	#[tokio::test]
	async fn filters_paths_under_a_rejected_directory() {
		let root = tempfile::tempdir().unwrap();
		let built = root.path().join("app/target/debug/.fingerprint/dep-1a2b");
		let source = root.path().join("app/src/main");
		std::fs::create_dir_all(&built).unwrap();
		std::fs::create_dir_all(&source).unwrap();
		let toggles = RuleToggles::default();

		assert!(
			should_filter_path(&built, toggles.clone(), root.path(), None)
				.await
				.unwrap()
		);
		assert!(!should_filter_path(&source, toggles, root.path(), None)
			.await
			.unwrap());
	}

	/// Storage whose index has no directories: every create is refused.
	struct EmptyIndex;

	#[async_trait::async_trait]
	impl ChangeHandler for EmptyIndex {
		async fn find_by_path(&self, _path: &Path) -> Result<Option<EntryRef>> {
			Ok(None)
		}
		async fn find_by_inode(&self, _inode: u64) -> Result<Option<EntryRef>> {
			Ok(None)
		}
		async fn create(&mut self, _metadata: &DirEntry, parent_path: &Path) -> Result<EntryRef> {
			Err(ParentNotIndexed(parent_path.to_path_buf()).into())
		}
		async fn update(&mut self, _entry: &EntryRef, _metadata: &DirEntry) -> Result<bool> {
			Ok(false)
		}
		async fn move_entry(
			&mut self,
			_entry: &EntryRef,
			_old_path: &Path,
			_new_path: &Path,
			_new_parent_path: &Path,
		) -> Result<()> {
			Ok(())
		}
		async fn delete(&mut self, _entry: &EntryRef) -> Result<()> {
			Ok(())
		}
		async fn run_processors(&self, _entry: &EntryRef, _is_new: bool) -> Result<()> {
			Ok(())
		}
		async fn emit_change_event(
			&self,
			_entry: &EntryRef,
			_change_type: ChangeType,
		) -> Result<()> {
			Ok(())
		}
		async fn handle_new_directory(&self, _path: &Path) -> Result<()> {
			Ok(())
		}
	}

	/// A file whose directory is not indexed is skipped, not stored as a
	/// parentless entry that no location removal ever deletes.
	#[tokio::test]
	async fn skips_creates_under_an_unindexed_parent() {
		let root = tempfile::tempdir().unwrap();
		let file = root.path().join("unindexed/new.txt");
		std::fs::create_dir_all(file.parent().unwrap()).unwrap();
		std::fs::write(&file, "x").unwrap();
		let config = ChangeConfig {
			rule_toggles: RuleToggles::default(),
			location_root: root.path(),
			volume_backend: None,
			away: &[],
		};

		handle_create(&mut EmptyIndex, &file, &config)
			.await
			.unwrap();
	}

	/// An index holding the folder at its new path and a stale entry, with the
	/// same inode, at a path that no longer exists.
	struct StaleInode {
		live: EntryRef,
		stale: EntryRef,
		moved: bool,
		updated: bool,
	}

	#[async_trait::async_trait]
	impl ChangeHandler for StaleInode {
		async fn find_by_path(&self, path: &Path) -> Result<Option<EntryRef>> {
			Ok((path == self.live.path).then(|| self.live.clone()))
		}
		async fn find_by_inode(&self, _inode: u64) -> Result<Option<EntryRef>> {
			Ok(Some(self.stale.clone()))
		}
		async fn create(&mut self, _metadata: &DirEntry, parent_path: &Path) -> Result<EntryRef> {
			Err(ParentNotIndexed(parent_path.to_path_buf()).into())
		}
		async fn update(&mut self, _entry: &EntryRef, _metadata: &DirEntry) -> Result<bool> {
			self.updated = true;
			Ok(false)
		}
		async fn move_entry(
			&mut self,
			_entry: &EntryRef,
			_old_path: &Path,
			_new_path: &Path,
			_new_parent_path: &Path,
		) -> Result<()> {
			self.moved = true;
			Ok(())
		}
		async fn delete(&mut self, _entry: &EntryRef) -> Result<()> {
			Ok(())
		}
		async fn run_processors(&self, _entry: &EntryRef, _is_new: bool) -> Result<()> {
			Ok(())
		}
		async fn emit_change_event(
			&self,
			_entry: &EntryRef,
			_change_type: ChangeType,
		) -> Result<()> {
			Ok(())
		}
		async fn handle_new_directory(&self, _path: &Path) -> Result<()> {
			Ok(())
		}
	}

	/// After a parent folder is renamed and reindexed, a modify event on a child
	/// updates the entry at the new path instead of moving the stale entry onto
	/// it, which failed with "UNIQUE constraint failed: entries.parent_id, entries.name".
	#[tokio::test]
	async fn modify_keeps_the_entry_already_at_the_path() {
		let root = tempfile::tempdir().unwrap();
		let live = root.path().join("Bitter/gravacoes");
		std::fs::create_dir_all(&live).unwrap();
		let entry = |id, path: PathBuf| EntryRef {
			id,
			uuid: None,
			path,
			kind: EntryKind::Directory,
		};
		let mut index = StaleInode {
			live: entry(2, live.clone()),
			stale: entry(1, root.path().join("estudo/gravacoes")),
			moved: false,
			updated: false,
		};
		let config = ChangeConfig {
			rule_toggles: RuleToggles::default(),
			location_root: root.path(),
			volume_backend: None,
			away: &[],
		};

		handle_modify(&mut index, &live, &config).await.unwrap();

		assert!(!index.moved);
		assert!(index.updated);
	}

	/// An index where every path has an entry; it notes what a batch did to it.
	#[derive(Default)]
	struct Recorder {
		/// Path of the entry any inode belongs to.
		inode_of: PathBuf,
		deleted: Vec<PathBuf>,
		moved: Vec<PathBuf>,
		created: Vec<PathBuf>,
	}

	fn entry_at(path: &Path) -> EntryRef {
		EntryRef {
			id: 1,
			uuid: None,
			path: path.to_path_buf(),
			kind: EntryKind::File,
		}
	}

	#[async_trait::async_trait]
	impl ChangeHandler for Recorder {
		async fn find_by_path(&self, path: &Path) -> Result<Option<EntryRef>> {
			Ok((!path.exists()).then(|| entry_at(path)))
		}
		async fn find_by_inode(&self, _inode: u64) -> Result<Option<EntryRef>> {
			Ok(Some(entry_at(&self.inode_of)))
		}
		async fn create(&mut self, metadata: &DirEntry, _parent_path: &Path) -> Result<EntryRef> {
			self.created.push(metadata.path.clone());
			Ok(entry_at(&metadata.path))
		}
		async fn update(&mut self, _entry: &EntryRef, _metadata: &DirEntry) -> Result<bool> {
			Ok(false)
		}
		async fn move_entry(
			&mut self,
			entry: &EntryRef,
			_old_path: &Path,
			_new_path: &Path,
			_new_parent_path: &Path,
		) -> Result<()> {
			self.moved.push(entry.path.clone());
			Ok(())
		}
		async fn delete(&mut self, entry: &EntryRef) -> Result<()> {
			self.deleted.push(entry.path.clone());
			Ok(())
		}
		async fn run_processors(&self, _entry: &EntryRef, _is_new: bool) -> Result<()> {
			Ok(())
		}
		async fn emit_change_event(
			&self,
			_entry: &EntryRef,
			_change_type: ChangeType,
		) -> Result<()> {
			Ok(())
		}
		async fn handle_new_directory(&self, _path: &Path) -> Result<()> {
			Ok(())
		}
	}

	/// Only a removal below the root, on a disk that is there, takes entries out of the index.
	#[tokio::test]
	async fn an_unmounted_disk_and_the_location_root_delete_nothing() {
		use wing_fs_watcher::FsEvent;

		let dir = tempfile::tempdir().unwrap();
		let root = dir.path().join("location");
		std::fs::create_dir(&root).unwrap();
		let away = [root.join("disks/usb")];
		let config = ChangeConfig {
			rule_toggles: RuleToggles::default(),
			location_root: &root,
			volume_backend: None,
			away: &away,
		};
		let mut index = Recorder::default();

		let events = vec![
			FsEvent::unmount(root.clone()),
			FsEvent::unmount(root.join("album")),
			FsEvent::remove(root.clone()),
			FsEvent::remove(root.join("disks/usb/photo.jpg")),
			FsEvent::remove(root.join("disks/usb")),
			FsEvent::remove(root.join("disks")),
			FsEvent::remove(root.join("album")),
		];
		apply_batch(&mut index, events, &config).await.unwrap();

		assert_eq!(index.deleted, [root.join("album")]);
	}

	/// Inode numbers repeat between disks: a new file must not take over the entry of a file on
	/// a disk that is away.
	#[cfg(unix)]
	#[tokio::test]
	async fn a_new_file_is_not_the_moved_file_of_a_disk_that_is_away() {
		use wing_fs_watcher::FsEvent;

		let root = tempfile::tempdir().unwrap();
		let new = root.path().join("new.txt");
		std::fs::write(&new, "x").unwrap();
		let away = [root.path().join("usb")];
		let config = |away| ChangeConfig {
			rule_toggles: RuleToggles::default(),
			location_root: root.path(),
			volume_backend: None,
			away,
		};
		let index = || Recorder {
			inode_of: root.path().join("usb/photo.jpg"),
			..Default::default()
		};
		let created = || vec![FsEvent::create(new.clone())];

		let mut there = index();
		apply_batch(&mut there, created(), &config(&[]))
			.await
			.unwrap();
		assert_eq!(there.moved, [root.path().join("usb/photo.jpg")]);

		let mut gone = index();
		apply_batch(&mut gone, created(), &config(&away))
			.await
			.unwrap();
		assert!(gone.moved.is_empty());
		assert_eq!(gone.created, [new.clone()]);

		// The empty mount point was renamed. The files of the disk did not follow it.
		let mut renamed = index();
		let event = FsEvent::rename(root.path().join("usb"), new.clone());
		apply_batch(&mut renamed, vec![event], &config(&away))
			.await
			.unwrap();
		assert!(renamed.moved.is_empty());
		assert_eq!(renamed.created, [new]);
	}

	#[test]
	fn vanished_paths_are_not_found() {
		let vanished = anyhow::Error::from(std::io::Error::from(std::io::ErrorKind::NotFound))
			.context("Failed to read metadata");
		let denied =
			anyhow::Error::from(std::io::Error::from(std::io::ErrorKind::PermissionDenied));

		assert!(is_not_found(&vanished));
		assert!(!is_not_found(&denied));
	}

	/// Ancestors above the location root are not the location's business:
	/// a location inside a `build` directory still indexes its own content.
	#[tokio::test]
	async fn ignores_rejected_names_above_the_location_root() {
		let parent = tempfile::tempdir().unwrap();
		let root = parent.path().join("build/photos");
		let album = root.join("album");
		std::fs::create_dir_all(&album).unwrap();

		assert!(
			!should_filter_path(&album, RuleToggles::default(), &root, None)
				.await
				.unwrap()
		);
	}
}
