//! # What this device remembers about public shares
//!
//! A copy of each grant's lifecycle, kept in the key store of the device. The
//! key store is outside the library folder and in no backup, so it does not go
//! back in time with a restored library. The password key of a share lives here
//! too, which keeps it out of the library, its backups and the sync log.
//!
//! A record is always written before the row it describes. A crash between the
//! two leaves a record that knows more than the row, never the opposite.

use std::{future::Future, sync::Arc};

use sea_orm::DatabaseConnection;
use serde::{Deserialize, Serialize};
use uuid::Uuid;
use wing_share_protocol::{
	password::{derive_share_key, KdfParams, KEY_LEN},
	token::ShareToken,
};

use super::{row, Lifecycle, PublicShareError};
use crate::{
	crypto::key_manager::{KeyManager, KeyManagerError},
	infra::sync::{SharedChangeEntry, Syncable},
	timestamp::Timestamp,
};

/// How often a check writes down the time it saw.
const SEEN_STEP: time::Duration = time::Duration::minutes(1);

/// What proves the password of a share: the Argon2id output and its parameters.
///
/// Whoever holds the key and the token can open the share, so `Debug` hides it.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PasswordKey {
	key: [u8; KEY_LEN],
	params: KdfParams,
}

impl std::fmt::Debug for PasswordKey {
	fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		f.write_str("[redacted]")
	}
}

impl PasswordKey {
	pub(super) async fn derive(
		password: String,
		token: ShareToken,
	) -> Result<Self, PublicShareError> {
		tokio::task::spawn_blocking(move || {
			let params = KdfParams::default();
			let key = derive_share_key(&password, &token, &params).ok()?;
			Some(Self { key, params })
		})
		.await
		.ok()
		.flatten()
		.ok_or(PublicShareError::Secret)
	}

	pub fn key(&self) -> &[u8; KEY_LEN] {
		&self.key
	}

	pub fn params(&self) -> &KdfParams {
		&self.params
	}
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Record {
	pub lifecycle: Lifecycle,
	/// The latest time this device saw while the grant existed.
	pub seen_at: Timestamp,
	pub password: Option<PasswordKey>,
}

impl Record {
	pub fn new(lifecycle: Lifecycle, now: Timestamp) -> Self {
		Self {
			lifecycle,
			seen_at: now,
			password: None,
		}
	}

	pub fn learn(&mut self, lifecycle: &Lifecycle) {
		self.lifecycle = self.lifecycle.join(lifecycle);
		if self.lifecycle.revoked.is_some() {
			self.password = None;
		}
	}

	/// Moves `seen_at` forward, once a minute or when the grant expires.
	pub fn see(&mut self, now: Timestamp) {
		let expired = self
			.lifecycle
			.expires_at
			.is_some_and(|end| self.seen_at < end && end <= now);
		if expired || now - self.seen_at >= SEEN_STEP {
			self.seen_at = now;
		}
	}
}

/// The records of one library.
#[derive(Clone)]
pub(crate) struct Records {
	library_id: Uuid,
	key_manager: Arc<KeyManager>,
}

impl Records {
	pub(crate) fn new(library_id: Uuid, key_manager: Arc<KeyManager>) -> Self {
		Self {
			library_id,
			key_manager,
		}
	}

	fn name(&self, share: Uuid) -> String {
		format!("public_share/{}/{share}", self.library_id)
	}

	/// A record that cannot be decrypted or read vouches for nothing, exactly
	/// like one that is missing. A key store that does not answer is an error.
	async fn read(&self, share: Uuid) -> Result<Option<Record>, KeyManagerError> {
		match self.key_manager.get_secret(&self.name(share)).await {
			Ok(bytes) => Ok(serde_json::from_slice(&bytes).ok()),
			Err(KeyManagerError::KeyNotFound(_) | KeyManagerError::Decryption(_)) => Ok(None),
			Err(error) => Err(error),
		}
	}

	/// Changes one record and returns it, writing only when something changed.
	pub(super) async fn update(
		&self,
		share: Uuid,
		change: impl FnOnce(Option<Record>) -> Option<Record>,
	) -> Result<Option<Record>, PublicShareError> {
		// Two updates at once would each write what it read, and lose a revocation.
		static WRITING: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
		let _writing = WRITING.lock().await;

		let before = self.read(share).await?;
		let after = change(before.clone());
		if let Some(record) = after.as_ref().filter(|_| after != before) {
			let bytes = serde_json::to_vec(record).map_err(|_| PublicShareError::Secret)?;
			self.key_manager
				.set_secret(&self.name(share), &bytes)
				.await?;
		}
		Ok(after)
	}

	/// Remembers what another device says about a grant, before the library does.
	///
	/// Returns the change with everything this device knows already applied. A
	/// device that missed a revocation can then send the grant again, even to a
	/// library that lost its row, and it still arrives revoked. A change that this
	/// device had to correct is not `announced`: see `pass_on`.
	pub(crate) async fn learn(
		&self,
		mut entry: SharedChangeEntry,
	) -> Result<SharedChangeEntry, PublicShareError> {
		let incoming = row::Model::from_change(&entry)?;
		let said = incoming.lifecycle();
		let known = self
			.update(incoming.uuid, |record| {
				let now = Timestamp::now();
				let mut record = record.unwrap_or_else(|| Record::new(said.clone(), now));
				record.learn(&said);
				Some(record)
			})
			.await?;
		if let Some(record) = known {
			let announced = record.lifecycle == said;
			entry.data = incoming
				.with(record.lifecycle)
				.to_sync_json()
				.map_err(|_| PublicShareError::Secret)?;
			// Never part of a synced change, so whatever a peer put there is replaced.
			entry.data["announced"] = announced.into();
		}
		Ok(entry)
	}
}

/// Logs a grant whose row only changed because of what this device remembered.
///
/// The sync log keeps the change as the peer sent it. A catch-up that reads only the
/// log would leave the peer, and everyone else, with a grant that ended here. `log`
/// adds the row to the log. When it fails, the next start of sync tries again.
pub(crate) async fn pass_on<F, Fut>(
	db: &DatabaseConnection,
	share: Uuid,
	log: F,
) -> anyhow::Result<()>
where
	F: FnOnce(serde_json::Value) -> Fut + Send,
	Fut: Future<Output = anyhow::Result<()>> + Send,
{
	let row = row::by_id(db, share).await?;
	if let Some(row) = row.filter(|row| !row.announced) {
		log(row.to_sync_json()?).await?;
		row::mark_announced(db, &row).await?;
	}
	Ok(())
}
