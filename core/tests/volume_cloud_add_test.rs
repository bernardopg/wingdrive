//! Cloud volumes added through `volumes.add_cloud` without reaching any service.
//!
//! Building an OpenDAL operator makes no request, so the cases add S3, Azure, Dropbox
//! and OneDrive volumes with made-up credentials, then check the validation errors, the
//! tracked library rows and the stored credentials.
//!
//! ```bash
//! cargo test -p wing-core --test volume_cloud_add_test
//! ```

mod helpers;

use anyhow::Result;
use helpers::{IndexingHarness, IndexingHarnessBuilder};
use sea_orm::{ColumnTrait, EntityTrait, QueryFilter};
use serde_json::{json, Value};
use wing_core::{
	infra::{daemon::rpc::RpcServer, db::entities},
	volume::VolumeFingerprint,
};

async fn add(harness: &IndexingHarness, payload: Value) -> Result<Value, String> {
	RpcServer::execute_json_operation(
		"action:volumes.add_cloud.input",
		Some(harness.library.id()),
		payload,
		&harness.core,
	)
	.await
}

fn s3(bucket: &str) -> Value {
	json!({
		"type": "S3",
		"bucket": bucket,
		"region": "us-east-1",
		"access_key_id": "AKIAEXAMPLE",
		"secret_access_key": "secret",
		"endpoint": "http://127.0.0.1:9",
	})
}

async fn row(harness: &IndexingHarness, fingerprint: &str) -> Result<entities::volume::Model> {
	Ok(entities::volume::Entity::find()
		.filter(entities::volume::Column::Fingerprint.eq(fingerprint))
		.one(harness.library.db().conn())
		.await?
		.unwrap_or_else(|| panic!("no volume row for {fingerprint}")))
}

#[tokio::test]
async fn s3_volumes_are_tracked_once_per_bucket() -> Result<()> {
	let harness = IndexingHarnessBuilder::new("cloud_add_s3")
		.disable_watcher()
		.build()
		.await?;

	let output = add(
		&harness,
		json!({ "service": "s3", "display_name": "Photos", "config": s3("photos") }),
	)
	.await
	.map_err(anyhow::Error::msg)?;
	assert_eq!(output["service"], "s3");
	assert_eq!(output["volume_name"], "Photos");
	let fingerprint = output["fingerprint"].as_str().unwrap().to_string();

	let tracked = row(&harness, &fingerprint).await?;
	assert_eq!(tracked.display_name.as_deref(), Some("Photos"));
	assert_eq!(tracked.cloud_identifier.as_deref(), Some("photos"));

	let volume = harness
		.core
		.volumes
		.get_all_volumes()
		.await
		.into_iter()
		.find(|v| v.fingerprint.0 == fingerprint)
		.expect("the cloud volume is registered");
	assert_eq!(volume.mount_point.to_string_lossy(), "s3://photos");
	assert!(!volume.backend.as_ref().unwrap().is_local());

	let credentials = entities::cloud_credential::Entity::find()
		.all(harness.library.db().conn())
		.await?;
	assert_eq!(credentials.len(), 1);

	// Regression: a second add overwrote the stored credentials and moved the volume
	// to "s3://photos-2" under the same fingerprint.
	let error = add(
		&harness,
		json!({ "service": "s3", "display_name": "Again", "config": s3("photos") }),
	)
	.await
	.unwrap_err();
	assert!(error.contains("already added"), "{error}");
	let volume = harness
		.core
		.volumes
		.get_all_volumes()
		.await
		.into_iter()
		.find(|v| v.fingerprint.0 == fingerprint)
		.unwrap();
	assert_eq!(volume.mount_point.to_string_lossy(), "s3://photos");

	// S3-compatible providers reuse the S3 configuration.
	let wasabi = add(
		&harness,
		json!({ "service": "wasabi", "display_name": "Archive", "config": s3("archive") }),
	)
	.await
	.map_err(anyhow::Error::msg)?;
	assert_eq!(wasabi["service"], "wasabi");
	assert_ne!(wasabi["fingerprint"], output["fingerprint"]);

	harness.shutdown().await
}

#[tokio::test]
async fn azure_dropbox_and_onedrive_volumes_are_added() -> Result<()> {
	let harness = IndexingHarnessBuilder::new("cloud_add_providers")
		.disable_watcher()
		.build()
		.await?;

	let azure = add(
		&harness,
		json!({
			"service": "azblob",
			"display_name": "Blobs",
			"config": {
				"type": "AzureBlob",
				"container": "media",
				"endpoint": "http://127.0.0.1:9",
				"account_name": "account",
				"account_key": "a2V5",
			},
		}),
	)
	.await
	.map_err(anyhow::Error::msg)?;
	assert_eq!(
		row(&harness, azure["fingerprint"].as_str().unwrap())
			.await?
			.cloud_identifier
			.as_deref(),
		Some("media")
	);

	let dropbox = add(
		&harness,
		json!({
			"service": "dropbox",
			"display_name": "Dropbox",
			"config": {
				"type": "Dropbox",
				"root": null,
				"refresh_token": "refresh",
				"client_id": "id",
				"client_secret": "secret",
			},
		}),
	)
	.await
	.map_err(anyhow::Error::msg)?;
	assert_eq!(
		row(&harness, dropbox["fingerprint"].as_str().unwrap())
			.await?
			.cloud_identifier
			.as_deref(),
		Some("root")
	);

	// Regression: OpenDAL refused a OneDrive builder with both tokens set.
	let onedrive = add(
		&harness,
		json!({
			"service": "onedrive",
			"display_name": "OneDrive",
			"config": {
				"type": "OneDrive",
				"root": "/Work",
				"access_token": "access",
				"refresh_token": "refresh",
				"client_id": "id",
				"client_secret": "secret",
			},
		}),
	)
	.await
	.map_err(anyhow::Error::msg)?;
	assert_eq!(
		row(&harness, onedrive["fingerprint"].as_str().unwrap())
			.await?
			.cloud_identifier
			.as_deref(),
		Some("/Work")
	);

	// A restart restores every volume from its row and stored credentials.
	let volumes = &harness.core.context.volume_manager;
	let fingerprints: Vec<_> = [&azure, &dropbox, &onedrive]
		.iter()
		.map(|output| VolumeFingerprint(output["fingerprint"].as_str().unwrap().to_string()))
		.collect();
	for fingerprint in &fingerprints {
		volumes.unregister_cloud_volume(fingerprint).await;
		assert!(volumes.get_volume(fingerprint).await.is_none());
	}
	volumes
		.load_cloud_volumes_from_db(
			std::slice::from_ref(&harness.library),
			harness.core.context.key_manager.clone(),
		)
		.await?;
	let restored = |index: usize| {
		let fingerprint = fingerprints[index].clone();
		async move { volumes.get_volume(&fingerprint).await.unwrap() }
	};

	let blobs = restored(0).await;
	assert!(blobs.is_tracked);
	assert_eq!(blobs.name, "Blobs");
	assert_eq!(blobs.mount_point.to_string_lossy(), "azblob://media");

	// Regression: a Dropbox volume without a root came back rooted at "/root".
	let dropbox = restored(1).await;
	let backend = format!("{:?}", dropbox.backend.as_ref().unwrap());
	assert!(backend.contains("root: \"/\""), "{backend}");
	assert!(!backend.contains("root: \"root\""), "{backend}");

	let onedrive = restored(2).await;
	let backend = format!("{:?}", onedrive.backend.as_ref().unwrap());
	assert!(backend.contains("root: \"/Work\""), "{backend}");

	// Loading again keeps the registered volumes as they are.
	volumes
		.load_cloud_volumes_from_db(
			std::slice::from_ref(&harness.library),
			harness.core.context.key_manager.clone(),
		)
		.await?;
	assert_eq!(restored(2).await.id, onedrive.id);

	harness.shutdown().await
}

#[tokio::test]
async fn invalid_cloud_requests_are_rejected_before_anything_is_stored() -> Result<()> {
	let harness = IndexingHarnessBuilder::new("cloud_add_invalid")
		.disable_watcher()
		.build()
		.await?;

	let oauth = |kind: &str, field: &str| {
		let mut config = json!({
			"type": kind,
			"root": null,
			"access_token": "access",
			"refresh_token": "refresh",
			"client_id": "id",
			"client_secret": "secret",
		});
		config[field] = json!("  ");
		config
	};
	let cases = [
		(
			json!({ "service": "gdrive", "display_name": "Drive", "config": {
				"type": "GoogleDrive", "root": null, "access_token": "a",
				"refresh_token": "r", "client_id": "i", "client_secret": "s",
			}}),
			"Settings > Integrations",
		),
		(
			json!({ "service": "onedrive", "display_name": "x", "config": oauth("OneDrive", "access_token") }),
			"valid access_token",
		),
		(
			json!({ "service": "onedrive", "display_name": "x", "config": oauth("OneDrive", "refresh_token") }),
			"valid refresh_token",
		),
		(
			json!({ "service": "onedrive", "display_name": "x", "config": oauth("OneDrive", "client_id") }),
			"valid client_id",
		),
		(
			json!({ "service": "onedrive", "display_name": "x", "config": oauth("OneDrive", "client_secret") }),
			"valid client_secret",
		),
		(
			json!({ "service": "dropbox", "display_name": "x", "config": oauth("Dropbox", "refresh_token") }),
			"valid refresh_token",
		),
		(
			json!({ "service": "dropbox", "display_name": "x", "config": oauth("Dropbox", "client_id") }),
			"valid client_id",
		),
		(
			json!({ "service": "dropbox", "display_name": "x", "config": oauth("Dropbox", "client_secret") }),
			"valid client_secret",
		),
		// Regression: the credentials of one service were stored under another's name.
		(
			json!({ "service": "dropbox", "display_name": "x", "config": s3("bucket") }),
			"cannot use this storage configuration",
		),
		(
			json!({ "service": "s3", "display_name": "x", "config": oauth("OneDrive", "root") }),
			"cannot use this storage configuration",
		),
	];
	for (payload, expected) in cases {
		let error = add(&harness, payload.clone()).await.unwrap_err();
		assert!(error.contains(expected), "{payload}: {error}");
	}

	let error = add(
		&harness,
		json!({ "service": "ftp", "display_name": "x", "config": s3("b") }),
	)
	.await
	.unwrap_err();
	assert!(!error.is_empty());

	let db = harness.library.db().conn();
	assert!(entities::cloud_credential::Entity::find()
		.all(db)
		.await?
		.is_empty());
	assert!(entities::volume::Entity::find()
		.filter(entities::volume::Column::CloudIdentifier.is_not_null())
		.all(db)
		.await?
		.is_empty());

	harness.shutdown().await
}
