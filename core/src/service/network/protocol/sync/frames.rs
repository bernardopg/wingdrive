//! # Sizes of sync messages
//!
//! A batch is counted in records, a frame in bytes. This module picks the frame
//! limit of each sync message and makes the sender keep to it, by moving records
//! to the next page or the next message.

use serde::Serialize;
use uuid::Uuid;

use super::messages::{StateRecord, SyncMessage};
use crate::{
	infra::sync::HLC,
	service::network::protocol::frame::{self, FrameError, Room, MAX_MESSAGE},
};

const MIB: usize = 1024 * 1024;

/// Most records a peer gets in one page. The largest batch a `SyncConfig` preset
/// asks for, in every version. A peer that asks for more pages through the rest.
pub(crate) const MAX_PAGE_RECORDS: usize = 25_000;

/// Most rows of the sync event log a peer gets, which is what a query without a
/// limit returns. No version asks for them.
pub(crate) const MAX_EVENT_LOG_ROWS: u32 = 1000;

/// Largest page of records, for [`MAX_PAGE_RECORDS`] of up to 10 KiB each.
const MAX_PAGE: usize = 256 * MIB;

/// Largest answer to a first catch-up. It carries every shared table at once, up to
/// 100,000 rows of each, because no version can ask for the snapshot in pages. With
/// every row full and its clock that is 1.2 GB.
const MAX_SNAPSHOT: usize = 2048 * MIB;

/// Largest answer that `request` may get, for both sides.
pub(crate) fn answer_limit(request: &SyncMessage) -> usize {
	match request {
		SyncMessage::SharedChangeRequest { since_hlc, .. } => shared_limit(*since_hlc),
		SyncMessage::StateRequest { .. } | SyncMessage::EventLogRequest { .. } => MAX_PAGE,
		_ => MAX_MESSAGE,
	}
}

/// Only a request without a clock gets the full state, in every version. A peer that
/// needs it and asked for something else is told to start over.
fn shared_limit(since_hlc: Option<HLC>) -> usize {
	match since_hlc {
		None => MAX_SNAPSHOT,
		Some(_) => MAX_PAGE,
	}
}

/// What fits in the answer to a request for shared changes, beside the full state.
pub(crate) fn shared_room(
	since_hlc: Option<HLC>,
	current_state: Option<&serde_json::Value>,
) -> serde_json::Result<Room> {
	let state = current_state.map_or(Ok(0), json_size)?;
	Ok(Room::new(MAX_PAGE).within(shared_limit(since_hlc).saturating_sub(state)))
}

/// The length of a value as JSON, without the memory for it.
fn json_size(value: &impl Serialize) -> serde_json::Result<usize> {
	struct Count(usize);

	impl std::io::Write for Count {
		fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
			self.0 += bytes.len();
			Ok(bytes.len())
		}

		fn flush(&mut self) -> std::io::Result<()> {
			Ok(())
		}
	}

	let mut count = Count(0);
	serde_json::to_writer(&mut count, value)?;
	Ok(count.0)
}

/// Where the next page of device-owned records starts.
pub(crate) fn checkpoint_after(records: &[StateRecord]) -> Option<String> {
	records
		.last()
		.map(|record| format!("{}|{}", record.timestamp.to_rfc3339(), record.uuid))
}

/// Serializes an answer of at most `limit` bytes. Records that do not fit wait for
/// the next page, which every version asks for when `has_more` is set.
///
/// An answer with a position in the log is never cut. The position confirms what the
/// answer holds, so an entry that was cut would be lost. Such an answer is filled within
/// its limit instead, see [`shared_room`].
///
/// An answer that cannot be cut becomes an error for the peer, so that it reports the
/// reason and does not take a part for the whole.
pub(crate) fn encode_answer(mut answer: SyncMessage, limit: usize) -> serde_json::Result<Vec<u8>> {
	loop {
		let bytes = serde_json::to_vec(&answer)?;
		let Err(too_large) = frame::check_size(&bytes, limit) else {
			return Ok(bytes);
		};
		drop(bytes);
		if !shorten(&mut answer) {
			tracing::error!(library_id = %answer.library_id(), error = %too_large, "A sync answer does not fit a frame");
			return serde_json::to_vec(&SyncMessage::Error {
				library_id: answer.library_id(),
				message: format!("the answer is too large to send: {too_large}"),
			});
		}
	}
}

/// Drops records from the end of a page. `false` when at most one is left.
fn shorten(answer: &mut SyncMessage) -> bool {
	match answer {
		SyncMessage::StateResponse {
			records,
			checkpoint,
			has_more,
			..
		} if records.len() > 1 => {
			records.truncate(records.len() / 2);
			*checkpoint = checkpoint_after(records);
			*has_more = true;
		}
		SyncMessage::SharedChangeResponse {
			entries,
			current_state,
			has_more,
			position: None,
			..
		} if entries.len() > 1 => {
			// The peer stops at a page without entries, so one has to stay. The
			// snapshot is what makes the answer large, and it cannot be cut.
			entries.truncate(match current_state {
				Some(_) => 1,
				None => entries.len() / 2,
			});
			*has_more = true;
		}
		_ => return false,
	}
	true
}

/// Serializes a message nobody asked for, as several when a batch does not fit one frame.
pub(crate) fn encode_message(message: &SyncMessage) -> Result<Vec<Vec<u8>>, FrameError> {
	encode_message_within(message, MAX_MESSAGE)
}

fn encode_message_within(message: &SyncMessage, limit: usize) -> Result<Vec<Vec<u8>>, FrameError> {
	let bytes = serde_json::to_vec(message).map_err(std::io::Error::from)?;
	let Err(too_large) = frame::check_size(&bytes, limit) else {
		return Ok(vec![bytes]);
	};
	drop(bytes);
	let halves = match message {
		SyncMessage::StateBatch {
			library_id,
			model_type,
			device_id,
			records,
		} if records.len() > 1 => {
			let half = |records: &[StateRecord]| SyncMessage::StateBatch {
				library_id: *library_id,
				model_type: model_type.clone(),
				device_id: *device_id,
				records: records.to_vec(),
			};
			let (first, second) = records.split_at(records.len() / 2);
			[half(first), half(second)]
		}
		SyncMessage::SharedChangeBatch {
			library_id,
			entries,
		} if entries.len() > 1 => {
			let (first, second) = entries.split_at(entries.len() / 2);
			[first, second].map(|entries| SyncMessage::SharedChangeBatch {
				library_id: *library_id,
				entries: entries.to_vec(),
			})
		}
		_ => return Err(too_large),
	};
	let mut frames = Vec::new();
	for half in &halves {
		frames.extend(encode_message_within(half, limit)?);
	}
	Ok(frames)
}

#[cfg(test)]
mod tests {
	use serde_json::{json, Value};

	use super::*;
	use crate::{
		infra::{
			db::entities,
			sync::{
				ChangeType, DeletedRecord, LogCursor, LogPosition, PeerLog, SharedChangeEntry,
				Syncable, HLC,
			},
		},
		timestamp::Timestamp,
	};

	/// Rows of a shared table in one snapshot, in every version.
	const SNAPSHOT_ROWS: usize = 100_000;

	fn text(length: usize) -> Option<String> {
		Some("x".repeat(length))
	}

	fn record(data: Value) -> StateRecord {
		StateRecord {
			uuid: Uuid::new_v4(),
			data,
			timestamp: Timestamp::now(),
		}
	}

	fn change(counter: u64, data: Value) -> SharedChangeEntry {
		SharedChangeEntry {
			hlc: HLC {
				timestamp: 1,
				counter,
				device_id: Uuid::nil(),
			},
			model_type: "content_identity".into(),
			record_uuid: Uuid::new_v4(),
			change_type: ChangeType::Insert,
			data,
		}
	}

	fn state_page(records: Vec<StateRecord>) -> SyncMessage {
		SyncMessage::StateResponse {
			library_id: Uuid::new_v4(),
			model_type: "entry".into(),
			device_id: Uuid::new_v4(),
			records,
			deleted_uuids: vec![],
			checkpoint: None,
			has_more: false,
		}
	}

	/// The tables that grow with the files of a library, with every field in use.
	/// A foreign key travels as the UUID of its row.
	fn full_rows() -> Vec<(&'static str, Value)> {
		use entities::*;

		let now = Timestamp::now();
		let uuid = Uuid::new_v4();
		let reference = |mut row: Value, keys: &[&str]| {
			for key in keys {
				row[*key] = json!(uuid);
			}
			row
		};
		vec![
			(
				content_identity::Model::SYNC_MODEL,
				reference(
					content_identity::Model {
						id: 1,
						uuid: Some(uuid),
						integrity_hash: text(64),
						content_hash: "x".repeat(64),
						mime_type_id: None,
						kind_id: 1,
						// A page of dense text, as OCR reads it.
						text_content: text(3000),
						total_size: i64::MAX,
						entry_count: 1,
						image_media_data_id: None,
						video_media_data_id: None,
						audio_media_data_id: None,
						first_seen_at: now,
						last_verified_at: now,
					}
					.to_sync_json()
					.unwrap(),
					&["mime_type_uuid"],
				),
			),
			(
				image_media_data::Model::SYNC_MODEL,
				image_media_data::Model {
					id: 1,
					uuid,
					width: 12_000,
					height: 12_000,
					blurhash: text(40),
					date_taken: Some(now),
					latitude: Some(-12.123_456_789),
					longitude: Some(-123.123_456_789),
					camera_make: text(32),
					camera_model: text(32),
					lens_model: text(64),
					focal_length: text(16),
					aperture: text(16),
					shutter_speed: text(16),
					iso: Some(12_800),
					orientation: Some(1),
					color_space: text(32),
					color_profile: text(64),
					bit_depth: text(8),
					artist: text(64),
					copyright: text(128),
					description: text(512),
					created_at: now,
					updated_at: now,
				}
				.to_sync_json()
				.unwrap(),
			),
			(
				video_media_data::Model::SYNC_MODEL,
				video_media_data::Model {
					id: 1,
					uuid,
					width: 7680,
					height: 4320,
					blurhash: text(40),
					duration_seconds: Some(12_345.678_9),
					bit_rate: Some(200_000_000),
					codec: text(16),
					pixel_format: text(16),
					color_space: text(16),
					color_range: text(16),
					color_primaries: text(16),
					color_transfer: text(16),
					fps_num: Some(120_000),
					fps_den: Some(1001),
					audio_codec: text(16),
					audio_channels: text(16),
					audio_sample_rate: Some(192_000),
					audio_bit_rate: Some(1_000_000),
					title: text(255),
					artist: text(255),
					album: text(255),
					creation_time: Some(now),
					date_captured: Some(now),
					created_at: now,
					updated_at: now,
				}
				.to_sync_json()
				.unwrap(),
			),
			(
				audio_media_data::Model::SYNC_MODEL,
				audio_media_data::Model {
					id: 1,
					uuid,
					duration_seconds: Some(12_345.678_9),
					bit_rate: Some(1_000_000),
					sample_rate: Some(192_000),
					channels: text(16),
					codec: text(16),
					title: text(255),
					artist: text(255),
					album: text(255),
					album_artist: text(255),
					genre: text(64),
					year: Some(2026),
					track_number: Some(12),
					disc_number: Some(1),
					composer: text(255),
					publisher: text(64),
					copyright: text(128),
					created_at: now,
					updated_at: now,
				}
				.to_sync_json()
				.unwrap(),
			),
			(
				sidecar::Model::SYNC_MODEL,
				sidecar::Model {
					id: 1,
					uuid,
					content_uuid: uuid,
					kind: "transcript".into(),
					variant: "grid@2x".into(),
					format: "webp".into(),
					rel_path: "x".repeat(120),
					source_entry_id: None,
					size: 1_000_000,
					checksum: text(64),
					status: "ready".into(),
					source: text(32),
					version: 1,
					created_at: now,
					updated_at: now,
				}
				.to_sync_json()
				.unwrap(),
			),
			(
				user_metadata::Model::SYNC_MODEL,
				user_metadata::Model {
					id: 1,
					uuid,
					entry_uuid: Some(uuid),
					content_identity_uuid: Some(uuid),
					notes: text(1000),
					favorite: true,
					hidden: false,
					custom_data: json!({}),
					created_at: now,
					updated_at: now,
				}
				.to_sync_json()
				.unwrap(),
			),
			(
				user_metadata_tag::Model::SYNC_MODEL,
				reference(
					user_metadata_tag::Model {
						id: 1,
						user_metadata_id: 1,
						tag_id: 1,
						applied_context: text(64),
						applied_variant: text(64),
						confidence: 0.123_456,
						source: "ai_suggestion".into(),
						instance_attributes: None,
						created_at: now,
						updated_at: now,
						device_uuid: uuid,
						uuid,
						version: 1,
					}
					.to_sync_json()
					.unwrap(),
					&["user_metadata_uuid", "tag_uuid"],
				),
			),
			(
				collection_entry::Model::SYNC_MODEL,
				reference(
					collection_entry::Model {
						collection_id: 1,
						entry_id: 1,
						added_at: now,
						uuid,
						version: 1,
						updated_at: now,
					}
					.to_sync_json()
					.unwrap(),
					&["collection_uuid", "entry_uuid"],
				),
			),
			(
				audit_log::Model::SYNC_MODEL,
				audit_log::Model {
					id: 1,
					uuid: uuid.to_string(),
					action_type: "locations.enable_indexing".into(),
					actor_device_id: uuid.to_string(),
					targets: "{}".into(),
					status: audit_log::ActionStatus::Completed,
					job_id: None,
					created_at: now,
					completed_at: Some(now),
					error_message: None,
					result_payload: Some("Action completed successfully".into()),
					version: 2,
				}
				.to_sync_json()
				.unwrap(),
			),
		]
	}

	#[test]
	fn the_largest_sync_answers_fit_their_limits() {
		// The snapshot holds each of these tables at once, up to its row limit.
		let mut snapshot = 0;
		for (model, data) in full_rows() {
			let clock = HLC {
				timestamp: u64::MAX,
				counter: u64::MAX,
				device_id: Uuid::nil(),
			};
			let state_row = |data: &Value| json!({ "uuid": Uuid::nil(), "data": data, "hlc": clock.to_string() });
			snapshot += (json_size(&state_row(&data)).unwrap() + 1) * SNAPSHOT_ROWS;

			// JSON that is nothing but such rows is accepted, also when no optional field
			// is set, which leaves the most structure for its size.
			let mut sparse = data.clone();
			for (key, value) in sparse.as_object_mut().unwrap() {
				if key != "uuid" && value.is_string() {
					*value = Value::Null;
				}
			}
			for data in [data, sparse] {
				let entry = serde_json::to_vec(&change(1, data.clone())).unwrap();
				let row = serde_json::to_vec(&state_row(&data)).unwrap();
				// 3.20 and older send a row without a clock.
				let old_row =
					serde_json::to_vec(&json!({ "uuid": Uuid::nil(), "data": data })).unwrap();
				for json in [row, old_row, entry] {
					let factor = frame::tree_size(&json) as f64 / json.len() as f64;
					assert!(
						factor < frame::MAX_TREE_FACTOR as f64 * 0.8,
						"{model} takes {factor:.1} times its size"
					);
				}
			}
		}
		// A fifth stays free for more rows of small tables and for the first deletions.
		assert!(
			snapshot < MAX_SNAPSHOT / 5 * 4,
			"snapshot of {snapshot} bytes"
		);

		// A page of deletions is small, and a list of nothing else is accepted.
		let deleted = serde_json::to_vec(&DeletedRecord {
			model_type: "tag".into(),
			record_uuid: Uuid::nil(),
			hlc: change(1, Value::Null).hlc,
		})
		.unwrap();
		assert!(deleted.len() * MAX_PAGE_RECORDS < MAX_MESSAGE);
		let factor = frame::tree_size(&deleted) as f64 / deleted.len() as f64;
		assert!(factor < frame::MAX_TREE_FACTOR as f64 * 0.5, "{factor:.1}");

		// A folder at the longest path that Linux takes, with a name of the longest length.
		let now = Timestamp::now();
		let mut entry = entities::entry::Model {
			id: 1,
			uuid: Some(Uuid::new_v4()),
			name: "x".repeat(255),
			kind: 1,
			extension: text(255),
			metadata_id: None,
			content_id: None,
			size: i64::MAX,
			aggregate_size: i64::MAX,
			child_count: i32::MAX,
			file_count: i32::MAX,
			created_at: now,
			modified_at: now,
			accessed_at: Some(now),
			indexed_at: Some(now),
			permissions: text(10),
			inode: Some(i64::MAX),
			parent_id: None,
			volume_id: None,
		}
		.to_sync_json()
		.unwrap();
		entry["directory_path"] = json!("x".repeat(4096));
		for key in [
			"metadata_uuid",
			"content_uuid",
			"parent_uuid",
			"volume_uuid",
		] {
			entry[key] = json!(Uuid::new_v4());
		}
		let row = serde_json::to_vec(&record(entry)).unwrap().len() + 1;
		assert!(
			row * MAX_PAGE_RECORDS < MAX_PAGE,
			"page of {row} byte entries"
		);
		// The largest `realtime_batch_max_entries` of a preset is 200.
		assert!(row * 200 < MAX_MESSAGE, "batch of {row} byte entries");
	}

	#[test]
	fn pages_that_were_cut_hold_every_record_once() {
		let all: Vec<_> = (0..100)
			.map(|i| record(json!({ "name": format!("file {i}"), "text": text(200) })))
			.collect();
		let limit = 5000;
		let mut received = Vec::new();
		let mut rest = all.as_slice();
		let mut pages = 0;
		while !rest.is_empty() {
			let bytes = encode_answer(state_page(rest.to_vec()), limit).unwrap();
			assert!(bytes.len() <= limit);
			let SyncMessage::StateResponse {
				records,
				checkpoint,
				has_more,
				..
			} = serde_json::from_slice(&bytes).unwrap()
			else {
				panic!("not a page");
			};
			assert_eq!(has_more, records.len() < rest.len());
			let last = records.last().expect("a page is never empty");
			assert_eq!(
				checkpoint,
				has_more.then(|| format!("{}|{}", last.timestamp.to_rfc3339(), last.uuid))
			);
			rest = &rest[records.len()..];
			received.extend(records.into_iter().map(|record| record.uuid));
			pages += 1;
		}
		assert!(pages > 1);
		assert_eq!(
			received,
			all.iter().map(|record| record.uuid).collect::<Vec<_>>()
		);
	}

	#[test]
	fn a_snapshot_is_whole_or_an_error() {
		let answer = |entries: u64, rows: usize| SyncMessage::SharedChangeResponse {
			library_id: Uuid::nil(),
			entries: (0..entries)
				.map(|i| change(i, json!({ "text": text(100) })))
				.collect(),
			current_state: Some(json!({ "tag": vec!["row"; rows] })),
			has_more: false,
			position: None,
			deleted: vec![],
			start_over: false,
		};
		let decode = |message: SyncMessage, limit: usize| -> SyncMessage {
			let bytes = encode_answer(message, limit).unwrap();
			assert!(bytes.len() <= limit);
			serde_json::from_slice(&bytes).unwrap()
		};

		// The changes wait for the next page, which starts after the one that stays.
		let SyncMessage::SharedChangeResponse {
			entries,
			current_state,
			has_more,
			..
		} = decode(answer(50, 100), 2000)
		else {
			panic!("not a page");
		};
		assert_eq!(entries.len(), 1);
		assert_eq!(current_state.unwrap()["tag"].as_array().unwrap().len(), 100);
		assert!(has_more);

		// A part of the snapshot would pass for all of it.
		let SyncMessage::Error { message, .. } = decode(answer(50, 1000), 2000) else {
			panic!("not an error");
		};
		assert!(message.contains("too large to send"), "{message}");
	}

	/// An answer as `PeerSync::answer_shared_request` builds it, with a small frame.
	async fn answer(log: &PeerLog, peer: Uuid, cursor: LogCursor, limit: usize) -> SyncMessage {
		let start = log.start_page(peer, cursor).await.unwrap();
		let page = log.fill_page(start, 1_000, Room::new(limit)).await.unwrap();
		SyncMessage::SharedChangeResponse {
			library_id: Uuid::nil(),
			entries: page.entries,
			current_state: None,
			has_more: page.has_more,
			position: Some(page.position),
			deleted: page.deleted,
			start_over: false,
		}
	}

	#[tokio::test]
	async fn a_page_over_the_limit_loses_no_change() {
		let dir = tempfile::tempdir().unwrap();
		let log = PeerLog::open(Uuid::nil(), Uuid::from_u128(1), dir.path())
			.await
			.unwrap();
		let limit = 20_000;
		let (mut gone, mut all) = (Vec::new(), Vec::new());
		for i in 0..300 {
			let uuid = Uuid::new_v4();
			gone.push(uuid);
			log.remember_clocks([(uuid, change(i, Value::Null).hlc, Some("tag".into()))])
				.await
				.unwrap();
		}
		gone.sort_unstable();
		for i in 0..200usize {
			// Some fill most of a frame, and three do not fit any.
			let length = match i {
				0 | 77 | 199 => limit,
				_ if i % 20 == 5 => limit * 3 / 4,
				_ => i * 7,
			};
			let entry = change(i as u64, json!({ "text": text(length) }));
			if length < limit {
				all.push(entry.record_uuid);
			}
			log.append(entry).await.unwrap();
		}

		let peer = Uuid::new_v4();
		let (mut deletions, mut received, mut answers) = (Vec::new(), Vec::new(), 0);
		let mut cursor = LogCursor::Start;
		loop {
			let bytes = encode_answer(answer(&log, peer, cursor, limit).await, limit).unwrap();
			assert!(bytes.len() <= limit);
			let SyncMessage::SharedChangeResponse {
				entries,
				position: Some(position),
				has_more,
				deleted,
				..
			} = frame::parse_json(&bytes).unwrap()
			else {
				panic!("not a page of the log");
			};
			assert!(
				!has_more || entries.len() + deleted.len() > 0,
				"each answer brings something"
			);
			deletions.extend(deleted.iter().map(|record| record.record_uuid));
			received.extend(entries.iter().map(|entry| entry.record_uuid));
			answers += 1;
			// Whatever the peer confirms now is dropped, and is not missed.
			log.prune_acked().await.unwrap();
			cursor = LogCursor::After(position);
			if !has_more {
				break;
			}
		}
		assert!(answers > 10);
		assert_eq!(deletions, gone);
		assert_eq!(received, all, "each change once and in order");
		// The next request confirms the last page, and the log has nothing left.
		answer(&log, peer, cursor, limit).await;
		log.prune_acked().await.unwrap();
		assert_eq!(log.count().await.unwrap(), 0);
	}

	#[test]
	fn an_answer_with_a_position_is_never_cut() {
		let answer = SyncMessage::SharedChangeResponse {
			library_id: Uuid::nil(),
			entries: (0..50)
				.map(|i| change(i, json!({ "text": text(100) })))
				.collect(),
			current_state: None,
			has_more: false,
			position: Some(LogPosition {
				epoch: Uuid::nil(),
				seq: 50,
				state_seq: 0,
				deletions_after: None,
			}),
			deleted: vec![],
			start_over: false,
		};
		let bytes = encode_answer(answer, 2_000).unwrap();
		assert!(bytes.len() <= 2_000);
		let answer: SyncMessage = serde_json::from_slice(&bytes).unwrap();
		assert!(matches!(answer, SyncMessage::Error { .. }), "{answer:?}");
	}

	#[test]
	fn only_a_request_without_a_clock_gets_the_room_for_the_full_state() {
		let request = |since_hlc, cursor| SyncMessage::SharedChangeRequest {
			library_id: Uuid::nil(),
			since_hlc,
			limit: 1,
			cursor,
		};
		let clock = change(1, Value::Null).hlc;
		for cursor in [None, Some(LogCursor::Start)] {
			assert_eq!(answer_limit(&request(None, cursor)), MAX_SNAPSHOT);
			assert_eq!(answer_limit(&request(Some(clock), cursor)), MAX_PAGE);
		}

		// The page beside the state is no larger than any other, and smaller when the
		// state is large.
		let whole = Room::new(MAX_PAGE).bytes();
		let state = json!({ "tag": ["x".repeat(1_000)] });
		assert_eq!(shared_room(None, None).unwrap().bytes(), whole);
		assert_eq!(shared_room(None, Some(&state)).unwrap().bytes(), whole);
		assert_eq!(shared_room(Some(clock), None).unwrap().bytes(), whole);
		assert_eq!(
			shared_room(Some(clock), Some(&state)).unwrap().bytes(),
			whole - json_size(&state).unwrap()
		);
	}

	#[test]
	fn a_batch_that_does_not_fit_goes_out_in_parts() {
		let batch = SyncMessage::StateBatch {
			library_id: Uuid::nil(),
			model_type: "entry".into(),
			device_id: Uuid::nil(),
			records: (0..9)
				.map(|_| record(json!({ "text": text(100) })))
				.collect(),
		};
		let changes = SyncMessage::SharedChangeBatch {
			library_id: Uuid::nil(),
			entries: (0..9)
				.map(|i| change(i, json!({ "text": text(100) })))
				.collect(),
		};
		let ids = |message: &SyncMessage| -> Vec<Uuid> {
			match message {
				SyncMessage::StateBatch { records, .. } => {
					records.iter().map(|record| record.uuid).collect()
				}
				SyncMessage::SharedChangeBatch { entries, .. } => {
					entries.iter().map(|entry| entry.record_uuid).collect()
				}
				other => panic!("unexpected {other:?}"),
			}
		};
		for message in [batch, changes] {
			assert_eq!(encode_message(&message).unwrap().len(), 1);

			let parts = encode_message_within(&message, 1000).unwrap();
			assert!(parts.len() > 1 && parts.iter().all(|part| part.len() <= 1000));
			let received: Vec<Uuid> = parts
				.iter()
				.flat_map(|part| ids(&serde_json::from_slice(part).unwrap()))
				.collect();
			assert_eq!(received, ids(&message));

			// One record that is too large on its own is not sent at all.
			assert!(matches!(
				encode_message_within(&message, 200),
				Err(FrameError::TooLarge { limit: 200, .. })
			));
		}
	}
}
