//! Basic messaging protocol handler

use super::{
	access::AccessMessage, device_messages::DeviceMessage, library_messages::LibraryMessage,
	ProtocolEvent, ProtocolHandler,
};
use crate::library::{
	access::{authorize, AccessQuestion, Action, Refused, Resource},
	LibraryError,
};
use crate::service::network::{device::PairedPeer, utils, NetworkingError, Result};
use crate::service::wingdrop::{self, WingdropMessage};
use async_trait::async_trait;
use iroh::{endpoint::Connection, Endpoint, EndpointAddr, EndpointId};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::RwLock;
use uuid::Uuid;

/// Largest message frame either side reads. The length prefix comes from the
/// peer, and unpaired nodes may open messaging streams, so it is checked
/// before the buffer is allocated.
const MAX_MESSAGE_SIZE: usize = 16 * 1024 * 1024;

/// How long a request waits for a connection, and then for its reply.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);

/// How long a Wingdrop request waits on a connection that was already open
/// before it tries a new one. A phone that was suspended leaves a connection
/// that looks open and never answers.
const STALE_CONNECTION_TIMEOUT: Duration = Duration::from_secs(10);

/// Starts the reason of every request that ran out of time.
const TIMED_OUT: &str = "Request timed out";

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
	Wingdrop(WingdropMessage),
	/// The sender's current description, or the end of its pairing
	Device(DeviceMessage),
	/// Who may use a library
	Access(AccessMessage),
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
		who: &PairedPeer,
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
					// One that this device may not see is not even mentioned.
					if check(context, who, Action::Read, &library).await.is_err() {
						continue;
					}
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

				// Nobody here said yet what it may see.
				if library_infos.is_empty() && matches!(context.access.choice(who).await, Ok(None))
				{
					context.access.ask(who, AccessQuestion::Look, None);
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

				// The libraries that it may use, or the reason why there is none. A
				// device describes itself and no other one.
				let asked_for = match library_id {
					_ if device_id != who.device_id => Vec::new(),
					Some(id) => library_manager.get_library(id).await.into_iter().collect(),
					None => library_manager.list().await,
				};
				let mut refusal = Refused::NO_ACCESS.to_string();
				let mut libraries = Vec::with_capacity(asked_for.len());
				for library in asked_for {
					match check(context, who, Action::Register, &library).await {
						Ok(()) => libraries.push(library),
						Err(refused) => refusal = refused.for_peer().to_string(),
					}
				}
				if libraries.is_empty() {
					let response = Message::Library(LibraryMessage::RegisterDeviceResponse {
						request_id,
						success: false,
						message: Some(refusal),
					});
					return serde_json::to_vec(&response).map_err(NetworkingError::Serialization);
				}

				// Register device in each library
				use crate::infra::db::entities;

				use sea_orm::{ActiveModelTrait, ColumnTrait, EntityTrait, QueryFilter, Set};

				let mut success = true;
				let mut error_msg = None;

				for library in libraries {
					let db = library.db();

					// An address leads to one device, so nobody gets the one of another
					// device, also not later under a new name.
					let taken: Vec<String> = match entities::device::Entity::find()
						.filter(entities::device::Column::Uuid.ne(device_id))
						.all(db.conn())
						.await
					{
						Ok(others) => others.into_iter().map(|other| other.slug).collect(),
						Err(e) => {
							success = false;
							error_msg = Some(format!("Database error: {}", e));
							break;
						}
					};
					let unique_slug =
						crate::library::Library::ensure_unique_slug(&device_slug, &taken);
					if unique_slug != device_slug {
						tracing::info!(
							"Device slug collision in library {}. Registering device as '{}' instead of '{}'",
							library.id(),
							unique_slug,
							device_slug
						);
					}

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
							device_model.slug = Set(unique_slug);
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
				let refuse = |message: &str| {
					serde_json::to_vec(&Message::Library(
						LibraryMessage::CreateSharedLibraryResponse {
							request_id,
							success: false,
							message: Some(message.to_string()),
							device_slug: None,
						},
					))
					.map_err(NetworkingError::Serialization)
				};
				if requesting_device_id != who.device_id {
					return refuse(Refused::NO_ACCESS);
				}

				// Check if library already exists
				if let Some(existing_library) = library_manager.get_library(library_id).await {
					if let Err(refused) =
						check(context, who, Action::Register, &existing_library).await
					{
						return refuse(refused.for_peer());
					}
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

				if let Err(refused) =
					authorize(context, who, Action::Create, Resource::NewLibrary).await
				{
					if refused.undecided {
						let question = AccessQuestion::Library {
							library_id,
							library_name,
						};
						context.access.ask(who, question, None);
					}
					return refuse(refused.for_peer());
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
					Ok(library) => {
						tracing::info!("Successfully created shared library: {}", library_name);
						// Its manager follows with the records of the library.
						context.access.joined(&library, who).await?;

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
						// That it is here, and where, is not for every device. The log has
						// the reason.
						tracing::error!("Failed to create library: {}", e);
						match e {
							LibraryError::AlreadyExists(_)
								if context.access.role(who, library_id).await.is_some() =>
							{
								refuse(
									"The other device has this library, but it is not open there",
								)
							}
							LibraryError::AlreadyExists(_) => refuse(Refused::NO_ACCESS),
							_ => refuse("The other device could not make the library"),
						}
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

				// No answer to a device without access, as for a library that is not here.
				let refused = || NetworkingError::Protocol(Refused::NO_ACCESS.to_string());
				let library_manager = context.libraries().await;
				let library = library_manager
					.get_library(library_id)
					.await
					.ok_or_else(refused)?;
				check(context, who, Action::Read, &library)
					.await
					.map_err(|_| refused())?;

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
	///
	/// The receiver treats a repeated message as the same one, so a request
	/// that gets no answer on an old connection is sent again on a new one.
	pub async fn send_wingdrop_message(
		&self,
		node_id: EndpointId,
		message: WingdropMessage,
	) -> Result<WingdropMessage> {
		let envelope = Message::Wingdrop(message);
		let reply = match self.open_connection(node_id).await {
			None => self.send_request(node_id, envelope).await,
			Some(old) => {
				match self
					.send_request_once(node_id, &envelope, STALE_CONNECTION_TIMEOUT)
					.await
				{
					Err(
						NetworkingError::Transport(reason)
						| NetworkingError::ConnectionFailed(reason),
					) => {
						tracing::debug!(%node_id, %reason, "No answer on the open connection, trying a new one");
						self.forget_connection(node_id, &old).await;
						self.send_request_once(node_id, &envelope, REQUEST_TIMEOUT)
							.await
					}
					result => result,
				}
			}
		};
		match reply? {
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
			.send_request_once(node_id, &Message::Device(message), REQUEST_TIMEOUT)
			.await?
		{
			Message::Device(reply) => Ok(reply),
			_ => Err(NetworkingError::Protocol(
				"Expected Device message in response".to_string(),
			)),
		}
	}

	/// Sends a message about access to a node and returns its reply.
	///
	/// Sent once, like a device message: a version without it closes the stream.
	pub async fn send_access_message(
		&self,
		node_id: EndpointId,
		message: AccessMessage,
	) -> Result<AccessMessage> {
		match self
			.send_request_once(node_id, &Message::Access(message), REQUEST_TIMEOUT)
			.await?
		{
			Message::Access(reply) => Ok(reply),
			_ => Err(NetworkingError::Protocol(
				"Expected Access message in response".to_string(),
			)),
		}
	}

	/// Answers a library or access message, or says nothing to a device that is
	/// not paired and to one that may not hear the reason.
	async fn answer_about_libraries(&self, who: Option<PairedPeer>, message: Message) -> Vec<u8> {
		let Some(who) = who else {
			tracing::warn!("A device that is not paired asked about libraries");
			return Vec::new();
		};
		let answer = match (message, &self.context) {
			(Message::Library(message), _) => self.handle_library_message(&who, message).await,
			(Message::Access(message), Some(context)) => {
				super::access::answer(context, &who, message)
					.await
					.and_then(|reply| Ok(serde_json::to_vec(&Message::Access(reply))?))
			}
			_ => Ok(Vec::new()),
		};
		answer.unwrap_or_else(|error| {
			tracing::error!(device_id = %who.device_id, %error, "Failed to answer about a library");
			Vec::new()
		})
	}

	/// Asks a node whether it has a pairing with this device.
	///
	/// Versions up to 3.17 do not answer a device message from a node they do
	/// not know, but they do refuse its Wingdrop messages. This one is about a
	/// drop that does not exist, so it changes nothing there.
	pub async fn has_pairing(&self, node_id: EndpointId) -> Result<bool> {
		let drop_id = Uuid::new_v4();
		let probe = WingdropMessage::Cancelled {
			drop_id,
			reason: None,
		};
		let reply = self
			.send_request_once(node_id, &Message::Wingdrop(probe), REQUEST_TIMEOUT)
			.await?;
		Ok(!matches!(
			reply,
			Message::Wingdrop(WingdropMessage::Rejected { reason, cause, .. })
				if cause.unwrap_or_else(|| wingdrop::WingdropCause::of(&reason))
					== wingdrop::WingdropCause::NotPaired
		))
	}

	/// Answers a device message from a node without a pairing.
	///
	/// Only a paired device may describe itself or end a pairing. This one
	/// hears that it is not paired, and nothing here changes but the list of
	/// devices that called.
	async fn answer_unpaired_node(&self, node_id: EndpointId, message: &DeviceMessage) -> Vec<u8> {
		let mut registry = self.device_registry.write().await;
		if !registry.is_loaded() {
			tracing::warn!(%node_id, "A device message came before the stored pairings were read");
			return Vec::new();
		}
		// It is still pairing, and does not have the outcome yet.
		if registry.get_device_by_node(node_id).is_some() {
			return Vec::new();
		}
		let reply = match message {
			DeviceMessage::Info(info) => {
				tracing::warn!(%node_id, "An unknown node says it is paired with this device");
				registry.note_unpaired_caller(node_id, Some(info)).await;
				DeviceMessage::NotPaired
			}
			// Both sides agree now.
			DeviceMessage::Unpaired => DeviceMessage::UnpairedAck,
			_ => return Vec::new(),
		};
		serde_json::to_vec(&Message::Device(reply)).unwrap_or_default()
	}

	/// Handles a device message from an authenticated paired device and
	/// returns the serialized reply, empty when there is none.
	async fn handle_device_message(&self, from_device: Uuid, message: DeviceMessage) -> Vec<u8> {
		let reply = match message {
			DeviceMessage::Info(info) => {
				let mut registry = self.device_registry.write().await;
				match registry.update_peer_info(from_device, &info).await {
					Ok(_) => {
						// A device only describes itself to devices it is paired with.
						if let Some(peer) = registry.paired_peer(from_device) {
							registry
								.set_known_there(from_device, &peer.pairing_id, true)
								.await;
						}
						Some(DeviceMessage::InfoAck)
					}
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
				drop(registry);
				if let Some(context) = &self.context {
					wingdrop::forget_device(context, from_device).await;
					context.access.forget_device(from_device).await;
				}
				// Acknowledge even after a storage error: the device is
				// already gone from memory, and the peer has nothing to retry.
				Some(DeviceMessage::UnpairedAck)
			}
			DeviceMessage::InfoAck | DeviceMessage::UnpairedAck | DeviceMessage::NotPaired => None,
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
		match self
			.send_request_once(node_id, &envelope, REQUEST_TIMEOUT)
			.await
		{
			Err(NetworkingError::Transport(reason) | NetworkingError::ConnectionFailed(reason))
				if !reason.starts_with(TIMED_OUT) =>
			{
				tracing::debug!(%node_id, %reason, "Request lost with its connection, retrying");
				self.connections.write().await.remove(&(
					node_id,
					crate::service::network::core::MESSAGING_ALPN.to_vec(),
				));
				self.send_request_once(node_id, &envelope, REQUEST_TIMEOUT)
					.await
			}
			result => result,
		}
	}

	/// The cached messaging connection to a node, unless it is closed.
	async fn open_connection(&self, node_id: EndpointId) -> Option<Connection> {
		let alpn = crate::service::network::core::MESSAGING_ALPN;
		self.connections
			.read()
			.await
			.get(&(node_id, alpn.to_vec()))
			.filter(|conn| conn.close_reason().is_none())
			.cloned()
	}

	/// The messaging connection to a node, a new one when there is none.
	async fn connect(&self, endpoint: &Endpoint, node_id: EndpointId) -> Result<Connection> {
		let alpn = crate::service::network::core::MESSAGING_ALPN;
		if let Some(open) = self.open_connection(node_id).await {
			return Ok(open);
		}
		let networking = match &self.context {
			Some(context) => context.get_networking().await,
			None => None,
		};
		let Some(networking) = networking else {
			let logger: Arc<dyn utils::NetworkLogger> = Arc::new(utils::SilentLogger);
			let connections = self.connections.clone();
			return utils::get_or_create_connection(connections, endpoint, node_id, alpn, &logger)
				.await;
		};
		// Reaches a node that crashed and came back too.
		let conn = networking.dial(node_id, alpn).await?;
		self.connections
			.write()
			.await
			.insert((node_id, alpn.to_vec()), conn.clone());
		Ok(conn)
	}

	/// Stops reusing `old`, unless another connection took its place. It is
	/// not closed: other streams may still be getting through.
	async fn forget_connection(&self, node_id: EndpointId, old: &Connection) {
		let key = (
			node_id,
			crate::service::network::core::MESSAGING_ALPN.to_vec(),
		);
		let mut connections = self.connections.write().await;
		if connections
			.get(&key)
			.is_some_and(|conn| conn.stable_id() == old.stable_id())
		{
			connections.remove(&key);
		}
	}

	async fn send_request_once(
		&self,
		node_id: EndpointId,
		envelope: &Message,
		reply_timeout: Duration,
	) -> Result<Message> {
		use tokio::io::{AsyncReadExt, AsyncWriteExt};
		use tokio::time::timeout;

		// Get or create cached connection
		let endpoint = self.endpoint.as_ref().ok_or_else(|| {
			NetworkingError::ConnectionFailed("No endpoint available".to_string())
		})?;

		let msg_data = serde_json::to_vec(envelope).map_err(NetworkingError::Serialization)?;
		if msg_data.len() > MAX_MESSAGE_SIZE {
			return Err(NetworkingError::Protocol(format!(
				"Message of {} bytes exceeds the {} byte limit",
				msg_data.len(),
				MAX_MESSAGE_SIZE
			)));
		}

		let cached = self.open_connection(node_id).await.is_some();
		let conn = timeout(REQUEST_TIMEOUT, self.connect(endpoint, node_id))
			.await
			.map_err(|_| {
				NetworkingError::ConnectionFailed(format!(
					"{TIMED_OUT}: no connection after {}s",
					REQUEST_TIMEOUT.as_secs()
				))
			})??;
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

		// Sending is timed too: a peer that stopped reading blocks the writes.
		let exchange = timeout(reply_timeout, async {
			// Create new stream on existing connection
			let (mut send, mut recv) = conn.open_bi().await.map_err(|e| {
				NetworkingError::ConnectionFailed(format!("Failed to open stream: {}", e))
			})?;

			// Send with length prefix
			let len = msg_data.len() as u32;
			send.write_all(&len.to_be_bytes())
				.await
				.map_err(|e| NetworkingError::Transport(format!("Failed to send length: {}", e)))?;
			send.write_all(&msg_data)
				.await
				.map_err(|e| NetworkingError::Transport(format!("Failed to send data: {}", e)))?;

			// Properly close stream (Iroh best practice)
			send.finish().map_err(|e| {
				NetworkingError::Transport(format!("Failed to finish stream: {}", e))
			})?;

			tracing::debug!("Message sent, waiting for response...");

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

		let resp_buf = exchange.map_err(|_| {
			NetworkingError::Transport(format!("{TIMED_OUT} after {}s", reply_timeout.as_secs()))
		})??;

		serde_json::from_slice(&resp_buf).map_err(NetworkingError::Serialization)
	}

	/// Handles a Wingdrop message from an authenticated device and returns
	/// the serialized reply. `peer` is `None` when the device is not paired.
	async fn handle_wingdrop_message(
		&self,
		peer: Option<PairedPeer>,
		message: WingdropMessage,
	) -> Vec<u8> {
		let drop_id = wingdrop_id(&message);
		let reply = match (peer, self.context.as_ref()) {
			// The stored pairings are out of reach, so this may be a paired device.
			(None, _) if !self.device_registry.read().await.is_loaded() => {
				Err("This device is not ready to receive files")
			}
			(None, _) => Err(wingdrop::UNKNOWN_DEVICE),
			(_, None) => Err("This device is not ready to receive files"),
			(Some(peer), Some(context)) => self.answer_wingdrop(context, peer, message).await,
		}
		.unwrap_or_else(|reason| WingdropMessage::Rejected {
			drop_id,
			reason: reason.to_string(),
			cause: Some(match wingdrop::WingdropCause::of(reason) {
				wingdrop::WingdropCause::Other => wingdrop::WingdropCause::Refused,
				known => known,
			}),
		});
		serde_json::to_vec(&Message::Wingdrop(reply)).unwrap_or_default()
	}

	/// The reply to a Wingdrop message of a paired device, or why there is none.
	async fn answer_wingdrop(
		&self,
		context: &Arc<crate::context::CoreContext>,
		peer: PairedPeer,
		message: WingdropMessage,
	) -> std::result::Result<WingdropMessage, &'static str> {
		let device_id = peer.device_id;
		let is_offer = matches!(message, WingdropMessage::Offer(_));
		let drop_id = wingdrop_id(&message);
		// What was accepted from this device under an earlier pairing ended
		// with that pairing.
		if context
			.wingdrop
			.is_from_another_pairing(drop_id, &peer.pairing_id)
		{
			wingdrop::cancel(context, drop_id, Some(wingdrop::UNKNOWN_DEVICE.to_string())).await;
			return Err(wingdrop::UNKNOWN_DEVICE);
		}
		let pairing_id = peer.pairing_id.clone();
		// Kept until the offer is handled, so a revocation that returned
		// covers every offer after it.
		let mut trusted = None;
		let mut auto_accept = None;
		if is_offer {
			// The user may have turned Wingdrop off in a file that cannot be
			// read now, so the defaults are no safe answer.
			let config = crate::config::AppConfig::load_from(&context.data_dir)
				.map_err(|error| {
					tracing::error!(%error, "Refused a Wingdrop offer: the settings are unreadable");
					"This device is not ready to receive files"
				})?
				.wingdrop;
			if !config.enabled {
				return Err(wingdrop::TURNED_OFF);
			}
			let root = wingdrop::destination_root(config.destination.as_deref(), &context.data_dir);
			if let WingdropMessage::Offer(offer) = &message {
				let (state, offer, root) = (context.wingdrop.clone(), offer.clone(), root.clone());
				let refusal = tokio::task::spawn_blocking(move || {
					state.refuse_unstorable(&offer, device_id, &root)
				})
				.await
				.unwrap_or_default();
				if let Some(refusal) = refusal {
					return Ok(refusal);
				}
			}
			match context.wingdrop.trust.read(&context.key_manager).await {
				Ok(grants) => {
					auto_accept = grants.since(&peer).map(|_| root);
					trusted = Some(grants);
				}
				Err(error) => {
					tracing::warn!(%device_id, %error, "Could not read the Wingdrop trust list; asking the user")
				}
			}
		}

		let (state, events) = (context.wingdrop.clone(), context.events.clone());
		let (reply, auto) = tokio::task::spawn_blocking(move || {
			state.handle_message(device_id, peer.device_name, message, &events, auto_accept)
		})
		.await
		.map_err(|error| {
			tracing::error!(%error, "Handling a Wingdrop message failed");
			"This device could not handle the request"
		})?;
		drop(trusted);

		if is_offer {
			let state = context.wingdrop.clone();
			let _ =
				tokio::task::spawn_blocking(move || state.bind_pairing(drop_id, &pairing_id)).await;
			// Unpaired while the offer was handled: end what it left behind.
			let still_paired = self
				.device_registry
				.read()
				.await
				.paired_peer(device_id)
				.is_some();
			if !still_paired {
				wingdrop::forget_device(context, device_id).await;
				return Err(wingdrop::UNKNOWN_DEVICE);
			}
			wingdrop::spawn_sweeper(context);
		}
		if let Some(auto) = auto {
			wingdrop::spawn_send_decision(context.clone(), auto);
		}
		Ok(reply)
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
						Message::Library(_) | Message::Access(_) => {
							let who = self
								.device_registry
								.read()
								.await
								.paired_peer_by_node(remote_node_id);
							self.answer_about_libraries(who, message.clone()).await
						}
						Message::Wingdrop(drop_msg) => {
							let peer = self
								.device_registry
								.read()
								.await
								.paired_peer_by_node(remote_node_id);
							if peer.is_none() {
								tracing::warn!(
									"Received Wingdrop message from unknown node {}",
									remote_node_id
								);
								self.device_registry
									.write()
									.await
									.note_unpaired_caller(remote_node_id, None)
									.await;
							}
							self.handle_wingdrop_message(peer, drop_msg.clone()).await
						}
						Message::Device(device_msg) => {
							let peer = self
								.device_registry
								.read()
								.await
								.paired_peer_by_node(remote_node_id);
							match peer {
								Some(peer) => {
									self.handle_device_message(peer.device_id, device_msg.clone())
										.await
								}
								None => self.answer_unpaired_node(remote_node_id, device_msg).await,
							}
						}
						Message::Goodbye { reason, .. } => {
							// Received graceful disconnect from remote device
							tracing::debug!(%remote_node_id, %reason, "Remote device disconnecting gracefully");
							let mut registry = self.device_registry.write().await;
							if let Some(device_id) = registry.get_device_by_node(remote_node_id) {
								registry.note_leaving(device_id);
							}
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
			message @ (Message::Library(_) | Message::Access(_)) => {
				let who = self.device_registry.read().await.paired_peer(from_device);
				Ok(self.answer_about_libraries(who, message).await)
			}
			Message::Wingdrop(drop_msg) => {
				let peer = self.device_registry.read().await.paired_peer(from_device);
				Ok(self.handle_wingdrop_message(peer, drop_msg).await)
			}
			Message::Device(device_msg) => {
				Ok(self.handle_device_message(from_device, device_msg).await)
			}
			Message::Goodbye { reason, .. } => {
				tracing::debug!(%from_device, %reason, "Device disconnecting gracefully");
				self.device_registry.write().await.note_leaving(from_device);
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

/// Whether a device may do this with an open library.
async fn check(
	context: &crate::context::CoreContext,
	who: &PairedPeer,
	action: Action,
	library: &crate::library::Library,
) -> std::result::Result<(), Refused> {
	let gate = library.sharing_gate();
	authorize(context, who, action, Resource::Library(library.id(), &gate)).await
}

fn wingdrop_id(message: &WingdropMessage) -> Uuid {
	use WingdropMessage::*;
	match message {
		Offer(offer) => offer.id,
		OfferReceived { drop_id, .. }
		| Decision { drop_id, .. }
		| Finished { drop_id, .. }
		| Cancelled { drop_id, .. }
		| Resume { drop_id, .. }
		| ResumeFrom { drop_id, .. }
		| Ack { drop_id }
		| Rejected { drop_id, .. } => *drop_id,
	}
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
		registry.load_paired_devices().await.unwrap();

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
			receiving: None,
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
			Some(Message::Wingdrop(WingdropMessage::Rejected { drop_id: id, reason, .. }))
				if id == drop_id && reason == "Unknown device"
		));

		let reply = exchange(&peer.handler, peer.node_id, &message).await;
		assert!(matches!(
			reply,
			Some(Message::Wingdrop(WingdropMessage::Rejected { drop_id: id, reason, .. }))
				if id == drop_id && reason.contains("not ready")
		));
	}

	/// Attaches a core that receives into `<dir>/inbox`.
	fn with_core(peer: &mut Peer) -> Arc<crate::context::CoreContext> {
		let context = wingdrop::tests::context_receiving_in(peer._dir.path());
		Arc::get_mut(&mut peer.handler)
			.unwrap()
			.set_context(context.clone());
		context
	}

	async fn offer(peer: &Peer, name: &str) -> (Uuid, Option<Message>) {
		let offer = wingdrop::tests::offer_of(name, 3);
		let id = offer.id;
		let message = Message::Wingdrop(WingdropMessage::Offer(offer));
		(id, exchange(&peer.handler, peer.node_id, &message).await)
	}

	#[tokio::test]
	async fn only_the_trusted_pairing_skips_the_prompt() {
		let mut peer = handler_with_paired_device().await;
		let context = with_core(&mut peer);
		let inbox = peer._dir.path().join("inbox");
		let paired = |id| {
			let registry = peer.registry.clone();
			async move { registry.read().await.paired_peer(id).unwrap() }
		};
		let is_auto = |id: Uuid| {
			let drops = context.wingdrop.incoming_drops();
			let drop = drops.iter().find(|drop| drop.offer.id == id).unwrap();
			drop.offer.auto_accepted
		};

		// The switch of 3.17 for every device gives nobody leave.
		let settings = context.data_dir.join("wingdrive.json");
		let mut saved: serde_json::Value =
			serde_json::from_slice(&std::fs::read(&settings).unwrap()).unwrap();
		saved["wingdrop"]["auto_accept"] = true.into();
		std::fs::write(&settings, saved.to_string()).unwrap();

		let (first, reply) = offer(&peer, "first.txt").await;
		assert!(matches!(
			reply,
			Some(Message::Wingdrop(WingdropMessage::OfferReceived { drop_id, .. })) if drop_id == first
		));
		assert!(!is_auto(first));
		assert!(!inbox.exists());

		let trusted = paired(peer.device_id).await;
		context
			.wingdrop
			.trust
			.set(&context.key_manager, &trusted, true)
			.await
			.unwrap();
		let (second, _) = offer(&peer, "second.txt").await;
		assert!(is_auto(second));
		assert!(inbox.join("second.txt").exists());

		// The same device ID under other keys is not the trusted pairing.
		let info = match peer.registry.read().await.get_device_state(peer.device_id) {
			Some(DeviceState::Paired { info, .. }) => info.clone(),
			other => panic!("{other:?}"),
		};
		peer.registry
			.write()
			.await
			.complete_pairing(
				peer.device_id,
				info,
				SessionKeys::from_shared_secret(vec![9; 32]),
				None,
				PairingType::Direct,
				None,
				None,
			)
			.await
			.unwrap();
		let (third, _) = offer(&peer, "third.txt").await;
		assert!(!is_auto(third));

		// Turned off, even a trusted device is refused.
		let renewed = paired(peer.device_id).await;
		context
			.wingdrop
			.trust
			.set(&context.key_manager, &renewed, true)
			.await
			.unwrap();
		let mut config = crate::config::AppConfig::load_from(&context.data_dir).unwrap();
		config.wingdrop.enabled = false;
		config.save().unwrap();
		let (_, reply) = offer(&peer, "fourth.txt").await;
		assert!(matches!(
			reply,
			Some(Message::Wingdrop(WingdropMessage::Rejected { reason, .. }))
				if reason.contains("not accepting")
		));

		// Settings that cannot be read are no permission either.
		std::fs::write(context.data_dir.join("wingdrive.json"), "{").unwrap();
		let (_, reply) = offer(&peer, "fifth.txt").await;
		assert!(matches!(
			reply,
			Some(Message::Wingdrop(WingdropMessage::Rejected { .. }))
		));
		assert!(!inbox.join("fifth.txt").exists());
	}

	/// The Wingdrop messages as 3.17.0 reads and writes them.
	#[derive(Debug, serde::Serialize, serde::Deserialize)]
	enum Message317 {
		Wingdrop(Wingdrop317),
	}

	#[derive(Debug, serde::Serialize, serde::Deserialize)]
	enum Wingdrop317 {
		OfferReceived {
			drop_id: Uuid,
		},
		Cancelled {
			drop_id: Uuid,
			reason: Option<String>,
		},
		Rejected {
			drop_id: Uuid,
			reason: String,
		},
	}

	#[test]
	fn a_peer_on_3_17_understands_the_answers_and_is_understood() {
		use crate::service::wingdrop::WingdropCause;

		let drop_id = Uuid::new_v4();
		let to_old = |message| -> Wingdrop317 {
			let bytes = serde_json::to_vec(&Message::Wingdrop(message)).unwrap();
			let Message317::Wingdrop(message) = serde_json::from_slice(&bytes).unwrap();
			message
		};
		assert!(matches!(
			to_old(WingdropMessage::OfferReceived {
				drop_id,
				expires_in_secs: Some(300),
				can_resume: true,
				destinations: None,
			}),
			Wingdrop317::OfferReceived { drop_id: id } if id == drop_id
		));
		assert!(matches!(
			to_old(WingdropMessage::Rejected {
				drop_id,
				reason: "Unknown device".into(),
				cause: Some(WingdropCause::NotPaired),
			}),
			Wingdrop317::Rejected { reason, .. } if reason == "Unknown device"
		));

		let from_old = |message| -> WingdropMessage {
			let bytes = serde_json::to_vec(&Message317::Wingdrop(message)).unwrap();
			match serde_json::from_slice(&bytes).unwrap() {
				Message::Wingdrop(message) => message,
				other => panic!("{other:?}"),
			}
		};
		assert!(matches!(
			from_old(Wingdrop317::OfferReceived { drop_id }),
			WingdropMessage::OfferReceived {
				expires_in_secs: None,
				can_resume: false,
				destinations: None,
				..
			}
		));
		assert!(matches!(
			from_old(Wingdrop317::Rejected {
				drop_id,
				reason: "Unknown device".into()
			}),
			WingdropMessage::Rejected { cause: None, .. }
		));
		assert!(matches!(
			from_old(Wingdrop317::Cancelled {
				drop_id,
				reason: Some("Cancelled by the sending device".into())
			}),
			WingdropMessage::Cancelled { reason: Some(reason), .. }
				if WingdropCause::of(&reason) == WingdropCause::SenderCancelled
		));

		// A cause added later is unknown here, but the refusal still arrives.
		let newer = serde_json::json!({
			"Rejected": { "drop_id": drop_id, "reason": "why", "cause": "added_later" }
		});
		assert!(matches!(
			serde_json::from_value(newer).unwrap(),
			WingdropMessage::Rejected { cause: None, .. }
		));
	}

	#[tokio::test]
	async fn a_device_that_is_still_pairing_cannot_offer_or_unpair() {
		let mut peer = handler_with_paired_device().await;
		let context = with_core(&mut peer);
		let node = iroh::SecretKey::generate().public();
		// A device that pairs may claim any ID, even one that is taken.
		peer.registry
			.write()
			.await
			.start_pairing(
				Uuid::new_v4(),
				node,
				Uuid::new_v4(),
				EndpointAddr::new(node),
			)
			.unwrap();
		let message = Message::Wingdrop(WingdropMessage::Offer(wingdrop::tests::offer_of("a", 1)));
		assert!(matches!(
			exchange(&peer.handler, node, &message).await,
			Some(Message::Wingdrop(WingdropMessage::Rejected { reason, .. }))
				if reason == "Unknown device"
		));
		assert!(context.wingdrop.incoming_drops().is_empty());
		assert!(exchange(
			&peer.handler,
			node,
			&Message::Device(DeviceMessage::Unpaired)
		)
		.await
		.is_none());
	}

	#[tokio::test]
	async fn an_unknown_node_hears_it_is_not_paired_and_changes_nothing() {
		let peer = handler_with_paired_device().await;
		let node = iroh::SecretKey::generate().public();
		let before = peer.registry.read().await.paired_peers();
		for (message, reply) in [
			(
				DeviceMessage::Info(current_info()),
				Some(DeviceMessage::NotPaired),
			),
			(DeviceMessage::Unpaired, Some(DeviceMessage::UnpairedAck)),
			(DeviceMessage::NotPaired, None),
		] {
			let answer = exchange(&peer.handler, node, &Message::Device(message)).await;
			let answer = answer.map(|answer| match answer {
				Message::Device(answer) => answer,
				other => panic!("{other:?}"),
			});
			assert_eq!(answer, reply);
		}
		let registry = peer.registry.read().await;
		assert_eq!(registry.paired_peers(), before);
		assert_eq!(registry.get_device_by_node(node), None);
		let callers: Vec<_> = registry.unpaired_callers().collect();
		assert_eq!(callers.len(), 1);
		assert_eq!(callers[0].device_name, current_info().device_name);
	}

	#[tokio::test]
	async fn nobody_is_called_unpaired_before_the_pairings_are_read() {
		let (registry, _dir) = crate::service::network::device::registry::tests::test_registry();
		let handler = Arc::new(MessagingProtocolHandler::new(
			Arc::new(RwLock::new(registry)),
			None,
			Arc::new(RwLock::new(HashMap::new())),
		));
		let node = iroh::SecretKey::generate().public();
		let info = Message::Device(DeviceMessage::Info(current_info()));
		assert!(exchange(&handler, node, &info).await.is_none());
		let offer = Message::Wingdrop(WingdropMessage::Offer(wingdrop::tests::offer_of("a", 1)));
		assert!(matches!(
			exchange(&handler, node, &offer).await,
			Some(Message::Wingdrop(WingdropMessage::Rejected { cause: Some(cause), .. }))
				if cause != wingdrop::WingdropCause::NotPaired
		));
	}

	#[tokio::test]
	async fn an_unpairing_peer_loses_its_trust_and_its_drops() {
		let mut peer = handler_with_paired_device().await;
		let context = with_core(&mut peer);
		let trusted = peer
			.registry
			.read()
			.await
			.paired_peer(peer.device_id)
			.unwrap();
		let trust = &context.wingdrop.trust;
		trust
			.set(&context.key_manager, &trusted, true)
			.await
			.unwrap();
		offer(&peer, "a.txt").await;
		let reserved = peer._dir.path().join("inbox/a.txt");
		assert!(reserved.exists());
		let mut events = context.events.subscribe();

		exchange(
			&peer.handler,
			peer.node_id,
			&Message::Device(DeviceMessage::Unpaired),
		)
		.await;

		assert!(!reserved.exists());
		assert!(trust
			.read(&context.key_manager)
			.await
			.unwrap()
			.since(&trusted)
			.is_none());
		let mut told = false;
		while let Ok(event) = events.try_recv() {
			told |= matches!(
				event,
				crate::infra::event::Event::WingdropTrustChanged { device_id, auto_accept: false }
					if device_id == peer.device_id
			);
		}
		assert!(told);
		let (_, reply) = offer(&peer, "b.txt").await;
		assert!(matches!(
			reply,
			Some(Message::Wingdrop(WingdropMessage::Rejected { .. }))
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

		// Without the core nobody knows who may see a library.
		assert!(handler
			.handle_request(
				from,
				request(&Message::Library(LibraryMessage::DiscoveryRequest {
					request_id: Uuid::new_v4(),
				})),
			)
			.await
			.unwrap()
			.is_empty());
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
