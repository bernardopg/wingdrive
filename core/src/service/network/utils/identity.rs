//! Network identity management - node ID and key generation

use crate::service::network::{NetworkingError, Result};
use iroh::{EndpointId, SecretKey};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// Network identity containing keypair and node ID
#[derive(Clone)]
pub struct NetworkIdentity {
	secret_key: SecretKey,
	node_id: EndpointId,
	// Keep Ed25519 keypair for backward compatibility
	ed25519_seed: [u8; 32],
}

impl NetworkIdentity {
	/// Create a new random network identity
	pub async fn new() -> Result<Self> {
		// Generate random bytes for the secret key
		use rand::Rng;
		let mut ed25519_seed = [0u8; 32];
		rand::rng().fill_bytes(&mut ed25519_seed);

		// Create Iroh secret key from random bytes
		let secret_key = SecretKey::from_bytes(&ed25519_seed);
		let node_id = secret_key.public();

		Ok(Self {
			secret_key,
			node_id,
			ed25519_seed,
		})
	}

	/// Create a deterministic network identity from device key
	pub async fn from_device_key(device_key: &[u8; 32]) -> Result<Self> {
		// Derive Ed25519 seed from master key using HKDF
		use hkdf::Hkdf;
		use sha2::Sha256;

		let hk = Hkdf::<Sha256>::new(None, device_key);
		let mut ed25519_seed = [0u8; 32];
		hk.expand(b"wingdrive-network-identity", &mut ed25519_seed)
			.map_err(|e| {
				NetworkingError::Protocol(format!("Failed to derive network key: {}", e))
			})?;

		// Create Iroh secret key from the same seed
		let secret_key = SecretKey::from_bytes(&ed25519_seed);
		let node_id = secret_key.public();

		Ok(Self {
			secret_key,
			node_id,
			ed25519_seed,
		})
	}

	/// Convert to Iroh SecretKey
	pub fn to_iroh_secret_key(&self) -> Result<SecretKey> {
		Ok(self.secret_key.clone())
	}

	/// Get the node ID
	pub fn node_id(&self) -> EndpointId {
		self.node_id
	}

	/// Get the public key bytes (for backward compatibility)
	pub fn public_key_bytes(&self) -> Vec<u8> {
		self.node_id.as_bytes().to_vec()
	}

	/// Get the keypair bytes (for backward compatibility)
	pub fn keypair_bytes(&self) -> &[u8; 32] {
		&self.ed25519_seed
	}

	/// Sign data with this identity
	pub fn sign(&self, data: &[u8]) -> Result<Vec<u8>> {
		// Use Ed25519 signing for backward compatibility
		use ed25519_dalek::{Signer, SigningKey};

		let signing_key = SigningKey::from_bytes(&self.ed25519_seed);
		let signature = signing_key.sign(data);
		Ok(signature.to_bytes().to_vec())
	}

	/// Verify signature with this identity's public key
	pub fn verify(&self, data: &[u8], signature: &[u8]) -> bool {
		// Use Ed25519 verification for backward compatibility
		use ed25519_dalek::{Signature, SigningKey, Verifier, VerifyingKey};

		let signing_key = SigningKey::from_bytes(&self.ed25519_seed);
		let verifying_key = signing_key.verifying_key();

		if let Ok(sig) = Signature::from_slice(signature) {
			verifying_key.verify(data, &sig).is_ok()
		} else {
			false
		}
	}

	/// Get a deterministic device ID from the network identity
	pub fn device_id(&self) -> Uuid {
		// Create a deterministic UUID from the node ID
		let node_id_bytes = self.node_id.as_bytes();

		// Use the first 16 bytes of the node ID hash to create a UUID
		let mut uuid_bytes = [0u8; 16];
		let hash = blake3::hash(node_id_bytes);
		uuid_bytes.copy_from_slice(&hash.as_bytes()[..16]);

		Uuid::from_bytes(uuid_bytes)
	}

	/// Get network fingerprint for device identification
	pub fn network_fingerprint(&self) -> NetworkFingerprint {
		let public_key_bytes = self.public_key_bytes();
		let public_key_hash = blake3::hash(&public_key_bytes);

		NetworkFingerprint {
			node_id: self.node_id.to_string(),
			public_key_hash: hex::encode(&public_key_hash.as_bytes()[..16]),
		}
	}
}

impl std::fmt::Debug for NetworkIdentity {
	fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		f.debug_struct("NetworkIdentity")
			.field("node_id", &self.node_id)
			.finish()
	}
}

/// Serializable network fingerprint for device identification
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Hash)]
pub struct NetworkFingerprint {
	pub node_id: String,
	pub public_key_hash: String,
}

impl std::fmt::Display for NetworkFingerprint {
	fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		write!(f, "{}:{}", &self.node_id[..8], &self.public_key_hash[..8])
	}
}

impl NetworkFingerprint {
	/// Create fingerprint from network identity
	///
	/// Same value as [`NetworkIdentity::network_fingerprint`], which devices
	/// exchange while pairing, so a received fingerprint verifies.
	pub fn from_identity(identity: &NetworkIdentity) -> Self {
		identity.network_fingerprint()
	}

	/// Whether the node ID is one, and the hash belongs to it. A hash that is
	/// none, as old versions wrote, says nothing.
	pub fn is_consistent(&self) -> bool {
		let Ok(node_id) = self.node_id.parse::<EndpointId>() else {
			return false;
		};
		let is_hash = self.public_key_hash.len() == 32
			&& self.public_key_hash.bytes().all(|b| b.is_ascii_hexdigit());
		!is_hash
			|| self.public_key_hash
				== hex::encode(&blake3::hash(node_id.as_bytes()).as_bytes()[..16])
	}

	/// Verify that this fingerprint matches the given identity
	pub fn verify(&self, identity: &NetworkIdentity) -> bool {
		let expected = Self::from_identity(identity);
		*self == expected
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[tokio::test]
	async fn a_device_key_always_yields_the_same_identity() {
		let key = [3u8; 32];
		let first = NetworkIdentity::from_device_key(&key).await.unwrap();
		let second = NetworkIdentity::from_device_key(&key).await.unwrap();
		let other = NetworkIdentity::from_device_key(&[4u8; 32]).await.unwrap();

		assert_eq!(first.node_id(), second.node_id());
		assert_eq!(first.device_id(), second.device_id());
		assert_eq!(first.keypair_bytes(), second.keypair_bytes());
		assert_ne!(first.node_id(), other.node_id());
		assert_ne!(first.device_id(), other.device_id());
		assert_eq!(
			first.to_iroh_secret_key().unwrap().public(),
			first.node_id()
		);
		assert_eq!(
			first.public_key_bytes(),
			first.node_id().as_bytes().to_vec()
		);
		assert!(format!("{first:?}").contains("node_id"));
	}

	#[tokio::test]
	async fn a_fingerprint_that_mixes_two_identities_is_noticed() {
		let one = NetworkIdentity::from_device_key(&[3u8; 32]).await.unwrap();
		let other = NetworkIdentity::from_device_key(&[4u8; 32]).await.unwrap();
		let mut fingerprint = one.network_fingerprint();
		assert!(fingerprint.is_consistent());

		fingerprint.public_key_hash = other.network_fingerprint().public_key_hash;
		assert!(!fingerprint.is_consistent());
		fingerprint.public_key_hash = "placeholder".to_string();
		assert!(fingerprint.is_consistent(), "old versions wrote no hash");
		fingerprint.node_id = "placeholder".to_string();
		assert!(!fingerprint.is_consistent());
	}

	#[tokio::test]
	async fn signatures_verify_only_for_the_signed_data_and_key() {
		let identity = NetworkIdentity::new().await.unwrap();
		let other = NetworkIdentity::new().await.unwrap();
		assert_ne!(identity.node_id(), other.node_id());

		let signature = identity.sign(b"pair with me").unwrap();
		assert_eq!(signature.len(), 64);
		assert!(identity.verify(b"pair with me", &signature));
		assert!(!identity.verify(b"pair with you", &signature));
		assert!(!other.verify(b"pair with me", &signature));
		assert!(!identity.verify(b"pair with me", &signature[..10]));
	}

	#[tokio::test]
	async fn a_fingerprint_verifies_against_the_identity_that_made_it() {
		let identity = NetworkIdentity::new().await.unwrap();
		let other = NetworkIdentity::new().await.unwrap();

		let fingerprint = identity.network_fingerprint();
		assert_eq!(fingerprint.node_id, identity.node_id().to_string());
		assert_eq!(fingerprint, NetworkFingerprint::from_identity(&identity));
		assert!(fingerprint.verify(&identity));
		assert!(!fingerprint.verify(&other));

		let shown = fingerprint.to_string();
		assert_eq!(
			shown,
			format!(
				"{}:{}",
				&fingerprint.node_id[..8],
				&fingerprint.public_key_hash[..8]
			)
		);
	}
}
