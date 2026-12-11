//! # Guest protocol: viewer and core
//!
//! The browser viewer dials the owner's core on [`crate::ALPN`], opens one bidirectional stream
//! and sends [`GuestRequest::Hello`]. The core answers with a challenge when the share has a
//! password, then `session_ok` or `session_denied`. After `session_ok` the viewer sends listing,
//! metadata and range requests on the same stream, one at a time, and the session ends with the
//! stream. Messages are tagged by `type`; a side that receives a `type` it does not know answers
//! `error` with `protocol_error` and keeps the session, so version 1 can grow new messages.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::registry::ShareKind;
use crate::token::ShareToken;

/// What the viewer sends.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum GuestRequest {
	/// Opens the session for one share.
	Hello { token: ShareToken },
	/// Answers a challenge: `mac` is base64 of HMAC-SHA256 keyed by the share key over the
	/// decoded nonce bytes (`password::password_proof`).
	Auth { nonce: String, mac: String },
	/// Lists one folder of the share.
	ListContents { path: String },
	/// Describes one item of the share.
	GetMetadata { path: String },
	/// Reads `length` bytes from `offset`, or up to the end of the file when `length` is null.
	ReadRange {
		path: String,
		offset: u64,
		#[serde(default)]
		length: Option<u64>,
	},
}

/// What the core sends.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum GuestResponse {
	/// The share has a password: prove it over this nonce (base64 of 48 bytes).
	Challenge {
		nonce: String,
	},
	SessionOk {
		session_id: String,
		scope: ShareScope,
	},
	SessionDenied {
		reason: DenyReason,
	},
	ListContentsOk {
		entries: Vec<ShareEntry>,
	},
	GetMetadataOk {
		kind: EntryKind,
		#[serde(default, skip_serializing_if = "Option::is_none")]
		size: Option<u64>,
		#[serde(default, skip_serializing_if = "Option::is_none")]
		mime: Option<String>,
		/// RFC 3339 time in UTC.
		#[serde(default, skip_serializing_if = "Option::is_none")]
		#[schemars(extend("format" = "date-time"))]
		modified_at: Option<String>,
		#[serde(default)]
		thumb_available: bool,
	},
	/// Header of a bounded range: `bytes` raw bytes follow on the stream.
	ReadRangeOk {
		bytes: u64,
		eof: bool,
	},
	/// Header of one chunk of an open-ended range: `bytes` raw bytes follow on the stream.
	ReadRangeChunk {
		bytes: u64,
		eof: bool,
	},
	Error {
		code: GuestErrorCode,
		message: String,
	},
}

/// What the session may see.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ShareScope {
	pub kind: ShareKind,
	/// Always `/`: the viewer never learns where the share lives on the owner's disk.
	pub root: String,
}

/// Why the core refused a session.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum DenyReason {
	Expired,
	Revoked,
	BadToken,
	BadPassword,
	/// More than five failed handshakes for this token in the last minute.
	RateLimited,
}

/// Why a request inside a session failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum GuestErrorCode {
	/// The path left the share or did not parse; the core closes the session after sending it.
	ScopeViolation,
	NotFound,
	/// The message type or its fields were not understood; the session stays open.
	ProtocolError,
	Internal,
}

/// One item of a folder listing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ShareEntry {
	pub name: String,
	pub kind: EntryKind,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub size: Option<u64>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub mime: Option<String>,
	#[serde(default)]
	pub thumb_available: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum EntryKind {
	File,
	Folder,
}

#[cfg(test)]
mod tests {
	use serde_json::json;

	use super::*;

	#[test]
	fn messages_use_the_documented_json() {
		let request: GuestRequest = serde_json::from_value(json!({
			"type": "read_range", "path": "/a.jpg", "offset": 0, "length": null
		}))
		.unwrap();
		assert_eq!(
			request,
			GuestRequest::ReadRange {
				path: "/a.jpg".into(),
				offset: 0,
				length: None
			}
		);
		let denied = GuestResponse::SessionDenied {
			reason: DenyReason::BadPassword,
		};
		assert_eq!(
			serde_json::to_value(&denied).unwrap(),
			json!({"type": "session_denied", "reason": "bad_password"})
		);
	}

	#[test]
	fn unknown_fields_are_ignored_for_forward_compatibility() {
		let request: GuestRequest = serde_json::from_value(json!({
			"type": "list_contents", "path": "/", "sort": "name"
		}))
		.unwrap();
		assert_eq!(request, GuestRequest::ListContents { path: "/".into() });
	}

	#[test]
	fn unknown_types_fail_to_parse_so_the_core_can_answer_protocol_error() {
		let result = serde_json::from_value::<GuestRequest>(json!({"type": "delete", "path": "/"}));
		assert!(result.is_err());
	}
}
