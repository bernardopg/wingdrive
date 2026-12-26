//! # Offline discovery
//!
//! Directory timestamps describe immediate children. A cold subtree still needs
//! independent checks for nested changes and writes to existing files.

use std::{
	collections::HashMap,
	path::{Path, PathBuf},
	time::SystemTime,
};

use sea_orm::{
	ColumnTrait, ConnectionTrait, DatabaseConnection, DbBackend, EntityTrait, FromQueryResult,
	QueryFilter, Statement,
};
use uuid::Uuid;

use crate::{
	infra::{
		db::{begin_write, entities::entry},
		job::prelude::{JobContext, JobError},
	},
	location::nesting::Boundaries,
	ops::indexing::state::{DirEntry, EntryKind, IndexerState, Phase},
};

#[derive(FromQueryResult)]
struct Directory {
	path: String,
	parent_modified: crate::timestamp::Timestamp,
	children: String,
}

// One SQLite row per directory avoids decoding the parent path and timestamp per file.
#[derive(serde::Deserialize)]
struct Child {
	id: i32,
	name: String,
	extension: Option<String>,
	kind: i32,
	size: i64,
	modified_at: crate::timestamp::Timestamp,
	inode: Option<i64>,
}

#[derive(Default)]
pub(super) struct Snapshot(HashMap<PathBuf, Directory>);

impl Snapshot {
	pub(super) async fn load(db: &DatabaseConnection, id: Uuid) -> Result<Self, sea_orm::DbErr> {
		let rows = Directory::find_by_statement(Statement::from_sql_and_values(
			DbBackend::Sqlite,
			"SELECT dp.path, p.modified_at AS parent_modified,
			 json_group_array(json_array(e.id, e.name, e.extension, e.kind, e.size, e.modified_at, e.inode))
			 FILTER (WHERE e.id IS NOT NULL) AS children FROM locations l
			 JOIN entry_closure c ON c.ancestor_id = l.entry_id
			 JOIN directory_paths dp ON dp.entry_id = c.descendant_id
			 JOIN entries p ON p.id = dp.entry_id LEFT JOIN entries e ON e.parent_id = p.id
			 WHERE l.uuid = ? GROUP BY p.id",
			[id.into()],
		))
		.all(db)
		.await?;
		let mut snapshot = Self::default();
		for mut row in rows {
			snapshot
				.0
				.insert(PathBuf::from(std::mem::take(&mut row.path)), row);
		}
		Ok(snapshot)
	}

	// Only children of verified parents may be inspected. Bound both the number of
	// blocking tasks and the work done between indexer interruption checks.
	async fn verify_tree(
		&mut self,
		root: PathBuf,
		boundaries: &Boundaries,
	) -> Result<Verified, JobError> {
		let mut result = Verified::default();
		let mut stack = vec![root];
		let mut budget = 256;
		while !stack.is_empty() && budget > 0 {
			let count = stack.len().min(budget);
			budget -= count;
			let width = if count < 8 { 1 } else { 4 };
			let mut batches: Vec<Vec<_>> = (0..width).map(|_| Vec::new()).collect();
			for (i, dir) in stack.drain(stack.len() - count..).enumerate() {
				if let Some(row) = self.0.remove(&dir) {
					batches[i % width].push((dir, row));
				} else {
					result.dirty.push(dir);
				}
			}
			let mut tasks = tokio::task::JoinSet::new();
			for batch in batches.into_iter().filter(|batch| !batch.is_empty()) {
				tasks.spawn_blocking(move || {
					batch
						.into_iter()
						.map(|(dir, row)| {
							let children = serde_json::from_str::<Vec<Child>>(&row.children)
								.ok()
								.and_then(|children| verify(&dir, row.parent_modified, children));
							(dir, children)
						})
						.collect::<Vec<_>>()
				});
			}
			while let Some(batch) = tasks.join_next().await {
				for (dir, children) in batch.map_err(|e| JobError::execution(e.to_string()))? {
					let Some(children) = children else {
						result.dirty.push(dir);
						continue;
					};
					result.directories.push(dir);
					result.edits.extend(children.edits);
					for (path, kind, size) in children.paths {
						if boundaries.contains(&path) {
							// The scan of the nested location looks inside.
							result.nested.push(path);
						} else if kind == 1 {
							stack.push(path);
						} else {
							result.files.push(path);
							result.bytes += size;
						}
					}
				}
			}
		}
		result.dirty.extend(stack);
		Ok(result)
	}
}

#[derive(Default)]
struct Verified {
	edits: Vec<Edit>,
	directories: Vec<PathBuf>,
	dirty: Vec<PathBuf>,
	nested: Vec<PathBuf>,
	files: Vec<PathBuf>,
	bytes: u64,
}

struct Edit {
	id: i32,
	old_size: i64,
	old_modified: crate::timestamp::Timestamp,
	file: DirEntry,
}

#[derive(Default)]
struct CheckedDirectory {
	paths: Vec<(PathBuf, i32, u64)>,
	edits: Vec<Edit>,
}

pub(super) struct Scan {
	edits: Vec<Edit>,
	cache: Snapshot,
	boundaries: Boundaries,
	pub scanned: i64,
	pub pruned: i64,
}

impl Scan {
	pub(super) fn new(cache: Snapshot, boundaries: Boundaries) -> Self {
		Self {
			cache,
			boundaries,
			edits: Vec::new(),
			scanned: 0,
			pruned: 0,
		}
	}

	pub(super) async fn prune(
		&mut self,
		path: &Path,
		state: &mut IndexerState,
	) -> Result<bool, JobError> {
		self.scanned += 1;
		if !self.cache.0.contains_key(path) {
			return Ok(false);
		}
		let result = self
			.cache
			.verify_tree(path.to_owned(), &self.boundaries)
			.await?;
		if result.directories.is_empty() {
			return Ok(false);
		}
		self.edits.extend(result.edits);
		self.scanned -= 1;
		self.pruned += result.directories.len() as i64;
		state.stats.dirs +=
			(result.directories.len() - 1 + result.dirty.len() + result.nested.len()) as u64;
		state.stats.files += result.files.len() as u64;
		state.stats.bytes += result.bytes;
		// A complete, verified root never enters the deletion sweep.
		if self.scanned != 0
			|| !result.dirty.is_empty()
			|| !state.dirs_to_walk.is_empty()
			|| !self.edits.is_empty()
		{
			state.seen_paths.extend(result.directories);
			state.seen_paths.extend(result.nested);
			state.seen_paths.extend(result.files);
		}
		state.dirs_to_walk.extend(result.dirty);
		Ok(true)
	}
	pub(super) async fn finish(
		self,
		state: &mut IndexerState,
		ctx: &JobContext<'_>,
		root: &Path,
		id: Uuid,
	) -> Result<(), JobError> {
		if self.scanned == 0 && self.pruned > 0 {
			if self.edits.is_empty() {
				state.phase = Phase::Complete;
				return Ok(());
			}
			// Only an intact namespace permits updating existing files without a deletion sweep.
			// Bound writer time and the number of models retained for publication.
			if self.edits.len() <= 16_384 {
				ctx.check_interrupt().await?;
				crate::service::stale::check_root(ctx.library(), id, root)
					.await
					.map_err(|e| JobError::execution(e.to_string()))?;
				if self.apply_edits(ctx, id, root).await? {
					state
						.entries_for_content
						.extend(self.edits.into_iter().map(|edit| (edit.id, edit.file.path)));
					state.phase = Phase::ContentIdentification;
					return Ok(());
				}
			}
		}
		if !self.edits.is_empty() {
			state
				.entry_batches
				.push(self.edits.into_iter().map(|edit| edit.file).collect());
		}
		Ok(())
	}

	// Commit file metadata and ancestor totals together. A concurrent watcher write
	// invalidates the delta and sends the whole batch through normal reconciliation.
	async fn apply_edits(
		&self,
		ctx: &JobContext<'_>,
		location: Uuid,
		root: &Path,
	) -> Result<bool, JobError> {
		let db = ctx.library_db();
		let now = crate::timestamp::Timestamp::now();
		// Nine parameters per file stay under SQLite's older 999-variable limit.
		const BATCH: usize = 96;
		let mut deltas: HashMap<&Path, i64> = HashMap::new();
		let txn = begin_write(db).await?;
		for batch in self.edits.chunks(BATCH) {
			ctx.check_interrupt().await?;
			let mut values: Vec<sea_orm::Value> = Vec::with_capacity(batch.len() * 9 + 2);
			for edit in batch {
				let file = &edit.file;
				let (Some(parent), Some(name), Some(inode), Some(modified)) = (
					file.path.parent(),
					file.path.file_name(),
					file.inode,
					file.modified,
				) else {
					return Ok(false);
				};
				let ancestors = parent.ancestors().take_while(|p| p.starts_with(root));
				let depth = ancestors.clone().count();
				if depth == 0 {
					return Ok(false);
				}
				values.extend([
					sea_orm::Value::from(edit.id),
					(inode as i64).into(),
					edit.old_size.into(),
					edit.old_modified.into(),
					parent.to_string_lossy().into_owned().into(),
					name.to_string_lossy().into_owned().into(),
					(file.size as i64).into(),
					crate::timestamp::Timestamp::from(modified).into(),
					(depth as i64).into(),
				]);
				let delta = file.size as i64 - edit.old_size;
				if delta != 0 {
					for ancestor in ancestors {
						*deltas.entry(ancestor).or_default() += delta;
					}
				}
			}
			// Only placeholders are interpolated. All paths, names and metadata are bound.
			let rows = vec!["(?,?,?,?,?,?,?,?,?)"; batch.len()].join(",");
			values.extend([sea_orm::Value::from(now), location.into()]);
			// SQLite otherwise scans every file via the kind index for each batch.
			// NOT INDEXED still permits primary-key lookups by the edit's rowid.
			let update_files = format!(
			"WITH edits(eid,ino,old_size,old_time,parent,filename,bytes,mtime,levels) AS (VALUES {rows})
			 UPDATE entries AS e NOT INDEXED SET size=x.bytes,modified_at=x.mtime,indexed_at=?,content_id=NULL
			 FROM edits x JOIN directory_paths dp ON dp.path=x.parent
			 JOIN entry_closure c ON c.descendant_id=dp.entry_id
			 JOIN locations l ON l.entry_id=c.ancestor_id
			 WHERE l.uuid=? AND e.id=x.eid AND e.kind=0 AND e.parent_id=dp.entry_id
			   AND e.inode=x.ino AND e.size=x.old_size AND e.modified_at=x.old_time
			   AND e.name || CASE WHEN coalesce(e.extension,'')='' THEN '' ELSE '.' || e.extension END=x.filename
			   AND (SELECT count(*) FROM entry_closure WHERE descendant_id=e.id AND depth>0)=x.levels"
		);
			let updated = txn
				.execute_raw(Statement::from_sql_and_values(
					DbBackend::Sqlite,
					update_files,
					values,
				))
				.await?;
			if updated.rows_affected() != batch.len() as u64 {
				txn.rollback().await?;
				return Ok(false);
			}
		}
		// A shared ancestor receives the sum once, even when several siblings changed.
		let mut changes = deltas.into_iter();
		loop {
			let batch: Vec<_> = changes.by_ref().take(400).collect();
			if batch.is_empty() {
				break;
			}
			let rows = vec!["(?,?)"; batch.len()].join(",");
			let mut args = Vec::with_capacity(batch.len() * 2 + 2);
			for (path, delta) in &batch {
				args.push(sea_orm::Value::from(path.to_string_lossy().into_owned()));
				args.push((*delta).into());
			}
			args.extend([sea_orm::Value::from(now), location.into()]);
			let result = txn
				.execute_raw(Statement::from_sql_and_values(
					DbBackend::Sqlite,
					format!(
						"WITH changes(path,delta) AS (VALUES {rows})
				 UPDATE entries AS e SET aggregate_size=e.aggregate_size+x.delta,indexed_at=?
				 FROM changes x JOIN directory_paths dp ON dp.path=x.path
				 JOIN entry_closure c ON c.descendant_id=dp.entry_id
				 JOIN locations l ON l.entry_id=c.ancestor_id
				 WHERE l.uuid=? AND e.id=dp.entry_id AND e.kind=1 AND e.aggregate_size+x.delta>=0"
					),
					args,
				))
				.await?;
			if result.rows_affected() != batch.len() as u64 {
				txn.rollback().await?;
				return Ok(false);
			}
		}
		let mut updated = Vec::with_capacity(self.edits.len());
		for batch in self.edits.chunks(BATCH) {
			ctx.check_interrupt().await?;
			updated.extend(
				entry::Entity::find()
					.filter(entry::Column::Id.is_in(batch.iter().map(|edit| edit.id)))
					.all(&txn)
					.await?,
			);
		}
		txn.commit().await?;
		for batch in updated.chunks(BATCH) {
			ctx.library()
				.sync_recovered_files(batch, db)
				.await
				.map_err(|e| JobError::execution(e.to_string()))?;
		}
		Ok(true)
	}
}

fn verify(
	dir: &Path,
	parent_modified: crate::timestamp::Timestamp,
	children: Vec<Child>,
) -> Option<CheckedDirectory> {
	let stamp = SystemTime::from(parent_modified);
	let metadata = dir.symlink_metadata().ok()?;
	if !metadata.is_dir() {
		return None;
	}
	let actual = metadata.modified().ok()?;
	let delta = actual
		.duration_since(stamp)
		.unwrap_or_else(|e| e.duration());
	if delta.as_secs() >= 1 {
		return None;
	}
	// A coarse timestamp or an incomplete cache can hide newly created names.
	let mut names = std::fs::read_dir(dir)
		.ok()?
		.map(|e| e.map(|e| e.path()))
		.collect::<std::io::Result<std::collections::HashSet<_>>>()
		.ok()?;
	if names.len() != children.len() {
		return None;
	}
	let mut verified = CheckedDirectory {
		paths: Vec::with_capacity(children.len()),
		edits: Vec::new(),
	};
	for child in children {
		let name = match child.extension {
			Some(ext) if !ext.is_empty() => format!("{}.{ext}", child.name),
			_ => child.name,
		};
		let path = dir.join(name);
		if !names.remove(&path) {
			return None;
		}
		let metadata = path.symlink_metadata().ok()?;
		#[cfg(unix)]
		{
			use std::os::unix::fs::MetadataExt;
			if child.inode.is_some_and(|id| id as u64 != metadata.ino()) {
				return None;
			}
		}
		let modified = metadata.modified().ok()?;
		let same_time = modified == SystemTime::from(child.modified_at);
		match child.kind {
			0 if metadata.is_file() => {
				if !same_time || metadata.len() != child.size as u64 {
					// A hard link can change several branches. Recompute those totals together.
					#[cfg(unix)]
					{
						use std::os::unix::fs::MetadataExt;
						if metadata.nlink() != 1 || child.inode.is_none() {
							return None;
						}
						verified.edits.push(Edit {
							id: child.id,
							old_size: child.size,
							old_modified: child.modified_at,
							file: DirEntry {
								path: path.clone(),
								kind: EntryKind::File,
								size: metadata.len(),
								modified: Some(modified),
								created: metadata.created().ok(),
								inode: Some(metadata.ino()),
							},
						});
					}
					#[cfg(not(unix))]
					return None;
				}
			}
			1 if metadata.is_dir() && same_time => (),
			_ => return None,
		}
		verified.paths.push((path, child.kind, metadata.len()));
	}
	(dir.metadata().ok()?.modified().ok()? == actual).then_some(verified)
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::ops::indexing::IndexMode;

	#[test]
	fn recovery_keeps_the_configured_depth() {
		for mode in [
			IndexMode::None,
			IndexMode::Shallow,
			IndexMode::Content,
			IndexMode::Deep,
		] {
			assert!(!mode.uses_mtime_pruning());
			let recovery = IndexMode::Stale(Box::new(mode.clone()));
			assert!(recovery.uses_mtime_pruning());
			assert_eq!(recovery.inner_mode(), &mode);
			let encoded = serde_json::to_string(&recovery).unwrap();
			assert_eq!(
				serde_json::from_str::<IndexMode>(&encoded).unwrap(),
				recovery
			);
		}
	}

	#[tokio::test]
	async fn recovery_enqueues_only_uncertain_branches() {
		use crate::domain::addressing::WingPath;

		let root = tempfile::tempdir().unwrap();
		let nested = root.path().join("nested");
		std::fs::create_dir(&nested).unwrap();
		let root_time: crate::timestamp::Timestamp =
			root.path().metadata().unwrap().modified().unwrap().into();
		let nested_time: crate::timestamp::Timestamp =
			nested.metadata().unwrap().modified().unwrap().into();
		let snapshot = || {
			Snapshot(HashMap::from([
				(
					root.path().to_owned(),
					Directory {
						path: String::new(),
						parent_modified: root_time,
						children: serde_json::json!([[1, "nested", null, 1, 0, nested_time, null]])
							.to_string(),
					},
				),
				(
					nested.clone(),
					Directory {
						path: String::new(),
						parent_modified: nested_time,
						children: "[]".to_owned(),
					},
				),
			]))
		};
		let mut state = IndexerState::new(&WingPath::local(root.path()));
		state.dirs_to_walk.clear();
		let mut scan = Scan::new(snapshot(), Boundaries::default());
		assert!(scan.prune(root.path(), &mut state).await.unwrap());
		assert!(state.dirs_to_walk.is_empty());
		assert_eq!((scan.pruned, scan.scanned), (2, 0));

		// An absent directory snapshot cannot establish that the subtree is unchanged.
		let mut partial = snapshot();
		partial.0.remove(&nested);
		let mut scan = Scan::new(partial, Boundaries::default());
		assert!(scan.prune(root.path(), &mut state).await.unwrap());
		assert_eq!(
			state.dirs_to_walk.into_iter().collect::<Vec<_>>(),
			vec![nested]
		);
	}

	#[test]
	fn matching_directory_times_do_not_hide_new_names_or_in_place_writes() {
		let dir = tempfile::tempdir().unwrap();
		let file = dir.path().join("same.txt");
		std::fs::write(&file, "abc").unwrap();
		let stamp = dir.path().metadata().unwrap().modified().unwrap();
		let modified = file.metadata().unwrap().modified().unwrap();
		let rows = || {
			vec![Child {
				id: 1,
				name: "same".into(),
				extension: Some("txt".into()),
				kind: 0,
				size: 3,
				modified_at: modified.into(),
				inode: None,
			}]
		};
		assert!(verify(dir.path(), stamp.into(), rows()).is_some());
		assert!(verify(dir.path(), stamp.into(), Vec::new()).is_none());
		std::fs::write(&file, "xyz").unwrap();
		std::fs::File::options()
			.write(true)
			.open(&file)
			.unwrap()
			.set_modified(modified + std::time::Duration::from_millis(20))
			.unwrap();
		assert!(verify(dir.path(), stamp.into(), rows()).is_none());
		std::fs::File::options()
			.write(true)
			.open(&file)
			.unwrap()
			.set_modified(modified)
			.unwrap();
		std::fs::write(dir.path().join("new.txt"), "new").unwrap();
		assert!(verify(dir.path(), stamp.into(), rows()).is_none());
	}
}
