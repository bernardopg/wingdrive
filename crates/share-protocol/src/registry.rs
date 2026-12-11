//! # Registry protocol: core and wingdrive.app
//!
//! The registry maps a token to the dial information of the device that serves it. It never sees
//! file names below the share root, file bytes or passwords. Every call except the public resolver
//! is signed with the device's Ed25519 key over [`signing_payload`], so the registry can tie a
//! token to the key that published it and refuse another key's update with `token_conflict`.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::token::ShareToken;

/// Header with the base64 Ed25519 public key of the calling device.
pub const HEADER_DEVICE: &str = "X-Wing-Device";
/// Header with base64 of 16 random bytes, unique per request.
pub const HEADER_NONCE: &str = "X-Wing-Nonce";
/// Header with the base64 Ed25519 signature over [`signing_payload`].
pub const HEADER_SIGNATURE: &str = "X-Wing-Signature";
/// How long the registry remembers nonces; older requests are refused as replays.
pub const NONCE_WINDOW_SECS: u64 = 300;
/// Heartbeat interval the registry asks for unless it says otherwise.
pub const DEFAULT_HEARTBEAT_SECS: u32 = 600;

/// Bytes the device signs for one registry call.
///
/// `METHOD path\nnonce\nsha256(body)` with the method in uppercase, the path with its query
/// string exactly as sent, the nonce header value, and the body digest as lowercase hex (the
/// digest of zero bytes for a bodyless `DELETE`). Signing the digest instead of the body keeps the
/// payload small and avoids canonicalizing JSON: the registry hashes the bytes it received.
pub fn signing_payload(method: &str, path: &str, nonce: &str, body: &[u8]) -> String {
	let digest = Sha256::digest(body);
	let hex: String = digest.iter().map(|byte| format!("{byte:02x}")).collect();
	format!(
		"{} {}\n{}\n{}",
		method.to_ascii_uppercase(),
		path,
		nonce,
		hex
	)
}

/// What a share points at, shown to visitors.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ShareKind {
	Wing,
	File,
	Folder,
	Selection,
}

/// What the owner chose to make public about a share. The owner's name, email and account are
/// never part of it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct PublicMetadata {
	/// Title the visitor sees; defaults to the name of the shared item.
	pub name: String,
	/// Items at the top level of the share.
	pub item_count: u64,
	pub kind: ShareKind,
	/// Cover picture on wingdrive.app's CDN, only when the owner opted in.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub cover_thumb_url: Option<String>,
}

/// `POST /api/shares`: publishes or updates a share. Idempotent on `token`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct PublishShareRequest {
	pub token: ShareToken,
	/// Iroh endpoint id of the serving device, as Iroh prints it.
	pub node_id: String,
	/// Home relay of the serving device. Required: a browser reaches Iroh only through a relay.
	pub relay_url: String,
	pub public_metadata: PublicMetadata,
	pub password_required: bool,
	/// RFC 3339 time in UTC after which the registry answers `410 Gone`.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	#[schemars(extend("format" = "date-time"))]
	pub expires_at: Option<String>,
}

/// `201` answer to [`PublishShareRequest`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct PublishShareResponse {
	pub token: ShareToken,
	/// Public link, `https://wingdrive.app/s/<token>`.
	pub resolves_at: String,
}

/// `POST /api/shares/{token}/heartbeat`: the device is online at this address.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct HeartbeatRequest {
	pub node_id: String,
	pub relay_url: String,
}

/// `200` answer to [`HeartbeatRequest`]. A `404` means the registry lost the share and the core
/// publishes it again.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct HeartbeatResponse {
	/// Seconds until the next heartbeat.
	pub next_heartbeat_in: u32,
}

/// Inlined by `GET /s/{token}` in `<script id="wing-share-bootstrap" type="application/json">`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ShareBootstrap {
	pub token: ShareToken,
	pub node_id: String,
	pub relay_url: String,
	pub public_metadata: PublicMetadata,
	pub password_required: bool,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	#[schemars(extend("format" = "date-time"))]
	pub expires_at: Option<String>,
	/// RFC 3339 time of the last heartbeat, so the viewer can say how long the owner has been away.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	#[schemars(extend("format" = "date-time"))]
	pub last_seen_at: Option<String>,
}

/// `GET /api/shares`: the calling device's published shares.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct OwnerSharesResponse {
	pub shares: Vec<OwnerShareStatus>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct OwnerShareStatus {
	pub token: ShareToken,
	#[schemars(extend("format" = "date-time"))]
	pub first_published_at: String,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	#[schemars(extend("format" = "date-time"))]
	pub last_resolved_at: Option<String>,
	/// Resolutions in the last 24 hours, when the registry keeps that count.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub resolve_count_24h: Option<u64>,
}

/// Body of every `4xx` and `5xx` registry answer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct RegistryError {
	pub code: RegistryErrorCode,
	pub message: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum RegistryErrorCode {
	/// `400`: the body does not match this schema.
	InvalidRequest,
	/// `401`: missing headers or a signature that does not verify.
	BadSignature,
	/// `401`: the nonce was already used or is outside the window.
	ReplayedNonce,
	/// `404`: no share with this token.
	NotFound,
	/// `409`: the token belongs to another device key.
	TokenConflict,
	/// `410`: the share was revoked or expired.
	Gone,
	/// `429`: too many calls from this device.
	RateLimited,
	/// `5xx`.
	Internal,
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn the_payload_signs_method_path_nonce_and_body_digest() {
		let payload = signing_payload("delete", "/api/shares/abc", "bm9uY2U=", b"");
		assert_eq!(
			payload,
			"DELETE /api/shares/abc\nbm9uY2U=\n\
			 e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
		);
	}

	#[test]
	fn optional_fields_are_left_out_when_empty() {
		let metadata = PublicMetadata {
			name: "Iceland".into(),
			item_count: 3,
			kind: ShareKind::Folder,
			cover_thumb_url: None,
		};
		assert_eq!(
			serde_json::to_string(&metadata).unwrap(),
			r#"{"name":"Iceland","item_count":3,"kind":"folder"}"#
		);
	}
}
