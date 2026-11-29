//! Volumes driven through the daemon's RPC entry point.
//!
//! The cases list, refresh, track and untrack volumes through
//! `RpcServer::execute_json_operation` against an isolated core, using the volumes this
//! host really has plus one tracked external drive written into the library, and check
//! the listings, the library rows and the errors.
//!
//! ```bash
//! cargo test -p wing-core --test volume_rpc_e2e_test
//! ```

mod helpers;

use std::collections::BTreeSet;

use anyhow::Result;
use helpers::{create_test_volume, IndexingHarness, IndexingHarnessBuilder};
use sea_orm::{ColumnTrait, EntityTrait, PaginatorTrait, QueryFilter};
use serde_json::{json, Value};
use uuid::Uuid;
use wing_core::infra::{daemon::rpc::RpcServer, db::entities};

async fn rpc(harness: &IndexingHarness, method: &str, payload: Value) -> Result<Value> {
	RpcServer::execute_json_operation(method, Some(harness.library.id()), payload, &harness.core)
		.await
		.map_err(anyhow::Error::msg)
}

async fn listed(harness: &IndexingHarness, filter: &str) -> Result<Vec<Value>> {
	let output = rpc(harness, "query:volumes.list", json!({ "filter": filter })).await?;
	Ok(output["volumes"].as_array().unwrap().clone())
}

fn fingerprints(volumes: &[Value]) -> BTreeSet<String> {
	volumes
		.iter()
		.map(|volume| volume["fingerprint"].as_str().unwrap().to_string())
		.collect()
}

#[tokio::test]
async fn volumes_are_listed_tracked_and_untracked_through_rpc() -> Result<()> {
	let harness = IndexingHarnessBuilder::new("volume_rpc")
		.disable_watcher()
		.build()
		.await?;

	let refreshed = rpc(
		&harness,
		"action:volumes.refresh.input",
		json!({ "force": true }),
	)
	.await?;
	assert_eq!(refreshed["volumes_failed"], 0, "{refreshed}");

	let tracked = listed(&harness, "TrackedOnly").await?;
	let untracked = listed(&harness, "UntrackedOnly").await?;
	assert!(tracked.iter().all(|volume| volume["is_tracked"] == true));
	assert!(untracked.iter().all(|volume| volume["is_tracked"] == false));
	assert!(
		fingerprints(&tracked).is_disjoint(&fingerprints(&untracked)),
		"a volume is listed as tracked and untracked"
	);
	let all = fingerprints(&listed(&harness, "All").await?);
	assert!(fingerprints(&tracked).is_subset(&all));
	assert!(fingerprints(&untracked).is_subset(&all));

	let error = rpc(
		&harness,
		"action:volumes.track.input",
		json!({ "fingerprint": "ffffffff" }),
	)
	.await
	.unwrap_err();
	assert!(error.to_string().contains("not found"), "{error}");
	if let Some(system) = harness
		.core
		.volumes
		.get_all_volumes()
		.await
		.into_iter()
		.find(|volume| !volume.is_user_visible)
	{
		let error = rpc(
			&harness,
			"action:volumes.track.input",
			json!({ "fingerprint": system.fingerprint.to_string() }),
		)
		.await
		.unwrap_err();
		assert!(error.to_string().contains("system volumes"), "{error}");
	}

	// An external drive tracked earlier and unplugged now.
	let drive = create_test_volume(
		&harness.library,
		harness.device_id,
		"fixture-unplugged-drive",
		"Backup Drive",
	)
	.await?;
	let tracked = listed(&harness, "TrackedOnly").await?;
	let row = tracked
		.iter()
		.find(|volume| volume["fingerprint"] == "fixture-unplugged-drive")
		.unwrap_or_else(|| panic!("the tracked drive is not listed: {tracked:?}"));
	assert_eq!(row["is_tracked"], true);
	assert_eq!(row["is_mounted"], false, "{row}");

	let output = rpc(
		&harness,
		"action:volumes.untrack.input",
		json!({ "volume_id": drive }),
	)
	.await?;
	assert_eq!(output["volume_id"], json!(drive));
	assert!(
		!fingerprints(&listed(&harness, "TrackedOnly").await?).contains("fixture-unplugged-drive")
	);
	let db = harness.library.db().conn();
	assert_eq!(
		entities::volume::Entity::find()
			.filter(entities::volume::Column::Uuid.eq(drive))
			.count(db)
			.await?,
		0
	);
	assert_eq!(
		entities::device_state_tombstone::Entity::find()
			.filter(entities::device_state_tombstone::Column::RecordUuid.eq(drive))
			.count(db)
			.await?,
		1
	);
	let error = rpc(
		&harness,
		"action:volumes.untrack.input",
		json!({ "volume_id": Uuid::new_v4() }),
	)
	.await
	.unwrap_err();
	assert!(error.to_string().contains("not found"), "{error}");

	harness.shutdown().await?;
	Ok(())
}
