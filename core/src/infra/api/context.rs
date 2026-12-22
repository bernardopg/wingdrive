//! Request context and metadata types
//!
//! Provides additional context information for API requests
//! beyond just session data.

use serde::{Deserialize, Serialize};
use specta::Type;
use uuid::Uuid;

pub use super::session::RequestSource;

/// Request metadata for audit trails and tracking
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct RequestMetadata {
	/// Unique identifier for this request
	pub request_id: Uuid,

	/// When the request was initiated
	pub timestamp: crate::timestamp::Timestamp,

	/// Source application making the request
	pub source: RequestSource,

	/// Client IP address if network request
	pub client_ip: Option<String>,

	/// User agent string if applicable
	pub user_agent: Option<String>,

	/// Additional request headers or metadata
	pub metadata: std::collections::HashMap<String, String>,
}

impl RequestMetadata {
	/// Create metadata for a CLI request
	pub fn cli_request() -> Self {
		Self {
			request_id: Uuid::new_v4(),
			timestamp: crate::timestamp::Timestamp::now(),
			source: RequestSource::Cli,
			client_ip: None,
			user_agent: Some("WingDrive CLI".to_string()),
			metadata: std::collections::HashMap::new(),
		}
	}

	/// Create metadata for a Swift app request
	pub fn swift_request() -> Self {
		Self {
			request_id: Uuid::new_v4(),
			timestamp: crate::timestamp::Timestamp::now(),
			source: RequestSource::Swift,
			client_ip: None,
			user_agent: Some("WingDrive macOS".to_string()),
			metadata: std::collections::HashMap::new(),
		}
	}

	/// Create metadata for internal system operations
	pub fn internal_request() -> Self {
		Self {
			request_id: Uuid::new_v4(),
			timestamp: crate::timestamp::Timestamp::now(),
			source: RequestSource::Internal,
			client_ip: None,
			user_agent: None,
			metadata: std::collections::HashMap::new(),
		}
	}

	/// Add custom metadata to the request
	pub fn with_metadata<K: Into<String>, V: Into<String>>(mut self, key: K, value: V) -> Self {
		self.metadata.insert(key.into(), value.into());
		self
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn each_constructor_names_its_source_and_starts_without_metadata() {
		let cli = RequestMetadata::cli_request();
		let swift = RequestMetadata::swift_request();
		let internal = RequestMetadata::internal_request();
		assert!(matches!(cli.source, RequestSource::Cli));
		assert_eq!(cli.user_agent.as_deref(), Some("WingDrive CLI"));
		assert!(matches!(swift.source, RequestSource::Swift));
		assert_eq!(swift.user_agent.as_deref(), Some("WingDrive macOS"));
		assert!(matches!(internal.source, RequestSource::Internal));
		assert_eq!(internal.user_agent, None);
		for request in [&cli, &swift, &internal] {
			assert_eq!(request.client_ip, None);
			assert!(request.metadata.is_empty());
			assert!(request.timestamp <= crate::timestamp::Timestamp::now());
		}
		assert_ne!(cli.request_id, swift.request_id);
		assert_ne!(swift.request_id, internal.request_id);
	}

	#[test]
	fn metadata_is_added_replaced_and_kept_through_serialization() {
		let request = RequestMetadata::cli_request()
			.with_metadata("trace", "a")
			.with_metadata(String::from("client"), String::from("wing"))
			.with_metadata("trace", "b");
		assert_eq!(request.metadata.len(), 2);
		assert_eq!(request.metadata["trace"], "b");
		assert_eq!(request.metadata["client"], "wing");

		let value = serde_json::to_value(&request).unwrap();
		assert_eq!(value["source"], "Cli");
		assert_eq!(value["metadata"]["trace"], "b");
		let decoded: RequestMetadata = serde_json::from_value(value).unwrap();
		assert_eq!(decoded.request_id, request.request_id);
		assert_eq!(decoded.timestamp, request.timestamp);
		assert_eq!(decoded.metadata, request.metadata);
	}
}
