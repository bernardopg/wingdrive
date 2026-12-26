//! Unified key management system
//!
//! Manages all encryption keys in WingDrive:
//! - Device key: Stored in OS keychain (with file fallback)
//! - Library keys: Stored encrypted in redb database
//! - Cloud credentials: Stored encrypted in library database (not in key manager)

use chacha20poly1305::{
	aead::{Aead, Generate, KeyInit},
	XChaCha20Poly1305, XNonce,
};
use keyring::{Entry, Error as KeyringError};
use redb::ReadableDatabase;
use redb::{backends::InMemoryBackend, Database, ReadableTable, TableDefinition};
use std::path::PathBuf;
use std::sync::{
	atomic::{AtomicBool, Ordering},
	Arc,
};
use thiserror::Error;
use tokio::sync::RwLock;
use uuid::Uuid;

use crate::branding::{KEYRING_SERVICE, LEGACY_KEYRING_SERVICE};

const DEVICE_KEY_USERNAME: &str = "device_key";
const KEY_LENGTH: usize = 32; // 256 bits

// redb table for encrypted secrets
const SECRETS_TABLE: TableDefinition<&str, &[u8]> = TableDefinition::new("secrets");

#[derive(Error, Debug)]
pub enum KeyManagerError {
	#[error("Keyring error: {0}")]
	Keyring(#[from] KeyringError),

	#[error("Database error: {0}")]
	Database(#[from] redb::Error),

	#[error("Storage error: {0}")]
	StorageError(#[from] redb::StorageError),

	#[error("Table error: {0}")]
	TableError(#[from] redb::TableError),

	#[error("Transaction error: {0}")]
	TransactionError(#[from] redb::TransactionError),

	#[error("Commit error: {0}")]
	CommitError(#[from] redb::CommitError),

	#[error("Database error: {0}")]
	DatabaseError(#[from] redb::DatabaseError),

	#[error("Secrets database migration failed: {0}")]
	Migration(String),

	#[error("Encryption error: {0}")]
	Encryption(String),

	#[error("Decryption error: {0}")]
	Decryption(String),

	#[error("Invalid key format")]
	InvalidKeyFormat,

	#[error("Key not found: {0}")]
	KeyNotFound(String),

	#[error("The key store is closed")]
	Closed,

	#[error("IO error: {0}")]
	Io(#[from] std::io::Error),
}

/// Unified key manager for all WingDrive encryption keys
pub struct KeyManager {
	/// Path to encrypted secrets database
	db_path: PathBuf,

	/// redb database for encrypted secrets
	db: Arc<RwLock<Database>>,

	/// Device master key (cached in memory)
	device_key: Arc<RwLock<Option<[u8; KEY_LENGTH]>>>,

	/// File fallback path for device key (used in tests)
	device_key_fallback: Option<PathBuf>,

	/// Set by `close`, so that a secret that is out of reach does not look missing
	closed: AtomicBool,
}

impl KeyManager {
	/// Create a new KeyManager
	pub fn new(data_dir: PathBuf) -> Result<Self, KeyManagerError> {
		Self::new_with_fallback(data_dir, None)
	}

	/// Create a new KeyManager with file fallback for device key (for tests)
	pub fn new_with_fallback(
		data_dir: PathBuf,
		device_key_fallback: Option<PathBuf>,
	) -> Result<Self, KeyManagerError> {
		let db_path = data_dir.join("secrets.redb");

		// Create or open the redb database
		let db = match Database::create(&db_path) {
			Err(redb::DatabaseError::UpgradeRequired(2)) => {
				// Prove the file opens as v2 before touching anything, then close it:
				// redb's lock makes Windows refuse the backup copy's reads (os error 33).
				drop(
					redb_legacy::Database::open(&db_path)
						.map_err(|error| KeyManagerError::Migration(error.to_string()))?,
				);
				// Keep a synced recovery copy before changing the secrets file format.
				let backup = data_dir.join(format!("secrets.redb.v2-{}.backup", Uuid::new_v4()));
				{
					let mut source = std::fs::File::open(&db_path)?;
					let mut options = std::fs::OpenOptions::new();
					options.write(true).create_new(true);
					#[cfg(unix)]
					{
						use std::os::unix::fs::OpenOptionsExt;
						options.mode(0o600);
					}
					let mut destination = options.open(&backup)?;
					std::io::copy(&mut source, &mut destination)?;
					destination.sync_all()?;
				}
				#[cfg(unix)]
				std::fs::File::open(&data_dir)?.sync_all()?;
				let mut legacy = redb_legacy::Database::open(&db_path)
					.map_err(|error| KeyManagerError::Migration(error.to_string()))?;
				legacy
					.upgrade()
					.map_err(|error| KeyManagerError::Migration(error.to_string()))?;
				drop(legacy);
				tracing::info!(backup = %backup.display(), "Upgraded secrets database format");
				Database::open(&db_path)?
			}
			result => result?,
		};
		let db = Arc::new(RwLock::new(db));

		Ok(Self {
			db_path,
			db,
			device_key: Arc::new(RwLock::new(None)),
			device_key_fallback,
			closed: AtomicBool::new(false),
		})
	}

	/// Get or create the device master key
	pub async fn get_device_key(&self) -> Result<[u8; KEY_LENGTH], KeyManagerError> {
		// Check if already cached
		{
			let cached = self.device_key.read().await;
			if let Some(key) = *cached {
				return Ok(key);
			}
		}

		// Try to load from file fallback first (if specified and exists)
		if let Some(ref path) = self.device_key_fallback {
			if path.exists() {
				// Key files written before 2.0.2 were readable by every local user.
				#[cfg(unix)]
				{
					use std::os::unix::fs::PermissionsExt;
					std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
				}
				// A key that cannot be read now must not be replaced: every
				// secret written with it would be lost.
				let key_hex = std::fs::read_to_string(path)?;
				if let Ok(key) = Self::decode_key(&key_hex) {
					// Cache it
					*self.device_key.write().await = Some(key);
					return Ok(key);
				}
			}

			// No file, or one without a key in it - generate new key and save to file
			let key = self.generate_key()?;
			let key_hex = hex::encode(key);

			if let Some(parent) = path.parent() {
				let _ = std::fs::create_dir_all(parent);
			}
			let mut options = std::fs::OpenOptions::new();
			options.write(true).create(true).truncate(true);
			#[cfg(unix)]
			{
				use std::os::unix::fs::OpenOptionsExt;
				options.mode(0o600);
			}
			std::io::Write::write_all(&mut options.open(path)?, key_hex.as_bytes())?;

			// Cache it
			*self.device_key.write().await = Some(key);
			return Ok(key);
		}

		// No fallback - use keyring
		let entry = Entry::new(KEYRING_SERVICE, DEVICE_KEY_USERNAME)?;

		match entry.get_password() {
			Ok(key_hex) => {
				let key = Self::decode_key(&key_hex)?;

				// Cache it
				*self.device_key.write().await = Some(key);
				Ok(key)
			}
			Err(KeyringError::NoEntry) => {
				// A pre-fork install stored the key under the Spacedrive service. Adopting it
				// keeps existing libraries decryptable; generating a fresh key instead would
				// look identical to data loss from the user's side.
				if let Some(key) = Self::adopt_legacy_device_key(&entry)? {
					*self.device_key.write().await = Some(key);
					return Ok(key);
				}

				// Generate new device key
				let key = self.generate_key()?;
				let key_hex = hex::encode(key);
				entry.set_password(&key_hex)?;

				// Cache it
				*self.device_key.write().await = Some(key);
				Ok(key)
			}
			Err(e) => Err(KeyManagerError::Keyring(e)),
		}
	}

	/// Decodes a hex-encoded device key of exactly [`KEY_LENGTH`] bytes.
	fn decode_key(key_hex: &str) -> Result<[u8; KEY_LENGTH], KeyManagerError> {
		let key_bytes =
			hex::decode(key_hex.trim()).map_err(|_| KeyManagerError::InvalidKeyFormat)?;

		if key_bytes.len() != KEY_LENGTH {
			return Err(KeyManagerError::InvalidKeyFormat);
		}

		let mut key = [0u8; KEY_LENGTH];
		key.copy_from_slice(&key_bytes);
		Ok(key)
	}

	/// Copies a pre-fork device key into the WingDrive keychain service.
	///
	/// The legacy entry is left untouched so a user can still run the original
	/// Spacedrive build against the same libraries. A copy that fails to write is
	/// not fatal: the key was read successfully, so the session proceeds and the
	/// migration retries on next launch.
	fn adopt_legacy_device_key(entry: &Entry) -> Result<Option<[u8; KEY_LENGTH]>, KeyManagerError> {
		let legacy = match Entry::new(LEGACY_KEYRING_SERVICE, DEVICE_KEY_USERNAME) {
			Ok(legacy) => legacy,
			Err(_) => return Ok(None),
		};

		let key_hex = match legacy.get_password() {
			Ok(key_hex) => key_hex,
			Err(KeyringError::NoEntry) => return Ok(None),
			Err(e) => return Err(KeyManagerError::Keyring(e)),
		};

		let key = Self::decode_key(&key_hex)?;

		if let Err(e) = entry.set_password(&key_hex) {
			tracing::warn!(
				error = %e,
				"Adopted the legacy device key but could not copy it to the {KEYRING_SERVICE} keychain service"
			);
		} else {
			tracing::info!(
				"Migrated the device key from the {LEGACY_KEYRING_SERVICE} keychain service to {KEYRING_SERVICE}"
			);
		}

		Ok(Some(key))
	}

	/// Get a library encryption key (creates if doesn't exist)
	pub async fn get_library_key(
		&self,
		library_id: Uuid,
	) -> Result<[u8; KEY_LENGTH], KeyManagerError> {
		let key_id = format!("library_{}", library_id);

		// Try to load from encrypted storage
		let db = self.db.read().await;
		let read_txn = db.begin_read()?;

		// Handle case where table doesn't exist yet (first time)
		let table_result = read_txn.open_table(SECRETS_TABLE);

		if let Ok(table) = table_result {
			// redb 5 access guards borrow the table, so copy the value out before dropping it.
			let encrypted_value = table
				.get(key_id.as_str())?
				.map(|value| value.value().to_vec());
			if let Some(encrypted_value) = encrypted_value {
				drop(table);
				drop(read_txn);
				drop(db);

				// Decrypt the library key
				let device_key = self.get_device_key().await?;
				let decrypted = self.decrypt(&encrypted_value, &device_key)?;

				if decrypted.len() != KEY_LENGTH {
					return Err(KeyManagerError::InvalidKeyFormat);
				}

				let mut key = [0u8; KEY_LENGTH];
				key.copy_from_slice(&decrypted);
				return Ok(key);
			}
		}

		drop(read_txn);
		drop(db);

		// Key doesn't exist - generate new one
		let key = self.generate_key()?;

		// Encrypt and store it
		let device_key = self.get_device_key().await?;
		let encrypted = self.encrypt(&key, &device_key)?;

		let db = self.db.write().await;
		let write_txn = db.begin_write()?;
		{
			let mut table = write_txn.open_table(SECRETS_TABLE)?;
			table.insert(key_id.as_str(), encrypted.as_slice())?;
		}
		write_txn.commit()?;

		Ok(key)
	}

	/// Store an encrypted secret in the KV store
	pub async fn set_secret(&self, key: &str, value: &[u8]) -> Result<(), KeyManagerError> {
		let device_key = self.get_device_key().await?;
		let encrypted = self.encrypt(value, &device_key)?;

		let db = self.db.write().await;
		let write_txn = db.begin_write()?;
		{
			let mut table = write_txn.open_table(SECRETS_TABLE)?;
			table.insert(key, encrypted.as_slice())?;
		}
		write_txn.commit()?;

		Ok(())
	}

	/// Get a decrypted secret from the KV store
	pub async fn get_secret(&self, key: &str) -> Result<Vec<u8>, KeyManagerError> {
		let db = self.db.read().await;
		if self.closed.load(Ordering::Relaxed) {
			return Err(KeyManagerError::Closed);
		}
		let read_txn = db.begin_read()?;
		// The table appears with the first secret written; until then no key has a value.
		let table = match read_txn.open_table(SECRETS_TABLE) {
			Err(redb::TableError::TableDoesNotExist(_)) => {
				return Err(KeyManagerError::KeyNotFound(key.to_string()))
			}
			table => table?,
		};

		let encrypted_value = table
			.get(key)?
			.ok_or_else(|| KeyManagerError::KeyNotFound(key.to_string()))?;

		let device_key = self.get_device_key().await?;
		let decrypted = self.decrypt(&encrypted_value.value(), &device_key)?;

		Ok(decrypted)
	}

	/// Names of the stored secrets that start with `prefix`. The values stay encrypted.
	pub async fn secret_names(&self, prefix: &str) -> Result<Vec<String>, KeyManagerError> {
		let db = self.db.read().await;
		let read_txn = db.begin_read()?;
		let table = match read_txn.open_table(SECRETS_TABLE) {
			Err(redb::TableError::TableDoesNotExist(_)) => return Ok(Vec::new()),
			table => table?,
		};
		let mut names = Vec::new();
		for entry in table.range(prefix..)? {
			let (name, _) = entry?;
			if !name.value().starts_with(prefix) {
				break;
			}
			names.push(name.value().to_string());
		}
		Ok(names)
	}

	/// Delete a secret from the KV store
	pub async fn delete_secret(&self, key: &str) -> Result<(), KeyManagerError> {
		let db = self.db.write().await;
		let write_txn = db.begin_write()?;
		{
			let mut table = write_txn.open_table(SECRETS_TABLE)?;
			table.remove(key)?;
		}
		write_txn.commit()?;

		Ok(())
	}

	/// Close the database and release its file lock, ahead of dropping the
	/// manager.
	///
	/// The stand-in is a redb database on an in-memory backend. redb has no
	/// `:memory:` path convention, so a path by that name would be a real
	/// file in the working directory that every closed manager in the
	/// process contends on.
	pub async fn close(&self) -> Result<(), KeyManagerError> {
		let mut db_guard = self.db.write().await;
		self.closed.store(true, Ordering::Relaxed);
		drop(std::mem::replace(
			&mut *db_guard,
			Database::builder().create_with_backend(InMemoryBackend::new())?,
		));
		Ok(())
	}

	/// Generate a new random key
	fn generate_key(&self) -> Result<[u8; KEY_LENGTH], KeyManagerError> {
		Ok(<[u8; KEY_LENGTH] as Generate>::generate())
	}

	/// Encrypt data with XChaCha20-Poly1305
	fn encrypt(&self, data: &[u8], key: &[u8; KEY_LENGTH]) -> Result<Vec<u8>, KeyManagerError> {
		// Generate random nonce
		let nonce = XNonce::generate();

		// Create cipher
		let cipher = XChaCha20Poly1305::new(key.into());

		// Encrypt
		let ciphertext = cipher
			.encrypt(&nonce, data)
			.map_err(|e| KeyManagerError::Encryption(e.to_string()))?;

		// Prepend nonce to ciphertext
		let mut result = nonce.to_vec();
		result.extend_from_slice(&ciphertext);

		Ok(result)
	}

	/// Decrypt data with XChaCha20-Poly1305
	fn decrypt(
		&self,
		encrypted: &[u8],
		key: &[u8; KEY_LENGTH],
	) -> Result<Vec<u8>, KeyManagerError> {
		// Extract nonce (first 24 bytes)
		if encrypted.len() < 24 {
			return Err(KeyManagerError::Decryption(
				"Invalid ciphertext length".to_string(),
			));
		}

		let (nonce_bytes, ciphertext) = encrypted.split_at(24);
		let nonce = XNonce::from_slice(nonce_bytes);

		// Create cipher
		let cipher = XChaCha20Poly1305::new(key.into());

		// Decrypt
		let plaintext = cipher
			.decrypt(nonce, ciphertext)
			.map_err(|e| KeyManagerError::Decryption(e.to_string()))?;

		Ok(plaintext)
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use tempfile::TempDir;

	#[test]
	fn upgrades_legacy_secrets_without_changing_ciphertext() {
		let directory = TempDir::new().unwrap();
		let path = directory.path().join("secrets.redb");
		let table = redb_legacy::TableDefinition::<&str, &[u8]>::new("secrets");
		let ciphertext = b"opaque encrypted secret";
		{
			let database = redb_legacy::Database::create(&path).unwrap();
			let transaction = database.begin_write().unwrap();
			transaction
				.open_table(table)
				.unwrap()
				.insert("library", ciphertext.as_slice())
				.unwrap();
			transaction.commit().unwrap();
		}
		let manager = KeyManager::new(directory.path().to_path_buf()).unwrap();
		drop(manager);
		let database = Database::open(&path).unwrap();
		let transaction = database.begin_read().unwrap();
		assert_eq!(
			transaction
				.open_table(SECRETS_TABLE)
				.unwrap()
				.get("library")
				.unwrap()
				.unwrap()
				.value(),
			ciphertext
		);
		let backup = std::fs::read_dir(directory.path())
			.unwrap()
			.map(|entry| entry.unwrap().path())
			.find(|path| {
				path.extension()
					.is_some_and(|extension| extension == "backup")
			})
			.unwrap();
		assert!(matches!(
			Database::open(&backup),
			Err(redb::DatabaseError::UpgradeRequired(2))
		));
		let backup_database = redb_legacy::Database::open(backup).unwrap();
		let backup_transaction = backup_database.begin_read().unwrap();
		use redb_legacy::ReadableTable as _;
		assert_eq!(
			backup_transaction
				.open_table(table)
				.unwrap()
				.get("library")
				.unwrap()
				.unwrap()
				.value(),
			ciphertext
		);
	}

	#[tokio::test]
	async fn test_device_key_persistence() {
		// Use a unique directory name to avoid database conflicts between test runs
		let temp_dir = TempDir::new().unwrap();
		let test_subdir = temp_dir
			.path()
			.join(format!("test_device_key_{}", uuid::Uuid::new_v4()));
		std::fs::create_dir_all(&test_subdir).unwrap();
		let fallback = test_subdir.join("device_key.txt");

		let manager1 =
			KeyManager::new_with_fallback(test_subdir.clone(), Some(fallback.clone())).unwrap();
		let key1 = manager1.get_device_key().await.unwrap();
		drop(manager1); // Explicitly drop to close the database

		let manager2 = KeyManager::new_with_fallback(test_subdir, Some(fallback)).unwrap();
		let key2 = manager2.get_device_key().await.unwrap();

		assert_eq!(key1, key2);
	}

	/// Only the owner can read the device key, including a key file written
	/// world-readable by an older version.
	#[cfg(unix)]
	#[tokio::test]
	async fn device_key_file_is_private() {
		use std::os::unix::fs::PermissionsExt;

		let temp_dir = TempDir::new().unwrap();
		std::fs::create_dir(temp_dir.path().join("a")).unwrap();
		std::fs::create_dir(temp_dir.path().join("b")).unwrap();
		let fresh = temp_dir.path().join("fresh_key");
		let manager =
			KeyManager::new_with_fallback(temp_dir.path().join("a"), Some(fresh.clone())).unwrap();
		manager.get_device_key().await.unwrap();
		assert_eq!(
			std::fs::metadata(&fresh).unwrap().permissions().mode() & 0o777,
			0o600
		);

		let old = temp_dir.path().join("old_key");
		std::fs::write(&old, hex::encode([7u8; KEY_LENGTH])).unwrap();
		std::fs::set_permissions(&old, std::fs::Permissions::from_mode(0o644)).unwrap();
		let manager =
			KeyManager::new_with_fallback(temp_dir.path().join("b"), Some(old.clone())).unwrap();
		assert_eq!(manager.get_device_key().await.unwrap(), [7u8; KEY_LENGTH]);
		assert_eq!(
			std::fs::metadata(&old).unwrap().permissions().mode() & 0o777,
			0o600
		);
	}

	/// Closing leaves no file behind: the stand-in database is in memory,
	/// not a file named `:memory:` in the working directory.
	#[tokio::test]
	async fn closing_leaves_the_working_directory_alone() {
		let temp_dir = TempDir::new().unwrap();
		let manager = KeyManager::new_with_fallback(
			temp_dir.path().to_path_buf(),
			Some(temp_dir.path().join("device_key.txt")),
		)
		.unwrap();
		manager.get_device_key().await.unwrap();

		let listing = |dir: &std::path::Path| -> Vec<std::ffi::OsString> {
			let mut names: Vec<_> = std::fs::read_dir(dir)
				.unwrap()
				.map(|entry| entry.unwrap().file_name())
				.collect();
			names.sort();
			names
		};
		let cwd = std::env::current_dir().unwrap();
		let data_before = listing(temp_dir.path());

		manager.close().await.unwrap();

		assert!(!cwd.join(":memory:").exists());
		assert_eq!(listing(temp_dir.path()), data_before);
		assert!(
			matches!(
				manager.get_secret("anything").await,
				Err(KeyManagerError::Closed)
			),
			"a closed manager does not say that a secret is missing"
		);
	}

	#[tokio::test]
	async fn test_library_key_storage() {
		let temp_dir = TempDir::new().unwrap();
		let manager = KeyManager::new_with_fallback(
			temp_dir.path().to_path_buf(),
			Some(temp_dir.path().join("device_key.txt")),
		)
		.unwrap();

		let library_id = Uuid::new_v4();
		let key1 = manager.get_library_key(library_id).await.unwrap();
		let key2 = manager.get_library_key(library_id).await.unwrap();

		assert_eq!(key1, key2);
	}

	#[tokio::test]
	async fn test_secret_storage() {
		let temp_dir = TempDir::new().unwrap();
		let manager = KeyManager::new_with_fallback(
			temp_dir.path().to_path_buf(),
			Some(temp_dir.path().join("device_key.txt")),
		)
		.unwrap();

		let secret = b"my secret data";
		manager.set_secret("test_key", secret).await.unwrap();

		let retrieved = manager.get_secret("test_key").await.unwrap();
		assert_eq!(secret, retrieved.as_slice());
	}
}
