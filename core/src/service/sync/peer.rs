//! Peer sync service
//! - State-based for device-owned data
//! - Log-based with HLC for shared resources
//!
//! ## Architecture
//!
//! This service implements a leaderless peer-to-peer synchronization system where all devices
//! are equal participants. It uses a hybrid approach:
//!
//! - **State-based sync**: For device-owned data (locations, file entries). Each device owns
//!   its data and broadcasts changes via timestamps.
//! - **Log-based sync with HLC**: For shared resources (tags, albums). Uses Hybrid Logical Clocks
//!   for causal ordering and conflict resolution.
//!
//! ## Core Responsibilities
//!
//! ### 1. Connection Management
//! - Monitors network connection/disconnection events
//! - Updates device online status in the database
//! - Automatically triggers watermark exchange on reconnection for incremental catch-up
//!
//! ### 2. Watermark Exchange
//! - Compares sync progress between devices using two types of watermarks:
//!   - `state_watermark`: timestamp tracking device-owned data progress
//!   - `shared_watermark`: HLC tracking shared resource progress
//! - Determines which device is behind and needs catch-up
//! - Initiates incremental sync requests for missing changes
//!
//! ### 3. Change Broadcasting
//! - `broadcast_state_change()`: Sends device-owned changes to all connected peers
//! - `broadcast_shared_change()`: Sends shared resource changes with HLC for ordering
//! - Broadcasts in parallel to all connected sync partners (30s timeout per peer)
//! - Failed sends are queued for retry with exponential backoff
//!
//! ### 4. Change Application
//! - `on_state_change_received()`: Applies incoming device state changes
//! - `on_shared_change_received()`: Applies shared changes with HLC-based conflict resolution
//! - Buffers changes during backfill/catch-up to maintain consistency
//! - Keeps in the log what cannot be applied yet, and applies it later
//!
//! ### 5. Backfill Support
//! - `get_device_state()`: Queries device-owned data for initial sync (domain-agnostic via registry)
//! - `answer_shared_request()`: Reads the log for a peer from where the peer stopped
//! - `get_full_shared_state()`: Gets complete snapshot of shared resources for new devices
//!
//! ### 6. Background Tasks
//! - **Retry processor**: Retries failed message sends every 10 seconds
//! - **Log pruner**: Prunes acknowledged log entries every 5 minutes
//! - **Event listener**: Listens for TransactionManager events and broadcasts changes
//! - **Network listener**: Tracks peer connections and triggers watermark exchange
//!
//! ### 7. State Machine
//! The service manages sync lifecycle states:
//! - `Uninitialized`: Service created but not started
//! - `Backfilling`: Receiving initial state from peers
//! - `CatchingUp`: Processing buffered changes after backfill
//! - `Ready`: Fully synchronized, applying changes in real-time
//!
//! During non-ready states, incoming changes are buffered and applied during transition to ready.
//!
//! ## Example Flow: Peer Reconnection
//!
//! 1. Network detects peer connection → `handle_peer_connected()`
//! 2. Watermark exchange initiated → `trigger_watermark_exchange()`
//! 3. Peer responds with its watermarks → `on_watermark_exchange_response()`
//! 4. Watermarks compared to determine who needs catch-up
//! 5. If behind, catch up (`SharedChangeRequest` with the position in the peer's log)
//! 6. Peer responds with the changes after that position
//! 7. Changes applied with conflict resolution (HLC comparison)
//! 8. The next request confirms them with the new position
//! 9. The peer prunes the log entries that all its readers confirmed
//!
//! ## Conflict Resolution
//!
//! For shared resources, conflicts are resolved using HLC timestamps:
//! - Incoming change with older/equal HLC → ignored
//! - Incoming change with newer HLC → applied (last-write-wins)
//! - HLC ensures causal consistency across all peers

use crate::{
	infra::{
		event::{Event, EventBus},
		sync::{
			registry, transport::GatedTransport, ApplyError, ChangeType, HLCGenerator, LogCursor,
			LogPosition, NetworkTransport, PeerLog, PeerLogError, ResourceWatermarkStore,
			SharedChangeEntry, SystemTimeSource, HLC,
		},
	},
	library::{public_share, Library, SharingGate},
	service::network::protocol::sync::{frames, messages::SyncMessage},
};
use anyhow::Result;

use sea_orm::DatabaseConnection;
use std::sync::{
	atomic::{AtomicBool, Ordering},
	Arc,
};
use tokio::sync::{broadcast, mpsc, RwLock};
use tracing::{debug, error, info, warn};
use uuid::Uuid;

use super::{
	retry_queue::{RetryItem, RetryQueue},
	state::{BufferQueue, DeviceSyncState, StateChangeMessage},
};

/// Peer sync service for leaderless architecture
///
/// Handles both state-based (device-owned) and log-based (shared) sync.
pub struct PeerSync {
	/// Library ID
	library_id: Uuid,

	/// This device's ID
	device_id: Uuid,

	/// Database connection
	db: Arc<DatabaseConnection>,

	/// Network transport for sending sync messages, behind the sharing policy
	network: Arc<dyn NetworkTransport>,

	/// Whether the library may sync with paired devices
	sharing: SharingGate,

	/// What this device remembers about public shares, whatever the library says
	share_records: public_share::Records,

	/// Sync state machine
	pub(super) state: Arc<RwLock<DeviceSyncState>>,

	/// Buffer for updates during backfill/catch-up
	buffer: Arc<BufferQueue>,

	/// Last real-time broadcast activity (for catch-up lock mechanism)
	/// When real-time broadcasts are active, catch-up is skipped to prevent duplication
	last_realtime_activity: Arc<RwLock<Option<crate::timestamp::Timestamp>>>,

	/// HLC generator for this device
	hlc_generator: Arc<tokio::sync::Mutex<HLCGenerator>>,

	/// Per-peer sync log (stored in sync.db)
	pub(super) peer_log: Arc<PeerLog>,

	/// Per-resource watermark store (stored in sync.db)
	watermark_store: ResourceWatermarkStore,

	/// Backfill manager (optional, set after construction to avoid circular refs)
	backfill_manager: Arc<RwLock<Option<std::sync::Weak<super::backfill::BackfillManager>>>>,

	/// Sync configuration
	config: Arc<crate::infra::sync::SyncConfig>,

	/// General event bus (for emitting resource events, metrics)
	event_bus: Arc<EventBus>,

	/// Dedicated sync event bus (for receiving sync coordination events)
	pub(crate) sync_events: Arc<crate::infra::sync::SyncEventBus>,

	/// Retry queue for failed messages
	retry_queue: Arc<RetryQueue>,

	/// Dependency tracker for event-driven retry (replaces O(n²) buffer retry)
	dependency_tracker: Arc<super::dependency::DependencyTracker>,

	/// Whether the service is running
	is_running: Arc<AtomicBool>,

	/// Network event receiver (optional - if provided, enables connection event handling)
	network_events: Arc<
		tokio::sync::Mutex<
			Option<broadcast::Receiver<crate::service::network::core::NetworkEvent>>,
		>,
	>,

	/// Metrics collector for observability
	metrics: Arc<super::metrics::SyncMetricsCollector>,

	/// When the changes that wait in the log were last tried
	last_retry: tokio::sync::Mutex<Option<std::time::Instant>>,
}

/// Shortest time between two rounds over the changes that wait in the log.
const RETRY_INTERVAL: std::time::Duration = std::time::Duration::from_secs(600);

/// What became of a row of the full state of a peer
pub(super) enum StateRow {
	/// This device has the same or a newer version, or the row waits for another record
	Known,
	/// The row is in the library now. With `remember`, its clock is not in the log.
	Applied { remember: bool },
}

impl PeerSync {
	/// Create new peer sync service
	pub async fn new(
		library: &Library,
		device_id: Uuid,
		peer_log: Arc<PeerLog>,
		network: Arc<dyn NetworkTransport>,
		config: Arc<crate::infra::sync::SyncConfig>,
		metrics: Arc<super::metrics::SyncMetricsCollector>,
	) -> Result<Self> {
		let library_id = library.id();

		info!(
			library_id = %library_id,
			device_id = %device_id,
			"Creating peer sync service"
		);

		// Create watermark store for per-resource tracking
		let watermark_store = ResourceWatermarkStore::new(device_id);

		let initial_state = if peer_log.has_completed_initial_backfill().await? {
			DeviceSyncState::Ready
		} else {
			DeviceSyncState::Uninitialized
		};
		// A library that already finished its backfill starts Ready; the metrics would
		// otherwise report Uninitialized until the next full backfill.
		*metrics.metrics().state.current_state.write().await = initial_state;
		let hlc_generator = HLCGenerator::new(device_id, Arc::new(SystemTimeSource));
		peer_log.resume_clock(&hlc_generator).await?;
		let sharing = library.sharing_gate();
		let network: Arc<dyn NetworkTransport> =
			Arc::new(GatedTransport::new(network, sharing.clone()));
		Ok(Self {
			library_id,
			device_id,
			db: Arc::new(library.db().conn().clone()),
			network,
			sharing,
			share_records: public_share::Records::new(
				library_id,
				library.core_context().key_manager.clone(),
			),
			state: Arc::new(RwLock::new(initial_state)),
			buffer: Arc::new(BufferQueue::new()),
			last_realtime_activity: Arc::new(RwLock::new(None)),
			hlc_generator: Arc::new(tokio::sync::Mutex::new(hlc_generator)),
			peer_log,
			watermark_store,
			backfill_manager: Arc::new(RwLock::new(None)),
			config,
			event_bus: library.event_bus().clone(),
			sync_events: library.sync_events().clone(),
			retry_queue: Arc::new(RetryQueue::new()),
			dependency_tracker: Arc::new(super::dependency::DependencyTracker::new()),
			is_running: Arc::new(AtomicBool::new(false)),
			network_events: Arc::new(tokio::sync::Mutex::new(None)),
			metrics,
			last_retry: tokio::sync::Mutex::new(None),
		})
	}

	/// Set backfill manager reference (called after construction to avoid circular refs)
	pub async fn set_backfill_manager(
		&self,
		manager: std::sync::Weak<super::backfill::BackfillManager>,
	) {
		*self.backfill_manager.write().await = Some(manager);
	}

	/// Set network event receiver for connection tracking
	pub async fn set_network_events(
		&self,
		receiver: broadcast::Receiver<crate::service::network::core::NetworkEvent>,
	) {
		*self.network_events.lock().await = Some(receiver);
	}

	/// Get database connection
	pub fn db(&self) -> &Arc<DatabaseConnection> {
		&self.db
	}

	/// Decides whether this library may sync with paired devices
	pub fn sharing(&self) -> &SharingGate {
		&self.sharing
	}

	/// Get network transport
	pub fn network(&self) -> &Arc<dyn NetworkTransport> {
		&self.network
	}

	/// Get this device's ID
	pub fn device_id(&self) -> Uuid {
		self.device_id
	}

	/// Get this library's ID
	pub fn library_id(&self) -> Uuid {
		self.library_id
	}

	/// Check if real-time sync is currently active (lock mechanism)
	///
	/// Returns true if real-time broadcasts happened in the last 60 seconds.
	/// Used to prevent catch-up from overlapping with active real-time sync.
	pub async fn is_realtime_active(&self) -> bool {
		if let Some(last_activity) = *self.last_realtime_activity.read().await {
			let elapsed = crate::timestamp::Timestamp::now().signed_duration_since(last_activity);
			elapsed.whole_seconds() < 60
		} else {
			false
		}
	}

	/// Update real-time activity timestamp (called after successful broadcast)
	async fn mark_realtime_activity(&self) {
		*self.last_realtime_activity.write().await = Some(crate::timestamp::Timestamp::now());
	}

	/// Get per-resource watermark for a specific peer and resource type
	///
	/// Returns the watermark from sync.db tracking this peer's sync progress
	/// for the given resource type (location, entry, volume, etc.)
	pub async fn get_resource_watermark(
		&self,
		peer_device_id: Uuid,
		resource_type: &str,
	) -> Result<Option<crate::timestamp::Timestamp>> {
		self.watermark_store
			.get(self.peer_log.conn(), peer_device_id, resource_type)
			.await
			.map_err(|e| anyhow::anyhow!("Failed to get resource watermark: {}", e))
	}

	/// When this peer's device-owned data was last reconciled in full against ours.
	pub async fn get_reconciled_at(
		&self,
		peer_device_id: Uuid,
	) -> Result<Option<crate::timestamp::Timestamp>> {
		self.watermark_store
			.get_reconciled_at(self.peer_log.conn(), peer_device_id)
			.await
			.map_err(|e| anyhow::anyhow!("Failed to read reconciliation time: {}", e))
	}

	/// Records a completed full reconciliation of this peer's device-owned data.
	pub async fn set_reconciled_at(
		&self,
		peer_device_id: Uuid,
		at: crate::timestamp::Timestamp,
	) -> Result<()> {
		self.watermark_store
			.set_reconciled_at(self.peer_log.conn(), peer_device_id, at)
			.await
			.map_err(|e| anyhow::anyhow!("Failed to record reconciliation time: {}", e))
	}

	/// Update per-resource watermark after processing state changes
	///
	/// Only updates if the new watermark is newer than the existing one.
	pub async fn update_resource_watermark(
		&self,
		peer_device_id: Uuid,
		resource_type: &str,
		timestamp: crate::timestamp::Timestamp,
	) -> Result<()> {
		self.watermark_store
			.upsert(
				self.peer_log.conn(),
				peer_device_id,
				resource_type,
				timestamp,
			)
			.await
			.map_err(|e| anyhow::anyhow!("Failed to update resource watermark: {}", e))?;

		debug!(
			peer = %peer_device_id,
			resource = %resource_type,
			watermark = %timestamp,
			"Updated resource watermark in sync.db"
		);

		Ok(())
	}

	/// Get all watermarks for a peer (for diagnostics)
	pub async fn get_all_watermarks_for_peer(
		&self,
		peer_device_id: Uuid,
	) -> Result<Vec<(String, crate::timestamp::Timestamp)>> {
		self.watermark_store
			.get_all_for_peer(self.peer_log.conn(), peer_device_id)
			.await
			.map_err(|e| anyhow::anyhow!("Failed to get peer watermarks: {}", e))
	}

	/// Query watermarks from sync.db (per-resource aggregation)
	///
	/// For state watermark: Returns the maximum (most recent) timestamp across all resources
	/// For shared watermark: Returns the maximum HLC received from any peer
	async fn query_device_watermarks(
		device_id: Uuid,
		peer_log: &Arc<crate::infra::sync::PeerLog>,
	) -> (Option<crate::timestamp::Timestamp>, Option<HLC>) {
		// Get max state watermark by aggregating across all resources
		let state_watermark = match crate::infra::sync::ResourceWatermarkStore::new(device_id)
			.get_max_watermark(peer_log.conn())
			.await
		{
			Ok(max) => max,
			Err(e) => {
				warn!(
					device_id = %device_id,
					error = %e,
					"Failed to query per-resource watermarks, returning None"
				);
				None
			}
		};

		// Get max shared watermark from peer_received_watermarks (not our peer log!)
		// This tracks what we've RECEIVED from peers, not what we've SENT
		let shared_watermark = match crate::infra::sync::PeerWatermarkStore::new(device_id)
			.get_max_across_all_peers(peer_log.conn())
			.await
		{
			Ok(max) => max,
			Err(e) => {
				warn!(
					device_id = %device_id,
					error = %e,
					"Failed to query received HLC watermarks from peers"
				);
				None
			}
		};

		(state_watermark, shared_watermark)
	}

	/// Get watermarks for heartbeat and reconnection sync
	///
	/// Returns (state_watermark, shared_watermark) aggregated from sync.db.
	/// State watermark: Maximum timestamp across all per-resource watermarks.
	/// Shared watermark (HLC): Maximum HLC received from any peer.
	pub async fn get_watermarks(&self) -> (Option<crate::timestamp::Timestamp>, Option<HLC>) {
		Self::query_device_watermarks(self.device_id, &self.peer_log).await
	}

	/// Mark backfill complete by persisting shared watermark
	///
	/// Note: Per-resource watermarks are now tracked automatically as data is received.
	/// This method persists the shared watermark (HLC) to survive restarts.
	/// The legacy last_sync_at column is no longer written - per-peer watermarks in
	/// sync.db are the source of truth for sync progress.
	pub async fn set_initial_watermarks(
		&self,
		peer: Uuid,
		_final_state_checkpoint: Option<String>,
		max_shared_hlc: Option<crate::infra::sync::HLC>,
	) -> Result<()> {
		use crate::infra::sync::PeerWatermarkStore;

		// Update shared watermark (HLC generator) if we received shared data
		if let Some(hlc) = max_shared_hlc {
			self.hlc_generator.lock().await.update(hlc);
			debug!(
				hlc = %hlc,
				"Updated HLC generator from backfill max HLC"
			);

			// Persist the received watermark to survive restarts
			PeerWatermarkStore::new(self.device_id)
				.upsert(self.peer_log.conn(), peer, hlc)
				.await
				.map_err(|e| anyhow::anyhow!("Failed to persist peer watermark: {}", e))?;

			debug!(
				peer = %peer,
				max_received_hlc = %hlc,
				"Persisted shared watermark for peer"
			);
		}

		// NOTE: last_sync_at is no longer written here.
		// Per-peer watermarks in sync.db (device_resource_watermarks table) are the
		// authoritative source of sync progress. This fixes the 3-device sync bug
		// where a global last_sync_at timestamp couldn't detect NEW peers.

		debug!(
			peer = %peer,
			"Backfill complete, per-resource watermarks tracked in sync.db"
		);

		Ok(())
	}

	/// Exchange watermarks with a peer and trigger catch-up if needed
	///
	/// Sends a WatermarkExchangeRequest to the peer with our watermarks.
	/// The peer will respond via the protocol handler, which will call
	/// `on_watermark_exchange_response()` to complete the exchange.
	pub async fn exchange_watermarks_and_catchup(&self, peer_id: Uuid) -> Result<()> {
		info!(
			peer = %peer_id,
			"Initiating watermark exchange for reconnection sync"
		);

		// Get our watermarks
		let (my_state_watermark, my_shared_watermark) = self.get_watermarks().await;

		debug!(
			peer = %peer_id,
			my_state_watermark = ?my_state_watermark,
			my_shared_watermark = ?my_shared_watermark,
			"Sending watermark exchange request"
		);

		// Send request to peer
		let request = SyncMessage::WatermarkExchangeRequest {
			library_id: self.library_id,
			device_id: self.device_id,
			my_state_watermark,
			my_shared_watermark,
		};

		self.network
			.send_sync_message(peer_id, request)
			.await
			.map_err(|e| anyhow::anyhow!("Failed to send watermark exchange request: {}", e))?;

		info!(
			peer = %peer_id,
			"Watermark exchange request sent, waiting for response"
		);

		Ok(())
	}

	/// Handle watermark exchange response from peer
	///
	/// Called by the protocol handler when a WatermarkExchangeResponse is received.
	/// Triggers incremental catch-up if watermarks diverge.
	pub async fn on_watermark_exchange_response(
		&self,
		peer_id: Uuid,
		peer_state_watermark: Option<crate::timestamp::Timestamp>,
		peer_shared_watermark: Option<HLC>,
		needs_state_catchup: bool,
		needs_shared_catchup: bool,
	) -> Result<()> {
		info!(
			peer = %peer_id,
			peer_state_watermark = ?peer_state_watermark,
			peer_shared_watermark = ?peer_shared_watermark,
			needs_state_catchup = needs_state_catchup,
			needs_shared_catchup = needs_shared_catchup,
			"Received watermark exchange response"
		);

		// Get our watermarks to compare
		let (my_state_watermark, my_shared_watermark) = self.get_watermarks().await;

		// Determine if WE need to catch up based on watermark comparison
		let mut we_need_state_catchup = false;
		let mut we_need_shared_catchup = false;

		// Compare state watermarks (timestamps)
		match (my_state_watermark, peer_state_watermark) {
			(Some(my_ts), Some(peer_ts)) if peer_ts > my_ts => {
				info!(
					peer = %peer_id,
					my_timestamp = %my_ts,
					peer_timestamp = %peer_ts,
					"Peer has newer state, need to catch up"
				);
				we_need_state_catchup = true;
			}
			(None, Some(_)) => {
				info!(peer = %peer_id, "We have no state watermark, need full state catch-up");
				we_need_state_catchup = true;
			}
			_ => {
				debug!(peer = %peer_id, "State watermarks in sync");
			}
		}

		// Compare shared watermarks (HLC)
		match (my_shared_watermark, peer_shared_watermark) {
			(Some(my_hlc), Some(peer_hlc)) if peer_hlc > my_hlc => {
				info!(
					peer = %peer_id,
					my_hlc = %my_hlc,
					peer_hlc = %peer_hlc,
					"Peer has newer shared changes, need to catch up"
				);
				we_need_shared_catchup = true;
			}
			(None, Some(_)) => {
				info!(peer = %peer_id, "We have no shared watermark, need full shared catch-up");
				we_need_shared_catchup = true;
			}
			_ => {
				debug!(peer = %peer_id, "Shared watermarks in sync");
			}
		}

		// Trigger catch-up if needed. One catch-up fetches both kinds.
		if we_need_state_catchup || we_need_shared_catchup {
			info!(peer = %peer_id, "Triggering incremental catch-up");

			// Get backfill manager if available
			let backfill_mgr = self.backfill_manager.read().await;
			if let Some(weak_ref) = backfill_mgr.as_ref() {
				if let Some(manager) = weak_ref.upgrade() {
					// Trigger incremental catch-up from this peer
					if let Err(e) = manager
						.catch_up_from_peer(peer_id, my_state_watermark)
						.await
					{
						warn!(
							peer = %peer_id,
							error = %e,
							"Failed to trigger catch-up, will retry on next watermark exchange"
						);
					}
				} else {
					warn!("BackfillManager weak reference expired");
				}
			} else {
				warn!("BackfillManager not set on PeerSync, cannot trigger catch-up");
			}
		}

		// If peer needs our data, send it
		if needs_state_catchup {
			info!(peer = %peer_id, "Peer needs state catch-up, sending our state");
			// Peer will request our state via StateRequest, we'll respond via protocol handler
		}

		if needs_shared_catchup {
			info!(
				peer = %peer_id,
				"Peer needs shared catch-up, they will request via SharedChangeRequest"
			);
			// Peer will request our shared changes, we'll respond via protocol handler
		}

		// Update devices table with peer's watermarks for future comparisons
		self.update_peer_watermarks(peer_id, peer_state_watermark, peer_shared_watermark)
			.await?;

		info!(peer = %peer_id, "Watermark exchange complete");

		Ok(())
	}

	/// Update peer's last seen timestamp after watermark exchange
	///
	/// Note: Peer watermarks are now tracked per-resource in sync.db.
	/// This method only updates the peer's updated_at timestamp for diagnostics.
	async fn update_peer_watermarks(
		&self,
		peer_id: Uuid,
		_state_watermark: Option<crate::timestamp::Timestamp>,
		_shared_watermark: Option<HLC>,
	) -> Result<()> {
		use crate::infra::db::entities;
		use sea_orm::{ColumnTrait, EntityTrait, QueryFilter};

		// Just update the updated_at timestamp to track when we last heard from peer
		entities::device::Entity::update_many()
			.col_expr(
				entities::device::Column::UpdatedAt,
				sea_orm::sea_query::Expr::value(crate::timestamp::Timestamp::now()),
			)
			.filter(entities::device::Column::Uuid.eq(peer_id))
			.exec(self.db.as_ref())
			.await?;

		debug!(
			peer = %peer_id,
			"Updated peer timestamp after watermark exchange"
		);

		Ok(())
	}

	/// Start the sync service
	pub async fn start(&self) -> Result<()> {
		if self.is_running.load(Ordering::SeqCst) {
			warn!("Peer sync service already running");
			return Ok(());
		}

		info!(
			library_id = %self.library_id,
			device_id = %self.device_id,
			"Starting peer sync service"
		);

		self.is_running.store(true, Ordering::SeqCst);

		// An update may have brought the model that a kept change waits for.
		if let Err(error) = self.retry_pending(true).await {
			warn!(%error, "Could not apply the changes that wait in the log");
		}

		// Start event listener for TransactionManager events
		self.start_event_listener();

		// Start network event listener for connection tracking
		self.start_network_event_listener().await;

		// Start background task for retry queue processing
		self.start_retry_processor();

		// Start background task for periodic log pruning
		self.start_log_pruner();

		Ok(())
	}

	/// Queues `message` for partners without a live connection and returns the others.
	///
	/// A send to an offline device waits out the whole message timeout, and each broadcast
	/// waits for its slowest partner before the next one starts: one phone left offline held
	/// every change back 30 seconds for all the other devices. The retry processor delivers
	/// the queued copies once the device is back.
	async fn queue_for_unreachable(
		network: &dyn NetworkTransport,
		partners: Vec<Uuid>,
		message: &SyncMessage,
		retry_queue: &RetryQueue,
	) -> Vec<Uuid> {
		let mut reachable = Vec::with_capacity(partners.len());
		for partner in partners {
			if network.is_device_reachable(partner).await {
				reachable.push(partner);
			} else {
				debug!(partner = %partner, "Partner not connected, queuing message for retry");
				retry_queue.enqueue(partner, message.clone()).await;
			}
		}
		reachable
	}

	/// Start background task to process retry queue
	fn start_retry_processor(&self) {
		let retry_queue = self.retry_queue.clone();
		let network = self.network.clone();
		let is_running = self.is_running.clone();
		let config = self.config.clone();

		tokio::spawn(async move {
			info!("Started retry queue processor");

			while is_running.load(Ordering::SeqCst) {
				// Check for ready messages at configured interval
				tokio::time::sleep(tokio::time::Duration::from_secs(
					config.network.sync_loop_interval_secs,
				))
				.await;

				let ready_messages = retry_queue.get_ready().await;
				if ready_messages.is_empty() {
					continue;
				}
				debug!(count = ready_messages.len(), "Processing retry queue");

				// One lane per device, in queue order within it. A send to an offline device
				// waits out the connect timeout; sent one by one, its messages held back every
				// other device's retries for 30 s each.
				let mut lanes: Vec<(Uuid, Vec<RetryItem>)> = Vec::new();
				for item in ready_messages {
					match lanes
						.iter_mut()
						.find(|(target, _)| *target == item.target_device)
					{
						Some((_, items)) => items.push(item),
						None => lanes.push((item.target_device, vec![item])),
					}
				}

				futures::future::join_all(lanes.into_iter().map(|(target, items)| {
					let network = network.clone();
					let retry_queue = retry_queue.clone();
					async move {
						let mut items = items.into_iter();
						while let Some(item) = items.next() {
							match network
								.send_sync_message(target, item.message.clone())
								.await
							{
								Ok(()) => debug!(target = %target, "Retry successful"),
								Err(e) => {
									warn!(target = %target, error = %e, "Retry failed, will retry again");
									// The device is not reachable: keep the rest for the next
									// round instead of waiting out a timeout for each.
									retry_queue.requeue(item).await;
									for rest in items {
										retry_queue.requeue(rest).await;
									}
									break;
								}
							}
						}
					}
				}))
				.await;
			}

			info!("Retry queue processor stopped");
		});
	}

	/// Start background task for periodic log pruning
	fn start_log_pruner(&self) {
		let peer_log = self.peer_log.clone();
		let is_running = self.is_running.clone();
		let config = self.config.clone();

		tokio::spawn(async move {
			info!("Started log pruner");

			while is_running.load(Ordering::SeqCst) {
				// Prune at configured interval
				tokio::time::sleep(tokio::time::Duration::from_secs(
					config.monitoring.pruning_interval_secs,
				))
				.await;

				match peer_log.prune_acked().await {
					Ok(count) if count > 0 => {
						info!(pruned = count, "Pruned acknowledged log entries");
					}
					Ok(_) => {
						debug!("No log entries to prune");
					}
					Err(e) => {
						warn!(error = %e, "Failed to prune log");
					}
				}
			}

			info!("Log pruner stopped");
		});
	}

	/// Start event listener for TransactionManager sync events
	fn start_event_listener(&self) {
		// Clone necessary fields for the spawned task
		let library_id = self.library_id;
		let network = self.network.clone();
		info!(
			"PeerSync sync event listener cloning network transport: {:?}",
			std::any::type_name_of_val(&*network)
		);
		let state = self.state.clone();
		let buffer = self.buffer.clone();
		let last_realtime_activity = self.last_realtime_activity.clone();
		let db = self.db.clone();
		let event_bus_for_emit = self.event_bus.clone();
		let retry_queue = self.retry_queue.clone();
		let mut subscriber = self.sync_events.subscribe();
		let is_running = self.is_running.clone();
		let config = self.config.clone();
		let metrics = self.metrics.clone();
		let peer_log = self.peer_log.clone();

		tokio::spawn(async move {
			info!(
				"PeerSync sync event listener started with network transport: {}",
				network.transport_name()
			);

			// Track event statistics for lag diagnostics
			let mut last_event_type: Option<String> = None;
			let mut state_change_count = 0u64;
			let mut shared_change_count = 0u64;
			let mut last_lag_warning = std::time::Instant::now();
			let lag_warning_cooldown = std::time::Duration::from_secs(5);

			// Real-time batching mechanism (accumulate up to 100 entries or 50ms)
			let mut state_change_batch: Vec<serde_json::Value> = Vec::new();
			let mut batch_flush_interval = tokio::time::interval(std::time::Duration::from_millis(
				config.batching.realtime_batch_flush_interval_ms,
			));
			batch_flush_interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

			while is_running.load(Ordering::SeqCst) {
				tokio::select! {
						// Receive events from sync event bus
						event_result = subscriber.recv() => {
							match event_result {
								Ok(sync_event) => {
									use crate::infra::sync::SyncEvent;

									match sync_event {
										SyncEvent::StateChange {
											library_id: event_library_id,
											model_type,
											record_uuid,
											device_id,
											data,
											timestamp,
										} => {
											state_change_count += 1;
											last_event_type = Some(format!("StateChange({})", model_type));

											// Add to batch instead of processing immediately
											state_change_batch.push(serde_json::json!({
												"library_id": event_library_id,
												"model_type": model_type,
												"record_uuid": record_uuid,
												"device_id": device_id,
												"data": data,
												"timestamp": timestamp,
											}));

											// Flush if batch reaches configured max entries
											if state_change_batch.len() >= config.batching.realtime_batch_max_entries {
												Self::flush_state_change_batch(
													library_id,
													&mut state_change_batch,
													&network,
													&state,
													&buffer,
													&retry_queue,
													&db,
													&config,
													&last_realtime_activity,
													&metrics,
												).await;
											}
										}
								SyncEvent::SharedChange {
									library_id: event_library_id,
									entry,
								} => {
									shared_change_count += 1;
									last_event_type = Some(format!(
										"SharedChange({}, HLC:{})",
										entry.model_type, entry.hlc
									));

									debug!(
										hlc = %entry.hlc,
										model_type = %entry.model_type,
										"PeerSync received shared change event"
									);

									if let Err(e) = Self::handle_shared_change_event_static(
										library_id,
										serde_json::json!({
											"library_id": event_library_id,
											"entry": entry,
										}),
										&network,
										&retry_queue,
										&db,
										&config,
										&metrics,
										&peer_log,
									)
									.await
									{
										warn!(error = %e, "Failed to handle shared change event");
									}
								}
								SyncEvent::MetricsUpdated { .. } => {
									// Ignore metrics events in the sync event listener
									// (metrics are for observability, not sync coordination)
								}
							}
						}
						Err(tokio::sync::broadcast::error::RecvError::Lagged(skipped)) => {
							// Rate-limit lag warnings to prevent spam
							let now = std::time::Instant::now();
							if now.duration_since(last_lag_warning) >= lag_warning_cooldown {
								error!(
									skipped = skipped,
									last_event = ?last_event_type,
									state_changes = state_change_count,
									shared_changes = shared_change_count,
									"CRITICAL: Sync event listener lagged! Data loss occurred. \
									This likely includes StateChange or SharedChange events. \
									Lost events may cause sync inconsistency - full backfill may be needed. \
									With 10k capacity, this indicates extreme system load or a bug."
								);

								last_lag_warning = now;
							} else {
								debug!(
									skipped = skipped,
									"Sync event listener lagged (warning suppressed)"
								);
							}
						}
						Err(tokio::sync::broadcast::error::RecvError::Closed) => {
							info!("Sync event bus closed, stopping event listener");
							break;
						}
					}
				}

				// Flush batch on timer (every 50ms)
				_ = batch_flush_interval.tick() => {
							if !state_change_batch.is_empty() {
								Self::flush_state_change_batch(
									library_id,
									&mut state_change_batch,
									&network,
									&state,
									&buffer,
									&retry_queue,
									&db,
									&config,
									&last_realtime_activity,
									&metrics,
								).await;
							}
						}
					}
			}

			// Flush any remaining batched state changes before stopping
			if !state_change_batch.is_empty() {
				info!(
					remaining = state_change_batch.len(),
					"Flushing remaining batched state changes before shutdown"
				);
				Self::flush_state_change_batch(
					library_id,
					&mut state_change_batch,
					&network,
					&state,
					&buffer,
					&retry_queue,
					&db,
					&config,
					&last_realtime_activity,
					&metrics,
				)
				.await;
			}

			info!("PeerSync sync event listener stopped");
		});
	}

	/// Start network event listener for connection tracking
	async fn start_network_event_listener(&self) {
		// Take the receiver from the mutex (if available)
		let mut receiver = self.network_events.lock().await.take();

		if receiver.is_none() {
			debug!("No network event receiver available - connection tracking disabled");
			return;
		}

		let db = self.db.clone();
		let is_running = self.is_running.clone();
		let library_id = self.library_id;
		let device_id = self.device_id;
		let network = self.network.clone();
		let peer_log = self.peer_log.clone();

		tokio::spawn(async move {
			info!("PeerSync network event listener started");

			let mut rx = receiver.unwrap();

			while is_running.load(Ordering::SeqCst) {
				match rx.recv().await {
					Ok(event) => {
						use crate::service::network::core::NetworkEvent;
						match event {
							NetworkEvent::ConnectionEstablished {
								device_id: peer_id,
								node_id,
							} => {
								info!(
									peer_id = %peer_id,
									node_id = %node_id,
									"Device connected - updating devices table and triggering watermark exchange"
								);

								// Update devices table
								if let Err(e) = Self::handle_peer_connected(peer_id, &db).await {
									warn!(
										peer_id = %peer_id,
										error = %e,
										"Failed to handle peer connected event"
									);
								}

								// CRITICAL FIX: Actually trigger watermark exchange on reconnection
								// This fixes the 20-minute idle bug where events die but no recovery happens
								if let Err(e) = Self::trigger_watermark_exchange(
									library_id, device_id, peer_id, &peer_log, &network,
								)
								.await
								{
									warn!(
										peer_id = %peer_id,
										error = %e,
										"Failed to trigger watermark exchange on reconnection"
									);
								} else {
									info!(
										peer_id = %peer_id,
										"Watermark exchange triggered on reconnection"
									);
								}
							}
							NetworkEvent::ConnectionLost {
								device_id: peer_id,
								node_id,
							} => {
								info!(
									peer_id = %peer_id,
									node_id = %node_id,
									"Device disconnected - updating devices table"
								);

								if let Err(e) = Self::handle_peer_disconnected(peer_id, &db).await {
									warn!(
										peer_id = %peer_id,
										error = %e,
										"Failed to handle peer disconnected event"
									);
								}
							}
							_ => {
								// Ignore other network events
							}
						}
					}
					Err(broadcast::error::RecvError::Lagged(skipped)) => {
						warn!(
							skipped = skipped,
							"PeerSync network event listener lagged, skipped {} events", skipped
						);
						continue;
					}
					Err(broadcast::error::RecvError::Closed) => {
						info!("Network event channel closed, stopping listener");
						break;
					}
				}
			}

			info!("PeerSync network event listener stopped");
		});
	}

	/// Handle peer connected event (static for spawned task)
	async fn handle_peer_connected(device_id: Uuid, db: &DatabaseConnection) -> Result<()> {
		use crate::infra::db::entities;
		use sea_orm::{ColumnTrait, EntityTrait, QueryFilter};

		// Update devices table: set is_online=true, last_seen_at=now
		let now = crate::timestamp::Timestamp::now();

		entities::device::Entity::update_many()
			.col_expr(
				entities::device::Column::IsOnline,
				sea_orm::sea_query::Expr::value(true),
			)
			.col_expr(
				entities::device::Column::LastSeenAt,
				sea_orm::sea_query::Expr::value(now),
			)
			.col_expr(
				entities::device::Column::UpdatedAt,
				sea_orm::sea_query::Expr::value(now),
			)
			.filter(entities::device::Column::Uuid.eq(device_id))
			.exec(db)
			.await?;

		info!(device_id = %device_id, "Device marked as online in devices table");

		// TODO: Trigger watermark exchange for reconnection sync (Priority 3)

		Ok(())
	}

	/// Handle peer disconnected event (static for spawned task)
	async fn handle_peer_disconnected(device_id: Uuid, db: &DatabaseConnection) -> Result<()> {
		use crate::infra::db::entities;
		use sea_orm::{ColumnTrait, EntityTrait, QueryFilter};

		// Update devices table: set is_online=false, last_seen_at=now
		let now = crate::timestamp::Timestamp::now();

		entities::device::Entity::update_many()
			.col_expr(
				entities::device::Column::IsOnline,
				sea_orm::sea_query::Expr::value(false),
			)
			.col_expr(
				entities::device::Column::LastSeenAt,
				sea_orm::sea_query::Expr::value(now),
			)
			.col_expr(
				entities::device::Column::UpdatedAt,
				sea_orm::sea_query::Expr::value(now),
			)
			.filter(entities::device::Column::Uuid.eq(device_id))
			.exec(db)
			.await?;

		info!(device_id = %device_id, "Device marked as offline in devices table");

		Ok(())
	}

	/// Trigger watermark exchange with peer (static for spawned task)
	async fn trigger_watermark_exchange(
		library_id: Uuid,
		device_id: Uuid,
		peer_id: Uuid,
		peer_log: &Arc<crate::infra::sync::PeerLog>,
		network: &Arc<dyn NetworkTransport>,
	) -> Result<()> {
		info!(
			peer = %peer_id,
			device = %device_id,
			"Triggering watermark exchange with peer"
		);

		// Query our watermarks from sync.db
		let (my_state_watermark, my_shared_watermark) =
			Self::query_device_watermarks(device_id, peer_log).await;

		debug!(
			peer = %peer_id,
			my_state_watermark = ?my_state_watermark,
			my_shared_watermark = ?my_shared_watermark,
			"Sending watermark exchange request"
		);

		// Send request to peer
		let request = SyncMessage::WatermarkExchangeRequest {
			library_id,
			device_id,
			my_state_watermark,
			my_shared_watermark,
		};

		network
			.send_sync_message(peer_id, request)
			.await
			.map_err(|e| anyhow::anyhow!("Failed to send watermark exchange request: {}", e))?;

		info!(
			peer = %peer_id,
			"Watermark exchange request sent, waiting for response"
		);

		Ok(())
	}

	/// Flush accumulated state changes as a batch
	async fn flush_state_change_batch(
		library_id: Uuid,
		batch: &mut Vec<serde_json::Value>,
		network: &Arc<dyn NetworkTransport>,
		state: &Arc<RwLock<DeviceSyncState>>,
		buffer: &Arc<BufferQueue>,
		retry_queue: &Arc<RetryQueue>,
		db: &Arc<sea_orm::DatabaseConnection>,
		config: &Arc<crate::infra::sync::SyncConfig>,
		last_realtime_activity: &Arc<RwLock<Option<crate::timestamp::Timestamp>>>,
		metrics: &Arc<super::metrics::SyncMetricsCollector>,
	) {
		if batch.is_empty() {
			return;
		}

		let batch_size = batch.len();
		info!(
			batch_size = batch_size,
			"Flushing batched state changes (real-time batching optimization)"
		);

		// Group changes by (model_type, device_id) for batched sending
		use crate::service::network::protocol::sync::messages::StateRecord;
		use std::collections::HashMap;

		let mut grouped: HashMap<(String, Uuid), Vec<StateRecord>> = HashMap::new();

		for change_data in batch.drain(..) {
			// Parse the change data
			let model_type = match change_data.get("model_type").and_then(|v| v.as_str()) {
				Some(mt) => mt.to_string(),
				None => {
					warn!("Skipping change with missing model_type");
					continue;
				}
			};

			let device_id = match change_data
				.get("device_id")
				.and_then(|v| v.as_str())
				.and_then(|s| Uuid::parse_str(s).ok())
			{
				Some(id) => id,
				None => {
					warn!(model_type = %model_type, "Skipping change with missing/invalid device_id");
					continue;
				}
			};

			let record_uuid = match change_data
				.get("record_uuid")
				.and_then(|v| v.as_str())
				.and_then(|s| Uuid::parse_str(s).ok())
			{
				Some(uuid) => uuid,
				None => {
					warn!(model_type = %model_type, "Skipping change with missing/invalid record_uuid");
					continue;
				}
			};

			let data = match change_data.get("data") {
				Some(d) => d.clone(),
				None => {
					warn!(model_type = %model_type, record_uuid = %record_uuid, "Skipping change with missing data");
					continue;
				}
			};

			let timestamp = change_data
				.get("timestamp")
				.and_then(|v| v.as_str())
				.and_then(|s| crate::timestamp::Timestamp::parse_from_rfc3339(s).ok())
				.unwrap_or_else(crate::timestamp::Timestamp::now);

			// Add to grouped batch
			grouped
				.entry((model_type.clone(), device_id))
				.or_insert_with(Vec::new)
				.push(StateRecord {
					uuid: record_uuid,
					data,
					timestamp,
				});
		}

		// Send batched messages for each (model_type, device_id) group
		for ((model_type, device_id), records) in grouped {
			let record_count = records.len();

			debug!(
				model_type = %model_type,
				device_id = %device_id,
				record_count = record_count,
				"Sending StateBatch message"
			);

			let message = SyncMessage::StateBatch {
				library_id,
				model_type: model_type.clone(),
				device_id,
				records,
			};

			// Get connected partners
			let connected_partners = match network.get_connected_sync_partners(library_id, db).await
			{
				Ok(partners) => partners,
				Err(e) => {
					warn!(error = %e, "Failed to get connected partners for batch");
					continue;
				}
			};

			if connected_partners.is_empty() {
				debug!("No connected sync partners, queuing batch for retry");

				// Get all library devices for queueing
				let library_devices = match Self::get_library_devices_static(db).await {
					Ok(devices) => devices,
					Err(e) => {
						warn!(error = %e, "Failed to get library devices for retry queue");
						continue;
					}
				};

				// Queue for all devices except self
				for target_device_id in library_devices {
					if target_device_id != device_id {
						retry_queue.enqueue(target_device_id, message.clone()).await;
					}
				}

				continue;
			}

			// Broadcast batch to all partners in parallel
			let connected_partners = Self::queue_for_unreachable(
				network.as_ref(),
				connected_partners,
				&message,
				&retry_queue,
			)
			.await;
			if connected_partners.is_empty() {
				continue;
			}

			use futures::future::join_all;

			let timeout_secs = config.network.message_timeout_secs;
			let send_futures: Vec<_> = connected_partners
				.iter()
				.map(|&partner| {
					let network = network.clone();
					let msg = message.clone();
					async move {
						match tokio::time::timeout(
							std::time::Duration::from_secs(timeout_secs),
							network.send_sync_message(partner, msg),
						)
						.await
						{
							Ok(Ok(())) => (partner, Ok(())),
							Ok(Err(e)) => (partner, Err(e)),
							Err(_) => (
								partner,
								Err(anyhow::anyhow!("Send timeout after {}s", timeout_secs)),
							),
						}
					}
				})
				.collect();

			let results = join_all(send_futures).await;

			// Process results
			let mut success_count = 0;
			let mut error_count = 0;

			for (partner_uuid, result) in results {
				match result {
					Ok(()) => {
						success_count += 1;
						debug!(partner = %partner_uuid, "StateBatch sent successfully");
					}
					Err(e) => {
						error_count += 1;
						warn!(
							partner = %partner_uuid,
							error = %e,
							"Failed to send StateBatch to partner, enqueuing for retry"
						);
						retry_queue.enqueue(partner_uuid, message.clone()).await;
					}
				}
			}

			// Record metrics
			if success_count > 0 {
				metrics.record_broadcast(true, None);
			}
			if error_count > 0 {
				for _ in 0..error_count {
					metrics.record_failed_broadcast();
				}
			}

			debug!(
				model_type = %model_type,
				record_count = record_count,
				success_count = success_count,
				error_count = error_count,
				"StateBatch broadcast complete"
			);
		}

		// Update real-time activity timestamp
		*last_realtime_activity.write().await = Some(crate::timestamp::Timestamp::now());

		info!(
			batch_size = batch_size,
			"Batched state changes flushed successfully"
		);
	}

	/// Handle state change event from TransactionManager (static version for spawned task)
	async fn handle_state_change_event_static(
		library_id: Uuid,
		data: serde_json::Value,
		network: &Arc<dyn NetworkTransport>,
		state: &Arc<RwLock<DeviceSyncState>>,
		buffer: &Arc<BufferQueue>,
		retry_queue: &Arc<RetryQueue>,
		db: &Arc<sea_orm::DatabaseConnection>,
		config: &Arc<crate::infra::sync::SyncConfig>,
		last_realtime_activity: &Arc<RwLock<Option<crate::timestamp::Timestamp>>>,
		metrics: &Arc<super::metrics::SyncMetricsCollector>,
	) -> Result<()> {
		let model_type: String = data
			.get("model_type")
			.and_then(|v| v.as_str())
			.ok_or_else(|| anyhow::anyhow!("Missing model_type in state_change event"))?
			.to_string();

		let record_uuid: Uuid = data
			.get("record_uuid")
			.and_then(|v| v.as_str())
			.and_then(|s| Uuid::parse_str(s).ok())
			.ok_or_else(|| anyhow::anyhow!("Missing or invalid record_uuid"))?;

		let device_id: Uuid = data
			.get("device_id")
			.and_then(|v| v.as_str())
			.and_then(|s| Uuid::parse_str(s).ok())
			.ok_or_else(|| anyhow::anyhow!("Missing or invalid device_id"))?;

		let data_value = data
			.get("data")
			.ok_or_else(|| anyhow::anyhow!("Missing data in state_change event"))?
			.clone();

		let timestamp = data
			.get("timestamp")
			.and_then(|v| v.as_str())
			.and_then(|s| crate::timestamp::Timestamp::parse_from_rfc3339(s).ok())
			.unwrap_or_else(crate::timestamp::Timestamp::now);

		let change = StateChangeMessage {
			model_type,
			record_uuid,
			device_id,
			data: data_value,
			timestamp,
		};

		debug!(
			model_type = %change.model_type,
			record_uuid = %change.record_uuid,
			device_id = %device_id,
			"Broadcasting state change from event (our own change)"
		);

		// CRITICAL: Never buffer our OWN state changes
		// This function handles local events (from our transaction manager), not incoming network messages
		// Buffering our own changes causes data loss when we're serving backfill requests
		// Only incoming changes from peers should be buffered during our backfill

		// Create sync message
		let message = SyncMessage::StateChange {
			library_id,
			model_type: change.model_type.clone(),
			record_uuid: change.record_uuid,
			device_id: change.device_id,
			data: change.data.clone(),
			timestamp: crate::timestamp::Timestamp::now(),
		};

		// Get all connected sync partners (library-scoped)
		debug!("About to call network.get_connected_sync_partners() on handle_state_change_event_static");
		let connected_partners = network
			.get_connected_sync_partners(library_id, db)
			.await
			.map_err(|e| {
				warn!(error = %e, "Failed to get connected partners");
				e
			})?;

		debug!(
			count = connected_partners.len(),
			partners = ?connected_partners,
			"[Static Handler] Got connected sync partners from transport"
		);

		if connected_partners.is_empty() {
			debug!(
				"[Static Handler] No connected sync partners to broadcast to, queuing for retry"
			);

			// Get all library devices for queueing
			let library_devices = Self::get_library_devices_static(db).await?;

			// Queue for all devices except self
			for device_id in library_devices {
				if device_id != change.device_id {
					retry_queue.enqueue(device_id, message.clone()).await;
				}
			}

			return Ok(());
		}

		debug!(
			model_type = %change.model_type,
			record_uuid = %change.record_uuid,
			partner_count = connected_partners.len(),
			"Broadcasting state change to sync partners"
		);

		// Track start time for latency metrics
		let start_time = std::time::Instant::now();

		// Broadcast to all partners in parallel
		let connected_partners = Self::queue_for_unreachable(
			network.as_ref(),
			connected_partners,
			&message,
			&retry_queue,
		)
		.await;
		if connected_partners.is_empty() {
			return Ok(());
		}

		use futures::future::join_all;

		let timeout_secs = config.network.message_timeout_secs;
		let send_futures: Vec<_> = connected_partners
			.iter()
			.map(|&partner| {
				let network = network.clone();
				let msg = message.clone();
				async move {
					match tokio::time::timeout(
						std::time::Duration::from_secs(timeout_secs),
						network.send_sync_message(partner, msg),
					)
					.await
					{
						Ok(Ok(())) => (partner, Ok(())),
						Ok(Err(e)) => (partner, Err(e)),
						Err(_) => (
							partner,
							Err(anyhow::anyhow!("Send timeout after {}s", timeout_secs)),
						),
					}
				}
			})
			.collect();

		let results = join_all(send_futures).await;

		// Process results
		let mut success_count = 0;
		let mut error_count = 0;

		for (partner_uuid, result) in results {
			match result {
				Ok(()) => {
					success_count += 1;
					debug!(partner = %partner_uuid, "State change sent successfully");
				}
				Err(e) => {
					error_count += 1;
					warn!(
						partner = %partner_uuid,
						error = %e,
						"Failed to send state change to partner, enqueuing for retry"
					);
					// Enqueue for retry
					retry_queue.enqueue(partner_uuid, message.clone()).await;
				}
			}
		}

		// Mark real-time activity if any broadcasts succeeded (lock mechanism)
		if success_count > 0 {
			*last_realtime_activity.write().await = Some(crate::timestamp::Timestamp::now());
		}

		// Record metrics
		metrics.record_broadcast(true, None);
		if error_count > 0 {
			for _ in 0..error_count {
				metrics.record_failed_broadcast();
			}
		}

		// Record latency
		let latency_ms = start_time.elapsed().as_millis() as u64;
		metrics.record_broadcast_latency(latency_ms);

		info!(
			model_type = %change.model_type,
			success = success_count,
			errors = error_count,
			"State change broadcast complete"
		);

		Ok(())
	}

	// Batch event handlers removed - peers discover bulk changes via backfill instead of real-time events
	// This prevents event bus flooding during large indexing operations (100k+ files)

	/// Handle shared change event from TransactionManager (static version for spawned task)
	async fn handle_shared_change_event_static(
		library_id: Uuid,
		data: serde_json::Value,
		network: &Arc<dyn NetworkTransport>,
		retry_queue: &Arc<RetryQueue>,
		db: &Arc<sea_orm::DatabaseConnection>,
		config: &Arc<crate::infra::sync::SyncConfig>,
		metrics: &Arc<super::metrics::SyncMetricsCollector>,
		peer_log: &PeerLog,
	) -> Result<()> {
		let entry: SharedChangeEntry = serde_json::from_value(
			data.get("entry")
				.ok_or_else(|| anyhow::anyhow!("Missing entry in shared_change event"))?
				.clone(),
		)
		.map_err(|e| anyhow::anyhow!("Failed to parse SharedChangeEntry: {}", e))?;

		debug!(
			hlc = %entry.hlc,
			model_type = %entry.model_type,
			"Broadcasting shared change from event"
		);

		// Never buffer our OWN shared changes, as with state changes: draining the buffer
		// applies them as if they came from a peer, our log already has them, so they were
		// dropped as duplicates and never broadcast. Peers only got them by pulling our log on
		// their next catch-up, a minute or more later, and catch-up runs often, since one
		// offline peer keeps it retrying.

		// Broadcast to peers (entry is already in peer_log via TransactionManager)
		let message = SyncMessage::SharedChange {
			library_id,
			position: peer_log.position_of(entry.hlc).await?,
			entry: entry.clone(),
		};

		// Get all connected sync partners (library-scoped)
		let connected_partners = network
			.get_connected_sync_partners(library_id, db)
			.await
			.map_err(|e| {
				warn!(error = %e, "Failed to get connected partners");
				e
			})?;

		if connected_partners.is_empty() {
			debug!("No connected sync partners to broadcast to, queuing for retry");

			// Get all library devices for queueing
			let library_devices = Self::get_library_devices_static(db).await?;

			// Queue for all devices except self
			for device_id in library_devices {
				if device_id != entry.hlc.device_id {
					retry_queue.enqueue(device_id, message.clone()).await;
				}
			}

			return Ok(());
		}

		debug!(
			hlc = %entry.hlc,
			model_type = %entry.model_type,
			partner_count = connected_partners.len(),
			"Broadcasting shared change to sync partners"
		);

		// Track start time for latency metrics
		let start_time = std::time::Instant::now();

		// Broadcast to all partners in parallel
		let connected_partners = Self::queue_for_unreachable(
			network.as_ref(),
			connected_partners,
			&message,
			&retry_queue,
		)
		.await;
		if connected_partners.is_empty() {
			return Ok(());
		}

		use futures::future::join_all;

		let timeout_secs = config.network.message_timeout_secs;
		let send_futures: Vec<_> = connected_partners
			.iter()
			.map(|&partner| {
				let network = network.clone();
				let msg = message.clone();
				async move {
					match tokio::time::timeout(
						std::time::Duration::from_secs(timeout_secs),
						network.send_sync_message(partner, msg),
					)
					.await
					{
						Ok(Ok(())) => (partner, Ok(())),
						Ok(Err(e)) => (partner, Err(e)),
						Err(_) => (
							partner,
							Err(anyhow::anyhow!("Send timeout after {}s", timeout_secs)),
						),
					}
				}
			})
			.collect();

		let results = join_all(send_futures).await;

		// Process results
		let mut success_count = 0;
		let mut error_count = 0;

		for (partner_uuid, result) in results {
			match result {
				Ok(()) => {
					success_count += 1;
					debug!(partner = %partner_uuid, "Shared change sent successfully");
				}
				Err(e) => {
					error_count += 1;
					warn!(
						partner = %partner_uuid,
						error = %e,
						"Failed to send shared change to partner, enqueuing for retry"
					);
					// Enqueue for retry
					retry_queue.enqueue(partner_uuid, message.clone()).await;
				}
			}
		}

		// Record metrics
		metrics.record_broadcast(false, None);
		if error_count > 0 {
			for _ in 0..error_count {
				metrics.record_failed_broadcast();
			}
		}

		// Record latency
		let latency_ms = start_time.elapsed().as_millis() as u64;
		metrics.record_broadcast_latency(latency_ms);

		info!(
			hlc = %entry.hlc,
			model_type = %entry.model_type,
			success = success_count,
			errors = error_count,
			"Shared change broadcast complete"
		);

		Ok(())
	}

	/// Stop the sync service
	pub async fn stop(&self) -> Result<()> {
		if !self.is_running.load(Ordering::SeqCst) {
			return Ok(());
		}

		info!(
			library_id = %self.library_id,
			"Stopping peer sync service"
		);

		self.is_running.store(false, Ordering::SeqCst);

		Ok(())
	}

	/// Get current sync state
	pub async fn state(&self) -> DeviceSyncState {
		*self.state.read().await
	}

	/// Broadcast state change (device-owned data)
	pub async fn broadcast_state_change(&self, change: StateChangeMessage) -> Result<()> {
		let state = self.state().await;

		if state.should_buffer() {
			// Still backfilling, buffer our own changes for later broadcast
			debug!("Buffering own state change during backfill");
			self.buffer
				.push(super::state::BufferedUpdate::StateChange(change))
				.await;
			return Ok(());
		}

		// Create sync message
		let message = SyncMessage::StateChange {
			library_id: self.library_id,
			model_type: change.model_type.clone(),
			record_uuid: change.record_uuid,
			device_id: change.device_id,
			data: change.data.clone(),
			timestamp: crate::timestamp::Timestamp::now(),
		};

		// Get all connected sync partners
		let connected_partners = self
			.network
			.get_connected_sync_partners(self.library_id, &self.db)
			.await
			.map_err(|e| {
				warn!(error = %e, "Failed to get connected partners");
				e
			})?;

		if connected_partners.is_empty() {
			debug!("No connected sync partners to broadcast to, queuing for retry");

			// Get all library devices for queueing
			let library_devices = self.get_library_devices().await?;

			// Queue for all devices except self
			for device_id in library_devices {
				if device_id != self.device_id {
					self.retry_queue.enqueue(device_id, message.clone()).await;
				}
			}

			return Ok(());
		}

		debug!(
			model_type = %change.model_type,
			record_uuid = %change.record_uuid,
			partner_count = connected_partners.len(),
			"Broadcasting state change to sync partners"
		);

		// Record start time for latency tracking
		let start_time = std::time::Instant::now();

		// Broadcast to all partners in parallel using futures::join_all
		let connected_partners = Self::queue_for_unreachable(
			self.network.as_ref(),
			connected_partners,
			&message,
			&self.retry_queue,
		)
		.await;
		if connected_partners.is_empty() {
			return Ok(());
		}

		use futures::future::join_all;

		let send_futures: Vec<_> = connected_partners
			.iter()
			.map(|&partner| {
				let network = self.network.clone();
				let msg = message.clone();
				async move {
					// Add timeout to prevent hanging indefinitely
					match tokio::time::timeout(
						std::time::Duration::from_secs(30),
						network.send_sync_message(partner, msg),
					)
					.await
					{
						Ok(Ok(())) => (partner, Ok(())),
						Ok(Err(e)) => (partner, Err(e)),
						Err(_) => (partner, Err(anyhow::anyhow!("Send timeout after 30s"))),
					}
				}
			})
			.collect();

		let results = join_all(send_futures).await;

		// Process results
		let mut success_count = 0;
		let mut error_count = 0;

		for (partner_uuid, result) in results {
			match result {
				Ok(()) => {
					success_count += 1;
					debug!(partner = %partner_uuid, "State change sent successfully");
				}
				Err(e) => {
					error_count += 1;
					warn!(
						partner = %partner_uuid,
						error = %e,
						"Failed to send state change to partner, enqueuing for retry"
					);
					// Enqueue for retry
					self.retry_queue
						.enqueue(partner_uuid, message.clone())
						.await;
				}
			}
		}

		// Record metrics
		self.metrics.record_broadcast(true, None);
		if error_count > 0 {
			for _ in 0..error_count {
				self.metrics.record_failed_broadcast();
			}
		}

		// Record latency
		let latency_ms = start_time.elapsed().as_millis() as u64;
		self.metrics.record_broadcast_latency(latency_ms);

		info!(
			model_type = %change.model_type,
			success = success_count,
			errors = error_count,
			"State change broadcast complete"
		);

		Ok(())
	}

	/// Broadcast shared change (log-based with HLC)
	pub async fn broadcast_shared_change(
		&self,
		model_type: String,
		record_uuid: Uuid,
		change_type: crate::infra::sync::ChangeType,
		data: serde_json::Value,
	) -> Result<()> {
		// Write to our peer log, which gives the change its clock
		let entries = {
			let clock = self.hlc_generator.lock().await;
			self.peer_log
				.append_local(
					&clock,
					&model_type,
					change_type,
					vec![(record_uuid, data)],
					None,
				)
				.await
				.map_err(|e| anyhow::anyhow!("Failed to append to peer log: {}", e))?
		};
		let Some(entry) = entries.into_iter().next() else {
			return Ok(());
		};
		let hlc = entry.hlc;

		// Broadcast right away, even during backfill: a buffered own change was dropped as a
		// duplicate when the buffer drained (see handle_shared_change_event_static).

		// Create sync message
		let message = SyncMessage::SharedChange {
			library_id: self.library_id,
			position: self.peer_log.position_of(hlc).await?,
			entry,
		};

		// Get all connected sync partners
		let connected_partners = self
			.network
			.get_connected_sync_partners(self.library_id, &self.db)
			.await
			.map_err(|e| {
				warn!(error = %e, "Failed to get connected partners");
				e
			})?;

		if connected_partners.is_empty() {
			debug!("No connected sync partners to broadcast to, queuing for retry");

			// Get all library devices for queueing
			let library_devices = self.get_library_devices().await?;

			// Queue for all devices except self
			for device_id in library_devices {
				if device_id != self.device_id {
					self.retry_queue.enqueue(device_id, message.clone()).await;
				}
			}

			return Ok(());
		}

		debug!(
			hlc = %hlc,
			model_type = %model_type,
			record_uuid = %record_uuid,
			partner_count = connected_partners.len(),
			"Broadcasting shared change to sync partners"
		);

		// Record start time for latency tracking
		let start_time = std::time::Instant::now();

		// Broadcast to all partners in parallel using futures::join_all
		let connected_partners = Self::queue_for_unreachable(
			self.network.as_ref(),
			connected_partners,
			&message,
			&self.retry_queue,
		)
		.await;
		if connected_partners.is_empty() {
			return Ok(());
		}

		use futures::future::join_all;

		let send_futures: Vec<_> = connected_partners
			.iter()
			.map(|&partner| {
				let network = self.network.clone();
				let msg = message.clone();
				async move {
					// Add timeout to prevent hanging indefinitely
					match tokio::time::timeout(
						std::time::Duration::from_secs(30),
						network.send_sync_message(partner, msg),
					)
					.await
					{
						Ok(Ok(())) => (partner, Ok(())),
						Ok(Err(e)) => (partner, Err(e)),
						Err(_) => (partner, Err(anyhow::anyhow!("Send timeout after 30s"))),
					}
				}
			})
			.collect();

		let results = join_all(send_futures).await;

		// Process results
		let mut success_count = 0;
		let mut error_count = 0;

		for (partner_uuid, result) in results {
			match result {
				Ok(()) => {
					success_count += 1;
					debug!(partner = %partner_uuid, "Shared change sent successfully");
				}
				Err(e) => {
					error_count += 1;
					warn!(
						partner = %partner_uuid,
						error = %e,
						"Failed to send shared change to partner, enqueuing for retry"
					);
					// Enqueue for retry
					self.retry_queue
						.enqueue(partner_uuid, message.clone())
						.await;
				}
			}
		}

		// Record metrics
		self.metrics.record_broadcast(false, None);
		if error_count > 0 {
			for _ in 0..error_count {
				self.metrics.record_failed_broadcast();
			}
		}

		// Record latency
		let latency_ms = start_time.elapsed().as_millis() as u64;
		self.metrics.record_broadcast_latency(latency_ms);

		info!(
			hlc = %hlc,
			model_type = %model_type,
			success = success_count,
			errors = error_count,
			"Shared change broadcast complete"
		);

		Ok(())
	}

	/// Handle received state change
	pub async fn on_state_change_received(&self, change: StateChangeMessage) -> Result<()> {
		// Record metrics
		self.metrics.record_changes_received(1);

		let state = self.state().await;

		if state.should_buffer() {
			// Buffer during backfill/catch-up
			self.buffer
				.push(super::state::BufferedUpdate::StateChange(change))
				.await;
			// debug!("Buffered state change during backfill");
			return Ok(());
		}

		// Apply immediately
		self.apply_state_change(change).await
	}

	/// Handle received shared change
	///
	/// Ok means that the change is on the disk of this device, applied or waiting, so that
	/// it counts as received.
	pub async fn on_shared_change_received(&self, entry: SharedChangeEntry) -> Result<()> {
		// Record metrics
		self.metrics.record_changes_received(1);

		// Update causality
		self.hlc_generator.lock().await.update(entry.hlc);

		let state = self.state().await;

		if state.should_buffer() && registry::is_shared(&entry.model_type).await {
			// Buffer during backfill/catch-up. The buffer is lost with the daemon, the log
			// is not.
			self.peer_log.append_pending(&entry).await?;
			let hlc = entry.hlc;
			self.buffer
				.push(super::state::BufferedUpdate::SharedChange(entry))
				.await;
			debug!(
				hlc = %hlc,
				"Buffered shared change during backfill"
			);
			return Ok(());
		}

		// Apply immediately
		self.apply_shared_change(entry).await
	}

	/// Notes the place of a change that `peer` sent as it happened, after it was received.
	///
	/// The next catch-up with the peer then does not fetch it again.
	pub async fn on_live_position(&self, peer: Uuid, position: LogPosition) -> Result<()> {
		Ok(self.peer_log.advance_cursor(peer, position).await?)
	}

	/// Apply state change to database (internal version without retry trigger to prevent recursion)
	async fn apply_state_change_without_retry(&self, change: StateChangeMessage) -> Result<()> {
		// Use the registry to route to the appropriate apply function
		crate::infra::sync::apply_state(
			&change.model_type,
			change.record_uuid,
			change.data.clone(),
			self.db.clone(),
		)
		.await?;

		// Record metrics
		self.metrics.record_changes_applied(1);
		self.metrics
			.record_entries_synced(&change.model_type, 1)
			.await;

		// Update PER-RESOURCE watermark (only for changes from other devices)
		if change.device_id != self.device_id {
			self.update_resource_watermark(change.device_id, &change.model_type, change.timestamp)
				.await?;
		}

		info!(
			model_type = %change.model_type,
			record_uuid = %change.record_uuid,
			"State change applied successfully"
		);

		Ok(())
	}

	/// Apply state change to database
	///
	/// This is the core method for applying device-owned state changes.
	/// It handles FK resolution, watermark updates, and dependency resolution.
	/// Made public for backfill dependency resolution.
	pub async fn apply_state_change(&self, change: StateChangeMessage) -> Result<()> {
		// Record start time for latency tracking
		let start_time = std::time::Instant::now();

		debug!(
			model_type = %change.model_type,
			record_uuid = %change.record_uuid,
			device_id = %change.device_id,
			"Applying state change"
		);

		// Use the registry to route to the appropriate apply function
		if let Err(e) = crate::infra::sync::apply_state(
			&change.model_type,
			change.record_uuid,
			change.data.clone(),
			self.db.clone(),
		)
		.await
		{
			let error_str = e.to_string();

			// Check if this is a sync dependency error (FK reference missing)
			if error_str.contains("Sync dependency missing") {
				// Extract the missing UUID from the error message
				if let Some(missing_uuid) =
					super::dependency::extract_missing_dependency_uuid(&error_str)
				{
					debug!(
						model_type = %change.model_type,
						record_uuid = %change.record_uuid,
						missing_uuid = %missing_uuid,
						"Sync dependency missing, tracking for event-driven retry"
					);

					// Track this dependency for event-driven retry
					self.dependency_tracker
						.add_dependency(
							missing_uuid,
							super::state::BufferedUpdate::StateChange(change),
						)
						.await;

					return Ok(()); // Tracked, will retry when dependency arrives
				} else {
					// Couldn't extract UUID - fall back to buffer
					warn!(
						model_type = %change.model_type,
						record_uuid = %change.record_uuid,
						"Sync dependency missing but couldn't extract UUID, buffering: {}",
						error_str
					);

					self.buffer
						.push(super::state::BufferedUpdate::StateChange(change))
						.await;

					return Ok(());
				}
			}

			// Other errors - record metrics and propagate
			let metrics = self.metrics.clone();
			let model_type = change.model_type.clone();
			let error_msg = format!("Failed to apply state change: {}", e);
			tokio::spawn(async move {
				let _ = metrics
					.record_error(
						super::metrics::ErrorEvent::new("apply".to_string(), error_msg)
							.with_model_type(model_type),
					)
					.await;
			});

			return Err(anyhow::anyhow!("Failed to apply state change: {}", e));
		}

		// Record metrics
		self.metrics.record_changes_applied(1);
		self.metrics
			.record_entries_synced(&change.model_type, 1)
			.await;

		// Record latency
		let latency_ms = start_time.elapsed().as_millis() as u64;
		self.metrics.record_apply_latency(latency_ms);

		// Update PER-RESOURCE watermark (only for changes from other devices)
		if change.device_id != self.device_id {
			self.update_resource_watermark(
				change.device_id,
				&change.model_type, // Resource type (location, entry, volume, etc.)
				change.timestamp,
			)
			.await?;
		}

		info!(
			model_type = %change.model_type,
			record_uuid = %change.record_uuid,
			"State change applied successfully"
		);

		// Event-driven dependency resolution: check if any updates were waiting for THIS UUID
		self.resolve_waiting(change.record_uuid).await;

		if crate::infra::sync::is_deletion_state(&change.data) {
			self.report_deleted(&change.model_type, &[change.record_uuid]);
		}
		// Emit resource event for UI reactivity using ResourceManager
		// This ensures proper resource format (Location, etc.) instead of raw DB model
		else if let Some(uuid_value) = change.data.get("uuid") {
			if let Some(uuid_str) = uuid_value.as_str() {
				if let Ok(uuid) = Uuid::parse_str(uuid_str) {
					let resource_manager = crate::domain::ResourceManager::new(
						self.db.clone(),
						self.event_bus.clone(),
					);

					if let Err(e) = resource_manager
						.emit_resource_events(&change.model_type, vec![uuid])
						.await
					{
						warn!(
							model_type = %change.model_type,
							uuid = %uuid,
							error = %e,
							"Failed to emit resource event after state change"
						);
					}
				} else {
					warn!(
						model_type = %change.model_type,
						uuid_str = %uuid_str,
						"Failed to parse UUID from state change"
					);
				}
			}
		} else {
			warn!(
				model_type = %change.model_type,
				"No UUID found in state change data, skipping resource event"
			);
		}

		Ok(())
	}

	/// Applies the updates that waited for the record `uuid`, and only those.
	///
	/// Works for both cross-type (entry → content_identity) and same-type dependencies.
	/// Boxed, because applying one of them can resolve the next.
	pub(super) fn resolve_waiting(&self, uuid: Uuid) -> futures::future::BoxFuture<'_, ()> {
		Box::pin(async move {
			for update in self.dependency_tracker.resolve(uuid).await {
				let (record_uuid, result) = match update {
					super::state::BufferedUpdate::StateChange(change) => {
						(change.record_uuid, self.apply_state_change(change).await)
					}
					super::state::BufferedUpdate::SharedChange(entry) => {
						(entry.record_uuid, self.apply_shared_change(entry).await)
					}
				};
				if let Err(e) = result {
					warn!(
						error = %e,
						record_uuid = %record_uuid,
						resolved_uuid = %uuid,
						"Failed to apply dependent change after resolving dependency"
					);
				}
			}
		})
	}

	/// Whether `entry` changes the record it is about: last write wins, except for a model
	/// that joins versions itself.
	async fn is_news(&self, entry: &SharedChangeEntry) -> Result<bool> {
		if registry::joins_versions(&entry.model_type).await {
			return Ok(true);
		}
		let applied = self
			.peer_log
			.get_latest_hlc_for_record(entry.record_uuid)
			.await?;
		Ok(applied.is_none_or(|applied| entry.hlc > applied))
	}

	/// Apply shared change to database with conflict resolution
	///
	/// A change that cannot be applied now stays in the log and is tried again, so it does
	/// not hold up the changes after it. An error means that not even the log took it.
	pub(super) async fn apply_shared_change(&self, entry: SharedChangeEntry) -> Result<()> {
		self.apply_shared_change_or_wait(entry, false).await
	}

	/// With `track`, a change that already waits in the log is also registered for the
	/// record it misses, which only the memory of the daemon knows.
	async fn apply_shared_change_or_wait(
		&self,
		entry: SharedChangeEntry,
		track: bool,
	) -> Result<()> {
		// Record start time for latency tracking
		let start_time = std::time::Instant::now();

		debug!(
			hlc = %entry.hlc,
			model_type = %entry.model_type,
			record_uuid = %entry.record_uuid,
			"Applying shared change"
		);

		if !registry::is_shared(&entry.model_type).await {
			if self.peer_log.keep_unknown(&entry).await? {
				debug!(model_type = %entry.model_type, hlc = %entry.hlc, "Kept a change of an unknown model for a later version");
			} else {
				debug!(model_type = %entry.model_type, hlc = %entry.hlc, "No room for a change of an unknown model, a later version will fetch its state");
			}
			return Ok(());
		}

		// HLC conflict resolution: check if we already have a more recent change for this record
		if !self.is_news(&entry).await? {
			debug!(
				incoming_hlc = %entry.hlc,
				record_uuid = %entry.record_uuid,
				"Ignoring incoming change with older or equal HLC"
			);
			self.peer_log.settle(entry.hlc).await?;
			self.resolve_waiting(entry.record_uuid).await;
			return Ok(());
		}

		if let Err(error) = self.apply_to_model(entry.clone()).await {
			return self.wait_in_log(entry, error, track).await;
		}

		// Record this change in our peer log (track what we've applied). A row of a full
		// state can come without a clock, and then there is nothing to record.
		if entry.hlc != HLC::ZERO {
			self.peer_log
				.append(entry.clone())
				.await
				.map_err(|e| anyhow::anyhow!("Failed to append to peer log: {}", e))?;
			self.hlc_generator.lock().await.update(entry.hlc);
		}

		// Record metrics
		self.metrics.record_changes_applied(1);
		self.metrics
			.record_entries_synced(&entry.model_type, 1)
			.await;

		// Event-driven dependency resolution: check if any updates were waiting for THIS UUID
		self.resolve_waiting(entry.record_uuid).await;

		// Record latency
		let latency_ms = start_time.elapsed().as_millis() as u64;
		self.metrics.record_apply_latency(latency_ms);

		info!(
			hlc = %entry.hlc,
			model_type = %entry.model_type,
			record_uuid = %entry.record_uuid,
			"Shared change applied successfully"
		);

		// Emit resource event for UI reactivity using ResourceManager
		// This ensures proper resource format (Location, etc.) instead of raw DB model
		match entry.change_type {
			ChangeType::Delete => {
				self.event_bus.emit(Event::ResourceDeleted {
					resource_type: entry.model_type,
					resource_id: entry.record_uuid,
				});
			}
			ChangeType::Insert | ChangeType::Update => {
				// Use ResourceManager to fetch and emit properly formatted resource
				let resource_manager =
					crate::domain::ResourceManager::new(self.db.clone(), self.event_bus.clone());

				if let Err(e) = resource_manager
					.emit_resource_events(&entry.model_type, vec![entry.record_uuid])
					.await
				{
					warn!(
						model_type = %entry.model_type,
						uuid = %entry.record_uuid,
						error = %e,
						"Failed to emit resource event after shared change"
					);
				}
			}
		}

		Ok(())
	}

	/// Keeps a change that could not be applied in the log until it can.
	async fn wait_in_log(
		&self,
		entry: SharedChangeEntry,
		error: ApplyError,
		track: bool,
	) -> Result<()> {
		// Without a clock it cannot be logged. The next full state has it again.
		let new = entry.hlc == HLC::ZERO || self.peer_log.append_pending(&entry).await?;
		let error = error.to_string();
		let missing = super::dependency::extract_missing_dependency_uuid(&error);
		if error.contains("Sync dependency missing") || error.contains("FOREIGN KEY constraint") {
			debug!(
				record_uuid = %entry.record_uuid,
				model_type = %entry.model_type,
				missing_uuid = ?missing,
				%error,
				"Shared change waits for a record that is not here yet"
			);
			if let Some(missing) = missing.filter(|_| new || track) {
				self.dependency_tracker
					.add_dependency(missing, super::state::BufferedUpdate::SharedChange(entry))
					.await;
			}
			return Ok(());
		}

		warn!(
			record_uuid = %entry.record_uuid,
			model_type = %entry.model_type,
			hlc = %entry.hlc,
			%error,
			"Could not apply a shared change, it stays in the log and is tried again"
		);
		let _ = self
			.metrics
			.record_error(
				super::metrics::ErrorEvent::new(
					"apply".to_string(),
					format!("Failed to apply shared change: {error}"),
				)
				.with_model_type(entry.model_type),
			)
			.await;
		Ok(())
	}

	/// Applies the changes that wait in the log, parents before children.
	///
	/// The dependency tracker already applies a change as soon as the record it misses
	/// arrives, but it forgets everything with the daemon. So this runs at the start, with
	/// `now`, and as a safety net after a catch-up, at most every [`RETRY_INTERVAL`].
	pub(super) async fn retry_pending(&self, now: bool) -> Result<()> {
		let mut last = self.last_retry.lock().await;
		if !now && last.is_some_and(|last| last.elapsed() < RETRY_INTERVAL) {
			return Ok(());
		}

		let waiting = self.peer_log.pending_models().await?;
		let mut models = registry::compute_registry_sync_order()
			.await
			.unwrap_or_default();
		models.retain(|model| waiting.contains(model));
		let unordered = waiting.into_iter().filter(|model| !models.contains(model));
		let unordered: Vec<_> = unordered.collect();
		for model in models.into_iter().chain(unordered) {
			let mut after = None;
			while registry::is_shared(&model).await {
				let page = self.peer_log.pending(&model, after, 500).await?;
				let Some(end) = page.last() else { break };
				after = Some(end.hlc);
				for entry in page {
					self.apply_shared_change_or_wait(entry, now).await?;
				}
			}
		}

		for model in self.peer_log.unknown_models().await? {
			if registry::is_shared(&model).await {
				let incomplete = self.peer_log.adopt_model(&model).await?;
				info!(
					model_type = %model,
					fetch_state = incomplete,
					"This version knows a model that was unknown before"
				);
			}
		}
		*last = Some(std::time::Instant::now());
		Ok(())
	}

	/// Applies a row of the full state of a peer.
	///
	/// The state shows the last version of a record, so its clock is that of the change
	/// which made that version. A peer on 3.20 or older sends no clock, and a record that
	/// was never logged has none: the row is then only taken if the record is not here.
	pub(super) async fn apply_state_row(
		&self,
		entry: SharedChangeEntry,
	) -> Result<StateRow, PeerLogError> {
		let applied = self.peer_log.record_clock(entry.record_uuid).await?;
		let joins = registry::joins_versions(&entry.model_type).await;
		let deletes = entry.change_type == ChangeType::Delete;
		if let Some(applied) = applied.filter(|_| !joins) {
			let clocked = entry.hlc != HLC::ZERO;
			let older = entry.hlc < applied.hlc && clocked;
			let same = entry.hlc <= applied.hlc;
			// The same version can still be missing: records were lost before 3.8.1.
			if older
				|| same
					&& (deletes
						|| applied.deleted
						|| self.has_record(&entry.model_type, entry.record_uuid).await)
			{
				return Ok(StateRow::Known);
			}
		}

		// What is new here must also reach the devices that only follow our log.
		let newer = applied.is_none_or(|applied| entry.hlc > applied.hlc);
		let logged = newer
			&& entry.hlc != HLC::ZERO
			&& (applied.is_some()
				|| !deletes && !self.has_record(&entry.model_type, entry.record_uuid).await)
			&& self.peer_log.is_read().await?;

		if let Err(error) = self.apply_to_model(entry.clone()).await {
			self.wait_in_log(entry, error, false)
				.await
				.map_err(|e| PeerLogError::QueryError(e.to_string()))?;
			return Ok(StateRow::Known);
		}
		if logged {
			self.peer_log.append(entry.clone()).await?;
		}
		self.resolve_waiting(entry.record_uuid).await;
		Ok(StateRow::Applied {
			remember: newer && !logged && entry.hlc != HLC::ZERO,
		})
	}

	/// Whether a shared record is in the library. False for a model that is never looked up
	/// by its UUID, so its rows are written again.
	async fn has_record(&self, model_type: &str, uuid: Uuid) -> bool {
		// The registry is keyed by model type, despite the lookup's parameter name.
		!matches!(
			registry::lookup_id_by_uuid(model_type, uuid, self.db.clone()).await,
			Ok(None)
		)
	}

	/// Hands a shared change to its model through the registry.
	///
	/// Every path that applies one goes through here. What a peer says about a
	/// public share is first joined with what this device remembers, which a
	/// library restored from a backup no longer knows.
	pub(super) async fn apply_to_model(
		&self,
		mut entry: SharedChangeEntry,
	) -> Result<(), ApplyError> {
		if entry.model_type != public_share::SYNC_MODEL {
			return crate::infra::sync::apply_shared_change(entry, self.db.clone()).await;
		}
		entry = self
			.share_records
			.learn(entry)
			.await
			.map_err(|e| ApplyError::DatabaseError(e.to_string()))?;
		let (share, hlc) = (entry.record_uuid, entry.hlc);
		crate::infra::sync::apply_shared_change(entry, self.db.clone()).await?;
		// The peer needs what this device added to its change.
		let passed_on = public_share::pass_on(&self.db, share, |data| async move {
			self.log_own_change(public_share::SYNC_MODEL, share, data, hlc)
				.await
		});
		if let Err(error) = passed_on.await {
			warn!(%share, %error, "Could not pass on what this device knows about a public share yet");
		}
		Ok(())
	}

	/// Logs an update that this device makes in answer to the change `after`, and
	/// leaves the broadcast to the event listener, so that no apply waits for a peer.
	async fn log_own_change(
		&self,
		model_type: &str,
		record_uuid: Uuid,
		data: serde_json::Value,
		after: HLC,
	) -> Result<()> {
		let entries = {
			let clock = self.hlc_generator.lock().await;
			self.peer_log
				.append_local(
					&clock,
					model_type,
					ChangeType::Update,
					vec![(record_uuid, data)],
					Some(after),
				)
				.await?
		};
		for entry in entries {
			self.sync_events
				.emit(crate::infra::sync::SyncEvent::SharedChange {
					library_id: self.library_id,
					entry,
				});
		}
		Ok(())
	}

	/// Record ACK from a peer on 3.20 or older and prune
	pub async fn on_ack_received(&self, peer_id: Uuid, up_to_hlc: HLC) -> Result<()> {
		// Don't record ACKs from ourselves (defense in depth)
		if peer_id == self.device_id {
			debug!(
				hlc = %up_to_hlc,
				"Ignoring self-ACK (should not happen, indicates bug in sender)"
			);
			return Ok(());
		}

		// Record ACK from peer
		self.peer_log
			.record_ack(peer_id, up_to_hlc)
			.await
			.map_err(|e| anyhow::anyhow!("Failed to record ACK: {}", e))?;

		debug!(
			peer = %peer_id,
			hlc = %up_to_hlc,
			"Recorded ACK from peer"
		);

		// Try to prune based on ACKs
		let pruned = self
			.peer_log
			.prune_acked()
			.await
			.map_err(|e| anyhow::anyhow!("Failed to prune: {}", e))?;

		if pruned > 0 {
			info!(
				pruned = pruned,
				peer = %peer_id,
				"Pruned shared changes after ACK"
			);
		}

		Ok(())
	}

	/// Get peer log (for testing/TransactionManager integration)
	pub fn peer_log(&self) -> &Arc<crate::infra::sync::PeerLog> {
		&self.peer_log
	}

	/// Get HLC generator (for testing/TransactionManager integration)
	pub fn hlc_generator(&self) -> &Arc<tokio::sync::Mutex<crate::infra::sync::HLCGenerator>> {
		&self.hlc_generator
	}

	/// Apply updates buffered while the device was not ready.
	///
	/// Call after leaving a buffering state without `transition_to_ready`, such as an
	/// incremental catch-up; anything left in the buffer is otherwise never applied.
	pub async fn apply_buffered_updates(&self) {
		while let Some(update) = self.buffer.pop_ordered().await {
			let result = match &update {
				super::state::BufferedUpdate::StateChange(change) => {
					self.apply_state_change(change.clone()).await
				}
				super::state::BufferedUpdate::SharedChange(entry) => {
					self.apply_shared_change(entry.clone()).await
				}
			};
			if let Err(e) = result {
				warn!(error = %e, "Failed to apply buffered update after catch-up");
			}
		}
	}

	/// Reports a state change to the metrics that `sync.metrics` reads. The periodic
	/// catch-up leaves Ready for a few milliseconds and is not reported.
	pub(super) async fn record_state_change(
		&self,
		from: DeviceSyncState,
		to: DeviceSyncState,
		reason: &str,
	) {
		if let Err(e) = self
			.metrics
			.record_state_transition(from, to, Some(reason.to_string()))
			.await
		{
			warn!(error = %e, "Failed to record sync state transition in metrics");
		}
	}

	pub async fn finish_catch_up(&self, peer: Uuid, reason: &str) {
		let previous = {
			let mut state = self.state.write().await;
			std::mem::replace(&mut *state, DeviceSyncState::Ready)
		};
		tracing::debug!(from_state = ?previous, to_state = ?DeviceSyncState::Ready, %peer, reason, "Sync state transition");
		self.apply_buffered_updates().await;
	}

	/// Get dependency tracker for event-driven FK retry
	pub fn dependency_tracker(&self) -> &Arc<super::dependency::DependencyTracker> {
		&self.dependency_tracker
	}

	/// Get network transport name (for debugging)
	pub fn transport_name(&self) -> &'static str {
		self.network.transport_name()
	}

	/// Get all library devices with sync enabled
	async fn get_library_devices(&self) -> Result<Vec<Uuid>> {
		Self::get_library_devices_static(&self.db).await
	}

	/// Get all library devices with sync enabled (static version)
	async fn get_library_devices_static(db: &DatabaseConnection) -> Result<Vec<Uuid>> {
		use crate::infra::db::entities;
		use sea_orm::{ColumnTrait, EntityTrait, QueryFilter};

		let library_devices = entities::device::Entity::find()
			.filter(entities::device::Column::SyncEnabled.eq(true))
			.all(db)
			.await
			.map_err(|e| anyhow::anyhow!("Failed to query library devices: {}", e))?;

		Ok(library_devices.iter().map(|d| d.uuid).collect())
	}

	/// Get device-owned state for backfill (StateRequest)
	///
	/// This is completely domain-agnostic - it delegates to the Syncable trait
	/// implementations in each entity. No switch statements, no domain logic.
	pub async fn get_device_state(
		&self,
		model_types: Vec<String>,
		device_id: Option<Uuid>,
		since: Option<crate::timestamp::Timestamp>,
		cursor: Option<(crate::timestamp::Timestamp, Uuid)>,
		batch_size: usize,
	) -> Result<Vec<crate::service::network::protocol::sync::messages::StateRecord>> {
		use crate::service::network::protocol::sync::messages::StateRecord;

		debug!(
			model_types = ?model_types,
			device_id = ?device_id,
			since = ?since,
			cursor = ?cursor,
			batch_size = batch_size,
			"Querying device state for backfill"
		);

		let mut all_records = Vec::new();
		let mut remaining_batch = batch_size;

		for model_type in model_types {
			if remaining_batch == 0 {
				break;
			}

			// Query through the registry with cursor for DB-level pagination
			match crate::infra::sync::registry::query_device_state(
				&model_type,
				device_id,
				since,
				cursor,
				remaining_batch,
				self.db.clone(),
			)
			.await
			{
				Ok(results) => {
					let count = results.len();
					debug!(model_type = %model_type, count = count, "Retrieved records");

					// Convert to StateRecord format
					all_records.extend(results.into_iter().map(|(uuid, data, timestamp)| {
						StateRecord {
							uuid,
							data,
							timestamp,
						}
					}));

					remaining_batch = remaining_batch.saturating_sub(count);
				}
				Err(e) => {
					warn!(
						model_type = %model_type,
						error = %e,
						"Failed to query model type, skipping"
					);
				}
			}
		}

		debug!(
			count = all_records.len(),
			"Retrieved device state records for backfill"
		);

		Ok(all_records)
	}

	/// Get deletion tombstones for incremental sync
	pub async fn get_deletion_tombstones(
		&self,
		model_type: &str,
		device_id: Option<Uuid>,
		since: crate::timestamp::Timestamp,
	) -> Result<Vec<Uuid>> {
		use crate::infra::db::entities::device_state_tombstone;
		use sea_orm::{ColumnTrait, EntityTrait, QueryFilter};

		let mut query = device_state_tombstone::Entity::find()
			.filter(device_state_tombstone::Column::ModelType.eq(model_type))
			.filter(device_state_tombstone::Column::DeletedAt.gte(since));

		// Filter by device if specified
		if let Some(dev_id) = device_id {
			// Map device UUID to local ID
			if let Some(device) = crate::infra::db::entities::device::Entity::find()
				.filter(crate::infra::db::entities::device::Column::Uuid.eq(dev_id))
				.one(self.db.as_ref())
				.await?
			{
				query = query.filter(device_state_tombstone::Column::DeviceId.eq(device.id));
			} else {
				// Device not found, no tombstones
				return Ok(vec![]);
			}
		}

		let tombstones = query.all(self.db.as_ref()).await?;

		Ok(tombstones.into_iter().map(|t| t.record_uuid).collect())
	}

	/// Answers a `SharedChangeRequest` of `peer`
	///
	/// With a cursor the peer gets what it has not received from this device, and the
	/// cursor confirms the rest, so the log can drop it. Without one it runs 3.20 or older
	/// and gets what is newer than its clock.
	///
	/// An answer to a cursor is filled within its frame, never cut to it afterwards: its
	/// position confirms everything it holds.
	pub async fn answer_shared_request(
		&self,
		peer: Uuid,
		since_hlc: Option<HLC>,
		cursor: Option<LogCursor>,
		limit: usize,
	) -> Result<SyncMessage> {
		let Some(cursor) = cursor else {
			self.peer_log.drop_receipt_by_position(peer).await?;
			let (entries, has_more) = self.get_shared_changes(since_hlc, limit).await?;
			let current_state = match since_hlc {
				Some(_) => None,
				None => Some(self.get_full_shared_state().await?),
			};
			return Ok(SyncMessage::SharedChangeResponse {
				library_id: self.library_id,
				entries,
				current_state,
				has_more,
				position: None,
				deleted: Vec::new(),
				start_over: false,
			});
		};

		if limit == 0 {
			return Err(anyhow::anyhow!("shared changes limit must be > 0"));
		}
		// The start comes before the state: a change in between is then in the state and is
		// sent again later, not left out.
		let start = self.peer_log.start_page(peer, cursor).await?;
		let mut current_state = None;
		if start.needs_state {
			info!(%peer, "A peer needs the full shared state");
			if since_hlc.is_some() {
				// The peer reads no more than a page now, and the state can be larger.
				return Ok(SyncMessage::SharedChangeResponse {
					library_id: self.library_id,
					entries: Vec::new(),
					current_state: None,
					has_more: true,
					position: None,
					deleted: Vec::new(),
					start_over: true,
				});
			}
			current_state = Some(self.get_full_shared_state().await?);
		}
		let room = frames::shared_room(since_hlc, current_state.as_ref())?;
		let page = self.peer_log.fill_page(start, limit, room).await?;
		// The model decides itself what a deletion means, and never drops a row.
		let mut deleted = Vec::with_capacity(page.deleted.len());
		for record in page.deleted {
			if !registry::joins_versions(&record.model_type).await {
				deleted.push(record);
			}
		}
		let pruned = self.peer_log.prune_acked().await?;
		debug!(
			%peer,
			entries = page.entries.len(),
			deleted = deleted.len(),
			has_more = page.has_more,
			pruned,
			"Read the log for a peer"
		);
		Ok(SyncMessage::SharedChangeResponse {
			library_id: self.library_id,
			entries: page.entries,
			current_state,
			has_more: page.has_more,
			position: Some(page.position),
			deleted,
			start_over: false,
		})
	}

	/// Get shared changes from peer log by clock, for a peer on 3.20 or older
	pub async fn get_shared_changes(
		&self,
		since_hlc: Option<HLC>,
		limit: usize,
	) -> Result<(Vec<SharedChangeEntry>, bool)> {
		debug!(
			since_hlc = ?since_hlc,
			limit = limit,
			"Querying shared changes from peer log"
		);

		// limit == 0 with our `len > limit` rule would return 0 rows plus
		// has_more = true, so a naive caller would spin forever.
		if limit == 0 {
			return Err(anyhow::anyhow!("shared changes limit must be > 0"));
		}

		// Query peer log with SQL-side LIMIT, fetching one extra row to detect has_more
		let fetch_limit = limit.saturating_add(1);
		let mut entries = self
			.peer_log
			.get_since(since_hlc, Some(fetch_limit))
			.await
			.map_err(|e| anyhow::anyhow!("Failed to query peer log: {}", e))?;

		// If we got the extra row, there are more entries beyond this batch
		let has_more = entries.len() > limit;

		// Truncate to limit
		entries.truncate(limit);

		debug!(
			count = entries.len(),
			has_more = has_more,
			"Retrieved shared changes from peer log"
		);

		Ok((entries, has_more))
	}

	/// Get full current state of all shared resources (for initial backfill)
	///
	/// Queries the database for ALL shared resources (tags, albums, etc.) to send
	/// to a new device during initial sync. This ensures pre-sync data is included.
	///
	/// This is fully generic - uses the registry to discover and query all shared models.
	///
	/// Each row has the clock of its last change, if there is one, so that the receiver can
	/// tell which of two versions is newer.
	pub async fn get_full_shared_state(&self) -> Result<serde_json::Value> {
		debug!("Querying full shared resource state for backfill");

		// Before the rows: a row can be newer than its clock says, which the next change in
		// the log corrects, but it must never be older.
		let clocks = self.peer_log.record_clocks().await?;

		// Query all shared models through the registry (fully generic)
		// Use large limit for full state snapshot (no pagination here since it's a fallback)
		let all_shared_state = crate::infra::sync::registry::query_all_shared_models(
			None,   // No since filter - get everything
			100000, // Large limit to capture all shared resources (including pre-sync data)
			self.db.clone(),
		)
		.await
		.map_err(|e| anyhow::anyhow!("Failed to query shared models: {}", e))?;

		// Build response object dynamically
		let mut response = serde_json::Map::new();

		for (model_type, records) in all_shared_state {
			info!(
				model_type = %model_type,
				count = records.len(),
				"Queried shared model for backfill state snapshot"
			);

			// Convert records to array of {uuid, data} objects
			let records_json: Vec<serde_json::Value> = records
				.into_iter()
				.map(|(uuid, data, _ts)| {
					let mut row = serde_json::json!({
						"uuid": uuid,
						"data": data
					});
					if let Some(hlc) = clocks.get(&uuid) {
						// As text: one more object in each row costs far more memory.
						row["hlc"] = serde_json::json!(hlc.to_string());
					}
					row
				})
				.collect();

			response.insert(model_type, serde_json::Value::Array(records_json));
		}

		Ok(serde_json::Value::Object(response))
	}

	/// Transition to ready state (after backfill)
	pub async fn transition_to_ready(&self) -> Result<()> {
		let current_state = self.state().await;

		if !current_state.should_buffer() {
			warn!("Attempted to transition to ready from non-buffering state");
			return Ok(());
		}

		info!("Transitioning to ready, processing buffered updates and dependency tracker");

		// Check dependency tracker stats
		let dep_stats = self.dependency_tracker.stats().await;
		if !dep_stats.is_empty() {
			warn!(
				dependencies = dep_stats.total_dependencies,
				waiting_updates = dep_stats.total_waiting_updates,
				"Dependency tracker has unresolved dependencies at state transition - will try to flush"
			);
		}

		// Set to catching up
		let buffered_count = self.buffer.len().await + dep_stats.total_waiting_updates;
		{
			let mut state = self.state.write().await;
			*state = DeviceSyncState::CatchingUp { buffered_count };
			info!(
				from_state = ?current_state,
				to_state = ?DeviceSyncState::CatchingUp { buffered_count },
				buffered_count = buffered_count,
				"Sync state transition"
			);
		}

		// Record state transition
		let buffered_count = self.buffer.len().await;
		self.metrics
			.record_state_transition(
				current_state,
				DeviceSyncState::CatchingUp { buffered_count },
				Some("transitioning to ready".to_string()),
			)
			.await?;

		// Log buffer overflow if any drops occurred
		let dropped_count = self.buffer.get_and_reset_dropped_count();
		if dropped_count > 0 {
			if let Some(event_logger) = self.metrics.event_logger().read().await.as_ref() {
				use crate::infra::sync::{EventSeverity, SyncEventLog, SyncEventType};
				use serde_json::json;

				let event = SyncEventLog::new(
					self.device_id,
					SyncEventType::SyncError,
					format!(
						"Buffer overflow: {} updates dropped during backfill",
						dropped_count
					),
				)
				.with_severity(EventSeverity::Error)
				.with_details(json!({
					"dropped_count": dropped_count,
					"max_buffer_size": self.buffer.len().await,
					"phase": "backfill_to_catchup_transition",
				}));

				let _ = event_logger.log(event).await;
			}
		}

		// Process OLD buffer first (legacy path, should be empty if dependency tracker is working)
		let mut state_changes_to_broadcast = Vec::new();
		let mut shared_changes_to_broadcast = Vec::new();

		while let Some(update) = self.buffer.pop_ordered().await {
			match update {
				super::state::BufferedUpdate::StateChange(change) => {
					self.apply_state_change(change.clone()).await?;
					state_changes_to_broadcast.push(change);
				}
				super::state::BufferedUpdate::SharedChange(entry) => {
					self.apply_shared_change(entry.clone()).await?;
					shared_changes_to_broadcast.push(entry);
				}
			}
		}

		// Process dependency tracker (NEW: flush all tracked dependencies)
		// Note: We can't easily extract from HashMap during iteration, so we log the issue
		// In practice, dependencies should have been resolved during normal operation
		// This is a fallback for stuck dependencies
		if !dep_stats.is_empty() {
			warn!(
				"Dependency tracker still has {} unresolved dependencies - these entries may have circular or missing parent references",
				dep_stats.total_dependencies
			);

			// Log stuck dependencies as error event
			if let Some(event_logger) = self.metrics.event_logger().read().await.as_ref() {
				use crate::infra::sync::{EventSeverity, SyncEventLog, SyncEventType};
				use serde_json::json;

				let event = SyncEventLog::new(
					self.device_id,
					SyncEventType::SyncError,
					format!(
						"Stuck dependencies: {} records waiting for {} missing parents",
						dep_stats.total_waiting_updates, dep_stats.total_dependencies
					),
				)
				.with_severity(EventSeverity::Warning)
				.with_details(json!({
					"total_dependencies": dep_stats.total_dependencies,
					"total_waiting_updates": dep_stats.total_waiting_updates,
					"phase": "backfill_to_ready_transition",
				}));

				let _ = event_logger.log(event).await;
			}
		}

		debug!(
			state_changes = state_changes_to_broadcast.len(),
			shared_changes = shared_changes_to_broadcast.len(),
			"Processing buffered updates - will broadcast to peers after local application"
		);

		// Now broadcast all buffered changes to peers (they're in Ready state now)
		for change in state_changes_to_broadcast {
			if let Err(e) = Self::handle_state_change_event_static(
				self.library_id,
				serde_json::json!({
					"library_id": self.library_id,
					"model_type": change.model_type,
					"record_uuid": change.record_uuid,
					"device_id": change.device_id,
					"data": change.data,
					"timestamp": change.timestamp,
				}),
				&self.network,
				&self.state,
				&self.buffer,
				&self.retry_queue,
				&self.db,
				&self.config,
				&self.last_realtime_activity,
				&self.metrics,
			)
			.await
			{
				warn!(
					error = %e,
					record_uuid = %change.record_uuid,
					"Failed to broadcast buffered state change to peers"
				);
			}
		}

		for entry in shared_changes_to_broadcast {
			if let Err(e) = Self::handle_shared_change_event_static(
				self.library_id,
				serde_json::json!({
					"library_id": self.library_id,
					"entry": entry,
				}),
				&self.network,
				&self.retry_queue,
				&self.db,
				&self.config,
				&self.metrics,
				&self.peer_log,
			)
			.await
			{
				warn!(
					error = %e,
					hlc = %entry.hlc,
					"Failed to broadcast buffered shared change to peers"
				);
			}
		}

		// Now ready!
		let current_state_before_ready = self.state().await;
		{
			let mut state = self.state.write().await;
			*state = DeviceSyncState::Ready;
			info!(
				from_state = ?current_state_before_ready,
				to_state = ?DeviceSyncState::Ready,
				"Sync state transition"
			);
		}

		// Record state transition
		let buffered_count = self.buffer.len().await;
		self.metrics
			.record_state_transition(
				DeviceSyncState::CatchingUp { buffered_count },
				DeviceSyncState::Ready,
				Some("buffered updates processed".to_string()),
			)
			.await?;

		info!("Sync service is now ready");

		// Emit event
		self.event_bus.emit(Event::Custom {
			event_type: "sync_ready".to_string(),
			data: serde_json::json!({
				"library_id": self.library_id,
				"device_id": self.device_id,
			}),
		});

		Ok(())
	}

	/// Tells the clients and the statistics that records are gone, which leaves nothing
	/// to fetch. The first backfill reports everything at once when it ends.
	pub(super) fn report_deleted(&self, model_type: &str, records: &[Uuid]) {
		// One event for each would push out what others still have to read.
		const MANY: usize = 100;

		if crate::infra::sync::is_in_backfill() {
			return;
		}
		if records.len() > MANY {
			self.event_bus.emit(Event::Refresh);
			return;
		}
		for record in records {
			if model_type == "entry" {
				use crate::domain::{resource::EventEmitter, File};
				File::emit_deleted(*record, &self.event_bus);
			} else {
				self.event_bus.emit(Event::ResourceDeleted {
					resource_type: model_type.to_string(),
					resource_id: *record,
				});
			}
		}
	}

	/// Get the event bus
	pub fn event_bus(&self) -> &Arc<EventBus> {
		&self.event_bus
	}

	/// Get the sync event bus
	pub fn sync_events(&self) -> &Arc<crate::infra::sync::SyncEventBus> {
		&self.sync_events
	}

	/// Set sync state (test/debug helper)
	///
	/// ️ This is for testing only. Manually overrides the sync state.
	/// In production, state transitions are managed automatically by the sync service.
	pub async fn set_state_for_test(&self, new_state: DeviceSyncState) {
		let old_state = *self.state.read().await;
		*self.state.write().await = new_state;

		// Also update metrics so tests can verify state via metrics snapshot
		let _ = self
			.metrics
			.record_state_transition(old_state, new_state, Some("test helper".to_string()))
			.await;

		info!("Sync state manually set to {:?} (test helper)", new_state);
	}
}
