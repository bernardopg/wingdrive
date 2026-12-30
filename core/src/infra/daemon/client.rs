use std::io;

use thiserror::Error;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpStream;
use tokio::sync::mpsc;

use crate::infra::daemon::types::{DaemonRequest, DaemonResponse};
use crate::infra::event::log_emitter::LogMessage;
use crate::infra::event::Event;

/// Why a request got no answer. What the daemon itself refuses is a `DaemonResponse::Error`.
#[derive(Debug, Error)]
pub enum ClientError {
	#[error("Failed to connect to daemon at {address}: {error}")]
	Connect { address: String, error: io::Error },
	#[error("{0}")]
	Exchange(String),
}

impl ClientError {
	/// Whether nothing listens at the address. Asked by kind, because the text of the error
	/// depends on the system and its language.
	pub fn is_daemon_absent(&self) -> bool {
		matches!(self, Self::Connect { error, .. } if error.kind() == io::ErrorKind::ConnectionRefused)
	}
}

impl From<String> for ClientError {
	fn from(message: String) -> Self {
		Self::Exchange(message)
	}
}

#[derive(Clone)]
pub struct DaemonClient {
	socket_addr: String,
}

impl DaemonClient {
	pub fn new(socket_addr: String) -> Self {
		Self { socket_addr }
	}

	async fn connect(&self) -> Result<TcpStream, ClientError> {
		TcpStream::connect(&self.socket_addr)
			.await
			.map_err(|error| ClientError::Connect {
				address: self.socket_addr.clone(),
				error,
			})
	}

	pub async fn send(&self, req: &DaemonRequest) -> Result<DaemonResponse, ClientError> {
		let mut stream = self.connect().await?;

		let payload =
			serde_json::to_vec(req).map_err(|e| format!("Failed to serialize request: {}", e))?;

		stream
			.write_all(&payload)
			.await
			.map_err(|e| format!("Failed to send request to daemon: {}", e))?;

		stream
			.shutdown()
			.await
			.map_err(|e| format!("Failed to shutdown write stream: {}", e))?;

		let mut buf = Vec::new();
		stream
			.read_to_end(&mut buf)
			.await
			.map_err(|e| format!("Failed to read response from daemon: {}", e))?;

		let response: DaemonResponse = serde_json::from_slice(&buf)
			.map_err(|e| format!("Failed to deserialize daemon response: {}", e))?;

		Ok(response)
	}

	/// Start a streaming connection for real-time events
	pub async fn stream(
		&self,
		request: &DaemonRequest,
		event_tx: mpsc::UnboundedSender<Event>,
	) -> Result<(), ClientError> {
		let mut stream = self.connect().await?;

		// Send subscription request
		let payload = serde_json::to_string(request)
			.map_err(|e| format!("Failed to serialize request: {}", e))?;

		stream
			.write_all((payload + "\n").as_bytes())
			.await
			.map_err(|e| format!("Failed to send request to daemon: {}", e))?;

		// Split stream for reading responses
		let (reader, _writer) = stream.into_split();
		let mut buf_reader = BufReader::new(reader);
		let mut line = String::new();

		// Read streaming responses
		loop {
			line.clear();
			match buf_reader.read_line(&mut line).await {
				Ok(0) => break, // EOF
				Ok(_) => {
					if let Ok(response) = serde_json::from_str::<DaemonResponse>(&line.trim()) {
						match response {
							DaemonResponse::Event(event) => {
								if event_tx.send(event).is_err() {
									break; // Receiver dropped
								}
							}
							DaemonResponse::Subscribed => {
								// Subscription confirmed, continue listening
							}
							DaemonResponse::Error(e) => {
								eprintln!("Daemon error: {}", e);
								break;
							}
							_ => {
								// Unexpected response type
								break;
							}
						}
					}
				}
				Err(_) => break, // Connection error
			}
		}

		Ok(())
	}

	/// Start a streaming connection for real-time log messages
	pub async fn stream_logs(
		&self,
		request: &DaemonRequest,
		log_tx: mpsc::UnboundedSender<LogMessage>,
	) -> Result<(), ClientError> {
		let mut stream = self.connect().await?;

		// Send subscription request
		let payload = serde_json::to_string(request)
			.map_err(|e| format!("Failed to serialize request: {}", e))?;

		stream
			.write_all((payload + "\n").as_bytes())
			.await
			.map_err(|e| format!("Failed to send request to daemon: {}", e))?;

		// Split stream for reading responses
		let (reader, _writer) = stream.into_split();
		let mut buf_reader = BufReader::new(reader);
		let mut line = String::new();

		// Read streaming responses
		loop {
			line.clear();
			match buf_reader.read_line(&mut line).await {
				Ok(0) => break, // EOF
				Ok(_) => {
					if let Ok(response) = serde_json::from_str::<DaemonResponse>(&line.trim()) {
						match response {
							DaemonResponse::LogMessage(log_msg) => {
								if log_tx.send(log_msg).is_err() {
									break; // Receiver dropped
								}
							}
							DaemonResponse::LogsSubscribed => {
								// Subscription confirmed, continue listening
							}
							DaemonResponse::Error(e) => {
								eprintln!("Daemon error: {}", e);
								break;
							}
							_ => {
								// Unexpected response type
								break;
							}
						}
					}
				}
				Err(_) => break, // Connection error
			}
		}

		Ok(())
	}
}
