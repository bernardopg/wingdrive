use serde::{Deserialize, Serialize};

use crate::infra::event::Event;

/// Action/Query envelopes for JSON-based RPC
#[derive(Debug, Serialize, Deserialize)]
pub enum DaemonRequest {
	Ping,
	Action {
		method: String,
		library_id: Option<uuid::Uuid>,
		payload: serde_json::Value,
	},
	Query {
		method: String,
		library_id: Option<uuid::Uuid>,
		payload: serde_json::Value,
	},
	/// Subscribe to real-time events
	Subscribe {
		/// Event types to subscribe to (empty = all events)
		event_types: Vec<String>,
		/// Optional filter for specific library/job/etc
		filter: Option<EventFilter>,
	},
	/// Follow several filters on this connection, in place of the ones it followed before
	SetSubscriptions {
		subscriptions: Vec<EventSubscription>,
	},
	/// Unsubscribe from events
	Unsubscribe,
	/// Subscribe to real-time log messages (separate from event bus)
	SubscribeLogs {
		/// Optional filter for specific job/library
		filter: Option<LogFilter>,
	},
	/// Unsubscribe from logs
	UnsubscribeLogs,
	Shutdown,
}

/// Filter criteria for event subscriptions
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EventFilter {
	/// Filter by library ID
	pub library_id: Option<uuid::Uuid>,
	/// Filter by job ID
	pub job_id: Option<String>,
	/// Filter by device ID
	pub device_id: Option<uuid::Uuid>,
	/// Filter by resource type (e.g., "file", "location")
	pub resource_type: Option<String>,
	/// Filter by path scope (only for resource events)
	pub path_scope: Option<crate::domain::WingPath>,
	/// Whether to include descendants (recursive) or only exact path matches (direct children)
	/// Default: false (exact match only for directory listings)
	pub include_descendants: Option<bool>,
}

impl EventFilter {
	fn matches(&self, event: &Event) -> bool {
		// It stands for events that were lost, and those could have matched.
		if matches!(event, Event::Refresh) {
			return true;
		}
		if self.resource_type.is_some() && self.resource_type.as_deref() != event.resource_type() {
			return false;
		}
		if let Some(path_scope) = &self.path_scope {
			if !event.affects_path(path_scope, self.include_descendants.unwrap_or(false)) {
				return false;
			}
		}
		match event {
			Event::JobProgress { job_id, .. }
			| Event::JobStarted { job_id, .. }
			| Event::JobCompleted { job_id, .. }
			| Event::JobFailed { job_id, .. }
			| Event::JobCancelled { job_id, .. } => {
				self.job_id.as_ref().is_none_or(|wanted| wanted == job_id)
			}
			Event::SearchResultsReady { library_id: id, .. }
			| Event::LibraryCreated { id, .. }
			| Event::LibraryOpened { id, .. }
			| Event::LibraryClosed { id, .. } => self.library_id.as_ref().is_none_or(|wanted| wanted == id),
			_ => true,
		}
	}
}

/// One of the filters that a connection follows
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EventSubscription {
	/// Chosen by the client, and sent back with each event that matches
	pub id: u64,
	/// Event types to subscribe to (empty = all events)
	pub event_types: Vec<String>,
	/// Optional filter for specific library/job/etc
	pub filter: Option<EventFilter>,
}

impl EventSubscription {
	/// Whether the subscriber gets this event, live or replayed from the buffer.
	pub fn matches(&self, event: &Event) -> bool {
		let name = event.variant_name();
		(self.event_types.is_empty() || self.event_types.iter().any(|wanted| wanted == name))
			&& self
				.filter
				.as_ref()
				.is_none_or(|filter| filter.matches(event))
	}
}

/// Filter criteria for log subscriptions
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LogFilter {
	/// Filter by library ID
	pub library_id: Option<uuid::Uuid>,
	/// Filter by job ID
	pub job_id: Option<String>,
	/// Filter by log level (e.g., "INFO", "WARN", "ERROR")
	pub level: Option<String>,
	/// Filter by target/component (e.g., "wing_core::ops")
	pub target: Option<String>,
}

/// Comprehensive daemon error types
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum DaemonError {
	// Connection and I/O errors
	ConnectionFailed(String),
	ReadError(String),
	WriteError(String),

	// Request processing errors
	RequestTooLarge(String),
	InvalidRequest(String),
	SerializationError(String),
	DeserializationError(String),

	// Handler and operation errors
	HandlerNotFound(String),
	OperationFailed(String),
	CoreUnavailable(String),

	// Validation errors
	ValidationError(String),
	SecurityError(String),

	// Internal errors
	InternalError(String),
}

impl std::fmt::Display for DaemonError {
	fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		match self {
			DaemonError::ConnectionFailed(msg) => write!(f, "Connection failed: {}", msg),
			DaemonError::ReadError(msg) => write!(f, "Read error: {}", msg),
			DaemonError::WriteError(msg) => write!(f, "Write error: {}", msg),
			DaemonError::RequestTooLarge(msg) => write!(f, "Request too large: {}", msg),
			DaemonError::InvalidRequest(msg) => write!(f, "Invalid request: {}", msg),
			DaemonError::SerializationError(msg) => write!(f, "Serialization error: {}", msg),
			DaemonError::DeserializationError(msg) => write!(f, "Deserialization error: {}", msg),
			DaemonError::HandlerNotFound(method) => write!(f, "Handler not found: {}", method),
			DaemonError::OperationFailed(msg) => write!(f, "Operation failed: {}", msg),
			DaemonError::CoreUnavailable(msg) => write!(f, "Core unavailable: {}", msg),
			DaemonError::ValidationError(msg) => write!(f, "Validation error: {}", msg),
			DaemonError::SecurityError(msg) => write!(f, "Security error: {}", msg),
			DaemonError::InternalError(msg) => write!(f, "Internal error: {}", msg),
		}
	}
}

impl std::error::Error for DaemonError {}

#[derive(Debug, Serialize, Deserialize)]
pub enum DaemonResponse {
	Pong,
	Ok(Vec<u8>),
	/// JSON response for external clients (converted from bincode)
	JsonOk(serde_json::Value),
	Error(DaemonError),
	/// Real-time event from the core event bus
	Event(Event),
	/// The same for a connection that follows several filters, with the ids of those that match
	SubscriptionEvent {
		subscriptions: Vec<u64>,
		event: Event,
	},
	/// Subscription acknowledgment
	Subscribed,
	/// Unsubscription acknowledgment
	Unsubscribed,
	/// Real-time log message from the log bus
	LogMessage(crate::infra::event::log_emitter::LogMessage),
	/// Log subscription acknowledgment
	LogsSubscribed,
	/// Log unsubscription acknowledgment
	LogsUnsubscribed,
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn daemon_errors_name_their_kind() {
		for (error, text) in [
			(
				DaemonError::ConnectionFailed("x".into()),
				"Connection failed: x",
			),
			(DaemonError::ReadError("x".into()), "Read error: x"),
			(DaemonError::WriteError("x".into()), "Write error: x"),
			(
				DaemonError::RequestTooLarge("x".into()),
				"Request too large: x",
			),
			(
				DaemonError::InvalidRequest("x".into()),
				"Invalid request: x",
			),
			(
				DaemonError::SerializationError("x".into()),
				"Serialization error: x",
			),
			(
				DaemonError::DeserializationError("x".into()),
				"Deserialization error: x",
			),
			(
				DaemonError::HandlerNotFound("x".into()),
				"Handler not found: x",
			),
			(
				DaemonError::OperationFailed("x".into()),
				"Operation failed: x",
			),
			(
				DaemonError::CoreUnavailable("x".into()),
				"Core unavailable: x",
			),
			(
				DaemonError::ValidationError("x".into()),
				"Validation error: x",
			),
			(DaemonError::SecurityError("x".into()), "Security error: x"),
			(DaemonError::InternalError("x".into()), "Internal error: x"),
		] {
			assert_eq!(error.to_string(), text);
		}
	}
}
