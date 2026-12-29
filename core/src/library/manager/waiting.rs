//! # Libraries that another process has
//!
//! A library that another daemon has open, or is still creating, opens here once that
//! daemon lets go of it. Nothing tells the others that a lock became free, so one task
//! asks again, with a pause that grows to half a minute. The log says once that the
//! library is in use, and not at every try.
//!
//! A folder that appears while the daemon runs goes the same way, because somebody may
//! still be copying the library there. It opens when nothing in it changed for two
//! seconds.
//!
//! An empty folder waits as well, because it can be where a disk belongs that is not there.
//!
//! Only `load_all` and the watcher of the libraries folder put a library on the list.
//! They open libraries nobody asked for by hand. Whoever opens a library takes it off the
//! list while it has the lock, and the task gives up when it gets the lock and the library
//! is not on the list anymore. It can therefore not reopen one that was opened and closed
//! here meanwhile.

use super::*;

use std::io::ErrorKind;
use tokio::{sync::Notify, task::JoinHandle, time::Instant};
use tokio_util::sync::CancellationToken;

/// Short, because a restarted container starts while the old one still stops.
const FIRST_PAUSE: Duration = Duration::from_secs(1);
const LONGEST_PAUSE: Duration = Duration::from_secs(30);
/// Between two looks at a folder that appeared. Longer than a slow disk stops in a copy.
const COPY_PAUSE: Duration = Duration::from_secs(2);

struct Wait {
	/// As the libraries folder spells it, which is what clients see.
	path: PathBuf,
	pause: Duration,
	next_try: Instant,
	/// What was in a folder that appeared, when somebody last looked.
	arriving: Option<folder::Contents>,
	/// The log already says why it does not open.
	is_reported: bool,
}

#[derive(Default)]
pub(super) struct Waiting {
	libraries: Mutex<HashMap<PathBuf, Wait>>,
	added: Notify,
	task: tokio::sync::Mutex<Option<(CancellationToken, JoinHandle<()>)>>,
}

/// The same for every spelling of a path, such as one through a symbolic link.
pub(super) async fn key(path: &Path) -> PathBuf {
	match tokio::fs::canonicalize(path).await {
		Ok(path) => path,
		Err(_) => creation_key(path).await,
	}
}

impl Waiting {
	fn list(&self) -> std::sync::MutexGuard<'_, HashMap<PathBuf, Wait>> {
		self.libraries.lock().expect("waiting list poisoned")
	}

	pub(super) fn add(&self, key: PathBuf, path: &Path) {
		self.list().entry(key).or_insert_with(|| Wait {
			path: path.to_path_buf(),
			pause: FIRST_PAUSE,
			next_try: Instant::now() + FIRST_PAUSE,
			arriving: None,
			is_reported: false,
		});
		self.added.notify_one();
	}

	/// Adds a library that appeared in the folder. The task looks at what is in it, which can
	/// take a while, so the caller does not wait for that.
	pub(super) fn add_arriving(&self, key: PathBuf, path: &Path) {
		self.list().insert(
			key,
			Wait {
				path: path.to_path_buf(),
				pause: FIRST_PAUSE,
				next_try: Instant::now() + COPY_PAUSE,
				arriving: Some(Default::default()),
				is_reported: false,
			},
		);
		self.added.notify_one();
	}

	fn arriving(&self, key: &Path) -> Option<folder::Contents> {
		self.list().get(key)?.arriving.clone()
	}

	/// Looks at a library that appeared once more after a pause, if it is still on the list.
	/// Somebody may have opened it here since, and closed it again.
	fn changed_again(&self, key: &Path, contents: folder::Contents) {
		if let Some(wait) = self.list().get_mut(key) {
			wait.pause = FIRST_PAUSE;
			wait.next_try = Instant::now() + COPY_PAUSE;
			wait.arriving = Some(contents);
		}
	}

	/// Whether nobody asked this about the library before, since it is on the list.
	fn is_first_report(&self, key: &Path) -> bool {
		self.list()
			.get_mut(key)
			.is_some_and(|wait| !std::mem::replace(&mut wait.is_reported, true))
	}

	/// Whether the library was on the list.
	pub(super) fn remove(&self, key: &Path) -> bool {
		self.list().remove(key).is_some()
	}

	/// Takes a library that opens off the list. While its disk was not there, a link had
	/// itself as the key and not its target.
	pub(super) fn forget(&self, key: &Path, path: &Path) {
		self.list()
			.retain(|listed, wait| listed != key && wait.path != path);
	}

	pub(super) fn contains(&self, key: &Path) -> bool {
		self.list().contains_key(key)
	}

	async fn next_try(&self) {
		let next = self.list().values().map(|wait| wait.next_try).min();
		match next {
			Some(next) => tokio::time::sleep_until(next).await,
			None => std::future::pending().await,
		}
	}

	/// The libraries whose pause is over with their keys, the oldest first. Their next
	/// pause is twice as long.
	fn due(&self) -> Vec<(PathBuf, PathBuf)> {
		let now = Instant::now();
		let mut list = self.list();
		let mut due: Vec<_> = list
			.iter_mut()
			.filter(|(_, wait)| wait.next_try <= now)
			.collect();
		due.sort_by_key(|(_, wait)| wait.next_try);
		due.into_iter()
			.map(|(key, wait)| {
				wait.pause = (wait.pause * 2).min(LONGEST_PAUSE);
				wait.next_try = now + wait.pause;
				(key.clone(), wait.path.clone())
			})
			.collect()
	}
}

impl LibraryManager {
	/// Starts to open the libraries that other processes let go of.
	///
	/// Runs until `stop_watching`.
	pub async fn open_when_free(&self, context: &Arc<CoreContext>) {
		let mut task = self.waiting.task.lock().await;
		if task.is_some() {
			return;
		}
		let stop = CancellationToken::new();
		let (stopped, waiting) = (stop.clone(), self.waiting.clone());
		// Weak, so that a core nobody stopped can still go away.
		let context = Arc::downgrade(context);
		let running = tokio::spawn(async move {
			loop {
				tokio::select! {
					_ = stopped.cancelled() => return,
					_ = waiting.added.notified() => continue,
					_ = waiting.next_try() => {}
				}
				for (key, path) in waiting.due() {
					let Some(context) = context.upgrade() else {
						return;
					};
					let manager = context.libraries().await;
					// A server that does not answer must not hold up the end of the daemon.
					// A library that already opens is waited for, and then closed.
					let lock = tokio::select! {
						_ = stopped.cancelled() => return,
						lock = manager.lock_waiting(&key, &path) => lock,
					};
					if let Some(lock) = lock {
						manager.open_waiting(&key, &path, lock, &context).await;
					}
				}
			}
		});
		*task = Some((stop, running));
	}

	pub(super) async fn stop_waiting(&self) {
		let Some((stop, running)) = self.waiting.task.lock().await.take() else {
			return;
		};
		stop.cancel();
		if let Err(e) = running.await {
			warn!("Waiting for libraries ended abnormally: {}", e);
		}
	}

	/// Puts a library on the list, and opens it at once if nobody has it.
	pub(super) async fn open_or_wait(&self, path: &Path, context: &Arc<CoreContext>) {
		let key = key(path).await;
		self.waiting.add(key.clone(), path);
		if let Some(lock) = self.lock_waiting(&key, path).await {
			self.open_waiting(&key, path, lock, context).await;
		}
	}

	/// `key` is the one of the list. A link that is gone has another one by now.
	async fn lock_waiting(&self, key: &Path, path: &Path) -> Option<LibraryLock> {
		match folder::state(path).await {
			Ok(State::Nothing) => {
				debug!("{:?} is no library anymore", path);
				self.waiting.remove(key);
				return None;
			}
			// Its disk can come at any time, and no event says so. A look reads one folder, so
			// it can go on for ever.
			Ok(State::Empty) => {
				debug!("{:?} is still empty", path);
				return None;
			}
			Ok(State::Unfinished | State::Library) => {}
			Err(e) => {
				self.cannot_open(key, path, e.into()).await;
				return None;
			}
		}
		if self.is_arriving(key, path).await {
			debug!("{:?} may still be copied there", path);
			return None;
		}
		let library = path.to_path_buf();
		let lock = tokio::task::spawn_blocking(move || LibraryLock::acquire_if_free(&library))
			.await
			.map_err(|e| LibraryError::Other(e.to_string()))
			.flatten();
		match lock {
			Ok(Some(lock)) => Some(lock),
			Ok(None) => {
				debug!("{:?} is still in use", path);
				None
			}
			Err(e) => {
				self.cannot_open(key, path, e).await;
				None
			}
		}
	}

	/// Says once in the log why a library does not open.
	///
	/// A server that does not answer can do so later. But no pause gives this user the right
	/// to a file, so that library leaves the list, and the clients hear of it.
	async fn cannot_open(&self, key: &Path, path: &Path, error: LibraryError) {
		let is_final = matches!(&error, LibraryError::IoError(e)
			if matches!(e.kind(), ErrorKind::PermissionDenied | ErrorKind::ReadOnlyFilesystem));
		if is_final {
			self.waiting.remove(key);
			self.report_load_failure(path, &error).await;
		} else if self.waiting.is_first_report(key) {
			warn!("Cannot open {:?} yet, trying again: {}", path, error);
		} else {
			debug!("Cannot open {:?} yet: {}", path, error);
		}
	}

	/// Whether a library that appeared changed since the last look.
	async fn is_arriving(&self, key: &Path, path: &Path) -> bool {
		let Some(before) = self.waiting.arriving(key) else {
			return false;
		};
		let library = path.to_path_buf();
		// One that somebody has open is whole, and changes all the time.
		let locked = tokio::task::spawn_blocking(move || LibraryLock::is_locked(&library));
		if locked.await.unwrap_or(false) {
			return false;
		}
		match folder::contents(path).await {
			Ok(now) if now == before => {
				if let Some((unreadable, reason)) = now.unreadable {
					warn!(
						"Cannot look into {:?}: {}. The library opens without it.",
						unreadable, reason
					);
				}
				false
			}
			Ok(now) => {
				self.waiting.changed_again(key, now);
				true
			}
			// A file went away meanwhile.
			Err(e) if e.kind() == ErrorKind::NotFound => {
				self.waiting.changed_again(key, Default::default());
				true
			}
			Err(e) => {
				warn!("Cannot tell whether {:?} is complete: {}", path, e);
				false
			}
		}
	}

	async fn open_waiting(
		&self,
		key: &Path,
		path: &Path,
		lock: LibraryLock,
		context: &Arc<CoreContext>,
	) {
		// Again under the lock, because its last owner may have finished or deleted it.
		let state = match folder::state(path).await {
			Ok(state) => state,
			Err(e) => {
				debug!("Cannot look at {:?}: {}", path, e);
				return;
			}
		};
		if state == State::Unfinished {
			match folder::remove_leftover(path, lock).await {
				Ok(()) => info!(
					"Removed {:?}, a library that was not completely created or deleted",
					path
				),
				// Its owner finished it after the listing that this computer still has, so it
				// stays on the list.
				Err(LibraryError::IoError(e)) if e.kind() == ErrorKind::DirectoryNotEmpty => return,
				Err(e) => warn!("Failed to remove the unfinished library {:?}: {}", path, e),
			}
			self.waiting.remove(key);
			return;
		}

		// Before it leaves the list: from then on the watcher of the folder looks at it again,
		// and would put it back while this process has the lock.
		let _changing = self.mark_changing(path).await;
		if !self.waiting.remove(key) {
			debug!("{:?} was opened here meanwhile", path);
			return;
		}
		if state != State::Library {
			return;
		}
		match self.open_locked(path, lock, context.clone(), None).await {
			Ok(library) => self.attach(&library, context).await,
			Err(LibraryError::AlreadyOpen(id)) => debug!("Library {} is already open", id),
			Err(e) => self.report_load_failure(path, &e).await,
		}
	}

	/// What the start of the core does for each library that it opened.
	pub(super) async fn attach(&self, library: &Arc<Library>, context: &Arc<CoreContext>) {
		if let Some(watcher) = context.get_fs_watcher().await {
			if let Err(e) = watcher.load_library_locations(library).await {
				error!(
					"Failed to load locations for library {}: {}",
					library.id(),
					e
				);
			}
		}
		let opened = std::slice::from_ref(library);
		if let Err(e) = self
			.volume_manager
			.load_cloud_volumes_from_db(opened, context.key_manager.clone())
			.await
		{
			error!("Failed to load cloud volumes from database: {}", e);
		}
		context.integrations.restore_drive_volumes(opened).await;
		library
			.jobs()
			.resume_transfers_interrupted_by_restart()
			.await;
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[tokio::test(start_paused = true)]
	async fn the_pause_grows_to_half_a_minute() {
		let waiting = Waiting::default();
		let path = Path::new("/libraries/Taken.winglibrary");
		waiting.add(path.to_path_buf(), path);
		let mut pauses = Vec::new();
		for _ in 0..7 {
			let asked = Instant::now();
			waiting.next_try().await;
			pauses.push(asked.elapsed().as_secs());
			assert_eq!(waiting.due(), [(path.into(), path.into())]);
			assert!(waiting.due().is_empty(), "tried twice after one pause");
			// Seen again, by an event of the folder. That starts nothing over.
			waiting.add(path.to_path_buf(), path);
		}
		assert_eq!(pauses, [1, 2, 4, 8, 16, 30, 30]);
	}

	#[tokio::test(start_paused = true)]
	async fn a_library_that_is_copied_gets_another_look_and_no_longer_pause() {
		let waiting = Waiting::default();
		let path = Path::new("/libraries/Copied.winglibrary");
		waiting.add_arriving(path.to_path_buf(), path);
		for _ in 0..10 {
			let asked = Instant::now();
			waiting.next_try().await;
			assert_eq!(asked.elapsed(), COPY_PAUSE);
			assert_eq!(waiting.due(), [(path.into(), path.into())]);
			assert!(waiting.arriving(path).is_some());
			waiting.changed_again(path, Default::default());
		}
		assert!(waiting.is_first_report(path));
		assert!(!waiting.is_first_report(path), "the log says it twice");
		// Opened and closed by the user while somebody looked.
		waiting.remove(path);
		waiting.changed_again(path, Default::default());
		assert!(!waiting.contains(path));
	}

	#[tokio::test(start_paused = true)]
	async fn a_library_off_the_list_is_not_tried() {
		let waiting = Waiting::default();
		let (first, second) = (Path::new("/a.winglibrary"), Path::new("/b.winglibrary"));
		waiting.add(first.to_path_buf(), first);
		tokio::time::sleep(Duration::from_millis(10)).await;
		waiting.add(second.to_path_buf(), second);
		assert!(waiting.contains(first));
		tokio::time::sleep(FIRST_PAUSE).await;
		let paths = |due: Vec<(PathBuf, PathBuf)>| -> Vec<_> {
			due.into_iter().map(|(_, path)| path).collect()
		};
		assert_eq!(
			paths(waiting.due()),
			[first, second],
			"the oldest comes first"
		);

		assert!(waiting.remove(first));
		assert!(!waiting.remove(first));
		waiting.next_try().await;
		assert_eq!(paths(waiting.due()), [second]);
		waiting.remove(second);
		let idle = tokio::time::timeout(LONGEST_PAUSE * 10, waiting.next_try()).await;
		assert!(idle.is_err(), "an empty list still wakes the task");
	}
}
