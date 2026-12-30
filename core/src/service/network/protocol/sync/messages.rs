//! Sync protocol messages (Leaderless Hybrid Model)
//!
//! Defines message types for peer-to-peer sync communication:
//! - State-based messages for device-owned data
//! - Log-based messages with HLC for shared resources
//!
//! Devices of one library can run different versions. A field that an older version does
//! not send is optional here, and an older version ignores the fields it does not know.

use crate::infra::sync::{
	DeletedRecord, LeftOut, LogCursor, LogPosition, SharedChangeEntry, StatePlace, HLC,
};
use crate::library::access::Action;

use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// Sync protocol messages for leaderless hybrid sync
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum SyncMessage {
	// === STATE-BASED MESSAGES (Device-Owned Data) ===
	/// Broadcast single state change (location, entry, volume)
	StateChange {
		library_id: Uuid,
		model_type: String,
		record_uuid: Uuid,
		device_id: Uuid, // Owner device
		data: serde_json::Value,
		timestamp: crate::timestamp::Timestamp,
	},

	/// Broadcast batch of state changes (efficiency)
	StateBatch {
		library_id: Uuid,
		model_type: String,
		device_id: Uuid,
		records: Vec<StateRecord>,
	},

	/// Request state from peer
	StateRequest {
		library_id: Uuid,
		model_types: Vec<String>, // e.g., ["location", "entry"]
		device_id: Option<Uuid>,  // Specific device or all
		since: Option<crate::timestamp::Timestamp>, // Incremental sync
		checkpoint: Option<String>, // For resumability
		batch_size: usize,
	},

	/// Response with state
	StateResponse {
		library_id: Uuid,
		model_type: String,
		device_id: Uuid,
		records: Vec<StateRecord>,
		/// Deleted records: every entry of a deleted folder, and a location alone for its tree
		#[serde(default)]
		deleted_uuids: Vec<Uuid>,
		/// The last record that was read, also on the last page. A device on 3.20 or older
		/// has none there. It also ends too early, when it cannot send a record of a page.
		checkpoint: Option<String>,
		has_more: bool,
		/// Records of this page that the device has and cannot send. Not sent before 3.21.
		#[serde(default, skip_serializing_if = "Vec::is_empty")]
		left_out: Vec<LeftOut>,
	},

	// === LOG-BASED MESSAGES (Shared Resources) ===
	/// Broadcast shared resource change (with HLC)
	SharedChange {
		library_id: Uuid,
		entry: SharedChangeEntry,
		/// Where the change is in the log of the sender. Not sent before 3.21.
		#[serde(default, skip_serializing_if = "Option::is_none")]
		position: Option<LogPosition>,
	},

	/// Broadcast batch of shared changes
	SharedChangeBatch {
		library_id: Uuid,
		entries: Vec<SharedChangeEntry>,
	},

	/// Request the shared changes this device has not received from the peer
	SharedChangeRequest {
		library_id: Uuid,
		/// What a peer that ignores `cursor` goes by. Without it the answer can have the
		/// full state at once, and both sides allow it to be larger.
		since_hlc: Option<HLC>,
		limit: usize,
		/// Where to go on in the log of the peer. Not sent before 3.21.
		#[serde(default, skip_serializing_if = "Option::is_none")]
		cursor: Option<LogCursor>,
	},

	/// Response with shared changes
	SharedChangeResponse {
		library_id: Uuid,
		entries: Vec<SharedChangeEntry>,
		/// What the log no longer has: rows by model. A part of them for a request with a
		/// cursor, and `state` says what is left.
		current_state: Option<serde_json::Value>,
		has_more: bool,
		/// Up to where the receiver has the log now. Not sent before 3.21.
		#[serde(default, skip_serializing_if = "Option::is_none")]
		position: Option<LogPosition>,
		/// Where the full state goes on. The next request names it with the position. Not
		/// sent before 3.21.
		#[serde(default, skip_serializing_if = "Option::is_none")]
		state: Option<StatePlace>,
		/// Belongs to `current_state`, which only shows what still exists. The rest of a
		/// long list comes with the next answers.
		#[serde(default, skip_serializing_if = "Vec::is_empty")]
		deleted: Vec<DeletedRecord>,
		/// Records of this part of the state that the device has and cannot send. Not sent
		/// before 3.21.
		#[serde(default, skip_serializing_if = "Vec::is_empty")]
		left_out: Vec<LeftOut>,
	},

	/// Acknowledge shared changes (for pruning) to a peer that knows no positions
	AckSharedChanges {
		library_id: Uuid,
		from_device: Uuid,
		up_to_hlc: HLC,
	},

	// === GENERAL ===
	/// Peer status heartbeat
	Heartbeat {
		library_id: Uuid,
		device_id: Uuid,
		timestamp: crate::timestamp::Timestamp,
		state_watermark: Option<crate::timestamp::Timestamp>, // Last state sync
		shared_watermark: Option<HLC>,                        // Last shared change
	},

	/// What 3.20 and older send when they connect. They never read the answer, so there is
	/// none. The sync loop catches up with every device that connects.
	WatermarkExchangeRequest {
		library_id: Uuid,
		device_id: Uuid, // Requesting device
		my_state_watermark: Option<crate::timestamp::Timestamp>,
		my_shared_watermark: Option<HLC>,
	},

	/// Request event log from peer
	EventLogRequest {
		library_id: Uuid,
		requesting_device: Uuid,
		since: Option<crate::timestamp::Timestamp>,
		event_types: Option<Vec<String>>,
		correlation_id: Option<Uuid>,
		limit: u32,
	},

	/// Response with event log
	EventLogResponse {
		library_id: Uuid,
		responding_device: Uuid,
		events: Vec<serde_json::Value>, // Serialized SyncEventLog
	},

	/// Error response
	Error { library_id: Uuid, message: String },
}

/// Single state record in batches
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StateRecord {
	pub uuid: Uuid,
	pub data: serde_json::Value,
	pub timestamp: crate::timestamp::Timestamp,
}

impl SyncMessage {
	/// Get the library ID this message pertains to
	pub fn library_id(&self) -> Uuid {
		match self {
			SyncMessage::StateChange { library_id, .. }
			| SyncMessage::StateBatch { library_id, .. }
			| SyncMessage::StateRequest { library_id, .. }
			| SyncMessage::StateResponse { library_id, .. }
			| SyncMessage::SharedChange { library_id, .. }
			| SyncMessage::SharedChangeBatch { library_id, .. }
			| SyncMessage::SharedChangeRequest { library_id, .. }
			| SyncMessage::SharedChangeResponse { library_id, .. }
			| SyncMessage::AckSharedChanges { library_id, .. }
			| SyncMessage::Heartbeat { library_id, .. }
			| SyncMessage::WatermarkExchangeRequest { library_id, .. }
			| SyncMessage::EventLogRequest { library_id, .. }
			| SyncMessage::EventLogResponse { library_id, .. }
			| SyncMessage::Error { library_id, .. } => *library_id,
		}
	}

	/// What the device that sent this message wants to do with the library.
	///
	/// Records count as a change also in an answer: a viewer cannot send changes,
	/// not even those of another device.
	pub fn action(&self) -> Action {
		match self {
			SyncMessage::StateChange { .. }
			| SyncMessage::StateBatch { .. }
			| SyncMessage::StateResponse { .. }
			| SyncMessage::SharedChange { .. }
			| SyncMessage::SharedChangeBatch { .. }
			| SyncMessage::SharedChangeResponse { .. } => Action::Change,
			SyncMessage::StateRequest { .. }
			| SyncMessage::SharedChangeRequest { .. }
			| SyncMessage::AckSharedChanges { .. }
			| SyncMessage::Heartbeat { .. }
			| SyncMessage::WatermarkExchangeRequest { .. }
			| SyncMessage::WatermarkExchangeResponse { .. }
			| SyncMessage::EventLogRequest { .. }
			| SyncMessage::EventLogResponse { .. }
			| SyncMessage::Error { .. } => Action::Read,
		}
	}

	/// What the receiver must be allowed to do before this device sends it. Its
	/// answer to a request for records is a change here.
	pub fn action_of_receiver(&self) -> Action {
		match self {
			SyncMessage::StateRequest { .. } | SyncMessage::SharedChangeRequest { .. } => {
				Action::Change
			}
			_ => Action::Read,
		}
	}

	/// Check if this is a request message (expects a response)
	pub fn is_request(&self) -> bool {
		matches!(
			self,
			SyncMessage::StateRequest { .. }
				| SyncMessage::SharedChangeRequest { .. }
				| SyncMessage::Heartbeat { .. }
		)
	}

	/// Check if this is a notification (no response expected)
	pub fn is_notification(&self) -> bool {
		matches!(
			self,
			SyncMessage::StateChange { .. }
				| SyncMessage::StateBatch { .. }
				| SyncMessage::SharedChange { .. }
				| SyncMessage::SharedChangeBatch { .. }
				| SyncMessage::AckSharedChanges { .. }
		)
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn test_sync_message_library_id() {
		let library_id = Uuid::new_v4();

		let msg = SyncMessage::StateChange {
			library_id,
			model_type: "location".to_string(),
			record_uuid: Uuid::new_v4(),
			device_id: Uuid::new_v4(),
			data: serde_json::json!({}),
			timestamp: crate::timestamp::Timestamp::now(),
		};

		assert_eq!(msg.library_id(), library_id);
	}

	#[test]
	fn test_sync_message_types() {
		let library_id = Uuid::new_v4();

		let request = SyncMessage::StateRequest {
			library_id,
			model_types: vec!["location".to_string()],
			device_id: None,
			since: None,
			checkpoint: None,
			batch_size: 1000,
		};
		assert!(request.is_request());
		assert!(!request.is_notification());

		let change = SyncMessage::StateChange {
			library_id,
			model_type: "location".to_string(),
			record_uuid: Uuid::new_v4(),
			device_id: Uuid::new_v4(),
			data: serde_json::json!({}),
			timestamp: crate::timestamp::Timestamp::now(),
		};
		assert!(!change.is_request());
		assert!(change.is_notification());
	}
}
