//! Change detector for batch indexing scans.
//!
//! The `ChangeDetector` compares database state against filesystem state
//! during indexer job scans. It identifies:
//! - New files/directories (not in database)
//! - Modified entries (size or mtime changed)
//! - Moved entries (same inode, different path)
//! - Deleted entries (in database but not on disk)

use super::{
	identity::{is_same_file, is_same_folder},
	types::Change,
};
use crate::infra::job::prelude::JobContext;
use crate::location::nesting::Boundaries;
use crate::ops::indexing::{
	database_storage::DatabaseStorage,
	state::{DirEntry, EntryKind},
};
use crate::timestamp::Timestamp;
use sea_orm::{ConnectionTrait, DatabaseConnection, DbBackend, DbErr, Statement};
use std::{
	collections::{HashMap, HashSet},
	path::{Path, PathBuf},
	time::SystemTime,
};
use uuid::Uuid;

/// Tracks changes between database state and filesystem during batch scans.
///
/// Used by the indexer job to efficiently detect what needs to be created,
/// updated, moved, or deleted. Loads existing entries from the database,
/// then compares against filesystem walks.
pub struct ChangeDetector {
	/// Maps paths to their database entries
	path_to_entry: HashMap<PathBuf, DatabaseEntry>,

	/// Maps inodes to paths (for detecting moves)
	inode_to_path: HashMap<u64, PathBuf>,

	/// Precision for timestamp comparison (some filesystems have lower precision)
	timestamp_precision_ms: i64,

	/// Cache for file existence checks to avoid repeated filesystem calls
	existence_cache: HashMap<PathBuf, bool>,

	/// Entry IDs that have been processed (moved, modified, etc.) and should not be deleted
	processed_entry_ids: std::collections::HashSet<i32>,
}

#[derive(Debug, Clone)]
struct DatabaseEntry {
	id: i32,
	path: PathBuf,
	/// What is at the path now. A path that is gone counts as a file.
	kind: EntryKind,
	/// What was indexed there.
	indexed_kind: EntryKind,
	size: u64,
	modified: Option<SystemTime>,
	inode: Option<u64>,
	/// The birth time, or the time of the last change where the system had none.
	created: Timestamp,
	/// When the entry was written.
	indexed: Option<Timestamp>,
}

/// All entries below a folder.
const BELOW: &str = "entry_closure c JOIN entries e ON e.id = c.descendant_id";
/// Those with one of the inodes in `?2`. CROSS JOIN keeps this order: a few inodes lead to their
/// entries through `idx_entries_inode`, whatever SQLite knows about the tables.
const WITH_INODES: &str = "json_each(?2) wanted CROSS JOIN entries e ON e.inode = wanted.value
	CROSS JOIN entry_closure c ON c.descendant_id = e.id";

impl DatabaseEntry {
	fn query(source: &str, values: Vec<sea_orm::Value>) -> Statement {
		Statement::from_sql_and_values(
			DbBackend::Sqlite,
			format!(
				"SELECT e.id, e.kind, e.size, e.inode, e.modified_at, e.created_at, e.indexed_at,
				  e.name, e.extension, own.path AS own_path, above.path AS folder
				 FROM {source}
				 LEFT JOIN directory_paths own ON own.entry_id = e.id
				 LEFT JOIN directory_paths above ON above.entry_id = e.parent_id
				 WHERE c.ancestor_id = ?1 AND c.depth > 0"
			),
			values,
		)
	}

	/// The entries below the folder `?1` that `source` leads to.
	async fn load(
		db: &DatabaseConnection,
		source: &str,
		values: Vec<sea_orm::Value>,
	) -> Result<Vec<Self>, DbErr> {
		let rows = db.query_all_raw(Self::query(source, values)).await?;
		let mut entries = Vec::with_capacity(rows.len());
		for row in rows {
			let own: Option<String> = row.try_get("", "own_path")?;
			let folder: Option<String> = row.try_get("", "folder")?;
			let mut name: String = row.try_get("", "name")?;
			if let Some(extension) = row.try_get::<Option<String>>("", "extension")? {
				name = format!("{name}.{extension}");
			}
			let above = folder.map(|folder| Path::new(&folder).join(name));
			let Some(path) = own.map(PathBuf::from).or(above) else {
				continue;
			};
			let kind = match row.try_get::<i32>("", "kind")? {
				0 => EntryKind::File,
				1 => EntryKind::Directory,
				_ => EntryKind::Symlink,
			};
			entries.push(Self {
				id: row.try_get("", "id")?,
				path,
				kind,
				indexed_kind: kind,
				size: row.try_get::<i64>("", "size")? as u64,
				inode: row
					.try_get::<Option<i64>>("", "inode")?
					.map(|inode| inode as u64),
				modified: Some(row.try_get::<Timestamp>("", "modified_at")?.into()),
				created: row.try_get("", "created_at")?,
				indexed: row.try_get("", "indexed_at")?,
			});
		}
		Ok(entries)
	}
}

/// Which of the entries are what was found with their inode at another path. See [`super::identity`].
fn same_ones<'a>(pairs: impl Iterator<Item = (&'a DatabaseEntry, &'a DirEntry)>) -> HashSet<i32> {
	let pairs: Vec<_> = pairs
		.filter(|(stored, found)| stored.indexed_kind == found.kind)
		.collect();
	let is_unchanged = |stored: &DatabaseEntry, found: &DirEntry| {
		stored.size == found.size
			&& stored.modified.map(Timestamp::from) == found.modified.map(Timestamp::from)
	};
	let folders_with_known_files: HashSet<(&Path, &Path)> = pairs
		.iter()
		.filter(|(stored, found)| {
			stored.indexed_kind != EntryKind::Directory && is_unchanged(stored, found)
		})
		.filter_map(|(stored, found)| Some((stored.path.parent()?, found.path.parent()?)))
		.collect();
	pairs
		.iter()
		.filter(|(stored, found)| match stored.indexed_kind {
			EntryKind::Directory => is_same_folder(
				stored.created,
				stored.indexed,
				found.created,
				folders_with_known_files.contains(&(stored.path.as_path(), found.path.as_path())),
			),
			_ => is_same_file(stored.created, found.created, is_unchanged(stored, found)),
		})
		.map(|(stored, _)| stored.id)
		.collect()
}

impl ChangeDetector {
	/// Create a new change detector
	pub fn new() -> Self {
		Self {
			path_to_entry: HashMap::new(),
			inode_to_path: HashMap::new(),
			timestamp_precision_ms: 1, // Default to 1ms precision
			existence_cache: HashMap::new(),
			processed_entry_ids: std::collections::HashSet::new(),
		}
	}

	/// Load existing entries from database for a location, scoped to indexing path
	pub async fn load_existing_entries(
		&mut self,
		ctx: &JobContext<'_>,
		location_id: i32,
		indexing_path: &Path,
	) -> Result<(), crate::infra::job::prelude::JobError> {
		use crate::infra::db::entities;
		use crate::infra::job::prelude::JobError;
		use crate::ops::indexing::change_detection::DatabaseAdapterForJob;
		use crate::ops::indexing::persistence::IndexPersistence;
		use sea_orm::{ColumnTrait, EntityTrait, QueryFilter};

		let location_record = entities::location::Entity::find_by_id(location_id)
			.one(ctx.library_db())
			.await
			.map_err(|e| JobError::execution(format!("Failed to find location: {}", e)))?
			.ok_or_else(|| JobError::execution("Location not found".to_string()))?;

		// Create a persistent writer adapter to leverage the unified query logic
		let volume_id = location_record.volume_id.ok_or_else(|| {
			JobError::execution(
				"Location has no volume_id - volume must be detected before change detection",
			)
		})?;
		let persistence = DatabaseAdapterForJob::new(
			ctx,
			location_record.uuid,
			location_record.entry_id,
			volume_id,
		);

		// Use the scoped query method
		let existing_entries = persistence.get_existing_entries(indexing_path).await?;

		// Process the results into our internal data structures
		for (full_path, existing) in existing_entries {
			let entry_kind = if full_path.is_dir() {
				EntryKind::Directory
			} else {
				EntryKind::File
			};

			let db_entry = DatabaseEntry {
				id: existing.id,
				path: full_path.clone(),
				kind: entry_kind,
				indexed_kind: existing.kind,
				size: existing.size,
				modified: existing.modified,
				inode: existing.inode,
				created: existing.created,
				indexed: existing.indexed,
			};

			self.path_to_entry.insert(full_path.clone(), db_entry);

			if let Some(inode_val) = existing.inode {
				self.inode_to_path.insert(inode_val, full_path);
			}
		}

		ctx.log(format!(
			"Loaded {} existing entries for change detection",
			self.path_to_entry.len()
		));

		if self.path_to_entry.is_empty() {
			tracing::warn!("ChangeDetector loaded 0 entries - database may be locked or empty");
		} else {
			tracing::debug!(
				"ChangeDetector loaded {} entries successfully",
				self.path_to_entry.len()
			);
		}

		Ok(())
	}

	/// Finds the entries of what was moved into the scanned folder from elsewhere in the tree at
	/// `top`, and returns the nested locations that came along.
	///
	/// A scan of one folder loads only the entries in it. A file that was moved there looked new,
	/// and lost its UUID and its tags when the old entry was removed. What is in a moved folder
	/// is loaded at its new path, so the scan also sees which of it is gone.
	pub(crate) async fn load_moved_here(
		&mut self,
		db: &DatabaseConnection,
		location: Uuid,
		top: i32,
		found: &[DirEntry],
		is_away: impl Fn(&Path) -> bool,
	) -> Result<Boundaries, DbErr> {
		let mut brought = Boundaries::default();
		let new: HashMap<u64, &DirEntry> = found
			.iter()
			.filter(|entry| !self.path_to_entry.contains_key(&entry.path))
			.filter_map(|entry| Some((entry.inode.filter(|inode| *inode != 0)?, entry)))
			.collect();
		if new.is_empty() {
			return Ok(brought);
		}
		let inodes: Vec<i64> = new.keys().map(|inode| *inode as i64).collect();
		let mut known = DatabaseEntry::load(
			db,
			WITH_INODES,
			vec![
				top.into(),
				serde_json::to_string(&inodes).unwrap_or_default().into(),
			],
		)
		.await?;
		known.retain(|stored| !is_away(&stored.path) && !self.path_exists_cached(&stored.path));
		// A folder comes before what is in it, which it brings along.
		known.sort_by_key(|stored| stored.path.components().count());

		let place = |stored: &DatabaseEntry| new[&stored.inode.unwrap_or(0)];
		let same = same_ones(known.iter().map(|stored| (stored, place(stored))));
		let others: HashSet<i32> = known
			.iter()
			.map(|stored| stored.id)
			.filter(|id| !same.contains(id))
			.collect();

		let mut loaded = HashSet::new();
		for stored in &known {
			if !same.contains(&stored.id) || !loaded.insert(stored.id) {
				continue;
			}
			self.insert(stored, stored.path.clone(), true);
			if stored.kind != EntryKind::Directory {
				continue;
			}
			let (from, to) = (&stored.path, &place(stored).path);
			let mut nested = Boundaries::load(db, location, from).await?;
			for inside in DatabaseEntry::load(db, BELOW, vec![stored.id.into()]).await? {
				let Ok(rest) = inside.path.strip_prefix(from) else {
					continue;
				};
				if !nested.hide(&inside.path) && loaded.insert(inside.id) {
					self.insert(&inside, to.join(rest), !others.contains(&inside.id));
				}
			}
			nested.moved(from, to);
			brought.extend(nested);
		}
		Ok(brought)
	}

	/// Takes an entry for the one at `path`. `is_known` lets its inode tell that it moved.
	fn insert(&mut self, stored: &DatabaseEntry, path: PathBuf, is_known: bool) {
		if let Some(inode) = stored.inode.filter(|_| is_known) {
			self.inode_to_path.insert(inode, path.clone());
		}
		let entry = DatabaseEntry {
			path: path.clone(),
			..stored.clone()
		};
		self.path_to_entry.insert(path, entry);
	}

	/// Forgets the inodes that something new has now, because what had them is deleted.
	///
	/// A known inode at a new path otherwise means a move, and the new file or folder would get the
	/// UUID, the tags and the collections of the deleted one.
	///
	/// Run it before [`Self::load_moved_here`], which decides about the entries it adds.
	pub(crate) fn forget_reused_inodes(&mut self, found: &[DirEntry]) {
		let mut candidates: Vec<(u64, PathBuf, &DirEntry)> = found
			.iter()
			.filter(|entry| !self.path_to_entry.contains_key(&entry.path))
			.filter_map(|entry| {
				let inode = entry.inode?;
				Some((inode, self.inode_to_path.get(&inode)?.clone(), entry))
			})
			.collect();
		candidates.retain(|(_, old, _)| !self.path_exists_cached(old));
		let pairs = candidates
			.iter()
			.filter_map(|(_, old, entry)| Some((self.path_to_entry.get(old)?, *entry)));
		let same = same_ones(pairs);
		for (inode, old, entry) in &candidates {
			let known = self.path_to_entry.get(old);
			if known.is_some_and(|known| !same.contains(&known.id)) {
				tracing::debug!(inode, old = ?old, new = ?entry.path, "Inode used again");
				self.inode_to_path.remove(inode);
			}
		}
	}

	/// Leaves out what is inside nested locations: this scan did not look there,
	/// so a missing path says nothing.
	pub(crate) fn skip_nested(&mut self, nested: &crate::location::nesting::Boundaries) {
		if !nested.is_empty() {
			self.path_to_entry.retain(|path, _| !nested.hide(path));
			self.inode_to_path.retain(|_, path| !nested.hide(path));
		}
	}

	/// Check if a path represents a change.
	///
	/// Returns Some(Change) if the path is new, modified, or moved.
	/// Returns None if the path exists in database with same metadata.
	pub fn check_path(
		&mut self,
		path: &Path,
		metadata: &std::fs::Metadata,
		inode: Option<u64>,
	) -> Option<Change> {
		// Check if path exists in database
		if let Some(db_entry) = self.path_to_entry.get(path) {
			// Mark as processed so it won't be considered for deletion
			self.processed_entry_ids.insert(db_entry.id);

			// Check for modifications
			if self.is_modified(db_entry, metadata) {
				return Some(Change::Modified {
					path: path.to_path_buf(),
					entry_id: db_entry.id,
					old_modified: db_entry.modified,
					new_modified: metadata.modified().ok(),
				});
			}

			// No change for this path
			return None;
		}

		// Path not in database - check if it's a move or hard link
		if let Some(inode_val) = inode {
			if let Some(old_path) = self.inode_to_path.get(&inode_val).cloned() {
				if old_path != path {
					if let Some(db_entry) = self.path_to_entry.get(&old_path).cloned() {
						// Mark as processed so it won't be considered for deletion
						self.processed_entry_ids.insert(db_entry.id);

						// Check if the old path still exists on disk (with caching)
						if self.path_exists_cached(&old_path) {
							// Hard link: Both paths exist and point to same inode
							use tracing::debug;
							debug!(
								"Hard link detected - existing: {:?}, new: {:?}, inode: {}",
								old_path, path, inode_val
							);
							// Fall through to "New" - both entries should exist
						} else {
							// Genuine move: Old path no longer exists
							use tracing::info;
							info!(
								"Move detected - old: {:?}, new: {:?}, inode: {}",
								old_path, path, inode_val
							);
							return Some(Change::Moved {
								old_path,
								new_path: path.to_path_buf(),
								entry_id: db_entry.id,
								inode: inode_val,
							});
						}
					}
				}
			}
		}

		// New file/directory
		Some(Change::New(path.to_path_buf()))
	}

	/// The known entry at `path`, when the index has no inode for it.
	pub(crate) fn without_inode(&self, path: &Path) -> Option<i32> {
		let entry = self.path_to_entry.get(path)?;
		entry.inode.is_none().then_some(entry.id)
	}

	/// Find deleted entries (in DB but not seen during scan).
	pub fn find_deleted(&self, seen_paths: &std::collections::HashSet<PathBuf>) -> Vec<Change> {
		self.path_to_entry
			.iter()
			.filter(|(path, entry)| {
				// Exclude if path was seen during scan
				if seen_paths.contains(*path) {
					return false;
				}
				// Exclude if entry was already processed (moved, modified, etc.)
				if self.processed_entry_ids.contains(&entry.id) {
					return false;
				}
				true
			})
			.map(|(path, entry)| Change::Deleted {
				path: path.clone(),
				entry_id: entry.id,
			})
			.collect()
	}

	/// Folders below `root` that a missing disk may have left behind. They are empty and are not
	/// the ones that were indexed, although the index has something in them.
	///
	/// A folder that somebody moved or deleted and created again looks the same. It is none of these
	/// when the indexed one, or something that was in it, is at another path in `found`.
	pub(crate) fn left_behind(&self, root: &Path, found: &[DirEntry]) -> Vec<PathBuf> {
		let is_replaced = |entry: &&DatabaseEntry| {
			let Some(indexed) = entry.inode.filter(|inode| *inode != 0) else {
				return false;
			};
			let Ok(metadata) = entry.path.symlink_metadata() else {
				return false;
			};
			let now = DatabaseStorage::get_inode(&entry.path, &metadata);
			metadata.is_dir()
				&& now.is_some_and(|now| now != indexed)
				&& std::fs::read_dir(&entry.path).is_ok_and(|mut names| names.next().is_none())
		};
		let replaced: HashSet<&Path> = self
			.path_to_entry
			.values()
			.filter(|entry| entry.kind == EntryKind::Directory && entry.path != root)
			.filter(is_replaced)
			.map(|entry| entry.path.as_path())
			.collect();
		if replaced.is_empty() {
			return Vec::new();
		}

		// Each replaced folder with its own entry and those below it.
		let mut indexed: Vec<(&Path, &DatabaseEntry)> = Vec::new();
		for entry in self.path_to_entry.values() {
			let folder = entry.path.ancestors().find(|path| replaced.contains(path));
			indexed.extend(folder.map(|folder| (folder, entry)));
		}
		let mut places: HashMap<u64, Vec<&DirEntry>> = HashMap::new();
		for entry in found {
			if let Some(inode) = entry.inode.filter(|inode| *inode != 0) {
				places.entry(inode).or_default().push(entry);
			}
		}
		let elsewhere = same_ones(indexed.iter().flat_map(|(_, entry)| {
			let places = entry.inode.and_then(|inode| places.get(&inode));
			let places = places.into_iter().flatten();
			places
				.filter(|place| place.path != entry.path)
				.map(|place| (*entry, *place))
		}));

		let moved: HashSet<&Path> = indexed
			.iter()
			.filter(|(_, entry)| elsewhere.contains(&entry.id))
			.map(|(folder, _)| *folder)
			.collect();
		let mut left_behind: Vec<_> = indexed
			.iter()
			.filter(|(folder, entry)| entry.path != *folder && !moved.contains(folder))
			.map(|(folder, _)| folder.to_path_buf())
			.collect();
		left_behind.sort();
		left_behind.dedup();
		left_behind
	}

	/// Stops the matching entries from being recognized as the old name of a moved file.
	///
	/// A disk that is away makes its files look moved: their paths are missing, and another
	/// filesystem can hand their inode numbers to unrelated new files.
	pub(crate) fn never_moved(&mut self, matches: impl Fn(&Path) -> bool) {
		self.inode_to_path.retain(|_, path| !matches(path));
	}

	/// Check if an entry has been modified
	fn is_modified(&self, db_entry: &DatabaseEntry, metadata: &std::fs::Metadata) -> bool {
		// Check size first (fast)
		if db_entry.size != metadata.len() {
			return true;
		}

		// Check modification time
		if let (Some(db_modified), Ok(fs_modified)) = (db_entry.modified, metadata.modified()) {
			if self.timestamp_precision_ms == 0 {
				return db_modified != fs_modified;
			}
			let db_time = db_modified
				.duration_since(SystemTime::UNIX_EPOCH)
				.unwrap_or_default()
				.as_millis() as i64;
			let fs_time = fs_modified
				.duration_since(SystemTime::UNIX_EPOCH)
				.unwrap_or_default()
				.as_millis() as i64;

			if (db_time - fs_time).abs() > self.timestamp_precision_ms {
				return true;
			}
		}

		false
	}

	/// A reused directory never passes through the insertion path that normally caches its ID.
	pub(crate) fn directory_ids(&self) -> impl Iterator<Item = (PathBuf, i32)> + '_ {
		self.path_to_entry
			.values()
			.filter(|entry| entry.kind == EntryKind::Directory)
			.map(|entry| (entry.path.clone(), entry.id))
	}

	/// Set timestamp precision for comparison (in milliseconds)
	pub fn set_timestamp_precision(&mut self, precision_ms: i64) {
		self.timestamp_precision_ms = precision_ms;
	}

	/// Get the number of tracked entries
	pub fn entry_count(&self) -> usize {
		self.path_to_entry.len()
	}

	/// Check if a path exists with caching to reduce filesystem calls.
	/// A path that cannot be read counts as existing: it is not known to be gone.
	fn path_exists_cached(&mut self, path: &Path) -> bool {
		if let Some(&cached_result) = self.existence_cache.get(path) {
			return cached_result;
		}

		let exists = !path
			.symlink_metadata()
			.is_err_and(|error| super::handler::is_missing(&error));
		self.existence_cache.insert(path.to_path_buf(), exists);
		exists
	}
}

impl Default for ChangeDetector {
	fn default() -> Self {
		Self::new()
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn test_new_file_detection() {
		let mut detector = ChangeDetector::new();
		let new_path = PathBuf::from("/test/new_file.txt");

		// Create a temporary file for testing
		let temp_dir = tempfile::tempdir().unwrap();
		let test_file = temp_dir.path().join("test.txt");
		std::fs::write(&test_file, "test content").unwrap();
		let metadata = std::fs::metadata(&test_file).unwrap();

		let result = detector.check_path(&new_path, &metadata, None);
		match result {
			Some(Change::New(path)) => assert_eq!(path, new_path),
			_ => panic!("Expected new file detection"),
		}
	}

	/// Every new file and folder asks for its inode, in a library of any size. The plan must not
	/// depend on whether somebody ran ANALYZE.
	#[tokio::test]
	async fn an_inode_leads_to_its_entries_through_the_index() {
		use sea_orm::{ColumnTrait, EntityTrait, QueryFilter, QueryTrait};

		let dir = tempfile::tempdir().unwrap();
		let database = crate::infra::db::Database::create(&dir.path().join("library.db"))
			.await
			.unwrap();
		database.migrate().await.unwrap();
		let db = database.conn();
		db.execute_unprepared(
			"WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 2000)
			 INSERT INTO entries (id, uuid, name, kind, size, aggregate_size, child_count,
			  file_count, created_at, modified_at, inode, parent_id)
			 SELECT i, randomblob(16), 'f' || i, i = 1, 1, 0, 0, 0, '2026-01-01', '2026-01-01', i,
			  CASE WHEN i > 1 THEN 1 END FROM n;
			 INSERT INTO entry_closure SELECT 1, id, id > 1 FROM entries;
			 INSERT OR IGNORE INTO entry_closure SELECT id, id, 0 FROM entries;
			 INSERT INTO directory_paths (entry_id, path) VALUES (1, '/docs');",
		)
		.await
		.unwrap();
		for analyzed in [false, true] {
			if analyzed {
				db.execute_unprepared("ANALYZE").await.unwrap();
			}
			let one = crate::infra::db::entities::entry::Entity::find()
				.filter(crate::infra::db::entities::entry::Column::Inode.eq(7i64))
				.build(DbBackend::Sqlite);
			let many = DatabaseEntry::query(WITH_INODES, vec![1.into(), "[7,8]".into()]);
			for mut query in [one, many] {
				query.sql = format!("EXPLAIN QUERY PLAN {}", query.sql);
				let plan = db.query_all_raw(query).await.unwrap();
				let plan: Vec<String> = plan
					.iter()
					.map(|row| row.try_get("", "detail").unwrap())
					.collect();
				let uses_index = plan.iter().any(|step| step.contains("idx_entries_inode"));
				let scans = plan
					.iter()
					.any(|step| step.starts_with("SCAN") && !step.starts_with("SCAN wanted"));
				assert!(uses_index && !scans, "analyzed: {analyzed}, {plan:#?}");
			}
			let found = DatabaseEntry::load(db, WITH_INODES, vec![1.into(), "[7,8,9999]".into()])
				.await
				.unwrap();
			assert_eq!(
				found.iter().map(|entry| entry.id).collect::<Vec<_>>(),
				[7, 8]
			);
		}
	}

	#[cfg(unix)]
	#[test]
	fn a_file_with_the_inode_of_an_away_disk_is_new() {
		let dir = tempfile::tempdir().unwrap();
		let new = dir.path().join("new.txt");
		std::fs::write(&new, "x").unwrap();
		let metadata = std::fs::metadata(&new).unwrap();
		let old = dir.path().join("usb/photo.txt");
		let detector = || {
			let mut detector = ChangeDetector::new();
			let entry = DatabaseEntry {
				id: 7,
				path: old.clone(),
				kind: EntryKind::File,
				indexed_kind: EntryKind::File,
				size: 1,
				modified: None,
				inode: Some(12),
				created: Timestamp::default(),
				indexed: None,
			};
			detector.path_to_entry.insert(old.clone(), entry);
			detector.inode_to_path.insert(12, old.clone());
			detector
		};

		let mut there = detector();
		assert!(matches!(
			there.check_path(&new, &metadata, Some(12)),
			Some(Change::Moved { entry_id: 7, .. })
		));
		let mut away = detector();
		away.never_moved(|path| path.starts_with(dir.path().join("usb")));
		assert!(matches!(
			away.check_path(&new, &metadata, Some(12)),
			Some(Change::New(_))
		));
	}

	#[test]
	fn test_entry_count() {
		let detector = ChangeDetector::new();
		assert_eq!(detector.entry_count(), 0);
	}
}
