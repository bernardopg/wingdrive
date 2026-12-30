//! Sync Service - Real-time library synchronization (Leaderless)
//!
//! Background service that handles real-time peer-to-peer sync using hybrid model:
//! - State-based sync for device-owned data
//! - Log-based sync with HLC for shared resources

pub mod activity;
pub mod backfill;
pub mod dependency;
pub(crate) mod full_state;
pub mod metrics;
pub mod peer;
pub mod protocol_handler;
pub mod retry_queue;
pub mod state;
mod waiting;

// No longer need SyncLogDb in leaderless architecture
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use anyhow::Result;
use async_trait::async_trait;

use once_cell::sync::OnceCell;
use sea_orm::{ColumnTrait, EntityTrait, QueryFilter, QuerySelect};
use tokio::sync::{Mutex, RwLock};
use tracing::{debug, error, info, warn};
use uuid::Uuid;

use crate::infra::db::entities;
use crate::infra::event::EventBus;
use crate::library::Library;
use crate::service::network::protocol::SyncProtocolHandler;

pub use activity::SyncActivityAggregator;
pub use peer::PeerSync;
pub use state::{
	select_backfill_peer, BackfillCheckpoint, BufferQueue, BufferedUpdate, DeviceSyncState,
	PeerInfo, StateChangeMessage,
};

pub use metrics::SyncMetricsCollector;

pub use backfill::{BackfillManager, BackfillOutcome};
pub use protocol_handler::LogSyncHandler;

/// Consecutive automatic backfill failures tolerated before sync pauses.
const MAX_BACKFILL_ATTEMPTS: u32 = 3;

/// How long sync stays paused after repeated backfill failures before it
/// tries again. Long enough that the error is visible and the loop is not
/// hammering a peer, short enough that a connectivity blip heals itself.
const BACKFILL_PAUSE_SECS: u64 = 300;

/// Shortest time between two catch-ups with the same peer from the sync loop.
/// Real-time broadcasts carry changes in between; the catch-up only repairs gaps.
const CATCH_UP_INTERVAL: std::time::Duration = std::time::Duration::from_secs(60);

/// Retry state for incremental catch-up operations
///
/// Implements exponential backoff to prevent infinite retry loops when catch-up fails.
/// After 5 consecutive failures, escalates to full backfill.
#[derive(Debug, Clone)]
struct CatchUpRetryState {
	consecutive_failures: u32,
	last_attempt: crate::timestamp::Timestamp,
	next_retry_after: crate::timestamp::Timestamp,
}

impl CatchUpRetryState {
	fn new() -> Self {
		Self {
			consecutive_failures: 0,
			last_attempt: crate::timestamp::Timestamp::now(),
			next_retry_after: crate::timestamp::Timestamp::now(),
		}
	}

	fn record_failure(&mut self) {
		self.consecutive_failures += 1;
		self.last_attempt = crate::timestamp::Timestamp::now();

		// Exponential backoff: 10s, 20s, 40s, 80s, 160s (capped at 5 min)
		let backoff_secs = std::cmp::min(10 * (2_u64.pow(self.consecutive_failures)), 300);
		self.next_retry_after =
			crate::timestamp::Timestamp::now() + ::time::Duration::seconds(backoff_secs as i64);

		warn!(
			failures = self.consecutive_failures,
			next_retry_in_secs = backoff_secs,
			"Catch-up failed, backing off"
		);
	}

	fn record_success(&mut self) {
		if self.consecutive_failures > 0 {
			info!(
				previous_failures = self.consecutive_failures,
				"Catch-up succeeded, resetting retry state"
			);
		}
		self.consecutive_failures = 0;
		self.next_retry_after = crate::timestamp::Timestamp::now();
	}

	fn should_retry(&self) -> bool {
		crate::timestamp::Timestamp::now() >= self.next_retry_after
	}

	fn should_escalate(&self) -> bool {
		// After 5 consecutive failures, escalate to full backfill
		self.consecutive_failures >= 5
	}
}

/// Sync service for a library (Leaderless)
///
/// This service runs in the background for the lifetime of an open library,
/// handling real-time peer-to-peer synchronization.
pub struct SyncService {
	/// Sync configuration
	config: Arc<crate::infra::sync::SyncConfig>,

	/// Peer sync handler
	peer_sync: Arc<PeerSync>,

	/// Backfill manager for orchestrating initial sync
	backfill_manager: Arc<BackfillManager>,

	/// Metrics collector for observability
	metrics: Arc<SyncMetricsCollector>,

	/// Activity aggregator for UI events
	activity_aggregator: Arc<SyncActivityAggregator>,

	/// Event logger for persistent sync events
	event_logger: Arc<crate::infra::sync::SyncEventLogger>,

	/// Batch aggregator for reducing event write volume
	batch_aggregator: Arc<crate::infra::sync::BatchAggregator>,

	/// Whether the service is running
	is_running: Arc<AtomicBool>,

	/// Shutdown signal
	shutdown_tx: Arc<Mutex<Option<tokio::sync::broadcast::Sender<()>>>>,

	/// Periodic tasks. They never end by themselves and hold the databases of
	/// the library, so stopping the service has to end them.
	tasks: std::sync::Mutex<Vec<tokio::task::AbortHandle>>,
}

impl SyncService {
	/// Create a new sync service from a Library reference
	///
	/// Note: Called via `Library::init_sync_service()`, not directly.
	pub async fn new_from_library(
		library: &Library,
		device_id: Uuid,
		network: Arc<dyn crate::infra::sync::NetworkTransport>,
	) -> Result<Self> {
		Self::new_from_library_with_config(
			library,
			device_id,
			network,
			crate::infra::sync::SyncConfig::default(),
		)
		.await
	}

	/// Create a new sync service with custom configuration
	pub async fn new_from_library_with_config(
		library: &Library,
		device_id: Uuid,
		network: Arc<dyn crate::infra::sync::NetworkTransport>,
		config: crate::infra::sync::SyncConfig,
	) -> Result<Self> {
		let config = Arc::new(config);
		let library_id = library.id();

		// Create sync.db (peer log) for this device
		let peer_log = Arc::new(
			crate::infra::sync::PeerLog::open_with_password(
				library_id,
				device_id,
				library.path(),
				library.db().password.as_ref(),
			)
			.await
			.map_err(|e| anyhow::anyhow!("Failed to open sync.db: {}", e))?,
		);

		// Create event logger
		let event_logger = Arc::new(crate::infra::sync::SyncEventLogger::new(
			library_id,
			device_id,
			Arc::new(peer_log.conn().clone()),
		));

		// Create metrics collector
		let metrics = Arc::new(SyncMetricsCollector::new());

		// Wire event logger to metrics
		metrics.set_event_logger(event_logger.clone()).await;

		// Create batch aggregator
		let batch_aggregator = Arc::new(crate::infra::sync::BatchAggregator::new(
			device_id,
			event_logger.clone(),
			crate::infra::sync::BatchAggregatorConfig::default(),
		));

		// Create peer sync handler with network transport
		let peer_sync = Arc::new(
			PeerSync::new(
				library,
				device_id,
				peer_log,
				network,
				config.clone(),
				metrics.clone(),
			)
			.await?,
		);

		// Create protocol handlers
		let mut log_handler =
			LogSyncHandler::new(library_id, library.db().clone(), peer_sync.clone());
		log_handler.set_event_logger(event_logger.clone());
		let log_handler = Arc::new(log_handler);

		// Create backfill manager for automatic orchestration
		let backfill_manager = Arc::new(BackfillManager::new(
			library_id,
			device_id,
			peer_sync.clone(),
			log_handler,
			config.clone(),
			metrics.clone(),
			batch_aggregator.clone(),
		));

		// Set backfill manager reference on peer_sync (for triggering catch-up)
		peer_sync
			.set_backfill_manager(Arc::downgrade(&backfill_manager))
			.await;

		// Create activity aggregator for UI events
		let activity_aggregator = Arc::new(SyncActivityAggregator::new(
			library_id,
			metrics.clone(),
			library.event_bus().clone(),
		));

		info!(
			library_id = %library_id,
			device_id = %device_id,
			batch_size = config.batching.backfill_batch_size,
			retention_days = config.retention.tombstone_max_retention_days,
			"Created peer sync service with config"
		);

		Ok(Self {
			config,
			peer_sync,
			backfill_manager,
			metrics,
			activity_aggregator,
			event_logger,
			batch_aggregator,
			is_running: Arc::new(AtomicBool::new(false)),
			shutdown_tx: Arc::new(Mutex::new(None)),
			tasks: Default::default(),
		})
	}

	/// Closes the log of changes for other devices.
	///
	/// Separate from `stop`: the last jobs of the library still write to the log
	/// after sync has stopped.
	pub async fn close_log(&self) {
		let conn = self.peer_sync.peer_log().conn().clone();
		if let Err(e) = crate::infra::db::close_with_timeout(conn).await {
			warn!("Failed to close the sync log: {}", e);
		}
	}

	/// Get the current sync configuration
	pub fn config(&self) -> &Arc<crate::infra::sync::SyncConfig> {
		&self.config
	}

	/// Get the peer sync handler
	pub fn peer_sync(&self) -> &Arc<PeerSync> {
		&self.peer_sync
	}

	/// Get the backfill manager
	pub fn backfill_manager(&self) -> &Arc<BackfillManager> {
		&self.backfill_manager
	}

	/// Get the metrics collector
	pub fn metrics(&self) -> &Arc<SyncMetricsCollector> {
		&self.metrics
	}

	/// Get the event logger
	pub fn event_logger(&self) -> &Arc<crate::infra::sync::SyncEventLogger> {
		&self.event_logger
	}

	/// Get the batch aggregator
	pub fn batch_aggregator(&self) -> &Arc<crate::infra::sync::BatchAggregator> {
		&self.batch_aggregator
	}

	/// Emit metrics update event
	pub async fn emit_metrics_event(&self, library_id: Uuid) {
		// Create a snapshot of current metrics
		let snapshot = crate::service::sync::metrics::snapshot::SyncMetricsSnapshot::from_metrics(
			self.metrics.metrics(),
		)
		.await;

		// Emit to sync event bus (non-critical, can be dropped if bus is under load)
		let metrics_data =
			serde_json::to_value(&snapshot).unwrap_or_else(|_| serde_json::json!({}));

		self.peer_sync
			.sync_events
			.emit(crate::infra::sync::SyncEvent::MetricsUpdated {
				library_id,
				metrics: metrics_data,
			});
	}

	/// Asks a device for its whole state, not only for what is newer.
	///
	/// A device that just got access may have changed something long before the
	/// latest change that is known here. The normal catch-up starts after that
	/// one and would miss it.
	pub async fn fetch_everything_from(&self, peer: Uuid) -> anyhow::Result<()> {
		let first_sync = !self.peer_sync.state().await.is_ready();
		let limit = std::time::Duration::from_secs(600);
		tokio::time::timeout(limit, async {
			while !self.peer_sync.state().await.is_ready() {
				tokio::time::sleep(std::time::Duration::from_millis(500)).await;
			}
		})
		.await?;
		// The first sync of a library asks one device for everything. With a single
		// partner, that was this one.
		if first_sync && reachable_sync_partners(&self.peer_sync).await? == [peer] {
			return Ok(());
		}
		{
			let mut state = self.peer_sync.state.write().await;
			*state = DeviceSyncState::CatchingUp { buffered_count: 0 };
		}
		let result = self.backfill_manager.catch_up_from_peer(peer, None).await;
		self.peer_sync.finish_catch_up(peer, "access_started").await;
		result
	}

	/// Asks a device for what it changed since the last answer that came from it.
	///
	/// For a library that could not sync for a while, although the connection never
	/// broke. The sync loop would do the same, up to a minute later. While the first
	/// sync still runs there is nothing to add to it.
	pub async fn catch_up_with(&self, peer: Uuid) -> anyhow::Result<()> {
		if !self.peer_sync.state().await.is_ready() {
			return Ok(());
		}
		let watermarks = self.peer_sync.get_all_watermarks_for_peer(peer).await?;
		let oldest = watermarks.into_iter().map(|(_, at)| at).min();
		self.backfill_manager.catch_up_from_peer(peer, oldest).await
	}

	/// Main sync loop (spawned as background task)
	///
	/// This is the orchestration layer that:
	/// - Detects when backfill is needed (Uninitialized state)
	/// - Triggers automatic backfill from available peers
	/// - Runs periodic maintenance (log pruning, heartbeats)
	async fn run_sync_loop(
		config: Arc<crate::infra::sync::SyncConfig>,
		peer_sync: Arc<PeerSync>,
		backfill_manager: Arc<BackfillManager>,
		is_running: Arc<AtomicBool>,
		mut shutdown_rx: tokio::sync::broadcast::Receiver<()>,
	) {
		info!("Starting peer sync loop");

		let mut backfill_attempted = false;
		let mut backfill_failures: u32 = 0;
		let mut backfill_paused_until: Option<tokio::time::Instant> = None;
		let mut retry_state = CatchUpRetryState::new();
		// Last successful catch-up per peer. A peer that owns no device data never
		// gets a watermark, and a quiet one keeps an old watermark; without this the
		// loop would catch up with them on every pass, every few seconds.
		let mut last_catch_up: std::collections::HashMap<Uuid, std::time::Instant> =
			std::collections::HashMap::new();
		let mut reachable: Vec<Uuid> = Vec::new();

		tokio::select! {
			_ = async {
				loop {
					// Check current sync state
					let state = peer_sync.state().await;

					match state {
						DeviceSyncState::Uninitialized => {
							if !backfill_attempted {
								// Get available sync partners from network (library-scoped)
								match reachable_sync_partners(&peer_sync).await {
									Ok(partners) if !partners.is_empty() => {
										info!("Device uninitialized - attempting automatic backfill");
										info!("Found {} connected partners, starting backfill", partners.len());
										backfill_attempted = true;

										// Convert to PeerInfo with real latency from metrics
										let mut peer_info: Vec<PeerInfo> = Vec::with_capacity(partners.len());
										for device_id in partners {
											// Get measured RTT from metrics, default to 100ms if not yet measured
											let latency_ms = backfill_manager
												.metrics()
												.get_peer_rtt(&device_id)
												.await
												.unwrap_or(100.0);

											peer_info.push(PeerInfo {
												device_id,
												latency_ms,
												is_online: true,
												has_complete_state: true,
												active_syncs: 0,
											});
										}

										// Start backfill process
										match backfill_manager.start_backfill(peer_info).await {
											Ok(BackfillOutcome::Completed) => {
												info!("Automatic backfill completed successfully");
												backfill_failures = 0;
											}
											Ok(BackfillOutcome::Skipped) => {
												backfill_failures = 0;
											}
											Err(e) => {
												backfill_failures += 1;
												let old_state = peer_sync.state().await;
												let mut state = peer_sync.state.write().await;

												if backfill_failures >= MAX_BACKFILL_ATTEMPTS {
													// Three failures in a row is more likely a data
													// problem than a flaky peer. Pause so the error is
													// visible instead of bouncing Backfilling ->
													// Uninitialized every few seconds, and come back
													// after a backoff in case it was connectivity.
													error!(
														attempts = backfill_failures,
														retry_in_secs = BACKFILL_PAUSE_SECS,
														error = %e,
														"Automatic backfill failed repeatedly, pausing sync for this library"
													);
													backfill_failures = 0;
													backfill_paused_until = Some(
														tokio::time::Instant::now()
															+ tokio::time::Duration::from_secs(BACKFILL_PAUSE_SECS),
													);
													*state = DeviceSyncState::Paused;
													info!(
														from_state = ?old_state,
														to_state = ?DeviceSyncState::Paused,
														reason = "backfill_failed_repeatedly",
														"Sync state transition"
													);
													peer_sync.record_state_change(old_state, DeviceSyncState::Paused, "backfill_failed_repeatedly").await;
												} else {
													warn!(
														attempt = backfill_failures,
														max_attempts = MAX_BACKFILL_ATTEMPTS,
														"Automatic backfill failed: {}",
														e
													);
													*state = DeviceSyncState::Uninitialized;
													info!(
														from_state = ?old_state,
														to_state = ?DeviceSyncState::Uninitialized,
														reason = "backfill_failed",
														"Sync state transition"
													);
													peer_sync.record_state_change(old_state, DeviceSyncState::Uninitialized, "backfill_failed").await;
												}
												// Reset flag to retry on next loop
												backfill_attempted = false;
											}
										}
									}
									Ok(_) => {
										// No partners available - silently retry on next loop
										backfill_attempted = false;
									}
									Err(e) => {
										warn!("Failed to get connected partners: {}", e);
										backfill_attempted = false; // Retry
									}
								}
							}
						}

						DeviceSyncState::Ready => {
							// Check for connected partners and catch up if watermarks are outdated
							// FIX: Iterate ALL partners and check per-peer watermarks from sync.db
							let partners = reachable_sync_partners(&peer_sync).await;
							let now_reachable = partners.as_deref().unwrap_or_default();
							// A peer that is back can have changes from the time in between,
							// whatever its last catch-up says.
							last_catch_up.retain(|peer, _| {
								reachable.contains(peer) || !now_reachable.contains(peer)
							});
							for gone in reachable.iter().filter(|peer| !now_reachable.contains(peer)) {
								peer_sync.set_caught_up(*gone, false);
							}
							reachable = now_reachable.to_vec();
							match partners {
								Ok(partners) if !partners.is_empty() => {
									// If real-time broadcasts are happening, skip catch-up to prevent duplication.
									// Falls through to sleep rather than `continue` to avoid busy-looping.
									if peer_sync.is_realtime_active().await {
										debug!("Skipping catch-up - real-time sync is active (lock mechanism)");
									} else {
									// Iterate each partner individually (FIX: was only checking partners[0])
									for partner_id in partners {
										// Query per-peer watermarks from sync.db
										let peer_watermarks = peer_sync
											.get_all_watermarks_for_peer(partner_id)
											.await
											.unwrap_or_default();

										// Determine if we need to sync with this peer
										let last = last_catch_up
											.get(&partner_id)
											.filter(|_| peer_sync.is_caught_up(partner_id))
											.map(|at| at.elapsed());
										let needs_sync = match last {
											None => {
												debug!(peer = %partner_id, "Not caught up with this peer since it connected, needs catch-up");
												true
											}
											Some(ago) if ago < CATCH_UP_INTERVAL => {
												debug!(peer = %partner_id, "Caught up with peer recently, skipping");
												false
											}
											// Changes that came live keep the watermarks fresh. A peer
											// without device-owned data has none, and its shared changes
											// can still have got lost on the way.
											Some(_) => peer_watermarks.iter().map(|(_, at)| *at).min().is_none_or(|oldest| {
												let time_since_sync = crate::timestamp::Timestamp::now().signed_duration_since(oldest);
												debug!(
													peer = %partner_id,
													time_since_sync_secs = time_since_sync.whole_seconds(),
													"Age of the oldest watermark of this peer"
												);
												time_since_sync.whole_seconds() > 60
											}),
										};

										if !needs_sync {
											continue; // Skip to next partner
										}

										// Check if we should retry based on exponential backoff
										if !retry_state.should_retry() {
											debug!(
												peer = %partner_id,
												"Skipping sync - in backoff period"
											);
											continue;
										}

										// Check if we should escalate to full backfill after repeated failures
										if retry_state.should_escalate() {
											warn!(
												failures = retry_state.consecutive_failures,
												peer = %partner_id,
												"Too many catch-up failures, escalating to full backfill"
											);
											retry_state.record_success(); // Reset retry state

											// Transition to Uninitialized to trigger full backfill
											let old_state = peer_sync.state().await;
											let mut state = peer_sync.state.write().await;
											*state = DeviceSyncState::Uninitialized;
											info!(
												from_state = ?old_state,
												to_state = ?DeviceSyncState::Uninitialized,
												reason = "too_many_catchup_failures",
												"Sync state transition"
											);
											peer_sync.record_state_change(old_state, DeviceSyncState::Uninitialized, "too_many_catchup_failures").await;
											backfill_attempted = false; // Allow backfill to run again
											break; // Exit partner loop, will restart as Uninitialized
										}

										// Get watermarks for this specific peer (oldest across resource types)
										let state_watermark = peer_watermarks.iter()
											.map(|(_, ts)| *ts)
											.min();

										debug!(
											peer = %partner_id,
											state_watermark = ?state_watermark,
											"Triggering incremental catch-up with peer"
										);

										// Transition to CatchingUp state
										{
											let old_state = peer_sync.state().await;
											let mut state = peer_sync.state.write().await;
											*state = DeviceSyncState::CatchingUp { buffered_count: 0 };
											debug!(
												from_state = ?old_state,
												to_state = ?DeviceSyncState::CatchingUp { buffered_count: 0 },
												peer = %partner_id,
												reason = "incremental_catchup",
												"Sync state transition"
											);
										}

										// Perform incremental catch-up using watermarks
										match backfill_manager.catch_up_from_peer(
											partner_id,
											state_watermark,
										).await {
											Ok(()) => {
												debug!(peer = %partner_id, "Incremental catch-up completed");
												retry_state.record_success();
												last_catch_up.insert(partner_id, std::time::Instant::now());
												// Transition back to Ready
												peer_sync.finish_catch_up(partner_id, "catchup_completed").await;
											}
											Err(e) => {
												warn!(peer = %partner_id, error = %e, "Incremental catch-up failed");
												retry_state.record_failure();
												// Transition back to Ready even on error
												peer_sync.finish_catch_up(partner_id, "catchup_failed_but_continuing").await;
											}
										}

										// Only process one peer per iteration to avoid overwhelming
										// Other peers will be caught up in subsequent loop iterations
										break;
									}
									} // else !realtime_active
								}
								Ok(_) => {}
								Err(e) => {
									debug!("Failed to get connected partners: {}", e);
								}
							}
						}

						DeviceSyncState::Backfilling { .. } | DeviceSyncState::CatchingUp { .. } => {
							// In progress, wait
						}

						DeviceSyncState::Paused => {
							// Only a pause this loop imposed is lifted here; a user
							// or offline pause has no deadline and stays put.
							if backfill_paused_until.is_some_and(|until| tokio::time::Instant::now() >= until) {
								backfill_paused_until = None;
								let mut state = peer_sync.state.write().await;
								*state = DeviceSyncState::Uninitialized;
								info!(
									from_state = ?DeviceSyncState::Paused,
									to_state = ?DeviceSyncState::Uninitialized,
									reason = "backfill_pause_expired",
									"Sync state transition"
								);
								peer_sync.record_state_change(DeviceSyncState::Paused, DeviceSyncState::Uninitialized, "backfill_pause_expired").await;
								backfill_attempted = false;
							}
						}
					}

					// Sleep before next iteration (configurable)
					tokio::time::sleep(tokio::time::Duration::from_secs(config.network.sync_loop_interval_secs))
						.await;
				}
			} => {
				info!("Peer sync loop ended");
			}
			_ = shutdown_rx.recv() => {
				info!("Peer sync loop shutdown signal received");
			}
		}

		is_running.store(false, Ordering::SeqCst);
		info!("Sync loop stopped");
	}

	/// Unified pruning task for sync coordination data
	///
	/// Prunes both peer log (shared resources) and tombstones (device-owned deletions)
	/// using the same acknowledgment-based pattern.
	async fn run_pruning_task(
		config: Arc<crate::infra::sync::SyncConfig>,
		peer_sync: Arc<PeerSync>,
		event_logger: Arc<crate::infra::sync::SyncEventLogger>,
	) {
		let interval_secs = config.monitoring.pruning_interval_secs;
		let mut interval = tokio::time::interval(tokio::time::Duration::from_secs(interval_secs));

		info!(
			"Starting unified pruning task (interval: {}s)",
			interval_secs
		);

		loop {
			interval.tick().await;

			if let Err(e) = Self::prune_sync_coordination_data(&config, &peer_sync).await {
				warn!(
					library_id = %peer_sync.library_id(),
					error = %e,
					"Failed to prune sync coordination data"
				);
			}

			// Prune old sync events (7-day retention)
			let cutoff = crate::timestamp::Timestamp::now() - ::time::Duration::days(7);
			match event_logger.cleanup_old_events(cutoff).await {
				Ok(deleted) if deleted > 0 => {
					debug!(deleted, "Pruned old sync events");
				}
				Err(e) => {
					warn!(error = %e, "Failed to prune sync events");
				}
				_ => {}
			}
		}
	}

	/// Prune sync coordination data (tombstones and peer log)
	///
	/// Uses unified acknowledgment-based pruning for both:
	/// - Tombstones (device-owned deletions) - pruned when all devices synced past them
	/// - Peer log (shared resources) - pruned when all peers that read it have the entries
	async fn prune_sync_coordination_data(
		config: &crate::infra::sync::SyncConfig,
		peer_sync: &PeerSync,
	) -> Result<()> {
		// 1. Prune tombstones (device-owned deletions, in library.db)
		let pruned_tombstones = Self::prune_tombstones_acked(config, peer_sync.db()).await?;

		// 2. Prune peer log (shared resources, in sync.db). A device that left the library
		// must not hold it.
		let members: Vec<Uuid> = entities::device::Entity::find()
			.select_only()
			.column(entities::device::Column::Uuid)
			.into_tuple()
			.all(peer_sync.db().as_ref())
			.await?;
		peer_sync.peer_log().retain_receipts(&members).await?;
		// The next full comparison gives a device that was away for longer everything again.
		let days = config.retention.peer_log_max_retention_days;
		let away_since = crate::timestamp::Timestamp::now() - ::time::Duration::days(days.into());
		peer_sync.peer_log().give_up_waiting(away_since).await?;
		let pruned_peer_log = peer_sync.peer_log().prune_acked().await.unwrap_or(0);

		if pruned_tombstones > 0 || pruned_peer_log > 0 {
			info!(
				library_id = %peer_sync.library_id(),
				tombstones_pruned = pruned_tombstones,
				peer_log_pruned = pruned_peer_log,
				"Pruned sync coordination data (ack-based)"
			);
		}

		Ok(())
	}

	/// Prune tombstones that all devices have synced past
	///
	/// Note: With per-resource watermarks, this is now a simpler time-based pruning.
	/// Tombstones older than max retention are pruned automatically.
	async fn prune_tombstones_acked(
		config: &crate::infra::sync::SyncConfig,
		db: &Arc<sea_orm::DatabaseConnection>,
	) -> Result<usize> {
		use sea_orm::{ColumnTrait, EntityTrait, QueryFilter};

		// Use time-based pruning with max retention limit
		// This prevents one offline device from blocking pruning forever
		let max_retention = crate::timestamp::Timestamp::now()
			- ::time::Duration::days(config.retention.tombstone_max_retention_days as i64);

		// Prune tombstones older than max retention
		let result = entities::device_state_tombstone::Entity::delete_many()
			.filter(entities::device_state_tombstone::Column::DeletedAt.lt(max_retention))
			.exec(db.as_ref())
			.await?;

		if result.rows_affected > 0 {
			debug!(
				pruned = result.rows_affected,
				cutoff = %max_retention,
				"Pruned tombstones older than max retention"
			);
		}

		Ok(result.rows_affected as usize)
	}
}

#[async_trait]
impl crate::service::Service for SyncService {
	fn name(&self) -> &'static str {
		"sync_service"
	}

	fn is_running(&self) -> bool {
		self.is_running.load(Ordering::SeqCst)
	}

	async fn start(&self) -> Result<()> {
		if self.is_running.load(Ordering::SeqCst) {
			warn!("Sync service already running");
			return Ok(());
		}

		info!("Starting peer sync service (leaderless)");

		// Create shutdown channel
		let (shutdown_tx, shutdown_rx) = tokio::sync::broadcast::channel(1);
		*self.shutdown_tx.lock().await = Some(shutdown_tx);

		// Mark as running
		self.is_running.store(true, Ordering::SeqCst);

		// Start peer sync
		self.peer_sync.start().await?;

		// Spawn sync loop with orchestration
		let config = self.config.clone();
		let peer_sync = self.peer_sync.clone();
		let backfill_manager = self.backfill_manager.clone();
		let is_running = self.is_running.clone();
		tokio::spawn(async move {
			Self::run_sync_loop(config, peer_sync, backfill_manager, is_running, shutdown_rx).await;
		});

		// Spawn unified pruning task (runs hourly)
		let config_clone = self.config.clone();
		let peer_sync_clone = self.peer_sync.clone();
		let event_logger_clone = self.event_logger.clone();
		let pruning = tokio::spawn(async move {
			Self::run_pruning_task(config_clone, peer_sync_clone, event_logger_clone).await;
		});

		// Spawn batch aggregator periodic flush task (runs every 30s)
		let batch_aggregator_clone = self.batch_aggregator.clone();
		let flushing = tokio::spawn(async move {
			batch_aggregator_clone.run_periodic_flush().await;
		});

		// Spawn metrics persistence task (runs every 5 minutes)
		let metrics = self.metrics.clone();
		let library_id = self.peer_sync.library_id();
		let db = self.peer_sync.db().clone();
		let metrics = tokio::spawn(async move {
			run_metrics_persistence_task(metrics, library_id, db).await;
		});

		// Spawn activity aggregator task (runs every second for real-time events)
		let activity_aggregator = self.activity_aggregator.clone();
		let activity = tokio::spawn(async move {
			activity_aggregator.run().await;
		});
		self.tasks
			.lock()
			.unwrap_or_else(|e| e.into_inner())
			.extend([pruning, flushing, metrics, activity].map(|task| task.abort_handle()));

		info!("Peer sync service started (with pruning task)");

		Ok(())
	}

	async fn stop(&self) -> Result<()> {
		if !self.is_running.load(Ordering::SeqCst) {
			return Ok(());
		}

		info!("Stopping peer sync service");

		// Stop peer sync
		self.peer_sync.stop().await?;

		// Send shutdown signal
		if let Some(shutdown_tx) = self.shutdown_tx.lock().await.as_ref() {
			let _ = shutdown_tx.send(());
		}

		for task in self
			.tasks
			.lock()
			.unwrap_or_else(|e| e.into_inner())
			.drain(..)
		{
			task.abort();
		}

		// Mark as stopped
		self.is_running.store(false, Ordering::SeqCst);

		info!("Peer sync service stopped");

		Ok(())
	}
}

/// Background task for persisting metrics snapshots
async fn run_metrics_persistence_task(
	metrics: Arc<SyncMetricsCollector>,
	library_id: Uuid,
	db: Arc<sea_orm::DatabaseConnection>,
) {
	let mut interval = tokio::time::interval(tokio::time::Duration::from_secs(300)); // 5 minutes

	info!("Starting metrics persistence task (interval: 5m)");

	loop {
		interval.tick().await;

		// Create snapshot
		let snapshot = crate::service::sync::metrics::snapshot::SyncMetricsSnapshot::from_metrics(
			metrics.metrics(),
		)
		.await;

		// Store in database
		if let Err(e) = crate::service::sync::metrics::persistence::store_metrics_snapshot(
			&db, library_id, snapshot,
		)
		.await
		{
			warn!(
				library_id = %library_id,
				error = %e,
				"Failed to persist metrics snapshot"
			);
		}
	}
}

/// Library sync partners with a live connection.
///
/// `get_connected_sync_partners` returns every paired partner, offline ones included. Backfill
/// and catch-up handle one peer at a time, and an offline one first in the list failed every
/// pass: catch-up never marked it done, so it came first again, its failures put all peers in
/// backoff and escalated to a full backfill, and a new device never got caught up with.
async fn reachable_sync_partners(peer_sync: &PeerSync) -> anyhow::Result<Vec<Uuid>> {
	let network = peer_sync.network();
	let partners = network
		.get_connected_sync_partners(peer_sync.library_id(), peer_sync.db())
		.await?;
	let mut reachable = Vec::with_capacity(partners.len());
	for partner in partners {
		if network.is_device_reachable(partner).await {
			reachable.push(partner);
		}
	}
	Ok(reachable)
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn catch_up_backs_off_exponentially_and_escalates_after_five_failures() {
		let mut state = CatchUpRetryState::new();
		assert!(state.should_retry());
		assert!(!state.should_escalate());

		state.record_failure();
		assert_eq!(state.consecutive_failures, 1);
		assert!(!state.should_retry(), "a failure starts a backoff");
		let first_wait = state.next_retry_after - state.last_attempt;
		assert!(
			(19..=21).contains(&first_wait.whole_seconds()),
			"{first_wait}"
		);

		for _ in 0..4 {
			state.record_failure();
		}
		assert!(state.should_escalate());
		// The backoff is capped at five minutes.
		let wait = state.next_retry_after - state.last_attempt;
		assert!((299..=301).contains(&wait.whole_seconds()), "{wait}");

		state.record_success();
		assert_eq!(state.consecutive_failures, 0);
		assert!(state.should_retry());
		assert!(!state.should_escalate());
		// A success without earlier failures keeps the state clean.
		state.record_success();
		assert_eq!(state.consecutive_failures, 0);
	}
}
