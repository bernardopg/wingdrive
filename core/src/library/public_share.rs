//! # Public share grants
//!
//! A grant lets anyone who holds a link read one Wing, file or folder until it
//! expires or its owner revokes it. This module stores grants, decides whether
//! one is valid and keeps them in sync. Serving a link is not part of it.
//!
//! A grant only ever moves toward less access: its expiry can move earlier and
//! a revocation never goes away. Two copies of a grant therefore join to the
//! same result in any order and any number of times, which is why an old event,
//! a repeated one or a device that missed the news cannot reopen anything.
//!
//! Joining needs a second copy, and a restored backup has none: it says what was
//! true when it was made. So each device also remembers every grant outside the
//! library folder (see `record`), and a grant it does not remember is over.
//!
//! [`PublicShares::check`] is the only way to a [`ValidPublicShare`], and the
//! stored rows are private to this module, so every reader has to ask it.
//!
//! ## Example
//! ```rust,no_run
//! # async fn example(library: &wing_core::library::Library, entry: uuid::Uuid) -> anyhow::Result<()> {
//! use wing_core::library::public_share::PublicShareTarget;
//!
//! let shares = library.public_shares();
//! let created = shares.create(PublicShareTarget::Entry(entry), None, None).await?;
//! assert!(shares.check(&created.token).await.is_ok());
//! shares.revoke(created.id).await?;
//! assert!(shares.check(&created.token).await.is_err());
//! # Ok(())
//! # }
//! ```

mod record;
mod row;

use sea_orm::DatabaseConnection;
use serde::{Deserialize, Serialize};
use tracing::{info, warn};
use uuid::Uuid;

pub use record::PasswordKey;
use record::Record;
pub(crate) use record::{pass_on, Records};
pub use wing_share_protocol::token::ShareToken;

use super::{
	sharing::{ShareTarget, SharingDenied},
	Library,
};
use crate::{
	crypto::key_manager::KeyManagerError,
	domain::addressing::WingPath,
	infra::sync::{ChangeType, Syncable},
	timestamp::Timestamp,
};

/// Name of the grants in the sync log.
pub(crate) const SYNC_MODEL: &str = row::Model::SYNC_MODEL;

/// Clocks of two devices, or of one device before and after a time sync, may
/// differ by this much before a grant stops trusting them.
const CLOCK_SLACK: time::Duration = time::Duration::minutes(5);

/// Gives the stored hash of a token its own domain. The password salt is a plain
/// SHA-256 of the token, and a stored hash must not reveal it.
const TOKEN_CONTEXT: &str = "wingdrive.org 2026-12-26 public share token lookup v1";

/// What a grant opens.
///
/// A Wing and an entry keep their identity when they are renamed or moved. A
/// path names a place, so the grant follows whatever is stored there.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PublicShareTarget {
	Wing(Uuid),
	Entry(Uuid),
	Path(WingPath),
}

/// The end of a grant that did not wait for its expiry.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
struct Revocation {
	at: Timestamp,
	/// Text, because a reason from a newer version must still end the grant.
	reason: String,
}

/// The part of a grant that changes.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
struct Lifecycle {
	expires_at: Option<Timestamp>,
	revoked: Option<Revocation>,
}

fn earliest<T: Ord + Clone>(a: &Option<T>, b: &Option<T>) -> Option<T> {
	a.iter().chain(b).min().cloned()
}

impl Lifecycle {
	fn revoked(at: Timestamp, reason: &str) -> Self {
		Self {
			expires_at: None,
			revoked: Some(Revocation {
				at,
				reason: reason.to_owned(),
			}),
		}
	}

	/// Whatever either copy knows that ends the grant sooner.
	fn join(&self, other: &Self) -> Self {
		Self {
			expires_at: earliest(&self.expires_at, &other.expires_at),
			revoked: earliest(&self.revoked, &other.revoked),
		}
	}
}

/// Why a grant does not open.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum Refusal {
	#[error("no grant has this token or ID")]
	Unknown,
	#[error("it was revoked")]
	Revoked,
	#[error("it expired")]
	Expired,
	/// The library knows the grant and this device does not, so the library came
	/// from a backup or another computer and may have missed a revocation.
	#[error("this library was restored or moved here after the grant was created")]
	Restored,
	#[error("the clock of this device moved back")]
	ClockMovedBack,
	#[error("only the device that created it can check its password")]
	PasswordElsewhere,
	#[error("this version does not know what it opens")]
	UnknownTarget,
}

/// Errors carry IDs at most, never a token, a password or a key.
#[derive(Debug, thiserror::Error)]
pub enum PublicShareError {
	#[error(transparent)]
	Policy(#[from] SharingDenied),
	#[error("The public share does not open: {0}")]
	Refused(#[from] Refusal),
	#[error("The expiry of a public share must be in the future")]
	ExpiryPassed,
	#[error("The expiry of a public share can only move earlier. Create a new share instead")]
	ExpiryOnlyEarlier,
	#[error("The password of a public share cannot be blank")]
	BlankPassword,
	#[error("Could not prepare the secret of a public share")]
	Secret,
	#[error("Database error: {0}")]
	Database(#[from] sea_orm::DbErr),
	#[error("Key store error: {0}")]
	KeyStore(#[from] KeyManagerError),
}

/// A new grant. The token exists only here: the library keeps its hash.
#[derive(Clone, Debug)]
pub struct CreatedPublicShare {
	pub id: Uuid,
	pub token: ShareToken,
}

/// A grant that was valid when [`PublicShares::check`] returned it.
///
/// It says nothing about a moment later. Ask again before each read.
#[derive(Clone, Debug)]
pub struct ValidPublicShare {
	id: Uuid,
	target: PublicShareTarget,
	expires_at: Option<Timestamp>,
	password: Option<PasswordKey>,
}

impl ValidPublicShare {
	pub fn id(&self) -> Uuid {
		self.id
	}

	pub fn target(&self) -> &PublicShareTarget {
		&self.target
	}

	pub fn expires_at(&self) -> Option<Timestamp> {
		self.expires_at
	}

	/// When present, the visitor must prove the password before reading anything.
	pub fn password(&self) -> Option<&PasswordKey> {
		self.password.as_ref()
	}
}

/// The rules of an unfinished grant, apart from what it opens and for whom.
fn still_open(row: &row::Model, record: Option<Record>, now: Timestamp) -> Result<Record, Refusal> {
	let mut record = record.ok_or(Refusal::Restored)?;
	record.learn(&row.lifecycle());
	if record.lifecycle.revoked.is_some() {
		return Err(Refusal::Revoked);
	}
	if let Some(end) = record.lifecycle.expires_at {
		// A clock that was set back does not undo an expiry this device saw.
		if end <= now.max(record.seen_at) {
			return Err(Refusal::Expired);
		}
		if now + CLOCK_SLACK < record.seen_at.max(row.created_at) {
			return Err(Refusal::ClockMovedBack);
		}
	}
	Ok(record)
}

/// Decides whether a grant is valid and remembers the time it was asked.
async fn decide(
	records: &Records,
	row: &row::Model,
	now: Timestamp,
) -> Result<ValidPublicShare, PublicShareError> {
	let record = records
		.update(row.uuid, |record| {
			let mut record = record?;
			record.learn(&row.lifecycle());
			record.see(now);
			Some(record)
		})
		.await?;
	let record = still_open(row, record, now)?;
	if row.password_required && record.password.is_none() {
		return Err(Refusal::PasswordElsewhere.into());
	}
	Ok(ValidPublicShare {
		id: row.uuid,
		target: serde_json::from_str(&row.target).map_err(|_| Refusal::UnknownTarget)?,
		expires_at: record.lifecycle.expires_at,
		password: record.password,
	})
}

fn token_hash(token: &ShareToken) -> String {
	hex::encode(blake3::derive_key(TOKEN_CONTEXT, token.as_bytes()))
}

/// The grants of one open library.
pub struct PublicShares<'a> {
	library: &'a Library,
	records: Records,
}

impl Library {
	pub fn public_shares(&self) -> PublicShares<'_> {
		PublicShares {
			library: self,
			records: Records::new(self.id(), self.core_context().key_manager.clone()),
		}
	}
}

impl PublicShares<'_> {
	fn db(&self) -> &DatabaseConnection {
		self.library.db().conn()
	}

	/// Creates a grant and returns its token, which cannot be read again later.
	///
	/// Refused when the sharing policy of the library does not allow public
	/// links. The other devices of the library learn everything about the grant
	/// except its password key.
	pub async fn create(
		&self,
		target: PublicShareTarget,
		expires_at: Option<Timestamp>,
		password: Option<&str>,
	) -> Result<CreatedPublicShare, PublicShareError> {
		self.library
			.sharing_gate()
			.check(ShareTarget::PublicLink)
			.await?;
		let now = Timestamp::now();
		if expires_at.is_some_and(|end| end <= now) {
			return Err(PublicShareError::ExpiryPassed);
		}
		let token = ShareToken::generate().map_err(|_| PublicShareError::Secret)?;
		let password = match password {
			Some(password) if password.trim().is_empty() => {
				return Err(PublicShareError::BlankPassword)
			}
			Some(password) => Some(PasswordKey::derive(password.to_owned(), token).await?),
			None => None,
		};
		let owner_device = self
			.library
			.core_context()
			.device_manager
			.device_id()
			.map_err(|error| sea_orm::DbErr::Custom(error.to_string()))?;
		let row = row::Model {
			id: 0,
			uuid: Uuid::new_v4(),
			token_hash: token_hash(&token),
			owner_device,
			// Fails for a path that is not UTF-8, which text could only approximate.
			target: serde_json::to_string(&target)
				.map_err(|error| sea_orm::DbErr::Custom(error.to_string()))?,
			password_required: password.is_some(),
			expires_at,
			revoked_at: None,
			revoked_reason: None,
			created_at: now,
			updated_at: now,
			announced: false,
		};
		let record = Record {
			password,
			..Record::new(row.lifecycle(), now)
		};
		self.records.update(row.uuid, |_| Some(record)).await?;
		let row = row::join(self.db(), row).await?;
		self.announce(&row).await;
		Ok(CreatedPublicShare {
			id: row.uuid,
			token,
		})
	}

	/// Whether a token opens something now.
	///
	/// Every reader of a grant goes through here. It also writes down the time it
	/// saw, so that a clock set back later does not bring an expired grant back.
	pub async fn check(&self, token: &ShareToken) -> Result<ValidPublicShare, PublicShareError> {
		self.library
			.sharing_gate()
			.check(ShareTarget::PublicLink)
			.await?;
		let row = row::by_token(self.db(), &token_hash(token))
			.await?
			.ok_or(Refusal::Unknown)?;
		decide(&self.records, &row, Timestamp::now()).await
	}

	/// Ends a grant for good, whatever the sharing policy says. Doing it twice
	/// changes nothing.
	pub async fn revoke(&self, id: Uuid) -> Result<(), PublicShareError> {
		let row = row::by_id(self.db(), id).await?.ok_or(Refusal::Unknown)?;
		self.narrow(row, Lifecycle::revoked(Timestamp::now(), "owner"))
			.await
	}

	/// Moves the expiry of a valid grant earlier, or gives it one.
	///
	/// A later expiry would make two devices disagree about a grant that already
	/// expired on one of them, so longer access takes a new grant.
	pub async fn expire_at(&self, id: Uuid, at: Timestamp) -> Result<(), PublicShareError> {
		let row = row::by_id(self.db(), id).await?.ok_or(Refusal::Unknown)?;
		let record = self.records.update(id, |record| record).await?;
		let record = still_open(&row, record, Timestamp::now())?;
		if record.lifecycle.expires_at.is_some_and(|end| at > end) {
			return Err(PublicShareError::ExpiryOnlyEarlier);
		}
		let narrower = Lifecycle {
			expires_at: Some(at),
			revoked: None,
		};
		self.narrow(row, narrower).await
	}

	async fn narrow(&self, row: row::Model, narrower: Lifecycle) -> Result<(), PublicShareError> {
		let lifecycle = row.lifecycle().join(&narrower);
		let record = self
			.records
			.update(row.uuid, |record| {
				let now = Timestamp::now();
				let mut record = record.unwrap_or_else(|| Record::new(lifecycle.clone(), now));
				record.learn(&lifecycle);
				Some(record)
			})
			.await?;
		let lifecycle = record.map_or(lifecycle, |record| record.lifecycle);
		let row = row::Model {
			announced: false,
			..row.with(lifecycle)
		};
		let row = row::join(self.db(), row).await?;
		self.announce(&row).await;
		Ok(())
	}

	/// Compares the library with what this device remembers, before sync starts.
	///
	/// A grant the device does not remember came with a restored or moved library
	/// folder. Nobody here can say that it was not revoked since, so it ends. A
	/// grant the device remembers takes back the revocation or the expiry that the
	/// library lost. Must run before a peer can vouch for a grant again.
	pub(super) async fn reconcile(&self) -> Result<(), PublicShareError> {
		let (mut ended, mut recovered) = (0, 0);
		for row in row::all(self.db()).await? {
			let stored = row.lifecycle();
			let now = Timestamp::now();
			let mut known = true;
			let record = self
				.records
				.update(row.uuid, |record| {
					let mut record = record.unwrap_or_else(|| {
						known = false;
						Record::new(stored.join(&Lifecycle::revoked(now, "restored")), now)
					});
					record.learn(&stored);
					record.see(now);
					Some(record)
				})
				.await?;
			let lifecycle = record.map_or(stored.clone(), |record| record.lifecycle);
			if lifecycle == stored {
				continue;
			}
			*(if known { &mut recovered } else { &mut ended }) += 1;
			let row = row::Model {
				announced: false,
				..row.with(lifecycle)
			};
			row::join(self.db(), row).await?;
		}
		if ended + recovered > 0 {
			warn!(
				library_id = %self.library.id(),
				ended,
				recovered,
				"This library folder is older than what this device remembers, so its public shares were checked against the device"
			);
		}
		Ok(())
	}

	/// Sends what changed while sync was not running.
	pub(super) async fn announce_pending(&self) -> Result<(), PublicShareError> {
		for row in row::all(self.db()).await? {
			self.announce(&row).await;
		}
		Ok(())
	}

	/// Puts a local change into the sync log. The grant itself is already stored,
	/// so a failure here only delays the other devices until the next start.
	async fn announce(&self, row: &row::Model) {
		if row.announced || self.library.sync_service().is_none() {
			return;
		}
		let sent = async {
			self.library.sync_model(row, ChangeType::Update).await?;
			row::mark_announced(self.db(), row).await?;
			anyhow::Ok(())
		};
		match sent.await {
			Ok(()) => info!(share = %row.uuid, "Public share change logged for the other devices"),
			Err(error) => {
				warn!(share = %row.uuid, %error, "Could not log a public share change for the other devices yet");
			}
		}
	}
}

#[cfg(test)]
mod tests {
	use wing_share_protocol::password::kdf_salt;

	use super::*;
	use crate::{
		crypto::key_manager::KeyManager,
		infra::sync::{SharedChangeEntry, SystemTimeSource, HLC},
	};

	fn at(minute: i64) -> Timestamp {
		Timestamp::from_timestamp(1_800_000_000 + minute * 60, 0).unwrap()
	}

	fn row(expires_at: Option<Timestamp>) -> row::Model {
		row::Model {
			id: 1,
			uuid: Uuid::new_v4(),
			token_hash: "hash".into(),
			owner_device: Uuid::new_v4(),
			target: serde_json::to_string(&PublicShareTarget::Entry(Uuid::nil())).unwrap(),
			password_required: false,
			expires_at,
			revoked_at: None,
			revoked_reason: None,
			created_at: at(0),
			updated_at: at(0),
			announced: true,
		}
	}

	/// Every combination of a few expiries and revocations.
	fn lifecycles() -> Vec<Lifecycle> {
		let mut all = Vec::new();
		for expires_at in [None, Some(at(10)), Some(at(20))] {
			for revoked in [
				None,
				Some((5, "owner")),
				Some((5, "restored")),
				Some((7, "new")),
			] {
				all.push(Lifecycle {
					expires_at,
					revoked: revoked.map(|(minute, reason)| Revocation {
						at: at(minute),
						reason: reason.into(),
					}),
				});
			}
		}
		all
	}

	#[test]
	fn joining_ignores_order_and_repetition_and_never_gives_access_back() {
		let open = |lifecycle: &Lifecycle, now| {
			let row = row(None).with(lifecycle.clone());
			still_open(&row, Some(Record::new(Lifecycle::default(), at(0))), now).is_ok()
		};
		let all = lifecycles();
		for a in &all {
			assert_eq!(&a.join(a), a);
			for b in &all {
				let ab = a.join(b);
				assert_eq!(ab, b.join(a));
				assert_eq!(ab.join(b), ab, "a repeated event changes nothing");
				for minute in [1, 6, 15, 30] {
					assert!(
						!open(&ab, at(minute)) || (open(a, at(minute)) && open(b, at(minute))),
						"{a:?} and {b:?} open at {minute} although one of them is over"
					);
				}
				for c in &all {
					assert_eq!(ab.join(c), a.join(&b.join(c)));
				}
			}
		}
	}

	fn records(dir: &tempfile::TempDir) -> Records {
		let key = Some(dir.path().join("device_key"));
		let manager = KeyManager::new_with_fallback(dir.path().to_path_buf(), key).unwrap();
		Records::new(Uuid::new_v4(), std::sync::Arc::new(manager))
	}

	async fn refusal(records: &Records, row: &row::Model, now: Timestamp) -> Option<Refusal> {
		match decide(records, row, now).await {
			Ok(_) => None,
			Err(PublicShareError::Refused(refusal)) => Some(refusal),
			Err(error) => panic!("{error}"),
		}
	}

	#[tokio::test]
	async fn a_clock_that_moves_back_does_not_reopen_an_expired_grant() {
		let dir = tempfile::tempdir().unwrap();
		let records = records(&dir);
		let row = row(Some(at(60)));
		let record = Record::new(row.lifecycle(), at(0));
		records.update(row.uuid, |_| Some(record)).await.unwrap();

		assert_eq!(refusal(&records, &row, at(59)).await, None);
		assert_eq!(
			refusal(&records, &row, at(60)).await,
			Some(Refusal::Expired)
		);
		// The expiry was seen, so neither a small nor a large step back undoes it.
		assert_eq!(
			refusal(&records, &row, at(58)).await,
			Some(Refusal::Expired)
		);
		assert_eq!(refusal(&records, &row, at(1)).await, Some(Refusal::Expired));
	}

	#[tokio::test]
	async fn a_clock_behind_what_the_device_saw_opens_nothing_that_expires() {
		let dir = tempfile::tempdir().unwrap();
		let records = records(&dir);
		let expiring = row(Some(at(60)));
		let endless = row(None);
		for row in [&expiring, &endless] {
			let record = Record::new(row.lifecycle(), at(0));
			records.update(row.uuid, |_| Some(record)).await.unwrap();
			assert_eq!(refusal(&records, row, at(40)).await, None);
		}

		assert_eq!(
			refusal(&records, &expiring, at(20)).await,
			Some(Refusal::ClockMovedBack)
		);
		assert_eq!(
			refusal(&records, &expiring, at(36)).await,
			None,
			"a time sync moves the clock by a little"
		);
		assert_eq!(refusal(&records, &expiring, at(41)).await, None);
		// Without an expiry the clock decides nothing.
		assert_eq!(refusal(&records, &endless, at(20)).await, None);

		// This device never looked, but the grant is newer than its clock.
		let mut fresh = row(Some(at(600)));
		fresh.created_at = at(500);
		let record = Record::new(fresh.lifecycle(), at(0));
		records.update(fresh.uuid, |_| Some(record)).await.unwrap();
		assert_eq!(
			refusal(&records, &fresh, at(3)).await,
			Some(Refusal::ClockMovedBack)
		);
	}

	#[tokio::test]
	async fn a_grant_needs_a_record_a_password_key_and_a_known_target() {
		let dir = tempfile::tempdir().unwrap();
		let records = records(&dir);
		let mut row = row(None);
		assert_eq!(
			refusal(&records, &row, at(1)).await,
			Some(Refusal::Restored)
		);

		let record = Record::new(row.lifecycle(), at(0));
		records.update(row.uuid, |_| Some(record)).await.unwrap();
		assert_eq!(refusal(&records, &row, at(1)).await, None);

		row.password_required = true;
		assert_eq!(
			refusal(&records, &row, at(1)).await,
			Some(Refusal::PasswordElsewhere)
		);
		row.password_required = false;
		row.target = r#"{"selection":[]}"#.into();
		assert_eq!(
			refusal(&records, &row, at(1)).await,
			Some(Refusal::UnknownTarget)
		);
	}

	#[tokio::test]
	async fn a_record_that_cannot_be_read_vouches_for_nothing() {
		let dir = tempfile::tempdir().unwrap();
		let key = Some(dir.path().join("device_key"));
		let manager = KeyManager::new_with_fallback(dir.path().to_path_buf(), key).unwrap();
		let manager = std::sync::Arc::new(manager);
		let library = Uuid::new_v4();
		let records = Records::new(library, manager.clone());
		let row = row(None);
		manager
			.set_secret(&format!("public_share/{library}/{}", row.uuid), b"damaged")
			.await
			.unwrap();
		assert_eq!(
			refusal(&records, &row, at(1)).await,
			Some(Refusal::Restored)
		);

		// A key store that is closed is not one that forgot.
		manager.close().await.unwrap();
		assert!(matches!(
			decide(&records, &row, at(1)).await,
			Err(PublicShareError::KeyStore(KeyManagerError::Closed))
		));
	}

	#[tokio::test]
	async fn a_revocation_erases_the_password_key() {
		let dir = tempfile::tempdir().unwrap();
		let records = records(&dir);
		let token = ShareToken::from_bytes([7; 16]);
		let key = PasswordKey::derive("correct horse".into(), token)
			.await
			.unwrap();
		let share = Uuid::new_v4();
		let record = Record {
			password: Some(key),
			..Record::new(Lifecycle::default(), at(0))
		};
		records.update(share, |_| Some(record)).await.unwrap();
		let record = records
			.update(share, |record| {
				let mut record = record?;
				assert!(record.password.is_some());
				record.learn(&Lifecycle::revoked(at(1), "owner"));
				Some(record)
			})
			.await
			.unwrap()
			.unwrap();
		assert_eq!(record.password, None);
	}

	fn change(row: &row::Model, change_type: ChangeType) -> SharedChangeEntry {
		SharedChangeEntry {
			hlc: HLC::now(row.owner_device, &SystemTimeSource),
			model_type: SYNC_MODEL.into(),
			record_uuid: row.uuid,
			change_type,
			data: row.to_sync_json().unwrap(),
		}
	}

	#[test]
	fn a_change_carries_no_local_field_and_a_deletion_is_a_revocation() {
		let row = row(Some(at(60)));
		let data = row.to_sync_json().unwrap();
		assert!(data.get("id").is_none() && data.get("announced").is_none());

		let same = row::Model::from_change(&change(&row, ChangeType::Insert)).unwrap();
		assert_eq!(
			same,
			row::Model {
				id: 0,
				..row.clone()
			}
		);

		let ended = row::Model::from_change(&change(&row, ChangeType::Delete)).unwrap();
		assert_eq!(ended.revoked_at, Some(row.updated_at));

		let mut broken = change(&row, ChangeType::Update);
		broken.data["expires_at"] = "not a date".into();
		let error = row::Model::from_change(&broken).unwrap_err().to_string();
		assert!(!error.contains("not a date"), "{error}");
	}

	#[tokio::test]
	async fn stored_rows_keep_what_was_created_and_are_listed_in_pages() {
		let dir = tempfile::tempdir().unwrap();
		let db = crate::infra::db::Database::create(&dir.path().join("library.db"))
			.await
			.unwrap();
		db.migrate().await.unwrap();
		let db = db.conn();
		let mut rows = Vec::new();
		for minute in [1, 2, 2, 3] {
			let row = row::Model {
				token_hash: Uuid::new_v4().to_string(),
				updated_at: at(minute),
				..row(Some(at(60)))
			};
			rows.push(row::join(db, row).await.unwrap());
		}
		rows.sort_by_key(|row| (row.updated_at, row.uuid));

		let mut listed = Vec::new();
		let mut cursor = None;
		loop {
			let page = row::Model::query_for_sync(None, None, cursor, 1, db)
				.await
				.unwrap();
			let Some((uuid, _, updated_at)) = page.into_iter().next() else {
				break;
			};
			cursor = Some((updated_at, uuid));
			listed.push(uuid);
		}
		assert_eq!(listed, rows.iter().map(|row| row.uuid).collect::<Vec<_>>());
		let recent = row::Model::query_for_sync(None, Some(at(3)), None, 10, db)
			.await
			.unwrap();
		assert_eq!(recent.len(), 1);

		// A change can end a grant and nothing else.
		let stored = rows[0].clone();
		let forged = row::Model {
			token_hash: "another token".into(),
			target: serde_json::to_string(&PublicShareTarget::Wing(Uuid::nil())).unwrap(),
			owner_device: Uuid::new_v4(),
			expires_at: None,
			..stored.clone()
		};
		assert_eq!(row::join(db, forged.clone()).await.unwrap(), stored);
		let ending = forged.with(Lifecycle::revoked(at(5), "owner"));
		let ended = row::join(db, ending).await.unwrap();
		assert_eq!(ended.revoked_at, Some(at(5)));
		assert_eq!(ended.expires_at, stored.expires_at);
		assert_eq!(
			(ended.token_hash, ended.target, ended.owner_device),
			(stored.token_hash, stored.target, stored.owner_device)
		);
	}

	#[test]
	fn the_stored_hash_hides_the_token_and_the_password_salt() {
		let token = ShareToken::from_bytes([9; 16]);
		let hash = token_hash(&token);
		assert_eq!(hash.len(), 64);
		assert_eq!(hash, token_hash(&token));
		assert_ne!(hash, token_hash(&ShareToken::from_bytes([8; 16])));
		assert!(!hash.contains(&hex::encode(token.as_bytes())));
		assert!(!hash.contains(&hex::encode(kdf_salt(&token))));
	}
}
