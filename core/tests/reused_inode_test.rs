//! A disk gives the inode of a deleted file or folder to the next new one (INDEX-017).
//!
//! An inode at a new path tells that something moved, so the new folder got the entry of the
//! deleted one, with its UUID, tags and collections.

#![cfg(target_os = "linux")]

mod helpers;

use std::{
	collections::BTreeMap,
	os::unix::fs::MetadataExt,
	path::Path,
	time::{Duration, Instant},
};

use anyhow::{Context, Result};
use helpers::{IndexingHarness, IndexingHarnessBuilder, LocationHandle};
use sea_orm::{ConnectionTrait, DatabaseConnection, DbBackend, EntityTrait, Statement};
use uuid::Uuid;
use wing_core::{
	domain::addressing::WingPath,
	infra::db::entities::entry,
	location,
	ops::indexing::{IndexMode, IndexerJob},
};

const LIMIT: Duration = Duration::from_secs(60);

/// The UUID of every entry by its name.
async fn uuids(db: &DatabaseConnection) -> Result<BTreeMap<String, Uuid>> {
	let entries = entry::Entity::find().all(db).await?;
	Ok(entries
		.into_iter()
		.filter_map(|entry| Some((entry.name, entry.uuid?)))
		.collect())
}

/// Scans the whole location, or only one folder in it.
async fn scan(harness: &IndexingHarness, at: &LocationHandle<'_>, folder: &str) -> Result<()> {
	// An empty name would leave a separator at the end, which no stored path has.
	let path = match folder {
		"" => at.path.clone(),
		_ => at.path.join(folder),
	};
	let path = WingPath::local(path);
	let job = IndexerJob::from_location(at.uuid, path, IndexMode::Shallow);
	let handle = harness.library.jobs().dispatch(job).await?;
	tokio::time::timeout(LIMIT, handle.wait()).await??;
	Ok(())
}

/// Birth times are stored to the second. Waits until what is created now has another one.
async fn next_second() {
	tokio::time::sleep(Duration::from_millis(1100)).await;
}

/// Gives the entry `name` the inode that the disk gave to `path`, as when it is used again. Which
/// freed inode a disk takes next is up to the disk.
async fn reuse(db: &DatabaseConnection, name: &str, path: &Path) -> Result<()> {
	let inode = path.symlink_metadata()?.ino() as i64;
	let updated = db
		.execute_raw(Statement::from_sql_and_values(
			DbBackend::Sqlite,
			"UPDATE entries SET inode = ? WHERE name = ?",
			[inode.into(), name.into()],
		))
		.await?;
	assert_eq!(updated.rows_affected(), 1, "{name}");
	Ok(())
}

async fn indexed<'a>(harness: &'a IndexingHarness) -> Result<LocationHandle<'a>> {
	let root = harness.create_test_location("root").await?;
	root.write_file("tagged/photo.jpg", "a photo").await?;
	root.write_file("letter.txt", "a letter").await?;
	root.create_dir("tagged empty").await?;
	root.create_dir("inner").await?;
	root.index("Root", location::IndexMode::Shallow).await
}

#[tokio::test]
async fn what_gets_the_inode_of_something_deleted_is_new() -> Result<()> {
	let mut wrong = Vec::new();
	for folder in ["", "inner"] {
		let harness = IndexingHarnessBuilder::new("reused_inodes")
			.disable_watcher()
			.build()
			.await?;
		let handle = indexed(&harness).await?;
		let db = harness.library.db().conn();
		let before = uuids(db).await?;
		next_second().await;

		std::fs::remove_dir_all(handle.path.join("tagged"))?;
		std::fs::remove_dir(handle.path.join("tagged empty"))?;
		std::fs::remove_file(handle.path.join("letter.txt"))?;
		// The new folder holds a file with the inode of the old photo, which is another file too.
		handle
			.write_file("inner/new folder/song.mp3", "a song")
			.await?;
		std::fs::create_dir(handle.path.join("inner").join("new empty"))?;
		handle
			.write_file("inner/note.txt", "a note of another size")
			.await?;
		let inner = handle.path.join("inner");
		let replaced = [
			("tagged", "new folder", inner.join("new folder")),
			("photo", "song", inner.join("new folder/song.mp3")),
			("tagged empty", "new empty", inner.join("new empty")),
			("letter", "note", inner.join("note.txt")),
		];
		for (old, _, path) in &replaced {
			reuse(db, old, path).await?;
		}
		scan(&harness, &handle, folder).await?;

		let after = uuids(db).await?;
		for (old, new, _) in replaced {
			let scan = if folder.is_empty() { "whole" } else { "folder" };
			let uuid = after.get(new).with_context(|| format!("no {new}"))?;
			if *uuid == before[old] {
				wrong.push(format!("{scan} scan: {new:?} has the entry of {old:?}"));
			}
			// A scan of one folder says nothing about what is outside it.
			if after.contains_key(old) == folder.is_empty() {
				wrong.push(format!("{scan} scan: what became of {old:?}?"));
			}
		}
		harness.shutdown().await?;
	}
	assert!(wrong.is_empty(), "{wrong:#?}");
	Ok(())
}

/// The other side: what moved keeps its entry, an empty folder too. When the index has another
/// date than the birth time, from a system without one, the file in a folder tells.
#[tokio::test]
async fn what_moved_keeps_its_entry() -> Result<()> {
	for folder in ["", "inner"] {
		for born in ["", "UPDATE entries SET created_at = '2001-01-01T00:00:00Z'"] {
			let harness = IndexingHarnessBuilder::new("moved_inodes")
				.disable_watcher()
				.build()
				.await?;
			let handle = indexed(&harness).await?;
			let db = harness.library.db().conn();
			db.execute_unprepared(born).await?;
			let before = uuids(db).await?;
			next_second().await;

			let inner = handle.path.join("inner");
			let mut moved = vec![("tagged", "album"), ("letter.txt", "post.txt")];
			if born.is_empty() {
				moved.push(("tagged empty", "album empty"));
			}
			for (from, to) in &moved {
				std::fs::rename(handle.path.join(from), inner.join(to))?;
			}
			scan(&harness, &handle, folder).await?;

			let after = uuids(db).await?;
			let context = format!("scan of {folder:?}, {born:?}: {after:?}");
			for (from, to) in [("photo.jpg", "photo.jpg")].iter().chain(&moved) {
				let name = |file: &str| file.split('.').next().unwrap().to_string();
				assert_eq!(
					after.get(&name(to)),
					before.get(&name(from)),
					"{from}, {context}"
				);
			}
			assert_eq!(after.len(), before.len(), "{context}");
			harness.shutdown().await?;
		}
	}
	Ok(())
}

/// With the watcher, the removal waits a second for a new path with the same inode. On ext4 the
/// folder that is created next has it.
#[tokio::test]
async fn the_watcher_takes_a_new_folder_for_a_new_one() -> Result<()> {
	let harness = IndexingHarnessBuilder::new("watched_inodes")
		.build()
		.await?;
	let handle = indexed(&harness).await?;
	let watcher = harness.core.context.get_fs_watcher().await;
	let watcher = watcher.context("no watcher")?;
	let deadline = Instant::now() + LIMIT;
	while !watcher.watched_paths().await.contains(&handle.path) {
		anyhow::ensure!(Instant::now() < deadline, "the location is not watched");
		tokio::time::sleep(Duration::from_millis(50)).await;
	}
	let db = harness.library.db().conn();
	let before = uuids(db).await?;
	next_second().await;

	for (old, new) in [("tagged", "new folder"), ("tagged empty", "new empty")] {
		let (old, new) = (handle.path.join(old), handle.path.join(new));
		let inode = old.metadata()?.ino();
		std::fs::remove_dir_all(old)?;
		std::fs::create_dir(&new)?;
		if new.metadata()?.ino() != inode {
			eprintln!("This disk did not use the inode again, so {new:?} proves nothing");
		}
	}
	let after = loop {
		let now = uuids(db).await?;
		let is_new = ["new folder", "new empty"]
			.iter()
			.all(|name| now.contains_key(*name));
		if is_new && !now.contains_key("tagged") && !now.contains_key("tagged empty") {
			break now;
		}
		anyhow::ensure!(Instant::now() < deadline, "the watcher left {now:?}");
		tokio::time::sleep(Duration::from_millis(50)).await;
	};
	assert_ne!(after["new folder"], before["tagged"]);
	assert_ne!(after["new empty"], before["tagged empty"]);
	assert!(!after.contains_key("photo"));
	harness.shutdown().await
}
