use std::{
	collections::{HashMap, HashSet},
	path::{Path, PathBuf},
	sync::Arc,
};

use anyhow::Result;
use sea_orm::{prelude::*, DatabaseConnection, QueryOrder, QuerySelect};

use crate::{
	domain::addressing::WingPath,
	infra::db::entities::{entry, sync_conduit, sync_generation},
	library::Library,
	ops::indexing::{path_resolver::PathResolver, IndexScope, IndexerJob, IndexerJobConfig},
};

/// Calculates sync operations from index queries
pub struct SyncResolver {
	db: Arc<DatabaseConnection>,
}

/// Entry with its materialized path relative to sync root
#[derive(Debug, Clone)]
pub struct EntryWithPath {
	pub entry: entry::Model,
	pub relative_path: PathBuf,
	pub full_path: PathBuf,
}

impl EntryWithPath {
	/// Convert to WingPath for job operations
	pub fn to_wdpath(&self, device_slug: String) -> WingPath {
		WingPath::physical(device_slug, self.full_path.clone())
	}
}

/// Operations for a single sync direction
#[derive(Debug, Default, Clone)]
pub struct DirectionalOps {
	pub to_copy: Vec<EntryWithPath>,
	pub to_delete: Vec<EntryWithPath>,
}

/// Complete sync operations (supports bidirectional)
#[derive(Debug, Default)]
pub struct SyncOperations {
	/// Source → target operations
	pub source_to_target: DirectionalOps,

	/// Target → source operations (only for bidirectional mode)
	pub target_to_source: Option<DirectionalOps>,

	/// Conflicts that need resolution
	pub conflicts: Vec<SyncConflict>,
}

#[derive(Debug)]
pub struct SyncConflict {
	pub relative_path: PathBuf,
	pub source_entry: entry::Model,
	pub target_entry: entry::Model,
	pub conflict_type: ConflictType,
}

#[derive(Debug, Clone, Copy)]
pub enum ConflictType {
	BothModified,
	DeletedVsModified,
	TypeMismatch,
}

impl SyncResolver {
	pub fn new(db: Arc<DatabaseConnection>) -> Self {
		Self { db }
	}

	/// The scan a conduit needs before resolving, or `None` to reuse the
	/// existing (rule-filtered) index.
	///
	/// A conduit with `use_index_rules = false` must see every file, otherwise a
	/// file hidden by a browsing rule looks deleted on one side.
	pub fn coverage_scan_config(
		conduit: &sync_conduit::Model,
		path: &Path,
	) -> Option<IndexerJobConfig> {
		(!conduit.use_index_rules)
			.then(|| IndexerJobConfig::complete_scan(WingPath::local(path), IndexScope::Recursive))
	}

	/// Run a complete ephemeral scan of both conduit roots when the conduit
	/// opts out of indexer rules, and wait for it.
	///
	/// The scans write into the shared ephemeral cache, which is additive:
	/// entries a filtered browse already added keep their UUIDs.
	pub async fn ensure_index_coverage(
		&self,
		library: &Library,
		conduit: &sync_conduit::Model,
	) -> Result<()> {
		if conduit.use_index_rules {
			return Ok(());
		}

		let cache = library.core_context().ephemeral_cache();
		for entry_id in [conduit.source_entry_id, conduit.target_entry_id] {
			let path = PathResolver::get_full_path(&*self.db, entry_id).await?;
			let Some(config) = Self::coverage_scan_config(conduit, &path) else {
				continue;
			};

			let mut job = IndexerJob::new(config);
			job.set_ephemeral_index(cache.create_for_indexing(path.clone(), IndexScope::Recursive));
			tracing::debug!(path = %path.display(), conduit = conduit.id, "Running complete scan for sync");
			library
				.jobs()
				.dispatch(job)
				.await
				.map_err(|e| anyhow::anyhow!("Failed to dispatch complete scan: {e}"))?
				.wait()
				.await
				.map_err(|e| anyhow::anyhow!("Complete scan of {} failed: {e}", path.display()))?;
		}

		Ok(())
	}

	/// Calculate sync operations for a conduit
	pub async fn calculate_operations(
		&self,
		conduit: &sync_conduit::Model,
	) -> Result<SyncOperations> {
		let source_entries = self.get_entries_recursive(conduit.source_entry_id).await?;
		let target_entries = self.get_entries_recursive(conduit.target_entry_id).await?;

		// Build path maps
		let source_map = self.build_path_map(&source_entries);
		let target_map = self.build_path_map(&target_entries);

		let mode = sync_conduit::SyncMode::from_str(&conduit.sync_mode)
			.ok_or_else(|| anyhow::anyhow!("Invalid sync mode"))?;

		match mode {
			sync_conduit::SyncMode::Mirror => Ok(self.resolve_mirror(&source_map, &target_map)),
			sync_conduit::SyncMode::Bidirectional => {
				self.resolve_bidirectional(&source_map, &target_map, conduit)
					.await
			}
			sync_conduit::SyncMode::Selective => Ok(self.resolve_mirror(&source_map, &target_map)),
		}
	}

	/// Materialize each indexed path using the owning device's path separator.
	pub(super) async fn get_entries_recursive(&self, root_id: i32) -> Result<Vec<EntryWithPath>> {
		let root = PathResolver::get_directory_path(&*self.db, root_id).await?;
		let mut pending = vec![(root_id, PathBuf::new(), root)];
		let mut seen = HashSet::from([root_id]);
		let mut results = Vec::new();
		while let Some((parent, relative_parent, absolute_parent)) = pending.pop() {
			let children = entry::Entity::find()
				.filter(entry::Column::ParentId.eq(parent))
				.all(&*self.db)
				.await?;
			for entry in children {
				anyhow::ensure!(seen.insert(entry.id), "Cycle in conduit subtree");
				// Undo stashes belong to the side they are on: syncing them would
				// copy one side's replaced files to the other, or delete them.
				if entry.entry_kind() == entry::EntryKind::Directory
					&& crate::ops::files::journal::is_stash_name(&entry.name)
				{
					continue;
				}
				let name = match &entry.extension {
					Some(extension) if !extension.is_empty() => {
						format!("{}.{}", entry.name, extension)
					}
					_ => entry.name.clone(),
				};
				let relative_path = relative_parent.join(&name);
				let full = crate::domain::addressing::join_entry_path(&absolute_parent, &name);
				if entry.entry_kind() == entry::EntryKind::Directory {
					pending.push((entry.id, relative_path.clone(), full.clone()));
				}
				results.push(EntryWithPath {
					entry,
					relative_path,
					full_path: PathBuf::from(full),
				});
			}
		}
		Ok(results)
	}

	/// Build map of relative path -> entry with path
	fn build_path_map(&self, entries: &[EntryWithPath]) -> HashMap<PathBuf, EntryWithPath> {
		entries
			.iter()
			.map(|e| (e.relative_path.clone(), e.clone()))
			.collect()
	}

	/// Resolve mirror mode: source -> target (one-way).
	///
	/// - A file missing from the target, or whose content differs, is copied.
	/// - A folder missing from the target is copied whole, so nothing below it
	///   is listed again; a folder on both sides is not copied, only compared
	///   item by item.
	/// - An item only in the target is deleted, again only the topmost one.
	/// - A file on one side and a folder on the other is a conflict: mirror does
	///   not delete a folder to write a file, so the path and everything below
	///   it are left as they are.
	///
	/// Both lists are sorted by path, so a plan reads the same every time.
	fn resolve_mirror(
		&self,
		source_map: &HashMap<PathBuf, EntryWithPath>,
		target_map: &HashMap<PathBuf, EntryWithPath>,
	) -> SyncOperations {
		let mut operations = SyncOperations::default();
		let is_dir =
			|entry: &EntryWithPath| entry.entry.entry_kind() == entry::EntryKind::Directory;

		let mut to_copy = Vec::new();
		for (path, source) in source_map {
			match target_map.get(path) {
				None => to_copy.push(source.clone()),
				Some(target) => match (is_dir(source), is_dir(target)) {
					(true, true) => {}
					(false, false) => {
						if self.content_differs(&source.entry, &target.entry) {
							to_copy.push(source.clone());
						}
					}
					_ => operations.conflicts.push(SyncConflict {
						relative_path: path.clone(),
						source_entry: source.entry.clone(),
						target_entry: target.entry.clone(),
						conflict_type: ConflictType::TypeMismatch,
					}),
				},
			}
		}

		// Nothing inside a conflicting path is touched either.
		let conflicts: HashSet<&PathBuf> = operations
			.conflicts
			.iter()
			.map(|conflict| &conflict.relative_path)
			.collect();
		let to_delete: Vec<EntryWithPath> = target_map
			.iter()
			.filter(|(path, _)| !source_map.contains_key(*path))
			.filter(|(path, _)| {
				!path
					.ancestors()
					.skip(1)
					.any(|a| conflicts.contains(&a.to_path_buf()))
			})
			.map(|(_, target)| target.clone())
			.collect();

		operations.source_to_target.to_copy = topmost(to_copy, is_dir);
		operations.source_to_target.to_delete = topmost(to_delete, is_dir);
		operations
			.conflicts
			.sort_by(|a, b| a.relative_path.cmp(&b.relative_path));
		operations
	}

	/// Resolve bidirectional mode with conflict detection
	async fn resolve_bidirectional(
		&self,
		source_map: &HashMap<PathBuf, EntryWithPath>,
		target_map: &HashMap<PathBuf, EntryWithPath>,
		conduit: &sync_conduit::Model,
	) -> Result<SyncOperations> {
		let mut operations = SyncOperations::default();
		operations.target_to_source = Some(DirectionalOps::default());

		// Get last sync generation for change detection
		let last_gen = self.get_last_completed_generation(conduit.id).await?;

		// Detect changes since last sync
		let source_changes = self.detect_changes(source_map, last_gen.as_ref());
		let target_changes = self.detect_changes(target_map, last_gen.as_ref());

		// Check each file in both locations
		let all_paths: HashSet<_> = source_map
			.keys()
			.chain(target_map.keys())
			.cloned()
			.collect();

		for path in all_paths {
			let in_source = source_map.get(&path);
			let in_target = target_map.get(&path);

			match (in_source, in_target) {
				(Some(source_entry_with_path), Some(target_entry_with_path)) => {
					// File in both locations
					let source_changed = source_changes.contains(&path);
					let target_changed = target_changes.contains(&path);

					if source_changed && target_changed {
						// Conflict: both modified
						operations.conflicts.push(SyncConflict {
							relative_path: path.clone(),
							source_entry: source_entry_with_path.entry.clone(),
							target_entry: target_entry_with_path.entry.clone(),
							conflict_type: ConflictType::BothModified,
						});
					} else if source_changed {
						// Source changed, target unchanged -> copy to target
						operations
							.source_to_target
							.to_copy
							.push(source_entry_with_path.clone());
					} else if target_changed {
						// Target changed, source unchanged -> copy to source
						if let Some(ref mut target_to_source) = operations.target_to_source {
							target_to_source
								.to_copy
								.push(target_entry_with_path.clone());
						}
					}
				}
				(Some(source_entry_with_path), None) => {
					// Only in source -> copy to target
					operations
						.source_to_target
						.to_copy
						.push(source_entry_with_path.clone());
				}
				(None, Some(target_entry_with_path)) => {
					// Only in target -> copy to source
					if let Some(ref mut target_to_source) = operations.target_to_source {
						target_to_source
							.to_copy
							.push(target_entry_with_path.clone());
					}
				}
				(None, None) => unreachable!(),
			}
		}

		Ok(operations)
	}

	fn content_differs(&self, entry1: &entry::Model, entry2: &entry::Model) -> bool {
		// Compare content identity
		match (entry1.content_id, entry2.content_id) {
			(Some(c1), Some(c2)) => c1 != c2,
			// If either doesn't have content_id, compare by size and modified time
			_ => entry1.size != entry2.size || entry1.modified_at != entry2.modified_at,
		}
	}

	fn detect_changes(
		&self,
		entries: &HashMap<PathBuf, EntryWithPath>,
		last_gen: Option<&sync_generation::Model>,
	) -> HashSet<PathBuf> {
		let mut changed = HashSet::new();

		if let Some(gen) = last_gen {
			let last_sync_time = gen.completed_at.unwrap_or(gen.started_at);
			for (path, entry_with_path) in entries {
				// Check if entry was modified after last sync
				if let Some(indexed_at) = entry_with_path.entry.indexed_at {
					if indexed_at > last_sync_time {
						changed.insert(path.clone());
					}
				}
			}
		} else {
			// No previous sync - all files are "changes"
			changed.extend(entries.keys().cloned());
		}

		changed
	}

	async fn get_last_completed_generation(
		&self,
		conduit_id: i32,
	) -> Result<Option<sync_generation::Model>> {
		Ok(sync_generation::Entity::find()
			.filter(sync_generation::Column::ConduitId.eq(conduit_id))
			.filter(sync_generation::Column::CompletedAt.is_not_null())
			.order_by_desc(sync_generation::Column::Generation)
			.one(&*self.db)
			.await?)
	}
}

/// Keeps only the entries no listed folder already contains, sorted by path.
///
/// Copying or deleting a folder covers everything below it, so listing its
/// children too would copy them twice or delete them after they are gone.
fn topmost(
	mut entries: Vec<EntryWithPath>,
	is_dir: impl Fn(&EntryWithPath) -> bool,
) -> Vec<EntryWithPath> {
	entries.sort_by(|a, b| a.relative_path.cmp(&b.relative_path));
	let folders: HashSet<PathBuf> = entries
		.iter()
		.filter(|entry| is_dir(entry))
		.map(|entry| entry.relative_path.clone())
		.collect();
	entries
		.into_iter()
		.filter(|entry| {
			!entry
				.relative_path
				.ancestors()
				.skip(1)
				.any(|ancestor| folders.contains(ancestor))
		})
		.collect()
}

#[cfg(test)]
mod tests {
	use super::*;

	fn conduit(use_index_rules: bool) -> sync_conduit::Model {
		let now = crate::timestamp::Timestamp::now();
		sync_conduit::Model {
			id: 1,
			uuid: Uuid::new_v4(),
			source_entry_id: 1,
			target_entry_id: 2,
			sync_mode: "mirror".into(),
			enabled: true,
			schedule: "manual".into(),
			use_index_rules,
			index_mode_override: None,
			parallel_transfers: 1,
			bandwidth_limit_mbps: None,
			last_sync_completed_at: None,
			sync_generation: 0,
			last_sync_error: None,
			total_syncs: 0,
			files_synced: 0,
			bytes_transferred: 0,
			created_at: now,
			updated_at: now,
		}
	}

	#[test]
	fn conduit_without_index_rules_requests_complete_scan() {
		let path = Path::new("/sync/source");
		let config = SyncResolver::coverage_scan_config(&conduit(false), path)
			.expect("complete scan requested");

		assert!(config.is_ephemeral());
		assert_eq!(config.scope, IndexScope::Recursive);
		assert!(!config.rule_toggles.no_dev_dirs && !config.rule_toggles.gitignore);
		assert_eq!(config.path.as_local_path(), Some(path));

		assert!(SyncResolver::coverage_scan_config(&conduit(true), path).is_none());
	}

	fn item(path: &str, dir: bool, size: i64, content: Option<i32>) -> (PathBuf, EntryWithPath) {
		let now = crate::timestamp::Timestamp::from_timestamp(1_800_000_000, 0).unwrap();
		let relative = PathBuf::from(path);
		let entry = entry::Model {
			id: 0,
			uuid: Some(Uuid::new_v4()),
			name: relative.file_name().unwrap().to_string_lossy().into_owned(),
			kind: i32::from(dir),
			extension: None,
			metadata_id: None,
			content_id: content,
			size,
			aggregate_size: size,
			child_count: 0,
			file_count: 0,
			created_at: now,
			modified_at: now,
			accessed_at: None,
			indexed_at: Some(now),
			permissions: None,
			inode: None,
			parent_id: None,
			volume_id: None,
		};
		let full_path = Path::new("/root").join(&relative);
		(
			relative.clone(),
			EntryWithPath {
				entry,
				relative_path: relative,
				full_path,
			},
		)
	}

	fn paths(entries: &[EntryWithPath]) -> Vec<&str> {
		entries
			.iter()
			.map(|entry| entry.relative_path.to_str().unwrap())
			.collect()
	}

	fn resolver() -> SyncResolver {
		SyncResolver::new(Arc::new(DatabaseConnection::default()))
	}

	#[test]
	fn mirror_copies_new_and_changed_files_and_deletes_extra_ones() {
		let source = HashMap::from([
			item("same.txt", false, 10, Some(1)),
			item("changed.txt", false, 10, Some(2)),
			item("new.txt", false, 5, None),
			item("docs", true, 0, None),
			item("docs/a.md", false, 3, Some(3)),
		]);
		let target = HashMap::from([
			item("same.txt", false, 10, Some(1)),
			item("changed.txt", false, 10, Some(9)),
			item("docs", true, 0, None),
			item("docs/a.md", false, 3, Some(3)),
			item("docs/old.md", false, 3, Some(4)),
			item("stale.txt", false, 1, None),
		]);

		let ops = resolver().resolve_mirror(&source, &target);

		assert_eq!(
			paths(&ops.source_to_target.to_copy),
			["changed.txt", "new.txt"]
		);
		assert_eq!(
			paths(&ops.source_to_target.to_delete),
			["docs/old.md", "stale.txt"]
		);
		assert!(ops.conflicts.is_empty());
		assert!(ops.target_to_source.is_none());
	}

	#[test]
	fn mirror_copies_and_deletes_only_the_topmost_folder() {
		let source = HashMap::from([
			item("photos", true, 0, None),
			item("photos/2026", true, 0, None),
			item("photos/2026/a.jpg", false, 7, None),
			item("photos/b.jpg", false, 8, None),
		]);
		let target = HashMap::from([
			item("archive", true, 0, None),
			item("archive/x.zip", false, 9, None),
			item("archive/deep", true, 0, None),
			item("archive/deep/y.zip", false, 9, None),
		]);

		let ops = resolver().resolve_mirror(&source, &target);

		assert_eq!(paths(&ops.source_to_target.to_copy), ["photos"]);
		assert_eq!(paths(&ops.source_to_target.to_delete), ["archive"]);
	}

	#[test]
	fn mirror_leaves_a_file_and_a_folder_with_the_same_path_as_a_conflict() {
		let source = HashMap::from([item("notes", false, 4, None)]);
		let target = HashMap::from([
			item("notes", true, 0, None),
			item("notes/x.txt", false, 1, None),
		]);

		let ops = resolver().resolve_mirror(&source, &target);

		assert!(ops.source_to_target.to_copy.is_empty());
		assert!(ops.source_to_target.to_delete.is_empty());
		assert_eq!(ops.conflicts.len(), 1);
		assert!(matches!(
			ops.conflicts[0].conflict_type,
			ConflictType::TypeMismatch
		));
	}

	#[test]
	fn mirror_compares_size_and_date_when_content_is_unknown() {
		let source = HashMap::from([
			item("a.bin", false, 10, None),
			item("b.bin", false, 10, None),
		]);
		let target = HashMap::from([
			item("a.bin", false, 10, None),
			item("b.bin", false, 11, None),
		]);

		let ops = resolver().resolve_mirror(&source, &target);

		assert_eq!(paths(&ops.source_to_target.to_copy), ["b.bin"]);
	}

	fn sorted(entries: &[EntryWithPath]) -> Vec<&str> {
		let mut names = paths(entries);
		names.sort();
		names
	}

	#[tokio::test]
	async fn first_bidirectional_sync_copies_each_side_and_flags_files_on_both() {
		let dir = tempfile::tempdir().unwrap();
		let db = crate::infra::db::Database::create(&dir.path().join("library.db"))
			.await
			.unwrap();
		db.migrate().await.unwrap();
		let resolver = SyncResolver::new(Arc::new(db.conn().clone()));
		let mut both = conduit(true);
		both.sync_mode = "bidirectional".into();

		let source = HashMap::from([
			item("shared.txt", false, 1, Some(1)),
			item("only-source.txt", false, 2, None),
		]);
		let target = HashMap::from([
			item("shared.txt", false, 1, Some(2)),
			item("only-target.txt", false, 3, None),
		]);

		// Without an earlier generation every file counts as changed.
		let ops = resolver
			.resolve_bidirectional(&source, &target, &both)
			.await
			.unwrap();
		assert_eq!(sorted(&ops.source_to_target.to_copy), ["only-source.txt"]);
		let back = ops.target_to_source.expect("bidirectional syncs both ways");
		assert_eq!(sorted(&back.to_copy), ["only-target.txt"]);
		assert!(back.to_delete.is_empty());
		assert_eq!(ops.conflicts.len(), 1);
		assert_eq!(ops.conflicts[0].relative_path, PathBuf::from("shared.txt"));
		assert!(matches!(
			ops.conflicts[0].conflict_type,
			ConflictType::BothModified
		));
	}

	#[test]
	fn changes_are_entries_indexed_after_the_last_generation() {
		let resolver = resolver();
		let (fresh_path, mut fresh) = item("fresh.txt", false, 1, None);
		let (old_path, mut old) = item("old.txt", false, 1, None);
		let (unknown_path, mut unknown) = item("unknown.txt", false, 1, None);
		let synced_at = crate::timestamp::Timestamp::from_timestamp(1_800_000_000, 0).unwrap();
		fresh.entry.indexed_at = Some(synced_at + ::time::Duration::seconds(10));
		old.entry.indexed_at = Some(synced_at - ::time::Duration::seconds(10));
		unknown.entry.indexed_at = None;
		let entries = HashMap::from([
			(fresh_path.clone(), fresh),
			(old_path.clone(), old),
			(unknown_path.clone(), unknown),
		]);

		let generation = |completed_at| sync_generation::Model {
			id: 1,
			conduit_id: 1,
			generation: 3,
			started_at: synced_at - ::time::Duration::hours(1),
			completed_at,
			files_copied: 0,
			files_deleted: 0,
			conflicts_resolved: 0,
			bytes_transferred: 0,
			errors_encountered: 0,
			verified_at: None,
			verification_status: "unverified".to_string(),
		};

		let completed = generation(Some(synced_at));
		assert_eq!(
			resolver.detect_changes(&entries, Some(&completed)),
			HashSet::from([fresh_path.clone()])
		);
		// A generation that never completed counts from when it started.
		let running = generation(None);
		assert_eq!(
			resolver.detect_changes(&entries, Some(&running)),
			HashSet::from([fresh_path, old_path])
		);
		assert_eq!(resolver.detect_changes(&entries, None).len(), 3);
	}

	#[test]
	fn each_conflict_strategy_picks_its_side() {
		use crate::service::file_sync::conflict::{
			ConflictResolution, ConflictResolver, ConflictStrategy,
		};

		let conflict = |source_secs: i64, target_secs: i64| {
			let (_, mut source) = item("doc.txt", false, 1, Some(1));
			let (_, mut target) = item("doc.txt", false, 1, Some(2));
			source.entry.modified_at =
				crate::timestamp::Timestamp::from_timestamp(source_secs, 0).unwrap();
			target.entry.modified_at =
				crate::timestamp::Timestamp::from_timestamp(target_secs, 0).unwrap();
			SyncConflict {
				relative_path: PathBuf::from("doc.txt"),
				source_entry: source.entry,
				target_entry: target.entry,
				conflict_type: ConflictType::BothModified,
			}
		};

		assert!(matches!(
			ConflictStrategy::default(),
			ConflictStrategy::NewestWins
		));
		let newest = ConflictResolver::new(ConflictStrategy::NewestWins);
		assert!(matches!(
			newest.resolve(conflict(20, 10)),
			ConflictResolution::UseSource
		));
		assert!(matches!(
			newest.resolve(conflict(10, 20)),
			ConflictResolution::UseTarget
		));
		// A tie keeps the target.
		assert!(matches!(
			newest.resolve(conflict(10, 10)),
			ConflictResolution::UseTarget
		));
		assert!(matches!(
			ConflictResolver::new(ConflictStrategy::SourceWins).resolve(conflict(1, 2)),
			ConflictResolution::UseSource
		));
		assert!(matches!(
			ConflictResolver::new(ConflictStrategy::TargetWins).resolve(conflict(2, 1)),
			ConflictResolution::UseTarget
		));
		match ConflictResolver::new(ConflictStrategy::CreateConflictFile).resolve(conflict(2, 1)) {
			ConflictResolution::CreateConflictCopy {
				original,
				conflicted,
			} => {
				assert_eq!(original.content_id, Some(2));
				assert_eq!(conflicted.content_id, Some(1));
			}
			other => panic!("expected a conflict copy, got {other:?}"),
		}
		match ConflictResolver::new(ConflictStrategy::PromptUser).resolve(conflict(2, 1)) {
			ConflictResolution::PromptUser(conflict) => {
				assert_eq!(conflict.relative_path, PathBuf::from("doc.txt"))
			}
			other => panic!("expected a prompt, got {other:?}"),
		}
	}
}
