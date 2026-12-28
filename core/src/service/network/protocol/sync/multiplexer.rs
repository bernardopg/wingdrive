//! Sync Protocol Multiplexer
//!
//! Routes sync messages to the correct library's SyncProtocolHandler.
//! Solves the problem of multiple libraries trying to register sync handlers
//! when the protocol registry only allows one handler per protocol name.

use super::{handler::SyncProtocolHandler, messages::SyncMessage};
use crate::{
	context::CoreContext,
	library::access::{authorize, Action, Refused, Resource},
	service::{
		network::{
			device::{DeviceRegistry, DeviceState, PairedPeer},
			protocol::ProtocolEvent,
			NetworkingError, Result,
		},
		sync::{peer::PeerSync, BackfillManager},
	},
};
use async_trait::async_trait;

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};
use tokio::sync::RwLock;
use tracing::{debug, info, warn};
use uuid::Uuid;

/// Multiplexes sync messages to the correct library based on library_id
pub struct SyncMultiplexer {
	/// Map of library_id to sync protocol handler
	libraries: Arc<RwLock<HashMap<Uuid, Arc<SyncProtocolHandler>>>>,
	/// Device registry for node_id → device_id mapping
	device_registry: Arc<RwLock<DeviceRegistry>>,
	/// Knows who may use which library. Without it nobody gets an answer.
	context: OnceLock<Arc<CoreContext>>,
	/// Libraries a peer keeps sending for that this device no longer holds,
	/// keyed by (device, library) with the connection they were last reported
	/// on. A member that deleted its copy still sits in the other members'
	/// device table, so every catch-up they run would otherwise log an error
	/// here; one warning per connection is enough.
	absent_library_warned: Mutex<HashMap<(Uuid, Uuid), Option<crate::timestamp::Timestamp>>>,
}

impl SyncMultiplexer {
	/// Create a new sync multiplexer
	pub fn new(device_registry: Arc<RwLock<DeviceRegistry>>) -> Self {
		info!("Creating SyncMultiplexer for multi-library sync routing");
		Self {
			libraries: Arc::new(RwLock::new(HashMap::new())),
			device_registry,
			context: OnceLock::new(),
			absent_library_warned: Mutex::new(HashMap::new()),
		}
	}

	/// Connects sync with the access control of this device.
	pub fn set_context(&self, context: Arc<CoreContext>) {
		let _ = self.context.set(context);
	}

	/// Whether `device_id` lets this device use the library as well.
	pub fn has_met(&self, device_id: Uuid, library_id: Uuid) -> bool {
		self.context
			.get()
			.is_some_and(|context| context.access.has_met(device_id, library_id))
	}

	/// Whether `device_id` may do `action` with a library that syncs here.
	pub async fn check(
		&self,
		device_id: Uuid,
		action: Action,
		library_id: Uuid,
	) -> std::result::Result<(), Refused> {
		let who = self.device_registry.read().await.paired_peer(device_id);
		let handler = self.libraries.read().await.get(&library_id).cloned();
		match (self.context.get(), who, handler) {
			(Some(context), Some(who), Some(handler)) => {
				self.check_peer(context, &who, action, &handler).await
			}
			_ => Err(Refused::no_access()),
		}
	}

	async fn check_peer(
		&self,
		context: &CoreContext,
		who: &PairedPeer,
		action: Action,
		handler: &SyncProtocolHandler,
	) -> std::result::Result<(), Refused> {
		let gate = handler.sharing().ok_or_else(Refused::no_access)?;
		let resource = Resource::Library(handler.library_id(), gate);
		authorize(context, who, action, resource).await
	}

	/// Register a library's sync handler
	pub async fn register_library(
		&self,
		library_id: Uuid,
		peer_sync: Arc<PeerSync>,
		backfill_manager: Arc<BackfillManager>,
	) {
		let mut handler = SyncProtocolHandler::new(library_id, self.device_registry.clone());
		handler.set_peer_sync(peer_sync);
		handler.set_backfill_manager(backfill_manager.clone());
		handler.set_metrics(backfill_manager.metrics().clone());

		let mut libraries = self.libraries.write().await;
		libraries.insert(library_id, Arc::new(handler));
		info!("Registered sync handler for library {}", library_id);
	}

	/// Unregister a library's sync handler
	pub async fn unregister_library(&self, library_id: Uuid) {
		let mut libraries = self.libraries.write().await;
		libraries.remove(&library_id);
		info!("Unregistered sync handler for library {}", library_id);
	}

	/// Handle sync message by routing to correct library
	///
	/// A message for a library this device does not hold is answered with
	/// `SyncMessage::Error` when the peer waits for a reply, so its catch-up
	/// fails at once with the reason and backs off instead of waiting on a
	/// closed stream; a notification for such a library is dropped.
	///
	/// A device without access gets the same answer, so it cannot tell a library
	/// that is here from one that is not. A member hears the reason.
	async fn handle_sync_message(
		&self,
		from_device: Uuid,
		message: SyncMessage,
	) -> Result<Option<SyncMessage>> {
		let library_id = message.library_id();
		let absent = || SyncMessage::Error {
			library_id,
			message: format!("library {} not present on this device", library_id),
		};

		let handler = {
			let libraries = self.libraries.read().await;
			libraries.get(&library_id).cloned()
		};
		let Some(handler) = handler else {
			self.note_absent_library(from_device, library_id).await;
			if !message.is_request() {
				return Ok(None);
			}
			return Ok(Some(absent()));
		};

		// A library that is not for this peer answers like one that is not here, so
		// the peer backs off and its changes wait in its log.
		if let Err(refused) = self.check(from_device, message.action(), library_id).await {
			return Ok(message.is_request().then(|| {
				if refused == Refused::no_access() {
					return absent();
				}
				SyncMessage::Error {
					library_id,
					message: refused.for_peer().to_string(),
				}
			}));
		}
		// Pruning trusts this device ID, so a device speaks only for itself.
		if let SyncMessage::AckSharedChanges {
			from_device: named, ..
		} = &message
		{
			if *named != from_device {
				warn!(%from_device, %named, "Dropped an acknowledgement for another device");
				return Ok(None);
			}
		}

		// Delegate to the library's sync protocol handler
		handler.handle_sync_message(from_device, message).await
	}

	/// Log one warning per connection for a peer that keeps syncing a
	/// library this device no longer holds; later messages on the same
	/// connection go to debug.
	async fn note_absent_library(&self, from_device: Uuid, library_id: Uuid) {
		let connected_at = {
			let registry = self.device_registry.read().await;
			match registry.get_device_state(from_device) {
				Some(DeviceState::Connected { connected_at, .. }) => Some(*connected_at),
				_ => None,
			}
		};
		let first_this_connection = {
			let mut warned = self.absent_library_warned.lock().unwrap();
			warned.insert((from_device, library_id), connected_at) != Some(connected_at)
		};
		if first_this_connection {
			warn!(
				library_id = %library_id,
				from_device = %from_device,
				"Peer is syncing a library this device does not hold; it still lists this device as a member"
			);
		} else {
			debug!(
				library_id = %library_id,
				from_device = %from_device,
				"Dropping sync message for a library this device does not hold"
			);
		}
	}
}

#[async_trait]
impl crate::service::network::protocol::ProtocolHandler for SyncMultiplexer {
	fn protocol_name(&self) -> &str {
		"sync"
	}

	fn as_any(&self) -> &dyn std::any::Any {
		self
	}

	async fn handle_stream(
		&self,
		mut send: Box<dyn tokio::io::AsyncWrite + Send + Unpin>,
		mut recv: Box<dyn tokio::io::AsyncRead + Send + Unpin>,
		remote_node_id: iroh::EndpointId,
	) {
		use tokio::io::{AsyncReadExt, AsyncWriteExt};

		// Map node_id to the paired device behind it
		let from_device = {
			let registry = self.device_registry.read().await;
			registry
				.paired_peer_by_node(remote_node_id)
				.map(|peer| peer.device_id)
		};

		let from_device = match from_device {
			Some(id) => id,
			None => {
				warn!(
					"SyncMultiplexer: Received stream from unknown node {}, closing",
					remote_node_id
				);
				return;
			}
		};

		// Read request with length prefix
		let mut len_buf = [0u8; 4];
		if let Err(e) = recv.read_exact(&mut len_buf).await {
			tracing::debug!(
				"SyncMultiplexer: Failed to read length (likely connection test): {}",
				e
			);
			return;
		}
		let req_len = u32::from_be_bytes(len_buf) as usize;

		let mut req_buf = vec![0u8; req_len];
		if let Err(e) = recv.read_exact(&mut req_buf).await {
			tracing::error!("SyncMultiplexer: Failed to read request: {}", e);
			return;
		}

		// Deserialize to get library_id
		let message: SyncMessage = match serde_json::from_slice(&req_buf) {
			Ok(msg) => msg,
			Err(e) => {
				tracing::error!("SyncMultiplexer: Failed to deserialize: {}", e);
				return;
			}
		};

		let library_id = message.library_id();
		tracing::debug!(
			"SyncMultiplexer: Routing message for library {} from device {}",
			library_id,
			from_device
		);

		// Handle and get response
		let response_opt = match self.handle_sync_message(from_device, message).await {
			Ok(resp) => resp,
			Err(e) => {
				tracing::error!("SyncMultiplexer: Failed to handle message: {}", e);
				return;
			}
		};

		// Send response if needed
		if let Some(response) = response_opt {
			let resp_bytes = match serde_json::to_vec(&response) {
				Ok(bytes) => bytes,
				Err(e) => {
					tracing::error!("SyncMultiplexer: Failed to serialize response: {}", e);
					return;
				}
			};

			let len = resp_bytes.len() as u32;
			if let Err(e) = send.write_all(&len.to_be_bytes()).await {
				tracing::error!("SyncMultiplexer: Failed to send response length: {}", e);
				return;
			}
			if let Err(e) = send.write_all(&resp_bytes).await {
				tracing::error!("SyncMultiplexer: Failed to send response: {}", e);
				return;
			}
			let _ = send.flush().await;
		}
	}

	async fn handle_request(&self, from_device: Uuid, request: Vec<u8>) -> Result<Vec<u8>> {
		let message: SyncMessage =
			serde_json::from_slice(&request).map_err(|e| NetworkingError::Serialization(e))?;

		match self.handle_sync_message(from_device, message).await? {
			Some(response) => {
				serde_json::to_vec(&response).map_err(|e| NetworkingError::Serialization(e))
			}
			None => Ok(Vec::new()),
		}
	}

	async fn handle_response(
		&self,
		from_device: Uuid,
		_from_node: iroh::EndpointId,
		response: Vec<u8>,
	) -> Result<()> {
		if response.is_empty() {
			return Ok(());
		}

		let message: SyncMessage =
			serde_json::from_slice(&response).map_err(|e| NetworkingError::Serialization(e))?;

		// Process response message
		self.handle_sync_message(from_device, message).await?;

		Ok(())
	}

	async fn handle_event(&self, _event: ProtocolEvent) -> Result<()> {
		Ok(())
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[tokio::test]
	async fn absent_library_answers_requests_with_an_error_and_drops_notifications() {
		use crate::crypto::key_manager::KeyManager;
		use crate::device::DeviceManager;
		use tempfile::TempDir;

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
		let logger = Arc::new(crate::service::network::utils::SilentLogger);
		let registry = DeviceRegistry::new(device_manager, key_manager, logger);
		let multiplexer = SyncMultiplexer::new(Arc::new(RwLock::new(registry)));

		let library_id = Uuid::new_v4();
		let reply = multiplexer
			.handle_sync_message(
				Uuid::new_v4(),
				SyncMessage::SharedChangeRequest {
					library_id,
					since_hlc: None,
					limit: 10,
				},
			)
			.await
			.unwrap();
		assert!(
			matches!(reply, Some(SyncMessage::Error { library_id: id, .. }) if id == library_id)
		);

		let reply = multiplexer
			.handle_sync_message(
				Uuid::new_v4(),
				SyncMessage::AckSharedChanges {
					library_id,
					from_device: Uuid::new_v4(),
					up_to_hlc: crate::infra::sync::HLC::now(
						Uuid::new_v4(),
						&crate::infra::sync::time_source::SystemTimeSource,
					),
				},
			)
			.await
			.unwrap();
		assert!(reply.is_none());
	}
}
