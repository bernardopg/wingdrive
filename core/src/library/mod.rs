//! Library management system
//!
//! This module provides the core library functionality for WingDrive.
//! Each library is a self-contained directory with its own database,
//! thumbnails, and other data.

pub mod access;
pub mod backup;
pub(crate) mod config;
pub mod device_names;
pub mod device_removal;
mod error;
mod folder;
mod lock;
mod manager;
pub(crate) mod note;
pub mod public_share;
pub mod reset;
pub mod sharing;
mod sync_helpers;

pub use config::{LibraryConfig, LibrarySettings, LibraryStatistics};
pub use device_names::DeviceNames;
pub use error::{LibraryError, Result};
pub use lock::LibraryLock;
pub(crate) use manager::remove_plain_copies;
pub use manager::{DiscoveredLibrary, LibraryManager};
pub use sharing::{LibraryProtection, SharingDenied, SharingGate, SharingPolicy};

/// Filename for the library database
pub(crate) const LIBRARY_DB_FILENAME: &str = "library.db";

use crate::infra::{
	db::Database,
	event::EventBus,
	job::manager::JobManager,
	sync::{SyncEventBus, TransactionManager},
};
use once_cell::sync::OnceCell;
use sea_orm::ConnectionTrait;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock as StdRwLock};
use tokio::sync::{Mutex, RwLock};
use tracing::{debug, info, warn};
use uuid::Uuid;

/// Where temporary readable copies of protected libraries live.
pub(crate) fn protected_cache_root(data_dir: &Path) -> PathBuf {
	data_dir.join("cache").join("protected")
}

/// Represents an open WingDrive library
pub struct Library {
	pub(crate) searches: crate::ops::search::job::SearchCache,
	pub(crate) recovery: crate::service::stale::StaleDetectionService,
	/// Root directory of the library (the .winglibrary folder)
	path: PathBuf,

	/// Library ID, copied out of the config so reading it never waits on the config lock
	id: Uuid,

	/// Library configuration
	config: Arc<RwLock<LibraryConfig>>,

	/// Core context for accessing system services
	core_context: Arc<crate::context::CoreContext>,

	/// Database connection
	db: Arc<Database>,

	/// Job manager for this library
	jobs: Arc<JobManager>,

	/// General event bus for UI, jobs, volume events, etc
	event_bus: Arc<EventBus>,

	/// Dedicated sync event bus (prevents starvation from high-volume events)
	sync_events: Arc<SyncEventBus>,

	/// Transaction manager for atomic writes + sync logging
	transaction_manager: Arc<TransactionManager>,

	/// Sync service for real-time synchronization (initialized after library creation)
	sync_service: OnceCell<Arc<crate::service::sync::SyncService>>,

	/// File sync service for cross-location file synchronization (initialized after library creation)
	pub(crate) manual_mirrors: crate::ops::sync::mirror::ManualMirrors,
	file_sync_service: OnceCell<Arc<crate::service::file_sync::FileSyncService>>,

	/// Source manager for archive data (emails, notes, etc.) - initialized lazily
	/// Set once by `init_source_manager`. A tokio cell so concurrent first calls
	/// wait for one initialization instead of copying adapters twice at once.
	source_manager: tokio::sync::OnceCell<Arc<crate::data::manager::SourceManager>>,

	/// Library-specific device cache (slug → UUID)
	/// Loaded from this library's devices table for per-library device resolution
	device_cache: Arc<StdRwLock<HashMap<String, Uuid>>>,

	/// Set when the library starts to close, and never taken back
	closed: tokio_util::sync::CancellationToken,

	/// Lock preventing concurrent access (wrapped in Mutex to allow explicit release during shutdown)
	_lock: std::sync::Mutex<Option<LibraryLock>>,
}

impl Library {
	/// Get the library ID
	pub fn id(&self) -> Uuid {
		self.id
	}

	/// Get the library name
	pub async fn name(&self) -> String {
		self.config.read().await.name.clone()
	}

	/// Get the library path
	pub fn path(&self) -> &Path {
		&self.path
	}

	/// Get the database
	pub fn db(&self) -> &Arc<Database> {
		&self.db
	}

	/// Whether the databases on disk need a password.
	///
	/// This library is open, so its content is readable either way.
	pub fn is_protected(&self) -> bool {
		self.db.password.is_some()
	}

	/// Decides whether content of this library may leave.
	pub fn sharing_gate(&self) -> SharingGate {
		SharingGate::new(self.is_protected(), self.config.clone())
	}

	/// What this open library is protected against.
	pub async fn protection(&self) -> LibraryProtection {
		let (sharing_policy, sharing_chosen) = self.sharing_gate().policy().await;
		LibraryProtection {
			library_id: self.id,
			name: self.name().await,
			path: self.path.clone(),
			encrypted_at_rest: self.is_protected(),
			unlocked: true,
			sharing_policy,
			sharing_chosen,
		}
	}

	/// Folder for temporary readable copies that belong to a feature's cache.
	///
	/// The copies of a protected library get a folder of their own, which goes
	/// away when it is locked and when the daemon starts.
	pub(crate) fn plain_cache_dir(&self, shared: PathBuf) -> PathBuf {
		if !self.is_protected() {
			return shared;
		}
		let name = shared.file_name().unwrap_or_default().to_os_string();
		protected_cache_root(&self.core_context.data_dir)
			.join(self.id.to_string())
			.join(name)
	}

	/// Get the general event bus (for UI, jobs, volumes, etc)
	pub fn event_bus(&self) -> &Arc<EventBus> {
		&self.event_bus
	}

	/// Get the dedicated sync event bus
	pub fn sync_events(&self) -> &Arc<SyncEventBus> {
		&self.sync_events
	}

	/// Get the job manager
	pub fn jobs(&self) -> &Arc<JobManager> {
		&self.jobs
	}

	/// Get the transaction manager
	pub fn transaction_manager(&self) -> &Arc<TransactionManager> {
		&self.transaction_manager
	}

	/// Get the sync service
	pub fn sync_service(&self) -> Option<&Arc<crate::service::sync::SyncService>> {
		self.sync_service.get()
	}

	/// Get the file sync service
	pub fn file_sync_service(&self) -> Option<&Arc<crate::service::file_sync::FileSyncService>> {
		self.file_sync_service.get()
	}

	/// Get the source manager (for archive data)
	pub fn source_manager(&self) -> Option<&Arc<crate::data::manager::SourceManager>> {
		self.source_manager.get()
	}

	/// Initialize the source manager (called during library setup)
	pub async fn init_source_manager(self: &Arc<Self>) -> Result<()> {
		// Queries call this lazily and the UI sends several at once. Two
		// initializations used to copy the bundled adapters over each other while
		// the other read them, so an adapter.toml was parsed half written.
		self.source_manager
			.get_or_try_init(|| async {
				let installed =
					crate::ops::adapters::store::installed_dir(&self.core_context.data_dir);
				let source_manager = crate::data::manager::SourceManager::with_pool_options(
					self.path.clone(),
					installed,
					self.core_context.key_manager.clone(),
					self.id(),
					self.db
						.password
						.as_ref()
						.map(crate::infra::db::cipher::keyed_pool)
						.unwrap_or_default(),
				)
				.await
				.map_err(|e| {
					LibraryError::Other(format!("Failed to create source manager: {e}"))
				})?;
				source_manager.screen_pending();
				debug!("Source manager initialized for library {}", self.id());
				Ok::<_, LibraryError>(Arc::new(source_manager))
			})
			.await?;

		Ok(())
	}

	/// Initialize the file sync service (called during library setup)
	pub fn init_file_sync_service(self: &Arc<Self>) -> Result<()> {
		if self.file_sync_service.get().is_some() {
			warn!(
				"File sync service already initialized for library {}",
				self.id()
			);
			return Ok(());
		}

		let file_sync_service = crate::service::file_sync::FileSyncService::new(self.clone());

		self.file_sync_service
			.set(Arc::new(file_sync_service))
			.map_err(|_| {
				LibraryError::Other("File sync service already initialized".to_string())
			})?;

		debug!("File sync service initialized for library {}", self.id());

		Ok(())
	}

	/// Get core context
	pub fn core_context(&self) -> &Arc<crate::context::CoreContext> {
		&self.core_context
	}

	/// The device that opened this library.
	///
	/// Lookups take it from here and not from `get_current_device_id`, which is the device of
	/// the last core that started in the process.
	pub fn this_device(&self) -> Uuid {
		self.core_context
			.device_manager
			.device_id()
			.unwrap_or_else(|_| crate::device::get_current_device_id())
	}

	/// Initialize the sync service (called during library setup)
	#[cfg_attr(test, allow(dead_code))] // Exposed for integration tests
	pub async fn init_sync_service(
		&self,
		device_id: Uuid,
		network: Arc<dyn crate::infra::sync::NetworkTransport>,
	) -> Result<()> {
		if self.sync_service.get().is_some() {
			warn!(
				"Sync service already initialized for library {}, cannot replace transport. Transport: {}",
				self.id(),
				self.sync_service.get().unwrap().peer_sync().transport_name()
			);
			return Ok(());
		}

		// Before a peer can send a grant that this library forgot was revoked.
		self.public_shares().reconcile().await.map_err(|e| {
			LibraryError::Other(format!("Failed to check the public shares: {}", e))
		})?;

		let sync_service =
			crate::service::sync::SyncService::new_from_library(self, device_id, network)
				.await
				.map_err(|e| {
					LibraryError::Other(format!("Failed to create sync service: {}", e))
				})?;

		self.sync_service
			.set(Arc::new(sync_service))
			.map_err(|_| LibraryError::Other("Sync service already initialized".to_string()))?;

		// Start the sync service
		if let Some(service) = self.sync_service.get() {
			use crate::service::Service;
			service
				.start()
				.await
				.map_err(|e| LibraryError::Other(format!("Failed to start sync service: {}", e)))?;
		}

		// Ensure current device is synced as shared resource (one-time migration)
		// This handles the transition from device-owned to shared sync for existing devices
		self.ensure_device_synced_as_shared(device_id).await?;

		self.public_shares().announce_pending().await.map_err(|e| {
			LibraryError::Other(format!("Failed to announce the public shares: {}", e))
		})?;

		Ok(())
	}

	/// Ensure the current device is synced as a shared resource
	/// This is called once during sync initialization to handle migration from device-owned to shared sync
	async fn ensure_device_synced_as_shared(&self, device_id: Uuid) -> Result<()> {
		use crate::infra::db::entities;
		use crate::infra::sync::ChangeType;
		use sea_orm::{ColumnTrait, EntityTrait, QueryFilter};

		// Find the current device in the database
		let device = entities::device::Entity::find()
			.filter(entities::device::Column::Uuid.eq(device_id))
			.one(self.db().conn())
			.await
			.map_err(|e| LibraryError::Other(format!("Failed to query device: {}", e)))?;

		if let Some(device_model) = device {
			// Sync the device record as a shared resource
			// This ensures it will propagate to all other devices in the library
			self.sync_model(&device_model, ChangeType::Insert)
				.await
				.map_err(|e| {
					LibraryError::Other(format!("Failed to sync device as shared resource: {}", e))
				})?;

			info!(
				"Synced device {} as shared resource for library {}",
				device_id,
				self.id()
			);
		}

		Ok(())
	}

	/// Get a copy of the current configuration
	pub async fn config(&self) -> LibraryConfig {
		self.config.read().await.clone()
	}

	/// Update library configuration
	pub async fn update_config<F>(&self, f: F) -> Result<()>
	where
		F: FnOnce(&mut LibraryConfig),
	{
		let mut config = self.config.write().await;
		let mut next = config.clone();
		f(&mut next);
		next.updated_at = crate::timestamp::Timestamp::now();
		next.save(&self.path.join("library.json")).await?;
		*config = next;

		Ok(())
	}

	/// Reload library configuration from disk
	pub async fn reload_config(&self) -> Result<()> {
		let config_path = self.path.join("library.json");
		// Read under the lock: an update that lands in between must not be undone.
		let mut current_config = self.config.write().await;
		let json = tokio::fs::read_to_string(config_path).await?;
		*current_config = serde_json::from_str(&json)?;

		// Note: Cannot call self.id() here as we still hold the write lock
		// The caller should log this if needed

		Ok(())
	}

	/// Save library configuration to disk
	pub async fn save_config(&self, config: &LibraryConfig) -> Result<()> {
		config.save(&self.path.join("library.json")).await
	}

	/// Load device cache from library database
	/// Returns HashMap of device_slug → device_uuid for all devices in this library
	pub(crate) async fn load_device_cache_from_db(
		db: &crate::infra::db::Database,
	) -> Result<HashMap<String, Uuid>> {
		use crate::infra::db::entities;
		use sea_orm::EntityTrait;

		let devices = entities::device::Entity::find()
			.all(db.conn())
			.await
			.map_err(|e| LibraryError::Other(format!("Failed to load devices: {}", e)))?;

		device_names::look_for_own_slug(devices.iter().map(|d| (d.uuid, d.slug.as_str())));
		let cache: HashMap<String, Uuid> = devices.into_iter().map(|d| (d.slug, d.uuid)).collect();
		for (slug, id) in &cache {
			crate::device::remember_device_slug(slug, *id);
		}

		debug!("Loaded {} devices into library cache", cache.len());

		Ok(cache)
	}

	/// Resolve device slug to UUID within this library
	/// Checks current device first, then library's device cache
	pub fn resolve_device_slug(&self, slug: &str) -> Option<Uuid> {
		// Priority 1: Check if it's the current device
		let current_device_id = crate::device::get_current_device_id();
		let current_device_slug = crate::device::get_current_device_slug();

		if slug == current_device_slug {
			return Some(current_device_id);
		}

		// Paths name a device by its UUID when its slug would mean another one here.
		if let Ok(device_id) = Uuid::parse_str(slug) {
			return Some(device_id);
		}

		// The slug that two members have. A path with it was made before this device knew that,
		// for its own files, and must not become one of the other device.
		if crate::device::is_addressed_by_id() && slug == crate::device::own_slug() {
			return None;
		}

		// Priority 2: Check library's device cache
		if let Ok(cache) = self.device_cache.read() {
			if let Some(device_id) = cache.get(slug).copied() {
				return Some(device_id);
			}
		}

		// The registry below cannot be read while a device connects, and a copy that
		// starts in that moment must find its device.
		if let Some(device_id) = self.core_context.device_manager.resolve_by_slug(slug) {
			return Some(device_id);
		}

		// Priority 3: Fall back to paired devices from networking layer
		// This allows file transfers between paired devices even if they're not in the library DB
		if let Ok(networking_guard) = self.core_context.networking.try_read() {
			if let Some(networking) = networking_guard.as_ref() {
				if let Ok(registry) = networking.device_registry().try_read() {
					// Check all devices in the registry for a matching slug
					for (device_id, state) in registry.get_all_devices() {
						let device_info = match state {
							crate::service::network::device::DeviceState::Paired {
								info, ..
							}
							| crate::service::network::device::DeviceState::Connected {
								info,
								..
							}
							| crate::service::network::device::DeviceState::Disconnected {
								info,
								..
							} => Some(info),
							_ => None,
						};

						if let Some(info) = device_info {
							if info.device_slug == slug {
								return Some(device_id);
							}
						}
					}
				}
			}
		}

		// A paired device outside the library that shares a slug has a name of its own here.
		self.core_context.device_manager.resolve_by_slug(slug)
	}

	/// Reload device cache from database
	/// Called after device changes (e.g., sync updates, device registration)
	pub async fn reload_device_cache(&self) -> Result<()> {
		let new_cache = Self::load_device_cache_from_db(&self.db).await?;

		let mut cache = self
			.device_cache
			.write()
			.map_err(|_| LibraryError::Other("Device cache lock poisoned".to_string()))?;

		debug!(
			"Reloading device cache for library {}: {} devices",
			self.id(),
			new_cache.len()
		);
		*cache = new_cache;

		Ok(())
	}

	/// Add or update device in cache
	/// Called when device joins/updates via sync
	pub fn cache_device(&self, slug: String, device_id: Uuid) -> Result<()> {
		let mut cache = self
			.device_cache
			.write()
			.map_err(|_| LibraryError::Other("Device cache lock poisoned".to_string()))?;
		cache.insert(slug.clone(), device_id);
		debug!(
			"Cached device in library {}: {} -> {}",
			self.id(),
			slug,
			device_id
		);
		Ok(())
	}

	/// Adds the devices that the library has now to the cache.
	pub(crate) fn cache_devices(&self, devices: impl Iterator<Item = (String, Uuid)>) {
		if let Ok(mut cache) = self.device_cache.write() {
			cache.extend(devices);
		}
	}

	/// Ensure slug is unique within existing slugs
	/// Appends -2, -3, etc. if collision detected (like VolumeManager does)
	pub fn ensure_unique_slug(base_slug: &str, existing_slugs: &[String]) -> String {
		let mut candidate = base_slug.to_string();
		let mut counter = 2;

		while existing_slugs.contains(&candidate) {
			candidate = format!("{}-{}", base_slug, counter);
			counter += 1;

			if counter > 1000 {
				// Fallback: use UUID suffix if too many collisions
				let uuid_suffix = Uuid::new_v4()
					.to_string()
					.split('-')
					.next()
					.unwrap()
					.to_string();
				return format!("{}-{}", base_slug, uuid_suffix);
			}
		}

		candidate
	}

	/// Get the thumbnail directory for this library
	pub fn thumbnails_dir(&self) -> PathBuf {
		self.path.join("thumbnails")
	}

	/// Get the job logs directory for this library
	pub fn job_logs_dir(&self) -> PathBuf {
		self.path.join("logs")
	}

	/// Get the path for a specific thumbnail with size
	pub fn thumbnail_path(&self, cas_id: &str, size: u32) -> PathBuf {
		if cas_id.len() < 4 {
			// Fallback for short IDs
			return self
				.thumbnails_dir()
				.join(format!("{}_{}.webp", cas_id, size));
		}

		// Two-level sharding based on first four characters
		let shard1 = &cas_id[0..2];
		let shard2 = &cas_id[2..4];

		self.thumbnails_dir()
			.join(shard1)
			.join(shard2)
			.join(format!("{}_{}.webp", cas_id, size))
	}

	/// Get the path for any thumbnail size (legacy compatibility)
	pub fn thumbnail_path_legacy(&self, cas_id: &str) -> PathBuf {
		self.thumbnail_path(cas_id, 256) // Default to 256px
	}

	/// Save a thumbnail with specific size
	pub async fn save_thumbnail(&self, cas_id: &str, size: u32, data: &[u8]) -> Result<()> {
		let path = self.thumbnail_path(cas_id, size);

		// Ensure parent directory exists
		if let Some(parent) = path.parent() {
			tokio::fs::create_dir_all(parent).await?;
		}

		// Write thumbnail
		tokio::fs::write(path, data).await?;

		Ok(())
	}

	/// Check if a thumbnail exists for a specific size
	pub async fn has_thumbnail(&self, cas_id: &str, size: u32) -> bool {
		tokio::fs::metadata(self.thumbnail_path(cas_id, size))
			.await
			.is_ok()
	}

	/// Shutdown the library, gracefully stopping all jobs
	pub async fn shutdown(&self) -> Result<()> {
		self.close().await?;

		// Save config to ensure any updates are persisted. A failure is reported
		// at the end, because the lock has to go either way.
		let saved = {
			let config = self.config.read().await;
			self.save_config(&config).await
		};

		// Explicitly release the lock to ensure the lock file is removed
		// even if there are lingering Arc references to the Library
		if let Some(mut lock) = self.take_lock() {
			lock.release();
			debug!("Library lock explicitly released during shutdown");
		}

		saved
	}

	/// Ends what works on the library in the background. The library itself stays in
	/// memory for as long as somebody has it, and its databases do not.
	pub(crate) fn closed(&self) -> &tokio_util::sync::CancellationToken {
		&self.closed
	}

	/// `None` once the library is closed.
	fn take_lock(&self) -> Option<LibraryLock> {
		self._lock.lock().ok()?.take()
	}

	/// Stops everything that works on the library and closes its databases.
	///
	/// The lock stays, for as long as the caller still changes files in the folder.
	async fn close(&self) -> Result<()> {
		self.closed.cancel();
		self.manual_mirrors.shutdown().await;
		if let Err(error) = crate::service::Service::stop(&self.recovery).await {
			tracing::warn!(%error, "Could not close recovery session");
		}
		debug!("Shutting down library {}", self.id());

		// Stop sync service
		if let Some(sync_service) = self.sync_service() {
			use crate::service::Service;
			if let Err(e) = sync_service.stop().await {
				warn!("Error stopping sync service: {}", e);
			}
		}

		// Shutdown the job manager, which will pause all running jobs
		self.jobs.shutdown().await?;

		if let Some(sync_service) = self.sync_service() {
			sync_service.close_log().await;
		}

		// The archive databases use the library password too.
		if let Some(sources) = self.source_manager() {
			if tokio::time::timeout(std::time::Duration::from_secs(5), sources.stop())
				.await
				.is_err()
			{
				warn!("Timed out closing the archive registry");
			}
		}

		// Close library database connection properly
		debug!("Closing library database connection");

		// First, checkpoint the WAL file to merge it back into the main database
		use sea_orm::{ConnectionTrait, Statement};
		if let Err(e) = self
			.db
			.as_ref()
			.conn()
			.execute_raw(Statement::from_string(
				sea_orm::DatabaseBackend::Sqlite,
				"PRAGMA wal_checkpoint(TRUNCATE)",
			))
			.await
		{
			warn!("Failed to checkpoint WAL file: {}", e);
		} else {
			debug!("WAL file checkpointed successfully");
		}

		if let Err(e) = crate::infra::db::close_with_timeout(self.db.as_ref().conn().clone()).await
		{
			warn!("Failed to close library database connection: {}", e);
		} else {
			debug!("Library database connection closed successfully");
		}

		// Clear device cache from DeviceManager
		if let Err(e) = self.core_context.device_manager.clear_paired_device_cache() {
			warn!("Failed to clear paired device cache: {}", e);
		}

		Ok(())
	}

	/// Delete the library, including all data
	///
	/// The lock stays until the last file is gone. A second daemon that got in
	/// earlier would open a library whose files disappear.
	pub async fn delete(&self) -> Result<bool> {
		self.close().await?;
		let Some(lock) = self.take_lock() else {
			return Err(LibraryError::NotFound(self.id().to_string()));
		};
		if tokio::fs::metadata(self.path()).await.is_err() {
			return Ok(false);
		}

		// Config updates and the statistics task write library.json under this
		// lock. A late one would make the folder look like a library again.
		let _config = self.config.write().await;
		folder::delete(self.path(), lock).await?;
		Ok(true)
	}

	/// Check if thumbnails exist for all specified sizes
	pub async fn has_all_thumbnails(&self, cas_id: &str, sizes: &[u32]) -> bool {
		for &size in sizes {
			if !self.has_thumbnail(cas_id, size).await {
				return false;
			}
		}
		true
	}

	/// Get thumbnail data for specific size
	pub async fn get_thumbnail(&self, cas_id: &str, size: u32) -> Result<Vec<u8>> {
		let path = self.thumbnail_path(cas_id, size);
		Ok(tokio::fs::read(path).await?)
	}

	/// Get the best available thumbnail (largest size available)
	pub async fn get_best_thumbnail(
		&self,
		cas_id: &str,
		preferred_sizes: &[u32],
	) -> Result<Option<(u32, Vec<u8>)>> {
		// Try sizes in descending order
		let mut sizes = preferred_sizes.to_vec();
		sizes.sort_by(|a, b| b.cmp(a));

		for &size in &sizes {
			if self.has_thumbnail(cas_id, size).await {
				let data = self.get_thumbnail(cas_id, size).await?;
				return Ok(Some((size, data)));
			}
		}

		Ok(None)
	}

	/// These thumbnails in the quality that this library is set to.
	pub(crate) async fn thumbnail_variants(
		&self,
		variants: Vec<crate::ops::media::thumbnail::ThumbnailVariantConfig>,
	) -> Vec<crate::ops::media::thumbnail::ThumbnailVariantConfig> {
		let quality = self.config().await.settings.thumbnail_quality;
		crate::ops::media::thumbnail::ThumbnailVariants::for_quality(variants, quality)
	}

	/// Start thumbnail generation job
	#[cfg(feature = "ffmpeg")]
	pub async fn generate_thumbnails(
		&self,
		entry_ids: Option<Vec<Uuid>>,
	) -> Result<crate::infra::job::handle::JobHandle> {
		use crate::ops::media::thumbnail::{ThumbnailJob, ThumbnailJobConfig};

		let mut config =
			ThumbnailJobConfig::from_sizes(self.config().await.settings.thumbnail_sizes.clone());
		config.variants = self.thumbnail_variants(config.variants).await;

		let job = if let Some(ids) = entry_ids {
			ThumbnailJob::for_entries(ids, config)
		} else {
			ThumbnailJob::new(config)
		};

		self.jobs()
			.dispatch(job)
			.await
			.map_err(|e| LibraryError::JobError(e))
	}

	/// Update library statistics
	pub async fn update_statistics<F>(&self, f: F) -> Result<()>
	where
		F: FnOnce(&mut LibraryStatistics),
	{
		self.update_config(|config| {
			f(&mut config.statistics);
			config.statistics.updated_at = crate::timestamp::Timestamp::now();
		})
		.await
	}

	/// Get cached statistics immediately (non-blocking)
	pub async fn get_statistics(&self) -> LibraryStatistics {
		// Get library info before any potential locking
		let library_id = self.id();
		let library_name = self.name().await;

		// Try to reload config from disk to get latest statistics
		if let Err(e) = self.reload_config().await {
			debug!(
				library_id = %library_id,
				library_name = %library_name,
				error = %e,
				"Failed to reload config from disk, using cached statistics"
			);
		} else {
			debug!(
				library_id = %library_id,
				"Reloaded library configuration from disk"
			);
		}

		let stats = self.config.read().await.statistics.clone();

		// Trigger non-blocking recalculation
		if let Err(e) = self.recalculate_statistics().await {
			debug!(
				library_id = %library_id,
				library_name = %library_name,
				error = %e,
				"Failed to trigger statistics recalculation"
			);
		}

		debug!(
			library_id = %library_id,
			library_name = %library_name,
			total_files = stats.total_files,
			total_size = stats.total_size,
			database_size = stats.database_size,
			updated_at = %stats.updated_at,
			"Retrieved library statistics"
		);

		stats
	}

	/// Calculate statistics directly from database (for queries)
	/// This is synchronous and queries the database directly for accurate real-time stats
	pub async fn calculate_statistics_for_query(&self) -> Result<LibraryStatistics> {
		let library_id = self.id();
		let library_name = self.name().await;

		debug!(
			library_id = %library_id,
			library_name = %library_name,
			"Calculating statistics from database for query"
		);

		let mut stats = Self::calculate_all_statistics_static(self.db(), &self.path).await?;
		stats.last_indexed = self.config.read().await.statistics.last_indexed;

		debug!(
			library_id = %library_id,
			library_name = %library_name,
			total_files = stats.total_files,
			total_size = stats.total_size,
			location_count = stats.location_count,
			tag_count = stats.tag_count,
			device_count = stats.device_count,
			total_capacity = stats.total_capacity,
			available_capacity = stats.available_capacity,
			"Completed database statistics calculation for query"
		);

		Ok(stats)
	}

	/// Trigger async statistics recalculation, which a closed library does not get
	pub async fn recalculate_statistics(&self) -> Result<()> {
		if self.closed.is_cancelled() {
			return Ok(());
		}
		let library_id = self.id();
		let library_name = self.name().await;
		let event_bus = self.event_bus.clone();
		let path = self.path().to_path_buf();
		let db = self.db().clone();
		let config = self.config.read().await.clone();
		let config_lock = Arc::clone(&self.config);
		let closed = self.closed.clone();

		debug!(
			library_id = %library_id,
			library_name = %library_name,
			"Starting async statistics recalculation for library"
		);

		// Spawn background task to calculate statistics
		tokio::spawn(async move {
			debug!(
				library_id = %library_id,
				library_name = %library_name,
				"Background statistics calculation task started"
			);

			if let Err(e) = Self::calculate_statistics_async_static(
				library_id,
				event_bus.clone(),
				path,
				db,
				config,
				config_lock,
				&closed,
			)
			.await
			{
				if closed.is_cancelled() {
					debug!(library_id = %library_id, error = %e, "Library closed during its statistics");
					return;
				}
				tracing::error!(
					library_id = %library_id,
					library_name = %library_name,
					error = %e,
					"Failed to calculate library statistics"
				);
			} else {
				// debug!(
				// 	library_id = %library_id,
				// 	library_name = %library_name,
				// 	"Background statistics calculation completed successfully"
				// );
			}
		});
		Ok(())
	}

	/// Calculate all statistics asynchronously (static version for background task)
	async fn calculate_statistics_async_static(
		library_id: Uuid,
		event_bus: Arc<EventBus>,
		path: PathBuf,
		db: Arc<Database>,
		mut config: LibraryConfig,
		config_lock: Arc<RwLock<LibraryConfig>>,
		closed: &tokio_util::sync::CancellationToken,
	) -> Result<()> {
		debug!(
			library_id = %library_id,
			library_name = %config.name,
			"Starting statistics calculation from database"
		);

		let mut stats = Self::calculate_all_statistics_static(&db, &path).await?;
		stats.updated_at = crate::timestamp::Timestamp::now();

		if let Err(e) = Self::refresh_location_totals(&db, &event_bus).await {
			if closed.is_cancelled() {
				return Err(e);
			}
			warn!(library_id = %library_id, error = %e, "Failed to refresh location totals");
		}

		debug!(
			library_id = %library_id,
			library_name = %config.name,
			total_files = stats.total_files,
			total_size = stats.total_size,
			location_count = stats.location_count,
			tag_count = stats.tag_count,
			device_count = stats.device_count,
			total_capacity = stats.total_capacity,
			available_capacity = stats.available_capacity,
			thumbnail_count = stats.thumbnail_count,
			database_size = stats.database_size,
			sidecar_count = stats.sidecar_count,
			sidecar_size = stats.sidecar_size,
			"Calculated library statistics"
		);

		// Write the live config, not the snapshot this task started from, and hold
		// the lock until it is on disk. A setting saved between the two would
		// otherwise be replaced by the older copy, sharing policy included.
		let config_path = path.join("library.json");
		{
			let mut cached_config = config_lock.write().await;
			// The folder may belong to another process by now.
			if closed.is_cancelled() {
				return Ok(());
			}
			cached_config.statistics = stats.clone();
			config = cached_config.clone();
			config.save(&config_path).await?;
		}

		debug!(
			library_id = %library_id,
			library_name = %config.name,
			config_path = %config_path.display(),
			"Saved updated statistics to library.json"
		);

		// Emit ResourceChanged event for normalizedCache using EventEmitter trait
		let library = crate::domain::Library::from_config(&config, path.clone());
		use crate::domain::resource::EventEmitter;
		if let Err(e) = library.emit_changed(&event_bus) {
			warn!(
				library_id = %library_id,
				error = %e,
				"Failed to emit library ResourceChanged event"
			);
		}

		// Also emit the legacy event for backwards compatibility
		event_bus.emit(crate::infra::event::Event::LibraryStatisticsUpdated {
			library_id,
			statistics: stats,
		});

		debug!(
			library_id = %library_id,
			library_name = %config.name,
			"Statistics calculation and save completed successfully, events emitted"
		);

		Ok(())
	}

	/// Calculate all statistics from database (static version)
	async fn calculate_all_statistics_static(
		db: &Arc<Database>,
		path: &PathBuf,
	) -> Result<LibraryStatistics> {
		let db_conn = db.conn();

		debug!("Starting file statistics calculation");
		// Calculate file count and total size
		let (total_files, total_size) = Self::calculate_file_statistics_static(&db_conn).await?;
		debug!(
			total_files = total_files,
			total_size = total_size,
			"Completed file statistics calculation"
		);

		debug!("Starting location count calculation");
		// Calculate location count
		let location_count = Self::calculate_location_count_static(&db_conn).await?;
		debug!(
			location_count = location_count,
			"Completed location count calculation"
		);

		debug!("Starting tag count calculation");
		// Calculate tag count
		let tag_count = Self::calculate_tag_count_static(&db_conn).await?;
		debug!(tag_count = tag_count, "Completed tag count calculation");

		debug!("Starting device count calculation");
		// Calculate device count
		let device_count = Self::calculate_device_count_static(&db_conn).await?;
		debug!(
			device_count = device_count,
			"Completed device count calculation"
		);

		debug!("Starting unique content count calculation");
		// Calculate unique content count
		let unique_content_count = Self::calculate_unique_content_count_static(&db_conn).await?;
		debug!(
			unique_content_count = unique_content_count,
			"Completed unique content count calculation"
		);

		debug!("Starting content kind counts update");
		// Update content kind counts
		if let Err(e) = Self::update_content_kind_counts_static(&db_conn).await {
			warn!(
				error = %e,
				"Failed to update content kind counts"
			);
		} else {
			debug!("Completed content kind counts update");
		}

		debug!("Starting volume capacity calculation");
		// Calculate volume capacity
		let (total_capacity, available_capacity) =
			Self::calculate_volume_capacity_static(&db_conn).await?;
		debug!(
			total_capacity = total_capacity,
			available_capacity = available_capacity,
			"Completed volume capacity calculation"
		);

		debug!("Starting thumbnail count calculation");
		// Calculate thumbnail count
		let thumbnail_count = Self::calculate_thumbnail_count_static(path).await?;
		debug!(
			thumbnail_count = thumbnail_count,
			"Completed thumbnail count calculation"
		);

		debug!("Starting database size calculation");
		// Calculate database size
		let database_size = Self::calculate_database_size_static(path).await?;
		debug!(
			database_size = database_size,
			"Completed database size calculation"
		);

		debug!("Starting sidecar statistics calculation");
		// Calculate sidecar statistics
		let (sidecar_count, sidecar_size) = Self::calculate_sidecar_statistics_static(path).await?;
		debug!(
			sidecar_count = sidecar_count,
			sidecar_size = sidecar_size,
			"Completed sidecar statistics calculation"
		);

		let browsed_file_count = Self::calculate_browsed_file_count(&db_conn).await?;

		Ok(LibraryStatistics {
			total_files,
			total_size,
			location_count,
			tag_count,
			device_count,
			unique_content_count,
			total_capacity,
			available_capacity,
			thumbnail_count,
			database_size,
			sidecar_count,
			sidecar_size,
			browsed_file_count,
			last_indexed: None, // Will be preserved from existing config
			updated_at: crate::timestamp::Timestamp::now(),
		})
	}

	// Static versions of calculation methods for background tasks

	/// Calculate file statistics from database (static version)
	async fn calculate_file_statistics_static(
		db: &sea_orm::DatabaseConnection,
	) -> Result<(u64, u64)> {
		use crate::infra::db::entities::entry;
		use sea_orm::{ColumnTrait, EntityTrait, QueryFilter, QuerySelect};

		debug!("Starting file statistics calculation");

		// The size of an outer location already includes the ones nested in it.
		debug!("Fetching location root entry IDs");
		let location_root_entry_ids = crate::location::nesting::outermost_roots(db).await?;
		debug!(
			location_count = location_root_entry_ids.len(),
			"Found the outermost locations"
		);

		if location_root_entry_ids.is_empty() {
			debug!("No locations found, returning zero file statistics");
			return Ok((0, 0));
		}

		// Calculate total size by summing aggregate_size of location root entries
		debug!("Calculating total size from location root aggregate sizes");
		let total_size_result = entry::Entity::find()
			.filter(entry::Column::Id.is_in(location_root_entry_ids.clone()))
			.select_only()
			.column_as(entry::Column::AggregateSize.sum(), "total_size")
			.into_tuple::<Option<i64>>()
			.one(db)
			.await?;

		// Calculate file count by counting ALL files in the library
		debug!("Calculating file count from all file entries");
		let file_count_result = entry::Entity::find()
			.filter(entry::Column::Kind.eq(0)) // Files only
			.select_only()
			.column_as(entry::Column::Id.count(), "file_count")
			.into_tuple::<Option<i64>>()
			.one(db)
			.await?;

		let total_size = total_size_result.unwrap_or(Some(0)).unwrap_or(0) as u64;
		let file_count = file_count_result.unwrap_or(Some(0)).unwrap_or(0) as u64;
		let result = (file_count, total_size);

		debug!(
			file_count = result.0,
			total_size = result.1,
			"Completed file statistics calculation"
		);
		Ok(result)
	}

	/// Calculate location count (static version)
	async fn calculate_location_count_static(db: &sea_orm::DatabaseConnection) -> Result<u32> {
		use crate::infra::db::entities::location;
		use sea_orm::{EntityTrait, PaginatorTrait, QuerySelect, QueryTrait, Select};

		debug!("Executing location count query");
		let count = location::Entity::find().count(db).await?;
		debug!(
			location_count = count,
			"Location count query completed successfully"
		);
		Ok(count as u32)
	}

	/// Calculate tag count (static version)
	async fn calculate_tag_count_static(db: &sea_orm::DatabaseConnection) -> Result<u32> {
		use crate::infra::db::entities::tag;
		use sea_orm::{EntityTrait, PaginatorTrait, QuerySelect, QueryTrait, Select};

		debug!("Executing tag count query");
		let count = tag::Entity::find().count(db).await?;
		debug!(tag_count = count, "Tag count query completed successfully");
		Ok(count as u32)
	}

	/// Calculate device count (static version)
	async fn calculate_device_count_static(db: &sea_orm::DatabaseConnection) -> Result<u32> {
		use crate::infra::db::entities::device;
		use sea_orm::{EntityTrait, PaginatorTrait, QuerySelect, QueryTrait, Select};

		debug!("Executing device count query");
		let count = device::Entity::find().count(db).await?;
		debug!(
			device_count = count,
			"Device count query completed successfully"
		);
		Ok(count as u32)
	}

	/// Calculate unique content count (static version)
	async fn calculate_unique_content_count_static(
		db: &sea_orm::DatabaseConnection,
	) -> Result<u64> {
		use crate::infra::db::entities::content_identity;
		use sea_orm::{EntityTrait, PaginatorTrait};

		debug!("Executing unique content count query");
		let count = content_identity::Entity::find().count(db).await?;
		debug!(
			unique_content_count = count,
			"Unique content count query completed successfully"
		);
		Ok(count)
	}

	/// Update file counts for each content kind in the content_kinds table (static version)
	async fn update_content_kind_counts_static(db: &sea_orm::DatabaseConnection) -> Result<()> {
		use sea_orm::Statement;

		debug!("Starting content kind counts update");

		// One grouped scan avoids a write lock across one full scan per kind.
		let rows_affected = db
			.execute_raw(Statement::from_string(
				sea_orm::DbBackend::Sqlite,
				r#"
					WITH counts AS MATERIALIZED (
						SELECT i.kind_id, COUNT(*) AS n
						FROM entries e
						JOIN content_identities i ON i.id = e.content_id
						WHERE e.kind = 0
						GROUP BY i.kind_id
					)
					UPDATE content_kinds
					SET file_count = COALESCE(
						(SELECT n FROM counts WHERE kind_id = content_kinds.id), 0
					)
				"#
				.to_owned(),
			))
			.await?
			.rows_affected();

		debug!(
			rows_affected = rows_affected,
			"Updated content kind file counts"
		);

		debug!("Content kind counts update completed");
		Ok(())
	}

	/// Calculate volume capacity (total and available) across all volumes (static version)
	/// Only counts user-relevant volumes (Primary, UserData, External, Secondary)
	/// Excludes system volumes (VM, Recovery, Preboot, etc.)
	/// Excludes volumes that are subpaths of other volumes (e.g., /System/Volumes/Data/home inside /System/Volumes/Data)
	/// Recounts files and bytes under every location, so its totals follow
	/// watcher changes, copies and extractions instead of only full scans.
	/// Rows that changed are saved and announced to clients.
	async fn refresh_location_totals(db: &Arc<Database>, event_bus: &Arc<EventBus>) -> Result<()> {
		use crate::infra::db::entities::location;
		use sea_orm::{ActiveModelTrait, ActiveValue::Set, EntityTrait};

		let conn = db.conn();
		let mut changed = Vec::new();
		for model in location::Entity::find().all(conn).await? {
			let Some(root) = model.entry_id else {
				continue;
			};
			let (files, bytes) = crate::location::nesting::totals(conn, root).await?;
			if files == model.total_file_count && bytes == model.total_byte_size {
				continue;
			}
			let uuid = model.uuid;
			let mut active: location::ActiveModel = model.into();
			active.total_file_count = Set(files);
			active.total_byte_size = Set(bytes);
			active.update(conn).await?;
			changed.push(uuid);
		}
		if !changed.is_empty() {
			if let Err(e) =
				crate::domain::ResourceManager::new(Arc::new(conn.clone()), event_bus.clone())
					.emit_resource_events("location", changed)
					.await
			{
				warn!(error = %e, "Failed to emit location resource events");
			}
		}
		Ok(())
	}

	/// Files counted by the last browse index of every volume. A volume
	/// mounted inside another indexed one on the same device is already part
	/// of that index, so only the outermost one counts.
	async fn calculate_browsed_file_count(db: &sea_orm::DatabaseConnection) -> Result<u64> {
		use crate::infra::db::entities::volume;
		use sea_orm::{ColumnTrait, EntityTrait, QueryFilter};

		let volumes = volume::Entity::find()
			.filter(volume::Column::LastIndexedAt.is_not_null())
			.all(db)
			.await?;
		Ok(outermost_browsed_total(volumes.into_iter().filter_map(
			|v| Some((v.device_id, v.mount_point?, v.total_file_count?)),
		)))
	}

	async fn calculate_volume_capacity_static(
		db: &sea_orm::DatabaseConnection,
	) -> Result<(u64, u64)> {
		use crate::infra::db::entities::volume;
		use sea_orm::{EntityTrait, QueryTrait};

		debug!("Executing volume capacity query");
		let volumes = volume::Entity::find().all(db).await?;

		// First pass: filter to user-visible volumes
		let mut user_volumes: Vec<_> = volumes
			.into_iter()
			.filter(|vol| {
				let volume_type = vol.volume_type.as_deref().unwrap_or("Unknown");
				matches!(
					volume_type,
					"Primary" | "UserData" | "External" | "Secondary"
				)
			})
			// Drop volumes the user can't see. Honor the persisted flag *and*
			// re-check the current platform visibility rules so stale DB rows
			// (created before the filter logic existed) don't inflate the
			// library's reported capacity. Without this, every ZFS dataset on
			// a TrueNAS pool gets counted even though they share storage.
			.filter(|vol| {
				vol.is_user_visible.unwrap_or(true)
					&& !vol
						.mount_point
						.as_deref()
						.map(std::path::Path::new)
						.map(crate::volume::utils::should_hide_by_mount_path)
						.unwrap_or(false)
			})
			.collect();

		// Deduplicate by fingerprint first (same physical volume tracked multiple times)
		let mut seen_fingerprints = std::collections::HashSet::new();
		user_volumes.retain(|v| seen_fingerprints.insert(v.fingerprint.clone()));

		// Sort by mount point length (shorter first) to detect parent volumes first
		user_volumes.sort_by_key(|v| v.mount_point.as_ref().map(|m| m.len()).unwrap_or(0));

		let mut total_capacity = 0u64;
		let mut available_capacity = 0u64;
		let mut counted_volumes = 0;
		let mut excluded_by_subpath = 0;

		let mut counted_mount_points: Vec<(Uuid, String)> = Vec::new();

		for vol in user_volumes {
			let mount_point = match &vol.mount_point {
				Some(mp) => mp,
				None => continue,
			};

			// Check if this volume's mount point is a subpath of any already-counted volume on the SAME device
			// Use path-aware comparison to avoid false positives like "/Volumes/Seagate" matching "/Volumes/Seagate 20TB"
			let mount_path = std::path::Path::new(mount_point);
			let is_subpath = counted_mount_points
				.iter()
				.any(|(parent_device, parent_mount)| {
					vol.device_id == *parent_device
						&& mount_path.starts_with(std::path::Path::new(parent_mount))
						&& mount_point != parent_mount
				});

			if is_subpath {
				debug!(
					volume_type = vol.volume_type.as_deref().unwrap_or("Unknown"),
					mount_point = ?mount_point,
					device_id = ?vol.device_id,
					"Excluding volume: subpath of already-counted volume on same device"
				);
				excluded_by_subpath += 1;
				continue;
			}

			// Count this volume
			if let Some(capacity) = vol.total_capacity {
				total_capacity = total_capacity.saturating_add(capacity as u64);
				counted_volumes += 1;
				counted_mount_points.push((vol.device_id, mount_point.clone()));
				debug!(
					volume_type = vol.volume_type.as_deref().unwrap_or("Unknown"),
					mount_point = ?mount_point,
					capacity = capacity,
					fingerprint = vol.fingerprint,
					device_id = ?vol.device_id,
					"Counted volume"
				);
			}
			if let Some(available) = vol.available_capacity {
				available_capacity = available_capacity.saturating_add(available as u64);
			}
		}

		debug!(
			total_capacity = total_capacity,
			available_capacity = available_capacity,
			counted_volumes = counted_volumes,
			excluded_by_subpath = excluded_by_subpath,
			"Volume capacity query completed successfully"
		);

		Ok((total_capacity, available_capacity))
	}

	/// Calculate thumbnail count by scanning thumbnail directory (static version)
	async fn calculate_thumbnail_count_static(path: &PathBuf) -> Result<u64> {
		let thumbnails_dir = path.join("thumbnails");
		if !thumbnails_dir.exists() {
			return Ok(0);
		}

		let mut count = 0u64;
		let mut entries = tokio::fs::read_dir(&thumbnails_dir).await?;

		while let Some(entry) = entries.next_entry().await? {
			if entry.file_type().await?.is_dir() {
				// Recursively count files in subdirectories
				count += Self::count_files_recursive_static(entry.path()).await?;
			} else if entry.file_name().to_string_lossy().ends_with(".webp") {
				count += 1;
			}
		}

		Ok(count)
	}

	/// Count files recursively in a directory (static version)
	async fn count_files_recursive_static(path: std::path::PathBuf) -> Result<u64> {
		Box::pin(Self::count_files_recursive_static_impl(path)).await
	}

	async fn count_files_recursive_static_impl(path: std::path::PathBuf) -> Result<u64> {
		let mut count = 0u64;
		let mut entries = tokio::fs::read_dir(&path).await?;

		while let Some(entry) = entries.next_entry().await? {
			if entry.file_type().await?.is_dir() {
				count += Box::pin(Self::count_files_recursive_static_impl(entry.path())).await?;
			} else if entry.file_name().to_string_lossy().ends_with(".webp") {
				count += 1;
			}
		}

		Ok(count)
	}

	/// Calculate database file size (static version)
	async fn calculate_database_size_static(path: &PathBuf) -> Result<u64> {
		let db_path = path.join(LIBRARY_DB_FILENAME);
		if db_path.exists() {
			let metadata = tokio::fs::metadata(&db_path).await?;
			Ok(metadata.len())
		} else {
			Ok(0)
		}
	}

	/// Calculate sidecar statistics (static version)
	async fn calculate_sidecar_statistics_static(path: &PathBuf) -> Result<(u64, u64)> {
		let sidecars_dir = path.join("sidecars");
		let thumbnails_dir = path.join("thumbnails");

		let mut total_count = 0u64;
		let mut total_size = 0u64;

		// Count and size files in sidecars directory (new structure)
		if sidecars_dir.exists() {
			let (count, size) = Self::count_and_size_recursive_static(sidecars_dir).await?;
			total_count += count;
			total_size += size;
		}

		// Count and size files in thumbnails directory (legacy structure)
		if thumbnails_dir.exists() {
			let (count, size) = Self::count_and_size_recursive_static(thumbnails_dir).await?;
			total_count += count;
			total_size += size;
		}

		Ok((total_count, total_size))
	}

	/// Count files and sum their sizes recursively (static version)
	async fn count_and_size_recursive_static(path: PathBuf) -> Result<(u64, u64)> {
		Box::pin(Self::count_and_size_recursive_static_impl(path)).await
	}

	async fn count_and_size_recursive_static_impl(path: PathBuf) -> Result<(u64, u64)> {
		let mut count = 0u64;
		let mut size = 0u64;
		let mut entries = tokio::fs::read_dir(&path).await?;

		while let Some(entry) = entries.next_entry().await? {
			// Not sidecars yet, and they can disappear while this reads them.
			if entry.file_name() == crate::service::sidecar_manager::SCRATCH_DIR {
				continue;
			}
			let file_type = entry.file_type().await?;
			if file_type.is_dir() {
				let (sub_count, sub_size) =
					Box::pin(Self::count_and_size_recursive_static_impl(entry.path())).await?;
				count += sub_count;
				size += sub_size;
			} else if file_type.is_file() {
				count += 1;
				if let Ok(metadata) = entry.metadata().await {
					size += metadata.len();
				}
			}
		}

		Ok((count, size))
	}
}

// Note: Library does not implement Clone due to the exclusive lock
// Use Arc<Library> when you need shared access

/// Current library configuration version
pub const LIBRARY_CONFIG_VERSION: u32 = 2;

/// Library directory extension
pub use crate::branding::LIBRARY_EXTENSION;

/// Sum of browse-index file counts, skipping volumes mounted inside another
/// counted volume of the same device.
fn outermost_browsed_total(volumes: impl Iterator<Item = (Uuid, String, i64)>) -> u64 {
	let mut volumes: Vec<_> = volumes.collect();
	volumes.sort_by_key(|(_, mount, _)| mount.len());
	let mut counted: Vec<(Uuid, PathBuf)> = Vec::new();
	let mut total = 0u64;
	for (device, mount, files) in volumes {
		let mount = PathBuf::from(mount);
		if counted
			.iter()
			.any(|(d, outer)| *d == device && mount.starts_with(outer))
		{
			continue;
		}
		total += files.max(0) as u64;
		counted.push((device, mount));
	}
	total
}

#[cfg(test)]
mod browsed_total_tests {
	use super::*;

	#[test]
	fn nested_volumes_are_counted_once() {
		let (a, b) = (Uuid::new_v4(), Uuid::new_v4());
		let volumes = [
			(a, "/home".to_string(), 10),
			(a, "/".to_string(), 100),
			(b, "/home".to_string(), 7),
			(a, "/homework".to_string(), 1),
		];
		// "/homework" sits inside "/" as well; "/home" of another device counts.
		assert_eq!(outermost_browsed_total(volumes.into_iter()), 107);
	}
}
