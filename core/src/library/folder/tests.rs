use super::*;
use crate::library::{config::LibraryStatistics, LibrarySettings, LIBRARY_CONFIG_VERSION};
use std::sync::atomic::{AtomicBool, Ordering};
use tempfile::TempDir;
use uuid::Uuid;

fn config(name: &str) -> LibraryConfig {
	LibraryConfig {
		version: LIBRARY_CONFIG_VERSION,
		id: Uuid::new_v4(),
		name: name.to_string(),
		description: None,
		created_at: crate::timestamp::Timestamp::now(),
		updated_at: crate::timestamp::Timestamp::now(),
		settings: LibrarySettings::default(),
		statistics: LibraryStatistics::default(),
	}
}

/// A folder with these files, as a crash or a user would leave it.
fn folder_with(files: &[&str]) -> (TempDir, PathBuf) {
	let dir = TempDir::new().unwrap();
	let path = dir.path().join("Left.winglibrary");
	fs::create_dir(&path).unwrap();
	for file in files {
		let file = path.join(file);
		fs::create_dir_all(file.parent().unwrap()).unwrap();
		fs::write(file, "something").unwrap();
	}
	(dir, path)
}

fn names(path: &Path) -> Vec<String> {
	let mut names: Vec<_> = fs::read_dir(path)
		.unwrap()
		.map(|entry| entry.unwrap().file_name().into_string().unwrap())
		.collect();
	names.sort();
	names
}

#[tokio::test]
async fn a_folder_is_a_library_only_with_its_config() {
	for (files, expected) in [
		(&[][..], State::Empty),
		(&[LOCK_FILENAME], State::Unfinished),
		(&[LOCK_FILENAME, CREATING], State::Unfinished),
		(&[CREATING, "library.db"], State::Unfinished),
		(&[LOCK_FILENAME, DELETING, "library.db"], State::Unfinished),
		(&[CONFIG_FILENAME, "library.db"], State::Library),
		// Somebody put the files of a library back.
		(&[CONFIG_FILENAME, DELETING], State::Library),
		// Damaged, and for its owner to repair.
		(&["library.db"], State::Library),
		(&[LOCK_FILENAME, "library.db"], State::Library),
		// The root folder of an ext4 disk.
		(&["lost+found/x"], State::Empty),
	] {
		let (_dir, path) = folder_with(files);
		assert_eq!(state(&path).await.unwrap(), expected, "{files:?}");
	}
	let (_dir, path) = folder_with(&[]);
	assert_eq!(state(&path.join("gone")).await.unwrap(), State::Nothing);
	// A link to a disk that is not there.
	#[cfg(unix)]
	{
		let link = path.join("Away.winglibrary");
		std::os::unix::fs::symlink("/nowhere/library", &link).unwrap();
		assert_eq!(state(&link).await.unwrap(), State::Empty);
		// A disk that is there. Every Linux has one that is empty for this process.
		assert!(!is_mounted(&path));
		#[cfg(target_os = "linux")]
		{
			assert!(is_mounted(Path::new("/proc")));
			// What counts is where a link leads to, not the disk that the link is on.
			let other_disk = tempfile::tempdir_in("/dev/shm").unwrap();
			let link = |name: &str, target: &Path| {
				let link = other_disk.path().join(name);
				std::os::unix::fs::symlink(target, &link).unwrap();
				link
			};
			let (_dir, unmounted) = folder_with(&[]);
			let away = link("Away.winglibrary", &unmounted);
			assert_eq!(state(&away).await.unwrap(), State::Empty);
			assert!(is_mounted(&link("There.winglibrary", Path::new("/proc"))));
		}
	}
}

#[tokio::test]
async fn a_new_library_is_locked_before_it_has_a_file_and_whole_when_it_appears() {
	let dir = TempDir::new().unwrap();
	let (path, lock) = create(dir.path(), "Taxes", dir.path()).await.unwrap();
	assert_eq!(path, dir.path().join("Taxes.winglibrary"));
	assert!(LibraryLock::is_locked(&path));
	assert_eq!(state(&path).await.unwrap(), State::Unfinished);

	fs::write(path.join("library.db"), "rows").unwrap();
	assert_eq!(state(&path).await.unwrap(), State::Unfinished);
	let config = config("Taxes");
	publish(&path, &config).await.unwrap();
	assert_eq!(state(&path).await.unwrap(), State::Library);
	assert_eq!(
		names(&path),
		[LOCK_FILENAME, "library.db", CONFIG_FILENAME],
		"a marker or a temporary file is left"
	);
	let saved = LibraryConfig::load(&path.join(CONFIG_FILENAME))
		.await
		.unwrap();
	assert_eq!(saved.id, config.id);
	assert!(LibraryLock::is_locked(&path));
	drop(lock);
	assert!(!LibraryLock::is_locked(&path));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn creators_with_the_same_name_never_share_a_folder() {
	let dir = TempDir::new().unwrap();
	let base = dir.path().to_path_buf();
	let creators: Vec<_> = (0..8)
		.map(|_| {
			let base = base.clone();
			tokio::spawn(async move { create(&base, "Same", &base).await.unwrap() })
		})
		.collect();
	let mut created = Vec::new();
	for creator in creators {
		created.push(creator.await.unwrap());
	}
	let mut paths: Vec<_> = created.iter().map(|(path, _)| path.clone()).collect();
	paths.sort();
	paths.dedup();
	assert_eq!(paths.len(), 8);
	assert!(paths.contains(&base.join("Same.winglibrary")));
	assert!(created.iter().all(|(path, _)| LibraryLock::is_locked(path)));
}

/// What a second daemon sees while the first one deletes: never a library, and never a
/// file without the lock.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_lock_stays_until_the_last_file_of_a_deleted_library_is_gone() {
	let dir = TempDir::new().unwrap();
	let (path, lock) = create(dir.path(), "Large", dir.path()).await.unwrap();
	for folder in 0..20 {
		let folder = path.join("sidecars").join(folder.to_string());
		fs::create_dir_all(&folder).unwrap();
		for file in 0..100 {
			fs::write(folder.join(file.to_string()), "x").unwrap();
		}
	}
	publish(&path, &config("Large")).await.unwrap();

	let done = AtomicBool::new(false);
	let observed = std::thread::scope(|scope| {
		let watcher = scope.spawn(|| {
			let mut observed = 0;
			while !done.load(Ordering::SeqCst) {
				let is_locked = LibraryLock::is_locked(&path);
				// Later than the question about the lock, so a file here was there then.
				let files = leftovers(&path).unwrap_or_default();
				if !files.is_empty() {
					assert!(is_locked, "{files:?} without a lock");
				}
				observed += usize::from(path.join(DELETING).exists());
			}
			observed
		});
		tokio::task::block_in_place(|| {
			tokio::runtime::Handle::current().block_on(async {
				let deleted = delete(&path, lock).await;
				done.store(true, Ordering::SeqCst);
				deleted.unwrap();
			})
		});
		watcher.join().unwrap()
	});
	assert!(observed > 0, "nobody looked during the deletion");
	assert!(!path.exists());
}

/// A task that ends a moment later can still write a log or a thumbnail.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_late_file_does_not_stop_a_deletion() {
	let dir = TempDir::new().unwrap();
	let (path, lock) = create(dir.path(), "Busy", dir.path()).await.unwrap();
	publish(&path, &config("Busy")).await.unwrap();
	let late = path.join("logs");
	// Without a pause, so that some come after the folder was empty and before it is gone.
	let writer = std::thread::spawn(move || {
		let started = Instant::now();
		while started.elapsed() < PATIENCE / 5 {
			let _ = fs::create_dir(&late);
			let _ = fs::write(late.join("job.log"), "late");
		}
	});
	delete(&path, lock).await.unwrap();
	writer.join().unwrap();
	assert!(!path.exists());
}

#[tokio::test]
async fn a_library_without_a_config_can_be_deleted() {
	let (_dir, path) = folder_with(&["library.db"]);
	let lock = lock(&path).await.unwrap();
	delete(&path, lock).await.unwrap();
	assert!(!path.exists());
}

#[tokio::test]
async fn what_a_crash_leaves_is_removed() {
	for files in [
		&[LOCK_FILENAME][..],
		&[CREATING],
		&[LOCK_FILENAME, CREATING, "library.db", "previews/x"],
		// The crash came while the config was written over the marker.
		&[CREATING, ".winglibrary.json.1.tmp", "library.db"],
		&[LOCK_FILENAME, DELETING, "library.db", "sidecars/a/b"],
		&[DELETING],
	] {
		let (_dir, path) = folder_with(files);
		let lock = lock(&path).await.unwrap();
		assert_eq!(state(&path).await.unwrap(), State::Unfinished, "{files:?}");
		remove_leftover(&path, lock).await.unwrap();
		assert!(!path.exists(), "{files:?}");
	}
}

/// The listing said "unfinished" from a cache, and the server has a finished library.
#[tokio::test]
async fn a_leftover_that_became_a_library_stays() {
	let (_dir, path) = folder_with(&[CONFIG_FILENAME, "library.db"]);
	let before = names(&path);
	let lock = lock(&path).await.unwrap();
	remove_leftover(&path, lock).await.unwrap_err();
	assert_eq!(names(&path), before);
}

#[tokio::test]
async fn a_restored_library_appears_whole_in_its_locked_folder() {
	let dir = TempDir::new().unwrap();
	let (path, _lock) = create(dir.path(), "Back", dir.path()).await.unwrap();
	config("Back").save(&path.join("restored")).await.unwrap();
	fs::write(path.join("library.db"), "rows").unwrap();
	assert_eq!(state(&path).await.unwrap(), State::Unfinished);
	publish_file(&path, "restored").await.unwrap();
	assert_eq!(names(&path), [LOCK_FILENAME, "library.db", CONFIG_FILENAME]);
	assert!(LibraryLock::is_locked(&path));

	// Without a config it is no library, and the folder stays a leftover.
	let (path, _lock) = create(dir.path(), "Nothing", dir.path()).await.unwrap();
	publish_file(&path, "restored").await.unwrap_err();
	assert_eq!(state(&path).await.unwrap(), State::Unfinished);
}

/// A folder on another disk, and the link to it in the libraries folder.
fn linked(files: &[&str]) -> (TempDir, PathBuf, PathBuf) {
	let (dir, target) = folder_with(files);
	let link = dir.path().join("Linked.winglibrary");
	#[cfg(unix)]
	std::os::unix::fs::symlink(&target, &link).unwrap();
	// Unlike a symbolic link, it needs no special right.
	#[cfg(windows)]
	assert!(std::process::Command::new("cmd")
		.args(["/C", "mklink", "/J"])
		.args([&link, &target])
		.stdout(std::process::Stdio::null())
		.status()
		.unwrap()
		.success());
	(dir, link, target)
}

/// With and without a separator at the end, which makes the link its target.
fn spellings(link: &Path) -> [PathBuf; 2] {
	[link.to_path_buf(), link.join("")]
}

#[tokio::test]
async fn deleting_a_linked_library_removes_only_the_link() {
	for spelling in 0..2 {
		let (_dir, link, target) = linked(&[CONFIG_FILENAME, "library.db", "sidecars/a/b"]);
		let before = names(&target);
		let path = &spellings(&link)[spelling];
		let lock = lock(path).await.unwrap();
		assert!(LibraryLock::is_locked(&target));
		delete(path, lock).await.unwrap();
		assert!(fs::symlink_metadata(&link).is_err(), "the link is left");
		assert_eq!(names(&target), before, "{path:?}");
		assert!(target.join("sidecars").join("a").join("b").exists());
		assert!(!LibraryLock::is_locked(&target));
	}
}

/// Whose leftover it is behind the link, and what else is there, this process cannot know.
#[tokio::test]
async fn a_leftover_behind_a_link_stays() {
	for files in [
		&[LOCK_FILENAME][..],
		&[CREATING, "library.db"],
		&[DELETING, "library.db", "sidecars/a"],
	] {
		for spelling in 0..2 {
			let (_dir, link, target) = linked(files);
			let mut before = names(&target);
			before.retain(|name| name != LOCK_FILENAME);
			let path = &spellings(&link)[spelling];
			let lock = lock(path).await.unwrap();
			assert_eq!(state(path).await.unwrap(), State::Unfinished);
			remove_leftover(path, lock).await.unwrap();
			assert!(fs::symlink_metadata(&link).is_err(), "the link is left");
			assert_eq!(names(&target), before, "{files:?}");
		}
	}
}

/// The kernel refuses to remove the folder where a disk is mounted, as this closure does.
#[tokio::test]
async fn a_library_on_a_mount_point_leaves_an_empty_folder() {
	let (_dir, path) = folder_with(&[DELETING, "library.db", "sidecars/a", "lost+found/x"]);
	let held = lock(&path).await.unwrap();
	remove_with(&path, held, |_| Err(io::ErrorKind::ResourceBusy.into())).unwrap();
	assert_eq!(names(&path), ["lost+found"]);
	assert_eq!(state(&path).await.unwrap(), State::Empty);

	// Any other refusal is an error, and the next start tries again.
	let (_dir, path) = folder_with(&[DELETING, "library.db"]);
	let held = lock(&path).await.unwrap();
	remove_with(&path, held, |_| Err(io::ErrorKind::PermissionDenied.into())).unwrap_err();
	assert_eq!(state(&path).await.unwrap(), State::Unfinished);
}

#[tokio::test]
async fn a_copy_that_goes_on_changes_the_contents() {
	let (_dir, path) = folder_with(&[CONFIG_FILENAME, "sidecars/a/b"]);
	let mut before = contents(&path).await.unwrap();
	assert_eq!(contents(&path).await.unwrap(), before);
	// Another daemon asks for the lock.
	fs::write(path.join(LOCK_FILENAME), "").unwrap();
	assert_eq!(contents(&path).await.unwrap(), before);

	let deep = path.join("sidecars").join("a");
	let steps: [&dyn Fn(); 4] = [
		&|| fs::write(deep.join("c"), "").unwrap(),
		&|| fs::write(deep.join("c"), "more").unwrap(),
		&|| fs::create_dir(deep.join("d")).unwrap(),
		// The same size, as when a tool sets the size first and then writes.
		&|| {
			let file = fs::File::options()
				.write(true)
				.open(deep.join("c"))
				.unwrap();
			file.set_modified(SystemTime::now() + Duration::from_secs(60))
				.unwrap();
		},
	];
	for step in steps {
		step();
		let after = contents(&path).await.unwrap();
		assert_ne!(after, before);
		before = after;
	}
}

/// Root reads both, so there this only shows that the rest counts.
#[tokio::test]
async fn what_nobody_may_read_does_not_hide_the_rest() {
	let (_dir, path) = folder_with(&[CONFIG_FILENAME, "logs/a", "lost+found/x", "private/x"]);
	let before = contents(&path).await.unwrap();
	assert_eq!(before.unreadable, None);
	fs::write(path.join("lost+found").join("y"), "found").unwrap();
	assert_eq!(contents(&path).await.unwrap(), before, "lost+found counts");

	#[cfg(unix)]
	{
		use std::os::unix::fs::PermissionsExt;

		let private = path.join("private");
		let allow = |mode| fs::set_permissions(&private, fs::Permissions::from_mode(mode)).unwrap();
		allow(0o000);
		let is_refused = fs::read_dir(&private).is_err();
		let before = contents(&path).await.unwrap();
		fs::write(path.join("logs").join("a"), "something more").unwrap();
		let after = contents(&path).await.unwrap();
		allow(0o755);
		assert_ne!(before, after, "the rest does not count");
		let refused = is_refused.then_some((private, io::ErrorKind::PermissionDenied));
		assert_eq!(after.unreadable, refused);
	}

	let gone = contents(&path.join("gone")).await.unwrap_err();
	assert_eq!(gone.kind(), io::ErrorKind::NotFound);
}

#[tokio::test]
async fn only_a_link_to_nowhere_goes_without_a_lock() {
	for spelling in 0..2 {
		let (_dir, link, target) = linked(&[CONFIG_FILENAME]);
		let path = &spellings(&link)[spelling];
		assert!(!remove_dangling_link(path).await.unwrap());
		assert!(!remove_dangling_link(&target).await.unwrap());
		assert!(link.exists() && target.exists());

		let away = target.with_file_name("Away");
		fs::rename(&target, &away).unwrap();
		assert!(remove_dangling_link(path).await.unwrap(), "{path:?}");
		assert!(fs::symlink_metadata(&link).is_err(), "the link is left");
		assert_eq!(names(&away), [CONFIG_FILENAME]);
	}
}
