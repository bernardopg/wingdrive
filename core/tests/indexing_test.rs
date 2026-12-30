//! Indexing Integration Test
//!
//! Tests the production indexer functionality including:
//! - Location creation and indexing
//! - Smart filtering of system files
//! - Inode tracking for incremental indexing
//! - Change detection (new, modified, moved, deleted files)
//! - Re-indexing and incremental updates

mod helpers;

use std::time::Duration;

use anyhow::{Context, Result};
use helpers::{IndexingHarness, IndexingHarnessBuilder, LocationHandle};
use sea_orm::{
	sea_query::Expr, ConnectionTrait, DbBackend, EntityTrait, Statement, TransactionTrait,
};
use wing_core::{
	domain::addressing::WingPath,
	infra::{
		action::LibraryAction,
		db::{begin_write, entities},
		job::types::JobStatus,
	},
	location::IndexMode,
	ops::{
		indexing::IndexerJob,
		locations::rescan::action::{LocationRescanAction, LocationRescanInput},
	},
};

/// Limit for one indexing job.
const LIMIT: Duration = Duration::from_secs(60);

/// Scans one folder of a location, as the watcher and folder actions do.
async fn scan_folder(
	harness: &IndexingHarness,
	location: &LocationHandle<'_>,
	folder: &str,
) -> Result<()> {
	let path = WingPath::local(location.path.join(folder));
	let job = IndexerJob::shallow(location.uuid, path);
	let handle = harness.library.jobs().dispatch(job).await?;
	tokio::time::timeout(LIMIT, handle.wait()).await??;
	Ok(())
}

/// The names below the root folder of a location, sorted.
async fn indexed_names(location: &LocationHandle<'_>) -> Result<Vec<String>> {
	let mut names: Vec<_> = location
		.get_all_entries()
		.await?
		.into_iter()
		.filter(|entry| Some(entry.id) != location.entry_id)
		.map(|entry| match entry.extension {
			Some(extension) => format!("{}.{extension}", entry.name),
			None => entry.name,
		})
		.collect();
	names.sort();
	names.dedup();
	Ok(names)
}

/// Deletes everything inside the folder of a location, and leaves the folder.
fn empty(location: &LocationHandle<'_>) -> Result<()> {
	for entry in std::fs::read_dir(&location.path)? {
		let path = entry?.path();
		match path.is_dir() {
			true => std::fs::remove_dir_all(path)?,
			false => std::fs::remove_file(path)?,
		}
	}
	Ok(())
}

#[tokio::test]
async fn test_basic_indexing() -> Result<()> {
	let harness = IndexingHarnessBuilder::new("basic_indexing")
		.build()
		.await?;

	// Create a test location with files
	let location = harness.create_test_location("test_location").await?;
	location.write_file("test1.txt", "Hello World").await?;
	location.write_file("test2.rs", "fn main() {}").await?;
	location.create_dir("subdir").await?;
	location.write_file("subdir/test3.md", "# Test").await?;

	// Create files that should be filtered
	location.create_filtered_files().await?;

	// Index the location
	let handle = location.index("Test Location", IndexMode::Deep).await?;

	// Verify counts
	let file_count = handle.count_files().await?;
	let dir_count = handle.count_directories().await?;

	assert_eq!(file_count, 3, "Should index 3 files (excluding filtered)");
	assert!(dir_count >= 1, "Should index at least 1 directory (subdir)");

	// Verify smart filtering worked
	handle.verify_no_filtered_entries().await?;

	// Verify inode tracking
	handle.verify_inode_tracking().await?;

	harness.shutdown().await?;
	Ok(())
}

#[tokio::test]
async fn test_change_detection_new_files() -> Result<()> {
	let harness = IndexingHarnessBuilder::new("change_detection_new")
		.build()
		.await?;

	// Create initial location with files
	let location = harness.create_test_location("test_location").await?;
	location.write_file("file1.txt", "Initial content").await?;
	location.write_file("file2.txt", "More content").await?;

	// Initial indexing
	let handle = location.index("Test Location", IndexMode::Deep).await?;

	let initial_files = handle.count_files().await?;
	assert_eq!(initial_files, 2, "Should have 2 initial files");

	// Add new files
	handle.write_file("file3.txt", "New file").await?;
	handle.write_file("subdir/file4.txt", "Nested file").await?;

	// Re-index to detect new files
	handle.reindex().await?;

	// Verify new files were detected and indexed
	let final_files = handle.count_files().await?;
	assert_eq!(
		final_files, 4,
		"Should detect and index 2 new files (total 4)"
	);

	// Capture UUIDs after first reindex
	let entries_after_first = handle.get_all_entries().await?;
	let file3_uuid = entries_after_first
		.iter()
		.find(|e| e.name == "file3")
		.expect("file3 should exist")
		.uuid;

	// Reindex again without any changes - UUIDs should be preserved
	handle.reindex().await?;

	let entries_after_second = handle.get_all_entries().await?;
	let file3_after = entries_after_second
		.iter()
		.find(|e| e.name == "file3")
		.expect("file3 should still exist");

	assert_eq!(
		file3_uuid, file3_after.uuid,
		"Entry UUID should be preserved across reindexing with inode tracking"
	);

	harness.shutdown().await?;
	Ok(())
}

#[tokio::test]
async fn test_change_detection_modified_files() -> Result<()> {
	let harness = IndexingHarnessBuilder::new("change_detection_modified")
		.build()
		.await?;

	// Create initial location
	let location = harness.create_test_location("test_location").await?;
	location
		.write_file("mutable.txt", "Original content")
		.await?;

	// Initial indexing
	let handle = location.index("Test Location", IndexMode::Deep).await?;

	// Get initial entry state
	let entries_before = handle.get_all_entries().await?;
	let file_before = entries_before
		.iter()
		.find(|e| e.name == "mutable")
		.expect("File should exist");
	let size_before = file_before.size;

	// Modify the file (change content and size)
	handle
		.modify_file("mutable.txt", "Modified content with more data")
		.await?;

	// Re-index to detect modification
	handle.reindex().await?;

	// Verify file was detected as modified
	let entries_after = handle.get_all_entries().await?;
	let file_after = entries_after
		.iter()
		.find(|e| e.name == "mutable")
		.expect("File should still exist");
	let size_after = file_after.size;

	assert_ne!(
		size_before, size_after,
		"File size should have changed after modification"
	);
	assert!(size_after > size_before, "Modified file should be larger");

	// Verify same entry ID and UUID (updated in place, not recreated)
	assert_eq!(
		file_before.id, file_after.id,
		"Entry ID should be preserved (updated in place, not recreated)"
	);
	assert_eq!(
		file_before.uuid, file_after.uuid,
		"Entry UUID should be preserved with inode tracking"
	);

	harness.shutdown().await?;
	Ok(())
}

#[tokio::test]
async fn test_change_detection_deleted_files() -> Result<()> {
	let harness = IndexingHarnessBuilder::new("change_detection_deleted")
		.build()
		.await?;

	// Create initial location with files
	let location = harness.create_test_location("test_location").await?;
	location.write_file("file1.txt", "Keep me").await?;
	location.write_file("file2.txt", "Delete me").await?;
	location.write_file("file3.txt", "Also keep me").await?;

	// Initial indexing
	let handle = location.index("Test Location", IndexMode::Deep).await?;

	let initial_files = handle.count_files().await?;
	assert_eq!(initial_files, 3, "Should have 3 initial files");

	// Delete one file
	handle.delete_file("file2.txt").await?;

	// Re-index to detect deletion
	handle.reindex().await?;

	// Verify file was detected as deleted
	let final_files = handle.count_files().await?;
	assert_eq!(final_files, 2, "Should have 2 files after deletion");

	// Verify the deleted file is no longer in the database
	let entries = handle.get_all_entries().await?;
	let deleted_file_exists = entries.iter().any(|e| e.name == "file2");
	assert!(
		!deleted_file_exists,
		"Deleted file should not be in database"
	);

	harness.shutdown().await?;
	Ok(())
}

#[tokio::test]
async fn test_change_detection_moved_files() -> Result<()> {
	let harness = IndexingHarnessBuilder::new("change_detection_moved")
		.build()
		.await?;

	// Create initial location with files
	let location = harness.create_test_location("test_location").await?;
	location.write_file("original.txt", "Move me").await?;
	location.create_dir("subdir").await?;

	// Initial indexing
	let handle = location.index("Test Location", IndexMode::Deep).await?;

	// Get initial entry state (to verify inode and UUID preservation)
	let entries_before = handle.get_all_entries().await?;
	let file_before = entries_before
		.iter()
		.find(|e| e.name == "original")
		.expect("File should exist");
	let inode_before = file_before.inode;
	let uuid_before = file_before.uuid;

	let initial_files = handle.count_files().await?;
	assert_eq!(initial_files, 1, "Should have 1 file initially");

	// Move the file
	handle.move_file("original.txt", "subdir/moved.txt").await?;

	// Re-index to detect move
	handle.reindex().await?;

	// Verify file still exists with new name
	let entries_after = handle.get_all_entries().await?;

	// Debug: print all entry names
	println!("Entries after re-index:");
	for entry in &entries_after {
		println!(
			"  - {} (kind: {}, inode: {:?})",
			entry.name, entry.kind, entry.inode
		);
	}

	let moved_file = entries_after
		.iter()
		.find(|e| e.name == "moved")
		.expect("Moved file should exist with new name");

	// Verify inode and UUID are preserved (proves it's the same file, not delete+create)
	assert_eq!(
		inode_before, moved_file.inode,
		"Inode should be preserved after move"
	);
	assert_eq!(
		uuid_before, moved_file.uuid,
		"Entry UUID should be preserved after move with inode tracking"
	);

	// Verify old file doesn't exist
	let old_file_exists = entries_after.iter().any(|e| e.name == "original");
	assert!(!old_file_exists, "Old filename should not exist");

	// Verify total file count is still 1 (move, not copy)
	let final_files = handle.count_files().await?;
	assert_eq!(final_files, 1, "Should still have 1 file after move");

	harness.shutdown().await?;
	Ok(())
}

#[tokio::test]
async fn test_change_detection_batch_changes() -> Result<()> {
	let harness = IndexingHarnessBuilder::new("change_detection_batch")
		.build()
		.await?;

	// Create initial location
	let location = harness.create_test_location("test_location").await?;
	location.write_file("keep1.txt", "Keep").await?;
	location.write_file("modify.txt", "Original").await?;
	location.write_file("delete.txt", "Remove me").await?;
	location.write_file("move.txt", "Move me").await?;

	// Initial indexing
	let handle = location.index("Test Location", IndexMode::Deep).await?;

	let initial_files = handle.count_files().await?;
	assert_eq!(initial_files, 4, "Should have 4 initial files");

	// Capture UUIDs of files we'll modify/move to verify they're preserved
	let entries_before = handle.get_all_entries().await?;
	let modify_uuid_before = entries_before
		.iter()
		.find(|e| e.name == "modify")
		.expect("modify.txt should exist")
		.uuid;
	let move_uuid_before = entries_before
		.iter()
		.find(|e| e.name == "move")
		.expect("move.txt should exist")
		.uuid;

	// Make multiple changes at once
	handle.write_file("new.txt", "Brand new").await?; // New
	handle.modify_file("modify.txt", "Modified content").await?; // Modified
	handle.delete_file("delete.txt").await?; // Deleted
	handle.move_file("move.txt", "moved.txt").await?; // Moved

	// Re-index to detect all changes
	handle.reindex().await?;

	// Verify final state
	let final_files = handle.count_files().await?;
	assert_eq!(
		final_files, 4,
		"Should have 4 files: keep1, modify, new, moved"
	);

	let entries = handle.get_all_entries().await?;
	let names: Vec<_> = entries.iter().map(|e| e.name.as_str()).collect();

	assert!(names.contains(&"keep1"), "Original file should remain");
	assert!(names.contains(&"modify"), "Modified file should remain");
	assert!(names.contains(&"new"), "New file should be added");
	assert!(names.contains(&"moved"), "Moved file should have new name");
	assert!(!names.contains(&"delete"), "Deleted file should be gone");
	assert!(!names.contains(&"move"), "Old move name should be gone");

	// Verify UUIDs are preserved for modified and moved files (inode tracking)
	let modify_after = entries
		.iter()
		.find(|e| e.name == "modify")
		.expect("modify should exist");
	let moved_after = entries
		.iter()
		.find(|e| e.name == "moved")
		.expect("moved should exist");

	assert_eq!(
		modify_uuid_before, modify_after.uuid,
		"Modified file should keep same UUID with inode tracking"
	);
	assert_eq!(
		move_uuid_before, moved_after.uuid,
		"Moved file should keep same UUID with inode tracking"
	);

	harness.shutdown().await?;
	Ok(())
}

#[tokio::test]
async fn test_change_detection_bulk_move_to_nested_directory() -> Result<()> {
	let harness = IndexingHarnessBuilder::new("change_detection_bulk_move")
		.build()
		.await?;

	// Create initial location with multiple files at root
	let location = harness.create_test_location("test_location").await?;
	location.write_file("file1.txt", "Content 1").await?;
	location.write_file("file2.rs", "fn main() {}").await?;
	location.write_file("file3.md", "# Documentation").await?;
	location.write_file("file4.json", "{}").await?;

	// Initial indexing
	let handle = location.index("Test Location", IndexMode::Deep).await?;

	let initial_files = handle.count_files().await?;
	assert_eq!(initial_files, 4, "Should have 4 initial files");

	// Verify all files are at root level initially
	let entries_before = handle.get_all_entries().await?;
	let file1_before = entries_before
		.iter()
		.find(|e| e.name == "file1")
		.expect("file1 should exist");
	let file2_before = entries_before
		.iter()
		.find(|e| e.name == "file2")
		.expect("file2 should exist");

	// Store inodes and UUIDs to verify move (not delete+create)
	let inode1 = file1_before.inode;
	let uuid1 = file1_before.uuid;
	let inode2 = file2_before.inode;
	let uuid2 = file2_before.uuid;

	// Create nested directory structure and move multiple files
	handle
		.move_file("file1.txt", "archive/2024/file1.txt")
		.await?;
	handle
		.move_file("file2.rs", "archive/2024/file2.rs")
		.await?;
	handle
		.move_file("file3.md", "archive/2024/file3.md")
		.await?;

	// Re-index to detect moves
	handle.reindex().await?;

	// Verify final state
	let final_files = handle.count_files().await?;
	println!("DEBUG: final_files = {}", final_files);
	assert_eq!(final_files, 4, "Should still have 4 files after moving");

	let entries_after = handle.get_all_entries().await?;
	println!("DEBUG: entries_after count = {}", entries_after.len());
	for entry in &entries_after {
		println!(
			"DEBUG: entry: name={}, kind={}, inode={:?}, uuid={:?}",
			entry.name, entry.kind, entry.inode, entry.uuid
		);
	}

	// Verify moved files exist with new names in nested directory
	let file1_after = entries_after
		.iter()
		.find(|e| e.name == "file1")
		.expect("file1 should exist after move");
	let file2_after = entries_after
		.iter()
		.find(|e| e.name == "file2")
		.expect("file2 should exist after move");
	let _file3_after = entries_after
		.iter()
		.find(|e| e.name == "file3")
		.expect("file3 should exist after move");

	// Verify inodes and UUIDs are preserved (proves move, not delete+create)
	println!(
		"DEBUG: file1 - before inode={:?}, after inode={:?}",
		inode1, file1_after.inode
	);
	println!(
		"DEBUG: file1 - before uuid={:?}, after uuid={:?}",
		uuid1, file1_after.uuid
	);
	println!(
		"DEBUG: file2 - before inode={:?}, after inode={:?}",
		inode2, file2_after.inode
	);
	println!(
		"DEBUG: file2 - before uuid={:?}, after uuid={:?}",
		uuid2, file2_after.uuid
	);

	assert_eq!(
		inode1, file1_after.inode,
		"file1 inode should be preserved after move (before={:?}, after={:?})",
		inode1, file1_after.inode
	);
	assert_eq!(
		uuid1, file1_after.uuid,
		"file1 UUID should be preserved after move with inode tracking (before={:?}, after={:?})",
		uuid1, file1_after.uuid
	);
	assert_eq!(
		inode2, file2_after.inode,
		"file2 inode should be preserved after move (before={:?}, after={:?})",
		inode2, file2_after.inode
	);
	assert_eq!(
		uuid2, file2_after.uuid,
		"file2 UUID should be preserved after move with inode tracking (before={:?}, after={:?})",
		uuid2, file2_after.uuid
	);

	// Verify file4 remained at root
	let file4_exists = entries_after.iter().any(|e| e.name == "file4");
	assert!(file4_exists, "file4 should still exist at root");

	// Verify the nested directory structure exists
	let archive_dir = entries_after
		.iter()
		.find(|e| e.name == "archive" && e.kind == 1);
	assert!(archive_dir.is_some(), "archive directory should exist");

	let year_dir = entries_after
		.iter()
		.find(|e| e.name == "2024" && e.kind == 1);
	assert!(year_dir.is_some(), "2024 directory should exist");

	harness.shutdown().await?;
	Ok(())
}

#[tokio::test]
async fn test_shallow_vs_deep_indexing() -> Result<()> {
	let harness = IndexingHarnessBuilder::new("shallow_vs_deep")
		.build()
		.await?;

	// Create location with same files for both modes
	let location_shallow = harness.create_test_location("shallow").await?;
	location_shallow.write_file("test.txt", "content").await?;

	let location_deep = harness.create_test_location("deep").await?;
	location_deep.write_file("test.txt", "content").await?;

	// Index with shallow mode
	let handle_shallow = location_shallow
		.index("Shallow Location", IndexMode::Shallow)
		.await?;

	// Index with deep mode
	let handle_deep = location_deep
		.index("Deep Location", IndexMode::Deep)
		.await?;

	// Both should index the file
	assert_eq!(handle_shallow.count_files().await?, 1);
	assert_eq!(handle_deep.count_files().await?, 1);

	// Deep mode should generate content identities (tested in content hash tests)
	// For now just verify both modes complete successfully

	harness.shutdown().await?;
	Ok(())
}

/// A scan of one location writes while the user adds the next one.
#[tokio::test]
async fn adding_a_location_waits_for_another_writer() -> Result<()> {
	let harness = IndexingHarnessBuilder::new("location_waits")
		.disable_watcher()
		.build()
		.await?;
	let first = harness.create_test_location("first").await?;
	first.index("First", IndexMode::Shallow).await?;
	let second = harness.create_test_location("second").await?;
	second.write_file("test.txt", "content").await?;

	let db = harness.library.db().conn();
	let writer = begin_write(db).await?;
	entities::location::Entity::update_many()
		.col_expr(entities::location::Column::Name, Expr::value("Renamed"))
		.exec(&writer)
		.await?;
	// New connections, like the ones a busy library opens.
	let mut busy = Vec::new();
	for _ in 0..db.get_sqlite_connection_pool().num_idle() {
		busy.push(db.begin().await?);
	}
	let release = async {
		tokio::time::sleep(Duration::from_millis(300)).await;
		writer.commit().await
	};
	let (added, released) = tokio::join!(second.index("Second", IndexMode::Shallow), release);
	released?;
	assert_eq!(added?.count_files().await?, 1);
	drop(busy);
	harness.shutdown().await?;
	Ok(())
}

#[tokio::test]
async fn test_uuid_persistence_with_inode_tracking() -> Result<()> {
	let harness = IndexingHarnessBuilder::new("uuid_persistence")
		.build()
		.await?;

	// Create location with files
	let location = harness.create_test_location("test_location").await?;
	location.write_file("file1.txt", "Content 1").await?;
	location.write_file("file2.rs", "fn main() {}").await?;
	location.create_dir("subdir").await?;
	location.write_file("subdir/file3.md", "# Test").await?;

	// Initial indexing
	let handle = location.index("Test Location", IndexMode::Deep).await?;

	// Capture all UUIDs after initial indexing
	let entries_initial = handle.get_all_entries().await?;
	let initial_uuids: std::collections::HashMap<String, Option<uuid::Uuid>> = entries_initial
		.iter()
		.map(|e| (e.name.clone(), e.uuid))
		.collect();

	// Reindex multiple times without any changes
	for i in 1..=3 {
		handle.reindex().await?;

		let entries = handle.get_all_entries().await?;

		// Verify all UUIDs remain the same
		for entry in &entries {
			let initial_uuid = initial_uuids
				.get(&entry.name)
				.unwrap_or_else(|| panic!("Entry {} should exist in initial index", entry.name));

			assert_eq!(
				initial_uuid, &entry.uuid,
				"Entry '{}' UUID should be preserved after reindex #{} (inode tracking)",
				entry.name, i
			);
		}
	}

	harness.shutdown().await?;
	Ok(())
}

#[tokio::test]
async fn test_indexing_error_handling() -> Result<()> {
	let harness = IndexingHarnessBuilder::new("error_handling")
		.build()
		.await?;

	// Try to index non-existent location
	let non_existent = harness.temp_path().join("does_not_exist");

	let result = harness
		.add_and_index_location(&non_existent, "Non-existent", IndexMode::Deep)
		.await;

	// Should fail gracefully
	assert!(
		result.is_err(),
		"Should fail to create location for non-existent path"
	);

	harness.shutdown().await?;
	Ok(())
}

/// A hard-linked file is stored once on disk, so a directory holding several
/// links to it must count its bytes once, including links that sit in
/// different subdirectories.
#[cfg(unix)]
#[tokio::test]
async fn test_aggregate_size_counts_hard_links_once() -> Result<()> {
	let harness = IndexingHarnessBuilder::new("aggregate_hard_links")
		.build()
		.await?;

	let location = harness.create_test_location("test_location").await?;
	let original = location.write_file("a/x.txt", "1234").await?;
	std::fs::hard_link(&original, location.path().join("a/y.txt"))?;
	location.create_dir("b").await?;
	std::fs::hard_link(&original, location.path().join("b/z.txt"))?;
	location.write_file("b/w.txt", "12").await?;

	let handle = location.index("Hard Links", IndexMode::Deep).await?;
	let entries = handle.get_all_entries().await?;
	let directory = |name: &str| {
		entries
			.iter()
			.find(|entry| entry.kind == 1 && entry.name == name)
			.map(|entry| (entry.aggregate_size, entry.file_count))
	};

	assert_eq!(
		directory("a"),
		Some((4, 1)),
		"two links in one folder count once"
	);
	assert_eq!(directory("b"), Some((6, 2)), "a link plus a 2-byte file");
	assert_eq!(
		directory("test_location"),
		Some((6, 2)),
		"links spread across sibling folders count once at the root"
	);

	harness.shutdown().await?;
	Ok(())
}

/// Every entry's closure ancestors must match its `parent_id` chain, even for
/// folders and files indexed in the same batch as their parent.
#[tokio::test]
async fn test_closure_matches_parent_chain_for_nested_entries() -> Result<()> {
	use sea_orm::{ColumnTrait, EntityTrait, QueryFilter};
	use std::collections::{HashMap, HashSet};
	use wing_core::infra::db::entities::entry_closure;

	let harness = IndexingHarnessBuilder::new("closure_parent_chain")
		.build()
		.await?;

	let location = harness.create_test_location("test_location").await?;
	location.write_file("a/b/c/deep.txt", "deep").await?;
	location.write_file("a/top.txt", "top").await?;

	let handle = location.index("Nested", IndexMode::Deep).await?;
	let entries = handle.get_all_entries().await?;
	let parents: HashMap<i32, Option<i32>> = entries
		.iter()
		.map(|entry| (entry.id, entry.parent_id))
		.collect();

	for entry in &entries {
		let mut expected = HashSet::new();
		let mut ancestor = entry.parent_id;
		while let Some(id) = ancestor {
			expected.insert(id);
			ancestor = parents.get(&id).copied().flatten();
		}

		let actual: HashSet<i32> = entry_closure::Entity::find()
			.filter(entry_closure::Column::DescendantId.eq(entry.id))
			.filter(entry_closure::Column::Depth.gt(0))
			.all(harness.library.db().conn())
			.await?
			.into_iter()
			.map(|row| row.ancestor_id)
			.collect();

		assert_eq!(actual, expected, "closure ancestors of {}", entry.name);
	}

	harness.shutdown().await?;
	Ok(())
}

#[tokio::test]
async fn indexing_action_queues_one_job_per_path_and_rejects_an_empty_request() -> Result<()> {
	use wing_core::{
		infra::action::{
			builder::ActionBuilder, context::ActionContextProvider, LibraryAction, ValidationResult,
		},
		ops::indexing::{
			action::IndexingActionBuilder, job::IndexPersistence, IndexInput, IndexScope,
			IndexingAction,
		},
	};

	let harness = IndexingHarnessBuilder::new("indexing_action")
		.build()
		.await?;
	let first = harness.create_test_location("first").await?;
	first.write_file("a.txt", "a").await?;
	let second = harness.create_test_location("second").await?;
	second.write_file("b.txt", "b").await?;
	let library_id = harness.library.id();

	let empty = IndexInput::new(library_id, Vec::new());
	let error = IndexingActionBuilder::from_input(empty.clone())
		.build()
		.expect_err("an empty request is invalid");
	assert!(error.to_string().contains("At least one path"), "{error}");
	let action = IndexingAction::new(empty);
	assert!(action
		.validate(&harness.library, harness.core.context.clone())
		.await
		.is_err());
	let error = action
		.execute(harness.library.clone(), harness.core.context.clone())
		.await
		.unwrap_err();
	assert!(error.to_string().contains("No paths provided"), "{error}");

	// Persistent jobs write under a location, so both folders become locations first.
	first.index("First", IndexMode::Shallow).await?;
	second.index("Second", IndexMode::Shallow).await?;
	for persistence in [IndexPersistence::Ephemeral, IndexPersistence::Persistent] {
		let input = IndexInput::new(
			library_id,
			[first.path().to_path_buf(), second.path().to_path_buf()],
		)
		.with_scope(IndexScope::Current)
		.with_mode(wing_core::domain::IndexMode::Shallow)
		.with_include_hidden(true)
		.with_persistence(persistence);
		let action = IndexingActionBuilder::from_input(input).build()?;
		assert_eq!(action.action_kind(), "indexing.index");
		assert!(matches!(
			action
				.validate(&harness.library, harness.core.context.clone())
				.await,
			Ok(ValidationResult::Success { .. })
		));
		let context = action.create_action_context();
		assert_eq!(context.action_type, "indexing.scan");
		assert_eq!(context.context["paths_count"], 2);
		assert_eq!(context.context["operation"], "manual_scan");

		let receipt = action
			.execute(harness.library.clone(), harness.core.context.clone())
			.await
			.map_err(|e| anyhow::anyhow!(e.to_string()))?;
		if let Some(job) = harness.library.jobs().get_job(receipt.id).await {
			tokio::time::timeout(std::time::Duration::from_secs(30), job.wait()).await??;
		}
	}

	// A persistent request for a folder outside every location is refused instead of
	// starting a job that has no location to write to.
	let outside = harness.temp_path().join("outside");
	tokio::fs::create_dir_all(&outside).await?;
	let action = IndexingActionBuilder::from_input(
		IndexInput::new(library_id, [outside]).with_persistence(IndexPersistence::Persistent),
	)
	.build()?;
	let error = action
		.execute(harness.library.clone(), harness.core.context.clone())
		.await
		.unwrap_err();
	assert!(
		error.to_string().contains("is not inside a location"),
		"{error}"
	);

	harness.shutdown().await?;
	Ok(())
}

/// A scan of one folder read the size, dates and inode of that folder and wrote them to the
/// root entry of the location.
#[cfg(unix)]
#[tokio::test]
async fn scanning_a_folder_leaves_the_root_entry_alone() -> Result<()> {
	use std::os::unix::fs::MetadataExt;

	let harness = IndexingHarnessBuilder::new("subfolder_root_entry")
		.disable_watcher()
		.build()
		.await?;
	let location = harness.create_test_location("root").await?;
	location.write_file("sub/a.txt", "a").await?;
	let handle = location.index("Root", IndexMode::Shallow).await?;
	let entry = async |path: &std::path::Path| -> Result<entities::entry::Model> {
		let inode = path.metadata()?.ino() as i64;
		let entries = handle.get_all_entries().await?;
		let found = entries.into_iter().find(|entry| entry.inode == Some(inode));
		found.with_context(|| format!("no entry has the inode of {}", path.display()))
	};
	let root = entry(&handle.path).await?;
	assert_eq!(Some(root.id), handle.entry_id);

	// The new time tells the folder from the root, whose size is often the same.
	let sub = handle.path.join("sub");
	handle.write_file("sub/b.txt", "b").await?;
	let time = std::time::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
	std::fs::File::open(&sub)?.set_modified(time)?;
	scan_folder(&harness, &handle, "sub").await?;

	assert_eq!(indexed_names(&handle).await?, ["a.txt", "b.txt", "sub"]);
	let after = entry(&handle.path).await?;
	assert_eq!(after.id, root.id);
	assert_eq!(
		(after.size, after.modified_at, after.created_at),
		(root.size, root.modified_at, root.created_at)
	);
	let folder = entry(&sub).await?;
	assert_eq!(folder.name, "sub");
	assert_eq!(folder.modified_at, time.into(), "the folder is up to date");
	harness.shutdown().await
}

/// A scan that found nothing returned early and kept every entry of the files that were deleted.
#[tokio::test]
async fn rescanning_an_emptied_location_removes_its_entries() -> Result<()> {
	let harness = IndexingHarnessBuilder::new("emptied_location")
		.disable_watcher()
		.build()
		.await?;
	let location = harness.create_test_location("root").await?;
	location.write_file("a.txt", "a").await?;
	location.write_file("sub/deep/b.txt", "bb").await?;
	location.write_file("sub/c.txt", "ccc").await?;
	let handle = location.index("Root", IndexMode::Shallow).await?;
	let db = harness.library.db().conn();

	// One folder first: the scan covers only that one.
	std::fs::remove_file(handle.path.join("sub").join("c.txt"))?;
	std::fs::remove_dir_all(handle.path.join("sub").join("deep"))?;
	scan_folder(&harness, &handle, "sub").await?;
	assert_eq!(indexed_names(&handle).await?, ["a.txt", "sub"]);

	empty(&handle)?;
	handle.reindex().await?;
	assert!(indexed_names(&handle).await?.is_empty());
	let root = entities::entry::Entity::find_by_id(handle.entry_id.context("no root")?)
		.one(db)
		.await?
		.context("the root went too")?;
	assert_eq!(
		(root.aggregate_size, root.file_count, root.child_count),
		(0, 0, 0)
	);
	// Paired devices learn about the deletions from these.
	let tombstones = entities::device_state_tombstone::Entity::find()
		.all(db)
		.await?;
	assert_eq!(tombstones.len(), 5);

	// The location goes on.
	handle.write_file("back.txt", "back").await?;
	handle.reindex().await?;
	assert_eq!(indexed_names(&handle).await?, ["back.txt"]);
	harness.shutdown().await
}

/// An empty folder is also what a missing disk leaves behind. A location without a record of its
/// disk, from before WATCH-009 or on a system without a mount table, loses entries only when the
/// folder is the one that was indexed.
#[cfg(unix)]
#[tokio::test]
async fn an_empty_folder_that_is_not_the_indexed_one_keeps_the_entries() -> Result<()> {
	use std::os::unix::fs::MetadataExt;

	let harness = IndexingHarnessBuilder::new("empty_other_folder")
		.disable_watcher()
		.build()
		.await?;
	let location = harness.create_test_location("root").await?;
	location.write_file("a.txt", "a").await?;
	location.write_file("sub/b.txt", "b").await?;
	let handle = location.index("Root", IndexMode::Shallow).await?;
	let db = harness.library.db().conn();
	let set = async |query: &str, value: Option<i64>| -> Result<()> {
		db.execute_raw(Statement::from_sql_and_values(
			DbBackend::Sqlite,
			query,
			[value.into()],
		))
		.await?;
		Ok(())
	};
	let forget_disk = "UPDATE location_watcher_state SET mounts = ?";
	let folder = "UPDATE entries SET inode = ? WHERE parent_id IS NULL";
	let real = handle.path.metadata()?.ino() as i64;

	empty(&handle)?;
	set(forget_disk, None).await?;
	set(folder, Some(real + 1)).await?;
	// Neither the first scan nor a later one may take the empty folder for the location.
	for _ in 0..2 {
		let error = handle.reindex().await.unwrap_err().to_string();
		assert!(error.contains("is empty"), "{error}");
		assert_eq!(indexed_names(&handle).await?, ["a.txt", "b.txt", "sub"]);
	}
	let tombstones = entities::device_state_tombstone::Entity::find()
		.all(db)
		.await?;
	assert!(tombstones.is_empty(), "peers were told to delete");

	// The folder that was indexed is really empty.
	set(folder, Some(real)).await?;
	handle.reindex().await?;
	assert!(indexed_names(&handle).await?.is_empty());
	harness.shutdown().await
}

/// Only new and changed files were queued for hashing, so the ones a shallow scan had recorded
/// stayed without a content identity.
#[tokio::test]
async fn a_rescan_with_a_deeper_mode_hashes_files_that_did_not_change() -> Result<()> {
	let harness = IndexingHarnessBuilder::new("deeper_mode")
		.disable_watcher()
		.build()
		.await?;
	let location = harness.create_test_location("root").await?;
	location.write_file("a.txt", "a").await?;
	location.write_file("sub/b.txt", "b").await?;
	location.write_file("empty.txt", "").await?;
	let handle = location.index("Root", IndexMode::Shallow).await?;
	let hashed = async || -> Result<Vec<String>> {
		let mut names: Vec<_> = handle
			.get_all_entries()
			.await?
			.into_iter()
			.filter(|entry| entry.content_id.is_some())
			.map(|entry| entry.name)
			.collect();
		names.sort();
		Ok(names)
	};
	handle.reindex().await?;
	assert!(hashed().await?.is_empty(), "a shallow scan hashes nothing");

	entities::location::Entity::update_many()
		.col_expr(
			entities::location::Column::IndexMode,
			Expr::value("content"),
		)
		.exec(harness.library.db().conn())
		.await?;
	handle.reindex().await?;
	assert_eq!(hashed().await?, ["a", "b"]);
	harness.shutdown().await
}

/// An empty folder inside a location can be what a missing disk left behind, as for the folder
/// that a scan starts at. A folder that was deleted and created again looks the same, until a file
/// is in it (INDEX-017).
#[cfg(target_os = "linux")]
#[tokio::test]
async fn an_empty_folder_inside_a_location_is_no_proof_until_a_file_is_in_it() -> Result<()> {
	let harness = IndexingHarnessBuilder::new("empty_inner_folder")
		.disable_watcher()
		.build()
		.await?;
	let location = harness.create_test_location("root").await?;
	location.write_file("a.txt", "a").await?;
	location.write_file("sub/b.txt", "b").await?;
	location.write_file("sub/deep/c.txt", "c").await?;
	let handle = location.index("Root", IndexMode::Shallow).await?;
	let sub = handle.path.join("sub");
	let empty_sub = || -> Result<()> {
		std::fs::remove_dir_all(sub.join("deep"))?;
		Ok(std::fs::remove_file(sub.join("b.txt"))?)
	};
	let all = ["a.txt", "b.txt", "c.txt", "deep", "sub"];

	// A folder with another number than the indexed one. A disk can give out the old number again.
	empty_sub()?;
	harness
		.library
		.db()
		.conn()
		.execute_unprepared("UPDATE entries SET inode = inode + 1 WHERE name = 'sub'")
		.await?;
	for _ in 0..2 {
		handle.reindex().await?;
		assert_eq!(indexed_names(&handle).await?, all);
	}
	handle.write_file("sub/new.txt", "new").await?;
	handle.reindex().await?;
	let expected = ["a.txt", "new.txt", "sub"];
	assert_eq!(indexed_names(&handle).await?, expected);

	// The folder that was indexed is really empty.
	std::fs::remove_file(sub.join("new.txt"))?;
	handle.reindex().await?;
	assert_eq!(indexed_names(&handle).await?, ["a.txt", "sub"]);
	harness.shutdown().await
}

/// A folder sorted by type was sorted by name. It groups the files by extension, whatever its
/// case, as a search does (SEARCH-006, INDEX-017).
#[tokio::test]
async fn a_listing_sorted_by_type_groups_the_extensions() -> Result<()> {
	use wing_core::{
		domain::WingPath,
		infra::{api::SessionContext, query::LibraryQuery},
		ops::{
			files::query::directory_listing::{
				DirectoryListingInput, DirectoryListingQuery, DirectorySortBy,
			},
			search::input::SortDirection,
		},
	};

	let harness = IndexingHarnessBuilder::new("sort_by_type")
		.disable_watcher()
		.build()
		.await?;
	let location = harness.create_test_location("root").await?;
	for file in ["b.txt", "A.TXT", "e.Jpg", "c.jpg", "d", "zoo/x", "Attic/x"] {
		location.write_file(file, file).await?;
	}
	let handle = location.index("Root", IndexMode::Shallow).await?;
	let device = harness.core.device.to_device()?;
	let outside = tempfile::tempdir()?;
	for file in ["b.txt", "A.TXT", "e.Jpg", "c.jpg", "d"] {
		std::fs::write(outside.path().join(file), file)?;
	}
	for folder in ["zoo", "Attic"] {
		std::fs::create_dir(outside.path().join(folder))?;
	}
	for (indexed, path) in [(true, handle.path.clone()), (false, outside.path().into())] {
		for (direction, expected) in [
			(
				SortDirection::Asc,
				["Attic", "zoo", "d", "c", "e", "A", "b"],
			),
			(
				SortDirection::Desc,
				["Attic", "zoo", "A", "b", "c", "e", "d"],
			),
		] {
			for folders_first in [true, false] {
				let listing = DirectoryListingQuery::from_input(DirectoryListingInput {
					path: WingPath::local(&path),
					folders_first: Some(folders_first),
					limit: None,
					include_hidden: None,
					sort_by: DirectorySortBy::Type,
					sort_direction: Some(direction.clone()),
				})
				.map_err(anyhow::Error::msg)?;
				let session = SessionContext::device_session(device.id, device.name.clone())
					.with_library(harness.library.id());
				let context = harness.core.context.clone();
				let names: Vec<_> = tokio::time::timeout(LIMIT, async {
					loop {
						// A folder outside the index answers with what was read so far.
						let files = listing
							.clone()
							.execute(context.clone(), session.clone())
							.await?
							.files;
						if files.len() == expected.len() {
							return anyhow::Ok(files.into_iter().map(|file| file.name).collect());
						}
						tokio::time::sleep(Duration::from_millis(50)).await;
					}
				})
				.await??;
				assert_eq!(
					names, expected,
					"indexed: {indexed}, folders first: {folders_first}, {direction:?}"
				);
			}
		}
	}
	harness.shutdown().await
}

/// The first scan of a location without policies used the built-in rules, so the next one, with
/// the rules of the library, added or removed files that nobody had touched.
#[tokio::test]
async fn the_first_scan_uses_the_rules_of_the_library() -> Result<()> {
	let harness = IndexingHarnessBuilder::new("library_rules")
		.disable_watcher()
		.build()
		.await?;
	harness
		.library
		.update_config(|config| {
			config.settings.indexer.no_hidden = true;
			config.settings.indexer.no_dev_dirs = false;
		})
		.await?;
	let location = harness.create_test_location("root").await?;
	location.write_file("a.txt", "a").await?;
	location.write_file(".hidden", "b").await?;
	location.write_file("node_modules/c.js", "c").await?;
	let handle = location.index("Root", IndexMode::Shallow).await?;
	let expected = ["a.txt", "c.js", "node_modules"];
	assert_eq!(indexed_names(&handle).await?, expected, "first scan");

	let rescan = LocationRescanAction::new(LocationRescanInput {
		location_id: handle.uuid,
		full_rescan: false,
	});
	let output = rescan
		.execute(harness.library.clone(), harness.core.context.clone())
		.await?;
	let jobs = harness.library.jobs();
	tokio::time::timeout(LIMIT, async {
		loop {
			let job = jobs.get_job_info(output.job_id).await?;
			let status = job.context("the rescan is not listed")?.status;
			if status.is_terminal() {
				anyhow::ensure!(
					status == JobStatus::Completed,
					"the rescan ended {status:?}"
				);
				return Ok(());
			}
			tokio::time::sleep(Duration::from_millis(50)).await;
		}
	})
	.await??;
	assert_eq!(indexed_names(&handle).await?, expected, "rescan");

	// Scans of a single folder, by the watcher or an action, follow the same rules.
	handle.write_file("node_modules/lib/d.js", "d").await?;
	handle.write_file("node_modules/.cache", "e").await?;
	scan_folder(&harness, &handle, "node_modules").await?;
	let expected = ["a.txt", "c.js", "d.js", "lib", "node_modules"];
	assert_eq!(indexed_names(&handle).await?, expected, "folder scan");
	harness.shutdown().await
}
