//! Changes made through the RPC entry point on one device reach its paired peer.
//!
//! Alice and Bob share a library over the in-memory transport. Alice changes tags and
//! volumes through `RpcServer::execute_json_operation`, the path the desktop app and
//! `wing` take, and each change must show up in Bob's database.
//!
//! ```bash
//! cargo test -p wing-core --test sync_rpc_e2e_test
//! ```

mod helpers;

use std::time::Duration;

use anyhow::Result;
use helpers::{create_test_volume, TwoDeviceHarness, TwoDeviceHarnessBuilder};
use sea_orm::{ColumnTrait, EntityTrait, PaginatorTrait, QueryFilter};
use serde_json::{json, Value};
use uuid::Uuid;
use wing_core::infra::{daemon::rpc::RpcServer, db::entities};

async fn alice(harness: &TwoDeviceHarness, method: &str, payload: Value) -> Result<Value> {
	RpcServer::execute_json_operation(
		method,
		Some(harness.library_alice.id()),
		payload,
		&harness.core_alice,
	)
	.await
	.map_err(anyhow::Error::msg)
}

/// How many times `tag` is applied in Bob's library, or `None` when Bob has no such tag.
async fn bob_applications(harness: &TwoDeviceHarness, tag: Uuid) -> Result<Option<u64>> {
	let db = harness.library_bob.db().conn();
	let Some(row) = entities::tag::Entity::find()
		.filter(entities::tag::Column::Uuid.eq(tag))
		.one(db)
		.await?
	else {
		return Ok(None);
	};
	Ok(Some(
		entities::user_metadata_tag::Entity::find()
			.filter(entities::user_metadata_tag::Column::TagId.eq(row.id))
			.count(db)
			.await?,
	))
}

async fn wait_for_bob(
	harness: &TwoDeviceHarness,
	tag: Uuid,
	wanted: Option<u64>,
	step: &str,
) -> Result<()> {
	let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
	loop {
		let seen = bob_applications(harness, tag).await?;
		if seen == wanted {
			return Ok(());
		}
		if tokio::time::Instant::now() > deadline {
			anyhow::bail!(
				"{step}: Bob still sees {seen:?} applications of the tag, wanted {wanted:?}"
			);
		}
		tokio::time::sleep(Duration::from_millis(100)).await;
	}
}

#[tokio::test]
async fn tag_changes_on_alice_reach_bob() -> Result<()> {
	let harness = TwoDeviceHarnessBuilder::new("tag_sync")
		.await?
		.build()
		.await?;

	let fixture = tempfile::tempdir()?;
	std::fs::write(fixture.path().join("report.txt"), "quarterly numbers")?;
	harness
		.add_and_index_location_alice(fixture.path().to_str().unwrap(), "reports")
		.await?;
	harness.wait_for_sync(Duration::from_secs(60)).await?;

	let entry = entities::entry::Entity::find()
		.filter(entities::entry::Column::Name.eq("report"))
		.one(harness.library_alice.db().conn())
		.await?
		.ok_or_else(|| anyhow::anyhow!("report.txt is not indexed on Alice"))?;
	let entry_uuid = entry.uuid.expect("indexed entries have a UUID");

	let created = alice(
		&harness,
		"action:tags.create.input",
		json!({ "canonical_name": "Finance", "aliases": [] }),
	)
	.await?;
	let tag: Uuid = serde_json::from_value(created["tag_id"].clone())?;
	wait_for_bob(&harness, tag, Some(0), "create").await?;

	alice(
		&harness,
		"action:tags.apply.input",
		json!({ "targets": { "type": "EntryUuid", "ids": [entry_uuid] }, "tag_ids": [tag] }),
	)
	.await?;
	wait_for_bob(&harness, tag, Some(1), "apply").await?;

	alice(
		&harness,
		"action:tags.unapply.input",
		json!({ "entry_ids": [entry_uuid], "tag_ids": [tag] }),
	)
	.await?;
	wait_for_bob(&harness, tag, Some(0), "unapply").await?;

	alice(
		&harness,
		"action:tags.apply.input",
		json!({ "targets": { "type": "EntryUuid", "ids": [entry_uuid] }, "tag_ids": [tag] }),
	)
	.await?;
	wait_for_bob(&harness, tag, Some(1), "apply again").await?;

	alice(
		&harness,
		"action:tags.delete.input",
		json!({ "tag_id": tag }),
	)
	.await?;
	wait_for_bob(&harness, tag, None, "delete").await?;

	Ok(())
}

async fn bob_has_volume(harness: &TwoDeviceHarness, volume: Uuid) -> Result<bool> {
	Ok(entities::volume::Entity::find()
		.filter(entities::volume::Column::Uuid.eq(volume))
		.one(harness.library_bob.db().conn())
		.await?
		.is_some())
}

async fn wait_for_bob_volume(
	harness: &TwoDeviceHarness,
	volume: Uuid,
	wanted: bool,
	step: &str,
) -> Result<()> {
	let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
	while bob_has_volume(harness, volume).await? != wanted {
		if tokio::time::Instant::now() > deadline {
			anyhow::bail!("{step}: Bob should have the volume: {wanted}");
		}
		tokio::time::sleep(Duration::from_millis(100)).await;
	}
	Ok(())
}

#[tokio::test]
async fn untracking_a_volume_on_alice_removes_it_from_bob() -> Result<()> {
	let harness = TwoDeviceHarnessBuilder::new("volume_untrack_sync")
		.await?
		.build()
		.await?;

	// Tracking a real drive needs a removable volume on the host, so the test inserts a
	// tracked external drive on Alice and announces it as tracking does.
	let volume_id = create_test_volume(
		&harness.library_alice,
		harness.device_alice_id,
		"fixture-external-drive",
		"Synced Drive",
	)
	.await?;
	let row = entities::volume::Entity::find()
		.filter(entities::volume::Column::Uuid.eq(volume_id))
		.one(harness.library_alice.db().conn())
		.await?
		.expect("inserted volume");
	harness
		.library_alice
		.sync_model(&row, wing_core::infra::sync::ChangeType::Insert)
		.await?;
	wait_for_bob_volume(&harness, volume_id, true, "track").await?;

	let output = alice(
		&harness,
		"action:volumes.untrack.input",
		json!({ "volume_id": volume_id }),
	)
	.await?;
	assert_eq!(output["success"], true);
	let tombstones = entities::device_state_tombstone::Entity::find()
		.filter(entities::device_state_tombstone::Column::RecordUuid.eq(volume_id))
		.count(harness.library_alice.db().conn())
		.await?;
	assert_eq!(tombstones, 1, "untracking leaves no tombstone for backfill");
	wait_for_bob_volume(&harness, volume_id, false, "untrack").await?;

	let error = alice(
		&harness,
		"action:volumes.untrack.input",
		json!({ "volume_id": volume_id }),
	)
	.await
	.unwrap_err();
	assert!(error.to_string().contains("not found"), "{error}");

	Ok(())
}
