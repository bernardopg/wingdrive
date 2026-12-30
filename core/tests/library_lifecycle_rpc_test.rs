//! Library, location and job lifecycles driven through the daemon's RPC entry point.
//!
//! Every case calls `RpcServer::execute_json_operation`, the path the desktop app,
//! `wing` and the web UI take, against an isolated core with real folders, and checks
//! the config on disk, the database rows and the job states that come back.
//!
//! ```bash
//! cargo test -p wing-core --test library_lifecycle_rpc_test -- --test-threads=1
//! ```

mod helpers;

use std::time::Duration;

use anyhow::Result;
use helpers::{IndexingHarness, IndexingHarnessBuilder};
use sea_orm::{ColumnTrait, EntityTrait, PaginatorTrait, QueryFilter};
use serde_json::{json, Value};
use uuid::Uuid;
use wing_core::{
	domain::addressing::WingPath,
	infra::{
		daemon::rpc::RpcServer,
		db::entities,
		job::types::{JobId, JobStatus},
	},
	location::IndexMode,
};

async fn rpc(harness: &IndexingHarness, method: &str, payload: Value) -> Result<Value> {
	RpcServer::execute_json_operation(method, Some(harness.library.id()), payload, &harness.core)
		.await
		.map_err(anyhow::Error::msg)
}

async fn core_rpc(harness: &IndexingHarness, method: &str, payload: Value) -> Result<Value> {
	RpcServer::execute_json_operation(method, None, payload, &harness.core)
		.await
		.map_err(anyhow::Error::msg)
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

async fn job_status(harness: &IndexingHarness, id: Uuid) -> Result<Option<String>> {
	let info = rpc(harness, "query:jobs.info", json!({ "job_id": id })).await?;
	Ok(info["status"].as_str().map(str::to_string))
}

async fn wait_for_status(harness: &IndexingHarness, id: Uuid, wanted: &str) -> Result<()> {
	let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
	loop {
		if job_status(harness, id).await?.as_deref() == Some(wanted) {
			return Ok(());
		}
		if tokio::time::Instant::now() > deadline {
			anyhow::bail!(
				"job {id} never reached {wanted}, last {:?}",
				job_status(harness, id).await?
			);
		}
		tokio::time::sleep(Duration::from_millis(20)).await;
	}
}

async fn entries_named(harness: &IndexingHarness, name: &str) -> Result<u64> {
	Ok(entities::entry::Entity::find()
		.filter(entities::entry::Column::Name.eq(name))
		.count(harness.library.db().conn())
		.await?)
}

#[tokio::test]
async fn library_settings_and_name_round_trip_through_rpc() -> Result<()> {
	let harness = IndexingHarnessBuilder::new("rpc_library_settings")
		.disable_watcher()
		.build()
		.await?;

	let info = rpc(&harness, "query:libraries.info", Value::Null).await?;
	assert_eq!(info["id"], json!(harness.library.id()));
	let listed = core_rpc(
		&harness,
		"query:libraries.list",
		json!({ "include_stats": true }),
	)
	.await?;
	assert!(listed
		.as_array()
		.unwrap()
		.iter()
		.any(|library| library["id"] == json!(harness.library.id())));

	let update = |payload| rpc(&harness, "action:config.library.update.input", payload);
	for quality in [0, 101] {
		let error = update(json!({ "thumbnail_quality": quality }))
			.await
			.unwrap_err();
		assert!(error.to_string().contains("between 1 and 100"), "{error}");
	}
	let output =
		update(json!({ "thumbnail_quality": 42, "no_hidden": true, "only_images": true })).await?;
	assert_eq!(output["success"], true);
	let message = output["message"].as_str().unwrap();
	for field in ["thumbnail_quality", "no_hidden", "only_images"] {
		assert!(message.contains(field), "{message}");
	}
	let output = update(json!({ "thumbnail_quality": 42 })).await?;
	assert_eq!(output["message"], "No changes to apply");

	let settings = rpc(&harness, "query:config.library.get", Value::Null).await?;
	assert_eq!(settings["thumbnail_quality"], 42);
	assert_eq!(settings["indexer"]["no_hidden"], true);
	assert_eq!(settings["indexer"]["only_images"], true);

	let rename = |library_id: Uuid, new_name: &str| {
		rpc(
			&harness,
			"action:libraries.rename.input",
			json!({ "library_id": library_id, "new_name": new_name }),
		)
	};
	assert!(rename(harness.library.id(), "   ").await.is_err());
	let output = rename(harness.library.id(), "Renamed Library").await?;
	assert_eq!(output["new_name"], "Renamed Library");
	assert_eq!(harness.library.name().await, "Renamed Library");

	// The id in the payload names the library to rename; another library's id must
	// not rename the one the session happens to have open.
	let error = rename(Uuid::new_v4(), "Hijacked").await.unwrap_err();
	assert!(error.to_string().contains("library"), "{error}");
	assert_eq!(harness.library.name().await, "Renamed Library");

	// Settings live in the library's config file, so they survive a reopen.
	let library_path = harness.library.path().to_path_buf();
	let library_id = harness.library.id();
	harness.core.libraries.close_library(library_id).await?;
	let error = rpc(&harness, "query:config.library.get", Value::Null)
		.await
		.unwrap_err();
	assert!(!error.to_string().is_empty());
	let opened = core_rpc(
		&harness,
		"action:libraries.open.input",
		json!({ "path": library_path }),
	)
	.await?;
	assert_eq!(opened["library_id"], json!(library_id));
	assert_eq!(opened["name"], "Renamed Library");
	let settings = rpc(&harness, "query:config.library.get", Value::Null).await?;
	assert_eq!(settings["thumbnail_quality"], 42);
	assert_eq!(settings["indexer"]["only_images"], true);

	let error = core_rpc(
		&harness,
		"action:libraries.open.input",
		json!({ "path": library_path }),
	)
	.await
	.unwrap_err();
	assert!(error.to_string().contains("already open"), "{error}");
	let error = core_rpc(
		&harness,
		"action:libraries.open.input",
		json!({ "path": harness.temp_path().join("not-a-library") }),
	)
	.await
	.unwrap_err();
	assert!(!error.to_string().is_empty());

	harness.shutdown().await
}

#[tokio::test]
async fn created_libraries_can_be_listed_and_deleted_with_their_data() -> Result<()> {
	let harness = IndexingHarnessBuilder::new("rpc_library_create_delete")
		.disable_watcher()
		.build()
		.await?;

	let error = core_rpc(
		&harness,
		"action:libraries.create.input",
		json!({ "name": " " }),
	)
	.await
	.unwrap_err();
	assert!(error.to_string().contains("empty"), "{error}");

	let created = core_rpc(
		&harness,
		"action:libraries.create.input",
		json!({ "name": "Scratch" }),
	)
	.await?;
	let id: Uuid = serde_json::from_value(created["library_id"].clone())?;
	let path = std::path::PathBuf::from(created["path"].as_str().unwrap());
	assert!(path.is_dir(), "{path:?}");
	let listed = core_rpc(
		&harness,
		"query:libraries.list",
		json!({ "include_stats": false }),
	)
	.await?;
	assert!(listed
		.as_array()
		.unwrap()
		.iter()
		.any(|library| library["id"] == json!(id) && library["name"] == "Scratch"));

	let deleted = core_rpc(
		&harness,
		"action:libraries.delete.input",
		json!({ "library_id": id, "delete_data": true }),
	)
	.await?;
	assert_eq!(deleted["library_id"], json!(id));
	assert!(!path.exists(), "library data left behind at {path:?}");
	assert!(harness.core.libraries.get_library(id).await.is_none());

	let error = core_rpc(
		&harness,
		"action:libraries.delete.input",
		json!({ "library_id": id, "delete_data": true }),
	)
	.await
	.unwrap_err();
	assert!(!error.to_string().is_empty());

	harness.shutdown().await
}

#[tokio::test]
async fn location_path_validation_flags_system_folders_but_not_mounted_drives() -> Result<()> {
	let harness = IndexingHarnessBuilder::new("rpc_location_validate")
		.disable_watcher()
		.build()
		.await?;
	let validate = |path: &str| {
		rpc(
			&harness,
			"query:locations.validate_path",
			json!({ "path": WingPath::local(path) }),
		)
	};

	let root = validate("/").await?;
	assert_eq!(root["risk_level"], "high");
	assert_eq!(root["is_recommended"], false);
	let system = validate("/etc/nginx").await?;
	assert_eq!(system["risk_level"], "high");
	assert!(system["warnings"][0]["message"]
		.as_str()
		.unwrap()
		.contains("system directory"));

	let project = validate("/home/someone/Documents/Projects").await?;
	assert_eq!(project["risk_level"], "low", "{project:#}");
	assert_eq!(project["is_recommended"], true);
	assert_eq!(project["path_depth"], 5);

	// udisks mounts removable drives under /run/media/<user>; they hold user files.
	if cfg!(target_os = "linux") {
		let drive = validate("/run/media/someone/USB/Photos").await?;
		assert_ne!(drive["risk_level"], "high", "{drive:#}");
		assert_eq!(drive["is_recommended"], true, "{drive:#}");
		let home = validate("/var/home/someone/Documents").await?;
		assert_eq!(home["risk_level"], "low", "{home:#}");
		let state = validate("/run/user/1000/state").await?;
		assert_eq!(state["risk_level"], "high");
	}

	let error = rpc(
		&harness,
		"query:locations.validate_path",
		json!({ "path": WingPath::Content { content_id: Uuid::new_v4() } }),
	)
	.await
	.unwrap_err();
	assert!(error.to_string().contains("cannot be validated"), "{error}");

	harness.shutdown().await
}

#[tokio::test]
async fn a_location_can_be_renamed_rescanned_and_removed() -> Result<()> {
	let harness = IndexingHarnessBuilder::new("rpc_location_lifecycle")
		.disable_watcher()
		.build()
		.await?;
	let folder = harness.create_test_location("music").await?;
	folder.write_file("track-one.mp3", "one").await?;
	let location = folder.index("Music", IndexMode::Shallow).await?;

	let output = rpc(
		&harness,
		"action:locations.update.input",
		json!({ "id": location.uuid, "name": "Records" }),
	)
	.await?;
	assert_eq!(output["id"], json!(location.uuid));
	let record = entities::location::Entity::find()
		.filter(entities::location::Column::Uuid.eq(location.uuid))
		.one(harness.library.db().conn())
		.await?
		.unwrap();
	assert_eq!(record.name.as_deref(), Some("Records"));
	assert_eq!(record.index_mode, "shallow");

	let error = rpc(
		&harness,
		"action:locations.update.input",
		json!({ "id": Uuid::new_v4(), "name": "Ghost" }),
	)
	.await
	.unwrap_err();
	assert!(error.to_string().contains("not found"), "{error}");

	// Enabling indexing on a location that already indexes is refused.
	let error = rpc(
		&harness,
		"action:locations.enable_indexing.input",
		json!({ "id": location.uuid, "index_mode": "deep" }),
	)
	.await
	.unwrap_err();
	assert!(error.to_string().contains("already indexed"), "{error}");

	folder.write_file("track-two.mp3", "two").await?;
	assert_eq!(entries_named(&harness, "track-two").await?, 0);
	let rescan = rpc(
		&harness,
		"action:locations.rescan.input",
		json!({ "location_id": location.uuid, "full_rescan": false }),
	)
	.await?;
	assert_eq!(rescan["full_rescan"], false);
	assert_eq!(
		rescan["location_path"].as_str().unwrap(),
		location.path.to_string_lossy()
	);
	wait_for_job(&harness, &rescan["job_id"]).await?;
	assert_eq!(entries_named(&harness, "track-two").await?, 1);

	let error = rpc(
		&harness,
		"action:locations.rescan.input",
		json!({ "location_id": Uuid::new_v4(), "full_rescan": true }),
	)
	.await
	.unwrap_err();
	assert!(error.to_string().contains("not found"), "{error}");

	let removed = rpc(
		&harness,
		"action:locations.remove.input",
		json!({ "location_id": location.uuid }),
	)
	.await?;
	assert_eq!(removed["location_id"], json!(location.uuid));
	assert!(entities::location::Entity::find()
		.filter(entities::location::Column::Uuid.eq(location.uuid))
		.one(harness.library.db().conn())
		.await?
		.is_none());
	assert_eq!(entries_named(&harness, "track-one").await?, 0);
	assert!(
		folder.path().join("track-one.mp3").exists(),
		"removing a location must not touch its files"
	);

	harness.shutdown().await
}

#[tokio::test]
async fn location_jobs_respect_policies_and_report_unsupported_kinds() -> Result<()> {
	let harness = IndexingHarnessBuilder::new("rpc_location_trigger_job")
		.disable_watcher()
		.build()
		.await?;
	let folder = harness.create_test_location("scans").await?;
	folder.write_file("page.txt", "text").await?;
	let location = folder.index("Scans", IndexMode::Deep).await?;
	let trigger = |location_id: Uuid, job_type: &str, force: bool| {
		rpc(
			&harness,
			"action:locations.triggerJob.input",
			json!({ "location_id": location_id, "job_type": job_type, "force": force }),
		)
	};

	let error = trigger(location.uuid, "proxy", false).await.unwrap_err();
	assert!(error.to_string().contains("is disabled"), "{error}");
	for force in [false, true] {
		let error = trigger(location.uuid, "ocr", force).await.unwrap_err();
		assert!(error.to_string().contains("OCR has no engine"), "{error}");
	}
	let error = trigger(location.uuid, "object_detection", true)
		.await
		.unwrap_err();
	assert!(error.to_string().contains("not yet implemented"), "{error}");
	let error = trigger(Uuid::new_v4(), "proxy", true).await.unwrap_err();
	assert!(error.to_string().contains("not found"), "{error}");

	let output = trigger(location.uuid, "proxy", true).await?;
	assert_eq!(output["job_type"], "proxy");
	assert_eq!(output["location_id"], json!(location.uuid));
	let job_id: Uuid = serde_json::from_value(output["job_id"].clone())?;
	let listed = rpc(&harness, "query:jobs.list", json!({ "status": null })).await?;
	assert!(listed["jobs"]
		.as_array()
		.unwrap()
		.iter()
		.any(|job| job["id"] == json!(job_id)));
	wait_for_job(&harness, &output["job_id"]).await?;

	harness.shutdown().await
}

/// VSS-007: a request for the text of a picture stored the name of the file as its text.
#[tokio::test]
async fn a_request_for_text_is_refused_and_stores_nothing() -> Result<()> {
	let harness = IndexingHarnessBuilder::new("rpc_ocr")
		.disable_watcher()
		.build()
		.await?;
	let folder = harness.create_test_location("scans").await?;
	image::RgbImage::from_pixel(20, 20, image::Rgb([250, 250, 250]))
		.save(folder.path().join("receipt.png"))?;
	folder.index("Scans", IndexMode::Deep).await?;
	let db = harness.library.db().conn();
	let receipt = entities::entry::Entity::find()
		.filter(entities::entry::Column::Name.eq("receipt"))
		.one(db)
		.await?
		.unwrap();
	let error = rpc(
		&harness,
		"action:media.ocr.extract.input",
		json!({ "entry_uuid": receipt.uuid, "languages": null, "force": true }),
	)
	.await
	.unwrap_err();
	assert!(error.to_string().contains("OCR has no engine"), "{error}");
	let texts = entities::content_identity::Entity::find()
		.filter(entities::content_identity::Column::TextContent.is_not_null())
		.all(db)
		.await?;
	assert_eq!(texts, []);

	// The interface offers what this table lists.
	let formats = rpc(&harness, "query:media.formats", json!({})).await?;
	let kinds: Vec<_> = formats["derivatives"]
		.as_array()
		.unwrap()
		.iter()
		.map(|formats| formats["kind"].as_str().unwrap())
		.collect();
	assert!(kinds.contains(&"thumb") && kinds.contains(&"proxy"));
	assert!(!kinds.contains(&"ocr"), "{kinds:?}");
	harness.shutdown().await
}

#[tokio::test]
async fn jobs_pause_resume_and_cancel_through_rpc() -> Result<()> {
	let harness = IndexingHarnessBuilder::new("rpc_job_control")
		.disable_watcher()
		.build()
		.await?;
	let folder = harness.create_test_location("bulk").await?;
	for dir in 0..20 {
		for file in 0..150 {
			folder
				.write_file(
					&format!("d{dir}/f{file}.txt"),
					&format!("payload {dir} {file}"),
				)
				.await?;
		}
	}

	let add = |name: &str| {
		rpc(
			&harness,
			"action:locations.add.input",
			json!({
				"path": WingPath::local(folder.path()),
				"name": name,
				"mode": "Deep",
				"job_policies": null,
			}),
		)
	};
	let added = add("Bulk").await?;
	let job_id: Uuid = serde_json::from_value(added["job_id"].clone())?;
	wait_for_status(&harness, job_id, "running").await?;

	let active = rpc(&harness, "query:jobs.active", json!({})).await?;
	assert!(active["jobs"]
		.as_array()
		.unwrap()
		.iter()
		.any(|job| job["id"] == json!(job_id)));
	assert!(active["running_count"].as_u64().unwrap() >= 1);

	let paused = rpc(
		&harness,
		"action:jobs.pause.input",
		json!({ "job_id": job_id }),
	)
	.await?;
	assert_eq!(paused["success"], true);
	wait_for_status(&harness, job_id, "paused").await?;
	let row = wing_core::infra::job::database::jobs::Entity::find_by_id(job_id.to_string())
		.one(harness.library.jobs().database().conn())
		.await?
		.expect("paused job has a row");
	assert_eq!(row.status, "paused");
	assert!(row.paused_at.is_some());
	let paused_again = rpc(
		&harness,
		"action:jobs.pause.input",
		json!({ "job_id": job_id }),
	)
	.await?;
	assert_eq!(
		paused_again["success"], false,
		"a paused job cannot pause twice"
	);
	let listed = rpc(
		&harness,
		"query:jobs.list",
		json!({ "status": JobStatus::Paused }),
	)
	.await?;
	assert!(listed["jobs"]
		.as_array()
		.unwrap()
		.iter()
		.any(|job| job["id"] == json!(job_id)));

	let resumed = rpc(
		&harness,
		"action:jobs.resume.input",
		json!({ "job_id": job_id }),
	)
	.await?;
	assert_eq!(resumed["success"], true);
	wait_for_job(&harness, &json!(job_id)).await?;
	// The job handle can finish before the manager removes it from the active RPC view.
	wait_for_status(&harness, job_id, "completed").await?;
	let resumed_again = rpc(
		&harness,
		"action:jobs.resume.input",
		json!({ "job_id": job_id }),
	)
	.await?;
	assert_eq!(resumed_again["success"], false);

	// A full rescan is cancelled while it runs; its row goes away.
	let rescan = rpc(
		&harness,
		"action:locations.rescan.input",
		json!({ "location_id": added["location_id"], "full_rescan": true }),
	)
	.await?;
	let rescan_id: Uuid = serde_json::from_value(rescan["job_id"].clone())?;
	let cancelled = tokio::time::timeout(
		Duration::from_secs(60),
		rpc(
			&harness,
			"action:jobs.cancel.input",
			json!({ "job_id": rescan_id }),
		),
	)
	.await
	.map_err(|_| anyhow::anyhow!("cancelling a running rescan hung"))??;
	assert_eq!(cancelled["success"], true, "{cancelled:#}");
	assert_eq!(job_status(&harness, rescan_id).await?, None);

	let unknown = Uuid::new_v4();
	for action in ["pause", "resume", "cancel"] {
		let output = rpc(
			&harness,
			&format!("action:jobs.{action}.input"),
			json!({ "job_id": unknown }),
		)
		.await?;
		assert_eq!(output["success"], false, "{action} of an unknown job");
	}
	let info = rpc(&harness, "query:jobs.info", json!({ "job_id": unknown })).await?;
	assert!(info.is_null(), "{info:#}");

	harness.shutdown().await
}
