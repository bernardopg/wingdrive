//! Device registry for centralized state management

use super::{
	ConnectionInfo, DeviceInfo, DevicePersistence, DeviceState, Link, PairedPeer,
	PersistedPairedDevice, ReceivingState, SessionKeys, TrustLevel,
};
use crate::crypto::key_manager::KeyManager;
use crate::device::DeviceManager;
use crate::infra::event::EventBus;
use crate::service::network::{utils::logging::NetworkLogger, NetworkingError, Result};

use iroh::{EndpointAddr, EndpointId};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use uuid::Uuid;

/// Central registry for all device state and connections
pub struct DeviceRegistry {
	/// Reference to the device manager for local device info
	device_manager: Arc<DeviceManager>,

	/// Map of device ID to current state
	devices: HashMap<Uuid, DeviceState>,

	/// Map of node ID to device ID for quick lookup
	node_to_device: HashMap<EndpointId, Uuid>,

	/// Map of session ID to device ID for pairing lookup
	session_to_device: HashMap<Uuid, Uuid>,

	/// Persistence manager for paired devices
	persistence: DevicePersistence,

	/// Logger for device registry operations
	logger: Arc<dyn NetworkLogger>,

	/// Event bus for emitting resource change events
	event_bus: Option<Arc<EventBus>>,

	/// Library manager for querying device data from database
	library_manager: Option<std::sync::Weak<crate::library::LibraryManager>>,

	/// Receives what a peer has to be told
	notifier: Option<tokio::sync::mpsc::UnboundedSender<PeerNotice>>,

	/// Whether each paired peer still has the pairing, as it last said itself
	known_there: HashMap<Uuid, bool>,

	/// Paired devices that this user paired, without another one that vouched
	paired_directly: HashSet<Uuid>,

	/// Devices that act as paired with this one, which has no record of them
	unpaired_callers: Vec<UnpairedCaller>,

	/// Whether this device can store received files. Peers are told.
	receiving: Option<ReceivingState>,

	/// The same about each peer, as it last said itself
	peers_receiving: HashMap<Uuid, ReceivingState>,

	/// Connected devices that said goodbye
	leaving: HashSet<Uuid>,

	/// Whether the stored pairings were read. Until then, nobody may be told
	/// that it is not paired.
	loaded: bool,
}

/// Something a peer has to be told.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PeerNotice {
	/// The device connected; it gets this device's current description
	Connected(Uuid),
	/// The node still acts as paired, and this device ended that pairing
	PairingEnded(EndpointId),
}

/// A device that has a pairing with this one, which has no record of it.
///
/// The name comes from that device and is not verified. It is only shown.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnpairedCaller {
	pub node_id: EndpointId,
	pub device_name: String,
	pub device_type: super::DeviceType,
	pub last_seen: crate::timestamp::Timestamp,
}

/// How many unpaired callers are remembered, the newest first to stay.
const MAX_UNPAIRED_CALLERS: usize = 8;

/// How long an unpaired caller is listed after its last call.
const UNPAIRED_CALLER_TTL: ::time::Duration = ::time::Duration::minutes(10);

impl DeviceRegistry {
	/// Create a new device registry
	pub fn new(
		device_manager: Arc<DeviceManager>,
		key_manager: Arc<KeyManager>,
		logger: Arc<dyn NetworkLogger>,
	) -> Self {
		let persistence = DevicePersistence::new(key_manager);

		Self {
			device_manager,
			devices: HashMap::new(),
			node_to_device: HashMap::new(),
			session_to_device: HashMap::new(),
			persistence,
			logger,
			event_bus: None,
			library_manager: None,
			notifier: None,
			known_there: HashMap::new(),
			paired_directly: HashSet::new(),
			unpaired_callers: Vec::new(),
			receiving: None,
			peers_receiving: HashMap::new(),
			leaving: HashSet::new(),
			loaded: false,
		}
	}

	/// Sends a connected device this device's description again, and asks with
	/// it whether the device still has the pairing.
	pub fn greet(&self, device_id: Uuid) {
		self.notify(PeerNotice::Connected(device_id));
	}

	/// Set the channel that hears what a peer has to be told.
	pub fn set_peer_notifier(&mut self, notifier: tokio::sync::mpsc::UnboundedSender<PeerNotice>) {
		self.notifier = Some(notifier);
	}

	fn notify(&self, notice: PeerNotice) {
		if let Some(notifier) = &self.notifier {
			// The receiver only goes away at shutdown.
			let _ = notifier.send(notice);
		}
	}

	/// Whether the stored pairings were read.
	pub fn is_loaded(&self) -> bool {
		self.loaded
	}

	/// Whether the paired peer `device_id` still has the pairing. `None`
	/// before it said so.
	pub fn known_there(&self, device_id: Uuid) -> Option<bool> {
		self.known_there.get(&device_id).copied()
	}

	/// Notes whether a paired peer still has the pairing.
	///
	/// `pairing_id` is the pairing the peer was asked about: an answer that
	/// arrives after a new pairing says nothing about it.
	pub async fn set_known_there(&mut self, device_id: Uuid, pairing_id: &str, known: bool) {
		let is_current = self
			.paired_peer(device_id)
			.is_some_and(|peer| peer.pairing_id == pairing_id);
		if !is_current || self.known_there(device_id) == Some(known) {
			return;
		}
		self.known_there.insert(device_id, known);
		if known {
			tracing::info!(%device_id, "The peer has this pairing too");
		} else {
			tracing::warn!(%device_id, "The peer has no record of this pairing; pair the devices again");
		}
		if let Err(error) = self.persistence.set_known_there(device_id, known).await {
			tracing::warn!(%device_id, %error, "Could not store what the peer said about the pairing");
		}
		self.emit_pairings_changed(Some(device_id));
	}

	/// Handles a sign that `node_id` believes it is paired with this device,
	/// which has no record of it. Nothing it sends creates a pairing.
	pub async fn note_unpaired_caller(
		&mut self,
		node_id: EndpointId,
		info: Option<&crate::service::network::protocol::PeerDeviceInfo>,
	) {
		let node = node_id.to_string();
		match self.persistence.ended_pairings().await {
			// Ended here on purpose: tell the peer instead of the user.
			Ok(ended) if ended.iter().any(|pairing| pairing.node_id == node) => {
				self.notify(PeerNotice::PairingEnded(node_id));
				return;
			}
			Ok(_) => {}
			Err(error) => {
				tracing::warn!(%error, "Could not read the pairings that ended here")
			}
		}
		let Some(info) = info.filter(|info| info.validate().is_ok()) else {
			return;
		};
		let is_new = self
			.unpaired_callers()
			.all(|caller| caller.node_id != node_id);
		self.unpaired_callers
			.retain(|caller| caller.node_id != node_id);
		self.unpaired_callers.insert(
			0,
			UnpairedCaller {
				node_id,
				device_name: info.device_name.clone(),
				device_type: info.device_type.clone(),
				last_seen: crate::timestamp::Timestamp::now(),
			},
		);
		self.unpaired_callers.truncate(MAX_UNPAIRED_CALLERS);
		if is_new {
			self.emit_pairings_changed(None);
		}
	}

	/// Devices that called lately and believe they are paired with this one.
	pub fn unpaired_callers(&self) -> impl Iterator<Item = &UnpairedCaller> {
		let now = crate::timestamp::Timestamp::now();
		self.unpaired_callers
			.iter()
			.filter(move |caller| now.signed_duration_since(caller.last_seen) < UNPAIRED_CALLER_TTL)
	}

	/// The peer heard that its pairing ended here.
	pub async fn ended_pairing_told(&self, node_id: EndpointId) -> Result<()> {
		self.persistence
			.forget_ended(Uuid::nil(), &node_id.to_string())
			.await
	}

	fn emit_pairings_changed(&self, device_id: Option<Uuid>) {
		if let Some(event_bus) = &self.event_bus {
			event_bus.emit(crate::infra::event::Event::PairedDevicesChanged { device_id });
		}
	}

	/// This device's description, as peers should store it.
	pub fn local_peer_info(&self) -> Result<crate::service::network::protocol::PeerDeviceInfo> {
		let mut info =
			crate::service::network::protocol::PeerDeviceInfo::from(&self.get_local_device_info()?);
		info.receiving = self.receiving;
		Ok(info)
	}

	/// Notes whether this device can store received files, and tells every
	/// connected peer when that changed.
	pub fn set_receiving(&mut self, receiving: Option<ReceivingState>) {
		if self.receiving == receiving {
			return;
		}
		self.receiving = receiving;
		self.describe_again();
	}

	/// Sends this device's description to every connected peer once more, after
	/// its name or anything else in it changed. The others get it when they connect.
	pub fn describe_again(&self) {
		for (device_id, state) in &self.devices {
			if matches!(state, DeviceState::Connected { .. }) {
				self.notify(PeerNotice::Connected(*device_id));
			}
		}
	}

	/// Notes that a connected device is quitting, so that it counts as offline
	/// as soon as its connections end.
	pub fn note_leaving(&mut self, device_id: Uuid) {
		self.leaving.insert(device_id);
	}

	/// Whether a connected device said goodbye.
	pub fn is_leaving(&self, device_id: Uuid) -> bool {
		self.leaving.contains(&device_id)
	}

	/// The one state clients show for a paired device. `None` for a device
	/// that is not paired.
	pub fn health(&self, device_id: Uuid, last_drop_failed: bool) -> Option<super::DeviceHealth> {
		let (info, connection) = match self.devices.get(&device_id)? {
			DeviceState::Paired { info, .. } | DeviceState::Disconnected { info, .. } => {
				(info, None)
			}
			DeviceState::Connected {
				info, connection, ..
			} => (info, Some(connection)),
			_ => return None,
		};
		Some(super::DeviceHealth::of(super::HealthFacts {
			is_connected: connection.is_some(),
			method: connection.and_then(|connection| connection.method),
			known_there: self.known_there(device_id),
			is_identity_valid: info.network_fingerprint.is_consistent(),
			app_version: &info.app_version,
			receiving: self.peers_receiving.get(&device_id).copied(),
			last_drop_failed,
		}))
	}

	/// Store a new description a paired device sent about itself.
	///
	/// Identity fields (device ID, network fingerprint) never change here.
	/// Returns `false` when the description is the one already stored.
	pub async fn update_peer_info(
		&mut self,
		device_id: Uuid,
		update: &crate::service::network::protocol::PeerDeviceInfo,
	) -> Result<bool> {
		update.validate().map_err(|reason| {
			NetworkingError::Protocol(format!("Invalid device info: {reason}"))
		})?;

		if !self.devices.contains_key(&device_id) {
			return Err(NetworkingError::DeviceNotFound(device_id));
		}
		let receiving_before = match update.receiving {
			Some(receiving) => self.peers_receiving.insert(device_id, receiving),
			None => self.peers_receiving.remove(&device_id),
		};
		if receiving_before != update.receiving {
			self.emit_pairings_changed(Some(device_id));
		}

		let (info, is_connected) = match self.devices.get_mut(&device_id) {
			Some(DeviceState::Paired { info, .. } | DeviceState::Disconnected { info, .. }) => {
				(info, false)
			}
			Some(DeviceState::Connected { info, .. }) => (info, true),
			_ => return Err(NetworkingError::DeviceNotFound(device_id)),
		};

		let slug_changed = info.device_slug != update.device_slug;
		if !update.apply_to(info) {
			return Ok(false);
		}
		info.last_seen = crate::timestamp::Timestamp::now();
		let info = info.clone();

		if slug_changed {
			if let Err(e) = self
				.device_manager
				.cache_paired_device(info.device_slug.clone(), device_id)
			{
				self.logger
					.warn(&format!(
						"Failed to cache the new slug of device {}: {}",
						device_id, e
					))
					.await;
			}
		}

		if let Err(e) = self
			.persistence
			.update_device_info(device_id, info.clone())
			.await
		{
			self.logger
				.warn(&format!(
					"Failed to persist the new info of device {}: {}",
					device_id, e
				))
				.await;
		}

		self.logger
			.info(&format!(
				"Device {} now reports itself as {} ({:?}, {}, {})",
				device_id, info.device_name, info.device_type, info.os_version, info.app_version
			))
			.await;

		self.emit_device_changed(device_id, &info, is_connected);
		Ok(true)
	}

	/// Drop a pairing from memory, the slug cache and persistent storage.
	///
	/// Returns whether the device was stored as paired. Library databases are
	/// left alone; the caller decides about them.
	pub async fn forget_paired_device(&mut self, device_id: Uuid) -> Result<bool> {
		self.remove_device(device_id)?;
		self.known_there.remove(&device_id);
		self.paired_directly.remove(&device_id);
		self.peers_receiving.remove(&device_id);
		let removed = self.persistence.remove_paired_device(device_id).await?;
		if let Err(e) = self
			.device_manager
			.remove_paired_device_from_cache(device_id)
		{
			self.logger
				.warn(&format!(
					"Failed to remove device {} from the slug cache: {}",
					device_id, e
				))
				.await;
		}
		if let Some(event_bus) = &self.event_bus {
			use crate::domain::resource::EventEmitter;
			crate::domain::device::Device::emit_deleted(device_id, event_bus);
		}
		self.emit_pairings_changed(Some(device_id));
		Ok(removed)
	}

	/// Set the event bus for emitting resource change events
	pub fn set_event_bus(&mut self, event_bus: Arc<EventBus>) {
		self.event_bus = Some(event_bus);
	}

	/// Set the library manager for querying device data
	pub fn set_library_manager(
		&mut self,
		library_manager: std::sync::Weak<crate::library::LibraryManager>,
	) {
		self.library_manager = Some(library_manager);
	}

	/// Clone the persistence manager for async usage without locking
	pub fn persistence(&self) -> DevicePersistence {
		self.persistence.clone()
	}

	/// Update device online status in library database
	async fn update_device_online_status(&self, device_id: Uuid, is_online: bool) {
		let Some(library_manager_weak) = &self.library_manager else {
			return;
		};

		let Some(library_manager) = library_manager_weak.upgrade() else {
			return;
		};

		// Update in all libraries (device data is synced across libraries)
		let all_libraries = library_manager.list().await;

		for lib in all_libraries {
			let db = lib.db().conn();

			// Update device is_online status in database
			use sea_orm::{ActiveModelTrait, ColumnTrait, EntityTrait, QueryFilter, Set};

			match crate::infra::db::entities::device::Entity::find()
				.filter(
					crate::infra::db::entities::device::Column::Uuid
						.eq(device_id.as_bytes().to_vec()),
				)
				.one(db)
				.await
			{
				Ok(Some(model)) => {
					let mut active_model: crate::infra::db::entities::device::ActiveModel =
						model.into();
					active_model.is_online = Set(is_online);
					active_model.last_seen_at = Set(crate::timestamp::Timestamp::now());

					if let Err(e) = active_model.update(db).await {
						tracing::warn!(
							device_id = %device_id,
							error = %e,
							"Failed to update device online status in database"
						);
					}
				}
				Ok(None) => {
					// Device not in this library's database, skip
				}
				Err(e) => {
					tracing::warn!(
						device_id = %device_id,
						error = %e,
						"Failed to query device from database"
					);
				}
			}
		}
	}

	/// Emit a ResourceChanged event for a device with complete database data
	fn emit_device_changed(&self, device_id: Uuid, info: &DeviceInfo, is_connected: bool) {
		// Every connection change passes here. Events built later from the stored row read this.
		crate::device::set_device_connected(device_id, is_connected);

		let Some(event_bus) = &self.event_bus else {
			return;
		};

		let event_bus = event_bus.clone();
		let info = info.clone();
		let library_manager_weak = self.library_manager.clone();
		// The slug this device reaches the peer at, unique even when the peer
		// announces this device's own slug.
		let address = self.device_manager.get_device_slug(device_id);
		let network_device = move |info: &DeviceInfo, is_connected: bool| {
			let mut device = crate::domain::Device::from_network_info(info, is_connected, None);
			if let Some(address) = &address {
				device.slug = address.clone();
			}
			device
		};

		// Spawn a background task to query database and emit event
		// This avoids blocking the current thread with database I/O
		tokio::spawn(async move {
			// Try to query the full device from database to get hardware_model
			let device = if let Some(library_manager_weak) = library_manager_weak {
				if let Some(library_manager) = library_manager_weak.upgrade() {
					// Try to get device from first available library
					// (device data should be consistent across libraries since it's synced)
					let all_libraries = library_manager.list().await;

					let mut device_from_db = None;
					for lib in all_libraries {
						let db = lib.db().conn();

						// Query device from database by UUID
						use sea_orm::{ColumnTrait, EntityTrait, QueryFilter};
						if let Ok(Some(model)) = crate::infra::db::entities::device::Entity::find()
							.filter(
								crate::infra::db::entities::device::Column::Uuid
									.eq(device_id.as_bytes().to_vec()),
							)
							.one(db)
							.await
						{
							// Convert to domain Device
							if let Ok(mut device) = crate::domain::Device::try_from(model) {
								// Merge with network state
								device.is_connected = is_connected;
								device.is_online = is_connected;
								device.is_paired = true;
								device.connection_method = None;

								device_from_db = Some(device);
								break;
							}
						}
					}

					device_from_db.unwrap_or_else(|| network_device(&info, is_connected))
				} else {
					network_device(&info, is_connected)
				}
			} else {
				network_device(&info, is_connected)
			};

			use crate::domain::resource::EventEmitter;
			if let Err(e) = device.emit_changed(&event_bus) {
				tracing::warn!(
					device_id = %device_id,
					error = %e,
					"Failed to emit device ResourceChanged event"
				);
			}
		});
	}

	/// Load paired devices from persistence on startup
	pub async fn load_paired_devices(&mut self) -> Result<Vec<Uuid>> {
		let paired_devices = self.persistence.load_paired_devices().await?;
		self.loaded = true;
		let mut loaded_device_ids = Vec::new();

		for (device_id, persisted_device) in paired_devices {
			// Add device to registry in Paired state
			let state = DeviceState::Paired {
				info: persisted_device.device_info.clone(),
				session_keys: persisted_device.session_keys.clone(),
				paired_at: persisted_device.paired_at,
			};

			// Paired again while the store was out of reach: that pairing is newer.
			if self.paired_peer(device_id).is_some() {
				continue;
			}
			self.devices.insert(device_id, state);
			loaded_device_ids.push(device_id);
			if let Some(known) = persisted_device.known_there {
				self.known_there.insert(device_id, known);
			}
			self.note_how_paired(device_id, &persisted_device.pairing_type);

			// Restore node-to-device mapping so incoming connections can find this device
			if let Ok(node_id) = persisted_device
				.device_info
				.network_fingerprint
				.node_id
				.parse::<EndpointId>()
			{
				self.node_to_device.insert(node_id, device_id);
				self.logger
					.debug(&format!(
						"Restored node-to-device mapping for {}: {} -> {}",
						persisted_device.device_info.device_name, node_id, device_id
					))
					.await;
			} else {
				self.logger
					.warn(&format!(
						"Failed to parse node ID for device {} during load",
						persisted_device.device_info.device_name
					))
					.await;
			}

			// Cache the paired device slug for pre-library address resolution
			if let Err(e) = self
				.device_manager
				.cache_paired_device(persisted_device.device_info.device_slug.clone(), device_id)
			{
				self.logger
					.warn(&format!(
						"Failed to cache paired device slug for {}: {}",
						persisted_device.device_info.device_name, e
					))
					.await;
			}
		}

		Ok(loaded_device_ids)
	}

	/// Get devices that should auto-reconnect
	pub async fn get_auto_reconnect_devices(&self) -> Result<Vec<(Uuid, PersistedPairedDevice)>> {
		self.persistence.get_auto_reconnect_devices().await
	}

	/// Add a discovered node
	pub fn add_discovered_node(
		&mut self,
		device_id: Uuid,
		node_id: EndpointId,
		node_addr: EndpointAddr,
	) {
		let state = DeviceState::Discovered {
			node_id,
			node_addr,
			discovered_at: crate::timestamp::Timestamp::now(),
		};

		self.devices.insert(device_id, state);
		self.node_to_device.insert(node_id, device_id);
	}

	/// Start pairing process for a device
	pub fn start_pairing(
		&mut self,
		device_id: Uuid,
		node_id: EndpointId,
		session_id: Uuid,
		node_addr: EndpointAddr,
	) -> Result<()> {
		self.session_to_device.insert(session_id, device_id);

		// A device that pairs again keeps its present pairing until the new
		// one is complete, so an attempt that fails takes nothing away.
		if self.paired_peer(device_id).is_some() {
			return Ok(());
		}

		let state = DeviceState::Pairing {
			node_id,
			session_id,
			node_addr,
			started_at: crate::timestamp::Timestamp::now(),
		};

		self.devices.insert(device_id, state);
		self.node_to_device.insert(node_id, device_id);

		Ok(())
	}

	pub fn get_device_name(&self) -> Result<String> {
		let config = self.device_manager.config().map_err(|e| {
			NetworkingError::Protocol(format!("Failed to get device config: {}", e))
		})?;
		Ok(config.name)
	}

	/// Complete pairing for a device
	///
	/// The pairing is stored first. One that only lives in memory would be
	/// gone after a restart, while the other device keeps its half.
	pub async fn complete_pairing(
		&mut self,
		device_id: Uuid,
		info: DeviceInfo,
		session_keys: SessionKeys,
		relay_url: Option<String>,
		pairing_type: super::PairingType,
		vouched_by: Option<Uuid>,
		vouched_at: Option<crate::timestamp::Timestamp>,
	) -> Result<()> {
		// Parse node ID from network fingerprint
		let node_id = info
			.network_fingerprint
			.node_id
			.parse::<EndpointId>()
			.map_err(|e| {
				NetworkingError::Protocol(format!("Invalid node ID in network fingerprint: {}", e))
			})?;

		self.persistence
			.add_paired_device(
				device_id,
				info.clone(),
				session_keys.clone(),
				relay_url,
				pairing_type.clone(),
				vouched_by,
				vouched_at,
			)
			.await?;
		if let Err(e) = self
			.persistence
			.forget_ended(device_id, &node_id.to_string())
			.await
		{
			self.logger
				.warn(&format!(
					"Failed to clear the ended pairing of {}: {}",
					device_id, e
				))
				.await;
		}
		self.known_there.remove(&device_id);
		self.note_how_paired(device_id, &pairing_type);
		self.peers_receiving.remove(&device_id);
		self.unpaired_callers
			.retain(|caller| caller.node_id != node_id);

		// A device that was reinstalled pairs again from a new node. Its old
		// node must stop speaking for it, and must not be the one dialed.
		self.node_to_device
			.retain(|known, id| *id != device_id || *known == node_id);

		// Add node-to-device mapping so device can be found for messaging
		self.node_to_device.insert(node_id, device_id);
		self.logger
			.debug(&format!(
				"Added node-to-device mapping: {} -> {}",
				node_id, device_id
			))
			.await;

		let state = DeviceState::Paired {
			info: info.clone(),
			session_keys: session_keys.clone(),
			paired_at: crate::timestamp::Timestamp::now(),
		};

		self.devices.insert(device_id, state);

		// Cache the paired device slug for pre-library address resolution
		if let Err(e) = self
			.device_manager
			.cache_paired_device(info.device_slug.clone(), device_id)
		{
			self.logger
				.warn(&format!(
					"Failed to cache paired device slug for {}: {}",
					info.device_name, e
				))
				.await;
		} else if let Ok(address) = self.device_manager.get_device_slug(device_id).ok_or(()) {
			self.logger
				.debug(&format!("Cached device slug: {} -> {}", address, device_id))
				.await;
		}

		self.logger
			.info(&format!(
				"Paired device {} (slug: {}, id: {})",
				info.device_name, info.device_slug, device_id
			))
			.await;

		// Emit ResourceChanged event for UI reactivity
		self.emit_device_changed(device_id, &info, false);
		self.emit_pairings_changed(Some(device_id));

		Ok(())
	}

	/// Mark device as connected
	pub async fn mark_connected(
		&mut self,
		device_id: Uuid,
		connection: ConnectionInfo,
	) -> Result<()> {
		let current_state = self
			.devices
			.get(&device_id)
			.ok_or_else(|| NetworkingError::DeviceNotFound(device_id))?;

		let (info, session_keys): (DeviceInfo, super::SessionKeys) = match current_state {
			DeviceState::Paired {
				info, session_keys, ..
			} => (info.clone(), session_keys.clone()),
			DeviceState::Disconnected {
				info, session_keys, ..
			} => (info.clone(), session_keys.clone()),
			DeviceState::Discovered { node_id, .. } => {
				// Need device info - this shouldn't happen normally
				return Err(NetworkingError::Protocol(
					"Cannot connect to unpaired device".to_string(),
				));
			}
			DeviceState::Connected { .. } => {
				return Err(NetworkingError::Protocol(
					"Device already connected".to_string(),
				));
			}
			DeviceState::Pairing { .. } => {
				return Err(NetworkingError::Protocol(
					"Device still pairing".to_string(),
				));
			}
		};

		let state = DeviceState::Connected {
			info: info.clone(),
			connection,
			session_keys,
			connected_at: crate::timestamp::Timestamp::now(),
		};

		self.devices.insert(device_id, state);

		// Update persistence - device connected successfully
		if let Err(e) = self
			.persistence
			.update_device_connection(device_id, true, None)
			.await
		{
			self.logger
				.warn(&format!(
					"Failed to update device connection status {}: {}",
					device_id, e
				))
				.await;
		}

		// Update device online status in library database
		self.update_device_online_status(device_id, true).await;

		self.announce_connected(device_id, &info);

		Ok(())
	}

	/// Mark device as disconnected
	pub async fn mark_disconnected(
		&mut self,
		device_id: Uuid,
		reason: super::DisconnectionReason,
	) -> Result<()> {
		let current_state = self
			.devices
			.get(&device_id)
			.ok_or_else(|| NetworkingError::DeviceNotFound(device_id))?;

		let (info, session_keys) = match current_state {
			DeviceState::Connected {
				info, session_keys, ..
			} => (info.clone(), session_keys.clone()),
			DeviceState::Paired {
				info, session_keys, ..
			} => (info.clone(), session_keys.clone()),
			_ => {
				return Err(NetworkingError::Protocol(
					"Cannot disconnect device that isn't connected".to_string(),
				));
			}
		};

		let state = DeviceState::Disconnected {
			info: info.clone(),
			session_keys,
			last_seen: crate::timestamp::Timestamp::now(),
			reason,
		};

		self.devices.insert(device_id, state);

		// Update persistence - device disconnected
		if let Err(e) = self
			.persistence
			.update_device_connection(device_id, false, None)
			.await
		{
			self.logger
				.warn(&format!(
					"Failed to update device disconnection status {}: {}",
					device_id, e
				))
				.await;
		}

		// Update device online status in library database
		self.update_device_online_status(device_id, false).await;

		self.leaving.remove(&device_id);
		// Emit ResourceChanged event for UI reactivity
		self.emit_device_changed(device_id, &info, false);
		self.emit_pairings_changed(Some(device_id));

		Ok(())
	}

	/// Get device state by device ID
	pub fn get_device_state(&self, device_id: Uuid) -> Option<&DeviceState> {
		self.devices.get(&device_id)
	}

	/// Get device ID by peer ID
	pub fn get_device_by_node(&self, node_id: EndpointId) -> Option<Uuid> {
		self.node_to_device.get(&node_id).copied()
	}

	/// The paired device that owns `node_id`.
	///
	/// `get_device_by_node` also knows devices that were only discovered or
	/// that are still pairing, so it cannot decide what a peer may do.
	pub fn paired_peer_by_node(&self, node_id: EndpointId) -> Option<PairedPeer> {
		self.paired_peer(self.get_device_by_node(node_id)?)
			.filter(|peer| peer.node_id == node_id)
	}

	/// The device `device_id`, if it is paired.
	pub fn paired_peer(&self, device_id: Uuid) -> Option<PairedPeer> {
		let peer = PairedPeer::from_state(device_id, self.devices.get(&device_id)?)?;
		Some(PairedPeer {
			introduced: !self.paired_directly.contains(&device_id),
			..peer
		})
	}

	fn note_how_paired(&mut self, device_id: Uuid, how: &super::PairingType) {
		match how {
			super::PairingType::Direct => self.paired_directly.insert(device_id),
			super::PairingType::Proxied => self.paired_directly.remove(&device_id),
		};
	}

	/// Every paired device, by name.
	pub fn paired_peers(&self) -> Vec<PairedPeer> {
		let mut peers: Vec<_> = self
			.devices
			.keys()
			.filter_map(|id| self.paired_peer(*id))
			.collect();
		peers.sort_by_cached_key(|peer| (peer.device_name.to_lowercase(), peer.device_id));
		peers
	}

	/// Get device ID by session ID
	pub fn get_device_by_session(&self, session_id: Uuid) -> Option<Uuid> {
		self.session_to_device.get(&session_id).copied()
	}

	/// Get all devices with their IDs and states
	pub fn get_all_devices(&self) -> Vec<(Uuid, DeviceState)> {
		self.devices
			.iter()
			.map(|(id, state)| (*id, state.clone()))
			.collect()
	}

	/// Get all connected devices
	pub fn get_connected_devices(&self) -> Vec<DeviceInfo> {
		self.devices
			.values()
			.filter_map(|state| match state {
				DeviceState::Connected { info, .. } => Some(info.clone()),
				_ => None,
			})
			.collect()
	}

	/// Get all paired devices (including disconnected)
	pub fn get_paired_devices(&self) -> Vec<DeviceInfo> {
		self.devices
			.values()
			.filter_map(|state| match state {
				DeviceState::Paired { info, .. } => Some(info.clone()),
				DeviceState::Connected { info, .. } => Some(info.clone()),
				DeviceState::Disconnected { info, .. } => Some(info.clone()),
				_ => None,
			})
			.collect()
	}

	/// Remove a device from the registry
	pub fn remove_device(&mut self, device_id: Uuid) -> Result<()> {
		if let Some(state) = self.devices.remove(&device_id) {
			// Clean up node-to-device mappings for all states
			match &state {
				DeviceState::Discovered { node_id, .. } | DeviceState::Pairing { node_id, .. } => {
					self.node_to_device.remove(node_id);
				}
				DeviceState::Paired { info, .. }
				| DeviceState::Connected { info, .. }
				| DeviceState::Disconnected { info, .. } => {
					// Extract node ID from network fingerprint and clean up mapping
					if let Ok(node_id) =
						info.network_fingerprint.node_id.parse::<iroh::EndpointId>()
					{
						self.node_to_device.remove(&node_id);
					}
				}
			}

			// Clean up session-to-device mapping for pairing state
			if let DeviceState::Pairing { session_id, .. } = &state {
				self.session_to_device.remove(session_id);
			}
		}

		Ok(())
	}

	/// Remove a paired device from persistence
	pub async fn remove_paired_device(&self, device_id: Uuid) -> Result<bool> {
		self.persistence.remove_paired_device(device_id).await
	}

	/// Get persisted paired device info
	pub async fn get_persisted_device(
		&self,
		device_id: Uuid,
	) -> Result<Option<PersistedPairedDevice>> {
		self.persistence.get_paired_device(device_id).await
	}

	/// Get peer ID for a device
	pub fn get_node_by_device(&self, device_id: Uuid) -> Option<EndpointId> {
		// Look through node_to_device map in reverse
		for (node_id, &dev_id) in &self.node_to_device {
			if dev_id == device_id {
				// Found node for device
				return Some(*node_id);
			}
		}
		// No peer found for device - check node_to_device mappings
		None
	}

	/// Get node ID for a device (alias for get_node_by_device)
	pub fn get_node_id_for_device(&self, device_id: Uuid) -> Option<EndpointId> {
		self.get_node_by_device(device_id)
	}

	/// Whether a device counts as connected. This is the state every client
	/// shows; it outlives a lost connection by a few seconds (see
	/// [`super::super::core::liveness`]).
	pub fn is_connected(&self, device_id: Uuid) -> bool {
		matches!(
			self.devices.get(&device_id),
			Some(DeviceState::Connected { .. })
		)
	}

	/// Whether iroh has an active route to a device at this moment.
	///
	/// Sync and vouching ask this before they send. For what a person sees, use
	/// [`Self::is_connected`].
	///
	/// Returns true if:
	/// - Device UUID is mapped to an EndpointId
	/// - Iroh reports latency for the connection (indicating active connection)
	pub async fn is_node_connected(&self, endpoint: &iroh::Endpoint, device_id: Uuid) -> bool {
		// Get EndpointId for this device
		let node_id = match self.get_node_id_for_device(device_id) {
			Some(id) => id,
			None => return false,
		};

		// iroh 0.98 removed Endpoint::latency(); an active transport address is now the
		// equivalent signal that a usable path to the remote exists.
		let Some(remote_info) = endpoint.remote_info(node_id).await else {
			return false;
		};

		let connected = remote_info
			.addrs()
			.any(|addr| matches!(addr.usage(), iroh::endpoint::TransportAddrUsage::Active));

		connected
	}

	/// Get device UUID from node ID
	pub fn get_device_by_node_id(&self, node_id: EndpointId) -> Option<Uuid> {
		self.node_to_device.get(&node_id).copied()
	}

	/// Tells clients and the peer that a device is connected now.
	fn announce_connected(&mut self, device_id: Uuid, info: &DeviceInfo) {
		self.leaving.remove(&device_id);
		self.emit_device_changed(device_id, info, true);
		self.emit_pairings_changed(Some(device_id));
		self.notify(PeerNotice::Connected(device_id));
	}

	/// Notes the route to a device with a live connection. Returns whether the
	/// device was not connected before.
	pub async fn update_link(&mut self, device_id: Uuid, node_id: EndpointId, link: Link) -> bool {
		let now = std::time::Instant::now();
		if let Some(DeviceState::Connected { connection, .. }) = self.devices.get_mut(&device_id) {
			let before = connection.method;
			connection.update(link, now);
			// The latency always moves, and no client waits for it.
			if connection.method != before {
				self.emit_pairings_changed(Some(device_id));
			}
			return false;
		}
		if self.set_device_connected(device_id, node_id).await.is_err() {
			// Not paired yet.
			return false;
		}
		if let Some(DeviceState::Connected { connection, .. }) = self.devices.get_mut(&device_id) {
			connection.update(link, now);
		}
		true
	}

	/// Get session keys for a device
	pub fn get_session_keys(&self, device_id: Uuid) -> Option<super::SessionKeys> {
		match self.devices.get(&device_id) {
			Some(DeviceState::Paired { session_keys, .. }) => {
				// Found session keys for paired device
				Some(session_keys.clone())
			}
			Some(DeviceState::Connected { session_keys, .. }) => {
				// Found session keys for connected device
				Some(session_keys.clone())
			}
			Some(DeviceState::Disconnected { session_keys, .. }) => {
				// Found session keys for disconnected device (session keys are preserved after disconnect)
				Some(session_keys.clone())
			}
			_ => {
				// Device not found or in a state without session keys (Discovered, Pairing)
				None
			}
		}
	}

	/// Get all currently connected peer IDs
	pub fn get_connected_nodes(&self) -> Vec<EndpointId> {
		self.node_to_device.keys().cloned().collect()
	}

	/// Get our local device info
	pub fn get_local_device_info(&self) -> Result<DeviceInfo> {
		let device_id = self
			.device_manager
			.device_id()
			.map_err(|e| NetworkingError::Protocol(format!("Failed to get device ID: {}", e)))?;

		let config = self.device_manager.config().map_err(|e| {
			NetworkingError::Protocol(format!("Failed to get device config: {}", e))
		})?;
		let device_type = match config.form_factor.as_deref() {
			Some("Laptop") => super::DeviceType::Laptop,
			Some("Mobile" | "Tablet") => super::DeviceType::Mobile,
			Some("Server") => super::DeviceType::Server,
			_ => super::DeviceType::Desktop,
		};

		Ok(DeviceInfo {
			device_id,
			device_name: config.name,
			device_slug: config.slug,
			device_type,
			os_version: std::env::consts::OS.to_string(),
			app_version: env!("CARGO_PKG_VERSION").to_string(),
			network_fingerprint: crate::service::network::utils::identity::NetworkFingerprint {
				node_id: "placeholder".to_string(), // Will be filled in by caller
				public_key_hash: "placeholder".to_string(),
			},
			last_seen: crate::timestamp::Timestamp::now(),
		})
	}

	/// Clean up expired sessions and old disconnected devices
	pub fn cleanup_expired(&mut self) {
		let now = crate::timestamp::Timestamp::now();
		let mut to_remove = Vec::new();
		let mut session_mappings_to_remove = Vec::new();

		for (device_id, state) in &self.devices {
			match state {
				DeviceState::Pairing {
					started_at,
					session_id,
					..
				} => {
					// Remove pairing sessions older than 10 minutes
					if now.signed_duration_since(*started_at).whole_minutes() > 10 {
						to_remove.push(*device_id);
						session_mappings_to_remove.push(*session_id);
					}
				}
				DeviceState::Paired { paired_at, .. } => {
					// Remove session mappings for paired devices older than 1 hour
					// (pairing completed successfully, no need to keep session mapping)
					if now.signed_duration_since(*paired_at).whole_hours() > 1 {
						// Find session ID to remove
						for (session_id, &dev_id) in &self.session_to_device {
							if dev_id == *device_id {
								session_mappings_to_remove.push(*session_id);
							}
						}
					}
				}
				DeviceState::Connected { .. } => {
					// Remove session mappings for connected devices
					// (no longer needed for active connections)
					for (session_id, &dev_id) in &self.session_to_device {
						if dev_id == *device_id {
							session_mappings_to_remove.push(*session_id);
						}
					}
				}
				DeviceState::Disconnected { last_seen, .. } => {
					// Remove disconnected devices older than 7 days
					if now.signed_duration_since(*last_seen).whole_days() > 7 {
						to_remove.push(*device_id);
					}
				}
				_ => {}
			}
		}

		// Remove expired devices
		for device_id in to_remove {
			let _ = self.remove_device(device_id);
		}

		// Remove expired session mappings
		for session_id in session_mappings_to_remove {
			self.session_to_device.remove(&session_id);
		}
	}

	/// Set a device as connected with its node ID. Returns whether it was not.
	pub async fn set_device_connected(
		&mut self,
		device_id: Uuid,
		node_id: EndpointId,
	) -> Result<bool> {
		// Update the node_to_device mapping
		self.node_to_device.insert(node_id, device_id);

		// Extract info from current state for event emission
		let info_for_event: Option<DeviceInfo> = {
			let current_state = self
				.devices
				.get(&device_id)
				.ok_or_else(|| NetworkingError::DeviceNotFound(device_id))?;

			match current_state {
				DeviceState::Paired {
					info, session_keys, ..
				} => {
					let info_clone = info.clone();
					let state = DeviceState::Connected {
						info: info.clone(),
						session_keys: session_keys.clone(),
						connected_at: crate::timestamp::Timestamp::now(),
						connection: ConnectionInfo::default(),
					};
					self.devices.insert(device_id, state);

					if let Err(e) = self
						.persistence
						.update_device_connection(device_id, true, None)
						.await
					{
						self.logger
							.warn(&format!("Failed to update device connection info: {}", e))
							.await;
					}

					Some(info_clone)
				}
				DeviceState::Connected { .. } => {
					None // No state change
				}
				DeviceState::Disconnected {
					info, session_keys, ..
				} => {
					let info_clone = info.clone();
					let state = DeviceState::Connected {
						info: info.clone(),
						session_keys: session_keys.clone(),
						connected_at: crate::timestamp::Timestamp::now(),
						connection: ConnectionInfo::default(),
					};
					self.devices.insert(device_id, state);

					if let Err(e) = self
						.persistence
						.update_device_connection(device_id, true, None)
						.await
					{
						self.logger
							.warn(&format!("Failed to update device connection info: {}", e))
							.await;
					}

					Some(info_clone)
				}
				_ => {
					return Err(NetworkingError::Protocol(
						"Device must be paired before connecting".to_string(),
					));
				}
			}
		};

		// After releasing the borrow
		let changed = info_for_event.is_some();
		if let Some(info) = info_for_event {
			self.update_device_online_status(device_id, true).await;
			self.announce_connected(device_id, &info);
		}

		Ok(changed)
	}
}

#[cfg(test)]
pub(crate) mod tests {
	use super::*;
	use crate::service::network::device::DeviceType;
	use crate::service::network::protocol::PeerDeviceInfo;
	use crate::service::network::utils::identity::NetworkFingerprint;
	use crate::service::network::utils::SilentLogger;
	use tempfile::TempDir;

	pub(crate) fn test_registry() -> (DeviceRegistry, TempDir) {
		let temp_dir = TempDir::new().unwrap();
		let key_manager = Arc::new(
			KeyManager::new_with_fallback(
				temp_dir.path().to_path_buf(),
				Some(temp_dir.path().join("device_key")),
			)
			.unwrap(),
		);
		let device_manager = Arc::new(
			DeviceManager::init(&temp_dir.path().to_path_buf(), key_manager.clone(), None).unwrap(),
		);
		(
			DeviceRegistry::new(device_manager, key_manager, Arc::new(SilentLogger)),
			temp_dir,
		)
	}

	/// Pairs a device the way the Moto G7 of MOB-013 was stored: placeholder
	/// name and the wrong type.
	pub(crate) async fn pair_stale_phone(registry: &mut DeviceRegistry) -> (Uuid, EndpointId) {
		let device_id = Uuid::new_v4();
		let node_id = iroh::SecretKey::generate().public();
		let info = DeviceInfo {
			device_id,
			device_name: "WingDrive Mobile".to_string(),
			device_slug: "wingdrive-mobile".to_string(),
			device_type: DeviceType::Desktop,
			os_version: "android".to_string(),
			app_version: "2.1.0".to_string(),
			network_fingerprint: NetworkFingerprint {
				node_id: node_id.to_string(),
				public_key_hash: "hash".to_string(),
			},
			last_seen: crate::timestamp::Timestamp::now(),
		};
		registry
			.complete_pairing(
				device_id,
				info,
				SessionKeys::from_shared_secret(vec![7; 32]),
				None,
				crate::service::network::device::PairingType::Direct,
				None,
				None,
			)
			.await
			.unwrap();
		(device_id, node_id)
	}

	pub(crate) fn renamed_phone() -> PeerDeviceInfo {
		PeerDeviceInfo {
			device_name: "motorola moto g(7)".to_string(),
			device_slug: "motorola-moto-g-7".to_string(),
			device_type: DeviceType::Mobile,
			os_version: "android".to_string(),
			app_version: "3.0.1".to_string(),
			receiving: None,
		}
	}

	fn stored_info(registry: &DeviceRegistry, device_id: Uuid) -> DeviceInfo {
		match registry.get_device_state(device_id) {
			Some(
				DeviceState::Paired { info, .. }
				| DeviceState::Connected { info, .. }
				| DeviceState::Disconnected { info, .. },
			) => info.clone(),
			other => panic!("device is not paired: {other:?}"),
		}
	}

	#[tokio::test]
	async fn peer_info_update_replaces_the_stored_copy_everywhere() {
		let (mut registry, _dir) = test_registry();
		let (device_id, node_id) = pair_stale_phone(&mut registry).await;

		assert!(registry
			.update_peer_info(device_id, &renamed_phone())
			.await
			.unwrap());

		let info = stored_info(&registry, device_id);
		assert_eq!(PeerDeviceInfo::from(&info), renamed_phone());
		// Identity is not the peer's to change.
		assert_eq!(info.device_id, device_id);
		assert_eq!(info.network_fingerprint.node_id, node_id.to_string());

		let persisted = registry
			.get_persisted_device(device_id)
			.await
			.unwrap()
			.unwrap();
		assert_eq!(
			PeerDeviceInfo::from(&persisted.device_info),
			renamed_phone()
		);
		assert_eq!(
			registry
				.device_manager
				.get_device_slug(device_id)
				.as_deref(),
			Some("motorola-moto-g-7")
		);
		assert_eq!(
			registry.device_manager.resolve_by_slug("wingdrive-mobile"),
			None
		);

		// The same description again changes nothing.
		assert!(!registry
			.update_peer_info(device_id, &renamed_phone())
			.await
			.unwrap());
	}

	#[tokio::test]
	async fn peer_info_update_survives_a_restart() {
		let (mut registry, dir) = test_registry();
		let (device_id, _) = pair_stale_phone(&mut registry).await;
		registry
			.update_peer_info(device_id, &renamed_phone())
			.await
			.unwrap();
		let persistence = registry.persistence();
		drop(registry);

		let loaded = persistence.load_paired_devices().await.unwrap();
		assert_eq!(
			PeerDeviceInfo::from(&loaded[&device_id].device_info),
			renamed_phone()
		);
		drop(dir);
	}

	#[tokio::test]
	async fn invalid_or_unknown_peer_info_is_refused() {
		let (mut registry, _dir) = test_registry();
		let (device_id, _) = pair_stale_phone(&mut registry).await;

		let mut blank = renamed_phone();
		blank.device_name = String::new();
		assert!(registry.update_peer_info(device_id, &blank).await.is_err());
		assert_eq!(
			stored_info(&registry, device_id).device_name,
			"WingDrive Mobile"
		);

		assert!(matches!(
			registry
				.update_peer_info(Uuid::new_v4(), &renamed_phone())
				.await,
			Err(NetworkingError::DeviceNotFound(_))
		));
	}

	#[tokio::test]
	async fn a_new_name_reaches_the_peers_that_are_connected() {
		let (mut registry, _dir) = test_registry();
		let (phone, node_id) = pair_stale_phone(&mut registry).await;
		let (notifier, mut notices) = tokio::sync::mpsc::unbounded_channel();
		registry.set_peer_notifier(notifier);
		registry.describe_again();
		assert!(notices.try_recv().is_err(), "an absent peer hears it later");

		registry.set_device_connected(phone, node_id).await.unwrap();
		while notices.try_recv().is_ok() {}
		registry.describe_again();
		assert_eq!(notices.try_recv().unwrap(), PeerNotice::Connected(phone));
	}

	#[tokio::test]
	async fn every_transition_to_connected_is_announced() {
		let (mut registry, _dir) = test_registry();
		let (notifier, mut connected) = tokio::sync::mpsc::unbounded_channel();
		registry.set_peer_notifier(notifier);
		let (device_id, node_id) = pair_stale_phone(&mut registry).await;
		assert!(
			connected.try_recv().is_err(),
			"pairing alone is not a connection"
		);

		registry
			.set_device_connected(device_id, node_id)
			.await
			.unwrap();
		assert_eq!(
			connected.try_recv().unwrap(),
			PeerNotice::Connected(device_id)
		);
		// Already connected: nothing new to announce.
		registry
			.set_device_connected(device_id, node_id)
			.await
			.unwrap();
		assert!(connected.try_recv().is_err());

		registry
			.mark_disconnected(
				device_id,
				crate::service::network::device::DisconnectionReason::ConnectionLost,
			)
			.await
			.unwrap();
		assert!(
			registry
				.update_link(device_id, node_id, Link::default())
				.await
		);
		assert!(
			!registry
				.update_link(device_id, node_id, Link::default())
				.await
		);
		assert_eq!(
			connected.try_recv().unwrap(),
			PeerNotice::Connected(device_id)
		);

		registry
			.mark_disconnected(
				device_id,
				crate::service::network::device::DisconnectionReason::ConnectionLost,
			)
			.await
			.unwrap();
		registry
			.mark_connected(device_id, ConnectionInfo::default())
			.await
			.unwrap();
		assert_eq!(
			connected.try_recv().unwrap(),
			PeerNotice::Connected(device_id)
		);
	}

	#[tokio::test]
	async fn forgetting_a_pairing_clears_memory_cache_and_storage() {
		let (mut registry, _dir) = test_registry();
		let (device_id, node_id) = pair_stale_phone(&mut registry).await;

		assert!(registry.forget_paired_device(device_id).await.unwrap());

		assert!(registry.get_device_state(device_id).is_none());
		assert_eq!(registry.get_device_by_node(node_id), None);
		assert_eq!(registry.device_manager.get_device_slug(device_id), None);
		assert!(registry
			.get_persisted_device(device_id)
			.await
			.unwrap()
			.is_none());
		// A second removal finds nothing, and says so.
		assert!(!registry.forget_paired_device(device_id).await.unwrap());
	}

	#[tokio::test]
	async fn only_a_finished_pairing_makes_a_peer_and_a_new_one_replaces_it() {
		let (mut registry, _dir) = test_registry();
		let seen_node = iroh::SecretKey::generate().public();
		registry.add_discovered_node(Uuid::new_v4(), seen_node, EndpointAddr::new(seen_node));
		let pairing_node = iroh::SecretKey::generate().public();
		registry
			.start_pairing(
				Uuid::new_v4(),
				pairing_node,
				Uuid::new_v4(),
				EndpointAddr::new(pairing_node),
			)
			.unwrap();
		assert!(registry.paired_peer_by_node(seen_node).is_none());
		assert!(registry.paired_peer_by_node(pairing_node).is_none());
		assert!(registry.paired_peers().is_empty());

		let (phone, old_node) = pair_stale_phone(&mut registry).await;
		let first = registry.paired_peer_by_node(old_node).unwrap();
		assert_eq!(first.device_id, phone);
		assert_eq!(registry.paired_peers(), [first.clone()]);

		// The same device, reinstalled.
		let new_node = iroh::SecretKey::generate().public();
		let mut info = stored_info(&registry, phone);
		info.network_fingerprint.node_id = new_node.to_string();
		registry
			.complete_pairing(
				phone,
				info,
				SessionKeys::from_shared_secret(vec![8; 32]),
				None,
				crate::service::network::device::PairingType::Direct,
				None,
				None,
			)
			.await
			.unwrap();
		assert!(registry.paired_peer_by_node(old_node).is_none());
		assert_eq!(registry.get_node_by_device(phone), Some(new_node));
		let second = registry.paired_peer_by_node(new_node).unwrap();
		assert_ne!(second.pairing_id, first.pairing_id);
	}

	#[tokio::test]
	async fn device_states_follow_discovery_pairing_and_connections() {
		use crate::service::network::device::DisconnectionReason;
		let (mut registry, _dir) = test_registry();
		let connection = || ConnectionInfo {
			latency_ms: Some(3),
			..Default::default()
		};

		// A discovered node is known by node but cannot connect or disconnect yet.
		let seen = Uuid::new_v4();
		let seen_node = iroh::SecretKey::generate().public();
		registry.add_discovered_node(seen, seen_node, EndpointAddr::new(seen_node));
		assert_eq!(registry.get_device_by_node(seen_node), Some(seen));
		assert_eq!(registry.get_node_by_device(seen), Some(seen_node));
		assert!(registry.get_session_keys(seen).is_none());
		assert!(registry.mark_connected(seen, connection()).await.is_err());
		assert!(registry
			.mark_disconnected(seen, DisconnectionReason::UserInitiated)
			.await
			.is_err());

		// A pairing in progress is found by its session and expires after ten minutes.
		let pairing = Uuid::new_v4();
		let pairing_node = iroh::SecretKey::generate().public();
		let session = Uuid::new_v4();
		registry
			.start_pairing(
				pairing,
				pairing_node,
				session,
				EndpointAddr::new(pairing_node),
			)
			.unwrap();
		assert_eq!(registry.get_device_by_session(session), Some(pairing));
		assert!(registry
			.mark_connected(pairing, connection())
			.await
			.is_err());
		assert!(registry
			.mark_connected(Uuid::new_v4(), connection())
			.await
			.is_err());
		assert!(registry
			.mark_disconnected(Uuid::new_v4(), DisconnectionReason::UserInitiated)
			.await
			.is_err());

		// A paired device connects once, disconnects and keeps its keys.
		let (phone, phone_node) = pair_stale_phone(&mut registry).await;
		assert!(registry.get_session_keys(phone).is_some());
		assert_eq!(registry.get_paired_devices().len(), 1);
		assert!(registry.get_connected_devices().is_empty());
		registry.mark_connected(phone, connection()).await.unwrap();
		assert!(registry.get_session_keys(phone).is_some());
		assert_eq!(registry.get_connected_devices().len(), 1);
		assert!(registry.mark_connected(phone, connection()).await.is_err());
		registry
			.mark_disconnected(phone, DisconnectionReason::NetworkError("gone".into()))
			.await
			.unwrap();
		assert!(matches!(
			registry.get_device_state(phone),
			Some(DeviceState::Disconnected { .. })
		));
		assert!(registry.get_session_keys(phone).is_some());
		assert_eq!(registry.get_paired_devices().len(), 1);
		assert!(registry.get_connected_nodes().contains(&phone_node));
		registry.mark_connected(phone, connection()).await.unwrap();
		registry
			.mark_disconnected(phone, DisconnectionReason::UserInitiated)
			.await
			.unwrap();
		assert_eq!(registry.get_all_devices().len(), 3);

		// Cleanup drops stale pairings and week-old disconnections, keeping the rest.
		if let Some(DeviceState::Pairing { started_at, .. }) = registry.devices.get_mut(&pairing) {
			*started_at = crate::timestamp::Timestamp::now() - ::time::Duration::minutes(11);
		}
		registry.cleanup_expired();
		assert!(registry.get_device_state(pairing).is_none());
		assert_eq!(registry.get_device_by_session(session), None);
		assert!(registry.get_device_state(phone).is_some());
		if let Some(DeviceState::Disconnected { last_seen, .. }) = registry.devices.get_mut(&phone)
		{
			*last_seen = crate::timestamp::Timestamp::now() - ::time::Duration::days(8);
		}
		registry.cleanup_expired();
		assert!(registry.get_device_state(phone).is_none());
		assert_eq!(registry.get_device_by_node(phone_node), None);
		registry.remove_device(seen).unwrap();
		assert_eq!(registry.get_device_by_node(seen_node), None);
		assert!(registry.get_all_devices().is_empty());

		let local = registry.get_local_device_info().unwrap();
		assert_eq!(local.device_name, registry.get_device_name().unwrap());
		assert_eq!(local.app_version, env!("CARGO_PKG_VERSION"));
	}

	#[tokio::test]
	async fn what_a_peer_says_about_the_pairing_lasts_until_the_next_one() {
		let (mut registry, _dir) = test_registry();
		let bus = Arc::new(EventBus::default());
		registry.set_event_bus(bus.clone());
		let (phone, node) = pair_stale_phone(&mut registry).await;
		let mut events = bus.subscribe();
		let mut told = move || {
			std::iter::from_fn(|| events.try_recv().ok())
				.filter(|event| {
					matches!(
						event,
						crate::infra::event::Event::PairedDevicesChanged { .. }
					)
				})
				.count()
		};
		assert_eq!(registry.known_there(phone), None);

		let pairing = registry.paired_peer(phone).unwrap().pairing_id;
		registry.set_known_there(phone, &pairing, false).await;
		registry.set_known_there(phone, &pairing, false).await;
		assert_eq!(registry.known_there(phone), Some(false));
		assert_eq!(told(), 1);
		let stored = registry.get_persisted_device(phone).await.unwrap().unwrap();
		assert_eq!(stored.known_there, Some(false));

		// An attempt to pair again that does not finish changes nothing.
		let other = iroh::SecretKey::generate().public();
		registry
			.start_pairing(phone, other, Uuid::new_v4(), EndpointAddr::new(other))
			.unwrap();
		assert_eq!(registry.paired_peer_by_node(node).unwrap().device_id, phone);
		assert_eq!(registry.get_device_by_node(other), None);

		let info = stored_info(&registry, phone);
		registry
			.complete_pairing(
				phone,
				info,
				SessionKeys::from_shared_secret(vec![8; 32]),
				None,
				crate::service::network::device::PairingType::Direct,
				None,
				None,
			)
			.await
			.unwrap();
		assert_eq!(registry.known_there(phone), None);
		// An answer about the old pairing comes too late.
		registry.set_known_there(phone, &pairing, false).await;
		assert_eq!(registry.known_there(phone), None);
	}

	#[tokio::test]
	async fn an_unpaired_caller_is_listed_or_told_that_its_pairing_ended() {
		let (mut registry, _dir) = test_registry();
		let (notifier, mut notices) = tokio::sync::mpsc::unbounded_channel();
		registry.set_peer_notifier(notifier);
		let stranger = iroh::SecretKey::generate().public();
		registry.note_unpaired_caller(stranger, None).await;
		assert_eq!(registry.unpaired_callers().count(), 0);
		let mut bad = renamed_phone();
		bad.device_name = "a\nb".into();
		registry.note_unpaired_caller(stranger, Some(&bad)).await;
		assert_eq!(registry.unpaired_callers().count(), 0);

		for _ in 0..2 {
			registry
				.note_unpaired_caller(stranger, Some(&renamed_phone()))
				.await;
		}
		assert_eq!(registry.unpaired_callers().count(), 1);
		assert!(registry.paired_peers().is_empty());
		assert_eq!(registry.get_device_by_node(stranger), None);
		for _ in 0..MAX_UNPAIRED_CALLERS {
			let node = iroh::SecretKey::generate().public();
			registry
				.note_unpaired_caller(node, Some(&renamed_phone()))
				.await;
		}
		assert_eq!(registry.unpaired_callers().count(), MAX_UNPAIRED_CALLERS);
		assert!(registry.unpaired_callers().all(|c| c.node_id != stranger));
		registry.unpaired_callers[0].last_seen =
			crate::timestamp::Timestamp::now() - UNPAIRED_CALLER_TTL;
		assert_eq!(
			registry.unpaired_callers().count(),
			MAX_UNPAIRED_CALLERS - 1
		);
		assert!(notices.try_recv().is_err());

		// Ended here while the phone was away: the phone hears it, the user does not.
		let (phone, node) = pair_stale_phone(&mut registry).await;
		registry.forget_paired_device(phone).await.unwrap();
		registry
			.persistence()
			.remember_ended(phone, node.to_string())
			.await
			.unwrap();
		registry
			.note_unpaired_caller(node, Some(&renamed_phone()))
			.await;
		assert_eq!(notices.try_recv().unwrap(), PeerNotice::PairingEnded(node));
		assert!(registry.unpaired_callers().all(|c| c.node_id != node));
		registry.ended_pairing_told(node).await.unwrap();
		registry
			.note_unpaired_caller(node, Some(&renamed_phone()))
			.await;
		assert!(registry.unpaired_callers().any(|c| c.node_id == node));
	}
}
