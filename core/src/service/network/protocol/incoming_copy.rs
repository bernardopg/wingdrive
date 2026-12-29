//! # Copies that a paired device writes here
//!
//! `core::service::network::protocol::incoming_copy` keeps what one file transfer cannot know:
//! which copy a file belongs to, what that copy already wrote, and what it set aside. The
//! device that receives decides where an item goes, as only it can ask its disk which names are
//! one, see [`Landing`].
//!
//! A sender names its copy in [`CopyStep`](super::file_transfer::CopyStep) messages. WingDrive
//! 3.20 and older only ask for the folders of a folder, so that folder stands for the copy.
//! They do not say whether Replace was chosen, and nothing is set aside for them.
//!
//! All of this is in memory. When this device restarts in the middle of an item, it refuses
//! the rest of that item, because it cannot tell its files from older ones any more. What was
//! set aside is in the undo history by then.
//!
//! A copy holds the names of a whole folder, so the sender closes it when its job is over.
//! For a sender that vanishes there are a limit on the open copies of one device and a limit
//! in time.

use std::{
	collections::HashMap,
	future::Future,
	path::{Path, PathBuf},
	sync::{Arc, Mutex},
	time::{Duration, Instant},
};

use uuid::Uuid;

use super::{file_transfer::CopyAnswer, staged_receive::StagedReceive};
use crate::ops::files::{
	copy::landing::Landing,
	journal::{seal_of, Effect, Journal, Stash},
};

/// Open copies of one device. Of more than that the one that waits longest is forgotten.
const MAX_OPEN: usize = 16;

/// How long a copy that nobody continues or ends is remembered.
const FORGET_AFTER: Duration = Duration::from_secs(24 * 60 * 60);

/// The files of a folder from an older sender follow each other. One that comes later than
/// this after the last is a copy of its own, which may replace what the folder brought.
const FOLDER_ENDS_AFTER: Duration = Duration::from_secs(60);

/// Names a copy: the device it comes from, and what that device calls it.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(super) enum CopyKey {
	Named(Uuid, Uuid),
	/// A folder from a device that does not name its copies
	Folder(Uuid, PathBuf),
}

impl CopyKey {
	fn device(&self) -> Uuid {
		match self {
			Self::Named(device, _) | Self::Folder(device, _) => *device,
		}
	}
}

pub(crate) type SharedCopy = Arc<tokio::sync::Mutex<IncomingCopy>>;

/// The copies that arrive here now.
#[derive(Default)]
pub(super) struct IncomingCopies(Mutex<HashMap<CopyKey, SharedCopy>>);

impl IncomingCopies {
	pub(super) fn get(&self, key: &CopyKey) -> Option<SharedCopy> {
		self.0.lock().unwrap().get(key).cloned()
	}

	/// The folder copy of an older device that `path` belongs to.
	pub(super) fn around(&self, device: Uuid, path: &Path) -> Option<SharedCopy> {
		let copies = self.0.lock().unwrap();
		path.ancestors()
			.skip(1)
			.find_map(|folder| copies.get(&CopyKey::Folder(device, folder.to_path_buf())))
			.filter(|copy| used_within(copy, FOLDER_ENDS_AFTER))
			.cloned()
	}

	pub(super) fn insert(&self, key: CopyKey, copy: IncomingCopy) -> SharedCopy {
		let copy = Arc::new(tokio::sync::Mutex::new(copy));
		let mut copies = self.0.lock().unwrap();
		copies.remove(&key);
		copies.retain(|_, copy| used_within(copy, FORGET_AFTER));
		make_room(&mut copies, key.device());
		copies.insert(key, copy.clone());
		copy
	}

	/// Forgets a copy whose job is over.
	pub(super) fn close(&self, key: &CopyKey) {
		self.0.lock().unwrap().remove(key);
	}
}

/// Forgets copies of `device` until one more fits: first those that set nothing aside, and
/// the one that waits longest. The undo history has what the others set aside.
fn make_room(copies: &mut HashMap<CopyKey, SharedCopy>, device: Uuid) {
	loop {
		let open = || copies.iter().filter(|(key, _)| key.device() == device);
		if open().count() < MAX_OPEN {
			return;
		}
		let waits_longest = open()
			// A file of the others is on its way.
			.filter(|(_, copy)| Arc::strong_count(copy) == 1)
			.filter_map(|(key, copy)| {
				let copy = copy.try_lock().ok()?;
				Some(((copy.holds_something(), copy.used), key.clone()))
			})
			.min_by_key(|(order, _)| *order);
		match waits_longest {
			Some((_, key)) => copies.remove(&key),
			None => return,
		};
	}
}

/// Whether something happened to the copy that recently. One that is locked is at work.
fn used_within(copy: &SharedCopy, time: Duration) -> bool {
	copy.try_lock()
		.map_or(true, |copy| copy.used.elapsed() < time)
}

/// One selected item of a copy.
struct Item {
	/// What the sender calls it
	number: u64,
	path: PathBuf,
	replace: bool,
	/// For the files of a folder
	landing: Landing,
	/// What has to come back when the item does not arrive whole
	aside: Option<(Journal, Stash)>,
	/// Whether a file took the place of what was there before. That is in the undo history.
	replaced: bool,
	/// Whether a file of it arrived
	started: bool,
}

/// A copy that a paired device writes here, item by item.
pub(crate) struct IncomingCopy {
	/// What the undo history of this device calls it
	id: Uuid,
	used: Instant,
	/// The folder that holds the selected items
	folder: PathBuf,
	selection: Landing,
	/// The items that are here, whole or not
	landed: Vec<PathBuf>,
	item: Option<Item>,
	/// Folders that an earlier run left half way, each with what it set aside
	waiting: Vec<Item>,
	/// The highest number of an item that began or ended. The sender counts up.
	last: u64,
}

impl std::fmt::Debug for IncomingCopy {
	fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		f.debug_struct("IncomingCopy")
			.field("item", &self.item.as_ref().map(|item| &item.path))
			.finish_non_exhaustive()
	}
}

impl IncomingCopy {
	/// A copy into `folder`, of which `landed` arrived in an earlier run.
	pub(super) async fn open(
		id: Uuid,
		folder: &Path,
		landed: Vec<PathBuf>,
	) -> std::io::Result<Self> {
		let mut selection = Landing::default();
		selection.open_selection(folder, &landed).await?;
		Ok(Self {
			id,
			used: Instant::now(),
			folder: folder.to_path_buf(),
			selection,
			landed,
			item: None,
			waiting: Vec::new(),
			last: 0,
		})
	}

	/// The folder that holds the selected items.
	pub(super) fn folder_of_items(&self) -> &Path {
		&self.folder
	}

	/// Adds items that an earlier run finished.
	pub(super) async fn add_landed(&mut self, landed: Vec<PathBuf>) -> std::io::Result<()> {
		self.used = Instant::now();
		for path in landed {
			self.selection.take(&path).await?;
			self.landed.push(path);
		}
		Ok(())
	}

	/// The copy of one folder from a device that does not name its copies.
	pub(super) fn of_folder(path: &Path) -> Self {
		Self {
			id: Uuid::new_v4(),
			used: Instant::now(),
			folder: path.parent().unwrap_or(path).to_path_buf(),
			selection: Landing::default(),
			landed: Vec::new(),
			item: Some(Item::new(0, path.to_path_buf(), false)),
			waiting: Vec::new(),
			last: 0,
		}
	}

	pub(super) fn id(&self) -> Uuid {
		self.id
	}

	/// Takes over what an earlier run of the same copy may still have to put back.
	pub(super) fn continue_from(&mut self, earlier: &mut Self) {
		self.waiting.append(&mut earlier.waiting);
		let item = earlier.item.take().filter(|item| item.aside.is_some());
		self.waiting.extend(item);
	}

	/// Whether something waits here to come back.
	fn holds_something(&self) -> bool {
		self.item
			.iter()
			.chain(&self.waiting)
			.any(|item| item.aside.is_some())
	}

	/// Whether files arrived, so that a request for folders starts another copy.
	pub(super) fn has_started(&self) -> bool {
		self.item.as_ref().is_some_and(|item| item.started)
	}

	/// Finds the place of a selected item. Something of another kind that is there goes aside
	/// when `replace` is set: for a folder now, and for a file when all of it is here. `aside`
	/// gives the journal for that, or says why it may not go.
	pub(super) async fn begin(
		&mut self,
		number: u64,
		path: PathBuf,
		folder: bool,
		replace: bool,
		aside: impl Future<Output = Result<Journal, String>>,
	) -> std::io::Result<CopyAnswer> {
		self.used = Instant::now();
		if number <= self.last {
			// Its end came on a faster way, as nobody waits for this answer any more.
			return Ok(CopyAnswer::Refused {
				reason: format!("{} is over already", path.display()),
			});
		}
		self.last = number;
		let earlier = self.item.take().filter(|item| item.aside.is_some());
		self.waiting.extend(earlier);
		// What an earlier run of this folder set aside stays with it.
		let goes_on = self
			.waiting
			.iter()
			.position(|item| folder && item.path == path)
			.map(|at| self.waiting.swap_remove(at));
		self.item = Some(match goes_on {
			Some(item) => Item {
				number,
				replace,
				landing: item.landing.again(),
				..item
			},
			None => Item::new(number, path, replace),
		});
		let answer = self.find_place(folder, aside).await;
		if !matches!(answer, Ok(CopyAnswer::Ready { .. })) {
			// Nothing may be written there. What waits to come back does so at the end.
			self.item.take_if(|item| item.aside.is_none());
		}
		answer
	}

	async fn find_place(
		&mut self,
		folder: bool,
		aside: impl Future<Output = Result<Journal, String>>,
	) -> std::io::Result<CopyAnswer> {
		let Some(item) = &mut self.item else {
			return Err(std::io::Error::other(NO_ITEM));
		};
		if self.selection.is_own(&item.path, &self.landed).await? {
			item.path = self.selection.free_name(&item.path).await?;
		} else if tokio::fs::symlink_metadata(&item.path).await.is_ok() {
			if !item.replace {
				return Ok(CopyAnswer::Taken);
			}
			let is_folder = tokio::fs::metadata(&item.path)
				.await
				.is_ok_and(|meta| meta.is_dir());
			if folder && !is_folder {
				let journal = match aside.await {
					Ok(journal) => journal,
					Err(reason) => return Ok(CopyAnswer::Refused { reason }),
				};
				self.selection.take(&item.path).await?;
				let stash = journal.stash(&item.path).await?;
				item.aside = Some((journal, stash));
			}
		}
		if folder {
			self.selection.take(&item.path).await?;
			self.landed.push(item.path.clone());
			if item.aside.is_some() {
				item.landing = std::mem::take(&mut item.landing).that_can_be_taken_back();
			}
		}
		Ok(CopyAnswer::Ready {
			path: item.path.to_string_lossy().into_owned(),
		})
	}

	/// The places of the files in the folder at `path`, if that is the item on its way.
	pub(super) fn folder(&mut self, path: &Path) -> Option<&mut Landing> {
		self.used = Instant::now();
		self.item
			.as_mut()
			.filter(|item| item.path == path)
			.map(|item| &mut item.landing)
	}

	/// Moves a file that arrived whole to its place, and returns where that is. `aside` as in
	/// [`Self::begin`].
	pub(super) async fn land(
		&mut self,
		staged: StagedReceive,
		destination: &Path,
		aside: impl Future<Output = Result<Journal, String>>,
	) -> std::io::Result<PathBuf> {
		self.used = Instant::now();
		let item = self
			.item
			.as_mut()
			.ok_or_else(|| std::io::Error::other(NO_ITEM))?;
		item.started = true;
		if destination != item.path {
			return staged.land(&mut item.landing, destination).await;
		}
		let is_folder = tokio::fs::symlink_metadata(destination)
			.await
			.is_ok_and(|meta| meta.is_dir());
		let mut set_aside = None;
		if is_folder && item.replace {
			let journal = aside.await.map_err(std::io::Error::other)?;
			self.selection.take(destination).await?;
			let stash = journal.stash(destination).await?;
			set_aside = Some((journal, stash));
		}
		let landed = staged.land(&mut self.selection, destination).await;
		match (&landed, set_aside) {
			(Ok(place), Some((journal, _))) => {
				item.replaced = true;
				record_new(&journal, place).await;
			}
			(Err(_), Some((journal, stash))) => {
				journal.unstash(stash).await;
			}
			(_, None) => {}
		}
		if let Ok(place) = &landed {
			self.landed.push(place.clone());
		}
		landed
	}

	/// Ends an item. When a folder did not arrive whole, what it was to replace comes back.
	///
	/// The sender also ends an item whose [`Self::begin`] got no answer in time. That one may
	/// still be at work, and holds the lock of the copy until it is done. One that did not
	/// even arrive is refused when it does.
	pub(super) async fn end(&mut self, number: u64, arrived: bool) -> CopyAnswer {
		self.used = Instant::now();
		self.last = self.last.max(number);
		let Some(item) = self.item.take_if(|item| item.number == number) else {
			return CopyAnswer::Ended;
		};
		match item.aside {
			Some((journal, _)) if arrived => {
				record_new(&journal, &item.path).await;
				CopyAnswer::Ended
			}
			Some((journal, stash)) => {
				item.landing.take_back().await;
				if journal.unstash(stash).await {
					CopyAnswer::PutBack
				} else {
					CopyAnswer::InHistory
				}
			}
			None if item.replaced && !arrived => CopyAnswer::InHistory,
			None => CopyAnswer::Ended,
		}
	}
}

/// Tells the undo history what came in the place of an item that was set aside. Undo then
/// removes it and brings back the old one.
async fn record_new(journal: &Journal, path: &Path) {
	match seal_of(path).await {
		Ok(seal) => {
			let path = path.to_path_buf();
			journal.record(&Effect::Created { path, seal }).await;
		}
		Err(error) => {
			tracing::warn!(path = %path.display(), %error, "Could not seal a received item; it cannot be undone");
		}
	}
}

impl Item {
	fn new(number: u64, path: PathBuf, replace: bool) -> Self {
		Self {
			number,
			path,
			replace,
			landing: Landing::default().through_links(),
			aside: None,
			replaced: false,
			started: false,
		}
	}
}

const NO_ITEM: &str = "The item of this file is over";

#[cfg(test)]
mod tests {
	use super::*;

	/// A user who copies one file into a folder that arrived before means to replace it.
	#[test]
	fn a_file_that_comes_later_is_no_part_of_the_folder() {
		let device = Uuid::new_v4();
		let folder = Path::new("/place").join("photos");
		let file = folder.join("deep").join("a.txt");
		let copies = IncomingCopies::default();
		let mut copy = IncomingCopy::of_folder(&folder);
		let key = CopyKey::Folder(device, folder.clone());
		let Some(past) = Instant::now().checked_sub(FOLDER_ENDS_AFTER) else {
			return;
		};
		copies.insert(key.clone(), IncomingCopy::of_folder(&folder));
		assert!(copies.around(device, &file).is_some());
		assert!(copies.around(device, &folder).is_none());
		assert!(copies.around(Uuid::new_v4(), &file).is_none());

		copy.used = past;
		let shared = copies.insert(key, copy);
		assert!(copies.around(device, &file).is_none());
		// While a file of it is written it goes on, however long that takes.
		let _busy = shared.try_lock().unwrap();
		assert!(copies.around(device, &file).is_some());
	}

	/// A journal of its own, for what a copy sets aside.
	async fn journal(dir: &Path) -> Journal {
		let db = crate::infra::job::database::init_database(&dir.join("jobs.db"))
			.await
			.unwrap();
		Journal::of_copy(&db, Uuid::new_v4()).await
	}

	/// A copy into a folder with the file `photos`, which a folder is to replace.
	async fn replacing(dir: &Path) -> (IncomingCopy, PathBuf, Journal) {
		let folder = dir.join("place");
		std::fs::create_dir(&folder).unwrap();
		let photos = folder.join("photos");
		std::fs::write(&photos, "old").unwrap();
		let copy = IncomingCopy::open(Uuid::new_v4(), &folder, Vec::new())
			.await
			.unwrap();
		(copy, photos, journal(dir).await)
	}

	#[tokio::test]
	async fn the_end_of_another_item_leaves_the_one_that_is_on_its_way() {
		let dir = tempfile::tempdir().unwrap();
		let (mut copy, photos, journal) = replacing(dir.path()).await;
		let begun = copy
			.begin(2, photos.clone(), true, true, async { Ok(journal) })
			.await
			.unwrap();
		assert!(matches!(begun, CopyAnswer::Ready { .. }), "{begun:?}");
		assert!(!photos.exists());

		assert_eq!(copy.end(1, false).await, CopyAnswer::Ended);
		assert!(!photos.exists());
		assert_eq!(copy.end(2, false).await, CopyAnswer::PutBack);
		assert_eq!(std::fs::read_to_string(&photos).unwrap(), "old");
	}

	/// The sender gave up while this device still sets the old file aside. Its end comes on
	/// another stream and waits for that.
	#[tokio::test]
	async fn an_end_waits_for_the_begin_that_is_at_work() {
		let dir = tempfile::tempdir().unwrap();
		let (copy, photos, journal) = replacing(dir.path()).await;
		let copy = Arc::new(tokio::sync::Mutex::new(copy));
		let (at_work, is_at_work) = tokio::sync::oneshot::channel();
		let (go_on, may_go_on) = tokio::sync::oneshot::channel::<()>();
		let begin = tokio::spawn({
			let (copy, photos) = (copy.clone(), photos.clone());
			async move {
				let slow = async {
					at_work.send(()).unwrap();
					may_go_on.await.unwrap();
					Ok(journal)
				};
				copy.lock().await.begin(1, photos, true, true, slow).await
			}
		});
		is_at_work.await.unwrap();
		let mut end = tokio::spawn({
			let copy = copy.clone();
			async move { copy.lock().await.end(1, false).await }
		});
		let early = tokio::time::timeout(Duration::from_millis(200), &mut end).await;
		assert!(early.is_err(), "the end did not wait: {early:?}");

		go_on.send(()).unwrap();
		let begun = begin.await.unwrap().unwrap();
		assert!(matches!(begun, CopyAnswer::Ready { .. }), "{begun:?}");
		assert_eq!(end.await.unwrap(), CopyAnswer::PutBack);
		assert_eq!(std::fs::read_to_string(&photos).unwrap(), "old");
	}

	/// Streams have no order between them, so the end can also come first.
	#[tokio::test]
	async fn a_begin_that_comes_after_its_end_changes_nothing() {
		let dir = tempfile::tempdir().unwrap();
		let (mut copy, photos, journal) = replacing(dir.path()).await;
		assert_eq!(copy.end(1, false).await, CopyAnswer::Ended);
		let begun = copy
			.begin(1, photos.clone(), true, true, async { Ok(journal) })
			.await
			.unwrap();
		assert!(matches!(begun, CopyAnswer::Refused { .. }), "{begun:?}");
		assert_eq!(std::fs::read_to_string(&photos).unwrap(), "old");
		// The next item has another number, also when it goes to the same place.
		let begun = copy
			.begin(2, photos, false, false, async { Err(String::new()) })
			.await
			.unwrap();
		assert_eq!(begun, CopyAnswer::Taken);
	}

	/// What was set aside waits for the end of the item, also when the next question about the
	/// item fails.
	#[tokio::test]
	async fn a_refused_begin_does_not_lose_what_was_set_aside() {
		let dir = tempfile::tempdir().unwrap();
		let (mut earlier, photos, journal) = replacing(dir.path()).await;
		earlier
			.begin(1, photos.clone(), true, true, async { Ok(journal) })
			.await
			.unwrap();
		// The job was paused, and in between somebody put a file there.
		std::fs::write(&photos, "from somebody else").unwrap();
		let mut copy = IncomingCopy::open(Uuid::new_v4(), photos.parent().unwrap(), Vec::new())
			.await
			.unwrap();
		copy.continue_from(&mut earlier);
		// The new run takes up another item first.
		let other = photos.with_file_name("other");
		copy.begin(1, other, false, true, async { Err(String::new()) })
			.await
			.unwrap();
		let begun = copy
			.begin(2, photos.clone(), true, true, async { Err("no".into()) })
			.await
			.unwrap();
		assert!(matches!(begun, CopyAnswer::Refused { .. }), "{begun:?}");
		std::fs::remove_file(&photos).unwrap();
		assert_eq!(copy.end(2, false).await, CopyAnswer::PutBack);
		assert_eq!(std::fs::read_to_string(&photos).unwrap(), "old");
	}

	/// A copy keeps the names of its whole destination folder, so a device cannot open any
	/// number of them.
	#[test]
	fn a_device_keeps_only_a_few_copies_open() {
		let copies = IncomingCopies::default();
		let (device, other) = (Uuid::new_v4(), Uuid::new_v4());
		copies.insert(
			CopyKey::Named(other, Uuid::new_v4()),
			IncomingCopy::of_folder(Path::new("/other")),
		);
		let mut last = CopyKey::Named(device, Uuid::nil());
		for number in 0..100 {
			last = CopyKey::Named(device, Uuid::from_u128(number));
			copies.insert(last.clone(), IncomingCopy::of_folder(Path::new("/place")));
		}
		let open = || copies.0.lock().unwrap().len();
		assert_eq!(open(), 1 + MAX_OPEN);
		assert!(copies.get(&last).is_some());

		// One with a file on its way stays, however long it waits.
		let oldest = CopyKey::Named(device, Uuid::from_u128(100 - MAX_OPEN as u128));
		let busy = copies.get(&oldest).expect("the oldest one is still open");
		for number in 200..200 + 2 * MAX_OPEN as u128 {
			let key = CopyKey::Named(device, Uuid::from_u128(number));
			copies.insert(key, IncomingCopy::of_folder(Path::new("/place")));
		}
		assert_eq!(open(), 1 + MAX_OPEN);
		assert!(copies.get(&oldest).is_some());
		drop(busy);
		copies.close(&oldest);
		assert_eq!(open(), MAX_OPEN);
	}

	/// The place of an old file is known here only until the item ends, so a copy that holds
	/// one goes last.
	#[tokio::test]
	async fn a_copy_that_set_something_aside_is_forgotten_last() {
		let dir = tempfile::tempdir().unwrap();
		let (mut copy, photos, journal) = replacing(dir.path()).await;
		copy.begin(1, photos, true, true, async { Ok(journal) })
			.await
			.unwrap();
		let copies = IncomingCopies::default();
		let device = Uuid::new_v4();
		let holds = CopyKey::Named(device, Uuid::max());
		copies.insert(holds.clone(), copy);
		for number in 0..100 {
			let key = CopyKey::Named(device, Uuid::from_u128(number));
			copies.insert(key, IncomingCopy::of_folder(Path::new("/place")));
		}
		assert_eq!(copies.0.lock().unwrap().len(), MAX_OPEN);
		assert!(copies.get(&holds).is_some());
	}
}
