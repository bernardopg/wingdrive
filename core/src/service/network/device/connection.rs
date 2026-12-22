//! Individual device connection handling

use super::{DeviceInfo, SessionKeys};
use crate::service::network::{NetworkingError, Result};

use iroh::EndpointId;
use std::sync::Arc;
use tokio::sync::{mpsc, RwLock};
use uuid::Uuid;

/// Represents an active connection to a remote device
#[derive(Debug, Clone)]
pub struct DeviceConnection {
	/// The node ID of the remote device
	pub node_id: EndpointId,

	/// Device information
	pub device_info: DeviceInfo,

	/// Session keys for encryption
	pub session_keys: SessionKeys,

	/// Connection statistics
	pub stats: ConnectionStats,

	/// Channel for sending messages to this device
	pub message_sender: mpsc::UnboundedSender<OutgoingMessage>,
}

/// Statistics about a connection
#[derive(Debug, Clone)]
pub struct ConnectionStats {
	pub connected_at: crate::timestamp::Timestamp,
	pub bytes_sent: u64,
	pub bytes_received: u64,
	pub messages_sent: u64,
	pub messages_received: u64,
	pub last_activity: crate::timestamp::Timestamp,
}

impl Default for ConnectionStats {
	fn default() -> Self {
		let now = crate::timestamp::Timestamp::now();
		Self {
			connected_at: now,
			bytes_sent: 0,
			bytes_received: 0,
			messages_sent: 0,
			messages_received: 0,
			last_activity: now,
		}
	}
}

/// Message to be sent to a remote device
#[derive(Debug)]
pub struct OutgoingMessage {
	pub protocol: String,
	pub data: Vec<u8>,
	pub response_channel: Option<tokio::sync::oneshot::Sender<Result<Vec<u8>>>>,
}

impl DeviceConnection {
	/// Create a new device connection
	pub fn new(
		node_id: EndpointId,
		device_info: DeviceInfo,
		session_keys: SessionKeys,
	) -> (Self, mpsc::UnboundedReceiver<OutgoingMessage>) {
		let (message_sender, message_receiver) = mpsc::unbounded_channel();

		let connection = Self {
			node_id,
			device_info,
			session_keys,
			stats: ConnectionStats::default(),
			message_sender,
		};

		(connection, message_receiver)
	}

	/// Send a message to this device
	pub async fn send_message(&self, protocol: &str, data: Vec<u8>) -> Result<()> {
		let message = OutgoingMessage {
			protocol: protocol.to_string(),
			data,
			response_channel: None,
		};

		self.message_sender
			.send(message)
			.map_err(|_| NetworkingError::ConnectionFailed("Connection closed".to_string()))?;

		Ok(())
	}

	/// Send a message and wait for a response
	pub async fn send_request(&self, protocol: &str, data: Vec<u8>) -> Result<Vec<u8>> {
		let (response_sender, response_receiver) = tokio::sync::oneshot::channel();

		let message = OutgoingMessage {
			protocol: protocol.to_string(),
			data,
			response_channel: Some(response_sender),
		};

		self.message_sender
			.send(message)
			.map_err(|_| NetworkingError::ConnectionFailed("Connection closed".to_string()))?;

		response_receiver
			.await
			.map_err(|_| NetworkingError::Timeout("Request timeout".to_string()))?
	}

	/// Check if the connection is still valid
	pub fn is_valid(&self) -> bool {
		!self.message_sender.is_closed() && !self.session_keys.is_expired()
	}

	/// Update connection statistics
	pub fn update_stats(&mut self, bytes_sent: u64, bytes_received: u64) {
		self.stats.bytes_sent += bytes_sent;
		self.stats.bytes_received += bytes_received;
		self.stats.last_activity = crate::timestamp::Timestamp::now();
	}

	/// Encrypt data using session keys
	pub fn encrypt(&self, data: &[u8]) -> Result<Vec<u8>> {
		// Simple XOR encryption for now - in production use proper AEAD
		let key = &self.session_keys.send_key;
		let mut encrypted = Vec::with_capacity(data.len());

		for (i, byte) in data.iter().enumerate() {
			encrypted.push(byte ^ key[i % key.len()]);
		}

		Ok(encrypted)
	}

	/// Decrypt data using session keys
	pub fn decrypt(&self, data: &[u8]) -> Result<Vec<u8>> {
		// Simple XOR decryption for now - in production use proper AEAD
		let key = &self.session_keys.receive_key;
		let mut decrypted = Vec::with_capacity(data.len());

		for (i, byte) in data.iter().enumerate() {
			decrypted.push(byte ^ key[i % key.len()]);
		}

		Ok(decrypted)
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::service::network::{device::DeviceType, utils::identity::NetworkFingerprint};

	fn connection(
		keys: SessionKeys,
	) -> (DeviceConnection, mpsc::UnboundedReceiver<OutgoingMessage>) {
		let node_id = iroh::SecretKey::generate().public();
		let info = DeviceInfo {
			device_id: Uuid::new_v4(),
			device_name: "Phone".to_string(),
			device_slug: "phone".to_string(),
			device_type: DeviceType::Mobile,
			os_version: "14".to_string(),
			app_version: "3.12.0".to_string(),
			network_fingerprint: NetworkFingerprint {
				node_id: node_id.to_string(),
				public_key_hash: "hash".to_string(),
			},
			last_seen: crate::timestamp::Timestamp::now(),
		};
		DeviceConnection::new(node_id, info, keys)
	}

	#[tokio::test]
	async fn messages_and_requests_go_through_the_outgoing_channel() {
		let (connection, mut outgoing) = connection(SessionKeys::from_shared_secret(vec![7; 32]));
		assert!(connection.is_valid());
		assert_eq!(connection.stats.bytes_sent, 0);

		connection
			.send_message("sync", b"hello".to_vec())
			.await
			.unwrap();
		let sent = outgoing.recv().await.unwrap();
		assert_eq!(sent.protocol, "sync");
		assert_eq!(sent.data, b"hello");
		assert!(sent.response_channel.is_none());

		let answer = tokio::spawn(async move {
			let request = outgoing.recv().await.unwrap();
			assert_eq!(request.protocol, "messaging");
			request
				.response_channel
				.expect("a request waits for a reply")
				.send(Ok(b"pong".to_vec()))
				.unwrap();
			outgoing
		});
		let reply = connection
			.send_request("messaging", b"ping".to_vec())
			.await
			.unwrap();
		assert_eq!(reply, b"pong");

		// A request whose reply channel is dropped times out instead of hanging.
		let mut outgoing = answer.await.unwrap();
		let dropper = tokio::spawn(async move {
			drop(outgoing.recv().await);
			outgoing
		});
		let error = connection
			.send_request("messaging", Vec::new())
			.await
			.unwrap_err();
		assert!(matches!(error, NetworkingError::Timeout(_)), "{error}");

		// Once the connection task is gone, nothing can be sent.
		drop(dropper.await.unwrap());
		assert!(!connection.is_valid());
		assert!(matches!(
			connection.send_message("sync", Vec::new()).await,
			Err(NetworkingError::ConnectionFailed(_))
		));
		assert!(matches!(
			connection.send_request("sync", Vec::new()).await,
			Err(NetworkingError::ConnectionFailed(_))
		));
	}

	#[test]
	fn encryption_round_trips_between_paired_keys_and_stats_accumulate() {
		let secret = vec![42u8; 32];
		let (mut ours, _rx) = connection(SessionKeys::from_shared_secret(secret.clone()));
		let (theirs, _rx2) = connection(SessionKeys::from_shared_secret(secret).swap_keys());

		let plain = b"a message longer than the thirty-two byte key".to_vec();
		let sealed = ours.encrypt(&plain).unwrap();
		assert_ne!(sealed, plain);
		assert_eq!(sealed.len(), plain.len());
		assert_eq!(theirs.decrypt(&sealed).unwrap(), plain);
		// Our own receive key is not the key we sent with.
		assert_ne!(ours.decrypt(&sealed).unwrap(), plain);

		let before = ours.stats.last_activity;
		ours.update_stats(10, 4);
		ours.update_stats(5, 1);
		assert_eq!(ours.stats.bytes_sent, 15);
		assert_eq!(ours.stats.bytes_received, 5);
		assert!(ours.stats.last_activity >= before);
	}

	#[test]
	fn expired_session_keys_invalidate_the_connection() {
		let mut keys = SessionKeys::from_shared_secret(vec![1; 32]);
		keys.expires_at = Some(crate::timestamp::Timestamp::now() - ::time::Duration::seconds(1));
		let (connection, _rx) = connection(keys);
		assert!(!connection.is_valid());
	}
}
