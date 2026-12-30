//! Watcher integration test for moving folders into managed locations
//!
//! Verifies that when a folder tree is moved from outside a managed location into it,
//! the filesystem watcher correctly:
//! - Detects the new folder and its contents
//! - Creates entries with proper parent-child relationships
//! - Avoids creating duplicate entries
//! - Maintains correct hierarchy (subfolders point to their parent, not the location root)

mod helpers;

use helpers::{IndexingHarness, IndexingHarnessBuilder, LocationHandle};
use sea_orm::{ColumnTrait, ConnectionTrait, DbBackend, EntityTrait, QueryFilter, Statement};
use tokio::{fs, time::Duration};
use wing_core::{
	infra::db::entities,
	location::IndexMode,
	ops::indexing::{responder, rules::RuleToggles},
};
use wing_fs_watcher::FsEvent;

/// Verifies watcher correctly handles moving external folders into managed locations
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn test_watcher_detects_external_folder_move() -> anyhow::Result<()> {
	// Build harness with watcher enabled
	let harness = IndexingHarnessBuilder::new("move_folder_reindex")
		.build()
		.await?;

	// Create managed location directory
	let managed_location = harness.create_test_location("ManagedLocation").await?;

	// Create folder structure OUTSIDE the managed location
	let outside_dir = harness.temp_path().join("outside");
	fs::create_dir_all(&outside_dir).await?;

	let test_folder = outside_dir.join("TestFolder");
	fs::create_dir_all(&test_folder).await?;

	let subfolder1 = test_folder.join("SubFolder1");
	fs::create_dir_all(&subfolder1).await?;
	fs::write(subfolder1.join("file1.txt"), b"test content 1").await?;
	fs::write(subfolder1.join("file2.txt"), b"test content 2").await?;

	let subfolder2 = test_folder.join("SubFolder2");
	fs::create_dir_all(&subfolder2).await?;
	fs::write(subfolder2.join("file3.txt"), b"test content 3").await?;
	fs::write(subfolder2.join("file4.txt"), b"test content 4").await?;
	fs::write(test_folder.join("root_file.txt"), b"root content").await?;

	// Add location to library and index it (this registers with watcher)
	let location = managed_location
		.index("ManagedLocation", IndexMode::Shallow)
		.await?;

	// Wait for indexing to settle
	tokio::time::sleep(Duration::from_millis(500)).await;

	// Move TestFolder INTO the managed location
	let destination = location.path.join("TestFolder");
	fs::rename(&test_folder, &destination).await?;

	// Wait for watcher to detect and process the move (matches file_move_test pattern)
	tokio::time::sleep(Duration::from_secs(8)).await;

	// Verify database integrity
	let conn = harness.library.db().conn();

	// Find TestFolder entry
	let test_folder_entry = entities::entry::Entity::find()
		.filter(entities::entry::Column::Name.eq("TestFolder"))
		.one(conn)
		.await?
		.expect("TestFolder should exist in database");

	// Find subfolders
	let subfolder1 = entities::entry::Entity::find()
		.filter(entities::entry::Column::Name.eq("SubFolder1"))
		.one(conn)
		.await?
		.expect("SubFolder1 should exist");

	let subfolder2 = entities::entry::Entity::find()
		.filter(entities::entry::Column::Name.eq("SubFolder2"))
		.one(conn)
		.await?
		.expect("SubFolder2 should exist");

	// CRITICAL ASSERTION: Subfolders should have TestFolder as parent, not the location root
	assert_eq!(
		subfolder1.parent_id,
		Some(test_folder_entry.id),
		"SubFolder1 should have TestFolder (ID: {}) as parent, but has {:?}",
		test_folder_entry.id,
		subfolder1.parent_id
	);

	assert_eq!(
		subfolder2.parent_id,
		Some(test_folder_entry.id),
		"SubFolder2 should have TestFolder (ID: {}) as parent, but has {:?}",
		test_folder_entry.id,
		subfolder2.parent_id
	);

	// Verify no duplicate entries
	let all_entries = entities::entry::Entity::find().all(conn).await?;
	let mut name_counts: std::collections::HashMap<String, usize> =
		std::collections::HashMap::new();
	for entry in &all_entries {
		*name_counts.entry(entry.name.clone()).or_insert(0) += 1;
	}

	for (name, count) in name_counts.iter() {
		assert_eq!(
			*count, 1,
			"Entry '{}' appears {} times (should be 1)",
			name, count
		);
	}

	harness.shutdown().await?;
	Ok(())
}

/// Waits until the folder `deep` holds this many files. The scan of a new folder is a silent job,
/// which no list of jobs shows. The assertions that follow say what is wrong when it never does.
async fn wait_for_files(harness: &IndexingHarness, count: usize) -> anyhow::Result<()> {
	let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
	while tokio::time::Instant::now() < deadline {
		let rows = harness
			.library
			.db()
			.conn()
			.query_all_raw(Statement::from_string(
				DbBackend::Sqlite,
				"SELECT e.id FROM entries e JOIN entries p ON p.id = e.parent_id
				 WHERE p.name = 'deep' AND e.kind = 0",
			))
			.await?;
		if rows.len() == count {
			break;
		}
		tokio::time::sleep(Duration::from_millis(20)).await;
	}
	Ok(())
}

/// Several files move into a folder that was created just before, with a folder in it. The watcher
/// can report the moves with that folder or before it, or only that the files left, and the scan
/// of the new folder can run between them. Every file keeps its entry, and so its tags.
///
/// The moves were stored without a folder when the new one was not in the index yet. The next scan
/// then took the files for new ones.
#[tokio::test]
async fn files_moved_into_a_new_folder_keep_their_entries() -> anyhow::Result<()> {
	let mut lost = Vec::new();
	for case in [
		"the folder is reported after the moves",
		"only the moves are reported",
		"the new folder is scanned first",
		"the files only left, and the new folder is scanned",
	] {
		let harness = IndexingHarnessBuilder::new("moved_into_new_folder")
			.disable_watcher()
			.build()
			.await?;
		let location = harness.create_test_location("root").await?;
		let files = ["one.txt", "two.txt", "three.txt", "album/four.txt"];
		for file in files {
			location.write_file(file, file).await?;
		}
		let handle = location.index("Root", IndexMode::Shallow).await?;
		let db = harness.library.db().conn();
		let entries = async |kind: i32| -> anyhow::Result<Vec<String>> {
			let rows = db
				.query_all_raw(Statement::from_sql_and_values(
					DbBackend::Sqlite,
					"SELECT hex(e.uuid) || ' ' || e.name || ' in ' || COALESCE(p.name, 'no folder')
					 FROM entries e LEFT JOIN entries p ON p.id = e.parent_id
					 WHERE e.kind = ? AND e.id NOT IN (SELECT entry_id FROM locations) ORDER BY e.name",
					[kind.into()],
				))
				.await?;
			Ok(rows
				.iter()
				.map(|row| row.try_get_by_index(0))
				.collect::<Result<_, _>>()?)
		};
		let before = entries(0).await?;
		assert_eq!(before.len(), files.len());

		let new = handle.path.join("new");
		let target = new.join("deep");
		std::fs::create_dir_all(&target)?;
		let mut moves = Vec::new();
		for file in files {
			let from = handle.path.join(file);
			let to = target.join(from.file_name().unwrap());
			std::fs::rename(&from, &to)?;
			moves.push((from, to));
		}
		let renames = || {
			moves
				.iter()
				.map(|(from, to)| FsEvent::rename(from.clone(), to.clone()))
		};
		let batches: Vec<Vec<FsEvent>> = match case {
			"the folder is reported after the moves" => {
				vec![renames().chain([FsEvent::create(new.clone())]).collect()]
			}
			"only the moves are reported" => vec![renames().collect()],
			"the new folder is scanned first" => {
				vec![vec![FsEvent::create(new.clone())], renames().collect()]
			}
			_ => vec![
				vec![FsEvent::create(new.clone())],
				moves
					.iter()
					.map(|(from, _)| FsEvent::remove(from.clone()))
					.collect(),
			],
		};
		for events in batches {
			responder::apply_batch(
				&harness.core.context,
				harness.library.id(),
				handle.uuid,
				events,
				RuleToggles::default(),
				&handle.path,
				None,
			)
			.await?;
			wait_for_files(&harness, files.len()).await?;
		}

		let expected: Vec<String> = before
			.iter()
			.map(|file| format!("{} in deep", file.split(" in ").next().unwrap()))
			.collect();
		if entries(0).await? != expected {
			lost.push((case, entries(0).await?));
			harness.shutdown().await?;
			continue;
		}
		handle.reindex().await?;
		assert_eq!(entries(0).await?, expected, "{case}, after a scan");
		let folders: Vec<String> = entries(1)
			.await?
			.iter()
			.map(|folder| folder.split_once(' ').unwrap().1.to_string())
			.collect();
		assert_eq!(
			folders,
			["album in root", "deep in new", "new in root"],
			"{case}"
		);
		handle.verify_closure_table_integrity().await?;
		let album = entities::entry::Entity::find()
			.filter(entities::entry::Column::Name.eq("album"))
			.one(db)
			.await?
			.expect("album");
		assert_eq!((album.child_count, album.aggregate_size), (0, 0), "{case}");
		harness.shutdown().await?;
	}
	assert!(lost.is_empty(), "files lost their entries: {lost:#?}");
	Ok(())
}

/// Every entry with the folder it is in and its tag. Entries are named by the letter that the
/// first scan gave them, and `new` when they came later.
async fn tree(
	harness: &IndexingHarness,
	known: &[(uuid::Uuid, String)],
) -> anyhow::Result<Vec<String>> {
	let rows = harness
		.library
		.db()
		.conn()
		.query_all_raw(Statement::from_string(
			DbBackend::Sqlite,
			"SELECT e.uuid, COALESCE(p.name, '') || '/' || e.name AS place,
			  (SELECT ' ' || t.canonical_name FROM user_metadata m
			   JOIN user_metadata_tag l ON l.user_metadata_id = m.id JOIN tag t ON t.id = l.tag_id
			   WHERE m.entry_uuid = e.uuid) AS tag
			 FROM entries e LEFT JOIN entries p ON p.id = e.parent_id ORDER BY place",
		))
		.await?;
	let mut tree = Vec::new();
	for row in rows {
		let uuid: uuid::Uuid = row.try_get("", "uuid")?;
		let place: String = row.try_get("", "place")?;
		let tag: Option<String> = row.try_get("", "tag")?;
		let was = known.iter().find(|(known, _)| *known == uuid);
		let was = was.map_or("new", |(_, name)| name.as_str());
		tree.push(format!("{place} is {was}{}", tag.unwrap_or_default()));
	}
	Ok(tree)
}

/// Reports the new folder `new`, as the watcher does, and waits until its scan leaves this tree.
async fn report_new_folder(
	harness: &IndexingHarness,
	location: &LocationHandle<'_>,
	known: &[(uuid::Uuid, String)],
	expected: &[&str],
) -> anyhow::Result<()> {
	responder::apply_batch(
		&harness.core.context,
		harness.library.id(),
		location.uuid,
		vec![FsEvent::create(location.path.join("new"))],
		RuleToggles::default(),
		&location.path,
		None,
	)
	.await?;
	let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
	while tree(harness, known).await? != expected && tokio::time::Instant::now() < deadline {
		tokio::time::sleep(Duration::from_millis(20)).await;
	}
	assert_eq!(tree(harness, known).await?, expected);
	Ok(())
}

/// A location with the tagged folder `old`, which holds `a`, `b` and `deep/c`, and its entries.
async fn tagged_folder(
	harness: &IndexingHarness,
) -> anyhow::Result<(LocationHandle<'_>, Vec<(uuid::Uuid, String)>)> {
	let location = harness.create_test_location("root").await?;
	for file in ["old/a.txt", "old/b.txt", "old/deep/c.txt"] {
		location.write_file(file, file).await?;
	}
	let handle = location.index("Root", IndexMode::Shallow).await?;
	let db = harness.library.db().conn();
	db.execute_unprepared(
		"INSERT INTO tag (uuid, canonical_name, created_at, updated_at)
		 VALUES (X'01', 'holiday', '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z');
		 INSERT INTO user_metadata (uuid, entry_uuid, favorite, hidden, custom_data, created_at, updated_at)
		 SELECT X'02', uuid, 0, 0, '{}', '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z'
		 FROM entries WHERE name = 'old';
		 INSERT INTO user_metadata_tag (uuid, user_metadata_id, tag_id, confidence, source,
		  created_at, updated_at, device_uuid, version)
		 SELECT X'03', m.id, t.id, 1.0, 'user', '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z', X'04', 1
		 FROM user_metadata m, tag t;",
	)
	.await?;
	let known = entities::entry::Entity::find()
		.all(db)
		.await?
		.into_iter()
		.filter_map(|entry| Some((entry.uuid?, entry.name)))
		.collect();
	// Birth times are stored to the second.
	tokio::time::sleep(Duration::from_millis(1100)).await;
	Ok((handle, known))
}

/// A disk gives the inode of a deleted folder to the next new one. When the new one was scanned
/// before the watcher handled the removal, it took over the entry of the old one, with its tag and
/// the entries of the files in it.
#[cfg(unix)]
#[tokio::test]
async fn a_new_folder_with_the_inode_of_a_deleted_one_is_new() -> anyhow::Result<()> {
	use std::os::unix::fs::MetadataExt;

	let harness = IndexingHarnessBuilder::new("reused_folder_inode")
		.disable_watcher()
		.build()
		.await?;
	let (handle, known) = tagged_folder(&harness).await?;
	let db = harness.library.db().conn();

	std::fs::remove_dir_all(handle.path.join("old"))?;
	handle.write_file("new/sub/a.txt", "another file").await?;
	// Which freed inode a disk takes next is up to the disk, so the rows get the ones it took.
	for (name, path) in [("old", "new/sub"), ("a", "new/sub/a.txt")] {
		let inode = handle.path.join(path).metadata()?.ino() as i64;
		db.execute_raw(Statement::from_sql_and_values(
			DbBackend::Sqlite,
			"UPDATE entries SET inode = ? WHERE name = ?",
			[inode.into(), name.into()],
		))
		.await?;
	}
	let expected = [
		"/root is root",
		"deep/c is c",
		"new/sub is new",
		"old/a is a",
		"old/b is b",
		"old/deep is deep",
		"root/new is new",
		"root/old is old holiday",
		"sub/a is new",
	];
	report_new_folder(&harness, &handle, &known, &expected).await?;

	// Then the removal of the old one is handled.
	handle.reindex().await?;
	assert_eq!(
		tree(&harness, &known).await?,
		[
			"/root is root",
			"new/sub is new",
			"root/new is new",
			"sub/a is new",
		]
	);
	harness.shutdown().await
}

/// A folder that really moved keeps its entry and its tag, also when its time in the index is out
/// of date, and when the index has another date than the birth time, from a system without one.
/// What was deleted from it before the move leaves the index in the same scan.
#[tokio::test]
async fn a_moved_folder_keeps_its_entry_and_drops_what_is_gone() -> anyhow::Result<()> {
	for stale in ["modified_at", "created_at"] {
		let harness = IndexingHarnessBuilder::new("moved_folder")
			.disable_watcher()
			.build()
			.await?;
		let (handle, known) = tagged_folder(&harness).await?;
		let db = harness.library.db().conn();
		db.execute_unprepared(&format!(
			"UPDATE entries SET {stale} = '2001-01-01T00:00:00Z' WHERE kind = 1"
		))
		.await?;

		handle.write_file("old/added.txt", "added").await?;
		std::fs::remove_file(handle.path.join("old").join("b.txt"))?;
		std::fs::create_dir(handle.path.join("new"))?;
		std::fs::rename(handle.path.join("old"), handle.path.join("new").join("sub"))?;
		let expected = [
			"/root is root",
			"deep/c is c",
			"new/sub is old holiday",
			"root/new is new",
			"sub/a is a",
			"sub/added is new",
			"sub/deep is deep",
		];
		report_new_folder(&harness, &handle, &known, &expected).await?;
		handle.reindex().await?;
		assert_eq!(tree(&harness, &known).await?, expected, "stale {stale}");
		handle.verify_closure_table_integrity().await?;
		harness.shutdown().await?;
	}
	Ok(())
}
