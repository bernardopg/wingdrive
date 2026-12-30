//! Volume Manager - Central management for all volume operations

use crate::infra::db::entities;
use crate::infra::event::{Event, EventBus};
use crate::infra::sync::ChangeType;
use crate::library::LibraryManager;
use crate::volume::{
	detection,
	drives::{self, UnmountedDrive},
	error::{VolumeError, VolumeResult},
	medium::{ClassEvidence, ClassSignal},
	physical_disk,
	types::{
		DiskType, FileSystem, TrackedVolume, Volume, VolumeDetectionConfig, VolumeFingerprint,
		VolumeInfo, VolumeType, WingDriveVolumeId,
	},
	VolumeExt,
};
use crate::Core;
use notify::{RecommendedWatcher, RecursiveMode, Watcher};
use sea_orm::ExprTrait;
use sea_orm::{ActiveModelTrait, ColumnTrait, EntityTrait, PaginatorTrait, QueryFilter, Set};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Weak};
use std::time::Duration as StdDuration;
use tokio::{fs, sync::RwLock, time::Duration};
use tracing::{debug, error, info, instrument, warn};
use uuid::Uuid;

/// Filename for WingDrive volume identifier files

/// Get platform-specific directories to watch for volume mount changes
fn get_volume_watch_paths() -> Vec<PathBuf> {
	let mut paths = Vec::new();

	#[cfg(target_os = "macos")]
	{
		paths.push(PathBuf::from("/Volumes"));
		// Note: System volumes like / and /System/Volumes/Data are typically stable
	}

	#[cfg(target_os = "linux")]
	{
		paths.push(PathBuf::from("/media"));
		paths.push(PathBuf::from("/mnt"));
		// Note: Could also watch /proc/mounts but that's more complex
	}

	#[cfg(target_os = "windows")]
	{
		// Windows drive letters are harder to watch - we'll rely on polling for now
		// Could potentially use WMI events in the future
	}

	#[cfg(target_os = "ios")]
	{
		// iOS doesn't support filesystem watching for volumes
		// Volume changes detected via app lifecycle events instead
		// See VolumeManager::refresh_on_lifecycle_event()
	}

	// Filter to only existing directories
	paths.into_iter().filter(|p: &PathBuf| p.exists()).collect()
}

/// Whether the free space differs enough from the last report to tell the clients again.
///
/// The system disk of a computer in use has another number at every refresh, and each report
/// makes every open library count its statistics again. A step is a thousandth of the disk,
/// which a bar cannot show, or a twentieth of what was free, for a disk that is almost full.
fn free_space_moved(reported: u64, now: u64, capacity: u64) -> bool {
	let step = std::cmp::max(1, std::cmp::min(capacity / 1000, reported / 20));
	now.abs_diff(reported) >= step
}

/// Drops the cached volumes of the paths under a mount point.
///
/// A path looked up while its disk was away was cached as part of the disk below it, and kept
/// that answer after the disk returned, so its location never came back.
fn forget_paths_under(cache: &mut HashMap<PathBuf, VolumeFingerprint>, mount_point: &Path) {
	cache.retain(|path, _| !path.starts_with(mount_point));
}

/// The probe to carry over to a volume that was detected again.
///
/// Detection starts from nothing each time, and only the user can ask for another probe. A probe
/// of another disk, mounted at the same place before, says nothing about this one. The disk of a
/// row from 3.20.0 cannot be compared, but the row got its volume by more than its place.
fn last_probe<'a>(
	disk: &Option<String>,
	seen: impl IntoIterator<Item = (&'a ClassEvidence, &'a Option<String>)>,
) -> Option<ClassSignal> {
	seen.into_iter()
		.filter(|(_, seen_on)| {
			let is_retired = |disk: &String| physical_disk::is_retired(disk);
			*seen_on == disk || seen_on.as_ref().is_some_and(is_retired)
		})
		.find_map(|(evidence, _)| evidence.probe().cloned())
}

/// What a library knows about a volume that detection found.
struct TrackedRow {
	library_id: Uuid,
	volume: TrackedVolume,
}

/// Central manager for volume detection, monitoring, and operations
pub struct VolumeManager {
	/// Device ID for this manager
	pub(crate) device_id: uuid::Uuid,

	/// Currently known volumes, indexed by fingerprint
	volumes: Arc<RwLock<HashMap<VolumeFingerprint, Volume>>>,

	/// The free space of each volume that clients last heard of
	reported_space: Arc<RwLock<HashMap<VolumeFingerprint, u64>>>,

	/// Cache mapping paths to volume fingerprints for fast lookup
	path_cache: Arc<RwLock<HashMap<PathBuf, VolumeFingerprint>>>,

	/// Cache mapping mount points to fingerprints for O(1) cloud volume lookup
	/// Format: "s3://bucket" -> fingerprint
	mount_point_cache: Arc<RwLock<HashMap<String, VolumeFingerprint>>>,

	/// Configuration for volume detection
	config: VolumeDetectionConfig,

	/// Event bus for emitting volume events
	events: Arc<EventBus>,

	/// Whether the manager is currently running monitoring
	is_monitoring: Arc<RwLock<bool>>,

	/// File system watcher for real-time volume change detection
	volume_watcher: Arc<RwLock<Option<RecommendedWatcher>>>,

	/// Weak reference to library manager for database operations
	library_manager: Arc<RwLock<Option<Weak<LibraryManager>>>>,

	/// Mount a removable drive as soon as it is plugged in (`services.auto_mount_removable`).
	auto_mount_removable: Arc<AtomicBool>,

	/// Drives plugged in but not mounted, from the last scan.
	unmounted_drives: Arc<RwLock<Vec<UnmountedDrive>>>,
}

/// How often Linux checks `/proc/self/mounts` and `/sys/class/block` for a drive that was
/// plugged in, pulled out, mounted or unmounted.
const DRIVE_POLL: Duration = Duration::from_secs(2);

/// Scans after a change: a new partition gets its filesystem type from udev a moment after it
/// appears, and another automounter may be mounting it at the same time.
const DRIVE_SETTLE_SCANS: u8 = 3;

impl VolumeManager {
	/// Create a new VolumeManager instance
	pub fn new(
		device_id: uuid::Uuid,
		config: VolumeDetectionConfig,
		events: Arc<EventBus>,
	) -> Self {
		Self {
			device_id,
			volumes: Arc::new(RwLock::new(HashMap::new())),
			reported_space: Default::default(),
			path_cache: Arc::new(RwLock::new(HashMap::new())),
			mount_point_cache: Arc::new(RwLock::new(HashMap::new())),
			config,
			events,
			is_monitoring: Arc::new(RwLock::new(false)),
			volume_watcher: Arc::new(RwLock::new(None)),
			library_manager: Arc::new(RwLock::new(None)),
			auto_mount_removable: Arc::new(AtomicBool::new(true)),
			unmounted_drives: Arc::new(RwLock::new(Vec::new())),
		}
	}

	/// Turn mounting removable drives on plug in on or off.
	pub fn set_auto_mount_removable(&self, enabled: bool) {
		self.auto_mount_removable.store(enabled, Ordering::Relaxed);
	}

	/// Whether removable drives mount on their own when plugged in.
	pub fn auto_mount_removable(&self) -> bool {
		self.auto_mount_removable.load(Ordering::Relaxed)
	}

	/// Drives plugged in but not mounted, removable ones first.
	pub async fn unmounted_drives(&self) -> Vec<UnmountedDrive> {
		self.unmounted_drives.read().await.clone()
	}

	/// Mount a drive that is plugged in and not mounted, and return where it was mounted.
	pub async fn mount_drive(self: &Arc<Self>, device: &str) -> Result<PathBuf, String> {
		if !drives::is_device_path(device) {
			return Err(format!("{device} is not a device path"));
		}
		let devices = drives::block_devices().await;
		if !drives::unmounted_drives(&devices)
			.iter()
			.any(|drive| drive.device == device)
		{
			return Err(format!("{device} is not a drive that can be mounted"));
		}
		let mount_point = drives::mount(device).await?;
		info!("Mounted {} at {}", device, mount_point.display());
		self.refresh_after_mount_change().await;
		Ok(mount_point)
	}

	/// Refresh the volumes and the drive list right after a mount or an eject, instead of
	/// waiting for the next poll.
	pub async fn refresh_after_mount_change(self: &Arc<Self>) {
		if let Err(e) = self.refresh_volumes().await {
			warn!("Volume refresh after a mount change failed: {}", e);
		}
		let devices = drives::block_devices().await;
		Self::store_drives(&self.unmounted_drives, &self.events, &devices).await;
	}

	/// Keep the drive list from `devices` and tell clients when it changed.
	async fn store_drives(
		store: &RwLock<Vec<UnmountedDrive>>,
		events: &EventBus,
		devices: &[drives::BlockDevice],
	) -> Vec<UnmountedDrive> {
		let list = drives::unmounted_drives(devices);
		let mut current = store.write().await;
		if *current != list {
			*current = list.clone();
			events.emit(Event::DrivesChanged {
				unmounted: list.len() as u32,
			});
		}
		list
	}

	/// Set the library manager reference
	pub async fn set_library_manager(&self, library_manager: Weak<LibraryManager>) {
		*self.library_manager.write().await = Some(library_manager);
	}

	/// Initialize the volume manager and perform initial detection
	#[instrument(skip(self))]
	pub async fn initialize(self: &Arc<Self>) -> VolumeResult<()> {
		info!("Initializing volume manager");

		// Perform initial volume detection (for local volumes)
		self.refresh_volumes().await?;

		// Start monitoring if configured
		if self.config.refresh_interval_secs > 0 {
			self.start_monitoring().await;
		}

		info!(
			"Volume manager initialized with {} volumes",
			self.volumes.read().await.len()
		);

		Ok(())
	}

	/// Load cloud volumes from the database and restore them to the in-memory HashMap
	/// This should be called after libraries are loaded
	pub async fn load_cloud_volumes_from_db(
		&self,
		libraries: &[std::sync::Arc<crate::library::Library>],
		key_manager: std::sync::Arc<crate::crypto::key_manager::KeyManager>,
	) -> VolumeResult<()> {
		use crate::crypto::cloud_credentials::CloudCredentialManager;

		let mut loaded_count = 0;

		for library in libraries {
			let db = library.db().conn();

			// Provider storage is marked as a network drive, and so is a mounted share, which has no
			// credentials and is found by detection.
			let cloud_volumes: Vec<_> = entities::volume::Entity::find()
				.filter(entities::volume::Column::IsNetworkDrive.eq(true))
				.all(db)
				.await
				.map_err(|e| VolumeError::Database(e.to_string()))?
				.into_iter()
				.filter(|row| row.to_tracked_volume().to_offline_volume().is_cloud())
				.collect();

			info!(
				"Found {} cloud volumes in database for library {}",
				cloud_volumes.len(),
				library.id()
			);

			for db_volume in cloud_volumes {
				let fingerprint = VolumeFingerprint(db_volume.fingerprint.clone());

				// Integration volumes (Google Drive accounts) are restored by the
				// integration service, which owns their OAuth grants.
				if db_volume
					.cloud_config
					.as_deref()
					.is_some_and(|config| config.contains("\"integration\""))
				{
					continue;
				}

				// Skip if already loaded
				if self.get_volume(&fingerprint).await.is_some() {
					continue;
				}

				// Try to load credentials and recreate the backend
				let credential_manager = CloudCredentialManager::new(
					key_manager.clone(),
					library.db().clone(),
					library.id(),
				);

				match credential_manager
					.get_credential(library.id(), &db_volume.fingerprint)
					.await
				{
					Ok(credential) => {
						// Get mount point from database (for display and cache purposes)
						let mount_point_str = match &db_volume.mount_point {
							Some(mp) => mp,
							None => {
								warn!("No mount point for cloud volume {}", fingerprint.0);
								continue;
							}
						};

						// Get cloud identifier from database (actual bucket/drive/container name)
						let cloud_identifier = match &db_volume.cloud_identifier {
							Some(id) => id,
							None => {
								warn!("No cloud identifier for cloud volume {}", fingerprint.0);
								continue;
							}
						};

						// Parse cloud_config JSON if available
						let cloud_config: Option<serde_json::Value> = db_volume
							.cloud_config
							.as_ref()
							.and_then(|s| serde_json::from_str(s).ok());
						let config_value = |key: &str| {
							cloud_config
								.as_ref()
								.and_then(|c| c.get(key))
								.and_then(|v| v.as_str())
								.map(String::from)
						};
						// `volumes.add_cloud` stores the root in the config and uses "root" as
						// the identifier of a volume without one. Passing that identifier as the
						// root reopened the volume inside a folder named "root" after a restart.
						let saved_root = config_value("root").or_else(|| {
							(cloud_config.is_none() && cloud_identifier != "root")
								.then(|| cloud_identifier.clone())
						});

						let backend_result = match credential.service {
							crate::volume::CloudServiceType::S3 => {
								if let crate::crypto::cloud_credentials::CredentialData::AccessKey {
									access_key_id,
									secret_access_key,
									..
								} = &credential.data
								{
									// Extract region from cloud_config, or default to us-east-1
									let region = cloud_config
										.as_ref()
										.and_then(|c| c.get("region"))
										.and_then(|r| r.as_str())
										.unwrap_or("us-east-1");

									let endpoint = cloud_config
										.as_ref()
										.and_then(|c| c.get("endpoint"))
										.and_then(|e| e.as_str())
										.map(String::from);

									crate::volume::CloudBackend::new_s3(
										cloud_identifier,
										region,
										access_key_id,
										secret_access_key,
										endpoint,
									).await
								} else {
									warn!("Invalid credential type for S3 volume {}", fingerprint.0);
									continue;
								}
							}
							crate::volume::CloudServiceType::GoogleDrive => {
								// Drive volumes come from the Google integration; a row without
								// its integration marker predates it and cannot authenticate.
								warn!("Skipping Google Drive volume {} without an integration account; reconnect it in Settings > Integrations", fingerprint.0);
								continue;
							}
							crate::volume::CloudServiceType::OneDrive => {
								if let crate::crypto::cloud_credentials::CredentialData::OAuth {
									access_token,
									refresh_token,
									client_id,
									client_secret,
								} = &credential.data
								{
									crate::volume::CloudBackend::new_onedrive(
										access_token,
										refresh_token,
										client_id,
										client_secret,
										saved_root.clone(),
									).await
								} else {
									warn!("Invalid credential type for OneDrive volume {}", fingerprint.0);
									continue;
								}
							}
							crate::volume::CloudServiceType::Dropbox => {
								if let crate::crypto::cloud_credentials::CredentialData::OAuth {
									refresh_token,
									client_id,
									client_secret,
									..
								} = &credential.data
								{
									crate::volume::CloudBackend::new_dropbox(
										refresh_token,
										client_id,
										client_secret,
										saved_root.clone(),
									).await
								} else {
									warn!("Invalid credential type for Dropbox volume {}", fingerprint.0);
									continue;
								}
							}
							crate::volume::CloudServiceType::AzureBlob => {
								if let crate::crypto::cloud_credentials::CredentialData::AccessKey {
									access_key_id,
									secret_access_key,
									..
								} = &credential.data
								{
									crate::volume::CloudBackend::new_azure_blob(
										cloud_identifier,
										access_key_id,
										secret_access_key,
										config_value("endpoint"),
									).await
								} else {
									warn!("Invalid credential type for Azure Blob volume {}", fingerprint.0);
									continue;
								}
							}
							crate::volume::CloudServiceType::GoogleCloudStorage => {
								if let crate::crypto::cloud_credentials::CredentialData::ApiKey(service_account_json) = &credential.data {
									crate::volume::CloudBackend::new_google_cloud_storage(
										cloud_identifier,
										service_account_json,
										saved_root.clone(),
										config_value("endpoint"),
									).await
								} else {
									warn!("Invalid credential type for GCS volume {}", fingerprint.0);
									continue;
								}
							}
							_ => {
								warn!("Unsupported cloud service type {:?} for volume {}", credential.service, fingerprint.0);
								continue;
							}
						};

						match backend_result {
							Ok(backend) => {
								let now = crate::timestamp::Timestamp::now();

								let volume = Volume {
									id: db_volume.uuid,
									fingerprint: fingerprint.clone(),
									device_id: db_volume.device_id,
									name: db_volume
										.display_name
										.clone()
										.unwrap_or_else(|| "Cloud Volume".to_string()),
									library_id: None,
									is_tracked: true,
									mount_point: std::path::PathBuf::from(mount_point_str),
									mount_points: vec![std::path::PathBuf::from(mount_point_str)],
									volume_type: crate::volume::types::VolumeType::Cloud,
									mount_type: crate::volume::types::MountType::Network,
									disk_type: crate::volume::types::DiskType::Unknown,
									class_evidence: Default::default(),
									user_class: None,
									physical_disk: None,
									file_system: crate::volume::types::FileSystem::Other(format!(
										"{:?}",
										credential.service
									)),
									total_capacity: db_volume.total_capacity.unwrap_or(0) as u64,
									available_space: db_volume.available_capacity.unwrap_or(0)
										as u64,
									is_read_only: false,
									is_mounted: true,
									hardware_id: None,
									backend: Some(Arc::new(backend)),
									former: Default::default(),
									cloud_identifier: db_volume.cloud_identifier.clone(),
									cloud_config,
									apfs_container: None,
									container_volume_id: None,
									path_mappings: Vec::new(),
									is_user_visible: db_volume.is_user_visible.unwrap_or(true),
									auto_track_eligible: db_volume
										.auto_track_eligible
										.unwrap_or(false),
									read_speed_mbps: db_volume.read_speed_mbps.map(|s| s as u64),
									write_speed_mbps: db_volume.write_speed_mbps.map(|s| s as u64),
									created_at: db_volume.tracked_at,
									updated_at: now,
									last_seen_at: db_volume.last_seen_at,
									total_files: None,
									total_directories: None,
									last_stats_update: None,
									display_name: db_volume.display_name.clone(),
									is_favorite: false,
									color: None,
									icon: None,
									error_message: None,
									supports_block_cloning: false,
								};

								let mut volumes = self.volumes.write().await;

								volumes.insert(fingerprint.clone(), volume.clone());

								// Update mount point cache for fast cloud volume lookup using cloud_identifier
								if let Some(ref cloud_id) = volume.cloud_identifier {
									let cache_key =
										format!("{}://{}", credential.service.scheme(), cloud_id);
									let mut mount_point_cache =
										self.mount_point_cache.write().await;
									mount_point_cache.insert(cache_key, fingerprint.clone());
								}

								loaded_count += 1;
								info!(
									"Loaded cloud volume {} ({:?}) from database",
									db_volume
										.display_name
										.as_ref()
										.unwrap_or(&"Unknown".to_string()),
									credential.service
								);
							}
							Err(e) => {
								warn!(
									"Failed to recreate cloud backend for volume {}: {}",
									fingerprint.0, e
								);
							}
						}
					}
					Err(e) => {
						warn!("Failed to load credentials for cloud volume {} ({}): {}. The volume will not be available until credentials are re-entered by removing and re-adding the volume.",
							db_volume.display_name.as_ref().unwrap_or(&"Unknown".to_string()),
							fingerprint.0,
							e
						);
					}
				}
			}
		}

		info!("Loaded {} cloud volumes from database", loaded_count);
		Ok(())
	}

	/// Whether the background detection of volume changes runs
	pub async fn is_monitoring(&self) -> bool {
		*self.is_monitoring.read().await
	}

	/// Start background monitoring of volume changes
	pub async fn start_monitoring(&self) {
		if *self.is_monitoring.read().await {
			warn!("Volume monitoring already started");
			return;
		}

		*self.is_monitoring.write().await = true;

		// Start file system watcher for real-time detection
		self.start_volume_watcher().await;

		// Notice drives being plugged in, mounted and pulled out within seconds
		#[cfg(target_os = "linux")]
		self.start_drive_poll();

		// Continue with existing timer-based monitoring as fallback
		let volumes = self.volumes.clone();
		let reported_space = self.reported_space.clone();
		let path_cache = self.path_cache.clone();
		let events = self.events.clone();
		let config = self.config.clone();
		let is_monitoring = self.is_monitoring.clone();
		let library_manager = self.library_manager.clone();
		let device_id = self.device_id;

		tokio::spawn(async move {
			info!(
				"Starting volume monitoring (refresh every {}s)",
				config.refresh_interval_secs
			);

			let mut interval =
				tokio::time::interval(Duration::from_secs(config.refresh_interval_secs));

			while *is_monitoring.read().await {
				interval.tick().await;

				if let Err(e) = Self::refresh_volumes_internal(
					device_id,
					&volumes,
					&reported_space,
					&path_cache,
					&events,
					&config,
					&library_manager,
				)
				.await
				{
					error!("Error during volume refresh: {}", e);
				}
			}

			info!("Volume monitoring stopped");
		});
	}

	/// Poll the mount table and the block devices, refresh the volumes when either changes, and
	/// mount removable drives that were plugged in since the last scan.
	///
	/// UDisks2 mounts under `/run/media/<user>`, which the directory watcher does not see, and a
	/// drive that is plugged in but not mounted shows up only in `/sys/class/block`.
	#[cfg(target_os = "linux")]
	fn start_drive_poll(&self) {
		let volumes = self.volumes.clone();
		let reported_space = self.reported_space.clone();
		let path_cache = self.path_cache.clone();
		let events = self.events.clone();
		let config = self.config.clone();
		let library_manager = self.library_manager.clone();
		let device_id = self.device_id;
		let is_monitoring = self.is_monitoring.clone();
		let unmounted = self.unmounted_drives.clone();
		let auto_mount = self.auto_mount_removable.clone();

		tokio::spawn(async move {
			let devices = drives::block_devices().await;
			// Drives already plugged in at start are left as they are.
			let mut known = drives::known_filesystems(&devices);
			Self::store_drives(&unmounted, &events, &devices).await;
			let mut signature = drives::mount_signature();
			let mut settle = 0u8;
			let mut tick = tokio::time::interval(DRIVE_POLL);

			while *is_monitoring.read().await {
				tick.tick().await;
				let current = drives::mount_signature();
				if current != signature {
					signature = current;
					settle = DRIVE_SETTLE_SCANS;
				}
				if settle == 0 {
					continue;
				}
				settle -= 1;

				if let Err(e) = Self::refresh_volumes_internal(
					device_id,
					&volumes,
					&reported_space,
					&path_cache,
					&events,
					&config,
					&library_manager,
				)
				.await
				{
					error!("Error during drive-triggered volume refresh: {}", e);
				}
				let devices = drives::block_devices().await;
				let list = Self::store_drives(&unmounted, &events, &devices).await;
				let plugged_in: Vec<String> = list
					.iter()
					.filter(|drive| drive.removable && !known.contains(&drive.device))
					.map(|drive| drive.device.clone())
					.collect();
				known = drives::known_filesystems(&devices);

				if !auto_mount.load(Ordering::Relaxed) {
					continue;
				}
				for device in plugged_in {
					match drives::mount(&device).await {
						Ok(path) => {
							info!("Mounted {} at {}", device, path.display());
							settle = std::cmp::max(settle, 1);
						}
						// Another automounter (udiskie, a desktop) may have mounted it first.
						Err(e) => debug!("Did not mount {}: {}", device, e),
					}
				}
			}
		});
	}

	/// Start file system watcher for real-time volume change detection
	async fn start_volume_watcher(&self) {
		let watch_paths = get_volume_watch_paths();
		if watch_paths.is_empty() {
			debug!("No volume watch paths available on this platform, using timer-based monitoring only");
			return;
		}

		let volumes = self.volumes.clone();
		let reported_space = self.reported_space.clone();
		let path_cache = self.path_cache.clone();
		let events = self.events.clone();
		let config = self.config.clone();
		let library_manager = self.library_manager.clone();
		let device_id = self.device_id;
		let is_monitoring = self.is_monitoring.clone();

		// Create the watcher
		let (tx, mut rx) = tokio::sync::mpsc::channel(100);

		let watcher = notify::recommended_watcher(move |result: notify::Result<notify::Event>| {
			match result {
				Ok(event) => {
					// Send the event to our async handler
					if let Err(_) = tx.blocking_send(event) {
						// Channel closed, watcher is stopping
					}
				}
				Err(e) => {
					error!("Volume watcher error: {}", e);
				}
			}
		});

		match watcher {
			Ok(mut watcher) => {
				// Watch the volume directories
				for path in &watch_paths {
					if let Err(e) = watcher.watch(path, RecursiveMode::NonRecursive) {
						warn!("Failed to watch {}: {}", path.display(), e);
					} else {
						info!("Watching {} for volume changes", path.display());
					}
				}

				// Store the watcher
				*self.volume_watcher.write().await = Some(watcher);

				// Handle events
				tokio::spawn(async move {
					while let Some(event) = rx.recv().await {
						if !*is_monitoring.read().await {
							break;
						}

						// Check if this is a mount/unmount event
						if event.kind.is_create() || event.kind.is_remove() {
							debug!("Volume change detected: {:?}", event);

							// Debounce rapid events (reduced from 500ms for faster response)
							tokio::time::sleep(Duration::from_millis(200)).await;

							let start_time = std::time::Instant::now();

							// Trigger volume refresh
							match Self::refresh_volumes_internal(
								device_id,
								&volumes,
								&reported_space,
								&path_cache,
								&events,
								&config,
								&library_manager,
							)
							.await
							{
								Ok(()) => {
									let elapsed = start_time.elapsed();
									info!(
										"Event-triggered volume refresh completed in {:?}",
										elapsed
									);
								}
								Err(e) => {
									error!("Error during event-triggered volume refresh: {}", e);
								}
							}
						}
					}
					debug!("Volume watcher event handler stopped");
				});
			}
			Err(e) => {
				warn!("Failed to create volume watcher: {}", e);
			}
		}
	}

	/// Stop background monitoring
	pub async fn stop_monitoring(&self) {
		*self.is_monitoring.write().await = false;

		// Stop the file system watcher
		if let Some(_watcher) = self.volume_watcher.write().await.take() {
			debug!("Volume watcher stopped");
		}

		info!("Volume monitoring stopped");
	}

	/// Refresh all volumes and detect changes
	#[instrument(skip(self))]
	pub async fn refresh_volumes(self: &Arc<Self>) -> VolumeResult<()> {
		Self::refresh_volumes_internal(
			self.device_id,
			&self.volumes,
			&self.reported_space,
			&self.path_cache,
			&self.events,
			&self.config,
			&self.library_manager,
		)
		.await
	}

	/// Internal implementation of volume refresh
	async fn refresh_volumes_internal(
		device_id: uuid::Uuid,
		volumes: &Arc<RwLock<HashMap<VolumeFingerprint, Volume>>>,
		reported_space: &RwLock<HashMap<VolumeFingerprint, u64>>,
		path_cache: &Arc<RwLock<HashMap<PathBuf, VolumeFingerprint>>>,
		events: &Arc<EventBus>,
		config: &VolumeDetectionConfig,
		library_manager: &RwLock<Option<Weak<LibraryManager>>>,
	) -> VolumeResult<()> {
		debug!("Refreshing volumes for device {}", device_id);

		// Detect current volumes
		let detected_volumes = detection::detect_volumes(device_id, config).await?;
		Self::merge_detected(
			device_id,
			volumes,
			reported_space,
			path_cache,
			events,
			library_manager,
			detected_volumes,
		)
		.await;
		Ok(())
	}

	/// Replaces the known volumes by the detected ones, with what the libraries know about them,
	/// and tells clients what changed.
	async fn merge_detected(
		device_id: uuid::Uuid,
		volumes: &RwLock<HashMap<VolumeFingerprint, Volume>>,
		reported_space: &RwLock<HashMap<VolumeFingerprint, u64>>,
		path_cache: &RwLock<HashMap<PathBuf, VolumeFingerprint>>,
		events: &Arc<EventBus>,
		library_manager: &RwLock<Option<Weak<LibraryManager>>>,
		detected_volumes: Vec<Volume>,
	) {
		debug!("VOLUME_DETECT: Detected {} volumes", detected_volumes.len());
		for vol in &detected_volumes {
			debug!(
				"VOLUME_DETECT: Found '{}' at {} - Type: {:?}, Auto-track: {}",
				vol.name,
				vol.mount_point.display(),
				vol.volume_type,
				vol.auto_track_eligible
			);
		}

		// Query database for tracked volumes to merge metadata
		let mut tracked_volumes_map: HashMap<VolumeFingerprint, TrackedRow> = HashMap::new();
		if let Some(lib_mgr) = library_manager.read().await.as_ref() {
			if let Some(lib_mgr) = lib_mgr.upgrade() {
				let libraries = lib_mgr.get_open_libraries().await;
				debug!("DB_MERGE: Found {} open libraries", libraries.len());
				for library in libraries {
					let db = library.db().conn();
					if let Err(error) = adopt_former_rows(db, device_id, &detected_volumes).await {
						warn!("Could not update the identity of tracked volumes: {error}");
					}
					debug!(
						"DB_MERGE: Querying library {} for tracked volumes on device {}",
						library.id(),
						device_id
					);
					if let Ok(tracked_vols) = entities::volume::Entity::find()
						.filter(entities::volume::Column::DeviceId.eq(device_id))
						.all(library.db().conn())
						.await
					{
						debug!(
							"DB_MERGE: Found {} tracked volumes in library {}",
							tracked_vols.len(),
							library.id()
						);
						for db_vol in tracked_vols {
							let fingerprint = VolumeFingerprint(db_vol.fingerprint.clone());
							debug!("DB_MERGE: Found tracked volume - fingerprint: {}, display_name: {:?}, read_speed: {:?}, write_speed: {:?}",
								fingerprint.short_id(), db_vol.display_name, db_vol.read_speed_mbps, db_vol.write_speed_mbps);
							let mut row = TrackedRow {
								library_id: library.id(),
								volume: db_vol.to_tracked_volume(),
							};
							// Every open library shares the detected volume. One without a choice
							// must not hide the choice made in another.
							if let Some(other) = tracked_volumes_map.remove(&fingerprint) {
								row.volume.user_class =
									row.volume.user_class.or(other.volume.user_class);
							}
							tracked_volumes_map.insert(fingerprint, row);
						}
					} else {
						debug!(
							"DB_MERGE: Failed to query tracked volumes for library {}",
							library.id()
						);
					}
				}
			} else {
				debug!("DB_MERGE: Library manager weak reference could not be upgraded");
			}
		} else {
			debug!("DB_MERGE: No library manager reference available");
		}

		let mut current_volumes = volumes.write().await;
		let mut reported_space = reported_space.write().await;
		let mut cache = path_cache.write().await;

		// Track which volumes we've seen in this refresh
		let mut seen_fingerprints = std::collections::HashSet::new();

		// Process detected volumes
		for mut detected in detected_volumes {
			let fingerprint = detected.fingerprint.clone();
			seen_fingerprints.insert(fingerprint.clone());

			// Merge tracked volume metadata from database
			let tracked = tracked_volumes_map.get(&fingerprint);
			let known_at = current_volumes
				.get(&fingerprint)
				.map(|volume| volume.mount_point.clone())
				.or_else(|| tracked?.volume.mount_point.as_ref().map(PathBuf::from));
			if let Some(known_at) = known_at {
				stay_at(&mut detected, &known_at);
			}
			if let Some(TrackedRow { library_id, volume }) = tracked {
				detected.id = volume.uuid;
				detected.is_tracked = true;
				detected.library_id = Some(*library_id);
				if let Some(name) = &volume.display_name {
					detected.display_name = Some(name.clone());
				}
				detected.read_speed_mbps = volume.read_speed_mbps.map(u64::from);
				detected.write_speed_mbps = volume.write_speed_mbps.map(u64::from);
				detected.user_class = volume.user_class.clone();
			}
			let existing = current_volumes.get(&fingerprint);
			let known = existing.map(|volume| (&volume.class_evidence, &volume.physical_disk));
			let stored = tracked.map(|row| (&row.volume.class_evidence, &row.volume.physical_disk));
			let probe = last_probe(&detected.physical_disk, known.into_iter().chain(stored));
			if let Some(probe) = probe {
				detected.set_probe(probe);
			}

			debug!(
				"Processing volume '{}' with fingerprint {} (exists in cache: {}, is_tracked: {})",
				detected.name,
				fingerprint.short_id(),
				current_volumes.contains_key(&fingerprint),
				detected.is_tracked
			);

			match current_volumes.get(&fingerprint) {
				Some(existing) => {
					// Volume exists - check for changes
					let old_info = VolumeInfo::from(existing);
					let new_info = VolumeInfo::from(&detected);

					let moved = existing.mount_point != detected.mount_point;
					if moved {
						forget_paths_under(&mut cache, &existing.mount_point);
						forget_paths_under(&mut cache, &detected.mount_point);
						cache.insert(detected.mount_point.clone(), fingerprint.clone());
					}

					let has_changed = moved
						|| old_info.is_mounted != new_info.is_mounted
						|| old_info.error_status != new_info.error_status
						|| existing.is_read_only != detected.is_read_only
						|| existing.user_class != detected.user_class
						|| existing.display_name != detected.display_name
						|| existing.class_evidence != detected.class_evidence;
					let is_reported = has_changed
						|| reported_space.get(&fingerprint).is_none_or(|reported| {
							free_space_moved(
								*reported,
								new_info.total_bytes_available,
								detected.total_capacity,
							)
						});
					if has_changed
						|| old_info.total_bytes_available != new_info.total_bytes_available
					{
						// Update the volume - prefer DB UUID for stability, fall back to cache ID
						let mut updated_volume = detected.clone();
						updated_volume.id = tracked_volumes_map
							.get(&fingerprint)
							.map(|row| row.volume.uuid)
							.unwrap_or(existing.id);
						updated_volume.update_info(new_info.clone());
						current_volumes.insert(fingerprint.clone(), updated_volume.clone());
						// Whoever asks gets the new number. The clients hear of it later.
						if !is_reported {
							continue;
						}
						reported_space.insert(fingerprint.clone(), new_info.total_bytes_available);

						// Emit update event
						events.emit(Event::VolumeUpdated {
							fingerprint: fingerprint.clone(),
							old_info: old_info.clone(),
							new_info: new_info.clone(),
						});

						// Emit mount status change if applicable
						if old_info.is_mounted != new_info.is_mounted {
							events.emit(Event::VolumeMountChanged {
								fingerprint: fingerprint.clone(),
								is_mounted: new_info.is_mounted,
							});
						}

						// Emit ResourceChanged event for UI reactivity (only for user-visible volumes)
						if updated_volume.is_user_visible {
							use crate::domain::resource::EventEmitter;
							if let Err(e) = updated_volume.emit_changed(&events) {
								warn!("Failed to emit volume ResourceChanged: {}", e);
							}
						}
					}
				}
				None => {
					// New volume discovered
					info!("New volume discovered: {}", detected.name);

					// Update cache for all mount points
					forget_paths_under(&mut cache, &detected.mount_point);
					cache.insert(detected.mount_point.clone(), fingerprint.clone());
					for mount_point in &detected.mount_points {
						cache.insert(mount_point.clone(), fingerprint.clone());
					}

					current_volumes.insert(fingerprint.clone(), detected.clone());
					reported_space.insert(fingerprint.clone(), detected.available_space);

					// Emit volume added event
					events.emit(Event::VolumeAdded(detected.clone()));

					// Emit ResourceChanged event for UI reactivity (only for user-visible volumes)
					if detected.is_user_visible {
						debug!(
							"Emitting ResourceChanged for user-visible volume: {} (is_user_visible={})",
							detected.name, detected.is_user_visible
						);
						use crate::domain::resource::EventEmitter;
						if let Err(e) = detected.emit_changed(&events) {
							warn!("Failed to emit volume ResourceChanged: {}", e);
						}
					} else {
						debug!(
							"Skipping ResourceChanged for non-user-visible volume: {} (is_user_visible={})",
							detected.name, detected.is_user_visible
						);
					}
				}
			}
		}

		// Check for removed volumes. Cloud volumes never show up in local
		// detection; they live until their account or credentials are removed.
		let removed_fingerprints: Vec<_> = current_volumes
			.iter()
			.filter(|(fp, volume)| {
				!seen_fingerprints.contains(fp) && volume.cloud_identifier.is_none()
			})
			.map(|(fp, _)| fp.clone())
			.collect();

		for fingerprint in removed_fingerprints {
			if let Some(removed_volume) = current_volumes.remove(&fingerprint) {
				info!("Volume removed: {}", removed_volume.name);
				reported_space.remove(&fingerprint);

				// Clean up cache entries
				cache.retain(|_, fp| fp != &fingerprint);

				// Emit volume removed event
				events.emit(Event::VolumeRemoved {
					fingerprint: fingerprint.clone(),
				});

				// Emit appropriate event based on tracking status
				if removed_volume.is_user_visible {
					use crate::domain::{resource::EventEmitter, Volume};

					if removed_volume.is_tracked {
						// Tracked volume - mark as offline but keep in UI
						let mut offline_volume = removed_volume.clone();
						offline_volume.is_mounted = false;

						if let Err(e) = offline_volume.emit_changed(&events) {
							warn!("Failed to emit volume ResourceChanged: {}", e);
						}
					} else {
						// Untracked volume - remove from UI
						Volume::emit_deleted(removed_volume.id, &events);
					}
				}
			}
		}

		// Update offline status for tracked volumes that are no longer detected
		// Note: This requires library context, so we'll add this to a separate method
		// that gets called from places where we have library access
		debug!(
			"Volume refresh completed. Detected {} volumes",
			seen_fingerprints.len()
		);
	}

	/// Gives the rows of an older library the names that their volumes have now.
	///
	/// A library calls this when it opens, before anything looks a volume up by its fingerprint:
	/// the volume would seem untracked, and get a second row.
	pub async fn adopt_tracked_volumes(&self, library: &crate::library::Library) {
		let detected = self.get_all_volumes().await;
		let db = library.db().conn();
		if let Err(error) = adopt_former_rows(db, self.device_id, &detected).await {
			warn!("Could not update the identity of tracked volumes: {error}");
		}
	}

	/// Mark tracked volumes as offline if they're no longer detected
	/// This should be called after refresh_volumes_internal when we have library access
	pub async fn update_offline_volumes(
		&self,
		library: &crate::library::Library,
	) -> VolumeResult<()> {
		let db = library.db().conn();
		let current_volumes = self.volumes.read().await;
		let detected_fingerprints: std::collections::HashSet<_> =
			current_volumes.keys().cloned().collect();

		// Get all tracked volumes for this device
		let tracked_volumes = entities::volume::Entity::find()
			.filter(entities::volume::Column::DeviceId.eq(self.device_id))
			.all(db)
			.await
			.map_err(|e| VolumeError::Database(e.to_string()))?;

		let mut updated_count = 0;

		for tracked_volume in tracked_volumes {
			let fingerprint = VolumeFingerprint(tracked_volume.fingerprint.clone());
			let is_currently_detected = detected_fingerprints.contains(&fingerprint);

			// Update online status if it has changed
			if tracked_volume.is_online != is_currently_detected {
				let mut active_model: entities::volume::ActiveModel = tracked_volume.into();
				active_model.is_online = Set(is_currently_detected);
				active_model.last_seen_at = Set(crate::timestamp::Timestamp::now());

				active_model
					.update(db)
					.await
					.map_err(|e| VolumeError::Database(e.to_string()))?;

				updated_count += 1;

				if is_currently_detected {
					debug!("Marked volume {} as online", fingerprint.0);
				} else {
					debug!("Marked volume {} as offline", fingerprint.0);
				}
			}
		}

		if updated_count > 0 {
			debug!(
				"Updated online status for {} tracked volumes",
				updated_count
			);
		}

		Ok(())
	}

	/// Get volume information for a specific path
	#[instrument(skip(self))]
	pub async fn volume_for_path(&self, path: &Path) -> Option<Volume> {
		// Canonicalize the path to handle relative paths properly
		let canonical_path = match path.canonicalize() {
			Ok(p) => {
				// On Windows, canonicalize() returns UNC extended paths (\\?\D:\)
				// which breaks starts_with() matching against normal mount points (D:\).
				// Strip the \\?\ prefix to get a normal path.
				#[cfg(windows)]
				{
					let s = p.to_string_lossy();
					if let Some(stripped) = s.strip_prefix(r"\\?\") {
						PathBuf::from(stripped)
					} else {
						p
					}
				}
				#[cfg(not(windows))]
				{
					p
				}
			}
			Err(e) => {
				debug!("Failed to canonicalize path {}: {}", path.display(), e);
				// If canonicalization fails, try with the original path
				path.to_path_buf()
			}
		};

		// Check cache first (use canonical path for cache key)
		{
			let cache = self.path_cache.read().await;
			if let Some(fingerprint) = cache.get(&canonical_path) {
				let volumes = self.volumes.read().await;
				if let Some(volume) = volumes.get(fingerprint) {
					return Some(volume.clone());
				}
			}
		}

		// Search through all volumes using canonical path
		// IMPORTANT: Sort by mount point length (longest first) so more specific mounts
		// are checked before generic ones (e.g., /System/Volumes/Data before /)
		let volumes = self.volumes.read().await;
		debug!(
			"volume_for_path: Looking for path {} in {} volumes",
			canonical_path.display(),
			volumes.len()
		);

		let mut sorted_volumes: Vec<_> = volumes.iter().collect();
		sorted_volumes.sort_by(|a, b| {
			b.1.mount_point
				.to_string_lossy()
				.len()
				.cmp(&a.1.mount_point.to_string_lossy().len())
		});

		for (fp, volume) in sorted_volumes {
			debug!(
				"volume_for_path: Checking volume '{}' at {} (fingerprint: {})",
				volume.name,
				volume.mount_point.display(),
				fp.0
			);
			if volume.contains_path(&canonical_path) {
				debug!(
					"volume_for_path: MATCH! Path {} is on volume '{}'",
					canonical_path.display(),
					volume.name
				);
				// Cache the result using canonical path
				let mut cache = self.path_cache.write().await;
				cache.insert(canonical_path.clone(), volume.fingerprint.clone());
				return Some(volume.clone());
			}
		}

		debug!(
			"No volume found for path: {} (searched {} volumes)",
			canonical_path.display(),
			volumes.len()
		);
		None
	}

	/// Detects volumes again when no known volume really holds `path`.
	///
	/// A disk connected a moment ago is not known yet. Until it is, the longest mount point that
	/// matches its files is the one of the boot disk, and a location added then would belong to it.
	pub async fn detect_volume_of(&self, path: &Path) -> VolumeResult<()> {
		let known = self.volume_for_path(path).await;
		if known.is_some_and(|volume| on_one_device(path, &volume.mount_point)) {
			return Ok(());
		}
		Self::refresh_volumes_internal(
			self.device_id,
			&self.volumes,
			&self.reported_space,
			&self.path_cache,
			&self.events,
			&self.config,
			&self.library_manager,
		)
		.await
	}

	/// The volume that really holds `path`, or `None` when that cannot be told.
	pub async fn volume_holding(&self, path: &Path) -> Option<Volume> {
		if let Err(error) = self.detect_volume_of(path).await {
			warn!("Could not detect the volume of {}: {error}", path.display());
		}
		self.volume_for_path(path)
			.await
			.filter(|volume| on_one_device(path, &volume.mount_point))
	}

	/// Get all currently known volumes
	pub async fn get_all_volumes(&self) -> Vec<Volume> {
		self.volumes.read().await.values().cloned().collect()
	}

	/// The volume that detection last saw at this mount point.
	pub async fn volume_at(&self, mount_point: &Path) -> Option<Volume> {
		let volumes = self.volumes.read().await;
		volumes
			.values()
			.find(|volume| volume.mount_point == mount_point)
			.cloned()
	}

	/// Get a specific volume by fingerprint
	pub async fn get_volume(&self, fingerprint: &VolumeFingerprint) -> Option<Volume> {
		self.volumes.read().await.get(fingerprint).cloned()
	}

	/// Resolve a volume for an WingPath (unified method for cloud and local paths)
	/// This abstracts away the cloud/local path distinction
	pub async fn resolve_volume_for_wdpath(
		&self,
		wdpath: &crate::domain::addressing::WingPath,
		_library: &crate::library::Library,
	) -> VolumeResult<Option<Volume>> {
		debug!("resolve_volume_for_wdpath called with: {}", wdpath);
		// Check if this is a cloud path
		if let Some((service, identifier, _path)) = wdpath.as_cloud() {
			// Cloud path - use identity-based lookup
			debug!(
				"Cloud path detected: service={:?}, identifier={}",
				service, identifier
			);
			Ok(self.find_cloud_volume(service, identifier).await)
		} else {
			// Local path - resolve by filesystem path
			if let Some(local_path) = wdpath.as_local_path() {
				debug!("Local path extracted: {}", local_path.display());
				Ok(self.volume_for_path(local_path).await)
			} else {
				info!("as_local_path() returned None for wdpath: {}", wdpath);
				Ok(None)
			}
		}
	}

	/// Check if two paths are on the same volume
	pub async fn same_volume(&self, path1: &Path, path2: &Path) -> bool {
		let vol1 = self.volume_for_path(path1).await;
		let vol2 = self.volume_for_path(path2).await;

		match (vol1, vol2) {
			(Some(v1), Some(v2)) => v1.fingerprint == v2.fingerprint,
			_ => false,
		}
	}

	/// Check if two paths are on the same physical storage (filesystem-aware)
	/// This is the enhanced version that uses filesystem-specific handlers
	pub async fn same_physical_storage(&self, path1: &Path, path2: &Path) -> bool {
		// 1. Get volumes for both paths
		let vol1 = self.volume_for_path(path1).await;
		let vol2 = self.volume_for_path(path2).await;

		match (&vol1, &vol2) {
			(Some(v1), Some(v2)) => {
				// 2. Check if same volume first (fast path)
				if v1.fingerprint == v2.fingerprint {
					debug!("Paths are on the same volume: {}", v1.fingerprint);
					return true;
				}

				// 3. Use filesystem-specific logic for cross-volume checks
				if v1.file_system == v2.file_system {
					debug!(
						"Using filesystem-specific handler for {} to check paths: {} vs {}",
						v1.file_system,
						path1.display(),
						path2.display()
					);
					return crate::volume::fs::same_physical_storage(path1, path2, &v1.file_system)
						.await;
				}

				debug!(
					"Different filesystems: {} vs {}",
					v1.file_system, v2.file_system
				);
				false
			}
			_ => {
				debug!(
					"Could not find volumes for paths: {:?}, {:?}",
					vol1.is_some(),
					vol2.is_some()
				);
				false
			}
		}
	}

	/// Get or initialize the I/O backend for a volume
	///
	/// This lazily initializes the backend on first access. Local volumes get a
	/// LocalBackend pointing to their mount point. Cloud volumes should have their
	/// backend set during creation.
	pub(crate) fn backend_for_volume(
		&self,
		volume: &mut Volume,
	) -> Arc<dyn crate::volume::VolumeBackend> {
		if let Some(backend) = &volume.backend {
			return backend.clone();
		}

		// Lazy-initialize LocalBackend for local volumes
		let backend: Arc<dyn crate::volume::VolumeBackend> =
			Arc::new(crate::volume::LocalBackend::new(&volume.mount_point));

		volume.backend = Some(backend.clone());
		backend
	}

	/// Find volumes with available space
	pub async fn volumes_with_space(&self, required_bytes: u64) -> Vec<Volume> {
		self.volumes
			.read()
			.await
			.values()
			.filter(|vol| vol.available_space >= required_bytes)
			.cloned()
			.collect()
	}

	/// Get volume statistics
	pub async fn get_statistics(&self) -> VolumeStatistics {
		let volumes = self.volumes.read().await;

		let total_volumes = volumes.len();
		let mounted_volumes = volumes.values().filter(|v| v.is_mounted).count();
		let total_capacity: u64 = volumes.values().map(|v| v.total_capacity).sum();
		let total_available: u64 = volumes.values().map(|v| v.available_space).sum();

		let mut by_type = HashMap::new();
		let mut by_filesystem = HashMap::new();

		for volume in volumes.values() {
			*by_type.entry(volume.class().clone()).or_insert(0) += 1;
			*by_filesystem.entry(volume.file_system.clone()).or_insert(0) += 1;
		}

		VolumeStatistics {
			total_volumes,
			mounted_volumes,
			total_capacity,
			total_available,
			by_type,
			by_filesystem,
		}
	}

	/// Measure a volume because the user asked for it. Nothing else calls this.
	///
	/// The measurement writes a scratch file, so it stays within the limits of
	/// [`SpeedTestConfig`](crate::volume::speed::SpeedTestConfig) and refuses a read-only volume.
	#[instrument(skip(self))]
	pub async fn run_speed_test(&self, fingerprint: &VolumeFingerprint) -> VolumeResult<()> {
		let volume = self
			.get_volume(fingerprint)
			.await
			.ok_or_else(|| VolumeError::NotFound(fingerprint.to_string()))?;
		info!("Running speed test on volume: {}", volume.name);

		// The lock is free meanwhile: a slow disk must not hold back the volume list.
		match crate::volume::speed::run_speed_test(&volume).await {
			Ok(result) => {
				if let Some(volume) = self.volumes.write().await.get_mut(fingerprint) {
					volume.read_speed_mbps = Some(result.read_speed_mbps);
					volume.write_speed_mbps = Some(result.write_speed_mbps);
					if let Some(probe) = result.probe {
						volume.set_probe(probe);
					}
				}

				self.events.emit(Event::VolumeSpeedTested {
					fingerprint: fingerprint.clone(),
					read_speed_mbps: result.read_speed_mbps,
					write_speed_mbps: result.write_speed_mbps,
				});
				info!(
					"Speed test completed: {}MB/s read, {}MB/s write",
					result.read_speed_mbps, result.write_speed_mbps
				);
				Ok(())
			}
			Err(e) => {
				error!("Speed test failed for volume {}: {}", volume.name, e);
				self.events.emit(Event::VolumeError {
					fingerprint: fingerprint.clone(),
					error: format!("Speed test failed: {}", e),
				});
				Err(e)
			}
		}
	}

	/// Set the medium that the user says a volume has, or remove that choice with `None`.
	///
	/// The library keeps the choice, so it outlives an unplugged disk and a restart. Only the
	/// device that holds the volume can set it: peers would lose their change on its next update.
	pub async fn set_user_class(
		&self,
		library: &crate::library::Library,
		volume_id: Uuid,
		class: Option<DiskType>,
	) -> VolumeResult<Volume> {
		let db = library.db().conn();
		let database = |e: sea_orm::DbErr| VolumeError::Database(e.to_string());
		let row = entities::volume::Entity::find()
			.filter(entities::volume::Column::Uuid.eq(volume_id))
			.one(db)
			.await
			.map_err(database)?
			.ok_or_else(|| VolumeError::NotTracked(volume_id.to_string()))?;
		if row.device_id != self.device_id {
			return Err(VolumeError::Unsupported(
				"the volume is on another device, set its class there".into(),
			));
		}

		let mut active: entities::volume::ActiveModel = row.into();
		active.user_class = Set(class.as_ref().and_then(DiskType::to_stored));
		let row = active.update(db).await.map_err(database)?;
		// The choice is saved either way. Peers read it with the next state of the volume.
		if let Err(error) = library.sync_model(&row, ChangeType::Update).await {
			warn!(%error, volume = %volume_id, "Failed to sync the class of a volume");
		}

		let stored = row.to_tracked_volume();
		let mut volume = stored.to_offline_volume();
		if let Some(live) = self.volumes.write().await.get_mut(&stored.fingerprint) {
			live.user_class = stored.user_class.clone();
			volume = live.clone().in_library(library.id(), &stored);
		}
		use crate::domain::resource::EventEmitter;
		if let Err(error) = volume.emit_changed(&self.events) {
			warn!(%error, "Failed to emit volume ResourceChanged");
		}
		Ok(volume)
	}

	/// Clear the path cache (useful after major volume changes)
	pub async fn clear_cache(&self) {
		self.path_cache.write().await.clear();
		debug!("Volume path cache cleared");
	}

	/// Find cloud volume by service type and identifier
	/// Uses mount point cache for O(1) lookup instead of scanning
	///
	/// # Examples
	/// ```ignore
	/// let volume = manager.find_cloud_volume(CloudServiceType::S3, "my-bucket").await;
	/// ```
	pub async fn find_cloud_volume(
		&self,
		service: crate::volume::backend::CloudServiceType,
		identifier: &str,
	) -> Option<Volume> {
		// Construct the mount point string (e.g., "s3://my-bucket")
		let mount_point_key = format!("{}://{}", service.scheme(), identifier);

		// Check cache first for O(1) lookup
		{
			let mount_point_cache = self.mount_point_cache.read().await;
			if let Some(fingerprint) = mount_point_cache.get(&mount_point_key) {
				let volumes = self.volumes.read().await;
				if let Some(volume) = volumes.get(fingerprint) {
					return Some(volume.clone());
				}
			}
		}

		// Cache miss - fall back to scanning (for volumes added before cache was implemented)
		let volumes = self.volumes.read().await;
		volumes.values().find_map(|volume| {
			if let Some((vol_service, vol_id)) = volume.parse_cloud_identity() {
				if vol_service == service && vol_id == identifier {
					// Update cache for next time
					let mount_point_key = format!("{}://{}", service.scheme(), identifier);
					// `blocking_write` panics inside the runtime; a missed cache fill is harmless.
					if let Ok(mut mount_point_cache) = self.mount_point_cache.try_write() {
						mount_point_cache.insert(mount_point_key, volume.fingerprint.clone());
					}

					return Some(volume.clone());
				}
			}
			None
		})
	}

	/// Ensure mount point is unique by appending -2, -3, etc. if needed
	/// Used during volume creation to prevent collisions
	///
	/// # Examples
	/// ```ignore
	/// let mount_point = manager.ensure_unique_mount_point("s3://my-bucket").await;
	/// // Returns "s3://my-bucket" or "s3://my-bucket-2" if collision exists
	/// ```
	pub async fn ensure_unique_mount_point(&self, desired: &str) -> PathBuf {
		let volumes = self.volumes.read().await;

		let base = desired;
		let mut candidate = base.to_string();
		let mut counter = 2;

		while volumes
			.values()
			.any(|v| v.mount_point.to_string_lossy() == candidate)
		{
			candidate = format!("{}-{}", base, counter);
			counter += 1;
		}

		PathBuf::from(candidate)
	}

	/// Register a cloud volume with the volume manager
	/// This adds the volume to the internal volumes map so it can be tracked
	pub async fn register_cloud_volume(&self, volume: Volume) {
		let fingerprint = volume.fingerprint.clone();

		let mut volumes = self.volumes.write().await;

		info!(
			"Registering cloud volume '{}' with fingerprint {}",
			volume.name, fingerprint
		);

		// Update mount point cache for fast cloud volume lookup using cloud_identifier
		if let Some((service, identifier)) = volume.parse_cloud_identity() {
			let cache_key = format!("{}://{}", service.scheme(), identifier);
			let mut mount_point_cache = self.mount_point_cache.write().await;
			mount_point_cache.insert(cache_key, fingerprint.clone());
		}

		volumes.insert(fingerprint.clone(), volume);
	}

	/// Removes a cloud volume from the in-memory registry, dropping its backend.
	pub async fn unregister_cloud_volume(&self, fingerprint: &VolumeFingerprint) {
		let removed = self.volumes.write().await.remove(fingerprint);
		if let Some(volume) = removed {
			if let Some((service, identifier)) = volume.parse_cloud_identity() {
				self.mount_point_cache.write().await.remove(&format!(
					"{}://{}",
					service.scheme(),
					identifier
				));
			}
			info!("Unregistered cloud volume '{}'", volume.name);
		}
	}

	/// Track a volume in the specified library
	///
	/// A volume that is tracked already keeps its row and its name. Cloud drives come here with
	/// their default name at every start, see [`Self::rename_volume`] for a name that somebody gave.
	pub async fn track_volume(
		&self,
		library: &crate::library::Library,
		fingerprint: &VolumeFingerprint,
		display_name: Option<String>,
	) -> VolumeResult<entities::volume::Model> {
		// Find the volume in our current detected volumes
		let volume = {
			let volumes = self.volumes.read().await;
			volumes
				.get(fingerprint)
				.cloned()
				.ok_or_else(|| VolumeError::NotFound(fingerprint.to_string()))?
		};

		// Try to create/read identifier file for this volume
		if let Some(wingdrive_id) = self.manage_wingdrive_identifier(&volume).await {
			info!(
				"Created/found WingDrive ID {} for manually tracked volume {}",
				wingdrive_id, volume.name
			);

			// Check if we should upgrade to WingDrive ID-based fingerprint
			let wingdrive_fingerprint = VolumeFingerprint::from_wingdrive_id(wingdrive_id);
			if wingdrive_fingerprint != volume.fingerprint {
				info!(
					"Upgrading fingerprint for volume {} from content-based to WingDrive ID-based",
					volume.name
				);
				// Note: In a full implementation, we'd want to update the volume's fingerprint
				// and potentially migrate database records. For now, we'll log this.
			}
		}

		// Check if volume is already tracked
		if let Some(existing) = entities::volume::Entity::find()
			.filter(entities::volume::Column::Fingerprint.eq(fingerprint.0.clone()))
			.filter(entities::volume::Column::DeviceId.eq(volume.device_id))
			.one(library.db().conn())
			.await
			.map_err(|e| VolumeError::Database(e.to_string()))?
		{
			info!(
				"Volume {} is already tracked in library {}",
				volume.name,
				library.name().await
			);
			return Ok(existing);
		}

		// Determine removability and network status
		let is_removable = matches!(volume.mount_type, crate::volume::types::MountType::External);
		let is_network_drive =
			matches!(volume.mount_type, crate::volume::types::MountType::Network);

		// Determine final display name (fallback to volume's name if not provided)
		let final_display_name = display_name
			.or(volume.display_name.clone())
			.or(Some(volume.name.clone()));

		// Create tracking record
		let active_model = entities::volume::ActiveModel {
			uuid: Set(volume.id),             // Use the volume's UUID
			device_id: Set(volume.device_id), // Use Uuid directly
			fingerprint: Set(fingerprint.0.clone()),
			display_name: Set(final_display_name.clone()),
			tracked_at: Set(crate::timestamp::Timestamp::now()),
			last_seen_at: Set(crate::timestamp::Timestamp::now()),
			is_online: Set(volume.is_mounted),
			total_capacity: Set(Some(volume.total_capacity as i64)),
			available_capacity: Set(Some(volume.available_space as i64)),
			read_speed_mbps: Set(volume.read_speed_mbps.map(|s| s as i32)),
			write_speed_mbps: Set(volume.write_speed_mbps.map(|s| s as i32)),
			last_speed_test_at: Set(None),
			file_system: Set(Some(volume.file_system.to_string())),
			mount_point: Set(Some(volume.mount_point.to_string_lossy().to_string())),
			is_removable: Set(Some(is_removable)),
			is_network_drive: Set(Some(is_network_drive)),
			device_model: Set(volume.hardware_id.clone()),
			disk_type: Set(volume.disk_type.to_stored()),
			class_evidence: Set(volume.class_evidence.to_stored()),
			physical_disk: Set(volume.physical_disk.clone()),
			// Save volume classification fields
			volume_type: Set(Some(format!("{:?}", volume.volume_type))),
			is_user_visible: Set(Some(volume.is_user_visible)),
			auto_track_eligible: Set(Some(volume.auto_track_eligible)),
			cloud_identifier: Set(volume.cloud_identifier.clone()),
			cloud_config: Set(volume.cloud_config.as_ref().map(|c| c.to_string())),
			..Default::default()
		};

		debug!(
			"About to insert volume into database - fingerprint: {}, device_id: {}, display_name: {:?}",
			fingerprint.0,
			volume.device_id,
			final_display_name
		);

		let model = active_model
			.insert(library.db().conn())
			.await
			.map_err(|e| VolumeError::Database(e.to_string()))?;

		debug!(
			"Successfully inserted volume into database - id: {}, uuid: {}",
			model.id, model.uuid
		);

		// Verify the insert by immediately querying it back
		let verify_count = entities::volume::Entity::find()
			.filter(entities::volume::Column::Fingerprint.eq(fingerprint.0.clone()))
			.filter(entities::volume::Column::DeviceId.eq(volume.device_id))
			.count(library.db().conn())
			.await
			.unwrap_or(0);

		debug!(
			"Verification query after insert - found {} volumes with fingerprint {} and device_id {}",
			verify_count,
			fingerprint.0,
			volume.device_id
		);

		// Sync the tracked volume to other devices
		library
			.sync_model(&model, ChangeType::Insert)
			.await
			.map_err(|e| VolumeError::Database(format!("Failed to sync volume: {}", e)))?;

		info!(
			"Tracked volume '{}' for library '{}'",
			final_display_name.as_ref().unwrap_or(&volume.name),
			library.name().await
		);

		// Emit tracking event
		self.events.emit(Event::Custom {
			event_type: "VolumeTracked".to_string(),
			data: serde_json::json!({
				"library_id": library.id(),
				"volume_fingerprint": fingerprint.to_string(),
				"display_name": final_display_name,
			}),
		});

		Ok(model)
	}

	/// Stores the name that somebody gave a tracked volume and sends it to the paired devices.
	pub async fn rename_volume(
		&self,
		library: &crate::library::Library,
		row: entities::volume::Model,
		name: String,
	) -> VolumeResult<entities::volume::Model> {
		if row.display_name.as_ref() == Some(&name) {
			return Ok(row);
		}
		let mut active: entities::volume::ActiveModel = row.into();
		active.display_name = Set(Some(name.clone()));
		let row = active
			.update(library.db().conn())
			.await
			.map_err(|e| VolumeError::Database(e.to_string()))?;
		if let Err(error) = library.sync_model(&row, ChangeType::Update).await {
			warn!(%error, volume = %row.uuid, "Failed to sync the name of a volume");
		}
		let fingerprint = VolumeFingerprint(row.fingerprint.clone());
		if let Some(live) = self.volumes.write().await.get_mut(&fingerprint) {
			live.display_name = Some(name);
		}
		Ok(row)
	}

	/// Ensure volume exists in database, returning its internal ID.
	///
	/// This implements the lazy resolution pattern for volume_id. During indexing,
	/// we resolve which volume a path belongs to and need its database ID for
	/// foreign key relationships. If the volume is already tracked, return its
	/// existing ID. If not, insert it and return the new ID.
	///
	/// Unlike `track_volume`, this method:
	/// - Takes a `Volume` directly instead of requiring fingerprint lookup
	/// - Returns the integer database ID (for FK relationships) not the Model
	/// - Skips WingDrive ID file management (that's for explicit user tracking)
	/// - Is designed for internal indexer use, not user-facing operations
	pub async fn ensure_volume_in_db(
		&self,
		volume: &Volume,
		library: &crate::library::Library,
	) -> VolumeResult<i32> {
		let db = library.db().conn();

		// Check if volume already exists by fingerprint and device_id
		if let Some(existing) = entities::volume::Entity::find()
			.filter(entities::volume::Column::Fingerprint.eq(volume.fingerprint.0.clone()))
			.filter(entities::volume::Column::DeviceId.eq(volume.device_id))
			.one(db)
			.await
			.map_err(|e| VolumeError::Database(e.to_string()))?
		{
			debug!(
				"Volume '{}' already in database with id={}",
				volume.name, existing.id
			);
			return Ok(existing.id);
		}

		// Volume not in database - insert it
		let is_removable = matches!(volume.mount_type, crate::volume::types::MountType::External);
		let is_network_drive =
			matches!(volume.mount_type, crate::volume::types::MountType::Network);

		let active_model = entities::volume::ActiveModel {
			uuid: Set(volume.id),
			device_id: Set(volume.device_id),
			fingerprint: Set(volume.fingerprint.0.clone()),
			display_name: Set(volume.display_name.clone().or(Some(volume.name.clone()))),
			tracked_at: Set(crate::timestamp::Timestamp::now()),
			last_seen_at: Set(crate::timestamp::Timestamp::now()),
			is_online: Set(volume.is_mounted),
			total_capacity: Set(Some(volume.total_capacity as i64)),
			available_capacity: Set(Some(volume.available_space as i64)),
			read_speed_mbps: Set(volume.read_speed_mbps.map(|s| s as i32)),
			write_speed_mbps: Set(volume.write_speed_mbps.map(|s| s as i32)),
			last_speed_test_at: Set(None),
			file_system: Set(Some(volume.file_system.to_string())),
			mount_point: Set(Some(volume.mount_point.to_string_lossy().to_string())),
			is_removable: Set(Some(is_removable)),
			is_network_drive: Set(Some(is_network_drive)),
			device_model: Set(volume.hardware_id.clone()),
			disk_type: Set(volume.disk_type.to_stored()),
			class_evidence: Set(volume.class_evidence.to_stored()),
			physical_disk: Set(volume.physical_disk.clone()),
			volume_type: Set(Some(format!("{:?}", volume.volume_type))),
			is_user_visible: Set(Some(volume.is_user_visible)),
			auto_track_eligible: Set(Some(volume.auto_track_eligible)),
			cloud_identifier: Set(volume.cloud_identifier.clone()),
			cloud_config: Set(volume.cloud_config.as_ref().map(|c| c.to_string())),
			..Default::default()
		};

		let model = active_model
			.insert(db)
			.await
			.map_err(|e| VolumeError::Database(e.to_string()))?;

		info!(
			"Auto-tracked volume '{}' (id={}) during indexing for library '{}'",
			volume.name,
			model.id,
			library.name().await
		);

		// A location names its volume by UUID. A peer that never gets the volume keeps the
		// location, and every entry under it, waiting for a record that does not arrive.
		if let Err(e) = library.sync_model(&model, ChangeType::Insert).await {
			warn!(
				"Failed to sync auto-tracked volume '{}' to other devices: {}",
				volume.name, e
			);
		}

		Ok(model.id)
	}

	/// Untrack a volume from the database
	pub async fn untrack_volume(
		&self,
		library: &crate::library::Library,
		fingerprint: &VolumeFingerprint,
	) -> VolumeResult<()> {
		self.untrack_volume_matching(library, fingerprint, false)
			.await
	}

	pub(crate) async fn untrack_cloud_volume(
		&self,
		library: &crate::library::Library,
		fingerprint: &VolumeFingerprint,
	) -> VolumeResult<()> {
		self.untrack_volume_matching(library, fingerprint, true)
			.await
	}

	async fn untrack_volume_matching(
		&self,
		library: &crate::library::Library,
		fingerprint: &VolumeFingerprint,
		cloud_only: bool,
	) -> VolumeResult<()> {
		use sea_orm::{sea_query::OnConflict, TransactionTrait};

		let db = library.db().conn();

		// Start transaction
		let txn = db
			.begin()
			.await
			.map_err(|e| VolumeError::Database(e.to_string()))?;

		// Find the volume first to get its UUID and device info
		let mut rows = entities::volume::Entity::find()
			.filter(entities::volume::Column::Fingerprint.eq(fingerprint.0.clone()))
			.all(&txn)
			.await
			.map_err(|e| VolumeError::Database(e.to_string()))?;
		if cloud_only {
			rows.retain(|row| row.to_tracked_volume().to_offline_volume().is_cloud());
		}
		// One share at the same path has the same fingerprint on two computers.
		rows.sort_by_key(|row| row.device_id != self.device_id);
		let volume = rows
			.into_iter()
			.next()
			.ok_or_else(|| VolumeError::NotTracked(fingerprint.to_string()))?;

		// Find the device's internal ID (required for tombstone)
		let device = entities::device::Entity::find()
			.filter(entities::device::Column::Uuid.eq(volume.device_id))
			.one(&txn)
			.await
			.map_err(|e| VolumeError::Database(e.to_string()))?
			.ok_or_else(|| {
				VolumeError::Database(format!("Device not found for volume: {}", volume.device_id))
			})?;

		// Delete the volume record
		entities::volume::Entity::delete_by_id(volume.id)
			.exec(&txn)
			.await
			.map_err(|e| VolumeError::Database(e.to_string()))?;

		if cloud_only {
			entities::cloud_credential::Entity::delete_many()
				.filter(
					entities::cloud_credential::Column::VolumeFingerprint.eq(fingerprint.0.clone()),
				)
				.exec(&txn)
				.await
				.map_err(|e| VolumeError::Database(e.to_string()))?;
		}

		// Create tombstone for device-owned deletion sync
		let tombstone = entities::device_state_tombstone::ActiveModel {
			id: sea_orm::NotSet,
			model_type: sea_orm::Set("volume".to_string()),
			record_uuid: sea_orm::Set(volume.uuid),
			device_id: sea_orm::Set(device.id),
			deleted_at: sea_orm::Set(crate::timestamp::Timestamp::now()),
		};

		entities::device_state_tombstone::Entity::insert(tombstone)
			.on_conflict(
				OnConflict::columns(vec![
					entities::device_state_tombstone::Column::ModelType,
					entities::device_state_tombstone::Column::RecordUuid,
					entities::device_state_tombstone::Column::DeviceId,
				])
				.do_nothing()
				.to_owned(),
			)
			.exec(&txn)
			.await
			.map_err(|e| VolumeError::Database(e.to_string()))?;

		// Commit transaction
		txn.commit()
			.await
			.map_err(|e| VolumeError::Database(e.to_string()))?;

		// The tombstone reaches peers on their next backfill; announcing the deletion
		// removes the volume from connected peers now.
		let announced = library.sync_model(&volume, ChangeType::Delete).await;
		if let Err(e) = announced {
			warn!(
				"Untracked volume {} but could not announce it: {}",
				volume.uuid, e
			);
		}

		info!(
			"Untracked volume '{}' from library '{}'",
			fingerprint.to_string(),
			library.name().await
		);

		// Emit untracking event
		self.events.emit(Event::Custom {
			event_type: "VolumeUntracked".to_string(),
			data: serde_json::json!({
				"library_id": library.id(),
				"volume_fingerprint": fingerprint.to_string(),
			}),
		});

		Ok(())
	}

	/// Get tracked volumes for a library
	pub async fn get_tracked_volumes(
		&self,
		library: &crate::library::Library,
	) -> VolumeResult<Vec<TrackedVolume>> {
		let db = library.db().conn();

		let volumes = entities::volume::Entity::find()
			.all(db)
			.await
			.map_err(|e| VolumeError::Database(e.to_string()))?;

		let tracked_volumes: Vec<TrackedVolume> = volumes
			.into_iter()
			.map(|model| model.to_tracked_volume())
			.collect();

		debug!(
			"Found {} tracked volumes for library '{}'",
			tracked_volumes.len(),
			library.name().await
		);

		Ok(tracked_volumes)
	}

	/// Check if a volume is tracked in a specific library
	pub async fn is_volume_tracked(
		&self,
		library: &crate::library::Library,
		fingerprint: &VolumeFingerprint,
	) -> VolumeResult<bool> {
		let db = library.db().conn();

		// Get the volume to find its device_id
		let volume = self
			.get_volume(fingerprint)
			.await
			.ok_or_else(|| VolumeError::NotFound(fingerprint.to_string()))?;

		let count = entities::volume::Entity::find()
			.filter(entities::volume::Column::DeviceId.eq(volume.device_id))
			.filter(entities::volume::Column::Fingerprint.eq(fingerprint.0.clone()))
			.count(db)
			.await
			.map_err(|e| VolumeError::Database(e.to_string()))?;

		Ok(count > 0)
	}

	/// Update tracked volume state during refresh, and return the new row
	pub async fn update_tracked_volume_state(
		&self,
		library: &crate::library::Library,
		fingerprint: &VolumeFingerprint,
		volume: &Volume,
	) -> VolumeResult<entities::volume::Model> {
		let db = library.db().conn();

		let stored = entities::volume::Entity::find()
			.filter(entities::volume::Column::DeviceId.eq(volume.device_id))
			.filter(entities::volume::Column::Fingerprint.eq(fingerprint.0.clone()))
			.one(db)
			.await
			.map_err(|e| VolumeError::Database(e.to_string()))?
			.ok_or_else(|| VolumeError::NotTracked(fingerprint.to_string()))?;
		let mounted_before = stored.mount_point.clone();
		let mut active_model: entities::volume::ActiveModel = stored.into();

		active_model.last_seen_at = Set(crate::timestamp::Timestamp::now());
		active_model.is_online = Set(volume.is_mounted);
		// An update of the iOS app and a disk mounted elsewhere both move it.
		active_model.mount_point = Set(Some(volume.mount_point.to_string_lossy().to_string()));
		active_model.total_capacity = Set(Some(volume.total_capacity as i64));
		active_model.available_capacity = Set(Some(volume.available_space as i64));
		active_model.disk_type = Set(volume.disk_type.to_stored());
		active_model.class_evidence = Set(volume.class_evidence.to_stored());
		// A mount point can hold another disk now, so an unknown disk replaces a known one.
		active_model.physical_disk = Set(volume.physical_disk.clone());

		let model = active_model
			.update(db)
			.await
			.map_err(|e| VolumeError::Database(e.to_string()))?;

		// Only the owner publishes a volume. The row is saved either way, and peers
		// pick it up on their next catch-up when this broadcast fails.
		if model.device_id == self.device_id {
			if let Err(e) = library.sync_model(&model, ChangeType::Update).await {
				warn!("Failed to sync state of volume {}: {}", fingerprint, e);
			}
			if let Some(old) = mounted_before {
				crate::location::relocate::follow_volume(library, &model, &old).await;
			}
		}

		Ok(model)
	}

	/// Marks this device's tracked volume offline after detection lost it.
	///
	/// Unlike [`Self::update_tracked_volume_state`], there is no detected
	/// volume to copy capacity from, so only the online flag changes.
	pub async fn mark_tracked_volume_offline(
		&self,
		library: &crate::library::Library,
		fingerprint: &VolumeFingerprint,
	) -> VolumeResult<()> {
		entities::volume::Entity::update_many()
			.col_expr(
				entities::volume::Column::IsOnline,
				sea_orm::sea_query::Expr::value(false),
			)
			.filter(entities::volume::Column::DeviceId.eq(self.device_id))
			.filter(entities::volume::Column::Fingerprint.eq(fingerprint.0.clone()))
			.exec(library.db().conn())
			.await
			.map_err(|e| VolumeError::Database(e.to_string()))?;

		Ok(())
	}

	/// Update display names for tracked volumes that have empty display names
	pub async fn update_empty_display_names(
		&self,
		library: &crate::library::Library,
	) -> VolumeResult<usize> {
		let db = library.db().conn();

		// Find tracked volumes with empty display names
		let volumes_to_update = entities::volume::Entity::find()
			.filter(
				entities::volume::Column::DisplayName
					.is_null()
					.or(entities::volume::Column::DisplayName.eq("")),
			)
			.all(db)
			.await
			.map_err(|e| VolumeError::Database(e.to_string()))?;

		let mut updated_count = 0;

		for tracked_volume in volumes_to_update {
			let fingerprint = VolumeFingerprint(tracked_volume.fingerprint.clone());

			// Get the current volume info to get the name
			if let Some(volume) = self.get_volume(&fingerprint).await {
				let volume_name = volume.name.clone();
				let mut active_model: entities::volume::ActiveModel = tracked_volume.into();
				active_model.display_name = Set(Some(volume.name));

				match active_model.update(db).await {
					Ok(_) => {
						updated_count += 1;
						info!("Updated display name for volume: {}", volume_name);
					}
					Err(e) => {
						warn!(
							"Failed to update display name for volume {}: {}",
							fingerprint.0, e
						);
					}
				}
			}
		}

		info!(
			"Updated display names for {} volumes in library '{}'",
			updated_count,
			library.name().await
		);
		Ok(updated_count)
	}

	/// Get all system volumes (boot/OS volumes)
	pub async fn get_system_volumes(&self) -> Vec<Volume> {
		self.volumes
			.read()
			.await
			.values()
			.filter(|v| matches!(v.mount_type, crate::volume::types::MountType::System))
			.cloned()
			.collect()
	}

	/// Auto-track eligible volumes (only Primary system volume)
	pub async fn auto_track_user_volumes(
		&self,
		library: &crate::library::Library,
	) -> VolumeResult<Vec<entities::volume::Model>> {
		let all_volumes = self.volumes.read().await;
		let total_count = all_volumes.len();

		debug!("AUTO_TRACK: Total volumes detected: {}", total_count);
		for (fp, vol) in all_volumes.iter() {
			debug!(
				"AUTO_TRACK: Volume '{}' - Type: {:?}, Eligible: {}, Fingerprint: {}",
				vol.name, vol.volume_type, vol.auto_track_eligible, fp
			);
		}

		let eligible_volumes: Vec<_> = all_volumes
			.values()
			.filter(|v| v.auto_track_eligible)
			.cloned()
			.collect();
		drop(all_volumes);

		debug!(
			"AUTO_TRACK: Eligible volumes for tracking: {}",
			eligible_volumes.len()
		);
		let mut tracked_volumes = Vec::new();

		for volume in eligible_volumes {
			// Try to create/read identifier file for better fingerprinting
			if let Some(wingdrive_id) = self.manage_wingdrive_identifier(&volume).await {
				info!(
					"Using WingDrive ID {} for volume {} fingerprinting",
					wingdrive_id, volume.name
				);
				// We could update the fingerprint here, but for now we'll keep using the existing one
				// to maintain compatibility with already tracked volumes
			}

			if !self.is_volume_tracked(library, &volume.fingerprint).await? {
				// Use display_name if available, otherwise fall back to name
				let display_name = volume
					.display_name
					.clone()
					.unwrap_or_else(|| volume.name.clone());

				match self
					.track_volume(library, &volume.fingerprint, Some(display_name.clone()))
					.await
				{
					Ok(tracked_volume) => {
						info!("Auto-tracked volume: {}", display_name);
						tracked_volumes.push(tracked_volume);
					}
					Err(e) => {
						warn!("Failed to auto-track volume {}: {}", display_name, e);
					}
				}
			}
		}

		Ok(tracked_volumes)
	}

	/// Automatically track system volumes for a library (legacy - use auto_track_user_volumes instead)
	pub async fn auto_track_system_volumes(
		&self,
		library: &crate::library::Library,
	) -> VolumeResult<Vec<entities::volume::Model>> {
		// Use the new filtered auto-tracking
		self.auto_track_user_volumes(library).await
	}

	/// Save speed test results to all libraries where this volume is tracked
	pub async fn save_speed_test_results(
		&self,
		fingerprint: &VolumeFingerprint,
		read_speed_mbps: u64,
		write_speed_mbps: u64,
		libraries: &[Arc<crate::library::Library>],
	) -> VolumeResult<()> {
		for library in libraries {
			// Check if this volume is tracked in this library
			if self.is_volume_tracked(library, fingerprint).await? {
				let db = library.db().conn();

				// Get the volume to find its device_id
				let volume = self
					.get_volume(fingerprint)
					.await
					.ok_or_else(|| VolumeError::NotFound(fingerprint.to_string()))?;

				// Update the tracked volume record with speed test results
				let now = crate::timestamp::Timestamp::now();

				let update_result = entities::volume::Entity::update_many()
					.filter(entities::volume::Column::DeviceId.eq(volume.device_id))
					.filter(entities::volume::Column::Fingerprint.eq(fingerprint.0.clone()))
					.set(entities::volume::ActiveModel {
						read_speed_mbps: Set(Some(read_speed_mbps as i32)),
						write_speed_mbps: Set(Some(write_speed_mbps as i32)),
						last_speed_test_at: Set(Some(now)),
						..Default::default()
					})
					.exec(db)
					.await
					.map_err(|e| VolumeError::Database(e.to_string()))?;

				if update_result.rows_affected > 0 {
					info!(
						"Saved speed test results for volume {} in library {}: {}MB/s read, {}MB/s write",
						fingerprint.0,
						library.name().await,
						read_speed_mbps,
						write_speed_mbps
					);
				}
			}
		}

		Ok(())
	}

	/// Calculate and save unique bytes for a specific volume (owned by this device)
	/// This deduplicates content using content_identity hashes
	pub async fn calculate_and_save_unique_bytes(
		&self,
		fingerprint: &VolumeFingerprint,
		libraries: &[Arc<crate::library::Library>],
	) -> VolumeResult<()> {
		use sea_orm::{DbBackend, FromQueryResult, Statement};

		for library in libraries {
			// Check if this volume is tracked in this library
			if self.is_volume_tracked(library, fingerprint).await? {
				let db = library.db().conn();

				// Get the volume from database to get mount_point and verify ownership
				let db_volume = entities::volume::Entity::find()
					.filter(entities::volume::Column::DeviceId.eq(self.device_id))
					.filter(entities::volume::Column::Fingerprint.eq(fingerprint.0.clone()))
					.one(db)
					.await
					.map_err(|e| VolumeError::Database(e.to_string()))?;

				let db_volume = match db_volume {
					Some(v) => v,
					None => {
						debug!(
							"Volume {} not found or not owned by this device, skipping unique_bytes calculation",
							fingerprint.0
						);
						continue;
					}
				};

				let mount_point = match &db_volume.mount_point {
					Some(mp) => mp,
					None => {
						debug!(
							"Volume {} has no mount point, cannot calculate unique_bytes",
							fingerprint.0
						);
						continue;
					}
				};

				info!(
					"Calculating unique bytes for volume {} in library {}",
					fingerprint.0,
					library.name().await
				);

				// Calculate unique bytes using content_identity deduplication
				let query = r#"
					SELECT COALESCE(SUM(unique_size), 0) as unique_bytes
					FROM (
						SELECT ci.content_hash, ci.total_size as unique_size
						FROM entries e
						INNER JOIN directory_paths dp ON e.id = dp.entry_id
						INNER JOIN content_identities ci ON e.content_id = ci.id
						WHERE dp.path LIKE ? || '%'
						  AND e.kind = 0
						GROUP BY ci.content_hash, ci.total_size
					)
				"#;

				#[derive(FromQueryResult)]
				struct UniqueResult {
					unique_bytes: i64,
				}

				let result = UniqueResult::find_by_statement(Statement::from_sql_and_values(
					DbBackend::Sqlite,
					query,
					vec![mount_point.clone().into()],
				))
				.one(db)
				.await
				.map_err(|e| VolumeError::Database(e.to_string()))?;

				let unique_bytes = result.map(|r| r.unique_bytes).unwrap_or(0);

				// Update the volume record with calculated unique_bytes
				let update_result = entities::volume::Entity::update_many()
					.filter(entities::volume::Column::DeviceId.eq(self.device_id))
					.filter(entities::volume::Column::Fingerprint.eq(fingerprint.0.clone()))
					.set(entities::volume::ActiveModel {
						unique_bytes: Set(Some(unique_bytes)),
						..Default::default()
					})
					.exec(db)
					.await
					.map_err(|e| VolumeError::Database(e.to_string()))?;

				if update_result.rows_affected > 0 {
					info!(
						"Saved unique_bytes for volume {} in library {}: {} bytes ({:.2} GB)",
						fingerprint.0,
						library.name().await,
						unique_bytes,
						unique_bytes as f64 / 1_073_741_824.0
					);
				}
			}
		}

		Ok(())
	}

	/// Calculate and save unique bytes for all volumes owned by this device
	pub async fn calculate_unique_bytes_for_owned_volumes(
		&self,
		libraries: &[Arc<crate::library::Library>],
	) -> VolumeResult<()> {
		info!(
			"Calculating unique bytes for all volumes owned by device {}",
			self.device_id
		);

		for library in libraries {
			let db = library.db().conn();

			// Get all tracked volumes owned by this device
			let owned_volumes = entities::volume::Entity::find()
				.filter(entities::volume::Column::DeviceId.eq(self.device_id))
				.all(db)
				.await
				.map_err(|e| VolumeError::Database(e.to_string()))?;

			info!(
				"Found {} volumes owned by this device in library {}",
				owned_volumes.len(),
				library.name().await
			);

			for volume in owned_volumes {
				let fingerprint = VolumeFingerprint(volume.fingerprint.clone());

				// Calculate and save unique bytes for this volume
				if let Err(e) = self
					.calculate_and_save_unique_bytes(&fingerprint, &[library.clone()])
					.await
				{
					warn!(
						"Failed to calculate unique_bytes for volume {}: {}",
						fingerprint.0, e
					);
					// Continue with other volumes even if one fails
				}
			}
		}

		Ok(())
	}

	/// Get volume by short ID
	pub async fn get_volume_by_short_id(&self, short_id: &str) -> Option<Volume> {
		if !VolumeFingerprint::is_short_id(short_id) && !VolumeFingerprint::is_medium_id(short_id) {
			return None;
		}

		let volumes = self.volumes.read().await;
		for volume in volumes.values() {
			if volume.fingerprint.matches_short_id(short_id) {
				return Some(volume.clone());
			}
		}
		None
	}

	/// Get volumes that match a partial name (for smart name matching)
	pub async fn get_volumes_by_name(&self, name: &str) -> Vec<Volume> {
		let volumes = self.volumes.read().await;
		let name_lower = name.to_lowercase();

		volumes
			.values()
			.filter(|volume| volume.name.to_lowercase().contains(&name_lower))
			.cloned()
			.collect()
	}

	/// Create or read WingDrive identifier file for a volume
	/// Returns the UUID from the identifier file if successfully created/read
	async fn manage_wingdrive_identifier(&self, volume: &Volume) -> Option<Uuid> {
		// Provider storage has no folder to write to, and a server is not ours to write on. An
		// older version may have left a file there. It names no disk, so it is not read either.
		if volume.mount_type == crate::volume::types::MountType::Network
			|| volume.volume_type == VolumeType::Network
			|| volume.is_cloud()
		{
			debug!("Leaving no identifier on network volume {}", volume.name);
			return None;
		}

		if volume.is_read_only {
			return self
				.read_wingdrive_identifier(&volume.mount_point)
				.await
				.map(|marker| marker.id);
		}
		super::utils::read_or_create_dotfile(&volume.mount_point, volume.device_id, None).await
	}

	/// Read WingDrive identifier file from a volume if it exists
	pub async fn read_wingdrive_identifier(&self, mount_point: &Path) -> Option<WingDriveVolumeId> {
		let id_file_path = crate::branding::volume_id_file(mount_point);

		if let Ok(content) = fs::read_to_string(&id_file_path).await {
			if let Ok(wingdrive_id) = serde_json::from_str::<WingDriveVolumeId>(&content) {
				return Some(wingdrive_id);
			}
		}

		None
	}

	/// Refresh volumes on iOS app lifecycle transition
	///
	/// iOS doesn't support filesystem watching for volume changes.
	/// This method should be called from the Swift layer when:
	/// - applicationDidBecomeActive (app enters foreground)
	/// - applicationWillResignActive (app enters background)
	///
	/// This ensures storage capacity information stays current without
	/// unnecessary polling that would drain battery.
	#[cfg(target_os = "ios")]
	pub async fn refresh_on_lifecycle_event(&self, event: &str) {
		debug!("iOS lifecycle event: {}, refreshing volumes", event);

		// Re-detect volumes to get updated capacity information
		match detection::detect_volumes(self.device_id, &self.config).await {
			Ok(volumes) => {
				let mut volumes_map = self.volumes.write().await;
				for volume in volumes {
					volumes_map.insert(volume.fingerprint.clone(), volume);
				}
				debug!(
					"Successfully refreshed volumes on lifecycle event: {}",
					event
				);
			}
			Err(e) => {
				warn!("Failed to refresh volumes on lifecycle event: {}", e);
			}
		}
	}
}

/// Statistics about detected volumes
#[derive(Debug, Clone)]
pub struct VolumeStatistics {
	pub total_volumes: usize,
	pub mounted_volumes: usize,
	pub total_capacity: u64,
	pub total_available: u64,
	pub by_type: HashMap<crate::volume::types::DiskType, usize>,
	pub by_filesystem: HashMap<crate::volume::types::FileSystem, usize>,
}

impl Drop for VolumeManager {
	fn drop(&mut self) {
		// Ensure monitoring is stopped when manager is dropped
		let is_monitoring = self.is_monitoring.clone();
		tokio::spawn(async move {
			*is_monitoring.write().await = false;
		});
	}
}

/// Gives volumes that an older version tracked the names that the present one uses.
///
/// 3.19 knew an external APFS disk by its mount point, and 3.20.0 every internal disk on Linux. The
/// row keeps its id, so its locations, entries and tags stay. Another disk may have the mount point
/// by now, and a row must not go to it: see [`is_disk_of`].
async fn adopt_former_rows(
	db: &sea_orm::DatabaseConnection,
	device_id: Uuid,
	detected: &[Volume],
) -> Result<(), sea_orm::DbErr> {
	for volume in detected {
		let mut former = volume.former.fingerprints.clone();
		if volume.file_system == FileSystem::APFS && volume.volume_type == VolumeType::External {
			former.push(VolumeFingerprint::from_primary_volume(
				&volume.mount_point,
				device_id,
			));
		}
		if former.is_empty() {
			continue;
		}
		let names = former.iter().chain([&volume.fingerprint]);
		let rows = entities::volume::Entity::find()
			.filter(entities::volume::Column::DeviceId.eq(device_id))
			.filter(
				entities::volume::Column::Fingerprint
					.is_in(names.map(|name| name.0.clone()).collect::<Vec<_>>()),
			)
			.all(db)
			.await?;
		if rows
			.iter()
			.any(|row| row.fingerprint == volume.fingerprint.0)
		{
			continue;
		}
		let row = former
			.iter()
			.filter_map(|name| rows.iter().find(|row| row.fingerprint == name.0))
			.find(|row| is_disk_of(row, volume));
		let Some(row) = row else {
			if !rows.is_empty() {
				debug!(at = %volume.mount_point.display(), "Another disk is at a tracked mount point");
			}
			continue;
		};
		info!(volume = %row.uuid, at = %volume.mount_point.display(), "A tracked volume got the name of its filesystem");
		let mut renamed: entities::volume::ActiveModel = row.clone().into();
		renamed.fingerprint = Set(volume.fingerprint.0.clone());
		// The version that named it by place could also have taken an SD card for an internal disk.
		renamed.volume_type = Set(Some(volume.volume_type.to_string()));
		renamed.is_removable = Set(Some(
			volume.mount_type == crate::volume::types::MountType::External,
		));
		renamed.update(db).await?;
	}
	Ok(())
}

/// Whether the row of an older version is about the disk that is mounted now, as far as the row
/// can tell: the same type and size of filesystem, on the same physical disk if both are known.
fn is_disk_of(row: &entities::volume::Model, volume: &Volume) -> bool {
	let is_known_disk = match (row.physical_disk.as_deref(), &volume.former.disk) {
		(Some(stored), Some(former)) if physical_disk::is_retired(stored) => {
			physical_disk::retire(former).is_none_or(|former| former == stored)
		}
		(Some(stored), _) => volume
			.physical_disk
			.as_deref()
			.and_then(|disk| physical_disk::share_a_disk(stored, disk))
			.unwrap_or(true),
		(None, _) => true,
	};
	let same_system = row
		.file_system
		.as_ref()
		.is_none_or(|stored| stored.eq_ignore_ascii_case(volume.file_system.as_str()));
	let same_size = row
		.total_capacity
		.is_none_or(|stored| stored == volume.total_capacity as i64);
	is_known_disk && same_system && same_size
}

/// Keeps a volume that is mounted twice at the mount point where it was known.
///
/// Backup programs mount a disk a second time for a while, and `df` lists only one of the two. Its
/// locations would move there and back.
fn stay_at(volume: &mut Volume, known: &Path) {
	if !cfg!(target_os = "linux") || volume.mount_point == known {
		return;
	}
	if let Some(alias) = volume.mount_points.iter_mut().find(|point| *point == known) {
		std::mem::swap(alias, &mut volume.mount_point);
	}
}

/// Whether two paths are on the same filesystem. True where the system does not say, and when one
/// of them cannot be read, since looking again would not help then.
fn on_one_device(path: &Path, other: &Path) -> bool {
	#[cfg(unix)]
	{
		use std::os::unix::fs::MetadataExt;
		if let (Ok(path), Ok(other)) = (std::fs::metadata(path), std::fs::metadata(other)) {
			return path.dev() == other.dev();
		}
	}
	#[cfg(not(unix))]
	let _ = (path, other);
	true
}

#[cfg(test)]
mod tests {
	use super::*;

	fn create_test_events() -> Arc<EventBus> {
		Arc::new(EventBus::default())
	}

	#[test]
	fn free_space_is_reported_in_steps() {
		const MB: u64 = 1_000_000;
		const TB: u64 = 1_000_000 * MB;
		// Logs and caches of a computer in use.
		assert!(!free_space_moved(TB / 2, TB / 2 - 300 * MB, TB));
		assert!(free_space_moved(TB / 2, TB / 2 - 1000 * MB, TB));
		assert!(free_space_moved(TB / 2, TB / 2 + 1000 * MB, TB));
		// The last megabytes count.
		assert!(!free_space_moved(500 * MB, 490 * MB, TB));
		assert!(free_space_moved(500 * MB, 400 * MB, TB));
		assert!(free_space_moved(0, 1, TB));
		assert!(!free_space_moved(0, 0, 0));
	}

	/// With the real disks of this computer. The largest one, because other tests write files.
	#[tokio::test]
	async fn a_refresh_updates_the_free_space_and_reports_only_a_step() {
		let events = create_test_events();
		let config = VolumeDetectionConfig::default();
		let manager = Arc::new(VolumeManager::new(
			uuid::Uuid::new_v4(),
			config,
			events.clone(),
		));
		manager.refresh_volumes().await.unwrap();
		let volumes = manager.volumes.read().await.clone();
		let Some(disk) = volumes.into_values().max_by_key(|disk| disk.total_capacity) else {
			return;
		};
		let mut heard = events.subscribe();
		let mut is_reported = || {
			std::iter::from_fn(|| heard.try_recv().ok()).any(|event| {
				matches!(event, Event::VolumeUpdated { fingerprint, .. }
					if fingerprint == disk.fingerprint)
			})
		};
		for last_report in [
			disk.available_space,
			disk.available_space / 2,
			disk.available_space,
		] {
			let reported = (disk.fingerprint.clone(), last_report);
			manager.reported_space.write().await.extend([reported]);
			let mut cached = manager.volumes.write().await;
			cached.get_mut(&disk.fingerprint).unwrap().available_space = 1;
			drop(cached);
			manager.refresh_volumes().await.unwrap();
			let now = manager.volumes.read().await[&disk.fingerprint].available_space;
			assert!(now > 1, "the number is old");
			// Others write to this disk, so the first and the last can be a step as well.
			let is_step = free_space_moved(last_report, now, disk.total_capacity);
			assert_eq!(is_reported(), is_step, "{last_report} -> {now}");
		}
	}

	/// Looked up while the disk was away, the path of a location was cached on the system disk,
	/// so the location never came back when the disk did.
	#[test]
	fn a_mounted_disk_takes_its_paths_back() {
		let system = VolumeFingerprint("system".into());
		let mut cache: HashMap<PathBuf, VolumeFingerprint> = [
			"/mnt/usb",
			"/mnt/usb/photos",
			"/mnt/usb2/photos",
			"/home/ana",
		]
		.map(|path| (PathBuf::from(path), system.clone()))
		.into();

		forget_paths_under(&mut cache, Path::new("/mnt/usb"));

		let mut kept: Vec<_> = cache.into_keys().collect();
		kept.sort();
		assert_eq!(
			kept,
			[Path::new("/home/ana"), Path::new("/mnt/usb2/photos")]
		);
	}

	#[tokio::test]
	async fn a_tracked_apfs_disk_gets_the_identity_of_its_volume() {
		use sea_orm::ConnectionTrait;

		let dir = tempfile::tempdir().unwrap();
		let database = crate::infra::db::Database::create(&dir.path().join("library.db"))
			.await
			.unwrap();
		database.migrate().await.unwrap();
		let db = database.conn();
		let device_id = Uuid::from_u128(1);
		let disk = |uuid, mount_point: &str, total_capacity| {
			let identity =
				VolumeFingerprint::from_external_volume(Uuid::from_u128(uuid), device_id);
			let mut disk = Volume::new(device_id, identity, "Disk".into(), mount_point.into());
			disk.file_system = FileSystem::APFS;
			disk.volume_type = VolumeType::External;
			disk.total_capacity = total_capacity;
			disk
		};
		let old = |mount_point: &str| {
			VolumeFingerprint::from_primary_volume(Path::new(mount_point), device_id).0
		};
		db.execute_unprepared(
			"INSERT INTO devices (id, uuid, name, slug, os, network_addresses, is_online, last_seen_at,
				capabilities, sync_enabled, created_at, updated_at)
			 VALUES (1, x'00000000000000000000000000000001', 'one', 'one', 'linux', '[]', 1, '2026-12-27',
				'{}', 1, '2026-12-27', '2026-12-27')",
		)
		.await
		.unwrap();
		for (id, mount_point) in [(1, "/Volumes/Photos"), (2, "/Volumes/Backup")] {
			db.execute_unprepared(&format!(
				"INSERT INTO volumes (id, uuid, device_id, fingerprint, tracked_at, last_seen_at,
					is_online, total_capacity)
				 VALUES ({id}, randomblob(16), x'{}', '{}', '2026-12-27', '2026-12-27', 1, 100)",
				device_id.simple(),
				old(mount_point),
			))
			.await
			.unwrap();
		}

		let photos = disk(7, "/Volumes/Photos", 100);
		// Another disk, with another size, took the mount point of the tracked one.
		let other = disk(8, "/Volumes/Backup", 500);
		adopt_former_rows(db, device_id, &[photos.clone(), other])
			.await
			.unwrap();

		let rows = db
			.query_all_raw(sea_orm::Statement::from_string(
				sea_orm::DbBackend::Sqlite,
				"SELECT fingerprint FROM volumes ORDER BY id",
			))
			.await
			.unwrap();
		let stored: Vec<String> = rows
			.iter()
			.map(|row| row.try_get_by_index(0).unwrap())
			.collect();
		assert_eq!(stored, [photos.fingerprint.0, old("/Volumes/Backup")]);
	}

	/// Rows of 3.20.0 name an internal disk by its mount point. The disk that is mounted there gets
	/// the row only when everything that the row knows about its own disk fits.
	#[tokio::test]
	async fn a_tracked_internal_disk_keeps_its_row_and_another_one_never_gets_it() {
		use crate::volume::types::FormerIdentity;

		let dir = tempfile::tempdir().unwrap();
		let database = crate::infra::db::Database::create(&dir.path().join("library.db"))
			.await
			.unwrap();
		database.migrate().await.unwrap();
		let db = database.conn();
		let device_id = Uuid::from_u128(1);
		sea_orm::ConnectionTrait::execute_unprepared(
			db,
			"INSERT INTO devices (id, uuid, name, slug, os, network_addresses, is_online, last_seen_at,
				capabilities, sync_enabled, created_at, updated_at)
			 VALUES (1, x'00000000000000000000000000000001', 'one', 'one', 'linux', '[]', 1, '2026-12-27',
				'{}', 1, '2026-12-27', '2026-12-27')",
		)
		.await
		.unwrap();
		let place = Path::new("/mnt/data");
		let by_place = VolumeFingerprint::from_primary_volume(place, device_id);
		let digest = |digit: &str| digit.repeat(32);
		let now = crate::timestamp::Timestamp::now();
		let row = entities::volume::ActiveModel {
			uuid: Set(Uuid::from_u128(10)),
			device_id: Set(device_id),
			fingerprint: Set(by_place.0.clone()),
			tracked_at: Set(now),
			last_seen_at: Set(now),
			is_online: Set(true),
			file_system: Set(Some("ext4".into())),
			total_capacity: Set(Some(916 << 30)),
			mount_point: Set(Some("/mnt/data".into())),
			physical_disk: Set(physical_disk::retire(&digest("a"))),
			..Default::default()
		}
		.insert(db)
		.await
		.unwrap();

		let mounted = |filesystem: &str, kind: FileSystem, size: u64, disk: Option<String>| {
			let name = VolumeFingerprint::from_filesystem(filesystem, device_id);
			let mut volume = Volume::new(device_id, name, "data".into(), place.into());
			volume.file_system = kind;
			volume.total_capacity = size;
			volume.volume_type = VolumeType::Secondary;
			volume.former = FormerIdentity {
				fingerprints: vec![by_place.clone()],
				disk,
			};
			volume
		};
		let stored = async || {
			let rows = entities::volume::Entity::find().all(db).await.unwrap();
			assert_eq!(rows.len(), 1);
			assert_eq!((rows[0].id, rows[0].uuid), (row.id, row.uuid));
			rows[0].fingerprint.clone()
		};
		let size = 916 << 30;
		for (what, other) in [
			(
				"another disk of the same size",
				mounted("b", FileSystem::Ext4, size, Some(digest("b"))),
			),
			(
				"another partition of the disk",
				mounted("b", FileSystem::Ext4, size / 2, Some(digest("a"))),
			),
			(
				"another filesystem",
				mounted("b", FileSystem::Btrfs, size, Some(digest("a"))),
			),
		] {
			adopt_former_rows(db, device_id, &[other]).await.unwrap();
			assert_eq!(stored().await, by_place.0, "{what}");
		}

		let own = mounted("a", FileSystem::Ext4, size, Some(digest("a")));
		for _ in 0..2 {
			adopt_former_rows(db, device_id, std::slice::from_ref(&own))
				.await
				.unwrap();
			assert_eq!(stored().await, own.fingerprint.0);
		}
		// From now on the name decides alone, and the size may change.
		let other = mounted("b", FileSystem::Ext4, size, None);
		adopt_former_rows(db, device_id, &[other]).await.unwrap();
		assert_eq!(stored().await, own.fingerprint.0);
	}

	/// What detection saw before and after another disk was mounted at the same place.
	#[tokio::test]
	async fn a_swapped_disk_replaces_the_volume_and_not_its_name() {
		let device_id = Uuid::new_v4();
		let events = create_test_events();
		let manager = VolumeManager::new(device_id, VolumeDetectionConfig::default(), events);
		let place = Path::new("/wing-test/data");
		let disk = |filesystem: &str, points: &[&str]| {
			let name = VolumeFingerprint::from_filesystem(filesystem, device_id);
			let mut volume = Volume::new(device_id, name, "data".into(), points[0].into());
			volume.mount_points = points[1..].iter().map(Into::into).collect();
			volume
		};
		let detect = async |volume: Volume| {
			let report = (volume.fingerprint.clone(), volume.available_space);
			VolumeManager::merge_detected(
				device_id,
				&manager.volumes,
				&manager.reported_space,
				&manager.path_cache,
				&manager.events,
				&manager.library_manager,
				vec![volume],
			)
			.await;
			assert_eq!(
				*manager.reported_space.read().await,
				HashMap::from([report])
			);
			let there = manager.volume_for_path(&place.join("photos")).await;
			assert_eq!(
				there.as_ref().map(|volume| &volume.fingerprint),
				manager
					.volume_at(place)
					.await
					.as_ref()
					.map(|volume| &volume.fingerprint)
			);
			there.map(|volume| volume.fingerprint)
		};
		let (first, second) = (
			disk("a", &["/wing-test/data"]),
			disk("b", &["/wing-test/data"]),
		);
		assert_eq!(detect(first.clone()).await, Some(first.fingerprint.clone()));
		assert_eq!(
			detect(second.clone()).await,
			Some(second.fingerprint.clone())
		);
		assert_eq!(
			manager.get_volume(&first.fingerprint).await.map(|_| ()),
			None
		);
		assert_eq!(detect(first.clone()).await, Some(first.fingerprint.clone()));

		// A backup program mounts the disk a second time, and `df` lists that mount.
		let twice = disk("a", &["/b", "/wing-test/data"]);
		if cfg!(target_os = "linux") {
			assert_eq!(detect(twice).await, Some(first.fingerprint.clone()));
		}
		assert_eq!(detect(disk("a", &["/b"])).await, None, "it moved");
	}

	#[cfg(target_os = "linux")]
	#[test]
	fn a_folder_of_another_filesystem_does_not_belong_to_the_root() {
		assert!(on_one_device(Path::new("/"), Path::new("/")));
		assert!(!on_one_device(Path::new("/proc"), Path::new("/")));
		assert!(on_one_device(Path::new("/no/such/folder"), Path::new("/")));
	}

	#[test]
	fn a_probe_stays_with_the_disk_that_it_measured() {
		let measured = |read_us| {
			let probe = ClassSignal::Probe {
				read_us,
				write_us: 1,
				spread: false,
			};
			let evidence = ClassEvidence {
				signals: vec![ClassSignal::UsbBridge, probe.clone()],
				..Default::default()
			};
			(evidence, probe)
		};
		let (new, newest) = measured(1);
		let (old, _) = measured(2);
		let nothing = ClassEvidence::default();
		let [a, b, unknown] = [Some("a".to_string()), Some("b".to_string()), None];

		assert_eq!(
			last_probe(&a, [(&new, &a), (&old, &a)]),
			Some(newest.clone())
		);
		assert_eq!(
			last_probe(&a, [(&nothing, &a), (&new, &a)]),
			Some(newest.clone())
		);
		assert_eq!(
			last_probe(&b, [(&new, &a)]),
			None,
			"another disk is there now"
		);
		assert_eq!(last_probe(&unknown, [(&new, &a)]), None);
		assert_eq!(
			last_probe(&unknown, [(&new, &unknown)]),
			Some(newest.clone())
		);
		let retired = physical_disk::retire(&"a".repeat(32));
		assert_eq!(last_probe(&a, [(&new, &retired)]), Some(newest));
	}

	#[tokio::test]
	async fn test_volume_manager_creation() {
		let config = VolumeDetectionConfig::default();
		let events = create_test_events();
		let manager = VolumeManager::new(Uuid::new_v4(), config, events);

		let stats = manager.get_statistics().await;
		assert_eq!(stats.total_volumes, 0);
	}

	#[tokio::test]
	async fn test_volume_path_lookup() {
		let config = VolumeDetectionConfig::default();
		let events = create_test_events();
		let manager = VolumeManager::new(Uuid::new_v4(), config, events);

		// Initially no volumes
		let volume = manager
			.volume_for_path(&PathBuf::from("/nonexistent"))
			.await;
		assert!(volume.is_none());
	}

	#[tokio::test]
	async fn test_same_volume_check() {
		let config = VolumeDetectionConfig::default();
		let events = create_test_events();
		let manager = VolumeManager::new(Uuid::new_v4(), config, events);

		// Both paths don't exist, so should return false
		let same = manager
			.same_volume(&PathBuf::from("/path1"), &PathBuf::from("/path2"))
			.await;
		assert!(!same);
	}
}
