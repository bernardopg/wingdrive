//! # Entry Processing and Change Detection
//!
//! `core::ops::indexing::phases::processing` converts discovered filesystem entries into
//! database records, applying change detection to identify new, modified, moved, and deleted
//! entries. Processes entries in depth-first order (parents before children) within database
//! transactions, preserving ephemeral UUIDs from prior browsing sessions and validating that
//! indexing paths stay within location boundaries to prevent cross-location data corruption.
use crate::{
	infra::{
		db::{
			begin_write,
			entities::{self, directory_paths, entry_closure},
		},
		job::generic_progress::ToGenericProgress,
		job::prelude::{JobContext, JobError, Progress},
	},
	location::nesting::{self, Boundaries},
	ops::indexing::{
		change_detection::{is_missing, should_filter_path, Change, ChangeDetector},
		database_storage::DatabaseStorage,
		presence::{is_on_away_disk, Presence, Recorded},
		rules::RuleToggles,
		state::{DirEntry, EntryKind, IndexError, IndexPhase, IndexerProgress, IndexerState},
		IndexMode,
	},
};
use sea_orm::{
	ColumnTrait, ConnectionTrait, DatabaseConnection, DatabaseTransaction, DbBackend, DbErr,
	EntityTrait, QueryFilter, Statement, TransactionTrait,
};
use std::{
	collections::HashSet,
	ffi::OsString,
	path::{Path, PathBuf},
	sync::Arc,
};
use tracing::warn;
use uuid::Uuid;

/// Detects SQLite unique constraint violations from concurrent watcher and indexer writes.
///
/// When the file watcher creates an entry while the indexer is processing the same file,
/// both try to insert with the same (path, parent_id) combination. This is benign - the entry
/// exists, which is the desired outcome. We detect and skip these instead of failing the job.
fn is_unique_constraint_violation(error: &JobError) -> bool {
	let error_msg = error.to_string().to_lowercase();
	error_msg.contains("unique constraint")
		|| error_msg.contains("unique index")
		|| error_msg.contains("constraint failed")
}

/// Detects the volume holding the location root and records it on the location and its root
/// entry. Returns `None` when no volume contains the path.
async fn resolve_location_volume(
	ctx: &JobContext<'_>,
	location: &entities::location::Model,
	location_root_path: &Path,
) -> Result<Option<i32>, JobError> {
	let Some(volume_manager) = ctx.volume_manager() else {
		return Ok(None);
	};
	let Some(volume) = volume_manager.volume_for_path(location_root_path).await else {
		return Ok(None);
	};
	let volume_id = volume_manager
		.ensure_volume_in_db(&volume, ctx.library())
		.await
		.map_err(|e| JobError::execution(format!("Failed to record location volume: {}", e)))?;
	crate::location::manager::update_location_volume_id(
		ctx.library_db(),
		location.id,
		location.entry_id,
		volume_id,
	)
	.await
	.map_err(|e| JobError::execution(format!("Failed to set location volume: {}", e)))?;
	ctx.log(format!("Resolved location volume: {}", volume.name));
	Ok(Some(volume_id))
}

/// Moves the location to the volume that really holds its root, and returns that volume.
///
/// A location added before its disk was detected belongs to the boot disk. It would never go
/// offline with its own disk, and its files would count on the wrong one.
async fn correct_location_volume(
	ctx: &JobContext<'_>,
	location: &entities::location::Model,
	location_root_path: &Path,
	stored: i32,
) -> Result<i32, JobError> {
	let Some(volume_manager) = ctx.volume_manager() else {
		return Ok(stored);
	};
	let Some(volume) = volume_manager.volume_holding(location_root_path).await else {
		return Ok(stored);
	};
	let failed = |e: sea_orm::DbErr| {
		JobError::execution(format!("Failed to correct the location volume: {e}"))
	};
	let db = ctx.library_db();
	let known = entities::volume::Entity::find_by_id(stored)
		.one(db)
		.await
		.map_err(failed)?;
	if known.is_some_and(|known| known.fingerprint == volume.fingerprint.0) {
		return Ok(stored);
	}
	let volume_id = volume_manager
		.ensure_volume_in_db(&volume, ctx.library())
		.await
		.map_err(|e| JobError::execution(format!("Failed to record location volume: {e}")))?;
	crate::location::manager::update_location_volume_id(db, location.id, None, volume_id)
		.await
		.map_err(failed)?;
	if let Some(entry_id) = location.entry_id {
		crate::location::nesting::set_volume(db, entry_id, volume_id)
			.await
			.map_err(failed)?;
	}
	let moved = entities::location::Entity::find_by_id(location.id)
		.one(db)
		.await
		.map_err(failed)?;
	if let Some(moved) = moved {
		if let Err(error) = ctx
			.library()
			.sync_model_with_db(&moved, crate::infra::sync::ChangeType::Update, db)
			.await
		{
			tracing::warn!(%error, "Failed to sync the volume of a location");
		}
	}
	ctx.log(format!("Moved the location to its volume: {}", volume.name));
	Ok(volume_id)
}

/// Whether an empty folder is the one that was indexed, so that its files were deleted.
///
/// A missing disk leaves an empty folder too, and [`Presence`] only notices when the disk is on
/// record. The identity file of its disk settles it for the root of the location. Otherwise the
/// folder must have the inode that was indexed, on the volume of the location: the folder below a
/// mount point has another one.
async fn is_indexed_folder(
	ctx: &JobContext<'_>,
	location: &entities::location::Model,
	presence: &Presence,
	folder: &Path,
	entry_id: i32,
) -> Result<bool, JobError> {
	if presence.recorded() == Recorded::Identity && location.entry_id == Some(entry_id) {
		return Ok(true);
	}
	let entry = entities::entry::Entity::find_by_id(entry_id)
		.one(ctx.library_db())
		.await?;
	let recorded = entry
		.and_then(|entry| entry.inode)
		.filter(|inode| *inode != 0);
	let inode = tokio::fs::symlink_metadata(folder)
		.await
		.ok()
		.and_then(|metadata| DatabaseStorage::get_inode(folder, &metadata));
	if recorded.is_none() || inode.map(|inode| inode as i64) != recorded {
		return Ok(false);
	}
	// All disks of one format can give their top folder the same number.
	let stored = match location.volume_id {
		Some(id) => {
			entities::volume::Entity::find_by_id(id)
				.one(ctx.library_db())
				.await?
		}
		None => None,
	};
	let holder = match ctx.volume_manager() {
		Some(volumes) => {
			if let Err(error) = volumes.refresh_volumes().await {
				ctx.log(format!("Could not look for volumes: {error}"));
			}
			volumes.volume_for_path(folder).await
		}
		None => None,
	};
	Ok(match (stored, holder) {
		(Some(stored), Some(holder)) => stored.fingerprint == holder.fingerprint.0,
		_ => presence.recorded() != Recorded::No,
	})
}

/// Loads the folders of nested locations below a scan.
async fn load_boundaries(
	ctx: &JobContext<'_>,
	location_id: Uuid,
	scan_root: &Path,
) -> Result<Boundaries, JobError> {
	Boundaries::load(ctx.library_db(), location_id, scan_root)
		.await
		.map_err(|e| JobError::execution(format!("Failed to load nested locations: {}", e)))
}

/// Queues the files that are indexed and have no content identity.
///
/// They did not change, so change detection leaves them out: another location indexed them
/// before this one took the folder over, or this one only looked at names until its mode
/// changed. A file that could not be read gets another chance with each scan, unless its disk
/// is away.
async fn queue_unidentified_files(
	state: &mut IndexerState,
	ctx: &JobContext<'_>,
	location_id: Uuid,
	scan_root: &Path,
	presence: Option<&Presence>,
) -> Result<(), JobError> {
	let queued: std::collections::HashSet<i32> = state
		.entries_for_content
		.iter()
		.map(|(entry_id, _)| *entry_id)
		.collect();
	let files = nesting::unidentified_files(ctx.library_db(), location_id)
		.await
		.map_err(|e| JobError::execution(format!("Failed to find unhashed files: {}", e)))?;
	for (entry_id, path) in files {
		if !queued.contains(&entry_id)
			&& path.starts_with(scan_root)
			&& !state.boundaries.hide(&path)
			&& !presence.is_some_and(|presence| presence.is_away(&path))
		{
			state.entries_for_content.push((entry_id, path));
		}
	}
	Ok(())
}

/// Paths judged together. The disk is looked at once more after each batch.
const SWEEP_BATCH: usize = 256;

/// The entries a scan did not find, and the search for those that are really gone.
///
/// Not being found has many reasons: a folder that could not be read, a disk that left, a file
/// that an indexing rule hides. Only a missing path and a hidden one leave the index.
struct Sweep<'a> {
	/// Parents before their children.
	unseen: std::vec::IntoIter<(PathBuf, i32)>,
	unreadable: HashSet<PathBuf>,
	deleted: HashSet<PathBuf>,
	/// The names in the folder looked at last. `None` when it could not be listed.
	listing: (PathBuf, Option<HashSet<OsString>>),
	kept: usize,
	recovery: bool,
	rule_toggles: &'a RuleToggles,
	root: &'a Path,
}

impl<'a> Sweep<'a> {
	fn new(
		mut unseen: Vec<(PathBuf, i32)>,
		state: &IndexerState,
		recovery: bool,
		rule_toggles: &'a RuleToggles,
		root: &'a Path,
	) -> Self {
		unseen.sort();
		let unreadable = state
			.errors
			.iter()
			.filter_map(|error| match error {
				IndexError::ReadDir { path, .. } | IndexError::FilterCheck { path, .. } => {
					Some(PathBuf::from(path))
				}
				_ => None,
			})
			.collect();
		Self {
			unseen: unseen.into_iter(),
			unreadable,
			deleted: HashSet::new(),
			listing: Default::default(),
			kept: 0,
			recovery,
			rule_toggles,
			root,
		}
	}

	fn len(&self) -> usize {
		self.unseen.len()
	}

	fn is_empty(&self) -> bool {
		self.len() == 0
	}

	/// The next entries to delete, possibly none, or `None` after the last batch.
	///
	/// The look at the disk comes last: when it still is the one the scan started on, the paths
	/// were missing on it, and not on the empty folder it leaves behind.
	async fn next_deleted(
		&mut self,
		presence: Option<&mut Presence>,
	) -> Result<Option<Vec<(PathBuf, i32)>>, JobError> {
		let batch: Vec<_> = self.unseen.by_ref().take(SWEEP_BATCH).collect();
		if batch.is_empty() {
			return Ok(None);
		}
		let total = batch.len();
		let mut gone = Vec::new();
		for (path, entry_id) in batch {
			let away = presence.as_ref().is_some_and(|p| p.is_away(&path));
			if !away && self.is_gone(&path).await {
				self.deleted.insert(path.clone());
				gone.push((path, entry_id));
			}
		}
		if let Some(presence) = presence.filter(|_| !gone.is_empty()) {
			presence.recheck().await.map_err(JobError::execution)?;
			gone.retain(|(path, _)| !presence.is_away(path));
		}
		self.kept += total - gone.len();
		Ok(Some(gone))
	}

	async fn is_gone(&mut self, path: &Path) -> bool {
		if path.ancestors().any(|dir| self.unreadable.contains(dir)) {
			return false;
		}
		if path
			.ancestors()
			.skip(1)
			.any(|dir| self.deleted.contains(dir))
		{
			return true;
		}
		match tokio::fs::symlink_metadata(path).await {
			Err(error) => is_missing(&error),
			// A watcher can add a path between discovery and this sweep.
			Ok(_) if self.recovery => false,
			Ok(metadata) => {
				let kind = metadata.file_type();
				!(kind.is_dir() || kind.is_file() || kind.is_symlink())
					|| crate::config::is_own_data(path)
					|| should_filter_path(path, self.rule_toggles.clone(), self.root, None)
						.await
						.unwrap_or(false)
					|| !self.is_listed(path).await
			}
		}
	}

	/// Whether the folder of `path` lists it under exactly this name. A filesystem that ignores
	/// case still finds a renamed file by its old name, and a folder that became a link still
	/// leads to the old files.
	async fn is_listed(&mut self, path: &Path) -> bool {
		let (Some(folder), Some(name)) = (path.parent(), path.file_name()) else {
			return true;
		};
		if self.listing.0 != folder {
			let read = folder.to_path_buf();
			let names = tokio::task::spawn_blocking(move || {
				if !read.symlink_metadata()?.is_dir() {
					return Ok(HashSet::new());
				}
				std::fs::read_dir(read)?
					.map(|entry| entry.map(|entry| entry.file_name()))
					.collect::<std::io::Result<_>>()
			})
			.await;
			self.listing = (
				folder.to_path_buf(),
				names.ok().and_then(|names| names.ok()),
			);
		}
		self.listing
			.1
			.as_ref()
			.is_none_or(|names| names.contains(name))
	}
}

/// Processes discovered entries into database records with change detection and UUID preservation.
///
/// Sorts all entries by depth (parents before children) to ensure hierarchy integrity, applies
/// change detection to identify new/modified/moved/deleted entries, processes changes within
/// batch transactions, preserves ephemeral UUIDs from browsing sessions, validates indexing
/// boundaries to prevent cross-location corruption, and emits sync/event batches for UI updates.
pub async fn run_processing_phase(
	location_id: Uuid,
	state: &mut IndexerState,
	ctx: &JobContext<'_>,
	requested_mode: &IndexMode,
	location_root_path: &Path,
	volume_backend: Option<&Arc<dyn crate::volume::VolumeBackend>>,
	rule_toggles: &RuleToggles,
	mut presence: Option<&mut Presence>,
) -> Result<(), JobError> {
	let reconcile_exclusions = !rule_toggles.exclude_globs.is_empty();
	let mode = requested_mode.inner_mode();
	let recovery = requested_mode.uses_mtime_pruning();
	let total_batches = state.entry_batches.len();
	ctx.log(format!(
		"Processing phase starting with {} batches",
		total_batches
	));

	// Populate ephemeral UUIDs so entries browsed before enabling indexing keep the same UUID,
	// preserving tags and notes attached during ephemeral mode. Without this, promoting a browsed
	// folder to a managed location would orphan all existing user metadata.
	let ephemeral_cache = ctx.library().core_context().ephemeral_cache();
	let preserved_count = state
		.populate_ephemeral_uuids(ephemeral_cache, location_root_path, ctx.library().id())
		.await;
	if preserved_count > 0 {
		ctx.log(format!(
			"Found {} ephemeral UUIDs to preserve from previous browsing",
			preserved_count
		));
	}

	// Finding nothing says nothing when a folder could not be read, or without a disk to look at,
	// as for a cloud folder. Otherwise the deletion sweep must run: every file can be gone.
	let found_nothing =
		total_batches == 0 && state.stats.files + state.stats.dirs + state.stats.symlinks == 0;
	if found_nothing
		&& !recovery
		&& !reconcile_exclusions
		&& (presence.is_none() || !state.errors.is_empty())
	{
		ctx.log("Nothing was found, and the index stays as it is");
		state.phase = crate::ops::indexing::state::Phase::Aggregation;
		return Ok(());
	}

	let location_record = entities::location::Entity::find()
		.filter(entities::location::Column::Uuid.eq(location_id))
		.one(ctx.library_db())
		.await
		.map_err(|e| JobError::execution(format!("Failed to find location: {}", e)))?
		.ok_or_else(|| JobError::execution("Location not found in database".to_string()))?;

	let location_id_i32 = location_record.id;
	let location_entry_id = location_record
		.entry_id
		.ok_or_else(|| JobError::execution("Location entry_id not set (not yet synced)"))?;

	// SAFETY: Validate indexing path is within location boundaries to prevent catastrophic
	// cross-location deletion if watcher routing bugs send events for /home/user/photos to a
	// /home/user/documents location. Without this check, we'd delete all documents entries
	// not present in photos, wiping the database.
	let location_actual_path = crate::ops::indexing::path_resolver::PathResolver::get_full_path(
		ctx.library_db(),
		location_entry_id,
	)
	.await
	.map_err(|e| JobError::execution(format!("Failed to resolve location root path: {}", e)))?;

	let location_actual_str = location_actual_path.to_string_lossy();
	let is_cloud_path =
		location_actual_str.contains("://") && !location_actual_str.starts_with("local://");

	let is_within_boundaries = if is_cloud_path {
		let root_str = location_root_path.to_string_lossy();
		root_str.is_empty() || location_actual_str.starts_with(root_str.as_ref())
	} else {
		location_root_path.starts_with(&location_actual_path)
	};

	if !is_within_boundaries {
		return Err(JobError::execution(format!(
			"SAFETY VIOLATION: Indexing path '{}' is outside location boundaries '{}' (location_id={}). \
			This indicates a routing bug in the watcher. Aborting to prevent data loss.",
			location_root_path.display(),
			location_actual_path.display(),
			location_id
		)));
	}

	ctx.log(format!(
		"✓ Validated indexing path is within location boundaries: {}",
		location_actual_path.display()
	));

	// Seed entry ID cache with all ancestors between location root and indexing path.
	// Without this, re-indexing /home/user/docs/photos would fail to find /home/user/docs
	// in the cache and create a duplicate "docs" folder with wrong parent_id.
	state
		.seed_ancestor_cache(
			ctx.library_db(),
			&location_actual_path,
			location_entry_id,
			location_root_path,
		)
		.await
		.map_err(|e| JobError::execution(format!("Failed to find the folder to scan: {}", e)))?;
	// The walk lists what is in this folder, and never the folder itself.
	let scanned_entry_id = state.entry_id_cache.get(location_root_path).copied();
	if scanned_entry_id.is_none() && !is_cloud_path && total_batches > 0 {
		return Err(JobError::execution(format!(
			"{} is not indexed yet. Scan the location or a folder above it",
			location_root_path.display()
		)));
	}

	if let (true, Some(presence), Some(entry_id)) =
		(found_nothing, presence.as_deref(), scanned_entry_id)
	{
		// The deletion sweep keeps what is on a disk that is known to be away.
		if !is_on_away_disk(location_root_path, presence.away())
			&& nesting::has_children(ctx.library_db(), entry_id).await?
			&& !is_indexed_folder(
				ctx,
				&location_record,
				presence,
				location_root_path,
				entry_id,
			)
			.await?
		{
			return Err(JobError::execution(format!(
				"{} is empty and may not be the folder that was indexed. Its index was kept",
				location_root_path.display()
			)));
		}
	}

	let volume_id = match location_record.volume_id {
		Some(volume_id) => {
			correct_location_volume(ctx, &location_record, location_root_path, volume_id).await?
		}
		// Locations created without volume detection resolve it on first index.
		None => resolve_location_volume(ctx, &location_record, location_root_path)
			.await?
			.ok_or_else(|| {
				JobError::execution(
					"Location volume_id not set - volume must be detected before indexing can proceed",
				)
			})?,
	};
	ctx.log(format!(
		"Found location record: volume_id={}, location_id={}, entry_id={}",
		volume_id, location_id_i32, location_entry_id
	));

	let mut change_detector = ChangeDetector::new();
	if recovery {
		change_detector.set_timestamp_precision(0);
	}
	// Always load existing entries for change detection during reindexing.
	// This is required to detect moves, modifications, and deletions regardless
	// of IndexMode. The mode only affects what metadata gets extracted, not
	// whether we detect changes.
	ctx.log("Loading existing entries for change detection...");
	change_detector
		.load_existing_entries(ctx, location_id_i32, location_root_path)
		.await?;
	ctx.log(format!(
		"Loaded {} existing entries",
		change_detector.entry_count()
	));

	// Discovery can have taken minutes, and a location added meanwhile owns its folder.
	state.boundaries = load_boundaries(ctx, location_id, location_root_path).await?;
	change_detector.skip_nested(&state.boundaries);
	if let Some(presence) = &presence {
		change_detector.never_moved(|path| is_on_away_disk(path, presence.away()));
	}

	state.entry_id_cache.extend(change_detector.directory_ids());

	// Sort all discovered entries by depth (parents before children) to ensure parent entries
	// exist in the database before we try to create children with parent_id foreign keys.
	// Without this, creating /a/b/c.txt before /a would fail the parent_id constraint.
	ctx.log("Flattening and sorting all entries by depth...");
	let mut all_entries: Vec<DirEntry> = Vec::new();
	while let Some(batch) = state.entry_batches.pop() {
		all_entries.extend(batch);
	}
	all_entries.retain(|entry| !state.boundaries.hide(&entry.path));

	// Only with all that was found: what moved out of a folder tells that no disk left it behind.
	if let Some(presence) = presence.as_deref_mut() {
		if presence.keeps_inodes(location_root_path) {
			presence.keep(change_detector.left_behind(location_root_path, &all_entries));
			change_detector.never_moved(|path| is_on_away_disk(path, presence.away()));
		}
	}
	change_detector.forget_reused_inodes(&all_entries);
	if !is_cloud_path && location_root_path != location_actual_path {
		let top = nesting::tree_top(ctx.library_db(), location_entry_id).await?;
		let away = presence.as_deref().map_or(&[][..], Presence::away);
		let is_away = |path: &Path| is_on_away_disk(path, away);
		let nested = change_detector
			.load_moved_here(ctx.library_db(), location_id, top, &all_entries, is_away)
			.await?;
		state.boundaries.extend(nested);
		state.entry_id_cache.extend(change_detector.directory_ids());
	}

	all_entries.sort_by(|a, b| {
		let a_depth = a.path.components().count();
		let b_depth = b.path.components().count();

		match a_depth.cmp(&b_depth) {
			std::cmp::Ordering::Equal => {
				let a_priority = match a.kind {
					EntryKind::Directory => 0,
					EntryKind::Symlink => 1,
					EntryKind::File => 2,
				};
				let b_priority = match b.kind {
					EntryKind::Directory => 0,
					EntryKind::Symlink => 1,
					EntryKind::File => 2,
				};
				a_priority.cmp(&b_priority)
			}
			other => other,
		}
	});

	ctx.log(format!(
		"Sorted {} total entries by depth",
		all_entries.len()
	));

	let batch_size = if crate::infra::job::budget::pace(ctx).await? {
		250
	} else {
		1000
	};
	let mut sorted_batches: Vec<Vec<DirEntry>> = Vec::new();
	let mut current_batch = Vec::with_capacity(batch_size);

	for entry in all_entries {
		current_batch.push(entry);
		if current_batch.len() >= batch_size {
			sorted_batches.push(std::mem::replace(
				&mut current_batch,
				Vec::with_capacity(batch_size),
			));
		}
	}
	if !current_batch.is_empty() {
		sorted_batches.push(current_batch);
	}

	state.entry_batches = sorted_batches;
	state.entry_batches.reverse();
	let total_batches = state.entry_batches.len();
	ctx.log(format!("Re-batched into {} sorted batches", total_batches));

	let mut total_processed = 0;
	let mut batch_number = 0;

	// The batch stays in the checkpoint until its transaction commits, so an
	// interruption mid-batch processes it again on resume instead of dropping it.
	while let Some(batch) = state.entry_batches.last().cloned() {
		crate::infra::job::budget::pace(ctx).await?;

		batch_number += 1;
		let batch_size = batch.len();

		let indexer_progress = IndexerProgress {
			phase: IndexPhase::Processing {
				batch: batch_number,
				total_batches,
			},
			current_path: format!("Batch {}/{}", batch_number, total_batches),
			total_found: state.stats,
			processing_rate: state.calculate_rate(),
			estimated_remaining: state.estimate_remaining(),
			scope: None,
			persistence: None,
			is_ephemeral: false,
			action_context: None,
			volume_total_capacity: state.volume_total_capacity,
		};
		ctx.progress(Progress::generic(indexer_progress.to_generic_progress()));

		ctx.check_interrupt().await?;

		let txn = begin_write(ctx.library_db()).await.map_err(|e| {
			JobError::execution(format!("Failed to begin processing transaction: {}", e))
		})?;

		let mut bulk_self_closures: Vec<entities::entry_closure::ActiveModel> = Vec::new();
		let mut bulk_dir_paths: Vec<entities::directory_paths::ActiveModel> = Vec::new();
		let mut created_entries: Vec<entities::entry::Model> = Vec::new();
		// Entries whose size or dates changed; peers still hold their old state.
		let mut updated_entry_ids: Vec<i32> = Vec::new();
		let mut found_inodes: Vec<(i32, i64)> = Vec::new();

		for entry in batch {
			if let Err(e) = ctx.check_interrupt().await {
				if let Err(rollback_err) = txn.rollback().await {
					warn!(
						"Failed to rollback transaction during interruption: {}",
						rollback_err
					);
				}
				return Err(e);
			}

			// An outer folder found at a new path brings the nested ones along.
			if state.boundaries.hide(&entry.path) {
				continue;
			}
			state.seen_paths.insert(entry.path.clone());

			// Cloud backends can't use std::fs::Metadata for change detection since files don't
			// exist locally. We treat cloud entries as always "new" for now. Future enhancement:
			// use backend-provided ETag or modified_at for cloud change detection.
			let change = if volume_backend.is_some() && !volume_backend.unwrap().is_local() {
				Some(Change::New(entry.path.clone()))
			} else {
				let metadata = match std::fs::symlink_metadata(&entry.path) {
					Ok(m) => m,
					Err(e) => {
						ctx.add_non_critical_error(format!(
							"Failed to get metadata for {}: {}",
							entry.path.display(),
							e
						));
						continue;
					}
				};
				change_detector.check_path(&entry.path, &metadata, entry.inode)
			};

			match change {
				Some(Change::New(_)) => {
					if recovery
						&& !entry
							.path
							.parent()
							.is_some_and(|p| state.entry_id_cache.contains_key(p))
					{
						return Err(JobError::execution(
							"Recovery could not resolve the parent directory",
						));
					}
					match DatabaseStorage::create_entry_in_conn(
						state,
						&entry,
						volume_id,
						location_root_path,
						&txn,
						&mut bulk_self_closures,
						&mut bulk_dir_paths,
					)
					.await
					{
						Ok(entry_model) => {
							let entry_id = entry_model.id;
							ctx.log(format!(
								"Created entry {}: {}",
								entry_id,
								entry.path.display()
							));
							total_processed += 1;

							if *mode >= IndexMode::Content && entry.kind == EntryKind::File {
								state.entries_for_content.push((entry_id, entry.path));
							}

							created_entries.push(entry_model);
						}
						Err(e) => {
							if is_unique_constraint_violation(&e) {
								ctx.log(format!(
									"Entry already exists (created by watcher): {}",
									entry.path.display()
								));
								// Without its ID the files below would be stored with no parent,
								// next to the entries they already have.
								if entry.kind == EntryKind::Directory {
									DatabaseStorage::cache_existing_directory(
										state,
										&entry.path,
										&txn,
									)
									.await?;
								}
							} else {
								let error_msg = format!(
									"Failed to create entry for {}: {}",
									entry.path.display(),
									e
								);
								ctx.add_non_critical_error(error_msg);
								state.add_error(IndexError::CreateEntry {
									path: entry.path.to_string_lossy().to_string(),
									error: e.to_string(),
								});
							}
						}
					}
				}

				// The folder that a disk left behind. Its entry stays the one of the disk, or the
				// next scan would take the folder for the indexed one.
				Some(Change::Modified { .. })
					if presence
						.as_ref()
						.is_some_and(|presence| presence.away().contains(&entry.path)) => {}

				Some(Change::Modified { entry_id, .. }) => {
					match DatabaseStorage::update_entry_in_conn(entry_id, &entry, &txn).await {
						Ok(()) => {
							ctx.log(format!(
								"Updated entry {}: {}",
								entry_id,
								entry.path.display()
							));
							total_processed += 1;
							updated_entry_ids.push(entry_id);

							if *mode >= IndexMode::Content && entry.kind == EntryKind::File {
								state.entries_for_content.push((entry_id, entry.path));
							}
						}
						Err(e) => {
							let error_msg = format!("Failed to update entry {}: {}", entry_id, e);
							ctx.add_non_critical_error(error_msg);
							state.add_error(IndexError::CreateEntry {
								path: entry.path.to_string_lossy().to_string(),
								error: e.to_string(),
							});
						}
					}
				}

				Some(Change::Moved {
					old_path,
					new_path,
					entry_id,
					..
				}) => {
					ctx.log(format!(
						"Detected move: {} -> {}",
						old_path.display(),
						new_path.display()
					));
					match DatabaseStorage::simple_move_entry_in_conn(
						state,
						entry_id,
						&old_path,
						&new_path,
						Some(&entry),
						&txn,
					)
					.await
					{
						Ok(()) => {
							ctx.log(format!(
								"Moved entry {}: {} -> {}",
								entry_id,
								old_path.display(),
								new_path.display()
							));
							total_processed += 1;
							updated_entry_ids.push(entry_id);
							state.boundaries.moved(&old_path, &new_path);

							if *mode >= IndexMode::Content && entry.kind == EntryKind::File {
								state.entries_for_content.push((entry_id, new_path));
							}
						}
						Err(e) => {
							let error_msg = format!("Failed to move entry {}: {}", entry_id, e);
							ctx.add_non_critical_error(error_msg);
							state.add_error(IndexError::CreateEntry {
								path: new_path.to_string_lossy().to_string(),
								error: e.to_string(),
							});
						}
					}
				}

				Some(Change::Deleted { .. }) => {
					// This shouldn't happen during processing of found entries
					// Deleted entries are handled after processing
				}

				None => {
					if let (Some(inode), Some(entry_id)) = (
						entry.inode.filter(|_| {
							presence
								.as_deref()
								.is_some_and(|p| p.keeps_inodes(&entry.path))
						}),
						change_detector.without_inode(&entry.path),
					) {
						found_inodes.push((entry_id, inode as i64));
					}
					ctx.log(format!(" No change for: {}", entry.path.display()));
				}
			}
		}

		// Without its inode a file that is renamed later would lose its tags.
		if !found_inodes.is_empty() {
			let found = serde_json::to_string(&found_inodes)
				.map_err(|e| JobError::execution(format!("Failed to list inodes: {e}")))?;
			txn.execute_raw(Statement::from_sql_and_values(
				DbBackend::Sqlite,
				"UPDATE entries SET inode = found.value ->> 1 FROM json_each(?) AS found
				 WHERE entries.id = found.value ->> 0 AND entries.inode IS NULL",
				[found.into()],
			))
			.await
			.map_err(|e| JobError::execution(format!("Failed to store inodes: {e}")))?;
		}

		// Bulk insert self-closures if any
		if !bulk_self_closures.is_empty() {
			entities::entry_closure::Entity::insert_many(bulk_self_closures)
				.exec(&txn)
				.await
				.map_err(|e| {
					JobError::execution(format!("Failed to bulk insert self-closures: {}", e))
				})?;
		}

		// Bulk insert directory paths if any
		if !bulk_dir_paths.is_empty() {
			entities::directory_paths::Entity::insert_many(bulk_dir_paths)
				.exec(&txn)
				.await
				.map_err(|e| {
					JobError::execution(format!("Failed to bulk insert directory paths: {}", e))
				})?;
		}

		// Commit the batch creation transaction
		txn.commit().await.map_err(|e| {
			JobError::execution(format!("Failed to commit processing transaction: {}", e))
		})?;
		state.entry_batches.pop();

		// All entries now have UUIDs assigned during creation
		// Sync directories and empty files immediately (sync-ready)
		// Regular files will be synced again after content identification
		if !created_entries.is_empty() {
			// Collect entry UUIDs for resource events
			let entry_uuids: Vec<Uuid> = created_entries.iter().filter_map(|e| e.uuid).collect();

			// Batch sync entries (only sync-ready ones will be included by query_for_sync filter)
			match ctx
				.library()
				.sync_models_batch(
					&created_entries,
					crate::infra::sync::ChangeType::Insert,
					ctx.library_db(),
				)
				.await
			{
				Ok(()) => {
					ctx.log(format!(
						"Batch synced {} entries (directories/empty files are sync-ready)",
						created_entries.len()
					));
				}
				Err(e) => {
					// Log but don't fail the job
					tracing::warn!(
						"Failed to batch sync {} entries: {}",
						created_entries.len(),
						e
					);
				}
			}

			// Emit ResourceChangedBatch events for UI
			if !entry_uuids.is_empty() {
				let library = ctx.library();
				let events = library.event_bus().clone();
				let db = Arc::new(ctx.library_db().clone());

				let resource_manager = crate::domain::ResourceManager::new(db, events);

				if let Err(e) = resource_manager
					.emit_resource_events("entry", entry_uuids)
					.await
				{
					tracing::warn!("Failed to emit resource events for created entries: {}", e);
				} else {
					ctx.log("Emitted resource events for created entries");
				}
			}
		}

		if !updated_entry_ids.is_empty() {
			let mut updated = Vec::with_capacity(updated_entry_ids.len());
			for chunk in updated_entry_ids.chunks(900) {
				match entities::entry::Entity::find()
					.filter(entities::entry::Column::Id.is_in(chunk.to_vec()))
					.all(ctx.library_db())
					.await
				{
					Ok(models) => updated.extend(models),
					Err(e) => tracing::warn!("Failed to load updated entries for sync: {}", e),
				}
			}
			if let Err(e) = ctx
				.library()
				.sync_models_batch(
					&updated,
					crate::infra::sync::ChangeType::Update,
					ctx.library_db(),
				)
				.await
			{
				tracing::warn!(
					"Failed to batch sync {} updated entries: {}",
					updated.len(),
					e
				);
			}
		}

		ctx.log(format!(
			"Processed batch {}/{}: {} entries",
			batch_number, total_batches, batch_size
		));

		// Note: State will be automatically saved during job serialization on shutdown
	}

	// Explicitly update the metadata (including inode) of the scanned folder, which is the root
	// of the location or a folder inside it. Its entry is loaded from the database but never
	// "discovered" during the directory walk, so it never goes through the normal processing
	// loop. Null inodes from older WingDrive versions are filled in here.
	ctx.log("Checking the entry of the scanned folder for updates...");
	let left_behind = presence
		.as_ref()
		.is_some_and(|presence| is_on_away_disk(location_root_path, presence.away()));
	let metadata = std::fs::symlink_metadata(location_root_path);
	if let Some(metadata) = metadata.ok().filter(|_| !left_behind) {
		let entry = match scanned_entry_id {
			Some(entry_id) => {
				entities::entry::Entity::find_by_id(entry_id)
					.one(ctx.library_db())
					.await?
			}
			None => None,
		};
		if let Some(folder_entry) = entry {
			let inode = DatabaseStorage::get_inode(location_root_path, &metadata);

			// Check if the entry needs updating
			let needs_update = folder_entry.inode.is_none()
				|| inode
					.map(|i| i != folder_entry.inode.unwrap_or(-1) as u64)
					.unwrap_or(false)
				|| folder_entry.size != metadata.len() as i64
				|| {
					if let Ok(modified) = metadata.modified() {
						if let Ok(duration) = modified.duration_since(std::time::UNIX_EPOCH) {
							if let Some(timestamp) = crate::timestamp::Timestamp::from_timestamp(
								duration.as_secs() as i64,
								duration.subsec_nanos(),
							) {
								folder_entry.modified_at != timestamp
							} else {
								false
							}
						} else {
							false
						}
					} else {
						false
					}
				};

			if needs_update {
				ctx.log(format!(
					"Updating the scanned folder (id: {}, inode: {:?} -> {:?})",
					folder_entry.id, folder_entry.inode, inode
				));

				let kind = if metadata.is_dir() {
					crate::ops::indexing::state::EntryKind::Directory
				} else if metadata.is_symlink() {
					crate::ops::indexing::state::EntryKind::Symlink
				} else {
					crate::ops::indexing::state::EntryKind::File
				};

				let folder = crate::ops::indexing::state::DirEntry {
					path: location_root_path.to_path_buf(),
					kind,
					size: metadata.len(),
					modified: metadata.modified().ok(),
					created: metadata.created().ok(),
					inode,
				};

				// Another connection committing between this transaction's read and write
				// fails it with SQLITE_BUSY_SNAPSHOT, which busy_timeout does not wait on.
				// The update is idempotent, so retry on a fresh snapshot.
				let mut attempt = 0;
				loop {
					let txn = begin_write(ctx.library_db()).await.map_err(|e| {
						JobError::execution(format!(
							"Failed to begin folder update transaction: {}",
							e
						))
					})?;
					let result =
						DatabaseStorage::update_entry_in_conn(folder_entry.id, &folder, &txn).await;
					let result = match result {
						Ok(()) => txn.commit().await.map_err(|e| e.to_string()),
						Err(e) => {
							if let Err(rollback_err) = txn.rollback().await {
								warn!(
									"Failed to rollback folder update transaction: {}",
									rollback_err
								);
							}
							Err(e.to_string())
						}
					};
					match result {
						Err(e) if attempt < 4 && e.contains("database is locked") => {
							attempt += 1;
							tokio::time::sleep(std::time::Duration::from_millis(25 << attempt))
								.await;
						}
						Err(e) => {
							ctx.add_non_critical_error(format!(
								"Failed to update the scanned folder: {}",
								e
							));
							break;
						}
						Ok(()) => {
							ctx.log("Scanned folder updated successfully");
							break;
						}
					}
				}
			}
		}
	}

	if (recovery || reconcile_exclusions) && !state.errors.is_empty() {
		return Err(JobError::execution("Incomplete scan, skipping deletions"));
	}

	// Handle deleted entries
	if change_detector.entry_count() > 0 {
		ctx.log("Checking for deleted entries...");

		// Build seen_paths, ensuring the indexing root is included. The indexing path is
		// loaded as an existing entry but never "seen" during discovery (which only scans
		// children). Without this, an indexer job spawned for a subdirectory would detect
		// the subdirectory itself as "missing" and delete it along with all its children.
		let mut seen_paths: std::collections::HashSet<_> =
			state.seen_paths.iter().cloned().collect();
		seen_paths.insert(location_root_path.to_path_buf());

		if recovery || reconcile_exclusions {
			// The scan can cover one folder of the location; the check is about its root.
			crate::service::stale::check_root(ctx.library(), location_id, &location_actual_path)
				.await
				.map_err(|e| JobError::execution(e.to_string()))?;
		}
		let unseen = change_detector
			.find_deleted(&seen_paths)
			.into_iter()
			.filter_map(|change| match change {
				Change::Deleted { path, entry_id } if entry_id != location_entry_id => {
					Some((path, entry_id))
				}
				_ => None,
			})
			.collect();
		let mut sweep = Sweep::new(unseen, state, recovery, rule_toggles, &location_actual_path);
		if !sweep.is_empty() {
			ctx.log(format!("{} entries were not found", sweep.len()));
			while let Some(deleted) = sweep.next_deleted(presence.as_deref_mut()).await? {
				// A location added since the scan started looks after its own folder.
				let nested = load_boundaries(ctx, location_id, location_root_path).await?;
				for (path, entry_id) in deleted {
					if nested.hide(&path) {
						continue;
					}
					ctx.log(format!(
						"Deleting missing entry from database: {} (id: {})",
						path.display(),
						entry_id
					));

					// Check for interruption before deletion
					ctx.check_interrupt().await?;

					// Nested locations keep their part of the tree. Finding and deleting the
					// rest in one write transaction leaves no gap to add another one in.
					let txn = begin_write(ctx.library_db()).await.map_err(|e| {
						JobError::execution(format!("Failed to begin deletion transaction: {}", e))
					})?;
					let removal = nesting::remove_tree(&txn, entry_id).await.map_err(|e| {
						JobError::execution(format!("Failed to delete entries: {}", e))
					})?;
					txn.commit().await.map_err(|e| {
						JobError::execution(format!("Failed to commit deletion transaction: {}", e))
					})?;
					// Tombstones for peers, and deletion events for the UI
					removal.sync(ctx.library()).await;

					// Update in-memory caches
					state.entry_id_cache.remove(&path);
					ctx.log(format!("Deleted entry {} (and subtree if any)", entry_id));
				}
			}
			if sweep.kept > 0 {
				ctx.log(format!(
					"Kept {} entries that are not known to be deleted",
					sweep.kept
				));
			}
		}
	}

	if *mode >= IndexMode::Content {
		let presence = presence.as_deref();
		queue_unidentified_files(state, ctx, location_id, location_root_path, presence).await?;
	}

	ctx.log(format!(
		"Processing phase complete: {} entries processed",
		total_processed
	));
	state.phase = crate::ops::indexing::state::Phase::Aggregation;
	Ok(())
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::domain::addressing::WingPath;

	/// Every deletion the sweep decides on, for entries at `paths` that a scan of `root` with
	/// `errors` did not find.
	async fn swept(
		root: &Path,
		paths: &[&str],
		errors: Vec<IndexError>,
		recovery: bool,
	) -> Vec<String> {
		let mut state = IndexerState::new(&WingPath::local(root));
		for error in errors {
			state.add_error(error);
		}
		let unseen = paths
			.iter()
			.enumerate()
			.map(|(id, path)| (root.join(path), id as i32))
			.collect();
		let toggles = RuleToggles::default();
		let mut sweep = Sweep::new(unseen, &state, recovery, &toggles, root);
		let mut deleted = Vec::new();
		while let Some(batch) = sweep.next_deleted(None).await.unwrap() {
			deleted.extend(batch.into_iter().map(|(path, _)| {
				let path = path.strip_prefix(root).unwrap();
				path.to_string_lossy().into_owned()
			}));
		}
		assert_eq!(sweep.kept, paths.len() - deleted.len());
		deleted
	}

	fn unreadable(path: PathBuf) -> IndexError {
		IndexError::ReadDir {
			path: path.to_string_lossy().into_owned(),
			error: "Input/output error".into(),
		}
	}

	/// A folder that fails to read says nothing about its files, however missing they look.
	#[tokio::test]
	async fn a_folder_that_could_not_be_read_keeps_its_entries() {
		let root = tempfile::tempdir().unwrap();
		let errors = vec![unreadable(root.path().join("bad"))];
		let paths = ["bad/a.txt", "bad/deep/b.txt", "badge.txt", "gone/c.txt"];
		assert_eq!(
			swept(root.path(), &paths, errors, false).await,
			["badge.txt", "gone/c.txt"]
		);
		let all = vec![unreadable(root.path().to_path_buf())];
		assert!(swept(root.path(), &paths, all, false).await.is_empty());
	}

	/// The scan can miss a file that is there: one that answered late, or below the only level it
	/// was asked for. A rule hides others on purpose.
	#[tokio::test]
	async fn a_file_that_exists_leaves_the_index_only_when_a_rule_hides_it() {
		let root = tempfile::tempdir().unwrap();
		for path in ["docs/a.txt", "node_modules/lib/index.js"] {
			let path = root.path().join(path);
			std::fs::create_dir_all(path.parent().unwrap()).unwrap();
			std::fs::write(path, "x").unwrap();
		}
		let paths = [
			"docs/a.txt",
			"docs/b.txt",
			"node_modules",
			"node_modules/lib/index.js",
		];
		assert_eq!(
			swept(root.path(), &paths, Vec::new(), false).await,
			["docs/b.txt", "node_modules", "node_modules/lib/index.js"]
		);
		// Offline recovery leaves rules to a regular scan.
		assert_eq!(
			swept(root.path(), &paths, Vec::new(), true).await,
			["docs/b.txt"]
		);
	}

	/// Old paths can still lead to a file: through a link that took the place of a folder, or by
	/// a name in another case. Neither is an entry of the location anymore.
	#[cfg(unix)]
	#[tokio::test]
	async fn a_path_that_only_resolves_to_a_file_is_not_that_entry() {
		let root = tempfile::tempdir().unwrap();
		let elsewhere = tempfile::tempdir().unwrap();
		std::fs::write(elsewhere.path().join("a.txt"), "x").unwrap();
		std::os::unix::fs::symlink(elsewhere.path(), root.path().join("album")).unwrap();
		let socket = root.path().join("socket");
		let _listener = std::os::unix::net::UnixListener::bind(&socket).unwrap();
		assert_eq!(
			swept(root.path(), &["album/a.txt", "socket"], Vec::new(), false).await,
			["album/a.txt", "socket"]
		);
	}
}
