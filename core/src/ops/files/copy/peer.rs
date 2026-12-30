//! # The device that a copy writes to
//!
//! `core::ops::files::copy::peer` asks a paired device what is at a destination, and leads a
//! copy to it item by item. The receiver decides where an item goes, as only it can ask its
//! disk which names are one. A device with WingDrive 3.20 or older does not follow a copy. The
//! sender then finds out what it can before it writes, and refuses what that device cannot do.

use std::{
	collections::HashSet,
	path::{Path, PathBuf},
	sync::{
		atomic::{AtomicBool, AtomicU64, Ordering},
		Arc, Mutex,
	},
	time::{Duration, SystemTime},
};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use tokio::io::AsyncWriteExt;
use uuid::Uuid;

use super::landing::{merged_note, renamed_note};
use crate::{
	library::Library,
	ops::files::plan::names_like,
	service::network::{
		core::FILE_TRANSFER_ALPN,
		protocol::{
			file_transfer::{CopyAnswer, CopyStep, FileTransferMessage},
			folder_tree::{fold_key, portable, FolderTree},
			frame,
		},
		NetworkingService,
	},
};

/// Paths in one request, to stay far below the largest frame.
const PATHS_PER_REQUEST: usize = 2000;

/// How long a question about the destination may hold up a copy or a dialog.
const ANSWER_TIMEOUT: Duration = Duration::from_secs(10);

/// How long a device may take to put back what a failed copy was to replace.
const PUT_BACK_TIMEOUT: Duration = Duration::from_secs(120);

/// How long to wait for the end of an item that the device did not answer about before.
const GIVE_UP_TIMEOUT: Duration = Duration::from_secs(30);

/// Sends requests to a paired device on one stream and returns its answer. `None` when it
/// closes the stream without one: its version does not know the request.
async fn ask(
	network: &NetworkingService,
	peer: Uuid,
	requests: &[&FileTransferMessage],
) -> Result<Option<FileTransferMessage>> {
	let node = network
		.device_registry()
		.read()
		.await
		.get_node_by_device(peer)
		.context("The device is not connected")?;
	// Only the answer about a folder lists what it holds.
	let asks_for_a_folder = requests
		.iter()
		.any(|request| matches!(request, FileTransferMessage::PullRequest { .. }));
	let limit = if asks_for_a_folder {
		frame::MAX_FOLDER_LIST
	} else {
		frame::MAX_MESSAGE
	};
	let connection = network.dial(node, FILE_TRANSFER_ALPN).await?;
	let (mut send, mut receive) = connection.open_bi().await?;
	for request in requests {
		let request = rmp_serde::to_vec(request)?;
		send.write_u8(0).await?;
		frame::write_frame(&mut send, &request, frame::MAX_MESSAGE).await?;
	}
	send.finish()?;
	// A type byte comes before the message. Only the first message counts: a file that nobody
	// asked for may follow the answer about it.
	if receive.read(&mut [0]).await?.is_none() {
		return Ok(None);
	}
	let message = frame::read_frame(&mut receive, limit)
		.await?
		.context("The answer is cut short")?;
	Ok(Some(rmp_serde::from_slice(&message)?))
}

async fn network_of(library: &Library) -> Result<Arc<NetworkingService>> {
	library
		.core_context()
		.get_networking()
		.await
		.context("Networking service not available")
}

/// Where a selected item goes.
#[derive(Debug, PartialEq)]
pub(super) enum Begun {
	Ready(PathBuf),
	/// Something from before the copy is there, and may not go.
	Taken,
}

/// What became of an item that did not arrive whole.
#[derive(Debug, PartialEq)]
pub(super) enum Ended {
	/// What was there before is back, and nothing of the item is left.
	AsItWas,
	/// The files that arrived stay.
	Partial,
	/// What was there before is in the undo history of that device.
	InHistory,
}

/// The paired device that a copy writes to.
pub(super) struct Receiver {
	library: Arc<Library>,
	slug: String,
	peer: Uuid,
	copy_id: Uuid,
	/// The folder there that gets the selected items
	folder: PathBuf,
	/// Whether it follows the copy. WingDrive 3.20 and older do not.
	follows: bool,
	/// The names of the items that arrived whole
	landed: Mutex<Vec<String>>,
	/// The number of the item that is on its way
	item: AtomicU64,
	/// Whether that item neither arrived nor failed yet
	on_its_way: AtomicBool,
	/// Keys of everything that this copy wrote there, for a device that does not follow it
	written: Mutex<HashSet<String>>,
	notes: Mutex<Vec<String>>,
}

impl Receiver {
	/// Starts the copy `copy_id` into `folder`, or goes on with it after `landed` arrived.
	pub(super) async fn open(
		library: Arc<Library>,
		slug: &str,
		copy_id: Uuid,
		folder: &Path,
		landed: Vec<String>,
	) -> Result<Self> {
		let peer = library.resolve_device_slug(slug).with_context(|| {
			format!("Could not resolve destination device slug '{slug}'. Device may not be registered in this library.")
		})?;
		let written = landed
			.iter()
			.map(|name| key(&folder.join(name).to_string_lossy()))
			.collect();
		let mut receiver = Self {
			library,
			slug: slug.to_string(),
			peer,
			copy_id,
			folder: folder.to_path_buf(),
			follows: true,
			landed: Mutex::new(landed),
			item: AtomicU64::new(0),
			on_its_way: AtomicBool::new(false),
			written: Mutex::new(written),
			notes: Mutex::default(),
		};
		receiver.follows = receiver.reopen().await?;
		Ok(receiver)
	}

	/// What ends this copy when its job is cancelled while it is paused. `None` when the device
	/// does not follow the copy, and so keeps nothing for it.
	pub(super) fn left_open(&self) -> Option<LeftOpen> {
		self.follows.then(|| LeftOpen {
			device: self.slug.clone(),
			item: self
				.on_its_way
				.load(Ordering::Relaxed)
				.then(|| self.item.load(Ordering::Relaxed)),
		})
	}

	/// Says which copy comes, and whether the device follows it.
	async fn reopen(&self) -> Result<bool> {
		let landed = self.landed.lock().unwrap().clone();
		for step in opening(&self.folder, &landed) {
			match self.step(step, ANSWER_TIMEOUT).await? {
				Some(CopyAnswer::Refused { reason }) => anyhow::bail!("{reason}"),
				Some(_) => {}
				None => return Ok(false),
			}
		}
		Ok(true)
	}

	async fn step(&self, step: CopyStep, patience: Duration) -> Result<Option<CopyAnswer>> {
		let network = network_of(&self.library).await?;
		let request = FileTransferMessage::Copy {
			copy_id: self.copy_id,
			step,
		};
		let answer = tokio::time::timeout(patience, ask(&network, self.peer, &[&request]))
			.await
			.context("The device did not answer in time")??;
		match answer {
			Some(FileTransferMessage::CopyAnswer(answer)) => Ok(Some(answer)),
			Some(answer) => anyhow::bail!("Unexpected answer: {answer:?}"),
			None => Ok(None),
		}
	}

	/// What the files of this copy announce, for a device that follows it.
	pub(super) fn copy_id(&self) -> Option<Uuid> {
		self.follows.then_some(self.copy_id)
	}

	/// Asks for the place of a selected item. `replace` says that an item which is there may go.
	pub(super) async fn begin(&self, path: &Path, folder: bool, replace: bool) -> Result<Begun> {
		if !self.follows {
			return self.begin_there(path, folder, replace).await;
		}
		let step = CopyStep::Begin {
			item: self.item.fetch_add(1, Ordering::Relaxed) + 1,
			path: path.to_string_lossy().into_owned(),
			folder,
			replace,
		};
		match self.ask_to_begin(step).await {
			Ok(Some(place)) => {
				self.on_its_way.store(true, Ordering::Relaxed);
				if place != path {
					self.note(renamed_note(path, &place));
				}
				Ok(Begun::Ready(place))
			}
			Ok(None) => Ok(Begun::Taken),
			Err(error) => Err(self.give_up(error, replace).await),
		}
	}

	/// The place that the device gives to an item, or `None` when something has it and stays.
	async fn ask_to_begin(&self, step: CopyStep) -> Result<Option<PathBuf>> {
		let mut answer = self.step(step.clone(), ANSWER_TIMEOUT).await?;
		if answer == Some(CopyAnswer::Unknown) {
			// It restarted since the copy began, or forgot the copy.
			self.reopen().await?;
			answer = self.step(step, ANSWER_TIMEOUT).await?;
		}
		match answer {
			Some(CopyAnswer::Ready { path }) => Ok(Some(PathBuf::from(path))),
			Some(CopyAnswer::Taken) => Ok(None),
			Some(CopyAnswer::Refused { reason }) => anyhow::bail!("{reason}"),
			answer => anyhow::bail!("Unexpected answer: {answer:?}"),
		}
	}

	/// Ends an item that did not begin. The device may have set the old one aside before its
	/// answer was lost or late. Returns what to tell the person.
	async fn give_up(&self, error: anyhow::Error, replace: bool) -> anyhow::Error {
		let where_it_is = match self.end_item(false, GIVE_UP_TIMEOUT).await {
			Ok(Ended::InHistory) => IN_HISTORY,
			Err(_) if replace => "What it was to replace may be in the undo history of that device",
			Ok(_) | Err(_) => return error,
		};
		anyhow::anyhow!("{error:#}. {where_it_is}")
	}

	/// As [`Self::begin`], on a device that does not follow the copy.
	async fn begin_there(&self, path: &Path, folder: bool, replace: bool) -> Result<Begun> {
		if !self.is_taken(path).await? {
			self.wrote(path);
			return Ok(Begun::Ready(path.to_path_buf()));
		}
		if self.may_have_written(path) {
			return Ok(Begun::Ready(self.another_name(path).await?));
		}
		if !replace {
			return Ok(Begun::Taken);
		}
		if let Some(reason) = cannot_replace(&self.library, self.peer, path, folder).await {
			anyhow::bail!("{reason}");
		}
		self.wrote(path);
		Ok(Begun::Ready(path.to_path_buf()))
	}

	/// The path for a file in a folder. A device that does not follow the copy would write it
	/// over a file of this copy whose name its disk treats as the same.
	pub(super) async fn place(&self, path: String) -> Result<String> {
		if self.follows {
			return Ok(path);
		}
		let wanted = Path::new(&path);
		if self.may_have_written(wanted) && self.is_taken(wanted).await? {
			let place = self.another_name(wanted).await?;
			return Ok(place.to_string_lossy().into_owned());
		}
		self.wrote(wanted);
		Ok(path)
	}

	fn may_have_written(&self, path: &Path) -> bool {
		let key = key(&path.to_string_lossy());
		self.written.lock().unwrap().contains(&key)
	}

	fn wrote(&self, path: &Path) {
		let key = key(&path.to_string_lossy());
		self.written.lock().unwrap().insert(key);
	}

	async fn is_taken(&self, path: &Path) -> Result<bool> {
		let taken = taken(&self.library, &self.slug, &[path]).await?;
		Ok(taken.is_some_and(|taken| taken == [true]))
	}

	async fn another_name(&self, wanted: &Path) -> Result<PathBuf> {
		let names: Vec<PathBuf> = names_like(wanted)?.skip(1).collect();
		let paths: Vec<&Path> = names.iter().map(PathBuf::as_path).collect();
		let free = taken(&self.library, &self.slug, &paths)
			.await?
			.and_then(|taken| taken.iter().position(|taken| !taken))
			.ok_or_else(crate::ops::files::plan::no_free_name)?;
		self.note(renamed_note(wanted, &names[free]));
		self.wrote(&names[free]);
		Ok(names[free].clone())
	}

	/// The item at `path` arrived whole. The transfer of a single file says so itself.
	pub(super) async fn arrived(&self, path: &Path, folder: bool) -> Result<()> {
		let name = name_in(&self.folder, path);
		self.landed.lock().unwrap().push(name);
		self.on_its_way.store(false, Ordering::Relaxed);
		if folder {
			self.end_item(true, PUT_BACK_TIMEOUT).await?;
		}
		Ok(())
	}

	/// The item did not arrive whole. What it was to replace comes back.
	pub(super) async fn failed(&self) -> Result<Ended> {
		self.on_its_way.store(false, Ordering::Relaxed);
		self.end_item(false, PUT_BACK_TIMEOUT).await
	}

	async fn end_item(&self, arrived: bool, patience: Duration) -> Result<Ended> {
		if !self.follows {
			return Ok(Ended::Partial);
		}
		let step = CopyStep::End {
			item: self.item.load(Ordering::Relaxed),
			arrived,
		};
		Ok(match self.step(step, patience).await? {
			Some(CopyAnswer::PutBack) => Ended::AsItWas,
			Some(CopyAnswer::InHistory) => Ended::InHistory,
			_ => Ended::Partial,
		})
	}

	/// The job is over. The device forgets the copy, and nothing depends on whether it hears
	/// this.
	pub(super) async fn close(self) {
		if self.follows {
			if let Err(error) = self.step(CopyStep::Close, ANSWER_TIMEOUT).await {
				tracing::debug!(device = %self.slug, %error, "Could not close a copy");
			}
		}
	}

	/// Makes `destination` and the folders of `tree` below it.
	pub(super) async fn create_folders(&self, destination: &str, tree: &FolderTree) -> Result<()> {
		let network = network_of(&self.library).await?;
		let folders: Vec<String> = tree.folders.iter().map(|path| portable(path)).collect();
		// An empty folder still needs one request, for itself.
		let mut batches: Vec<&[String]> = folders.chunks(PATHS_PER_REQUEST).collect();
		if batches.is_empty() {
			batches.push(&[]);
		}
		let belongs = FileTransferMessage::Copy {
			copy_id: self.copy_id,
			step: CopyStep::Continue,
		};
		for batch in batches {
			let request = FileTransferMessage::CreateFolders {
				root: destination.to_string(),
				folders: batch.to_vec(),
			};
			let requests = [&belongs, &request];
			let requests = &requests[usize::from(!self.follows)..];
			match ask(&network, self.peer, requests).await? {
				Some(FileTransferMessage::CreateFoldersResponse { error: None }) => {}
				Some(FileTransferMessage::CreateFoldersResponse { error: Some(error) }) => {
					anyhow::ensure!(
						self.follows,
						"The other device runs an older WingDrive and could not take the folder. Something with the same name may be in the way ({error})"
					);
					anyhow::bail!("{error}")
				}
				Some(FileTransferMessage::CopyAnswer(CopyAnswer::Merged { folders })) => {
					for (wanted, real) in &folders {
						self.note(merged_note(Path::new(wanted), Path::new(real)));
					}
				}
				_ => anyhow::bail!(
					"The other device runs a WingDrive that cannot receive folders. Update it, then try again"
				),
			}
		}
		Ok(())
	}

	pub(super) fn note(&self, note: String) {
		self.notes.lock().unwrap().push(note);
	}

	/// What the person should know about the item, although nothing failed.
	pub(super) fn take_notes(&self) -> Vec<String> {
		std::mem::take(&mut self.notes.lock().unwrap())
	}
}

/// A copy that a device still follows while its job is paused.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct LeftOpen {
	/// The slug of the device
	device: String,
	/// The number of the item that was on its way
	item: Option<u64>,
}

impl LeftOpen {
	/// Tells the device that the job `copy_id` was cancelled: what an item was to replace comes
	/// back, and the device forgets the copy.
	pub(super) async fn end(self, library: Arc<Library>, copy_id: Uuid) -> Result<()> {
		let peer = library
			.resolve_device_slug(&self.device)
			.context("The device is not in this library any more")?;
		let there = Receiver {
			library,
			slug: self.device,
			peer,
			copy_id,
			folder: PathBuf::new(),
			follows: true,
			landed: Mutex::default(),
			item: AtomicU64::new(self.item.unwrap_or_default()),
			on_its_way: AtomicBool::new(false),
			written: Mutex::default(),
			notes: Mutex::default(),
		};
		if self.item.is_some() {
			there.failed().await?;
		}
		there.close().await;
		Ok(())
	}
}

/// Where the old item is when it does not come back.
pub(super) const IN_HISTORY: &str = "What it was to replace is in the undo history of that device";

/// The messages that open a copy into `folder`. One takes only so many names.
fn opening(folder: &Path, landed: &[String]) -> Vec<CopyStep> {
	let mut batches = landed.chunks(PATHS_PER_REQUEST).map(<[String]>::to_vec);
	let open = CopyStep::Open {
		folder: folder.to_string_lossy().into_owned(),
		landed: batches.next().unwrap_or_default(),
	};
	std::iter::once(open)
		.chain(batches.map(|names| CopyStep::Landed { names }))
		.collect()
}

/// The name of the item at `path` in `folder`, both on the other device. This one may not know
/// how that one writes a path: here `C:\photos\a.txt` is a single name.
pub(super) fn name_in(folder: &Path, path: &Path) -> String {
	let (folder, path) = (folder.to_string_lossy(), path.to_string_lossy());
	let is_separator = |c: char| c == '/' || c == '\\';
	let folder = folder.trim_end_matches(is_separator);
	path.strip_prefix(folder)
		.and_then(|rest| rest.strip_prefix(is_separator))
		.unwrap_or_else(|| path.rsplit(is_separator).next().unwrap_or_default())
		.to_string()
}

/// Names that a disk may treat as one have one key.
fn key(path: &str) -> String {
	fold_key(&path.replace('\\', "/"))
}

/// Why `path` on a paired device cannot be replaced by a folder, or by a file, when that
/// device runs a version that cannot set aside an item of the other kind.
///
/// `None` also when it does not tell what is there. The copy then fails with its answer.
async fn cannot_replace(
	library: &Library,
	peer: Uuid,
	path: &Path,
	by_folder: bool,
) -> Option<String> {
	let is_folder = is_folder_there(library, peer, path).await?;
	if is_folder == by_folder {
		return None;
	}
	let name = path.file_name().unwrap_or_default().to_string_lossy();
	let (there, arriving) = if by_folder {
		("file", "folder")
	} else {
		("folder", "file")
	};
	Some(format!(
		"\"{name}\" is a {there} on the other device, which runs an older WingDrive and cannot replace it with a {arriving}. Update WingDrive there, or remove the {there} first"
	))
}

/// Items that are checked before a job starts. The job checks each of the others itself.
const CHECKED_BEFORE_START: usize = 50;

/// Why a copy that may replace what is there cannot work, before it starts. Each target comes
/// with whether a folder goes there.
pub(super) async fn refusal(
	library: &Library,
	slug: &str,
	targets: &[(&Path, bool)],
) -> Option<String> {
	let peer = library.resolve_device_slug(slug)?;
	let paths: Vec<&Path> = targets.iter().map(|(path, _)| *path).collect();
	let taken = taken(library, slug, &paths).await.ok()??;
	let in_the_way: Vec<_> = targets
		.iter()
		.zip(taken)
		.filter_map(|(target, taken)| taken.then_some(target))
		.take(CHECKED_BEFORE_START)
		.collect();
	if in_the_way.is_empty() || follows_copies(library, peer).await? {
		return None;
	}
	for (path, by_folder) in in_the_way {
		let refusal = cannot_replace(library, peer, path, *by_folder).await;
		if refusal.is_some() {
			return refusal;
		}
	}
	None
}

/// Whether a device follows a copy. Asked with a copy that no device knows.
async fn follows_copies(library: &Library, peer: Uuid) -> Option<bool> {
	let network = network_of(library).await.ok()?;
	let request = FileTransferMessage::Copy {
		copy_id: Uuid::nil(),
		step: CopyStep::End {
			item: 0,
			arrived: true,
		},
	};
	let answer = tokio::time::timeout(ANSWER_TIMEOUT, ask(&network, peer, &[&request])).await;
	Some(answer.ok()?.ok()?.is_some())
}

/// Whether `path` on a paired device is a folder that it lets this one copy.
pub(super) async fn is_folder(library: &Library, peer: Uuid, path: &Path) -> bool {
	is_folder_there(library, peer, path).await == Some(true)
}

/// Whether `path` on a paired device is a folder, or a file. `None` when it does not say.
async fn is_folder_there(library: &Library, peer: Uuid, path: &Path) -> Option<bool> {
	let network = network_of(library).await.ok()?;
	let request = FileTransferMessage::PullRequest {
		transfer_id: Uuid::new_v4(),
		source_path: path.to_string_lossy().replace('\\', "/").into(),
		requested_by: crate::device::get_current_device_id(),
	};
	let answer = tokio::time::timeout(ANSWER_TIMEOUT, ask(&network, peer, &[&request])).await;
	match answer.ok()?.ok()?? {
		FileTransferMessage::FolderContents { .. } => Some(true),
		FileTransferMessage::PullResponse { accepted: true, .. } => Some(false),
		_ => None,
	}
}

/// Which of `paths` already exist on the paired device behind `slug`. `None`
/// when it is unknown or too old to be asked, and an error when it did not
/// answer: something may be there then.
pub(crate) async fn taken(
	library: &Library,
	slug: &str,
	paths: &[&Path],
) -> Result<Option<Vec<bool>>> {
	let Some(peer) = library.resolve_device_slug(slug) else {
		return Ok(None);
	};
	let network = network_of(library).await?;
	let mut all = Vec::with_capacity(paths.len());
	for batch in paths.chunks(PATHS_PER_REQUEST) {
		let request = FileTransferMessage::TargetsRequest {
			paths: batch
				.iter()
				.map(|path| path.to_string_lossy().into_owned())
				.collect(),
		};
		let answer = tokio::time::timeout(ANSWER_TIMEOUT, ask(&network, peer, &[&request]))
			.await
			.context("The device did not answer in time")??;
		match answer {
			Some(FileTransferMessage::TargetsResponse { taken }) if taken.len() == batch.len() => {
				all.extend(taken)
			}
			Some(answer) => anyhow::bail!("Unexpected answer: {answer:?}"),
			None => return Ok(None),
		}
	}
	Ok(Some(all))
}

/// What a source held before it was sent. A move deletes the source only when
/// this still describes it: anything else exists on this device alone.
pub(super) struct Snapshot {
	files: Vec<(PathBuf, u64, Option<SystemTime>)>,
	left_out: usize,
	/// Two names in it may be one on another disk.
	may_collide: bool,
}

impl Snapshot {
	pub(super) async fn of(path: &Path) -> std::io::Result<Self> {
		let tree = if path.is_dir() {
			FolderTree::read(path).await?
		} else {
			FolderTree {
				files: vec![PathBuf::new()],
				..Default::default()
			}
		};
		let may_collide = tree.has_names_that_may_be_one();
		let mut files = Vec::with_capacity(tree.files.len());
		for relative in tree.files {
			// Joining nothing would add a separator to the name of a file.
			let file = if relative.as_os_str().is_empty() {
				path.to_path_buf()
			} else {
				path.join(&relative)
			};
			let meta = tokio::fs::metadata(file).await?;
			files.push((relative, meta.len(), meta.modified().ok()));
		}
		Ok(Self {
			files,
			left_out: tree.left_out,
			may_collide,
		})
	}

	/// The error says why the source has to stay. `kept_apart` says that the receiver never
	/// writes two files of this copy to one place.
	pub(super) async fn is_still(
		&self,
		path: &Path,
		kept_apart: bool,
	) -> std::result::Result<(), String> {
		if path.to_str().is_none() {
			return Err("its name is not valid UTF-8 and was changed on the way".into());
		}
		if self.left_out > 0 {
			return Err(format!(
				"{} links, special files or unreadable names in it were not sent",
				self.left_out
			));
		}
		if self.may_collide && !kept_apart {
			return Err(
				"two names in it may be one on the other device, which runs an older WingDrive"
					.into(),
			);
		}
		let now = Self::of(path).await.map_err(|e| e.to_string())?;
		if now.left_out > 0 || now.files != self.files {
			return Err("it changed while it was being sent".into());
		}
		Ok(())
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	/// The longest names that a filesystem takes, for more items than one message has.
	#[test]
	fn every_message_of_a_long_copy_fits() {
		let names: Vec<String> = (0..4500).map(|n| format!("{n:0>255}")).collect();
		let steps = opening(Path::new("/place"), &names);
		assert_eq!(steps.len(), 3);
		let mut told = Vec::new();
		for step in steps {
			let message = FileTransferMessage::Copy {
				copy_id: Uuid::nil(),
				step: step.clone(),
			};
			assert!(rmp_serde::to_vec(&message).unwrap().len() < frame::MAX_MESSAGE);
			match step {
				CopyStep::Open { landed: names, .. } | CopyStep::Landed { names } => {
					told.extend(names)
				}
				step => panic!("unexpected {step:?}"),
			}
		}
		assert_eq!(told, names);
		assert_eq!(opening(Path::new("/place"), &[]).len(), 1);

		// The answer for as many folders as one request takes, each with the longest path.
		let path = "x".repeat(4096);
		let folders = vec![(path.clone(), path); PATHS_PER_REQUEST];
		let message = FileTransferMessage::CopyAnswer(CopyAnswer::Merged { folders });
		assert!(rmp_serde::to_vec(&message).unwrap().len() < frame::MAX_MESSAGE);
	}

	#[test]
	fn a_name_is_found_in_the_paths_of_every_system() {
		for (folder, path, name) in [
			("/place", "/place/a.txt", "a.txt"),
			("/", "/a.txt", "a.txt"),
			("/place", "/place/\\odd", "\\odd"),
			("C:\\place", "C:\\place/a.txt", "a.txt"),
			("C:\\place", "C:\\place\\a (1).txt", "a (1).txt"),
			("C:\\", "C:\\a.txt", "a.txt"),
			("/link", "/real/a.txt", "a.txt"),
			("/place", "/place 2/a.txt", "a.txt"),
		] {
			assert_eq!(name_in(Path::new(folder), Path::new(path)), name, "{path}");
		}
	}

	#[tokio::test]
	async fn a_moved_source_goes_only_when_all_of_it_was_sent() {
		let dir = tempfile::tempdir().unwrap();
		let folder = dir.path().join("photos");
		std::fs::create_dir_all(folder.join("empty")).unwrap();
		std::fs::write(folder.join("a.jpg"), "a").unwrap();

		for source in [folder.clone(), folder.join("a.jpg")] {
			let before = Snapshot::of(&source).await.unwrap();
			assert_eq!(before.is_still(&source, false).await, Ok(()));
		}

		let before = Snapshot::of(&folder).await.unwrap();
		std::fs::write(folder.join("late.jpg"), "b").unwrap();
		assert!(before.is_still(&folder, false).await.is_err());

		#[cfg(unix)]
		{
			std::os::unix::fs::symlink("a.jpg", folder.join("link")).unwrap();
			let before = Snapshot::of(&folder).await.unwrap();
			assert!(before.is_still(&folder, false).await.is_err());
		}

		#[cfg(target_os = "linux")]
		{
			let folder = dir.path().join("case");
			std::fs::create_dir(&folder).unwrap();
			std::fs::write(folder.join("a.txt"), "1").unwrap();
			std::fs::write(folder.join("A.txt"), "2").unwrap();
			let before = Snapshot::of(&folder).await.unwrap();
			assert!(before.is_still(&folder, false).await.is_err());
			assert_eq!(before.is_still(&folder, true).await, Ok(()));
		}
	}
}
