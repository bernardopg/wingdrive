//! # The full state of the shared models
//!
//! The log only has what changed since every peer read it, so a new device, and one that was
//! away for too long, gets the rows themselves. They come in pages: a library has more tags
//! and files than one answer can hold.
//!
//! The rows are not a snapshot. While a peer reads them, records change and go. The peer
//! therefore reads the whole log after the last page, and its receipt keeps the log from
//! dropping anything until then.

use std::collections::BTreeMap;

use anyhow::Result;
use serde_json::{Map, Value};
use tracing::{debug, warn};
use uuid::Uuid;

use super::{metrics::ErrorEvent, peer::PeerSync};
use crate::{
	infra::sync::{registry, ApplyError, LeftOut, StatePlace},
	service::network::{
		protocol::{
			frame::{Fit, Room, MAX_MESSAGE},
			sync::frames::MAX_PAGE_RECORDS,
		},
		NetworkingError,
	},
};

/// A page is not larger than this, unless a single row is. The peer waits a minute for each
/// answer, which has to be enough on a slow connection.
const PAGE_BYTES: usize = MAX_MESSAGE;

/// Rows of a model that a device on 3.20 or older gets. It cannot ask for a second page.
const ROWS_FOR_3_20: usize = 100_000;

/// Records that this device remembers to have reported. A library with more of them has one
/// problem and not that many.
const MAX_REPORTED: usize = 10_000;

/// A table that cannot be read. Its peer must not take it for an empty one.
#[derive(Debug, thiserror::Error)]
#[error("could not read {model}: {error}")]
pub(super) struct Unreadable {
	pub model: String,
	pub error: ApplyError,
}

/// Who could not send something
#[derive(Debug, Clone, Copy)]
pub(crate) enum Direction {
	Sent,
	Received,
}

/// A part of the full state
pub(super) struct StatePage {
	/// The rows of each model, as `current_state` of the answer
	pub rows: Map<String, Value>,
	pub left_out: Vec<LeftOut>,
	/// Records that were read
	pub count: usize,
	/// `None` when this was the last page
	pub next: Option<StatePlace>,
}

struct Rows {
	rows: Vec<(Uuid, Value)>,
	left_out: Vec<LeftOut>,
	/// The last record that was read, and how many
	last: Uuid,
	count: usize,
}

impl StatePlace {
	/// The start of the full state.
	pub(super) async fn start() -> Result<Self> {
		let models = registry::state_models()
			.await
			.map_err(|e| anyhow::anyhow!("Failed to compute sync order: {e}"))?;
		Ok(Self {
			models,
			after: None,
		})
	}
}

impl PeerSync {
	/// Reads up to `limit` rows of the full state from `place` on, as long as they fit.
	pub(super) async fn state_page(
		&self,
		mut place: StatePlace,
		limit: usize,
		room: &mut Room,
	) -> Result<StatePage> {
		let mut page = StatePage {
			rows: Map::new(),
			left_out: Vec::new(),
			count: 0,
			next: None,
		};
		let mut bytes = 0;
		while let Some(model) = place.models.first().cloned() {
			if page.count >= limit {
				page.next = Some(place);
				return Ok(page);
			}
			let read = self
				.state_rows(&model, place.after, limit - page.count)
				.await?;
			let Some(read) = read else {
				place.models.remove(0);
				place.after = None;
				continue;
			};
			let mut sent = Vec::with_capacity(read.rows.len());
			let mut left_out = read.left_out;
			let mut full = false;
			for (record_uuid, row) in read.rows {
				let json = serde_json::to_vec(&row)?;
				full = bytes > 0 && bytes + json.len() > PAGE_BYTES;
				if !full {
					match room.take(&json) {
						Fit::Taken => {
							bytes += json.len();
							sent.push(row);
						}
						Fit::Full => full = true,
						Fit::Never => {
							let size = json.len();
							left_out.push(LeftOut::too_large(model.clone(), record_uuid, size));
						}
					}
				}
				if full {
					break;
				}
				place.after = Some(record_uuid);
			}
			if full {
				// The next page reads the others again.
				left_out.retain(|record| Some(record.record_uuid) <= place.after);
			} else {
				place.after = Some(read.last);
			}
			page.left_out.append(&mut left_out);
			page.count += if full { sent.len() } else { read.count };
			if !sent.is_empty() {
				page.rows.insert(model, sent.into());
			}
			if full {
				page.next = Some(place);
				return Ok(page);
			}
		}
		Ok(page)
	}

	/// Reads the next rows of a model. `None` when there are no more.
	async fn state_rows(
		&self,
		model: &str,
		after: Option<Uuid>,
		limit: usize,
	) -> Result<Option<Rows>> {
		let failed = |error| Unreadable {
			model: model.to_string(),
			error,
		};
		let db = self.db();
		let uuids = registry::shared_uuids(model, after, limit, db.clone())
			.await
			.map_err(failed)?;
		let Some(last) = uuids.last().copied() else {
			return Ok(None);
		};
		// Before the rows: a row can be newer than its clock says, which the next change in
		// the log corrects, but it must never be older.
		let clocks = self.peer_log().clocks_of(&uuids).await?;
		let page = registry::shared_rows(model, after, last, db.clone())
			.await
			.map_err(failed)?;
		debug!(%model, count = page.rows.len(), "Read a part of the full state");
		let mut rows = Vec::with_capacity(page.rows.len());
		for (uuid, data) in page.rows {
			let mut row = serde_json::json!({ "uuid": uuid, "data": data });
			if let Some(hlc) = clocks.get(&uuid) {
				// As text: one more object in each row costs far more memory.
				row["hlc"] = hlc.to_string().into();
			}
			rows.push((uuid, row));
		}
		Ok(Some(Rows {
			rows,
			left_out: page.left_out,
			last,
			count: uuids.len(),
		}))
	}

	/// The full state in one answer, for a device on 3.20 or older.
	///
	/// It gets as many rows as it always did, because it would refuse a larger answer. What
	/// it does not get shows up in the sync status of this device.
	pub(super) async fn state_for_3_20(&self, peer: Uuid) -> Result<Value> {
		let mut state = Map::new();
		for model in StatePlace::start().await?.models {
			let (mut rows, mut after, mut count) = (Vec::new(), None, 0);
			while count < ROWS_FOR_3_20 {
				let limit = (ROWS_FOR_3_20 - count).min(MAX_PAGE_RECORDS);
				let Some(read) = self.state_rows(&model, after, limit).await? else {
					break;
				};
				self.report_left_out(peer, Direction::Sent, &read.left_out)
					.await;
				rows.extend(read.rows.into_iter().map(|(_, row)| row));
				after = Some(read.last);
				count += read.count;
			}
			if count == ROWS_FOR_3_20 {
				let more = registry::shared_uuids(&model, after, 1, self.db().clone()).await?;
				if !more.is_empty() {
					self.report_cut_state(peer, Direction::Sent, &model).await;
				}
			}
			if !rows.is_empty() {
				state.insert(model, rows.into());
			}
		}
		Ok(state.into())
	}

	/// Reports what a device on 3.20 or older left out of its state without a word.
	pub(super) async fn check_state_of_3_20(&self, peer: Uuid, state: &Value) {
		for (model, rows) in state.as_object().into_iter().flatten() {
			if rows.as_array().map_or(0, Vec::len) >= ROWS_FOR_3_20 {
				self.report_cut_state(peer, Direction::Received, model)
					.await;
			}
		}
	}

	async fn report_cut_state(&self, peer: Uuid, direction: Direction, model: &str) {
		let who = match direction {
			Direction::Sent => "This device sent another one that runs an older version",
			Direction::Received => "A device that runs an older version sent",
		};
		self.report_error(
			"incomplete",
			format!("{who} only the first {ROWS_FOR_3_20} records of {model}. Update it to get the others."),
			Some(model),
			peer,
		)
		.await;
	}

	/// Names records that a device has and cannot send, once for each peer.
	pub(crate) async fn report_left_out(
		&self,
		peer: Uuid,
		direction: Direction,
		left_out: &[LeftOut],
	) {
		let mut models: BTreeMap<&str, Vec<&LeftOut>> = BTreeMap::new();
		{
			let mut reported = self.reported.lock().unwrap_or_else(|e| e.into_inner());
			for record in left_out {
				if reported.len() < MAX_REPORTED && reported.insert((peer, record.record_uuid)) {
					models.entry(&record.model_type).or_default().push(record);
				}
			}
		}
		for (model, records) in models {
			let who = match direction {
				Direction::Sent => "This device",
				Direction::Received => "Another device",
			};
			let (count, first) = (records.len(), records[0]);
			self.report_error(
				"incomplete",
				format!(
					"{who} cannot send {count} records of {model}. The first is {}: {}",
					first.record_uuid, first.reason
				),
				Some(model),
				peer,
			)
			.await;
		}
	}

	/// Reports a request that this device cannot answer, and returns what the peer hears.
	pub(crate) async fn refuse(&self, peer: Uuid, error: anyhow::Error) -> NetworkingError {
		let model = error.downcast_ref::<Unreadable>().map(|e| e.model.clone());
		let message = format!("Could not answer another device: {error}");
		self.report_error("database", message, model.as_deref(), peer)
			.await;
		NetworkingError::Protocol(error.to_string())
	}

	/// Puts an error into the sync status, which `sync.metrics` and `sync.activity` show.
	pub(super) async fn report_error(
		&self,
		kind: &str,
		message: String,
		model: Option<&str>,
		peer: Uuid,
	) {
		warn!(%peer, model, "{message}");
		let mut event = ErrorEvent::new(kind.to_string(), message).with_device_id(peer);
		if let Some(model) = model {
			event = event.with_model_type(model.to_string());
		}
		self.metrics().record_error(event).await;
	}
}
