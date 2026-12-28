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

use std::{
	collections::HashMap,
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
		copies.retain(|_, copy| used_within(copy, FORGET_AFTER));
		copies.insert(key, copy.clone());
		copy
	}
}

/// Whether something happened to the copy that recently. One that is locked is at work.
fn used_within(copy: &SharedCopy, time: Duration) -> bool {
	copy.try_lock()
		.map_or(true, |copy| copy.used.elapsed() < time)
}

/// One selected item of a copy.
struct Item {
	path: PathBuf,
	replace: bool,
	/// For the files of a folder
	landing: Landing,
	aside: Option<(Journal, Stash)>,
	/// Whether a file of it arrived
	started: bool,
}

/// A copy that a paired device writes here, item by item.
pub(crate) struct IncomingCopy {
	/// What the undo history of this device calls it
	id: Uuid,
	used: Instant,
	/// The folder that holds the selected items
	selection: Landing,
	/// The items that are here, whole or not
	landed: Vec<PathBuf>,
	item: Option<Item>,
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
			selection,
			landed,
			item: None,
		})
	}

	/// The copy of one folder from a device that does not name its copies.
	pub(super) fn of_folder(path: &Path) -> Self {
		Self {
			id: Uuid::new_v4(),
			used: Instant::now(),
			selection: Landing::default(),
			landed: Vec::new(),
			item: Some(Item::new(path.to_path_buf(), false)),
		}
	}

	pub(super) fn id(&self) -> Uuid {
		self.id
	}

	/// Takes over what an earlier run of the same copy may still have to put back.
	pub(super) fn continue_from(&mut self, earlier: &mut Self) {
		self.item = earlier.item.take().filter(|item| item.aside.is_some());
	}

	/// Whether files arrived, so that a request for folders starts another copy.
	pub(super) fn has_started(&self) -> bool {
		self.item.as_ref().is_some_and(|item| item.started)
	}

	/// Finds the place of a selected item. Something of another kind that is there goes aside
	/// when `replace` is set: for a folder now, and for a file when all of it is here.
	pub(super) async fn begin(
		&mut self,
		path: PathBuf,
		folder: bool,
		replace: bool,
		journal: impl std::future::Future<Output = Option<Journal>>,
	) -> std::io::Result<CopyAnswer> {
		self.used = Instant::now();
		let mut item = match self.item.take() {
			Some(earlier) if earlier.path == path && folder => Item {
				replace,
				landing: earlier.landing.again(),
				..earlier
			},
			_ => Item::new(path, replace),
		};
		if self.selection.is_own(&item.path, &self.landed).await? {
			item.path = self.selection.free_name(&item.path).await?;
		} else if tokio::fs::symlink_metadata(&item.path).await.is_ok() {
			if !replace {
				return Ok(CopyAnswer::Taken);
			}
			let is_folder = tokio::fs::metadata(&item.path)
				.await
				.is_ok_and(|meta| meta.is_dir());
			if folder && !is_folder {
				let Some(journal) = journal.await else {
					return Ok(no_history(&item.path));
				};
				self.selection.take(&item.path).await?;
				let stash = journal.stash(&item.path).await?;
				item.aside = Some((journal, stash));
			}
		}
		let answer = CopyAnswer::Ready {
			path: item.path.to_string_lossy().into_owned(),
		};
		if folder {
			self.selection.take(&item.path).await?;
			self.landed.push(item.path.clone());
			if item.aside.is_some() {
				item.landing = item.landing.that_can_be_taken_back();
			}
		}
		self.item = Some(item);
		Ok(answer)
	}

	/// The places of the files in the folder at `path`, if that is the item on its way.
	pub(super) fn folder(&mut self, path: &Path) -> Option<&mut Landing> {
		self.used = Instant::now();
		self.item
			.as_mut()
			.filter(|item| item.path == path)
			.map(|item| &mut item.landing)
	}

	/// Moves a file that arrived whole to its place, and returns where that is.
	pub(super) async fn land(
		&mut self,
		staged: StagedReceive,
		destination: &Path,
		journal: impl std::future::Future<Output = Option<Journal>>,
	) -> std::io::Result<PathBuf> {
		self.used = Instant::now();
		let item = self
			.item
			.as_mut()
			.ok_or_else(|| std::io::Error::other("The item of this file is over"))?;
		item.started = true;
		if destination != item.path {
			return staged.land(&mut item.landing, destination).await;
		}
		let is_folder = tokio::fs::symlink_metadata(destination)
			.await
			.is_ok_and(|meta| meta.is_dir());
		if is_folder && item.replace {
			let journal = journal
				.await
				.ok_or_else(|| std::io::Error::other(NO_HISTORY))?;
			self.selection.take(destination).await?;
			let stash = journal.stash(destination).await?;
			item.aside = Some((journal, stash));
		}
		let landed = staged.land(&mut self.selection, destination).await;
		let aside = item.aside.take();
		match (&landed, aside) {
			(Ok(place), Some((journal, _))) => record_new(&journal, place).await,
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

	/// Ends a folder. When it did not arrive whole, what it was to replace comes back.
	pub(super) async fn end(&mut self, path: PathBuf, arrived: bool) -> CopyAnswer {
		self.used = Instant::now();
		let nothing_aside = CopyAnswer::Ready {
			path: path.to_string_lossy().into_owned(),
		};
		let Some(item) = self.item.take().filter(|item| item.path == path) else {
			return nothing_aside;
		};
		let Some((journal, stash)) = item.aside else {
			return nothing_aside;
		};
		if !arrived {
			item.landing.take_back().await;
			return if journal.unstash(stash).await {
				CopyAnswer::PutBack
			} else {
				CopyAnswer::InHistory
			};
		}
		record_new(&journal, &path).await;
		nothing_aside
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
	fn new(path: PathBuf, replace: bool) -> Self {
		Self {
			path,
			replace,
			landing: Landing::default().through_links(),
			aside: None,
			started: false,
		}
	}
}

const NO_HISTORY: &str =
	"What is there cannot be set aside, because no library is open on that device to remember it";

fn no_history(path: &Path) -> CopyAnswer {
	CopyAnswer::Refused {
		reason: format!("{}: {NO_HISTORY}", path.display()),
	}
}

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
}
