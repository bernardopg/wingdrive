//! File delete protocol for cross-device deletion operations
//!
//! The endpoint does not route this protocol yet, so no delete arrives over the
//! network (FILE-015). The receiver already asks whether the device behind the
//! connection may change what it names, so that routing it opens nothing.

use crate::{
	context::CoreContext,
	library::access::{authorize, Action, Refused, Resource},
	ops::files::delete::{
		strategy::{DeleteResult, FileDeleteMessage, LocalDeleteStrategy},
		DeleteMode,
	},
	service::network::{device::PairedPeer, NetworkingError, Result},
};
use async_trait::async_trait;
use iroh::EndpointId;
use std::path::Path;
use std::sync::Arc;
use uuid::Uuid;

/// File delete protocol handler
pub struct FileDeleteProtocolHandler {
	/// Knows the paired devices and what each may do. Without it nothing is deleted.
	context: Option<Arc<CoreContext>>,
}

impl FileDeleteProtocolHandler {
	/// Create a new file delete protocol handler
	pub fn new() -> Self {
		Self { context: None }
	}

	/// Create handler with context
	pub fn with_context(context: Arc<CoreContext>) -> Self {
		Self {
			context: Some(context),
		}
	}

	/// The paired device that `find` picks, if it is paired.
	async fn peer(
		&self,
		find: impl FnOnce(&crate::service::network::DeviceRegistry) -> Option<PairedPeer>,
	) -> Option<PairedPeer> {
		let networking = self.context.as_ref()?.get_networking().await?;
		let registry = networking.device_registry();
		let registry = registry.read().await;
		find(&registry)
	}

	/// Handle delete request from remote device
	async fn handle_delete_request(
		&self,
		who: Option<PairedPeer>,
		request: FileDeleteMessage,
	) -> Result<FileDeleteMessage> {
		let FileDeleteMessage::Request {
			paths,
			mode,
			request_id,
		} = request
		else {
			return Err(NetworkingError::Protocol(
				"Invalid delete request message".to_string(),
			));
		};
		let context = self.context.as_ref().ok_or_else(|| {
			NetworkingError::Protocol("Context not available for deletion".to_string())
		})?;

		let mut results = Vec::with_capacity(paths.len());
		for path in paths {
			let deleted = match (&who, path.as_local_path()) {
				(Some(who), Some(local)) => delete(context, who, local, &mode).await,
				_ => Err(Refused::no_access().for_peer().to_string()),
			};
			results.push(DeleteResult {
				path,
				success: deleted.is_ok(),
				bytes_freed: *deleted.as_ref().unwrap_or(&0),
				error: deleted.err(),
			});
		}
		Ok(FileDeleteMessage::Response {
			request_id,
			results,
		})
	}
}

/// Deletes one path for a device that may do so. Returns the bytes that a file had.
async fn delete(
	context: &CoreContext,
	who: &PairedPeer,
	path: &Path,
	mode: &DeleteMode,
) -> std::result::Result<u64, String> {
	authorize(context, who, Action::Change, Resource::Path(path))
		.await
		.map_err(|refused| refused.for_peer().to_string())?;
	let metadata = tokio::fs::symlink_metadata(path)
		.await
		.map_err(|error| error.to_string())?;
	let size = if metadata.is_file() {
		metadata.len()
	} else {
		0
	};
	let deleted = match mode {
		DeleteMode::Trash => LocalDeleteStrategy.move_to_trash(path).await,
		DeleteMode::Permanent => LocalDeleteStrategy.permanent_delete(path).await,
		DeleteMode::Secure => LocalDeleteStrategy.secure_delete(path).await,
	};
	deleted.map(|_| size).map_err(|error| error.to_string())
}

impl Default for FileDeleteProtocolHandler {
	fn default() -> Self {
		Self::new()
	}
}

#[async_trait]
impl super::ProtocolHandler for FileDeleteProtocolHandler {
	fn protocol_name(&self) -> &str {
		"file_delete"
	}

	fn as_any(&self) -> &dyn std::any::Any {
		self
	}

	async fn handle_stream(
		&self,
		mut send: Box<dyn tokio::io::AsyncWrite + Send + Unpin>,
		mut recv: Box<dyn tokio::io::AsyncRead + Send + Unpin>,
		remote_node_id: EndpointId,
	) {
		use tokio::io::{AsyncReadExt, AsyncWriteExt};

		// Simple request-response over streams
		loop {
			// Read message length (4 bytes)
			let mut len_buf = [0u8; 4];
			match recv.read_exact(&mut len_buf).await {
				Ok(_) => {}
				Err(_) => break, // Connection closed
			}
			let msg_len = u32::from_be_bytes(len_buf) as usize;

			// Read message
			let mut msg_buf = vec![0u8; msg_len];
			if let Err(e) = recv.read_exact(&mut msg_buf).await {
				tracing::debug!(%remote_node_id, error = %e, "Failed to read a delete message");
				break;
			}

			// Deserialize and handle
			match rmp_serde::from_slice::<FileDeleteMessage>(&msg_buf) {
				Ok(message) => {
					// Looked up for every request: unpairing stops the next one.
					let who = self
						.peer(|registry| registry.paired_peer_by_node(remote_node_id))
						.await;
					let response = match self.handle_delete_request(who, message).await {
						Ok(resp) => resp,
						Err(e) => {
							tracing::warn!(%remote_node_id, error = %e, "Failed to handle a delete request");
							continue;
						}
					};

					// Serialize response
					match rmp_serde::to_vec(&response) {
						Ok(response_data) => {
							// Send response
							let len = response_data.len() as u32;
							if send.write_all(&len.to_be_bytes()).await.is_err() {
								break;
							}
							if send.write_all(&response_data).await.is_err() {
								break;
							}
							let _ = send.flush().await;
						}
						Err(e) => {
							tracing::error!(error = %e, "Failed to serialize a delete response");
							break;
						}
					}
				}
				Err(e) => {
					tracing::warn!(%remote_node_id, error = %e, "Failed to read a delete request");
					break;
				}
			}
		}
	}

	async fn handle_request(&self, from_device: Uuid, request_data: Vec<u8>) -> Result<Vec<u8>> {
		let message: FileDeleteMessage = rmp_serde::from_slice(&request_data)
			.map_err(|e| NetworkingError::Protocol(format!("Failed to deserialize: {}", e)))?;

		let who = self
			.peer(|registry| registry.paired_peer(from_device))
			.await;
		let response = self.handle_delete_request(who, message).await?;

		rmp_serde::to_vec(&response)
			.map_err(|e| NetworkingError::Protocol(format!("Failed to serialize: {}", e)))
	}

	async fn handle_response(
		&self,
		_from_device: Uuid,
		_from_node: EndpointId,
		_response_data: Vec<u8>,
	) -> Result<()> {
		// File delete responses are handled by RemoteDeleteStrategy
		Ok(())
	}

	async fn handle_event(&self, _event: super::ProtocolEvent) -> Result<()> {
		// File delete doesn't need special event handling
		Ok(())
	}
}
