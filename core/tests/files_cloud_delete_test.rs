//! Deleting files on a cloud volume through `files.delete`.
//!
//! The cases register an in-memory OpenDAL store as an S3 volume, then delete files and
//! folders on it permanently and to the trash, and check the job counts, the bytes
//! freed, the failure of a job that deleted nothing and what is left in the
//! store. No request leaves the process.
//!
//! ```bash
//! cargo test -p wing-core --test files_cloud_delete_test
//! ```

mod helpers;

use std::{path::Path, sync::Arc, time::Duration};

use anyhow::Result;
use bytes::Bytes;
use helpers::{IndexingHarness, IndexingHarnessBuilder};
use serde_json::{json, Value};
use wing_core::{
	domain::addressing::{WingPath, WingPathBatch},
	infra::{daemon::rpc::RpcServer, event::Event, job::output::JobOutput},
	ops::files::{
		copy::{action::FileConflictResolution, CopyOptions, FileCopyJob},
		delete::{input::FileDeleteInput, job::DeleteJob},
	},
	volume::{
		backend::{CloudBackend, CloudServiceType, VolumeBackend},
		types::{MountType, VolumeType},
		Volume, VolumeFingerprint,
	},
};

const BUCKET: &str = "memory-bucket";

async fn cloud_volume(harness: &IndexingHarness) -> Result<Arc<CloudBackend>> {
	let operator = opendal::Operator::new(opendal::services::Memory::default())?;
	let backend = CloudBackend::from_operator(operator, CloudServiceType::S3);
	let backend = connect(harness, BUCKET, backend).await;
	backend
		.write(Path::new("docs/a.txt"), Bytes::from_static(b"alpha"))
		.await?;
	backend
		.write(Path::new("docs/b.txt"), Bytes::from_static(b"beta"))
		.await?;
	backend.create_directory(Path::new("full/"), true).await?;
	backend
		.write(Path::new("full/x.txt"), Bytes::from_static(b"x"))
		.await?;
	Ok(backend)
}

async fn connect(
	harness: &IndexingHarness,
	bucket: &str,
	backend: CloudBackend,
) -> Arc<CloudBackend> {
	let backend = Arc::new(backend);
	let mut volume = Volume::new(
		harness.device_id,
		VolumeFingerprint::from_network_volume("S3", bucket),
		"Memory".into(),
		format!("s3://{bucket}").into(),
	);
	volume.volume_type = VolumeType::Cloud;
	volume.mount_type = MountType::Network;
	volume.cloud_identifier = Some(bucket.into());
	volume.backend = Some(backend.clone());
	harness
		.core
		.context
		.volume_manager
		.register_cloud_volume(volume)
		.await;
	backend
}

fn cloud(path: &str) -> WingPath {
	WingPath::cloud(CloudServiceType::S3, BUCKET.into(), path)
}

#[tokio::test]
async fn cloud_folder_reports_sorted_children_and_truncation() -> Result<()> {
	let harness = IndexingHarnessBuilder::new("cloud_listing")
		.disable_watcher()
		.build()
		.await?;
	let backend = cloud_volume(&harness).await?;
	backend
		.write(Path::new("docs/.hidden"), Bytes::from_static(b"hidden"))
		.await?;
	backend
		.write(
			Path::new("docs/subfolder/nested.txt"),
			Bytes::from_static(b"child"),
		)
		.await?;
	backend
		.write(
			Path::new("docs-backup/unrelated.txt"),
			Bytes::from_static(b"sibling directory"),
		)
		.await?;
	let list = |path, hidden, limit| {
		let harness = &harness;
		async move {
			RpcServer::execute_json_operation(
				"query:files.directory_listing",
				Some(harness.library.id()),
				json!({
					"path": path,
					"sort_by": "name",
					"include_hidden": hidden,
					"limit": limit
				}),
				&harness.core,
			)
			.await
			.map_err(anyhow::Error::msg)
		}
	};
	let short = list(cloud("docs"), false, Some(1_u32)).await?;
	assert_eq!(short["files"].as_array().unwrap().len(), 1);
	assert_eq!(short["total_count"], 3);
	assert_eq!(short["has_more"], true);
	assert_eq!(short["files"][0]["wing_path"], json!(cloud("docs/a.txt")));

	let all = list(cloud("docs"), true, None).await?;
	let paths: Vec<WingPath> = all["files"]
		.as_array()
		.unwrap()
		.iter()
		.map(|file| serde_json::from_value(file["wing_path"].clone()).unwrap())
		.collect();
	assert_eq!(
		paths,
		["docs/.hidden", "docs/a.txt", "docs/b.txt", "docs/subfolder"].map(cloud)
	);
	assert_eq!(all["files"][1]["id"], short["files"][0]["id"]);
	assert_eq!(all["has_more"], false);
	let nested = list(cloud("docs/subfolder"), true, None).await?;
	assert_eq!(nested["total_count"], 1);
	assert_eq!(
		nested["files"][0]["wing_path"],
		json!(cloud("docs/subfolder/nested.txt"))
	);
	let error = list(WingPath::from_uri("s3://missing/docs")?, false, None)
		.await
		.unwrap_err();
	assert!(error.to_string().contains("missing"), "{error}");

	harness.shutdown().await
}

#[tokio::test]
async fn cloud_copy_reports_renamed_and_missing_sources_in_one_job() -> Result<()> {
	let harness = IndexingHarnessBuilder::new("cloud_copy_conflicts")
		.disable_watcher()
		.build()
		.await?;
	let backend = cloud_volume(&harness).await?;
	let folder = harness.create_test_location("download").await?;
	let existing = folder.write_file("a.txt", "previous a").await?;
	folder.write_file("a (2).txt", "previous renamed a").await?;
	let job = harness
		.library
		.jobs()
		.dispatch(
			FileCopyJob::from_paths(
				vec![cloud("docs/a.txt"), cloud("docs/missing.txt")],
				WingPath::local(folder.path()),
			)
			.with_options(CopyOptions {
				conflict_resolution: Some(FileConflictResolution::AutoModifyName),
				..Default::default()
			}),
		)
		.await?;
	let JobOutput::FileCopy {
		copied_count,
		failed_count,
		skipped_count,
		total_bytes,
		errors,
	} = tokio::time::timeout(Duration::from_secs(30), job.wait()).await??
	else {
		anyhow::bail!("unexpected copy job output");
	};
	assert_eq!(
		(copied_count, failed_count, skipped_count, total_bytes),
		(1, 1, 0, 5)
	);
	assert_eq!(errors.len(), 1);
	assert!(errors[0].contains("missing.txt"), "{errors:?}");
	assert_eq!(tokio::fs::read(existing).await?, b"previous a");
	assert_eq!(
		tokio::fs::read(folder.path().join("a (2).txt")).await?,
		b"previous renamed a"
	);
	assert_eq!(
		tokio::fs::read(folder.path().join("a (3).txt")).await?,
		b"alpha"
	);
	assert!(!folder.path().join("missing.txt").exists());
	assert_eq!(
		backend.read(Path::new("docs/a.txt")).await?.as_ref(),
		b"alpha"
	);

	let job = harness
		.library
		.jobs()
		.dispatch(FileCopyJob::from_paths(
			vec![cloud("docs/missing.txt")],
			WingPath::local(folder.path().join("no-file")),
		))
		.await?;
	let error = tokio::time::timeout(Duration::from_secs(30), job.wait())
		.await?
		.unwrap_err()
		.to_string();
	assert!(error.contains("missing.txt"), "{error}");
	assert!(!folder.path().join("no-file").exists());

	harness.shutdown().await
}

#[tokio::test]
async fn a_secure_delete_job_refuses_cloud_storage() -> Result<()> {
	let harness = IndexingHarnessBuilder::new("cloud_secure_delete")
		.disable_watcher()
		.build()
		.await?;
	let backend = cloud_volume(&harness).await?;
	let targets = WingPathBatch::new(vec![cloud("docs/a.txt")]);
	let unconfirmed = harness
		.library
		.jobs()
		.dispatch(DeleteJob::secure(targets.clone(), false))
		.await?;
	let error = tokio::time::timeout(Duration::from_secs(30), unconfirmed.wait())
		.await?
		.unwrap_err()
		.to_string();
	assert!(error.contains("requires explicit confirmation"), "{error}");
	let confirmed = harness
		.library
		.jobs()
		.dispatch(DeleteJob::secure(targets, true))
		.await?;
	// Nothing was deleted, so the job fails and says why instead of completing.
	let error = tokio::time::timeout(Duration::from_secs(30), confirmed.wait())
		.await?
		.unwrap_err()
		.to_string();
	assert!(error.contains("Could not delete"), "{error}");
	assert!(error.contains("docs/a.txt"), "{error}");
	assert_eq!(
		backend.read(Path::new("docs/a.txt")).await?.as_ref(),
		b"alpha"
	);

	harness.shutdown().await
}

async fn delete(
	harness: &IndexingHarness,
	paths: Vec<WingPath>,
	permanent: bool,
	recursive: bool,
) -> Result<(usize, usize, u64)> {
	let input = FileDeleteInput {
		targets: WingPathBatch::new(paths),
		permanent,
		recursive,
	};
	// Small deletes finish before a handle lookup, so wait on the completion event.
	let mut events = harness.core.events.subscribe();
	let receipt: Value = RpcServer::execute_json_operation(
		"action:files.delete.input",
		Some(harness.library.id()),
		serde_json::to_value(input)?,
		&harness.core,
	)
	.await
	.map_err(anyhow::Error::msg)?;
	let id = receipt["id"].as_str().unwrap().to_string();
	let wait = async {
		loop {
			match events.recv().await {
				Ok(Event::JobCompleted { job_id, output, .. }) if job_id == id => {
					return Ok(output)
				}
				Ok(Event::JobFailed { job_id, error, .. }) if job_id == id => {
					anyhow::bail!("delete job failed: {error}")
				}
				Err(tokio::sync::broadcast::error::RecvError::Closed) => {
					anyhow::bail!("the event bus closed")
				}
				_ => {}
			}
		}
	};
	let output = tokio::time::timeout(Duration::from_secs(30), wait).await??;
	match output {
		JobOutput::FileDelete {
			deleted_count,
			failed_count,
			total_bytes,
		} => Ok((deleted_count, failed_count, total_bytes)),
		other => anyhow::bail!("unexpected job output: {other:?}"),
	}
}

#[tokio::test]
async fn cloud_files_are_deleted_permanently_but_not_trashed() -> Result<()> {
	let harness = IndexingHarnessBuilder::new("cloud_delete")
		.disable_watcher()
		.build()
		.await?;
	let backend = cloud_volume(&harness).await?;

	let (deleted, failed, bytes) = delete(&harness, vec![cloud("docs/a.txt")], true, false).await?;
	assert_eq!((deleted, failed, bytes), (1, 0, 5));
	assert!(!backend.exists(Path::new("docs/a.txt")).await?);

	// The store has no trash, so a trash request leaves the file alone and the
	// job fails with the reason.
	let error = delete(&harness, vec![cloud("docs/b.txt")], false, false)
		.await
		.unwrap_err();
	assert!(error.to_string().contains("Could not delete"), "{error}");
	assert!(backend.exists(Path::new("docs/b.txt")).await?);

	// When every item fails, the error counts them and gives the first reason.
	let error = delete(
		&harness,
		vec![cloud("docs/missing.txt"), cloud("docs/gone.txt")],
		true,
		false,
	)
	.await
	.unwrap_err();
	assert!(
		error
			.to_string()
			.contains("None of the 2 items could be deleted"),
		"{error}"
	);

	// A missing file and an unknown bucket fail on their own; the rest still goes.
	let unknown = WingPath::cloud(CloudServiceType::S3, "no-such-bucket".into(), "x.txt");
	let (deleted, failed, _) = delete(
		&harness,
		vec![cloud("docs/missing.txt"), unknown, cloud("docs/b.txt")],
		true,
		false,
	)
	.await?;
	assert_eq!((deleted, failed), (1, 2));
	assert!(!backend.exists(Path::new("docs/b.txt")).await?);

	harness.shutdown().await
}

#[tokio::test]
async fn cloud_folders_with_contents_need_recursive() -> Result<()> {
	let harness = IndexingHarnessBuilder::new("cloud_delete_folder")
		.disable_watcher()
		.build()
		.await?;
	let backend = cloud_volume(&harness).await?;

	// Regression: only local folders were checked, so this removed the whole folder.
	let error = delete(&harness, vec![cloud("full/")], true, false)
		.await
		.unwrap_err();
	assert!(error.to_string().contains("recursive"), "{error}");
	assert!(backend.exists(Path::new("full/x.txt")).await?);

	let (deleted, failed, _) = delete(&harness, vec![cloud("full/")], true, true).await?;
	assert_eq!((deleted, failed), (1, 0));
	assert!(!backend.exists(Path::new("full/x.txt")).await?);

	harness.shutdown().await
}

/// Asks for a new file, one from a template and a new folder with this name.
async fn create(harness: &IndexingHarness, parent: WingPath, name: &str) -> Vec<Result<Value>> {
	let template = std::env::current_dir().unwrap().join("Cargo.toml");
	let mut answers = Vec::new();
	for (action, more) in [
		("createFile", json!({})),
		(
			"createFromTemplate",
			json!({ "template": WingPath::local(template) }),
		),
		("createFolder", json!({ "items": [] })),
	] {
		let mut input = json!({ "parent": parent, "name": name });
		input
			.as_object_mut()
			.unwrap()
			.extend(more.as_object().unwrap().clone());
		let action = format!("action:files.{action}.input");
		let answer = RpcServer::execute_json_operation(
			&action,
			Some(harness.library.id()),
			input,
			&harness.core,
		);
		answers.push(answer.await.map_err(anyhow::Error::msg));
	}
	answers
}

/// An object store has no folders, only names with a "/" in them.
#[tokio::test]
async fn a_new_item_does_not_take_the_name_of_a_cloud_folder() -> Result<()> {
	let harness = IndexingHarnessBuilder::new("cloud_create")
		.disable_watcher()
		.build()
		.await?;
	let backend = cloud_volume(&harness).await?;
	for (parent, name) in [("", "docs"), ("docs", "a.txt")] {
		for answer in create(&harness, cloud(parent), name).await {
			let error = answer.expect_err(name).to_string();
			assert!(error.contains("already exists"), "{name}: {error}");
		}
	}
	let mut names: Vec<_> = backend.read_dir(Path::new("")).await?;
	names.retain(|entry| entry.name == "docs");
	assert_eq!(names.len(), 1, "{names:?}");
	assert_eq!(&backend.read(Path::new("docs/a.txt")).await?[..], b"alpha");
	harness.shutdown().await
}

/// A service that does not say whether a name is in use. An empty file would replace the one
/// that may be there.
#[tokio::test]
async fn nothing_is_created_when_the_service_does_not_say_if_the_name_is_in_use() -> Result<()> {
	use tokio::io::{AsyncReadExt, AsyncWriteExt};

	let harness = IndexingHarnessBuilder::new("cloud_create_refused")
		.disable_watcher()
		.build()
		.await?;
	let server = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
	let endpoint = format!("http://{}", server.local_addr()?);
	let asked = Arc::new(std::sync::Mutex::new(Vec::new()));
	let log = asked.clone();
	let server = tokio::spawn(async move {
		while let Ok((mut stream, _)) = server.accept().await {
			let mut request = Vec::new();
			while !request.windows(4).any(|end| end == b"\r\n\r\n") {
				if stream.read_buf(&mut request).await.unwrap_or(0) == 0 {
					break;
				}
			}
			let method = String::from_utf8_lossy(&request);
			let method = method.split(' ').next().unwrap().to_string();
			// It may write, and may not look.
			let status = match &method[..] {
				"PUT" => "200 OK",
				_ => "403 Forbidden",
			};
			log.lock().unwrap().push(method);
			let answer =
				format!("HTTP/1.1 {status}\r\ncontent-length: 0\r\nconnection: close\r\n\r\n");
			let _ = stream.write_all(answer.as_bytes()).await;
		}
	});
	let backend =
		CloudBackend::new_s3("closed", "us-east-1", "key", "secret", Some(endpoint)).await?;
	connect(&harness, "closed", backend).await;
	let parent = WingPath::cloud(CloudServiceType::S3, "closed".into(), "");
	for answer in create(&harness, parent, "note.txt").await {
		let error = answer.expect_err("no answer").to_string();
		assert!(!error.contains("already exists"), "{error}");
	}
	let asked = asked.lock().unwrap().clone();
	assert!(asked.iter().any(|method| method == "HEAD"), "{asked:?}");
	assert!(!asked.iter().any(|method| method == "PUT"), "{asked:?}");
	server.abort();
	harness.shutdown().await
}
