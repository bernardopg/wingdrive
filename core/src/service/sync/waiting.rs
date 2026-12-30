//! # What waits for a record that is not here yet
//!
//! `sync.db` keeps every update that cannot be stored, and the dependency tracker knows
//! which arrival it waits for. The tracker lives in memory. It is filled again when sync
//! starts, by trying everything that waits.

use std::collections::HashSet;

use anyhow::Result;
use tracing::{debug, warn};
use uuid::Uuid;

use super::{
	peer::PeerSync,
	state::{BufferedUpdate, StateChangeMessage},
};
use crate::{
	infra::sync::{waiting::WaitingRecord, SharedChangeEntry, HLC},
	timestamp::Timestamp,
};

impl PeerSync {
	/// Keeps a record of another device until `missing` is here.
	pub(super) async fn wait_for(
		&self,
		missing: Option<Uuid>,
		change: StateChangeMessage,
	) -> Result<()> {
		debug!(
			model_type = %change.model_type,
			record_uuid = %change.record_uuid,
			missing_uuid = ?missing,
			"A record waits for another one"
		);
		let (model_type, record_uuid) = (change.model_type.clone(), change.record_uuid);
		let changed_at = change.timestamp;
		let update = BufferedUpdate::StateChange(change);
		self.keep_waiting(model_type, record_uuid, missing, changed_at, update)
			.await
	}

	/// Keeps a row of a full state that has no clock, which the log cannot hold.
	pub(super) async fn wait_with_row(
		&self,
		missing: Option<Uuid>,
		row: SharedChangeEntry,
	) -> Result<()> {
		let (model_type, record_uuid) = (row.model_type.clone(), row.record_uuid);
		let update = BufferedUpdate::SharedChange(row);
		self.keep_waiting(model_type, record_uuid, missing, Timestamp::now(), update)
			.await
	}

	async fn keep_waiting(
		&self,
		model_type: String,
		record_uuid: Uuid,
		missing: Option<Uuid>,
		changed_at: Timestamp,
		update: BufferedUpdate,
	) -> Result<()> {
		let record = WaitingRecord {
			model_type,
			record_uuid,
			missing,
			changed_at,
			change: serde_json::to_value(&update)?,
		};
		self.peer_log().keep_waiting(&record).await?;
		self.waiting.lock().unwrap().insert(record_uuid);
		if let Some(missing) = missing {
			self.dependency_tracker()
				.add_dependency(missing, update)
				.await;
		}
		Ok(())
	}

	/// Drops an older version of a record that waits, before a newer one is stored.
	///
	/// Afterwards would be too late: if the daemon stopped in between, the older one came
	/// back at the next start.
	pub(super) async fn supersede(&self, record: Uuid, at: Option<Timestamp>) -> Result<()> {
		if !self.waiting.lock().unwrap().contains(&record) {
			return Ok(());
		}
		if self.peer_log().stop_waiting(record, at).await? {
			self.waiting.lock().unwrap().remove(&record);
		}
		Ok(())
	}

	/// Drops the records of `owner` that wait here but are not among those it still has.
	pub(super) async fn stop_waiting_for_removed(
		&self,
		owner: Uuid,
		model_type: &str,
		still_there: &HashSet<Uuid>,
	) -> Result<()> {
		for (model, uuid) in self.peer_log().waiting_records().await? {
			if model != model_type || still_there.contains(&uuid) {
				continue;
			}
			let record = self.peer_log().waiting_record(&model, uuid).await?;
			let update = record.map(|record| serde_json::from_value(record.change));
			if let Some(BufferedUpdate::StateChange(change)) = update.transpose()? {
				if change.device_id == owner {
					self.supersede(uuid, None).await?;
				}
			}
		}
		Ok(())
	}

	/// Applies the updates that waited for the record `uuid`, and only those.
	///
	/// Works for both cross-type (entry → content_identity) and same-type dependencies.
	/// Boxed, because applying one of them can resolve the next.
	pub(super) fn resolve_waiting(&self, uuid: Uuid) -> futures::future::BoxFuture<'_, ()> {
		Box::pin(async move {
			for update in self.dependency_tracker().resolve(uuid).await {
				let (model_type, record_uuid) = match update {
					BufferedUpdate::SharedChange(entry) if entry.hlc != HLC::ZERO => {
						let record_uuid = entry.record_uuid;
						if let Err(e) = self.apply_shared_change(entry).await {
							warn!(
								error = %e,
								record_uuid = %record_uuid,
								resolved_uuid = %uuid,
								"Failed to apply dependent change after resolving dependency"
							);
						}
						continue;
					}
					BufferedUpdate::SharedChange(row) => (row.model_type, row.record_uuid),
					BufferedUpdate::StateChange(change) => (change.model_type, change.record_uuid),
				};
				self.try_waiting(&model_type, record_uuid).await;
			}
		})
	}

	/// Tries every record that waits. What still misses something waits on.
	pub(super) async fn retry_waiting(&self) -> Result<()> {
		let waiting = self.peer_log().waiting_records().await?;
		self.waiting
			.lock()
			.unwrap()
			.extend(waiting.iter().map(|(_, uuid)| *uuid));
		for (model_type, record_uuid) in waiting {
			self.try_waiting(&model_type, record_uuid).await;
		}
		Ok(())
	}

	/// The version that `sync.db` has counts. The one that the tracker remembers can be
	/// older, or it is stored by now.
	async fn try_waiting(&self, model_type: &str, record_uuid: Uuid) {
		let result = async {
			let record = self.peer_log().waiting_record(model_type, record_uuid);
			let Some(record) = record.await? else {
				return Ok(());
			};
			let stored = match serde_json::from_value(record.change)? {
				BufferedUpdate::StateChange(change) => self.store_state_change(change).await?,
				BufferedUpdate::SharedChange(row) => self.store_row(row).await?,
			};
			if stored {
				self.supersede(record_uuid, Some(record.changed_at)).await?;
			}
			anyhow::Ok(())
		};
		if let Err(error) = result.await {
			warn!(%model_type, %record_uuid, %error, "Could not store a record that waited, it stays for the next try");
		}
	}
}
