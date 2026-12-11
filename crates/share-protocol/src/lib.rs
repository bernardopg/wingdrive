//! # Public share wire contracts
//!
//! `wing-share-protocol` holds every message that crosses a process boundary when a WingDrive user
//! publishes a public share: the HTTPS calls between the core and the wingdrive.app registry, the
//! bootstrap blob the registry hands to the browser viewer, and the frames the viewer and the core
//! exchange over Iroh QUIC on [`ALPN`]. The design and the sequence diagrams live in
//! `docs/design/shares.md`.
//!
//! The types are the contract. wingdrive.app is a separate code base, so the crate also exports a
//! JSON Schema of every message ([`schema::contract_schema`]) and the repository checks it in as
//! `docs/design/shares.schema.json`, next to `docs/design/shares-test-vectors.json` with known
//! answers for tokens, key derivation, challenge nonces, password proofs and request signatures.
//! Tests in this crate fail when either file drifts from the code, so both sides build against the
//! same bytes.
//!
//! ## Example
//! ```rust
//! use wing_share_protocol::{guest::GuestRequest, framing, token::ShareToken};
//!
//! let token = ShareToken::generate().expect("system random source");
//! let hello = GuestRequest::Hello { token };
//! let frame = framing::encode_frame(&hello).unwrap();
//! let body: GuestRequest = framing::decode_frame(&frame[4..]).unwrap();
//! assert_eq!(body, hello);
//! assert_eq!(token.url("https://wingdrive.app"), format!("https://wingdrive.app/s/{token}"));
//! ```

pub mod framing;
pub mod guest;
pub mod password;
pub mod path;
pub mod registry;
pub mod schema;
pub mod token;

/// ALPN of the guest protocol between a browser viewer and the owner's core.
///
/// It follows the `wingdrive/<protocol>/<version>` names the other core protocols use. A breaking
/// change gets `wingdrive/share/2`; new optional fields and message types stay on version 1.
pub const ALPN: &[u8] = b"wingdrive/share/1";

/// Public origin of the registry and the viewer.
pub const SHARE_ORIGIN: &str = "https://wingdrive.app";
