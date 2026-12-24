//! Persistence for paired devices and their connection info

use super::{DeviceInfo, SessionKeys};
use crate::crypto::key_manager::{KeyManager, KeyManagerError};
use crate::service::network::{NetworkingError, Result};

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::Arc;
use tracing::debug;
use uuid::Uuid;

/// Pairing type for a device relationship
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum PairingType {
	Direct,
	Proxied,
}

impl Default for PairingType {
	fn default() -> Self {
		Self::Direct
	}
}

/// Persisted paired device data (plain data structure)
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PersistedPairedDevice {
	pub device_info: DeviceInfo,
	pub session_keys: SessionKeys,
	pub paired_at: crate::timestamp::Timestamp,
	pub last_connected_at: Option<crate::timestamp::Timestamp>,
	pub connection_attempts: u32,
	pub trust_level: TrustLevel,
	/// Cached relay URL for reconnection optimization (discovered via pkarr or connection)
	#[serde(default)]
	pub relay_url: Option<String>,
	#[serde(default)]
	pub pairing_type: PairingType,
	#[serde(default)]
	pub vouched_by: Option<Uuid>,
	#[serde(default)]
	pub vouched_at: Option<crate::timestamp::Timestamp>,
	/// Whether the peer still has this pairing, as it last said itself.
	#[serde(default)]
	pub known_there: Option<bool>,
}

/// A pairing this device ended while the peer could not be told.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EndedPairing {
	pub device_id: Uuid,
	pub node_id: String,
	pub ended_at: crate::timestamp::Timestamp,
}

/// What the store holds under one key.
enum Stored<T> {
	Value(T),
	Missing,
	/// Written with another key, or damaged. Reading it again will not help.
	Unreadable,
}

/// How many peers can wait to hear that their pairing ended.
const MAX_ENDED_PAIRINGS: usize = 64;

/// Trust level for persistent connections
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum TrustLevel {
	/// Device was manually paired and should auto-reconnect
	Trusted,
	/// Device connection failed multiple times, deprioritize
	Unreliable,
	/// Device manually disconnected, don't auto-reconnect
	Blocked,
}

impl Default for TrustLevel {
	fn default() -> Self {
		Self::Trusted
	}
}

/// Device persistence manager
///
/// Every change reads and writes the records it is about, one change at a
/// time. A record that cannot be read right now stays in the list: dropping it
/// would end a pairing that the other device still has.
#[derive(Clone)]
pub struct DevicePersistence {
	key_manager: Arc<KeyManager>,
	/// Held for each change. Shared by clones, which work without the registry lock.
	changes: Arc<tokio::sync::Mutex<()>>,
}

impl DevicePersistence {
	/// Create a new device persistence manager
	pub fn new(key_manager: Arc<KeyManager>) -> Self {
		Self {
			key_manager,
			changes: Arc::default(),
		}
	}

	/// Generate key for a paired device
	fn device_key(device_id: impl std::fmt::Display) -> String {
		format!("paired_device_{}", device_id)
	}

	/// Key for the list of all paired device IDs
	const DEVICE_LIST_KEY: &'static str = "paired_devices_list";

	/// Key for the pairings that ended without the peer knowing
	const ENDED_KEY: &'static str = "ended_pairings";

	/// Reads a stored value.
	///
	/// An error means the store or its key is out of reach at the moment, for
	/// example while a phone is locked. It never means that nothing is stored.
	async fn read<T: serde::de::DeserializeOwned>(&self, key: &str) -> Result<Stored<T>> {
		match self.key_manager.get_secret(key).await {
			Ok(data) => Ok(match serde_json::from_slice(&data) {
				Ok(value) => Stored::Value(value),
				Err(e) => {
					tracing::error!("Stored value {key} is damaged: {e}");
					Stored::Unreadable
				}
			}),
			Err(KeyManagerError::KeyNotFound(_)) => Ok(Stored::Missing),
			Err(KeyManagerError::Decryption(e)) => {
				tracing::error!("Stored value {key} cannot be decrypted: {e}");
				Ok(Stored::Unreadable)
			}
			Err(e) => Err(NetworkingError::Protocol(format!(
				"Failed to read {key}: {e}"
			))),
		}
	}

	async fn write<T: Serialize + ?Sized>(&self, key: &str, value: &T) -> Result<()> {
		let data = serde_json::to_vec(value)?;
		self.key_manager
			.set_secret(key, &data)
			.await
			.map_err(|e| NetworkingError::Protocol(format!("Failed to save {key}: {e}")))
	}

	/// Get list of paired device IDs
	async fn get_device_list(&self) -> Result<Vec<Uuid>> {
		match self.read(Self::DEVICE_LIST_KEY).await? {
			Stored::Value(device_ids) => Ok(device_ids),
			Stored::Missing => Ok(Vec::new()),
			// Each record has its own key, so the list can be built again.
			Stored::Unreadable => {
				let prefix = Self::device_key("");
				let names = self.key_manager.secret_names(&prefix).await;
				let names = names.map_err(|e| {
					NetworkingError::Protocol(format!("Failed to list paired devices: {e}"))
				})?;
				Ok(names
					.iter()
					.filter_map(|name| name.strip_prefix(&prefix)?.parse().ok())
					.collect())
			}
		}
	}

	/// Changes one stored record. Returns `false` when there is none.
	async fn change_device(
		&self,
		device_id: Uuid,
		change: impl FnOnce(&mut PersistedPairedDevice),
	) -> Result<bool> {
		let _change = self.changes.lock().await;
		if !self.get_device_list().await?.contains(&device_id) {
			return Ok(false);
		}
		let key = Self::device_key(device_id);
		let Stored::Value(mut device) = self.read::<PersistedPairedDevice>(&key).await? else {
			return Ok(false);
		};
		change(&mut device);
		self.write(&key, &device).await?;
		Ok(true)
	}

	/// Load paired devices from key manager (decrypt)
	///
	/// Fails when the store is out of reach, so that nobody takes a locked
	/// store for an empty one. A record that is damaged is left out.
	pub async fn load_paired_devices(&self) -> Result<HashMap<Uuid, PersistedPairedDevice>> {
		let device_ids = self.get_device_list().await?;
		let mut devices = HashMap::new();

		for device_id in device_ids {
			let Stored::Value(device) = self
				.read::<PersistedPairedDevice>(&Self::device_key(device_id))
				.await?
			else {
				tracing::error!("No readable record for paired device {}", device_id);
				continue;
			};
			if device.session_keys.is_expired() {
				tracing::warn!("Device {} has expired session keys, skipping", device_id);
				continue;
			}
			// Validate that send_key and receive_key are different
			if device.session_keys.send_key == device.session_keys.receive_key {
				tracing::error!(
					"Device {} has IDENTICAL send_key and receive_key - corrupted pairing! Re-pair this device.",
					device_id
				);
				// Skip loading this device - it's unusable
				continue;
			}
			devices.insert(device_id, device);
		}

		tracing::debug!("Loaded {} paired devices from persistence", devices.len());
		Ok(devices)
	}

	/// Add a newly paired device
	pub async fn add_paired_device(
		&self,
		device_id: Uuid,
		device_info: DeviceInfo,
		session_keys: SessionKeys,
		relay_url: Option<String>,
		pairing_type: PairingType,
		vouched_by: Option<Uuid>,
		vouched_at: Option<crate::timestamp::Timestamp>,
	) -> Result<()> {
		let paired_device = PersistedPairedDevice {
			device_info,
			session_keys,
			paired_at: crate::timestamp::Timestamp::now(),
			last_connected_at: None,
			connection_attempts: 0,
			trust_level: TrustLevel::Trusted,
			relay_url,
			pairing_type,
			vouched_by,
			vouched_at,
			known_there: None,
		};

		let _change = self.changes.lock().await;
		let mut device_ids = self.get_device_list().await?;
		self.write(&Self::device_key(device_id), &paired_device)
			.await?;
		if !device_ids.contains(&device_id) {
			device_ids.push(device_id);
			self.write(Self::DEVICE_LIST_KEY, &device_ids).await?;
		}
		Ok(())
	}

	/// Update connection info for a device
	pub async fn update_device_connection(
		&self,
		device_id: Uuid,
		connected: bool,
		addresses: Option<Vec<String>>,
	) -> Result<()> {
		self.change_device(device_id, |device| {
			if connected {
				device.last_connected_at = Some(crate::timestamp::Timestamp::now());
				device.connection_attempts = 0; // Reset on successful connection

				// Restore trust to Trusted on successful connection
				if matches!(device.trust_level, TrustLevel::Unreliable) {
					device.trust_level = TrustLevel::Trusted;
				}
			} else {
				device.connection_attempts += 1;

				// Mark as unreliable after 5 failed attempts
				if device.connection_attempts >= 5
					&& !matches!(device.trust_level, TrustLevel::Blocked)
				{
					device.trust_level = TrustLevel::Unreliable;
				}
			}
		})
		.await?;
		Ok(())
	}

	/// Replace the stored description of a paired device.
	///
	/// Returns `false` when the device is not paired.
	pub async fn update_device_info(
		&self,
		device_id: Uuid,
		device_info: DeviceInfo,
	) -> Result<bool> {
		self.change_device(device_id, |device| device.device_info = device_info)
			.await
	}

	/// Stores what the peer said about this pairing.
	pub async fn set_known_there(&self, device_id: Uuid, known: bool) -> Result<bool> {
		self.change_device(device_id, |device| device.known_there = Some(known))
			.await
	}

	/// Remembers that this device ended a pairing the peer still has.
	pub async fn remember_ended(&self, device_id: Uuid, node_id: String) -> Result<()> {
		let _change = self.changes.lock().await;
		let mut ended = self.ended_pairings().await?;
		ended.retain(|pairing| pairing.device_id != device_id && pairing.node_id != node_id);
		ended.push(EndedPairing {
			device_id,
			node_id,
			ended_at: crate::timestamp::Timestamp::now(),
		});
		let surplus = ended.len().saturating_sub(MAX_ENDED_PAIRINGS);
		ended.drain(..surplus);
		self.write(Self::ENDED_KEY, &ended).await
	}

	/// The peer knows, or it is paired again.
	pub async fn forget_ended(&self, device_id: Uuid, node_id: &str) -> Result<()> {
		let _change = self.changes.lock().await;
		let mut ended = self.ended_pairings().await?;
		let before = ended.len();
		ended.retain(|pairing| pairing.device_id != device_id && pairing.node_id != node_id);
		if ended.len() == before {
			return Ok(());
		}
		self.write(Self::ENDED_KEY, &ended).await
	}

	/// Pairings this device ended that the peer has not been told about.
	pub async fn ended_pairings(&self) -> Result<Vec<EndedPairing>> {
		Ok(match self.read(Self::ENDED_KEY).await? {
			Stored::Value(ended) => ended,
			Stored::Missing | Stored::Unreadable => Vec::new(),
		})
	}

	/// Get a single paired device by ID
	pub async fn get_paired_device(
		&self,
		device_id: Uuid,
	) -> Result<Option<PersistedPairedDevice>> {
		let mut devices = self.load_paired_devices().await?;
		Ok(devices.remove(&device_id))
	}

	/// Remove a paired device
	pub async fn remove_paired_device(&self, device_id: Uuid) -> Result<bool> {
		tracing::debug!(
			"Attempting to remove paired device {} from persistence",
			device_id
		);

		let _change = self.changes.lock().await;
		let mut device_ids = self.get_device_list().await?;
		let before = device_ids.len();
		device_ids.retain(|id| *id != device_id);
		if device_ids.len() == before {
			tracing::warn!("Device {} not found in paired devices list", device_id);
			return Ok(false);
		}
		self.write(Self::DEVICE_LIST_KEY, &device_ids).await?;

		// The list decides who is paired; a record left behind is not loaded.
		let key = Self::device_key(device_id);
		if let Err(e) = self.key_manager.delete_secret(&key).await {
			tracing::warn!("Failed to delete device key {}: {}", key, e);
		}
		tracing::info!(
			"Device {} removed from persistence ({} devices remaining)",
			device_id,
			device_ids.len()
		);
		Ok(true)
	}

	/// Set device trust level
	pub async fn set_device_trust_level(
		&self,
		device_id: Uuid,
		trust_level: TrustLevel,
	) -> Result<()> {
		self.change_device(device_id, |device| device.trust_level = trust_level)
			.await?;
		Ok(())
	}

	/// Get devices that should auto-reconnect
	pub async fn get_auto_reconnect_devices(&self) -> Result<Vec<(Uuid, PersistedPairedDevice)>> {
		let devices = self.load_paired_devices().await?;

		let auto_reconnect: Vec<(Uuid, PersistedPairedDevice)> = devices
			.into_iter()
			.filter(|(device_id, device)| {
				let is_expired = device.session_keys.is_expired();
				let is_blocked = matches!(device.trust_level, TrustLevel::Blocked);

				// Simple rule: reconnect if paired, not blocked, and keys valid
				// Connection failures (Unreliable) don't prevent reconnection attempts
				let should_reconnect = !is_expired && !is_blocked;

				// Runs every 30 s for every paired device: at info it filled the log.
				debug!(
					"[AUTO-RECONNECT] Device {}: trust={:?}, expired={}, blocked={}, include={}",
					device.device_info.device_name,
					device.trust_level,
					is_expired,
					is_blocked,
					should_reconnect
				);

				should_reconnect
			})
			.collect();

		Ok(auto_reconnect)
	}

	/// Clear all paired devices
	pub async fn clear_all_devices(&self) -> Result<()> {
		let _change = self.changes.lock().await;
		let device_ids = self.get_device_list().await?;

		for device_id in device_ids {
			let key = Self::device_key(device_id);
			if let Err(e) = self.key_manager.delete_secret(&key).await {
				tracing::warn!("Failed to delete device {}: {}", device_id, e);
			}
		}

		self.key_manager
			.delete_secret(Self::DEVICE_LIST_KEY)
			.await
			.map_err(|e| {
				NetworkingError::Protocol(format!("Failed to clear device list: {}", e))
			})?;

		Ok(())
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::crypto::key_manager::KeyManager;
	use crate::service::network::utils::identity::NetworkFingerprint;
	use tempfile::TempDir;

	async fn create_test_persistence() -> (DevicePersistence, TempDir) {
		let temp_dir = TempDir::new().expect("Failed to create temp dir");
		let device_key_fallback = temp_dir.path().join("device_key");
		let key_manager = Arc::new(
			KeyManager::new_with_fallback(temp_dir.path().to_path_buf(), Some(device_key_fallback))
				.expect("Failed to create key manager"),
		);
		let persistence = DevicePersistence::new(key_manager);
		(persistence, temp_dir)
	}

	fn create_test_device_info() -> DeviceInfo {
		DeviceInfo {
			device_id: Uuid::new_v4(),
			device_name: "Test Device".to_string(),
			device_slug: "test-device".to_string(),
			device_type: super::super::DeviceType::Desktop,
			os_version: "Test OS 1.0".to_string(),
			app_version: "1.0.0".to_string(),
			network_fingerprint: NetworkFingerprint {
				node_id: "test_node_id".to_string(),
				public_key_hash: "test_hash".to_string(),
			},
			last_seen: crate::timestamp::Timestamp::now(),
		}
	}

	#[tokio::test]
	async fn test_add_and_load_paired_device() {
		let (persistence, _temp_dir) = create_test_persistence().await;

		let device_id = Uuid::new_v4();
		let device_info = create_test_device_info();
		let session_keys = SessionKeys::from_shared_secret(vec![1, 2, 3, 4]);

		// Add paired device
		persistence
			.add_paired_device(
				device_id,
				device_info.clone(),
				session_keys.clone(),
				None,
				PairingType::Direct,
				None,
				None,
			)
			.await
			.unwrap();

		// Load devices
		let devices = persistence.load_paired_devices().await.unwrap();

		assert_eq!(devices.len(), 1);
		assert!(devices.contains_key(&device_id));

		let loaded_device = &devices[&device_id];
		assert_eq!(loaded_device.device_info.device_id, device_info.device_id);
		assert!(matches!(loaded_device.trust_level, TrustLevel::Trusted));
	}

	#[tokio::test]
	async fn test_auto_reconnect_devices() {
		let (persistence, _temp_dir) = create_test_persistence().await;

		let device_id = Uuid::new_v4();
		let device_info = create_test_device_info();
		let session_keys = SessionKeys::from_shared_secret(vec![1, 2, 3, 4]);

		persistence
			.add_paired_device(
				device_id,
				device_info,
				session_keys,
				None,
				PairingType::Direct,
				None,
				None,
			)
			.await
			.unwrap();

		let auto_reconnect = persistence.get_auto_reconnect_devices().await.unwrap();
		assert_eq!(auto_reconnect.len(), 1);
		assert_eq!(auto_reconnect[0].0, device_id);
	}

	#[tokio::test]
	async fn test_trust_level_management() {
		let (persistence, _temp_dir) = create_test_persistence().await;

		let device_id = Uuid::new_v4();
		let device_info = create_test_device_info();
		let session_keys = SessionKeys::from_shared_secret(vec![1, 2, 3, 4]);

		persistence
			.add_paired_device(
				device_id,
				device_info,
				session_keys,
				None,
				PairingType::Direct,
				None,
				None,
			)
			.await
			.unwrap();

		// Block the device
		persistence
			.set_device_trust_level(device_id, TrustLevel::Blocked)
			.await
			.unwrap();

		// Should not appear in auto-reconnect list
		let auto_reconnect = persistence.get_auto_reconnect_devices().await.unwrap();
		assert_eq!(auto_reconnect.len(), 0);
	}

	#[tokio::test]
	async fn test_encryption_decryption() {
		let (persistence, _temp_dir) = create_test_persistence().await;

		let device_id = Uuid::new_v4();
		let device_info = create_test_device_info();
		let session_keys = SessionKeys::from_shared_secret(vec![1, 2, 3, 4]);

		// Add device (this will encrypt and save)
		persistence
			.add_paired_device(
				device_id,
				device_info.clone(),
				session_keys.clone(),
				None,
				PairingType::Direct,
				None,
				None,
			)
			.await
			.unwrap();

		// Load devices (this will decrypt)
		let loaded_devices = persistence.load_paired_devices().await.unwrap();

		assert_eq!(loaded_devices.len(), 1);
		assert!(loaded_devices.contains_key(&device_id));

		let loaded_device = &loaded_devices[&device_id];
		assert_eq!(loaded_device.device_info.device_id, device_info.device_id);
		assert_eq!(
			loaded_device.session_keys.shared_secret,
			session_keys.shared_secret
		);
	}

	async fn add(persistence: &DevicePersistence, device_id: Uuid) {
		persistence
			.add_paired_device(
				device_id,
				create_test_device_info(),
				SessionKeys::from_shared_secret(vec![1, 2, 3, 4]),
				None,
				PairingType::Direct,
				None,
				None,
			)
			.await
			.unwrap();
	}

	#[tokio::test]
	async fn an_unreadable_record_is_not_dropped_by_changes_to_another() {
		let (persistence, _temp_dir) = create_test_persistence().await;
		let (server, phone) = (Uuid::new_v4(), Uuid::new_v4());
		add(&persistence, server).await;
		add(&persistence, phone).await;
		let key = DevicePersistence::device_key(server);
		let record = persistence.key_manager.get_secret(&key).await.unwrap();
		persistence
			.key_manager
			.set_secret(&key, b"unreadable")
			.await
			.unwrap();

		persistence
			.update_device_connection(phone, true, None)
			.await
			.unwrap();
		persistence.set_known_there(phone, true).await.unwrap();
		add(&persistence, Uuid::new_v4()).await;
		assert_eq!(persistence.load_paired_devices().await.unwrap().len(), 2);

		persistence
			.key_manager
			.set_secret(&key, &record)
			.await
			.unwrap();
		assert!(persistence
			.load_paired_devices()
			.await
			.unwrap()
			.contains_key(&server));
	}

	#[tokio::test]
	async fn a_damaged_list_is_built_again_from_the_records() {
		let (persistence, _temp_dir) = create_test_persistence().await;
		let (server, phone, removed) = (Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4());
		add(&persistence, server).await;
		add(&persistence, removed).await;
		persistence.remove_paired_device(removed).await.unwrap();
		persistence
			.key_manager
			.set_secret(DevicePersistence::DEVICE_LIST_KEY, b"unreadable")
			.await
			.unwrap();
		add(&persistence, phone).await;
		let devices = persistence.load_paired_devices().await.unwrap();
		assert_eq!(devices.len(), 2);
		assert!(devices.contains_key(&server) && devices.contains_key(&phone));
	}

	#[tokio::test]
	async fn a_store_out_of_reach_is_not_an_empty_one() {
		let temp_dir = TempDir::new().unwrap();
		let key_file = temp_dir.path().join("keys").join("device_key");
		let open = || {
			let manager = KeyManager::new_with_fallback(
				temp_dir.path().to_path_buf(),
				Some(key_file.clone()),
			);
			DevicePersistence::new(Arc::new(manager.unwrap()))
		};
		let device_id = Uuid::new_v4();
		let persistence = open();
		add(&persistence, device_id).await;
		drop(persistence);

		// The device key cannot be read, as while a phone is locked.
		let aside = temp_dir.path().join("aside");
		std::fs::rename(&key_file, &aside).unwrap();
		std::fs::create_dir(&key_file).unwrap();
		let persistence = open();
		assert!(persistence.load_paired_devices().await.is_err());
		assert!(persistence.get_auto_reconnect_devices().await.is_err());
		assert!(persistence
			.update_device_connection(device_id, true, None)
			.await
			.is_err());

		std::fs::remove_dir(&key_file).unwrap();
		std::fs::rename(&aside, &key_file).unwrap();
		assert!(persistence
			.load_paired_devices()
			.await
			.unwrap()
			.contains_key(&device_id));
	}

	#[tokio::test]
	async fn changes_from_clones_at_the_same_time_all_stay() {
		let (persistence, _temp_dir) = create_test_persistence().await;
		let first = Uuid::new_v4();
		add(&persistence, first).await;
		let mut tasks = tokio::task::JoinSet::new();
		for _ in 0..8 {
			let persistence = persistence.clone();
			tasks.spawn(async move {
				add(&persistence, Uuid::new_v4()).await;
				persistence
					.update_device_connection(first, false, None)
					.await
					.unwrap();
			});
		}
		while let Some(done) = tasks.join_next().await {
			done.unwrap();
		}
		let devices = persistence.load_paired_devices().await.unwrap();
		assert_eq!(devices.len(), 9);
		assert_eq!(devices[&first].connection_attempts, 8);
	}

	#[tokio::test]
	async fn ended_pairings_wait_until_the_peer_knows_or_pairs_again() {
		let (persistence, _temp_dir) = create_test_persistence().await;
		assert!(persistence.ended_pairings().await.unwrap().is_empty());
		let phone = Uuid::new_v4();
		for _ in 0..2 {
			persistence
				.remember_ended(phone, "phone".into())
				.await
				.unwrap();
		}
		assert_eq!(persistence.ended_pairings().await.unwrap().len(), 1);
		for number in 0..MAX_ENDED_PAIRINGS {
			persistence
				.remember_ended(Uuid::new_v4(), number.to_string())
				.await
				.unwrap();
		}
		let ended = persistence.ended_pairings().await.unwrap();
		assert_eq!(ended.len(), MAX_ENDED_PAIRINGS);
		assert!(ended.iter().all(|pairing| pairing.device_id != phone));
		persistence.forget_ended(Uuid::new_v4(), "0").await.unwrap();
		assert_eq!(
			persistence.ended_pairings().await.unwrap().len(),
			MAX_ENDED_PAIRINGS - 1
		);
	}
}
