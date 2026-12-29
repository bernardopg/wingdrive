//! Watcher integration test for moving folders into managed locations
//!
//! Verifies that when a folder tree is moved from outside a managed location into it,
//! the filesystem watcher correctly:
//! - Detects the new folder and its contents
//! - Creates entries with proper parent-child relationships
//! - Avoids creating duplicate entries
//! - Maintains correct hierarchy (subfolders point to their parent, not the location root)

mod helpers;

use helpers::{IndexingHarness, IndexingHarnessBuilder};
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
