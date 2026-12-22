//! Basic messaging protocol handler

use super::{
	device_messages::DeviceMessage, library_messages::LibraryMessage, ProtocolEvent,
	ProtocolHandler,
};
use crate::service::network::{utils, NetworkingError, Result};
use async_trait::async_trait;
use iroh::{endpoint::Connection, Endpoint, EndpointAddr, EndpointId};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::Arc;
use tokio::sync::RwLock;
use uuid::Uuid;

/// Largest message frame either side reads. The length prefix comes from the
/// peer, and unpaired nodes may open messaging streams, so it is checked
/// before the buffer is allocated.
const MAX_MESSAGE_SIZE: usize = 16 * 1024 * 1024;

/// Basic messaging protocol handler
pub struct MessagingProtocolHandler {
	/// Optional context for accessing libraries
	context: Option<Arc<crate::context::CoreContext>>,

	/// Device registry for node_id → device_id mapping
	device_registry: Arc<RwLock<crate::service::network::device::DeviceRegistry>>,

	/// Endpoint for creating and managing connections
	endpoint: Option<Endpoint>,

	/// Cached connections to remote nodes (keyed by EndpointId and ALPN)
	connections: Arc<RwLock<HashMap<(EndpointId, Vec<u8>), Connection>>>,

	/// Event loop channel, used to accept the streams a peer opens on
	/// connections this handler dials
	command_sender: Option<
		tokio::sync::mpsc::UnboundedSender<
			crate::service::network::core::event_loop::EventLoopCommand,
		>,
	>,
}

/// Basic message types
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum Message {
	/// Ping message for connection testing
	Ping {
		timestamp: crate::timestamp::Timestamp,
		payload: Option<Vec<u8>>,
	},
	/// Pong response
	Pong {
		timestamp: crate::timestamp::Timestamp,
		original_timestamp: crate::timestamp::Timestamp,
	},
	/// Generic data message
	Data {
		message_id: Uuid,
		content_type: String,
		payload: Vec<u8>,
	},
	/// Acknowledgment message
	Ack {
		message_id: Uuid,
		success: bool,
		error: Option<String>,
	},
	/// Graceful disconnect notification
	Goodbye {
		reason: String,
		timestamp: crate::timestamp::Timestamp,
	},
	/// Library-related message
	Library(LibraryMessage),
	/// Wingdrop offer, decision or progress
	Wingdrop(crate::service::wingdrop::WingdropMessage),
	/// The sender's current description, or the end of its pairing
	Device(DeviceMessage),
}

impl MessagingProtocolHandler {
	/// Create a new messaging protocol handler with shared connection cache
	///
	/// Uses the same connection cache as other protocols (pairing, sync, file transfer)
	/// to follow Iroh best practice of one persistent connection per device pair
	pub fn new(
		device_registry: Arc<RwLock<crate::service::network::device::DeviceRegistry>>,
		endpoint: Option<Endpoint>,
		active_connections: Arc<RwLock<HashMap<(EndpointId, Vec<u8>), Connection>>>,
	) -> Self {
		Self {
			context: None,
			device_registry,
			endpoint,
			connections: active_connections,
			command_sender: None,
		}
	}

	/// Set the event loop channel after creation
	pub fn set_command_sender(
		&mut self,
		sender: tokio::sync::mpsc::UnboundedSender<
			crate::service::network::core::event_loop::EventLoopCommand,
		>,
	) {
		self.command_sender = Some(sender);
	}

	/// Set context after creation
	pub fn set_context(&mut self, context: Arc<crate::context::CoreContext>) {
		self.context = Some(context);
	}

	async fn handle_ping(
		&self,
		_from_device: Uuid,
		timestamp: crate::timestamp::Timestamp,
		_payload: Option<Vec<u8>>,
	) -> Result<Vec<u8>> {
		let response = Message::Pong {
			timestamp: crate::timestamp::Timestamp::now(),
			original_timestamp: timestamp,
		};

		serde_json::to_vec(&response).map_err(|e| NetworkingError::Serialization(e))
	}

	async fn handle_pong(
		&self,
		_from_device: Uuid,
		_timestamp: crate::timestamp::Timestamp,
		original_timestamp: crate::timestamp::Timestamp,
	) -> Result<Vec<u8>> {
		let now = crate::timestamp::Timestamp::now();
		let rtt = now.signed_duration_since(original_timestamp);

		tracing::debug!(rtt_ms = rtt.whole_milliseconds(), "Ping round trip");

		// Return empty response for pong
		Ok(Vec::new())
	}

	async fn handle_data(
		&self,
		from_device: Uuid,
		message_id: Uuid,
		content_type: String,
		payload: Vec<u8>,
	) -> Result<Vec<u8>> {
		// Process the data message
		tracing::debug!(
			%from_device,
			%content_type,
			bytes = payload.len(),
			"Received data message"
		);

		// Send acknowledgment
		let response = Message::Ack {
			message_id,
			success: true,
			error: None,
		};

		serde_json::to_vec(&response).map_err(|e| NetworkingError::Serialization(e))
	}

	async fn handle_ack(
		&self,
		_from_device: Uuid,
		message_id: Uuid,
		success: bool,
		error: Option<String>,
	) -> Result<Vec<u8>> {
		if success {
			tracing::debug!(%message_id, "Message acknowledged");
		} else {
			tracing::debug!(%message_id, ?error, "Message failed");
		}

		// Return empty response for ack
		Ok(Vec::new())
	}

	async fn handle_library_message(
		&self,
		_from_device: Uuid,
		library_msg: LibraryMessage,
	) -> Result<Vec<u8>> {
		use super::library_messages::{LibraryDiscoveryInfo, LibraryMessage};

		match library_msg {
			LibraryMessage::DiscoveryRequest { request_id } => {
				// Get context to access libraries
				let context = self.context.as_ref().ok_or_else(|| {
					NetworkingError::Protocol(
						"Context not available for library operations".to_string(),
					)
				})?;

				let library_manager = context.libraries().await;
				let libraries = library_manager.list().await;

				// Convert to discovery info
				let mut library_infos = Vec::new();
				for library in libraries {
					let library_id = library.id();
					let name = library.name().await;
					let config_guard = library.config().await;

					// Get library statistics from database
					let db = library.db();
					use crate::infra::db::entities;
					use sea_orm::{EntityTrait, PaginatorTrait};

					let entry_count = match entities::entry::Entity::find().count(db.conn()).await {
						Ok(count) => count,
						Err(_) => 0,
					};

					let location_count =
						match entities::location::Entity::find().count(db.conn()).await {
							Ok(count) => count,
							Err(_) => 0,
						};

					let device_count = match entities::device::Entity::find().count(db.conn()).await
					{
						Ok(count) => count,
						Err(_) => 0,
					};

					library_infos.push(LibraryDiscoveryInfo {
						id: library_id,
						name,
						description: config_guard.description.clone(),
						created_at: config_guard.created_at,
						total_entries: entry_count,
						total_locations: location_count,
						total_size_bytes: 0, // TODO: Calculate from entries
						device_count,
					});
				}

				let response = Message::Library(LibraryMessage::DiscoveryResponse {
					request_id,
					libraries: library_infos,
				});

				serde_json::to_vec(&response).map_err(|e| NetworkingError::Serialization(e))
			}

			LibraryMessage::RegisterDeviceRequest {
				request_id,
				library_id,
				device_id,
				device_name,
				device_slug,
				os_name,
				os_version,
				hardware_model,
				cpu_model,
				cpu_architecture,
				cpu_cores_physical,
				cpu_cores_logical,
				cpu_frequency_mhz,
				memory_total_bytes,
				form_factor,
				manufacturer,
				gpu_models,
				boot_disk_type,
				boot_disk_capacity_bytes,
				swap_total_bytes,
			} => {
				// Get context
				let context = self.context.as_ref().ok_or_else(|| {
					NetworkingError::Protocol(
						"Context not available for library operations".to_string(),
					)
				})?;

				let library_manager = context.libraries().await;

				// Determine which library to register device in
				let libraries = if let Some(lib_id) = library_id {
					// Specific library
					vec![library_manager.get_library(lib_id).await.ok_or_else(|| {
						NetworkingError::Protocol(format!("Library not found: {}", lib_id))
					})?]
				} else {
					// All libraries
					library_manager.list().await
				};

				// Register device in each library
				use crate::infra::db::entities;

				use sea_orm::{ActiveModelTrait, ColumnTrait, EntityTrait, QueryFilter, Set};

				let mut success = true;
				let mut error_msg = None;

				for library in libraries {
					let db = library.db();

					// Check if device already exists
					let existing = entities::device::Entity::find()
						.filter(entities::device::Column::Uuid.eq(device_id))
						.one(db.conn())
						.await;

					match existing {
						Ok(Some(existing_device)) => {
							// Device exists (from pre-registration) - update with full hardware
							let mut device_model: entities::device::ActiveModel =
								existing_device.into();

							// Update all fields with data from message
							device_model.name = Set(device_name.clone());
							device_model.slug = Set(device_slug.clone());
							device_model.os = Set(os_name.clone());
							device_model.os_version = Set(os_version.clone());
							device_model.hardware_model = Set(hardware_model.clone());
							device_model.cpu_model = Set(cpu_model.clone());
							device_model.cpu_architecture = Set(cpu_architecture.clone());
							device_model.cpu_cores_physical = Set(cpu_cores_physical);
							device_model.cpu_cores_logical = Set(cpu_cores_logical);
							device_model.cpu_frequency_mhz = Set(cpu_frequency_mhz);
							device_model.memory_total_bytes = Set(memory_total_bytes);
							device_model.form_factor = Set(form_factor.clone());
							device_model.manufacturer = Set(manufacturer.clone());
							device_model.gpu_models =
								Set(gpu_models.clone().map(|g| serde_json::json!(g)));
							device_model.boot_disk_type = Set(boot_disk_type.clone());
							device_model.boot_disk_capacity_bytes = Set(boot_disk_capacity_bytes);
							device_model.swap_total_bytes = Set(swap_total_bytes);
							device_model.is_online = Set(false);
							device_model.last_seen_at = Set(crate::timestamp::Timestamp::now());
							device_model.updated_at = Set(crate::timestamp::Timestamp::now());

							if let Err(e) = device_model.update(db.conn()).await {
								success = false;
								error_msg = Some(format!("Failed to update device: {}", e));
								break;
							}

							tracing::info!(
								"Updated existing device {} in library {} with full hardware specs",
								device_id,
								library.id()
							);
						}
						Ok(None) => {
							// Get existing slugs for collision detection
							let existing_slugs: Vec<String> =
								match entities::device::Entity::find().all(db.conn()).await {
									Ok(devices) => devices.iter().map(|d| d.slug.clone()).collect(),
									Err(e) => {
										success = false;
										error_msg = Some(format!("Database error: {}", e));
										break;
									}
								};

							// Check if the device's slug conflicts and rename if needed
							let unique_slug = crate::library::Library::ensure_unique_slug(
								&device_slug,
								&existing_slugs,
							);

							if unique_slug != device_slug {
								tracing::info!(
									"Device slug collision in library {}. Registering device as '{}' instead of '{}'",
									library.id(),
									unique_slug,
									device_slug
								);
							}

							// Register remote device with full hardware specs
							let device_model = entities::device::ActiveModel {
								id: sea_orm::ActiveValue::NotSet,
								uuid: Set(device_id),
								name: Set(device_name.clone()),
								slug: Set(unique_slug),
								os: Set(os_name.clone()),
								os_version: Set(os_version.clone()),
								hardware_model: Set(hardware_model.clone()),
								cpu_model: Set(cpu_model.clone()),
								cpu_architecture: Set(cpu_architecture.clone()),
								cpu_cores_physical: Set(cpu_cores_physical),
								cpu_cores_logical: Set(cpu_cores_logical),
								cpu_frequency_mhz: Set(cpu_frequency_mhz),
								memory_total_bytes: Set(memory_total_bytes),
								form_factor: Set(form_factor.clone()),
								manufacturer: Set(manufacturer.clone()),
								gpu_models: Set(gpu_models.clone().map(|g| serde_json::json!(g))),
								boot_disk_type: Set(boot_disk_type.clone()),
								boot_disk_capacity_bytes: Set(boot_disk_capacity_bytes),
								swap_total_bytes: Set(swap_total_bytes),
								network_addresses: Set(serde_json::json!([])),
								is_online: Set(false),
								last_seen_at: Set(crate::timestamp::Timestamp::now()),
								capabilities: Set(serde_json::json!({
									"indexing": true,
									"p2p": true,
									"volume_detection": true
								})),
								created_at: Set(crate::timestamp::Timestamp::now()),
								sync_enabled: Set(true),
								updated_at: Set(crate::timestamp::Timestamp::now()),
							};

							if let Err(e) = device_model.insert(db.conn()).await {
								success = false;
								error_msg = Some(format!("Failed to register device: {}", e));
								break;
							}

							tracing::info!(
								"Registered device {} in library {} with full hardware specs",
								device_id,
								library.id()
							);

							// Send RegisterDeviceRequest back to register ourselves with the new device
							let context_clone = context.clone();
							let sender_device_id = device_id;
							tokio::spawn(async move {
								// Get our device info
								if let Ok(our_device) = context_clone.device_manager.to_device() {
									// Get our slug for this library
									if let Some(lib_id) = library_id {
										if let Ok(our_slug) =
											context_clone.device_manager.slug_for_library(lib_id)
										{
											// Get networking
											if let Some(networking) =
												context_clone.get_networking().await
											{
												let our_register_request =
													LibraryMessage::RegisterDeviceRequest {
														request_id: Uuid::new_v4(),
														library_id,
														device_id: our_device.id,
														device_name: our_device.name,
														device_slug: our_slug,
														os_name: our_device.os.to_string(),
														os_version: our_device.os_version,
														hardware_model: our_device.hardware_model,
														cpu_model: our_device.cpu_model,
														cpu_architecture: our_device
															.cpu_architecture,
														cpu_cores_physical: our_device
															.cpu_cores_physical,
														cpu_cores_logical: our_device
															.cpu_cores_logical,
														cpu_frequency_mhz: our_device
															.cpu_frequency_mhz,
														memory_total_bytes: our_device
															.memory_total_bytes,
														form_factor: our_device
															.form_factor
															.map(|f| f.to_string()),
														manufacturer: our_device.manufacturer,
														gpu_models: our_device.gpu_models,
														boot_disk_type: our_device.boot_disk_type,
														boot_disk_capacity_bytes: our_device
															.boot_disk_capacity_bytes,
														swap_total_bytes: our_device
															.swap_total_bytes,
													};

												// Send to the device that just registered with us
												if let Err(e) = networking
													.send_library_request(
														sender_device_id,
														our_register_request,
													)
													.await
												{
													tracing::warn!(
														"Failed to send bidirectional RegisterDeviceRequest: {}",
														e
													);
												} else {
													tracing::info!(
														"Sent RegisterDeviceRequest back to {} for bidirectional registration",
														sender_device_id
													);
												}
											}
										}
									}
								}
							});
						}
						Err(e) => {
							success = false;
							error_msg = Some(format!("Database error: {}", e));
							break;
						}
					}
				}

				// Send response confirming registration
				let response = Message::Library(LibraryMessage::RegisterDeviceResponse {
					request_id,
					success,
					message: error_msg.clone(),
				});

				serde_json::to_vec(&response).map_err(|e| NetworkingError::Serialization(e))
			}

			LibraryMessage::DiscoveryResponse { .. }
			| LibraryMessage::RegisterDeviceResponse { .. } => {
				// These are responses, not requests
				Ok(Vec::new())
			}

			LibraryMessage::CreateSharedLibraryRequest {
				request_id,
				library_id,
				library_name,
				description,
				requesting_device_id,
				requesting_device_name,
				requesting_device_slug,
				requesting_device_os,
				requesting_device_os_version,
				requesting_device_hardware_model,
				requesting_device_cpu_model,
				requesting_device_cpu_architecture,
				requesting_device_cpu_cores_physical,
				requesting_device_cpu_cores_logical,
				requesting_device_cpu_frequency_mhz,
				requesting_device_memory_total_bytes,
				requesting_device_form_factor,
				requesting_device_manufacturer,
				requesting_device_gpu_models,
				requesting_device_boot_disk_type,
				requesting_device_boot_disk_capacity_bytes,
				requesting_device_swap_total_bytes,
			} => {
				tracing::info!(
					"Received CreateSharedLibraryRequest: {} ({}) from device {} (slug: {})",
					library_name,
					library_id,
					requesting_device_id,
					requesting_device_slug
				);

				let context = self.context.as_ref().ok_or_else(|| {
					NetworkingError::Protocol("Context not available".to_string())
				})?;

				let library_manager = context.libraries().await;

				// Check if library already exists
				if let Some(existing_library) = library_manager.get_library(library_id).await {
					tracing::info!("Library {} already exists, returning success", library_id);

					// Get this device's slug in the library
					let device_slug = context.device_manager.slug_for_library(library_id).ok();

					let response = Message::Library(LibraryMessage::CreateSharedLibraryResponse {
						request_id,
						success: true,
						message: Some("Library already exists".to_string()),
						device_slug,
					});
					return serde_json::to_vec(&response)
						.map_err(|e| NetworkingError::Serialization(e));
				}

				// Create library with specific UUID
				// Pre-register the requesting device with full hardware specs
				match library_manager
					.create_library_with_id_and_initial_device(
						library_id,
						library_name.clone(),
						description,
						requesting_device_id,
						requesting_device_name,
						requesting_device_slug,
						requesting_device_os,
						requesting_device_os_version,
						requesting_device_hardware_model,
						requesting_device_cpu_model,
						requesting_device_cpu_architecture,
						requesting_device_cpu_cores_physical,
						requesting_device_cpu_cores_logical,
						requesting_device_cpu_frequency_mhz,
						requesting_device_memory_total_bytes,
						requesting_device_form_factor,
						requesting_device_manufacturer,
						requesting_device_gpu_models,
						requesting_device_boot_disk_type,
						requesting_device_boot_disk_capacity_bytes,
						requesting_device_swap_total_bytes,
						context.clone(),
					)
					.await
				{
					Ok(_) => {
						tracing::info!("Successfully created shared library: {}", library_name);

						// Get this device's resolved slug in the new library
						// After ensure_device_registered, this will return the collision-resolved slug
						let device_slug = context.device_manager.slug_for_library(library_id).ok();

						let response =
							Message::Library(LibraryMessage::CreateSharedLibraryResponse {
								request_id,
								success: true,
								message: None,
								device_slug,
							});
						serde_json::to_vec(&response).map_err(|e| NetworkingError::Serialization(e))
					}
					Err(e) => {
						tracing::error!("Failed to create library: {}", e);
						let response =
							Message::Library(LibraryMessage::CreateSharedLibraryResponse {
								request_id,
								success: false,
								message: Some(e.to_string()),
								device_slug: None,
							});
						serde_json::to_vec(&response).map_err(|e| NetworkingError::Serialization(e))
					}
				}
			}

			LibraryMessage::CreateSharedLibraryResponse { .. } => {
				// This is a response, not a request
				Ok(Vec::new())
			}

			LibraryMessage::LibraryStateRequest {
				request_id,
				library_id,
			} => {
				tracing::info!("Received LibraryStateRequest for library {}", library_id);

				let context = self.context.as_ref().ok_or_else(|| {
					NetworkingError::Protocol("Context not available".to_string())
				})?;

				let library_manager = context.libraries().await;
				let library = library_manager
					.get_library(library_id)
					.await
					.ok_or_else(|| {
						NetworkingError::Protocol(format!("Library {} not found", library_id))
					})?;

				let db = library.db();

				// Query all device slugs from this library
				use crate::infra::db::entities;
				use sea_orm::EntityTrait;

				let devices = entities::device::Entity::find()
					.all(db.conn())
					.await
					.map_err(|e| NetworkingError::Protocol(format!("Database error: {}", e)))?;

				let device_slugs: Vec<String> = devices.iter().map(|d| d.slug.clone()).collect();

				tracing::info!(
					"Returning {} device slugs for library {}",
					device_slugs.len(),
					library_id
				);

				let response = Message::Library(LibraryMessage::LibraryStateResponse {
					request_id,
					library_id,
					library_name: library.name().await,
					device_slugs,
					device_count: devices.len(),
				});

				serde_json::to_vec(&response).map_err(|e| NetworkingError::Serialization(e))
			}

			LibraryMessage::LibraryStateResponse { .. } => {
				// This is a response, not a request
				Ok(Vec::new())
			}
		}
	}

	/// Send a library message to a remote node and wait for response
	/// Uses cached connections and creates new streams (Iroh best practice)
	pub async fn send_library_message(
		&self,
		node_id: EndpointId,
		message: LibraryMessage,
	) -> Result<LibraryMessage> {
		tracing::info!("Sending library message to node {}: {:?}", node_id, message);
		match self
			.send_request(node_id, Message::Library(message))
			.await?
		{
			Message::Library(lib_msg) => {
				tracing::debug!("Received library message response: {:?}", lib_msg);
				Ok(lib_msg)
			}
			_ => Err(NetworkingError::Protocol(
				"Expected Library message in response".to_string(),
			)),
		}
	}

	/// Sends a Wingdrop message to a node and returns its reply.
	pub async fn send_wingdrop_message(
		&self,
		node_id: EndpointId,
		message: crate::service::wingdrop::WingdropMessage,
	) -> Result<crate::service::wingdrop::WingdropMessage> {
		match self
			.send_request(node_id, Message::Wingdrop(message))
			.await?
		{
			Message::Wingdrop(reply) => Ok(reply),
			_ => Err(NetworkingError::Protocol(
				"Expected Wingdrop message in response".to_string(),
			)),
		}
	}

	/// Sends a device message to a node and returns its reply.
	///
	/// Sent once, with no retry on a fresh connection: a peer running a
	/// version without these messages closes the stream, and that is not a
	/// reason to open another connection to it.
	pub async fn send_device_message(
		&self,
		node_id: EndpointId,
		message: DeviceMessage,
	) -> Result<DeviceMessage> {
		match self
			.send_request_once(node_id, &Message::Device(message))
			.await?
		{
			Message::Device(reply) => Ok(reply),
			_ => Err(NetworkingError::Protocol(
				"Expected Device message in response".to_string(),
			)),
		}
	}

	/// Handles a device message from an authenticated paired device and
	/// returns the serialized reply, empty when there is none.
	async fn handle_device_message(&self, from_device: Uuid, message: DeviceMessage) -> Vec<u8> {
		let reply = match message {
			DeviceMessage::Info(info) => {
				let mut registry = self.device_registry.write().await;
				match registry.update_peer_info(from_device, &info).await {
					Ok(_) => Some(DeviceMessage::InfoAck),
					Err(error) => {
						tracing::warn!(device_id = %from_device, %error, "Rejected device info from peer");
						None
					}
				}
			}
			DeviceMessage::Unpaired => {
				tracing::info!(device_id = %from_device, "Peer removed the pairing, dropping it here too");
				let mut registry = self.device_registry.write().await;
				if let Err(error) = registry.forget_paired_device(from_device).await {
					tracing::error!(device_id = %from_device, %error, "Failed to drop a pairing the peer removed");
				}
				// Acknowledge even after a storage error: the device is
				// already gone from memory, and the peer has nothing to retry.
				Some(DeviceMessage::UnpairedAck)
			}
			DeviceMessage::InfoAck | DeviceMessage::UnpairedAck => None,
		};
		reply
			.and_then(|reply| serde_json::to_vec(&Message::Device(reply)).ok())
			.unwrap_or_default()
	}

	/// Sends one message and waits for the reply. Either side may close an
	/// idle or duplicate connection at any moment (reconnection keeps only
	/// one), so a request that dies on a closed connection before any reply
	/// is sent once more on a fresh one. Handlers treat repeats as no-ops.
	async fn send_request(&self, node_id: EndpointId, envelope: Message) -> Result<Message> {
		match self.send_request_once(node_id, &envelope).await {
			Err(NetworkingError::Transport(reason) | NetworkingError::ConnectionFailed(reason))
				if !reason.contains("timed out") =>
			{
				tracing::debug!(%node_id, %reason, "Request lost with its connection, retrying");
				self.connections.write().await.remove(&(
					node_id,
					crate::service::network::core::MESSAGING_ALPN.to_vec(),
				));
				self.send_request_once(node_id, &envelope).await
			}
			result => result,
		}
	}

	async fn send_request_once(&self, node_id: EndpointId, envelope: &Message) -> Result<Message> {
		use tokio::io::{AsyncReadExt, AsyncWriteExt};
		use tokio::time::{timeout, Duration};

		// Get or create cached connection
		let endpoint = self.endpoint.as_ref().ok_or_else(|| {
			NetworkingError::ConnectionFailed("No endpoint available".to_string())
		})?;

		let logger: Arc<dyn utils::NetworkLogger> = Arc::new(utils::SilentLogger);
		let alpn = crate::service::network::core::MESSAGING_ALPN;
		let cached = self
			.connections
			.read()
			.await
			.get(&(node_id, alpn.to_vec()))
			.is_some_and(|conn| conn.close_reason().is_none());
		let conn = utils::get_or_create_connection(
			self.connections.clone(),
			endpoint,
			node_id,
			alpn,
			&logger,
		)
		.await?;
		// The peer caches this connection and sends its own requests (a Wingdrop
		// decision, a library request) on it, so accept streams on it as on any
		// incoming connection. Without this, those requests time out.
		if !cached {
			if let Some(sender) = &self.command_sender {
				use crate::service::network::core::event_loop::EventLoopCommand;
				let _ = sender.send(EventLoopCommand::TrackOutboundConnection {
					node_id,
					conn: conn.clone(),
				});
			}
		}

		// Create new stream on existing connection
		let (mut send, mut recv) = conn.open_bi().await.map_err(|e| {
			NetworkingError::ConnectionFailed(format!("Failed to open stream: {}", e))
		})?;

		let msg_data =
			serde_json::to_vec(envelope).map_err(|e| NetworkingError::Serialization(e))?;

		// Send with length prefix
		let len = msg_data.len() as u32;
		send.write_all(&len.to_be_bytes())
			.await
			.map_err(|e| NetworkingError::Transport(format!("Failed to send length: {}", e)))?;
		send.write_all(&msg_data)
			.await
			.map_err(|e| NetworkingError::Transport(format!("Failed to send data: {}", e)))?;

		// Properly close stream (Iroh best practice)
		send.finish()
			.map_err(|e| NetworkingError::Transport(format!("Failed to finish stream: {}", e)))?;

		tracing::debug!("Message sent, waiting for response...");

		// Read response with timeout
		let result = timeout(Duration::from_secs(30), async {
			let mut len_buf = [0u8; 4];
			recv.read_exact(&mut len_buf).await.map_err(|e| {
				NetworkingError::Transport(format!("Failed to read response length: {}", e))
			})?;
			let resp_len = u32::from_be_bytes(len_buf) as usize;
			if resp_len > MAX_MESSAGE_SIZE {
				return Err(NetworkingError::Protocol(format!(
					"Response of {} bytes exceeds the {} byte limit",
					resp_len, MAX_MESSAGE_SIZE
				)));
			}

			tracing::debug!("Receiving response of {} bytes", resp_len);

			let mut resp_buf = vec![0u8; resp_len];
			recv.read_exact(&mut resp_buf).await.map_err(|e| {
				NetworkingError::Transport(format!("Failed to read response: {}", e))
			})?;
			Ok::<_, NetworkingError>(resp_buf)
		})
		.await;

		let resp_buf = match result {
			Ok(Ok(buf)) => buf,
			Ok(Err(e)) => return Err(e),
			Err(_) => {
				return Err(NetworkingError::Transport(
					"Request timed out after 30s".to_string(),
				))
			}
		};

		serde_json::from_slice(&resp_buf).map_err(NetworkingError::Serialization)
	}

	/// Handles a Wingdrop message from an authenticated device and returns
	/// the serialized reply.
	async fn handle_wingdrop_message(
		&self,
		from_device: Uuid,
		message: crate::service::wingdrop::WingdropMessage,
	) -> Vec<u8> {
		use crate::service::wingdrop::{self, WingdropMessage};

		let reply = match self.context.as_ref() {
			None => WingdropMessage::Rejected {
				drop_id: wingdrop_id(&message),
				reason: "This device is not ready to receive files".to_string(),
			},
			Some(context) => {
				let config = crate::config::AppConfig::load_from(&context.data_dir)
					.map(|c| c.wingdrop)
					.unwrap_or_default();
				if matches!(message, WingdropMessage::Offer(_)) && !config.enabled {
					WingdropMessage::Rejected {
						drop_id: wingdrop_id(&message),
						reason: "This device is not accepting Wingdrop files".to_string(),
					}
				} else {
					let is_offer = matches!(message, WingdropMessage::Offer(_));
					let from_name = {
						let registry = self.device_registry.read().await;
						device_name(&registry, from_device)
					};
					let auto_accept = config
						.auto_accept
						.then(|| wingdrop::destination_root(config.destination.as_deref()));
					let (reply, auto) = context.wingdrop.handle_message(
						from_device,
						from_name,
						message,
						&context.events,
						auto_accept,
					);
					if is_offer && matches!(reply, WingdropMessage::OfferReceived { .. }) {
						spawn_offer_expiry(context.clone());
					}
					if let Some(auto) = auto {
						spawn_send_decision(context.clone(), auto);
					}
					reply
				}
			}
		};
		serde_json::to_vec(&Message::Wingdrop(reply)).unwrap_or_default()
	}
}

#[async_trait]
impl ProtocolHandler for MessagingProtocolHandler {
	fn protocol_name(&self) -> &str {
		"messaging"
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

		// Simple request-response messaging over streams
		loop {
			// Read message length (4 bytes)
			let mut len_buf = [0u8; 4];
			match recv.read_exact(&mut len_buf).await {
				Ok(_) => {}
				Err(_) => break, // Connection closed
			}
			let msg_len = u32::from_be_bytes(len_buf) as usize;
			if msg_len > MAX_MESSAGE_SIZE {
				tracing::warn!(
					%remote_node_id,
					msg_len,
					"Closing messaging stream: frame exceeds the size limit"
				);
				break;
			}

			let mut msg_buf = vec![0u8; msg_len];
			if let Err(e) = recv.read_exact(&mut msg_buf).await {
				tracing::debug!(%remote_node_id, error = %e, "Failed to read message");
				break;
			}

			// Deserialize and handle
			match serde_json::from_slice::<Message>(&msg_buf) {
				Ok(message) => {
					// Process message based on type
					let response = match &message {
						Message::Ping { timestamp, payload } => {
							let pong = Message::Pong {
								timestamp: crate::timestamp::Timestamp::now(),
								original_timestamp: *timestamp,
							};
							serde_json::to_vec(&pong).unwrap_or_default()
						}
						Message::Data { message_id, .. } => {
							let ack = Message::Ack {
								message_id: *message_id,
								success: true,
								error: None,
							};
							serde_json::to_vec(&ack).unwrap_or_default()
						}
						Message::Library(lib_msg) => {
							// Handle library message - need to derive device_id from node_id
							// For now, use a placeholder (TODO: proper mapping)
							// Map node_id to device_id using registry
							let device_id_opt = {
								let registry = self.device_registry.read().await;
								registry.get_device_by_node(remote_node_id)
							};

							let resp = match device_id_opt {
								Some(device_id) => {
									match self
										.handle_library_message(device_id, lib_msg.clone())
										.await
									{
										Ok(resp) => resp,
										Err(e) => {
											tracing::error!(
												"Failed to handle library message: {}",
												e
											);
											Vec::new()
										}
									}
								}
								None => {
									tracing::warn!(
										"Received library message from unknown node {}",
										remote_node_id
									);
									Vec::new()
								}
							};
							resp
						}
						Message::Wingdrop(drop_msg) => {
							let device_id_opt = {
								let registry = self.device_registry.read().await;
								registry.get_device_by_node(remote_node_id)
							};
							match device_id_opt {
								Some(device_id) => {
									self.handle_wingdrop_message(device_id, drop_msg.clone())
										.await
								}
								None => {
									tracing::warn!(
										"Received Wingdrop message from unknown node {}",
										remote_node_id
									);
									serde_json::to_vec(&Message::Wingdrop(
										crate::service::wingdrop::WingdropMessage::Rejected {
											drop_id: wingdrop_id(drop_msg),
											reason: "Unknown device".to_string(),
										},
									))
									.unwrap_or_default()
								}
							}
						}
						Message::Device(device_msg) => {
							let device_id_opt = {
								let registry = self.device_registry.read().await;
								registry.get_device_by_node(remote_node_id)
							};
							match device_id_opt {
								Some(device_id) => {
									self.handle_device_message(device_id, device_msg.clone())
										.await
								}
								None => {
									// Only a paired device may describe itself or
									// end a pairing; anyone else gets no answer.
									tracing::warn!(
										"Received device message from unknown node {}",
										remote_node_id
									);
									Vec::new()
								}
							}
						}
						Message::Goodbye { reason, .. } => {
							// Received graceful disconnect from remote device
							tracing::debug!(%remote_node_id, %reason, "Remote device disconnecting gracefully");
							// Close the stream by breaking the loop
							break;
						}
						_ => Vec::new(), // No response for Pong/Ack
					};

					// Send response if any
					if !response.is_empty() {
						let len = response.len() as u32;
						if send.write_all(&len.to_be_bytes()).await.is_err() {
							break;
						}
						if send.write_all(&response).await.is_err() {
							break;
						}
						let _ = send.flush().await;
					}
				}
				Err(e) => {
					tracing::warn!(%remote_node_id, error = %e, "Failed to deserialize message");
					break;
				}
			}
		}
	}

	async fn handle_request(&self, from_device: Uuid, request_data: Vec<u8>) -> Result<Vec<u8>> {
		let message: Message =
			serde_json::from_slice(&request_data).map_err(|e| NetworkingError::Serialization(e))?;

		match message {
			Message::Ping { timestamp, payload } => {
				self.handle_ping(from_device, timestamp, payload).await
			}
			Message::Pong {
				timestamp,
				original_timestamp,
			} => {
				self.handle_pong(from_device, timestamp, original_timestamp)
					.await
			}
			Message::Data {
				message_id,
				content_type,
				payload,
			} => {
				self.handle_data(from_device, message_id, content_type, payload)
					.await
			}
			Message::Ack {
				message_id,
				success,
				error,
			} => {
				self.handle_ack(from_device, message_id, success, error)
					.await
			}
			Message::Library(lib_msg) => self.handle_library_message(from_device, lib_msg).await,
			Message::Wingdrop(drop_msg) => {
				Ok(self.handle_wingdrop_message(from_device, drop_msg).await)
			}
			Message::Device(device_msg) => {
				Ok(self.handle_device_message(from_device, device_msg).await)
			}
			Message::Goodbye { reason, .. } => {
				tracing::debug!(%from_device, %reason, "Device disconnecting gracefully");
				// Return empty response, connection will be closed by the sender
				Ok(Vec::new())
			}
		}
	}

	async fn handle_response(
		&self,
		_from_device: Uuid,
		_from_node: EndpointId,
		_response_data: Vec<u8>,
	) -> Result<()> {
		// Messaging protocol handles responses in handle_request
		Ok(())
	}

	async fn handle_event(&self, _event: ProtocolEvent) -> Result<()> {
		// Basic messaging doesn't need special event handling
		Ok(())
	}
}

fn wingdrop_id(message: &crate::service::wingdrop::WingdropMessage) -> Uuid {
	use crate::service::wingdrop::WingdropMessage::*;
	match message {
		Offer(offer) => offer.id,
		OfferReceived { drop_id }
		| Decision { drop_id, .. }
		| Finished { drop_id, .. }
		| Cancelled { drop_id, .. }
		| Ack { drop_id }
		| Rejected { drop_id, .. } => *drop_id,
	}
}

/// The name a paired device announced, for showing who sends an offer.
fn device_name(
	registry: &crate::service::network::device::DeviceRegistry,
	device_id: Uuid,
) -> String {
	use crate::service::network::device::DeviceState;
	match registry.get_device_state(device_id) {
		Some(
			DeviceState::Paired { info, .. }
			| DeviceState::Connected { info, .. }
			| DeviceState::Disconnected { info, .. },
		) => info.device_name.clone(),
		_ => device_id.to_string(),
	}
}

/// Expires the offer if nobody answers in time, so its prompt closes.
fn spawn_offer_expiry(context: Arc<crate::context::CoreContext>) {
	use crate::service::wingdrop;
	tokio::spawn(async move {
		tokio::time::sleep(wingdrop::OFFER_TTL + std::time::Duration::from_secs(1)).await;
		for offer in context.wingdrop.expire_pending() {
			wingdrop::emit_status(&context.events, offer.id, wingdrop::WingdropStatus::Expired);
		}
	});
}

/// Tells the sender an offer was accepted on arrival.
fn spawn_send_decision(
	context: Arc<crate::context::CoreContext>,
	auto: crate::service::wingdrop::AutoAccepted,
) {
	tokio::spawn(async move {
		let destinations = auto
			.destinations
			.iter()
			.map(|p| p.to_string_lossy().into_owned())
			.collect();
		if let Err(error) = crate::service::wingdrop::send_decision(
			&context,
			auto.device_id,
			auto.drop_id,
			true,
			destinations,
		)
		.await
		{
			tracing::warn!(drop_id = %auto.drop_id, %error, "Could not send an automatic Wingdrop decision");
			context.wingdrop.cancel_incoming(auto.drop_id, None);
		}
	});
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::crypto::key_manager::KeyManager;
	use crate::device::DeviceManager;
	use crate::service::network::device::{
		DeviceInfo, DeviceRegistry, DeviceState, DeviceType, PairingType, SessionKeys,
	};
	use crate::service::network::protocol::PeerDeviceInfo;
	use crate::service::network::utils::identity::NetworkFingerprint;
	use tempfile::TempDir;
	use tokio::io::{AsyncReadExt, AsyncWriteExt};

	struct Peer {
		handler: Arc<MessagingProtocolHandler>,
		registry: Arc<RwLock<DeviceRegistry>>,
		device_id: Uuid,
		node_id: EndpointId,
		_dir: TempDir,
	}

	/// A handler whose registry holds one paired device with stale info.
	async fn handler_with_paired_device() -> Peer {
		let dir = TempDir::new().unwrap();
		let key_manager = Arc::new(
			KeyManager::new_with_fallback(
				dir.path().to_path_buf(),
				Some(dir.path().join("device_key")),
			)
			.unwrap(),
		);
		let device_manager = Arc::new(
			DeviceManager::init(&dir.path().to_path_buf(), key_manager.clone(), None).unwrap(),
		);
		let mut registry =
			DeviceRegistry::new(device_manager, key_manager, Arc::new(utils::SilentLogger));

		let device_id = Uuid::new_v4();
		let node_id = iroh::SecretKey::generate().public();
		registry
			.complete_pairing(
				device_id,
				DeviceInfo {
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
				},
				SessionKeys::from_shared_secret(vec![7; 32]),
				None,
				PairingType::Direct,
				None,
				None,
			)
			.await
			.unwrap();

		let registry = Arc::new(RwLock::new(registry));
		let handler = Arc::new(MessagingProtocolHandler::new(
			registry.clone(),
			None,
			Arc::new(RwLock::new(HashMap::new())),
		));
		Peer {
			handler,
			registry,
			device_id,
			node_id,
			_dir: dir,
		}
	}

	fn current_info() -> PeerDeviceInfo {
		PeerDeviceInfo {
			device_name: "motorola moto g(7)".to_string(),
			device_slug: "motorola-moto-g-7".to_string(),
			device_type: DeviceType::Mobile,
			os_version: "android".to_string(),
			app_version: "3.0.1".to_string(),
		}
	}

	/// Sends one framed message through `handle_stream`, as a peer with
	/// `from_node` as its authenticated identity, and returns the reply.
	async fn exchange(
		handler: &Arc<MessagingProtocolHandler>,
		from_node: EndpointId,
		message: &Message,
	) -> Option<Message> {
		let (client, server) = tokio::io::duplex(64 * 1024);
		let (server_read, server_write) = tokio::io::split(server);
		let (mut client_read, mut client_write) = tokio::io::split(client);

		let serving = handler.clone();
		let served = tokio::spawn(async move {
			serving
				.handle_stream(Box::new(server_write), Box::new(server_read), from_node)
				.await;
		});

		let body = serde_json::to_vec(message).unwrap();
		client_write
			.write_all(&(body.len() as u32).to_be_bytes())
			.await
			.unwrap();
		client_write.write_all(&body).await.unwrap();
		client_write.shutdown().await.unwrap();
		drop(client_write);

		let mut reply = Vec::new();
		client_read.read_to_end(&mut reply).await.unwrap();
		served.await.unwrap();
		if reply.is_empty() {
			return None;
		}
		let length = u32::from_be_bytes(reply[..4].try_into().unwrap()) as usize;
		assert_eq!(reply.len(), 4 + length, "one framed reply");
		Some(serde_json::from_slice(&reply[4..]).unwrap())
	}

	fn stored_name(registry: &DeviceRegistry, device_id: Uuid) -> Option<String> {
		match registry.get_device_state(device_id) {
			Some(
				DeviceState::Paired { info, .. }
				| DeviceState::Connected { info, .. }
				| DeviceState::Disconnected { info, .. },
			) => Some(info.device_name.clone()),
			_ => None,
		}
	}

	#[tokio::test]
	async fn info_from_a_paired_device_updates_the_registry_and_is_acknowledged() {
		let peer = handler_with_paired_device().await;

		let reply = exchange(
			&peer.handler,
			peer.node_id,
			&Message::Device(DeviceMessage::Info(current_info())),
		)
		.await;

		assert!(matches!(
			reply,
			Some(Message::Device(DeviceMessage::InfoAck))
		));
		let registry = peer.registry.read().await;
		assert_eq!(
			stored_name(&registry, peer.device_id).as_deref(),
			Some("motorola moto g(7)")
		);
		let persisted = registry
			.get_persisted_device(peer.device_id)
			.await
			.unwrap()
			.unwrap();
		assert_eq!(PeerDeviceInfo::from(&persisted.device_info), current_info());
	}

	#[tokio::test]
	async fn unpaired_from_a_paired_device_drops_the_pairing_and_is_acknowledged() {
		let peer = handler_with_paired_device().await;

		let reply = exchange(
			&peer.handler,
			peer.node_id,
			&Message::Device(DeviceMessage::Unpaired),
		)
		.await;

		assert!(matches!(
			reply,
			Some(Message::Device(DeviceMessage::UnpairedAck))
		));
		let registry = peer.registry.read().await;
		assert!(registry.get_device_state(peer.device_id).is_none());
		assert!(registry.get_device_by_node(peer.node_id).is_none());
		assert!(registry
			.get_persisted_device(peer.device_id)
			.await
			.unwrap()
			.is_none());
	}

	#[tokio::test]
	async fn device_messages_from_an_unknown_node_change_nothing() {
		let peer = handler_with_paired_device().await;
		let stranger = iroh::SecretKey::generate().public();

		for message in [DeviceMessage::Unpaired, DeviceMessage::Info(current_info())] {
			let reply = exchange(&peer.handler, stranger, &Message::Device(message)).await;
			assert!(reply.is_none(), "a stranger gets no answer");
		}

		let registry = peer.registry.read().await;
		assert_eq!(
			stored_name(&registry, peer.device_id).as_deref(),
			Some("WingDrive Mobile")
		);
	}

	#[tokio::test]
	async fn invalid_info_is_not_stored_or_acknowledged() {
		let peer = handler_with_paired_device().await;
		let mut info = current_info();
		info.device_name = "x".repeat(4096);

		let reply = exchange(
			&peer.handler,
			peer.node_id,
			&Message::Device(DeviceMessage::Info(info)),
		)
		.await;

		assert!(reply.is_none());
		assert_eq!(
			stored_name(&*peer.registry.read().await, peer.device_id).as_deref(),
			Some("WingDrive Mobile")
		);
	}
	#[tokio::test]
	async fn an_oversized_frame_closes_the_stream_before_any_read() {
		let peer = handler_with_paired_device().await;
		let (client, server) = tokio::io::duplex(1024);
		let (server_read, server_write) = tokio::io::split(server);
		let (_client_read, mut client_write) = tokio::io::split(client);
		let serving = peer.handler.clone();
		let node = peer.node_id;
		let served = tokio::spawn(async move {
			serving
				.handle_stream(Box::new(server_write), Box::new(server_read), node)
				.await;
		});

		// Announce a 4 GiB message and keep the stream open: the handler must
		// refuse the length instead of allocating and waiting for the body.
		client_write
			.write_all(&u32::MAX.to_be_bytes())
			.await
			.unwrap();
		client_write.flush().await.unwrap();
		tokio::time::timeout(std::time::Duration::from_secs(5), served)
			.await
			.expect("the handler closes the stream")
			.unwrap();
	}

	#[tokio::test]
	async fn basic_messages_get_their_replies_over_a_stream() {
		let peer = handler_with_paired_device().await;
		let stranger = iroh::SecretKey::generate().public();
		let sent_at = crate::timestamp::Timestamp::now();

		let reply = exchange(
			&peer.handler,
			stranger,
			&Message::Ping {
				timestamp: sent_at,
				payload: Some(vec![1, 2]),
			},
		)
		.await;
		assert!(matches!(
			reply,
			Some(Message::Pong { original_timestamp, .. }) if original_timestamp == sent_at
		));

		let message_id = Uuid::new_v4();
		let reply = exchange(
			&peer.handler,
			stranger,
			&Message::Data {
				message_id,
				content_type: "text/plain".to_string(),
				payload: b"hello".to_vec(),
			},
		)
		.await;
		assert!(matches!(
			reply,
			Some(Message::Ack { message_id: id, success: true, error: None }) if id == message_id
		));

		for silent in [
			Message::Pong {
				timestamp: sent_at,
				original_timestamp: sent_at,
			},
			Message::Ack {
				message_id,
				success: false,
				error: Some("lost".to_string()),
			},
			Message::Goodbye {
				reason: "shutting down".to_string(),
				timestamp: sent_at,
			},
			// Only paired devices may ask about libraries.
			Message::Library(LibraryMessage::DiscoveryRequest {
				request_id: Uuid::new_v4(),
			}),
		] {
			assert!(exchange(&peer.handler, stranger, &silent).await.is_none());
		}

		// A paired device asking without a core context gets no answer either.
		assert!(exchange(
			&peer.handler,
			peer.node_id,
			&Message::Library(LibraryMessage::DiscoveryRequest {
				request_id: Uuid::new_v4(),
			}),
		)
		.await
		.is_none());
	}

	#[tokio::test]
	async fn wingdrop_messages_are_rejected_without_a_known_sender_or_context() {
		use crate::service::wingdrop::WingdropMessage;

		let peer = handler_with_paired_device().await;
		let drop_id = Uuid::new_v4();
		let message = Message::Wingdrop(WingdropMessage::Cancelled {
			drop_id,
			reason: None,
		});

		let reply = exchange(
			&peer.handler,
			iroh::SecretKey::generate().public(),
			&message,
		)
		.await;
		assert!(matches!(
			reply,
			Some(Message::Wingdrop(WingdropMessage::Rejected { drop_id: id, reason }))
				if id == drop_id && reason == "Unknown device"
		));

		let reply = exchange(&peer.handler, peer.node_id, &message).await;
		assert!(matches!(
			reply,
			Some(Message::Wingdrop(WingdropMessage::Rejected { drop_id: id, reason }))
				if id == drop_id && reason.contains("not ready")
		));
	}

	#[tokio::test]
	async fn a_malformed_frame_ends_the_stream_without_a_reply() {
		let peer = handler_with_paired_device().await;
		let (client, server) = tokio::io::duplex(1024);
		let (server_read, server_write) = tokio::io::split(server);
		let (mut client_read, mut client_write) = tokio::io::split(client);
		let serving = peer.handler.clone();
		let node = peer.node_id;
		let served = tokio::spawn(async move {
			serving
				.handle_stream(Box::new(server_write), Box::new(server_read), node)
				.await;
		});
		client_write.write_all(&5u32.to_be_bytes()).await.unwrap();
		client_write.write_all(b"{oops").await.unwrap();
		client_write.flush().await.unwrap();
		served.await.unwrap();
		let mut reply = Vec::new();
		client_read.read_to_end(&mut reply).await.unwrap();
		assert!(reply.is_empty());

		// A body shorter than its length prefix also ends the stream.
		let (client, server) = tokio::io::duplex(1024);
		let (server_read, server_write) = tokio::io::split(server);
		let (_client_read, mut client_write) = tokio::io::split(client);
		let serving = peer.handler.clone();
		let served = tokio::spawn(async move {
			serving
				.handle_stream(Box::new(server_write), Box::new(server_read), node)
				.await;
		});
		client_write.write_all(&64u32.to_be_bytes()).await.unwrap();
		client_write.write_all(b"{}").await.unwrap();
		client_write.shutdown().await.unwrap();
		drop(client_write);
		served.await.unwrap();
	}

	#[tokio::test]
	async fn direct_requests_dispatch_every_message_kind() {
		use crate::service::wingdrop::WingdropMessage;

		let peer = handler_with_paired_device().await;
		let handler = &peer.handler;
		let from = peer.device_id;
		let now = crate::timestamp::Timestamp::now();
		let request = |message: &Message| serde_json::to_vec(message).unwrap();

		let pong: Message = serde_json::from_slice(
			&handler
				.handle_request(
					from,
					request(&Message::Ping {
						timestamp: now,
						payload: None,
					}),
				)
				.await
				.unwrap(),
		)
		.unwrap();
		assert!(
			matches!(pong, Message::Pong { original_timestamp, .. } if original_timestamp == now)
		);

		let message_id = Uuid::new_v4();
		let ack: Message = serde_json::from_slice(
			&handler
				.handle_request(
					from,
					request(&Message::Data {
						message_id,
						content_type: "application/octet-stream".to_string(),
						payload: vec![0; 3],
					}),
				)
				.await
				.unwrap(),
		)
		.unwrap();
		assert!(matches!(ack, Message::Ack { message_id: id, .. } if id == message_id));

		for empty in [
			Message::Pong {
				timestamp: now,
				original_timestamp: now,
			},
			Message::Ack {
				message_id,
				success: true,
				error: None,
			},
			Message::Ack {
				message_id,
				success: false,
				error: Some("nope".to_string()),
			},
			Message::Goodbye {
				reason: "bye".to_string(),
				timestamp: now,
			},
		] {
			assert!(handler
				.handle_request(from, request(&empty))
				.await
				.unwrap()
				.is_empty());
		}

		// Library requests need the core context.
		assert!(handler
			.handle_request(
				from,
				request(&Message::Library(LibraryMessage::DiscoveryRequest {
					request_id: Uuid::new_v4(),
				})),
			)
			.await
			.is_err());
		// Responses that arrive as requests are ignored.
		assert!(handler
			.handle_request(
				from,
				request(&Message::Library(LibraryMessage::DiscoveryResponse {
					request_id: Uuid::new_v4(),
					libraries: vec![],
				})),
			)
			.await
			.unwrap()
			.is_empty());

		let drop_id = Uuid::new_v4();
		let rejected: Message = serde_json::from_slice(
			&handler
				.handle_request(
					from,
					request(&Message::Wingdrop(WingdropMessage::Ack { drop_id })),
				)
				.await
				.unwrap(),
		)
		.unwrap();
		assert!(matches!(
			rejected,
			Message::Wingdrop(WingdropMessage::Rejected { drop_id: id, .. }) if id == drop_id
		));

		let ack: Message = serde_json::from_slice(
			&handler
				.handle_request(
					from,
					request(&Message::Device(DeviceMessage::Info(current_info()))),
				)
				.await
				.unwrap(),
		)
		.unwrap();
		assert!(matches!(ack, Message::Device(DeviceMessage::InfoAck)));
		assert!(handler
			.handle_request(from, request(&Message::Device(DeviceMessage::InfoAck)))
			.await
			.unwrap()
			.is_empty());

		assert!(handler.handle_request(from, b"[]".to_vec()).await.is_err());
		handler
			.handle_response(from, peer.node_id, vec![])
			.await
			.unwrap();
		handler
			.handle_event(ProtocolEvent::DeviceConnected { device_id: from })
			.await
			.unwrap();
		assert_eq!(handler.protocol_name(), "messaging");
		assert!(handler
			.as_any()
			.downcast_ref::<MessagingProtocolHandler>()
			.is_some());
	}

	#[tokio::test]
	async fn sending_without_an_endpoint_fails_fast() {
		use crate::service::wingdrop::WingdropMessage;

		let peer = handler_with_paired_device().await;
		let node = peer.node_id;
		assert!(peer
			.handler
			.send_library_message(
				node,
				LibraryMessage::DiscoveryRequest {
					request_id: Uuid::new_v4(),
				},
			)
			.await
			.is_err());
		assert!(peer
			.handler
			.send_wingdrop_message(
				node,
				WingdropMessage::Ack {
					drop_id: Uuid::new_v4(),
				},
			)
			.await
			.is_err());
		assert!(peer
			.handler
			.send_device_message(node, DeviceMessage::Unpaired)
			.await
			.is_err());
	}
}
