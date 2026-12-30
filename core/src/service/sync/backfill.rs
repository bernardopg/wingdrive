//! Backfill logic for new devices joining a library
//!
//! Handles the complete backfill flow:
//! 1. Peer selection
//! 2. Device-owned state sync
//! 3. Shared resource sync
//! 4. Buffer processing
//! 5. Transition to ready

use super::{
	metrics::SyncMetricsCollector,
	peer::{PeerSync, StateRow},
	protocol_handler::LogSyncHandler,
	state::{select_backfill_peer, BackfillCheckpoint, DeviceSyncState, PeerInfo},
};
use crate::{
	infra::sync::{
		ChangeType, DeletedRecord, LogCursor, PeerWatermarkStore, SharedChangeEntry, HLC,
	},
	service::network::protocol::sync::messages::{StateRecord, SyncMessage},
};
use anyhow::Result;

use std::collections::HashMap;
use std::sync::Arc;
use tokio::sync::{oneshot, Mutex};
use tracing::{debug, info, warn};
use uuid::Uuid;

/// Device-owned models a full pass reconciles: their sync timestamp is written
/// locally on every apply, so it tells when this device last received a record.
/// Volumes keep the owner's `last_seen_at` and stay out.
const RECONCILED_MODELS: &[&str] = &["location", "entry"];

/// Result of a backfill request that did not fail.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BackfillOutcome {
	/// The device pulled the peer's state and is now Ready.
	Completed,
	/// Another path changed the sync state first, so no backfill ran.
	Skipped,
}

/// Manages backfill process for new devices
pub struct BackfillManager {
	library_id: Uuid,
	device_id: Uuid,
	peer_sync: Arc<PeerSync>,
	log_handler: Arc<LogSyncHandler>,
	config: Arc<crate::infra::sync::SyncConfig>,
	metrics: Arc<SyncMetricsCollector>,
	batch_aggregator: Arc<crate::infra::sync::BatchAggregator>,

	/// Pending state request channel (backfill is sequential, only one at a time)
	pending_state_response: Arc<Mutex<Option<oneshot::Sender<SyncMessage>>>>,

	/// Pending shared change request channel
	pending_shared_response: Arc<Mutex<Option<oneshot::Sender<SyncMessage>>>>,

	/// One pass at a time. The position that a request sends confirms what this device
	/// has; a slower pass beside it would seem to go back.
	pass: Mutex<()>,
}

impl BackfillManager {
	pub fn new(
		library_id: Uuid,
		device_id: Uuid,
		peer_sync: Arc<PeerSync>,
		log_handler: Arc<LogSyncHandler>,
		config: Arc<crate::infra::sync::SyncConfig>,
		metrics: Arc<SyncMetricsCollector>,
		batch_aggregator: Arc<crate::infra::sync::BatchAggregator>,
	) -> Self {
		Self {
			library_id,
			device_id,
			peer_sync,
			log_handler,
			config,
			metrics,
			batch_aggregator,
			pending_state_response: Arc::new(Mutex::new(None)),
			pending_shared_response: Arc::new(Mutex::new(None)),
			pass: Mutex::new(()),
		}
	}

	/// Get metrics collector for peer latency lookups
	pub fn metrics(&self) -> &Arc<SyncMetricsCollector> {
		&self.metrics
	}

	/// Get log handler for protocol operations
	pub fn log_handler(&self) -> &Arc<LogSyncHandler> {
		&self.log_handler
	}

	/// Deliver a StateResponse to waiting request
	///
	/// Called by protocol handler when StateResponse is received.
	pub async fn deliver_state_response(&self, response: SyncMessage) -> Result<()> {
		let mut pending = self.pending_state_response.lock().await;

		if let Some(sender) = pending.take() {
			sender.send(response).map_err(|_| {
				anyhow::anyhow!("Failed to deliver StateResponse - receiver dropped")
			})?;
		} else {
			warn!("Received StateResponse but no pending request");
		}

		Ok(())
	}

	/// Deliver a SharedChangeResponse to waiting request
	///
	/// Called by protocol handler when SharedChangeResponse is received.
	pub async fn deliver_shared_response(&self, response: SyncMessage) -> Result<()> {
		let mut pending = self.pending_shared_response.lock().await;

		if let Some(sender) = pending.take() {
			sender.send(response).map_err(|_| {
				anyhow::anyhow!("Failed to deliver SharedChangeResponse - receiver dropped")
			})?;
		} else {
			warn!("Received SharedChangeResponse but no pending request");
		}

		Ok(())
	}

	/// Start complete backfill process
	///
	/// Returns `BackfillOutcome::Skipped` without touching the state when the device is
	/// already Ready, catching up or paused by the time the backfill would begin.
	pub async fn start_backfill(&self, available_peers: Vec<PeerInfo>) -> Result<BackfillOutcome> {
		// Generate session ID for correlation
		let session_id = Uuid::new_v4();
		let start_time = crate::timestamp::Timestamp::now();

		let _pass = self.pass.lock().await;

		// Counts the session as active until this function returns, on success or not.
		let session = self.metrics.begin_backfill_session();

		// Log backfill session started
		if let Some(event_logger) = self.metrics.event_logger().read().await.as_ref() {
			use crate::infra::sync::{SyncEventLog, SyncEventType};
			use serde_json::json;

			let event = SyncEventLog::new(
				self.device_id,
				SyncEventType::BackfillSessionStarted,
				format!(
					"Backfill session started with {} available peers",
					available_peers.len()
				),
			)
			.with_correlation_id(session_id)
			.with_details(json!({
				"peer_count": available_peers.len(),
			}));

			let _ = event_logger.log(event).await;
		}

		info!(
			library_id = %self.library_id,
			device_id = %self.device_id,
			peer_count = available_peers.len(),
			session_id = %session_id,
			"Starting backfill process"
		);

		// Phase 1: Select best peer
		let selected_peer =
			select_backfill_peer(available_peers.clone()).map_err(|e| anyhow::anyhow!("{}", e))?;

		debug!(
			selected_peer = %selected_peer,
			"Selected backfill peer"
		);

		// Log peer selection details
		if let Some(event_logger) = self.metrics.event_logger().read().await.as_ref() {
			use crate::infra::sync::{SyncEventLog, SyncEventType};
			use serde_json::json;

			let peer_details: Vec<_> = available_peers
				.iter()
				.map(|p| {
					json!({
						"device_id": p.device_id.to_string(),
						"is_online": p.is_online,
						"has_complete_state": p.has_complete_state,
						"latency_ms": p.latency_ms,
						"active_syncs": p.active_syncs,
						"selected": p.device_id == selected_peer,
					})
				})
				.collect();

			let event = SyncEventLog::new(
				self.device_id,
				SyncEventType::BackfillSessionStarted,
				format!(
					"Selected peer {} from {} candidates",
					selected_peer,
					available_peers.len()
				),
			)
			.with_correlation_id(session_id)
			.with_peer(selected_peer)
			.with_details(json!({
				"candidates": peer_details,
			}));

			let _ = event_logger.log(event).await;
		}

		// Set state to Backfilling, unless the state moved on while the peer was chosen.
		// The sync loop decides to backfill from a state it read before several awaits, so a
		// pause or a Ready set in that window must win over the stale decision.
		{
			let mut state = self.peer_sync.state.write().await;
			let old_state = *state;
			if matches!(
				old_state,
				DeviceSyncState::Ready
					| DeviceSyncState::CatchingUp { .. }
					| DeviceSyncState::Paused
			) {
				info!(
					state = ?old_state,
					session_id = %session_id,
					"Sync state changed before backfill started, skipping backfill"
				);
				return Ok(BackfillOutcome::Skipped);
			}
			*state = DeviceSyncState::Backfilling {
				peer: selected_peer,
				progress: 0,
			};
			info!(
				from_state = ?old_state,
				to_state = ?DeviceSyncState::Backfilling { peer: selected_peer, progress: 0 },
				peer = %selected_peer,
				"Sync state transition"
			);
			self.peer_sync
				.record_state_change(
					old_state,
					DeviceSyncState::Backfilling {
						peer: selected_peer,
						progress: 0,
					},
					"backfill_started",
				)
				.await;
		}

		// Phases 2 + 3 run inside the in_backfill scope so per-record hooks
		// (entry_closure rebuild, resource event emission) can short-circuit
		// — the post_backfill_rebuild pass below handles the bulk work.
		let (max_shared_hlc, final_state_checkpoint) = crate::infra::sync::in_backfill(async {
			// Phase 2: Backfill shared resources FIRST (entries depend on content_identities)
			let max_shared_hlc = self
				.backfill_shared_resources(selected_peer, true)
				.await?;

			// Phase 3: Backfill device-owned state (after shared dependencies exist)
			// For initial backfill, don't use watermark (get everything)
			let final_state_checkpoint = self
				.backfill_device_owned_state(selected_peer, None, false)
				.await?;

			// Phase 3b: the records of library devices that are offline, through the same peer
			if let Err(error) = self.relay_absent_devices(selected_peer).await {
				warn!(peer = %selected_peer, %error, "Could not fetch the records of offline devices through this peer");
			}

			// The records that arrived last can be what a shared change waits for.
			self.peer_sync.retry_pending(true).await?;

			Ok::<_, anyhow::Error>((max_shared_hlc, final_state_checkpoint))
		})
		.await?;

		// Phase 3.5: Run post-backfill rebuilds via registry (polymorphic)
		// Models that registered post_backfill_rebuild will have their derived tables rebuilt
		// (e.g., entry_closure for entries, tag_closure for tag_relationships)
		debug!("Running post-backfill rebuilds via registry...");
		if let Err(e) =
			crate::infra::sync::registry::run_post_backfill_rebuilds(self.peer_sync.db().clone())
				.await
		{
			tracing::warn!("Post-backfill rebuild had errors: {}", e);
			// Don't fail backfill, just warn
		}

		// Coarse UI invalidation: per-record resource events were suppressed
		// during backfill to avoid O(N) fan-out queries. One Refresh tells the
		// frontend to drop any cached views that may now be stale.
		self.peer_sync
			.event_bus()
			.emit(crate::infra::event::Event::Refresh);

		// Phase 4: Transition to ready (processes buffer)
		self.peer_sync.transition_to_ready().await?;

		// Phase 5: Set initial watermarks from actual received data (not local DB query)
		self.set_initial_watermarks_after_backfill(
			selected_peer,
			final_state_checkpoint,
			max_shared_hlc,
		)
		.await?;

		self.peer_sync
			.peer_log()
			.complete_initial_backfill()
			.await?;

		session.complete();

		// Log backfill session completed
		if let Some(event_logger) = self.metrics.event_logger().read().await.as_ref() {
			use crate::infra::sync::{SyncEventLog, SyncEventType};

			let duration_ms = crate::timestamp::Timestamp::now()
				.signed_duration_since(start_time)
				.whole_milliseconds()
				.max(0) as u64;

			let event = SyncEventLog::new(
				self.device_id,
				SyncEventType::BackfillSessionCompleted,
				format!("Backfill session completed successfully"),
			)
			.with_correlation_id(session_id)
			.with_peer(selected_peer)
			.with_duration_ms(duration_ms);

			let _ = event_logger.log(event).await;
		}

		info!(session_id = %session_id, "Backfill complete, device is ready");

		Ok(BackfillOutcome::Completed)
	}

	/// Perform incremental catch-up using watermarks
	///
	/// Called when device is Ready and reconnects after offline period.
	/// Only fetches device-owned records newer than our watermarks, and the shared
	/// changes after our position in the log of this peer.
	pub async fn catch_up_from_peer(
		&self,
		peer: Uuid,
		state_watermark: Option<crate::timestamp::Timestamp>,
	) -> Result<()> {
		// No state watermark means nothing device-owned came from this peer yet (a
		// phone without locations never sends any): the catch-up starts from the
		// beginning, which is the normal first sync, not a stale one.
		let Some(watermark) = state_watermark else {
			info!(peer = %peer, "No state watermark for this peer yet, catching up from the start");
			let reconcile = self.reconciliation_due(peer).await;
			return self.catch_up_since(peer, None, reconcile).await;
		};

		// Force a full sync when the last known-good point is too old (tombstones may
		// be pruned). A watermark only moves when the peer sends newer records, so a
		// model that never changes would stay old forever and force one every time.
		let reconciled_at = self
			.peer_sync
			.get_reconciled_at(peer)
			.await
			.unwrap_or_default();
		let watermark_age =
			crate::timestamp::Timestamp::now() - last_known_good(watermark, reconciled_at);

		let threshold_days = self.config.retention.force_full_sync_threshold_days;
		let effective_state_watermark =
			if watermark_age > ::time::Duration::days(threshold_days as i64) {
				warn!(
				"State watermark is {} days old (> {} days), forcing full sync to ensure consistency",
				watermark_age.whole_days(),
				threshold_days
			);

				// Log watermark age event
				if let Some(event_logger) = self.metrics.event_logger().read().await.as_ref() {
					use crate::infra::sync::{EventSeverity, SyncEventLog, SyncEventType};
					use serde_json::json;

					let event = SyncEventLog::new(
						self.device_id,
						SyncEventType::SyncError,
						format!(
							"Watermark too old: {} days (threshold: {} days), forcing full sync",
							watermark_age.whole_days(),
							threshold_days
						),
					)
					.with_peer(peer)
					.with_severity(EventSeverity::Warning)
					.with_details(json!({
						"watermark_age_days": watermark_age.whole_days(),
						"threshold_days": threshold_days,
						"action": "force_full_sync",
					}));

					let _ = event_logger.log(event).await;
				}

				None // Force full sync
			} else {
				state_watermark
			};

		// A stale watermark means tombstones may be gone: compare everything.
		let reconcile = effective_state_watermark.is_none() || self.reconciliation_due(peer).await;
		self.catch_up_since(peer, effective_state_watermark, reconcile)
			.await
	}

	/// Reconciles `peer`'s device-owned data now, whether or not it is due: fetches
	/// everything the peer owns and removes local copies of records it no longer has.
	pub async fn reconcile_with_peer(&self, peer: Uuid) -> Result<()> {
		self.catch_up_since(peer, None, true).await
	}

	/// True when this peer's device-owned data was never reconciled in full, or
	/// the last time is older than `reconcile_interval_days`.
	async fn reconciliation_due(&self, peer: Uuid) -> bool {
		let interval = ::time::Duration::days(self.config.retention.reconcile_interval_days as i64);
		match self.peer_sync.get_reconciled_at(peer).await {
			Ok(Some(at)) => crate::timestamp::Timestamp::now() - at >= interval,
			Ok(None) => true,
			Err(error) => {
				warn!(peer = %peer, %error, "Could not read reconciliation time; reconciling");
				true
			}
		}
	}

	/// Backfills the shared changes this device has not received from `peer` and
	/// device-owned state after `state_watermark` (`None` = everything), then records the
	/// watermarks.
	///
	/// With `reconcile`, both are fetched in full and local copies of device-owned
	/// records the peer no longer has are removed (`reconcile_device_owned_model`).
	async fn catch_up_since(
		&self,
		peer: Uuid,
		effective_state_watermark: Option<crate::timestamp::Timestamp>,
		reconcile: bool,
	) -> Result<()> {
		let _pass = self.pass.lock().await;
		let session = self.metrics.begin_backfill_session();

		debug!(
			peer = %peer,
			state_since = ?effective_state_watermark,
			reconcile,
			"Starting incremental catch-up"
		);

		// Backfill shared resources FIRST (device-owned models depend on them)
		// A reconciliation starts over, so the peer adds its full shared state: a
		// record that never reached its log (content identities the watcher created
		// before 3.8.1) arrives that way, and entries waiting on it can apply.
		let max_shared_hlc = self.backfill_shared_resources(peer, reconcile).await?;

		// Backfill device-owned state since watermark (after shared dependencies exist)
		let final_state_checkpoint = self
			.backfill_device_owned_state(peer, effective_state_watermark, reconcile)
			.await?;

		// Records of library devices that are not online now, through this peer.
		if let Err(error) = self.relay_absent_devices(peer).await {
			warn!(peer = %peer, %error, "Could not fetch the records of offline devices through this peer");
		}

		// The records that arrived last can be what a shared change waits for.
		self.peer_sync.retry_pending(reconcile).await?;

		if reconcile {
			self.peer_sync
				.set_reconciled_at(peer, crate::timestamp::Timestamp::now())
				.await?;
		}

		// Update watermarks from actual received data (not local DB query)
		self.set_initial_watermarks_after_backfill(peer, final_state_checkpoint, max_shared_hlc)
			.await?;

		session.complete();

		debug!("Incremental catch-up complete");
		Ok(())
	}

	/// Fetches, through `peer`, the device-owned records of library devices that are not
	/// connected now.
	///
	/// A device asks each peer for the records that peer owns, so the locations, entries and
	/// volumes of a device reach another one only while both are online together. A device that
	/// is never online at the same time (a second app on the same phone, a device that left for
	/// good) would otherwise never reach a device that joins later. `peer` serves the copies it
	/// has, under a watermark per (peer, owner, model) kept apart from the owner's own, because the
	/// copy can be incomplete. For the same reason nothing is reconciled against it: a record
	/// missing from a relayed copy is not deleted here.
	async fn relay_absent_devices(&self, peer: Uuid) -> Result<()> {
		let absent = self.absent_library_devices(peer).await?;
		if absent.is_empty() {
			return Ok(());
		}
		let mut model_types = Vec::new();
		for model in crate::infra::sync::compute_registry_sync_order()
			.await
			.map_err(|e| anyhow::anyhow!("Failed to compute sync order: {}", e))?
		{
			if crate::infra::sync::is_device_owned(&model).await {
				model_types.push(model);
			}
		}
		for owner in absent {
			for model_type in &model_types {
				let key = relay_watermark_key(owner, model_type);
				let since = self.peer_sync.get_resource_watermark(peer, &key).await?;
				let (_, max_received) = self
					.backfill_peer_state(peer, owner, vec![model_type.clone()], None, since, false)
					.await?;
				if let Some(max) = max_received {
					self.peer_sync
						.update_resource_watermark(peer, &key, max)
						.await?;
				}
			}
			debug!(peer = %peer, owner = %owner, "Relayed the records of an offline device");
		}
		Ok(())
	}

	/// Library devices other than this one and `peer` that are not connected now.
	async fn absent_library_devices(&self, peer: Uuid) -> Result<Vec<Uuid>> {
		use sea_orm::{EntityTrait, QuerySelect};
		let db = self.peer_sync.db();
		let devices: Vec<Uuid> = crate::infra::db::entities::device::Entity::find()
			.select_only()
			.column(crate::infra::db::entities::device::Column::Uuid)
			.into_tuple()
			.all(db.as_ref())
			.await?;
		let connected = self
			.peer_sync
			.network()
			.get_connected_sync_partners(self.library_id, db.as_ref())
			.await
			.unwrap_or_default();
		Ok(absent_devices(&devices, &connected, self.device_id, peer))
	}

	/// Backfill device-owned state from all peers in dependency order
	///
	/// Uses per-resource watermarks for each model type to enable independent sync progress.
	/// Returns the final checkpoint string (timestamp|uuid) for global watermark update (legacy).
	async fn backfill_device_owned_state(
		&self,
		primary_peer: Uuid,
		_since_watermark: Option<crate::timestamp::Timestamp>, // Deprecated: use per-resource watermarks
		reconcile: bool,
	) -> Result<Option<String>> {
		debug!("Backfilling device-owned state with per-resource watermarks");

		// Compute sync order based on model dependencies to prevent FK violations
		let sync_order = crate::infra::sync::compute_registry_sync_order()
			.await
			.map_err(|e| anyhow::anyhow!("Failed to compute sync order: {}", e))?;

		debug!(
			sync_order = ?sync_order,
			"Computed dependency-ordered sync sequence"
		);

		// Filter to only device-owned models
		let mut model_types = Vec::new();
		for model in sync_order {
			if crate::infra::sync::is_device_owned(&model).await {
				model_types.push(model);
			}
		}

		// Backfill each resource type with its own watermark
		let mut final_checkpoint: Option<String> = None;
		for model_type in model_types {
			// Get per-resource watermark for this model type. A reconciliation
			// ignores it: it needs every record the peer owns.
			let resource_watermark = if reconcile {
				None
			} else {
				self.peer_sync
					.get_resource_watermark(primary_peer, &model_type)
					.await?
			};

			debug!(
				model_type = %model_type,
				watermark = ?resource_watermark,
				"Backfilling resource type with per-resource watermark"
			);

			// Backfill this resource type
			let (checkpoint, max_received_timestamp) = self
				.backfill_peer_state(
					primary_peer,
					primary_peer,
					vec![model_type.clone()],
					None,
					resource_watermark, // Per-resource watermark!
					reconcile,
				)
				.await?;

			debug!(
				model_type = %model_type,
				progress = checkpoint.progress,
				final_checkpoint = ?checkpoint.resume_token,
				"Resource type backfill complete"
			);

			// Update per-resource watermark using max timestamp from received data
			// CRITICAL: Only update if data was actually received!
			// Advancing watermark without receiving data causes permanent data loss
			if let Some(max_ts) = max_received_timestamp {
				self.peer_sync
					.update_resource_watermark(primary_peer, &model_type, max_ts)
					.await?;

				debug!(
					model_type = %model_type,
					watermark = %max_ts,
					"Updated resource watermark from received data"
				);
			} else {
				// No data received - watermark MUST NOT advance!
				// If we advanced it, we'd filter out unsynced data permanently
				debug!(
					model_type = %model_type,
					"No data received, watermark unchanged"
				);
			}

			// Keep the last checkpoint for legacy compatibility
			final_checkpoint = checkpoint.resume_token;
		}

		debug!("Device-owned state backfill complete");

		// Return the final checkpoint for legacy watermark update
		Ok(final_checkpoint)
	}

	/// Backfill state from a specific peer
	///
	/// If `since_watermark` is provided, only fetches changes newer than the watermark.
	/// Returns the checkpoint and the maximum timestamp from received data (for watermark update).
	async fn backfill_peer_state(
		&self,
		peer: Uuid,
		owner: Uuid,
		model_types: Vec<String>,
		checkpoint: Option<BackfillCheckpoint>,
		since_watermark: Option<crate::timestamp::Timestamp>,
		reconcile: bool,
	) -> Result<(BackfillCheckpoint, Option<crate::timestamp::Timestamp>)> {
		let mut current_checkpoint = checkpoint.unwrap_or_else(|| BackfillCheckpoint::start(peer));
		// Track max timestamp from ONLY received records (not initialized to watermark)
		// Initializing to since_watermark caused bug where watermark advanced even when no data received
		let mut max_timestamp: Option<crate::timestamp::Timestamp> = None;

		for model_type in model_types {
			if current_checkpoint.completed_models.contains(&model_type) {
				continue; // Already done
			}

			debug!(
				peer = %peer,
				model_type = %model_type,
				"Backfilling model type"
			);

			// A full pass of a reconcilable model remembers every UUID the peer sent,
			// so local copies it no longer has can be removed afterwards.
			let reconcile_model = reconcile
				&& since_watermark.is_none()
				&& RECONCILED_MODELS.contains(&model_type.as_str());
			let pass_started = crate::timestamp::Timestamp::now();
			let mut received_uuids: std::collections::HashSet<Uuid> =
				std::collections::HashSet::new();

			// Request state in batches with cursor-based pagination
			let mut cursor_checkpoint: Option<String> = None;
			loop {
				let response = self
					.request_state_batch(
						peer,
						owner,
						vec![model_type.clone()],
						cursor_checkpoint.clone(),
						since_watermark,
						self.config.batching.backfill_batch_size,
					)
					.await?;

				// Apply batch
				if let SyncMessage::StateResponse {
					records,
					deleted_uuids,
					has_more,
					checkpoint: chk,
					device_id: source_device_id,
					..
				} = response
				{
					let db = self.peer_sync.db().clone();

					// Record data volume metrics before consuming records
					let records_count = records.len() as u64;
					if reconcile_model {
						received_uuids.extend(records.iter().map(|record| record.uuid));
					}

					// Track max timestamp from received records for accurate watermark
					for record in &records {
						if let Some(max) = max_timestamp {
							if record.timestamp > max {
								max_timestamp = Some(record.timestamp);
							}
						} else {
							max_timestamp = Some(record.timestamp);
						}
					}

					// Collect all record data, sorting by parent depth for hierarchical models
					let mut record_data: Vec<serde_json::Value> =
						records.iter().map(|r| r.data.clone()).collect();

					// Sort entries so records with null parent_uuid come first
					// This ensures parents are processed before children in the same batch
					if model_type == "entry" {
						record_data.sort_by(|a, b| {
							let a_has_parent =
								a.get("parent_uuid").map(|v| !v.is_null()).unwrap_or(false);
							let b_has_parent =
								b.get("parent_uuid").map(|v| !v.is_null()).unwrap_or(false);
							a_has_parent.cmp(&b_has_parent) // false (no parent) comes before true
						});
					}

					// Get FK mappings for this model type
					let fk_mappings =
						crate::infra::sync::get_fk_mappings(&model_type).unwrap_or_default();

					// For hierarchical models (entries), self-referential FKs (parent_id)
					// must be resolved per-entry so each child sees its just-inserted
					// parent. Everything else (content_id, metadata_id, volume_id,
					// device_id, ...) is independent of insertion order, so we batch
					// those across the whole batch first — one DB round trip per FK
					// type instead of per (record × FK).
					let processed_data = if model_type == "entry" && !fk_mappings.is_empty() {
						let table_name = crate::infra::sync::get_table_name(&model_type).await;
						let (self_ref_mappings, non_self_mappings): (Vec<_>, Vec<_>) = fk_mappings
							.iter()
							.cloned()
							.partition(|fk| Some(fk.target_table) == table_name);

						// Batch-resolve non-self FKs across the whole batch.
						let pre_resolved = if !non_self_mappings.is_empty() {
							let result = crate::infra::sync::batch_map_sync_json_to_local(
								record_data,
								non_self_mappings,
								&db,
							)
							.await
							.map_err(|e| {
								anyhow::anyhow!("Batch FK mapping failed for entries: {}", e)
							})?;

							for (failed_data, fk_field, missing_uuid) in result.failed {
								let record_uuid = failed_data
									.get("uuid")
									.and_then(|v| v.as_str())
									.and_then(|s| Uuid::parse_str(s).ok());

								let record_timestamp = records
									.iter()
									.find(|r| Some(r.uuid) == record_uuid)
									.map(|r| r.timestamp)
									.unwrap_or_else(crate::timestamp::Timestamp::now);

								if let Some(uuid) = record_uuid {
									tracing::debug!(
										model_type = %model_type,
										record_uuid = %uuid,
										fk_field = %fk_field,
										missing_uuid = %missing_uuid,
										"Entry has missing non-self FK - adding to dependency tracker"
									);

									let state_change = super::state::StateChangeMessage {
										model_type: model_type.clone(),
										record_uuid: uuid,
										device_id: source_device_id,
										data: failed_data,
										timestamp: record_timestamp,
									};

									self.peer_sync
										.dependency_tracker()
										.add_dependency(
											missing_uuid,
											super::state::BufferedUpdate::StateChange(state_change),
										)
										.await;
								}
							}

							result.succeeded
						} else {
							record_data
						};

						// Resolve self-referential FKs (parent_id) per-entry so children
						// can find their just-inserted parents.
						let mut succeeded = Vec::with_capacity(pre_resolved.len());

						if self_ref_mappings.is_empty() {
							succeeded.extend(pre_resolved);
						} else {
							for data in pre_resolved {
								let result = crate::infra::sync::batch_map_sync_json_to_local(
									vec![data.clone()],
									self_ref_mappings.clone(),
									&db,
								)
								.await
								.map_err(|e| {
									anyhow::anyhow!("Self-referential FK mapping failed: {}", e)
								})?;

								if !result.succeeded.is_empty() {
									succeeded.extend(result.succeeded);
								} else if !result.failed.is_empty() {
									for (failed_data, fk_field, missing_uuid) in result.failed {
										let record_uuid = failed_data
											.get("uuid")
											.and_then(|v| v.as_str())
											.and_then(|s| Uuid::parse_str(s).ok());

										let record_timestamp = records
											.iter()
											.find(|r| Some(r.uuid) == record_uuid)
											.map(|r| r.timestamp)
											.unwrap_or_else(crate::timestamp::Timestamp::now);

										if let Some(uuid) = record_uuid {
											tracing::debug!(
												model_type = %model_type,
												record_uuid = %uuid,
												fk_field = %fk_field,
												missing_uuid = %missing_uuid,
												"Entry has missing parent - adding to dependency tracker"
											);

											let state_change = super::state::StateChangeMessage {
												model_type: model_type.clone(),
												record_uuid: uuid,
												device_id: source_device_id,
												data: failed_data,
												timestamp: record_timestamp,
											};

											self.peer_sync
												.dependency_tracker()
												.add_dependency(
													missing_uuid,
													super::state::BufferedUpdate::StateChange(
														state_change,
													),
												)
												.await;
										}
									}
								}
							}
						}

						succeeded
					} else if !fk_mappings.is_empty() && !record_data.is_empty() {
						// Non-hierarchical models: use batch FK resolution
						let result = crate::infra::sync::batch_map_sync_json_to_local(
							record_data,
							fk_mappings,
							&db,
						)
						.await
						.map_err(|e| anyhow::anyhow!("Batch FK mapping failed: {}", e))?;

						// Add failed records to dependency tracker
						if !result.failed.is_empty() {
							tracing::warn!(
								model_type = %model_type,
								failed_count = result.failed.len(),
								"Records have missing FK dependencies - adding to dependency tracker for retry"
							);

							for (failed_data, fk_field, missing_uuid) in result.failed {
								let record_uuid = failed_data
									.get("uuid")
									.and_then(|v| v.as_str())
									.and_then(|s| Uuid::parse_str(s).ok());

								let record_timestamp = records
									.iter()
									.find(|r| Some(r.uuid) == record_uuid)
									.map(|r| r.timestamp)
									.unwrap_or_else(crate::timestamp::Timestamp::now);

								if let Some(uuid) = record_uuid {
									tracing::debug!(
										model_type = %model_type,
										record_uuid = %uuid,
										fk_field = %fk_field,
										missing_uuid = %missing_uuid,
										"Adding record to dependency tracker"
									);

									let state_change = super::state::StateChangeMessage {
										model_type: model_type.clone(),
										record_uuid: uuid,
										device_id: source_device_id,
										data: failed_data,
										timestamp: record_timestamp,
									};

									self.peer_sync
										.dependency_tracker()
										.add_dependency(
											missing_uuid,
											super::state::BufferedUpdate::StateChange(state_change),
										)
										.await;
								}
							}
						}

						result.succeeded
					} else {
						record_data
					};

					// Apply updates via registry with FKs already resolved
					// The idempotent map_sync_json_to_local in apply_state_change will skip already-resolved FKs
					// Collect successfully applied UUIDs for batch event emission
					let mut applied_uuids = Vec::new();

					for data in processed_data {
						// Extract UUID before moving data
						let record_uuid = data
							.get("uuid")
							.and_then(|v| v.as_str())
							.and_then(|s| Uuid::parse_str(s).ok());

						crate::infra::sync::registry::apply_state_change(
							&model_type,
							data,
							db.clone(),
						)
						.await
						.map_err(|e| anyhow::anyhow!("{}", e))?;

						// Track successfully applied UUID for batch event emission
						if let Some(uuid) = record_uuid {
							applied_uuids.push(uuid);
						}

						// After successfully applying, resolve any records waiting for this one
						// (e.g., child entries waiting for their parent entry)
						if let Some(uuid) = record_uuid {
							self.peer_sync.resolve_waiting(uuid).await;
						}
					}

					// Emit resource events in batch for UI reactivity
					if !applied_uuids.is_empty() {
						let resource_manager = crate::domain::ResourceManager::new(
							db.clone(),
							self.peer_sync.event_bus().clone(),
						);

						if let Err(e) = resource_manager
							.emit_batch_resource_events(&model_type, applied_uuids)
							.await
						{
							warn!(
								model_type = %model_type,
								error = %e,
								"Failed to emit batch resource events after backfill"
							);
						}
					}

					// Record data volume metrics
					self.metrics
						.record_entries_synced(&model_type, records_count)
						.await;

					// Feed batch aggregator for event logging
					self.batch_aggregator
						.add_records(model_type.clone(), records_count, Some(peer))
						.await;

					// Apply deletions via registry
					for uuid in &deleted_uuids {
						crate::infra::sync::registry::apply_deletion(
							&model_type,
							*uuid,
							db.clone(),
						)
						.await
						.map_err(|e| anyhow::anyhow!("{}", e))?;
					}
					self.peer_sync.report_deleted(&model_type, &deleted_uuids);

					current_checkpoint.update(chk.clone(), 0.5); // TODO: Calculate actual progress
					current_checkpoint.save().await?;

					// Record pagination round
					self.metrics.record_backfill_pagination_round();

					// Update cursor for next iteration
					cursor_checkpoint = chk;

					if !has_more {
						break;
					}
				}
			}

			if reconcile_model {
				self.reconcile_device_owned_model(peer, &model_type, &received_uuids, pass_started)
					.await?;
			}

			current_checkpoint.mark_completed(model_type);
		}

		Ok((current_checkpoint, max_timestamp))
	}

	/// Removes local copies of `peer`'s records of `model_type` that its full pass
	/// did not send.
	///
	/// Only records last written here before the pass started are removed: one the
	/// peer created or changed during the pass may have arrived in real time after
	/// the page that would have held it. Each removal goes through the model's
	/// deletion, so an entry takes its subtree with it.
	async fn reconcile_device_owned_model(
		&self,
		peer: Uuid,
		model_type: &str,
		received: &std::collections::HashSet<Uuid>,
		pass_started: crate::timestamp::Timestamp,
	) -> Result<usize> {
		let batch_size = self.config.batching.backfill_batch_size;
		let mut cursor: Option<(crate::timestamp::Timestamp, Uuid)> = None;
		let mut stale = Vec::new();
		loop {
			let local = self
				.peer_sync
				.get_device_state(
					vec![model_type.to_string()],
					Some(peer),
					None,
					cursor,
					batch_size,
				)
				.await?;
			let has_more = local.len() >= batch_size;
			cursor = local.last().map(|record| (record.timestamp, record.uuid));
			stale.extend(
				local
					.into_iter()
					.filter(|record| {
						!received.contains(&record.uuid) && record.timestamp < pass_started
					})
					.map(|record| record.uuid),
			);
			if !has_more {
				break;
			}
		}

		let db = self.peer_sync.db().clone();
		for uuid in &stale {
			crate::infra::sync::registry::apply_deletion(model_type, *uuid, db.clone())
				.await
				.map_err(|e| anyhow::anyhow!("{}", e))?;
		}
		self.peer_sync.report_deleted(model_type, &stale);

		if stale.is_empty() {
			debug!(peer = %peer, model_type, "Reconciliation found nothing stale");
		} else {
			info!(
				peer = %peer,
				model_type,
				removed = stale.len(),
				"Reconciliation removed records the peer no longer has"
			);
		}
		Ok(stale.len())
	}

	/// Fetches the shared changes this device has not received from `peer`
	///
	/// Asks by the position in the log of the peer. A peer on 3.20 or older ignores it and
	/// goes by the greatest clock received from it, which misses a change of a third device
	/// that reached the peer late. The next reconciliation reads its whole log and brings
	/// that one, so the peer must keep it until then.
	///
	/// With `full`, everything is fetched again. Returns the watermark for a peer that goes
	/// by clocks.
	async fn backfill_shared_resources(&self, peer: Uuid, full: bool) -> Result<Option<HLC>> {
		let log = self.peer_sync.peer_log().clone();
		let (mut cursor, mut since_hlc) = (LogCursor::Start, None);
		if !full {
			since_hlc = PeerWatermarkStore::new(self.device_id)
				.get(log.conn(), peer)
				.await?;
			if let Some(position) = log.cursor(peer).await? {
				cursor = LogCursor::After(position);
				// The clock is for a peer that went back to 3.20. It also says that the
				// answer cannot have the full state.
				since_hlc = Some(since_hlc.unwrap_or(HLC::ZERO));
			}
		}
		let whole_log = since_hlc.is_none();
		// Even a peer without a single change must not send its full state every time.
		let mut watermark = since_hlc.unwrap_or(HLC::ZERO);
		let horizon = self.peer_sync.hlc_generator().lock().await.horizon();
		debug!(%peer, ?cursor, ?since_hlc, "Backfilling shared resources");

		// Request shared changes from peer in batches (can be 100k+ records)
		let mut total_applied = 0;
		let mut last_progress_log = 0;

		loop {
			let response = self
				.request_shared_changes(
					peer,
					since_hlc,
					cursor,
					self.config.batching.backfill_batch_size,
				)
				.await?;

			let SyncMessage::SharedChangeResponse {
				entries,
				current_state,
				has_more,
				position,
				deleted,
				start_over,
				..
			} = response
			else {
				break;
			};
			let batch_size = entries.len();

			if start_over {
				debug!(%peer, "The log of the peer no longer has everything after our position");
				anyhow::ensure!(
					since_hlc.is_some(),
					"peer {peer} refuses to send its full shared state"
				);
				log.forget_cursor(peer).await?;
				(cursor, since_hlc) = (LogCursor::Start, None);
				continue;
			}

			// IMPORTANT: Apply current_state snapshot FIRST (before HLC entries)
			// The snapshot contains base data that peer log entries may depend on
			// This prevents FK constraint errors when peer log references snapshot data
			if let Some(state) = current_state {
				self.apply_shared_state(state).await?;
			}
			self.apply_deletions(deleted).await?;

			// A change that cannot be applied now waits in our log, so it does not stop
			// the ones after it. An error here means that it could not even be kept.
			for entry in &entries {
				self.log_handler.handle_shared_change(entry.clone()).await?;
				// One clock in the wrong year would hide everything after it.
				if entry.hlc.timestamp <= horizon {
					watermark = watermark.max(entry.hlc);
				}
			}

			total_applied += batch_size;

			if let Some(position) = position {
				// Everything up to here is on our disk now. The next request says so, and
				// the peer can then drop it.
				log.set_cursor(peer, position).await?;
				let next = LogCursor::After(position);
				anyhow::ensure!(
					!has_more || next != cursor,
					"peer {peer} has more shared changes but does not send them"
				);
				(cursor, since_hlc) = (next, Some(watermark));
			} else {
				log.forget_cursor(peer).await?;
				since_hlc = entries.last().map(|entry| entry.hlc).or(since_hlc);
				if whole_log {
					self.acknowledge_by_clock(peer, &entries).await;
				}
			}

			// Record metrics
			self.metrics.record_backfill_pagination_round();
			self.metrics
				.record_entries_synced("shared", batch_size as u64)
				.await;

			// Feed batch aggregator for event logging
			self.batch_aggregator
				.add_records(
					"shared_resources".to_string(),
					batch_size as u64,
					Some(peer),
				)
				.await;

			// Log progress every 10,000 records for large backfills
			if total_applied >= last_progress_log + 10_000 {
				debug!(
					total_applied = total_applied,
					batch_size = batch_size,
					"Backfilling shared resources - progress update"
				);
				last_progress_log = total_applied;
			}

			// Continue if there are more entries. An answer with a position can be without any,
			// when the full state or the deletions leave no room.
			if !has_more || (batch_size == 0 && position.is_none()) {
				break;
			}
		}

		debug!(
			"Shared resources backfill complete (total: {} entries)",
			total_applied
		);

		// A snapshot has no peer log cursor. A watermark from the local
		// clock could skip writes on a peer whose clock runs behind ours.
		Ok(Some(watermark))
	}

	/// Lets a peer on 3.20 or older prune the page it just sent.
	///
	/// It drops everything up to that clock. So this device only acknowledges when it read
	/// the log from the start, and never a change that came live: one before it may still
	/// be missing.
	async fn acknowledge_by_clock(&self, peer: Uuid, entries: &[SharedChangeEntry]) {
		// Our own changes come back with the page. We need not confirm those.
		let others = entries
			.iter()
			.rev()
			.find(|entry| entry.hlc.device_id != self.device_id);
		let Some(up_to_hlc) = others.map(|entry| entry.hlc) else {
			return;
		};
		let ack_message = SyncMessage::AckSharedChanges {
			library_id: self.library_id,
			from_device: self.device_id,
			up_to_hlc,
		};
		// Best-effort, don't fail backfill if ACK fails
		if let Err(e) = self
			.peer_sync
			.network()
			.send_sync_message(peer, ack_message)
			.await
		{
			warn!(
				peer = %peer,
				hlc = %up_to_hlc,
				error = %e,
				"Failed to send ACK for shared changes (pruning may be delayed)"
			);
		}
	}

	/// Applies the full shared state of a peer, parents before children.
	async fn apply_shared_state(&self, state: serde_json::Value) -> Result<()> {
		let serde_json::Value::Object(mut state) = state else {
			return Ok(());
		};
		for (model_type, rows) in &state {
			let has_rows = rows.as_array().is_some_and(|rows| !rows.is_empty());
			if has_rows && !crate::infra::sync::registry::is_shared(model_type).await {
				debug!(%model_type, "Skipped the state of an unknown model, a later version will fetch it");
				self.peer_sync
					.peer_log()
					.mark_incomplete(model_type)
					.await?;
			}
		}

		// Get dependency-ordered list of models to prevent FK violations
		// CRITICAL: Must apply parent models before children (e.g., user_metadata before user_metadata_tag)
		let mut sync_order = match crate::infra::sync::registry::compute_registry_sync_order().await
		{
			Ok(order) => order,
			Err(e) => {
				warn!("Failed to compute sync order, using unordered: {}", e);
				Vec::new()
			}
		};
		for model_type in state.keys() {
			if !sync_order.contains(model_type)
				&& crate::infra::sync::registry::is_shared(model_type).await
			{
				sync_order.push(model_type.clone());
			}
		}

		for model_type in sync_order {
			// Skip if model not in snapshot
			let Some(serde_json::Value::Array(rows)) = state.remove(&model_type) else {
				continue;
			};
			debug!(
				model_type = %model_type,
				count = rows.len(),
				"Applying current state snapshot for pre-sync data"
			);

			let entries = rows
				.into_iter()
				.filter_map(|row| state_row(&model_type, row))
				.collect();
			let applied = self.apply_state_rows(entries).await?;

			// Emit batch resource events for all successfully applied snapshot records
			if !applied.is_empty() {
				let resource_manager = crate::domain::ResourceManager::new(
					self.peer_sync.db().clone(),
					self.peer_sync.event_bus().clone(),
				);
				if let Err(e) = resource_manager
					.emit_batch_resource_events(&model_type, applied)
					.await
				{
					warn!(
						model_type = %model_type,
						error = %e,
						"Failed to emit batch resource events after snapshot application"
					);
				}
			}
		}
		Ok(())
	}

	/// Removes what a peer no longer has, which its rows cannot show.
	async fn apply_deletions(&self, deleted: Vec<DeletedRecord>) -> Result<()> {
		let mut entries = Vec::with_capacity(deleted.len());
		let mut models = std::collections::HashMap::new();
		for record in deleted {
			if crate::infra::sync::registry::is_shared(&record.model_type).await {
				models.insert(record.record_uuid, record.model_type.clone());
				entries.push(SharedChangeEntry {
					hlc: record.hlc,
					model_type: record.model_type,
					record_uuid: record.record_uuid,
					change_type: ChangeType::Delete,
					data: serde_json::json!({ "uuid": record.record_uuid }),
				});
			}
		}
		let mut gone: std::collections::HashMap<_, Vec<Uuid>> = Default::default();
		for uuid in self.apply_state_rows(entries).await? {
			if let Some(model_type) = models.get(&uuid) {
				gone.entry(model_type).or_default().push(uuid);
			}
		}
		for (model_type, records) in gone {
			self.peer_sync.report_deleted(model_type, &records);
		}
		Ok(())
	}

	/// Applies rows of a full state and returns the records that changed here.
	async fn apply_state_rows(&self, entries: Vec<SharedChangeEntry>) -> Result<Vec<Uuid>> {
		let (mut applied, mut clocks) = (Vec::new(), Vec::new());
		for entry in entries {
			let (uuid, hlc) = (entry.record_uuid, entry.hlc);
			let deleted =
				(entry.change_type == ChangeType::Delete).then(|| entry.model_type.clone());
			if let StateRow::Applied { remember } = self.peer_sync.apply_state_row(entry).await? {
				applied.push(uuid);
				if remember {
					clocks.push((uuid, hlc, deleted));
				}
			}
		}
		self.peer_sync.peer_log().remember_clocks(clocks).await?;
		Ok(applied)
	}

	/// Request state batch from peer
	///
	/// Sends a StateRequest via bidirectional stream and waits for StateResponse.
	/// Also measures RTT for peer latency metrics.
	async fn request_state_batch(
		&self,
		peer: Uuid,
		owner: Uuid,
		model_types: Vec<String>,
		checkpoint: Option<String>,
		since: Option<crate::timestamp::Timestamp>,
		batch_size: usize,
	) -> Result<SyncMessage> {
		// Create and send request
		let request = SyncMessage::StateRequest {
			library_id: self.library_id,
			model_types: model_types.clone(),
			// Only records `owner` owns: the peer's own, or another device's it relays.
			device_id: Some(owner),
			since,
			checkpoint,
			batch_size,
		};

		// Measure RTT for peer latency tracking
		let start = std::time::Instant::now();

		// Use send_sync_request which handles bidirectional stream and response
		let response = self
			.peer_sync
			.network()
			.send_sync_request(peer, request)
			.await?;

		// Record peer RTT
		let rtt_ms = start.elapsed().as_millis() as f32;
		self.metrics.record_peer_rtt(peer, rtt_ms).await;

		Self::reject_peer_error(peer, response)
	}

	/// Request shared changes from peer
	///
	/// Sends a SharedChangeRequest via bidirectional stream and waits for SharedChangeResponse.
	/// Also measures RTT for peer latency metrics.
	async fn request_shared_changes(
		&self,
		peer: Uuid,
		since_hlc: Option<HLC>,
		cursor: LogCursor,
		limit: usize,
	) -> Result<SyncMessage> {
		// Create and send request
		let request = SyncMessage::SharedChangeRequest {
			library_id: self.library_id,
			since_hlc,
			limit,
			cursor: Some(cursor),
		};

		// Measure RTT for peer latency tracking
		let start = std::time::Instant::now();

		// Use send_sync_request which handles bidirectional stream and response
		let response = self
			.peer_sync
			.network()
			.send_sync_request(peer, request)
			.await?;

		// Record peer RTT
		let rtt_ms = start.elapsed().as_millis() as f32;
		self.metrics.record_peer_rtt(peer, rtt_ms).await;

		Self::reject_peer_error(peer, response)
	}

	/// A peer answering a request with `SyncMessage::Error` (it no longer
	/// holds the library, for one) fails the catch-up with that reason, so
	/// the sync loop records the failure and backs off rather than treating
	/// the reply as an empty page and marking the peer caught up.
	fn reject_peer_error(peer: Uuid, response: SyncMessage) -> Result<SyncMessage> {
		match response {
			SyncMessage::Error { message, .. } => Err(anyhow::anyhow!(
				"peer {} refused the sync request: {}",
				peer,
				message
			)),
			other => Ok(other),
		}
	}

	/// Handle peer disconnection during backfill
	pub async fn on_peer_disconnected(&self, peer_id: Uuid) -> Result<()> {
		let state = self.peer_sync.state().await;

		if let DeviceSyncState::Backfilling { peer, .. } = state {
			if peer == peer_id {
				warn!(
					peer_id = %peer_id,
					"Backfill peer disconnected, need to switch"
				);

				// TODO: Save checkpoint, select new peer, resume
				// For now, just log
			}
		}

		Ok(())
	}

	/// Set initial watermarks after backfill completes
	/// Uses actual checkpoints from received data, not local database queries
	async fn set_initial_watermarks_after_backfill(
		&self,
		peer: Uuid,
		final_state_checkpoint: Option<String>,
		max_shared_hlc: Option<crate::infra::sync::HLC>,
	) -> Result<()> {
		self.peer_sync
			.set_initial_watermarks(peer, final_state_checkpoint, max_shared_hlc)
			.await
	}
}

/// A row of a full state as the change that made it. 3.20 and older send no clock.
fn state_row(model_type: &str, mut row: serde_json::Value) -> Option<SharedChangeEntry> {
	Some(SharedChangeEntry {
		hlc: row
			.get("hlc")
			.and_then(|hlc| hlc.as_str()?.parse().ok())
			.unwrap_or(HLC::ZERO),
		model_type: model_type.to_string(),
		record_uuid: Uuid::parse_str(row.get("uuid")?.as_str()?).ok()?,
		change_type: ChangeType::Insert,
		data: row.get_mut("data")?.take(),
	})
}

/// The latest point at which this device had everything the peer owned: a full
/// reconciliation covers every model, whatever the age of its watermark.
fn last_known_good(
	watermark: crate::timestamp::Timestamp,
	reconciled_at: Option<crate::timestamp::Timestamp>,
) -> crate::timestamp::Timestamp {
	reconciled_at.map_or(watermark, |at| at.max(watermark))
}

/// The watermark key of records `owner` owns, relayed by another peer: kept apart from the
/// owner's own watermark, which only the owner's own answers move.
fn relay_watermark_key(owner: Uuid, model_type: &str) -> String {
	format!("relay:{owner}:{model_type}")
}

/// Of `devices`, those that are neither this device, the peer asked, nor connected.
fn absent_devices(
	devices: &[Uuid],
	connected: &[Uuid],
	this_device: Uuid,
	peer: Uuid,
) -> Vec<Uuid> {
	devices
		.iter()
		.copied()
		.filter(|d| *d != this_device && *d != peer && !connected.contains(d))
		.collect()
}

#[cfg(test)]
mod relay_tests {
	use super::*;

	#[test]
	fn only_devices_that_are_not_here_and_not_connected_are_relayed() {
		let (this, peer, online, offline) = (
			Uuid::new_v4(),
			Uuid::new_v4(),
			Uuid::new_v4(),
			Uuid::new_v4(),
		);
		let devices = [this, peer, online, offline];
		assert_eq!(
			absent_devices(&devices, &[peer, online], this, peer),
			[offline]
		);
		assert!(absent_devices(&[this, peer], &[], this, peer).is_empty());
	}

	#[test]
	fn relayed_watermarks_do_not_share_the_owner_key() {
		let owner = Uuid::new_v4();
		let key = relay_watermark_key(owner, "entry");
		assert_eq!(key, format!("relay:{owner}:entry"));
		assert_ne!(key, "entry");
	}
}
