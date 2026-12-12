//! # Offline discovery
//!
//! Directory timestamps describe immediate children. A cold subtree still needs
//! independent checks for nested changes and writes to existing files.

use std::{
	collections::HashMap,
	path::{Path, PathBuf},
	time::SystemTime,
};

use chrono::{DateTime, Utc};
use sea_orm::{DatabaseConnection, DbBackend, FromQueryResult, Statement};
use uuid::Uuid;

use crate::{infra::job::prelude::JobError, ops::indexing::state::IndexerState};

#[derive(FromQueryResult)]
struct Child {
	path: String,
	parent_modified: DateTime<Utc>,
	name: String,
	extension: Option<String>,
	kind: i32,
	size: i64,
	modified_at: DateTime<Utc>,
	inode: Option<i64>,
}

#[derive(Default)]
pub(super) struct Snapshot(HashMap<PathBuf, Vec<Child>>);

impl Snapshot {
	pub(super) async fn load(db: &DatabaseConnection, id: Uuid) -> Result<Self, sea_orm::DbErr> {
		let rows = Child::find_by_statement(Statement::from_sql_and_values(
			DbBackend::Sqlite,
			"SELECT dp.path, p.modified_at AS parent_modified, e.name, e.extension,
			 e.kind, e.size, e.modified_at, e.inode FROM locations l
			 JOIN entry_closure c ON c.ancestor_id = l.entry_id
			 JOIN directory_paths dp ON dp.entry_id = c.descendant_id
			 JOIN entries p ON p.id = dp.entry_id JOIN entries e ON e.parent_id = p.id
			 WHERE l.uuid = ?",
			[id.into()],
		))
		.all(db)
		.await?;
		let mut snapshot = Self::default();
		for mut row in rows {
			snapshot
				.0
				.entry(PathBuf::from(std::mem::take(&mut row.path)))
				.or_default()
				.push(row);
		}
		Ok(snapshot)
	}
}

pub(super) struct Scan {
	cache: Snapshot,
	pub scanned: i64,
	pub pruned: i64,
}

impl Scan {
	pub(super) fn new(cache: Snapshot) -> Self {
		Self {
			cache,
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
		let Some(children) = self.cache.0.remove(path) else {
			return Ok(false);
		};
		let dir = path.to_owned();
		let Some(verified) = tokio::task::spawn_blocking(move || verify(&dir, children))
			.await
			.map_err(|e| JobError::execution(e.to_string()))?
		else {
			return Ok(false);
		};
		for (child, kind, size) in verified {
			if kind == 1 {
				state.dirs_to_walk.push_back(child);
				state.stats.dirs += 1;
			} else {
				state.seen_paths.insert(child);
				state.stats.files += 1;
				state.stats.bytes += size;
			}
		}
		self.scanned -= 1;
		self.pruned += 1;
		Ok(true)
	}
}

fn verify(dir: &Path, children: Vec<Child>) -> Option<Vec<(PathBuf, i32, u64)>> {
	let stamp = SystemTime::from(children.first()?.parent_modified);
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
	let mut verified = Vec::with_capacity(children.len());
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
		if metadata.modified().ok()? != SystemTime::from(child.modified_at) {
			return None;
		}
		match child.kind {
			0 if metadata.is_file() && metadata.len() == child.size as u64 => (),
			1 if metadata.is_dir() => (),
			_ => return None,
		}
		verified.push((path, child.kind, metadata.len()));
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

	#[test]
	fn matching_directory_times_do_not_hide_new_names_or_in_place_writes() {
		let dir = tempfile::tempdir().unwrap();
		let file = dir.path().join("same.txt");
		std::fs::write(&file, "abc").unwrap();
		let stamp = dir.path().metadata().unwrap().modified().unwrap();
		let modified = file.metadata().unwrap().modified().unwrap();
		let rows = || {
			vec![Child {
				path: dir.path().display().to_string(),
				parent_modified: stamp.into(),
				name: "same".into(),
				extension: Some("txt".into()),
				kind: 0,
				size: 3,
				modified_at: modified.into(),
				inode: None,
			}]
		};
		assert!(verify(dir.path(), rows()).is_some());
		assert!(verify(dir.path(), Vec::new()).is_none());
		std::fs::write(&file, "xyz").unwrap();
		std::fs::File::options()
			.write(true)
			.open(&file)
			.unwrap()
			.set_modified(modified + std::time::Duration::from_millis(20))
			.unwrap();
		assert!(verify(dir.path(), rows()).is_none());
		std::fs::File::options()
			.write(true)
			.open(&file)
			.unwrap()
			.set_modified(modified)
			.unwrap();
		std::fs::write(dir.path().join("new.txt"), "new").unwrap();
		assert!(verify(dir.path(), rows()).is_none());
	}
}
