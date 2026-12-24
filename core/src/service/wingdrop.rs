//! # Wingdrop
//!
//! Send files to a paired device the way AirDrop does: the receiver sees an
//! offer, accepts or declines it, and accepted files land in its Wingdrop
//! folder (Downloads by default).
//!
//! The exchange runs over the messaging protocol, which authenticates the
//! peer by its node, so an offer's sender is the device that sent it, not
//! the one it claims. The files then travel through the file transfer
//! protocol, which only writes inside library locations; an accepted drop
//! grants its sender write access to exactly the paths the receiver chose
//! for it, for no more bytes and files than it offered, and only until the
//! drop ends.
//!
//! 1. Sender → `Offer` (names, sizes) → receiver replies `OfferReceived`.
//! 2. Receiver → `Decision`: declined, or accepted with one destination per
//!    item, reserved on disk under free names so nothing is overwritten.
//!    A device the user trusts (see [`trust`]) is accepted on arrival, under
//!    the same rules.
//! 3. Sender pushes every file to its destination, then sends `Finished`
//!    with the empty folders to create; `Cancelled` from either side stops
//!    the drop. The receiver removes what the drop wrote when someone stopped
//!    it, and keeps the verified files when it failed.
//!
//! A lost connection only pauses an accepted drop, see [`resume`]. What became
//! of a drop stays in the [`history`] of both devices, which also sends what a
//! failed one did not deliver.

mod destination;
pub mod history;
mod outgoing;
pub mod resume;
pub mod trust;

pub use destination::{
	check_destination, current_folder, destination_root, watch_destination, WingdropFolder,
	WingdropFolderSource,
};
use outgoing::{known_cause, Outgoing, NETWORKING_OFF, NO_LONGER_PAIRED, STOPPED_RESPONDING};
pub use outgoing::{
	StopSignal, WingdropCause, WingdropOutgoing, WingdropOutgoingState, CANCELLED_BY_RECEIVER,
	CANCELLED_BY_SENDER, DECLINED, NO_ANSWER, SOURCE_CHANGED,
};
pub(crate) use outgoing::{TURNED_OFF, UNKNOWN_DEVICE};

use std::collections::{HashMap, VecDeque};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant, SystemTime};

use serde::{Deserialize, Serialize};
use specta::Type;
use tokio::sync::oneshot;
use uuid::Uuid;

use crate::infra::event::{Event, EventBus};

/// How long an offer waits for an answer before it expires on both sides.
pub const OFFER_TTL: Duration = Duration::from_secs(5 * 60);

/// An accepted drop that receives no data for this long is abandoned, when its
/// sender cannot continue it. See [`resume::PAUSED_TTL`] for the others.
const ACCEPTED_IDLE_TTL: Duration = Duration::from_secs(30 * 60);

/// Give Finished a chance to supply the empty directory list before sealing verified files.
const FINISH_GRACE: Duration = Duration::from_secs(60);

/// How often unanswered offers and idle drops are looked for while there are any.
const SWEEP_INTERVAL: Duration = Duration::from_secs(2);

/// Most items one offer may list, so a peer cannot fill memory or the screen.
const MAX_ITEMS: usize = 10_000;

/// Most files one offer may announce; each one is tracked until the drop ends.
const MAX_FILES: u64 = 1_000_000;

/// Most empty folders created for one drop.
const MAX_EMPTY_DIRS: usize = 100_000;

/// Longest item name, the limit of the common filesystems.
const MAX_NAME_BYTES: usize = 255;

/// Most drops of one device, and of all devices, waiting or receiving at once.
const MAX_INCOMING_PER_DEVICE: usize = 64;
const MAX_INCOMING: usize = 256;

/// Most items all tracked drops may list together, and those of one device.
const MAX_INCOMING_ITEMS: usize = 5 * MAX_ITEMS;
const MAX_INCOMING_ITEMS_PER_DEVICE: usize = 2 * MAX_ITEMS;

/// Most bytes the waiting and arriving drops of one device may announce.
const MAX_INCOMING_BYTES_PER_DEVICE: u64 = 16 << 40;

/// Free space a drop has to leave when nobody is asked. A trusted device
/// cannot fill the disk by itself; a larger drop waits for an answer.
const AUTO_ACCEPT_SPARE_BYTES: u64 = 1 << 30;

/// How many ended drops are remembered, and how many items each keeps.
const MAX_ENDED: usize = 50;
const MAX_ENDED_ITEMS: usize = 100;

/// How long, and for how many paths, writes of a cancelled drop stay refused.
const REVOKED_TTL: Duration = Duration::from_secs(60 * 60);
const MAX_REVOKED: usize = 2 * MAX_ITEMS;

/// A top-level file or folder in an offer.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
pub struct WingdropItem {
	/// Name only, never a path
	pub name: String,
	pub is_dir: bool,
	/// Bytes of the file, or of every file in the folder
	pub size: u64,
	/// 1 for a file, the number of files for a folder
	pub file_count: u64,
}

/// Files a device wants to send to this one.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
pub struct WingdropOffer {
	pub id: Uuid,
	pub from_device_id: Uuid,
	pub from_device_name: String,
	pub items: Vec<WingdropItem>,
	pub total_bytes: u64,
	pub file_count: u64,
	pub expires_at: crate::timestamp::Timestamp,
	/// Whether this device accepted the offer on arrival, so there is nothing
	/// to ask. Set by the receiver, whatever the sender claims.
	#[serde(default)]
	pub auto_accepted: bool,
	/// Whether the sender continues the drop after a lost connection or a
	/// restart. Versions up to 3.17 do not.
	#[serde(default)]
	pub resumable: bool,
	/// The drop that ended early and whose missing files these are. They go
	/// where the others are
	#[serde(default)]
	pub continues: Option<Uuid>,
}

/// What became of a drop, as clients see it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case", tag = "status")]
pub enum WingdropStatus {
	Accepted,
	/// The sender is out of reach; the drop continues when it is back
	Paused,
	/// Files arrive again
	Resumed,
	Declined,
	Expired,
	Cancelled {
		/// Details of the cause in English, when there are any
		reason: Option<String>,
		cause: Option<WingdropCause>,
	},
	Completed {
		paths: Vec<String>,
	},
}

impl WingdropStatus {
	fn cancelled(reason: Option<String>) -> Self {
		Self::Cancelled {
			cause: reason.as_deref().map(WingdropCause::of),
			reason,
		}
	}
}

/// Where a drop this device receives stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum WingdropIncomingState {
	/// Waiting for an answer on this device
	Pending,
	Receiving,
	/// Accepted, and waiting for the sender to come back
	Paused,
	Completed,
	Declined,
	Expired,
	Cancelled,
}

/// A drop this device receives or received, for clients that missed events.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
pub struct WingdropIncoming {
	/// A drop that ended keeps its first 100 items; the totals stay whole
	pub offer: WingdropOffer,
	pub state: WingdropIncomingState,
	/// Why the drop was cancelled
	pub reason: Option<String>,
	/// The same as something a client can act on
	#[serde(default)]
	pub cause: Option<WingdropCause>,
	/// Where the items land, in offer order; empty until accepted
	pub destinations: Vec<String>,
	/// Files completely received and verified
	pub received_files: u64,
	/// Bytes received so far, of `offer.total_bytes`
	pub received_bytes: u64,
}

/// Messages exchanged inside `messaging::Message::Wingdrop`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum WingdropMessage {
	Offer(WingdropOffer),
	OfferReceived {
		drop_id: Uuid,
		/// How long the receiver waits for an answer. A duration, as the
		/// clocks of two devices differ. 3.17 does not send it.
		#[serde(default, skip_serializing_if = "Option::is_none")]
		expires_in_secs: Option<u64>,
		/// Whether this receiver answers [`WingdropMessage::Resume`]
		#[serde(default)]
		can_resume: bool,
		/// The decision again, when the drop was accepted before
		#[serde(default, skip_serializing_if = "Option::is_none")]
		destinations: Option<Vec<String>>,
	},
	/// One destination per offered item when accepted
	Decision {
		drop_id: Uuid,
		accepted: bool,
		destinations: Vec<String>,
	},
	/// Folders with nothing in them, as (item index, path inside the item)
	Finished {
		drop_id: Uuid,
		empty_dirs: Vec<(usize, String)>,
	},
	Cancelled {
		drop_id: Uuid,
		reason: Option<String>,
	},
	/// Asks where the next transfer of a file of an accepted drop has to
	/// start. Whatever still writes the file is over
	Resume {
		drop_id: Uuid,
		/// Where it goes, as in the transfer of the file
		path: String,
		size: u64,
		/// Send all of it again, dropping what is there
		restart: bool,
	},
	ResumeFrom {
		drop_id: Uuid,
		/// Bytes from the start of the file that are there
		offset: u64,
		/// Digest of the bytes right before `offset`, see
		/// [`resume::digest_before`]
		digest: Option<String>,
		/// The whole file is there and verified
		landed: bool,
	},
	Ack {
		drop_id: Uuid,
	},
	Rejected {
		drop_id: Uuid,
		reason: String,
		/// 3.17 sends only the text
		#[serde(
			default,
			deserialize_with = "known_cause",
			skip_serializing_if = "Option::is_none"
		)]
		cause: Option<WingdropCause>,
	},
}

/// The receiver's answer, delivered to the sending job.
#[derive(Debug, Clone)]
pub enum WingdropDecision {
	Accepted(Vec<String>),
	Declined,
	Cancelled(Option<String>),
}

#[derive(Debug)]
enum IncomingStatus {
	Pending,
	/// Destinations are being reserved on disk
	Accepting,
	Accepted(Receiving),
}

/// What an accepted drop has written so far.
#[derive(Debug)]
struct Receiving {
	destinations: Vec<PathBuf>,
	/// On the wall clock, as it has to outlive the process
	last_activity: SystemTime,
	/// One per offered item
	items: Vec<ReceivedItem>,
	/// Whether clients heard that this drop is paused
	paused: bool,
	/// What the drop it continues left here
	earlier: history::Earlier,
}

#[derive(Debug, Default)]
struct ReceivedItem {
	/// Declared sizes of the files in `files`, never above the offered size
	claimed_bytes: u64,
	files: HashMap<PathBuf, ReceivedFile>,
}

#[derive(Debug)]
struct ReceivedFile {
	size: u64,
	received: u64,
	/// Verified and at its destination
	landed: bool,
	/// Landed with an earlier drop, so this one does not remove it
	kept: bool,
	/// Where it is written until then
	partial: Option<PathBuf>,
	/// Where the next transfer continues the partial
	resume_at: Option<u64>,
	/// Whether a transfer writes it now
	open: bool,
	/// Counts the times the sender started over, so a transfer it gave up on
	/// cannot write any more
	attempt: u32,
}

impl ReceivedFile {
	fn new(size: u64) -> Self {
		Self {
			size,
			received: 0,
			landed: false,
			kept: false,
			partial: None,
			resume_at: None,
			open: false,
			attempt: 0,
		}
	}

	/// Returns the partial it does not need any more.
	fn land(&mut self) -> Option<PathBuf> {
		self.landed = true;
		self.received = self.size;
		self.open = false;
		self.resume_at = None;
		self.partial.take()
	}
}

enum EndReason {
	Explicit,
	Unpaired,
	Idle,
}

impl Receiving {
	fn idle(&self) -> Duration {
		self.last_activity.elapsed().unwrap_or_default()
	}

	/// How long the drop is kept without data.
	fn ttl(&self, offer: &WingdropOffer) -> Duration {
		if offer.resumable {
			resume::PAUSED_TTL
		} else {
			ACCEPTED_IDLE_TTL
		}
	}

	/// Nothing arrives, and no transfer is open that could still bring more.
	fn is_paused(&self) -> bool {
		self.idle() >= resume::PAUSE_AFTER
			&& !self
				.items
				.iter()
				.any(|item| item.files.values().any(|file| file.open))
	}

	fn complete(&self, offer: &WingdropOffer) -> bool {
		offer.items.iter().zip(&self.items).all(|(item, got)| {
			got.files.len() as u64 == item.file_count
				&& got.claimed_bytes == item.size
				&& got.files.values().all(|file| file.landed)
		})
	}

	fn received_files(&self) -> u64 {
		self.items
			.iter()
			.map(|item| item.files.values().filter(|file| file.landed).count() as u64)
			.sum()
	}

	fn received_bytes(&self) -> u64 {
		self.items
			.iter()
			.flat_map(|item| item.files.values())
			.map(|file| file.received)
			.sum()
	}

	/// The item `path` belongs to: the file itself, or anything in a folder.
	fn item_of(&self, offered: &[WingdropItem], path: &Path) -> Option<usize> {
		self.destinations
			.iter()
			.zip(offered)
			.position(|(destination, item)| {
				if item.is_dir {
					path != destination.as_path() && path.starts_with(destination)
				} else {
					path == destination.as_path()
				}
			})
	}
}

#[derive(Debug)]
struct Incoming {
	offer: WingdropOffer,
	status: IncomingStatus,
	/// The pairing it was offered under
	pairing_id: Option<String>,
}

impl Incoming {
	fn view(&self) -> WingdropIncoming {
		let (state, destinations, received_files, received_bytes) = match &self.status {
			IncomingStatus::Pending | IncomingStatus::Accepting => {
				(WingdropIncomingState::Pending, Vec::new(), 0, 0)
			}
			IncomingStatus::Accepted(receiving) => (
				if self.offer.resumable && receiving.is_paused() {
					WingdropIncomingState::Paused
				} else {
					WingdropIncomingState::Receiving
				},
				path_strings(&receiving.destinations),
				receiving.received_files(),
				receiving.received_bytes(),
			),
		};
		WingdropIncoming {
			offer: self.offer.clone(),
			state,
			reason: None,
			cause: None,
			destinations,
			received_files,
			received_bytes,
		}
	}
}

/// Drops this device is sending or receiving.
#[derive(Default)]
pub struct WingdropState {
	/// Devices whose offers are accepted without asking
	pub trust: trust::WingdropTrust,
	/// The drops that ended, also before a restart
	pub history: history::History,
	incoming: Mutex<HashMap<Uuid, Incoming>>,
	/// The last drops that ended, newest first
	ended: Mutex<VecDeque<WingdropIncoming>>,
	outgoing: Mutex<HashMap<Uuid, Outgoing>>,
	/// What clients see of the drops sent, newest first
	sent: Mutex<VecDeque<WingdropOutgoing>>,
	/// Destinations of cancelled drops, by sender, so a file it still pushes
	/// there is refused even when the folder is also a library location
	revoked: Mutex<VecDeque<(Uuid, PathBuf, Instant)>>,
	sweeping: AtomicBool,
	/// Where accepted drops are written down, once a data directory is known
	journal_dir: OnceLock<PathBuf>,
	time_to_answer: OnceLock<Duration>,
}

/// Why an offer, a decision or a file was refused.
#[derive(Debug, thiserror::Error, PartialEq)]
pub enum WingdropError {
	#[error("This drop no longer exists")]
	UnknownDrop,
	#[error("This drop was already answered")]
	AlreadyAnswered,
	#[error("Invalid offer: {0}")]
	InvalidOffer(String),
	#[error("Too many Wingdrops are waiting on this device")]
	TooManyDrops,
	#[error("Could not prepare the destination: {0}")]
	Destination(String),
	#[error("The sender finished before every offered file arrived")]
	Incomplete,
	#[error("This file is not part of the accepted offer: {0}")]
	NotOffered(String),
}

/// Who agreed to a drop, and to what.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Accepted {
	ByUser,
	/// By the user, who named a folder for it
	IntoFolder,
	/// By nobody, as the sender is trusted. Some space has to stay free.
	Automatically,
}

/// Leave to write one file of an accepted drop.
#[derive(Debug, Clone, PartialEq)]
pub struct WriteGrant {
	pub drop_id: Uuid,
	/// The item the file belongs to: the file itself, or its folder
	pub destination: PathBuf,
	/// Where the file goes, with the separators of this device
	pub path: PathBuf,
	/// Which attempt at the file this is
	attempt: u32,
}

/// A drop that ended without anyone asking for it.
#[derive(Debug, PartialEq)]
pub struct Swept {
	pub drop_id: Uuid,
	pub device_id: Uuid,
	pub status: WingdropStatus,
}

/// A name that is one plain path component, safe to join to a folder and to
/// show in a prompt.
fn safe_name(name: &str) -> bool {
	let mut components = Path::new(name).components();
	matches!(components.next(), Some(Component::Normal(_)))
		&& components.next().is_none()
		&& !name.contains(['/', '\\'])
		&& !name.chars().any(char::is_control)
		&& storable(name)
}

/// Whether this system stores a file under exactly this one-component name.
fn storable(name: &str) -> bool {
	name.len() <= MAX_NAME_BYTES && (!cfg!(windows) || valid_on_windows(name))
}

/// Whether Windows would store `name` as given. It opens a device for `CON`,
/// an alternate stream for `a:b`, and drops trailing dots and spaces, any of
/// which could make a new name reach an existing file.
fn valid_on_windows(name: &str) -> bool {
	let stem = name.split('.').next().unwrap_or(name).trim_end();
	let numbered = |prefix: &str| {
		stem.len() > 3
			&& stem
				.get(..3)
				.is_some_and(|s| s.eq_ignore_ascii_case(prefix))
			&& matches!(
				&stem[3..],
				"1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9"
			)
	};
	!name.chars().any(char::is_control)
		&& !name.contains(['<', '>', ':', '"', '|', '?', '*'])
		&& !name.ends_with(['.', ' '])
		&& !["CON", "PRN", "AUX", "NUL", "CONIN$", "CONOUT$"]
			.iter()
			.any(|device| stem.eq_ignore_ascii_case(device))
		&& !numbered("COM")
		&& !numbered("LPT")
}

/// A relative path made only of safe names. Either separator is taken, as the
/// sender may run another system.
pub fn safe_relative(path: &str) -> Option<PathBuf> {
	let mut out = PathBuf::new();
	for part in path.split(['/', '\\']) {
		match part {
			"" | "." if !out.as_os_str().is_empty() => {}
			part if safe_name(part) => out.push(part),
			_ => return None,
		}
	}
	(!out.as_os_str().is_empty()).then_some(out)
}

fn path_strings(paths: &[PathBuf]) -> Vec<String> {
	paths
		.iter()
		.map(|path| path.to_string_lossy().into_owned())
		.collect()
}

/// Refuses `path` when it, or a folder between it and `destination`, is a
/// link or anything else a drop does not create. The peer cannot make links,
/// but a local program could, and following one would leave the destination.
fn check_no_links(destination: &Path, path: &Path) -> Result<(), WingdropError> {
	let refuse = |at: &Path| {
		Err(WingdropError::Destination(format!(
			"{} was changed while receiving",
			at.display()
		)))
	};
	let folders = path
		.ancestors()
		.skip(1)
		.take_while(|folder| folder.starts_with(destination));
	for folder in folders {
		match std::fs::symlink_metadata(folder) {
			Ok(meta) if meta.is_dir() => {}
			Err(e) if e.kind() == std::io::ErrorKind::NotFound && folder != destination => {}
			_ => return refuse(folder),
		}
	}
	match std::fs::symlink_metadata(path) {
		Ok(meta) if !meta.is_file() => refuse(path),
		_ => Ok(()),
	}
}

impl WingdropState {
	pub fn new() -> Self {
		Self::default()
	}

	// ---- receiving ----

	/// Records an offer from an authenticated peer. The peer's identity and
	/// the expiry are set here, never taken from the message.
	pub fn receive_offer(
		&self,
		mut offer: WingdropOffer,
		from_device_id: Uuid,
		from_device_name: String,
	) -> Result<WingdropOffer, WingdropError> {
		let invalid = |reason: &str| Err(WingdropError::InvalidOffer(reason.into()));
		if offer.items.is_empty() {
			return invalid("no items");
		}
		if offer.items.len() > MAX_ITEMS {
			return invalid("too many items");
		}
		let (mut total_bytes, mut file_count) = (0u64, 0u64);
		for item in &mut offer.items {
			if !safe_name(&item.name) {
				return Err(WingdropError::InvalidOffer(format!(
					"unsafe name {:?}",
					item.name.chars().take(80).collect::<String>()
				)));
			}
			if !item.is_dir {
				item.file_count = 1;
			}
			let (Some(bytes), Some(files)) = (
				total_bytes.checked_add(item.size),
				file_count.checked_add(item.file_count),
			) else {
				return invalid("too large");
			};
			(total_bytes, file_count) = (bytes, files);
		}
		if file_count > MAX_FILES {
			return invalid("too many files");
		}
		offer.from_device_id = from_device_id;
		offer.from_device_name = from_device_name;
		offer.total_bytes = total_bytes;
		offer.file_count = file_count;
		offer.auto_accepted = false;
		offer.expires_at = crate::timestamp::Timestamp::now()
			+ ::time::Duration::try_from(self.time_to_answer()).unwrap_or_default();

		let mut incoming = self.incoming.lock().unwrap();
		if let Some(existing) = incoming.get(&offer.id) {
			// A retried request: the same sender may repeat its offer.
			return if existing.offer.from_device_id == from_device_id {
				Ok(existing.offer.clone())
			} else {
				invalid("duplicate drop id")
			};
		}
		let (mut drops, mut device_items, mut device_bytes) = (0, 0, 0u64);
		for drop in incoming
			.values()
			.filter(|drop| drop.offer.from_device_id == from_device_id)
		{
			drops += 1;
			device_items += drop.offer.items.len();
			device_bytes = device_bytes.saturating_add(drop.offer.total_bytes);
		}
		let items: usize = incoming.values().map(|drop| drop.offer.items.len()).sum();
		if drops >= MAX_INCOMING_PER_DEVICE
			|| device_items + offer.items.len() > MAX_INCOMING_ITEMS_PER_DEVICE
			|| device_bytes.saturating_add(total_bytes) > MAX_INCOMING_BYTES_PER_DEVICE
			|| incoming.len() >= MAX_INCOMING
			|| items + offer.items.len() > MAX_INCOMING_ITEMS
		{
			return Err(WingdropError::TooManyDrops);
		}
		self.history.waiting(&offer, self.offered_at(&offer));
		incoming.insert(
			offer.id,
			Incoming {
				offer: offer.clone(),
				status: IncomingStatus::Pending,
				pairing_id: None,
			},
		);
		Ok(offer)
	}

	/// Whether `device_id` already offered this drop, answered or not.
	fn is_known(&self, drop_id: Uuid, device_id: Uuid) -> bool {
		self.incoming_sender(drop_id) == Some(device_id)
			|| self
				.ended
				.lock()
				.unwrap()
				.iter()
				.any(|drop| drop.offer.id == drop_id && drop.offer.from_device_id == device_id)
	}

	/// Offers waiting for an answer, oldest first.
	pub fn pending_offers(&self) -> Vec<WingdropOffer> {
		let now = crate::timestamp::Timestamp::now();
		let mut offers: Vec<_> = self
			.incoming
			.lock()
			.unwrap()
			.values()
			.filter(|drop| matches!(drop.status, IncomingStatus::Pending))
			.filter(|drop| drop.offer.expires_at > now)
			.map(|drop| drop.offer.clone())
			.collect();
		offers.sort_by_key(|offer| offer.expires_at);
		offers
	}

	/// How long an offer waits for an answer here.
	fn time_to_answer(&self) -> Duration {
		self.time_to_answer.get().copied().unwrap_or(OFFER_TTL)
	}

	/// Shortens or extends that, once, before the first offer. For tests.
	#[doc(hidden)]
	pub fn set_time_to_answer(&self, time: Duration) {
		let _ = self.time_to_answer.set(time);
	}

	/// Every drop waiting or receiving, then the last ones that ended, each
	/// group newest first.
	pub fn incoming_drops(&self) -> Vec<WingdropIncoming> {
		let mut drops: Vec<_> = self
			.incoming
			.lock()
			.unwrap()
			.values()
			.map(Incoming::view)
			.collect();
		drops.sort_by_key(|drop| std::cmp::Reverse(drop.offer.expires_at));
		drops.extend(self.ended.lock().unwrap().iter().cloned());
		drops
	}

	/// Remembers how a drop ended.
	fn end(
		&self,
		mut drop: WingdropIncoming,
		state: WingdropIncomingState,
		reason: Option<String>,
		written: Option<&Receiving>,
	) {
		drop.state = state;
		drop.cause = match state {
			WingdropIncomingState::Cancelled => Some(
				reason
					.as_deref()
					.map_or(WingdropCause::Other, WingdropCause::of),
			),
			WingdropIncomingState::Expired => Some(WingdropCause::NoAnswer),
			_ => None,
		};
		drop.reason = reason;
		self.history
			.received(&drop, self.offered_at(&drop.offer), written);
		drop.offer.items.truncate(MAX_ENDED_ITEMS);
		drop.destinations.truncate(MAX_ENDED_ITEMS);
		let mut ended = self.ended.lock().unwrap();
		ended.push_front(drop);
		ended.truncate(MAX_ENDED);
	}

	/// Forgets one drop that ended, or all of them, for every client. Touches
	/// no file of a drop. Returns how many entries of the history are gone.
	pub fn clear_history(&self, drop_id: Option<Uuid>) -> u64 {
		let stays = |id: Uuid| drop_id.is_some_and(|drop_id| drop_id != id);
		self.ended
			.lock()
			.unwrap()
			.retain(|drop| stays(drop.offer.id));
		self.sent
			.lock()
			.unwrap()
			.retain(|drop| drop.state.is_active() || stays(drop.drop_id));
		self.history.clear(drop_id)
	}

	/// Why a new offer of `device_id` cannot be stored in `root`, as the reply
	/// to it. `None` for an offer that can, and for one that is known already.
	///
	/// Touches the disk, so call it from a blocking thread.
	pub(crate) fn refuse_unstorable(
		&self,
		offer: &WingdropOffer,
		device_id: Uuid,
		root: &Path,
	) -> Option<WingdropMessage> {
		if self.is_known(offer.id, device_id) {
			return None;
		}
		let outstanding = outstanding_bytes(&self.incoming.lock().unwrap());
		let bytes = offer
			.items
			.iter()
			.fold(outstanding, |sum, item| sum.saturating_add(item.size));
		let (cause, reason) = destination::why_not(root, bytes)?;
		Some(WingdropMessage::Rejected {
			drop_id: offer.id,
			reason: reason.to_string(),
			cause: Some(cause),
		})
	}

	/// Accepts a pending offer: reserves a free name under `root` for every
	/// item (an empty file or folder, so two drops never pick the same name)
	/// and grants the sender write access there. Returns the sender and the
	/// reserved paths, in item order. A failure leaves the offer pending.
	///
	/// Touches the disk once per item, so call it from a blocking thread.
	pub fn accept(
		&self,
		drop_id: Uuid,
		root: &Path,
	) -> Result<(Uuid, Vec<PathBuf>), WingdropError> {
		self.accept_as(drop_id, root, Accepted::ByUser)
	}

	/// [`Self::accept`], into a folder the user named for this drop. Everything
	/// goes there, also the rest of a drop that has files elsewhere.
	pub fn accept_into(
		&self,
		drop_id: Uuid,
		folder: &Path,
	) -> Result<(Uuid, Vec<PathBuf>), WingdropError> {
		if !destination::is_writable(folder) {
			return Err(WingdropError::Destination(format!(
				"{} is not a folder this device can write to",
				folder.display()
			)));
		}
		self.accept_as(drop_id, folder, Accepted::IntoFolder)
	}

	fn accept_as(
		&self,
		drop_id: Uuid,
		root: &Path,
		how: Accepted,
	) -> Result<(Uuid, Vec<PathBuf>), WingdropError> {
		let automatic = how == Accepted::Automatically;
		let (offer, required_bytes) = {
			let mut incoming = self.incoming.lock().unwrap();
			let outstanding = outstanding_bytes(&incoming);
			let drop = incoming
				.get_mut(&drop_id)
				.ok_or(WingdropError::UnknownDrop)?;
			if !matches!(drop.status, IncomingStatus::Pending) {
				return Err(WingdropError::AlreadyAnswered);
			}
			if drop.offer.expires_at <= crate::timestamp::Timestamp::now() {
				return Err(WingdropError::UnknownDrop);
			}
			drop.status = IncomingStatus::Accepting;
			(
				drop.offer.clone(),
				drop.offer
					.total_bytes
					.saturating_add(outstanding)
					.saturating_add(if automatic {
						AUTO_ACCEPT_SPARE_BYTES
					} else {
						0
					}),
			)
		};

		// The lock is free meanwhile: a slow disk must not stop other drops.
		let (sender, items) = (offer.from_device_id, &offer.items);
		let earlier = match how {
			Accepted::IntoFolder => Default::default(),
			_ => self.history.earlier(&offer),
		};
		let reserved = reserve_all(root, items, &earlier, required_bytes);

		let mut incoming = self.incoming.lock().unwrap();
		let drop = incoming.get_mut(&drop_id);
		let destinations = match (reserved, drop) {
			(Ok(destinations), Some(drop)) => {
				drop.offer.auto_accepted = automatic;
				drop.status = IncomingStatus::Accepted(Receiving {
					destinations: destinations.clone(),
					last_activity: SystemTime::now(),
					items: items.iter().map(|_| ReceivedItem::default()).collect(),
					paused: false,
					earlier,
				});
				self.note_accepted(
					drop.offer.clone(),
					destinations.clone(),
					drop.pairing_id.clone(),
				);
				destinations
			}
			(Ok(destinations), None) => {
				// Cancelled while reserving.
				std::mem::drop(incoming);
				remove_reserved(&destinations, &[], true);
				return Err(WingdropError::UnknownDrop);
			}
			(Err(error), drop) => {
				if let Some(drop) = drop {
					drop.status = IncomingStatus::Pending;
				}
				return Err(error);
			}
		};
		// A name freed by an earlier cancel belongs to this drop now.
		self.revoked
			.lock()
			.unwrap()
			.retain(|(_, path, _)| !destinations.contains(path));
		Ok((sender, destinations))
	}

	/// Declines a pending offer. Returns its sender.
	pub fn decline(&self, drop_id: Uuid) -> Result<Uuid, WingdropError> {
		let mut incoming = self.incoming.lock().unwrap();
		match incoming.get(&drop_id) {
			Some(drop) if matches!(drop.status, IncomingStatus::Pending) => {
				let (from, view) = (drop.offer.from_device_id, drop.view());
				incoming.remove(&drop_id);
				std::mem::drop(incoming);
				self.end(view, WingdropIncomingState::Declined, None, None);
				Ok(from)
			}
			Some(_) => Err(WingdropError::AlreadyAnswered),
			None => Err(WingdropError::UnknownDrop),
		}
	}

	/// Lets `device_id` write one file of `size` bytes at `path` when an
	/// accepted drop covers it. `None` means the path belongs to no drop of
	/// that device, and other rules decide.
	///
	/// The files of an item together may not exceed what the offer announced
	/// for it, in number or in bytes: that is what the user agreed to.
	pub fn begin_file(
		&self,
		device_id: Uuid,
		path: &Path,
		size: u64,
	) -> Option<Result<WriteGrant, WingdropError>> {
		// Windows senders older than 3.18 join everything below the folder with
		// backslashes, which are plain characters here.
		let converted = (cfg!(not(windows)))
			.then(|| path.to_str())
			.flatten()
			.filter(|text| text.contains('\\'))
			.map(|text| PathBuf::from(text.replace('\\', "/")));
		let candidates = std::iter::once(path.to_path_buf()).chain(converted);

		let granted = {
			let mut incoming = self.incoming.lock().unwrap();
			candidates
				.into_iter()
				.find_map(|path| grant_file(&mut incoming, device_id, path, size))?
		};
		// Not under the lock: the disk may be slow.
		Some(granted.and_then(|grant| {
			check_no_links(&grant.destination, &grant.path)?;
			Ok(grant)
		}))
	}

	/// Counts bytes that arrived for a granted file, starting at `offset`. They
	/// keep the drop alive, however long one file takes. Fails once the drop
	/// ended.
	///
	/// Bytes have to follow each other, so that the length of a partial says
	/// how much of it is there.
	pub fn record_bytes(
		&self,
		grant: &WriteGrant,
		offset: u64,
		bytes: u64,
	) -> Result<(), WingdropError> {
		self.with_file(grant, |file| {
			if offset != file.received {
				return Err(WingdropError::NotOffered(format!(
					"{} has a gap at byte {}",
					grant.path.display(),
					file.received
				)));
			}
			file.received = file.received.saturating_add(bytes).min(file.size);
			Ok(())
		})?
	}

	/// Whether a granted file may still be written.
	pub fn check_grant(&self, grant: &WriteGrant) -> Result<(), WingdropError> {
		self.with_file(grant, |_| ())
	}

	/// Takes the destination of a verified file right before it moves there.
	///
	/// A file of a folder is claimed by creating it, which fails when
	/// anything is already there. A top-level file was claimed when the drop
	/// was accepted, and must still be the empty file made then.
	pub fn claim_destination(&self, grant: &WriteGrant) -> Result<(), WingdropError> {
		self.check_grant(grant)?;
		let failed = |e: std::io::Error| {
			WingdropError::Destination(format!("{}: {e}", grant.path.display()))
		};
		check_no_links(&grant.destination, &grant.path)?;
		if grant.path == grant.destination {
			let untouched = std::fs::symlink_metadata(&grant.path)
				.map_err(failed)?
				.len()
				== 0;
			if !untouched {
				return Err(failed(std::io::ErrorKind::AlreadyExists.into()));
			}
			return Ok(());
		}
		std::fs::OpenOptions::new()
			.write(true)
			.create_new(true)
			.open(&grant.path)
			.map(|_| ())
			.map_err(failed)
	}

	/// Records that a granted file is at its destination. Fails when the drop
	/// ended meanwhile, and then the file must not stay.
	pub fn file_landed(&self, grant: &WriteGrant) -> Result<(), WingdropError> {
		let partial = self.with_any_attempt(grant, ReceivedFile::land)?;
		self.note_landed(grant);
		// Only there when the sender started the file over meanwhile.
		if let Some(partial) = partial {
			resume::remove_partial(&partial);
		}
		Ok(())
	}

	/// Removes what a granted file left at its destination when it could not
	/// land there.
	pub fn discard_file(&self, grant: &WriteGrant) {
		let active = self.with_any_attempt(grant, |_| ()).is_ok();
		if active && grant.path == grant.destination {
			// Still reserved for another attempt.
			return;
		}
		let _ = std::fs::remove_file(&grant.path);
		if active {
			return;
		}
		// The cancel could not remove these folders while the file was there.
		let folders = grant.path.ancestors().skip(1);
		for folder in folders.take_while(|folder| folder.starts_with(&grant.destination)) {
			if std::fs::remove_dir(folder).is_err() {
				break;
			}
		}
	}

	/// Changes a granted file and keeps its drop alive. Fails once the drop
	/// ended or the sender started the file over.
	fn with_file<T>(
		&self,
		grant: &WriteGrant,
		act: impl FnOnce(&mut ReceivedFile) -> T,
	) -> Result<T, WingdropError> {
		self.with_any_attempt(grant, |file| {
			(file.attempt == grant.attempt && !file.landed).then(|| act(file))
		})?
		.ok_or(WingdropError::UnknownDrop)
	}

	/// [`Self::with_file`], also for a transfer that is not the latest one.
	fn with_any_attempt<T>(
		&self,
		grant: &WriteGrant,
		act: impl FnOnce(&mut ReceivedFile) -> T,
	) -> Result<T, WingdropError> {
		let mut incoming = self.incoming.lock().unwrap();
		let drop = incoming
			.get_mut(&grant.drop_id)
			.ok_or(WingdropError::UnknownDrop)?;
		let IncomingStatus::Accepted(receiving) = &mut drop.status else {
			return Err(WingdropError::UnknownDrop);
		};
		let index = receiving
			.item_of(&drop.offer.items, &grant.path)
			.ok_or(WingdropError::UnknownDrop)?;
		let file = receiving.items[index]
			.files
			.get_mut(&grant.path)
			.ok_or(WingdropError::UnknownDrop)?;
		receiving.last_activity = SystemTime::now();
		Ok(act(file))
	}

	/// Ends an accepted drop sent by `device_id`, creating its empty folders.
	/// Returns the paths that now hold the drop. A drop that misses files
	/// stays open and fails with `Incomplete`.
	pub fn finish(
		&self,
		drop_id: Uuid,
		device_id: Uuid,
		empty_dirs: &[(usize, String)],
	) -> Result<Vec<PathBuf>, WingdropError> {
		let mut incoming = self.incoming.lock().unwrap();
		match incoming.get(&drop_id) {
			Some(Incoming {
				offer,
				status: IncomingStatus::Accepted(receiving),
				..
			}) if offer.from_device_id == device_id => {
				if !receiving.complete(offer) {
					return Err(WingdropError::Incomplete);
				}
			}
			_ => return Err(WingdropError::UnknownDrop),
		}
		let destinations = self
			.complete(incoming, drop_id)
			.ok_or(WingdropError::UnknownDrop)?;

		for (index, relative) in empty_dirs.iter().take(MAX_EMPTY_DIRS) {
			if let (Some(root), Some(relative)) =
				(destinations.get(*index), safe_relative(relative))
			{
				let folder = root.join(relative);
				// The placeholder child makes the check cover `folder` too.
				if root.is_dir() && check_no_links(root, &folder.join("_")).is_ok() {
					let _ = std::fs::create_dir_all(&folder);
				}
			}
		}
		Ok(destinations)
	}

	/// Moves an accepted drop that has every file to the ones that ended.
	/// Returns the paths that hold it.
	fn complete(
		&self,
		mut incoming: MutexGuard<'_, HashMap<Uuid, Incoming>>,
		drop_id: Uuid,
	) -> Option<Vec<PathBuf>> {
		let drop = incoming.remove(&drop_id)?;
		std::mem::drop(incoming);
		let view = drop.view();
		let IncomingStatus::Accepted(receiving) = drop.status else {
			return None;
		};
		self.end(
			view,
			WingdropIncomingState::Completed,
			None,
			Some(&receiving),
		);
		// Last, so a crash in between finds the drop in one of the two.
		self.forget_journal(drop_id);
		Some(receiving.destinations)
	}

	/// Whether files of an accepted drop are arriving or have arrived, which
	/// proves the sender knows it was accepted.
	fn is_under_way(&self, drop_id: Uuid) -> bool {
		if let Some(drop) = self.incoming.lock().unwrap().get(&drop_id) {
			return matches!(&drop.status, IncomingStatus::Accepted(receiving)
				if receiving.items.iter().any(|item| !item.files.is_empty()));
		}
		self.ended
			.lock()
			.unwrap()
			.iter()
			.any(|drop| drop.offer.id == drop_id && drop.state == WingdropIncomingState::Completed)
	}

	/// Whether `device_id` completed this drop, so repeating its last message
	/// is not an error.
	fn is_completed(&self, drop_id: Uuid, device_id: Uuid) -> bool {
		self.ended.lock().unwrap().iter().any(|drop| {
			drop.offer.id == drop_id
				&& drop.offer.from_device_id == device_id
				&& drop.state == WingdropIncomingState::Completed
		}) || self
			.history
			.received_from(drop_id, device_id)
			.is_some_and(|entry| entry.result == history::WingdropResult::Completed)
	}

	/// Drops an offer or an accepted drop of `device_id`. Removes what it
	/// wrote, except for the files that had arrived when `reason` is a failure.
	/// Returns whether there was one.
	pub fn cancel_incoming(
		&self,
		drop_id: Uuid,
		device_id: Option<Uuid>,
		reason: Option<String>,
	) -> bool {
		self.end_incoming(drop_id, device_id, reason, EndReason::Explicit)
			.is_some()
	}

	/// Recheck activity and completion under the same lock that retires the grant.
	fn end_incoming(
		&self,
		drop_id: Uuid,
		device_id: Option<Uuid>,
		reason: Option<String>,
		cause: EndReason,
	) -> Option<WingdropStatus> {
		let mut incoming = self.incoming.lock().unwrap();
		let drop = incoming.get(&drop_id)?;
		if device_id.is_some_and(|id| drop.offer.from_device_id != id) {
			return None;
		}
		if !matches!(cause, EndReason::Explicit) {
			if let IncomingStatus::Accepted(receiving) = &drop.status {
				let elapsed = receiving.idle();
				if matches!(cause, EndReason::Idle) && elapsed < FINISH_GRACE {
					return None;
				}
				// An empty directory alone has no transfer acknowledgement.
				if drop.offer.file_count > 0 && receiving.complete(&drop.offer) {
					let paths = path_strings(&self.complete(incoming, drop_id)?);
					return Some(WingdropStatus::Completed { paths });
				}
				if matches!(cause, EndReason::Idle) && elapsed < receiving.ttl(&drop.offer) {
					return None;
				}
			} else if matches!(cause, EndReason::Idle) {
				return None;
			}
		}
		let cancelled = incoming.remove(&drop_id)?;
		// Refused before removing, so nothing comes back.
		if let IncomingStatus::Accepted(receiving) = &cancelled.status {
			let now = Instant::now();
			let mut revoked = self.revoked.lock().unwrap();
			revoked.retain(|(_, _, at)| at.elapsed() < REVOKED_TTL);
			revoked.extend(
				receiving
					.destinations
					.iter()
					.map(|path| (cancelled.offer.from_device_id, path.clone(), now)),
			);
			let excess = revoked.len().saturating_sub(MAX_REVOKED);
			revoked.drain(..excess);
		}
		std::mem::drop(incoming);
		let keep = reason
			.as_deref()
			.is_some_and(|reason| WingdropCause::of(reason).keeps_arrived());
		self.end(
			cancelled.view(),
			WingdropIncomingState::Cancelled,
			reason.clone(),
			match &cancelled.status {
				IncomingStatus::Accepted(receiving) if keep => Some(receiving),
				_ => None,
			},
		);
		if let IncomingStatus::Accepted(receiving) = cancelled.status {
			remove_reserved(&receiving.destinations, &receiving.items, keep);
			// Last, so a crash in between still finds what is left to remove.
			self.forget_journal(drop_id);
		}
		Some(WingdropStatus::cancelled(reason))
	}

	/// Whether `path` belonged to a drop of `device_id` that was cancelled.
	pub fn is_revoked(&self, device_id: Uuid, path: &Path) -> bool {
		self.revoked
			.lock()
			.unwrap()
			.iter()
			.any(|(sender, dest, at)| {
				*sender == device_id && at.elapsed() < REVOKED_TTL && path.starts_with(dest)
			})
	}

	/// Ends every drop from or to a device that is no longer paired. Returns
	/// the incoming ones.
	pub fn cancel_device(&self, device_id: Uuid, reason: &str) -> Vec<Swept> {
		let incoming: Vec<Uuid> = self
			.incoming
			.lock()
			.unwrap()
			.iter()
			.filter(|(_, drop)| drop.offer.from_device_id == device_id)
			.map(|(id, _)| *id)
			.collect();
		let outgoing: Vec<Uuid> = self
			.outgoing
			.lock()
			.unwrap()
			.iter()
			.filter(|(_, drop)| drop.device_id == device_id)
			.map(|(id, _)| *id)
			.collect();
		for drop_id in outgoing {
			self.resolve_outgoing(
				drop_id,
				device_id,
				WingdropDecision::Cancelled(Some(reason.to_string())),
			);
		}
		incoming
			.into_iter()
			.filter_map(|drop_id| {
				let status = self.end_incoming(
					drop_id,
					Some(device_id),
					Some(reason.to_string()),
					EndReason::Unpaired,
				)?;
				Some(Swept {
					drop_id,
					device_id,
					status,
				})
			})
			.collect()
	}

	/// The sender of an incoming drop.
	pub fn incoming_sender(&self, drop_id: Uuid) -> Option<Uuid> {
		self.incoming
			.lock()
			.unwrap()
			.get(&drop_id)
			.map(|drop| drop.offer.from_device_id)
	}

	/// Ends offers nobody answered in time and accepted drops that stopped
	/// receiving data. Returns them.
	pub fn sweep(&self) -> Vec<Swept> {
		let now = crate::timestamp::Timestamp::now();
		let (mut expired, mut idle, mut changed) = (Vec::new(), Vec::new(), Vec::new());
		{
			let mut incoming = self.incoming.lock().unwrap();
			for (id, drop) in incoming.iter_mut() {
				match &mut drop.status {
					IncomingStatus::Pending if drop.offer.expires_at <= now => expired.push(*id),
					IncomingStatus::Accepted(receiving) => {
						let paused = drop.offer.resumable && receiving.is_paused();
						if paused != receiving.paused {
							receiving.paused = paused;
							changed.push(Swept {
								drop_id: *id,
								device_id: drop.offer.from_device_id,
								status: if paused {
									WingdropStatus::Paused
								} else {
									WingdropStatus::Resumed
								},
							});
						}
						if receiving.idle() >= FINISH_GRACE {
							idle.push((*id, drop.offer.from_device_id))
						}
					}
					_ => {}
				}
			}
			expired
				.into_iter()
				.filter_map(|id| incoming.remove(&id))
				.map(|drop| (drop.offer.from_device_id, drop.view()))
				.collect::<Vec<_>>()
		}
		.into_iter()
		.map(|(device_id, view)| {
			let drop_id = view.offer.id;
			self.end(view, WingdropIncomingState::Expired, None, None);
			Swept {
				drop_id,
				device_id,
				status: WingdropStatus::Expired,
			}
		})
		.chain(idle.into_iter().filter_map(|(drop_id, device_id)| {
			let reason = Some(STOPPED_RESPONDING.to_string());
			let status = self.end_incoming(drop_id, Some(device_id), reason, EndReason::Idle)?;
			Some(Swept {
				drop_id,
				device_id,
				status,
			})
		}))
		.chain(changed)
		.collect()
	}

	/// Claims the sweeping task; `false` when it already runs.
	fn start_sweeping(&self) -> bool {
		!self.sweeping.swap(true, Ordering::SeqCst)
	}

	/// Gives the sweeping task up when there is nothing left to watch. Decided
	/// under the lock, so an offer arriving now starts a new one.
	fn stop_sweeping_if_idle(&self) -> bool {
		let incoming = self.incoming.lock().unwrap();
		if incoming.is_empty() {
			self.sweeping.store(false, Ordering::SeqCst);
		}
		incoming.is_empty()
	}

	// ---- messages ----

	/// Handles a message from the authenticated peer `from_device`; the
	/// result is the reply to send back. `auto_accept` is the folder for
	/// offers of a peer that needs no answer.
	///
	/// Touches the disk, so call it from a blocking thread.
	pub fn handle_message(
		&self,
		from_device: Uuid,
		from_name: String,
		message: WingdropMessage,
		events: &EventBus,
		auto_accept: Option<PathBuf>,
	) -> (WingdropMessage, Option<AutoAccepted>) {
		match message {
			WingdropMessage::Offer(offer) => {
				let drop_id = offer.id;
				// A retried request, even for a drop answered in between.
				let received = |expires_in_secs| WingdropMessage::OfferReceived {
					drop_id,
					expires_in_secs,
					can_resume: true,
					destinations: self.accepted_destinations(drop_id, from_device),
				};
				if let Some(ended) = self.ended_answer(drop_id, from_device) {
					return (ended, None);
				}
				if self.is_known(drop_id, from_device) {
					return (received(self.time_left(drop_id)), None);
				}
				match self.receive_offer(offer, from_device, from_name) {
					Ok(mut offer) => {
						let auto =
							auto_accept.and_then(|root| self.accept_on_arrival(drop_id, &root));
						offer.auto_accepted = auto.is_some();
						events.emit(Event::WingdropOffered { offer });
						if auto.is_some() {
							emit_status(events, drop_id, WingdropStatus::Accepted);
						}
						(received(Some(self.time_to_answer().as_secs())), auto)
					}
					Err(error) => (rejected(drop_id, error), None),
				}
			}
			WingdropMessage::Decision {
				drop_id,
				accepted,
				destinations,
			} => {
				let decision = if accepted {
					WingdropDecision::Accepted(destinations)
				} else {
					WingdropDecision::Declined
				};
				// The receiver frees what it reserved when nothing will come.
				if self.resolve_outgoing(drop_id, from_device, decision) || !accepted {
					(WingdropMessage::Ack { drop_id }, None)
				} else {
					(rejected(drop_id, WingdropError::UnknownDrop), None)
				}
			}
			WingdropMessage::Finished {
				drop_id,
				empty_dirs,
			} => match self.finish(drop_id, from_device, &empty_dirs) {
				Ok(paths) => {
					emit_status(
						events,
						drop_id,
						WingdropStatus::Completed {
							paths: path_strings(&paths),
						},
					);
					(WingdropMessage::Ack { drop_id }, None)
				}
				Err(_) if self.is_completed(drop_id, from_device) => {
					(WingdropMessage::Ack { drop_id }, None)
				}
				Err(error) => {
					let reason = Some(error.to_string());
					if self.cancel_incoming(drop_id, Some(from_device), reason.clone()) {
						emit_status(events, drop_id, WingdropStatus::cancelled(reason));
					}
					(rejected(drop_id, error), None)
				}
			},
			WingdropMessage::Cancelled { drop_id, reason } => {
				// Either an incoming drop its sender stopped, or an outgoing one
				// the receiver stopped.
				if self.cancel_incoming(drop_id, Some(from_device), reason.clone()) {
					emit_status(events, drop_id, WingdropStatus::cancelled(reason.clone()));
				}
				self.resolve_outgoing(drop_id, from_device, WingdropDecision::Cancelled(reason));
				(WingdropMessage::Ack { drop_id }, None)
			}
			WingdropMessage::Resume {
				drop_id,
				path,
				size,
				restart,
			} => {
				let reply = self
					.resume_file(drop_id, from_device, &path, size, restart)
					.unwrap_or_else(|error| {
						self.ended_answer(drop_id, from_device)
							.unwrap_or_else(|| rejected(drop_id, error))
					});
				(reply, None)
			}
			WingdropMessage::OfferReceived { drop_id, .. }
			| WingdropMessage::ResumeFrom { drop_id, .. }
			| WingdropMessage::Ack { drop_id }
			| WingdropMessage::Rejected { drop_id, .. } => (WingdropMessage::Ack { drop_id }, None),
		}
	}

	/// How a drop of `device_id` ended, for a sender that did not hear it.
	fn ended_answer(&self, drop_id: Uuid, device_id: Uuid) -> Option<WingdropMessage> {
		let entry = self.history.received_from(drop_id, device_id)?;
		let (reason, cause) = match entry.result {
			history::WingdropResult::Completed => return None,
			history::WingdropResult::Declined => (DECLINED.to_string(), WingdropCause::Refused),
			history::WingdropResult::Expired => (NO_ANSWER.to_string(), WingdropCause::NoAnswer),
			// Nobody answered it before this device stopped, so it can be asked again.
			_ if entry.cause == Some(WingdropCause::Interrupted) => return None,
			_ => (
				entry.reason.unwrap_or_default(),
				entry.cause.unwrap_or(WingdropCause::Other),
			),
		};
		Some(WingdropMessage::Rejected {
			drop_id,
			reason,
			cause: Some(cause),
		})
	}

	/// Where an accepted drop of `device_id` goes.
	fn accepted_destinations(&self, drop_id: Uuid, device_id: Uuid) -> Option<Vec<String>> {
		let incoming = self.incoming.lock().unwrap();
		let drop = incoming
			.get(&drop_id)
			.filter(|drop| drop.offer.from_device_id == device_id)?;
		match &drop.status {
			IncomingStatus::Accepted(receiving) => Some(path_strings(&receiving.destinations)),
			_ => None,
		}
	}

	/// Seconds left to answer a pending offer.
	fn time_left(&self, drop_id: Uuid) -> Option<u64> {
		let incoming = self.incoming.lock().unwrap();
		let drop = incoming.get(&drop_id)?;
		let left = drop.offer.expires_at - crate::timestamp::Timestamp::now();
		matches!(drop.status, IncomingStatus::Pending)
			.then(|| u64::try_from(left.whole_seconds()).unwrap_or(0))
	}

	/// Accepts an offer nobody has to answer. When that fails, on a full disk
	/// for example, the offer stays pending and the user is asked.
	fn accept_on_arrival(&self, drop_id: Uuid, root: &Path) -> Option<AutoAccepted> {
		match self.accept_as(drop_id, root, Accepted::Automatically) {
			Ok((device_id, destinations)) => Some(AutoAccepted {
				device_id,
				drop_id,
				destinations,
			}),
			Err(error) => {
				tracing::warn!(%drop_id, %error, "Could not auto-accept a Wingdrop offer");
				None
			}
		}
	}
}

fn rejected(drop_id: Uuid, error: WingdropError) -> WingdropMessage {
	let reason = error.to_string();
	let cause = match error {
		WingdropError::Incomplete => WingdropCause::Incomplete,
		// It gave up on the sender, or lost its data.
		WingdropError::UnknownDrop => WingdropCause::Unreachable,
		_ => WingdropCause::Refused,
	};
	WingdropMessage::Rejected {
		drop_id,
		reason,
		cause: Some(cause),
	}
}

/// What the accepted drops still have to write.
fn outstanding_bytes(incoming: &HashMap<Uuid, Incoming>) -> u64 {
	incoming
		.values()
		.filter_map(|drop| match &drop.status {
			IncomingStatus::Accepted(receiving) => Some(
				drop.offer
					.total_bytes
					.saturating_sub(receiving.received_bytes()),
			),
			_ => None,
		})
		.fold(0, u64::saturating_add)
}

/// Finds the accepted drop of `device_id` that covers `path` and counts the
/// file against its item.
fn grant_file(
	incoming: &mut HashMap<Uuid, Incoming>,
	device_id: Uuid,
	path: PathBuf,
	size: u64,
) -> Option<Result<WriteGrant, WingdropError>> {
	incoming
		.iter_mut()
		.filter(|(_, drop)| drop.offer.from_device_id == device_id)
		.find_map(|(drop_id, drop)| {
			let IncomingStatus::Accepted(receiving) = &mut drop.status else {
				return None;
			};
			let index = receiving.item_of(&drop.offer.items, &path)?;
			let claimed = claim_file(receiving, &drop.offer.items[index], index, &path, size);
			Some(claimed.map(|attempt| WriteGrant {
				attempt,
				drop_id: *drop_id,
				destination: receiving.destinations[index].clone(),
				path: path.clone(),
			}))
		})
}

/// Checks a file against the item it belongs to and starts tracking it.
fn claim_file(
	receiving: &mut Receiving,
	item: &WingdropItem,
	index: usize,
	path: &Path,
	size: u64,
) -> Result<u32, WingdropError> {
	let refuse = |why: &str| {
		Err(WingdropError::NotOffered(format!(
			"{} {why}",
			path.display()
		)))
	};
	let destination = &receiving.destinations[index];
	if item.is_dir {
		let inner = path.strip_prefix(destination).ok();
		let safe = inner.is_some_and(|inner| {
			inner.components().all(
				|part| matches!(part, Component::Normal(name) if name.to_str().is_some_and(storable)),
			)
		});
		if !safe {
			return refuse("has an unsafe name");
		}
	}

	let received = &mut receiving.items[index];
	let (mut claimed, mut count) = (received.claimed_bytes, received.files.len() as u64);
	if let Some(earlier) = received.files.get(path) {
		if earlier.landed {
			return refuse("was already received");
		}
		// A new attempt at a file that did not arrive.
		claimed -= earlier.size;
		count -= 1;
	}
	if count >= item.file_count {
		return refuse("is one more file than offered");
	}
	match claimed.checked_add(size) {
		Some(total) if total <= item.size => received.claimed_bytes = total,
		_ => return refuse("is larger than offered"),
	}
	let file = received
		.files
		.entry(path.to_path_buf())
		.or_insert_with(|| ReceivedFile::new(size));
	if file.size != size {
		// Another file than the partial is of.
		file.resume_at = None;
	}
	file.size = size;
	file.received = 0;
	file.open = false;
	file.attempt += 1;
	let attempt = file.attempt;
	receiving.last_activity = SystemTime::now();
	Ok(attempt)
}

/// An offer accepted on arrival; its decision still has to reach the sender.
#[derive(Debug)]
pub struct AutoAccepted {
	pub device_id: Uuid,
	pub drop_id: Uuid,
	pub destinations: Vec<PathBuf>,
}

/// Why a message had no useful reply.
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum SendError {
	/// The peer answered, and refused
	#[error("{0}")]
	Rejected(String, WingdropCause),
	/// No answer; the peer may or may not have the message
	#[error("could not reach the device: {0}")]
	Unreachable(String),
}

/// Sends `message` to the paired device `device_id` and returns its reply.
pub async fn send_message(
	context: &crate::context::CoreContext,
	device_id: Uuid,
	message: WingdropMessage,
) -> Result<WingdropMessage, SendError> {
	let networking = context
		.get_networking()
		.await
		.ok_or_else(|| SendError::Unreachable(NETWORKING_OFF.to_string()))?;
	let registry = networking.device_registry();
	let peer = registry.read().await.paired_peer(device_id);
	match networking.send_wingdrop(device_id, message).await {
		Ok(WingdropMessage::Rejected { reason, cause, .. }) => {
			let cause = cause.unwrap_or_else(|| match WingdropCause::of(&reason) {
				WingdropCause::Other => WingdropCause::Refused,
				known => known,
			});
			if let (WingdropCause::NotPaired, Some(peer)) = (cause, peer) {
				registry
					.write()
					.await
					.set_known_there(device_id, &peer.pairing_id, false)
					.await;
			}
			Err(SendError::Rejected(reason, cause))
		}
		Ok(reply) => Ok(reply),
		Err(crate::service::network::NetworkingError::DeviceNotFound(_)) => {
			Err(SendError::Rejected(
				"The device is not paired".to_string(),
				WingdropCause::NotPaired,
			))
		}
		Err(error) => Err(SendError::Unreachable(error.to_string())),
	}
}

/// The name a paired device announced, or its UUID.
pub async fn device_name(context: &crate::context::CoreContext, device_id: Uuid) -> String {
	use crate::service::network::device::DeviceState;
	if let Some(networking) = context.get_networking().await {
		let registry = networking.device_registry();
		let registry = registry.read().await;
		if let Some(
			DeviceState::Paired { info, .. }
			| DeviceState::Connected { info, .. }
			| DeviceState::Disconnected { info, .. },
		) = registry.get_device_state(device_id)
		{
			return info.device_name.clone();
		}
	}
	device_id.to_string()
}

/// Tells the sender where the items of an accepted drop go, trying again after
/// each of `retries` while it cannot be reached. A drop its sender never hears
/// about is cancelled, which frees what was reserved for it.
pub async fn confirm_accepted(
	context: &crate::context::CoreContext,
	device_id: Uuid,
	drop_id: Uuid,
	destinations: &[PathBuf],
	retries: &[Duration],
) -> Result<(), SendError> {
	let destinations = path_strings(destinations);
	let mut retries = retries.iter();
	loop {
		let sent = send_decision(context, device_id, drop_id, true, destinations.clone()).await;
		let Err(error) = sent else {
			return Ok(());
		};
		// Only the reply was lost.
		if context.wingdrop.is_under_way(drop_id) {
			return Ok(());
		}
		let gone = context.wingdrop.incoming_sender(drop_id).is_none();
		match (&error, retries.next()) {
			(SendError::Unreachable(reason), Some(wait)) if !gone => {
				tracing::debug!(%drop_id, %reason, "Retrying a Wingdrop decision");
				tokio::time::sleep(*wait).await;
			}
			// Its sender offers the drop again when it is back, and then learns
			// that it was accepted.
			(SendError::Unreachable(_), None)
				if !gone && context.wingdrop.is_resumable(drop_id) =>
			{
				return Ok(());
			}
			_ => {
				let reason = Some(format!("Could not answer the sending device: {error}"));
				cancel(context, drop_id, reason).await;
				return Err(error);
			}
		}
	}
}

/// Waits between attempts to tell a sender its offer was accepted on arrival.
const DECISION_RETRIES: [Duration; 2] = [Duration::from_secs(2), Duration::from_secs(8)];

/// Tells the sender an offer was accepted, on arrival or before a restart. The
/// sender waits for it with nobody watching this device, so a lost connection
/// is tried again.
pub fn spawn_send_decision(context: Arc<crate::context::CoreContext>, auto: AutoAccepted) {
	tokio::spawn(async move {
		if let Err(error) = confirm_accepted(
			&context,
			auto.device_id,
			auto.drop_id,
			&auto.destinations,
			&DECISION_RETRIES,
		)
		.await
		{
			tracing::warn!(drop_id = %auto.drop_id, %error, "Could not send an automatic Wingdrop decision");
		}
	});
}

/// Tells the sender of `drop_id` whether it was accepted, and where to.
pub async fn send_decision(
	context: &crate::context::CoreContext,
	device_id: Uuid,
	drop_id: Uuid,
	accepted: bool,
	destinations: Vec<String>,
) -> Result<(), SendError> {
	send_message(
		context,
		device_id,
		WingdropMessage::Decision {
			drop_id,
			accepted,
			destinations,
		},
	)
	.await
	.map(|_| ())
}

pub fn emit_status(events: &EventBus, drop_id: Uuid, status: WingdropStatus) {
	events.emit(Event::WingdropUpdated { drop_id, status });
}

/// Ends what this device shares with one that is no longer paired: its drops,
/// and its leave to skip the prompt.
pub async fn forget_device(context: &crate::context::CoreContext, device_id: Uuid) {
	// First, as this waits for an offer being accepted under that trust, which
	// the cancelling below then finds.
	match context
		.wingdrop
		.trust
		.forget(&context.key_manager, device_id)
		.await
	{
		Ok(true) => context.events.emit(Event::WingdropTrustChanged {
			device_id,
			auto_accept: false,
		}),
		Ok(false) => {}
		// The grant names the pairing that just ended, so it covers nothing.
		Err(error) => {
			tracing::warn!(%device_id, %error, "Could not remove the Wingdrop trust of an unpaired device")
		}
	}
	let state = context.wingdrop.clone();
	let cancelled =
		tokio::task::spawn_blocking(move || state.cancel_device(device_id, NO_LONGER_PAIRED))
			.await
			.unwrap_or_default();
	for drop in cancelled {
		emit_status(&context.events, drop.drop_id, drop.status);
	}
}

/// Cancels a drop this device receives and tells its clients. Returns whether
/// there was one; the sender is not told.
pub async fn cancel(
	context: &crate::context::CoreContext,
	drop_id: Uuid,
	reason: Option<String>,
) -> bool {
	let (state, why) = (context.wingdrop.clone(), reason.clone());
	let cancelled = tokio::task::spawn_blocking(move || state.cancel_incoming(drop_id, None, why))
		.await
		.unwrap_or(false);
	if cancelled {
		emit_status(&context.events, drop_id, WingdropStatus::cancelled(reason));
	}
	cancelled
}

/// Takes up the drops an earlier process had accepted, once at startup.
pub async fn restore(context: &Arc<crate::context::CoreContext>) {
	let (state, data_dir) = (context.wingdrop.clone(), context.data_dir.clone());
	if let Err(error) = tokio::task::spawn_blocking(move || state.restore(&data_dir)).await {
		tracing::warn!(%error, "Could not restore the Wingdrops that were arriving");
	}
	for accepted in context.wingdrop.unconfirmed() {
		spawn_send_decision(context.clone(), accepted);
	}
	if context.wingdrop.has_incoming() {
		spawn_sweeper(context);
	}
}

/// Watches the drops being received until there are none, ending the ones
/// that expire or stall. Starts at most one task.
pub fn spawn_sweeper(context: &Arc<crate::context::CoreContext>) {
	if !context.wingdrop.start_sweeping() {
		return;
	}
	let context = Arc::downgrade(context);
	tokio::spawn(async move {
		loop {
			tokio::time::sleep(SWEEP_INTERVAL).await;
			// Gone with the core.
			let Some(context) = context.upgrade() else {
				return;
			};
			let state = context.wingdrop.clone();
			let swept = tokio::task::spawn_blocking(move || state.sweep())
				.await
				.unwrap_or_default();
			for drop in swept {
				let ended = match &drop.status {
					WingdropStatus::Cancelled { reason, .. } => Some(reason.clone()),
					// The receiver decides when time is up, so it says so.
					WingdropStatus::Expired => Some(Some(NO_ANSWER.to_string())),
					_ => None,
				};
				if let Some(reason) = ended {
					notify_cancelled(&context, drop.device_id, drop.drop_id, reason);
				}
				emit_status(&context.events, drop.drop_id, drop.status);
			}
			if context.wingdrop.stop_sweeping_if_idle() {
				return;
			}
		}
	});
}

/// How long to wait before telling an unreachable peer again that a drop ended.
const NOTIFY_RETRIES: [Duration; 4] = [
	Duration::from_secs(2),
	Duration::from_secs(10),
	Duration::from_secs(45),
	Duration::from_secs(120),
];

/// Tells a peer a drop stopped, without waiting, and tries again while it is
/// out of reach. A peer that never hears it still ends the drop by itself: the
/// sender when its next file is refused, the receiver when nothing arrives.
pub fn notify_cancelled(
	context: &Arc<crate::context::CoreContext>,
	device_id: Uuid,
	drop_id: Uuid,
	reason: Option<String>,
) {
	let context = context.clone();
	tokio::spawn(async move {
		let message = WingdropMessage::Cancelled { drop_id, reason };
		let mut retries = NOTIFY_RETRIES.iter();
		while let Err(error) = send_message(&context, device_id, message.clone()).await {
			match (&error, retries.next()) {
				(SendError::Unreachable(_), Some(wait)) => tokio::time::sleep(*wait).await,
				_ => {
					tracing::warn!(%drop_id, %error, "Could not tell the peer a Wingdrop stopped");
					return;
				}
			}
		}
	});
}

/// Reserves every item under `root`, or nothing. The rest of a drop that ended
/// early goes where its other files are.
fn reserve_all(
	root: &Path,
	items: &[WingdropItem],
	earlier: &history::Earlier,
	required_bytes: u64,
) -> Result<Vec<PathBuf>, WingdropError> {
	std::fs::create_dir_all(root).map_err(|e| WingdropError::Destination(e.to_string()))?;
	crate::infra::fs::free_space::ensure_space_for(root, required_bytes)
		.map_err(|e| WingdropError::Destination(e.to_string()))?;
	let mut destinations = Vec::with_capacity(items.len());
	for item in items {
		// Two items of one drop may have the same name.
		if let Some(place) = earlier
			.place(item)
			.filter(|place| !destinations.contains(place))
		{
			destinations.push(place);
			continue;
		}
		match reserve(root, &item.name, item.is_dir) {
			Ok(path) => destinations.push(path),
			Err(e) => {
				remove_reserved(&destinations, &[], true);
				return Err(WingdropError::Destination(e.to_string()));
			}
		}
	}
	Ok(destinations)
}

/// Creates an empty file or folder under a free variant of `name` and returns
/// it. Creating it is what claims the name against other drops.
fn reserve(root: &Path, name: &str, is_dir: bool) -> std::io::Result<PathBuf> {
	for _ in 0..64 {
		let path = crate::ops::archive::job::free_path(root, name);
		let created = if is_dir {
			std::fs::create_dir(&path)
		} else {
			std::fs::OpenOptions::new()
				.write(true)
				.create_new(true)
				.open(&path)
				.map(|_| ())
		};
		match created {
			Ok(()) => return Ok(path),
			Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
			Err(e) => return Err(e),
		}
	}
	Err(std::io::ErrorKind::AlreadyExists.into())
}

/// Removes what a drop wrote: files it completed unless `keep` is set, the
/// empty files it reserved, and the folders this leaves empty. Anything else
/// in those folders was put there by someone else and stays.
fn remove_reserved(destinations: &[PathBuf], items: &[ReceivedItem], keep: bool) {
	resume::remove_partials(items);
	let remove_file = |path: &Path| {
		if let Err(error) = std::fs::remove_file(path) {
			if error.kind() != std::io::ErrorKind::NotFound {
				tracing::warn!(path = %path.display(), %error, "Could not remove a cancelled Wingdrop item");
			}
		}
	};
	for (index, destination) in destinations.iter().enumerate() {
		let landed = items
			.get(index)
			.into_iter()
			.flat_map(|item| &item.files)
			.filter(|(_, file)| file.landed && !file.kept && !keep);
		for (path, _) in landed {
			if check_no_links(destination, path).is_ok() {
				remove_file(path);
			}
		}
		match std::fs::symlink_metadata(destination) {
			Ok(meta) if meta.is_dir() => remove_empty_dirs(destination),
			Ok(meta) if meta.is_file() && meta.len() == 0 => remove_file(destination),
			_ => {}
		}
	}
}

/// Removes `root` and every folder below it that holds nothing but folders
/// and partials of transfers. Links are left alone, like any other file.
fn remove_empty_dirs(root: &Path) {
	let mut folders = vec![root.to_path_buf()];
	let mut next = 0;
	while next < folders.len() {
		let entries = std::fs::read_dir(&folders[next]);
		next += 1;
		for entry in entries.into_iter().flatten().flatten() {
			match entry.file_type() {
				Ok(kind) if kind.is_dir() => folders.push(entry.path()),
				Ok(kind) if kind.is_file() => {
					let path = entry.path();
					if crate::service::network::protocol::staged_receive::is_staging_name(&path) {
						let _ = std::fs::remove_file(path);
					}
				}
				_ => {}
			}
		}
	}
	// Parents come before their children, so this empties from the inside.
	for folder in folders.iter().rev() {
		let _ = std::fs::remove_dir(folder);
	}
}

#[cfg(test)]
pub(crate) mod tests {
	use super::*;

	/// A core context without networking that receives into `<dir>/inbox`. Its
	/// own data goes to `<dir>/core`, as a caller may keep a key store in `dir`.
	pub(crate) fn context_receiving_in(dir: &Path) -> Arc<crate::context::CoreContext> {
		let data = dir.join("core");
		std::fs::create_dir_all(&data).unwrap();
		let keys = Arc::new(
			crate::crypto::key_manager::KeyManager::new_with_fallback(
				data.clone(),
				Some(data.join("device_key")),
			)
			.unwrap(),
		);
		let events = Arc::new(EventBus::default());
		let devices = crate::device::DeviceManager::init(&data, keys.clone(), None);
		let volumes = crate::volume::VolumeManager::new(
			Uuid::new_v4(),
			crate::volume::VolumeDetectionConfig::default(),
			events.clone(),
		);
		let mut config = crate::config::AppConfig::default_with_dir(data.clone());
		config.wingdrop.destination = Some(dir.join("inbox"));
		config.save().unwrap();
		Arc::new(crate::context::CoreContext::new(
			events,
			Arc::new(devices.unwrap()),
			None,
			Arc::new(volumes),
			keys,
			data,
		))
	}

	pub(crate) fn offer_of(name: &str, size: u64) -> WingdropOffer {
		let mut file = item(name, false);
		file.size = size;
		offer(vec![file])
	}

	pub(crate) fn offer(items: Vec<WingdropItem>) -> WingdropOffer {
		WingdropOffer {
			id: Uuid::new_v4(),
			from_device_id: Uuid::nil(),
			from_device_name: "spoofed".into(),
			items,
			total_bytes: 0,
			file_count: 0,
			expires_at: crate::timestamp::Timestamp::now(),
			auto_accepted: true,
			resumable: false,
			continues: None,
		}
	}

	pub(crate) fn item(name: &str, is_dir: bool) -> WingdropItem {
		WingdropItem {
			name: name.into(),
			is_dir,
			size: 3,
			file_count: 1,
		}
	}

	pub(crate) fn folder(name: &str, size: u64, file_count: u64) -> WingdropItem {
		WingdropItem {
			name: name.into(),
			is_dir: true,
			size,
			file_count,
		}
	}

	/// A drop of `items` accepted under `root`.
	fn accepted(
		state: &WingdropState,
		sender: Uuid,
		items: Vec<WingdropItem>,
		root: &Path,
	) -> (Uuid, Vec<PathBuf>) {
		let offer = state
			.receive_offer(offer(items), sender, "laptop".into())
			.unwrap();
		let (_, destinations) = state.accept(offer.id, root).unwrap();
		(offer.id, destinations)
	}

	/// Receives one file the way the transfer protocol does.
	fn receive(
		state: &WingdropState,
		sender: Uuid,
		path: &Path,
		content: &str,
	) -> Result<(), WingdropError> {
		let size = content.len() as u64;
		let grant = state
			.begin_file(sender, path, size)
			.expect("the path belongs to a drop")?;
		std::fs::create_dir_all(path.parent().unwrap()).unwrap();
		state.record_bytes(&grant, 0, size)?;
		state.claim_destination(&grant)?;
		std::fs::write(&grant.path, content).unwrap();
		state.file_landed(&grant)
	}

	fn handle(
		state: &WingdropState,
		sender: Uuid,
		message: WingdropMessage,
		auto_accept: Option<PathBuf>,
	) -> (WingdropMessage, Option<AutoAccepted>, Vec<Event>) {
		let events = EventBus::new(64);
		let mut seen = events.subscribe();
		let (reply, auto) =
			state.handle_message(sender, "laptop".into(), message, &events, auto_accept);
		let mut emitted = Vec::new();
		while let Ok(event) = seen.try_recv() {
			emitted.push(event);
		}
		(reply, auto, emitted)
	}

	fn is_rejected(reply: &WingdropMessage) -> bool {
		matches!(reply, WingdropMessage::Rejected { .. })
	}

	#[test]
	fn offers_take_the_authenticated_sender_and_reject_paths() {
		let state = WingdropState::new();
		let sender = Uuid::new_v4();
		let received = state
			.receive_offer(offer(vec![item("a.txt", false)]), sender, "laptop".into())
			.unwrap();
		assert_eq!(received.from_device_id, sender);
		assert_eq!(received.from_device_name, "laptop");
		assert!(!received.auto_accepted, "the sender cannot claim that");
		assert!(received.expires_at > crate::timestamp::Timestamp::now());
		assert_eq!(state.pending_offers().len(), 1);

		let long = "x".repeat(256);
		for bad in [
			"../x",
			"a/b",
			"a\\b",
			"/etc/passwd",
			"..",
			".",
			"",
			"line\nbreak",
			"\u{1b}[2J",
			&long,
		] {
			assert!(
				state
					.receive_offer(offer(vec![item(bad, false)]), sender, "x".into())
					.is_err(),
				"{bad:?}"
			);
		}
	}

	#[test]
	fn names_windows_would_change_are_known() {
		for bad in [
			"CON", "nul.txt", "Com1", "LPT9.log", "aux ", "a:b", "a?", "dot.", "tab\t",
		] {
			assert!(!valid_on_windows(bad), "{bad:?}");
		}
		for good in ["console", "COM10", "com", "comédia", "a.b.txt", ".env"] {
			assert!(valid_on_windows(good), "{good:?}");
		}
	}

	#[test]
	fn offers_are_bounded_in_size_and_number() {
		let state = WingdropState::new();
		let sender = Uuid::new_v4();
		let receive = |items| state.receive_offer(offer(items), sender, "x".into());
		assert!(receive(vec![]).is_err());
		assert!(receive(vec![folder("a", u64::MAX, 1), folder("b", 1, 1)]).is_err());
		assert!(receive(vec![folder("a", 1, u64::MAX), folder("b", 1, 1)]).is_err());
		assert!(receive(vec![folder("a", 1, MAX_FILES + 1)]).is_err());
		assert!(receive(vec![item("a", false); MAX_ITEMS + 1]).is_err());

		let mut lying = item("a", false);
		lying.file_count = 900;
		assert_eq!(receive(vec![lying]).unwrap().file_count, 1);
		for _ in 1..MAX_INCOMING_PER_DEVICE {
			receive(vec![item("a", false)]).unwrap();
		}
		assert_eq!(
			receive(vec![item("a", false)]),
			Err(WingdropError::TooManyDrops)
		);
		// One noisy device does not lock the others out.
		assert!(state
			.receive_offer(offer(vec![item("a", false)]), Uuid::new_v4(), "y".into())
			.is_ok());

		// Nor with few drops that list many items or announce many bytes.
		let state = WingdropState::new();
		let receive = |items, from| state.receive_offer(offer(items), from, "x".into());
		let (lists, bytes, other) = (Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4());
		for _ in 0..MAX_INCOMING_ITEMS_PER_DEVICE / MAX_ITEMS {
			receive(vec![item("a", false); MAX_ITEMS], lists).unwrap();
		}
		receive(vec![folder("a", MAX_INCOMING_BYTES_PER_DEVICE, 1)], bytes).unwrap();
		for sender in [lists, bytes] {
			assert_eq!(
				receive(vec![item("a", false)], sender),
				Err(WingdropError::TooManyDrops)
			);
		}
		assert!(receive(vec![item("a", false)], other).is_ok());
	}

	#[test]
	fn accepting_reserves_free_names_and_grants_only_them() {
		let dir = tempfile::tempdir().unwrap();
		std::fs::write(dir.path().join("a.txt"), "old").unwrap();
		let state = WingdropState::new();
		let (sender, other) = (Uuid::new_v4(), Uuid::new_v4());
		let (id, dests) = accepted(
			&state,
			sender,
			vec![item("a.txt", false), item("photos", true)],
			dir.path(),
		);
		assert_eq!(dests[0], dir.path().join("a 2.txt"));
		assert_eq!(dests[1], dir.path().join("photos"));
		assert_eq!(
			state.accept(id, dir.path()),
			Err(WingdropError::AlreadyAnswered)
		);

		assert!(state.begin_file(other, &dests[0], 3).is_none());
		assert!(state.begin_file(sender, &dests[1], 3).is_none());
		assert!(state
			.begin_file(sender, &dir.path().join("a.txt"), 3)
			.is_none());
		for escape in ["../a.txt", "x/../../a.txt"] {
			assert!(
				!matches!(
					state.begin_file(sender, &dests[1].join(escape), 3),
					Some(Ok(_))
				),
				"{escape}"
			);
		}

		receive(&state, sender, &dests[0], "new").unwrap();
		receive(&state, sender, &dests[1].join("2024/x.jpg"), "jpg").unwrap();
		let paths = state
			.finish(
				id,
				sender,
				&[
					(1, "empty/inside".into()),
					(1, "from\\windows".into()),
					(1, "../escape".into()),
					(9, "nowhere".into()),
				],
			)
			.unwrap();
		assert_eq!(paths, dests);
		assert!(dests[1].join("empty/inside").is_dir());
		assert!(dests[1].join("from/windows").is_dir());
		assert!(!dir.path().join("escape").exists());
		assert!(state.begin_file(sender, &dests[0], 3).is_none());
		assert_eq!(
			std::fs::read_to_string(dir.path().join("a.txt")).unwrap(),
			"old"
		);
	}

	#[test]
	fn a_drop_receives_no_more_than_it_offered() {
		let dir = tempfile::tempdir().unwrap();
		let state = WingdropState::new();
		let sender = Uuid::new_v4();
		let (_, dests) = accepted(
			&state,
			sender,
			vec![folder("photos", 10, 2), item("a.txt", false)],
			dir.path(),
		);
		let begin = |path: &Path, size| state.begin_file(sender, path, size).unwrap();
		assert!(begin(&dests[1], 4).is_err(), "larger than the item");
		assert!(begin(&dests[0].join("big"), 11).is_err());

		receive(&state, sender, &dests[0].join("one"), "123456").unwrap();
		assert!(
			begin(&dests[0].join("two"), 5).is_err(),
			"past the folder's total"
		);
		assert!(begin(&dests[0].join("two"), 4).is_ok());
		assert!(
			begin(&dests[0].join("two"), 3).is_ok(),
			"a new attempt replaces the first"
		);
		assert!(
			begin(&dests[0].join("three"), 0).is_err(),
			"one file too many"
		);
		assert!(
			begin(&dests[0].join("one"), 1).is_err(),
			"already received files are not replaced"
		);
	}

	#[test]
	fn files_already_there_are_never_replaced() {
		let dir = tempfile::tempdir().unwrap();
		let state = WingdropState::new();
		let sender = Uuid::new_v4();
		let (_, dests) = accepted(
			&state,
			sender,
			vec![item("a.txt", false), folder("photos", 9, 3)],
			dir.path(),
		);
		// Someone on this device puts files where the drop is about to write.
		std::fs::write(&dests[0], "mine").unwrap();
		std::fs::write(dests[1].join("b.jpg"), "mine").unwrap();
		assert!(receive(&state, sender, &dests[0], "new").is_err());
		assert!(receive(&state, sender, &dests[1].join("b.jpg"), "new").is_err());
		assert_eq!(std::fs::read_to_string(&dests[0]).unwrap(), "mine");
		assert_eq!(
			std::fs::read_to_string(dests[1].join("b.jpg")).unwrap(),
			"mine"
		);
	}

	#[cfg(unix)]
	#[test]
	fn links_inside_a_destination_are_not_followed() {
		let dir = tempfile::tempdir().unwrap();
		let outside = tempfile::tempdir().unwrap();
		let state = WingdropState::new();
		let sender = Uuid::new_v4();
		let (id, dests) = accepted(
			&state,
			sender,
			vec![folder("photos", 9, 3), item("a.txt", false)],
			dir.path(),
		);
		std::os::unix::fs::symlink(outside.path(), dests[0].join("out")).unwrap();
		std::fs::remove_file(&dests[1]).unwrap();
		std::os::unix::fs::symlink(outside.path().join("new"), &dests[1]).unwrap();
		for path in [
			dests[0].join("out/x"),
			dests[0].join("out"),
			dests[1].clone(),
		] {
			assert!(
				matches!(state.begin_file(sender, &path, 3), Some(Err(_))),
				"{}",
				path.display()
			);
		}

		// Swapped between the start and the end of a file.
		let grant = state
			.begin_file(sender, &dests[0].join("later/x"), 3)
			.unwrap()
			.unwrap();
		std::os::unix::fs::symlink(outside.path(), dests[0].join("later")).unwrap();
		assert!(state.claim_destination(&grant).is_err());

		assert!(state.cancel_incoming(id, Some(sender), None));
		assert!(outside.path().exists());
		assert_eq!(std::fs::read_dir(outside.path()).unwrap().count(), 0);
	}

	#[cfg(unix)]
	#[test]
	fn paths_joined_by_an_older_windows_sender_are_understood() {
		let dir = tempfile::tempdir().unwrap();
		let state = WingdropState::new();
		let sender = Uuid::new_v4();
		let (_, dests) = accepted(&state, sender, vec![folder("photos", 9, 3)], dir.path());
		let joined = |inner: &str| PathBuf::from(format!("{}\\{inner}", dests[0].display()));
		let grant = state
			.begin_file(sender, &joined("2024\\x.jpg"), 3)
			.unwrap()
			.unwrap();
		assert_eq!(grant.path, dests[0].join("2024/x.jpg"));
		assert!(!matches!(
			state.begin_file(sender, &joined("..\\..\\x.jpg"), 3),
			Some(Ok(_))
		));
	}

	#[test]
	fn cancelling_removes_only_what_the_drop_wrote() {
		let dir = tempfile::tempdir().unwrap();
		let state = WingdropState::new();
		let sender = Uuid::new_v4();
		let (id, dests) = accepted(
			&state,
			sender,
			vec![
				folder("photos", 9, 3),
				folder("mixed", 9, 3),
				item("a.txt", false),
			],
			dir.path(),
		);
		receive(&state, sender, &dests[0].join("in/x.jpg"), "jpg").unwrap();
		receive(&state, sender, &dests[1].join("y.jpg"), "jpg").unwrap();
		std::fs::write(dests[1].join("mine.txt"), "mine").unwrap();
		let partial = dests[0].join(format!(".wing-part-{}", Uuid::new_v4().simple()));
		std::fs::write(&partial, "half").unwrap();

		assert!(!state.cancel_incoming(id, Some(Uuid::new_v4()), None));
		assert!(dests[0].exists());
		assert!(state.cancel_incoming(id, Some(sender), None));
		assert!(!dests[0].exists());
		assert!(!dests[2].exists());
		assert!(!dests[1].join("y.jpg").exists());
		assert_eq!(
			std::fs::read_to_string(dests[1].join("mine.txt")).unwrap(),
			"mine"
		);

		assert!(state.is_revoked(sender, &dests[0].join("late.jpg")));
		assert!(!state.is_revoked(Uuid::new_v4(), &dests[0].join("late.jpg")));
		assert!(!state.is_revoked(sender, &dir.path().join("other")));
	}

	#[test]
	fn a_file_that_lands_after_the_cancel_does_not_stay() {
		let dir = tempfile::tempdir().unwrap();
		let state = WingdropState::new();
		let sender = Uuid::new_v4();
		let (id, dests) = accepted(&state, sender, vec![folder("photos", 9, 3)], dir.path());
		let path = dests[0].join("in/x.jpg");
		let grant = state.begin_file(sender, &path, 3).unwrap().unwrap();
		std::fs::create_dir_all(path.parent().unwrap()).unwrap();
		state.claim_destination(&grant).unwrap();
		assert!(state.cancel_incoming(id, Some(sender), None));
		std::fs::write(&path, "jpg").unwrap();
		assert_eq!(state.file_landed(&grant), Err(WingdropError::UnknownDrop));
		state.discard_file(&grant);
		assert!(!dests[0].exists());
		assert!(state.record_bytes(&grant, 0, 1).is_err());
	}

	#[test]
	fn a_cancelled_name_can_be_sent_again() {
		let dir = tempfile::tempdir().unwrap();
		let state = WingdropState::new();
		let sender = Uuid::new_v4();
		let (id, first) = accepted(&state, sender, vec![item("a.txt", false)], dir.path());
		assert!(state.cancel_incoming(id, Some(sender), None));
		assert!(state.is_revoked(sender, &first[0]));

		let (_, second) = accepted(&state, sender, vec![item("a.txt", false)], dir.path());
		assert_eq!(first, second);
		assert!(!state.is_revoked(sender, &second[0]));
		receive(&state, sender, &second[0], "new").unwrap();
	}

	#[test]
	fn a_drop_ends_only_when_every_file_arrived() {
		let dir = tempfile::tempdir().unwrap();
		let state = WingdropState::new();
		let sender = Uuid::new_v4();
		let (id, dests) = accepted(&state, sender, vec![folder("photos", 6, 2)], dir.path());
		receive(&state, sender, &dests[0].join("x"), "123").unwrap();
		let finished = || WingdropMessage::Finished {
			drop_id: id,
			empty_dirs: vec![],
		};
		let (reply, _, events) = handle(&state, sender, finished(), None);
		assert!(is_rejected(&reply));
		assert!(matches!(
			events[..],
			[Event::WingdropUpdated {
				status: WingdropStatus::Cancelled { .. },
				..
			}]
		));
		assert!(!dests[0].exists());

		let (id, dests) = accepted(&state, sender, vec![item("a", false)], dir.path());
		receive(&state, sender, &dests[0], "123").unwrap();
		let finished = || WingdropMessage::Finished {
			drop_id: id,
			empty_dirs: vec![],
		};
		// Another device cannot end it, and the sender may repeat itself.
		assert!(is_rejected(
			&handle(&state, Uuid::new_v4(), finished(), None).0
		));
		let (reply, _, events) = handle(&state, sender, finished(), None);
		assert!(matches!(reply, WingdropMessage::Ack { .. }));
		assert_eq!(events.len(), 1);
		let (reply, _, events) = handle(&state, sender, finished(), None);
		assert!(matches!(reply, WingdropMessage::Ack { .. }));
		assert!(events.is_empty());
		assert!(dests[0].exists());
	}

	#[test]
	fn auto_accept_answers_on_arrival_and_falls_back_to_asking() {
		let dir = tempfile::tempdir().unwrap();
		let state = WingdropState::new();
		let sender = Uuid::new_v4();
		let first = offer(vec![item("a.txt", false)]);
		let (reply, auto, events) = handle(
			&state,
			sender,
			WingdropMessage::Offer(first.clone()),
			Some(dir.path().to_path_buf()),
		);
		assert!(matches!(reply, WingdropMessage::OfferReceived { .. }));
		let auto = auto.unwrap();
		assert_eq!(auto.device_id, sender);
		assert_eq!(auto.destinations, [dir.path().join("a.txt")]);
		assert!(matches!(
			&events[..],
			[
				Event::WingdropOffered { offer },
				Event::WingdropUpdated { status: WingdropStatus::Accepted, .. },
			] if offer.auto_accepted
		));
		assert!(state.pending_offers().is_empty());
		assert!(state.incoming_drops()[0].offer.auto_accepted);

		// A repeated offer is the same drop, not a second copy.
		let (reply, auto, events) = handle(
			&state,
			sender,
			WingdropMessage::Offer(first),
			Some(dir.path().to_path_buf()),
		);
		assert!(matches!(reply, WingdropMessage::OfferReceived { .. }));
		assert!(auto.is_none() && events.is_empty());

		// The folder cannot be created, so the user is asked.
		let (_, auto, events) = handle(
			&state,
			sender,
			WingdropMessage::Offer(offer(vec![item("b.txt", false)])),
			Some(dir.path().join("a.txt")),
		);
		assert!(auto.is_none());
		assert!(matches!(
			&events[..],
			[Event::WingdropOffered { offer }] if !offer.auto_accepted
		));
		assert_eq!(state.pending_offers().len(), 1);

		// Neither is a drop that would leave the disk full.
		let free = crate::infra::fs::free_space::available_bytes(dir.path()).unwrap();
		let mut large = item("large.bin", false);
		large.size = free.saturating_sub(AUTO_ACCEPT_SPARE_BYTES / 2);
		let (_, auto, _) = handle(
			&state,
			sender,
			WingdropMessage::Offer(offer(vec![large])),
			Some(dir.path().to_path_buf()),
		);
		assert!(auto.is_none());
		assert!(!dir.path().join("large.bin").exists());

		// Without the leave to skip it, always.
		let (_, auto, _) = handle(
			&state,
			sender,
			WingdropMessage::Offer(offer(vec![item("c.txt", false)])),
			None,
		);
		assert!(auto.is_none());
		assert!(!dir.path().join("c.txt").exists());
	}

	#[test]
	fn a_failed_accept_reserves_nothing_and_can_be_tried_again() {
		let dir = tempfile::tempdir().unwrap();
		let blocked = dir.path().join("file");
		std::fs::write(&blocked, "").unwrap();
		let state = WingdropState::new();
		let huge = state
			.receive_offer(
				offer(vec![
					item("a", false),
					folder("b", MAX_INCOMING_BYTES_PER_DEVICE - 3, 1),
				]),
				Uuid::new_v4(),
				"x".into(),
			)
			.unwrap();
		assert!(matches!(
			state.accept(huge.id, dir.path()),
			Err(WingdropError::Destination(_))
		));
		assert!(!dir.path().join("a").exists());
		assert_eq!(state.pending_offers().len(), 1);
		assert!(state.accept(huge.id, &blocked).is_err());
		assert!(state.decline(huge.id).is_ok());
	}

	#[test]
	fn a_decision_for_a_forgotten_drop_tells_the_receiver_to_stop() {
		let state = WingdropState::new();
		let decision = |accepted| WingdropMessage::Decision {
			drop_id: Uuid::new_v4(),
			accepted,
			destinations: vec![],
		};
		assert!(is_rejected(
			&handle(&state, Uuid::new_v4(), decision(true), None).0
		));
		assert!(matches!(
			handle(&state, Uuid::new_v4(), decision(false), None).0,
			WingdropMessage::Ack { .. }
		));
	}

	#[test]
	fn decisions_reach_only_the_drop_they_belong_to() {
		let state = WingdropState::new();
		let (receiver, stranger) = (Uuid::new_v4(), Uuid::new_v4());
		let drop_id = Uuid::new_v4();
		let (mut rx, cancelled) = state.register_outgoing(drop_id, receiver);
		assert!(!state.resolve_outgoing(drop_id, stranger, WingdropDecision::Declined));
		assert!(rx.try_recv().is_err());
		assert!(state.resolve_outgoing(
			drop_id,
			receiver,
			WingdropDecision::Accepted(vec!["/x".into()])
		));
		assert!(matches!(rx.try_recv(), Ok(WingdropDecision::Accepted(_))));
		state.resolve_outgoing(drop_id, receiver, WingdropDecision::Cancelled(None));
		assert_eq!(cancelled.get(), Some(&None));
	}

	#[test]
	fn unpairing_ends_the_drops_of_that_device_only() {
		let dir = tempfile::tempdir().unwrap();
		let state = WingdropState::new();
		let (gone, stays) = (Uuid::new_v4(), Uuid::new_v4());
		let (id, dests) = accepted(&state, gone, vec![item("a", false)], dir.path());
		accepted(&state, stays, vec![item("b", false)], dir.path());
		let (mut answer, stopped) = state.register_outgoing(Uuid::new_v4(), gone);

		let ended = state.cancel_device(gone, "unpaired");
		assert_eq!(ended.len(), 1);
		assert_eq!(ended[0].drop_id, id);
		assert!(matches!(ended[0].status, WingdropStatus::Cancelled { .. }));
		assert!(!dests[0].exists());
		assert!(state.begin_file(gone, &dests[0], 1).is_none());
		assert!(matches!(
			answer.try_recv(),
			Ok(WingdropDecision::Cancelled(_))
		));
		assert!(stopped.get().is_some());
		assert!(dir.path().join("b").exists());
	}

	#[test]
	fn lost_finished_never_erases_verified_files_on_idle_or_unpair() {
		for unpair in [false, true] {
			let dir = tempfile::tempdir().unwrap();
			let state = WingdropState::new();
			let sender = Uuid::new_v4();
			let (id, paths) = accepted(&state, sender, vec![item("report", false)], dir.path());
			receive(&state, sender, &paths[0], "abc").unwrap();
			assert!(state.sweep().is_empty());
			let ended = if unpair {
				state.cancel_device(sender, "unpaired")
			} else {
				{
					let mut drops = state.incoming.lock().unwrap();
					if let IncomingStatus::Accepted(files) = &mut drops.get_mut(&id).unwrap().status
					{
						files.last_activity = SystemTime::now() - FINISH_GRACE;
					}
				}
				state.sweep()
			};
			assert_eq!(
				ended,
				[Swept {
					drop_id: id,
					device_id: sender,
					status: WingdropStatus::Completed {
						paths: path_strings(&paths)
					}
				}]
			);
			assert!(state.is_completed(id, sender));
			assert!(state.sweep().is_empty());
			assert_eq!(std::fs::read(&paths[0]).unwrap(), b"abc");
		}
	}

	#[test]
	fn unanswered_offers_expire_and_silent_drops_are_abandoned() {
		let dir = tempfile::tempdir().unwrap();
		let state = WingdropState::new();
		let sender = Uuid::new_v4();
		let o = state
			.receive_offer(offer(vec![item("a", false)]), sender, "x".into())
			.unwrap();
		let (silent, dests) = accepted(&state, sender, vec![item("b", false)], dir.path());
		let (slow, slow_dests) = accepted(&state, sender, vec![item("c", false)], dir.path());
		let grant = state
			.begin_file(sender, &slow_dests[0], 3)
			.unwrap()
			.unwrap();
		assert!(state.sweep().is_empty());

		let long_ago = SystemTime::now() - ACCEPTED_IDLE_TTL;
		{
			let mut incoming = state.incoming.lock().unwrap();
			incoming.get_mut(&o.id).unwrap().offer.expires_at = crate::timestamp::Timestamp::now();
			for id in [silent, slow] {
				if let IncomingStatus::Accepted(receiving) =
					&mut incoming.get_mut(&id).unwrap().status
				{
					receiving.last_activity = long_ago;
				}
			}
		}
		// One large file sends no new request, only bytes.
		state.record_bytes(&grant, 0, 1).unwrap();
		assert!(state.pending_offers().is_empty());
		assert!(state.start_sweeping());
		assert!(!state.start_sweeping());

		let swept = state.sweep();
		assert_eq!(swept.len(), 2);
		assert!(swept.contains(&Swept {
			drop_id: o.id,
			device_id: sender,
			status: WingdropStatus::Expired,
		}));
		assert!(swept
			.iter()
			.any(|s| s.drop_id == silent && matches!(s.status, WingdropStatus::Cancelled { .. })));
		assert!(!dests[0].exists());
		assert_eq!(state.decline(o.id), Err(WingdropError::UnknownDrop));

		assert!(!state.stop_sweeping_if_idle(), "one drop still arrives");
		state.cancel_incoming(slow, None, None);
		assert!(state.stop_sweeping_if_idle());
		assert!(state.start_sweeping());
	}

	#[test]
	fn drops_stay_visible_after_they_end() {
		let dir = tempfile::tempdir().unwrap();
		let state = WingdropState::new();
		let sender = Uuid::new_v4();
		let (id, dests) = accepted(&state, sender, vec![folder("photos", 6, 2)], dir.path());
		receive(&state, sender, &dests[0].join("x"), "123").unwrap();
		let grant = state
			.begin_file(sender, &dests[0].join("y"), 3)
			.unwrap()
			.unwrap();
		state.record_bytes(&grant, 0, 2).unwrap();
		let drop = &state.incoming_drops()[0];
		assert_eq!(drop.state, WingdropIncomingState::Receiving);
		assert_eq!((drop.received_files, drop.received_bytes), (1, 5));
		assert_eq!(drop.destinations, path_strings(&dests));

		state.cancel_incoming(id, None, Some("why".into()));
		let drop = &state.incoming_drops()[0];
		assert_eq!(drop.state, WingdropIncomingState::Cancelled);
		assert_eq!(drop.reason.as_deref(), Some("why"));

		for _ in 0..MAX_ENDED + 5 {
			let many = vec![item("a", false); MAX_ENDED_ITEMS + 1];
			let o = state
				.receive_offer(offer(many), sender, "x".into())
				.unwrap();
			state.decline(o.id).unwrap();
		}
		let ended = state.incoming_drops();
		assert_eq!(ended.len(), MAX_ENDED);
		assert_eq!(ended[0].offer.items.len(), MAX_ENDED_ITEMS);
		assert_eq!(ended[0].offer.file_count, MAX_ENDED_ITEMS as u64 + 1);
	}

	#[test]
	fn offers_of_older_senders_are_read() {
		let mut old = serde_json::to_value(offer(vec![item("a", false)])).unwrap();
		old.as_object_mut().unwrap().remove("auto_accepted");
		old.as_object_mut().unwrap().remove("resumable");
		let read: WingdropOffer = serde_json::from_value(old).unwrap();
		assert!(!read.auto_accepted);
		assert!(!read.resumable, "an older sender cannot continue a drop");
	}
}
