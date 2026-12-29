//! Sync Protocol Handler (Leaderless Hybrid Architecture)
//!
//! Handles incoming sync messages and routes them to the appropriate
//! PeerSync methods for processing.

use super::{frames, messages::SyncMessage};
use crate::{
	library::SharingGate,
	service::{
		network::{NetworkingError, Result},
		sync::state::StateChangeMessage,
	},
};
use std::sync::Arc;
use tracing::{debug, info, warn};
use uuid::Uuid;

/// Sync protocol handler for leaderless hybrid sync
///
/// Routes incoming sync messages to PeerSync for processing.
pub struct SyncProtocolHandler {
	library_id: Uuid,
	peer_sync: Option<Arc<crate::service::sync::peer::PeerSync>>,
	backfill_manager: Option<Arc<crate::service::sync::BackfillManager>>,
	metrics: Option<Arc<crate::service::sync::SyncMetricsCollector>>,
}

impl SyncProtocolHandler {
	/// Create a new sync protocol handler
	pub fn new(library_id: Uuid) -> Self {
		info!(
			library_id = %library_id,
			"Creating SyncProtocolHandler for leaderless hybrid sync"
		);
		Self {
			library_id,
			peer_sync: None,
			backfill_manager: None,
			metrics: None,
		}
	}

	/// Set the peer sync service (called after initialization)
	pub fn set_peer_sync(&mut self, peer_sync: Arc<crate::service::sync::peer::PeerSync>) {
		self.peer_sync = Some(peer_sync);
	}

	/// Set the backfill manager (called after initialization)
	pub fn set_backfill_manager(
		&mut self,
		backfill_manager: Arc<crate::service::sync::BackfillManager>,
	) {
		self.backfill_manager = Some(backfill_manager);
	}

	/// Set the metrics collector (called after initialization)
	pub fn set_metrics(&mut self, metrics: Arc<crate::service::sync::SyncMetricsCollector>) {
		self.metrics = Some(metrics);
	}

	/// Get library ID
	pub fn library_id(&self) -> Uuid {
		self.library_id
	}

	/// The sharing policy of the library
	pub fn sharing(&self) -> Option<&SharingGate> {
		self.peer_sync.as_ref().map(|peer_sync| peer_sync.sharing())
	}

	/// Handle an incoming sync message
	pub async fn handle_sync_message(
		&self,
		from_device: Uuid,
		message: SyncMessage,
	) -> Result<Option<SyncMessage>> {
		let peer_sync = self
			.peer_sync
			.as_ref()
			.ok_or_else(|| NetworkingError::Protocol("PeerSync not initialized".to_string()))?;

		debug!(
			from_device = %from_device,
			library_id = %message.library_id(),
			"Processing sync message"
		);

		match message {
			SyncMessage::StateChange {
				library_id,
				model_type,
				record_uuid,
				device_id,
				data,
				timestamp,
			} => {
				info!(
					from_device = %from_device,
					model_type = %model_type,
					record_uuid = %record_uuid,
					"Processing state change"
				);

				let change = StateChangeMessage {
					model_type: model_type.clone(),
					record_uuid,
					device_id,
					data,
					timestamp,
				};

				peer_sync
					.on_state_change_received(change)
					.await
					.map_err(|e| {
						warn!(
							model_type = %model_type,
							error = %e,
							"Failed to apply state change"
						);
						NetworkingError::Protocol(format!("Failed to apply state change: {}", e))
					})?;

				info!(
					model_type = %model_type,
					"State change applied successfully"
				);

				Ok(None) // No response needed
			}

			SyncMessage::StateBatch {
				library_id,
				model_type,
				device_id,
				records,
			} => {
				info!(
					from_device = %from_device,
					model_type = %model_type,
					count = records.len(),
					"Processing state batch"
				);

				for record in records {
					let change = StateChangeMessage {
						model_type: model_type.clone(),
						record_uuid: record.uuid,
						device_id,
						data: record.data,
						timestamp: record.timestamp,
					};

					peer_sync
						.on_state_change_received(change)
						.await
						.map_err(|e| {
							NetworkingError::Protocol(format!(
								"Failed to apply state in batch: {}",
								e
							))
						})?;
				}

				Ok(None)
			}

			SyncMessage::SharedChange { library_id, entry } => {
				peer_sync
					.on_shared_change_received(entry)
					.await
					.map_err(|e| {
						NetworkingError::Protocol(format!("Failed to apply shared change: {}", e))
					})?;

				Ok(None)
			}

			SyncMessage::SharedChangeBatch {
				library_id,
				entries,
			} => {
				info!(
					from_device = %from_device,
					count = entries.len(),
					"Processing shared change batch"
				);

				for entry in entries {
					peer_sync
						.on_shared_change_received(entry)
						.await
						.map_err(|e| {
							NetworkingError::Protocol(format!(
								"Failed to apply shared change in batch: {}",
								e
							))
						})?;
				}

				Ok(None)
			}

			SyncMessage::StateRequest {
				library_id,
				model_types,
				device_id,
				since,
				checkpoint,
				batch_size,
			} => {
				debug!(
					model_types = ?model_types,
					device_id = ?device_id,
					batch_size = batch_size,
					"Processing StateRequest"
				);
				let batch_size = batch_size.min(frames::MAX_PAGE_RECORDS);

				// Parse checkpoint to get cursor (timestamp + uuid)
				let cursor = checkpoint.as_ref().and_then(|chk| {
					let parts: Vec<&str> = chk.split('|').collect();
					if parts.len() == 2 {
						let ts = crate::timestamp::Timestamp::parse_from_rfc3339(parts[0]).ok()?;
						let uuid = Uuid::parse_str(parts[1]).ok()?;
						Some((ts, uuid))
					} else {
						None
					}
				});

				// Query local state
				let records = peer_sync
					.get_device_state(model_types.clone(), device_id, since, cursor, batch_size)
					.await
					.map_err(|e| {
						NetworkingError::Protocol(format!("Failed to query device state: {}", e))
					})?;

				// Query tombstones if incremental sync
				let model_type = model_types.first().cloned().unwrap_or_default();
				let deleted_uuids = if let Some(since_time) = since {
					peer_sync
						.get_deletion_tombstones(&model_type, device_id, since_time)
						.await
						.map_err(|e| {
							NetworkingError::Protocol(format!("Failed to query tombstones: {}", e))
						})?
				} else {
					vec![] // Full sync doesn't need tombstones
				};

				let has_more = records.len() >= batch_size;

				// Create checkpoint: "timestamp|uuid" format
				let next_checkpoint = if has_more {
					frames::checkpoint_after(&records)
				} else {
					None
				};

				// Record metrics for backfill response
				if let Some(metrics) = &self.metrics {
					// Estimate response size (records + tombstones)
					let record_bytes = records.len() * 1024; // ~1KB per record estimate
					let tombstone_bytes = deleted_uuids.len() * 100; // ~100 bytes per UUID
					metrics.record_bytes_sent((record_bytes + tombstone_bytes) as u64);
					metrics
						.record_entries_synced(&model_type, records.len() as u64)
						.await;
				}

				Ok(Some(SyncMessage::StateResponse {
					library_id,
					model_type,
					device_id: device_id.unwrap_or(from_device),
					records,
					deleted_uuids,
					checkpoint: next_checkpoint,
					has_more,
				}))
			}

			SyncMessage::StateResponse { .. } => {
				// Deliver to backfill manager if available
				if let Some(backfill_manager) = &self.backfill_manager {
					backfill_manager
						.deliver_state_response(message)
						.await
						.map_err(|e| {
							NetworkingError::Protocol(format!(
								"Failed to deliver StateResponse: {}",
								e
							))
						})?;
				} else {
					warn!("Received StateResponse but backfill manager not set");
				}
				Ok(None)
			}

			SyncMessage::SharedChangeRequest {
				library_id,
				since_hlc,
				limit,
			} => {
				debug!(
					since_hlc = ?since_hlc,
					limit = limit,
					"Processing SharedChangeRequest"
				);
				let limit = limit.min(frames::MAX_PAGE_RECORDS);

				// Query peer log
				let (entries, has_more) = peer_sync
					.get_shared_changes(since_hlc, limit)
					.await
					.map_err(|e| {
						NetworkingError::Protocol(format!("Failed to query shared changes: {}", e))
					})?;

				// If initial backfill (since_hlc = None), include full current state
				let current_state = if since_hlc.is_none() {
					debug!("Initial backfill requested - querying full shared resource state");
					match peer_sync.get_full_shared_state().await {
						Ok(state) => {
							info!("Including full state snapshot for initial backfill");
							Some(state)
						}
						Err(e) => {
							warn!("Failed to query full shared state: {}", e);
							None
						}
					}
				} else {
					None
				};

				debug!(
					count = entries.len(),
					has_more = has_more,
					has_state_snapshot = current_state.is_some(),
					"Returning shared changes to requester"
				);

				// Record metrics for shared backfill response
				if let Some(metrics) = &self.metrics {
					// Estimate response size
					let entries_bytes = entries.len() * 512; // ~512 bytes per shared change
					let state_bytes = if let Some(ref state) = current_state {
						// Estimate size by serializing (since it's already a JSON value)
						serde_json::to_vec(state).map(|v| v.len()).unwrap_or(0)
					} else {
						0
					};
					metrics.record_bytes_sent((entries_bytes + state_bytes) as u64);
					metrics
						.record_entries_synced("shared", entries.len() as u64)
						.await;
				}

				Ok(Some(SyncMessage::SharedChangeResponse {
					library_id,
					entries,
					current_state,
					has_more,
				}))
			}

			SyncMessage::SharedChangeResponse { .. } => {
				// Deliver to backfill manager if available
				if let Some(backfill_manager) = &self.backfill_manager {
					backfill_manager
						.deliver_shared_response(message)
						.await
						.map_err(|e| {
							NetworkingError::Protocol(format!(
								"Failed to deliver SharedChangeResponse: {}",
								e
							))
						})?;
				} else {
					warn!("Received SharedChangeResponse but backfill manager not set");
				}
				Ok(None)
			}

			SyncMessage::AckSharedChanges {
				library_id,
				from_device,
				up_to_hlc,
			} => {
				peer_sync
					.on_ack_received(from_device, up_to_hlc)
					.await
					.map_err(|e| {
						NetworkingError::Protocol(format!("Failed to process ACK: {}", e))
					})?;

				Ok(None)
			}

			SyncMessage::Heartbeat {
				library_id,
				device_id,
				timestamp,
				state_watermark,
				shared_watermark,
			} => {
				debug!(
					from_device = %from_device,
					device_id = %device_id,
					peer_state_watermark = ?state_watermark,
					peer_shared_watermark = ?shared_watermark,
					"Received heartbeat"
				);

				// Get our current watermarks
				let (our_state_watermark, our_shared_watermark) = peer_sync.get_watermarks().await;

				// Send heartbeat response with our current watermarks
				Ok(Some(SyncMessage::Heartbeat {
					library_id: self.library_id,
					device_id: peer_sync.device_id(),
					timestamp: crate::timestamp::Timestamp::now(),
					state_watermark: our_state_watermark,
					shared_watermark: our_shared_watermark,
				}))
			}

			SyncMessage::WatermarkExchangeRequest {
				library_id,
				device_id,
				my_state_watermark: peer_state_watermark,
				my_shared_watermark: peer_shared_watermark,
			} => {
				debug!(
					from_device = %from_device,
					peer_state_watermark = ?peer_state_watermark,
					peer_shared_watermark = ?peer_shared_watermark,
					"Processing WatermarkExchangeRequest"
				);

				// Get our current watermarks
				let (our_state_watermark, our_shared_watermark) = peer_sync.get_watermarks().await;

				// Determine if peer needs catch-up by comparing watermarks
				let needs_state_catchup = match (peer_state_watermark, our_state_watermark) {
					(Some(peer_ts), Some(our_ts)) => our_ts > peer_ts,
					(None, Some(_)) => true,
					_ => false,
				};

				let needs_shared_catchup = match (peer_shared_watermark, our_shared_watermark) {
					(Some(peer_hlc), Some(our_hlc)) => our_hlc > peer_hlc,
					(None, Some(_)) => true,
					_ => false,
				};

				info!(
					from_device = %from_device,
					needs_state_catchup = needs_state_catchup,
					needs_shared_catchup = needs_shared_catchup,
					"Responding to watermark exchange request"
				);

				Ok(Some(SyncMessage::WatermarkExchangeResponse {
					library_id: self.library_id,
					device_id: peer_sync.device_id(),
					state_watermark: our_state_watermark,
					shared_watermark: our_shared_watermark,
					needs_state_catchup,
					needs_shared_catchup,
				}))
			}

			SyncMessage::WatermarkExchangeResponse {
				library_id,
				device_id,
				state_watermark: peer_state_watermark,
				shared_watermark: peer_shared_watermark,
				needs_state_catchup,
				needs_shared_catchup,
			} => {
				debug!(
					from_device = %from_device,
					peer_state_watermark = ?peer_state_watermark,
					peer_shared_watermark = ?peer_shared_watermark,
					needs_state_catchup = needs_state_catchup,
					needs_shared_catchup = needs_shared_catchup,
					"Processing WatermarkExchangeResponse"
				);

				peer_sync
					.on_watermark_exchange_response(
						from_device,
						peer_state_watermark,
						peer_shared_watermark,
						needs_state_catchup,
						needs_shared_catchup,
					)
					.await
					.map_err(|e| {
						NetworkingError::Protocol(format!(
							"Failed to handle watermark exchange response: {}",
							e
						))
					})?;

				Ok(None)
			}

			SyncMessage::EventLogRequest {
				library_id,
				requesting_device,
				since,
				event_types,
				correlation_id,
				limit,
			} => {
				debug!(
					from_device = %from_device,
					requesting_device = %requesting_device,
					"Processing event log request"
				);

				let backfill_manager = self.backfill_manager.as_ref().ok_or_else(|| {
					NetworkingError::Protocol("BackfillManager not initialized".to_string())
				})?;

				let log_handler = backfill_manager.log_handler();

				let response = log_handler
					.handle_event_log_request(
						requesting_device,
						since,
						event_types,
						correlation_id,
						limit.min(frames::MAX_EVENT_LOG_ROWS),
					)
					.await
					.map_err(|e| {
						NetworkingError::Protocol(format!(
							"Failed to handle event log request: {}",
							e
						))
					})?;

				Ok(Some(response))
			}

			SyncMessage::EventLogResponse {
				library_id,
				responding_device,
				events,
			} => {
				debug!(
					from_device = %from_device,
					responding_device = %responding_device,
					event_count = events.len(),
					"Received event log response from peer"
				);

				// EventLogResponse is handled by the cross-device fetcher waiting for it
				// We don't process it here - it gets delivered to the waiting query
				Ok(None)
			}

			SyncMessage::Error {
				library_id,
				message,
			} => {
				warn!(
					from_device = %from_device,
					error_message = %message,
					"Received error message from peer"
				);
				Ok(None)
			}
		}
	}
}
