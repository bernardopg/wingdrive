use anyhow::Result;
use serde_json::json;

use super::{rpc, IndexingHarnessBuilder, WingPath};

#[tokio::test]
async fn creating_a_folder_with_selected_items_moves_them_under_the_new_folder() -> Result<()> {
	let harness = IndexingHarnessBuilder::new("rpc_folder_with_items")
		.disable_watcher()
		.build()
		.await?;
	let source = harness.create_test_location("selection").await?;
	let note = source.write_file("note.txt", "notes").await?;
	let photo = source.write_file("photo.txt", "a photo caption").await?;
	let destination = harness.create_test_location("destination").await?;
	let out = rpc(
		&harness,
		"action:files.createFolder.input",
		json!({
			"parent": WingPath::local(destination.path()),
			"name": "New folder",
			"items": [WingPath::local(&note), WingPath::local(&photo)]
		}),
	)
	.await?;
	let folder = destination.path().join("New folder");
	assert_eq!(out["folder_path"]["Physical"]["path"], json!(folder));
	assert!(out["undo_id"].is_null());
	super::wait_for_receipt(&harness, &out["job_receipt"]).await?;
	assert_eq!(tokio::fs::read(folder.join("note.txt")).await?, b"notes");
	assert_eq!(
		tokio::fs::read(folder.join("photo.txt")).await?,
		b"a photo caption"
	);
	assert!(!note.exists());
	assert!(!photo.exists());
	harness.shutdown().await
}

#[tokio::test]
async fn a_copy_job_resolves_an_indexed_content_id_to_the_local_file() -> Result<()> {
	use sea_orm::{ColumnTrait, EntityTrait, QueryFilter};
	use wing_core::{
		infra::db::entities::{content_identity, entry},
		location::IndexMode,
		ops::files::copy::FileCopyJob,
	};

	let harness = IndexingHarnessBuilder::new("copy_content_address")
		.disable_watcher()
		.build()
		.await?;
	let location = harness.create_test_location("content-store").await?;
	let source = location
		.write_file("nested/asset.txt", "indexed bytes")
		.await?;
	location.index("Content", IndexMode::Content).await?;
	let db = harness.library.db().conn();
	let entry = entry::Entity::find()
		.filter(entry::Column::Name.eq("asset"))
		.filter(entry::Column::Extension.eq("txt"))
		.one(db)
		.await?
		.unwrap();
	let content_id = content_identity::Entity::find_by_id(entry.content_id.unwrap())
		.one(db)
		.await?
		.unwrap()
		.uuid
		.unwrap();
	let destination = harness.temp_path().join("restored.txt");
	let job = harness
		.library
		.jobs()
		.dispatch(FileCopyJob::new(
			super::WingPathBatch::new(vec![WingPath::content(content_id)]),
			WingPath::local(&destination),
		))
		.await?;
	tokio::time::timeout(std::time::Duration::from_secs(30), job.wait()).await??;
	assert_eq!(tokio::fs::read(&destination).await?, b"indexed bytes");
	assert_eq!(tokio::fs::read(&source).await?, b"indexed bytes");
	harness.shutdown().await
}

#[tokio::test]
async fn a_copy_job_refuses_unavailable_content_without_creating_a_destination() -> Result<()> {
	use wing_core::ops::files::copy::FileCopyJob;

	let harness = IndexingHarnessBuilder::new("copy_missing_content")
		.disable_watcher()
		.build()
		.await?;
	let id = uuid::Uuid::new_v4();
	let destination = harness.temp_path().join("untouched.txt");
	let sidecar = WingPath::from_uri(&format!("sidecar://{id}/ocr/fixture.json"))?;
	for source in [WingPath::content(id), sidecar] {
		let job = harness
			.library
			.jobs()
			.dispatch(FileCopyJob::new(
				super::WingPathBatch::new(vec![source]),
				WingPath::local(&destination),
			))
			.await?;
		let error = tokio::time::timeout(std::time::Duration::from_secs(30), job.wait())
			.await?
			.unwrap_err()
			.to_string();
		assert!(error.contains("Failed to resolve source path"), "{error}");
		assert!(error.contains(&id.to_string()), "{error}");
		assert!(!destination.exists());
	}
	harness.shutdown().await
}

#[tokio::test]
async fn an_offline_remote_copy_does_not_read_a_matching_local_path() -> Result<()> {
	use wing_core::{infra::job::output::JobOutput, ops::files::copy::FileCopyJob};

	let harness = IndexingHarnessBuilder::new("copy_offline_peer")
		.disable_watcher()
		.build()
		.await?;
	let folder = harness
		.create_test_location("same-path-on-two-devices")
		.await?;
	let same_path = folder.write_file("report.txt", "local document").await?;
	let destination = harness.temp_path().join("download.txt");
	let remote = WingPath::physical("fixture-peer".into(), &same_path);
	harness
		.library
		.cache_device("fixture-peer".into(), uuid::Uuid::new_v4())?;
	let job = harness
		.library
		.jobs()
		.dispatch(FileCopyJob::from_paths(
			vec![remote],
			WingPath::local(&destination),
		))
		.await?;
	let JobOutput::FileCopy {
		copied_count,
		failed_count,
		errors,
		..
	} = tokio::time::timeout(std::time::Duration::from_secs(30), job.wait()).await??
	else {
		anyhow::bail!("unexpected copy job output");
	};
	assert_eq!((copied_count, failed_count), (0, 1));
	assert!(
		errors[0].contains("Networking service not available"),
		"{errors:?}"
	);
	assert!(!destination.exists());
	assert_eq!(tokio::fs::read(same_path).await?, b"local document");
	harness.shutdown().await
}

#[tokio::test]
async fn resuming_a_copy_keeps_completed_items_and_copies_the_rest() -> Result<()> {
	use wing_core::{
		infra::job::output::JobOutput,
		ops::files::copy::{input::CopyMethod, CopyOptions, FileCopyJob},
	};

	let harness = IndexingHarnessBuilder::new("copy_resume")
		.disable_watcher()
		.build()
		.await?;
	let source = harness.create_test_location("source").await?;
	let destination = harness.create_test_location("destination").await?;
	let completed = source.write_file("completed.txt", "old version").await?;
	let pending = source.write_file("pending.txt", "pending bytes").await?;
	let completed_copy = destination.write_file("completed.txt", "keep this").await?;
	let mut job = FileCopyJob::from_paths(
		vec![WingPath::local(&completed), WingPath::local(&pending)],
		WingPath::local(destination.path()),
	)
	.with_options(CopyOptions {
		copy_method: CopyMethod::Streaming,
		overwrite: true,
		..Default::default()
	});
	job.completed_indices.push(0);
	let job = harness.library.jobs().dispatch(job).await?;
	let result = tokio::time::timeout(std::time::Duration::from_secs(30), job.wait()).await??;
	assert!(
		matches!(
			result,
			JobOutput::FileCopy {
				copied_count: 2,
				failed_count: 0,
				skipped_count: 0,
				..
			}
		),
		"{result:?}"
	);
	assert_eq!(tokio::fs::read(completed_copy).await?, b"keep this");
	assert_eq!(
		tokio::fs::read(destination.path().join("pending.txt")).await?,
		b"pending bytes"
	);
	assert_eq!(tokio::fs::read(completed).await?, b"old version");
	assert_eq!(tokio::fs::read(pending).await?, b"pending bytes");
	harness.shutdown().await
}

#[tokio::test]
async fn checksums_hash_local_files_and_reject_other_address_types() -> Result<()> {
	let harness = IndexingHarnessBuilder::new("rpc_checksum")
		.disable_watcher()
		.build()
		.await?;
	let path = harness.temp_path().join("checksum.txt");
	tokio::fs::write(&path, b"abc").await?;
	let checksum = |path| rpc(&harness, "query:files.checksum", json!({ "path": path }));

	let result = checksum(WingPath::local(&path)).await?;
	assert_eq!(
		result["sha256"],
		"ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
	);
	for (path, error) in [
		(WingPath::local(harness.temp_path()), "Path is not a file"),
		(WingPath::local("checksum.txt"), "Path is not absolute"),
		(
			WingPath::from_uri("s3://fixture/checksum.txt")?,
			"Checksums require a physical file",
		),
		(
			WingPath::physical("unregistered-peer".into(), &path),
			"Device is missing from the library",
		),
	] {
		let actual = checksum(path).await.unwrap_err().to_string();
		assert!(actual.contains(error), "{actual}");
	}

	// A device the library knows is asked over the network; without a connection
	// to it the query fails instead of hashing the local file at the same path.
	let peer = uuid::Uuid::new_v4();
	super::helpers::register_device(&harness.library, peer, "Checksum-Peer").await?;
	harness.library.reload_device_cache().await?;
	let error = checksum(WingPath::physical("checksum-peer".into(), &path))
		.await
		.unwrap_err()
		.to_string();
	assert!(error.contains("unavailable"), "{error}");

	harness.shutdown().await
}

#[tokio::test]
async fn directory_sizes_return_only_child_tree_sizes() -> Result<()> {
	let harness = IndexingHarnessBuilder::new("rpc_directory_sizes")
		.disable_watcher()
		.build()
		.await?;
	let root = harness.create_test_location("measurement").await?;
	let file = root.write_file("docs/nested/notes.txt", "1234").await?;
	root.write_file("docs/report.txt", "123456").await?;
	let direct = root.write_file("loose.txt", "not a directory").await?;
	root.create_dir("empty").await?;
	#[cfg(unix)]
	{
		tokio::fs::hard_link(&file, root.path().join("docs/duplicate.txt")).await?;
		tokio::fs::symlink(&direct, root.path().join("docs/shortcut.txt")).await?;
		tokio::fs::symlink(root.path().join("docs"), root.path().join("shortcut")).await?;
	}
	#[cfg(not(unix))]
	let _ = file;

	let sizes = |path| {
		rpc(
			&harness,
			"query:files.directory_sizes",
			json!({ "path": path }),
		)
	};
	let result = sizes(WingPath::local(root.path())).await?;
	let measured = result["sizes"].as_object().unwrap();
	assert_eq!(measured.len(), 2);
	// Content of both files, the hard link counted once, plus the link's own length.
	#[cfg(unix)]
	let link_length = std::fs::symlink_metadata(root.path().join("docs/shortcut.txt"))?.len();
	#[cfg(not(unix))]
	let link_length = 0;
	assert_eq!(
		measured[root.path().join("docs").to_str().unwrap()],
		10 + link_length
	);
	assert_eq!(measured[root.path().join("empty").to_str().unwrap()], 0);
	assert_eq!(result["unavailable_paths"], json!([]));

	for (path, error) in [
		(WingPath::local(direct), "Path is not a directory"),
		(WingPath::local("relative"), "Path is not absolute"),
		(
			WingPath::from_uri("s3://fixture/folder")?,
			"only available for physical paths",
		),
	] {
		let actual = sizes(path).await.unwrap_err().to_string();
		assert!(actual.contains(error), "{actual}");
	}

	harness.shutdown().await
}

#[cfg(unix)]
#[tokio::test]
async fn permissions_changes_use_mode_bits_and_skip_symlinks() -> Result<()> {
	use std::os::unix::fs::{MetadataExt, PermissionsExt};

	let harness = IndexingHarnessBuilder::new("rpc_file_permissions")
		.disable_watcher()
		.build()
		.await?;
	let folder = harness.create_test_location("permissions").await?;
	let regular = folder.write_file("regular", "document").await?;
	let executable = folder.write_file("script", "program").await?;
	let outside = harness.temp_path().join("outside");
	tokio::fs::write(&outside, b"untouched").await?;
	for (path, mode) in [(&regular, 0o600), (&executable, 0o700), (&outside, 0o600)] {
		tokio::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).await?;
	}
	let link = folder.path().join("shortcut");
	tokio::fs::symlink(&outside, &link).await?;
	let root = WingPath::local(folder.path());
	let permissions = |path| rpc(&harness, "query:files.permissions", json!({ "path": path }));
	let chmod = |path, mode, recursive| {
		rpc(
			&harness,
			"action:files.setPermissions.input",
			json!({ "path": path, "mode": mode, "recursive": recursive }),
		)
	};
	let chgrp = |path, group| {
		rpc(
			&harness,
			"action:files.setGroup.input",
			json!({ "path": path, "group": group }),
		)
	};

	let response = chmod(root.clone(), 0o750, true).await?;
	assert_eq!(response["changed"], 3);
	assert_eq!(response["failed"], json!([]));
	let mode =
		|path: &std::path::Path| std::fs::metadata(path).unwrap().permissions().mode() & 0o7777;
	assert_eq!(mode(folder.path()), 0o750);
	assert_eq!(mode(&regular), 0o640);
	assert_eq!(mode(&executable), 0o750);
	assert_eq!(mode(&outside), 0o600);

	let group_before = std::fs::metadata(&regular)?.gid();
	let response = permissions(WingPath::local(&regular)).await?;
	assert_eq!(response["mode"], 0o640);
	assert_eq!(response["is_dir"], false);
	assert_eq!(response["is_owner"], true);
	assert!(!response["owner"].as_str().unwrap().is_empty());
	let group = response["group"].as_str().unwrap();
	assert_eq!(
		chgrp(WingPath::local(&regular), group.to_owned()).await?["changed"],
		1
	);
	assert_eq!(std::fs::metadata(&regular)?.gid(), group_before);

	let error = chgrp(
		WingPath::local(&regular),
		format!("wing-fixture-{}", uuid::Uuid::new_v4()),
	)
	.await
	.unwrap_err();
	assert!(error.to_string().contains("Unknown group"));
	let error = chmod(root, 0o10000, false).await.unwrap_err();
	assert!(error.to_string().contains("not a valid mode"));
	let error = chmod(WingPath::local(&link), 0o777, false)
		.await
		.unwrap_err();
	assert!(error.to_string().contains("symbolic link"), "{error}");
	assert_eq!(mode(&outside), 0o600);
	let error = permissions(WingPath::physical("unregistered-peer".into(), &regular))
		.await
		.unwrap_err();
	assert!(error
		.to_string()
		.contains("only available for files on this device"));

	harness.shutdown().await
}
