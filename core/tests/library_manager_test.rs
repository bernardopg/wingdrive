//! Library manager paths outside the basic lifecycle: reloading from disk, legacy
//! database names, shared libraries with a pre-registered device, deletion that keeps
//! the data, and the statistics and thumbnail helpers on an open library.

use std::{path::Path, sync::Arc, time::Duration};

use sea_orm::{ColumnTrait, EntityTrait, QueryFilter};
use tempfile::TempDir;
use uuid::Uuid;
use wing_core::{
	infra::{db::entities, event::Event},
	library::{Library, LibraryError, LibraryLock},
	ops::indexing::{handlers::LocationMeta, rules::RuleToggles},
	Core,
};

type TestResult = Result<(), Box<dyn std::error::Error + Send + Sync>>;

async fn new_core(dir: &Path) -> Result<Core, Box<dyn std::error::Error + Send + Sync>> {
	tokio::fs::create_dir_all(dir).await?;
	Core::new(dir.to_path_buf()).await
}

async fn create(
	core: &Core,
	name: &str,
) -> Result<Arc<Library>, Box<dyn std::error::Error + Send + Sync>> {
	Ok(core
		.libraries
		.create_library(name, None, core.context.clone())
		.await?)
}

#[tokio::test]
async fn load_all_reopens_libraries_and_reports_broken_ones() -> TestResult {
	let temp = TempDir::new()?;
	let core = new_core(&temp.path().join("core")).await?;
	// The core may have made a default library of its own.
	let existing = core.libraries.count_library_directories().await;
	let first = create(&core, "Reload One").await?;
	let second = create(&core, "Reload Two").await?;
	let libraries_dir = first.path().parent().unwrap().to_path_buf();
	let ids = [first.id(), second.id()];
	drop((first, second));

	// A library folder whose config cannot be parsed.
	let broken = libraries_dir.join("Broken.winglibrary");
	tokio::fs::create_dir_all(&broken).await?;
	tokio::fs::write(broken.join("library.json"), "{ not json").await?;
	// A folder that is not a library at all.
	tokio::fs::create_dir_all(libraries_dir.join("Notes")).await?;

	assert_eq!(
		core.libraries.count_library_directories().await,
		existing + 3
	);
	let discovered = core.libraries.scan_for_libraries().await?;
	assert_eq!(
		discovered.len(),
		existing + 2,
		"the broken library is skipped"
	);
	for id in ids {
		let library = discovered
			.iter()
			.find(|library| library.config.id == id)
			.expect("created library discovered");
		// It is open, so its lock file is live.
		assert!(library.is_locked);
	}

	// Loading while they are open changes nothing.
	assert_eq!(core.libraries.load_all(core.context.clone()).await?, 0);

	core.libraries.close_all().await?;
	assert!(core.libraries.get_open_libraries().await.is_empty());

	let mut events = core.events.subscribe();
	assert_eq!(
		core.libraries.load_all(core.context.clone()).await?,
		existing + 2
	);
	let opened: Vec<Uuid> = core.libraries.list().await.iter().map(|l| l.id()).collect();
	assert_eq!(opened.len(), existing + 2);
	assert!(ids.iter().all(|id| opened.contains(id)));

	let failure = tokio::time::timeout(Duration::from_secs(10), async {
		loop {
			if let Ok(Event::LibraryLoadFailed {
				path,
				error_type,
				id,
				..
			}) = events.recv().await
			{
				return (path, error_type, id);
			}
		}
	})
	.await?;
	assert_eq!(failure.0, broken);
	assert_eq!(failure.1, "ConfigError");
	assert!(failure.2.is_none(), "a broken config has no readable ID");

	core.shutdown().await?;
	Ok(())
}

#[tokio::test]
async fn legacy_database_name_is_migrated_on_open() -> TestResult {
	let temp = TempDir::new()?;
	let core = new_core(&temp.path().join("core")).await?;
	let library = create(&core, "Legacy Db").await?;
	let (id, path) = (library.id(), library.path().to_path_buf());
	core.libraries.close_library(id).await?;
	drop(library);

	tokio::fs::rename(path.join("library.db"), path.join("database.db")).await?;
	let reopened = core
		.libraries
		.open_library(&path, core.context.clone())
		.await?;
	assert_eq!(reopened.id(), id);
	assert!(path.join("library.db").exists());
	assert!(!path.join("database.db").exists());
	core.libraries.close_library(id).await?;
	drop(reopened);

	// With both names present the manager cannot tell which one is current.
	tokio::fs::copy(path.join("library.db"), path.join("database.db")).await?;
	let Err(err) = core
		.libraries
		.open_library(&path, core.context.clone())
		.await
	else {
		panic!("two databases are ambiguous, yet the library opened");
	};
	assert!(err.to_string().contains("database.db"), "error: {err}");

	core.shutdown().await?;
	Ok(())
}

#[tokio::test]
async fn shared_library_keeps_its_id_and_initial_device() -> TestResult {
	let temp = TempDir::new()?;
	let core = new_core(&temp.path().join("core")).await?;
	let library_id = Uuid::new_v4();
	let peer = Uuid::new_v4();

	assert!(matches!(
		core.libraries
			.create_library_with_id(Uuid::new_v4(), "", None, core.context.clone())
			.await,
		Err(LibraryError::InvalidName(_))
	));

	let library = core
		.libraries
		.create_library_with_id_and_initial_device(
			library_id,
			"Shared",
			Some("from a peer".into()),
			peer,
			"Peer Laptop".into(),
			"peer-laptop".into(),
			"Linux".into(),
			Some("6.1".into()),
			Some("ThinkPad".into()),
			Some("Ryzen".into()),
			Some("x86_64".into()),
			Some(8),
			Some(16),
			Some(3_600),
			Some(32 * 1024 * 1024 * 1024),
			Some("Laptop".into()),
			Some("Lenovo".into()),
			Some(vec!["Radeon".into()]),
			Some("SSD".into()),
			Some(512 * 1024 * 1024 * 1024),
			Some(8 * 1024 * 1024 * 1024),
			core.context.clone(),
		)
		.await?;
	assert_eq!(library.id(), library_id);
	assert_eq!(
		library.config().await.description.as_deref(),
		Some("from a peer")
	);

	let device = entities::device::Entity::find()
		.filter(entities::device::Column::Uuid.eq(peer))
		.one(library.db().conn())
		.await?
		.expect("the initial device is registered");
	assert_eq!(device.slug, "peer-laptop");
	assert_eq!(device.name, "Peer Laptop");

	// The local device is registered too, under a slug that does not collide.
	let local = core.device.device_id()?;
	assert!(entities::device::Entity::find()
		.filter(entities::device::Column::Uuid.eq(local))
		.one(library.db().conn())
		.await?
		.is_some());

	assert!(matches!(
		core.libraries
			.create_library_with_id_and_initial_device(
				Uuid::new_v4(),
				"",
				None,
				peer,
				"Peer Laptop".into(),
				"peer-laptop".into(),
				"Linux".into(),
				None,
				None,
				None,
				None,
				None,
				None,
				None,
				None,
				None,
				None,
				None,
				None,
				None,
				None,
				core.context.clone(),
			)
			.await,
		Err(LibraryError::InvalidName(_))
	));

	core.shutdown().await?;
	Ok(())
}

#[tokio::test]
async fn deleting_without_data_closes_the_library() -> TestResult {
	let temp = TempDir::new()?;
	let core = new_core(&temp.path().join("core")).await?;
	let kept = create(&core, "Kept Data").await?;
	let removed = create(&core, "Removed Data").await?;
	let (kept_id, kept_path) = (kept.id(), kept.path().to_path_buf());
	let (removed_id, removed_path) = (removed.id(), removed.path().to_path_buf());
	drop(removed);

	let mut events = core.events.subscribe();
	core.libraries.delete_library(kept_id, false).await?;
	assert!(core.libraries.get_library(kept_id).await.is_none());
	assert!(kept_path.join("library.json").exists());
	// The library closed even though this test still holds a reference to it: its
	// database pool is shut and its lock released, so the folder opens again.
	assert!(kept.db().conn().ping().await.is_err());
	assert!(!kept_path.join(".winglibrary.lock").exists());
	drop(kept);
	let reopened = core
		.libraries
		.open_library(&kept_path, core.context.clone())
		.await?;
	assert_eq!(reopened.id(), kept_id);

	core.libraries.delete_library(removed_id, true).await?;
	assert!(!removed_path.exists());
	assert!(matches!(
		core.libraries.delete_library(removed_id, true).await,
		Err(LibraryError::NotFound(_))
	));

	let mut deleted = Vec::new();
	while let Ok(event) = events.try_recv() {
		if let Event::LibraryDeleted {
			id, deleted_data, ..
		} = event
		{
			deleted.push((id, deleted_data));
		}
	}
	assert_eq!(deleted, vec![(kept_id, false), (removed_id, true)]);

	core.shutdown().await?;
	Ok(())
}

#[tokio::test]
async fn statistics_and_thumbnails_of_an_open_library() -> TestResult {
	let temp = TempDir::new()?;
	let core = new_core(&temp.path().join("core")).await?;
	let library = create(&core, "Stats").await?;

	let stats = library.calculate_statistics_for_query().await?;
	assert_eq!(stats.total_files, 0);
	assert_eq!(stats.location_count, 0);
	assert_eq!(stats.tag_count, 0);
	assert_eq!(stats.thumbnail_count, 0);
	assert!(stats.device_count >= 1, "this device is registered");
	assert!(stats.database_size > 0);

	// Thumbnails shard by the first four characters of the content ID.
	let cas_id = "abcdef0123";
	let path = library.thumbnail_path(cas_id, 256);
	assert!(path.ends_with("thumbnails/ab/cd/abcdef0123_256.webp"));
	assert_eq!(library.thumbnail_path_legacy(cas_id), path);
	assert!(library
		.thumbnail_path("ab", 128)
		.ends_with("thumbnails/ab_128.webp"));

	assert!(!library.has_thumbnail(cas_id, 256).await);
	assert!(library
		.get_best_thumbnail(cas_id, &[256, 512])
		.await?
		.is_none());
	library.save_thumbnail(cas_id, 256, b"small").await?;
	library.save_thumbnail(cas_id, 512, b"large").await?;
	assert!(library.has_all_thumbnails(cas_id, &[256, 512]).await);
	assert!(!library.has_all_thumbnails(cas_id, &[256, 1024]).await);
	assert_eq!(library.get_thumbnail(cas_id, 256).await?, b"small");
	assert_eq!(
		library.get_best_thumbnail(cas_id, &[128, 256, 512]).await?,
		Some((512, b"large".to_vec()))
	);
	assert!(library.get_thumbnail(cas_id, 1024).await.is_err());

	let stats = library.calculate_statistics_for_query().await?;
	assert_eq!(stats.thumbnail_count, 2);
	assert_eq!(stats.sidecar_count, 2);
	assert_eq!(stats.sidecar_size, 10);

	// Statistics written through the config survive a reload from disk.
	library
		.update_statistics(|stats| stats.total_files = 42)
		.await?;
	library.reload_config().await?;
	assert_eq!(library.config().await.statistics.total_files, 42);
	assert_eq!(library.get_statistics().await.total_files, 42);

	// Slugs get a numeric suffix until they are unique.
	let existing = vec!["laptop".to_string(), "laptop-2".to_string()];
	assert_eq!(Library::ensure_unique_slug("desktop", &existing), "desktop");
	assert_eq!(Library::ensure_unique_slug("laptop", &existing), "laptop-3");

	let peer = Uuid::new_v4();
	library.cache_device("peer-phone".into(), peer)?;

	core.shutdown().await?;
	Ok(())
}

#[tokio::test]
async fn statistics_count_file_instances_and_reset_empty_kinds() -> TestResult {
	let temp = TempDir::new()?;
	let core = new_core(&temp.path().join("core")).await?;
	let library = create(&core, "Counts").await?;
	let pool = library.db().conn().get_sqlite_connection_pool();
	sqlx::raw_sql("
		UPDATE content_kinds SET file_count = 7;
		INSERT INTO content_identities
		(id, uuid, content_hash, kind_id, total_size, first_seen_at, last_verified_at)
		VALUES (1, randomblob(16), 'count-fixture', 1, 3, datetime('now'), datetime('now'));
		INSERT INTO entries (uuid, name, kind, size, aggregate_size, child_count, file_count, created_at, modified_at, content_id)
		VALUES (randomblob(16), 'one', 0, 3, 0, 0, 0, datetime('now'), datetime('now'), 1),
			(randomblob(16), 'two', 0, 3, 0, 0, 0, datetime('now'), datetime('now'), 1),
			(randomblob(16), 'folder', 1, 0, 0, 0, 0, datetime('now'), datetime('now'), 1);
	").execute(pool).await?;
	library.calculate_statistics_for_query().await?;
	let counts: Vec<(i64, i64)> =
		sqlx::query_as("SELECT id, file_count FROM content_kinds WHERE file_count != 0")
			.fetch_all(pool)
			.await?;
	assert_eq!(counts, vec![(1, 2)]);
	core.shutdown().await?;
	Ok(())
}

/// Waits for the first event that `wanted` accepts.
async fn next_event<T>(
	events: &mut wing_core::infra::event::EventSubscriber,
	wanted: impl Fn(Event) -> Option<T>,
) -> T {
	tokio::time::timeout(Duration::from_secs(60), async {
		loop {
			if let Ok(event) = events.recv().await {
				if let Some(found) = wanted(event) {
					return found;
				}
			}
		}
	})
	.await
	.expect("the event never came")
}

/// Watches for longer than the first pauses between two tries to open a library.
async fn assert_stay_closed(core: &Core, libraries: &[Uuid]) {
	let end = tokio::time::Instant::now() + Duration::from_secs(4);
	while tokio::time::Instant::now() < end {
		for id in libraries {
			assert!(
				core.libraries.get_library(*id).await.is_none(),
				"a library opened by itself"
			);
		}
		tokio::time::sleep(Duration::from_millis(50)).await;
	}
}

/// The lock that this test holds stands for another process.
#[tokio::test]
async fn only_a_library_that_still_waits_opens_when_it_is_free() -> TestResult {
	let temp = TempDir::new()?;
	let core = new_core(&temp.path().join("core")).await?;
	let password = serde_json::from_value(serde_json::json!("the password"))?;
	let mut taken = Vec::new();
	for name in ["Free Later", "Closed Here", "Gone", "Protected"] {
		let library = core
			.libraries
			.create_library_with_password(
				name,
				None,
				core.context.clone(),
				(name == "Protected").then_some(&password),
			)
			.await?;
		let (id, path) = (library.id(), library.path().to_path_buf());
		drop(library);
		core.libraries.close_library(id).await?;
		taken.push((id, path.clone(), LibraryLock::acquire(&path)?));
	}
	let [free, closed, gone, protected]: [_; 4] = taken.try_into().ok().unwrap();

	let mut events = core.events.subscribe();
	assert_eq!(core.libraries.load_all(core.context.clone()).await?, 0);
	for _ in 0..4 {
		let error = next_event(&mut events, |event| match event {
			Event::LibraryLoadFailed { error_type, .. } => Some(error_type),
			_ => None,
		})
		.await;
		assert_eq!(error, "AlreadyInUse");
	}

	// The owner ends, and the user is faster than the next try.
	drop(closed.2);
	core.libraries
		.open_library(&closed.1, core.context.clone())
		.await?;
	core.libraries.close_library(closed.0).await?;
	drop(gone.2);
	std::fs::remove_dir_all(&gone.1)?;
	drop((free.2, protected.2));

	next_event(&mut events, |event| match event {
		Event::LibraryOpened { id, .. } if id == free.0 => Some(()),
		_ => None,
	})
	.await;
	assert!(core.libraries.get_library(free.0).await.is_some());
	assert_stay_closed(&core, &[closed.0, gone.0, protected.0]).await;
	assert!(!gone.1.exists());

	// Without its password the last one is only reported, like at a start, and once.
	let mut failures = Vec::new();
	while let Ok(event) = events.try_recv() {
		if let Event::LibraryLoadFailed { id, error_type, .. } = event {
			failures.push((id, error_type));
		}
	}
	assert!(failures.len() <= 1, "{failures:?}");
	core.libraries
		.open_library_with_password(&protected.1, core.context.clone(), Some(&password))
		.await?;

	core.shutdown().await?;
	assert!(core.libraries.get_open_libraries().await.is_empty());
	Ok(())
}

/// What a crash leaves in the libraries folder, as the next start finds it.
#[tokio::test]
async fn loading_removes_only_what_was_never_or_is_no_longer_a_library() -> TestResult {
	let temp = TempDir::new()?;
	let core = new_core(&temp.path().join("core")).await?;
	let good = create(&core, "Good").await?;
	let (id, path) = (good.id(), good.path().to_path_buf());
	let base = path.parent().unwrap().to_path_buf();
	drop(good);
	core.libraries.close_all().await?;
	let existing = core.libraries.count_library_directories().await;

	let leave = |name: &str, files: &[&str]| {
		let path = base.join(format!("{name}.winglibrary"));
		std::fs::create_dir(&path).unwrap();
		for file in files {
			std::fs::write(path.join(file), "something").unwrap();
		}
		path
	};
	let created = leave("Created", &[".winglibrary.creating", "library.db"]);
	let locked = leave("Locked", &[".winglibrary.lock"]);
	let deleted = leave("Deleted", &[".winglibrary.deleting", "library.db"]);
	// An empty one can be where a disk belongs that is not there.
	let empty = leave("Empty", &[]);
	// Without its config this one is damaged, and it still has everything else.
	let damaged = leave("Damaged", &["library.db", "jobs.db"]);
	assert_eq!(
		core.libraries.count_library_directories().await,
		existing + 5
	);
	// Somebody still deletes this one.
	let busy = leave("Busy", &[".winglibrary.deleting", "library.db"]);
	let owner = LibraryLock::acquire(&busy)?;

	assert_eq!(
		core.libraries.scan_for_libraries().await?.len(),
		existing,
		"half a library is shown"
	);
	assert_eq!(
		core.libraries.load_all(core.context.clone()).await?,
		existing
	);
	assert!(core.libraries.get_library(id).await.is_some());
	assert!(!created.exists() && !locked.exists() && !deleted.exists());
	assert!(empty.exists());
	assert_eq!(std::fs::read(damaged.join("jobs.db"))?, b"something");
	assert!(busy.join("library.db").exists(), "taken from its owner");
	assert_eq!(
		core.libraries.count_library_directories().await,
		existing + 3
	);

	drop(owner);
	let mut asked = 0;
	while busy.exists() {
		asked += 1;
		assert!(asked < 1200, "the rest of a deletion stays");
		tokio::time::sleep(Duration::from_millis(50)).await;
	}
	core.shutdown().await?;
	Ok(())
}

/// The only library of a computer, whose disk is not there when the daemon starts.
///
/// A new default library in its place would look like the old one without its files.
#[tokio::test]
async fn a_library_without_its_disk_is_not_replaced_and_opens_later() -> TestResult {
	let temp = TempDir::new()?;
	let data = temp.path().join("core");
	let core = new_core(&data).await?;
	let library = create(&core, "On A Disk").await?;
	let (id, path) = (library.id(), library.path().to_path_buf());
	drop(library);
	core.shutdown().await?;
	drop(core);
	let libraries = path.parent().unwrap().to_path_buf();
	let disk = temp.path().join("disk");
	std::fs::rename(&path, &disk)?;
	for entry in std::fs::read_dir(&libraries)? {
		std::fs::remove_dir_all(entry?.path())?;
	}

	for linked in [false, true] {
		if linked {
			#[cfg(unix)]
			std::os::unix::fs::symlink(temp.path().join("connected"), &path)?;
			#[cfg(not(unix))]
			continue;
		} else {
			std::fs::create_dir(&path)?;
		}
		let core = new_core(&data).await?;
		assert!(
			core.libraries.list().await.is_empty(),
			"a new library took its place"
		);
		assert_eq!(std::fs::read_dir(&libraries)?.count(), 1);
		// What a client hears, which was not there yet during the start.
		let mut events = core.events.subscribe();
		core.libraries.load_all(core.context.clone()).await?;
		let (error, error_type) = next_event(&mut events, |event| match event {
			Event::LibraryLoadFailed {
				error, error_type, ..
			} => Some((error, error_type)),
			_ => None,
		})
		.await;
		assert_eq!(error_type, "EmptyFolder");
		assert!(error.contains("disk that is not connected"), "{error}");

		// The disk comes. For a folder its files appear, for a link its target does.
		if linked {
			std::fs::rename(&disk, temp.path().join("connected"))?;
		} else {
			for entry in std::fs::read_dir(&disk)? {
				let entry = entry?;
				std::fs::rename(entry.path(), path.join(entry.file_name()))?;
			}
		}
		next_event(&mut events, |event| match event {
			Event::LibraryOpened { id: opened, .. } if opened == id => Some(()),
			_ => None,
		})
		.await;
		// Closed by the user, it is not on the list any more under any name.
		core.libraries.close_library(id).await?;
		assert_stay_closed(&core, &[id]).await;
		core.shutdown().await?;
		if !linked {
			std::fs::rename(&path, &disk)?;
		}
	}
	Ok(())
}

/// The first start of all died right after it created the folder of the default library.
#[tokio::test]
async fn an_empty_folder_of_our_own_does_not_stop_the_default_library() -> TestResult {
	let temp = TempDir::new()?;
	let data = temp.path().join("core");
	let folder = data.join("libraries").join("My Library.winglibrary");
	let notes = data.join("unfinished");
	std::fs::create_dir_all(&folder)?;
	std::fs::create_dir_all(&notes)?;
	std::fs::write(notes.join("one.json"), serde_json::to_vec(&folder)?)?;

	let core = new_core(&data).await?;
	let open = core.libraries.list().await;
	assert_eq!(open.len(), 1, "no default library");
	assert_eq!(open[0].path(), folder);
	assert_eq!(
		std::fs::read_dir(&notes)?.count(),
		0,
		"a note outlives its folder"
	);
	drop(open);
	core.shutdown().await?;
	Ok(())
}

/// The folder changes just before the library is closed. The watcher gets to it half a
/// second later and must not open the library again.
#[tokio::test]
async fn a_change_from_before_a_close_does_not_reopen_the_library() -> TestResult {
	let temp = TempDir::new()?;
	let core = new_core(&temp.path().join("core")).await?;
	let library = create(&core, "Closed").await?;
	let (id, path) = (library.id(), library.path().to_path_buf());
	drop(library);
	let away = temp.path().join("away");
	std::fs::rename(&path, &away)?;
	std::fs::rename(&away, &path)?;
	core.libraries.close_library(id).await?;
	assert_stay_closed(&core, &[id]).await;

	// One that somebody puts there still opens.
	std::fs::rename(&path, &away)?;
	let mut events = core.events.subscribe();
	std::fs::rename(&away, &path)?;
	next_event(&mut events, |event| match event {
		Event::LibraryOpened { id: opened, .. } if opened == id => Some(()),
		_ => None,
	})
	.await;
	core.shutdown().await?;
	Ok(())
}

/// Something already stands where the database goes, so the creation fails halfway.
#[tokio::test(flavor = "multi_thread")]
async fn a_creation_that_fails_leaves_no_folder() -> TestResult {
	use std::sync::atomic::{AtomicBool, Ordering};

	let temp = TempDir::new()?;
	let core = new_core(&temp.path().join("core")).await?;
	let known = core.libraries.list().await;
	let base = known[0].path().parent().unwrap().to_path_buf();
	let path = base.join("Blocked.winglibrary");
	// The other thread can be too late, and then the library is there.
	for _ in 0..50 {
		let (done, database) = (Arc::new(AtomicBool::new(false)), path.join("library.db"));
		let is_done = done.clone();
		let blocker = std::thread::spawn(move || {
			while !is_done.load(Ordering::SeqCst) && std::fs::create_dir(&database).is_err() {}
		});
		let created = create(&core, "Blocked").await;
		done.store(true, Ordering::SeqCst);
		blocker.join().unwrap();
		match created {
			Err(_) => {
				assert!(!path.exists(), "half a library stays behind");
				core.shutdown().await?;
				return Ok(());
			}
			Ok(library) => core.libraries.delete_library(library.id(), true).await?,
		}
	}
	panic!("the creation was always faster");
}

/// The statistics, the folder watcher and the readable copies end with the library,
/// whether it is closed, deleted or only taken off the list.
#[tokio::test]
async fn nothing_works_on_a_library_that_is_gone() -> TestResult {
	let temp = TempDir::new()?;
	let core = new_core(&temp.path().join("core")).await?;
	let watcher = &core.services.fs_watcher;
	let folder = temp.path().join("files");
	std::fs::create_dir(&folder)?;
	let password = serde_json::from_value(serde_json::json!("the password"))?;
	for way in ["closed", "taken off the list", "deleted"] {
		let library = core
			.libraries
			.create_library_with_password(way, None, core.context.clone(), Some(&password))
			.await?;
		let id = library.id();
		watcher
			.watch_location(LocationMeta {
				id: Uuid::new_v4(),
				library_id: id,
				root_path: folder.clone(),
				rule_toggles: RuleToggles::default(),
			})
			.await?;
		let copies = temp
			.path()
			.join("core")
			.join("cache")
			.join("protected")
			.join(id.to_string());
		std::fs::create_dir_all(copies.join("readable"))?;
		let held = Arc::downgrade(&library);
		drop(library);
		// The service hears of a new library through an event.
		let started = tokio::time::Instant::now();
		while held.strong_count() < 2 {
			assert!(
				started.elapsed() < Duration::from_secs(60),
				"nobody but the manager has the library"
			);
			tokio::time::sleep(Duration::from_millis(20)).await;
		}

		match way {
			"closed" => core.libraries.close_library(id).await?,
			way => core.libraries.delete_library(id, way == "deleted").await?,
		}
		let watched = watcher.watched_locations().await;
		assert!(
			watched.iter().all(|location| location.library_id != id),
			"{way}: its folders are still watched"
		);
		assert!(!copies.exists(), "{way}: its readable copies are left");
		let ended = tokio::time::Instant::now();
		while held.upgrade().is_some() {
			assert!(
				ended.elapsed() < Duration::from_secs(20),
				"{way}: something still works on it"
			);
			tokio::time::sleep(Duration::from_millis(20)).await;
		}
	}
	core.shutdown().await?;
	Ok(())
}

/// Somebody keeps a library on another disk and has only a link to it in the libraries
/// folder. The files on that disk are not part of what the deletion removes.
#[cfg(unix)]
#[tokio::test]
async fn deleting_a_linked_library_keeps_the_files_behind_the_link() -> TestResult {
	let temp = TempDir::new()?;
	let core = new_core(&temp.path().join("core")).await?;
	core.libraries.stop_watching().await?;
	let library = create(&core, "Linked").await?;
	let (id, link) = (library.id(), library.path().to_path_buf());
	drop(library);
	core.libraries.close_library(id).await?;
	let target = temp.path().join("other disk");
	std::fs::rename(&link, &target)?;
	std::fs::write(target.join("sidecars").join("kept"), "mine")?;
	std::os::unix::fs::symlink(&target, &link)?;
	let files = |folder: &Path| -> Vec<_> {
		let mut names: Vec<_> = std::fs::read_dir(folder)
			.unwrap()
			.map(|entry| entry.unwrap().file_name().into_string().unwrap())
			.collect();
		names.sort();
		names
	};
	let before = files(&target);

	let mut events = core.events.subscribe();
	core.libraries
		.open_library(&link, core.context.clone())
		.await?;
	core.libraries.delete_library(id, true).await?;
	let deleted_data = next_event(&mut events, |event| match event {
		Event::LibraryDeleted {
			id: deleted,
			deleted_data,
			..
		} if deleted == id => Some(deleted_data),
		_ => None,
	})
	.await;
	assert!(deleted_data);
	assert!(std::fs::symlink_metadata(&link).is_err(), "the link stays");
	assert_eq!(files(&target), before);
	assert_eq!(
		std::fs::read(target.join("sidecars").join("kept"))?,
		b"mine"
	);

	// Nothing is left for the next start, and the library opens at its own place.
	let shown = core.libraries.scan_for_libraries().await?;
	assert!(shown.iter().all(|library| library.config.id != id));
	core.libraries.load_all(core.context.clone()).await?;
	assert!(core.libraries.get_library(id).await.is_none());
	while let Ok(event) = events.try_recv() {
		assert!(
			!matches!(event, Event::LibraryLoadFailed { .. }),
			"{event:?}"
		);
	}
	let kept = target.with_extension("winglibrary");
	std::fs::rename(&target, &kept)?;
	core.libraries
		.open_library(&kept, core.context.clone())
		.await?;
	core.shutdown().await?;
	Ok(())
}

/// Somebody copies a library into the libraries folder, and its database takes a while.
#[tokio::test(flavor = "multi_thread")]
async fn a_library_opens_when_it_is_copied_completely() -> TestResult {
	let temp = TempDir::new()?;
	let core = new_core(&temp.path().join("core")).await?;
	let library = create(&core, "Copied").await?;
	let (id, path) = (library.id(), library.path().to_path_buf());
	drop(library);
	core.libraries.close_library(id).await?;
	let source = temp.path().join("source");
	std::fs::rename(&path, &source)?;

	let mut events = core.events.subscribe();
	let target = path.clone();
	let copy = std::thread::spawn(move || {
		std::fs::create_dir(&target).unwrap();
		std::fs::copy(source.join("library.json"), target.join("library.json")).unwrap();
		for name in ["library.db", "jobs.db"] {
			let bytes = std::fs::read(source.join(name)).unwrap();
			let mut file = std::fs::File::create(target.join(name)).unwrap();
			for part in bytes.chunks(bytes.len() / 10 + 1) {
				std::io::Write::write_all(&mut file, part).unwrap();
				std::thread::sleep(Duration::from_millis(300));
			}
		}
		for name in ["previews", "exports", "sidecars"] {
			std::fs::create_dir(target.join(name)).unwrap();
		}
	});
	let is_copied = next_event(&mut events, |event| match event {
		Event::LibraryOpened { id: opened, .. } if opened == id => Some(copy.is_finished()),
		Event::LibraryLoadFailed { error, .. } => panic!("opened half of it: {error}"),
		_ => None,
	})
	.await;
	assert!(is_copied, "it opened before the copy was complete");
	copy.join().unwrap();
	core.shutdown().await?;
	Ok(())
}

/// A disk has files that only root may read, and so can a copy.
///
/// Root may read them all, so there the library opens in any case.
#[cfg(unix)]
#[tokio::test]
async fn a_library_opens_without_what_nobody_may_read() -> TestResult {
	use std::os::unix::fs::PermissionsExt;

	let temp = TempDir::new()?;
	let core = new_core(&temp.path().join("core")).await?;
	let library = create(&core, "Partly Private").await?;
	let (id, path) = (library.id(), library.path().to_path_buf());
	drop(library);
	core.libraries.close_library(id).await?;
	let away = temp.path().join("away");
	std::fs::rename(&path, &away)?;
	let mode = |mode| std::fs::Permissions::from_mode(mode);
	for name in ["lost+found", "private"] {
		std::fs::create_dir(away.join(name))?;
		std::fs::set_permissions(away.join(name), mode(0o000))?;
	}

	let mut events = core.events.subscribe();
	std::fs::rename(&away, &path)?;
	next_event(&mut events, |event| match event {
		Event::LibraryOpened { id: opened, .. } if opened == id => Some(()),
		_ => None,
	})
	.await;
	core.shutdown().await?;
	for name in ["lost+found", "private"] {
		std::fs::set_permissions(path.join(name), mode(0o755))?;
	}
	Ok(())
}
