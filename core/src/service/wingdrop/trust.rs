//! # Wingdrop trust
//!
//! Which paired devices may skip the accept prompt on this device.
//!
//! Every device starts manual. A local client opts one in, and the grant is
//! stored encrypted with the device key, next to the pairings; it is never
//! synced and no peer message can create it. A grant names the pairing it was
//! given to, by a digest of that pairing's secret and node, so a grant left
//! behind by an unpairing that failed halfway, or by a device that paired
//! again under the same ID, covers nothing.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};
use tokio::sync::{RwLock, RwLockReadGuard};
use uuid::Uuid;

use crate::crypto::key_manager::{KeyManager, KeyManagerError};
use crate::service::network::device::PairedPeer;
use crate::timestamp::Timestamp;

const TRUST_KEY: &str = "wingdrop_trusted_devices";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Grant {
	pairing_id: String,
	since: Timestamp,
}

/// The stored grants, by device.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Grants(HashMap<Uuid, Grant>);

impl Grants {
	/// When `peer` was trusted, unless its pairing is not the one trusted.
	pub fn since(&self, peer: &PairedPeer) -> Option<Timestamp> {
		self.0
			.get(&peer.device_id)
			.filter(|grant| grant.pairing_id == peer.pairing_id)
			.map(|grant| grant.since)
	}
}

/// Loads, checks and changes the grants of this device.
#[derive(Debug, Default)]
pub struct WingdropTrust {
	/// `None` until the first successful read of the store
	grants: RwLock<Option<Grants>>,
}

impl WingdropTrust {
	/// Reads the grants. Keep the guard while acting on them: a revocation
	/// waits for it, so nothing is accepted after the revocation returns.
	pub async fn read(
		&self,
		keys: &KeyManager,
	) -> Result<RwLockReadGuard<'_, Grants>, KeyManagerError> {
		loop {
			let guard = self.grants.read().await;
			if let Ok(grants) = RwLockReadGuard::try_map(guard, Option::as_ref) {
				return Ok(grants);
			}
			let mut slot = self.grants.write().await;
			if slot.is_none() {
				*slot = Some(load(keys).await?);
			}
		}
	}

	/// Trusts `peer`, or makes it manual again. Returns the time of the grant
	/// in force afterwards.
	///
	/// A revocation takes effect in memory before it is stored, so a storage
	/// failure is reported but never leaves the peer trusted in this process.
	pub async fn set(
		&self,
		keys: &KeyManager,
		peer: &PairedPeer,
		trusted: bool,
	) -> Result<Option<Timestamp>, KeyManagerError> {
		if !trusted {
			self.forget(keys, peer.device_id).await?;
			return Ok(None);
		}
		let mut slot = self.grants.write().await;
		let current = match slot.as_ref() {
			Some(grants) => grants.clone(),
			None => load(keys).await?,
		};
		if let Some(since) = current.since(peer) {
			*slot = Some(current);
			return Ok(Some(since));
		}
		let since = Timestamp::now();
		let mut updated = current;
		updated.0.insert(
			peer.device_id,
			Grant {
				pairing_id: peer.pairing_id.clone(),
				since,
			},
		);
		store(keys, &updated).await?;
		*slot = Some(updated);
		Ok(Some(since))
	}

	/// Drops the grant of a device, paired or not. Returns whether it had one.
	pub async fn forget(
		&self,
		keys: &KeyManager,
		device_id: Uuid,
	) -> Result<bool, KeyManagerError> {
		let mut slot = self.grants.write().await;
		if slot.is_none() {
			*slot = Some(load(keys).await?);
		}
		let grants = slot.get_or_insert_with(Grants::default);
		let had_grant = grants.0.remove(&device_id).is_some();
		// Stored even when memory had none: an earlier revocation may have
		// failed to reach the disk.
		store(keys, grants).await?;
		Ok(had_grant)
	}
}

async fn load(keys: &KeyManager) -> Result<Grants, KeyManagerError> {
	match keys.get_secret(TRUST_KEY).await {
		Ok(bytes) => Ok(serde_json::from_slice(&bytes).unwrap_or_else(|error| {
			tracing::error!(%error, "Unreadable Wingdrop trust list; every device is manual again");
			Grants::default()
		})),
		Err(KeyManagerError::KeyNotFound(_)) => Ok(Grants::default()),
		Err(error) => Err(error),
	}
}

async fn store(keys: &KeyManager, grants: &Grants) -> Result<(), KeyManagerError> {
	if grants.0.is_empty() {
		return keys.delete_secret(TRUST_KEY).await;
	}
	let bytes = serde_json::to_vec(grants).unwrap_or_default();
	keys.set_secret(TRUST_KEY, &bytes).await
}

#[cfg(test)]
mod tests {
	use super::*;

	fn keys(dir: &tempfile::TempDir) -> KeyManager {
		KeyManager::new_with_fallback(
			dir.path().to_path_buf(),
			Some(dir.path().join("device_key")),
		)
		.unwrap()
	}

	fn peer(pairing_id: &str) -> PairedPeer {
		PairedPeer {
			device_id: Uuid::from_u128(1),
			device_name: "laptop".into(),
			node_id: iroh::SecretKey::from_bytes(&[3; 32]).public(),
			pairing_id: pairing_id.into(),
			introduced: false,
		}
	}

	async fn trusted(trust: &WingdropTrust, keys: &KeyManager, peer: &PairedPeer) -> bool {
		trust.read(keys).await.unwrap().since(peer).is_some()
	}

	#[tokio::test]
	async fn devices_are_manual_until_trusted_and_the_grant_survives_a_restart() {
		let dir = tempfile::tempdir().unwrap();
		let keys = keys(&dir);
		let trust = WingdropTrust::default();
		let laptop = peer("first");
		assert!(!trusted(&trust, &keys, &laptop).await);

		let since = trust.set(&keys, &laptop, true).await.unwrap().unwrap();
		assert_eq!(
			trust.set(&keys, &laptop, true).await.unwrap(),
			Some(since),
			"trusting twice keeps the first grant"
		);
		let restarted = WingdropTrust::default();
		assert!(trusted(&restarted, &keys, &laptop).await);

		assert_eq!(restarted.set(&keys, &laptop, false).await.unwrap(), None);
		assert!(!trusted(&restarted, &keys, &laptop).await);
		assert!(!trusted(&WingdropTrust::default(), &keys, &laptop).await);
	}

	#[tokio::test]
	async fn a_new_pairing_of_the_same_device_is_manual() {
		let dir = tempfile::tempdir().unwrap();
		let keys = keys(&dir);
		let trust = WingdropTrust::default();
		trust.set(&keys, &peer("first"), true).await.unwrap();
		assert!(!trusted(&trust, &keys, &peer("second")).await);

		assert!(trust.forget(&keys, Uuid::from_u128(1)).await.unwrap());
		assert!(!trust.forget(&keys, Uuid::from_u128(1)).await.unwrap());
		assert!(!trusted(&trust, &keys, &peer("first")).await);
	}

	#[tokio::test]
	async fn an_unreadable_list_trusts_nobody() {
		let dir = tempfile::tempdir().unwrap();
		let keys = keys(&dir);
		keys.set_secret(TRUST_KEY, b"{broken").await.unwrap();
		assert!(!trusted(&WingdropTrust::default(), &keys, &peer("first")).await);
	}

	#[tokio::test]
	async fn a_revocation_waits_for_the_offer_being_accepted() {
		let dir = tempfile::tempdir().unwrap();
		let keys = keys(&dir);
		let trust = WingdropTrust::default();
		let laptop = peer("first");
		trust.set(&keys, &laptop, true).await.unwrap();

		let accepting = trust.read(&keys).await.unwrap();
		let revoke = trust.set(&keys, &laptop, false);
		tokio::pin!(revoke);
		assert!(
			tokio::time::timeout(std::time::Duration::from_millis(50), &mut revoke)
				.await
				.is_err()
		);
		drop(accepting);
		revoke.await.unwrap();
		assert!(!trusted(&trust, &keys, &laptop).await);
	}
}
