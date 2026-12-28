//! Library manager - handles creation, opening, and discovery of libraries

use super::{
	config::{LibraryConfig, LibrarySettings, LibraryStatistics, ThumbnailMetadata},
	error::{LibraryError, Result},
	folder::{self, State},
	lock::LibraryLock,
	sharing::{effective, LibraryProtection},
	Library, LIBRARY_CONFIG_VERSION,
};

mod waiting;
use waiting::Waiting;

/// Legacy database filename (for migration)
const LEGACY_DB_FILENAME: &str = "database.db";

use super::LIBRARY_DB_FILENAME;
use crate::{
	context::CoreContext,
	device::DeviceManager,
	infra::{
		db::{close_with_timeout, entities, is_encrypted, Database},
		event::{Event, EventBus, LibraryCreationSource},
		job::manager::JobManager,
	},
	service::session::SessionStateService,
	volume::VolumeManager,
};

use notify::{Config, RecommendedWatcher, RecursiveMode, Watcher};
use once_cell::sync::OnceCell;
use sea_orm::{
	ActiveModelTrait, ColumnTrait, DatabaseConnection, EntityTrait, PaginatorTrait, QueryFilter,
};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::{mpsc, RwLock};
use tracing::{debug, error, info, warn};
use uuid::Uuid;

/// Information about a discovered library
#[derive(Debug, Clone)]
pub struct DiscoveredLibrary {
	/// Path to the library directory
	pub path: PathBuf,

	/// Library configuration
	pub config: LibraryConfig,

	/// Whether the library is currently locked
	pub is_locked: bool,
}

/// Manages all WingDrive libraries
pub struct LibraryManager {
	/// Currently open libraries
	libraries: Arc<RwLock<HashMap<Uuid, Arc<Library>>>>,

	/// Paths to search for libraries
	search_paths: Vec<PathBuf>,

	/// Event bus for library events
	event_bus: Arc<EventBus>,

	/// Dependencies needed from core
	// session: Arc<SessionStateService>,
	volume_manager: Arc<VolumeManager>,
	device_manager: Arc<DeviceManager>,

	/// Filesystem watcher for detecting library changes
	watcher: Arc<RwLock<Option<RecommendedWatcher>>>,

	/// Whether filesystem watching is active
	is_watching: Arc<RwLock<bool>>,

	/// The watcher's event loop, awaited by `stop_watching` so a debounced
	/// create cannot reopen a library after `close_all` has closed it.
	watcher_task: Arc<RwLock<Option<tokio::task::JoinHandle<()>>>>,

	/// Core context (needed for opening libraries on filesystem events)
	context: Arc<RwLock<Option<Arc<CoreContext>>>>,

	/// Library directories this process is creating, opening, closing or deleting.
	/// The directory watcher sees such a folder change and leaves it alone: opening
	/// a new one a second time runs the migrations twice on one database, and
	/// opening a closed one undoes what the user asked for. A finished change
	/// keeps the instant it finished, because the watcher's debounced event for
	/// the folder can land after that, so events older than it are skipped.
	changing: Arc<Mutex<HashMap<PathBuf, Option<std::time::Instant>>>>,

	/// Libraries that open here as soon as another process lets go of them.
	waiting: Arc<Waiting>,
}

/// Marks a library path as being changed by this process until dropped.
struct ChangeGuard {
	changing: Arc<Mutex<HashMap<PathBuf, Option<std::time::Instant>>>>,
	path: PathBuf,
}

impl Drop for ChangeGuard {
	fn drop(&mut self) {
		if let Ok(mut changing) = self.changing.lock() {
			changing.insert(self.path.clone(), Some(std::time::Instant::now()));
		}
	}
}

/// What a new library has in it before anybody can open it.
struct NewLibrary<'a> {
	id: Uuid,
	name: String,
	description: Option<String>,
	password: Option<&'a crate::infra::db::cipher::LibraryPassword>,
	/// The device that asked for a shared library. It comes before this one, which
	/// then sees when both have the same slug and renames itself.
	first_device: Option<entities::device::ActiveModel>,
	has_default_wing: bool,
}

impl LibraryManager {
	/// Create a new library manager
	pub fn new(
		event_bus: Arc<EventBus>,
		volume_manager: Arc<VolumeManager>,
		device_manager: Arc<DeviceManager>,
	) -> Self {
		// Default search paths
		let mut search_paths = vec![];

		// Add user's home directory
		if let Some(home) = dirs::home_dir() {
			search_paths.push(
				crate::branding::libraries_dir()
					.unwrap_or_else(|| home.join(crate::branding::APP_NAME).join("Libraries")),
			);
		}

		Self {
			libraries: Arc::new(RwLock::new(HashMap::new())),
			search_paths,
			event_bus,
			volume_manager,
			device_manager,
			watcher: Arc::new(RwLock::new(None)),
			is_watching: Arc::new(RwLock::new(false)),
			watcher_task: Arc::new(RwLock::new(None)),
			context: Arc::new(RwLock::new(None)),
			changing: Arc::new(Mutex::new(HashMap::new())),
			waiting: Default::default(),
		}
	}

	/// Create a new library manager with a specific libraries directory
	pub fn new_with_dir(
		libraries_dir: PathBuf,
		event_bus: Arc<EventBus>,
		volume_manager: Arc<VolumeManager>,
		device_manager: Arc<DeviceManager>,
	) -> Self {
		let search_paths = vec![libraries_dir];

		Self {
			libraries: Arc::new(RwLock::new(HashMap::new())),
			search_paths,
			event_bus,
			volume_manager,
			device_manager,
			watcher: Arc::new(RwLock::new(None)),
			is_watching: Arc::new(RwLock::new(false)),
			watcher_task: Arc::new(RwLock::new(None)),
			context: Arc::new(RwLock::new(None)),
			changing: Arc::new(Mutex::new(HashMap::new())),
			waiting: Default::default(),
		}
	}

	/// Add a search path for libraries
	pub fn add_search_path(&mut self, path: PathBuf) {
		if !self.search_paths.contains(&path) {
			self.search_paths.push(path);
		}
	}

	/// Create a new library
	pub async fn create_library(
		&self,
		name: impl Into<String>,
		location: Option<PathBuf>,
		context: Arc<CoreContext>,
	) -> Result<Arc<Library>> {
		self.create_library_with_password(name, location, context, None)
			.await
	}

	pub async fn create_library_with_password(
		&self,
		name: impl Into<String>,
		location: Option<PathBuf>,
		context: Arc<CoreContext>,
		password: Option<&crate::infra::db::cipher::LibraryPassword>,
	) -> Result<Arc<Library>> {
		if let Some(secret) = password {
			secret.validate()?;
		}
		self.create_library_internal(name, location, context, true, password)
			.await
	}

	/// Create a library without auto-initializing sync (for testing)
	pub async fn create_library_no_sync(
		&self,
		name: impl Into<String>,
		location: Option<PathBuf>,
		context: Arc<CoreContext>,
	) -> Result<Arc<Library>> {
		self.create_library_internal(name, location, context, false, None)
			.await
	}

	/// Create a shared library with a specific UUID (for library sync)
	///
	/// Used when a remote device requests this device to create a library
	/// with the same UUID for syncing purposes
	pub async fn create_library_with_id(
		&self,
		library_id: Uuid,
		name: impl Into<String>,
		description: Option<String>,
		context: Arc<CoreContext>,
	) -> Result<Arc<Library>> {
		let name = name.into();

		// Validate name
		if name.is_empty() {
			return Err(LibraryError::InvalidName(
				"Name cannot be empty".to_string(),
			));
		}
		self.refuse_known_id(library_id).await?;

		self.create_in(
			self.default_location(),
			NewLibrary {
				id: library_id,
				name,
				description,
				password: None,
				first_device: None,
				has_default_wing: false,
			},
			LibraryCreationSource::Manual,
			context,
		)
		.await
	}

	/// Create library with specific UUID and pre-register an initial device
	/// Used when creating a shared library - the requesting device is pre-registered
	/// so the current device can detect slug collisions and rename itself
	pub async fn create_library_with_id_and_initial_device(
		&self,
		library_id: Uuid,
		name: impl Into<String>,
		description: Option<String>,
		initial_device_id: Uuid,
		initial_device_name: String,
		initial_device_slug: String,
		initial_device_os: String,
		initial_device_os_version: Option<String>,
		initial_device_hardware_model: Option<String>,
		initial_device_cpu_model: Option<String>,
		initial_device_cpu_architecture: Option<String>,
		initial_device_cpu_cores_physical: Option<u32>,
		initial_device_cpu_cores_logical: Option<u32>,
		initial_device_cpu_frequency_mhz: Option<i64>,
		initial_device_memory_total_bytes: Option<i64>,
		initial_device_form_factor: Option<String>,
		initial_device_manufacturer: Option<String>,
		initial_device_gpu_models: Option<Vec<String>>,
		initial_device_boot_disk_type: Option<String>,
		initial_device_boot_disk_capacity_bytes: Option<i64>,
		initial_device_swap_total_bytes: Option<i64>,
		context: Arc<CoreContext>,
	) -> Result<Arc<Library>> {
		let name = name.into();

		// Validate name
		if name.is_empty() {
			return Err(LibraryError::InvalidName(
				"Name cannot be empty".to_string(),
			));
		}
		self.refuse_known_id(library_id).await?;

		use sea_orm::Set;

		let initial_device_model = entities::device::ActiveModel {
			id: sea_orm::ActiveValue::NotSet,
			uuid: Set(initial_device_id),
			name: Set(initial_device_name),
			slug: Set(initial_device_slug),
			os: Set(initial_device_os),
			os_version: Set(initial_device_os_version),
			hardware_model: Set(initial_device_hardware_model),
			cpu_model: Set(initial_device_cpu_model),
			cpu_architecture: Set(initial_device_cpu_architecture),
			cpu_cores_physical: Set(initial_device_cpu_cores_physical),
			cpu_cores_logical: Set(initial_device_cpu_cores_logical),
			cpu_frequency_mhz: Set(initial_device_cpu_frequency_mhz),
			memory_total_bytes: Set(initial_device_memory_total_bytes),
			form_factor: Set(initial_device_form_factor),
			manufacturer: Set(initial_device_manufacturer),
			gpu_models: Set(initial_device_gpu_models.map(|g| serde_json::json!(g))),
			boot_disk_type: Set(initial_device_boot_disk_type),
			boot_disk_capacity_bytes: Set(initial_device_boot_disk_capacity_bytes),
			swap_total_bytes: Set(initial_device_swap_total_bytes),
			network_addresses: Set(serde_json::json!([])),
			is_online: Set(false),
			last_seen_at: Set(crate::timestamp::Timestamp::now()),
			capabilities: Set(serde_json::json!({
				"indexing": true,
				"p2p": true,
				"volume_detection": true
			})),
			created_at: Set(crate::timestamp::Timestamp::now()),
			updated_at: Set(crate::timestamp::Timestamp::now()),
			sync_enabled: Set(true),
		};

		self.create_in(
			self.default_location(),
			NewLibrary {
				id: library_id,
				name,
				description,
				password: None,
				first_device: Some(initial_device_model),
				has_default_wing: true,
			},
			LibraryCreationSource::Sync,
			context,
		)
		.await
	}

	/// Where a library goes when the caller names no folder.
	pub(crate) fn default_location(&self) -> PathBuf {
		self.search_paths.first().cloned().unwrap_or_else(|| {
			crate::branding::libraries_dir().unwrap_or_else(|| PathBuf::from("."))
		})
	}

	/// Refuses to create a second library with the ID of one that exists.
	///
	/// A locked library is not in the list of open ones. A paired device that
	/// asks for its ID would otherwise get a new copy of it without a password.
	async fn refuse_known_id(&self, id: Uuid) -> Result<()> {
		if self.libraries.read().await.contains_key(&id) {
			return Err(LibraryError::AlreadyOpen(id));
		}
		match self
			.scan_for_libraries()
			.await?
			.into_iter()
			.find(|library| library.config.id == id)
		{
			Some(existing) => Err(LibraryError::AlreadyExists(existing.path)),
			None => Ok(()),
		}
	}

	async fn mark_changing(&self, path: &Path) -> ChangeGuard {
		let path = creation_key(path).await;
		self.changing
			.lock()
			.expect("changing set poisoned")
			.insert(path.clone(), None);
		ChangeGuard {
			changing: self.changing.clone(),
			path,
		}
	}

	/// Whether this process is changing the library folder, or was after `event`.
	async fn changed_here(&self, path: &Path, event: std::time::Instant) -> bool {
		let key = creation_key(path).await;
		self.changing
			.lock()
			.is_ok_and(|changing| match changing.get(&key) {
				Some(Some(done)) => *done >= event,
				Some(None) => true,
				None => false,
			})
	}

	/// Internal library creation with optional sync init
	async fn create_library_internal(
		&self,
		name: impl Into<String>,
		location: Option<PathBuf>,
		context: Arc<CoreContext>,
		auto_init_sync: bool,
		password: Option<&crate::infra::db::cipher::LibraryPassword>,
	) -> Result<Arc<Library>> {
		let name = name.into();

		// Validate name
		if name.is_empty() {
			return Err(LibraryError::InvalidName(
				"Name cannot be empty".to_string(),
			));
		}

		self.create_in(
			location.unwrap_or_else(|| self.default_location()),
			NewLibrary {
				id: Uuid::new_v4(),
				name,
				description: None,
				password,
				first_device: None,
				has_default_wing: true,
			},
			LibraryCreationSource::Manual,
			context,
		)
		.await
	}

	/// Creates a library in `base_path` and opens it.
	///
	/// This process has the library lock from the first file on, and the folder
	/// counts as a library only once it is complete. See [`folder`].
	async fn create_in(
		&self,
		base_path: PathBuf,
		new: NewLibrary<'_>,
		source: LibraryCreationSource,
		context: Arc<CoreContext>,
	) -> Result<Arc<Library>> {
		tokio::fs::create_dir_all(&base_path).await.map_err(|e| {
			std::io::Error::new(
				e.kind(),
				format!("Failed to create libraries directory: {}", e),
			)
		})?;
		let password = new.password;
		let (path, lock) = folder::create(&base_path, &sanitize_filename(&new.name)).await?;
		let _changing = self.mark_changing(&path).await;

		if let Err(e) = Self::build(&path, new, &context).await {
			if let Err(e) = folder::remove(&path, lock).await {
				warn!("Failed to remove the unfinished library {:?}: {}", path, e);
			}
			return Err(e);
		}
		let library = self
			.open_locked(&path, lock, context.clone(), password)
			.await?;

		self.event_bus.emit(Event::LibraryCreated {
			id: library.id(),
			name: library.name().await,
			path,
			source,
		});

		Ok(library)
	}

	/// Open a library from a path
	pub async fn open_library(
		&self,
		path: impl AsRef<Path>,
		context: Arc<CoreContext>,
	) -> Result<Arc<Library>> {
		self.open_library_with_password(path, context, None).await
	}

	pub async fn open_library_with_password(
		&self,
		path: impl AsRef<Path>,
		context: Arc<CoreContext>,
		password: Option<&crate::infra::db::cipher::LibraryPassword>,
	) -> Result<Arc<Library>> {
		let path = path.as_ref();
		info!("Opening library at {:?}", path);

		// Validate it's a library directory
		if !is_library_directory(path) {
			return Err(LibraryError::NotALibrary(path.to_path_buf()));
		}

		// Before the lock: whoever is refused then sees that this process has it.
		let _changing = self.mark_changing(path).await;
		let lock = match folder::lock(path).await {
			Ok(lock) => lock,
			// This process holds the lock of every library it has open, so a second
			// open of one of them reports that instead of blaming another process.
			Err(LibraryError::AlreadyInUse) => {
				if let Ok(config) = LibraryConfig::load(&path.join("library.json")).await {
					if self.libraries.read().await.contains_key(&config.id) {
						return Err(LibraryError::AlreadyOpen(config.id));
					}
				}
				return Err(LibraryError::AlreadyInUse);
			}
			Err(e) => return Err(e),
		};
		self.open_locked(path, lock, context, password).await
	}

	/// Opens a library whose lock the caller has.
	async fn open_locked(
		&self,
		path: &Path,
		lock: LibraryLock,
		context: Arc<CoreContext>,
		password: Option<&crate::infra::db::cipher::LibraryPassword>,
	) -> Result<Arc<Library>> {
		// Under the lock, so that it cannot open once more after somebody closes it.
		self.waiting.remove(&waiting::key(path).await);

		// Load config
		let config_path = path.join("library.json");
		let config = LibraryConfig::load(&config_path).await?;

		// Ensure library ID is set
		if config.id.is_nil() {
			return Err(LibraryError::Other("Library config has nil ID".to_string()));
		}

		// Check if already open
		{
			let libraries = self.libraries.read().await;
			if libraries.contains_key(&config.id) {
				return Err(LibraryError::AlreadyOpen(config.id));
			}
		}

		// Migrate old database.db to library.db if needed
		let old_db_path = path.join(LEGACY_DB_FILENAME);
		let new_db_path = path.join(LIBRARY_DB_FILENAME);

		if old_db_path.exists() {
			if new_db_path.exists() {
				return Err(LibraryError::Other(
					"Both database.db and library.db exist. Please manually delete one."
						.to_string(),
				));
			}

			info!("Migrating database.db to library.db");
			tokio::fs::rename(&old_db_path, &new_db_path)
				.await
				.map_err(|e| LibraryError::Other(format!("Failed to rename database: {}", e)))?;

			// Also rename WAL and SHM files if they exist
			let old_wal = path.join("database.db-wal");
			let new_wal = path.join("library.db-wal");
			if old_wal.exists() {
				let _ = tokio::fs::rename(&old_wal, &new_wal).await;
			}

			let old_shm = path.join("database.db-shm");
			let new_shm = path.join("library.db-shm");
			if old_shm.exists() {
				let _ = tokio::fs::rename(&old_shm, &new_shm).await;
			}
		}

		// Open database
		let db_path = new_db_path;
		let db = Arc::new(Database::open_with_password(&db_path, password).await?);

		// Run migrations to ensure schema is up to date
		db.migrate().await?;

		// Get this device's ID for sync coordination
		let device_id = context
			.device_manager
			.device_id()
			.map_err(|e| LibraryError::Other(format!("Failed to get device ID: {}", e)))?;

		// Create dedicated sync event bus (separate from general event bus)
		let sync_events = Arc::new(crate::infra::sync::SyncEventBus::new());

		// Create transaction manager with both event buses
		let transaction_manager = Arc::new(crate::infra::sync::TransactionManager::new(
			sync_events.clone(),
			self.event_bus.clone(),
		));

		// Create job manager with context
		let job_manager = Arc::new(
			JobManager::new_with_password(path.to_path_buf(), context.clone(), config.id, password)
				.await?,
		);
		job_manager.initialize().await?;

		// Load device cache from library database
		let device_cache = Library::load_device_cache_from_db(&db).await?;

		// Create library instance
		let library = Arc::new(Library {
			recovery: Default::default(),
			searches: Default::default(),
			path: path.to_path_buf(),
			id: config.id,
			config: Arc::new(RwLock::new(config.clone())),
			core_context: context.clone(),
			db,
			jobs: job_manager,
			event_bus: self.event_bus.clone(),
			sync_events,
			transaction_manager,
			sync_service: OnceCell::new(), // Initialized later
			manual_mirrors: Default::default(),
			file_sync_service: OnceCell::new(), // Initialized later
			source_manager: tokio::sync::OnceCell::new(), // Initialized lazily
			device_cache: Arc::new(std::sync::RwLock::new(device_cache)),
			closed: Default::default(),
			_lock: std::sync::Mutex::new(Some(lock)),
		});

		// Ensure device is registered in this library
		if let Err(e) = self.ensure_device_registered(&library).await {
			warn!("Failed to register device in library {}: {}", config.id, e);
		} else {
			// Reload cache after device registration
			if let Err(e) = library.reload_device_cache().await {
				warn!(
					"Failed to reload device cache after registration for {}: {}",
					config.id, e
				);
			}
		}

		// Register library
		{
			let mut libraries = self.libraries.write().await;
			libraries.insert(config.id, library.clone());
		}

		// Initialize sidecar manager before resuming jobs
		if let Some(sidecar_manager) = context.get_sidecar_manager().await {
			if let Err(e) = sidecar_manager.init_library(&library).await {
				error!(
					"Failed to initialize sidecar manager for library {}: {}",
					config.id, e
				);
			}
		} else {
			warn!("Sidecar manager not available during library open");
		}

		// Reconcile verified destinations before the job manager schedules any automatic retries.
		if let Err(e) = crate::ops::files::copy::verified::recover(&library).await {
			warn!(error = %e, "Verified copy recovery needs review");
		}
		if let Err(e) = library.jobs.reconcile_interrupted_jobs().await {
			warn!(
				"Failed to reconcile interrupted jobs for library {}: {}",
				config.id, e
			);
		}

		// Auto-resume stays off: interrupted resumable jobs wait as paused.
		// if let Err(e) = library.jobs.resume_interrupted_jobs_after_load().await {
		// 	warn!(
		// 		"Failed to resume interrupted jobs for library {}: {}",
		// 		config.id, e
		// 	);
		// }

		// Initialize sync service if networking is available
		// If networking isn't ready, sync simply won't be initialized until caller does it explicitly
		// TODO: maybe consider checking if networking is enabled rather than just checking if it's available
		if let Some(networking) = context.networking.read().await.as_ref() {
			if let Err(e) = library
				.init_sync_service(device_id, networking.clone())
				.await
			{
				warn!(
					"Failed to initialize sync service for library {}: {}",
					config.id, e
				);
			} else {
				// Wire up network event receiver to PeerSync for connection tracking
				if let Some(sync_service) = library.sync_service() {
					let peer_sync = sync_service.peer_sync();
					let network_events = networking.subscribe_events();
					peer_sync.set_network_events(network_events).await;
					info!(
						"Network event receiver wired to PeerSync for library {}",
						config.id
					);

					// Register library with sync multiplexer
					networking
						.sync_multiplexer()
						.register_library(
							config.id,
							peer_sync.clone(),
							sync_service.backfill_manager().clone(),
						)
						.await;
					info!("Library {} registered with sync multiplexer", config.id);
				}
			}
		} else {
			info!(
				"NetworkingService not available, sync service will be initialized later when networking is ready"
			);
		}

		// The library setting decides; tracking anyway made the Settings toggle a no-op.
		if config.settings.auto_track_system_volumes {
			info!(
				"Auto-tracking user-relevant volumes for library {}",
				config.name
			);
			if let Err(e) = self.volume_manager.auto_track_user_volumes(&library).await {
				warn!("Failed to auto-track user-relevant volumes: {}", e);
			}
		} else {
			info!("Volume auto-tracking disabled for library {}", config.name);
		}

		// Backfill NULL volume_id values for existing locations
		// This handles legacy locations created before volume tracking was implemented
		let backfill_result =
			crate::location::backfill::backfill_location_volume_ids(&library, &self.volume_manager)
				.await;
		if !backfill_result.is_success() {
			warn!(
				"Volume ID backfill completed with failures: {}",
				backfill_result.summary()
			);
		} else if backfill_result.locations_found > 0 {
			info!("Volume ID backfill: {}", backfill_result.summary());
		}

		// Health check: report any locations still missing volume_id after backfill
		// These represent actual issues that need investigation (offline volumes, corrupted data, etc.)
		match crate::location::manager::validate_locations_health(&library).await {
			Ok(report) => {
				if !report.missing_volume_id.is_empty() {
					warn!(
						"Library {} has {} locations with unresolved volume_id (of {} total). \
						 These locations may have issues with indexing and sync until their volumes are online.",
						config.id,
						report.missing_volume_id.len(),
						report.total
					);
				}
			}
			Err(e) => {
				warn!(
					"Failed to run location health check for library {}: {}",
					config.id, e
				);
			}
		}

		// Emit event
		let library_name = config.name.clone();
		self.event_bus.emit(Event::LibraryOpened {
			id: config.id,
			name: config.name,
			path: path.to_path_buf(),
		});

		crate::ops::sync::mirror::start(&library).await;
		let _ = library.recovery.library.set(Arc::downgrade(&library));
		if let Err(error) = crate::service::Service::start(&library.recovery).await {
			warn!(%error, "Failed to start offline recovery");
		}
		info!("Opened library {} at {:?}", library.id(), path);

		Ok(library)
	}

	/// Restores a backup written by [`Library::export_backup`] as a new library.
	///
	/// The backup is copied and checked in the new folder of the library, which does
	/// not count as one until then. The library gets a free name and is refused
	/// when this profile already has one with the same ID, so a failed or repeated
	/// restore changes nothing on disk.
	pub async fn restore_library(
		&self,
		backup: &Path,
		context: Arc<CoreContext>,
		password: Option<&crate::infra::db::cipher::LibraryPassword>,
	) -> Result<Arc<Library>> {
		// Two restores of one backup would both find the ID free.
		static RESTORING: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
		let _restoring = RESTORING.lock().await;

		let manifest = super::backup::read_manifest(backup).await?;
		let id = manifest.library_id;
		self.refuse_known_id(id).await?;

		let base_path = self
			.search_paths
			.first()
			.cloned()
			.or_else(crate::branding::libraries_dir)
			.ok_or_else(|| LibraryError::Other("No libraries folder".to_string()))?;
		tokio::fs::create_dir_all(&base_path).await?;
		let (library_path, lock) =
			folder::create(&base_path, &sanitize_filename(&manifest.library_name)).await?;
		let _changing = self.mark_changing(&library_path).await;
		let restored = async {
			super::backup::stage(backup, &manifest, &library_path, password).await?;
			folder::publish_file(&library_path, super::backup::RESTORED_CONFIG_FILENAME).await
		}
		.await;
		if let Err(e) = restored {
			if let Err(e) = folder::remove(&library_path, lock).await {
				warn!(
					"Failed to remove the unfinished library {:?}: {}",
					library_path, e
				);
			}
			return Err(e);
		}
		info!("Restored library {} to {:?}", id, library_path);
		self.open_locked(&library_path, lock, context, password)
			.await
	}

	/// Locks an open library: closes it, so that opening it needs its password.
	///
	/// Requests that arrive from now on do not find the library. Work that
	/// already reads from it is stopped, or ends on its closed databases. The
	/// databases were encrypted on disk all along, so nothing is written here.
	/// A library without a password is refused, because the next start of the
	/// daemon would open it again.
	pub async fn lock_library(&self, id: Uuid) -> Result<LibraryProtection> {
		let library = self
			.get_library(id)
			.await
			.ok_or_else(|| LibraryError::NotFound(id.to_string()))?;
		let mut protection = library.protection().await;
		if !protection.encrypted_at_rest {
			return Err(LibraryError::NotProtected(protection.name));
		}
		drop(library);
		self.close_library(id).await?;
		protection.unlocked = false;
		Ok(protection)
	}

	/// The protection of every library this daemon has open or finds on disk.
	pub async fn protection(&self) -> Result<Vec<LibraryProtection>> {
		let mut found = Vec::new();
		for library in self.list().await {
			found.push(library.protection().await);
		}
		for closed in self.scan_for_libraries().await? {
			let config = closed.config;
			if found.iter().any(|open| open.library_id == config.id) {
				continue;
			}
			let encrypted = match is_encrypted(&closed.path.join(LIBRARY_DB_FILENAME)).await {
				Ok(encrypted) => encrypted,
				Err(e) => {
					warn!(
						"Failed to read the database header of {:?}: {}",
						closed.path, e
					);
					continue;
				}
			};
			let (sharing_policy, sharing_chosen) = effective(encrypted, config.settings.sharing);
			found.push(LibraryProtection {
				library_id: config.id,
				name: config.name,
				path: closed.path,
				encrypted_at_rest: encrypted,
				unlocked: false,
				sharing_policy,
				sharing_chosen,
			});
		}
		Ok(found)
	}

	/// Why requests for a library that is not open fail, when a password would help.
	pub async fn locked_reason(&self, id: Uuid) -> Option<String> {
		let library = self
			.protection()
			.await
			.ok()?
			.into_iter()
			.find(|library| library.library_id == id)?;
		(library.encrypted_at_rest && !library.unlocked).then(|| {
			format!(
				"Library \"{}\" is locked. Open it with its password to use it.",
				library.name
			)
		})
	}

	/// Stops the services outside the library that read from it for others.
	async fn detach_library(&self, library: &Library) {
		let context = library.core_context();
		if let Some(networking) = context.get_networking().await {
			networking
				.sync_multiplexer()
				.unregister_library(library.id())
				.await;
		}
		if let Some(watcher) = context.get_fs_watcher().await {
			for location in watcher.watched_locations().await {
				if location.library_id != library.id() {
					continue;
				}
				if let Err(e) = watcher.unwatch_location(location.id).await {
					warn!("Failed to stop watching location {}: {}", location.id, e);
				}
			}
		}
	}

	/// Takes a library away from everything outside of it, before it closes.
	async fn withdraw(&self, id: Uuid) -> Result<(Arc<Library>, ChangeGuard)> {
		let library = self
			.get_library(id)
			.await
			.ok_or_else(|| LibraryError::NotFound(id.to_string()))?;
		let changing = self.mark_changing(library.path()).await;
		// Of two calls at once, one gets it. The map is free again before the library
		// shuts down: that stops jobs and sync, which may look libraries up and would
		// wait forever on a held write lock.
		if self.libraries.write().await.remove(&id).is_none() {
			return Err(LibraryError::NotFound(id.to_string()));
		}
		self.detach_library(&library).await;
		Ok((library, changing))
	}

	/// Close a library
	pub async fn close_library(&self, id: Uuid) -> Result<()> {
		let (library, _changing) = self.withdraw(id).await?;
		let name = library.name().await;

		// Shutdown the library gracefully
		if let Err(e) = library.shutdown().await {
			error!("Error during library shutdown: {}", e);
			// Continue with close even if shutdown has errors
		}
		remove_copies_of(&library).await;

		// Emit event
		self.event_bus.emit(Event::LibraryClosed { id, name });

		info!("Closed library {}", id);
		Ok(())
	}

	/// Get an open library by ID
	pub async fn get_library(&self, id: Uuid) -> Option<Arc<Library>> {
		self.libraries.read().await.get(&id).cloned()
	}

	/// Get all open libraries
	pub async fn get_open_libraries(&self) -> Vec<Arc<Library>> {
		self.libraries.read().await.values().cloned().collect()
	}

	/// List all open libraries
	pub async fn list(&self) -> Vec<Arc<Library>> {
		self.get_open_libraries().await
	}

	/// Load all libraries from the search paths
	pub async fn load_all(&self, context: Arc<CoreContext>) -> Result<usize> {
		let mut loaded_count = 0;

		info!(
			"Searching for libraries in {} paths",
			self.search_paths.len()
		);
		for search_path in &self.search_paths.clone() {
			info!("Checking search path: {:?}", search_path);
			if !search_path.exists() {
				info!("Search path {:?} does not exist, skipping", search_path);
				continue;
			}

			match tokio::fs::read_dir(search_path).await {
				Ok(mut entries) => {
					let mut entry_count = 0;
					while let Some(entry) = entries.next_entry().await? {
						entry_count += 1;
						let path = entry.path();
						info!("Found entry: {:?}", path);

						if is_library_directory(&path) {
							info!("Entry is a library directory: {:?}", path);
							match folder::state(&path).await {
								Ok(State::Missing) => continue,
								Ok(State::Empty) => {
									info!("Nothing in {:?} yet, looking again later", path);
									self.waiting.add(waiting::key(&path).await, &path);
									continue;
								}
								Ok(State::Unfinished) => {
									self.open_or_wait(&path, &context).await;
									continue;
								}
								Ok(State::Library) | Err(_) => {}
							}
							match self.open_library(&path, context.clone()).await {
								Ok(_) => {
									loaded_count += 1;
									info!("Auto-loaded library from {:?}", path);
								}
								Err(LibraryError::AlreadyOpen(_)) => {
									// Library is already open, skip
									info!("Library already open, skipping: {:?}", path);
								}
								Err(e) => {
									if matches!(e, LibraryError::AlreadyInUse) {
										self.waiting.add(waiting::key(&path).await, &path);
									}
									self.report_load_failure(&path, &e).await;
								}
							}
						} else {
							info!("Entry is not a library directory: {:?}", path);
						}
					}
					info!("Found {} entries in {:?}", entry_count, search_path);
				}
				Err(e) => {
					warn!("Failed to read directory {:?}: {}", search_path, e);
				}
			}
		}

		Ok(loaded_count)
	}

	/// Tells the log and the clients why a library of the libraries folder is closed.
	async fn report_load_failure(&self, path: &Path, error: &LibraryError) {
		let id = LibraryConfig::load(&path.join("library.json"))
			.await
			.ok()
			.map(|config| config.id);
		let error_type = match error {
			LibraryError::DatabaseError(_) => "DatabaseError",
			// A library.json that does not parse is a config problem too.
			LibraryError::ConfigError(_) | LibraryError::JsonError(_) => "ConfigError",
			LibraryError::NotALibrary(_) => "NotALibrary",
			LibraryError::AlreadyInUse => "AlreadyInUse",
			_ => "Unknown",
		};
		if matches!(error, LibraryError::AlreadyInUse) {
			warn!(
				"The library at {:?} is in use by another process. It opens here when that one ends.",
				path
			);
		} else {
			error!(
				"Failed to load library from {:?}: {}. It stays closed until you open it or \
				 the next start.",
				path, error
			);
		}
		self.event_bus.emit(Event::LibraryLoadFailed {
			id,
			path: path.to_path_buf(),
			error: error.to_string(),
			error_type: error_type.to_string(),
		});
	}

	/// Close all open libraries
	pub async fn close_all(&self) -> Result<()> {
		let library_ids: Vec<Uuid> = self.libraries.read().await.keys().cloned().collect();

		for id in library_ids {
			if let Err(e) = self.close_library(id).await {
				error!("Failed to close library {}: {}", id, e);
			}
		}

		Ok(())
	}

	/// Scan search paths for libraries
	pub async fn scan_for_libraries(&self) -> Result<Vec<DiscoveredLibrary>> {
		let mut discovered = Vec::new();

		for search_path in &self.search_paths {
			if !search_path.exists() {
				continue;
			}

			let mut entries = tokio::fs::read_dir(search_path).await?;

			while let Some(entry) = entries.next_entry().await? {
				let path = entry.path();

				if is_library_directory(&path) {
					// Another daemon is creating or deleting it, or is about to.
					if matches!(
						folder::state(&path).await,
						Ok(State::Missing | State::Empty | State::Unfinished)
					) {
						continue;
					}
					match self.read_library_info(&path).await {
						Ok(info) => discovered.push(info),
						Err(e) => {
							error!("Failed to read library at {:?}: {}", path, e);
						}
					}
				}
			}
		}

		Ok(discovered)
	}

	/// Closes all libraries and deletes the libraries folder in `data_dir`, except for
	/// what another process has open. Returns the names of the libraries that stay.
	///
	/// If the libraries folder is a link or outside of `data_dir`, its content stays. If a
	/// disk is mounted there, the empty folder stays.
	pub async fn delete_everything(&self, data_dir: &Path) -> Result<Vec<String>> {
		let folder = self.default_location();
		let is_ours = folder.starts_with(data_dir)
			&& tokio::fs::symlink_metadata(&folder)
				.await
				.is_ok_and(|metadata| metadata.is_dir());
		for library in self.list().await {
			// One that the user opened from another place only closes.
			if is_ours && library.path().parent() == Some(folder.as_path()) {
				self.delete_library(library.id(), true).await?;
			} else {
				self.close_library(library.id()).await?;
			}
		}

		if !is_ours {
			return Ok(Vec::new());
		}
		// Another process can put something there meanwhile, but not all the time.
		let mut tries = 0;
		loop {
			let kept = self.delete_free_libraries(&folder).await?;
			if !kept.is_empty() {
				return Ok(kept);
			}
			tries += 1;
			match folder::unless_gone_or_mounted(tokio::fs::remove_dir(&folder).await) {
				Ok(()) => return Ok(kept),
				Err(e) if e.kind() == std::io::ErrorKind::DirectoryNotEmpty && tries < 10 => {}
				Err(e) => return Err(e.into()),
			}
		}
	}

	/// Deletes what is in the libraries folder. The lock of each library comes first.
	async fn delete_free_libraries(&self, folder: &Path) -> Result<Vec<String>> {
		let mut kept = Vec::new();
		let mut entries = tokio::fs::read_dir(folder).await?;
		while let Some(entry) = entries.next_entry().await? {
			let path = entry.path();
			if !is_library_directory(&path) {
				if entry.file_name() == folder::LOST_AND_FOUND {
					continue;
				}
				if entry.file_type().await?.is_dir() {
					tokio::fs::remove_dir_all(&path).await?;
				} else {
					tokio::fs::remove_file(&path).await?;
				}
				continue;
			}
			match folder::lock(&path).await {
				Ok(lock) => folder::delete(&path, lock).await?,
				Err(LibraryError::AlreadyInUse) => {
					let name = match LibraryConfig::load(&path.join("library.json")).await {
						Ok(config) => config.name,
						// Another process creates it or deletes it.
						Err(_) => path
							.file_stem()
							.unwrap_or_default()
							.to_string_lossy()
							.into_owned(),
					};
					warn!("{:?} stays, because another process has it open", path);
					kept.push(name);
				}
				Err(e) => return Err(e),
			}
		}
		kept.sort();
		Ok(kept)
	}

	/// Count .winglibrary directories in search paths without attempting to load them
	///
	/// An empty one does not count: a crash right at the start of a creation leaves
	/// it, and the first start would never make its default library.
	pub async fn count_library_directories(&self) -> usize {
		let mut count = 0;

		for search_path in &self.search_paths {
			if !search_path.exists() {
				continue;
			}

			match tokio::fs::read_dir(search_path).await {
				Ok(mut entries) => {
					while let Some(entry) = entries.next_entry().await.ok().flatten() {
						let path = entry.path();
						if is_library_directory(&path)
							&& !matches!(folder::state(&path).await, Ok(State::Empty))
						{
							count += 1;
						}
					}
				}
				Err(e) => {
					warn!("Failed to read directory {:?}: {}", search_path, e);
				}
			}
		}

		count
	}

	/// Puts everything into the folder of a new library, the `library.json` last.
	async fn build(path: &Path, new: NewLibrary<'_>, context: &CoreContext) -> Result<()> {
		// Create subdirectories
		tokio::fs::create_dir_all(path.join("previews")).await?;
		tokio::fs::create_dir_all(path.join("exports")).await?;
		// Virtual Sidecar root (for derivative data linked by Entry/Content IDs)
		tokio::fs::create_dir_all(path.join("sidecars")).await?;

		let config = LibraryConfig {
			version: LIBRARY_CONFIG_VERSION,
			id: new.id,
			name: new.name,
			description: new.description,
			created_at: crate::timestamp::Timestamp::now(),
			updated_at: crate::timestamp::Timestamp::now(),
			settings: LibrarySettings::default(),
			statistics: LibraryStatistics::default(),
		};

		// Initialize encryption key
		context
			.key_manager
			.get_library_key(config.id)
			.await
			.map_err(|e| {
				LibraryError::Other(format!(
					"Failed to initialize library encryption key: {}",
					e
				))
			})?;

		info!("Initialized encryption key for library '{}'", config.name);

		let db_path = path.join(LIBRARY_DB_FILENAME);
		let db = Database::create_with_password(&db_path, new.password).await?;
		let filled = async {
			db.migrate().await?;
			if let Some(device) = new.first_device {
				let device = device.insert(db.conn()).await?;
				info!(
					"Pre-registered requesting device {} in library {}",
					device.uuid, config.id
				);
			}
			if new.has_default_wing {
				Self::create_default_wing(db.conn(), config.id).await?;
			}
			Ok::<_, LibraryError>(())
		}
		.await;
		// Closed either way: Windows does not delete a file that is open.
		if let Err(e) = close_with_timeout(db.conn().clone()).await {
			warn!("Failed to close the database of a new library: {}", e);
		}
		filled?;

		folder::publish(path, &config).await?;
		info!(
			"Library '{}' initialized at {:?} with ID {}",
			config.name, path, config.id
		);

		Ok(())
	}

	/// Read library information without opening it
	async fn read_library_info(&self, path: &Path) -> Result<DiscoveredLibrary> {
		let config_path = path.join("library.json");
		let config_data = tokio::fs::read_to_string(&config_path).await?;
		let config: LibraryConfig = serde_json::from_str(&config_data)?;

		let library_path = path.to_path_buf();
		let is_locked = tokio::task::spawn_blocking(move || LibraryLock::is_locked(&library_path))
			.await
			.map_err(std::io::Error::other)?;

		Ok(DiscoveredLibrary {
			path: path.to_path_buf(),
			config,
			is_locked,
		})
	}

	/// Ensure the current device is registered in the library
	/// Re-registers this device in every open library, so a renamed device or
	/// changed slug reaches their records without reopening them.
	pub async fn refresh_device_records(&self) {
		for library in self.get_open_libraries().await {
			if let Err(e) = self.ensure_device_registered(&library).await {
				warn!(
					"Failed to refresh device record in library {}: {}",
					library.id(),
					e
				);
			}
		}
	}

	async fn ensure_device_registered(&self, library: &Arc<Library>) -> Result<()> {
		let db = library.db();
		let device = self
			.device_manager
			.to_device()
			.map_err(|e| LibraryError::Other(format!("Failed to get device info: {}", e)))?;

		// Check if device exists
		let existing = entities::device::Entity::find()
			.filter(entities::device::Column::Uuid.eq(device.id))
			.one(db.conn())
			.await
			.map_err(LibraryError::DatabaseError)?;

		use sea_orm::ActiveValue::Set;

		if let Some(existing_device) = existing {
			// Update existing device to pick up any changes (e.g., renamed device, hardware upgrades)
			// The slug can change through device.update while this library is
			// closed. A stale row made the UI scope listings to a slug no event
			// carries, so live updates never reached them.
			let current_slug = self
				.device_manager
				.slug_for_library(library.id())
				.map_err(|e| LibraryError::Other(format!("Failed to get device slug: {}", e)))?;
			let slug_update = if existing_device.slug == current_slug {
				None
			} else if entities::device::Entity::find()
				.filter(entities::device::Column::Slug.eq(current_slug.clone()))
				.filter(entities::device::Column::Uuid.ne(device.id))
				.one(db.conn())
				.await
				.map_err(LibraryError::DatabaseError)?
				.is_some()
			{
				warn!(
					"Device slug '{}' is used by another device in library {}; keeping '{}'",
					current_slug,
					library.id(),
					existing_device.slug
				);
				None
			} else {
				info!(
					"Updating device slug in library {} from '{}' to '{}'",
					library.id(),
					existing_device.slug,
					current_slug
				);
				Some(current_slug)
			};
			let mut device_model: entities::device::ActiveModel = existing_device.into();

			// Update all fields including hardware specs (self-healing for NULL stubs)
			device_model.name = Set(device.name.clone());
			if let Some(slug) = slug_update {
				device_model.slug = Set(slug);
			}
			device_model.os_version = Set(device.os_version);
			device_model.hardware_model = Set(device.hardware_model);
			device_model.cpu_model = Set(device.cpu_model);
			device_model.cpu_architecture = Set(device.cpu_architecture);
			device_model.cpu_cores_physical = Set(device.cpu_cores_physical);
			device_model.cpu_cores_logical = Set(device.cpu_cores_logical);
			device_model.cpu_frequency_mhz = Set(device.cpu_frequency_mhz);
			device_model.memory_total_bytes = Set(device.memory_total_bytes);
			device_model.form_factor = Set(device.form_factor.map(|f| f.to_string()));
			device_model.manufacturer = Set(device.manufacturer);
			device_model.gpu_models = Set(device.gpu_models.map(|g| serde_json::json!(g)));
			device_model.boot_disk_type = Set(device.boot_disk_type);
			device_model.boot_disk_capacity_bytes = Set(device.boot_disk_capacity_bytes);
			device_model.swap_total_bytes = Set(device.swap_total_bytes);
			device_model.is_online = Set(true);
			device_model.last_seen_at = Set(crate::timestamp::Timestamp::now());
			device_model.updated_at = Set(crate::timestamp::Timestamp::now());

			device_model
				.update(db.conn())
				.await
				.map_err(LibraryError::DatabaseError)?;

			debug!("Updated device {} in library {}", device.id, library.id());

			// Broadcast update via sync
			if let Some(_sync_service) = library.sync_service() {
				let updated_model = entities::device::Entity::find()
					.filter(entities::device::Column::Uuid.eq(device.id))
					.one(db.conn())
					.await
					.map_err(LibraryError::DatabaseError)?
					.ok_or_else(|| {
						LibraryError::Other("Device not found after update".to_string())
					})?;

				if let Err(e) = library
					.sync_model(&updated_model, crate::infra::sync::ChangeType::Update)
					.await
				{
					warn!("Failed to sync device update: {}", e);
				}
			}
		} else {
			// First time registration - check if OUR slug conflicts with existing devices
			// Only the joining device renames itself, never rename existing devices
			let existing_slugs: Vec<String> = entities::device::Entity::find()
				.all(db.conn())
				.await
				.map_err(LibraryError::DatabaseError)?
				.iter()
				.map(|d| d.slug.clone())
				.collect();

			// Get current device's effective slug for this library
			let current_slug = self
				.device_manager
				.slug_for_library(library.id())
				.map_err(|e| LibraryError::Other(format!("Failed to get device slug: {}", e)))?;

			let unique_slug = Library::ensure_unique_slug(&current_slug, &existing_slugs);

			// If OUR slug conflicts, store library-specific override
			if unique_slug != current_slug {
				warn!(
					"Device slug collision in library {}. This device will use '{}' instead of '{}' in this library",
					library.id(),
					unique_slug,
					current_slug
				);

				self.device_manager
					.set_library_slug(library.id(), unique_slug.clone())
					.map_err(|e| {
						LibraryError::Other(format!("Failed to set library-specific slug: {}", e))
					})?;
			}

			// Register the device for the first time
			let device_model = entities::device::ActiveModel {
				id: sea_orm::ActiveValue::NotSet,
				uuid: Set(device.id),
				name: Set(device.name.clone()),
				slug: Set(unique_slug.clone()),
				os: Set(device.os.to_string()),
				os_version: Set(device.os_version),
				hardware_model: Set(device.hardware_model),
				// Hardware specs
				cpu_model: Set(device.cpu_model),
				cpu_architecture: Set(device.cpu_architecture),
				cpu_cores_physical: Set(device.cpu_cores_physical),
				cpu_cores_logical: Set(device.cpu_cores_logical),
				cpu_frequency_mhz: Set(device.cpu_frequency_mhz),
				memory_total_bytes: Set(device.memory_total_bytes),
				form_factor: Set(device.form_factor.map(|f| f.to_string())),
				manufacturer: Set(device.manufacturer),
				gpu_models: Set(device.gpu_models.map(|g| serde_json::json!(g))),
				boot_disk_type: Set(device.boot_disk_type),
				boot_disk_capacity_bytes: Set(device.boot_disk_capacity_bytes),
				swap_total_bytes: Set(device.swap_total_bytes),
				network_addresses: Set(serde_json::json!(device.network_addresses)),
				is_online: Set(true),
				last_seen_at: Set(crate::timestamp::Timestamp::now()),
				capabilities: Set(serde_json::json!({
					"indexing": true,
					"p2p": true,
					"volume_detection": true
				})),
				created_at: Set(device.created_at),
				sync_enabled: Set(true), // Enable sync by default for this device
				updated_at: Set(crate::timestamp::Timestamp::now()),
			};

			let inserted_model = device_model
				.insert(db.conn())
				.await
				.map_err(LibraryError::DatabaseError)?;

			info!(
				"Registered device {} in library {}",
				device.id,
				library.id()
			);

			// Broadcast device record via sync
			if let Some(_sync_service) = library.sync_service() {
				if let Err(e) = library
					.sync_model(&inserted_model, crate::infra::sync::ChangeType::Insert)
					.await
				{
					warn!("Failed to sync device registration: {}", e);
				} else {
					info!("Device record broadcast to sync partners");
				}
			}

			// Reload library's device cache
			if let Err(e) = library.reload_device_cache().await {
				warn!("Failed to reload device cache after registration: {}", e);
			}
		}

		Ok(())
	}

	/// Create default wing with Quick Access group for new libraries
	///
	/// Uses deterministic UUIDs so all devices create the same default wing,
	/// preventing duplicates during sync. The UUIDs are derived from the pre-Wings
	/// names (`space`, `space_group`, `space_item`): changing them would give every
	/// existing library a second default wing.
	async fn create_default_wing(db: &DatabaseConnection, library_id: Uuid) -> Result<()> {
		use crate::domain::{GroupType, ItemType, Wing, WingGroup, WingItem};
		use crate::infra::sync::deterministic_library_default_uuid;

		use sea_orm::{NotSet, Set};

		// Create default wing with deterministic UUID (same library = same UUID on all devices)
		let wing_id = deterministic_library_default_uuid(library_id, "space", "All Devices");
		let now = crate::timestamp::Timestamp::now();

		let wing_model = crate::infra::db::entities::wing::ActiveModel {
			id: NotSet,
			uuid: Set(wing_id),
			name: Set("All Devices".to_string()),
			icon: Set("Planet".to_string()),
			color: Set("#8B5CF6".to_string()),
			order: Set(0),
			created_at: Set(now.into()),
			updated_at: Set(now.into()),
		};

		// Use atomic upsert to handle race conditions with sync
		// If Alice's wing syncs to Bob before this runs, the upsert will update instead of failing
		use crate::infra::db::entities::wing::{Column, Entity};
		Entity::insert(wing_model)
			.on_conflict(
				sea_orm::sea_query::OnConflict::column(Column::Uuid)
					.update_columns([
						Column::Name,
						Column::Icon,
						Column::Color,
						Column::Order,
						Column::UpdatedAt,
					])
					.to_owned(),
			)
			.exec(db)
			.await
			.map_err(LibraryError::DatabaseError)?;

		// Query the wing back to get the id for creating items/groups
		let wing_result = Entity::find()
			.filter(Column::Uuid.eq(wing_id))
			.one(db)
			.await
			.map_err(LibraryError::DatabaseError)?
			.ok_or_else(|| LibraryError::Other("Wing not found after upsert".to_string()))?;

		info!("Created default wing for library {}", library_id);

		// Create wing-level items (Overview, Recents, Favorites, File Kinds,
		// Sources, Redundancy) - these appear outside groups
		let wing_items = vec![
			(ItemType::Overview, "Overview", 0),
			(ItemType::Recents, "Recents", 1),
			(ItemType::Favorites, "Favorites", 2),
			(ItemType::FileKinds, "File Kinds", 3),
			(ItemType::Sources, "Sources", 4),
			(ItemType::Redundancy, "Redundancy", 5),
		];

		use crate::infra::db::entities::wing_item::{Column as ItemColumn, Entity as ItemEntity};

		for (item_type, item_name, order) in wing_items {
			let item_type_json = serde_json::to_string(&item_type).map_err(|e| {
				LibraryError::Other(format!("Failed to serialize item_type: {}", e))
			})?;

			let item_uuid = deterministic_library_default_uuid(library_id, "space_item", item_name);

			let item_model = crate::infra::db::entities::wing_item::ActiveModel {
				id: NotSet,
				uuid: Set(item_uuid),
				wing_id: Set(wing_result.id),
				group_id: Set(None),   // Wing-level items have no group
				entry_uuid: Set(None), // Default items don't have entries
				item_type: Set(item_type_json),
				order: Set(order),
				created_at: Set(now.into()),
			};

			// Use atomic upsert to handle race conditions with sync
			ItemEntity::insert(item_model)
				.on_conflict(
					sea_orm::sea_query::OnConflict::column(ItemColumn::Uuid)
						.update_columns([
							ItemColumn::GroupId,
							ItemColumn::ItemType,
							ItemColumn::Order,
						])
						.to_owned(),
				)
				.exec(db)
				.await
				.map_err(LibraryError::DatabaseError)?;
		}

		info!(
			"Created default wing-level items for library {}",
			library_id
		);

		use crate::infra::db::entities::wing_group::{
			Column as GroupColumn, Entity as GroupEntity,
		};

		// Create Devices group
		let devices_group_id =
			deterministic_library_default_uuid(library_id, "space_group", "Devices");
		let devices_type_json = serde_json::to_string(&GroupType::Devices)
			.map_err(|e| LibraryError::Other(format!("Failed to serialize group_type: {}", e)))?;

		let devices_group_model = crate::infra::db::entities::wing_group::ActiveModel {
			id: NotSet,
			uuid: Set(devices_group_id),
			wing_id: Set(wing_result.id),
			name: Set("Devices".to_string()),
			group_type: Set(devices_type_json),
			is_collapsed: Set(false),
			order: Set(0),
			created_at: Set(now.into()),
		};

		// Use atomic upsert to handle race conditions with sync
		GroupEntity::insert(devices_group_model)
			.on_conflict(
				sea_orm::sea_query::OnConflict::column(GroupColumn::Uuid)
					.update_columns([
						GroupColumn::WingId,
						GroupColumn::Name,
						GroupColumn::GroupType,
						GroupColumn::IsCollapsed,
						GroupColumn::Order,
					])
					.to_owned(),
			)
			.exec(db)
			.await
			.map_err(LibraryError::DatabaseError)?;

		info!("Created default Devices group for library {}", library_id);

		// Create Locations group
		let locations_group_id =
			deterministic_library_default_uuid(library_id, "space_group", "Locations");
		let locations_type_json = serde_json::to_string(&GroupType::Locations)
			.map_err(|e| LibraryError::Other(format!("Failed to serialize group_type: {}", e)))?;

		let locations_group_model = crate::infra::db::entities::wing_group::ActiveModel {
			id: NotSet,
			uuid: Set(locations_group_id),
			wing_id: Set(wing_result.id),
			name: Set("Locations".to_string()),
			group_type: Set(locations_type_json),
			is_collapsed: Set(false),
			order: Set(1),
			created_at: Set(now.into()),
		};

		// Use atomic upsert to handle race conditions with sync
		GroupEntity::insert(locations_group_model)
			.on_conflict(
				sea_orm::sea_query::OnConflict::column(GroupColumn::Uuid)
					.update_columns([
						GroupColumn::WingId,
						GroupColumn::Name,
						GroupColumn::GroupType,
						GroupColumn::IsCollapsed,
						GroupColumn::Order,
					])
					.to_owned(),
			)
			.exec(db)
			.await
			.map_err(LibraryError::DatabaseError)?;

		info!("Created default Locations group for library {}", library_id);

		// Create Volumes group
		let volumes_group_id =
			deterministic_library_default_uuid(library_id, "space_group", "Volumes");
		let volumes_type_json = serde_json::to_string(&GroupType::Volumes)
			.map_err(|e| LibraryError::Other(format!("Failed to serialize group_type: {}", e)))?;

		let volumes_group_model = crate::infra::db::entities::wing_group::ActiveModel {
			id: NotSet,
			uuid: Set(volumes_group_id),
			wing_id: Set(wing_result.id),
			name: Set("Volumes".to_string()),
			group_type: Set(volumes_type_json),
			is_collapsed: Set(false),
			order: Set(2),
			created_at: Set(now.into()),
		};

		// Use atomic upsert to handle race conditions with sync
		GroupEntity::insert(volumes_group_model)
			.on_conflict(
				sea_orm::sea_query::OnConflict::column(GroupColumn::Uuid)
					.update_columns([
						GroupColumn::WingId,
						GroupColumn::Name,
						GroupColumn::GroupType,
						GroupColumn::IsCollapsed,
						GroupColumn::Order,
					])
					.to_owned(),
			)
			.exec(db)
			.await
			.map_err(LibraryError::DatabaseError)?;

		info!("Created default Volumes group for library {}", library_id);

		// Create Tags group
		let tags_group_id = deterministic_library_default_uuid(library_id, "space_group", "Tags");
		let tags_type_json = serde_json::to_string(&GroupType::Tags)
			.map_err(|e| LibraryError::Other(format!("Failed to serialize group_type: {}", e)))?;

		let tags_group_model = crate::infra::db::entities::wing_group::ActiveModel {
			id: NotSet,
			uuid: Set(tags_group_id),
			wing_id: Set(wing_result.id),
			name: Set("Tags".to_string()),
			group_type: Set(tags_type_json),
			is_collapsed: Set(false),
			order: Set(3),
			created_at: Set(now.into()),
		};

		// Use atomic upsert to handle race conditions with sync
		GroupEntity::insert(tags_group_model)
			.on_conflict(
				sea_orm::sea_query::OnConflict::column(GroupColumn::Uuid)
					.update_columns([
						GroupColumn::WingId,
						GroupColumn::Name,
						GroupColumn::GroupType,
						GroupColumn::IsCollapsed,
						GroupColumn::Order,
					])
					.to_owned(),
			)
			.exec(db)
			.await
			.map_err(LibraryError::DatabaseError)?;

		info!("Created default Tags group for library {}", library_id);

		// Create Sources group
		let sources_group_id =
			deterministic_library_default_uuid(library_id, "space_group", "Sources");
		let sources_type_json = serde_json::to_string(&GroupType::Sources)
			.map_err(|e| LibraryError::Other(format!("Failed to serialize group_type: {}", e)))?;

		let sources_group_model = crate::infra::db::entities::wing_group::ActiveModel {
			id: NotSet,
			uuid: Set(sources_group_id),
			wing_id: Set(wing_result.id),
			name: Set("Sources".to_string()),
			group_type: Set(sources_type_json),
			is_collapsed: Set(true),
			order: Set(4),
			created_at: Set(now.into()),
		};

		// Use atomic upsert to handle race conditions with sync
		GroupEntity::insert(sources_group_model)
			.on_conflict(
				sea_orm::sea_query::OnConflict::column(GroupColumn::Uuid)
					.update_columns([
						GroupColumn::WingId,
						GroupColumn::Name,
						GroupColumn::GroupType,
						GroupColumn::IsCollapsed,
						GroupColumn::Order,
					])
					.to_owned(),
			)
			.exec(db)
			.await
			.map_err(LibraryError::DatabaseError)?;

		info!("Created default Sources group for library {}", library_id);

		Ok(())
	}

	/// Create default OS-specific locations with IndexMode::None
	async fn create_default_locations(&self, context: Arc<CoreContext>, library: Arc<Library>) {
		use crate::domain::addressing::WingPath;
		use crate::location::{manager::LocationManager, IndexMode};
		use sea_orm::{ColumnTrait, EntityTrait, QueryFilter};
		use std::path::PathBuf;

		// Get home directory
		let home = match dirs::home_dir() {
			Some(h) => h,
			None => {
				warn!("Failed to get home directory, skipping default location creation");
				return;
			}
		};

		// Get OS-specific default locations
		let default_locations = Self::get_default_locations_for_os(&home);

		// Get current device UUID
		let device_uuid = crate::device::get_current_device_id();

		// Get device record from database
		let db = library.db().conn();
		let device = match entities::device::Entity::find()
			.filter(entities::device::Column::Uuid.eq(device_uuid))
			.one(db)
			.await
		{
			Ok(Some(dev)) => dev,
			Ok(None) => {
				error!("Current device not found in library database");
				return;
			}
			Err(e) => {
				error!("Failed to query device: {}", e);
				return;
			}
		};

		let device_slug = device.slug.clone();
		let device_id = device.id;

		// Create location manager
		let location_manager = LocationManager::new((*self.event_bus).clone());

		// Create each default location with IndexMode::None
		for (name, path) in default_locations {
			// Check if path exists
			if !path.exists() {
				debug!("Skipping non-existent default location: {:?}", path);
				continue;
			}

			let wing_path = WingPath::Physical {
				device_slug: device_slug.clone(),
				path: path.clone(),
			};

			match location_manager
				.add_location(
					library.clone(),
					wing_path,
					Some(name.clone()),
					device_id,
					IndexMode::None,
					None, // No action context
					None, // No job policies
					&context.volume_manager,
				)
				.await
			{
				Ok((location_id, _)) => {
					info!(
						"Created default location '{}' at {:?} ({})",
						name, path, location_id
					);
				}
				Err(e) => {
					warn!("Failed to create default location '{}': {}", name, e);
				}
			}
		}
	}

	/// Get default locations based on OS
	fn get_default_locations_for_os(home: &PathBuf) -> Vec<(String, PathBuf)> {
		let mut locations = Vec::new();

		if cfg!(target_os = "macos") {
			locations.push(("Desktop".to_string(), home.join("Desktop")));
			locations.push(("Documents".to_string(), home.join("Documents")));
			locations.push(("Downloads".to_string(), home.join("Downloads")));
			locations.push(("Pictures".to_string(), home.join("Pictures")));
			locations.push(("Music".to_string(), home.join("Music")));
			locations.push(("Movies".to_string(), home.join("Movies")));
		} else if cfg!(target_os = "linux") {
			locations.push(("Desktop".to_string(), home.join("Desktop")));
			locations.push(("Documents".to_string(), home.join("Documents")));
			locations.push(("Downloads".to_string(), home.join("Downloads")));
			locations.push(("Pictures".to_string(), home.join("Pictures")));
			locations.push(("Music".to_string(), home.join("Music")));
			locations.push(("Videos".to_string(), home.join("Videos")));
		} else if cfg!(target_os = "windows") {
			locations.push(("Desktop".to_string(), home.join("Desktop")));
			locations.push(("Documents".to_string(), home.join("Documents")));
			locations.push(("Downloads".to_string(), home.join("Downloads")));
			locations.push(("Pictures".to_string(), home.join("Pictures")));
			locations.push(("Music".to_string(), home.join("Music")));
			locations.push(("Videos".to_string(), home.join("Videos")));
		}

		locations
	}

	/// Check if this device created the library (is the only device)
	async fn is_library_creator(&self, library: &Arc<Library>) -> Result<bool> {
		let db = library.db();
		let device_id = self
			.device_manager
			.device_id()
			.map_err(|e| LibraryError::Other(format!("Failed to get device ID: {}", e)))?;

		// Count total devices in the library
		let device_count = entities::device::Entity::find()
			.count(db.conn())
			.await
			.map_err(LibraryError::DatabaseError)?;

		// If this is the only device, it's the creator
		if device_count == 1 {
			// Verify it's actually our device
			let our_device = entities::device::Entity::find()
				.filter(entities::device::Column::Uuid.eq(device_id))
				.one(db.conn())
				.await
				.map_err(LibraryError::DatabaseError)?;

			Ok(our_device.is_some())
		} else {
			// Multiple devices - not the creator
			Ok(false)
		}
	}

	/// Delete a library
	pub async fn delete_library(&self, id: Uuid, delete_data: bool) -> Result<()> {
		let (library, _changing) = self.withdraw(id).await?;

		// Keeping the data still closes the library, so its jobs, sync service, database
		// pool and lock file do not outlive its removal from the manager.
		let closed = if delete_data {
			library.delete().await.map(|_| ())
		} else {
			library.shutdown().await
		};
		remove_copies_of(&library).await;
		closed?;

		// Emit event
		self.event_bus.emit(Event::LibraryDeleted {
			id,
			name: library.name().await,
			deleted_data: delete_data,
		});

		info!("Deleted library {}", id);

		Ok(())
	}

	/// Start filesystem watching on the libraries directory
	pub async fn start_watching(&self) -> Result<()> {
		if *self.is_watching.read().await {
			warn!("Library watcher is already running");
			return Ok(());
		}

		// Get the primary search path (libraries directory)
		let watch_path = match self.search_paths.first() {
			Some(path) => path.clone(),
			None => {
				warn!("No search paths configured for library manager");
				return Ok(());
			}
		};

		// Ensure the directory exists
		if !watch_path.exists() {
			info!("Creating libraries directory: {:?}", watch_path);
			tokio::fs::create_dir_all(&watch_path).await?;
		}

		info!("Starting library watcher on {:?}", watch_path);

		let (tx, mut rx) = mpsc::channel(100);
		let tx_clone = tx.clone();

		let libraries = self.libraries.clone();
		let is_watching = self.is_watching.clone();
		let context = self.context.clone();

		// Create filesystem watcher
		let mut watcher = notify::recommended_watcher(
			move |res: std::result::Result<notify::Event, notify::Error>| {
				match res {
					Ok(event) => {
						// Use try_send since we're in a sync context
						if let Err(e) = tx_clone.try_send(event) {
							error!("Failed to send library watcher event: {}", e);
						}
					}
					Err(e) => {
						error!("Library filesystem watcher error: {}", e);
					}
				}
			},
		)?;

		// Configure with polling interval
		watcher.configure(Config::default().with_poll_interval(Duration::from_millis(500)))?;

		// Watch the libraries directory (non-recursive)
		watcher.watch(&watch_path, RecursiveMode::NonRecursive)?;

		// Store the watcher
		*self.watcher.write().await = Some(watcher);
		*self.is_watching.write().await = true;

		// Start event processing loop
		let task = tokio::spawn(async move {
			info!("Library watcher event loop started");

			// Debouncing: collect events and process them after a delay
			let mut pending_creates: HashMap<PathBuf, std::time::Instant> = HashMap::new();
			let mut pending_removes: HashMap<PathBuf, std::time::Instant> = HashMap::new();
			let debounce_duration = Duration::from_millis(500);

			loop {
				tokio::select! {
					Some(event) = rx.recv() => {
						if !*is_watching.read().await {
							info!("Library watcher shutting down");
							break;
						}

						let now = std::time::Instant::now();

						for path in &event.paths {
							// Only process .winglibrary directories
							if !is_library_directory(path) {
								continue;
							}

							match event.kind {
								kind if is_arrival(&kind) => {
									debug!("Library create event: {:?}", path);
									pending_creates.insert(path.clone(), now);
									pending_removes.remove(path);
								}
								notify::EventKind::Remove(_) => {
									debug!("Library remove event: {:?}", path);
									pending_removes.insert(path.clone(), now);
									pending_creates.remove(path);
								}
								_ => {}
							}
						}
					}
					_ = tokio::time::sleep(Duration::from_millis(100)) => {
						// Checked before the debounced work, not after it: a
						// create still inside its debounce at shutdown would
						// otherwise reopen the library `close_all` just closed.
						if !*is_watching.read().await {
							info!("Library watcher shutting down");
							break;
						}

						let now = std::time::Instant::now();

						// Process creates that have been stable for debounce duration
						let mut to_create = Vec::new();
						pending_creates.retain(|path, time| {
							if now.duration_since(*time) >= debounce_duration {
								to_create.push((path.clone(), *time));
								false
							} else {
								true
							}
						});

						for (path, event_time) in to_create {
							// Get the context
							let ctx = match context.read().await.as_ref() {
								Some(ctx) => ctx.clone(),
								None => {
									warn!("Core context not available, skipping library open");
									continue;
								}
							};
							let manager = ctx.libraries().await;
							manager.wait_from_event(&path, event_time).await;
						}

						// Process removes that have been stable for debounce duration
						let mut to_remove = Vec::new();
						pending_removes.retain(|path, time| {
							if now.duration_since(*time) >= debounce_duration {
								to_remove.push(path.clone());
								false
							} else {
								true
							}
						});

						for path in to_remove {
							// Check if the library directory no longer exists
							if !path.exists() {
								debug!("Processing library remove: {:?}", path);

								// Find the library by path
								let libs = libraries.read().await;
								let library_id = libs.iter()
									.find(|(_, lib)| lib.path() == path)
									.map(|(id, _)| *id);
								drop(libs);

								if let Some(id) = library_id {
									// Get context for closing library
									let ctx = match context.read().await.as_ref() {
										Some(ctx) => ctx.clone(),
										None => {
											warn!("Core context not available");
											continue;
										}
									};

									match ctx.libraries().await.close_library(id).await {
										Ok(_) => {
											info!("Auto-closed library {} (directory removed)", id);
										}
										Err(e) => {
											warn!("Failed to auto-close library {}: {}", id, e);
										}
									}
								}
							}
						}
					}
				}
			}

			info!("Library watcher event loop stopped");
		});
		*self.watcher_task.write().await = Some(task);

		Ok(())
	}

	/// Puts a library that appeared in the libraries folder on the waiting list.
	async fn wait_from_event(&self, path: &Path, event_time: std::time::Instant) {
		// In progress, or finished after this event: either way the event is
		// about a change of this process, not about a library dropped in.
		if self.changed_here(path, event_time).await {
			debug!("Library {:?} was changed here, leaving it alone", path);
			return;
		}
		let key = waiting::key(path).await;
		if self.waiting.contains(&key) {
			return;
		}
		match folder::state(path).await {
			Ok(State::Missing) => return,
			Ok(State::Unfinished) => {
				debug!("Library {:?} is not complete, looking again later", path);
				self.waiting.add(key, path);
				return;
			}
			Ok(State::Empty | State::Library) | Err(_) => {}
		}
		if let Ok(config) = LibraryConfig::load(&path.join("library.json")).await {
			if self.libraries.read().await.contains_key(&config.id) {
				debug!("Library {} already open, skipping", config.id);
				return;
			}
		}

		debug!("Library {:?} appeared, looking again later", path);
		let contents = folder::contents(path).await.unwrap_or_default();
		self.waiting.add_arriving(key.clone(), path, contents);
		// Whoever opens or closes it here says so first and takes it off the list then, so one
		// of the two sees the other.
		if self.changed_here(path, event_time).await {
			debug!("Library {:?} was changed here meanwhile", path);
			self.waiting.remove(&key);
		}
	}

	/// Stops opening libraries by itself, when they appear and when they become free.
	pub async fn stop_watching(&self) -> Result<()> {
		self.stop_waiting().await;

		if !*self.is_watching.read().await {
			return Ok(());
		}

		info!("Stopping library watcher");

		*self.is_watching.write().await = false;
		*self.watcher.write().await = None;

		// The loop may be mid-way through opening a library; let it finish
		// so the caller's `close_all` sees that library and closes it too.
		let task = self.watcher_task.write().await.take();
		if let Some(task) = task {
			if let Err(e) = task.await {
				warn!("Library watcher event loop ended abnormally: {}", e);
			}
		}

		info!("Library watcher stopped");

		Ok(())
	}

	/// Set the core context (needed for opening libraries in watcher)
	pub async fn set_context(&self, context: Arc<CoreContext>) {
		*self.context.write().await = Some(context);
	}
}

/// Removes what a protected library has readable outside of its folder.
async fn remove_copies_of(library: &Library) {
	if library.is_protected() {
		let copies = super::protected_cache_root(&library.core_context().data_dir)
			.join(library.id().to_string());
		remove_plain_copies(&copies).await;
	}
}

/// Removes temporary readable copies of protected libraries.
pub(crate) async fn remove_plain_copies(folder: &Path) {
	match tokio::fs::remove_dir_all(folder).await {
		Ok(()) => {}
		Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
		Err(e) => warn!("Failed to remove temporary copies in {:?}: {}", folder, e),
	}
}

/// Whether an event of the libraries folder can mean that a folder appeared in it.
///
/// Windows also reports a folder when something in it changes. That is every library that
/// is closed, as its lock file goes then, and it must not open again because of it.
fn is_arrival(kind: &notify::EventKind) -> bool {
	matches!(
		kind,
		notify::EventKind::Create(_)
			| notify::EventKind::Modify(notify::event::ModifyKind::Name(_))
	)
}

/// Check if a path is a library directory
fn is_library_directory(path: &Path) -> bool {
	crate::branding::is_library_dir_name(path)
}

/// Sanitize a filename for safe filesystem usage
fn sanitize_filename(name: &str) -> String {
	// Replace problematic characters
	name.chars()
		.map(|c| match c {
			'/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' => '-',
			c if c.is_control() => '-',
			c => c,
		})
		.collect::<String>()
		.trim()
		.to_string()
}

/// The watcher reports a library directory as the filesystem spells it, which
/// on macOS differs from the path a create call built (`/var` versus
/// `/private/var`), so both sides key on the canonical parent. The directory
/// itself may not exist yet when its creator registers it.
async fn creation_key(path: &Path) -> PathBuf {
	match (path.parent(), path.file_name()) {
		(Some(parent), Some(name)) => tokio::fs::canonicalize(parent)
			.await
			.map(|parent| parent.join(name))
			.unwrap_or_else(|_| path.to_path_buf()),
		_ => path.to_path_buf(),
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use tempfile::TempDir;

	#[tokio::test]
	async fn test_sanitize_filename() {
		assert_eq!(sanitize_filename("My Library"), "My Library");
		assert_eq!(sanitize_filename("My/Library"), "My-Library");
		assert_eq!(sanitize_filename("My\\Library"), "My-Library");
		assert_eq!(sanitize_filename("My:Library"), "My-Library");
		assert_eq!(sanitize_filename("My*Library?"), "My-Library-");
	}

	/// What the watcher of the libraries folder hears while a library in it closes.
	///
	/// macOS reports the creation of the folder once more, which happened before.
	#[cfg(not(target_os = "macos"))]
	#[test]
	fn closing_a_library_is_no_arrival() {
		let dir = TempDir::new().unwrap();
		let closing = dir.path().join("Closing.winglibrary");
		std::fs::create_dir(&closing).unwrap();
		let lock = LibraryLock::acquire(&closing).unwrap();
		let (sender, events) = std::sync::mpsc::channel();
		let mut watcher = notify::recommended_watcher(move |event| {
			let _ = sender.send(event);
		})
		.unwrap();
		watcher
			.watch(dir.path(), RecursiveMode::NonRecursive)
			.unwrap();

		// Its file goes with it.
		drop(lock);
		let created = dir.path().join("Created.winglibrary");
		std::fs::create_dir(&created).unwrap();
		let from = dir.path().join("elsewhere");
		std::fs::create_dir(&from).unwrap();
		let moved = dir.path().join("Moved.winglibrary");
		std::fs::rename(&from, &moved).unwrap();

		let mut arrived = std::collections::HashSet::new();
		let mut changes = 0;
		// Windows has to report the change, or nothing here needs to tell the two apart.
		while arrived.len() < 2 || (cfg!(windows) && changes == 0) {
			let event = events
				.recv_timeout(Duration::from_secs(30))
				.unwrap_or_else(|_| panic!("arrived: {arrived:?}, changes: {changes}"))
				.unwrap();
			for path in &event.paths {
				if path.file_name() == closing.file_name() {
					assert!(!is_arrival(&event.kind), "{event:?}");
					changes += 1;
				} else if is_library_directory(path) && is_arrival(&event.kind) {
					arrived.insert(path.file_name().unwrap().to_owned());
				}
			}
		}
	}

	#[tokio::test]
	async fn test_is_library_directory() {
		assert!(is_library_directory(Path::new(
			"/path/to/My Library.winglibrary"
		)));
		assert!(!is_library_directory(Path::new("/path/to/My Library")));
		assert!(!is_library_directory(Path::new("/path/to/My Library.txt")));
	}
}
