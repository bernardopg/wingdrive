//! `local://<device>/<path>` in a library that knows this device by a slug of its own.

use std::{path::PathBuf, time::Duration};

use anyhow::Result;
use serde_json::{json, Value};
use wing_core::{
	infra::{event::Event, job::output::JobOutput},
	location::IndexMode,
	ops::indexing::{job::IndexPersistence, IndexInput},
};

use super::{rpc, wait_for_receipt, write, IndexingHarness, IndexingHarnessBuilder, WingPath};

const SLUG: &str = "renamed-here";

/// The number of files that a scan for duplicates found to be copies.
async fn duplicates(harness: &IndexingHarness, paths: &[PathBuf]) -> Result<usize> {
	let mut events = harness.core.events.subscribe();
	let input = json!({"paths": paths, "algorithm": "content_hash", "threshold": 1.0});
	let receipt = rpc(harness, "action:files.duplicate_detection.input", input).await?;
	let id = receipt["id"].as_str().unwrap();
	let ended = async {
		loop {
			match events.recv().await? {
				Event::JobCompleted { job_id, output, .. } if job_id == id => return Ok(output),
				Event::JobFailed { job_id, error, .. } if job_id == id => anyhow::bail!(error),
				_ => {}
			}
		}
	};
	match tokio::time::timeout(Duration::from_secs(20), ended).await?? {
		JobOutput::DuplicateDetection {
			total_duplicates, ..
		} => Ok(total_duplicates),
		other => anyhow::bail!("unexpected output {other:?}"),
	}
}

#[tokio::test]
async fn an_address_with_the_slug_of_the_library_names_a_file_of_this_device() -> Result<()> {
	let harness = IndexingHarnessBuilder::new("rpc_library_slug")
		.disable_watcher()
		.build()
		.await?;
	let bytes = "the same bytes".repeat(200);
	let left = harness.temp_path().join("left");
	let right = harness.temp_path().join("right");
	write(&left.join("same.txt"), &bytes).await?;
	write(&right.join("same.txt"), &bytes).await?;
	write(&right.join("only.txt"), "only here").await?;
	harness
		.add_and_index_location(&left, "Left", IndexMode::Deep)
		.await?;
	// Another member of the library already had the slug of `device.json`.
	sea_orm::ConnectionTrait::execute_unprepared(
		harness.library.db().conn(),
		&format!("UPDATE devices SET slug = '{SLUG}'"),
	)
	.await?;
	assert_ne!(wing_core::device::get_current_device_slug(), SLUG);

	let address = |slug: &str, path: &PathBuf| WingPath::physical(slug.into(), path);
	let text = |slug: &str, path: &PathBuf| PathBuf::from(address(slug, path).to_uri());
	let (left_text, right_text) = (text(SLUG, &left), text(SLUG, &right));

	// The inputs that are paths
	let compare = |left: PathBuf, right: PathBuf| {
		let input = json!({"left": left, "right": right});
		rpc(&harness, "query:files.compare_folders", input)
	};
	let compared = compare(left_text.clone(), right_text.clone()).await?;
	assert_eq!(compared, compare(left.clone(), right.clone()).await?);
	assert_eq!(compared["entries"][0]["relative_path"], "only.txt");
	assert_eq!(
		duplicates(&harness, &[left_text.clone(), right_text.clone()]).await?,
		1
	);
	let verified = rpc(
		&harness,
		"action:indexing.verify.input",
		json!({"path": left_text}),
	)
	.await?;
	assert_eq!(verified["is_valid"], true, "{verified}");
	assert_eq!(verified["path"], json!(left));
	let index = |path: &PathBuf| {
		let input = IndexInput::single(harness.library.id(), path.clone())
			.with_persistence(IndexPersistence::Persistent);
		rpc(&harness, "action:indexing.start.input", json!(input))
	};
	wait_for_receipt(&harness, &index(&left_text).await?).await?;

	// The inputs that are addresses
	let only = right.join("only.txt");
	let modes: Value = rpc(
		&harness,
		"query:files.permissions",
		json!({"path": address(SLUG, &only)}),
	)
	.await?;
	assert!(modes["mode"].is_number(), "{modes}");
	let renamed = right.join("renamed.txt");
	let input = json!({"target": address(SLUG, &only), "new_name": "renamed.txt"});
	let receipt = rpc(&harness, "action:files.rename.input", input).await?;
	wait_for_receipt(&harness, &receipt).await?;
	assert!(renamed.exists() && !only.exists());
	let delete = |path: WingPath| {
		let input = json!({
			"targets": {"paths": [path]}, "permanent": true, "recursive": true
		});
		rpc(&harness, "action:files.delete.input", input)
	};
	wait_for_receipt(&harness, &delete(address(SLUG, &renamed)).await?).await?;
	assert!(!renamed.exists());

	// The slug of no device, or of another one, still means none of the files here.
	let elsewhere = text("elsewhere", &left);
	let same = left.join("same.txt");
	for error in [
		compare(elsewhere.clone(), right.clone()).await,
		index(&elsewhere).await,
		rpc(
			&harness,
			"action:indexing.verify.input",
			json!({"path": elsewhere}),
		)
		.await,
	] {
		let error = error.unwrap_err().to_string();
		assert!(error.contains("is not on this device"), "{error}");
	}
	assert!(duplicates(&harness, &[elsewhere]).await.is_err());
	if let Ok(receipt) = delete(address("elsewhere", &same)).await {
		let _ = wait_for_receipt(&harness, &receipt).await;
	}
	assert!(same.exists());

	harness.shutdown().await
}

/// A client subscribes to a folder with the address that a list gave it.
#[tokio::test]
async fn the_folder_of_a_list_gets_the_events_of_its_files_in_a_renamed_library() -> Result<()> {
	let harness = IndexingHarnessBuilder::new("rpc_library_slug_events")
		.disable_watcher()
		.build()
		.await?;
	let root = harness.temp_path().join("root");
	write(&root.join("inner").join("note.txt"), "a note").await?;
	harness
		.add_and_index_location(&root, "Root", IndexMode::Deep)
		.await?;
	sea_orm::ConnectionTrait::execute_unprepared(
		harness.library.db().conn(),
		&format!("UPDATE devices SET slug = '{SLUG}'"),
	)
	.await?;
	let only_child = async |folder: Value| -> Result<Value> {
		let input = json!({"path": folder, "sort_by": "name"});
		let listed = rpc(&harness, "query:files.directory_listing", input).await?;
		assert_eq!(listed["total_count"], 1, "{listed}");
		Ok(listed["files"][0].clone())
	};
	let inner = only_child(json!(WingPath::physical(SLUG.into(), &root))).await?;
	let inner = inner["wing_path"].clone();
	let note = only_child(inner.clone()).await?;

	let mut events = harness.core.events.subscribe();
	let input = json!({"entry_uuid": note["id"], "is_favorite": true});
	rpc(&harness, "action:metadata.set_favorite.input", input).await?;
	let scope: WingPath = serde_json::from_value(inner)?;
	let told = async {
		loop {
			let event = events.recv().await?;
			let paths = match &event {
				Event::ResourceChanged { metadata, .. }
				| Event::ResourceChangedBatch { metadata, .. } => metadata.as_ref(),
				_ => None,
			};
			// Without a path an event goes to every folder.
			if paths.is_some_and(|m| !m.affected_paths.is_empty()) {
				anyhow::ensure!(event.affects_path(&scope, false), "{scope}: {event:?}");
				return Ok(());
			}
		}
	};
	tokio::time::timeout(Duration::from_secs(20), told).await??;
	harness.shutdown().await
}
