use super::*;
use std::process::{Child, Command, Stdio};
use tempfile::TempDir;

/// Longer than any age at which the lock file ever counted as abandoned.
const TWO_HOURS: Duration = Duration::from_secs(2 * 60 * 60);
const HOLDER_VARIABLE: &str = "WINGDRIVE_TEST_LOCK_HOLDER";

fn library() -> (TempDir, PathBuf, PathBuf) {
	let dir = TempDir::new().unwrap();
	let library = dir.path().join("test.winglibrary");
	std::fs::create_dir_all(&library).unwrap();
	let lock = library.join(LOCK_FILENAME);
	(dir, library, lock)
}

fn backdate(file: &File) {
	file.set_modified(std::time::SystemTime::now() - TWO_HOURS)
		.unwrap();
}

fn assert_in_use(library: &Path) {
	assert!(matches!(
		LibraryLock::acquire(library),
		Err(LibraryError::AlreadyInUse)
	));
	assert!(LibraryLock::is_locked(library));
}

struct Process(Child);

impl Process {
	fn kill(mut self) {
		self.0.kill().unwrap();
		self.0.wait().unwrap();
	}
}

impl Drop for Process {
	fn drop(&mut self) {
		let _ = self.0.kill();
		let _ = self.0.wait();
	}
}

/// Runs only in the child that `hold` starts.
#[test]
fn hold_the_lock_for_another_test() {
	if let Some(library) = std::env::var_os(HOLDER_VARIABLE) {
		let _lock = LibraryLock::acquire(Path::new(&library)).unwrap();
		std::thread::sleep(Duration::from_secs(60));
	}
}

/// Opens the library in a process of its own.
fn hold(library: &Path) -> Process {
	let child = Command::new(std::env::current_exe().unwrap())
		.args([
			"--exact",
			"library::lock::tests::hold_the_lock_for_another_test",
		])
		.env(HOLDER_VARIABLE, library)
		.stdout(Stdio::null())
		.stderr(Stdio::null())
		.spawn()
		.unwrap();
	let mut holder = Process(child);
	let deadline = Instant::now() + Duration::from_secs(30);
	while !LibraryLock::read_lock_info(library)
		.is_ok_and(|info| info.is_some_and(|info| info.process_id == holder.0.id()))
	{
		assert!(holder.0.try_wait().unwrap().is_none(), "the holder ended");
		assert!(Instant::now() < deadline, "the holder never took the lock");
		std::thread::sleep(Duration::from_millis(20));
	}
	holder
}

#[test]
fn a_library_opens_once_and_leaves_no_file() {
	let (_dir, library, path) = library();
	assert!(!LibraryLock::is_locked(&library));
	assert!(LibraryLock::read_lock_info(&library).unwrap().is_none());

	let mut lock = LibraryLock::acquire(&library).unwrap();
	assert_in_use(&library);
	// Waiting for a library that this process has open would only delay the answer.
	let asked = Instant::now();
	assert!(LibraryLock::acquire(&library).is_err());
	assert!(asked.elapsed() < PATIENCE);
	backdate(lock.file.as_ref().unwrap());
	assert_in_use(&library);
	let info = LibraryLock::read_lock_info(&library).unwrap().unwrap();
	assert!(info.is_of_this_run() && info.os_lock);

	lock.release();
	assert!(!path.exists());
	assert!(!LibraryLock::is_locked(&library));
	// The first lock goes out of scope while someone else has the library.
	let next = LibraryLock::acquire(&library).unwrap();
	drop(lock);
	assert!(path.exists());
	assert_in_use(&library);
	drop(next);
	assert!(!path.exists());
}

#[test]
fn only_the_end_of_the_other_process_frees_its_library() {
	let (_dir, library, _path) = library();
	let holder = hold(&library);
	assert_in_use(&library);
	let owner = LibraryLock::read_lock_info(&library).unwrap().unwrap();
	assert_eq!(owner.process_id, holder.0.id());

	holder.kill();
	let _lock = LibraryLock::acquire(&library).unwrap();
	let owner = LibraryLock::read_lock_info(&library).unwrap().unwrap();
	assert_eq!(owner.process_id, std::process::id());
}

/// The file outlives a crash. Nothing in it may keep the library closed.
#[test]
fn a_file_without_an_owner_does_not_keep_the_library_closed() {
	let live = Process(
		Command::new(if cfg!(windows) { "ping" } else { "sleep" })
			.args(if cfg!(windows) {
				&["-n", "60", "127.0.0.1"][..]
			} else {
				&["60"]
			})
			.stdout(Stdio::null())
			.spawn()
			.unwrap(),
	);
	let left_by = |process_id, instance_id, os_lock| {
		serde_json::to_string(&LockInfo {
			process_id,
			instance_id,
			..LockInfo::of_this_run(os_lock)
		})
		.unwrap()
	};
	let earlier_run = Some(Uuid::new_v4());
	// As a version from before the kernel lock wrote it, without the new fields.
	let mut oldest: serde_json::Value =
		serde_json::from_str(&left_by(live.0.id(), None, false)).unwrap();
	oldest.as_object_mut().unwrap().remove("os_lock");
	oldest.as_object_mut().unwrap().remove("instance_id");

	for (case, contents) in [
		// Another program has the PID of the owner now.
		("reused PID", left_by(live.0.id(), earlier_run, true)),
		(
			"reused PID, older version",
			left_by(live.0.id(), earlier_run, false),
		),
		("reused PID, oldest version", oldest.to_string()),
		(
			"dead PID, older version",
			left_by(u32::MAX - 1, None, false),
		),
		// The first process of the system. Without root, its open files are private.
		("PID of another user", left_by(1, None, false)),
		// A container starts its server with the same PID every time.
		("our PID", left_by(std::process::id(), earlier_run, true)),
		(
			"our PID, older version",
			left_by(std::process::id(), earlier_run, false),
		),
		(
			"our PID, oldest version",
			left_by(std::process::id(), None, false),
		),
		// A full disk or a power cut.
		("empty", String::new()),
		("damaged", "{ \"device_id\":".to_string()),
	] {
		let (_dir, library, path) = library();
		std::fs::write(&path, contents).unwrap();
		assert!(!LibraryLock::is_locked(&library), "{case}");
		let _lock = LibraryLock::acquire(&library).unwrap_or_else(|e| panic!("{case}: {e}"));
		let info = LibraryLock::read_lock_info(&library).unwrap().unwrap();
		assert!(info.is_of_this_run(), "{case}");
	}
}

#[test]
fn a_failure_names_the_file() {
	let dir = TempDir::new().unwrap();
	let Err(error) = LibraryLock::acquire(&dir.path().join("gone.winglibrary")) else {
		panic!("locked a folder that does not exist");
	};
	assert!(error.to_string().contains(LOCK_FILENAME), "{error}");
}

/// Older versions keep the file open for writing, without any lock on it.
#[cfg(windows)]
#[test]
fn an_older_version_that_still_runs_keeps_its_library() {
	let (_dir, library, path) = library();
	let older = File::create(&path).unwrap();
	LockInfo::of_this_run(false).write(&older).unwrap();
	backdate(&older);
	assert_in_use(&library);
	drop(older);
	LibraryLock::acquire(&library).unwrap();
}

/// An older version deletes a file that is an hour old and takes the library.
#[cfg(windows)]
#[test]
fn nobody_can_delete_the_file_of_a_library_in_use() {
	let (_dir, library, path) = library();
	let _lock = LibraryLock::acquire(&library).unwrap();
	assert!(std::fs::remove_file(&path).is_err());
	assert!(File::options().write(true).open(&path).is_err());
}

#[cfg(unix)]
mod unix {
	use super::*;
	use std::fs::TryLockError;

	fn without_locks(path: &Path, last: bool) -> io::Result<Option<File>> {
		platform::attempt_with(path, last, |_| {
			Err(TryLockError::Error(io::Error::from_raw_os_error(
				libc::ENOLCK,
			)))
		})
	}

	/// Older versions keep the file open without any lock on it.
	#[cfg(any(target_os = "linux", target_os = "android"))]
	#[test]
	fn an_older_version_that_still_runs_keeps_its_library() {
		let (_dir, library, path) = library();
		let older = Process(
			Command::new("sh")
				.args(["-c", "exec 9>>\"$0\"; exec sleep 60"])
				.arg(&path)
				.spawn()
				.unwrap(),
		);
		let info = LockInfo {
			process_id: older.0.id(),
			instance_id: None,
			..LockInfo::of_this_run(false)
		};
		let deadline = Instant::now() + Duration::from_secs(30);
		while !path.exists() {
			assert!(
				Instant::now() < deadline,
				"the process never opened the file"
			);
			std::thread::sleep(Duration::from_millis(20));
		}
		let file = File::options().write(true).open(&path).unwrap();
		info.write(&file).unwrap();
		backdate(&file);
		drop(file);

		assert_in_use(&library);
		assert!(matches!(
			LibraryLock::acquire_with(&library, without_locks),
			Err(LibraryError::AlreadyInUse)
		));
		older.kill();
		LibraryLock::acquire(&library).unwrap();
	}

	#[cfg(any(target_os = "linux", target_os = "android"))]
	#[test]
	fn the_process_of_another_user_counts_by_its_name() {
		for (stat, holds) in [
			("4242 (wing-daemon) S 1 4242", true),
			("4242 (WingDrive) R 1 4242", true),
			("4242 (wing) odd) S 1 4242", true),
			("4242 (wing-daemon) Z 1 4242", false),
			("4242 (wing-daemon) X 1 4242", false),
			("4242 (kworker/0:1) I 2 0", false),
			("", false),
		] {
			assert_eq!(platform::is_live_wingdrive(stat), holds, "{stat}");
		}
	}

	/// Without kernel locks the file alone keeps others out, at any age.
	#[test]
	fn a_filesystem_without_locks_still_opens_a_library_once() {
		let (_dir, library, path) = library();
		let lock = LibraryLock::acquire_with(&library, without_locks).unwrap();
		let info = LibraryLock::read_lock_info(&library).unwrap().unwrap();
		assert!(info.is_of_this_run() && !info.os_lock);
		backdate(lock.file.as_ref().unwrap());
		assert!(matches!(
			LibraryLock::acquire_with(&library, without_locks),
			Err(LibraryError::AlreadyInUse)
		));
		assert!(LibraryLock::is_locked(&library));
		drop(lock);
		assert!(!path.exists());

		// What a crash leaves behind.
		for contents in ["".to_string(), {
			let crashed = LockInfo {
				process_id: u32::MAX - 1,
				device_id: Uuid::new_v4(),
				..LockInfo::of_this_run(false)
			};
			serde_json::to_string(&crashed).unwrap()
		}] {
			std::fs::write(&path, contents).unwrap();
			LibraryLock::acquire_with(&library, without_locks).unwrap();
		}
	}

	/// The owner has a kernel lock that this process cannot test, as over another
	/// mount of the same share.
	#[test]
	fn an_owner_whose_lock_cannot_be_tested_keeps_its_library() {
		let (_dir, library, path) = library();
		let owner = hold(&library);
		let info = LibraryLock::read_lock_info(&library).unwrap().unwrap();
		assert!(info.os_lock);
		assert!(matches!(
			LibraryLock::acquire_with(&library, without_locks),
			Err(LibraryError::AlreadyInUse)
		));
		assert!(path.exists(), "the file of a live owner was removed");
		assert_in_use(&library);

		// Its end frees the library here too.
		owner.kill();
		LibraryLock::acquire_with(&library, without_locks).unwrap();
	}

	#[test]
	fn another_failure_of_the_lock_is_an_error() {
		let (_dir, library, _path) = library();
		let refused = |code: i32| {
			LibraryLock::acquire_with(&library, move |path, last| {
				platform::attempt_with(path, last, |_| {
					Err(TryLockError::Error(io::Error::from_raw_os_error(code)))
				})
			})
		};
		assert!(matches!(refused(libc::EIO), Err(LibraryError::IoError(_))));
		// How Linux reports a lock that another client of an SMB server has.
		assert!(matches!(
			refused(libc::EACCES),
			Err(LibraryError::AlreadyInUse)
		));
	}

	/// Someone deletes the file of a library in use and opens the library.
	#[test]
	fn a_lock_on_a_file_that_was_replaced_is_worth_nothing() {
		let (_dir, library, path) = library();
		let first = LibraryLock::acquire(&library).unwrap();
		std::fs::remove_file(&path).unwrap();
		let second = LibraryLock::acquire(&library).unwrap();
		drop(first);
		assert!(
			path.exists(),
			"the first owner removed the file of the second"
		);
		assert_in_use(&library);
		drop(second);

		// The owner removes the file between the moment we open it and lock it.
		std::fs::write(&path, "").unwrap();
		let late = platform::attempt_with(&path, false, |file| {
			std::fs::remove_file(&path).unwrap();
			file.try_lock()
		});
		assert!(late.unwrap().is_none());
		LibraryLock::acquire(&library).unwrap();
	}

	/// A server that ran as root left the file, and now runs as somebody else.
	#[test]
	fn a_file_that_only_allows_reading_is_replaced() {
		use std::os::unix::fs::PermissionsExt;
		let (_dir, library, path) = library();
		std::fs::write(&path, "").unwrap();
		std::fs::set_permissions(&path, PermissionsExt::from_mode(0o444)).unwrap();
		let _lock = LibraryLock::acquire(&library).unwrap();
		let info = LibraryLock::read_lock_info(&library).unwrap().unwrap();
		assert!(info.is_of_this_run() && info.os_lock);
	}
}
