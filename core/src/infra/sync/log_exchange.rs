//! # Positions in the shared log
//!
//! A catch-up asks a peer for what this device has not received from that peer. A clock
//! cannot say that: a peer logs a change when it arrives, and a change that a third device
//! made offline arrives with an old clock, behind changes that this device already has.
//! So each device numbers its log in the order of arrival, and a peer remembers the
//! number up to which it has everything.
//!
//! A number means nothing in another log. A device that was set up again or whose library
//! came back from a backup gives the same numbers to other changes. A [`LogPosition`]
//! therefore names the run of the daemon that gave the number, its epoch. The device that
//! owns the log knows its epochs and where each of them ended, so it finds the last entry
//! that both logs share. If there is none, or if entries after it are pruned, the peer
//! gets the full state.
//!
//! The full state comes in pages, then the deletions that the log forgot, then the log. The
//! cursor says how far each of them came, so a catch-up that breaks off goes on there.
//!
//! A position is also the acknowledgement. A device moves it only after it wrote every
//! entry up to there to its own disk, so the owner of the log can drop them. It must
//! therefore never be ahead of what was sent. [`PeerLog::fill_page`] reads entries only as
//! long as they fit in the answer and takes the position from the last one.

use std::collections::HashMap;

use sea_orm::{ConnectionTrait, DbBackend, QueryResult, Statement, Value};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::{
	peer_log::{read_entries, ENTRY_COLUMNS},
	LeftOut, PeerLog, PeerLogError, SharedChangeEntry, HLC,
};
use crate::{
	service::network::protocol::frame::{Fit, Room},
	timestamp::Timestamp,
};

/// In place of the clock that a peer on 3.20 or older acknowledged, when the log does not wait
/// for it any more. Sorts after every clock.
const GIVEN_UP: &str = "g";

/// Changes of a page that are in memory at once before they are measured
const READ_AT_ONCE: usize = 8 * 1024 * 1024;

/// Where the full state goes on
#[derive(Debug, Clone, Serialize, Deserialize, Eq, PartialEq)]
pub struct StatePlace {
	/// The models that are not complete yet, parents before children. They are named here,
	/// because the next version of the device can have others or another order.
	pub models: Vec<String>,
	/// The last record of the first of them that came
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub after: Option<Uuid>,
}

/// A place in the log of one device
#[derive(Debug, Clone, Copy, Serialize, Deserialize, Eq, PartialEq)]
pub struct LogPosition {
	/// The run that logged the entry with this number
	pub epoch: Uuid,
	/// Counts up in the order in which the device logged its entries
	pub seq: i64,
	/// When the full state began, the log had dropped the entries up to here. They are not
	/// missing.
	#[serde(default)]
	pub state_seq: i64,
	/// The list of deletions that belongs to the full state came up to this record, and
	/// the rest of it comes before any entry
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub deletions_after: Option<Uuid>,
}

/// Where a peer wants to go on reading
#[derive(Debug, Clone, Serialize, Deserialize, Eq, PartialEq)]
pub enum LogCursor {
	/// It has nothing of this log yet, or wants to compare everything
	Start,
	/// It has everything up to here
	After(LogPosition),
	/// It has the full state up to `place`. The rest of the state comes next, and then what
	/// is after `position`.
	InState {
		position: LogPosition,
		place: StatePlace,
	},
}

impl LogCursor {
	/// The cursor after an answer that ended here.
	pub fn next(position: LogPosition, state: Option<StatePlace>) -> Self {
		match state {
			Some(place) => Self::InState { position, place },
			None => Self::After(position),
		}
	}
}

/// Where an answer to a [`LogCursor`] starts
#[derive(Debug, Clone)]
pub(crate) struct PageStart {
	after: LogPosition,
	/// Where the full state goes on, if it is not complete
	pub state: Option<StatePlace>,
	/// Where the log ends. What is logged later is not in this answer.
	last_seq: i64,
	/// The log alone does not have everything the peer misses, so the full state has to
	/// come from its beginning
	pub needs_state: bool,
}

/// What a peer gets for a [`LogCursor`]
#[derive(Debug, Clone)]
pub(crate) struct LogPage {
	pub deleted: Vec<DeletedRecord>,
	/// Records with a change that no answer has room for
	pub left_out: Vec<LeftOut>,
	/// In the order of arrival
	pub entries: Vec<SharedChangeEntry>,
	/// The peer has everything up to here once it wrote this page down
	pub position: LogPosition,
	pub has_more: bool,
}

/// A record that is gone, for a peer that gets the full state
#[derive(Debug, Clone, Serialize, Deserialize, Eq, PartialEq)]
pub struct DeletedRecord {
	pub model_type: String,
	pub record_uuid: Uuid,
	/// As text, because a list of small objects takes many times its size in memory
	#[serde(with = "clock_text")]
	pub hlc: HLC,
}

mod clock_text {
	use serde::{de::Error, Deserialize, Deserializer, Serializer};

	use super::HLC;

	pub fn serialize<S: Serializer>(hlc: &HLC, serializer: S) -> Result<S::Ok, S::Error> {
		serializer.collect_str(hlc)
	}

	pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<HLC, D::Error> {
		let text = String::deserialize(deserializer)?;
		HLC::from_string(&text).map_err(D::Error::custom)
	}
}

fn query_error(error: impl std::fmt::Display) -> PeerLogError {
	PeerLogError::QueryError(error.to_string())
}

fn parse_uuid(text: &str) -> Result<Uuid, PeerLogError> {
	Uuid::parse_str(text).map_err(|e| PeerLogError::ParseError(e.to_string()))
}

fn parse_hlc(text: &str) -> Result<HLC, PeerLogError> {
	HLC::from_string(text).map_err(|e| PeerLogError::ParseError(e.to_string()))
}

fn to_json(part: &impl Serialize) -> Result<Vec<u8>, PeerLogError> {
	serde_json::to_vec(part).map_err(|e| PeerLogError::SerializationError(e.to_string()))
}

fn now() -> String {
	Timestamp::now().to_rfc3339()
}

impl PeerLog {
	pub(super) async fn one(
		&self,
		sql: &str,
		values: impl IntoIterator<Item = Value>,
	) -> Result<Option<QueryResult>, PeerLogError> {
		let statement = Statement::from_sql_and_values(DbBackend::Sqlite, sql, values);
		self.conn()
			.query_one_raw(statement)
			.await
			.map_err(query_error)
	}

	pub(super) async fn all(
		&self,
		sql: &str,
		values: impl IntoIterator<Item = Value>,
	) -> Result<Vec<QueryResult>, PeerLogError> {
		let statement = Statement::from_sql_and_values(DbBackend::Sqlite, sql, values);
		self.conn()
			.query_all_raw(statement)
			.await
			.map_err(query_error)
	}

	/// Runs a statement and returns the number of rows it changed.
	pub(super) async fn run(
		&self,
		sql: &str,
		values: impl IntoIterator<Item = Value>,
	) -> Result<u64, PeerLogError> {
		let statement = Statement::from_sql_and_values(DbBackend::Sqlite, sql, values);
		let result = self.conn().execute_raw(statement).await;
		Ok(result.map_err(query_error)?.rows_affected())
	}

	/// The position of `seq` in this log.
	async fn position(&self, seq: i64) -> Result<LogPosition, PeerLogError> {
		let row = self
			.one(
				"SELECT epoch FROM sync_log_epochs WHERE first_seq <= ?
				ORDER BY first_seq DESC LIMIT 1",
				[seq.into()],
			)
			.await?
			.ok_or_else(|| query_error("the log has no epoch"))?;
		let epoch: String = row.try_get("", "epoch").map_err(query_error)?;
		Ok(LogPosition {
			epoch: parse_uuid(&epoch)?,
			seq,
			state_seq: 0,
			deletions_after: None,
		})
	}

	/// Where the log ends now, and the last number that was pruned from it.
	async fn bounds(&self) -> Result<(i64, i64), PeerLogError> {
		let row = self
			.one("SELECT last_seq, pruned_seq FROM sync_log_state", [])
			.await?
			.ok_or_else(|| query_error("the log has no state"))?;
		Ok((
			row.try_get("", "last_seq").map_err(query_error)?,
			row.try_get("", "pruned_seq").map_err(query_error)?,
		))
	}

	/// The position of a change in this log, to send along with the change.
	pub async fn position_of(&self, hlc: HLC) -> Result<Option<LogPosition>, PeerLogError> {
		let row = self
			.one(
				"SELECT seq FROM shared_changes WHERE hlc = ?",
				[hlc.to_string().into()],
			)
			.await?;
		let Some(row) = row else { return Ok(None) };
		let seq = row.try_get("", "seq").map_err(query_error)?;
		self.position(seq).await.map(Some)
	}

	/// The part of `position` that is in the history of this log, if the two share any.
	async fn shared_history(
		&self,
		position: LogPosition,
	) -> Result<Option<LogPosition>, PeerLogError> {
		let row = self
			.one(
				"SELECT e.first_seq AS first_seq, COALESCE(
					(SELECT MIN(n.first_seq) - 1 FROM sync_log_epochs n
					WHERE n.first_seq > e.first_seq),
					(SELECT last_seq FROM sync_log_state)
				) AS last_seq FROM sync_log_epochs e WHERE e.epoch = ?",
				[position.epoch.to_string().into()],
			)
			.await?;
		let Some(row) = row else { return Ok(None) };
		let first: i64 = row.try_get("", "first_seq").map_err(query_error)?;
		let last: i64 = row.try_get("", "last_seq").map_err(query_error)?;
		// The epoch is that of the newer of the two, see `position_after`.
		let newest = position.seq.max(position.state_seq);
		Ok((newest >= first).then(|| LogPosition {
			seq: position.seq.min(last),
			state_seq: position.state_seq.min(last),
			..position
		}))
	}

	/// Finds where a peer goes on, which confirms with `cursor` what it already has.
	pub(crate) async fn start_page(
		&self,
		peer: Uuid,
		cursor: LogCursor,
	) -> Result<PageStart, PeerLogError> {
		let (position, state) = match cursor {
			LogCursor::Start => (None, None),
			LogCursor::After(position) => (Some(position), None),
			LogCursor::InState { position, place } => (Some(position), Some(place)),
		};
		let shared = match position {
			Some(position) => self.shared_history(position).await?,
			None => None,
		};
		// First of all, so that no other peer lets the log drop what this one still needs.
		self.set_receipt(peer, shared.map_or(0, |position| position.seq))
			.await?;
		// What is logged while the page is read is not in it.
		let (last_seq, pruned_seq) = self.bounds().await?;
		// The log drops an entry only once each reader has it, so this peer went back in
		// time itself or left the readers for a while. It misses entries that are gone.
		if let Some(after) = shared.filter(|p| p.seq.max(p.state_seq) >= pruned_seq) {
			return Ok(PageStart {
				after,
				state,
				last_seq,
				needs_state: false,
			});
		}
		self.set_receipt(peer, 0).await?;
		Ok(PageStart {
			after: LogPosition {
				epoch: Uuid::nil(),
				seq: 0,
				state_seq: pruned_seq,
				deletions_after: Some(Uuid::nil()),
			},
			state: None,
			last_seq,
			needs_state: true,
		})
	}

	/// Reads up to `limit` deletions or entries for a peer, as long as they fit in `room`.
	///
	/// An entry that no answer has room for would stop the log for ever. It is left out and
	/// named in the page, and the position moves over it. The peer keeps its version of the
	/// record until a smaller change.
	pub(crate) async fn fill_page(
		&self,
		start: PageStart,
		limit: usize,
		mut room: Room,
	) -> Result<LogPage, PeerLogError> {
		let mut page = LogPage {
			deleted: Vec::new(),
			left_out: Vec::new(),
			entries: Vec::new(),
			position: start.after,
			has_more: false,
		};

		// The deletions before the log: an entry can bring a deleted record back.
		while let (Some(after), false) = (page.position.deletions_after, page.has_more) {
			let missing = limit - page.deleted.len();
			let found = self.pruned_deletions(after, missing.min(1000)).await?;
			if found.is_empty() {
				page.position.deletions_after = None;
			}
			for record in found {
				if room.take(&to_json(&record)?) != Fit::Taken {
					page.has_more = true;
					break;
				}
				page.position.deletions_after = Some(record.record_uuid);
				page.deleted.push(record);
			}
			page.has_more |= page.deleted.len() == limit;
		}

		if !page.has_more {
			self.fill_entries(&mut page, start.last_seq, limit, room)
				.await?;
		}
		page.position = self.position_after(page.position).await?;
		Ok(page)
	}

	/// The position of an answer that has no room for more than a part of the full state.
	pub(crate) async fn unfinished(&self, start: PageStart) -> Result<LogPage, PeerLogError> {
		Ok(LogPage {
			deleted: Vec::new(),
			left_out: Vec::new(),
			entries: Vec::new(),
			position: self.position_after(start.after).await?,
			has_more: true,
		})
	}

	async fn fill_entries(
		&self,
		page: &mut LogPage,
		last_seq: i64,
		limit: usize,
		mut room: Room,
	) -> Result<(), PeerLogError> {
		// Sizes first, so that a page of large changes is never in memory as a whole.
		let fetch = i64::try_from(limit).unwrap_or(i64::MAX).saturating_add(1);
		let rows = self
			.all(
				"SELECT seq, length(CAST(data AS BLOB)) AS size FROM shared_changes
				WHERE seq > ? AND seq <= ? ORDER BY seq LIMIT ?",
				[page.position.seq.into(), last_seq.into(), fetch.into()],
			)
			.await?;
		let mut sizes = Vec::with_capacity(rows.len());
		for row in &rows {
			let seq: i64 = row.try_get("", "seq").map_err(query_error)?;
			let size: i64 = row.try_get("", "size").map_err(query_error)?;
			sizes.push((seq, usize::try_from(size).unwrap_or(usize::MAX)));
		}
		let more_rows = sizes.len() > limit;
		sizes.truncate(limit);

		let mut rest = sizes.as_slice();
		while let Some((first, size)) = rest.first().copied() {
			if room.never_fits(size) {
				page.left_out.extend(self.left_out(first, size).await?);
				page.position.seq = first;
				rest = &rest[1..];
				continue;
			}
			let mut bytes = 0usize;
			let count = rest
				.iter()
				.take_while(|(_, size)| {
					bytes = bytes.saturating_add(*size);
					bytes <= READ_AT_ONCE
				})
				.count()
				.max(1);
			let (part, after) = rest.split_at(count);
			rest = after;
			let rows = self
				.all(
					&format!(
						"SELECT {ENTRY_COLUMNS} FROM shared_changes
						WHERE seq >= ? AND seq <= ? ORDER BY seq"
					),
					[first.into(), part[count - 1].0.into()],
				)
				.await?;
			let entries = read_entries(&rows)?;
			// Nothing after the receipt of this peer is dropped, so both reads agree, unless
			// it asks again after it was given up.
			if entries.len() != count {
				return Err(query_error("the log changed while it was read"));
			}
			for (entry, (seq, _)) in entries.into_iter().zip(part) {
				let json = to_json(&entry)?;
				match room.take(&json) {
					Fit::Taken => page.entries.push(entry),
					Fit::Never => page.left_out.push(LeftOut::too_large(
						entry.model_type,
						entry.record_uuid,
						json.len(),
					)),
					Fit::Full => {
						page.has_more = true;
						return Ok(());
					}
				}
				page.position.seq = *seq;
			}
		}
		page.has_more = more_rows;
		if !more_rows {
			page.position.seq = last_seq;
		}
		Ok(())
	}

	/// The record of an entry that is not even read, because of its size.
	async fn left_out(&self, seq: i64, size: usize) -> Result<Option<LeftOut>, PeerLogError> {
		let row = self
			.one(
				"SELECT model_type, record_uuid FROM shared_changes WHERE seq = ?",
				[seq.into()],
			)
			.await?;
		let Some(row) = row else { return Ok(None) };
		let record_uuid: String = row.try_get("", "record_uuid").map_err(query_error)?;
		Ok(Some(LeftOut::too_large(
			row.try_get("", "model_type").map_err(query_error)?,
			parse_uuid(&record_uuid)?,
			size,
		)))
	}

	/// The same place with the epoch that the peer has to name for it.
	///
	/// The peer knows this log up to the newer of the two numbers, so a log that was put
	/// back to before that has another history.
	async fn position_after(&self, place: LogPosition) -> Result<LogPosition, PeerLogError> {
		let known = self.position(place.seq.max(place.state_seq)).await?;
		Ok(LogPosition {
			epoch: known.epoch,
			..place
		})
	}

	/// Records what a peer has of this log, which can also be less than before.
	async fn set_receipt(&self, peer: Uuid, seq: i64) -> Result<(), PeerLogError> {
		self.run(
			"INSERT OR REPLACE INTO peer_log_receipts
			(peer_device_id, seq, up_to_hlc, updated_at) VALUES (?, ?, NULL, ?)",
			[peer.to_string().into(), seq.into(), now().into()],
		)
		.await
		.map(|_| ())
	}

	/// Forgets the position of a peer that went back to a version without positions, so
	/// that it does not hold the log.
	pub async fn drop_receipt_by_position(&self, peer: Uuid) -> Result<(), PeerLogError> {
		self.run(
			"DELETE FROM peer_log_receipts WHERE peer_device_id = ? AND up_to_hlc IS NULL",
			[peer.to_string().into()],
		)
		.await
		.map(|_| ())
	}

	/// Notes that a peer without positions still asks, and returns whether the log gave up
	/// on it before. Then something after its clock can be gone, and it cannot know that.
	pub async fn asked_by_clock(
		&self,
		peer: Uuid,
		since: Option<HLC>,
	) -> Result<bool, PeerLogError> {
		let returned = self
			.run(
				"UPDATE peer_log_receipts SET up_to_hlc = ?
				WHERE peer_device_id = ? AND up_to_hlc = ?",
				[
					since.unwrap_or(HLC::ZERO).to_string().into(),
					peer.to_string().into(),
					GIVEN_UP.into(),
				],
			)
			.await?;
		self.run(
			"UPDATE peer_log_receipts SET updated_at = ? WHERE peer_device_id = ?",
			[now().into(), peer.to_string().into()],
		)
		.await?;
		Ok(returned > 0)
	}

	/// Stops holding the log for peers that did not ask since `since`.
	///
	/// One device that stays away would otherwise keep every change of the others for ever.
	/// It gets the full state when it comes back: its position is then before the last entry
	/// that was dropped, and a peer without positions is marked.
	pub async fn give_up_waiting(&self, since: Timestamp) -> Result<(), PeerLogError> {
		self.run(
			"UPDATE peer_log_receipts SET
				seq = (SELECT last_seq FROM sync_log_state),
				up_to_hlc = CASE WHEN up_to_hlc IS NULL THEN NULL ELSE ? END
			WHERE updated_at < ?",
			[GIVEN_UP.into(), since.to_rfc3339().into()],
		)
		.await
		.map(|_| ())
	}

	/// Forgets every peer that is not in `members`: a device that left the library never
	/// confirms anything again and would hold the log forever.
	pub async fn retain_receipts(&self, members: &[Uuid]) -> Result<usize, PeerLogError> {
		let members = serde_json::to_string(members)
			.map_err(|e| PeerLogError::SerializationError(e.to_string()))?;
		let removed = self
			.run(
				"DELETE FROM peer_log_receipts
				WHERE peer_device_id NOT IN (SELECT value FROM json_each(?))",
				[members.into()],
			)
			.await?;
		Ok(removed as usize)
	}

	/// Whether any peer reads this log, so that it learns about a change only from there.
	pub async fn is_read(&self) -> Result<bool, PeerLogError> {
		let row = self
			.one("SELECT 1 FROM peer_log_receipts LIMIT 1", [])
			.await?;
		Ok(row.is_some())
	}

	/// How far this device got in the log of `peer`.
	pub async fn cursor(&self, peer: Uuid) -> Result<Option<LogPosition>, PeerLogError> {
		Ok(match self.next_request(peer).await? {
			LogCursor::Start => None,
			LogCursor::After(position) | LogCursor::InState { position, .. } => Some(position),
		})
	}

	/// What this device asks `peer` for next: the rest of a full state, or the rest of the log.
	pub async fn next_request(&self, peer: Uuid) -> Result<LogCursor, PeerLogError> {
		let row = self
			.one(
				"SELECT epoch, seq, state_seq, state, deletions_after FROM peer_log_cursors
				WHERE device_uuid = ? AND peer_device_uuid = ?",
				[self.device_id().to_string().into(), peer.to_string().into()],
			)
			.await?;
		let Some(row) = row else {
			return Ok(LogCursor::Start);
		};
		let epoch: String = row.try_get("", "epoch").map_err(query_error)?;
		let position = LogPosition {
			epoch: parse_uuid(&epoch)?,
			seq: row.try_get("", "seq").map_err(query_error)?,
			state_seq: row.try_get("", "state_seq").map_err(query_error)?,
			deletions_after: row
				.try_get::<Option<String>>("", "deletions_after")
				.map_err(query_error)?
				.map(|uuid| parse_uuid(&uuid))
				.transpose()?,
		};
		let state: Option<String> = row.try_get("", "state").map_err(query_error)?;
		let state = state.map(|place| serde_json::from_str(&place)).transpose();
		let state = state.map_err(|e| PeerLogError::ParseError(e.to_string()))?;
		Ok(LogCursor::next(position, state))
	}

	/// Records that this device has everything of the log of `peer` up to `position`.
	pub async fn set_cursor(&self, peer: Uuid, position: LogPosition) -> Result<(), PeerLogError> {
		self.set_next_request(peer, &LogCursor::After(position))
			.await
	}

	/// Records how far this device got with `peer`, also within a full state.
	pub async fn set_next_request(
		&self,
		peer: Uuid,
		cursor: &LogCursor,
	) -> Result<(), PeerLogError> {
		let (position, state) = match cursor {
			LogCursor::Start => return self.forget_cursor(peer).await,
			LogCursor::After(position) => (position, None),
			LogCursor::InState { position, place } => (position, Some(place)),
		};
		let state = state
			.map(serde_json::to_string)
			.transpose()
			.map_err(|e| PeerLogError::SerializationError(e.to_string()))?;
		self.run(
			"INSERT OR REPLACE INTO peer_log_cursors
			(device_uuid, peer_device_uuid, epoch, seq, state_seq, state, deletions_after,
				updated_at)
			VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
			[
				self.device_id().to_string().into(),
				peer.to_string().into(),
				position.epoch.to_string().into(),
				position.seq.into(),
				position.state_seq.into(),
				state.into(),
				position.deletions_after.map(|uuid| uuid.to_string()).into(),
				now().into(),
			],
		)
		.await
		.map(|_| ())
	}

	/// Moves the cursor over a change that `peer` sent as it happened.
	///
	/// Only if it is the next one: with a gap before it, the next catch-up has to fetch
	/// what is missing.
	pub async fn advance_cursor(
		&self,
		peer: Uuid,
		position: LogPosition,
	) -> Result<(), PeerLogError> {
		self.run(
			"UPDATE peer_log_cursors SET seq = ?, updated_at = ?
			WHERE device_uuid = ? AND peer_device_uuid = ? AND epoch = ? AND seq = ?",
			[
				position.seq.into(),
				now().into(),
				self.device_id().to_string().into(),
				peer.to_string().into(),
				position.epoch.to_string().into(),
				position.seq.saturating_sub(1).into(),
			],
		)
		.await
		.map(|_| ())
	}

	/// Forgets the cursor for `peer`, so that the next catch-up with it fetches everything.
	pub async fn forget_cursor(&self, peer: Uuid) -> Result<(), PeerLogError> {
		self.run(
			"DELETE FROM peer_log_cursors WHERE device_uuid = ? AND peer_device_uuid = ?",
			[self.device_id().to_string().into(), peer.to_string().into()],
		)
		.await
		.map(|_| ())
	}

	/// The clock of the last change of each of `records` that this device applied.
	pub async fn clocks_of(&self, records: &[Uuid]) -> Result<HashMap<Uuid, HLC>, PeerLogError> {
		let records = serde_json::to_string(records)
			.map_err(|e| PeerLogError::SerializationError(e.to_string()))?;
		let rows = self
			.all(
				"WITH wanted AS (SELECT value AS uuid FROM json_each(?))
				SELECT record_uuid, MAX(hlc) AS hlc FROM (
					SELECT record_uuid, hlc FROM wanted
						JOIN shared_changes ON record_uuid = uuid WHERE pending = 0
					UNION ALL SELECT record_uuid, hlc FROM wanted
						JOIN pruned_record_clocks ON record_uuid = uuid
				) GROUP BY record_uuid",
				[records.into()],
			)
			.await?;
		rows.iter()
			.map(|row| {
				let uuid: String = row.try_get("", "record_uuid").map_err(query_error)?;
				let hlc: String = row.try_get("", "hlc").map_err(query_error)?;
				Ok((parse_uuid(&uuid)?, parse_hlc(&hlc)?))
			})
			.collect()
	}

	/// The deletions that the log no longer has, in the order of the records.
	///
	/// Neither the log nor the rows of the full state can show them.
	async fn pruned_deletions(
		&self,
		after: Uuid,
		limit: usize,
	) -> Result<Vec<DeletedRecord>, PeerLogError> {
		let rows = self
			.all(
				"SELECT record_uuid, hlc, deleted_model FROM pruned_record_clocks
				WHERE deleted_model IS NOT NULL AND record_uuid > ?
				ORDER BY record_uuid LIMIT ?",
				[
					after.to_string().into(),
					i64::try_from(limit).unwrap_or(i64::MAX).into(),
				],
			)
			.await?;
		rows.iter()
			.map(|row| {
				let uuid: String = row.try_get("", "record_uuid").map_err(query_error)?;
				let hlc: String = row.try_get("", "hlc").map_err(query_error)?;
				Ok(DeletedRecord {
					model_type: row.try_get("", "deleted_model").map_err(query_error)?,
					record_uuid: parse_uuid(&uuid)?,
					hlc: parse_hlc(&hlc)?,
				})
			})
			.collect()
	}

	/// Remembers the clock of a record without logging the change, for a change that no
	/// peer has to learn from this log.
	pub async fn remember_clocks(
		&self,
		clocks: impl IntoIterator<Item = (Uuid, HLC, Option<String>)>,
	) -> Result<(), PeerLogError> {
		let rows: Vec<_> = clocks
			.into_iter()
			.map(|(uuid, hlc, deleted)| (uuid, hlc.to_string(), deleted))
			.collect();
		// One statement per part, so that the first sync of a large library stays fast.
		for part in rows.chunks(5_000) {
			let part = serde_json::to_string(part)
				.map_err(|e| PeerLogError::SerializationError(e.to_string()))?;
			self.run(
				"INSERT INTO pruned_record_clocks (record_uuid, hlc, deleted_model)
				SELECT value ->> 0, value ->> 1, value ->> 2 FROM json_each(?) WHERE true
				ON CONFLICT(record_uuid) DO UPDATE
				SET hlc = excluded.hlc, deleted_model = excluded.deleted_model
				WHERE excluded.hlc > pruned_record_clocks.hlc",
				[part.into()],
			)
			.await?;
		}
		Ok(())
	}
}

#[cfg(test)]
mod tests {
	use std::{path::Path, sync::Arc};

	use tempfile::TempDir;

	use super::*;
	use crate::infra::sync::{ChangeType, FakeTimeSource, HLCGenerator, MAX_CLOCK_AHEAD_MS};

	async fn open(dir: &Path) -> PeerLog {
		// The same device each time, as after a restart.
		PeerLog::open(Uuid::nil(), Uuid::from_u128(1), dir)
			.await
			.unwrap()
	}

	fn change(timestamp: u64) -> SharedChangeEntry {
		SharedChangeEntry {
			hlc: HLC {
				timestamp,
				counter: 0,
				device_id: Uuid::from_u128(9),
			},
			model_type: "tag".into(),
			record_uuid: Uuid::new_v4(),
			change_type: ChangeType::Update,
			data: serde_json::json!({}),
		}
	}

	fn times(page: &LogPage) -> Vec<u64> {
		page.entries.iter().map(|e| e.hlc.timestamp).collect()
	}

	/// Reads one page for a peer, and whether it comes with the full state.
	async fn page(log: &PeerLog, peer: Uuid, cursor: LogCursor, limit: usize) -> (LogPage, bool) {
		let start = log.start_page(peer, cursor).await.unwrap();
		let room = Room::new(1024 * 1024);
		let needs_state = start.needs_state;
		let page = log.fill_page(start, limit, room).await.unwrap();
		(page, needs_state)
	}

	/// Reads everything for a peer, `limit` entries at a time.
	async fn read(
		log: &PeerLog,
		peer: Uuid,
		mut cursor: LogCursor,
		limit: usize,
	) -> (Vec<u64>, usize, LogPosition) {
		let (mut all, mut states) = (Vec::new(), 0);
		for _ in 0..20 {
			let (page, state) = page(log, peer, cursor, limit).await;
			all.extend(times(&page));
			states += usize::from(state);
			cursor = LogCursor::After(page.position);
			if !page.has_more {
				return (all, states, page.position);
			}
		}
		panic!("the log does not end");
	}

	#[tokio::test]
	async fn a_peer_reads_on_in_the_order_of_arrival() {
		let dir = TempDir::new().unwrap();
		let log = open(dir.path()).await;
		let (bob, carol) = (Uuid::new_v4(), Uuid::new_v4());
		for at in [50, 10] {
			log.append(change(at)).await.unwrap();
		}
		let (seen, states, end) = read(&log, bob, LogCursor::Start, 1).await;
		assert_eq!((seen, states), (vec![50, 10], 1));

		// An older change that arrives now is behind nothing that Bob has.
		log.append(change(20)).await.unwrap();
		let (seen, states, end) = read(&log, bob, LogCursor::After(end), 1).await;
		assert_eq!((seen, states), (vec![20], 0));
		let (seen, _, end) = read(&log, bob, LogCursor::After(end), 1).await;
		assert!(seen.is_empty());
		assert_eq!(log.prune_acked().await.unwrap(), 3);

		// Carol starts now. Her first page confirms nothing, so nothing is dropped.
		log.append(change(30)).await.unwrap();
		let (first, state) = page(&log, carol, LogCursor::Start, 10).await;
		assert!(state);
		let (_, _, end) = read(&log, bob, LogCursor::After(end), 10).await;
		read(&log, bob, LogCursor::After(end), 10).await;
		assert_eq!(log.prune_acked().await.unwrap(), 0);
		read(&log, carol, LogCursor::After(first.position), 10).await;
		assert_eq!(log.prune_acked().await.unwrap(), 1);
	}

	#[tokio::test]
	async fn a_log_that_came_back_from_a_copy_does_not_reuse_its_numbers() {
		let (dir, copy) = (TempDir::new().unwrap(), TempDir::new().unwrap());
		let bob = Uuid::new_v4();
		let log = open(dir.path()).await;
		log.append(change(1)).await.unwrap();
		log.conn()
			.execute_unprepared(&format!(
				"VACUUM INTO '{}'",
				copy.path().join("sync.db").display()
			))
			.await
			.unwrap();
		for at in [2, 3] {
			log.append(change(at)).await.unwrap();
		}
		let (_, _, end) = read(&log, bob, LogCursor::Start, 10).await;
		assert_eq!(end.seq, 3);

		let log = open(copy.path()).await;
		let (seen, states, _) = read(&log, bob, LogCursor::After(end), 10).await;
		assert_eq!((seen, states), (vec![], 0), "nothing new, and one history");
		for at in [4, 5, 6] {
			log.append(change(at)).await.unwrap();
		}
		let (seen, states, _) = read(&log, bob, LogCursor::After(end), 10).await;
		assert_eq!((seen, states), (vec![4, 5, 6], 0));

		// A log that was started again shares nothing.
		let other = TempDir::new().unwrap();
		let log = open(other.path()).await;
		log.append(change(7)).await.unwrap();
		let (seen, states, _) = read(&log, bob, LogCursor::After(end), 10).await;
		assert_eq!((seen, states), (vec![7], 1));
	}

	#[tokio::test]
	async fn a_peer_that_went_back_in_time_gets_the_state_once() {
		let dir = TempDir::new().unwrap();
		let log = open(dir.path()).await;
		let bob = Uuid::new_v4();
		log.append(change(1)).await.unwrap();
		let (_, _, old) = read(&log, bob, LogCursor::Start, 10).await;
		for at in 2..=5 {
			log.append(change(at)).await.unwrap();
		}
		let (_, _, end) = read(&log, bob, LogCursor::After(old), 10).await;
		read(&log, bob, LogCursor::After(end), 10).await;
		assert_eq!(log.prune_acked().await.unwrap(), 5);
		for at in 6..=8 {
			log.append(change(at)).await.unwrap();
		}

		// His library is back at the copy with one change, and he reads in small pages.
		let (seen, states, end) = read(&log, bob, LogCursor::After(old), 1).await;
		assert_eq!((seen, states), (vec![6, 7, 8], 1));

		// The answer with the state got lost: he asks from the same place again.
		read(&log, bob, LogCursor::After(end), 10).await;
		log.prune_acked().await.unwrap();
		for _ in 0..2 {
			assert!(page(&log, bob, LogCursor::After(old), 10).await.1);
		}
	}

	#[tokio::test]
	async fn a_live_change_moves_the_cursor_only_without_a_gap() {
		let dir = TempDir::new().unwrap();
		let log = open(dir.path()).await;
		let peer = Uuid::new_v4();
		let at = |epoch, seq| LogPosition {
			epoch: Uuid::from_u128(epoch),
			seq,
			state_seq: 0,
			deletions_after: None,
		};
		log.advance_cursor(peer, at(1, 1)).await.unwrap();
		assert_eq!(log.cursor(peer).await.unwrap(), None);
		log.set_cursor(peer, at(1, 5)).await.unwrap();
		for (live, then) in [(7, 5), (6, 6), (6, 6), (7, 7)] {
			log.advance_cursor(peer, at(1, live)).await.unwrap();
			assert_eq!(log.cursor(peer).await.unwrap(), Some(at(1, then)));
		}
		log.advance_cursor(peer, at(2, 8)).await.unwrap();
		assert_eq!(log.cursor(peer).await.unwrap(), Some(at(1, 7)));

		let logged = change(1);
		log.append(logged.clone()).await.unwrap();
		let position = log.position_of(logged.hlc).await.unwrap().unwrap();
		assert_eq!(position.seq, 1);
		assert_eq!(log.position_of(change(2).hlc).await.unwrap(), None);
	}

	#[tokio::test]
	async fn an_older_peer_acknowledges_what_the_log_held_then() {
		let dir = TempDir::new().unwrap();
		let log = open(dir.path()).await;
		let (old, new) = (Uuid::new_v4(), Uuid::new_v4());
		for at in [10, 20, 30] {
			log.append(change(at)).await.unwrap();
		}
		log.record_ack(old, change(20).hlc).await.unwrap();
		// Arrives late, with a clock before the acknowledged one.
		log.append(change(5)).await.unwrap();
		assert_eq!(log.prune_acked().await.unwrap(), 2);
		let left = log.get_since(None, None).await.unwrap();
		let left: Vec<_> = left.iter().map(|e| e.hlc.timestamp).collect();
		assert_eq!(left, [5, 30]);

		// A peer that confirms positions is not taken at its clock.
		page(&log, new, LogCursor::Start, 10).await;
		log.record_ack(new, change(99).hlc).await.unwrap();
		log.record_ack(old, change(99).hlc).await.unwrap();
		assert_eq!(log.prune_acked().await.unwrap(), 0);
		// It went back to the older version, or left the library.
		log.drop_receipt_by_position(old).await.unwrap();
		assert_eq!(log.retain_receipts(&[old]).await.unwrap(), 1);
		assert_eq!(log.prune_acked().await.unwrap(), 2);
		assert!(log.is_read().await.unwrap());
		assert_eq!(log.retain_receipts(&[]).await.unwrap(), 1);
		assert!(!log.is_read().await.unwrap());
	}

	#[tokio::test]
	async fn a_deletion_and_the_clocks_outlive_the_log() {
		let dir = TempDir::new().unwrap();
		let log = open(dir.path()).await;
		let peer = Uuid::new_v4();
		let edited = change(1);
		let gone = SharedChangeEntry {
			change_type: ChangeType::Delete,
			..change(2)
		};
		for entry in [&edited, &gone] {
			log.append(entry.clone()).await.unwrap();
		}
		let deletion = DeletedRecord {
			model_type: "tag".into(),
			record_uuid: gone.record_uuid,
			hlc: gone.hlc,
		};
		// As long as the entry is in the log, it says so itself.
		let (first, _) = page(&log, peer, LogCursor::Start, 10).await;
		assert!(first.deleted.is_empty() && first.entries.contains(&gone));
		let (_, _, end) = read(&log, peer, LogCursor::Start, 10).await;
		read(&log, peer, LogCursor::After(end), 10).await;
		assert_eq!(log.prune_acked().await.unwrap(), 2);
		let (first, _) = page(&log, peer, LogCursor::Start, 10).await;
		assert_eq!(first.deleted, [deletion]);
		let unknown = Uuid::new_v4();
		let clocks = log.clocks_of(&[edited.record_uuid, unknown]).await.unwrap();
		assert_eq!(clocks, HashMap::from([(edited.record_uuid, edited.hlc)]));
		assert!(
			log.record_clock(gone.record_uuid)
				.await
				.unwrap()
				.unwrap()
				.deleted
		);

		// The record came back with a newer change, and an older clock changes nothing.
		let (newer, older) = (change(3).hlc, change(1).hlc);
		log.remember_clocks([
			(gone.record_uuid, newer, None),
			(gone.record_uuid, older, Some("tag".into())),
		])
		.await
		.unwrap();
		let (first, _) = page(&log, peer, LogCursor::Start, 10).await;
		assert!(first.deleted.is_empty());
		let clock = log.record_clock(gone.record_uuid).await.unwrap().unwrap();
		assert_eq!((clock.hlc, clock.deleted), (newer, false));
	}

	#[tokio::test]
	async fn a_restart_does_not_turn_the_clock_back() {
		let dir = TempDir::new().unwrap();
		let device = Uuid::from_u128(1);
		let now = 1_800_000_000_000;
		let record = Uuid::new_v4();
		let write = |log: PeerLog, now: u64, record: Uuid| async move {
			let clock = HLCGenerator::new(device, Arc::new(FakeTimeSource::new(now)));
			log.resume_clock(&clock).await.unwrap();
			let entries = log
				.append_local(
					&clock,
					"tag",
					ChangeType::Update,
					vec![(record, serde_json::json!({}))],
					None,
				)
				.await
				.unwrap();
			entries[0].hlc
		};

		// The clock of the computer was years ahead and is right after the restart.
		let ahead = write(open(dir.path()).await, now * 2, record).await;
		let same = write(open(dir.path()).await, now, record).await;
		let other = write(open(dir.path()).await, now, Uuid::new_v4()).await;
		assert!(ahead < same && same < other);

		// The same clock from a peer moves only the record it is about.
		let dir = TempDir::new().unwrap();
		let log = open(dir.path()).await;
		let mut theirs = change(now * 2);
		theirs.record_uuid = record;
		log.append(theirs.clone()).await.unwrap();
		let mine = write(log, now, record).await;
		assert!(mine > theirs.hlc);
		let other = write(open(dir.path()).await, now, Uuid::new_v4()).await;
		assert_eq!(other.timestamp, now);

		// A peer within the limit is followed, also after a restart.
		let log = open(dir.path()).await;
		let near = change(now + MAX_CLOCK_AHEAD_MS);
		log.append(near.clone()).await.unwrap();
		assert!(write(log, now, Uuid::new_v4()).await > near.hlc);
	}

	#[tokio::test]
	async fn local_changes_are_logged_in_parts_with_rising_clocks() {
		let dir = TempDir::new().unwrap();
		let log = open(dir.path()).await;
		let clock = HLCGenerator::new(Uuid::from_u128(1), Arc::new(FakeTimeSource::new(5)));
		let records = (0..1_201)
			.map(|n| (Uuid::new_v4(), serde_json::json!(n)))
			.collect();
		let entries = log
			.append_local(&clock, "tag", ChangeType::Insert, records, None)
			.await
			.unwrap();
		assert_eq!(entries.len(), 1_201);
		assert!(entries.windows(2).all(|pair| pair[0].hlc < pair[1].hlc));
		assert_eq!(log.get_since(None, None).await.unwrap(), entries);
	}

	#[tokio::test]
	async fn a_long_list_of_deletions_comes_in_pages_before_the_log() {
		let dir = TempDir::new().unwrap();
		let log = open(dir.path()).await;
		let peer = Uuid::new_v4();
		let mut gone: Vec<Uuid> = (0..2_500).map(|_| Uuid::new_v4()).collect();
		let clocks = gone
			.iter()
			.map(|uuid| (*uuid, change(1).hlc, Some("tag".into())));
		log.remember_clocks(clocks).await.unwrap();
		gone.sort_unstable();
		log.append(change(2)).await.unwrap();

		let (mut received, mut cursor, mut pages) = (Vec::new(), LogCursor::Start, 0);
		let last = loop {
			let (page, state) = page(&log, peer, cursor, 1_100).await;
			assert_eq!(state, pages == 0, "the state comes once");
			received.extend(page.deleted.iter().map(|record| record.record_uuid));
			pages += 1;
			// The peer stores where it is and goes on from there, also after a restart.
			log.set_cursor(peer, page.position).await.unwrap();
			let stored = log.cursor(peer).await.unwrap().unwrap();
			assert_eq!(stored, page.position);
			if !page.has_more {
				break page;
			}
			assert!(page.entries.is_empty(), "the log waits for the deletions");
			// Nothing of the log is confirmed yet.
			assert_eq!(log.prune_acked().await.unwrap(), 0);
			cursor = LogCursor::After(stored);
		};
		assert_eq!((pages, received), (3, gone));
		assert_eq!(times(&last), [2]);
		assert_eq!(
			(last.position.seq, last.position.deletions_after),
			(1, None)
		);
	}

	#[tokio::test]
	async fn a_change_that_waits_does_not_make_a_peer_start_over_again() {
		let dir = TempDir::new().unwrap();
		let (bob, carol) = (Uuid::new_v4(), Uuid::new_v4());
		// A change that waits stays in the log when the ones after it are dropped, here in
		// a later run.
		let log = open(dir.path()).await;
		for at in [1, 2] {
			log.append_pending(&change(at)).await.unwrap();
		}
		let log = open(dir.path()).await;
		for at in [3, 4] {
			log.append(change(at)).await.unwrap();
		}
		let (_, _, end) = read(&log, bob, LogCursor::Start, 10).await;
		read(&log, bob, LogCursor::After(end), 10).await;
		assert_eq!(log.prune_acked().await.unwrap(), 2);
		log.append(change(5)).await.unwrap();

		let (seen, states, end) = read(&log, carol, LogCursor::Start, 1).await;
		assert_eq!((seen, states), (vec![1, 2, 5], 1));
		let (seen, states, _) = read(&log, carol, LogCursor::After(end), 1).await;
		assert_eq!((seen, states), (vec![], 0));
	}

	#[tokio::test]
	async fn a_state_that_broke_off_goes_on_where_it_was() {
		let dir = TempDir::new().unwrap();
		let (bob, carol) = (Uuid::new_v4(), Uuid::new_v4());
		let log = open(dir.path()).await;
		for at in [1, 2] {
			log.append(change(at)).await.unwrap();
		}
		let (_, _, end) = read(&log, bob, LogCursor::Start, 10).await;
		read(&log, bob, LogCursor::After(end), 10).await;
		assert_eq!(log.prune_acked().await.unwrap(), 2);

		// Carol has a part of the rows, and stores where they end.
		let mut start = log.start_page(carol, LogCursor::Start).await.unwrap();
		assert!(start.needs_state);
		let place = StatePlace {
			models: vec!["tag".into(), "collection".into()],
			after: Some(Uuid::from_u128(7)),
		};
		assert_eq!(start.state, None, "the caller knows the models");
		start.state = Some(place.clone());
		let page = log.unfinished(start).await.unwrap();
		assert!(page.has_more && page.entries.is_empty());
		let next = LogCursor::next(page.position, Some(place.clone()));
		log.set_next_request(carol, &next).await.unwrap();

		// Meanwhile Bob reads a new change. The log keeps it for her, also over a restart.
		log.append(change(3)).await.unwrap();
		let (_, _, end) = read(&log, bob, LogCursor::Start, 10).await;
		read(&log, bob, LogCursor::After(end), 10).await;
		assert_eq!(log.prune_acked().await.unwrap(), 0);
		let log = open(dir.path()).await;
		let stored = log.next_request(carol).await.unwrap();
		assert_eq!(stored, next);
		let start = log.start_page(carol, stored).await.unwrap();
		assert!(!start.needs_state, "she does not start over");
		assert_eq!(start.state, Some(place));
		let page = log.fill_page(start, 10, Room::new(1024 * 1024)).await;
		let page = page.unwrap();
		assert_eq!(times(&page), [3]);
		log.set_cursor(carol, page.position).await.unwrap();
		let stored = log.next_request(carol).await.unwrap();
		assert_eq!(stored, LogCursor::After(page.position));
	}

	#[tokio::test]
	async fn the_log_gives_up_on_a_peer_that_stays_away() {
		let dir = TempDir::new().unwrap();
		let log = open(dir.path()).await;
		let (here, away, old) = (Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4());
		log.append(change(1)).await.unwrap();
		let (_, _, place) = read(&log, away, LogCursor::Start, 10).await;
		read(&log, away, LogCursor::After(place), 10).await;
		log.record_ack(old, change(1).hlc).await.unwrap();
		log.append(change(2)).await.unwrap();
		let (_, _, end) = read(&log, here, LogCursor::Start, 10).await;
		read(&log, here, LogCursor::After(end), 10).await;
		assert_eq!(log.prune_acked().await.unwrap(), 1);

		// Everybody asked just now.
		let now = Timestamp::now();
		let ago = |minutes| now - ::time::Duration::minutes(minutes);
		log.give_up_waiting(ago(1)).await.unwrap();
		assert_eq!(log.prune_acked().await.unwrap(), 0);
		log.conn()
			.execute_unprepared(&format!(
				"UPDATE peer_log_receipts SET updated_at = '{}' WHERE peer_device_id <> '{here}'",
				ago(3).to_rfc3339()
			))
			.await
			.unwrap();
		// A peer without positions says that it is there with each request.
		let clock = Some(change(1).hlc);
		assert!(!log.asked_by_clock(old, clock).await.unwrap());
		log.give_up_waiting(ago(2)).await.unwrap();
		assert_eq!(log.prune_acked().await.unwrap(), 0);
		log.give_up_waiting(ago(-2)).await.unwrap();
		assert_eq!(log.prune_acked().await.unwrap(), 1);
		assert!(log.asked_by_clock(old, clock).await.unwrap());
		assert!(!log.asked_by_clock(old, clock).await.unwrap(), "only once");

		// It comes back: what it misses is gone, so it gets the state.
		log.append(change(3)).await.unwrap();
		let (page, state) = page(&log, away, LogCursor::After(place), 10).await;
		assert!(state);
		assert_eq!(times(&page), [3]);
		assert_eq!(log.prune_acked().await.unwrap(), 0, "it counts again");
	}
}
