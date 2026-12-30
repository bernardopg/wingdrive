//! Accepted drops that outlive a lost connection or a restart.
//!
//! The receiver keeps the partial of a file whose stream stopped, and one
//! journal per accepted drop names the reserved destinations, the partials and
//! the files that landed. The sender asks with `Resume` how much of a file is
//! here before it sends the rest, so a drop continues without a new prompt.
//!
//! What was accepted never changes: the same drop, items and pairing. The
//! digest of the whole file, compared when its last byte arrives, is what
//! keeps old and new content of a source apart.

use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::{
	remove_reserved, Incoming, IncomingStatus, ReceivedFile, ReceivedItem, Receiving,
	WingdropError, WingdropMessage, WingdropOffer, WingdropState, WriteGrant,
};
use crate::ops::files::copy::strategy::{new_partial, partial_path};
use crate::service::network::protocol::staged_receive::is_staging_name;

/// Where a file may continue is a multiple of this, the size of one chunk.
pub const RESUME_ALIGNMENT: u64 = 64 * 1024;

/// How much of the file before that point the two devices compare.
const RESUME_CHECK_BYTES: u64 = 1 << 20;

/// How long an accepted drop is kept without receiving anything, when its
/// sender can continue it.
pub const PAUSED_TTL: Duration = Duration::from_secs(24 * 60 * 60);

/// Without data for this long, a drop with no open file counts as paused.
pub(super) const PAUSE_AFTER: Duration = Duration::from_secs(10);

/// Folder below the data directory with one journal per accepted drop.
const JOURNAL_DIR: &str = "wingdrop/incoming";

/// One line of a journal.
#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "event")]
enum Entry {
	/// The first line
	Accepted {
		offer: WingdropOffer,
		destinations: Vec<PathBuf>,
		pairing_id: Option<String>,
	},
	Paired {
		pairing_id: String,
	},
	Started {
		path: PathBuf,
		size: u64,
		partial: PathBuf,
	},
	Landed {
		path: PathBuf,
	},
	/// Was here already, from the drop this one continues
	Kept {
		path: PathBuf,
		size: u64,
	},
}

/// Digest of the last bytes before `offset`, at most [`RESUME_CHECK_BYTES`].
pub fn digest_before(file: &mut std::fs::File, offset: u64) -> std::io::Result<String> {
	let length = offset.min(RESUME_CHECK_BYTES);
	file.seek(SeekFrom::Start(offset - length))?;
	let mut hasher = blake3::Hasher::new();
	let copied = std::io::copy(&mut file.take(length), &mut hasher)?;
	if copied != length {
		return Err(std::io::ErrorKind::UnexpectedEof.into());
	}
	Ok(hasher.finalize().to_hex().to_string())
}

pub(super) fn remove_partial(partial: &Path) {
	// The journal is a file others can edit, so only a partial is removed.
	if !is_staging_name(partial) {
		return;
	}
	if let Err(error) = std::fs::remove_file(partial) {
		if error.kind() != std::io::ErrorKind::NotFound {
			tracing::warn!(path = %partial.display(), %error, "Could not remove a partial of a Wingdrop");
		}
	}
}

/// Removes the partials of a drop that ended.
pub(super) fn remove_partials(items: &[ReceivedItem]) {
	items
		.iter()
		.flat_map(|item| item.files.values())
		.filter_map(|file| file.partial.as_deref())
		.for_each(remove_partial);
}

impl WingdropState {
	fn journal(&self, drop_id: Uuid) -> Option<PathBuf> {
		let dir = self.journal_dir.get()?;
		Some(dir.join(format!("{drop_id}.jsonl")))
	}

	/// Adds a line to the journal of an accepted drop. A drop that ended has no
	/// journal, and does not get one back.
	fn note(&self, drop_id: Uuid, entry: &Entry) {
		let Some(path) = self.journal(drop_id) else {
			return;
		};
		let first = matches!(entry, Entry::Accepted { .. });
		let written = serde_json::to_vec(entry)
			.map_err(std::io::Error::other)
			.and_then(|mut line| {
				line.push(b'\n');
				if first {
					std::fs::create_dir_all(path.parent().unwrap_or(&path))?;
				}
				std::fs::OpenOptions::new()
					.append(true)
					.create(first)
					.open(&path)?
					.write_all(&line)
			});
		match written {
			Err(error) if first || error.kind() != std::io::ErrorKind::NotFound => {
				tracing::warn!(%drop_id, %error, "A restart will lose this Wingdrop: its journal cannot be written");
			}
			_ => {}
		}
	}

	pub(super) fn note_accepted(
		&self,
		offer: WingdropOffer,
		destinations: Vec<PathBuf>,
		pairing_id: Option<String>,
	) {
		let drop_id = offer.id;
		self.note(
			drop_id,
			&Entry::Accepted {
				offer,
				destinations,
				pairing_id,
			},
		);
		self.history.accepted(drop_id);
	}

	pub(super) fn note_landed(&self, grant: &WriteGrant) {
		let path = grant.path.clone();
		self.note(grant.drop_id, &Entry::Landed { path });
	}

	pub(super) fn forget_journal(&self, drop_id: Uuid) {
		if let Some(path) = self.journal(drop_id) {
			let _ = std::fs::remove_file(path);
		}
	}

	/// Remembers under which pairing a drop was offered. A later pairing with
	/// the same device does not continue it.
	pub fn bind_pairing(&self, drop_id: Uuid, pairing_id: &str) {
		let accepted = {
			let mut incoming = self.incoming.lock().unwrap();
			let Some(drop) = incoming.get_mut(&drop_id) else {
				return;
			};
			if drop.pairing_id.is_some() {
				return;
			}
			drop.pairing_id = Some(pairing_id.to_string());
			matches!(drop.status, IncomingStatus::Accepted(_))
		};
		if accepted {
			let pairing_id = pairing_id.to_string();
			self.note(drop_id, &Entry::Paired { pairing_id });
		}
	}

	/// Whether this drop was offered under another pairing than `pairing_id`.
	pub fn is_from_another_pairing(&self, drop_id: Uuid, pairing_id: &str) -> bool {
		self.incoming
			.lock()
			.unwrap()
			.get(&drop_id)
			.and_then(|drop| drop.pairing_id.as_deref())
			.is_some_and(|known| known != pairing_id)
	}

	/// Opens the partial a granted file is written to: the one it continues, if
	/// the sender asked where, else a new one.
	pub fn open_partial(&self, grant: &WriteGrant) -> Result<PathBuf, WingdropError> {
		let failed = |e: std::io::Error| {
			WingdropError::Destination(format!("{}: {e}", grant.path.display()))
		};
		let (size, earlier, resume_at) = self.with_file(grant, |file| {
			(file.size, file.partial.clone(), file.resume_at.take())
		})?;
		let continued = earlier.as_deref().zip(resume_at).and_then(|(partial, at)| {
			let file = std::fs::OpenOptions::new().write(true).open(partial).ok()?;
			// What follows is written again, from this byte on.
			file.set_len(at).ok()?;
			Some((partial.to_path_buf(), at))
		});
		let (partial, received) = match continued {
			Some(continued) => continued,
			None => {
				if let Some(earlier) = &earlier {
					remove_partial(earlier);
				}
				if let Some(parent) = grant.path.parent() {
					std::fs::create_dir_all(parent).map_err(failed)?;
				}
				let partial = partial_path(&grant.path);
				self.with_file(grant, |file| file.partial = Some(partial.clone()))?;
				self.note(
					grant.drop_id,
					&Entry::Started {
						path: grant.path.clone(),
						size,
						partial: partial.clone(),
					},
				);
				new_partial().open(&partial).map_err(failed)?;
				(partial, 0)
			}
		};
		let opened = self.with_file(grant, |file| {
			file.open = true;
			file.received = received;
		});
		if let Err(ended) = opened {
			remove_partial(&partial);
			return Err(ended);
		}
		Ok(partial)
	}

	/// The stream that wrote a granted file is gone. Its partial stays for the
	/// sender to continue.
	pub fn close_partial(&self, grant: &WriteGrant) {
		let _ = self.with_file(grant, |file| file.open = false);
	}

	/// Drops the partial of a granted file whose content was not the sender's.
	pub fn discard_partial(&self, grant: &WriteGrant) {
		let partial = self.with_file(grant, |file| {
			file.open = false;
			file.received = 0;
			file.partial.take()
		});
		if let Ok(Some(partial)) = partial {
			remove_partial(&partial);
		}
	}

	/// Answers how much of a file is here and prepares its next transfer:
	/// whatever still writes the file is cut off.
	///
	/// Reads the end of the partial, so call it from a blocking thread.
	pub fn resume_file(
		&self,
		drop_id: Uuid,
		device_id: Uuid,
		path: &str,
		size: u64,
		restart: bool,
	) -> Result<WingdropMessage, WingdropError> {
		let answer = |offset, digest, landed| WingdropMessage::ResumeFrom {
			drop_id,
			offset,
			digest,
			landed,
		};
		if self.is_completed(drop_id, device_id) {
			return Ok(answer(size, None, true));
		}
		let path = PathBuf::from(path);
		let partial = {
			let mut incoming = self.incoming.lock().unwrap();
			let drop = incoming
				.get_mut(&drop_id)
				.filter(|drop| drop.offer.from_device_id == device_id)
				.ok_or(WingdropError::UnknownDrop)?;
			let IncomingStatus::Accepted(receiving) = &mut drop.status else {
				return Err(WingdropError::UnknownDrop);
			};
			let index = receiving
				.item_of(&drop.offer.items, &path)
				.ok_or_else(|| WingdropError::NotOffered(path.display().to_string()))?;
			receiving.last_activity = SystemTime::now();
			let Some(file) = receiving.items[index].files.get_mut(&path) else {
				if !receiving.earlier.has(&path, size) {
					return Ok(answer(0, None, false));
				}
				// It arrived with the drop this one continues, and the sender
				// never heard.
				super::claim_file(receiving, &drop.offer.items[index], index, &path, size)?;
				if let Some(file) = receiving.items[index].files.get_mut(&path) {
					file.land();
					file.kept = true;
				}
				std::mem::drop(incoming);
				self.note(drop_id, &Entry::Kept { path, size });
				return Ok(answer(size, None, true));
			};
			if file.landed {
				return Ok(answer(file.size, None, true));
			}
			// Nothing granted before this may write any more.
			file.attempt += 1;
			file.open = false;
			file.resume_at = None;
			if restart || file.size != size {
				file.received = 0;
				let partial = file.partial.take();
				std::mem::drop(incoming);
				if let Some(partial) = partial {
					remove_partial(&partial);
				}
				return Ok(answer(0, None, false));
			}
			file.partial.clone()
		};
		let found = partial.and_then(|partial| {
			let mut file = std::fs::File::open(partial).ok()?;
			let offset =
				file.metadata().ok()?.len().min(size) / RESUME_ALIGNMENT * RESUME_ALIGNMENT;
			let digest = digest_before(&mut file, offset).ok()?;
			(offset > 0).then_some((offset, digest))
		});
		let Some((offset, digest)) = found else {
			return Ok(answer(0, None, false));
		};
		let mut incoming = self.incoming.lock().unwrap();
		let file = incoming
			.get_mut(&drop_id)
			.and_then(|drop| match &mut drop.status {
				IncomingStatus::Accepted(receiving) => receiving
					.items
					.iter_mut()
					.find_map(|item| item.files.get_mut(&path)),
				_ => None,
			})
			.ok_or(WingdropError::UnknownDrop)?;
		file.resume_at = Some(offset);
		Ok(answer(offset, Some(digest), false))
	}

	/// Reads the drops an earlier process had accepted. Those kept for too long
	/// are ended, and what they left is removed. Does nothing the second time.
	pub fn restore(&self, data_dir: &Path) {
		self.history.load(data_dir);
		let dir = data_dir.join(JOURNAL_DIR);
		if self.journal_dir.set(dir.clone()).is_err() {
			return;
		}
		let journals = match std::fs::read_dir(&dir) {
			Ok(journals) => journals,
			Err(error) if error.kind() == std::io::ErrorKind::NotFound => return,
			Err(error) => {
				tracing::warn!(%error, "Could not read the Wingdrops that were arriving");
				return;
			}
		};
		for journal in journals.flatten().map(|entry| entry.path()) {
			let Some((mut drop, last_activity)) = read_journal(&journal) else {
				tracing::warn!(path = %journal.display(), "Removed an unreadable Wingdrop journal");
				let _ = std::fs::remove_file(&journal);
				continue;
			};
			let IncomingStatus::Accepted(receiving) = &drop.status else {
				continue;
			};
			let idle = last_activity.elapsed().unwrap_or_default();
			if idle >= receiving.ttl(&drop.offer) {
				tracing::info!(drop_id = %drop.offer.id, "A paused Wingdrop ran out of time");
				// Ended the way the sweeper would have, had it been running.
				let mut view = drop.view();
				view.state = super::WingdropIncomingState::Cancelled;
				let reason = Some(super::STOPPED_RESPONDING.to_string());
				self.end(
					view,
					super::WingdropIncomingState::Cancelled,
					reason,
					Some(receiving),
				);
				remove_reserved(&receiving.destinations, &receiving.items, true);
				let _ = std::fs::remove_file(&journal);
				continue;
			}
			tracing::info!(
				drop_id = %drop.offer.id,
				files = receiving.received_files(),
				bytes = receiving.received_bytes(),
				"Waiting for the rest of a Wingdrop"
			);
			self.history.clear(Some(drop.offer.id));
			let earlier = self.history.earlier(&drop.offer);
			if let IncomingStatus::Accepted(receiving) = &mut drop.status {
				receiving.earlier = earlier;
			}
			self.incoming.lock().unwrap().insert(drop.offer.id, drop);
		}
	}

	/// Accepted drops that have received nothing. Their senders may not know
	/// that they were accepted, when this device stopped right then.
	pub fn unconfirmed(&self) -> Vec<super::AutoAccepted> {
		let incoming = self.incoming.lock().unwrap();
		incoming
			.values()
			.filter_map(|drop| match &drop.status {
				IncomingStatus::Accepted(receiving)
					if receiving.items.iter().all(|item| item.files.is_empty()) =>
				{
					Some(super::AutoAccepted {
						device_id: drop.offer.from_device_id,
						drop_id: drop.offer.id,
						destinations: receiving.destinations.clone(),
					})
				}
				_ => None,
			})
			.collect()
	}

	/// Whether the sender of an incoming drop can continue it.
	pub(super) fn is_resumable(&self, drop_id: Uuid) -> bool {
		let incoming = self.incoming.lock().unwrap();
		incoming
			.get(&drop_id)
			.is_some_and(|drop| drop.offer.resumable)
	}

	/// The drops of `device_id` that arrive without anyone having been asked.
	pub fn auto_accepted(&self, device_id: Uuid) -> Vec<Uuid> {
		let incoming = self.incoming.lock().unwrap();
		incoming
			.values()
			.filter(|drop| drop.offer.from_device_id == device_id && drop.offer.auto_accepted)
			.map(|drop| drop.offer.id)
			.collect()
	}

	/// Whether anything is waiting or arriving, which the sweeper has to watch.
	pub fn has_incoming(&self) -> bool {
		!self.incoming.lock().unwrap().is_empty()
	}
}

/// What a journal says, checked against the disk. `None` when its first line
/// is missing; a line cut short by a crash is the last, and skipped.
fn read_journal(journal: &Path) -> Option<(Incoming, SystemTime)> {
	let mut text = String::new();
	let mut file = std::fs::File::open(journal).ok()?;
	let mut last_activity = file.metadata().and_then(|meta| meta.modified()).ok()?;
	file.read_to_string(&mut text).ok()?;
	let mut entries = text
		.lines()
		.map_while(|line| serde_json::from_str(line).ok());
	let Some(Entry::Accepted {
		offer,
		destinations,
		mut pairing_id,
	}) = entries.next()
	else {
		return None;
	};
	if destinations.len() != offer.items.len() {
		return None;
	}
	let mut receiving = Receiving {
		items: destinations
			.iter()
			.map(|_| ReceivedItem::default())
			.collect(),
		destinations,
		last_activity,
		paused: false,
		earlier: Default::default(),
	};
	for entry in entries {
		match entry {
			Entry::Accepted { .. } => {}
			Entry::Paired { pairing_id: id } => pairing_id = Some(id),
			Entry::Started {
				path,
				size,
				partial,
			} => {
				if let Some(index) = receiving.item_of(&offer.items, &path) {
					let file = ReceivedFile {
						partial: Some(partial).filter(|partial| is_staging_name(partial)),
						..ReceivedFile::new(size)
					};
					receiving.items[index].files.insert(path, file);
				}
			}
			Entry::Landed { path } => {
				if let Some(index) = receiving.item_of(&offer.items, &path) {
					if let Some(file) = receiving.items[index].files.get_mut(&path) {
						file.land();
					}
				}
			}
			Entry::Kept { path, size } => {
				if let Some(index) = receiving.item_of(&offer.items, &path) {
					let mut file = ReceivedFile::new(size);
					file.land();
					file.kept = true;
					receiving.items[index].files.insert(path, file);
				}
			}
		}
	}
	for (item, destination) in receiving.items.iter_mut().zip(&receiving.destinations) {
		for (path, file) in &mut item.files {
			if !file.landed {
				settle(file, path, destination, &mut last_activity);
			}
		}
		item.claimed_bytes = item.files.values().map(|file| file.size).sum();
	}
	receiving.last_activity = last_activity;
	let drop = Incoming {
		offer,
		status: IncomingStatus::Accepted(receiving),
		pairing_id,
	};
	Some((drop, last_activity))
}

/// Finds out how far a file got whose end the journal does not have.
fn settle(
	file: &mut ReceivedFile,
	path: &Path,
	destination: &Path,
	last_activity: &mut SystemTime,
) {
	let at_destination = std::fs::symlink_metadata(path)
		.ok()
		.filter(|meta| meta.is_file());
	let partial = file
		.partial
		.as_deref()
		.and_then(|partial| std::fs::symlink_metadata(partial).ok())
		.filter(|meta| meta.is_file());
	match (partial, at_destination) {
		(Some(partial), at_destination) => {
			file.received = partial.len().min(file.size);
			if let Ok(modified) = partial.modified() {
				*last_activity = (*last_activity).max(modified);
			}
			// Claimed, but the partial never moved there. The reserved name of a
			// top-level file stays.
			if path != destination && at_destination.is_some_and(|meta| meta.len() == 0) {
				let _ = std::fs::remove_file(path);
			}
		}
		// The partial moves only after it was verified.
		(None, Some(meta)) if file.partial.is_some() && meta.len() == file.size => {
			file.land();
		}
		_ => file.partial = None,
	}
}

#[cfg(test)]
pub(super) mod tests {
	use super::super::tests::{folder, item, offer};
	use super::*;
	use crate::service::network::protocol::staged_receive::StagedReceive;

	const SIZE: u64 = 3 * RESUME_ALIGNMENT + 100;

	fn content() -> Vec<u8> {
		(0..SIZE).map(|byte| (byte % 251) as u8).collect()
	}

	/// A device that keeps its journals in `data` and receives into `inbox`.
	pub(in super::super) struct Receiver {
		pub(in super::super) state: WingdropState,
		pub(in super::super) sender: Uuid,
		pub(in super::super) data: PathBuf,
		pub(in super::super) inbox: PathBuf,
	}

	impl Receiver {
		pub(in super::super) fn new(dir: &Path) -> Self {
			let state = WingdropState::new();
			state.restore(&dir.join("data"));
			Self {
				state,
				sender: Uuid::new_v4(),
				data: dir.join("data"),
				inbox: dir.join("inbox"),
			}
		}

		/// What a new process of the same device knows.
		pub(in super::super) fn restarted(self) -> Self {
			let state = WingdropState::new();
			state.restore(&self.data);
			Self { state, ..self }
		}

		pub(in super::super) fn accept(
			&self,
			items: Vec<super::super::WingdropItem>,
		) -> (Uuid, Vec<PathBuf>) {
			self.accept_rest(items, None)
		}

		/// Accepts an offer that continues an earlier drop.
		pub(in super::super) fn accept_rest(
			&self,
			items: Vec<super::super::WingdropItem>,
			continues: Option<Uuid>,
		) -> (Uuid, Vec<PathBuf>) {
			let offer = WingdropOffer {
				resumable: true,
				continues,
				..offer(items)
			};
			let id = offer.id;
			self.state
				.receive_offer(offer, self.sender, "laptop".into())
				.unwrap();
			let (_, destinations) = self.state.accept(id, &self.inbox).unwrap();
			(id, destinations)
		}

		/// Receives `bytes` of a file of `size` from `offset` on, then loses the
		/// connection.
		pub(in super::super) fn receive_part(
			&self,
			path: &Path,
			size: u64,
			offset: u64,
			bytes: &[u8],
		) -> PathBuf {
			let grant = self
				.state
				.begin_file(self.sender, path, size)
				.unwrap()
				.unwrap();
			let partial = self.state.open_partial(&grant).unwrap();
			self.state
				.record_bytes(&grant, offset, bytes.len() as u64)
				.unwrap();
			let mut file = std::fs::OpenOptions::new()
				.write(true)
				.open(&partial)
				.unwrap();
			file.seek(SeekFrom::Start(offset)).unwrap();
			file.write_all(bytes).unwrap();
			self.state.close_partial(&grant);
			partial
		}

		pub(in super::super) fn land(&self, path: &Path, bytes: &[u8]) {
			let partial = self.receive_part(path, bytes.len() as u64, 0, bytes);
			let grant = self.grant(path);
			self.state.claim_destination(&grant).unwrap();
			std::fs::rename(partial, path).unwrap();
			self.state.file_landed(&grant).unwrap();
		}

		/// The grant of the transfer that is under way.
		fn grant(&self, path: &Path) -> WriteGrant {
			let incoming = self.state.incoming.lock().unwrap();
			incoming
				.values()
				.find_map(|drop| {
					let IncomingStatus::Accepted(receiving) = &drop.status else {
						return None;
					};
					let index = receiving.item_of(&drop.offer.items, path)?;
					Some(WriteGrant {
						drop_id: drop.offer.id,
						path: path.to_path_buf(),
						destination: receiving.destinations[index].clone(),
						attempt: receiving.items[index].files.get(path)?.attempt,
					})
				})
				.unwrap()
		}

		pub(in super::super) fn resume(
			&self,
			id: Uuid,
			path: &Path,
			size: u64,
		) -> (u64, Option<String>, bool) {
			let path = path.to_str().unwrap();
			match self
				.state
				.resume_file(id, self.sender, path, size, false)
				.unwrap()
			{
				WingdropMessage::ResumeFrom {
					offset,
					digest,
					landed,
					..
				} => (offset, digest, landed),
				other => panic!("{other:?}"),
			}
		}

		pub(in super::super) fn set_idle(&self, id: Uuid, idle: Duration) {
			let mut incoming = self.state.incoming.lock().unwrap();
			let IncomingStatus::Accepted(receiving) = &mut incoming.get_mut(&id).unwrap().status
			else {
				panic!("not accepted");
			};
			receiving.last_activity = SystemTime::now() - idle;
		}

		fn journals(&self) -> usize {
			std::fs::read_dir(self.data.join(JOURNAL_DIR)).map_or(0, |journals| journals.count())
		}
	}

	pub(in super::super) fn sized(name: &str, size: u64) -> super::super::WingdropItem {
		super::super::WingdropItem {
			size,
			..item(name, false)
		}
	}

	#[test]
	fn a_file_continues_at_the_last_whole_chunk() {
		let dir = tempfile::tempdir().unwrap();
		let device = Receiver::new(dir.path());
		let content = content();
		let (id, paths) = device.accept(vec![sized("video", SIZE)]);
		assert_eq!(device.resume(id, &paths[0], SIZE), (0, None, false));

		let cut = 2 * RESUME_ALIGNMENT as usize + 7;
		let partial = device.receive_part(&paths[0], SIZE, 0, &content[..cut]);
		let (offset, digest, landed) = device.resume(id, &paths[0], SIZE);
		assert_eq!((offset, landed), (2 * RESUME_ALIGNMENT, false));
		assert_eq!(
			digest.unwrap(),
			blake3::hash(&content[..offset as usize])
				.to_hex()
				.to_string()
		);

		let again = device.receive_part(&paths[0], SIZE, offset, &content[offset as usize..]);
		assert_eq!(again, partial);
		assert_eq!(std::fs::read(&partial).unwrap(), content);
		assert_eq!(device.state.incoming_drops()[0].received_bytes, SIZE);
	}

	#[test]
	fn a_gap_or_a_transfer_that_was_given_up_writes_nothing() {
		let dir = tempfile::tempdir().unwrap();
		let device = Receiver::new(dir.path());
		let (id, paths) = device.accept(vec![sized("video", SIZE)]);
		let stale = device
			.state
			.begin_file(device.sender, &paths[0], SIZE)
			.unwrap()
			.unwrap();
		device.state.open_partial(&stale).unwrap();
		assert!(device.state.record_bytes(&stale, 5, 1).is_err(), "a gap");
		device.state.record_bytes(&stale, 0, 5).unwrap();
		assert!(device.state.record_bytes(&stale, 0, 5).is_err(), "twice");

		device.resume(id, &paths[0], SIZE);
		assert!(device.state.record_bytes(&stale, 5, 1).is_err());
		assert!(device.state.check_grant(&stale).is_err());
		assert!(device.state.claim_destination(&stale).is_err());
	}

	#[test]
	fn another_size_or_a_restart_begins_from_zero() {
		let dir = tempfile::tempdir().unwrap();
		let device = Receiver::new(dir.path());
		let content = content();
		let (id, paths) = device.accept(vec![folder("photos", 2 * SIZE, 2)]);
		let path = paths[0].join("a.jpg");
		let partial = device.receive_part(&path, SIZE, 0, &content[..RESUME_ALIGNMENT as usize]);
		assert_eq!(device.resume(id, &path, SIZE + 1), (0, None, false));
		assert!(!partial.exists());

		let partial = device.receive_part(&path, SIZE, 0, &content[..RESUME_ALIGNMENT as usize]);
		let answer = device
			.state
			.resume_file(id, device.sender, path.to_str().unwrap(), SIZE, true)
			.unwrap();
		assert!(matches!(
			answer,
			WingdropMessage::ResumeFrom { offset: 0, .. }
		));
		assert!(!partial.exists());
	}

	#[test]
	fn only_the_sender_asks_and_only_for_what_it_offered() {
		let dir = tempfile::tempdir().unwrap();
		let device = Receiver::new(dir.path());
		let (id, paths) = device.accept(vec![sized("video", SIZE)]);
		let ask = |who, path: &Path| {
			let path = path.to_str().unwrap();
			device.state.resume_file(id, who, path, SIZE, false)
		};
		assert_eq!(
			ask(Uuid::new_v4(), &paths[0]).unwrap_err(),
			WingdropError::UnknownDrop
		);
		let elsewhere = dir.path().join("elsewhere");
		assert!(matches!(
			ask(device.sender, &elsewhere),
			Err(WingdropError::NotOffered(_))
		));
	}

	#[test]
	fn a_restart_keeps_landed_files_and_partials() {
		let dir = tempfile::tempdir().unwrap();
		let device = Receiver::new(dir.path());
		let content = content();
		let (id, paths) = device.accept(vec![folder("photos", 3 + SIZE, 2), sized("note", 4)]);
		device.state.bind_pairing(id, "first");
		let (small, large) = (paths[0].join("a.jpg"), paths[0].join("b.jpg"));
		device.land(&small, b"jpg");
		let partial = device.receive_part(&large, SIZE, 0, &content[..70_000]);

		let device = device.restarted();
		let drop = &device.state.incoming_drops()[0];
		assert_eq!((drop.offer.id, drop.received_files), (id, 1));
		assert_eq!(drop.received_bytes, 3 + 70_000);
		assert_eq!(drop.destinations.len(), 2);
		assert!(!device.state.is_from_another_pairing(id, "first"));
		assert!(device.state.is_from_another_pairing(id, "second"));

		assert_eq!(device.resume(id, &small, 3), (3, None, true));
		let (offset, _, landed) = device.resume(id, &large, SIZE);
		assert_eq!((offset, landed), (RESUME_ALIGNMENT, false));
		assert!(partial.exists());
		// Neither can take more than was agreed to.
		assert!(device
			.state
			.begin_file(device.sender, &paths[0].join("c.jpg"), 1)
			.unwrap()
			.is_err());

		device.receive_part(&large, SIZE, offset, &content[offset as usize..]);
		let grant = device.grant(&large);
		device.state.claim_destination(&grant).unwrap();
		std::fs::rename(&partial, &large).unwrap();
		device.state.file_landed(&grant).unwrap();
		device.land(&paths[1], b"note");
		device.state.finish(id, device.sender, &[]).unwrap();
		assert_eq!(device.journals(), 0);
		assert_eq!(std::fs::read(&large).unwrap(), content);
	}

	#[test]
	fn a_stop_between_the_move_and_the_journal_is_noticed() {
		let dir = tempfile::tempdir().unwrap();
		let device = Receiver::new(dir.path());
		let (id, paths) = device.accept(vec![folder("photos", 6, 2)]);
		let (moved, claimed) = (paths[0].join("a"), paths[0].join("b"));
		let partial = device.receive_part(&moved, 3, 0, b"abc");
		std::fs::rename(&partial, &moved).unwrap();
		device.receive_part(&claimed, 3, 0, b"abc");
		let grant = device.grant(&claimed);
		device.state.claim_destination(&grant).unwrap();

		let device = device.restarted();
		assert!(device.resume(id, &moved, 3).2, "it was verified and moved");
		assert!(!claimed.exists(), "the claim would block the next attempt");
		assert!(!device.resume(id, &claimed, 3).2);
	}

	#[test]
	fn ending_a_drop_removes_partials_names_and_journal() {
		let dir = tempfile::tempdir().unwrap();
		let device = Receiver::new(dir.path());
		let (id, paths) = device.accept(vec![folder("photos", SIZE, 1), sized("note", 9)]);
		device.receive_part(&paths[0].join("in/a"), SIZE, 0, b"abc");
		device.receive_part(&paths[1], 9, 0, b"abc");
		let device = device.restarted();
		assert!(device.state.cancel_incoming(id, Some(device.sender), None));
		assert_eq!(std::fs::read_dir(&device.inbox).unwrap().count(), 0);
		assert_eq!(device.journals(), 0);
		assert!(!device.restarted().state.has_incoming());
	}

	#[test]
	fn a_paused_drop_is_shown_and_expires_after_a_day() {
		let dir = tempfile::tempdir().unwrap();
		let device = Receiver::new(dir.path());
		let (id, paths) = device.accept(vec![sized("video", SIZE)]);
		device.receive_part(&paths[0], SIZE, 0, b"abc");
		let state = |device: &Receiver| device.state.incoming_drops()[0].state;
		assert_eq!(
			state(&device),
			super::super::WingdropIncomingState::Receiving
		);
		assert!(device.state.sweep().is_empty());

		device.set_idle(id, PAUSE_AFTER);
		assert_eq!(state(&device), super::super::WingdropIncomingState::Paused);
		let status = |swept: Vec<super::super::Swept>| {
			swept
				.into_iter()
				.map(|swept| swept.status)
				.collect::<Vec<_>>()
		};
		assert_eq!(
			status(device.state.sweep()),
			[super::super::WingdropStatus::Paused]
		);
		assert!(device.state.sweep().is_empty(), "said once");
		device.resume(id, &paths[0], SIZE);
		assert_eq!(
			status(device.state.sweep()),
			[super::super::WingdropStatus::Resumed]
		);

		device.set_idle(id, PAUSED_TTL);
		let ended = status(device.state.sweep());
		assert!(ended
			.iter()
			.any(|status| matches!(status, super::super::WingdropStatus::Cancelled { .. })));
		assert_eq!(std::fs::read_dir(&device.inbox).unwrap().count(), 0);
		assert_eq!(device.journals(), 0);
	}

	#[test]
	fn a_drop_that_ran_out_of_time_while_stopped_is_removed() {
		let dir = tempfile::tempdir().unwrap();
		let device = Receiver::new(dir.path());
		let (id, paths) = device.accept(vec![sized("video", SIZE)]);
		let partial = device.receive_part(&paths[0], SIZE, 0, b"abc");
		let journal = device.state.journal(id).unwrap();
		for path in [&partial, &journal] {
			let file = std::fs::File::options().append(true).open(path).unwrap();
			file.set_modified(SystemTime::now() - PAUSED_TTL).unwrap();
		}
		let device = device.restarted();
		assert!(!device.state.has_incoming());
		assert_eq!(std::fs::read_dir(&device.inbox).unwrap().count(), 0);
		assert_eq!(device.journals(), 0);
	}

	#[test]
	fn a_damaged_journal_never_reaches_other_files() {
		let dir = tempfile::tempdir().unwrap();
		let device = Receiver::new(dir.path());
		let (id, paths) = device.accept(vec![sized("video", SIZE)]);
		device.receive_part(&paths[0], SIZE, 0, b"abc");
		let precious = dir.path().join("precious");
		std::fs::write(&precious, "mine").unwrap();
		let journal = device.state.journal(id).unwrap();
		let mut text = std::fs::read_to_string(&journal).unwrap();
		for path in [&paths[0], &precious] {
			let entry = Entry::Started {
				path: path.clone(),
				size: 4,
				partial: precious.clone(),
			};
			text += &(serde_json::to_string(&entry).unwrap() + "\n");
		}
		// The process stopped in the middle of the last line.
		std::fs::write(&journal, text + "{\"event\":\"lan").unwrap();
		std::fs::write(journal.with_file_name("broken.jsonl"), "{").unwrap();

		let device = device.restarted();
		assert_eq!(device.journals(), 1, "an unreadable one is removed");
		assert_eq!(device.resume(id, &paths[0], 4), (0, None, false));
		device.state.cancel_incoming(id, None, None);
		assert_eq!(std::fs::read_to_string(&precious).unwrap(), "mine");
	}

	#[tokio::test]
	async fn a_lost_stream_keeps_the_partial_and_a_wrong_digest_does_not() {
		let dir = tempfile::tempdir().unwrap();
		let device = Receiver::new(dir.path());
		let (_, paths) = device.accept(vec![sized("video", SIZE)]);
		let grant = device
			.state
			.begin_file(device.sender, &paths[0], SIZE)
			.unwrap()
			.unwrap();
		let state = std::sync::Arc::new(device.state);
		let staged = StagedReceive::of_wingdrop(state.clone(), grant.clone())
			.await
			.unwrap();
		let partial = staged.path().to_path_buf();
		#[cfg(unix)]
		assert_eq!(
			crate::service::network::protocol::staged_receive::tests::mode(&partial),
			0o600
		);
		std::mem::drop(staged);
		assert!(partial.exists());
		state.discard_partial(&grant);
		assert!(!partial.exists());
	}
}
