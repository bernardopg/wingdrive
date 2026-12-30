//! File operations and file queries driven through the daemon's RPC entry point.
//!
//! Each case indexes real folders and calls `RpcServer::execute_json_operation`,
//! the same path the desktop app, `wing` and the web UI take, then checks the disk,
//! the database rows and the job outcome.
//!
//! ```bash
//! cargo test -p wing-core --test files_rpc_e2e_test
//! ```

mod helpers;

#[path = "files_rpc/addresses.rs"]
mod addresses;
#[path = "files_rpc/browsing.rs"]
mod browsing;
#[path = "files_rpc/filesystem.rs"]
mod filesystem;

use std::{
	collections::BTreeSet,
	path::{Path, PathBuf},
};

use anyhow::Result;
use helpers::IndexingHarnessBuilder;
use serde_json::{json, Value};
use uuid::Uuid;
use wing_core::{
	domain::addressing::{WingPath, WingPathBatch},
	infra::{daemon::rpc::RpcServer, job::types::JobId},
	location::IndexMode,
	ops::{
		files::{
			copy::{action::FileConflictResolution, input::FileCopyInput},
			delete::input::FileDeleteInput,
			query::unique_to_location::UniqueToLocationInput,
		},
		search::input::{
			FileSearchInput, SearchMode, SearchScope, SortDirection, SortField, SortOptions,
		},
	},
};

use helpers::IndexingHarness;

async fn rpc(harness: &IndexingHarness, method: &str, payload: Value) -> Result<Value> {
	RpcServer::execute_json_operation(method, Some(harness.library.id()), payload, &harness.core)
		.await
		.map_err(anyhow::Error::msg)
}

/// Waits for the job a `JobReceipt` names and returns its final status.
async fn wait_for_receipt(harness: &IndexingHarness, receipt: &Value) -> Result<()> {
	let id: Uuid = serde_json::from_value(receipt["id"].clone())?;
	if let Some(handle) = harness.library.jobs().get_job(JobId(id)).await {
		handle.wait().await?;
		return Ok(());
	}
	// A short job can finish and leave the running set before this lookup; its record
	// then says how it ended. Failing here made the test fail about once in a few runs.
	let info = harness
		.library
		.jobs()
		.get_job_info(id)
		.await?
		.ok_or_else(|| anyhow::anyhow!("job {id} is neither running nor recorded"))?;
	anyhow::ensure!(
		info.status == wing_core::infra::job::types::JobStatus::Completed,
		"job {id} ended as {:?}: {:?}",
		info.status,
		info.error_message
	);
	Ok(())
}

async fn write(path: &Path, content: &str) -> Result<()> {
	tokio::fs::create_dir_all(path.parent().unwrap()).await?;
	tokio::fs::write(path, content).await?;
	Ok(())
}

/// The file name the user sees, whether the record splits off the extension or not.
fn display_name(file: &Value) -> String {
	let name = file["name"].as_str().unwrap_or_default().to_string();
	match file["extension"].as_str() {
		Some(ext) if !ext.is_empty() && !name.ends_with(&format!(".{ext}")) => {
			format!("{name}.{ext}")
		}
		_ => name,
	}
}

fn names(files: &Value) -> BTreeSet<String> {
	files.as_array().unwrap().iter().map(display_name).collect()
}

fn search_input(query: &str, scope: SearchScope, mode: SearchMode) -> FileSearchInput {
	let mut input = FileSearchInput::simple(query.to_string());
	input.scope = scope;
	input.mode = mode;
	input.sort = SortOptions {
		field: SortField::Name,
		direction: SortDirection::Asc,
	};
	input
}

fn local_batch(paths: &[PathBuf]) -> WingPathBatch {
	WingPathBatch::new(paths.iter().cloned().map(WingPath::local).collect())
}

#[tokio::test]
async fn unique_to_location_lists_only_files_without_a_copy_elsewhere() -> Result<()> {
	let harness = IndexingHarnessBuilder::new("rpc_unique_to_location")
		.disable_watcher()
		.build()
		.await?;
	let photos = harness.create_test_location("photos").await?;
	photos.write_file("shared.txt", "the same bytes").await?;
	photos.write_file("only-here.txt", "nowhere else").await?;
	photos
		.write_file("trip/deep-only.txt", "nested and unique")
		.await?;
	let backup = harness.create_test_location("backup").await?;
	backup
		.write_file("copy-of-shared.txt", "the same bytes")
		.await?;
	backup
		.write_file("backup-only.txt", "only in backup")
		.await?;

	let photos = photos.index("Photos", IndexMode::Deep).await?;
	let backup = backup.index("Backup", IndexMode::Deep).await?;

	let query = |location_id, limit| {
		rpc(
			&harness,
			"query:files.unique_to_location",
			serde_json::to_value(UniqueToLocationInput { location_id, limit }).unwrap(),
		)
	};

	let output = query(photos.uuid, None).await?;
	assert_eq!(
		names(&output["unique_files"]),
		BTreeSet::from(["deep-only.txt".to_string(), "only-here.txt".to_string()]),
		"{output:#}"
	);
	assert_eq!(output["total_count"], 2);
	assert_eq!(
		output["total_size"],
		("nowhere else".len() + "nested and unique".len()) as u64
	);

	let output = query(backup.uuid, None).await?;
	assert_eq!(
		names(&output["unique_files"]),
		BTreeSet::from(["backup-only.txt".to_string()])
	);

	let output = query(photos.uuid, Some(1)).await?;
	assert_eq!(output["unique_files"].as_array().unwrap().len(), 1);

	let error = query(Uuid::new_v4(), None).await.unwrap_err();
	assert!(error.to_string().contains("Location not found"), "{error}");

	harness.shutdown().await
}

#[tokio::test]
async fn search_scoped_to_a_location_never_returns_other_locations() -> Result<()> {
	let harness = IndexingHarnessBuilder::new("rpc_search_location_scope")
		.disable_watcher()
		.build()
		.await?;
	let work = harness.create_test_location("work").await?;
	work.write_file("report.txt", "work report").await?;
	work.write_file("drafts/report-draft.md", "draft").await?;
	work.write_file("budget.csv", "1,2,3").await?;
	let home = harness.create_test_location("home").await?;
	home.write_file("report.txt", "home report").await?;
	home.write_file("my-report-notes.txt", "notes").await?;

	let work = work.index("Work", IndexMode::Deep).await?;
	home.index("Home", IndexMode::Deep).await?;

	let search = |input: FileSearchInput| {
		rpc(
			&harness,
			"query:search.files",
			serde_json::to_value(input).unwrap(),
		)
	};
	let paths = |output: &Value| -> BTreeSet<PathBuf> {
		output["files"]
			.as_array()
			.unwrap()
			.iter()
			.map(|file| {
				serde_json::from_value::<WingPath>(file["wing_path"].clone())
					.unwrap()
					.as_local_path()
					.unwrap()
					.to_path_buf()
			})
			.collect()
	};

	let library_wide = search(search_input(
		"report",
		SearchScope::Library,
		SearchMode::Fast,
	))
	.await?;
	assert_eq!(paths(&library_wide).len(), 4, "{library_wide:#}");

	for mode in [SearchMode::Fast, SearchMode::Normal, SearchMode::Full] {
		let scoped = search(search_input(
			"report",
			SearchScope::Location {
				location_id: work.uuid,
			},
			mode.clone(),
		))
		.await?;
		let found = paths(&scoped);
		assert_eq!(
			found,
			BTreeSet::from([
				work.path.join("report.txt"),
				work.path.join("drafts/report-draft.md"),
			]),
			"{mode:?} search leaked results from another location"
		);
		assert_eq!(scoped["total_found"], 2, "{mode:?}");
	}

	// An empty query lists the location's recent files, still only its own.
	let recents = search(search_input(
		"",
		SearchScope::Location {
			location_id: work.uuid,
		},
		SearchMode::Fast,
	))
	.await?;
	let found = paths(&recents);
	assert!(
		found.iter().all(|path| path.starts_with(&work.path)),
		"{found:?}"
	);
	assert!(found.contains(&work.path.join("budget.csv")), "{found:?}");

	let unknown = search(search_input(
		"report",
		SearchScope::Location {
			location_id: Uuid::new_v4(),
		},
		SearchMode::Fast,
	))
	.await?;
	assert_eq!(unknown["files"].as_array().unwrap().len(), 0, "{unknown:#}");

	harness.shutdown().await
}

#[tokio::test]
async fn copy_over_rpc_asks_before_touching_an_existing_file() -> Result<()> {
	let harness = IndexingHarnessBuilder::new("rpc_copy_conflicts")
		.disable_watcher()
		.build()
		.await?;
	let root = harness.temp_path().to_path_buf();
	let source = root.join("src/notes.txt");
	let destination = root.join("dst");
	write(&source, "new notes").await?;
	write(&destination.join("notes.txt"), "old notes").await?;

	let copy = |on_conflict: Option<FileConflictResolution>| {
		let mut input = FileCopyInput::new(vec![source.clone()], destination.clone());
		input.on_conflict = on_conflict;
		rpc(
			&harness,
			"action:files.copy.input",
			serde_json::to_value(input).unwrap(),
		)
	};

	let error = copy(None).await.unwrap_err();
	assert!(error.to_string().contains("confirmation"), "{error}");
	assert_eq!(
		tokio::fs::read_to_string(destination.join("notes.txt")).await?,
		"old notes"
	);

	let receipt = copy(Some(FileConflictResolution::Skip)).await?;
	assert_eq!(receipt["job_name"], "file_copy");
	wait_for_receipt(&harness, &receipt).await?;
	assert_eq!(
		tokio::fs::read_to_string(destination.join("notes.txt")).await?,
		"old notes"
	);

	let receipt = copy(Some(FileConflictResolution::AutoModifyName)).await?;
	wait_for_receipt(&harness, &receipt).await?;
	assert_eq!(
		tokio::fs::read_to_string(destination.join("notes.txt")).await?,
		"old notes"
	);
	assert_eq!(
		tokio::fs::read_to_string(destination.join("notes (1).txt")).await?,
		"new notes"
	);

	let receipt = copy(Some(FileConflictResolution::Overwrite)).await?;
	wait_for_receipt(&harness, &receipt).await?;
	assert_eq!(
		tokio::fs::read_to_string(destination.join("notes.txt")).await?,
		"new notes"
	);
	assert_eq!(
		tokio::fs::read_to_string(&source).await?,
		"new notes",
		"a copy keeps its source"
	);

	let error = rpc(
		&harness,
		"action:files.copy.input",
		serde_json::to_value(FileCopyInput::new(
			Vec::<PathBuf>::new(),
			destination.clone(),
		))?,
	)
	.await
	.unwrap_err();
	assert!(error.to_string().contains("source"), "{error}");

	harness.shutdown().await
}

#[tokio::test]
async fn delete_over_rpc_honours_the_recursive_flag() -> Result<()> {
	let harness = IndexingHarnessBuilder::new("rpc_delete_recursive")
		.disable_watcher()
		.build()
		.await?;
	let root = harness.temp_path().to_path_buf();
	let folder = root.join("projects");
	write(&folder.join("keep/me.txt"), "work").await?;
	let empty = root.join("empty");
	tokio::fs::create_dir_all(&empty).await?;
	let loose = root.join("loose.txt");
	write(&loose, "loose").await?;

	let delete = |targets: &[PathBuf], recursive: bool| {
		let input = FileDeleteInput {
			targets: local_batch(targets),
			permanent: true,
			recursive,
		};
		rpc(
			&harness,
			"action:files.delete.input",
			serde_json::to_value(input).unwrap(),
		)
	};

	let error = delete(std::slice::from_ref(&folder), false)
		.await
		.unwrap_err();
	assert!(error.to_string().contains("recursive"), "{error}");
	assert!(folder.join("keep/me.txt").exists(), "folder deleted anyway");

	// A file or an empty folder needs no recursion.
	let receipt = delete(&[loose.clone(), empty.clone()], false).await?;
	assert_eq!(receipt["job_name"], "delete_files");
	wait_for_receipt(&harness, &receipt).await?;
	assert!(!loose.exists());
	assert!(!empty.exists());

	let receipt = delete(std::slice::from_ref(&folder), true).await?;
	wait_for_receipt(&harness, &receipt).await?;
	assert!(!folder.exists());

	let error = delete(&[], true).await.unwrap_err();
	assert!(error.to_string().contains("target"), "{error}");

	harness.shutdown().await
}

#[tokio::test]
async fn delete_of_a_mixed_selection_removes_local_files_and_reports_unknown_devices() -> Result<()>
{
	use wing_core::infra::{event::Event, job::output::JobOutput};

	let harness = IndexingHarnessBuilder::new("rpc_delete_mixed")
		.disable_watcher()
		.build()
		.await?;
	let local = harness.temp_path().join("local.txt");
	write(&local, "on this device").await?;
	let elsewhere = WingPath::physical("unpaired-peer".into(), "/home/peer/report.txt");
	let input = FileDeleteInput {
		targets: WingPathBatch::new(vec![WingPath::local(local.clone()), elsewhere]),
		permanent: true,
		recursive: true,
	};

	let mut events = harness.core.events.subscribe();
	let receipt = rpc(
		&harness,
		"action:files.delete.input",
		serde_json::to_value(input)?,
	)
	.await?;
	let id = receipt["id"].as_str().unwrap().to_owned();
	let output = tokio::time::timeout(std::time::Duration::from_secs(30), async {
		loop {
			match events.recv().await? {
				Event::JobCompleted { job_id, output, .. } if job_id == id => {
					return anyhow::Ok(output);
				}
				Event::JobFailed { job_id, error, .. } if job_id == id => {
					anyhow::bail!("delete failed: {error}");
				}
				_ => {}
			}
		}
	})
	.await??;

	// The path on this device is deleted even though the selection also names
	// another device, and the unknown device is reported instead of skipped.
	assert!(!local.exists(), "local file kept");
	assert!(
		matches!(
			output,
			JobOutput::FileDelete {
				deleted_count: 1,
				failed_count: 1,
				..
			}
		),
		"{output:?}"
	);
	harness.shutdown().await
}

#[tokio::test]
async fn rename_and_undo_over_rpc_round_trip_a_file() -> Result<()> {
	let harness = IndexingHarnessBuilder::new("rpc_rename_undo")
		.disable_watcher()
		.build()
		.await?;
	let root = harness.temp_path().to_path_buf();
	let original = root.join("docs/draft.txt");
	write(&original, "text").await?;

	let receipt = rpc(
		&harness,
		"action:files.rename.input",
		json!({ "target": WingPath::local(original.clone()), "new_name": "final.txt" }),
	)
	.await?;
	wait_for_receipt(&harness, &receipt).await?;
	let renamed = root.join("docs/final.txt");
	assert!(renamed.exists());
	assert!(!original.exists());

	for bad in ["", "a/b.txt", ".."] {
		let error = rpc(
			&harness,
			"action:files.rename.input",
			json!({ "target": WingPath::local(renamed.clone()), "new_name": bad }),
		)
		.await
		.unwrap_err();
		assert!(!error.to_string().is_empty(), "{bad:?} accepted");
		assert!(renamed.exists(), "{bad:?} moved the file");
	}

	let history = rpc(&harness, "query:files.undo_history", json!({})).await?;
	let operations = history["operations"].as_array().unwrap();
	assert_eq!(operations.len(), 1, "{history:#}");
	assert_eq!(operations[0]["pending"], 1);
	assert!(history["retention_days"].as_u64().unwrap() > 0);

	let receipt = rpc(&harness, "action:files.undo.input", json!({})).await?;
	wait_for_receipt(&harness, &receipt).await?;
	assert!(original.exists(), "undo did not restore the old name");
	assert!(!renamed.exists());

	let error = rpc(&harness, "action:files.undo.input", json!({}))
		.await
		.unwrap_err();
	assert!(!error.to_string().is_empty());

	harness.shutdown().await
}
