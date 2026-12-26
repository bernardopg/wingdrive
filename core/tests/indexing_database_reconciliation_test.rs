//! Targeted coverage for database/indexing reconciliation (COV-04).
//!
//! These tests exercise temp SQLite-backed indexing flows with isolated fixtures:
//! reindex idempotency, tag preservation, rename/delete/subtree reconciliation,
//! hidden entries, symlinks, and concurrent reindex dispatch.

mod helpers;

use anyhow::Result;
use helpers::IndexingHarnessBuilder;
use sea_orm::{ColumnTrait, EntityTrait, PaginatorTrait, QueryFilter};
use std::collections::HashSet;
use uuid::Uuid;
use wing_core::{
	infra::{
		action::LibraryAction,
		db::entities::{entry, entry_closure, tag, user_metadata_tag},
	},
	location::IndexMode,
	ops::tags::{
		apply::{action::ApplyTagsAction, input::ApplyTagsInput},
		create::{action::CreateTagAction, input::CreateTagInput},
	},
};

async fn apply_simple_tag(
	harness: &helpers::IndexingHarness,
	entry_id: i32,
	name: &str,
) -> Result<Uuid> {
	let actions = harness
		.core
		.context
		.get_action_manager()
		.await
		.expect("action manager");
	let tag_id = actions
		.dispatch_library(
			Some(harness.library.id()),
			CreateTagAction::from_input(CreateTagInput::simple(name.into()))
				.map_err(anyhow::Error::msg)?,
		)
		.await?
		.tag_id;
	actions
		.dispatch_library(
			Some(harness.library.id()),
			ApplyTagsAction::from_input(ApplyTagsInput::user_tags_entry(
				vec![entry_id],
				vec![tag_id],
			))
			.map_err(anyhow::Error::msg)?,
		)
		.await?;
	Ok(tag_id)
}

async fn entry_has_user_tag(
	harness: &helpers::IndexingHarness,
	entry_uuid: Uuid,
	tag_uuid: Uuid,
) -> Result<bool> {
	use sea_orm::QuerySelect;
	let db = harness.library.db().conn();
	let metadata_ids: Vec<i32> = wing_core::infra::db::entities::user_metadata::Entity::find()
		.filter(wing_core::infra::db::entities::user_metadata::Column::EntryUuid.eq(entry_uuid))
		.select_only()
		.column(wing_core::infra::db::entities::user_metadata::Column::Id)
		.into_tuple()
		.all(db)
		.await?;
	if metadata_ids.is_empty() {
		return Ok(false);
	}
	let tag_db_id: Option<i32> = tag::Entity::find()
		.filter(tag::Column::Uuid.eq(tag_uuid))
		.select_only()
		.column(tag::Column::Id)
		.into_tuple()
		.one(db)
		.await?;
	let Some(tag_db_id) = tag_db_id else {
		return Ok(false);
	};
	let count = user_metadata_tag::Entity::find()
		.filter(user_metadata_tag::Column::UserMetadataId.is_in(metadata_ids))
		.filter(user_metadata_tag::Column::TagId.eq(tag_db_id))
		.count(db)
		.await?;
	Ok(count > 0)
}

#[tokio::test]
async fn reindex_is_idempotent_and_preserves_user_tags() -> Result<()> {
	let harness = IndexingHarnessBuilder::new("cov04_reindex_idempotent")
		.build()
		.await?;
	let location = harness.create_test_location("loc").await?;
	location.write_file("keep.txt", "hello").await?;
	location.write_file("sub/nested.txt", "world").await?;
	let handle = location.index("Loc", IndexMode::Deep).await?;

	let before = handle.get_all_entries().await?;
	let keep = before
		.iter()
		.find(|e| e.name == "keep")
		.expect("keep.txt indexed");
	let nested = before
		.iter()
		.find(|e| e.name == "nested")
		.expect("nested.txt indexed");
	let tag_id = apply_simple_tag(&harness, keep.id, "cov04-keep").await?;

	handle.reindex().await?;
	let after_first = handle.get_all_entries().await?;
	handle.reindex().await?;
	let after_second = handle.get_all_entries().await?;

	let ids_first: HashSet<i32> = after_first.iter().map(|e| e.id).collect();
	let ids_second: HashSet<i32> = after_second.iter().map(|e| e.id).collect();
	assert_eq!(ids_first, ids_second, "reindex must not duplicate entries");
	assert_eq!(
		after_first.len(),
		after_second.len(),
		"entry count must be stable across reindex"
	);

	let keep_after = after_second
		.iter()
		.find(|e| e.id == keep.id)
		.expect("tagged entry survives reindex");
	assert_eq!(keep_after.uuid, keep.uuid);
	let nested_after = after_second
		.iter()
		.find(|e| e.id == nested.id)
		.expect("nested entry survives reindex");
	assert_eq!(nested_after.uuid, nested.uuid);

	let keep_uuid = keep_after.uuid.expect("indexed entry has uuid");
	assert!(
		entry_has_user_tag(&harness, keep_uuid, tag_id).await?,
		"user tags must survive reindex"
	);

	// Tag row itself should remain present.
	let tag_row = tag::Entity::find()
		.filter(tag::Column::Uuid.eq(tag_id))
		.one(harness.library.db().conn())
		.await?;
	assert!(tag_row.is_some(), "tag row must not be removed by reindex");

	harness.shutdown().await
}

#[tokio::test]
async fn rename_delete_and_subtree_reconcile_database() -> Result<()> {
	let harness = IndexingHarnessBuilder::new("cov04_subtree_reconcile")
		.build()
		.await?;
	let location = harness.create_test_location("loc").await?;
	location.write_file("dir/a.txt", "a").await?;
	location.write_file("dir/b.txt", "b").await?;
	location.write_file("dir/sub/c.txt", "c").await?;
	location.write_file("root.txt", "root").await?;
	let handle = location.index("Loc", IndexMode::Deep).await?;

	handle.verify_closure_table_integrity().await?;

	// Rename directory subtree.
	handle.move_file("dir", "renamed").await?;
	handle.reindex().await?;
	handle.verify_closure_table_integrity().await?;

	let entries = handle.get_all_entries().await?;
	assert!(entries.iter().any(|e| e.name == "renamed"));
	assert!(!entries.iter().any(|e| e.name == "dir"));
	for name in ["a", "b", "c", "sub"] {
		assert!(
			entries.iter().any(|e| e.name == name),
			"subtree entry {name} should survive directory rename"
		);
	}

	// Delete subtree and verify DB rows are gone, not orphaned.
	handle.delete_file("renamed/sub/c.txt").await?;
	std::fs::remove_dir_all(handle.path.join("renamed"))?;
	handle.reindex().await?;
	handle.verify_closure_table_integrity().await?;

	let entries_after = handle.get_all_entries().await?;
	for name in ["renamed", "a", "b", "c", "sub"] {
		assert!(
			!entries_after.iter().any(|e| e.name == name),
			"deleted subtree entry {name} must be removed"
		);
	}
	assert!(entries_after.iter().any(|e| e.name == "root"));

	// Closure rows should not reference missing descendants for this location.
	let loc_id = handle
		.entry_id
		.ok_or_else(|| anyhow::anyhow!("location has no entry_id"))?;
	let closure_rows = entry_closure::Entity::find()
		.filter(entry_closure::Column::AncestorId.eq(loc_id))
		.all(harness.library.db().conn())
		.await?;
	let entry_ids: HashSet<i32> = entries_after.iter().map(|e| e.id).collect();
	for row in closure_rows {
		assert!(
			entry_ids.contains(&row.descendant_id),
			"closure descendant {} missing from entries",
			row.descendant_id
		);
	}

	harness.shutdown().await
}

#[tokio::test]
async fn hidden_files_and_symlinks_are_handled_without_duplicates() -> Result<()> {
	let harness = IndexingHarnessBuilder::new("cov04_hidden_symlink")
		.build()
		.await?;
	let location = harness.create_test_location("loc").await?;
	location.write_file("visible.txt", "ok").await?;
	location.write_file(".hidden_file", "secret").await?;
	location.create_dir(".hidden_dir").await?;
	location
		.write_file(".hidden_dir/inside.txt", "inside")
		.await?;

	// Symlink inside location pointing to another file in same location.
	#[cfg(unix)]
	{
		let target = location.path().join("visible.txt");
		let link = location.path().join("link_to_visible.txt");
		std::os::unix::fs::symlink(&target, &link)?;
	}

	let handle = location.index("Loc", IndexMode::Deep).await?;
	handle.reindex().await?;
	let entries = handle.get_all_entries().await?;

	// No duplicates by path identity (id is unique, but name+parent could expose dup bugs).
	let ids: HashSet<i32> = entries.iter().map(|e| e.id).collect();
	assert_eq!(ids.len(), entries.len(), "entry IDs must be unique");

	// Visible file always present.
	assert!(entries.iter().any(|e| e.name == "visible"));

	// Hidden handling depends on indexer rules/config; assert no crash and stable count.
	let count_after = entries.len();
	handle.reindex().await?;
	let entries_after = handle.get_all_entries().await?;
	assert_eq!(
		count_after,
		entries_after.len(),
		"hidden/symlink indexing must be stable across reindex"
	);

	#[cfg(unix)]
	{
		// If symlink was indexed, it should not create duplicate visible content rows.
		let visible_count = entries_after.iter().filter(|e| e.name == "visible").count();
		assert_eq!(visible_count, 1, "visible.txt should not be duplicated");
	}

	harness.shutdown().await
}

#[tokio::test]
async fn concurrent_reindex_dispatches_do_not_duplicate_entries() -> Result<()> {
	let harness = IndexingHarnessBuilder::new("cov04_concurrent_reindex")
		.build()
		.await?;
	let location = harness.create_test_location("loc").await?;
	for i in 0..20 {
		location
			.write_file(&format!("dir/file_{i}.txt"), &format!("content {i}"))
			.await?;
	}
	let handle = location.index("Loc", IndexMode::Deep).await?;
	let before = handle.get_all_entries().await?;

	// Dispatch two reindex jobs back-to-back and wait for both. The job system may
	// serialize or dedupe; either way, final DB state must have no duplicates.
	use wing_core::{
		domain::addressing::WingPath,
		ops::indexing::{IndexerJob, IndexerJobConfig},
	};
	let location_record = entry::Entity::find_by_id(
		handle
			.entry_id
			.ok_or_else(|| anyhow::anyhow!("location has no entry_id"))?,
	)
	.one(harness.library.db().conn())
	.await?
	.ok_or_else(|| anyhow::anyhow!("location root entry missing"))?;
	let _ = location_record;

	// Rebuild config from location handle path/mode.
	let mode = wing_core::domain::location::IndexMode::Deep;
	let cfg = IndexerJobConfig::new(handle.uuid, WingPath::local(&handle.path), mode);
	let job1 = IndexerJob::new(cfg.clone());
	let job2 = IndexerJob::new(cfg);
	let h1 = harness.library.jobs().dispatch(job1).await?;
	let h2 = harness.library.jobs().dispatch(job2).await?;
	let (r1, r2) = tokio::join!(h1.wait(), h2.wait());
	// At least one should succeed; the other may fail if deduped/cancelled by job system.
	assert!(
		r1.is_ok() || r2.is_ok(),
		"at least one concurrent reindex should succeed: r1={r1:?} r2={r2:?}"
	);

	let after = handle.get_all_entries().await?;
	let ids: HashSet<i32> = after.iter().map(|e| e.id).collect();
	assert_eq!(ids.len(), after.len(), "no duplicate entry IDs");
	let uuids: HashSet<Uuid> = after.iter().filter_map(|e| e.uuid).collect();
	assert_eq!(uuids.len(), after.len(), "no duplicate entry UUIDs");

	// Same file names still present; count should not grow.
	let names_before: HashSet<String> = before.iter().map(|e| e.name.clone()).collect();
	let names_after: HashSet<String> = after.iter().map(|e| e.name.clone()).collect();
	assert_eq!(
		names_before, names_after,
		"reindex should not change logical entry set"
	);

	harness.shutdown().await
}

#[tokio::test]
async fn offline_recovery_reconciles_deep_changes_and_keeps_cold_files() -> Result<()> {
	use std::time::Duration;
	use wing_core::service::stale::{status, trigger, update};

	let harness = IndexingHarnessBuilder::new("offline_recovery")
		.enable_recovery()
		.disable_watcher()
		.build()
		.await?;
	let tree = harness.create_test_location("tree").await?;
	tree.write_file("cold/keep.txt", "same").await?;
	tree.write_file("hot/deep/before.txt", "old").await?;
	tree.write_file("hot/deep/remove.txt", "gone").await?;
	tree.write_file("edits/inside.txt", "short").await?;
	let loc = tree.index("Offline", IndexMode::Shallow).await?;
	let original = loc
		.get_all_entries()
		.await?
		.into_iter()
		.find(|e| e.name == "keep")
		.unwrap();
	let initial = status(&harness.library, loc.uuid).await?;
	assert!(initial.settings.recovery_enabled);
	let mut cfg = initial.settings;
	cfg.interval_secs = 0;
	assert!(update(&harness.library, loc.uuid, cfg.clone())
		.await
		.is_err());
	cfg.interval_secs = 900;
	cfg.recovery_enabled = false;
	update(&harness.library, loc.uuid, cfg).await?;
	assert_eq!(
		status(&harness.library, loc.uuid)
			.await?
			.settings
			.interval_secs,
		900
	);

	let root_time = tree.path().metadata()?.modified()?;
	tree.write_file("hot/deep/new.txt", "created offline")
		.await?;
	tree.write_file("edits/inside.txt", "a longer version")
		.await?;
	loc.move_file("hot/deep/before.txt", "hot/deep/after.txt")
		.await?;
	tree.write_file("hot/deep/after.txt", "changed").await?;
	loc.delete_file("hot/deep/remove.txt").await?;
	assert_eq!(tree.path().metadata()?.modified()?, root_time);
	assert!(loc
		.get_all_entries()
		.await?
		.iter()
		.any(|e| e.name == "remove"));

	for pass in 0..2 {
		trigger(&harness.library, loc.uuid).await?;
		let result = tokio::time::timeout(Duration::from_secs(30), async {
			loop {
				let state = status(&harness.library, loc.uuid).await?;
				if state.status.as_deref() != Some("running") {
					break Ok::<_, anyhow::Error>(state);
				}
				tokio::time::sleep(Duration::from_millis(50)).await;
			}
		})
		.await??;
		assert_eq!(result.status.as_deref(), Some("completed"), "{result:?}");
		if pass == 1 {
			assert_eq!(result.pruned, Some(5), "{result:?}");
			assert_eq!(result.scanned, Some(0), "{result:?}");
		}
		let rows = loc.get_all_entries().await?;
		assert!(
			rows.iter().any(|e| e.name == "new"),
			"{result:?} {:?}",
			rows.iter().map(|r| (&r.name, r.size)).collect::<Vec<_>>()
		);
		assert!(!rows
			.iter()
			.any(|e| e.name == "remove" || e.name == "before"));
		assert!(rows.iter().any(|e| e.name == "after" && e.size == 7));
		assert!(rows.iter().any(|e| e.name == "inside" && e.size == 16));
		assert!(rows
			.iter()
			.any(|e| e.uuid == original.uuid && e.id == original.id));
		loc.verify_closure_table_integrity().await?;
	}
	let offline = loc.path.with_extension("disconnected");
	tokio::fs::rename(&loc.path, &offline).await?;
	assert!(trigger(&harness.library, loc.uuid).await.is_err());
	assert_eq!(loc.count_files().await?, 4);
	tokio::fs::rename(offline, &loc.path).await?;
	harness.shutdown().await
}

#[tokio::test]
async fn offline_recovery_reopens_library_and_removes_the_last_file() -> Result<()> {
	use std::time::Duration;
	use wing_core::service::stale::{status, update};

	let harness = IndexingHarnessBuilder::new("offline_restart")
		.enable_recovery()
		.disable_watcher()
		.build()
		.await?;
	let tree = harness.create_test_location("tree").await?;
	let file = tree.write_file("last.txt", "remove me").await?;
	let loc = tree.index("Offline", IndexMode::Shallow).await?;
	let mut settings = status(&harness.library, loc.uuid).await?.settings;
	settings.offline_secs = 0;
	settings.watcher_enabled = false;
	update(&harness.library, loc.uuid, settings).await?;
	let manager = &harness.core.libraries;
	manager.close_library(harness.library.id()).await?;
	tokio::fs::remove_file(file).await?;
	let reopened = manager
		.open_library(harness.library.path(), harness.core.context.clone())
		.await?;
	tokio::time::timeout(Duration::from_secs(60), async {
		loop {
			let result = status(&reopened, loc.uuid).await?;
			assert!(!result.settings.watcher_enabled);
			assert_ne!(result.status.as_deref(), Some("failed"));
			if result.status.as_deref() == Some("completed") {
				break Ok::<_, anyhow::Error>(());
			}
			tokio::time::sleep(Duration::from_millis(100)).await;
		}
	})
	.await??;
	assert_eq!(
		entry::Entity::find()
			.filter(entry::Column::ParentId.eq(loc.entry_id.unwrap()))
			.count(reopened.db().conn())
			.await?,
		0
	);
	drop(reopened);
	harness.shutdown().await
}

#[tokio::test]
async fn offline_recovery_requires_consent_for_large_locations_and_rejects_unknown_ids(
) -> Result<()> {
	use sea_orm::{ActiveModelTrait, ActiveValue::Set, ConnectionTrait, DbBackend, Statement};
	use wing_core::{
		infra::db::entities::location,
		service::stale::{status, trigger},
	};

	let harness = IndexingHarnessBuilder::new("offline_limits")
		.enable_recovery()
		.disable_watcher()
		.build()
		.await?;
	let tree = harness.create_test_location("tree").await?;
	tree.write_file("keep.txt", "keep").await?;
	let loc = tree.index("Limits", IndexMode::Shallow).await?;
	let db = harness.library.db().conn();
	let mut model: location::ActiveModel = location::Entity::find_by_id(loc.db_id)
		.one(db)
		.await?
		.unwrap()
		.into();
	model.total_file_count = Set(1_000_000);
	model.update(db).await?;
	assert!(status(&harness.library, loc.uuid).await?.needs_confirmation);
	assert!(trigger(&harness.library, Uuid::new_v4()).await.is_err());
	db.execute_raw(Statement::from_sql_and_values(
		DbBackend::Sqlite,
		"UPDATE location_watcher_state SET pending=1,watch_interrupted=1 WHERE location_id=?",
		[loc.db_id.into()],
	))
	.await?;
	let manager = &harness.core.libraries;
	manager.close_library(harness.library.id()).await?;
	let reopened = manager
		.open_library(harness.library.path(), harness.core.context.clone())
		.await?;
	let result = status(&reopened, loc.uuid).await?;
	assert!(result.watch_interrupted && result.needs_confirmation);
	assert!(result.status.is_none());
	drop(reopened);
	harness.shutdown().await
}

#[tokio::test]
async fn offline_recovery_batches_edits_across_shared_ancestors() -> Result<()> {
	use wing_core::{
		domain::addressing::WingPath,
		ops::indexing::{IndexMode as Depth, IndexerJob},
	};
	let harness = IndexingHarnessBuilder::new("offline_batches")
		.enable_recovery()
		.disable_watcher()
		.build()
		.await?;
	let tree = harness.create_test_location("tree").await?;
	for i in 0..193 {
		tree.write_file(&format!("parent/dir{}/file{i}.txt", i % 2), "old")
			.await?;
	}
	let loc = tree.index("Batches", IndexMode::Shallow).await?;
	for i in 0..193 {
		tree.write_file(&format!("parent/dir{}/file{i}.txt", i % 2), "changed")
			.await?;
	}
	let job = IndexerJob::from_location(
		loc.uuid,
		WingPath::local(&loc.path),
		Depth::Stale(Box::new(Depth::Shallow)),
	);
	harness.library.jobs().dispatch(job).await?.wait().await?;
	let entries = loc.get_all_entries().await?;
	assert_eq!(
		entries
			.iter()
			.filter(|row| row.kind == 0 && row.size == 7)
			.count(),
		193
	);
	for (name, count) in [("parent", 193), ("dir0", 97), ("dir1", 96)] {
		assert_eq!(
			entries
				.iter()
				.find(|row| row.name == name)
				.unwrap()
				.aggregate_size,
			count * 7
		);
	}
	harness.shutdown().await
}

/// A scan of one level finds nothing below it. Those files are still there, and stay indexed.
#[tokio::test]
async fn a_scan_of_one_level_keeps_the_entries_below_it() -> Result<()> {
	use wing_core::{domain::addressing::WingPath, ops::indexing::IndexerJob};
	let harness = IndexingHarnessBuilder::new("one_level")
		.disable_watcher()
		.build()
		.await?;
	let tree = harness.create_test_location("tree").await?;
	tree.write_file("album/deep/photo.txt", "photo").await?;
	let gone = tree.write_file("gone.txt", "gone").await?;
	let loc = tree.index("One level", IndexMode::Shallow).await?;
	tokio::fs::remove_file(gone).await?;

	let job = IndexerJob::ui_navigation(loc.uuid, WingPath::local(&loc.path));
	harness.library.jobs().dispatch(job).await?.wait().await?;
	let names: HashSet<_> = loc
		.get_all_entries()
		.await?
		.into_iter()
		.map(|entry| entry.name)
		.collect();
	assert_eq!(
		names,
		HashSet::from(["tree", "album", "deep", "photo"].map(String::from))
	);
	harness.shutdown().await
}

#[tokio::test]
#[ignore = "timing comparison on a disposable tree"]
async fn offline_recovery_benchmark() -> Result<()> {
	use std::time::Instant;
	use wing_core::{
		domain::addressing::WingPath,
		ops::indexing::{IndexMode as Depth, IndexerJob},
	};
	let harness = IndexingHarnessBuilder::new("offline_benchmark")
		.enable_recovery()
		.disable_watcher()
		.build()
		.await?;
	let tree = harness.create_test_location("tree").await?;
	for dir in 0..50 {
		for file in 0..20 {
			tree.write_file(&format!("dir{dir}/file{file}.txt"), "data")
				.await?;
		}
	}
	let loc = tree.index("Benchmark", IndexMode::Shallow).await?;
	let changed = std::env::var("WING_RECOVERY_BENCH_CHANGES")
		.unwrap_or_else(|_| "0".to_owned())
		.parse::<usize>()?;
	assert!(changed <= 50);
	let mut version = 0;
	let mut ratios = Vec::new();
	for pass in 0..10 {
		let mut elapsed = [std::time::Duration::ZERO; 2];
		// Alternate ordering so neither job consistently benefits from a warm filesystem cache.
		for index in [pass % 2, 1 - pass % 2] {
			let mode = if index == 0 {
				Depth::Shallow
			} else {
				Depth::Stale(Box::new(Depth::Shallow))
			};
			version += 1;
			for dir in 0..changed {
				tree.write_file(&format!("dir{dir}/file0.txt"), &"x".repeat(10 + version))
					.await?;
			}
			let start = Instant::now();
			let job = IndexerJob::from_location(loc.uuid, WingPath::local(&loc.path), mode);
			let output = harness.library.jobs().dispatch(job).await?.wait().await?;
			elapsed[index] = start.elapsed();
			assert_eq!(output.as_indexed().unwrap().total_files, 1000);
			assert_eq!(loc.count_files().await?, 1000);
			if changed > 0 {
				let root = entry::Entity::find_by_id(loc.entry_id.unwrap())
					.one(harness.library.db().conn())
					.await?
					.unwrap();
				assert_eq!(root.aggregate_size, (4000 + changed * (6 + version)) as i64);
				assert_eq!(
					entry::Entity::find()
						.filter(entry::Column::Name.eq("file0"))
						.filter(entry::Column::Size.eq((10 + version) as i64))
						.count(harness.library.db().conn())
						.await?,
					changed as u64
				);
			}
		}
		let [full, recovery] = elapsed;
		let speedup = full.as_secs_f64() / recovery.as_secs_f64();
		tracing::info!(pass, ?full, ?recovery, speedup, "Offline index benchmark");
		if pass > 0 {
			ratios.push(speedup);
		}
	}
	ratios.sort_by(f64::total_cmp);
	let median = ratios[ratios.len() / 2];
	tracing::info!(median, changed, "Median offline recovery speedup");
	assert!(
		median >= 10.0,
		"Expected a median 10x speedup with {changed} edited files, observed {median:.2}x"
	);
	harness.shutdown().await
}

#[tokio::test]
async fn offline_recovery_applies_independent_worker_deadlines_and_disable() -> Result<()> {
	use sea_orm::{ConnectionTrait, DbBackend, Statement};
	use std::time::Duration;
	use wing_core::service::stale::{status, update};

	let harness = IndexingHarnessBuilder::new("offline_workers")
		.enable_recovery()
		.disable_watcher()
		.build()
		.await?;
	let first = harness.create_test_location("first").await?;
	let second = harness.create_test_location("second").await?;
	let a = first.index("First", IndexMode::Shallow).await?;
	let b = second.index("Second", IndexMode::Shallow).await?;
	let lib = &harness.library;
	let mut cfg = status(lib, b.uuid).await?.settings;
	cfg.recovery_enabled = false;
	update(lib, b.uuid, cfg.clone()).await?;
	first.write_file("added.txt", "first").await?;
	second.write_file("added.txt", "second").await?;
	lib.db()
		.conn()
		.execute_raw(Statement::from_sql_and_values(
			DbBackend::Sqlite,
			"UPDATE locations SET last_scan_at=? WHERE id IN (?,?)",
			[
				(wing_core::timestamp::Timestamp::now() - ::time::Duration::seconds(120)).into(),
				a.db_id.into(),
				b.db_id.into(),
			],
		))
		.await?;
	cfg.interval_secs = 60;
	cfg.recovery_enabled = true;
	update(lib, a.uuid, cfg.clone()).await?;
	let wait = |id| async move {
		tokio::time::timeout(Duration::from_secs(20), async {
			loop {
				let state = status(lib, id).await?;
				assert_ne!(state.status.as_deref(), Some("failed"));
				if state.status.as_deref() == Some("completed") {
					return Ok::<_, anyhow::Error>(());
				}
				tokio::time::sleep(Duration::from_millis(50)).await;
			}
		})
		.await?
	};
	wait(a.uuid).await?;
	assert_eq!(a.count_files().await?, 1);
	assert!(status(lib, b.uuid).await?.status.is_none());
	assert_eq!(b.count_files().await?, 0);
	update(lib, b.uuid, cfg).await?;
	wait(b.uuid).await?;
	assert_eq!(b.count_files().await?, 1);
	harness.shutdown().await
}
