//! Real-Time Sync Integration Test
//!
//! Automated testing of sync scenarios with two devices (Alice & Bob).
//! Each test run captures complete snapshots for analysis.
//!
//! ## Features
//! - Pre-paired devices (Alice & Bob)
//! - Indexes repository paths and generated fixture trees
//! - Event-driven architecture
//! - Captures sync logs, databases, and event bus events
//! - Timestamped snapshot folders for each run
//!
//! ## Running Tests
//! ```bash
//! cargo test -p wing-core --test sync_realtime_test -- --test-threads=1 --nocapture
//! ```

mod helpers;

use helpers::TwoDeviceHarnessBuilder;
use sea_orm::{ColumnTrait, EntityTrait, PaginatorTrait, QueryFilter};
use tokio::time::Duration;
use wing_core::infra::db::entities;

#[tokio::test]
async fn test_sync_waits_for_content_links() -> anyhow::Result<()> {
	use sea_orm::{ActiveModelTrait, Set};
	use wing_core::infra::sync::{fk_mapper::convert_fk_to_uuid, Syncable};

	let harness = TwoDeviceHarnessBuilder::new("content_links")
		.await?
		.build()
		.await?;
	let files = tempfile::tempdir()?;
	tokio::fs::write(files.path().join("content.txt"), "content").await?;
	harness
		.add_and_index_location_alice(files.path().to_str().unwrap(), "content")
		.await?;
	harness.wait_for_sync(Duration::from_secs(30)).await?;

	let entry = entities::entry::Entity::find()
		.filter(entities::entry::Column::ContentId.is_not_null())
		.one(harness.library_bob.db().conn())
		.await?
		.ok_or_else(|| anyhow::anyhow!("Synced file has no content link"))?;
	let mut unhashed = entry.to_sync_json()?;
	for mapping in entities::entry::Model::foreign_key_mappings() {
		convert_fk_to_uuid(&mut unhashed, &mapping, harness.library_bob.db().conn()).await?;
	}
	unhashed["content_uuid"] = serde_json::Value::Null;
	entities::entry::Model::apply_state_change(unhashed.clone(), harness.library_bob.db().conn())
		.await?;
	assert_eq!(
		entities::entry::Entity::find_by_id(entry.id)
			.one(harness.library_bob.db().conn())
			.await?
			.unwrap()
			.content_id,
		entry.content_id,
		"Replayed discovery state erased the content link"
	);
	let mut unlinked: entities::entry::ActiveModel = entry.clone().into();
	unlinked.content_id = Set(None);
	unlinked.update(harness.library_bob.db().conn()).await?;

	// Matching row counts do not prove that the later content-link updates arrived.
	let error = harness
		.wait_for_sync(Duration::from_secs(5))
		.await
		.expect_err("Sync completed before the content link arrived");
	assert!(error.to_string().contains("Sync timeout"));
	let mut restored: entities::entry::ActiveModel = entry.clone().into();
	restored.content_id = Set(entry.content_id);
	restored.update(harness.library_bob.db().conn()).await?;
	harness.wait_for_sync(Duration::from_secs(30)).await?;
	unhashed["size"] = (entry.size + 1).into();
	entities::entry::Model::apply_state_change(unhashed, harness.library_bob.db().conn()).await?;
	assert!(entities::entry::Entity::find_by_id(entry.id)
		.one(harness.library_bob.db().conn())
		.await?
		.unwrap()
		.content_id
		.is_none());
	Ok(())
}

//
// TEST SCENARIOS
//

/// Test: Location indexed on Alice, syncs to Bob in real-time
#[tokio::test]
async fn test_realtime_sync_alice_to_bob() -> anyhow::Result<()> {
	let harness = TwoDeviceHarnessBuilder::new("realtime_alice_to_bob")
		.await?
		.collect_events(true)
		.collect_sync_events(true)
		.build()
		.await?;

	// Phase 1: Add location on Alice
	tracing::info!("=== Phase 1: Adding location on Alice ===");

	// Keep enough files and nested folders for multiple sync batches without
	// depending on ignored files, build artifacts or checkout size.
	let fixture = tempfile::tempdir()?;
	for directory in 0..16 {
		let path = fixture
			.path()
			.join(format!("group-{directory:02}"))
			.join("nested");
		std::fs::create_dir_all(&path)?;
		for file in 0..32 {
			std::fs::write(
				path.join(format!("file-{file:02}.txt")),
				format!("content {directory} {file}"),
			)?;
		}
	}
	let test_path = fixture.path();
	let location_uuid = harness
		.add_and_index_location_alice(test_path.to_str().unwrap(), "fixture")
		.await?;

	tracing::info!(
		location_uuid = %location_uuid,
		"Location and root entry created on Alice"
	);

	// Small delay for initial sync
	tokio::time::sleep(Duration::from_millis(500)).await;

	// Phase 2: Sync to Bob
	tracing::info!("=== Phase 2: Syncing to Bob ===");

	let sync_result = harness.wait_for_sync(Duration::from_secs(120)).await;

	// Always capture snapshot
	tracing::info!("=== Phase 3: Capturing snapshot ===");
	harness.capture_snapshot("final_state").await?;

	// Check sync result
	sync_result?;

	// Phase 4: Verify data on Bob
	tracing::info!("=== Phase 4: Verifying sync ===");

	let entries_alice = entities::entry::Entity::find()
		.count(harness.library_alice.db().conn())
		.await?;
	let entries_bob = entities::entry::Entity::find()
		.count(harness.library_bob.db().conn())
		.await?;

	let content_ids_alice = entities::content_identity::Entity::find()
		.count(harness.library_alice.db().conn())
		.await?;
	let content_ids_bob = entities::content_identity::Entity::find()
		.count(harness.library_bob.db().conn())
		.await?;

	tracing::info!(
		entries_alice = entries_alice,
		entries_bob = entries_bob,
		content_ids_alice = content_ids_alice,
		content_ids_bob = content_ids_bob,
		"Final counts"
	);

	// Assertions
	let entry_diff = (entries_alice as i64 - entries_bob as i64).abs();
	assert!(
		entry_diff <= 5,
		"Entry count mismatch: Alice {}, Bob {} (diff: {})",
		entries_alice,
		entries_bob,
		entry_diff
	);

	let content_diff = (content_ids_alice as i64 - content_ids_bob as i64).abs();
	assert!(
		content_diff <= 5,
		"Content identity mismatch: Alice {}, Bob {} (diff: {})",
		content_ids_alice,
		content_ids_bob,
		content_diff
	);

	// Check content_id linkage
	let orphaned_content_bob = entities::entry::Entity::find()
		.filter(entities::entry::Column::Kind.eq(0))
		.filter(entities::entry::Column::Size.gt(0))
		.filter(entities::entry::Column::ContentId.is_null())
		.count(harness.library_bob.db().conn())
		.await?;

	let total_files = entities::entry::Entity::find()
		.filter(entities::entry::Column::Kind.eq(0))
		.filter(entities::entry::Column::Size.gt(0))
		.count(harness.library_bob.db().conn())
		.await?;

	assert!(
		total_files >= 512,
		"Fixture files did not all reach Bob: {total_files}"
	);

	let max_allowed_orphaned_content = ((total_files as f64) * 0.05).ceil() as u64;

	assert!(
		orphaned_content_bob <= max_allowed_orphaned_content,
		"Too many files without content_id on Bob: {}/{} ({:.1}%)",
		orphaned_content_bob,
		total_files,
		(orphaned_content_bob as f64 / total_files as f64) * 100.0
	);

	// CRITICAL: Check for orphaned parent_id entries (the actual sync bug)
	// Files and subdirectories should NEVER have NULL parent_id (except location roots)
	let orphaned_hierarchy_bob = entities::entry::Entity::find()
		.filter(entities::entry::Column::ParentId.is_null())
		.filter(entities::entry::Column::Kind.eq(0)) // Files only
		.count(harness.library_bob.db().conn())
		.await?;

	assert_eq!(
		orphaned_hierarchy_bob, 0,
		"SYNC BUG: Found {} files with NULL parent_id on Bob (should be 0). \
		This indicates batch FK remapping failed because children arrived before parents.",
		orphaned_hierarchy_bob
	);

	// Check for broken parent_id references (parent doesn't exist)
	use sea_orm::FromQueryResult;

	#[derive(Debug, FromQueryResult)]
	struct BrokenParentCount {
		broken_count: i64,
	}

	let broken_parent_check = sea_orm::Statement::from_sql_and_values(
		sea_orm::DbBackend::Sqlite,
		r#"
			SELECT COUNT(*) as broken_count
			FROM entries e1
			WHERE e1.parent_id IS NOT NULL
			  AND e1.kind = 0
			  AND NOT EXISTS (
				SELECT 1 FROM entries e2 WHERE e2.id = e1.parent_id
			  )
		"#,
		vec![],
	);

	let broken_result = BrokenParentCount::find_by_statement(broken_parent_check)
		.one(harness.library_bob.db().conn())
		.await?;

	if let Some(result) = broken_result {
		assert_eq!(
			result.broken_count, 0,
			"SYNC BUG: Found {} files on Bob with parent_id pointing to non-existent parent. \
			This indicates batch FK remapping failed because children arrived before parents.",
			result.broken_count
		);
	}

	// Check for duplicate path entries (same parent + name, different UUID)
	#[derive(Debug, FromQueryResult)]
	struct DuplicatePathCount {
		dup_count: i64,
	}

	let duplicate_path_check = sea_orm::Statement::from_sql_and_values(
		sea_orm::DbBackend::Sqlite,
		r#"
			SELECT COUNT(*) as dup_count
			FROM (
				SELECT parent_id, name, extension, COUNT(*) as cnt
				FROM entries
				WHERE kind = 0 AND parent_id IS NOT NULL
				GROUP BY parent_id, name, extension
				HAVING COUNT(*) > 1
			)
		"#,
		vec![],
	);

	let dup_path_result = DuplicatePathCount::find_by_statement(duplicate_path_check)
		.one(harness.library_bob.db().conn())
		.await?;

	if let Some(result) = dup_path_result {
		assert_eq!(
			result.dup_count, 0,
			"SYNC BUG: Found {} files on Bob with same path but different UUIDs. \
			This indicates entries were re-created instead of updated.",
			result.dup_count
		);
	}

	// CRITICAL: Check directory_paths table synchronization
	// This is the materialized path cache used for navigation queries
	let dirs_alice = entities::entry::Entity::find()
		.filter(entities::entry::Column::Kind.eq(1)) // Directories only
		.count(harness.library_alice.db().conn())
		.await?;
	let dirs_bob = entities::entry::Entity::find()
		.filter(entities::entry::Column::Kind.eq(1))
		.count(harness.library_bob.db().conn())
		.await?;

	let dir_paths_alice = entities::directory_paths::Entity::find()
		.count(harness.library_alice.db().conn())
		.await?;
	let dir_paths_bob = entities::directory_paths::Entity::find()
		.count(harness.library_bob.db().conn())
		.await?;

	tracing::info!(
		dirs_alice = dirs_alice,
		dirs_bob = dirs_bob,
		dir_paths_alice = dir_paths_alice,
		dir_paths_bob = dir_paths_bob,
		"Directory paths counts"
	);

	// Each directory should have a corresponding directory_paths entry
	// Allow small diff for timing (directories created but paths not yet materialized)
	let dir_path_diff_alice = (dirs_alice as i64 - dir_paths_alice as i64).abs();
	let dir_path_diff_bob = (dirs_bob as i64 - dir_paths_bob as i64).abs();

	assert!(
		dir_path_diff_alice <= 2,
		"SYNC BUG: Alice has {} directories but only {} directory_paths entries (diff: {}). \
		Directories are missing materialized paths.",
		dirs_alice,
		dir_paths_alice,
		dir_path_diff_alice
	);

	assert!(
		dir_path_diff_bob <= 2,
		"SYNC BUG: Bob has {} directories but only {} directory_paths entries (diff: {}). \
		This is why navigation fails for synced locations - paths aren't materialized during sync!",
		dirs_bob,
		dir_paths_bob,
		dir_path_diff_bob
	);

	// Verify that directory_paths entries can be joined to actual directories
	#[derive(Debug, FromQueryResult)]
	struct OrphanedPathCount {
		orphaned_count: i64,
	}

	let orphaned_paths_check = sea_orm::Statement::from_sql_and_values(
		sea_orm::DbBackend::Sqlite,
		r#"
			SELECT COUNT(*) as orphaned_count
			FROM directory_paths dp
			WHERE NOT EXISTS (
				SELECT 1 FROM entries e
				WHERE e.id = dp.entry_id AND e.kind = 1
			)
		"#,
		vec![],
	);

	let orphaned_paths_bob = OrphanedPathCount::find_by_statement(orphaned_paths_check)
		.one(harness.library_bob.db().conn())
		.await?;

	if let Some(result) = orphaned_paths_bob {
		assert_eq!(
			result.orphaned_count, 0,
			"SYNC BUG: Found {} directory_paths entries on Bob pointing to non-existent directories",
			result.orphaned_count
		);
	}

	Ok(())
}

/// Test: Location indexed on Bob, syncs to Alice (reverse direction)
#[tokio::test]
async fn test_realtime_sync_bob_to_alice() -> anyhow::Result<()> {
	let harness = TwoDeviceHarnessBuilder::new("realtime_bob_to_alice")
		.await?
		.build()
		.await?;

	// Add location on Bob (reverse direction)
	// Use WingDrive crates directory for deterministic testing
	let project_root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
		.parent()
		.unwrap()
		.to_path_buf();
	let crates_path = project_root.join("crates");
	harness
		.add_and_index_location_bob(crates_path.to_str().unwrap(), "crates")
		.await?;

	// Wait for sync
	harness.wait_for_sync(Duration::from_secs(60)).await?;

	// Capture snapshot
	harness.capture_snapshot("final_state").await?;

	// Verify bidirectional sync works
	let entries_alice = entities::entry::Entity::find()
		.count(harness.library_alice.db().conn())
		.await?;
	let entries_bob = entities::entry::Entity::find()
		.count(harness.library_bob.db().conn())
		.await?;

	let diff = (entries_alice as i64 - entries_bob as i64).abs();
	assert!(
		diff <= 5,
		"Bidirectional sync failed: Alice {}, Bob {} (diff: {})",
		entries_alice,
		entries_bob,
		diff
	);

	// Check for orphaned parent_id on Alice (reverse direction)
	let orphaned_alice = entities::entry::Entity::find()
		.filter(entities::entry::Column::ParentId.is_null())
		.filter(entities::entry::Column::Kind.eq(0))
		.count(harness.library_alice.db().conn())
		.await?;

	assert_eq!(
		orphaned_alice, 0,
		"SYNC BUG: Found {} files with NULL parent_id on Alice (should be 0)",
		orphaned_alice
	);

	// Check directory_paths synchronization on Alice
	let dirs_alice = entities::entry::Entity::find()
		.filter(entities::entry::Column::Kind.eq(1))
		.count(harness.library_alice.db().conn())
		.await?;
	let dir_paths_alice = entities::directory_paths::Entity::find()
		.count(harness.library_alice.db().conn())
		.await?;

	let dir_path_diff_alice = (dirs_alice as i64 - dir_paths_alice as i64).abs();
	assert!(
		dir_path_diff_alice <= 2,
		"SYNC BUG: Alice has {} directories but only {} directory_paths entries (diff: {}). \
		Paths not materialized during sync from Bob.",
		dirs_alice,
		dir_paths_alice,
		dir_path_diff_alice
	);

	Ok(())
}

/// Test: Concurrent indexing on both devices
#[tokio::test]
async fn test_concurrent_indexing() -> anyhow::Result<()> {
	let harness = TwoDeviceHarnessBuilder::new("concurrent_indexing")
		.await?
		.build()
		.await?;

	// Add different locations on both devices simultaneously
	// Use WingDrive source code for deterministic testing
	let project_root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
		.parent()
		.unwrap()
		.to_path_buf();
	let core_path = project_root.join("core");
	let apps_path = project_root.join("apps");

	// Start indexing on both
	let alice_task = harness.add_and_index_location_alice(core_path.to_str().unwrap(), "core");
	let bob_task = harness.add_and_index_location_bob(apps_path.to_str().unwrap(), "apps");

	// Wait for both
	tokio::try_join!(alice_task, bob_task)?;

	// Sync
	harness.wait_for_sync(Duration::from_secs(60)).await?;

	// Capture snapshot
	harness.capture_snapshot("final_state").await?;

	// Verify both locations exist on both devices
	let locations_alice = entities::location::Entity::find()
		.count(harness.library_alice.db().conn())
		.await?;
	let locations_bob = entities::location::Entity::find()
		.count(harness.library_bob.db().conn())
		.await?;

	assert_eq!(locations_alice, 2, "Alice should have 2 locations");
	assert_eq!(locations_bob, 2, "Bob should have 2 locations");

	// Check for orphaned parent_id on both devices
	let orphaned_alice = entities::entry::Entity::find()
		.filter(entities::entry::Column::ParentId.is_null())
		.filter(entities::entry::Column::Kind.eq(0))
		.count(harness.library_alice.db().conn())
		.await?;
	let orphaned_bob = entities::entry::Entity::find()
		.filter(entities::entry::Column::ParentId.is_null())
		.filter(entities::entry::Column::Kind.eq(0))
		.count(harness.library_bob.db().conn())
		.await?;

	assert_eq!(
		orphaned_alice, 0,
		"SYNC BUG: Found {} files with NULL parent_id on Alice",
		orphaned_alice
	);
	assert_eq!(
		orphaned_bob, 0,
		"SYNC BUG: Found {} files with NULL parent_id on Bob",
		orphaned_bob
	);

	// Check directory_paths synchronization on both devices
	let dirs_alice = entities::entry::Entity::find()
		.filter(entities::entry::Column::Kind.eq(1))
		.count(harness.library_alice.db().conn())
		.await?;
	let dirs_bob = entities::entry::Entity::find()
		.filter(entities::entry::Column::Kind.eq(1))
		.count(harness.library_bob.db().conn())
		.await?;
	let dir_paths_alice = entities::directory_paths::Entity::find()
		.count(harness.library_alice.db().conn())
		.await?;
	let dir_paths_bob = entities::directory_paths::Entity::find()
		.count(harness.library_bob.db().conn())
		.await?;

	let dir_path_diff_alice = (dirs_alice as i64 - dir_paths_alice as i64).abs();
	let dir_path_diff_bob = (dirs_bob as i64 - dir_paths_bob as i64).abs();

	assert!(
		dir_path_diff_alice <= 2,
		"SYNC BUG: Alice has {} directories but only {} directory_paths entries (diff: {})",
		dirs_alice,
		dir_paths_alice,
		dir_path_diff_alice
	);
	assert!(
		dir_path_diff_bob <= 2,
		"SYNC BUG: Bob has {} directories but only {} directory_paths entries (diff: {})",
		dirs_bob,
		dir_paths_bob,
		dir_path_diff_bob
	);

	Ok(())
}

/// Test: Content identity linkage syncs correctly
#[tokio::test]
async fn test_content_identity_linkage() -> anyhow::Result<()> {
	let harness = TwoDeviceHarnessBuilder::new("content_identity_linkage")
		.await?
		.build()
		.await?;

	// Index on Alice
	// Use WingDrive docs directory for deterministic testing
	let project_root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
		.parent()
		.unwrap()
		.to_path_buf();
	let docs_path = project_root.join("docs");
	harness
		.add_and_index_location_alice(docs_path.to_str().unwrap(), "docs")
		.await?;

	// Wait for content identification to complete
	tokio::time::sleep(Duration::from_secs(5)).await;

	// Sync
	harness.wait_for_sync(Duration::from_secs(60)).await?;

	// Capture snapshot
	harness.capture_snapshot("final_state").await?;

	// Verify content_id linkage on Bob
	let files_with_content_alice = entities::entry::Entity::find()
		.filter(entities::entry::Column::Kind.eq(0))
		.filter(entities::entry::Column::Size.gt(0))
		.filter(entities::entry::Column::ContentId.is_not_null())
		.count(harness.library_alice.db().conn())
		.await?;

	let files_with_content_bob = entities::entry::Entity::find()
		.filter(entities::entry::Column::Kind.eq(0))
		.filter(entities::entry::Column::Size.gt(0))
		.filter(entities::entry::Column::ContentId.is_not_null())
		.count(harness.library_bob.db().conn())
		.await?;

	tracing::info!(
		alice_linked = files_with_content_alice,
		bob_linked = files_with_content_bob,
		"Content_id linkage counts"
	);

	// At least 90% of files should have content_id on Bob
	let target = (files_with_content_alice * 9) / 10;
	assert!(
		files_with_content_bob >= target,
		"Content_id linkage too low on Bob: {}/{} (expected at least {})",
		files_with_content_bob,
		files_with_content_alice,
		target
	);

	// Check for orphaned parent_id
	let orphaned_bob = entities::entry::Entity::find()
		.filter(entities::entry::Column::ParentId.is_null())
		.filter(entities::entry::Column::Kind.eq(0))
		.count(harness.library_bob.db().conn())
		.await?;

	assert_eq!(
		orphaned_bob, 0,
		"SYNC BUG: Found {} files with NULL parent_id on Bob",
		orphaned_bob
	);

	// Check directory_paths synchronization
	let dirs_bob = entities::entry::Entity::find()
		.filter(entities::entry::Column::Kind.eq(1))
		.count(harness.library_bob.db().conn())
		.await?;
	let dir_paths_bob = entities::directory_paths::Entity::find()
		.count(harness.library_bob.db().conn())
		.await?;

	let dir_path_diff_bob = (dirs_bob as i64 - dir_paths_bob as i64).abs();
	assert!(
		dir_path_diff_bob <= 2,
		"SYNC BUG: Bob has {} directories but only {} directory_paths entries (diff: {}). \
		Navigation will fail for synced locations without materialized paths.",
		dirs_bob,
		dir_paths_bob,
		dir_path_diff_bob
	);

	Ok(())
}

/// Polls `check` until it holds or `timeout` passes.
async fn eventually<F, Fut>(timeout: Duration, mut check: F) -> bool
where
	F: FnMut() -> Fut,
	Fut: std::future::Future<Output = bool>,
{
	let deadline = tokio::time::Instant::now() + timeout;
	while tokio::time::Instant::now() < deadline {
		if check().await {
			return true;
		}
		tokio::time::sleep(Duration::from_millis(200)).await;
	}
	false
}

/// Updates and deletions of device-owned entries reach the peer in real time.
///
/// Entries sync as their full state. An update stayed local, so a file still being written
/// when it was indexed kept its partial size on every peer; a deletion went out as the
/// entry's last state, so peers kept deleted files forever.
#[tokio::test]
async fn test_entry_updates_and_deletions_reach_the_peer() -> anyhow::Result<()> {
	use sea_orm::{ActiveModelTrait, Set};
	use wing_core::infra::sync::ChangeType;

	let harness = TwoDeviceHarnessBuilder::new("realtime_updates_deletions")
		.await?
		.build()
		.await?;

	let fixture = tempfile::tempdir()?;
	for i in 0..3 {
		std::fs::write(fixture.path().join(format!("note-{i}.txt")), "content")?;
	}
	harness
		.add_and_index_location_alice(fixture.path().to_str().unwrap(), "fixture")
		.await?;
	harness.wait_for_sync(Duration::from_secs(60)).await?;

	let alice = harness.library_alice.db().conn();
	let bob = harness.library_bob.db().conn();
	let named = |name: &str| {
		entities::entry::Entity::find().filter(entities::entry::Column::Name.eq(name.to_string()))
	};
	assert!(
		named("note-0").one(bob).await?.is_some(),
		"note-0 never reached Bob"
	);

	// A file that grew after it was indexed.
	let note = named("note-0").one(alice).await?.expect("note-0 indexed");
	let mut grown: entities::entry::ActiveModel = note.into();
	grown.size = Set(4096);
	let grown = grown.update(alice).await?;
	harness
		.library_alice
		.sync_model_with_db(&grown, ChangeType::Update, alice)
		.await?;
	assert!(
		eventually(Duration::from_secs(30), || async {
			named("note-0")
				.one(bob)
				.await
				.ok()
				.flatten()
				.map(|e| e.size)
				== Some(4096)
		})
		.await,
		"Bob kept the old size of note-0"
	);

	// A deleted file.
	let gone = named("note-1").one(alice).await?.expect("note-1 indexed");
	harness
		.library_alice
		.sync_models_batch(std::slice::from_ref(&gone), ChangeType::Delete, alice)
		.await?;
	entities::entry::Entity::delete_by_id(gone.id)
		.exec(alice)
		.await?;
	assert!(
		eventually(Duration::from_secs(30), || async {
			matches!(named("note-1").one(bob).await, Ok(None))
		})
		.await,
		"Bob kept note-1 after Alice deleted it"
	);
	let tombstones = entities::device_state_tombstone::Entity::find()
		.filter(entities::device_state_tombstone::Column::RecordUuid.eq(gone.uuid.unwrap()))
		.count(alice)
		.await?;
	assert_eq!(tombstones, 1, "Alice recorded no tombstone for note-1");

	// The untouched file is still there.
	assert!(named("note-2").one(bob).await?.is_some());
	Ok(())
}

/// A file the watcher sees reaches the peer with its content identity, and later
/// changes to it apply there.
///
/// The watcher linked a new content identity without sending it. The peer got the entry
/// update that pointed to it, held it for the missing dependency, and kept the file's
/// first size forever.
#[tokio::test]
async fn test_watcher_content_links_reach_the_peer() -> anyhow::Result<()> {
	use wing_core::ops::indexing::change_detection::{ChangeHandler, DatabaseAdapter};
	use wing_core::ops::indexing::state::{DirEntry, EntryKind};

	let harness = TwoDeviceHarnessBuilder::new("watcher_content_links")
		.await?
		.build()
		.await?;

	let fixture = tempfile::tempdir()?;
	std::fs::write(fixture.path().join("seed.txt"), "seed")?;
	let location = harness
		.add_and_index_location_alice(fixture.path().to_str().unwrap(), "fixture")
		.await?;
	harness.wait_for_sync(Duration::from_secs(60)).await?;

	let mut adapter = DatabaseAdapter::new(
		harness.core_alice.context.clone(),
		harness.library_alice.id(),
		location,
		fixture.path(),
		None,
	)
	.await?;
	let dir_entry = |path: std::path::PathBuf| -> anyhow::Result<DirEntry> {
		let metadata = std::fs::metadata(&path)?;
		Ok(DirEntry {
			path,
			kind: EntryKind::File,
			size: metadata.len(),
			modified: metadata.modified().ok(),
			created: None,
			inode: None,
		})
	};

	// A file created after the scan, as the watcher handles it.
	let path = fixture.path().join("watched.txt");
	std::fs::write(&path, "only seen by the watcher")?;
	let entry = adapter
		.create(&dir_entry(path.clone())?, fixture.path())
		.await?;
	adapter.run_processors(&entry, true).await?;

	let bob = harness.library_bob.db().conn();
	let named = || {
		entities::entry::Entity::find()
			.filter(entities::entry::Column::Name.eq("watched".to_string()))
	};
	assert!(
		eventually(Duration::from_secs(30), || async {
			named()
				.one(bob)
				.await
				.ok()
				.flatten()
				.is_some_and(|e| e.content_id.is_some())
		})
		.await,
		"watched.txt reached Bob without its content identity"
	);

	// The file grows: the update must apply on Bob, not wait for a dependency. Bob has no content
	// for the new size until Alice hashed the file, instead of the one of the old bytes.
	let first = named().one(bob).await?.unwrap().content_id;
	std::fs::write(&path, "only seen by the watcher, now longer")?;
	let grown = dir_entry(path.clone())?;
	assert!(adapter.update(&entry, &grown).await?);
	assert!(
		eventually(Duration::from_secs(30), || async {
			named()
				.one(bob)
				.await
				.ok()
				.flatten()
				.is_some_and(|file| file.size == grown.size as i64 && file.content_id.is_none())
		})
		.await,
		"Bob kept the first size or the first content of watched.txt"
	);
	adapter.run_processors(&entry, false).await?;
	assert!(
		eventually(Duration::from_secs(30), || async {
			let file = named().one(bob).await.ok().flatten();
			file.is_some_and(|file| file.content_id.is_some() && file.content_id != first)
		})
		.await,
		"Bob never got the new content of watched.txt"
	);
	// Only the time changes, and the same bytes lead back to the same content.
	let second = named().one(bob).await?.unwrap();
	std::fs::File::options()
		.write(true)
		.open(&path)?
		.set_modified(std::time::SystemTime::now() + Duration::from_secs(5))?;
	assert!(adapter.update(&entry, &dir_entry(path.clone())?).await?);
	adapter.run_processors(&entry, false).await?;
	assert!(
		eventually(Duration::from_secs(30), || async {
			let file = named().one(bob).await.ok().flatten();
			file.is_some_and(|file| {
				file.modified_at > second.modified_at && file.content_id == second.content_id
			})
		})
		.await,
		"Bob lost the content of a file that was only touched"
	);
	for (device, db) in [("Alice", harness.library_alice.db().conn()), ("Bob", bob)] {
		let count = async |id: i32| -> anyhow::Result<i32> {
			let content = entities::content_identity::Entity::find_by_id(id)
				.one(db)
				.await?;
			Ok(content.map_or(-1, |content| content.entry_count))
		};
		let now = named().one(db).await?.unwrap().content_id.unwrap();
		assert_eq!(
			count(now).await?,
			1,
			"files with the new content on {device}"
		);
		if device == "Bob" {
			assert_eq!(
				count(first.unwrap()).await?,
				0,
				"files with the old content"
			);
		}
	}
	let original = named().one(bob).await?.unwrap();
	let renamed = fixture.path().join("renamed.txt");
	std::fs::rename(&path, &renamed)?;
	adapter
		.move_entry(&entry, &path, &renamed, fixture.path())
		.await?;
	assert!(
		eventually(Duration::from_secs(30), || async {
			entities::entry::Entity::find_by_id(original.id)
				.one(bob)
				.await
				.ok()
				.flatten()
				.is_some_and(|row| {
					row.name == "renamed"
						&& row.uuid == original.uuid
						&& row.content_id == original.content_id
				})
		})
		.await,
		"Bob must see the new name on the original entry"
	);
	Ok(())
}

/// A volume that is tracked while a location is indexed must reach the peer.
///
/// A location names its volume by UUID. On a device whose volume was not tracked before its
/// first location (the usual case on Android), the volume was inserted without being synced,
/// and the peer kept the location and every entry under it waiting for a record that never
/// came. Desktop devices hid the bug: they track their system volumes when a library opens.
#[tokio::test]
async fn test_volume_tracked_while_indexing_reaches_the_peer() -> anyhow::Result<()> {
	let harness = TwoDeviceHarnessBuilder::new("volume_tracked_while_indexing")
		.await?
		.build()
		.await?;

	// A volume Bob has never seen: the one under the fixture, with its own identity.
	let fixture = tempfile::tempdir()?;
	let mut volume = harness
		.core_alice
		.volumes
		.volume_for_path(fixture.path())
		.await
		.ok_or_else(|| anyhow::anyhow!("no volume detected for the fixture"))?;
	volume.id = uuid::Uuid::new_v4();
	volume.fingerprint.0 = format!("untracked-{}", volume.id);
	volume.device_id = harness.device_alice_id;

	let known_to_bob = entities::volume::Entity::find()
		.filter(entities::volume::Column::Uuid.eq(volume.id))
		.count(harness.library_bob.db().conn())
		.await?;
	assert_eq!(known_to_bob, 0, "the volume must be new to Bob");

	harness
		.core_alice
		.volumes
		.ensure_volume_in_db(&volume, &harness.library_alice)
		.await?;

	let mut synced = None;
	for _ in 0..50 {
		synced = entities::volume::Entity::find()
			.filter(entities::volume::Column::Uuid.eq(volume.id))
			.one(harness.library_bob.db().conn())
			.await?;
		if synced.is_some() {
			break;
		}
		tokio::time::sleep(Duration::from_millis(200)).await;
	}
	let synced = synced.expect("the volume tracked on Alice never reached Bob");
	assert_eq!(synced.fingerprint, volume.fingerprint.0);
	assert_eq!(synced.device_id, harness.device_alice_id);

	Ok(())
}

#[tokio::test]
async fn offline_recovery_waits_for_sync_and_only_the_owner_publishes_changes() -> anyhow::Result<()>
{
	use wing_core::service::{
		stale::{status, trigger, update},
		sync::state::DeviceSyncState,
	};

	let harness = TwoDeviceHarnessBuilder::new("recovery_owner")
		.await?
		.build()
		.await?;
	let files = tempfile::tempdir()?;
	tokio::fs::write(files.path().join("before.txt"), "before").await?;
	let id = harness
		.add_and_index_location_alice(files.path().to_str().unwrap(), "Owned")
		.await?;
	harness.wait_for_sync(Duration::from_secs(30)).await?;
	let alice = &harness.library_alice;
	let bob = &harness.library_bob;
	assert!(entities::location::Entity::find()
		.filter(entities::location::Column::Uuid.eq(id))
		.one(bob.db().conn())
		.await?
		.is_some());
	assert!(trigger(bob, id)
		.await
		.unwrap_err()
		.to_string()
		.contains("not on this device"));
	let peer = alice.sync_service().unwrap().peer_sync();
	tokio::fs::write(files.path().join("recovered.txt"), "after").await?;
	for state in [
		DeviceSyncState::Backfilling {
			peer: harness.device_bob_id,
			progress: 50,
		},
		DeviceSyncState::CatchingUp { buffered_count: 1 },
	] {
		peer.set_state_for_test(state).await;
		assert!(trigger(alice, id)
			.await
			.unwrap_err()
			.to_string()
			.contains("synchronizing"));
		assert!(status(alice, id).await?.status.is_none());
		// Saving the settings wakes the worker, whose check meets the running sync.
		let settings = status(alice, id).await?.settings;
		update(alice, id, settings).await?;
		tokio::time::sleep(Duration::from_millis(500)).await;
		assert!(
			!status(alice, id).await?.pending,
			"a running sync must not queue a rescan"
		);
	}
	peer.set_state_for_test(DeviceSyncState::Ready).await;
	let recover = async || -> anyhow::Result<()> {
		trigger(alice, id).await?;
		tokio::time::timeout(Duration::from_secs(30), async {
			loop {
				match status(alice, id).await?.status.as_deref() {
					Some("completed") => return Ok::<_, anyhow::Error>(()),
					Some("failed") => anyhow::bail!("Owner recovery failed"),
					_ => tokio::time::sleep(Duration::from_millis(50)).await,
				}
			}
		})
		.await??;
		harness.wait_for_sync(Duration::from_secs(30)).await?;
		Ok(())
	};
	recover().await?;
	let mut uuids = Vec::new();
	for library in [alice, bob] {
		let rows = entities::entry::Entity::find()
			.filter(entities::entry::Column::Name.eq("recovered"))
			.all(library.db().conn())
			.await?;
		assert_eq!(rows.len(), 1);
		assert!(rows[0].content_id.is_some());
		uuids.push(rows[0].uuid.unwrap());
	}
	assert_eq!(uuids[0], uuids[1]);
	let by_id =
		|| entities::entry::Entity::find().filter(entities::entry::Column::Uuid.eq(uuids[0]));
	let previous = by_id().one(bob.db().conn()).await?.unwrap().content_id;
	tokio::fs::write(files.path().join("recovered.txt"), "edited while offline").await?;
	tokio::fs::write(files.path().join("before.txt"), "another edit").await?;
	recover().await?;
	let synced = by_id().one(bob.db().conn()).await?.unwrap();
	assert_eq!(synced.size, 20);
	let second = entities::entry::Entity::find()
		.filter(entities::entry::Column::Name.eq("before"))
		.one(bob.db().conn())
		.await?
		.unwrap();
	assert_eq!(second.size, 12);
	assert!(second.content_id.is_some());
	assert!(synced.content_id.is_some() && synced.content_id != previous);
	tokio::fs::remove_file(files.path().join("recovered.txt")).await?;
	recover().await?;
	assert!(by_id().one(bob.db().conn()).await?.is_none());
	Ok(())
}
