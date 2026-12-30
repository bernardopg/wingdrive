//! Networking event loop for handling Iroh connections and messages

use crate::service::network::{
	core::{
		liveness::LiveConnections, NetworkEvent, FILE_TRANSFER_ALPN, JOB_ACTIVITY_ALPN,
		MESSAGING_ALPN, PAIRING_ALPN, SYNC_ALPN,
	},
	device::DeviceRegistry,
	protocol::{FileTransferProtocolHandler, ProtocolRegistry},
	utils::{logging::NetworkLogger, NetworkIdentity},
	NetworkingError, Result,
};
use iroh::endpoint::{Connection, ConnectionError};
use iroh::EndpointId;
use iroh::{Endpoint, EndpointAddr, Watcher};
use std::sync::Arc;
use tokio::io::AsyncWriteExt;
use tokio::sync::{broadcast, mpsc, RwLock};
use uuid::Uuid;

/// How long a one-way message waits for the peer to acknowledge it.
///
/// An acknowledgement normally arrives within one round trip. The limit keeps an
/// unresponsive peer from holding the event loop.
const SEND_ACK_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(2);

/// How long a client can ask for the result of a transfer. A copy of many small files leaves
/// a record for each of them, so this is short.
const KEEP_ENDED_TRANSFERS: std::time::Duration = std::time::Duration::from_secs(5 * 60);

/// How many incoming handshakes may run at once. Further ones wait in the endpoint.
const MAX_HANDSHAKES: usize = 256;

/// Commands that can be sent to the event loop
#[derive(Debug)]
pub enum EventLoopCommand {
	// Connection management
	ConnectionEstablished {
		device_id: Uuid,
		node_id: EndpointId,
	},
	/// A connection to the device ended
	ConnectionLost {
		device_id: Uuid,
		node_id: EndpointId,
		reason: String,
		/// The peer stopped answering, it did not close the connection.
		timed_out: bool,
	},
	/// The device had time to connect again after its last connection ended
	GraceEnded {
		device_id: Uuid,
		node_id: EndpointId,
		reason: String,
	},
	TrackOutboundConnection {
		node_id: EndpointId,
		conn: Connection,
	},

	// Message sending
	SendMessage {
		device_id: Uuid,
		protocol: String,
		data: Vec<u8>,
	},
	SendMessageToNode {
		node_id: EndpointId,
		protocol: String,
		data: Vec<u8>,
	},

	// Shutdown
	Shutdown,
}

/// Networking event loop that processes Iroh connections
pub struct NetworkingEventLoop {
	/// Iroh endpoint
	endpoint: Endpoint,

	/// Protocol registry for routing messages
	protocol_registry: Arc<RwLock<ProtocolRegistry>>,

	/// Device registry for managing device state
	device_registry: Arc<RwLock<DeviceRegistry>>,

	/// Event sender for broadcasting network events (broadcast channel allows multiple subscribers)
	event_sender: broadcast::Sender<NetworkEvent>,

	/// Command receiver
	command_rx: mpsc::UnboundedReceiver<EventLoopCommand>,

	/// Command sender (for cloning)
	command_tx: mpsc::UnboundedSender<EventLoopCommand>,

	/// Shutdown receiver
	shutdown_rx: mpsc::UnboundedReceiver<()>,

	/// Shutdown sender (for cloning)
	shutdown_tx: mpsc::UnboundedSender<()>,

	/// Our network identity
	identity: NetworkIdentity,

	/// Active connections tracker (keyed by EndpointId and ALPN)
	active_connections: Arc<RwLock<std::collections::HashMap<(EndpointId, Vec<u8>), Connection>>>,

	/// Every live connection, also those the map above no longer holds
	live: Arc<LiveConnections>,

	/// Devices without a connection that still count as connected
	in_grace: std::sync::Mutex<std::collections::HashSet<Uuid>>,

	/// Devices with a reconnection loop in flight (shared with the service)
	reconnecting: Arc<RwLock<std::collections::HashSet<Uuid>>>,

	/// Logger for event loop operations
	logger: Arc<dyn NetworkLogger>,
}

impl NetworkingEventLoop {
	/// Create a new networking event loop
	pub fn new(
		endpoint: Endpoint,
		protocol_registry: Arc<RwLock<ProtocolRegistry>>,
		device_registry: Arc<RwLock<DeviceRegistry>>,
		event_sender: broadcast::Sender<NetworkEvent>,
		identity: NetworkIdentity,
		active_connections: Arc<
			RwLock<std::collections::HashMap<(EndpointId, Vec<u8>), Connection>>,
		>,
		live: Arc<LiveConnections>,
		reconnecting: Arc<RwLock<std::collections::HashSet<Uuid>>>,
		logger: Arc<dyn NetworkLogger>,
	) -> Self {
		let (command_tx, command_rx) = mpsc::unbounded_channel();
		let (shutdown_tx, shutdown_rx) = mpsc::unbounded_channel();

		Self {
			endpoint,
			protocol_registry,
			device_registry,
			event_sender,
			command_rx,
			command_tx,
			shutdown_rx,
			shutdown_tx,
			identity,
			active_connections,
			reconnecting,
			live,
			in_grace: Default::default(),
			logger,
		}
	}

	/// Get the command sender for sending commands to the event loop
	pub fn command_sender(&self) -> mpsc::UnboundedSender<EventLoopCommand> {
		self.command_tx.clone()
	}

	/// Get the shutdown sender
	pub fn shutdown_sender(&self) -> mpsc::UnboundedSender<()> {
		self.shutdown_tx.clone()
	}

	/// Start the event loop (consumes self)
	pub async fn start(mut self) -> Result<()> {
		// Spawn the event loop task
		let logger = self.logger.clone();
		tokio::spawn(async move {
			if let Err(e) = self.run().await {
				logger
					.error(&format!("Networking event loop error: {}", e))
					.await;
			}
		});

		Ok(())
	}

	/// Main event loop
	async fn run(&mut self) -> Result<()> {
		self.logger.info("Networking event loop started").await;

		// Create interval for connection state monitoring
		let mut connection_monitor_interval =
			tokio::time::interval(tokio::time::Duration::from_secs(10));

		// A peer that vanishes in the middle of its handshake keeps it open for 30
		// seconds, so the loop never waits for one. Dropping the set ends them.
		let mut handshakes = tokio::task::JoinSet::new();

		loop {
			tokio::select! {
				Some(incoming) = self.endpoint.accept(), if handshakes.len() < MAX_HANDSHAKES => {
					handshakes.spawn(async move { incoming.await });
				}

				// Handle incoming connections
				Some(handshake) = handshakes.join_next() => {
					match handshake {
						// Handle the connection based on ALPN
						Ok(Ok(conn)) => self.handle_connection(conn).await,
						// A handshake that fails here never reached a device's identity check:
						// a stray, duplicated or late Initial packet that does not decrypt
						// ("authentication failed"), or a peer that gave up. The dialing side
						// sees and reports its own failure.
						Ok(Err(e)) => {
							self.logger.debug(&format!("Incoming connection rejected during the handshake: {}", e)).await;
						}
						Err(e) => tracing::error!(error = %e, "An incoming handshake crashed"),
					}
				}

				// Handle commands
				Some(cmd) = self.command_rx.recv() => {
					match cmd {
						EventLoopCommand::Shutdown => {
							self.logger.info("Shutting down networking event loop").await;
							break;
						}
						_ => self.handle_command(cmd).await,
					}
				}

				// Monitor connection state and update DeviceRegistry
				_ = connection_monitor_interval.tick() => {
					self.update_connection_states().await;
					self.forget_old_transfers();
				}

				// Handle shutdown signal
				Some(_) = self.shutdown_rx.recv() => {
					self.logger.info("Received shutdown signal").await;
					break;
				}
			}
		}

		self.logger.info("Networking event loop stopped").await;
		Ok(())
	}

	/// Removes the records of transfers that ended a while ago.
	fn forget_old_transfers(&self) {
		// Never waits: the loop also accepts connections, and the next round comes soon.
		let Ok(registry) = self.protocol_registry.try_read() else {
			return;
		};
		if let Some(handler) = registry.get_handler("file_transfer") {
			if let Some(handler) = handler
				.as_any()
				.downcast_ref::<FileTransferProtocolHandler>()
			{
				handler.cleanup_old_transfers(KEEP_ENDED_TRANSFERS);
			}
		}
	}

	/// Handle an incoming connection
	async fn handle_connection(&self, conn: Connection) {
		// Extract the remote node ID from the connection (now infallible in v0.95+)
		let remote_node_id = conn.remote_id();

		// Track the connection (keyed by node_id and alpn)
		{
			let alpn_bytes = conn.alpn().to_vec();
			let mut connections = self.active_connections.write().await;
			connections.insert((remote_node_id, alpn_bytes), conn.clone());
		}

		self.follow(&conn);

		// For now, we'll need to detect ALPN from the first stream
		// TODO: Find the correct way to get ALPN from iroh Connection
		let alpn = PAIRING_ALPN; // Default to pairing, will be overridden based on stream detection

		self.logger
			.info(&format!("Incoming connection from {:?}", remote_node_id))
			.await;

		// Check if this is a paired device and mark as connected immediately
		let (is_paired_device, paired_device_id) = {
			let registry = self.device_registry.read().await;
			if let Some(device_id) = registry.get_device_by_node(remote_node_id) {
				let state = registry.get_device_state(device_id);
				let is_paired = matches!(
					state,
					Some(crate::service::network::device::DeviceState::Paired { .. })
						| Some(crate::service::network::device::DeviceState::Connected { .. })
						| Some(crate::service::network::device::DeviceState::Disconnected { .. })
				);
				(is_paired, Some(device_id))
			} else {
				(false, None)
			}
		};

		if is_paired_device {
			self.logger
				.info("Paired device connected - marking as connected")
				.await;

			// Mark device as connected immediately when connection arrives
			if let Some(device_id) = paired_device_id {
				let _ = self
					.command_tx
					.send(EventLoopCommand::ConnectionEstablished {
						device_id,
						node_id: remote_node_id,
					});
			}
		}

		self.logger
			.debug("Detecting protocol from incoming streams...")
			.await;

		// Clone necessary components for the spawned task
		let protocol_registry = self.protocol_registry.clone();
		let device_registry = self.device_registry.clone();
		let event_sender = self.event_sender.clone();
		let command_sender = self.command_tx.clone();
		let active_connections = self.active_connections.clone();
		let logger = self.logger.clone();

		// Spawn a task to handle this connection
		tokio::spawn(async move {
			// Handle incoming connection by accepting streams and routing based on content
			Self::handle_incoming_connection(
				conn.clone(),
				protocol_registry,
				device_registry,
				event_sender,
				command_sender,
				remote_node_id,
				logger.clone(),
			)
			.await;

			// Only remove connection if it's actually closed
			if conn.close_reason().is_some() {
				let mut connections = active_connections.write().await;
				crate::service::network::utils::untrack_connection(
					&mut connections,
					remote_node_id,
					&conn,
				);
				logger
					.info(&format!(
						"Connection to {} removed (closed)",
						remote_node_id
					))
					.await;
			} else {
				logger
					.debug(&format!(
						"Connection to {} still active after stream handling",
						remote_node_id
					))
					.await;
			}
		});
	}

	/// Handle an incoming connection by detecting protocol from streams
	async fn handle_incoming_connection(
		conn: Connection,
		protocol_registry: Arc<RwLock<ProtocolRegistry>>,
		device_registry: Arc<RwLock<DeviceRegistry>>,
		event_sender: broadcast::Sender<NetworkEvent>,
		command_sender: mpsc::UnboundedSender<EventLoopCommand>,
		remote_node_id: EndpointId,
		logger: Arc<dyn NetworkLogger>,
	) {
		loop {
			// Try to accept different types of streams
			tokio::select! {
				// Try bidirectional stream (pairing/messaging)
				bi_result = conn.accept_bi() => {
					match bi_result {
						Ok((send, recv)) => {
					// Check if this device is already paired
					let (is_paired, paired_device_id) = {
						let registry = device_registry.read().await;
						if let Some(device_id) = registry.get_device_by_node(remote_node_id) {
							let state = registry.get_device_state(device_id);
							let paired = match state {
								Some(crate::service::network::device::DeviceState::Paired { .. }) |
								Some(crate::service::network::device::DeviceState::Connected { .. }) |
								Some(crate::service::network::device::DeviceState::Disconnected { .. }) => true,
								_ => false,
							};
							(paired, Some(device_id))
						} else {
							(false, None)
						}
					};

					// If this is a paired device connecting to us, mark it as connected
					if is_paired {
						if let Some(device_id) = paired_device_id {
							let _ = command_sender.send(EventLoopCommand::ConnectionEstablished {
								device_id,
								node_id: remote_node_id,
							});
						}
					}

					// Route to handler based on ALPN
					let alpn_bytes = conn.alpn().to_vec();

					if alpn_bytes == MESSAGING_ALPN {
						let registry = protocol_registry.read().await;
						if let Some(handler) = registry.get_handler("messaging") {
							logger.info("Routing to messaging handler (ALPN match)").await;
							handler
								.handle_stream(Box::new(send), Box::new(recv), remote_node_id)
								.await;
						}
						continue;
					} else if alpn_bytes == PAIRING_ALPN {
						let registry = protocol_registry.read().await;
						if let Some(handler) = registry.get_handler("pairing") {
							logger.info("Routing to pairing handler (ALPN match)").await;
							handler
								.handle_stream(Box::new(send), Box::new(recv), remote_node_id)
								.await;
						}
						continue;
					} else if alpn_bytes == FILE_TRANSFER_ALPN {
						let registry = protocol_registry.read().await;
						if let Some(handler) = registry.get_handler("file_transfer") {
							logger.info("Routing to file_transfer handler (ALPN match)").await;
							handler
								.handle_stream(Box::new(send), Box::new(recv), remote_node_id)
								.await;
						}
						continue;
					} else if alpn_bytes == SYNC_ALPN {
						let registry = protocol_registry.read().await;
						if let Some(handler) = registry.get_handler("sync") {
							handler
								.handle_stream(Box::new(send), Box::new(recv), remote_node_id)
								.await;
						}
						continue;
					} else if alpn_bytes == JOB_ACTIVITY_ALPN {
						let registry = protocol_registry.read().await;
						if let Some(handler) = registry.get_handler("job_activity") {
							logger.info("Routing to job_activity handler (ALPN match)").await;
							handler
								.handle_stream(Box::new(send), Box::new(recv), remote_node_id)
								.await;
						}
						continue;
					} else {
						logger
							.warn(&format!(
								"Unknown ALPN: {:?}",
								String::from_utf8_lossy(&alpn_bytes)
							))
							.await;
						continue;
					}
				}
					Err(e) => {
						// Check if the QUIC connection itself is closed
						if conn.close_reason().is_some() {
							logger.info(&format!("Connection closed: {:?}", conn.close_reason())).await;

							// Fire ConnectionLost event if this was a paired device
							let registry = device_registry.read().await;
							if let Some(device_id) = registry.get_device_by_node(remote_node_id) {
								logger.info(&format!("Connection lost for device {} - connection closed", device_id)).await;
								let _ = command_sender.send(EventLoopCommand::ConnectionLost {
									device_id,
									node_id: remote_node_id,
									reason: "Connection closed".to_string(),
									timed_out: matches!(conn.close_reason(), Some(ConnectionError::TimedOut)),
								});
							}
							break;
						} else {
							// Stream error but connection still alive - just continue accepting
							logger.debug(&format!("No more streams to accept ({}), but connection still alive", e)).await;
							// Don't break - connection is still valid, just no streams right now
						}
					}
					}
				}
				// Try unidirectional stream (file transfer)
				 uni_result = conn.accept_uni() => {
					match uni_result {
						Ok(recv) => {
							logger.debug(&format!("Accepted unidirectional stream from {}", remote_node_id)).await;

							// Get ALPN to determine which protocol handler to use
							let alpn_bytes = conn.alpn().to_vec();
							let registry = protocol_registry.read().await;

							// Route based on ALPN
							if alpn_bytes == SYNC_ALPN {
								if let Some(handler) = registry.get_handler("sync") {
									logger.info("Directing unidirectional stream to sync handler").await;
									handler.handle_stream(
										Box::new(tokio::io::empty()), // No send stream for unidirectional
										Box::new(recv),
										remote_node_id,
									).await;
								}
							} else if alpn_bytes == FILE_TRANSFER_ALPN {
								if let Some(handler) = registry.get_handler("file_transfer") {
									logger.debug("Directing unidirectional stream to file transfer handler").await;
									handler.handle_stream(
										Box::new(tokio::io::empty()), // No send stream for unidirectional
										Box::new(recv),
										remote_node_id,
									).await;
								}
							} else {
								logger.debug(&format!("Unknown ALPN for unidirectional stream: {:?}", alpn_bytes)).await;
							}
						}
					Err(e) => {
						// Check if the QUIC connection itself is closed
						if conn.close_reason().is_some() {
							logger.info(&format!("Connection closed: {:?}", conn.close_reason())).await;

							// Fire ConnectionLost event if this was a paired device
							let registry = device_registry.read().await;
							if let Some(device_id) = registry.get_device_by_node(remote_node_id) {
								logger.info(&format!("Connection lost for device {} - connection closed", device_id)).await;
								let _ = command_sender.send(EventLoopCommand::ConnectionLost {
									device_id,
									node_id: remote_node_id,
									reason: "Connection closed".to_string(),
									timed_out: matches!(conn.close_reason(), Some(ConnectionError::TimedOut)),
								});
							}
							break;
						} else {
							// Stream error but connection still alive - just continue accepting
							logger.debug(&format!("No more streams to accept ({}), but connection still alive", e)).await;
							// Don't break - connection is still valid, just no streams right now
						}
					}
					}
				}
			}
		}
	}

	/// Handle a command from the main thread
	async fn handle_command(&self, command: EventLoopCommand) {
		match command {
			EventLoopCommand::ConnectionEstablished { device_id, node_id } => {
				// Update device registry
				let mut registry = self.device_registry.write().await;
				match registry.set_device_connected(device_id, node_id).await {
					Ok(true) => tracing::info!(
						%device_id, state = "connected", source = "connection",
						connections = self.live.count(node_id), "Device state changed"
					),
					// It may have lost the pairing while it was gone.
					Ok(false) if self.in_grace.lock().unwrap().contains(&device_id) => {
						registry.greet(device_id)
					}
					Ok(false) => {}
					Err(e) => {
						self.logger
							.error(&format!("Failed to update device connection state: {}", e))
							.await;
					}
				}

				// Send connection event
				let _ = self
					.event_sender
					.send(NetworkEvent::ConnectionEstablished { device_id, node_id });
			}

			EventLoopCommand::SendMessage {
				device_id,
				protocol,
				data,
			} => {
				// Look up node ID for device
				let node_id = {
					let registry = self.device_registry.read().await;
					registry.get_node_id_for_device(device_id)
				};

				if let Some(node_id) = node_id {
					// Send to node
					self.send_to_node(node_id, &protocol, data).await;
				} else {
					self.logger
						.warn(&format!("No node ID found for device {}", device_id))
						.await;
				}
			}

			EventLoopCommand::SendMessageToNode {
				node_id,
				protocol,
				data,
			} => {
				self.send_to_node(node_id, &protocol, data).await;
			}

			EventLoopCommand::ConnectionLost {
				device_id,
				node_id,
				reason,
				timed_out,
			} => {
				// Sync and remote operations open a connection per request and
				// drop it, so one that ends says nothing while another is alive.
				if self.is_reachable(node_id).await {
					tracing::debug!(%device_id, %reason, "A connection ended, another is alive");
					// Its process ended and came back before this was noticed, so
					// it may have lost the pairing in between.
					if timed_out {
						self.device_registry.read().await.greet(device_id);
					}
					return;
				}
				let is_leaving = {
					let registry = self.device_registry.read().await;
					if !matches!(
						registry.get_device_state(device_id),
						Some(crate::service::network::device::DeviceState::Connected { .. })
					) {
						return;
					}
					registry.is_leaving(device_id)
				};
				if is_leaving {
					self.mark_offline(device_id, node_id, &format!("the device quit: {reason}"))
						.await;
					return;
				}
				if !self.in_grace.lock().unwrap().insert(device_id) {
					return;
				}
				tracing::info!(
					%device_id, %reason,
					grace_seconds = super::liveness::OFFLINE_GRACE.as_secs(),
					"The last connection to a device ended, connecting again"
				);
				self.reconnect(device_id).await;
				let command_tx = self.command_tx.clone();
				tokio::spawn(async move {
					tokio::time::sleep(super::liveness::OFFLINE_GRACE).await;
					let _ = command_tx.send(EventLoopCommand::GraceEnded {
						device_id,
						node_id,
						reason,
					});
				});
			}

			EventLoopCommand::GraceEnded {
				device_id,
				node_id,
				reason,
			} => {
				self.in_grace.lock().unwrap().remove(&device_id);
				if self.is_reachable(node_id).await {
					tracing::info!(
						%device_id, %reason,
						"A device is connected again, its state did not change"
					);
					self.device_registry.read().await.greet(device_id);
					return;
				}
				self.mark_offline(device_id, node_id, &reason).await;
				self.reconnect(device_id).await;
			}

			EventLoopCommand::TrackOutboundConnection { node_id, conn } => {
				// Add outbound connection to active connections map
				let alpn_bytes = conn.alpn().to_vec();
				{
					let mut connections = self.active_connections.write().await;
					connections.insert((node_id, alpn_bytes.clone()), conn.clone());
				}

				self.follow(&conn);

				self.logger
					.info(&format!(
						"Tracking outbound connection to {} (ALPN: {:?}), spawning stream handler",
						node_id,
						String::from_utf8_lossy(&alpn_bytes)
					))
					.await;

				// Spawn handler task to accept incoming streams on this outbound connection
				// This is critical - Iroh connections are bidirectional, so we need to listen
				// for streams even on connections we initiated
				let protocol_registry = self.protocol_registry.clone();
				let device_registry = self.device_registry.clone();
				let event_sender = self.event_sender.clone();
				let command_sender = self.command_tx.clone();
				let logger = self.logger.clone();
				let active_connections = self.active_connections.clone();

				tokio::spawn(async move {
					Self::handle_incoming_connection(
						conn.clone(),
						protocol_registry,
						device_registry,
						event_sender,
						command_sender,
						node_id,
						logger.clone(),
					)
					.await;

					// Clean up when handler exits
					if conn.close_reason().is_some() {
						let mut connections = active_connections.write().await;
						crate::service::network::utils::untrack_connection(
							&mut connections,
							node_id,
							&conn,
						);
						logger
							.info(&format!(
								"Outbound connection to {} closed and removed",
								node_id
							))
							.await;
					}
				});
			}

			EventLoopCommand::Shutdown => {
				// Handled in main loop
			}
		}
	}

	/// Send a message to a specific node
	async fn send_to_node(&self, node_id: EndpointId, protocol: &str, data: Vec<u8>) {
		self.logger
			.debug(&format!(
				"Sending {} message to {} ({} bytes)",
				protocol,
				node_id,
				data.len()
			))
			.await;

		// Determine ALPN based on protocol
		let alpn = match protocol {
			"pairing" => PAIRING_ALPN,
			"file_transfer" => {
				self.logger
					.debug(&format!(
						"Using ALPN: {:?}",
						String::from_utf8_lossy(FILE_TRANSFER_ALPN)
					))
					.await;
				FILE_TRANSFER_ALPN
			}
			"messaging" => MESSAGING_ALPN,
			_ => {
				self.logger
					.error(&format!("Unknown protocol: {}", protocol))
					.await;
				return;
			}
		};

		// Create node address (Iroh will use existing connection if available)
		let node_addr = EndpointAddr::new(node_id);

		// Connect with specific ALPN
		self.logger
			.debug(&format!(
				"Attempting to connect to {} with ALPN: {:?}",
				node_id,
				String::from_utf8_lossy(alpn)
			))
			.await;
		match self.endpoint.connect(node_addr, alpn).await {
			Ok(conn) => {
				self.logger
					.debug(&format!(
						"Successfully connected to {} with ALPN: {:?}",
						node_id,
						String::from_utf8_lossy(alpn)
					))
					.await;
				// Track the connection
				{
					let mut connections = self.active_connections.write().await;
					let alpn_bytes = conn.alpn().to_vec();
					connections.insert((node_id, alpn_bytes), conn.clone());
				}

				self.follow(&conn);

				// Open appropriate stream based on protocol
				match protocol {
					"pairing" | "messaging" => {
						// Bidirectional stream
						match conn.open_bi().await {
							Ok((mut send, _recv)) => {
								// Both protocols read the length of a message first
								let len = data.len() as u32;
								if let Err(e) = send.write_all(&len.to_be_bytes()).await {
									self.logger
										.error(&format!(
											"Failed to write {} message length: {}",
											protocol, e
										))
										.await;
									return;
								}

								// Send the data
								if let Err(e) = send.write_all(&data).await {
									self.logger
										.error(&format!(
											"Failed to send {} message: {}",
											protocol, e
										))
										.await;
								} else {
									self.logger
										.info(&format!(
											"Successfully sent {} message to {}",
											protocol, node_id
										))
										.await;
								}

								// Flush the stream to ensure data is sent
								if let Err(e) = send.flush().await {
									self.logger
										.error(&format!(
											"Failed to flush {} stream: {}",
											protocol, e
										))
										.await;
								}

								let _ = send.finish();

								// Nothing else waits on this connection. Until the peer has the
								// message, a connection that replaces this one in the tracking
								// map would close it and the message would be lost.
								if tokio::time::timeout(SEND_ACK_TIMEOUT, send.stopped())
									.await
									.is_err()
								{
									self.logger
										.warn(&format!(
											"Peer {} did not acknowledge the {} message in time",
											node_id, protocol
										))
										.await;
								}
							}
							Err(e) => {
								self.logger
									.error(&format!("Failed to open {} stream: {}", protocol, e))
									.await;
							}
						}
					}
					"file_transfer" => {
						// Unidirectional stream
						self.logger
							.debug(&format!("Opening unidirectional stream to {}", node_id))
							.await;
						match conn.open_uni().await {
							Ok(mut send) => {
								self.logger.debug("Opened stream, sending data").await;
								// Send with the expected format for file transfer protocol
								// Transfer type: 0 for file metadata request
								if let Err(e) = send.write_all(&[0u8]).await {
									self.logger
										.error(&format!(
											"Failed to write file transfer type: {}",
											e
										))
										.await;
									return;
								}

								// Send message length (big-endian u32)
								let len = data.len() as u32;
								if let Err(e) = send.write_all(&len.to_be_bytes()).await {
									self.logger
										.error(&format!(
											"Failed to write file transfer message length: {}",
											e
										))
										.await;
									return;
								}

								// Send the actual message data
								if let Err(e) = send.write_all(&data).await {
									self.logger
										.error(&format!("Failed to send file transfer data: {}", e))
										.await;
								} else {
									self.logger
										.debug(&format!("Successfully sent {} bytes", data.len()))
										.await;
								}
								let _ = send.finish();
							}
							Err(e) => {
								self.logger
									.error(&format!("Failed to open stream: {}", e))
									.await;
							}
						}
					}
					_ => {}
				}
			}
			Err(e) => {
				self.logger
					.error(&format!("Failed to connect to {}: {}", node_id, e))
					.await;
			}
		}
	}

	/// Compares the state of every paired device with its live connections.
	///
	/// Connections report their own end, so this only updates the route and
	/// finds connections that a protocol opened without a word. It is also the
	/// net for a state that no connection stands behind.
	async fn update_connection_states(&self) {
		{
			let mut connections = self.active_connections.write().await;
			connections.retain(|_, connection| connection.close_reason().is_none());
			for connection in connections.values() {
				self.follow(connection);
			}
		}

		let mut registry = self.device_registry.write().await;
		for (device_id, state) in registry.get_all_devices() {
			let Some(node_id) = registry.get_node_by_device(device_id) else {
				continue;
			};
			if let Some(link) = self.live.link(node_id) {
				if registry.update_link(device_id, node_id, link).await {
					tracing::info!(
						%device_id, state = "connected", source = "monitor",
						connections = self.live.count(node_id), "Device state changed"
					);
				}
			} else if matches!(
				state,
				crate::service::network::device::DeviceState::Connected { .. }
			) {
				let _ = self.command_tx.send(EventLoopCommand::ConnectionLost {
					device_id,
					node_id,
					reason: "no connection left".to_string(),
					timed_out: false,
				});
			}
		}
	}

	/// Counts a connection until it ends, and reports the end.
	fn follow(&self, connection: &Connection) {
		super::follow_connection(
			connection,
			&self.live,
			&self.active_connections,
			&self.device_registry,
			&self.command_tx,
		);
	}

	/// Whether any connection to the node is alive, followed or not yet.
	async fn is_reachable(&self, node_id: EndpointId) -> bool {
		self.live.count(node_id) > 0
			|| self
				.active_connections
				.read()
				.await
				.iter()
				.any(|((node, _), connection)| {
					*node == node_id && connection.close_reason().is_none()
				})
	}

	async fn mark_offline(&self, device_id: Uuid, node_id: EndpointId, reason: &str) {
		let marked = self
			.device_registry
			.write()
			.await
			.mark_disconnected(
				device_id,
				crate::service::network::device::DisconnectionReason::ConnectionLost,
			)
			.await;
		match marked {
			Ok(()) => {
				tracing::info!(%device_id, state = "offline", %reason, "Device state changed");
				let _ = self
					.event_sender
					.send(NetworkEvent::ConnectionLost { device_id, node_id });
			}
			// Unpaired in the meantime.
			Err(error) => tracing::debug!(%device_id, %error, "Device is not marked offline"),
		}
	}

	/// Starts dialing a paired device, unless that is under way.
	async fn reconnect(&self, device_id: Uuid) {
		let persisted = self
			.device_registry
			.read()
			.await
			.get_auto_reconnect_devices()
			.await;
		let Some((_, persisted_device)) = persisted
			.unwrap_or_default()
			.into_iter()
			.find(|(id, _)| *id == device_id)
		else {
			return;
		};
		tokio::spawn(
			crate::service::network::core::NetworkingService::attempt_device_reconnection(
				device_id,
				persisted_device,
				Some(self.command_tx.clone()),
				Some(self.endpoint.clone()),
				self.live.clone(),
				self.reconnecting.clone(),
				self.logger.clone(),
			),
		);
	}
}

#[cfg(test)]
mod tests {
	use std::time::{Duration, SystemTime};

	use iroh::{endpoint::presets, RelayMode};

	use super::*;
	use crate::service::network::{device::registry::tests::test_registry, utils::SilentLogger};

	#[tokio::test]
	async fn the_loop_forgets_transfers_that_ended_a_while_ago() {
		let transfers = Arc::new(FileTransferProtocolHandler::new_default(Arc::new(
			SilentLogger,
		)));
		let now = SystemTime::now();
		let old = transfers.remember_ended(now - KEEP_ENDED_TRANSFERS - Duration::from_secs(1));
		let recent = transfers.remember_ended(now);
		let mut protocols = ProtocolRegistry::new();
		protocols.register_handler(transfers.clone()).unwrap();

		let endpoint = Endpoint::builder(presets::Minimal)
			.relay_mode(RelayMode::Disabled)
			.bind()
			.await
			.unwrap();
		let (devices, _dir) = test_registry();
		let event_loop = NetworkingEventLoop::new(
			endpoint,
			Arc::new(RwLock::new(protocols)),
			Arc::new(RwLock::new(devices)),
			broadcast::channel(1).0,
			NetworkIdentity::new().await.unwrap(),
			Default::default(),
			Default::default(),
			Default::default(),
			Arc::new(SilentLogger),
		);
		let shutdown = event_loop.shutdown_sender();
		event_loop.start().await.unwrap();
		tokio::time::timeout(Duration::from_secs(30), async {
			while transfers.get_session(&old).is_some() {
				tokio::time::sleep(Duration::from_millis(10)).await;
			}
		})
		.await
		.expect("the loop cleans up");
		assert!(transfers.get_session(&recent).is_some());
		shutdown.send(()).unwrap();
	}
}
