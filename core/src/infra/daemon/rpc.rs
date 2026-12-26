use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpSocket;
use tokio::sync::{mpsc, RwLock};
use uuid::Uuid;

use crate::infra::daemon::event_buffer::EventBuffer;
use crate::infra::daemon::types::{DaemonError, DaemonRequest, DaemonResponse, EventFilter};
use crate::infra::event::log_emitter::{set_global_log_bus, LogMessage};
use crate::infra::event::{Event, EventSubscriber};
use crate::Core;

/// Who owns the process on the other end of an RPC connection.
#[derive(Debug, PartialEq, Eq)]
enum Peer {
	/// The daemon's own user, or an owner that cannot be read.
	SameUser,
	/// A connected socket owned by another local account.
	OtherUser,
	/// The client already closed its end. The kernel then reports the socket
	/// as owned by root, so it is rejected (its request could still be read
	/// from the buffer), but it is a probe that hung up, not another user.
	Closed,
}

/// Whether the process on the other end of `stream` runs as the daemon's user.
///
/// The RPC socket listens on loopback without authentication, so any local
/// account could otherwise list, copy or delete this user's files and read
/// their logs. Linux exposes the owner of each TCP socket in `/proc/net/tcp`;
/// elsewhere, and when the owner cannot be found, the connection is accepted.
#[cfg(target_os = "linux")]
fn peer_owner(stream: &tokio::net::TcpStream) -> Peer {
	let (Ok(std::net::SocketAddr::V4(peer)), Ok(std::net::SocketAddr::V4(local))) =
		(stream.peer_addr(), stream.local_addr())
	else {
		return Peer::SameUser;
	};
	let Ok(table) = std::fs::read_to_string("/proc/net/tcp") else {
		return Peer::SameUser;
	};
	// SAFETY: geteuid has no preconditions and cannot fail.
	let own_uid = unsafe { libc::geteuid() };
	match socket_owner(&table, peer, local) {
		None => Peer::SameUser,
		Some(owner) if owner.uid == own_uid => Peer::SameUser,
		Some(owner) if !owner.established => Peer::Closed,
		Some(_) => Peer::OtherUser,
	}
}

#[cfg(not(target_os = "linux"))]
fn peer_owner(_stream: &tokio::net::TcpStream) -> Peer {
	Peer::SameUser
}

/// Owner of one socket in `/proc/net/tcp`.
#[cfg(any(target_os = "linux", test))]
#[derive(Debug, PartialEq, Eq)]
struct SocketOwner {
	uid: u32,
	/// State `01`. A closed socket waiting to time out lists uid 0.
	established: bool,
}

/// Owner uid of the socket bound to `local` and connected to `remote`, read
/// from the text of `/proc/net/tcp`.
#[cfg(any(target_os = "linux", test))]
fn socket_owner(
	table: &str,
	local: std::net::SocketAddrV4,
	remote: std::net::SocketAddrV4,
) -> Option<SocketOwner> {
	// Addresses are the IPv4 bytes as a little-endian hex word, then the port.
	let encode = |addr: std::net::SocketAddrV4| {
		format!(
			"{:08X}:{:04X}",
			u32::from_le_bytes(addr.ip().octets()),
			addr.port()
		)
	};
	let (local, remote) = (encode(local), encode(remote));
	table.lines().skip(1).find_map(|line| {
		let fields: Vec<&str> = line.split_whitespace().collect();
		(fields.get(1) == Some(&local.as_str()) && fields.get(2) == Some(&remote.as_str()))
			.then(|| {
				Some(SocketOwner {
					uid: fields.get(7)?.parse().ok()?,
					established: fields.get(3) == Some(&"01"),
				})
			})
			.flatten()
	})
}

/// Connection information for event and log streaming
#[derive(Debug)]
struct Connection {
	id: Uuid,
	response_tx: mpsc::UnboundedSender<DaemonResponse>,
	event_types: Vec<String>,
	filter: Option<EventFilter>,
	log_filter: Option<crate::infra::daemon::types::LogFilter>,
}

/// Takes `address` without accepting connections on it.
///
/// Clients read an accepted connection as "the daemon is ready", and the kernel
/// accepts for any listener, even one dropped an instant later. So the address
/// is only bound while the core opens, and the socket listens after that. Bind
/// still fails when another daemon listens there.
pub(super) async fn reserve_address(address: &str) -> std::io::Result<TcpSocket> {
	let mut failure = std::io::Error::new(
		std::io::ErrorKind::InvalidInput,
		"the name resolves to no address",
	);
	for address in tokio::net::lookup_host(address).await? {
		let socket = if address.is_ipv4() {
			TcpSocket::new_v4()?
		} else {
			TcpSocket::new_v6()?
		};
		// Closed connections of a previous daemon would hold the port for a minute.
		// On Windows the option lets two sockets share a port instead.
		#[cfg(unix)]
		socket.set_reuseaddr(true)?;
		match socket.bind(address) {
			Ok(()) => return Ok(socket),
			Err(error) => failure = error,
		}
	}
	Err(failure)
}

/// Minimal JSON-over-TCP RPC server with event streaming support
pub struct RpcServer {
	socket_addr: String,
	core: Arc<Core>,
	shutdown_tx: mpsc::Sender<()>,
	shutdown_rx: mpsc::Receiver<()>,
	/// Active connections for event streaming
	connections: Arc<RwLock<HashMap<Uuid, Connection>>>,
	/// Connection counter for monitoring
	connection_count: Arc<AtomicUsize>,
	/// Maximum number of concurrent connections
	max_connections: usize,
	/// Event buffer for handling subscription race conditions
	event_buffer: Arc<EventBuffer>,
}

impl RpcServer {
	pub fn new(socket_addr: String, core: Arc<Core>) -> Self {
		let (shutdown_tx, shutdown_rx) = mpsc::channel(1);
		Self {
			socket_addr,
			core,
			shutdown_tx,
			shutdown_rx,
			connections: Arc::new(RwLock::new(HashMap::new())),
			connection_count: Arc::new(AtomicUsize::new(0)),
			max_connections: 100, // Reasonable limit for concurrent connections
			event_buffer: Arc::new(EventBuffer::new()),
		}
	}

	pub async fn start(&mut self) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
		let socket = reserve_address(&self.socket_addr).await?;
		self.start_until(socket, std::future::pending()).await
	}

	/// Serves on `socket`, the reserved `socket_addr`.
	pub(super) async fn start_until(
		&mut self,
		socket: TcpSocket,
		shutdown: impl std::future::Future<Output = ()>,
	) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
		tokio::pin!(shutdown);
		tracing::info!("Starting RPC server...");
		let listener = socket
			.listen(1024)
			.map_err(|e| format!("Cannot listen on {}: {e}", self.socket_addr))?;
		tracing::info!("RPC server bound to: {}", self.socket_addr);

		// Start event broadcaster
		tracing::info!("Starting event broadcaster...");
		self.start_event_broadcaster().await?;
		tracing::info!("Event broadcaster started successfully");

		loop {
			tokio::select! {
				// Handle new connections
				result = listener.accept() => {
					match result {
						Ok((mut stream, _addr)) => {
							match peer_owner(&stream) {
								Peer::SameUser => {}
								Peer::OtherUser => {
									tracing::warn!("Rejected an RPC connection from another local user");
									let _ = stream.shutdown().await;
									continue;
								}
								Peer::Closed => {
									// A health probe that connected and hung up.
									tracing::debug!("Dropped an RPC connection its client already closed");
									let _ = stream.shutdown().await;
									continue;
								}
							}

							// Check connection limit
							let current_connections = self.connection_count.load(Ordering::Relaxed);
							if current_connections >= self.max_connections {
								tracing::warn!(
									"Connection limit reached ({}), rejecting new connection",
									self.max_connections
								);
								// Close the stream immediately to free the file descriptor
								let _ = stream.shutdown().await;
								continue;
							}

							let core = self.core.clone();
							let shutdown_tx = self.shutdown_tx.clone();
							let connections = self.connections.clone();
							let connection_count = self.connection_count.clone();
							let event_buffer = self.event_buffer.clone();

							// Increment connection counter
							connection_count.fetch_add(1, Ordering::Relaxed);

							// Spawn task for concurrent request handling
							tokio::spawn(async move {
								// Convert errors to strings to ensure Send
								if let Err(e) = Self::handle_connection(stream, core, shutdown_tx, connections, connection_count, event_buffer).await {
									eprintln!("Connection error: {}", e);
								}
							});
						}
						Err(e) => {
							// Handle specific "too many open files" error
							if e.raw_os_error() == Some(24) {
								tracing::error!("Too many open files error (EMFILE) - system file descriptor limit reached");
								tracing::error!("Current connections: {}", self.connection_count.load(Ordering::Relaxed));
								tracing::error!("Consider increasing system limits or reducing concurrent connections");
							} else {
								eprintln!("Accept error: {}", e);
							}
							continue;
						}
					}
				}

				_ = self.shutdown_rx.recv() => break,
				_ = &mut shutdown => break,
			}
		}

		tracing::info!("Performing graceful core shutdown...");
		if let Err(e) = self.core.shutdown().await {
			tracing::error!("Error during core shutdown: {}", e);
		}
		Ok(())
	}

	/// Start the event broadcaster that forwards core events to subscribed connections
	async fn start_event_broadcaster(
		&self,
	) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
		let core = self.core.clone();

		// Make the core's LogBus globally available to the LogEventLayer
		set_global_log_bus(core.logs.clone());
		tracing::info!("Log bus registered for realtime streaming");

		// Start main event broadcaster
		let mut event_subscriber = core.events.subscribe();
		let connections = self.connections.clone();
		let event_buffer = self.event_buffer.clone();

		tokio::spawn(async move {
			loop {
				// A burst (indexing thousands of files) can outrun this loop. A lagged
				// receiver must keep going: ending the loop here stopped every client
				// from getting events until the daemon restarted, so job dialogs waited
				// forever for a JobCompleted that never came (CORE-021).
				let event = match event_subscriber.recv().await {
					Ok(event) => event,
					Err(tokio::sync::broadcast::error::RecvError::Lagged(skipped)) => {
						tracing::info!(
							skipped,
							"Event broadcaster lagged, asking clients to refresh"
						);
						Event::Refresh
					}
					Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
				};
				// Buffer and broadcast under the connections lock. A new subscriber takes the
				// write lock to read the buffer and register, so each event reaches it exactly
				// once and in order: in its replay if buffered before, live if after. Buffering
				// outside the lock sent an event in both, or in neither, when the two raced.
				let connections_read = connections.read().await;
				event_buffer.add_event(event.clone()).await;

				// Broadcast event to all subscribed connections
				for connection in connections_read.values() {
					let should_forward = Self::should_forward_event(
						&event,
						&connection.event_types,
						&connection.filter,
					);

					if should_forward {
						// Ignore errors if connection is closed
						let _ = connection
							.response_tx
							.send(DaemonResponse::Event(event.clone()));
					}
				}
			}
		});

		// Spawn periodic cleanup task for event buffer
		let buffer_clone = self.event_buffer.clone();
		tokio::spawn(async move {
			let mut interval = tokio::time::interval(std::time::Duration::from_secs(1));
			loop {
				interval.tick().await;
				buffer_clone.cleanup_expired().await;
			}
		});

		// Note: Log messages are NOT broadcast as events anymore
		// They use a separate dedicated LogBus (core.logs)
		// Clients subscribe to logs separately, not through the event bus

		Ok(())
	}

	/// Execute a JSON operation using the registry handlers
	///
	/// Made public for reuse in embedded implementations (iOS, etc.)
	pub async fn execute_json_operation(
		method: &str,
		library_id: Option<uuid::Uuid>,
		json_payload: serde_json::Value,
		core: &Arc<crate::Core>,
	) -> Result<serde_json::Value, String> {
		tracing::debug!(
			"[RPC Operation]: method={}, library_id={:?}",
			method,
			library_id
		);
		// Create base session context
		let base_session = core.api_dispatcher.create_base_session()?;

		// Try library queries first
		if let Some(handler) = crate::infra::wire::registry::LIBRARY_QUERIES.get(method) {
			let library_id =
				library_id.ok_or_else(|| "Library ID required for library query".to_string())?;
			let session = base_session.with_library(library_id);
			return handler(core.context.clone(), session, json_payload).await;
		}

		// Try core queries
		if let Some(handler) = crate::infra::wire::registry::CORE_QUERIES.get(method) {
			return handler(core.context.clone(), base_session, json_payload).await;
		}

		// Try library actions
		if let Some(handler) = crate::infra::wire::registry::LIBRARY_ACTIONS.get(method) {
			let library_id =
				library_id.ok_or_else(|| "Library ID required for library action".to_string())?;
			let session = base_session.with_library(library_id);
			return handler(core.context.clone(), session, json_payload).await;
		}

		// Try core actions
		if let Some(handler) = crate::infra::wire::registry::CORE_ACTIONS.get(method) {
			return handler(core.context.clone(), json_payload).await;
		}

		Err(format!("Unknown method: {}", method))
	}

	/// Check if an event should be forwarded to a connection based on filters
	fn should_forward_event(
		event: &Event,
		event_types: &[String],
		filter: &Option<EventFilter>,
	) -> bool {
		// If event_types is empty, forward all events
		// Otherwise, treat event_types as an INCLUSION list (only forward these)
		if !event_types.is_empty() {
			let event_type = event.variant_name();

			if !event_types.contains(&event_type.to_string()) {
				return false;
			}
		}

		// Apply additional filters if specified
		if let Some(filter) = filter {
			// Filter by resource type
			if let Some(filter_resource_type) = &filter.resource_type {
				if let Some(event_resource_type) = event.resource_type() {
					if event_resource_type != filter_resource_type {
						return false;
					}
				} else {
					return false;
				}
			}

			// Filter by path scope (for resource events)
			if let Some(path_scope) = &filter.path_scope {
				let include_descendants = filter.include_descendants.unwrap_or(false);
				if !event.affects_path(path_scope, include_descendants) {
					return false;
				}
			}

			match event {
				Event::JobProgress { job_id, .. }
				| Event::JobStarted { job_id, .. }
				| Event::JobCompleted { job_id, .. }
				| Event::JobFailed { job_id, .. }
				| Event::JobCancelled { job_id, .. } => {
					if let Some(filter_job_id) = &filter.job_id {
						return job_id == filter_job_id;
					}
				}
				Event::SearchResultsReady { library_id: id, .. }
				| Event::LibraryCreated { id, .. }
				| Event::LibraryOpened { id, .. }
				| Event::LibraryClosed { id, .. } => {
					if let Some(filter_library_id) = &filter.library_id {
						return id == filter_library_id;
					}
				}
				_ => {}
			}
		}

		true
	}

	/// Handle individual client connection concurrently
	async fn handle_connection(
		stream: tokio::net::TcpStream,
		core: Arc<Core>,
		shutdown_tx: mpsc::Sender<()>,
		connections: Arc<RwLock<HashMap<Uuid, Connection>>>,
		connection_count: Arc<AtomicUsize>,
		event_buffer: Arc<EventBuffer>,
	) -> Result<(), String> {
		let connection_id = Uuid::new_v4();
		let (mut reader, mut writer) = stream.into_split();
		let mut buf_reader = BufReader::new(reader);
		let mut line = String::new();

		// Channel for sending events/logs to this connection
		let (response_tx, mut response_rx) = mpsc::unbounded_channel::<DaemonResponse>();

		loop {
			tokio::select! {
				// Handle incoming requests from client
				result = buf_reader.read_line(&mut line) => {
					match result {
						Ok(0) => {
							// EOF - client closed connection
							break;
						}
						Ok(_) => {
							// Parse request
							match serde_json::from_str::<DaemonRequest>(&line.trim()) {
								Ok(request) => {
									let response = Self::process_request(
										request,
										&core,
										&shutdown_tx,
										&connections,
										connection_id,
										&response_tx,
										&event_buffer
									).await;

									// Send response
									let response_json = serde_json::to_string(&response)
										.map_err(|e| DaemonError::SerializationError(e.to_string()).to_string())?;

									if let Err(_) = writer.write_all((response_json + "\n").as_bytes()).await {
										break; // Connection closed
									}
									// Flush to ensure response is sent immediately
									if let Err(_) = writer.flush().await {
										break; // Connection closed
									}

									// For non-streaming requests, close connection after response
									match response {
										DaemonResponse::Subscribed | DaemonResponse::LogsSubscribed => {
											// Keep connection open for streaming
										}
										DaemonResponse::Unsubscribed | DaemonResponse::LogsUnsubscribed => {
											// Close connection after unsubscribe
											break;
										}
										DaemonResponse::Event(_) | DaemonResponse::LogMessage(_) => {
											// This shouldn't happen in request processing
										}
										_ => {
											// Regular request-response, close connection
											break;
										}
									}
								}
								Err(e) => {
									tracing::error!("Failed to parse daemon request: {}", e);
									// A malformed request can still carry credentials; keep it out of the default log.
									tracing::debug!("Discarded malformed RPC request");
									// Send error response
									let error_response = DaemonResponse::Error(DaemonError::SerializationError(e.to_string()));
									let response_json = serde_json::to_string(&error_response)
										.map_err(|e| DaemonError::SerializationError(e.to_string()).to_string())?;
									if let Err(_) = writer.write_all((response_json + "\n").as_bytes()).await {
										break; // Connection closed
									}
									break; // Close connection after error
								}
							}
							line.clear();
						}
						Err(_) => break, // Connection error
					}
				}

				// Handle outgoing responses (events/logs) to client
				Some(response) = response_rx.recv() => {
					let response_json = serde_json::to_string(&response)
						.map_err(|e| DaemonError::SerializationError(e.to_string()).to_string())?;

					if let Err(_) = writer.write_all((response_json + "\n").as_bytes()).await {
						break; // Connection closed
					}
					if let Err(_) = writer.flush().await {
						break; // Connection closed
					}
				}
			}
		}

		// Clean up connection
		connections.write().await.remove(&connection_id);

		// Decrement connection counter
		connection_count.fetch_sub(1, Ordering::Relaxed);

		Ok(())
	}

	/// Process a parsed daemon request
	async fn process_request(
		request: DaemonRequest,
		core: &Arc<Core>,
		shutdown_tx: &mpsc::Sender<()>,
		connections: &Arc<RwLock<HashMap<Uuid, Connection>>>,
		connection_id: Uuid,
		response_tx: &mpsc::UnboundedSender<DaemonResponse>,
		event_buffer: &Arc<EventBuffer>,
	) -> DaemonResponse {
		match request {
			DaemonRequest::Ping => DaemonResponse::Pong,

			DaemonRequest::Action {
				method,
				library_id,
				payload,
			} => {
				// Handle JSON actions with direct JSON-to-JSON processing
				match Self::execute_json_operation(&method, library_id, payload, core).await {
					Ok(json_result) => DaemonResponse::JsonOk(json_result),
					Err(e) => DaemonResponse::Error(DaemonError::OperationFailed(e)),
				}
			}

			DaemonRequest::Query {
				method,
				library_id,
				payload,
			} => {
				// Handle JSON queries with direct JSON-to-JSON processing
				match Self::execute_json_operation(&method, library_id, payload, core).await {
					Ok(json_result) => DaemonResponse::JsonOk(json_result),
					Err(e) => DaemonResponse::Error(DaemonError::OperationFailed(e)),
				}
			}

			DaemonRequest::Subscribe {
				event_types,
				filter,
			} => {
				// Hold the connections lock while replaying the buffer and registering: the
				// broadcaster buffers each event under that lock, so every event is either in
				// this replay or sent live afterwards, never both or neither, and replayed
				// events come before live ones.
				let mut registered = connections.write().await;
				for event in event_buffer
					.get_matching_events(&event_types, &filter)
					.await
				{
					let _ = response_tx.send(DaemonResponse::Event((*event).clone()));
				}
				registered.insert(
					connection_id,
					Connection {
						id: connection_id,
						response_tx: response_tx.clone(),
						event_types: event_types.clone(),
						filter: filter.clone(),
						log_filter: None,
					},
				);
				drop(registered);

				DaemonResponse::Subscribed
			}

			DaemonRequest::Unsubscribe => {
				// Remove connection from event streaming
				connections.write().await.remove(&connection_id);
				DaemonResponse::Unsubscribed
			}

			DaemonRequest::SubscribeLogs { filter } => {
				// Start log streaming for this connection
				let mut log_subscriber = core.logs.subscribe();
				let tx = response_tx.clone();
				let filter_clone = filter.clone();

				// Spawn task to forward log messages
				tokio::spawn(async move {
					loop {
						// Skip lost log lines instead of ending the stream on a burst.
						let log_msg = match log_subscriber.recv().await {
							Ok(log_msg) => log_msg,
							Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
							Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
						};
						// Apply filter if specified
						if let Some(ref f) = filter_clone {
							// Filter by job_id
							if let Some(ref filter_job_id) = f.job_id {
								if log_msg.job_id.as_ref() != Some(filter_job_id) {
									continue;
								}
							}

							// Filter by library_id
							if let Some(ref filter_library_id) = f.library_id {
								if log_msg.library_id.as_ref() != Some(filter_library_id) {
									continue;
								}
							}

							// Filter by level
							if let Some(ref filter_level) = f.level {
								if !log_msg.level.eq_ignore_ascii_case(filter_level) {
									continue;
								}
							}

							// Filter by target
							if let Some(ref filter_target) = f.target {
								if !log_msg.target.contains(filter_target) {
									continue;
								}
							}
						}

						// Send log message to client
						if tx.send(DaemonResponse::LogMessage(log_msg)).is_err() {
							break; // Connection closed
						}
					}
				});

				DaemonResponse::LogsSubscribed
			}

			DaemonRequest::UnsubscribeLogs => {
				// Log subscription cleanup happens automatically when connection closes
				DaemonResponse::LogsUnsubscribed
			}

			DaemonRequest::Shutdown => {
				// Signal shutdown to main loop
				let _ = shutdown_tx.send(()).await;
				DaemonResponse::Ok(Vec::new())
			}
		}
	}

	/// Get current connection statistics
	pub fn get_connection_stats(&self) -> (usize, usize) {
		let current = self.connection_count.load(Ordering::Relaxed);
		let max = self.max_connections;
		(current, max)
	}
}

#[cfg(test)]
mod address_tests {
	use super::reserve_address;
	use tokio::net::TcpStream;

	#[tokio::test]
	async fn a_reserved_address_refuses_clients_until_it_listens() {
		let socket = reserve_address("127.0.0.1:0").await.unwrap();
		let address = socket.local_addr().unwrap();
		let refused = TcpStream::connect(address).await.unwrap_err();
		assert_eq!(refused.kind(), std::io::ErrorKind::ConnectionRefused);

		let _listener = socket.listen(1).unwrap();
		TcpStream::connect(address).await.unwrap();
		let taken = reserve_address(&address.to_string()).await.unwrap_err();
		assert_eq!(taken.kind(), std::io::ErrorKind::AddrInUse);
	}
}

#[cfg(test)]
mod peer_tests {
	use super::{socket_owner, SocketOwner};

	const TABLE: &str = "  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode
   0: 0100007F:1B39 00000000:0000 0A 00000000:00000000 00:00000000 00000000  1000        0 61020 1
   1: 0100007F:D2EF 0100007F:1B39 01 00000000:00000000 00:00000000 00000000  1001        0 61021 1
   2: 0100007F:1B39 0100007F:D2EF 01 00000000:00000000 00:00000000 00000000  1000        0 61022 1
   3: 0100007F:D2F0 0100007F:1B39 06 00000000:00000000 03:00001770 00000000     0        0 0 3
";

	#[test]
	fn finds_the_owner_of_the_connecting_socket() {
		let client = "127.0.0.1:53999".parse().unwrap();
		let daemon = "127.0.0.1:6969".parse().unwrap();

		let owner = |uid, established| Some(SocketOwner { uid, established });
		assert_eq!(socket_owner(TABLE, client, daemon), owner(1001, true));
		assert_eq!(socket_owner(TABLE, daemon, client), owner(1000, true));
		// A client that hung up: TIME_WAIT, listed as root.
		assert_eq!(
			socket_owner(TABLE, "127.0.0.1:54000".parse().unwrap(), daemon),
			owner(0, false)
		);
		assert_eq!(
			socket_owner(TABLE, "127.0.0.1:1".parse().unwrap(), daemon),
			None
		);
	}
}
