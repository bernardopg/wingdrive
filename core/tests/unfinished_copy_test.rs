//! The file of a copy that is still written belongs to nobody but the copy.
//!
//! It gets no entry in the index, because nobody verified it yet and a failure takes it away
//! again. Other users cannot read it either, because its permissions come last.

mod helpers;

use std::{
	path::Path,
	time::{Duration, Instant},
};

use anyhow::{ensure, Context, Result};
use helpers::{IndexingHarness, IndexingHarnessBuilder};
use sea_orm::{ConnectionTrait, DbBackend, EntityTrait, Statement};
use wing_core::{
	domain::addressing::WingPath,
	infra::db::entities::entry,
	location::IndexMode,
	ops::indexing::{IndexerJob, IndexerJobConfig},
};

/// Limit for a change that has to happen.
const LIMIT: Duration = Duration::from_secs(60);
/// The kind of name `files.copy` writes under.
const PARTIAL: &str = ".wing-part-0123456789abcdef0123456789abcdef";

/// Names in the index that `wanted` accepts, sorted.
async fn indexed(harness: &IndexingHarness, wanted: impl Fn(&str) -> bool) -> Result<Vec<String>> {
	let rows = entry::Entity::find().all(harness.library.db().conn());
	let mut names: Vec<_> = rows.await?.into_iter().map(|row| row.name).collect();
	names.retain(|name| wanted(name));
	names.sort();
	Ok(names)
}

async fn scan_folder_only(
	harness: &IndexingHarness,
	location: uuid::Uuid,
	path: &Path,
) -> Result<()> {
	let config = IndexerJobConfig::ui_navigation(location, WingPath::local(path));
	let handle = harness.library.jobs().dispatch(IndexerJob::new(config));
	tokio::time::timeout(LIMIT, handle.await?.wait()).await??;
	Ok(())
}

/// The defect: a scan during a copy listed `.wing-part-*`, hashed it, and showed the source as
/// stored twice before anything was verified.
#[tokio::test]
async fn no_scan_lists_a_copy_before_it_has_its_name() -> Result<()> {
	let harness = IndexingHarnessBuilder::new("unfinished_copy_scan")
		.disable_watcher()
		.build()
		.await?;
	let test = harness.create_test_location("photos").await?;
	test.write_file("photo.jpg", "the picture").await?;
	test.write_file(".wing-part-list", "a file of the user")
		.await?;
	let partial = test.write_file(PARTIAL, "the picture").await?;
	let location = test.index("Photos", IndexMode::Content).await?;
	let files = |name: &str| name != "photos";
	let expected = [".wing-part-list", "photo"];
	assert_eq!(indexed(&harness, files).await?, expected);

	location.reindex().await?;
	assert_eq!(indexed(&harness, files).await?, expected);
	scan_folder_only(&harness, location.uuid, test.path()).await?;
	assert_eq!(indexed(&harness, files).await?, expected);

	// An older version listed them. The next scan takes them out.
	let left = PARTIAL.replace("0123", "3210");
	let listed = test.write_file("listed", "the picture").await?;
	location.reindex().await?;
	std::fs::rename(&listed, test.path().join(&left))?;
	let rename = "UPDATE entries SET name=? WHERE name='listed'";
	let rename = Statement::from_sql_and_values(DbBackend::Sqlite, rename, [left.into()]);
	let renamed = harness.library.db().conn().execute_raw(rename).await?;
	assert_eq!(renamed.rows_affected(), 1);
	location.reindex().await?;
	assert_eq!(indexed(&harness, files).await?, expected);

	// It counts from the moment it has its name.
	std::fs::rename(&partial, test.path().join("second.jpg"))?;
	location.reindex().await?;
	let expected = [".wing-part-list", "photo", "second"];
	assert_eq!(indexed(&harness, files).await?, expected);
	harness.shutdown().await
}

/// Looks at every `.wing-part-*` in a folder until told to stop, and returns the permissions it
/// saw.
#[cfg(unix)]
struct Lookout {
	stop: std::sync::mpsc::Sender<()>,
	thread: std::thread::JoinHandle<std::collections::BTreeSet<u32>>,
}

#[cfg(unix)]
impl Lookout {
	fn over(folder: &Path) -> Self {
		use std::{os::unix::fs::PermissionsExt, sync::mpsc};

		let folder = folder.to_path_buf();
		let (stop, stopped) = mpsc::channel();
		let thread = std::thread::spawn(move || {
			let mut modes = std::collections::BTreeSet::new();
			let end = Instant::now() + LIMIT;
			while stopped.try_recv() == Err(mpsc::TryRecvError::Empty) && Instant::now() < end {
				for entry in std::fs::read_dir(&folder).into_iter().flatten().flatten() {
					if entry
						.file_name()
						.to_string_lossy()
						.starts_with(".wing-part-")
					{
						// It can get its name between the two calls.
						modes.extend(
							entry
								.metadata()
								.map(|meta| meta.permissions().mode() & 0o777),
						);
					}
				}
			}
			modes
		});
		Self { stop, thread }
	}

	fn modes(self) -> Vec<u32> {
		let _ = self.stop.send(());
		self.thread.join().unwrap().into_iter().collect()
	}
}

/// The defect: the temporary file had the permissions of any new file until the end, so everyone
/// on the computer could read a private file while it was copied.
#[cfg(unix)]
#[tokio::test]
async fn a_copy_is_private_until_it_gets_the_permissions_of_its_source() -> Result<()> {
	use std::os::unix::fs::PermissionsExt;
	use wing_core::{
		domain::addressing::WingPathBatch,
		ops::files::copy::{
			input::CopyMethod,
			job::{CopyOptions, FileCopyJob},
		},
	};

	let harness = IndexingHarnessBuilder::new("unfinished_copy_mode")
		.build()
		.await?;
	let test = harness.create_test_location("private").await?;
	let source = test.path().join("keys.bin");
	// Large enough to be seen while it is written.
	std::fs::File::create(&source)?.set_len(96 << 20)?;
	test.index("Private", IndexMode::Shallow).await?;
	// The lookout reads a folder over and over, which would flood the watcher of the location.
	let outside = harness.temp_path().join("outside");
	let mode =
		|path: &Path| -> Result<u32> { Ok(std::fs::metadata(path)?.permissions().mode() & 0o777) };

	let copy_to = |folder: &Path, copy_method| {
		let sources = WingPathBatch::new(vec![WingPath::local(&source)]);
		FileCopyJob::new(sources, WingPath::local(folder)).with_options(CopyOptions {
			copy_method,
			verify_checksum: true,
			..Default::default()
		})
	};

	for (method, source_mode, allowed) in [
		(CopyMethod::Streaming, 0o600, 0o600),
		(CopyMethod::Streaming, 0o640, 0o640),
		// The operating system copies this one, with the permissions of the source from the start.
		(CopyMethod::Atomic, 0o600, 0o600),
	] {
		std::fs::set_permissions(&source, std::fs::Permissions::from_mode(source_mode))?;
		let folder = outside.join(format!("{method:?}-{source_mode:o}"));
		std::fs::create_dir_all(&folder)?;

		let lookout = Lookout::over(&folder);
		let copy = copy_to(&folder, method.clone());
		let handle = harness.library.jobs().dispatch(copy).await?;
		let finished = tokio::time::timeout(LIMIT, handle.wait()).await;
		let modes = lookout.modes();
		finished??;

		ensure!(!modes.is_empty(), "{method:?}: the copy was never seen");
		for mode in modes {
			ensure!(mode & !allowed == 0, "{method:?}: open to others: {mode:o}");
		}
		assert_eq!(mode(&folder.join("keys.bin"))?, source_mode);
	}

	// The watcher of the location never lists the copy under its temporary name.
	let folder = test.path().join("copies");
	std::fs::create_dir(&folder)?;
	let copy = copy_to(&folder, CopyMethod::Streaming);
	let handle = harness.library.jobs().dispatch(copy).await?;
	let started = Instant::now();
	while indexed(&harness, |name| name == "keys").await?.len() < 2 {
		let partials = indexed(&harness, |name| name.starts_with(".wing-part-")).await?;
		assert_eq!(partials, [""; 0]);
		ensure!(started.elapsed() < LIMIT, "the watcher missed the copy");
		tokio::time::sleep(Duration::from_millis(50)).await;
	}
	tokio::time::timeout(LIMIT, handle.wait()).await??;
	harness.shutdown().await.context("shutdown")
}
