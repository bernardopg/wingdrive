//! Protocol registry for managing protocol handlers

use super::{ProtocolEvent, ProtocolHandler};
use crate::service::network::{NetworkingError, Result};
use iroh::EndpointId;
use std::collections::HashMap;
use std::sync::Arc;
use uuid::Uuid;

/// Registry for protocol handlers
pub struct ProtocolRegistry {
	handlers: HashMap<String, Arc<dyn ProtocolHandler>>,
}

impl ProtocolRegistry {
	/// Create a new protocol registry
	pub fn new() -> Self {
		Self {
			handlers: HashMap::new(),
		}
	}

	/// Register a protocol handler
	pub fn register_handler(&mut self, handler: Arc<dyn ProtocolHandler>) -> Result<()> {
		let protocol_name = handler.protocol_name().to_string();

		if self.handlers.contains_key(&protocol_name) {
			return Err(NetworkingError::Protocol(format!(
				"Protocol {} already registered",
				protocol_name
			)));
		}

		self.handlers.insert(protocol_name, handler);
		Ok(())
	}

	/// Unregister a protocol handler
	pub fn unregister_handler(&mut self, protocol_name: &str) -> Result<()> {
		self.handlers.remove(protocol_name).ok_or_else(|| {
			NetworkingError::Protocol(format!("Protocol {} not found", protocol_name))
		})?;

		Ok(())
	}

	/// Get a protocol handler by name
	pub fn get_handler(&self, protocol_name: &str) -> Option<Arc<dyn ProtocolHandler>> {
		self.handlers.get(protocol_name).cloned()
	}

	/// Handle an incoming request
	pub async fn handle_request(
		&self,
		protocol_name: &str,
		from_device: Uuid,
		request_data: Vec<u8>,
	) -> Result<Vec<u8>> {
		let handler = self.get_handler(protocol_name).ok_or_else(|| {
			NetworkingError::Protocol(format!("No handler for protocol {}", protocol_name))
		})?;

		handler.handle_request(from_device, request_data).await
	}

	/// Handle an incoming response
	pub async fn handle_response(
		&self,
		protocol_name: &str,
		from_device: Uuid,
		from_node: EndpointId,
		response_data: Vec<u8>,
	) -> Result<()> {
		let handler = self.get_handler(protocol_name).ok_or_else(|| {
			NetworkingError::Protocol(format!("No handler for protocol {}", protocol_name))
		})?;

		handler
			.handle_response(from_device, from_node, response_data)
			.await
	}

	/// Broadcast an event to all protocol handlers
	pub async fn broadcast_event(&self, event: ProtocolEvent) -> Result<()> {
		for handler in self.handlers.values() {
			if let Err(e) = handler.handle_event(event.clone()).await {
				// One failing handler must not keep the event from the others.
				tracing::warn!(
					protocol = handler.protocol_name(),
					error = %e,
					"Protocol handler failed to handle an event"
				);
			}
		}

		Ok(())
	}

	/// Get list of registered protocol names
	pub fn get_protocol_names(&self) -> Vec<String> {
		self.handlers.keys().cloned().collect()
	}

	/// Get the number of registered handlers
	pub fn handler_count(&self) -> usize {
		self.handlers.len()
	}
}

impl Default for ProtocolRegistry {
	fn default() -> Self {
		Self::new()
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use async_trait::async_trait;
	use std::sync::atomic::{AtomicUsize, Ordering};

	/// Echoes requests, counts events and fails every other one.
	struct Echo {
		name: &'static str,
		events: AtomicUsize,
	}

	#[async_trait]
	impl ProtocolHandler for Echo {
		fn protocol_name(&self) -> &str {
			self.name
		}

		async fn handle_stream(
			&self,
			_send: Box<dyn tokio::io::AsyncWrite + Send + Unpin>,
			_recv: Box<dyn tokio::io::AsyncRead + Send + Unpin>,
			_remote_node_id: EndpointId,
		) {
		}

		fn as_any(&self) -> &dyn std::any::Any {
			self
		}

		async fn handle_request(&self, _from: Uuid, request: Vec<u8>) -> Result<Vec<u8>> {
			Ok(request.into_iter().rev().collect())
		}

		async fn handle_response(
			&self,
			_from: Uuid,
			_node: EndpointId,
			data: Vec<u8>,
		) -> Result<()> {
			if data.is_empty() {
				Err(NetworkingError::Protocol("empty".to_string()))
			} else {
				Ok(())
			}
		}

		async fn handle_event(&self, _event: ProtocolEvent) -> Result<()> {
			if self.events.fetch_add(1, Ordering::SeqCst) % 2 == 0 {
				Ok(())
			} else {
				Err(NetworkingError::Protocol("busy".to_string()))
			}
		}
	}

	fn echo(name: &'static str) -> Arc<Echo> {
		Arc::new(Echo {
			name,
			events: AtomicUsize::new(0),
		})
	}

	#[tokio::test]
	async fn handlers_are_registered_once_and_routed_by_name() {
		let mut registry = ProtocolRegistry::default();
		let a = echo("a");
		let b = echo("b");
		registry.register_handler(a.clone()).unwrap();
		registry.register_handler(b.clone()).unwrap();
		assert!(registry.register_handler(echo("a")).is_err());
		assert_eq!(registry.handler_count(), 2);
		let mut names = registry.get_protocol_names();
		names.sort();
		assert_eq!(names, ["a", "b"]);

		let device = Uuid::new_v4();
		let node = iroh::SecretKey::generate().public();
		assert_eq!(
			registry
				.handle_request("a", device, vec![1, 2, 3])
				.await
				.unwrap(),
			vec![3, 2, 1]
		);
		assert!(registry.handle_request("c", device, vec![]).await.is_err());
		registry
			.handle_response("b", device, node, vec![1])
			.await
			.unwrap();
		assert!(registry
			.handle_response("b", device, node, vec![])
			.await
			.is_err());
		assert!(registry
			.handle_response("c", device, node, vec![1])
			.await
			.is_err());

		// A handler error does not stop the broadcast or fail it.
		for _ in 0..2 {
			registry
				.broadcast_event(ProtocolEvent::DeviceConnected { device_id: device })
				.await
				.unwrap();
		}
		assert_eq!(a.events.load(Ordering::SeqCst), 2);
		assert_eq!(b.events.load(Ordering::SeqCst), 2);

		registry.unregister_handler("a").unwrap();
		assert!(registry.unregister_handler("a").is_err());
		assert!(registry.get_handler("a").is_none());
		assert!(registry.get_handler("b").is_some());
		assert_eq!(registry.handler_count(), 1);
	}
}
