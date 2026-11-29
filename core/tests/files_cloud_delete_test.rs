//! Deleting files on a cloud volume through `files.delete`.
//!
//! The cases register an in-memory OpenDAL store as an S3 volume, then delete files and
//! folders on it permanently and to the trash, and check the job counts, the bytes
//! freed and what is left in the store. No request leaves the process.
//!
//! ```bash
//! cargo test -p wing-core --test files_cloud_delete_test
//! ```

mod helpers;

use std::{path::Path, sync::Arc, time::Duration};

use anyhow::Result;
use bytes::Bytes;
use helpers::{IndexingHarness, IndexingHarnessBuilder};
use serde_json::Value;
use wing_core::{
	domain::addressing::{WingPath, WingPathBatch},
	infra::{daemon::rpc::RpcServer, event::Event, job::output::JobOutput},
	ops::files::delete::input::FileDeleteInput,
	volume::{
		backend::{CloudBackend, CloudServiceType, VolumeBackend},
		types::{MountType, VolumeType},
		Volume, VolumeFingerprint,
	},
};

const BUCKET: &str = "memory-bucket";

async fn cloud_volume(harness: &IndexingHarness) -> Result<Arc<CloudBackend>> {
	let operator = opendal::Operator::new(opendal::services::Memory::default())?;
	let backend = Arc::new(CloudBackend::from_operator(operator, CloudServiceType::S3));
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

	let mut volume = Volume::new(
		harness.device_id,
		VolumeFingerprint::from_network_volume("S3", BUCKET),
		"Memory".into(),
		format!("s3://{BUCKET}").into(),
	);
	volume.volume_type = VolumeType::Cloud;
	volume.mount_type = MountType::Network;
	volume.cloud_identifier = Some(BUCKET.into());
	volume.backend = Some(backend.clone());
	harness
		.core
		.context
		.volume_manager
		.register_cloud_volume(volume)
		.await;
	Ok(backend)
}

fn cloud(path: &str) -> WingPath {
	WingPath::cloud(CloudServiceType::S3, BUCKET.into(), path)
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

	// The store has no trash, so a trash request leaves the file alone.
	let (deleted, failed, _) = delete(&harness, vec![cloud("docs/b.txt")], false, false).await?;
	assert_eq!((deleted, failed), (0, 1));
	assert!(backend.exists(Path::new("docs/b.txt")).await?);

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
