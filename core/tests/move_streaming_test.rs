//! A move that copies instead of renaming must still remove its source.
//!
//! The streaming strategy copies bytes and leaves the source in place. The copy
//! job used to delete it only when the volume manager said the two paths were
//! on different volumes, so a streaming move inside one volume left the file in
//! both places and reported success.
//!
//! The other way round, the volume manager can take two filesystems for one volume. Only the
//! rename tells then, and the move copies.

#[cfg(target_os = "linux")]
use std::time::Duration;

use tempfile::TempDir;
use tokio::fs;
use wing_core::domain::addressing::{WingPath, WingPathBatch};
use wing_core::{
	infra::action::manager::ActionManager,
	ops::files::copy::{action::FileCopyAction, input::CopyMethod, job::CopyOptions},
	Core,
};
#[cfg(target_os = "linux")]
use wing_core::{infra::job::output::JobOutput, ops::files::copy::job::MoveMode};

#[tokio::test]
async fn a_streaming_move_on_one_volume_removes_its_source() {
	let root = TempDir::new().unwrap();
	let source_dir = root.path().join("source");
	let dest_dir = root.path().join("dest");
	fs::create_dir_all(source_dir.join("folder")).await.unwrap();
	fs::create_dir_all(&dest_dir).await.unwrap();
	fs::write(source_dir.join("note.txt"), b"moved")
		.await
		.unwrap();
	fs::write(source_dir.join("folder/inner.txt"), b"inside")
		.await
		.unwrap();

	let core = Core::new(root.path().join("core_data")).await.unwrap();
	let library = core
		.libraries
		.create_library("Move Test Library", None, core.context.clone())
		.await
		.unwrap();

	let action = FileCopyAction {
		sources: WingPathBatch::new(vec![
			WingPath::local(source_dir.join("note.txt")),
			WingPath::local(source_dir.join("folder")),
		]),
		destination: WingPath::local(dest_dir.clone()),
		options: CopyOptions {
			conflict_resolution: None,
			overwrite: false,
			verify_checksum: false,
			preserve_timestamps: true,
			delete_after_copy: true,
			move_mode: None,
			copy_method: CopyMethod::Streaming,
		},
		on_conflict: None,
	};

	let receipt = ActionManager::new(core.context.clone())
		.dispatch_library(Some(library.id()), action)
		.await
		.expect("dispatch move");
	let handle = library
		.jobs()
		.get_job(receipt.id)
		.await
		.expect("move job is running");
	handle.wait().await.expect("move job completes");

	assert_eq!(fs::read(dest_dir.join("note.txt")).await.unwrap(), b"moved");
	assert_eq!(
		fs::read(dest_dir.join("folder/inner.txt")).await.unwrap(),
		b"inside"
	);
	assert!(
		!source_dir.join("note.txt").exists(),
		"moved file must not stay at its source"
	);
	assert!(
		!source_dir.join("folder").exists(),
		"moved folder must not stay at its source"
	);

	core.shutdown().await.unwrap();
}

/// `/dev/shm` is not in the list of disks, so it counts as part of the volume above it.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_move_copies_when_a_rename_cannot_reach_the_destination() {
	let root = TempDir::new().unwrap();
	let core = Core::new(root.path().join("core_data")).await.unwrap();
	let library = core
		.libraries
		.create_library("Move Test Library", None, core.context.clone())
		.await
		.unwrap();

	for copy_method in [CopyMethod::Auto, CopyMethod::Atomic] {
		let source_dir = root.path().join(format!("{copy_method:?}"));
		let folder = source_dir.join("folder");
		std::fs::create_dir_all(folder.join("deep")).unwrap();
		std::fs::write(source_dir.join("note.txt"), "moved").unwrap();
		std::fs::write(folder.join("deep").join("inner.txt"), "inside").unwrap();
		std::os::unix::fs::symlink("deep", folder.join("link")).unwrap();
		let dest_dir = tempfile::tempdir_in("/dev/shm").unwrap();
		let across = std::fs::rename(&source_dir, dest_dir.path().join("probe"));
		assert_eq!(
			across.unwrap_err().kind(),
			std::io::ErrorKind::CrossesDevices,
			"this test needs two filesystems"
		);

		let action = FileCopyAction {
			sources: WingPathBatch::new(vec![
				WingPath::local(source_dir.join("note.txt")),
				WingPath::local(folder.clone()),
			]),
			destination: WingPath::local(dest_dir.path()),
			options: CopyOptions {
				conflict_resolution: None,
				overwrite: false,
				verify_checksum: false,
				preserve_timestamps: true,
				delete_after_copy: true,
				move_mode: Some(MoveMode::Move),
				copy_method: copy_method.clone(),
			},
			on_conflict: None,
		};
		let receipt = ActionManager::new(core.context.clone())
			.dispatch_library(Some(library.id()), action)
			.await
			.unwrap();
		let handle = library.jobs().get_job(receipt.id).await.unwrap();
		let output = tokio::time::timeout(Duration::from_secs(60), handle.wait())
			.await
			.expect("the move ends")
			.unwrap_or_else(|error| panic!("{copy_method:?}: {error}"));
		let JobOutput::FileMove {
			moved_count,
			failed_count,
			..
		} = output
		else {
			panic!("unexpected output {output:?}");
		};
		// Two files and a link.
		assert_eq!((moved_count, failed_count), (3, 0), "{copy_method:?}");

		let arrived = dest_dir.path().join("folder");
		let text = |path: std::path::PathBuf| std::fs::read_to_string(path).unwrap();
		assert_eq!(text(dest_dir.path().join("note.txt")), "moved");
		assert_eq!(text(arrived.join("deep").join("inner.txt")), "inside");
		assert_eq!(
			std::fs::read_link(arrived.join("link")).unwrap(),
			std::path::Path::new("deep")
		);
		// Nothing stays at the source.
		assert_eq!(std::fs::read_dir(&source_dir).unwrap().count(), 0);
	}
	core.shutdown().await.unwrap();
}
