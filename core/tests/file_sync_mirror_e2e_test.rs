//! Mirror sync between two indexed locations, on real files.
//!
//! ```bash
//! cargo test -p wing-core --test file_sync_mirror_e2e_test
//! ```

mod helpers;

use std::time::Duration;

use anyhow::Result;
use helpers::IndexingHarnessBuilder;
use sea_orm::{ColumnTrait, EntityTrait, QueryFilter, QueryOrder};
use wing_core::{
	infra::db::entities::{sync_conduit::SyncMode, sync_generation},
	location::IndexMode,
};

const SYNC_TIMEOUT: Duration = Duration::from_secs(60);

async fn last_generation(
	library: &wing_core::library::Library,
	conduit_id: i32,
) -> Result<sync_generation::Model> {
	sync_generation::Entity::find()
		.filter(sync_generation::Column::ConduitId.eq(conduit_id))
		.order_by_desc(sync_generation::Column::Generation)
		.one(library.db().conn())
		.await?
		.ok_or_else(|| anyhow::anyhow!("no generation recorded"))
}

#[tokio::test]
async fn mirror_sync_makes_the_target_match_the_source() -> Result<()> {
	let harness = IndexingHarnessBuilder::new("mirror_sync_e2e")
		.disable_watcher()
		.build()
		.await?;
	harness.library.init_file_sync_service()?;

	let source = harness.create_test_location("source").await?;
	source.write_file("a.txt", "new content of a").await?;
	source.write_file("docs/b.md", "# b").await?;
	source.write_file("docs/deep/c.txt", "c").await?;
	source.write_file("shared/kept.txt", "same").await?;

	let target = harness.create_test_location("target").await?;
	target.write_file("a.txt", "old").await?;
	target.write_file("stale.txt", "remove me").await?;
	target.write_file("old/x.txt", "remove me too").await?;
	target.write_file("shared/kept.txt", "same").await?;
	target.write_file("shared/extra.txt", "remove").await?;

	let source_handle = source.index("Source", IndexMode::Deep).await?;
	let target_handle = target.index("Target", IndexMode::Deep).await?;

	let service = harness.library.file_sync_service().unwrap();
	let conduit = service
		.conduit_manager()
		.create_conduit(
			source_handle.entry_id.expect("source root entry"),
			target_handle.entry_id.expect("target root entry"),
			SyncMode::Mirror,
			"manual".into(),
		)
		.await?;

	let handle = service.sync_now(conduit.id).await?;
	assert!(!handle.source_to_target.copy_job_ids.is_empty());
	assert!(
		handle.source_to_target.delete_job_id.is_none(),
		"deletions wait for the copies"
	);
	assert!(
		service.wait_for_sync(conduit.id, SYNC_TIMEOUT).await,
		"sync never finished"
	);

	let root = target.path();
	assert_eq!(
		tokio::fs::read_to_string(root.join("a.txt")).await?,
		"new content of a"
	);
	assert_eq!(
		tokio::fs::read_to_string(root.join("docs/b.md")).await?,
		"# b"
	);
	assert_eq!(
		tokio::fs::read_to_string(root.join("docs/deep/c.txt")).await?,
		"c"
	);
	assert_eq!(
		tokio::fs::read_to_string(root.join("shared/kept.txt")).await?,
		"same"
	);
	for gone in ["stale.txt", "old", "shared/extra.txt"] {
		assert!(!root.join(gone).exists(), "{gone} should be deleted");
	}
	assert_eq!(
		tokio::fs::read_to_string(source.path().join("a.txt")).await?,
		"new content of a",
		"mirror never writes to the source"
	);

	let conduit = service.conduit_manager().get_conduit(conduit.id).await?;
	assert_eq!(conduit.last_sync_error, None);
	assert_eq!(conduit.total_syncs, 1);
	assert_eq!(conduit.sync_generation, 1);
	assert!(
		conduit.files_synced >= 3,
		"files_synced = {}",
		conduit.files_synced
	);

	let generation = last_generation(&harness.library, conduit.id).await?;
	assert_eq!(generation.verification_status, "verified");
	assert!(generation.completed_at.is_some());
	assert!(
		generation.files_deleted >= 3,
		"files_deleted = {}",
		generation.files_deleted
	);

	// The service indexed the target again while verifying, so a new plan is empty.
	let plan = service.preview_sync(conduit.id).await?;
	assert!(
		plan.source_to_target.to_copy.is_empty() && plan.source_to_target.to_delete.is_empty(),
		"second plan: copy {:?}, delete {:?}",
		plan.source_to_target
			.to_copy
			.iter()
			.map(|e| &e.relative_path)
			.collect::<Vec<_>>(),
		plan.source_to_target
			.to_delete
			.iter()
			.map(|e| &e.relative_path)
			.collect::<Vec<_>>()
	);

	harness.shutdown().await
}

#[tokio::test]
async fn a_failed_copy_stops_the_sync_before_any_deletion() -> Result<()> {
	let harness = IndexingHarnessBuilder::new("mirror_sync_failed_copy")
		.disable_watcher()
		.build()
		.await?;
	harness.library.init_file_sync_service()?;

	let source = harness.create_test_location("source").await?;
	source
		.write_file("vanishes.txt", "indexed, then removed")
		.await?;
	let target = harness.create_test_location("target").await?;
	target.write_file("extra.txt", "only in the target").await?;

	let source_handle = source.index("Source", IndexMode::Deep).await?;
	let target_handle = target.index("Target", IndexMode::Deep).await?;
	// The index still lists the file, so the plan copies it and the copy fails.
	tokio::fs::remove_file(source.path().join("vanishes.txt")).await?;

	let service = harness.library.file_sync_service().unwrap();
	let conduit = service
		.conduit_manager()
		.create_conduit(
			source_handle.entry_id.expect("source root entry"),
			target_handle.entry_id.expect("target root entry"),
			SyncMode::Mirror,
			"manual".into(),
		)
		.await?;

	service.sync_now(conduit.id).await?;
	assert!(
		service.wait_for_sync(conduit.id, SYNC_TIMEOUT).await,
		"sync never finished"
	);

	assert!(
		target.path().join("extra.txt").exists(),
		"nothing is deleted after a failed copy"
	);
	let conduit = service.conduit_manager().get_conduit(conduit.id).await?;
	assert!(
		conduit.last_sync_error.is_some(),
		"the conduit records the failure"
	);
	assert_eq!(conduit.total_syncs, 0);
	let generation = last_generation(&harness.library, conduit.id).await?;
	assert!(
		generation.verification_status.starts_with("failed:"),
		"status = {}",
		generation.verification_status
	);
	assert_eq!(generation.errors_encountered, 1);

	// The conduit is free again.
	assert!(!service.is_syncing(conduit.id).await);

	harness.shutdown().await
}

/// Sets a column of the location row behind `handle`.
async fn set_location(
	library: &wing_core::library::Library,
	location_id: i32,
	change: impl FnOnce(&mut wing_core::infra::db::entities::location::ActiveModel),
) -> Result<()> {
	use sea_orm::{ActiveModelTrait, IntoActiveModel};
	use wing_core::infra::db::entities::location;
	let row = location::Entity::find_by_id(location_id)
		.one(library.db().conn())
		.await?
		.expect("location row");
	let mut active = row.into_active_model();
	change(&mut active);
	active.update(library.db().conn()).await?;
	Ok(())
}

#[tokio::test]
async fn sync_waits_for_the_index_and_refuses_other_devices() -> Result<()> {
	use sea_orm::Set;
	let harness = IndexingHarnessBuilder::new("mirror_sync_endpoint_checks")
		.disable_watcher()
		.build()
		.await?;
	harness.library.init_file_sync_service()?;

	let source = harness.create_test_location("source").await?;
	source.write_file("a.txt", "a").await?;
	let target = harness.create_test_location("target").await?;
	let source_handle = source.index("Source", IndexMode::Deep).await?;
	let target_handle = target.index("Target", IndexMode::Deep).await?;

	let service = harness.library.file_sync_service().unwrap();
	let conduit = service
		.conduit_manager()
		.create_conduit(
			source_handle.entry_id.expect("source root entry"),
			target_handle.entry_id.expect("target root entry"),
			SyncMode::Mirror,
			"manual".into(),
		)
		.await?;

	// A scan still running: the index may be behind the disk.
	set_location(&harness.library, target_handle.db_id, |row| {
		row.scan_state = Set("scanning".into())
	})
	.await?;
	let error = service.sync_now(conduit.id).await.unwrap_err().to_string();
	assert!(error.contains("not up to date"), "{error}");
	assert!(service.preview_sync(conduit.id).await.is_err());
	assert!(!service.is_syncing(conduit.id).await);
	let recorded = service.conduit_manager().get_conduit(conduit.id).await?;
	assert_eq!(recorded.last_sync_error.as_deref(), Some(error.as_str()));
	assert!(!target.path().join("a.txt").exists(), "nothing was copied");

	// A failed scan.
	set_location(&harness.library, target_handle.db_id, |row| {
		row.scan_state = Set("error".into());
		row.error_message = Set(Some("disk unplugged".into()));
	})
	.await?;
	let error = service.sync_now(conduit.id).await.unwrap_err().to_string();
	assert!(
		error.contains("failed") && error.contains("disk unplugged"),
		"{error}"
	);

	// A location of another device.
	let peer = uuid::Uuid::new_v4();
	helpers::register_device(&harness.library, peer, "Peer").await?;
	let peer_db_id = wing_core::infra::db::entities::device::Entity::find()
		.filter(wing_core::infra::db::entities::device::Column::Uuid.eq(peer))
		.one(harness.library.db().conn())
		.await?
		.expect("peer device row")
		.id;
	set_location(&harness.library, target_handle.db_id, |row| {
		row.scan_state = Set("completed".into());
		row.device_id = Set(peer_db_id);
	})
	.await?;
	let error = service.sync_now(conduit.id).await.unwrap_err().to_string();
	assert!(error.contains("another device"), "{error}");

	// Back to this device with a finished scan: the sync runs.
	set_location(&harness.library, target_handle.db_id, |row| {
		row.device_id = Set(harness.device_db_id);
	})
	.await?;
	service.sync_now(conduit.id).await?;
	assert!(service.wait_for_sync(conduit.id, SYNC_TIMEOUT).await);
	assert_eq!(
		tokio::fs::read_to_string(target.path().join("a.txt")).await?,
		"a"
	);
	assert_eq!(
		last_generation(&harness.library, conduit.id)
			.await?
			.verification_status,
		"verified"
	);

	harness.shutdown().await
}
