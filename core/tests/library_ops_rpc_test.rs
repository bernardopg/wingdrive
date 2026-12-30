//! Library and core operations driven through the daemon's RPC entry point.
//!
//! Each case builds an isolated core with a library, then calls the operation through
//! `RpcServer::execute_json_operation`, the path the desktop app, `wing` and the web UI
//! take. The cases cover the device list, the redundancy summary, the event catalogue,
//! the ephemeral cache status, the sync debugging queries, library export and info,
//! archive sources with a local Python adapter, the adapter store with a local registry, the
//! adapter queries and the data reset.
//!
//! Every case starts its own `Core`, which sets the process-wide current device ID, so the
//! file runs one case at a time:
//!
//! ```bash
//! cargo test -p wing-core --test library_ops_rpc_test -- --test-threads=1
//! ```

mod helpers;

use std::{path::Path, time::Duration};

use anyhow::Result;
use helpers::{create_test_volume, register_device, IndexingHarness, IndexingHarnessBuilder};
use sea_orm::{ActiveModelTrait, ColumnTrait, ConnectionTrait, EntityTrait, QueryFilter, Set};
use serde_json::{json, Value};
use uuid::Uuid;
use wing_core::{
	domain::addressing::WingPath,
	infra::{
		daemon::rpc::RpcServer,
		db::entities,
		job::types::JobId,
		sync::{SyncEventLog, SyncEventType},
	},
	location::IndexMode,
	ops::{
		adapters::store::INDEX_URL_ENV,
		indexing::{IndexScope, IndexerJob, IndexerJobConfig},
	},
};

async fn rpc(harness: &IndexingHarness, method: &str, payload: Value) -> Result<Value> {
	RpcServer::execute_json_operation(method, Some(harness.library.id()), payload, &harness.core)
		.await
		.map_err(anyhow::Error::msg)
}

async fn rpc_error(harness: &IndexingHarness, method: &str, payload: Value) -> String {
	match rpc(harness, method, payload).await {
		Ok(output) => panic!("{method} succeeded with {output}"),
		Err(error) => error.to_string(),
	}
}

async fn harness(name: &str) -> Result<IndexingHarness> {
	IndexingHarnessBuilder::new(name)
		.disable_watcher()
		.build()
		.await
}

async fn wait_for_job(harness: &IndexingHarness, id: &Value) -> Result<()> {
	let id: Uuid = serde_json::from_value(id.clone())?;
	if let Some(handle) = harness.library.jobs().get_job(JobId(id)).await {
		tokio::time::timeout(Duration::from_secs(60), handle.wait())
			.await
			.map_err(|_| anyhow::anyhow!("job {id} did not finish within 60s"))??;
	}
	Ok(())
}

/// Polls `check` every 50 ms until it returns `Some`, for at most 30 seconds.
async fn eventually<T, F, Fut>(what: &str, mut check: F) -> Result<T>
where
	F: FnMut() -> Fut,
	Fut: std::future::Future<Output = Result<Option<T>>>,
{
	let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
	loop {
		if let Some(value) = check().await? {
			return Ok(value);
		}
		if tokio::time::Instant::now() > deadline {
			anyhow::bail!("{what} did not happen within 30s");
		}
		tokio::time::sleep(Duration::from_millis(50)).await;
	}
}

#[tokio::test]
async fn devices_list_reports_the_current_device_and_filters_offline_ones() -> Result<()> {
	let harness = harness("ops_devices_list").await?;
	let remote = Uuid::new_v4();
	register_device(&harness.library, remote, "Remote Laptop").await?;
	// The remote device's row says it is online, as a stale row does after the peer left.
	let row = entities::device::Entity::find()
		.filter(entities::device::Column::Uuid.eq(remote))
		.one(harness.library.db().conn())
		.await?
		.expect("remote device row");
	let mut active: entities::device::ActiveModel = row.into();
	active.is_online = Set(true);
	active.update(harness.library.db().conn()).await?;

	let all = rpc(
		&harness,
		"query:devices.list",
		json!({ "include_offline": true, "include_details": true, "show_paired": true }),
	)
	.await?;
	let all = all.as_array().unwrap();
	let current = all
		.iter()
		.find(|device| device["id"] == json!(harness.device_id))
		.expect("the current device is listed");
	assert_eq!(current["is_current"], true);
	assert_eq!(current["is_online"], true);
	let listed_remote = all
		.iter()
		.find(|device| device["id"] == json!(remote))
		.expect("the remote device is listed");
	assert_eq!(listed_remote["is_current"], false);
	assert_eq!(
		listed_remote["is_online"], false,
		"a device without a connection is offline whatever its row says"
	);
	assert_eq!(listed_remote["is_connected"], false);

	// Online only: the remote device has no connection, so it must not be listed.
	let online = rpc(
		&harness,
		"query:devices.list",
		json!({ "include_offline": false, "include_details": false }),
	)
	.await?;
	let online = online.as_array().unwrap();
	assert!(online
		.iter()
		.any(|device| device["id"] == json!(harness.device_id)));
	assert!(
		online.iter().all(|device| device["is_online"] == true),
		"online-only list returned an offline device: {online:?}"
	);
	assert!(!online.iter().any(|device| device["id"] == json!(remote)));

	harness.shutdown().await?;
	Ok(())
}

#[tokio::test]
async fn redundancy_summary_separates_at_risk_and_replicated_content() -> Result<()> {
	let harness = harness("ops_redundancy").await?;
	let location = harness.create_test_location("redundancy").await?;
	location.write_file("photo.jpg", "0123456789").await?;
	location
		.write_file("photo-backup.jpg", "0123456789")
		.await?;
	location.write_file("notes.txt", "only here").await?;
	location.index("Redundancy", IndexMode::Content).await?;

	let db = harness.library.db().conn();
	let first = create_test_volume(
		&harness.library,
		harness.device_id,
		"redundancy-a",
		"Disk A",
	)
	.await?;
	let second = create_test_volume(
		&harness.library,
		harness.device_id,
		"redundancy-b",
		"Disk B",
	)
	.await?;
	let volume_id = |uuid: Uuid| async move {
		Ok::<_, anyhow::Error>(
			entities::volume::Entity::find()
				.filter(entities::volume::Column::Uuid.eq(uuid))
				.one(db)
				.await?
				.expect("test volume row")
				.id,
		)
	};
	let (first_id, second_id) = (volume_id(first).await?, volume_id(second).await?);
	for (uuid, disk) in [(first, "v2:sdisk-a"), (second, "v2:sdisk-b")] {
		entities::volume::Entity::update_many()
			.col_expr(
				entities::volume::Column::PhysicalDisk,
				sea_orm::sea_query::Expr::value(disk),
			)
			.filter(entities::volume::Column::Uuid.eq(uuid))
			.exec(db)
			.await?;
	}
	// Put every entry on disk A, then the backup copy on disk B.
	entities::entry::Entity::update_many()
		.col_expr(
			entities::entry::Column::VolumeId,
			sea_orm::sea_query::Expr::value(first_id),
		)
		.exec(db)
		.await?;
	entities::entry::Entity::update_many()
		.col_expr(
			entities::entry::Column::VolumeId,
			sea_orm::sea_query::Expr::value(second_id),
		)
		.filter(entities::entry::Column::Name.eq("photo-backup"))
		.exec(db)
		.await?;

	let summary = rpc(&harness, "query:redundancy.summary", json!({})).await?;
	let volumes = summary["volumes"].as_array().unwrap();
	let disk = |uuid: Uuid| {
		volumes
			.iter()
			.find(|volume| volume["volume_uuid"] == json!(uuid))
			.expect("every volume of the library is in the redundancy summary")
			.clone()
	};
	let disk_a = disk(first);
	assert_eq!(disk_a["display_name"], "Disk A");
	assert_eq!(
		disk_a["at_risk_file_count"], 1,
		"notes.txt is only on disk A"
	);
	assert_eq!(disk_a["at_risk_bytes"], 9);
	assert_eq!(disk_a["redundant_file_count"], 1);
	assert_eq!(disk_a["redundant_bytes"], 10);
	assert_eq!(disk_a["total_file_count"], 2);
	assert_eq!(disk_a["total_bytes"], 19);
	let disk_b = disk(second);
	assert_eq!(disk_b["at_risk_file_count"], 0);
	assert_eq!(disk_b["redundant_bytes"], 10);
	assert_eq!(disk_b["total_file_count"], 1);
	let totals = &summary["library_totals"];
	assert_eq!(totals["total_unique_content_bytes"], 19);
	assert_eq!(totals["total_at_risk_bytes"], 9);
	assert_eq!(
		totals["total_redundant_bytes"], 10,
		"content on two disks counts once in the library total"
	);
	let score = totals["replication_score"].as_f64().unwrap();
	assert!((score - 10.0 / 19.0).abs() < 1e-9, "score {score}");

	// Scoped to disk B: only that volume, and the library redundancy is its own sum.
	let scoped = rpc(
		&harness,
		"query:redundancy.summary",
		json!({ "volume_uuids": [second] }),
	)
	.await?;
	let scoped_volumes = scoped["volumes"].as_array().unwrap();
	assert_eq!(scoped_volumes.len(), 1);
	assert_eq!(scoped_volumes[0]["volume_uuid"], json!(second));
	assert_eq!(scoped["library_totals"]["total_at_risk_bytes"], 0);
	assert_eq!(scoped["library_totals"]["total_unique_content_bytes"], 10);
	assert_eq!(scoped["library_totals"]["total_redundant_bytes"], 10);
	assert_eq!(scoped["library_totals"]["replication_score"], 1.0);

	// An empty list means every volume; an unknown volume matches nothing.
	let everything = rpc(
		&harness,
		"query:redundancy.summary",
		json!({ "volume_uuids": [] }),
	)
	.await?;
	assert_eq!(everything["volumes"], summary["volumes"]);
	let unknown = rpc(
		&harness,
		"query:redundancy.summary",
		json!({ "volume_uuids": [Uuid::new_v4()] }),
	)
	.await?;
	assert_eq!(unknown["volumes"], json!([]));
	assert_eq!(unknown["library_totals"]["replication_score"], 0.0);

	harness.shutdown().await?;
	Ok(())
}

#[tokio::test]
async fn event_catalogue_and_ephemeral_cache_status_describe_the_core() -> Result<()> {
	let harness = harness("ops_events_cache").await?;

	let events = rpc(&harness, "query:core.events.list", json!({})).await?;
	let all: Vec<&str> = events["all_events"]
		.as_array()
		.unwrap()
		.iter()
		.map(|event| event.as_str().unwrap())
		.collect();
	let noisy: Vec<&str> = events["noisy_events"]
		.as_array()
		.unwrap()
		.iter()
		.map(|event| event.as_str().unwrap())
		.collect();
	for event in [
		"CoreStarted",
		"JobCompleted",
		"ResourceChanged",
		"LogMessage",
	] {
		assert!(all.contains(&event), "{event} missing from {all:?}");
	}
	assert_eq!(noisy, ["LogMessage", "JobProgress", "IndexingProgress"]);
	assert!(noisy.iter().all(|event| all.contains(event)));
	let described: Vec<&str> = events["event_info"]
		.as_array()
		.unwrap()
		.iter()
		.map(|info| {
			assert_eq!(info["is_noisy"], true);
			assert!(!info["description"].as_str().unwrap().is_empty());
			info["variant"].as_str().unwrap()
		})
		.collect();
	assert_eq!(described.len(), noisy.len());

	// Browse a folder ephemerally, then the status lists it with its children.
	let root = harness.temp_path().join("browsed");
	tokio::fs::create_dir_all(root.join("inner")).await?;
	tokio::fs::write(root.join("a.txt"), "a").await?;
	tokio::fs::write(root.join("b.txt"), "b").await?;
	let cache = harness.core.context.ephemeral_cache();
	let mut job = IndexerJob::new(IndexerJobConfig::ephemeral_browse(
		WingPath::local(root.clone()),
		IndexScope::Current,
		false,
	));
	job.set_ephemeral_index(cache.create_for_indexing(root.clone(), IndexScope::Current));
	harness.library.jobs().dispatch(job).await?.wait().await?;
	cache.mark_indexing_complete(&root, IndexScope::Current);

	let status = rpc(
		&harness,
		"query:core.ephemeral_status",
		json!({ "path_filter": "browsed", "detailed": true }),
	)
	.await?;
	let paths = status["indexed_paths"].as_array().unwrap();
	let browsed = paths
		.iter()
		.find(|info| Path::new(info["path"].as_str().unwrap()) == root)
		.unwrap_or_else(|| panic!("{} missing from {paths:?}", root.display()));
	assert_eq!(browsed["child_count"], 3);
	assert!(status["indexed_paths_count"].as_u64().unwrap() >= 1);
	let stats = &status["index_stats"];
	assert!(stats["total_entries"].as_u64().unwrap() >= 3);
	assert!(stats["memory_breakdown"].is_object());
	assert_eq!(status["paths_in_progress"], json!([]));

	let filtered = rpc(
		&harness,
		"query:core.ephemeral_status",
		json!({ "path_filter": "no-such-folder-name" }),
	)
	.await?;
	assert_eq!(filtered["indexed_paths"], json!([]));
	assert!(filtered["index_stats"]["memory_breakdown"].is_null());

	harness.shutdown().await?;
	Ok(())
}

#[tokio::test]
async fn sync_queries_report_partners_activity_events_and_metrics() -> Result<()> {
	let harness = harness("ops_sync_queries").await?;
	let Some(sync) = harness.library.sync_service().cloned() else {
		// Without networking the library has no sync service, and every query says so.
		for method in [
			"query:sync.partners",
			"query:sync.activity",
			"query:sync.eventLog",
			"query:sync.metrics",
		] {
			let error = rpc_error(&harness, method, json!({})).await;
			assert!(error.contains("not"), "{method}: {error}");
		}
		harness.shutdown().await?;
		return Ok(());
	};

	let partners = rpc(&harness, "query:sync.partners", json!({})).await?;
	assert_eq!(partners["partners"], json!([]));
	let debug = &partners["debug_info"];
	assert!(debug["total_devices"].as_u64().unwrap() >= 1);
	assert_eq!(debug["final_sync_partners"], 0);
	assert_eq!(
		debug["sync_enabled_devices"].as_u64().unwrap(),
		debug["total_devices"].as_u64().unwrap()
	);

	let activity = rpc(&harness, "query:sync.activity", json!({})).await?;
	assert_eq!(activity["peers"], json!([]));
	assert_eq!(activity["error_count"], 0);

	let peer = Uuid::new_v4();
	let session = Uuid::new_v4();
	let logger = sync.event_logger();
	logger
		.log(
			SyncEventLog::new(
				harness.device_id,
				SyncEventType::BackfillSessionStarted,
				"backfill from peer",
			)
			.with_peer(peer)
			.with_correlation_id(session)
			.with_model_types(vec!["entry".into()]),
		)
		.await?;
	logger
		.log(SyncEventLog::new(
			harness.device_id,
			SyncEventType::SyncError,
			"peer refused",
		))
		.await?;

	let summaries = |output: &Value| -> Vec<String> {
		output["events"]
			.as_array()
			.unwrap()
			.iter()
			.map(|event| event["summary"].as_str().unwrap().to_string())
			.collect()
	};
	let all = rpc(&harness, "query:sync.eventLog", json!({})).await?;
	assert!(summaries(&all).contains(&"backfill from peer".to_string()));
	assert!(summaries(&all).contains(&"peer refused".to_string()));
	let errors = rpc(
		&harness,
		"query:sync.eventLog",
		json!({ "categories": ["error"], "severities": ["error"] }),
	)
	.await?;
	assert_eq!(summaries(&errors), ["peer refused"]);
	let by_session = rpc(
		&harness,
		"query:sync.eventLog",
		json!({
			"event_types": ["backfill_session_started"],
			"peer_id": peer,
			"model_type": "entry",
			"correlation_id": session,
			"start_time": wing_core::timestamp::Timestamp::now() - ::time::Duration::hours(1),
			"end_time": wing_core::timestamp::Timestamp::now() + ::time::Duration::hours(1),
		}),
	)
	.await?;
	assert_eq!(summaries(&by_session), ["backfill from peer"]);
	let paged = rpc(
		&harness,
		"query:sync.eventLog",
		json!({ "limit": 1, "offset": 0 }),
	)
	.await?;
	assert_eq!(summaries(&paged).len(), 1);
	let past = rpc(
		&harness,
		"query:sync.eventLog",
		json!({
			"start_time": wing_core::timestamp::Timestamp::now() - ::time::Duration::hours(3),
			"end_time": wing_core::timestamp::Timestamp::now() - ::time::Duration::hours(2),
		}),
	)
	.await?;
	assert_eq!(summaries(&past), Vec::<String>::new());

	let collector = sync.metrics();
	collector.record_broadcast(false, Some(3));
	collector.record_changes_received(4);
	collector.record_failed_broadcast();
	let metrics = rpc(&harness, "query:sync.metrics", json!({})).await?;
	let defaults = rpc(
		&harness,
		"query:sync.metrics",
		json!({ "errors_only": true }),
	)
	.await?;
	assert_ne!(
		metrics["metrics"]["operations"], defaults["metrics"]["operations"],
		"errors_only keeps the operation counters out"
	);
	let operations = rpc(
		&harness,
		"query:sync.metrics",
		json!({ "operations_only": true }),
	)
	.await?;
	assert_eq!(
		operations["metrics"]["operations"],
		metrics["metrics"]["operations"]
	);
	assert_eq!(
		operations["metrics"]["errors"],
		defaults["metrics"]["data_volume"]["errors"]
	);
	let state = rpc(
		&harness,
		"query:sync.metrics",
		json!({ "state_only": true }),
	)
	.await?;
	assert_eq!(
		state["metrics"]["operations"],
		defaults["metrics"]["state"]["operations"]
	);
	assert_eq!(state["metrics"]["state"], metrics["metrics"]["state"]);
	let filtered = rpc(
		&harness,
		"query:sync.metrics",
		json!({
			"since": wing_core::timestamp::Timestamp::now() - ::time::Duration::hours(1),
			"peer_id": peer,
			"model_type": "entry",
		}),
	)
	.await?;
	assert!(filtered["metrics"]["timestamp"].is_string());

	harness.shutdown().await?;
	Ok(())
}

#[tokio::test]
async fn library_export_and_info_describe_the_library() -> Result<()> {
	let harness = harness("ops_library_export").await?;
	let location = harness.create_test_location("exported").await?;
	location.write_file("one.txt", "one").await?;
	location.write_file("two.txt", "two").await?;
	location.index("Exported", IndexMode::Shallow).await?;

	let export_dir = harness.temp_path().join("export");
	tokio::fs::create_dir_all(harness.library.path().join("thumbnails")).await?;
	let output = rpc(
		&harness,
		"action:libraries.export.input",
		json!({
			"library_id": harness.library.id(),
			"export_path": export_dir,
			"include_thumbnails": true,
			"include_previews": true,
		}),
	)
	.await?;
	assert_eq!(output["library_id"], json!(harness.library.id()));
	assert_eq!(output["library_name"], "ops_library_export Library");
	let files: Vec<&str> = output["exported_files"]
		.as_array()
		.unwrap()
		.iter()
		.map(|file| file.as_str().unwrap())
		.collect();
	for file in &files {
		assert!(Path::new(file).is_file(), "{file} was not written");
	}
	for name in ["library.json", "library.db", "jobs.db", "backup.json"] {
		assert!(files.iter().any(|file| file.ends_with(name)), "{name}");
	}
	let config: Value =
		serde_json::from_str(&tokio::fs::read_to_string(export_dir.join("library.json")).await?)?;
	assert_eq!(config["id"], json!(harness.library.id()));

	let error = rpc_error(
		&harness,
		"action:libraries.export.input",
		json!({
			"library_id": harness.library.id(),
			"export_path": harness.temp_path().join("missing/parent/export"),
			"include_thumbnails": false,
			"include_previews": false,
		}),
	)
	.await;
	assert!(error.contains("Export directory does not exist"), "{error}");

	let first = rpc(&harness, "query:libraries.info", Value::Null).await?;
	assert_eq!(first["id"], json!(harness.library.id()));
	assert_eq!(first["name"], "ops_library_export Library");
	// The first call starts the statistics calculation; later calls read its result.
	let stats = eventually("library statistics", || async {
		let info = rpc(&harness, "query:libraries.info", Value::Null).await?;
		Ok((info["statistics"]["location_count"] == 1).then_some(info))
	})
	.await?;
	assert!(stats["statistics"]["total_files"].as_u64().unwrap() >= 2);

	harness.shutdown().await?;
	Ok(())
}

/// Writes the local `fixture` adapter into the store's install folder, where every library
/// loads adapters from. Its sync script emits two notes and reports the folder it was given.
fn install_fixture_adapter(data_dir: &Path) -> Result<()> {
	let adapter = data_dir.join("adapters/installed/fixture");
	std::fs::create_dir_all(&adapter)?;
	std::fs::write(
		adapter.join("adapter.toml"),
		r#"
[adapter]
id = "fixture"
name = "Fixture"
summary = "Local test adapter"
version = "1.0.0"
author = "WingDrive"
license = "MIT"
contract = 1
platforms = ["linux", "macos", "windows"]

[adapter.runtime]
kind = "python3"
entry = "sync.py"

[[adapter.config]]
key = "token"
name = "Token"
type = "string"
secret = true

[[adapter.config]]
key = "folder"
name = "Folder"
type = "string"
required = true

[data_type]
id = "fixture"
name = "Fixture"

[models.note]
fields.title = "string"
fields.body = "text"

[search]
primary_model = "note"
title = "title"
preview = "body"
search_fields = ["title", "body"]
"#,
	)?;
	std::fs::write(
		adapter.join("sync.py"),
		"import json, sys\n\
		 data = json.load(sys.stdin)\n\
		 folder = data['config'].get('folder', '')\n\
		 print(json.dumps({'upsert': 'note', 'external_id': 'first', 'fields': {'title': 'Groceries', 'body': 'apples from ' + folder}}))\n\
		 print(json.dumps({'upsert': 'note', 'external_id': 'second', 'fields': {'title': 'Trip', 'body': 'pack bags'}}))\n",
	)?;
	Ok(())
}

#[tokio::test]
async fn sources_are_created_synced_browsed_updated_and_deleted() -> Result<()> {
	let harness = harness("ops_sources").await?;
	install_fixture_adapter(&harness.core.context.data_dir)?;

	let adapters = rpc(&harness, "query:adapters.list", json!({})).await?;
	let fixture = adapters
		.as_array()
		.unwrap()
		.iter()
		.find(|adapter| adapter["id"] == "fixture")
		.unwrap_or_else(|| panic!("fixture adapter missing from {adapters}"));
	assert_eq!(fixture["name"], "Fixture");
	assert_eq!(fixture["version"], "1.0.0");
	assert_eq!(fixture["data_type"], "fixture");

	let fields = rpc(
		&harness,
		"query:adapters.config",
		json!({ "adapter_id": "fixture" }),
	)
	.await?;
	let fields = fields.as_array().unwrap();
	assert_eq!(fields.len(), 2);
	assert_eq!(fields[0]["key"], "token");
	assert_eq!(fields[0]["secret"], true);
	assert_eq!(fields[1]["key"], "folder");
	assert_eq!(fields[1]["required"], true);
	let error = rpc_error(
		&harness,
		"query:adapters.config",
		json!({ "adapter_id": "missing-adapter" }),
	)
	.await;
	assert!(error.contains("missing-adapter"), "{error}");

	// Invalid input is refused before anything is stored.
	for (payload, message) in [
		(
			json!({ "name": " ", "adapter_id": "fixture", "config": {} }),
			"Source name cannot be empty",
		),
		(
			json!({ "name": "Notes", "adapter_id": "", "config": {} }),
			"Adapter ID cannot be empty",
		),
		(
			json!({ "name": "Notes", "adapter_id": "fixture", "config": { "token": "t" } }),
			"folder",
		),
	] {
		let error = rpc_error(&harness, "action:sources.create.input", payload).await;
		assert!(error.contains(message), "{message}: {error}");
	}
	assert_eq!(
		rpc(&harness, "query:sources.list", json!({})).await?,
		json!([])
	);

	let created = rpc(
		&harness,
		"action:sources.create.input",
		json!({
			"name": "Notes",
			"adapter_id": "fixture",
			"config": { "token": "secret-token", "folder": "kitchen" },
		}),
	)
	.await?;
	let source_id = created["id"].as_str().unwrap().to_string();
	assert_eq!(created["name"], "Notes");
	assert_eq!(created["adapter_id"], "fixture");

	let listed = rpc(&harness, "query:sources.list", json!({})).await?;
	assert_eq!(listed.as_array().unwrap().len(), 1);
	assert_eq!(listed[0]["id"], source_id.as_str());
	assert_eq!(listed[0]["data_type"], "fixture");
	assert_eq!(
		rpc(
			&harness,
			"query:sources.list",
			json!({ "data_type": "email" })
		)
		.await?,
		json!([])
	);
	let fetched = rpc(
		&harness,
		"query:sources.get",
		json!({ "source_id": source_id }),
	)
	.await?;
	assert_eq!(fetched["name"], "Notes");
	let error = rpc_error(
		&harness,
		"query:sources.get",
		json!({ "source_id": Uuid::new_v4().to_string() }),
	)
	.await;
	assert!(error.contains("Source not found"), "{error}");

	let config = rpc(
		&harness,
		"query:sources.config",
		json!({ "source_id": source_id }),
	)
	.await?;
	assert_eq!(config["adapter_id"], "fixture");
	assert_eq!(config["config"]["folder"], "kitchen");
	assert_eq!(config["stored_secrets"], json!(["token"]));
	assert!(
		!config.to_string().contains("secret-token"),
		"the secret came back in {config}"
	);

	let receipt = rpc(
		&harness,
		"action:sources.sync.input",
		json!({ "source_id": source_id }),
	)
	.await?;
	assert_eq!(receipt["job_name"], "source_sync");
	wait_for_job(&harness, &receipt["id"]).await?;

	let items = rpc(
		&harness,
		"query:sources.list_items",
		json!({ "source_id": source_id, "limit": 10, "offset": 0 }),
	)
	.await?;
	let items = items.as_array().unwrap();
	assert_eq!(items.len(), 2);
	let groceries = items
		.iter()
		.find(|item| item["title"] == "Groceries")
		.expect("Groceries note");
	assert_eq!(groceries["external_id"], "first");
	assert_eq!(groceries["preview"], "apples from kitchen");
	let paged = rpc(
		&harness,
		"query:sources.list_items",
		json!({ "source_id": source_id, "limit": 1, "offset": 1 }),
	)
	.await?;
	assert_eq!(paged.as_array().unwrap().len(), 1);
	// The page below an item, by its place and not by how many are above it.
	let below = rpc(
		&harness,
		"query:sources.list_items",
		json!({ "source_id": source_id, "limit": 10, "offset": 0, "after": items[0]["position"] }),
	)
	.await?;
	assert_eq!(below.as_array().unwrap()[..], items[1..]);

	let item = rpc(
		&harness,
		"query:sources.get_item",
		json!({ "source_id": source_id, "item_id": groceries["id"] }),
	)
	.await?;
	assert_eq!(item["title"], "Groceries");
	let missing = rpc(
		&harness,
		"query:sources.get_item",
		json!({ "source_id": source_id, "item_id": "no-such-item" }),
	)
	.await?;
	assert!(missing.is_null());

	let hits = rpc(
		&harness,
		"query:sources.search",
		json!({ "query": "apples", "source_id": source_id, "limit": 10 }),
	)
	.await?;
	let hits_text = hits.to_string();
	assert!(hits_text.contains("Groceries"), "{hits_text}");
	assert!(!hits_text.contains("Trip"), "{hits_text}");

	// Renaming and a new folder; a blank required field is refused.
	let error = rpc_error(
		&harness,
		"action:sources.update.input",
		json!({ "source_id": source_id, "config": { "folder": "" } }),
	)
	.await;
	assert!(error.contains("folder"), "{error}");
	let updated = rpc(
		&harness,
		"action:sources.update.input",
		json!({ "source_id": source_id, "name": "  Kitchen notes ", "config": { "folder": "pantry" } }),
	)
	.await?;
	assert_eq!(updated["name"], "Kitchen notes");
	let config = rpc(
		&harness,
		"query:sources.config",
		json!({ "source_id": source_id }),
	)
	.await?;
	assert_eq!(config["config"]["folder"], "pantry");
	assert_eq!(config["stored_secrets"], json!(["token"]));

	// `wing sources reload-adapter` re-reads an adapter whose files changed on disk.
	let manifest = harness
		.core
		.context
		.data_dir
		.join("adapters/installed/fixture/adapter.toml");
	let edited = std::fs::read_to_string(&manifest)?.replacen(
		"version = \"1.0.0\"",
		"version = \"1.0.1\"",
		1,
	);
	std::fs::write(&manifest, edited)?;
	let reloaded = rpc(
		&harness,
		"action:adapters.update.input",
		json!({ "adapter_id": "fixture" }),
	)
	.await?;
	assert_eq!(reloaded["old_version"], "1.0.0");
	assert_eq!(reloaded["new_version"], "1.0.1");
	assert_eq!(reloaded["schema_changed"], false);
	let error = rpc_error(
		&harness,
		"action:adapters.update.input",
		json!({ "adapter_id": "missing" }),
	)
	.await;
	assert!(error.contains("adapter store"), "{error}");
	for (method, payload, message) in [
		(
			"action:adapters.update.input",
			json!({ "adapter_id": " " }),
			"Adapter ID cannot be empty",
		),
		(
			"action:sources.sync.input",
			json!({ "source_id": "" }),
			"Source ID cannot be empty",
		),
		(
			"action:sources.delete.input",
			json!({ "source_id": "" }),
			"Source ID cannot be empty",
		),
		(
			"query:sources.get",
			json!({ "source_id": "" }),
			"source_id cannot be empty",
		),
		(
			"query:sources.list_items",
			json!({ "source_id": " ", "limit": 1, "offset": 0 }),
			"source_id cannot be empty",
		),
		(
			"query:sources.get_item",
			json!({ "source_id": "x", "item_id": " " }),
			"item_id cannot be empty",
		),
	] {
		let error = rpc_error(&harness, method, payload).await;
		assert!(error.contains(message), "{method}: {error}");
	}

	let deleted = rpc(
		&harness,
		"action:sources.delete.input",
		json!({ "source_id": source_id }),
	)
	.await?;
	assert_eq!(deleted["deleted"], true);
	assert_eq!(
		rpc(&harness, "query:sources.list", json!({})).await?,
		json!([])
	);
	let error = rpc_error(
		&harness,
		"action:sources.delete.input",
		json!({ "source_id": source_id }),
	)
	.await;
	assert!(!error.is_empty());

	harness.shutdown().await?;
	Ok(())
}

#[tokio::test]
async fn adapter_store_lists_and_removes_installed_adapters_without_the_network() -> Result<()> {
	let harness = harness("ops_adapter_store").await?;
	install_fixture_adapter(&harness.core.context.data_dir)?;

	// No index was ever fetched: the listing shows nothing to install or update.
	let listing = rpc(&harness, "query:adapters.store.list", json!({})).await?;
	assert_eq!(listing["updates"], 0);

	let error = rpc_error(
		&harness,
		"action:adapters.store.remove.input",
		json!({ "id": "  " }),
	)
	.await;
	assert!(error.contains("Adapter id cannot be empty"), "{error}");
	let error = rpc_error(
		&harness,
		"action:adapters.store.install.input",
		json!({ "id": "" }),
	)
	.await;
	assert!(error.contains("Adapter id cannot be empty"), "{error}");
	let error = rpc_error(
		&harness,
		"action:adapters.store.remove.input",
		json!({ "id": "never-installed" }),
	)
	.await;
	assert!(!error.is_empty());

	// A mirror on loopback: the index downloads, but its signature is missing or wrong.
	let mirror = serve_store_mirror().await?;
	std::env::set_var(INDEX_URL_ENV, format!("{mirror}/missing/index.json"));
	let error = rpc_error(&harness, "action:adapters.store.refresh.input", json!({})).await;
	assert!(
		error.contains("Download of") && error.contains(".minisig"),
		"{error}"
	);
	std::env::set_var(INDEX_URL_ENV, format!("{mirror}/forged/index.json"));
	let refresh_error = rpc_error(&harness, "action:adapters.store.refresh.input", json!({})).await;
	let install_error = rpc_error(
		&harness,
		"action:adapters.store.install.input",
		json!({ "id": "fixture" }),
	)
	.await;
	std::env::remove_var(INDEX_URL_ENV);
	assert!(!refresh_error.contains("Download of"), "{refresh_error}");
	assert_eq!(
		install_error, refresh_error,
		"install fetches the same index when none is cached"
	);
	// Nothing was accepted, so the listing still has no index.
	let listing = rpc(&harness, "query:adapters.store.list", json!({})).await?;
	assert!(listing["sequence"].is_null());

	// Removing the installed adapter unloads it from the open library.
	assert!(rpc(&harness, "query:adapters.list", json!({}))
		.await?
		.to_string()
		.contains("\"fixture\""));
	let store_root = harness.core.context.data_dir.join("adapters");
	std::fs::write(
		store_root.join("adapters.lock.json"),
		json!({
			"lockfile_version": 1,
			"adapters": { "fixture": {
				"version": "1.0.0",
				"sha256": "00",
				"trust": "community",
				"permissions": {},
				"installed_at": "2026-12-03T00:00:00Z",
			}},
		})
		.to_string(),
	)?;
	let removed = rpc(
		&harness,
		"action:adapters.store.remove.input",
		json!({ "id": " fixture " }),
	)
	.await?;
	assert_eq!(removed["id"], "fixture");
	assert!(!store_root.join("installed/fixture").exists());
	assert!(!rpc(&harness, "query:adapters.list", json!({}))
		.await?
		.to_string()
		.contains("\"fixture\""));

	harness.shutdown().await?;
	Ok(())
}

#[tokio::test]
async fn adapter_store_installs_from_a_local_registry_syncs_and_restores_the_lockfile() -> Result<()>
{
	let harness = harness("ops_adapter_registry").await?;
	// The official index is unreachable; the extra registry still works on its own.
	let registry = serve_registry_folder().await?;
	std::env::set_var(INDEX_URL_ENV, format!("{registry}/official/index.json"));

	let bad = rpc_error(
		&harness,
		"action:adapters.store.registries.add.input",
		json!({ "name": "local", "url": "http://example.test/index.json", "public_key": "x" }),
	)
	.await;
	assert!(bad.contains("https"), "{bad}");
	let key = std::fs::read_to_string(store_fixture("local.pub"))?;
	rpc(
		&harness,
		"action:adapters.store.registries.add.input",
		json!({ "name": "local", "url": format!("{registry}/local/index.json"), "public_key": key }),
	)
	.await?;
	let registries = rpc(&harness, "query:adapters.store.registries.list", json!({})).await?;
	assert_eq!(registries[0]["name"], "local");
	assert!(registries[0]["sequence"].is_null(), "not fetched yet");

	let listing = rpc(&harness, "action:adapters.store.refresh.input", json!({})).await?;
	let card = listing["adapters"]
		.as_array()
		.unwrap()
		.iter()
		.find(|card| card["id"] == "text-notes")
		.unwrap_or_else(|| panic!("text-notes missing from {listing}"))
		.clone();
	assert_eq!(card["registry"], "local");
	assert_eq!(card["trust"], "community");
	assert!(
		card["icon_svg"]
			.as_str()
			.unwrap_or_default()
			.contains("<svg"),
		"the icon URL is relative to the index: {card}"
	);
	let registries = rpc(&harness, "query:adapters.store.registries.list", json!({})).await?;
	assert_eq!(registries[0]["sequence"], 3);

	// Install asks for consent, then downloads the archive the index lists by a relative URL.
	let refused = rpc_error(
		&harness,
		"action:adapters.store.install.input",
		json!({ "id": "text-notes" }),
	)
	.await;
	assert!(refused.contains("asks for permissions"), "{refused}");
	let installed = rpc(
		&harness,
		"action:adapters.store.install.input",
		json!({ "id": "text-notes", "accept_permissions": true }),
	)
	.await?;
	assert_eq!(installed["version"], "0.1.0");

	// The template adapter syncs a folder of .txt files in the open library.
	let notes = tempfile::tempdir()?;
	std::fs::write(notes.path().join("groceries.txt"), "milk eggs and bread\n")?;
	std::fs::write(notes.path().join("todo.txt"), "Call the bank\n")?;
	std::fs::write(notes.path().join("readme.md"), "not a note\n")?;
	let created = rpc(
		&harness,
		"action:sources.create.input",
		json!({
			"name": "Text notes",
			"adapter_id": "text-notes",
			"config": { "folder": notes.path().to_string_lossy() },
		}),
	)
	.await?;
	let source_id = created["id"].as_str().unwrap().to_string();
	let receipt = rpc(
		&harness,
		"action:sources.sync.input",
		json!({ "source_id": source_id }),
	)
	.await?;
	wait_for_job(&harness, &receipt["id"]).await?;
	let items = rpc(
		&harness,
		"query:sources.list_items",
		json!({ "source_id": source_id, "limit": 10, "offset": 0 }),
	)
	.await?;
	let mut titles: Vec<String> = items
		.as_array()
		.unwrap()
		.iter()
		.map(|item| item["title"].as_str().unwrap_or_default().to_string())
		.collect();
	titles.sort();
	assert_eq!(titles, ["groceries", "todo"], "{items}");

	// The lockfile records where it came from; the registry cannot go while it is installed.
	let lock = rpc(&harness, "query:adapters.store.lock", json!({})).await?;
	assert_eq!(lock["adapters"], 1);
	let lockfile = lock["lockfile"].as_str().unwrap().to_string();
	assert!(lockfile.contains("\"registry\": \"local\""), "{lockfile}");
	let blocked = rpc_error(
		&harness,
		"action:adapters.store.registries.remove.input",
		json!({ "name": "local" }),
	)
	.await;
	assert!(blocked.contains("text-notes"), "{blocked}");

	// Restore on a machine without the adapter: a dry run lists it, consent is required, and
	// the restore installs the exact locked version again.
	rpc(
		&harness,
		"action:adapters.store.remove.input",
		json!({ "id": "text-notes" }),
	)
	.await?;
	let error = rpc_error(
		&harness,
		"action:adapters.store.restore.input",
		json!({ "lockfile": "not json" }),
	)
	.await;
	assert!(error.contains("adapters.lock.json"), "{error}");
	let plan = rpc(
		&harness,
		"action:adapters.store.restore.input",
		json!({ "lockfile": lockfile, "dry_run": true }),
	)
	.await?;
	assert_eq!(plan["results"][0]["outcome"], "would_install");
	assert_eq!(
		plan["results"][0]["permissions"]["read"][0],
		"{config.folder}"
	);
	let refused = rpc_error(
		&harness,
		"action:adapters.store.restore.input",
		json!({ "lockfile": lockfile }),
	)
	.await;
	assert!(
		refused.contains("text-notes ask for permissions"),
		"{refused}"
	);
	let restored = rpc(
		&harness,
		"action:adapters.store.restore.input",
		json!({ "lockfile": lockfile, "accept_permissions": true }),
	)
	.await?;
	assert_eq!(restored["results"][0]["outcome"], "installed", "{restored}");
	assert_eq!(restored["results"][0]["version"], "0.1.0");
	let again = rpc(
		&harness,
		"action:adapters.store.restore.input",
		json!({ "lockfile": lockfile, "accept_permissions": true }),
	)
	.await?;
	assert_eq!(again["results"][0]["outcome"], "already_installed");
	let adapters = rpc(&harness, "query:adapters.list", json!({})).await?;
	assert!(
		adapters
			.as_array()
			.unwrap()
			.iter()
			.any(|adapter| adapter["id"] == "text-notes"),
		"the restored adapter is loaded in the open library: {adapters}"
	);

	rpc(
		&harness,
		"action:adapters.store.remove.input",
		json!({ "id": "text-notes" }),
	)
	.await?;
	rpc(
		&harness,
		"action:adapters.store.registries.remove.input",
		json!({ "name": "local" }),
	)
	.await?;
	std::env::remove_var(INDEX_URL_ENV);
	assert_eq!(
		rpc(&harness, "query:adapters.store.registries.list", json!({})).await?,
		json!([])
	);
	Ok(())
}

fn store_fixture(name: &str) -> std::path::PathBuf {
	Path::new(env!("CARGO_MANIFEST_DIR"))
		.join("../crates/archive/tests/fixtures/store/local")
		.join(name)
}

/// Serves `crates/archive/tests/fixtures/store/local/` under `/local/`, a registry signed with
/// its own test key, and answers 404 for anything else (the official index).
async fn serve_registry_folder() -> Result<String> {
	use tokio::io::{AsyncReadExt, AsyncWriteExt};
	let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
	let address = listener.local_addr()?;
	tokio::spawn(async move {
		while let Ok((mut stream, _)) = listener.accept().await {
			tokio::spawn(async move {
				let mut request = vec![0u8; 4096];
				let read = stream.read(&mut request).await.unwrap_or(0);
				let request = String::from_utf8_lossy(&request[..read]);
				let path = request.split_whitespace().nth(1).unwrap_or("/").to_string();
				let file = path
					.strip_prefix("/local/")
					.filter(|name| !name.contains('/') && !name.contains(".."))
					.and_then(|name| std::fs::read(store_fixture(name)).ok());
				let response = match file {
					Some(body) => {
						let mut response = format!(
							"HTTP/1.1 200 OK\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
							body.len()
						)
						.into_bytes();
						response.extend(body);
						response
					}
					None => {
						b"HTTP/1.1 404 Not Found\r\ncontent-length: 0\r\nconnection: close\r\n\r\n"
							.to_vec()
					}
				};
				let _ = stream.write_all(&response).await;
				let _ = stream.shutdown().await;
			});
		}
	});
	Ok(format!("http://{address}"))
}

/// A loopback HTTP server for the adapter store: `/missing/...` answers 404 for the
/// signature, everything else answers 200 with a body that is not a signed index.
async fn serve_store_mirror() -> Result<String> {
	use tokio::io::{AsyncReadExt, AsyncWriteExt};
	let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
	let address = listener.local_addr()?;
	tokio::spawn(async move {
		while let Ok((mut stream, _)) = listener.accept().await {
			tokio::spawn(async move {
				let mut request = vec![0u8; 4096];
				let read = stream.read(&mut request).await.unwrap_or(0);
				let request = String::from_utf8_lossy(&request[..read]);
				let path = request.split_whitespace().nth(1).unwrap_or("/").to_string();
				let response = if path.starts_with("/missing/") && path.ends_with(".minisig") {
					"HTTP/1.1 404 Not Found\r\ncontent-length: 0\r\nconnection: close\r\n\r\n"
						.to_string()
				} else {
					let body = "not a signed index";
					format!(
						"HTTP/1.1 200 OK\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
						body.len()
					)
				};
				let _ = stream.write_all(response.as_bytes()).await;
				let _ = stream.shutdown().await;
			});
		}
	});
	Ok(format!("http://{address}"))
}

/// Returns the library's row for `fingerprint` on this device, creating it when the
/// library does not track the volume yet, and makes it user-visible.
async fn tracked_volume_row(harness: &IndexingHarness, fingerprint: &str) -> Result<Uuid> {
	let db = harness.library.db().conn();
	let existing = entities::volume::Entity::find()
		.filter(entities::volume::Column::DeviceId.eq(harness.device_id))
		.filter(entities::volume::Column::Fingerprint.eq(fingerprint))
		.one(db)
		.await?;
	let row = match existing {
		Some(row) => row,
		None => {
			let uuid = create_test_volume(
				&harness.library,
				harness.device_id,
				fingerprint,
				"Test root",
			)
			.await?;
			entities::volume::Entity::find()
				.filter(entities::volume::Column::Uuid.eq(uuid))
				.one(db)
				.await?
				.expect("volume row just created")
		}
	};
	let uuid = row.uuid;
	let mut row: entities::volume::ActiveModel = row.into();
	row.is_user_visible = Set(Some(true));
	row.update(db).await?;
	Ok(uuid)
}

#[tokio::test]
async fn volume_index_lists_the_volume_root_and_saves_its_counts() -> Result<()> {
	let harness = harness("ops_volume_index").await?;
	let error = rpc_error(
		&harness,
		"action:volumes.index.input",
		json!({ "fingerprint": "no-such-volume" }),
	)
	.await;
	assert!(error.contains("Volume not found"), "{error}");

	let volume = harness
		.core
		.context
		.volume_manager
		.volume_for_path(harness.temp_path())
		.await
		.expect("the test folder is on a known volume");
	tracked_volume_row(&harness, &volume.fingerprint.0).await?;

	let output = rpc(
		&harness,
		"action:volumes.index.input",
		json!({ "fingerprint": volume.fingerprint.0, "scope": "Current" }),
	)
	.await?;
	assert_eq!(output["volume_id"], json!(volume.id));
	assert!(output["message"]
		.as_str()
		.unwrap()
		.starts_with(&format!("Indexing volume '{}'", volume.name)));
	assert!(output["total_files"].is_null());

	let db = harness.library.db().conn();
	let row = eventually("volume counts", || async {
		let row = entities::volume::Entity::find()
			.filter(entities::volume::Column::Fingerprint.eq(&volume.fingerprint.0))
			.one(db)
			.await?
			.expect("volume row");
		Ok(row.last_indexed_at.is_some().then_some(row))
	})
	.await?;
	assert!(row.total_file_count.is_some());
	assert!(row.total_directory_count.unwrap() >= 1);

	harness.shutdown().await?;
	Ok(())
}

#[tokio::test]
async fn reset_requires_confirmation_and_empties_the_data_directory() -> Result<()> {
	let harness = harness("ops_reset").await?;
	let data_dir = harness.core.context.data_dir.clone();
	assert!(std::fs::read_dir(&data_dir)?.next().is_some());

	let error = RpcServer::execute_json_operation(
		"action:core.reset.input",
		None,
		json!({ "confirm": false }),
		&harness.core,
	)
	.await
	.unwrap_err();
	assert!(error.contains("Reset must be confirmed"), "{error}");
	assert!(std::fs::read_dir(&data_dir)?.next().is_some());

	let output = RpcServer::execute_json_operation(
		"action:core.reset.input",
		None,
		json!({ "confirm": true }),
		&harness.core,
	)
	.await
	.map_err(anyhow::Error::msg)?;
	assert_eq!(output["success"], true);
	assert!(output["message"].as_str().unwrap().contains("restart"));
	assert_eq!(
		std::fs::read_dir(&data_dir)?.count(),
		0,
		"the data directory still has files"
	);
	assert!(harness.core.libraries.list().await.is_empty());

	// A data directory that is gone reports that nothing was reset.
	std::fs::remove_dir(&data_dir)?;
	let output = RpcServer::execute_json_operation(
		"action:core.reset.input",
		None,
		json!({ "confirm": true }),
		&harness.core,
	)
	.await
	.map_err(anyhow::Error::msg)?;
	assert_eq!(output["success"], false);
	assert_eq!(output["message"], "Data directory does not exist");
	Ok(())
}

/// The folder has more than the data of the instance: the named instances, received files, and what
/// people put beside their libraries. A daemon that loses its lock file cannot be found any more.
#[tokio::test]
async fn a_reset_in_the_app_deletes_only_the_data_of_the_instance() -> Result<()> {
	let harness = harness("ops_reset_others").await?;
	let data_dir = harness.core.context.data_dir.clone();
	let elsewhere = harness.core.context.data_dir.with_file_name("elsewhere");
	let kept = [
		data_dir.join("daemon.lock"),
		data_dir.join("instances").join("dev").join("device.json"),
		data_dir.join("Wingdrop").join("photo.jpg"),
		data_dir.join("cli.json"),
		data_dir.join("backup of mine").join("library.db"),
		data_dir.join("notes of mine.txt"),
		elsewhere.join("model.bin"),
	];
	for file in &kept {
		std::fs::create_dir_all(file.parent().unwrap())?;
		std::fs::write(file, "keep")?;
	}
	#[cfg(unix)]
	std::os::unix::fs::symlink(&elsewhere, data_dir.join("models"))?;

	let output = RpcServer::execute_json_operation(
		"action:core.reset.input",
		None,
		json!({ "confirm": true }),
		&harness.core,
	)
	.await
	.map_err(anyhow::Error::msg)?;
	assert_eq!(output["success"], true, "{output}");
	assert_eq!(output["remaining"], json!([]));
	for file in &kept {
		let text = std::fs::read_to_string(file).ok();
		assert_eq!(text.as_deref(), Some("keep"), "{file:?}");
	}
	let mut left: Vec<_> = std::fs::read_dir(&data_dir)?
		.map(|entry| entry.unwrap().file_name().into_string().unwrap())
		.collect();
	left.sort();
	assert_eq!(
		left,
		[
			"Wingdrop",
			"backup of mine",
			"cli.json",
			"daemon.lock",
			"instances",
			"notes of mine.txt"
		]
	);
	Ok(())
}

/// The daemon runs on, so on Windows it can have some of its files open.
#[tokio::test]
async fn a_reset_in_the_app_goes_on_after_a_file_it_cannot_delete() -> Result<()> {
	let harness = harness("ops_reset_open").await?;
	let data_dir = harness.core.context.data_dir.clone();
	let folder = data_dir.join("cache").join("in use");
	std::fs::create_dir_all(&folder)?;
	std::fs::write(folder.join("file"), "open")?;
	#[cfg(windows)]
	let _open = {
		use std::os::windows::fs::OpenOptionsExt;
		std::fs::OpenOptions::new()
			.read(true)
			.share_mode(0)
			.open(folder.join("file"))?
	};
	#[cfg(unix)]
	{
		use std::os::unix::fs::PermissionsExt;
		std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o555))?;
		// Root deletes it all the same, so there is nothing to see.
		if std::fs::write(folder.join("probe"), "").is_ok() {
			return Ok(());
		}
	}
	// `libraries`, `logs` and the settings come after `cache`.
	assert!(data_dir.join("libraries").exists());

	let output = RpcServer::execute_json_operation(
		"action:core.reset.input",
		None,
		json!({ "confirm": true }),
		&harness.core,
	)
	.await
	.map_err(anyhow::Error::msg)?;
	#[cfg(unix)]
	{
		use std::os::unix::fs::PermissionsExt;
		std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o755))?;
	}
	assert_eq!(output["success"], false, "{output}");
	assert_eq!(output["remaining"], json!(["cache"]));
	assert!(output["message"].as_str().unwrap().contains("cache"));
	assert!(folder.join("file").exists());
	let left = std::fs::read_dir(&data_dir)?.count();
	assert_eq!(left, 1, "only the cache is left");
	Ok(())
}

/// The lock that this test holds stands for another daemon on the same libraries folder.
#[tokio::test]
async fn reset_leaves_a_library_that_another_daemon_has_open() -> Result<()> {
	let harness = harness("ops_reset_shared").await?;
	let libraries = &harness.core.libraries;
	let data_dir = harness.core.context.data_dir.clone();
	let mut paths = Vec::new();
	for name in ["Closed", "Used"] {
		let library = libraries
			.create_library(name, None, harness.core.context.clone())
			.await?;
		let (id, path) = (library.id(), library.path().to_path_buf());
		drop(library);
		libraries.close_library(id).await?;
		paths.push(path);
	}
	let [closed, used] = [&paths[0], &paths[1]];
	let database = std::fs::read(used.join("library.db"))?;
	let owner = wing_core::library::LibraryLock::acquire(used)?;

	let reset = || async {
		RpcServer::execute_json_operation(
			"action:core.reset.input",
			None,
			json!({ "confirm": true }),
			&harness.core,
		)
		.await
		.map_err(anyhow::Error::msg)
	};
	let output = reset().await?;
	assert!(
		std::fs::read(used.join("library.db")).is_ok_and(|now| now == database)
			&& used.join("library.json").exists(),
		"the library of the other daemon is gone"
	);
	assert!(!closed.exists());
	assert_eq!(output["success"], true);
	assert_eq!(output["kept_libraries"], json!(["Used"]));
	assert!(output["message"].as_str().unwrap().contains("Used"));
	let left: Vec<_> = std::fs::read_dir(&data_dir)?
		.map(|entry| entry.unwrap().path())
		.collect();
	assert_eq!(left, [used.parent().unwrap()], "settings and caches stay");
	assert_eq!(std::fs::read_dir(&left[0])?.count(), 1);

	// The libraries folder can also be a link to where another daemon keeps its own.
	let elsewhere = tempfile::tempdir()?;
	let shared = elsewhere.path().join("shared");
	drop(owner);
	std::fs::rename(&left[0], &shared)?;
	#[cfg(unix)]
	{
		std::os::unix::fs::symlink(&shared, &left[0])?;
		let output = reset().await?;
		assert_eq!(output["kept_libraries"], json!([]));
		assert!(std::fs::symlink_metadata(&left[0]).is_err());
		assert!(shared
			.join(used.file_name().unwrap())
			.join("library.json")
			.exists());
	}
	Ok(())
}

/// One library that cannot be deleted does not stop the reset.
#[tokio::test]
async fn reset_goes_on_after_what_it_cannot_delete_and_names_it() -> Result<()> {
	let harness = harness("ops_reset_partly").await?;
	let libraries = &harness.core.libraries;
	let data_dir = harness.core.context.data_dir.clone();
	let mut paths = Vec::new();
	for name in ["Closed", "Open", "Stuck"] {
		let library = libraries
			.create_library(name, None, harness.core.context.clone())
			.await?;
		let (id, path) = (library.id(), library.path().to_path_buf());
		drop(library);
		if name != "Open" {
			libraries.close_library(id).await?;
		}
		paths.push(path);
	}
	let [closed, open, stuck] = [&paths[0], &paths[1], &paths[2]];
	// Files cannot be written where a folder is, neither the mark of a deletion nor a lock.
	std::fs::create_dir_all(open.join(".winglibrary.deleting").join("x"))?;
	std::fs::create_dir_all(stuck.join(".winglibrary.lock").join("x"))?;
	// The disk of this one is not there.
	let link = closed.with_file_name("Away.winglibrary");
	#[cfg(unix)]
	std::os::unix::fs::symlink(data_dir.join("nowhere"), &link)?;

	let output = RpcServer::execute_json_operation(
		"action:core.reset.input",
		None,
		json!({ "confirm": true }),
		&harness.core,
	)
	.await
	.map_err(anyhow::Error::msg)?;
	assert!(!closed.exists());
	assert!(std::fs::symlink_metadata(&link).is_err(), "the link stays");
	assert!(libraries.list().await.is_empty());
	let left: Vec<_> = std::fs::read_dir(&data_dir)?
		.map(|entry| entry.unwrap().path())
		.collect();
	assert_eq!(
		left,
		[closed.parent().unwrap()],
		"settings and pairings stay"
	);
	assert_eq!(output["success"], false);
	assert_eq!(output["kept_libraries"], json!([]));
	let names = ["Open.winglibrary", "Stuck.winglibrary"]
		.map(|name| Path::new("libraries").join(name).display().to_string());
	assert_eq!(output["remaining"], json!(names));
	for name in names {
		assert!(output["message"].as_str().unwrap().contains(&name));
	}
	Ok(())
}

/// Runs the job a receipt names and returns the path its output reports.
/// A job started through RPC. The event subscription is opened before the call, so a
/// job that finishes before the test looks at it still reports its outcome.
struct StartedJob {
	id: String,
	events: wing_core::infra::event::EventSubscriber,
}

async fn start_job(harness: &IndexingHarness, method: &str, payload: Value) -> Result<StartedJob> {
	let events = harness.core.events.subscribe();
	let receipt = rpc(harness, method, payload).await?;
	let id: Uuid = serde_json::from_value(receipt["id"].clone())?;
	Ok(StartedJob {
		id: id.to_string(),
		events,
	})
}

/// Waits for a started job and returns the path its output names.
async fn job_output_path(mut job: StartedJob) -> Result<std::path::PathBuf> {
	use tokio::sync::broadcast::error::RecvError;
	use wing_core::infra::event::Event;

	let id = job.id.clone();
	let output = tokio::time::timeout(Duration::from_secs(60), async {
		loop {
			match job.events.recv().await {
				Ok(Event::JobCompleted { job_id, output, .. }) if job_id == id => {
					return Ok(output)
				}
				Ok(Event::JobFailed { job_id, error, .. }) if job_id == id => {
					anyhow::bail!("job {id} failed: {error}")
				}
				Ok(Event::JobCancelled { job_id, .. }) if job_id == id => {
					anyhow::bail!("job {id} was cancelled")
				}
				Ok(_) | Err(RecvError::Lagged(_)) => {}
				Err(RecvError::Closed) => {
					anyhow::bail!("the event bus closed before job {id} ended")
				}
			}
		}
	})
	.await
	.map_err(|_| anyhow::anyhow!("job {id} did not finish within 60s"))??;
	match output {
		wing_core::infra::job::output::JobOutput::Custom(value) => {
			Ok(serde_json::from_value(value["path"].clone())?)
		}
		other => anyhow::bail!("unexpected job output {other:?}"),
	}
}

fn local_path(path: &Path) -> Value {
	serde_json::to_value(WingPath::local(path)).expect("a local path serializes")
}

#[tokio::test]
async fn archives_are_compressed_extracted_and_opened_through_rpc() -> Result<()> {
	let harness = harness("ops_archives").await?;
	let root = harness.temp_path().join("archives");
	let sub = root.join("sub");
	tokio::fs::create_dir_all(&sub).await?;
	tokio::fs::write(root.join("a.txt"), "alpha").await?;
	tokio::fs::write(sub.join("b.txt"), "beta").await?;
	let out = root.join("out");
	tokio::fs::create_dir_all(&out).await?;

	// Requests that cannot run are refused before a job starts.
	let compress = |sources: Vec<Value>, name: &str, format: &str| {
		json!({
			"sources": sources,
			"destination": local_path(&root),
			"name": name,
			"format": format,
		})
	};
	let error = rpc_error(
		&harness,
		"action:archive.compress.input",
		compress(vec![], "empty", "zip"),
	)
	.await;
	assert!(error.contains("Nothing to compress"), "{error}");
	let error = rpc_error(
		&harness,
		"action:archive.compress.input",
		compress(
			vec![serde_json::to_value(WingPath::content(Uuid::new_v4()))?],
			"remote",
			"zip",
		),
	)
	.await;
	assert!(error.contains("files on this device"), "{error}");
	let error = rpc_error(
		&harness,
		"action:archive.compress.input",
		compress(vec![local_path(&root.join("a.txt"))], "bad/name", "zip"),
	)
	.await;
	assert!(error.contains("name"), "{error}");
	let error = rpc_error(
		&harness,
		"action:archive.compress.input",
		compress(
			vec![local_path(&root.join("a.txt")), local_path(&sub)],
			"two",
			"bzip2",
		),
	)
	.await;
	assert!(error.contains("Standalone Bzip2"), "{error}");

	// A zip of a file and a folder; compressing again picks a free name.
	let sources = vec![local_path(&root.join("a.txt")), local_path(&sub)];
	let receipt = start_job(
		&harness,
		"action:archive.compress.input",
		compress(sources.clone(), "bundle", "zip"),
	)
	.await?;
	let bundle = job_output_path(receipt).await?;
	assert_eq!(bundle, root.join("bundle.zip"));
	let receipt = start_job(
		&harness,
		"action:archive.compress.input",
		compress(sources, "bundle", "zip"),
	)
	.await?;
	assert_eq!(job_output_path(receipt).await?, root.join("bundle 2.zip"));

	// Several top-level entries land in a folder named after the archive.
	let receipt = start_job(
		&harness,
		"action:archive.extract.input",
		json!({ "archive": local_path(&bundle), "destination": local_path(&out) }),
	)
	.await?;
	let extracted = job_output_path(receipt).await?;
	assert_eq!(extracted, out.join("bundle"));
	assert_eq!(
		tokio::fs::read_to_string(extracted.join("a.txt")).await?,
		"alpha"
	);
	assert_eq!(
		tokio::fs::read_to_string(extracted.join("sub").join("b.txt")).await?,
		"beta"
	);

	// A path inside the archive extracts just that member.
	let receipt = start_job(
		&harness,
		"action:archive.extract.input",
		json!({
			"archive": local_path(&bundle.join("sub").join("b.txt")),
			"destination": local_path(&out),
		}),
	)
	.await?;
	let member = job_output_path(receipt).await?;
	assert_eq!(member, out.join("b.txt"));
	assert_eq!(tokio::fs::read_to_string(&member).await?, "beta");

	// A single entry is placed as itself, next to an existing copy.
	let receipt = start_job(
		&harness,
		"action:archive.compress.input",
		compress(vec![local_path(&root.join("a.txt"))], "single", "tar_gz"),
	)
	.await?;
	let single = job_output_path(receipt).await?;
	assert_eq!(single, root.join("single.tar.gz"));
	for expected in ["a.txt", "a 2.txt"] {
		let receipt = start_job(
			&harness,
			"action:archive.extract.input",
			json!({ "archive": local_path(&single), "destination": local_path(&out) }),
		)
		.await?;
		assert_eq!(job_output_path(receipt).await?, out.join(expected));
	}

	// Opening a member extracts a copy into the cache; a plain file opens in place.
	let opened = rpc(
		&harness,
		"action:archive.open_member.input",
		json!({ "path": local_path(&bundle.join("a.txt")) }),
	)
	.await?;
	let copy = opened["path"].as_str().unwrap();
	assert_ne!(Path::new(copy), bundle.join("a.txt"));
	assert_eq!(tokio::fs::read_to_string(copy).await?, "alpha");
	let plain = rpc(
		&harness,
		"action:archive.open_member.input",
		json!({ "path": local_path(&root.join("a.txt")) }),
	)
	.await?;
	assert_eq!(
		Path::new(plain["path"].as_str().unwrap()),
		root.join("a.txt")
	);
	let error = rpc_error(
		&harness,
		"action:archive.open_member.input",
		json!({ "path": local_path(&bundle.join("missing.txt")) }),
	)
	.await;
	assert!(!error.is_empty());

	// Files that are not archives are refused; a damaged archive fails its job.
	let error = rpc_error(
		&harness,
		"action:archive.extract.input",
		json!({ "archive": local_path(&root.join("a.txt")), "destination": local_path(&out) }),
	)
	.await;
	assert!(error.contains("Not a supported archive"), "{error}");
	let broken = root.join("broken.zip");
	tokio::fs::write(&broken, "this is not a zip file").await?;
	let receipt = start_job(
		&harness,
		"action:archive.extract.input",
		json!({ "archive": local_path(&broken), "destination": local_path(&out) }),
	)
	.await?;
	assert!(job_output_path(receipt).await.is_err());
	let mut leftovers = tokio::fs::read_dir(&out).await?;
	while let Some(entry) = leftovers.next_entry().await? {
		let name = entry.file_name().to_string_lossy().into_owned();
		assert!(
			!name.contains("wingdrive-extract"),
			"a failed extraction left {name} behind"
		);
	}

	harness.shutdown().await?;
	Ok(())
}

#[tokio::test]
async fn locations_are_suggested_indexed_on_demand_and_exported_with_media() -> Result<()> {
	let harness = harness("ops_locations").await?;
	let home = harness.temp_path().join("home");
	let documents = home.join("Documents");
	tokio::fs::create_dir_all(&documents).await?;
	tokio::fs::create_dir_all(home.join("Music")).await?;
	tokio::fs::write(documents.join("photo.jpg"), "not really a photo").await?;
	tokio::fs::write(documents.join("song.mp3"), "not really a song").await?;

	// Suggestions are the usual folders under the home directory that exist.
	let real_home = std::env::var_os("HOME");
	std::env::set_var("HOME", &home);
	let suggested = rpc(&harness, "query:locations.suggested", json!(null)).await;
	let names = |output: &Value| -> Vec<String> {
		output["locations"]
			.as_array()
			.unwrap()
			.iter()
			.map(|location| location["name"].as_str().unwrap().to_string())
			.collect()
	};
	let before = suggested.map(|output| names(&output));

	// A location added without indexing can be indexed later.
	let added = rpc(
		&harness,
		"action:locations.add.input",
		json!({
			"path": WingPath::local(&documents),
			"name": "Documents",
			"mode": "None",
			"job_policies": null,
		}),
	)
	.await;
	let after = rpc(&harness, "query:locations.suggested", json!(null))
		.await
		.map(|output| names(&output));
	match real_home {
		Some(value) => std::env::set_var("HOME", value),
		None => std::env::remove_var("HOME"),
	}
	assert_eq!(before?, ["Documents", "Music"]);
	assert_eq!(
		after?,
		["Music"],
		"a folder that is a location is not suggested"
	);
	let added = added?;
	let location: Uuid = serde_json::from_value(added["location_id"].clone())?;
	if !added["job_id"].is_null() {
		wait_for_job(&harness, &added["job_id"]).await?;
	}

	for (mode, message) in [
		("bogus", "Invalid index mode"),
		("none", "Cannot enable indexing with mode 'none'"),
	] {
		let error = rpc_error(
			&harness,
			"action:locations.enable_indexing.input",
			json!({ "id": location, "index_mode": mode }),
		)
		.await;
		assert!(error.contains(message), "{mode}: {error}");
	}
	let error = rpc_error(
		&harness,
		"action:locations.enable_indexing.input",
		json!({ "id": Uuid::new_v4() }),
	)
	.await;
	assert!(!error.is_empty());
	let enabled = rpc(
		&harness,
		"action:locations.enable_indexing.input",
		json!({ "id": location, "index_mode": "content" }),
	)
	.await?;
	assert_eq!(enabled["location_id"], json!(location));
	let job: Uuid = enabled["job_id"].as_str().unwrap().parse()?;
	wait_for_job(&harness, &json!(job)).await?;
	let error = rpc_error(
		&harness,
		"action:locations.enable_indexing.input",
		json!({ "id": location, "index_mode": "deep" }),
	)
	.await;
	assert!(
		error.contains("already indexed with mode 'content'"),
		"{error}"
	);

	// Jobs on demand: refused when the build or the location's policy does not allow them.
	let trigger = |job_type: &str, force: bool| json!({ "location_id": location, "job_type": job_type, "force": force });
	let error = rpc_error(
		&harness,
		"action:locations.triggerJob.input",
		trigger("object_detection", true),
	)
	.await;
	assert!(error.contains("not yet implemented"), "{error}");
	let error = rpc_error(
		&harness,
		"action:locations.triggerJob.input",
		trigger("ocr", true),
	)
	.await;
	assert!(error.contains("OCR has no engine"), "{error}");
	let error = rpc_error(
		&harness,
		"action:locations.triggerJob.input",
		json!({ "location_id": Uuid::new_v4(), "job_type": "ocr", "force": true }),
	)
	.await;
	assert!(!error.is_empty());
	#[cfg(not(feature = "speech-to-text"))]
	{
		let error = rpc_error(
			&harness,
			"action:locations.triggerJob.input",
			trigger("speech_to_text", true),
		)
		.await;
		assert!(error.contains("not enabled"), "{error}");
	}

	// Media data found for the content is exported with it.
	let db = harness.library.db().conn();
	let now = wing_core::timestamp::Timestamp::now();
	let image = entities::image_media_data::ActiveModel {
		uuid: Set(Uuid::new_v4()),
		width: Set(640),
		height: Set(480),
		camera_make: Set(Some("Lens & Co".to_string())),
		iso: Set(Some(200)),
		orientation: Set(Some(1)),
		latitude: Set(Some(-19.9)),
		date_taken: Set(Some(now)),
		created_at: Set(now),
		updated_at: Set(now),
		..Default::default()
	}
	.insert(db)
	.await?;
	let video = entities::video_media_data::ActiveModel {
		uuid: Set(Uuid::new_v4()),
		width: Set(1920),
		height: Set(1080),
		duration_seconds: Set(Some(12.5)),
		bit_rate: Set(Some(8_000_000)),
		codec: Set(Some("h264".to_string())),
		created_at: Set(now),
		updated_at: Set(now),
		..Default::default()
	}
	.insert(db)
	.await?;
	let audio = entities::audio_media_data::ActiveModel {
		uuid: Set(Uuid::new_v4()),
		duration_seconds: Set(Some(180.0)),
		title: Set(Some("It's a song".to_string())),
		year: Set(Some(1999)),
		created_at: Set(now),
		updated_at: Set(now),
		..Default::default()
	}
	.insert(db)
	.await?;
	for (name, image_id, video_id, audio_id) in [
		("photo", Some(image.id), Some(video.id), None),
		("song", None, None, Some(audio.id)),
	] {
		let entry = entities::entry::Entity::find()
			.filter(entities::entry::Column::Name.eq(name))
			.one(db)
			.await?
			.unwrap_or_else(|| panic!("{name} is indexed"));
		let content = entities::content_identity::Entity::find_by_id(
			entry
				.content_id
				.expect("content indexing identifies the file"),
		)
		.one(db)
		.await?
		.expect("content identity row");
		let mut content: entities::content_identity::ActiveModel = content.into();
		content.image_media_data_id = Set(image_id);
		content.video_media_data_id = Set(video_id);
		content.audio_media_data_id = Set(audio_id);
		content.update(db).await?;
	}

	let path = harness.temp_path().join("exports").join("documents.sql");
	let exported = rpc(
		&harness,
		"action:locations.export.input",
		json!({
			"location_uuid": location,
			"export_path": path,
			"include_content_identities": true,
			"include_media_data": true,
			"include_user_metadata": false,
			"include_tags": false,
		}),
	)
	.await?;
	assert_eq!(exported["stats"]["content_identities"], 2, "{exported}");
	assert_eq!(exported["stats"]["media_data"], 3, "{exported}");
	let sql = std::fs::read_to_string(&path)?;
	assert_eq!(exported["file_size_bytes"], sql.len() as u64);
	for table in ["image_media_data", "video_media_data", "audio_media_data"] {
		assert!(
			sql.contains(&format!("INSERT OR REPLACE INTO {table}")),
			"{table} missing from the export"
		);
		assert!(sql.contains(&format!("SET {table}_id = (SELECT id FROM {table}")));
	}
	assert!(sql.contains("UPDATE entries SET content_id"));

	// Each media row is exported whole: replaying its line in an empty copy of the
	// table gives back every field, quotes included.
	let scratch = sea_orm::Database::connect("sqlite::memory:").await?;
	for table in ["image_media_data", "video_media_data", "audio_media_data"] {
		let create: String = db
			.query_one_raw(sea_orm::Statement::from_string(
				sea_orm::DbBackend::Sqlite,
				format!("SELECT sql FROM sqlite_master WHERE type = 'table' AND name = '{table}'"),
			))
			.await?
			.expect("the table exists")
			.try_get_by_index(0)?;
		scratch.execute_unprepared(&create).await?;
		let insert = sql
			.lines()
			.find(|line| line.starts_with(&format!("INSERT OR REPLACE INTO {table} ")))
			.expect("the export has the row");
		scratch.execute_unprepared(insert).await?;
	}
	let image_copy = entities::image_media_data::Entity::find()
		.one(&scratch)
		.await?
		.expect("image row");
	assert_eq!(image_copy.camera_make.as_deref(), Some("Lens & Co"));
	assert_eq!(image_copy.iso, Some(200));
	assert_eq!(image_copy.latitude, Some(-19.9));
	assert!(
		image_copy.date_taken.is_some(),
		"the capture date is exported"
	);
	let video_copy = entities::video_media_data::Entity::find()
		.one(&scratch)
		.await?
		.expect("video row");
	assert_eq!(video_copy.codec.as_deref(), Some("h264"));
	assert_eq!(video_copy.duration_seconds, Some(12.5));
	let audio_copy = entities::audio_media_data::Entity::find()
		.one(&scratch)
		.await?
		.expect("audio row");
	assert_eq!(audio_copy.title.as_deref(), Some("It's a song"));
	assert_eq!(audio_copy.year, Some(1999));

	// Without the content flag, neither content nor media is written.
	let bare = harness.temp_path().join("exports").join("bare.sql");
	let exported = rpc(
		&harness,
		"action:locations.export.input",
		json!({
			"location_uuid": location,
			"export_path": bare,
			"include_content_identities": false,
			"include_media_data": true,
		}),
	)
	.await?;
	assert_eq!(exported["stats"]["media_data"], 0);
	assert!(!std::fs::read_to_string(&bare)?.contains("image_media_data"));

	harness.shutdown().await?;
	Ok(())
}

#[tokio::test]
async fn every_app_and_library_setting_is_changed_once_and_reported() -> Result<()> {
	let harness = harness("ops_config").await?;
	let core_rpc = |method: &'static str, payload: Value| {
		let core = harness.core.clone();
		async move {
			RpcServer::execute_json_operation(method, None, payload, &core)
				.await
				.map_err(anyhow::Error::msg)
		}
	};
	let before = core_rpc("query:config.app.get", json!(null)).await?;
	let flip = |value: &Value| !value.as_bool().expect("a boolean setting");
	let destination = harness.temp_path().join("drops");
	let update = json!({
		"telemetry_enabled": flip(&before["telemetry_enabled"]),
		"networking_enabled": flip(&before["services"]["networking_enabled"]),
		"volume_monitoring_enabled": flip(&before["services"]["volume_monitoring_enabled"]),
		"fs_watcher_enabled": flip(&before["services"]["fs_watcher_enabled"]),
		"statistics_listener_enabled": flip(&before["services"]["statistics_listener_enabled"]),
		"job_logging_enabled": flip(&before["job_logging"]["enabled"]),
		"job_logging_include_debug": flip(&before["job_logging"]["include_debug"]),
		"proxy_pairing_auto_accept_vouched": flip(&before["proxy_pairing"]["auto_accept_vouched"]),
		"proxy_pairing_auto_vouch_to_all": flip(&before["proxy_pairing"]["auto_vouch_to_all"]),
		"proxy_pairing_vouch_signature_max_age":
			before["proxy_pairing"]["vouch_signature_max_age"].as_u64().unwrap() + 1,
		"proxy_pairing_vouch_response_timeout":
			before["proxy_pairing"]["vouch_response_timeout"].as_u64().unwrap() + 1,
		"proxy_pairing_vouch_queue_retry_limit":
			before["proxy_pairing"]["vouch_queue_retry_limit"].as_u64().unwrap() + 1,
		"wingdrop_enabled": flip(&before["wingdrop"]["enabled"]),
		"wingdrop_review_senders": flip(&before["wingdrop"]["review_senders"]),
		"wingdrop_destination": format!(" {} ", destination.display()),
		"wingbot_enabled": flip(&before["wingbot"]["enabled"]),
		"wingbot_base_url": "http://127.0.0.1:9/wingbot/",
		"wingbot_auth_token": " secret ",
		"wingbot_default_agent_id": " helper ",
		"wingbot_default_sender_name": " Ana ",
		"language": "pt",
	});
	let updated = core_rpc("action:config.app.update.input", update.clone()).await?;
	assert_eq!(updated["success"], true);
	assert_eq!(
		updated["requires_restart"], true,
		"service switches need a restart"
	);
	let message = updated["message"].as_str().unwrap();
	for field in update.as_object().unwrap().keys() {
		assert!(
			message.contains(field.as_str()),
			"{field} missing from {message}"
		);
	}

	let after = core_rpc("query:config.app.get", json!(null)).await?;
	assert_eq!(after["wingdrop"]["destination"], json!(destination));
	assert_eq!(after["wingbot"]["base_url"], "http://127.0.0.1:9/wingbot");
	assert_eq!(after["wingbot"]["auth_token"], "secret");
	assert_eq!(after["wingbot"]["default_agent_id"], "helper");
	assert_eq!(after["wingbot"]["default_sender_name"], "Ana");
	assert_eq!(after["preferences"]["language"], "pt");
	assert_eq!(
		after["proxy_pairing"]["vouch_queue_retry_limit"],
		update["proxy_pairing_vouch_queue_retry_limit"]
	);

	// The same values again change nothing; blanks clear the optional fields.
	let unchanged = core_rpc("action:config.app.update.input", update).await?;
	assert_eq!(unchanged["message"], "No changes to apply");
	assert_eq!(unchanged["requires_restart"], false);
	let cleared = core_rpc(
		"action:config.app.update.input",
		json!({ "wingdrop_destination": "  ", "wingbot_auth_token": "" }),
	)
	.await?;
	assert_eq!(
		cleared["message"],
		"Updated: wingdrop_destination, wingbot_auth_token"
	);
	assert_eq!(cleared["requires_restart"], false);
	let after = core_rpc("query:config.app.get", json!(null)).await?;
	assert!(after["wingdrop"]["destination"].is_null());
	assert!(after["wingbot"]["auth_token"].is_null());

	// Library settings.
	let settings = rpc(&harness, "query:config.library.get", json!(null)).await?;
	let indexer = &settings["indexer"];
	let settings = &settings;
	let library_update = json!({
		"generate_thumbnails": flip(&settings["generate_thumbnails"]),
		"thumbnail_quality": if settings["thumbnail_quality"] == 42 { 43 } else { 42 },
		"enable_ai_tagging": flip(&settings["enable_ai_tagging"]),
		"sync_enabled": flip(&settings["sync_enabled"]),
		"encryption_enabled": flip(&settings["encryption_enabled"]),
		"auto_track_system_volumes": flip(&settings["auto_track_system_volumes"]),
		"auto_track_external_volumes": flip(&settings["auto_track_external_volumes"]),
		"no_system_files": flip(&indexer["no_system_files"]),
		"no_git": flip(&indexer["no_git"]),
		"no_dev_dirs": flip(&indexer["no_dev_dirs"]),
		"no_hidden": flip(&indexer["no_hidden"]),
		"gitignore": flip(&indexer["gitignore"]),
		"only_images": flip(&indexer["only_images"]),
	});
	let updated = rpc(
		&harness,
		"action:config.library.update.input",
		library_update.clone(),
	)
	.await?;
	let message = updated["message"].as_str().unwrap();
	for field in library_update.as_object().unwrap().keys() {
		assert!(
			message.contains(field.as_str()),
			"{field} missing from {message}"
		);
	}
	let unchanged = rpc(
		&harness,
		"action:config.library.update.input",
		library_update,
	)
	.await?;
	assert_eq!(unchanged["message"], "No changes to apply");

	harness.shutdown().await?;
	Ok(())
}

#[tokio::test]
async fn volume_list_merges_live_and_tracked_volumes_and_ejects_refuse_unsafe_ones() -> Result<()> {
	let harness = harness("ops_volume_list").await?;
	let volume_manager = &harness.core.context.volume_manager;
	let live = volume_manager
		.volume_for_path(harness.temp_path())
		.await
		.expect("the test folder is on a known volume");
	let tracked_live = tracked_volume_row(&harness, &live.fingerprint.0).await?;
	// A volume of another device is listed from its row; an offline volume of this
	// device is left out, since this device would list it live if it were there.
	let remote = Uuid::new_v4();
	register_device(&harness.library, remote, "Remote Desktop").await?;
	let remote_volume =
		create_test_volume(&harness.library, remote, "remote-print", "Remote disk").await?;
	let gone = create_test_volume(
		&harness.library,
		harness.device_id,
		"gone-print",
		"Unplugged disk",
	)
	.await?;
	let db = harness.library.db().conn();
	let row = entities::volume::Entity::find()
		.filter(entities::volume::Column::Uuid.eq(gone))
		.one(db)
		.await?
		.expect("volume row");
	let mut row: entities::volume::ActiveModel = row.into();
	row.is_online = Set(false);
	row.update(db).await?;

	let ids = |output: &Value| -> Vec<Value> {
		output["volumes"]
			.as_array()
			.unwrap()
			.iter()
			.map(|volume| volume["id"].clone())
			.collect()
	};
	let tracked = rpc(&harness, "query:volumes.list", json!({})).await?;
	let tracked_ids = ids(&tracked);
	assert!(tracked_ids.contains(&json!(tracked_live)), "{tracked}");
	assert!(tracked_ids.contains(&json!(remote_volume)), "{tracked}");
	assert!(!tracked_ids.contains(&json!(gone)), "{tracked}");
	let live_entry = tracked["volumes"]
		.as_array()
		.unwrap()
		.iter()
		.find(|volume| volume["id"] == json!(tracked_live))
		.unwrap();
	assert_eq!(live_entry["is_tracked"], true);
	assert_eq!(live_entry["library_id"], json!(harness.library.id()));

	let all = rpc(&harness, "query:volumes.list", json!({ "filter": "All" })).await?;
	assert!(ids(&all).len() >= tracked_ids.len());
	let untracked = rpc(
		&harness,
		"query:volumes.list",
		json!({ "filter": "UntrackedOnly" }),
	)
	.await?;
	assert!(untracked["volumes"]
		.as_array()
		.unwrap()
		.iter()
		.all(|volume| volume["fingerprint"] != json!(live.fingerprint.0)
			&& volume["is_user_visible"] == true));

	// Ejecting: unknown volumes fail, and the root filesystem is never unmounted.
	let error = rpc_error(
		&harness,
		"action:volumes.eject.input",
		json!({ "fingerprint": "remote-print" }),
	)
	.await;
	assert!(error.contains("Volume not found"), "{error}");
	if let Some(root) = volume_manager.volume_for_path(Path::new("/")).await {
		if root.mount_point == Path::new("/") {
			let refused = rpc(
				&harness,
				"action:volumes.eject.input",
				json!({ "fingerprint": root.fingerprint.0 }),
			)
			.await?;
			assert_eq!(refused["success"], false);
			let message = refused["message"].as_str().unwrap();
			assert!(
				message.contains("cannot be ejected") || message == "Volume is not mounted",
				"{message}"
			);
		}
	}

	harness.shutdown().await?;
	Ok(())
}
