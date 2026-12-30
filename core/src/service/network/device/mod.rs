//! Device registry and connection management

pub mod connection;
pub mod health;
pub mod persistence;
pub mod registry;

use iroh::{EndpointAddr, EndpointId};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use uuid::Uuid;

// Note: The connection module has a more complex DeviceConnection for active connections
// This simpler one is used in DeviceState for tracking connection metadata
#[derive(Debug, Clone, Default)]
pub struct ConnectionInfo {
	pub latency_ms: Option<u32>,
	/// The route to the device. A relay is only named once it has been the
	/// route for `RELAY_SETTLES`: every connection starts there.
	pub method: Option<crate::domain::device::ConnectionMethod>,
	/// Since when a relay has been the only route
	pub(crate) relayed_since: Option<std::time::Instant>,
	pub rx_bytes: u64,
	pub tx_bytes: u64,
}

/// How long a relay stays the only route before it is worth a warning. iroh
/// looks for a direct path during that time.
pub(crate) const RELAY_SETTLES: std::time::Duration = std::time::Duration::from_secs(30);

impl ConnectionInfo {
	/// Takes over the current route.
	fn update(&mut self, link: Link, now: std::time::Instant) {
		use crate::domain::device::ConnectionMethod::RelayProxy;

		self.latency_ms = link.latency.map(|latency| latency.as_millis() as u32);
		match link.method {
			Some(RelayProxy) => {
				let since = *self.relayed_since.get_or_insert(now);
				// A direct route that was lost for a moment keeps its name.
				if now.duration_since(since) >= RELAY_SETTLES {
					self.method = Some(RelayProxy);
				}
			}
			Some(direct) => {
				self.relayed_since = None;
				self.method = Some(direct);
			}
			None => {}
		}
	}
}

pub use super::core::liveness::Link;
pub use health::{DeviceHealth, DeviceHealthReason, DeviceSeverity, HealthFacts, ReceivingState};
pub use persistence::{
	DevicePersistence, EndedPairing, PairingType, PersistedPairedDevice, TrustLevel,
};
pub use registry::{DeviceRegistry, PeerNotice, UnpairedCaller};

/// Information about a device on the network
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeviceInfo {
	pub device_id: Uuid,
	pub device_name: String,
	pub device_slug: String,
	pub device_type: DeviceType,
	pub os_version: String,
	pub app_version: String,
	pub network_fingerprint: crate::service::network::utils::identity::NetworkFingerprint,
	pub last_seen: crate::timestamp::Timestamp,
}

/// Type of device
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum DeviceType {
	Desktop,
	Laptop,
	Mobile,
	Server,
	Other(String),
}

impl Default for DeviceType {
	fn default() -> Self {
		Self::Desktop
	}
}

/// State of a device in the registry
#[derive(Debug, Clone)]
pub enum DeviceState {
	/// Device discovered via Iroh discovery but not yet connected
	Discovered {
		node_id: EndpointId,
		node_addr: EndpointAddr,
		discovered_at: crate::timestamp::Timestamp,
	},
	/// Device currently in pairing process
	Pairing {
		node_id: EndpointId,
		session_id: Uuid,
		node_addr: EndpointAddr,
		started_at: crate::timestamp::Timestamp,
	},
	/// Device successfully paired but not currently connected
	Paired {
		info: DeviceInfo,
		session_keys: SessionKeys,
		paired_at: crate::timestamp::Timestamp,
	},
	/// Device currently connected and active
	Connected {
		info: DeviceInfo,
		connection: ConnectionInfo,
		session_keys: SessionKeys,
		connected_at: crate::timestamp::Timestamp,
	},
	/// Device was connected but is now disconnected
	Disconnected {
		info: DeviceInfo,
		session_keys: SessionKeys,
		last_seen: crate::timestamp::Timestamp,
		reason: DisconnectionReason,
	},
}

/// A paired device, and the pairing itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PairedPeer {
	pub device_id: Uuid,
	pub device_name: String,
	pub node_id: EndpointId,
	/// Differs between two pairings of the same device. A one-way digest of
	/// the pairing's secret, so it can be stored next to a permission without
	/// revealing the secret.
	pub pairing_id: String,
	/// Another device vouched for it. Nobody at this device paired it.
	pub introduced: bool,
}

impl PairedPeer {
	/// The peer in `state`, unless it is only discovered, still pairing, or
	/// paired with keys that expired.
	fn from_state(device_id: Uuid, state: &DeviceState) -> Option<Self> {
		let (DeviceState::Paired {
			info, session_keys, ..
		}
		| DeviceState::Connected {
			info, session_keys, ..
		}
		| DeviceState::Disconnected {
			info, session_keys, ..
		}) = state
		else {
			return None;
		};
		if session_keys.is_expired() {
			return None;
		}
		let node_id: EndpointId = info.network_fingerprint.node_id.parse().ok()?;
		let mut digest = blake3::Hasher::new_derive_key("wingdrive 2026-12 wingdrop trust pairing");
		digest.update(node_id.as_bytes());
		digest.update(&session_keys.shared_secret);
		Some(Self {
			device_id,
			device_name: info.device_name.clone(),
			node_id,
			pairing_id: digest.finalize().to_hex().to_string(),
			// The registry knows, and says so.
			introduced: true,
		})
	}
}

/// Reason for disconnection
#[derive(Debug, Clone)]
pub enum DisconnectionReason {
	UserInitiated,
	NetworkError(String),
	Timeout,
	AuthenticationFailed,
	ProtocolError(String),
	ConnectionLost,
}

/// Session keys for encrypted communication
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionKeys {
	pub shared_secret: Vec<u8>,
	pub send_key: Vec<u8>,
	pub receive_key: Vec<u8>,
	pub created_at: crate::timestamp::Timestamp,
	pub expires_at: Option<crate::timestamp::Timestamp>,
}

impl SessionKeys {
	/// Generate new session keys from a shared secret
	/// This should be called by the initiator. The joiner should call this and then swap_keys().
	pub fn from_shared_secret(shared_secret: Vec<u8>) -> Self {
		// Use HKDF to derive send/receive keys from shared secret
		use hkdf::Hkdf;
		use sha2::Sha256;

		// Derive send key
		let hk_send = Hkdf::<Sha256>::new(None, &shared_secret);
		let mut send_key = [0u8; 32];
		hk_send
			.expand(b"wingdrive-send-key", &mut send_key)
			.unwrap();

		// Derive receive key with fresh HKDF instance
		let hk_recv = Hkdf::<Sha256>::new(None, &shared_secret);
		let mut receive_key = [0u8; 32];
		hk_recv
			.expand(b"wingdrive-receive-key", &mut receive_key)
			.unwrap();

		Self {
			shared_secret,
			send_key: send_key.to_vec(),
			receive_key: receive_key.to_vec(),
			created_at: crate::timestamp::Timestamp::now(),
			expires_at: None, // Disabled: paired devices don't expire (can re-enable for key rotation)
		}
	}

	/// Swap send and receive keys
	/// This should be called by the joiner so that initiator's send_key = joiner's receive_key
	pub fn swap_keys(mut self) -> Self {
		std::mem::swap(&mut self.send_key, &mut self.receive_key);
		self
	}

	/// Check if keys are expired
	pub fn is_expired(&self) -> bool {
		if let Some(expires_at) = self.expires_at {
			crate::timestamp::Timestamp::now() > expires_at
		} else {
			false
		}
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn test_session_keys_are_different() {
		// Create a test shared secret
		let shared_secret = vec![1u8; 32];

		// Generate session keys
		let keys = SessionKeys::from_shared_secret(shared_secret);

		// Verify send_key and receive_key are DIFFERENT
		assert_ne!(
			keys.send_key,
			keys.receive_key,
			"BUG: send_key and receive_key should be different! send={:?}, recv={:?}",
			&keys.send_key[..8],
			&keys.receive_key[..8]
		);
	}

	#[test]
	fn test_swap_keys_works() {
		let shared_secret = vec![1u8; 32];
		let keys = SessionKeys::from_shared_secret(shared_secret);

		let original_send = keys.send_key.clone();
		let original_recv = keys.receive_key.clone();

		let swapped = keys.swap_keys();

		// After swap, send should equal original receive
		assert_eq!(swapped.send_key, original_recv);
		// After swap, receive should equal original send
		assert_eq!(swapped.receive_key, original_send);
	}
}
