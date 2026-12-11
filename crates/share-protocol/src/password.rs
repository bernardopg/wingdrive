//! # Share passwords
//!
//! The password never leaves the visitor's browser and never reaches wingdrive.app. Both sides
//! derive the same 32-byte share key with Argon2id, salted with the first 16 bytes of
//! SHA-256 of the token text; the core stores only that key. To open a session the core sends a
//! challenge nonce and the visitor answers with HMAC-SHA256 of the nonce keyed by the share key.
//!
//! Salting with the token saves a round trip to fetch a salt and still gives every share its own
//! salt, because the token carries 128 random bits. The stored key is a bearer secret for that
//! share, like any password verifier, but it does not reveal the password.
//!
//! Nonces carry their own proof of origin, so the core keeps no table of issued nonces and a
//! restart does not break a handshake in flight: `random(16) || unix_seconds_be(8) ||
//! HMAC-SHA256(server_secret, random || seconds)[..24]`, valid for [`NONCE_MAX_AGE_SECS`].

use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use hmac::{Hmac, KeyInit, Mac};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use thiserror::Error;

use crate::token::ShareToken;

/// Length of the derived share key.
pub const KEY_LEN: usize = 32;
/// Length of a challenge nonce.
pub const NONCE_LEN: usize = 48;
/// A nonce older than this is refused.
pub const NONCE_MAX_AGE_SECS: u64 = 300;
/// A nonce dated this far in the future is still accepted, for clocks stepped back by NTP.
pub const NONCE_CLOCK_SKEW_SECS: u64 = 60;

type HmacSha256 = Hmac<Sha256>;

/// Argon2id cost, stored with each share so new defaults do not break old shares.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct KdfParams {
	pub algorithm: KdfAlgorithm,
	pub memory_kib: u32,
	pub iterations: u32,
	pub parallelism: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum KdfAlgorithm {
	Argon2id,
}

impl Default for KdfParams {
	/// The OWASP Password Storage Cheat Sheet's first Argon2id option: 19 MiB, 2 passes, 1 lane.
	/// A browser computes it in well under a second.
	fn default() -> Self {
		Self {
			algorithm: KdfAlgorithm::Argon2id,
			memory_kib: 19_456,
			iterations: 2,
			parallelism: 1,
		}
	}
}

/// Why a password step failed.
#[derive(Debug, Error, PartialEq, Eq)]
pub enum PasswordError {
	#[error("Argon2 rejected the parameters: {0}")]
	Kdf(String),
	#[error("the challenge nonce is not {NONCE_LEN} bytes of base64")]
	MalformedNonce,
	#[error("the challenge nonce was not issued by this device")]
	ForgedNonce,
	#[error("the challenge nonce expired")]
	ExpiredNonce,
	#[error("the system random source failed")]
	Random,
}

/// The Argon2id salt of a share: the first 16 bytes of SHA-256 of the token's text.
pub fn kdf_salt(token: &ShareToken) -> [u8; 16] {
	let digest = Sha256::digest(token.to_string().as_bytes());
	let mut salt = [0u8; 16];
	salt.copy_from_slice(&digest[..16]);
	salt
}

/// Derives the share key from a password. The core stores the result; the viewer recomputes it.
pub fn derive_share_key(
	password: &str,
	token: &ShareToken,
	params: &KdfParams,
) -> Result<[u8; KEY_LEN], PasswordError> {
	let argon_params = argon2::Params::new(
		params.memory_kib,
		params.iterations,
		params.parallelism,
		Some(KEY_LEN),
	)
	.map_err(|error| PasswordError::Kdf(error.to_string()))?;
	let argon = argon2::Argon2::new(
		argon2::Algorithm::Argon2id,
		argon2::Version::V0x13,
		argon_params,
	);
	let mut key = [0u8; KEY_LEN];
	argon
		.hash_password_into(password.as_bytes(), &kdf_salt(token), &mut key)
		.map_err(|error| PasswordError::Kdf(error.to_string()))?;
	Ok(key)
}

/// A challenge nonce issued by the core.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct ChallengeNonce([u8; NONCE_LEN]);

impl ChallengeNonce {
	/// Issues a nonce with fresh random bytes.
	pub fn issue(server_secret: &[u8], now_unix: u64) -> Result<Self, PasswordError> {
		let mut random = [0u8; 16];
		getrandom::fill(&mut random).map_err(|_| PasswordError::Random)?;
		Ok(Self::issue_with(random, server_secret, now_unix))
	}

	/// Issues a nonce from given random bytes, for test vectors.
	pub fn issue_with(random: [u8; 16], server_secret: &[u8], now_unix: u64) -> Self {
		let mut bytes = [0u8; NONCE_LEN];
		bytes[..16].copy_from_slice(&random);
		bytes[16..24].copy_from_slice(&now_unix.to_be_bytes());
		let tag = nonce_tag(server_secret, &bytes[..24]);
		bytes[24..].copy_from_slice(&tag[..24]);
		Self(bytes)
	}

	/// Checks that this device issued the nonce and that it is still fresh.
	pub fn verify(&self, server_secret: &[u8], now_unix: u64) -> Result<(), PasswordError> {
		let mut mac =
			HmacSha256::new_from_slice(server_secret).map_err(|_| PasswordError::ForgedNonce)?;
		mac.update(&self.0[..24]);
		mac.verify_truncated_left(&self.0[24..])
			.map_err(|_| PasswordError::ForgedNonce)?;
		let issued = u64::from_be_bytes(self.0[16..24].try_into().expect("8 bytes"));
		if issued > now_unix.saturating_add(NONCE_CLOCK_SKEW_SECS)
			|| now_unix.saturating_sub(issued) > NONCE_MAX_AGE_SECS
		{
			return Err(PasswordError::ExpiredNonce);
		}
		Ok(())
	}

	pub fn to_base64(&self) -> String {
		STANDARD.encode(self.0)
	}

	pub fn from_base64(text: &str) -> Result<Self, PasswordError> {
		let bytes = STANDARD
			.decode(text)
			.map_err(|_| PasswordError::MalformedNonce)?;
		let bytes: [u8; NONCE_LEN] = bytes
			.try_into()
			.map_err(|_| PasswordError::MalformedNonce)?;
		Ok(Self(bytes))
	}

	pub fn as_bytes(&self) -> &[u8; NONCE_LEN] {
		&self.0
	}
}

impl std::fmt::Debug for ChallengeNonce {
	fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		write!(f, "ChallengeNonce({})", self.to_base64())
	}
}

fn nonce_tag(server_secret: &[u8], data: &[u8]) -> [u8; 32] {
	// HMAC accepts keys of any length, so this cannot fail.
	let mut mac = HmacSha256::new_from_slice(server_secret).expect("HMAC takes any key length");
	mac.update(data);
	mac.finalize().into_bytes().into()
}

/// The visitor's answer to a challenge: HMAC-SHA256 of the nonce bytes keyed by the share key.
pub fn password_proof(share_key: &[u8; KEY_LEN], nonce: &ChallengeNonce) -> [u8; 32] {
	nonce_tag(share_key, nonce.as_bytes())
}

/// Checks a visitor's proof in constant time. The caller verifies the nonce first.
pub fn verify_password_proof(
	share_key: &[u8; KEY_LEN],
	nonce: &ChallengeNonce,
	proof: &[u8],
) -> bool {
	let mut mac = HmacSha256::new_from_slice(share_key).expect("HMAC takes any key length");
	mac.update(nonce.as_bytes());
	mac.verify_slice(proof).is_ok()
}

#[cfg(test)]
mod tests {
	use super::*;

	const SECRET: &[u8] = b"server secret of the owner device";

	fn cheap() -> KdfParams {
		KdfParams {
			memory_kib: 64,
			iterations: 1,
			..KdfParams::default()
		}
	}

	#[test]
	fn the_right_password_proves_and_a_wrong_one_does_not() {
		let token = ShareToken::from_bytes([7; 16]);
		let stored = derive_share_key("correct horse", &token, &cheap()).unwrap();
		let nonce = ChallengeNonce::issue(SECRET, 1_000).unwrap();
		nonce.verify(SECRET, 1_010).unwrap();

		let good = derive_share_key("correct horse", &token, &cheap()).unwrap();
		assert!(verify_password_proof(
			&stored,
			&nonce,
			&password_proof(&good, &nonce)
		));

		let bad = derive_share_key("correct horsf", &token, &cheap()).unwrap();
		assert!(!verify_password_proof(
			&stored,
			&nonce,
			&password_proof(&bad, &nonce)
		));
	}

	#[test]
	fn the_same_password_gives_another_key_on_another_share() {
		let a = derive_share_key("pw", &ShareToken::from_bytes([1; 16]), &cheap()).unwrap();
		let b = derive_share_key("pw", &ShareToken::from_bytes([2; 16]), &cheap()).unwrap();
		assert_ne!(a, b);
	}

	#[test]
	fn nonces_expire_and_cannot_be_forged() {
		let nonce = ChallengeNonce::issue_with([9; 16], SECRET, 10_000);
		assert_eq!(nonce.verify(SECRET, 10_000 + NONCE_MAX_AGE_SECS), Ok(()));
		assert_eq!(
			nonce.verify(SECRET, 10_001 + NONCE_MAX_AGE_SECS),
			Err(PasswordError::ExpiredNonce)
		);
		assert_eq!(
			nonce.verify(SECRET, 10_000 - NONCE_CLOCK_SKEW_SECS - 1),
			Err(PasswordError::ExpiredNonce)
		);
		assert_eq!(
			nonce.verify(b"other device", 10_000),
			Err(PasswordError::ForgedNonce)
		);

		let mut tampered = *nonce.as_bytes();
		tampered[17] ^= 1;
		let tampered = ChallengeNonce(tampered);
		assert_eq!(
			tampered.verify(SECRET, 10_000),
			Err(PasswordError::ForgedNonce)
		);
	}

	#[test]
	fn nonces_survive_base64() {
		let nonce = ChallengeNonce::issue(SECRET, 5).unwrap();
		let text = nonce.to_base64();
		assert_eq!(text.len(), 64);
		assert_eq!(ChallengeNonce::from_base64(&text).unwrap(), nonce);
		assert_eq!(
			ChallengeNonce::from_base64("AAAA"),
			Err(PasswordError::MalformedNonce)
		);
	}
}
