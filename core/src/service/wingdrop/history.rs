//! What became of the drops of this device, kept on it and never synced.
//!
//! Every drop that ends adds one entry below the data directory: a summary, and
//! next to it one line per file. Entries hold names, paths and sizes, never
//! content, and no library ever sees them. The oldest go first, see
//! [`MAX_ENTRIES`] and [`MAX_AGE`].
//!
//! A drop this device sends and an offer that waits here are also written down
//! when they start, so that a crash leaves an entry even when nothing continues
//! them. An accepted drop has a journal instead, see [`super::resume`].

use std::collections::{HashMap, HashSet};
use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use specta::Type;
use uuid::Uuid;

use super::{
	resume::PAUSED_TTL, Receiving, WingdropCause, WingdropIncoming, WingdropIncomingState,
	WingdropOffer, WingdropOutgoing, WingdropOutgoingState, WingdropState,
};
use crate::context::CoreContext;
use crate::timestamp::Timestamp;

/// How many ended drops are remembered.
pub const MAX_ENTRIES: usize = 500;

/// How long an ended drop is remembered.
pub const MAX_AGE: Duration = Duration::from_secs(90 * 24 * 60 * 60);

/// Most entries one page holds.
const MAX_PAGE: usize = MAX_ENTRIES;

/// Most files one page holds.
const MAX_FILES_PAGE: usize = 1000;

/// How many items a summary names.
const MAX_SUMMARY_ITEMS: usize = 20;

/// Most files kept by name when nothing needs all of them.
const MAX_LISTED_FILES: usize = 10_000;

/// How many retries in a row are followed to the drop they continue.
const MAX_CHAIN: usize = 32;

/// Folders below the data directory.
const HISTORY_DIR: &str = "wingdrop/history";
const OPEN_DIR: &str = "wingdrop/open";

const SUMMARY: &str = "json";
const FILES: &str = "files.jsonl";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum WingdropDirection {
	Sent,
	Received,
}

/// How a drop ended, in the same words for both directions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum WingdropResult {
	Completed,
	Declined,
	/// Nobody answered in time
	Expired,
	/// Someone stopped it, and nothing of it stays on the receiving device
	Cancelled,
	/// It broke off. The files counted as arrived stay on the receiving device
	Failed,
}

/// A top-level file or folder of a drop that ended.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
pub struct WingdropHistoryItem {
	pub name: String,
	pub is_dir: bool,
	/// 1 for a file, the number of files for a folder
	pub file_count: u64,
	pub arrived_files: u64,
	/// Where it is on this device: what was sent, or what arrived. `None` when
	/// nothing arrived
	pub path: Option<String>,
	/// Whether something is at `path` now
	#[serde(default)]
	pub exists: bool,
}

/// A drop that ended.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
pub struct WingdropHistoryEntry {
	pub drop_id: Uuid,
	pub direction: WingdropDirection,
	/// The other device
	pub device_id: Uuid,
	pub device_name: String,
	pub result: WingdropResult,
	/// Why the drop ended without delivering everything
	pub cause: Option<WingdropCause>,
	/// Details of the cause in English, when there are any
	pub reason: Option<String>,
	/// The first items, at most 20 of `item_count`
	pub items: Vec<WingdropHistoryItem>,
	pub item_count: u64,
	pub file_count: u64,
	pub total_bytes: u64,
	/// Files that are on the receiving device since this drop
	pub arrived_files: u64,
	pub arrived_bytes: u64,
	pub started_at: Timestamp,
	pub ended_at: Timestamp,
	/// The drop whose missing files this one sent
	pub continues: Option<Uuid>,
	/// Whether this device can send what did not arrive
	#[serde(default)]
	pub can_retry: bool,
}

/// One file of a drop that ended.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
pub struct WingdropHistoryFile {
	/// Path inside the drop, starting with the name of the item
	pub name: String,
	/// Where it is on this device: what was sent, or what arrived
	pub path: String,
	pub size: u64,
	pub arrived: bool,
	/// Whether a file is at `path` now
	#[serde(default)]
	pub exists: bool,
}

/// One page of the history, newest first.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, Type)]
pub struct WingdropHistoryPage {
	pub entries: Vec<WingdropHistoryEntry>,
	/// Entries of every page
	pub total: u64,
	/// Pass this as `before` for the next page; `None` on the last one
	pub next: Option<Timestamp>,
}

/// One page of the files of a drop, those that did not arrive first.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, Type)]
pub struct WingdropHistoryFiles {
	pub files: Vec<WingdropHistoryFile>,
	/// Files of every page
	pub total: u64,
	/// Files that did not arrive and are not listed. A receiver never hears
	/// the names of files in a folder that did not start.
	pub unlisted: u64,
}

/// What a drop sends again, as [`History::missing`] found it.
#[derive(Debug, PartialEq)]
pub struct Missing {
	pub device_id: Uuid,
	pub sources: Vec<PathBuf>,
	/// The files below `sources` to send, `None` for all of them
	pub only: Option<Vec<PathBuf>>,
}

/// A summary as it is on disk.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct Record {
	pub(super) entry: WingdropHistoryEntry,
	/// What was sent, for another attempt
	sources: Vec<PathBuf>,
	/// Whether the file list names each file that did not arrive
	#[serde(default)]
	every_missing_file: bool,
	/// The job that sends it, and its library
	#[serde(default)]
	job: Option<(Uuid, Uuid)>,
}

/// A drop this device sends, as written down when it starts.
pub struct SentDrop {
	pub drop: WingdropOutgoing,
	pub library_id: Uuid,
	pub items: Vec<super::WingdropItem>,
	/// Where each of `items` is
	pub sources: Vec<PathBuf>,
	pub continues: Option<Uuid>,
}

#[derive(Debug, Default)]
struct Entries {
	/// Set once the data directory is known; without it nothing is written
	data_dir: Option<PathBuf>,
	/// Newest first
	ended: Vec<Record>,
	/// Drops this device started to send, and offers that wait for its answer
	open: HashMap<Uuid, Record>,
}

/// The drops of this device that ended.
#[derive(Debug, Default)]
pub struct History(Mutex<Entries>);

impl Record {
	fn stem(&self) -> String {
		format!(
			"{:014}-{}",
			self.entry.ended_at.timestamp_millis().max(0),
			self.entry.drop_id
		)
	}
}

impl Entries {
	fn path(&self, record: &Record, extension: &str) -> Option<PathBuf> {
		let dir = self.data_dir.as_ref()?.join(HISTORY_DIR);
		Some(dir.join(format!("{}.{extension}", record.stem())))
	}

	fn open_path(&self, drop_id: Uuid) -> Option<PathBuf> {
		let dir = self.data_dir.as_ref()?.join(OPEN_DIR);
		Some(dir.join(format!("{drop_id}.{SUMMARY}")))
	}

	fn remove(&self, record: &Record) {
		// The summary first, as files without one are swept at the next start.
		for extension in [SUMMARY, FILES] {
			if let Some(path) = self.path(record, extension) {
				remove_file(&path);
			}
		}
	}

	/// Drops what is too old, or too many.
	fn prune(&mut self) {
		let oldest = Timestamp::now()
			.checked_sub_signed(::time::Duration::try_from(MAX_AGE).unwrap_or_default());
		let kept = self
			.ended
			.iter()
			.take(MAX_ENTRIES)
			.take_while(|record| Some(record.entry.ended_at) >= oldest)
			.count();
		for record in self.ended.split_off(kept) {
			self.remove(&record);
		}
	}

	fn find(&self, drop_id: Uuid) -> Option<&Record> {
		self.ended
			.iter()
			.find(|record| record.entry.drop_id == drop_id)
	}

	/// A retry takes the place of the drop it continues.
	fn is_continued(&self, drop_id: Uuid) -> bool {
		self.ended
			.iter()
			.chain(self.open.values())
			.any(|record| record.entry.continues == Some(drop_id))
	}

	fn can_retry(&self, entry: &WingdropHistoryEntry) -> bool {
		entry.direction == WingdropDirection::Sent
			&& entry.arrived_files < entry.file_count
			&& !self.is_continued(entry.drop_id)
	}

	fn insert(&mut self, record: Record, files: &[WingdropHistoryFile]) {
		self.forget(record.entry.drop_id);
		if let (Some(summary), Some(list)) =
			(self.path(&record, SUMMARY), self.path(&record, FILES))
		{
			// The summary last, as it is what makes the entry one.
			let written = write_lines(&list, files).and_then(|()| write_json(&summary, &record));
			if let Err(error) = written {
				tracing::warn!(drop_id = %record.entry.drop_id, %error, "A restart will lose the history of this Wingdrop");
			}
		}
		let at = self
			.ended
			.partition_point(|other| other.entry.ended_at > record.entry.ended_at);
		self.ended.insert(at, record);
		self.prune();
	}

	fn forget(&mut self, drop_id: Uuid) {
		if let Some(at) = self
			.ended
			.iter()
			.position(|record| record.entry.drop_id == drop_id)
		{
			let record = self.ended.remove(at);
			self.remove(&record);
		}
	}

	fn begin(&mut self, record: Record) {
		self.forget(record.entry.drop_id);
		if let Some(path) = self.open_path(record.entry.drop_id) {
			if let Err(error) = write_json(&path, &record) {
				tracing::warn!(drop_id = %record.entry.drop_id, %error, "A crash will lose the history of this Wingdrop");
			}
		}
		self.open.insert(record.entry.drop_id, record);
	}

	fn close(&mut self, drop_id: Uuid) -> Option<Record> {
		let record = self.open.remove(&drop_id)?;
		if let Some(path) = self.open_path(drop_id) {
			remove_file(&path);
		}
		Some(record)
	}
}

impl History {
	/// Reads what earlier processes kept below `data_dir`. Does nothing the
	/// second time.
	pub fn load(&self, data_dir: &Path) {
		let mut entries = self.0.lock().unwrap();
		if entries.data_dir.is_some() {
			return;
		}
		entries.data_dir = Some(data_dir.to_path_buf());
		let dir = data_dir.join(HISTORY_DIR);
		entries.ended = read_records(&dir)
			.into_iter()
			// A file that was copied or renamed by hand.
			.filter(|(path, record)| {
				path.file_name() == Some(format!("{}.{SUMMARY}", record.stem()).as_ref())
			})
			.map(|(_, record)| record)
			.collect();
		entries
			.ended
			.sort_by(|a, b| b.entry.ended_at.cmp(&a.entry.ended_at));
		entries.prune();
		remove_lists_without_summary(&dir, &entries.ended);
		for (_, record) in read_records(&data_dir.join(OPEN_DIR)) {
			let (drop_id, direction) = (record.entry.drop_id, record.entry.direction);
			entries.open.insert(drop_id, record);
			// Nothing here continues an offer. Its sender may offer it again.
			if direction == WingdropDirection::Received {
				if let Some(record) = entries.close(drop_id) {
					entries.insert(record, &[]);
				}
			}
		}
	}

	/// The drops that ended before `before`, of `device_id` when one is given.
	///
	/// Looks at the disk, so call it from a blocking thread.
	pub fn page(
		&self,
		device_id: Option<Uuid>,
		before: Option<Timestamp>,
		limit: usize,
	) -> WingdropHistoryPage {
		let mut page = {
			let mut entries = self.0.lock().unwrap();
			entries.prune();
			let of_device: Vec<_> = entries
				.ended
				.iter()
				.filter(|record| device_id.is_none_or(|id| record.entry.device_id == id))
				.collect();
			let mut older = of_device
				.iter()
				.filter(|record| before.is_none_or(|before| record.entry.ended_at < before));
			let page: Vec<_> = older
				.by_ref()
				.take(limit.clamp(1, MAX_PAGE))
				.map(|record| WingdropHistoryEntry {
					can_retry: entries.can_retry(&record.entry),
					..record.entry.clone()
				})
				.collect();
			WingdropHistoryPage {
				next: older
					.next()
					.and(page.last())
					.map(|last: &WingdropHistoryEntry| last.ended_at),
				total: of_device.len() as u64,
				entries: page,
			}
		};
		// Not under the lock: the disk may be slow.
		for entry in &mut page.entries {
			for item in &mut entry.items {
				item.exists = item.path.as_deref().is_some_and(is_there);
			}
			// Nothing left to send. Items past the summary count as there.
			entry.can_retry &= entry.items.iter().any(|item| item.exists)
				|| entry.item_count > entry.items.len() as u64;
		}
		page
	}

	/// The files of a drop that ended, those that did not arrive first.
	/// `arrived` picks one of the two groups. `None` for an unknown drop.
	///
	/// Reads the disk, so call it from a blocking thread.
	pub fn files(
		&self,
		drop_id: Uuid,
		arrived: Option<bool>,
		offset: usize,
		limit: usize,
	) -> Option<WingdropHistoryFiles> {
		let (entry, list) = self.stored_files(drop_id)?;
		let (there, missing): (Vec<_>, Vec<_>) = list.into_iter().partition(|file| file.arrived);
		let unlisted = (entry.file_count - entry.arrived_files.min(entry.file_count))
			.saturating_sub(missing.len() as u64);
		let wanted: Vec<_> = missing
			.into_iter()
			.chain(there)
			.filter(|file| arrived.is_none_or(|arrived| file.arrived == arrived))
			.collect();
		let total = wanted.len() as u64;
		let mut files: Vec<_> = wanted
			.into_iter()
			.skip(offset)
			.take(limit.clamp(1, MAX_FILES_PAGE))
			.collect();
		for file in &mut files {
			file.exists = is_there(&file.path);
		}
		Some(WingdropHistoryFiles {
			files,
			total,
			unlisted,
		})
	}

	fn stored_files(
		&self,
		drop_id: Uuid,
	) -> Option<(WingdropHistoryEntry, Vec<WingdropHistoryFile>)> {
		let (entry, path) = {
			let entries = self.0.lock().unwrap();
			let record = entries.find(drop_id)?;
			(record.entry.clone(), entries.path(record, FILES))
		};
		Some((
			entry,
			path.map(|path| read_lines(&path)).unwrap_or_default(),
		))
	}

	/// Forgets one drop, or all that ended. Touches no file of a drop. Returns
	/// how many entries are gone.
	pub fn clear(&self, drop_id: Option<Uuid>) -> u64 {
		let mut entries = self.0.lock().unwrap();
		let before = entries.ended.len();
		match drop_id {
			Some(drop_id) => entries.forget(drop_id),
			None => {
				for record in std::mem::take(&mut entries.ended) {
					entries.remove(&record);
				}
			}
		}
		(before - entries.ended.len()) as u64
	}

	/// What another attempt at a drop this device sent has to send. `None` when
	/// there is nothing, or another attempt was made already.
	///
	/// Reads the disk, so call it from a blocking thread.
	pub fn missing(&self, drop_id: Uuid) -> Option<Missing> {
		let record = {
			let entries = self.0.lock().unwrap();
			let record = entries.find(drop_id)?;
			if !entries.can_retry(&record.entry) {
				return None;
			}
			record.clone()
		};
		let only = record.every_missing_file.then(|| {
			self.stored_files(drop_id)
				.map(|(_, files)| files)
				.unwrap_or_default()
				.into_iter()
				.filter(|file| !file.arrived)
				.map(|file| PathBuf::from(file.path))
				.collect::<Vec<_>>()
		});
		let sources = match &only {
			Some(files) => record
				.sources
				.into_iter()
				.filter(|source| files.iter().any(|file| file.starts_with(source)))
				.collect(),
			None => record.sources,
		};
		Some(Missing {
			device_id: record.entry.device_id,
			sources,
			only,
		})
	}

	/// Writes down a drop this device is about to offer, or continues.
	pub fn sending(&self, sent: SentDrop) {
		let SentDrop {
			drop,
			library_id,
			sources,
			items,
			continues,
		} = sent;
		let record = Record {
			entry: WingdropHistoryEntry {
				drop_id: drop.drop_id,
				direction: WingdropDirection::Sent,
				device_id: drop.device_id,
				device_name: drop.device_name,
				// What it is when nothing ever says how it ended.
				result: WingdropResult::Failed,
				cause: Some(WingdropCause::Interrupted),
				reason: None,
				item_count: items.len() as u64,
				items: summary_items(&items, |index| {
					Some(sources.get(index)?.to_string_lossy().into_owned())
				}),
				file_count: drop.file_count,
				total_bytes: drop.total_bytes,
				arrived_files: 0,
				arrived_bytes: 0,
				started_at: drop.started_at,
				ended_at: drop.started_at,
				continues,
				can_retry: false,
			},
			sources,
			every_missing_file: false,
			job: Some((library_id, drop.job_id)),
		};
		self.0.lock().unwrap().begin(record);
	}

	/// Writes down an offer that waits for an answer on this device.
	pub(super) fn waiting(&self, offer: &WingdropOffer, started_at: Timestamp) {
		let mut entry = received_entry(offer, started_at);
		entry.cause = Some(WingdropCause::Interrupted);
		self.0.lock().unwrap().begin(Record {
			entry,
			sources: Vec::new(),
			every_missing_file: false,
			job: None,
		});
	}

	/// An offer was accepted, so its journal takes over.
	pub(super) fn accepted(&self, drop_id: Uuid) {
		self.0.lock().unwrap().close(drop_id);
	}

	/// Moves a drop this device sent to the ones that ended. `files` are all of
	/// its files, in the order they are sent, `arrived` how many of them are on
	/// the receiving device. Does nothing for a drop that never started.
	pub fn sent(&self, drop: &WingdropOutgoing, files: &[WingdropHistoryFile], arrived: usize) {
		let result = match drop.state {
			WingdropOutgoingState::Completed => WingdropResult::Completed,
			WingdropOutgoingState::Declined => WingdropResult::Declined,
			WingdropOutgoingState::Expired => WingdropResult::Expired,
			WingdropOutgoingState::Cancelled => WingdropResult::Cancelled,
			_ => WingdropResult::Failed,
		};
		let mut entries = self.0.lock().unwrap();
		let Some(mut record) = entries.close(drop.drop_id) else {
			return;
		};
		let arrived = arrived.min(files.len());
		let entry = &mut record.entry;
		entry.result = result;
		entry.cause = drop.cause;
		entry.reason = drop.reason.clone();
		entry.ended_at = Timestamp::now();
		entry.arrived_files = arrived as u64;
		entry.arrived_bytes = files[..arrived].iter().map(|file| file.size).sum();
		for (item, source) in entry.items.iter_mut().zip(&record.sources) {
			item.arrived_files = files[..arrived]
				.iter()
				.filter(|file| Path::new(&file.path).starts_with(source))
				.count() as u64;
		}
		// Everything can be found again below the sources, but part of it cannot.
		record.every_missing_file =
			arrived < files.len() && (arrived > 0 || entry.continues.is_some());
		let most_missing = if record.every_missing_file {
			usize::MAX
		} else {
			MAX_LISTED_FILES
		};
		let (there, missing) = files.split_at(arrived);
		let list: Vec<_> = there
			.iter()
			.take(MAX_LISTED_FILES)
			.map(|file| (true, file))
			.chain(missing.iter().take(most_missing).map(|file| (false, file)))
			.map(|(arrived, file)| WingdropHistoryFile {
				arrived,
				..file.clone()
			})
			.collect();
		entries.insert(record, &list);
	}

	/// Ends a drop this device was sending when nothing tracks it any more: its
	/// job was cancelled while it was paused, or never came back.
	pub fn abandon(&self, drop_id: Uuid, result: WingdropResult, cause: WingdropCause) -> bool {
		let mut entries = self.0.lock().unwrap();
		let Some(mut record) = entries.close(drop_id) else {
			return false;
		};
		record.entry.result = result;
		record.entry.cause = Some(cause);
		record.entry.ended_at = Timestamp::now();
		entries.insert(record, &[]);
		true
	}

	/// Adds a drop this device received. `kept` is what it had written, when it
	/// stays there.
	pub(super) fn received(
		&self,
		drop: &WingdropIncoming,
		started_at: Timestamp,
		kept: Option<&Receiving>,
	) {
		let offer = &drop.offer;
		let result = match drop.state {
			WingdropIncomingState::Completed => WingdropResult::Completed,
			WingdropIncomingState::Declined => WingdropResult::Declined,
			WingdropIncomingState::Expired => WingdropResult::Expired,
			_ => match drop.cause {
				// The sender counted the time and was first to give up.
				Some(WingdropCause::NoAnswer) => WingdropResult::Expired,
				Some(cause) if cause.is_failure() => WingdropResult::Failed,
				_ => WingdropResult::Cancelled,
			},
		};
		let mut entry = received_entry(offer, started_at);
		entry.result = result;
		entry.cause = drop.cause;
		entry.reason = drop.reason.clone();
		entry.ended_at = Timestamp::now();
		let mut files = Vec::new();
		let written = kept
			.map(|kept| kept.destinations.iter().zip(&kept.items))
			.into_iter()
			.flatten();
		for (index, (destination, written)) in written.enumerate() {
			let name = Path::new(&offer.items[index].name);
			let mut arrived = 0;
			for (path, file) in &written.files {
				if file.landed {
					arrived += 1;
					entry.arrived_bytes += file.size;
				}
				let inner = path.strip_prefix(destination).unwrap_or(Path::new(""));
				let name = if inner.as_os_str().is_empty() {
					name.to_path_buf()
				} else {
					name.join(inner)
				};
				files.push(WingdropHistoryFile {
					name: name.to_string_lossy().into_owned(),
					path: path.to_string_lossy().into_owned(),
					size: file.size,
					arrived: file.landed,
					exists: false,
				});
			}
			entry.arrived_files += arrived;
			if let Some(item) = entry.items.get_mut(index) {
				item.arrived_files = arrived;
				// An empty folder arrives without a file.
				item.path = (arrived > 0 || result == WingdropResult::Completed)
					.then(|| destination.to_string_lossy().into_owned());
			}
		}
		files.sort_by(|a, b| a.arrived.cmp(&b.arrived).then_with(|| a.name.cmp(&b.name)));
		files.truncate(MAX_LISTED_FILES);
		let mut entries = self.0.lock().unwrap();
		entries.close(offer.id);
		entries.insert(
			Record {
				entry,
				sources: Vec::new(),
				every_missing_file: false,
				job: None,
			},
			&files,
		);
	}

	/// An entry of a drop `device_id` sent to this device.
	pub(super) fn received_from(
		&self,
		drop_id: Uuid,
		device_id: Uuid,
	) -> Option<WingdropHistoryEntry> {
		let entries = self.0.lock().unwrap();
		entries
			.find(drop_id)
			.map(|record| &record.entry)
			.filter(|entry| {
				entry.direction == WingdropDirection::Received && entry.device_id == device_id
			})
			.cloned()
	}

	/// What earlier attempts at the drop that `offer` continues left here.
	///
	/// Reads the disk, so call it from a blocking thread.
	pub(super) fn earlier(&self, offer: &WingdropOffer) -> Earlier {
		let mut earlier = Earlier::default();
		let mut next = offer.continues;
		for _ in 0..MAX_CHAIN {
			let Some(drop_id) = next else { break };
			let Some(entry) = self.received_from(drop_id, offer.from_device_id) else {
				break;
			};
			let files = self.stored_files(drop_id).map(|(_, files)| files);
			for file in files.unwrap_or_default().into_iter().filter(|f| f.arrived) {
				let inner = Path::new(&file.name).components().count() - 1;
				let path = PathBuf::from(file.path);
				let Some(root) = path.ancestors().nth(inner) else {
					continue;
				};
				let item = Path::new(&file.name).components().next();
				if let Some(name) = item.and_then(|name| name.as_os_str().to_str()) {
					earlier
						.places
						.entry((name.to_string(), inner > 0))
						.or_insert_with(|| root.to_path_buf());
				}
				earlier.files.entry(path).or_insert(file.size);
			}
			next = entry.continues;
		}
		earlier
	}

	/// Drops written down as being sent that `is_active` does not know, with
	/// their library and job.
	fn unattended(&self, is_active: impl Fn(Uuid) -> bool) -> Vec<(Uuid, Uuid, Uuid, Timestamp)> {
		let entries = self.0.lock().unwrap();
		entries
			.open
			.values()
			.filter(|record| !is_active(record.entry.drop_id))
			.filter_map(|record| {
				let (library_id, job_id) = record.job?;
				Some((
					record.entry.drop_id,
					library_id,
					job_id,
					record.entry.started_at,
				))
			})
			.collect()
	}
}

/// Files of earlier attempts that are still here.
#[derive(Debug, Default)]
pub(super) struct Earlier {
	/// Where an item went, by its name and whether it is a folder
	places: HashMap<(String, bool), PathBuf>,
	/// Files that arrived, with their sizes
	files: HashMap<PathBuf, u64>,
}

impl Earlier {
	/// Where the rest of an item goes: the folder that has its other files, or
	/// the file itself when it arrived after all.
	pub(super) fn place(&self, item: &super::WingdropItem) -> Option<PathBuf> {
		let path = self.places.get(&(item.name.clone(), item.is_dir))?;
		if item.is_dir {
			let there = std::fs::symlink_metadata(path).is_ok_and(|meta| meta.is_dir());
			there.then(|| path.clone())
		} else {
			(item.size > 0 && self.has(path, item.size)).then(|| path.clone())
		}
	}

	/// Whether the file at `path` arrived with an earlier attempt and nobody
	/// touched its size since.
	pub(super) fn has(&self, path: &Path, size: u64) -> bool {
		self.files.get(path) == Some(&size)
			&& std::fs::symlink_metadata(path)
				.is_ok_and(|meta| meta.is_file() && meta.len() == size)
	}
}

/// Ends the drops an earlier process was sending and nothing continues, once at
/// startup, after the jobs of every library are back.
pub async fn settle_interrupted(context: &Arc<CoreContext>) {
	let state = &context.wingdrop;
	let left = state
		.history
		.unattended(|drop_id| state.outgoing_state(drop_id).is_some());
	for (drop_id, library_id, job_id, started_at) in left {
		let waits = match context.get_library(library_id).await {
			// The job continues it, or the user does.
			Some(library) => matches!(
				library.jobs().get_job_info(job_id).await,
				Ok(Some(job)) if !job.status.is_terminal()
			),
			// Its library is not open; the receiver keeps the drop for a while.
			None => {
				let age = Duration::try_from(Timestamp::now() - started_at).unwrap_or_default();
				age < PAUSED_TTL
			}
		};
		if !waits {
			tracing::info!(%drop_id, "A Wingdrop did not survive the restart");
			state
				.history
				.abandon(drop_id, WingdropResult::Failed, WingdropCause::Interrupted);
		}
	}
}

impl WingdropState {
	/// When an offer arrived. Its deadline is set from that.
	pub(super) fn offered_at(&self, offer: &WingdropOffer) -> Timestamp {
		offer
			.expires_at
			.checked_sub_signed(
				::time::Duration::try_from(self.time_to_answer()).unwrap_or_default(),
			)
			.unwrap_or(offer.expires_at)
	}
}

/// A drop of another device that has not ended, as nothing has arrived yet.
fn received_entry(offer: &WingdropOffer, started_at: Timestamp) -> WingdropHistoryEntry {
	WingdropHistoryEntry {
		drop_id: offer.id,
		direction: WingdropDirection::Received,
		device_id: offer.from_device_id,
		device_name: offer.from_device_name.clone(),
		result: WingdropResult::Failed,
		cause: None,
		reason: None,
		items: summary_items(&offer.items, |_| None),
		item_count: offer.items.len() as u64,
		file_count: offer.file_count,
		total_bytes: offer.total_bytes,
		arrived_files: 0,
		arrived_bytes: 0,
		started_at,
		ended_at: started_at,
		continues: offer.continues,
		can_retry: false,
	}
}

fn summary_items(
	items: &[super::WingdropItem],
	path: impl Fn(usize) -> Option<String>,
) -> Vec<WingdropHistoryItem> {
	items
		.iter()
		.take(MAX_SUMMARY_ITEMS)
		.enumerate()
		.map(|(index, item)| WingdropHistoryItem {
			name: item.name.clone(),
			is_dir: item.is_dir,
			file_count: item.file_count,
			arrived_files: 0,
			path: path(index),
			exists: false,
		})
		.collect()
}

fn is_there(path: &str) -> bool {
	std::fs::symlink_metadata(path).is_ok()
}

fn remove_file(path: &Path) {
	if let Err(error) = std::fs::remove_file(path) {
		if error.kind() != std::io::ErrorKind::NotFound {
			tracing::warn!(%error, "Could not remove an entry of the Wingdrop history");
		}
	}
}

/// Creates a file only this user reads, as names say a lot by themselves.
fn create_private(path: &Path) -> std::io::Result<std::fs::File> {
	if let Some(dir) = path.parent() {
		std::fs::create_dir_all(dir)?;
	}
	let mut options = std::fs::OpenOptions::new();
	options.write(true).create(true).truncate(true);
	#[cfg(unix)]
	std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
	options.open(path)
}

/// Writes `value` next to `path` and moves it there, so a crash leaves the old
/// file or the new one.
fn write_json(path: &Path, value: &impl Serialize) -> std::io::Result<()> {
	let draft = path.with_extension("tmp");
	let mut file = create_private(&draft)?;
	file.write_all(&serde_json::to_vec(value)?)?;
	std::mem::drop(file);
	std::fs::rename(&draft, path)
}

fn write_lines(path: &Path, files: &[WingdropHistoryFile]) -> std::io::Result<()> {
	let mut out = std::io::BufWriter::new(create_private(path)?);
	for file in files {
		serde_json::to_writer(&mut out, file)?;
		out.write_all(b"\n")?;
	}
	out.flush()
}

fn read_lines(path: &Path) -> Vec<WingdropHistoryFile> {
	let Ok(file) = std::fs::File::open(path) else {
		return Vec::new();
	};
	std::io::BufReader::new(file)
		.lines()
		.map_while(Result::ok)
		.filter_map(|line| serde_json::from_str(&line).ok())
		.collect()
}

/// Every readable record in `dir`. Others are removed, as nothing can show them.
fn read_records(dir: &Path) -> Vec<(PathBuf, Record)> {
	let Ok(found) = std::fs::read_dir(dir) else {
		return Vec::new();
	};
	found
		.flatten()
		.map(|entry| entry.path())
		.filter(|path| {
			path.extension()
				.is_some_and(|ext| ext == SUMMARY || ext == "tmp")
		})
		.filter_map(|path| {
			let record = std::fs::read(&path)
				.ok()
				.and_then(|text| serde_json::from_slice(&text).ok());
			match record {
				Some(record) if path.extension().is_some_and(|ext| ext == SUMMARY) => {
					Some((path, record))
				}
				_ => {
					tracing::warn!("Removed an unreadable entry of the Wingdrop history");
					remove_file(&path);
					None
				}
			}
		})
		.collect()
}

fn remove_lists_without_summary(dir: &Path, records: &[Record]) {
	let known: HashSet<String> = records
		.iter()
		.map(|record| format!("{}.{FILES}", record.stem()))
		.collect();
	let Ok(found) = std::fs::read_dir(dir) else {
		return;
	};
	for path in found.flatten().map(|entry| entry.path()) {
		let name = path.file_name().unwrap_or_default().to_string_lossy();
		if name.ends_with(FILES) && !known.contains(name.as_ref()) {
			remove_file(&path);
		}
	}
}

#[cfg(test)]
mod tests {
	use super::super::resume::tests::{sized, Receiver};
	use super::super::tests::{folder, offer, offer_of};
	use super::super::{WingdropMessage, WingdropState, STOPPED_RESPONDING};
	use super::*;

	/// A drop this device sends, with the files it consists of.
	fn sending(
		history: &History,
		dir: &Path,
		names: &[&str],
		continues: Option<Uuid>,
	) -> (WingdropOutgoing, Vec<WingdropHistoryFile>) {
		std::fs::create_dir_all(dir.join("set")).unwrap();
		let drop = WingdropOutgoing {
			drop_id: Uuid::new_v4(),
			job_id: Uuid::new_v4(),
			device_id: Uuid::new_v4(),
			device_name: "phone".into(),
			state: WingdropOutgoingState::Sending,
			cause: None,
			reason: None,
			file_count: names.len() as u64,
			total_bytes: 3 * names.len() as u64,
			sent_bytes: 0,
			expires_at: None,
			started_at: Timestamp::now(),
		};
		history.sending(SentDrop {
			drop: drop.clone(),
			library_id: Uuid::new_v4(),
			items: vec![folder("set", drop.total_bytes, drop.file_count)],
			sources: vec![dir.join("set")],
			continues,
		});
		let files = names
			.iter()
			.map(|name| WingdropHistoryFile {
				name: format!("set/{name}"),
				path: dir.join("set").join(name).to_string_lossy().into_owned(),
				size: 3,
				arrived: false,
				exists: false,
			})
			.collect();
		(drop, files)
	}

	fn ended(drop: &WingdropOutgoing, cause: WingdropCause) -> WingdropOutgoing {
		WingdropOutgoing {
			state: WingdropOutgoingState::Failed,
			cause: Some(cause),
			..drop.clone()
		}
	}

	fn loaded(dir: &Path) -> History {
		let history = History::default();
		history.load(dir);
		history
	}

	fn all(history: &History) -> Vec<WingdropHistoryEntry> {
		history.page(None, None, MAX_PAGE).entries
	}

	#[test]
	fn a_partial_drop_sends_only_what_is_missing_and_once() {
		let dir = tempfile::tempdir().unwrap();
		let history = loaded(dir.path());
		let (drop, files) = sending(&history, dir.path(), &["a", "b", "c"], None);
		assert_eq!(all(&history), []);
		history.sent(&ended(&drop, WingdropCause::Unreachable), &files, 1);

		let history = loaded(dir.path());
		let entry = all(&history).remove(0);
		assert_eq!(
			(entry.result, entry.cause, entry.can_retry),
			(
				WingdropResult::Failed,
				Some(WingdropCause::Unreachable),
				true
			)
		);
		assert_eq!((entry.arrived_files, entry.arrived_bytes), (1, 3));
		assert_eq!((entry.file_count, entry.items[0].arrived_files), (3, 1));
		let names = |arrived| {
			let page = history.files(drop.drop_id, arrived, 0, 10).unwrap();
			let names = page.files.into_iter().map(|file| file.name);
			(names.collect::<Vec<_>>(), page.total, page.unlisted)
		};
		assert_eq!(names(Some(true)), (vec!["set/a".into()], 1, 0));
		assert_eq!(
			names(Some(false)),
			(vec!["set/b".into(), "set/c".into()], 2, 0)
		);
		assert_eq!(names(None).0, ["set/b", "set/c", "set/a"]);
		let second = history.files(drop.drop_id, None, 1, 1).unwrap();
		assert_eq!((second.files[0].name.as_str(), second.total), ("set/c", 3));

		let set = dir.path().join("set");
		assert_eq!(
			history.missing(drop.drop_id),
			Some(Missing {
				device_id: drop.device_id,
				sources: vec![set.clone()],
				only: Some(vec![set.join("b"), set.join("c")]),
			})
		);

		// The attempt that continues it takes over, also when it fails again.
		let (retry, files) = sending(&history, dir.path(), &["b", "c"], Some(drop.drop_id));
		assert_eq!(history.missing(drop.drop_id), None);
		history.sent(&ended(&retry, WingdropCause::NotPaired), &files, 0);
		let entries = all(&history);
		assert_eq!(entries[0].drop_id, retry.drop_id);
		assert_eq!((entries[0].can_retry, entries[1].can_retry), (true, false));
		assert_eq!(
			history.missing(retry.drop_id).unwrap().only,
			Some(vec![set.join("b"), set.join("c")])
		);
	}

	#[test]
	fn a_drop_of_which_nothing_arrived_is_sent_from_its_sources() {
		let dir = tempfile::tempdir().unwrap();
		let history = loaded(dir.path());
		let (drop, files) = sending(&history, dir.path(), &["a", "b"], None);
		let declined = WingdropOutgoing {
			state: WingdropOutgoingState::Declined,
			..drop.clone()
		};
		history.sent(&declined, &files, 0);
		assert_eq!(all(&history)[0].result, WingdropResult::Declined);
		assert_eq!(history.missing(drop.drop_id).unwrap().only, None);
		assert!(all(&history)[0].can_retry);
		std::fs::remove_dir(dir.path().join("set")).unwrap();
		assert!(!all(&history)[0].can_retry);

		let (drop, files) = sending(&history, dir.path(), &["a", "b"], None);
		let completed = WingdropOutgoing {
			state: WingdropOutgoingState::Completed,
			..drop.clone()
		};
		history.sent(&completed, &files, 2);
		assert_eq!(history.missing(drop.drop_id), None);
		assert!(!all(&history)[0].can_retry);
		assert_eq!(history.missing(Uuid::new_v4()), None);
	}

	#[test]
	fn pages_follow_each_other_and_old_entries_go() {
		let dir = tempfile::tempdir().unwrap();
		let history = loaded(dir.path());
		let mut ids = Vec::new();
		for _ in 0..MAX_ENTRIES + 5 {
			let (drop, files) = sending(&history, dir.path(), &["a"], None);
			history.sent(&ended(&drop, WingdropCause::Unreachable), &files, 0);
			ids.insert(0, (drop.drop_id, drop.device_id));
		}
		let mut seen = Vec::new();
		let mut before = None;
		loop {
			let page = history.page(None, before, 150);
			assert_eq!(page.total, MAX_ENTRIES as u64);
			seen.extend(page.entries.iter().map(|entry| entry.drop_id));
			before = page.next;
			if before.is_none() {
				break;
			}
		}
		let newest: Vec<_> = ids[..MAX_ENTRIES].iter().map(|(id, _)| *id).collect();
		assert_eq!(seen, newest);
		let of_device = history.page(Some(ids[3].1), None, 10);
		assert_eq!((of_device.total, of_device.next), (1, None));
		assert_eq!(of_device.entries[0].drop_id, ids[3].0);

		let on_disk = || {
			std::fs::read_dir(dir.path().join(HISTORY_DIR))
				.unwrap()
				.count()
		};
		assert_eq!(on_disk(), 2 * MAX_ENTRIES);

		assert_eq!(history.clear(Some(ids[0].0)), 1);
		assert_eq!(history.clear(Some(ids[0].0)), 0);
		assert_eq!(history.clear(None), MAX_ENTRIES as u64 - 1);
		assert_eq!(all(&loaded(dir.path())), []);
	}

	#[test]
	fn an_entry_goes_when_it_gets_too_old() {
		let dir = tempfile::tempdir().unwrap();
		let history = History::default();
		for _ in 0..2 {
			let (drop, files) = sending(&history, dir.path(), &["a"], None);
			history.sent(&ended(&drop, WingdropCause::Unreachable), &files, 0);
		}
		let age = ::time::Duration::try_from(MAX_AGE).unwrap();
		history.0.lock().unwrap().ended[1].entry.ended_at =
			Timestamp::now().checked_sub_signed(age).unwrap();
		assert_eq!(all(&history).len(), 1);
	}

	#[cfg(unix)]
	#[test]
	fn only_the_user_reads_the_files_of_the_history() {
		use std::os::unix::fs::PermissionsExt;
		let dir = tempfile::tempdir().unwrap();
		let history = loaded(dir.path());
		let (drop, files) = sending(&history, dir.path(), &["a"], None);
		history.sent(&ended(&drop, WingdropCause::Unreachable), &files, 0);
		let mut seen = 0;
		for file in std::fs::read_dir(dir.path().join(HISTORY_DIR)).unwrap() {
			let mode = file.unwrap().metadata().unwrap().permissions().mode();
			assert_eq!(mode & 0o777, 0o600);
			seen += 1;
		}
		assert_eq!(seen, 2);
	}

	#[test]
	fn a_crash_leaves_an_entry_and_garbage_does_no_harm() {
		let dir = tempfile::tempdir().unwrap();
		let history = loaded(dir.path());
		let (drop, _) = sending(&history, dir.path(), &["a"], None);
		let kept = dir.path().join(HISTORY_DIR);
		std::fs::create_dir_all(&kept).unwrap();
		std::fs::write(kept.join("00000000000001-x.json"), "{").unwrap();
		std::fs::write(kept.join("00000000000001-x.files.jsonl"), "").unwrap();

		let history = loaded(dir.path());
		assert_eq!(all(&history), []);
		assert_eq!(std::fs::read_dir(&kept).unwrap().count(), 0);
		let left = history.unattended(|_| false);
		assert_eq!((left.len(), left[0].0), (1, drop.drop_id));
		assert_eq!(history.unattended(|id| id == drop.drop_id), []);
		assert!(history.abandon(
			drop.drop_id,
			WingdropResult::Failed,
			WingdropCause::Interrupted
		));
		assert!(!history.abandon(
			drop.drop_id,
			WingdropResult::Cancelled,
			WingdropCause::SenderCancelled
		));
		let entry = all(&loaded(dir.path())).remove(0);
		assert_eq!(entry.cause, Some(WingdropCause::Interrupted));
		assert!(entry.can_retry);
	}

	/// The end of a drop this device received, as its history has it.
	fn result_of(state: &WingdropState, id: Uuid) -> (WingdropResult, Option<WingdropCause>, u64) {
		let entries = all(&state.history);
		let entry = entries.iter().find(|entry| entry.drop_id == id).unwrap();
		assert_eq!(entry.direction, WingdropDirection::Received);
		(entry.result, entry.cause, entry.arrived_files)
	}

	#[test]
	fn an_offer_the_device_could_not_answer_may_come_back() {
		let dir = tempfile::tempdir().unwrap();
		let here = Receiver::new(dir.path());
		let offer = offer_of("a.txt", 3);
		let id = offer.id;
		here.state
			.receive_offer(offer.clone(), here.sender, "laptop".into())
			.unwrap();
		assert_eq!(all(&here.state.history), []);

		let here = here.restarted();
		let interrupted = Some(WingdropCause::Interrupted);
		assert_eq!(
			result_of(&here.state, id),
			(WingdropResult::Failed, interrupted, 0)
		);
		let events = crate::infra::event::EventBus::default();
		let sender = here.sender;
		let ask = |state: &WingdropState| {
			let message = WingdropMessage::Offer(offer.clone());
			state
				.handle_message(sender, "laptop".into(), message, &events, None)
				.0
		};
		assert!(matches!(
			ask(&here.state),
			WingdropMessage::OfferReceived { .. }
		));
		assert_eq!(all(&here.state.history), []);
		here.state.decline(id).unwrap();

		// Declined stays declined, also after a restart.
		let here = here.restarted();
		assert!(matches!(
			ask(&here.state),
			WingdropMessage::Rejected { reason, .. } if reason == super::super::DECLINED
		));
		assert_eq!(
			result_of(&here.state, id),
			(WingdropResult::Declined, None, 0)
		);
	}

	#[test]
	fn the_rest_of_a_drop_joins_the_files_that_arrived() {
		let dir = tempfile::tempdir().unwrap();
		let here = Receiver::new(dir.path());
		let (id, dests) = here.accept(vec![folder("set", 9, 3), sized("note.txt", 4)]);
		here.land(&dests[0].join("a"), b"aaa");
		here.land(&dests[0].join("sub").join("b"), b"bbb");
		here.receive_part(&dests[0].join("c"), 3, 0, b"c");
		let reason = Some(STOPPED_RESPONDING.to_string());
		assert!(here.state.cancel_incoming(id, None, reason));
		assert!(dests[0].join("a").exists() && dests[0].join("sub/b").exists());
		assert_eq!(std::fs::read_dir(&dests[0]).unwrap().count(), 2);
		assert!(!dests[1].exists());
		assert_eq!(
			result_of(&here.state, id),
			(WingdropResult::Failed, Some(WingdropCause::Unreachable), 2)
		);
		let files = here.state.history.files(id, None, 0, 10).unwrap();
		let names: Vec<_> = files
			.files
			.iter()
			.map(|file| (file.name.replace('\\', "/"), file.arrived, file.exists))
			.collect();
		assert_eq!(
			names,
			[
				("set/c".to_string(), false, false),
				("set/a".to_string(), true, true),
				("set/sub/b".to_string(), true, true)
			]
		);
		assert_eq!((files.total, files.unlisted), (3, 1));

		// The sender never heard that b arrived, and offers it once more.
		let rest = vec![folder("set", 6, 2), sized("note.txt", 4)];
		let (second, places) = here.accept_rest(rest.clone(), Some(id));
		assert_eq!(places, dests);
		assert_eq!(
			here.resume(second, &dests[0].join("sub/b"), 3),
			(3, None, true)
		);
		assert_eq!(
			here.resume(second, &dests[0].join("c"), 3),
			(0, None, false)
		);

		// It is known after a restart, too.
		let here = here.restarted();
		here.land(&dests[0].join("c"), b"ccc");
		here.land(&dests[1], b"note");
		here.state.finish(second, here.sender, &[]).unwrap();
		assert_eq!(
			result_of(&here.state, second),
			(WingdropResult::Completed, None, 3)
		);

		// Someone else cannot ask for that place.
		let stranger = Receiver {
			sender: Uuid::new_v4(),
			..here
		};
		let (_, places) = stranger.accept_rest(rest, Some(id));
		assert_ne!(places[0], dests[0]);
	}

	#[test]
	fn stopping_the_rest_keeps_what_an_earlier_drop_brought() {
		let dir = tempfile::tempdir().unwrap();
		let here = Receiver::new(dir.path());
		let (first, dests) = here.accept(vec![folder("set", 6, 2)]);
		here.land(&dests[0].join("a"), b"aaa");
		let reason = Some(STOPPED_RESPONDING.to_string());
		assert!(here.state.cancel_incoming(first, None, reason));

		let (second, _) = here.accept_rest(vec![folder("set", 6, 2)], Some(first));
		assert_eq!(here.resume(second, &dests[0].join("a"), 3), (3, None, true));
		here.land(&dests[0].join("b"), b"bbb");
		let stopped = Some(super::super::CANCELLED_BY_RECEIVER.to_string());
		assert!(here.state.cancel_incoming(second, None, stopped));
		assert!(dests[0].join("a").exists());
		assert!(!dests[0].join("b").exists());
		assert_eq!(
			result_of(&here.state, second),
			(
				WingdropResult::Cancelled,
				Some(WingdropCause::ReceiverCancelled),
				0
			)
		);
		// Clearing the history leaves the files alone.
		assert_eq!(here.state.clear_history(None), 2);
		assert!(dests[0].join("a").exists());
		assert_eq!(here.state.incoming_drops(), []);
	}

	#[test]
	fn a_drop_goes_into_the_folder_named_for_it() {
		let dir = tempfile::tempdir().unwrap();
		let here = Receiver::new(dir.path());
		let (first, dests) = here.accept(vec![folder("set", 6, 2)]);
		here.land(&dests[0].join("a"), b"aaa");
		let reason = Some(STOPPED_RESPONDING.to_string());
		assert!(here.state.cancel_incoming(first, None, reason));

		let mut rest = offer(vec![folder("set", 3, 1)]);
		rest.continues = Some(first);
		let id = rest.id;
		here.state
			.receive_offer(rest, here.sender, "laptop".into())
			.unwrap();
		let in_the_way = dir.path().join("file");
		std::fs::write(&in_the_way, b"").unwrap();
		for unusable in [Path::new("relative"), &in_the_way] {
			assert!(matches!(
				here.state.accept_into(id, unusable),
				Err(super::super::WingdropError::Destination(_))
			));
		}

		// The offer still waits, and does not join the files elsewhere.
		let chosen = dir.path().join("chosen/today");
		let (_, places) = here.state.accept_into(id, &chosen).unwrap();
		assert_eq!(places, [chosen.join("set")]);
	}

	#[test]
	fn a_drop_that_ran_out_of_time_while_the_device_was_off_is_listed() {
		let dir = tempfile::tempdir().unwrap();
		let here = Receiver::new(dir.path());
		let (id, dests) = here.accept(vec![folder("set", 6, 2)]);
		here.land(&dests[0].join("a"), b"aaa");
		let journal = std::fs::read_dir(here.data.join("wingdrop/incoming"))
			.unwrap()
			.next()
			.unwrap()
			.unwrap();
		std::fs::File::options()
			.write(true)
			.open(journal.path())
			.unwrap()
			.set_modified(std::time::SystemTime::now() - 2 * PAUSED_TTL)
			.unwrap();
		let here = here.restarted();
		assert_eq!(
			result_of(&here.state, id),
			(WingdropResult::Failed, Some(WingdropCause::Unreachable), 1)
		);
		assert!(dests[0].join("a").exists());
		assert!(!here.state.has_incoming());
	}

	#[test]
	fn two_items_with_one_name_get_two_places() {
		let dir = tempfile::tempdir().unwrap();
		let here = Receiver::new(dir.path());
		let (first, dests) = here.accept(vec![sized("a.txt", 3), sized("b.txt", 3)]);
		here.land(&dests[0], b"aaa");
		let reason = Some(STOPPED_RESPONDING.to_string());
		assert!(here.state.cancel_incoming(first, None, reason));
		let rest = vec![sized("a.txt", 3), sized("a.txt", 3)];
		let (_, places) = here.accept_rest(rest, Some(first));
		assert_eq!(places[0], dests[0]);
		assert_ne!(places[1], dests[0]);
	}
}
