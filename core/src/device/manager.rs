//! Device manager for handling device lifecycle

use super::config::DeviceConfig;
use crate::crypto::key_manager::KeyManager;
use crate::domain::device::{Device, OperatingSystem};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, RwLock};
use thiserror::Error;
use uuid::Uuid;

/// Errors that can occur during device management
#[derive(Error, Debug)]
pub enum DeviceError {
	#[error("Device not initialized")]
	NotInitialized,

	#[error("Config path not found")]
	ConfigPathNotFound,

	#[error("Unsupported platform")]
	UnsupportedPlatform,

	#[error("IO error: {0}")]
	Io(#[from] std::io::Error),

	#[error("Serialization error: {0}")]
	Serialization(#[from] serde_json::Error),

	#[error("Lock poisoned")]
	LockPoisoned,

	#[error("Master key error: {0}")]
	MasterKey(String),
}

/// Manages the current device state
pub struct DeviceManager {
	/// Current device configuration
	config: Arc<RwLock<DeviceConfig>>,
	/// Key manager for device encryption key
	key_manager: Arc<KeyManager>,
	/// Custom data directory (if any)
	data_dir: Option<PathBuf>,
	/// Pre-library cache: Paired devices from DeviceRegistry (slug -> device_id)
	/// Used for operations before library membership (e.g., pairing, standalone file transfers)
	paired_device_cache: Arc<RwLock<HashMap<String, Uuid>>>,
}

impl DeviceManager {
	/// Initialize the device manager with a custom data directory and optional device name
	pub fn init(
		data_dir: &PathBuf,
		key_manager: Arc<KeyManager>,
		device_name: Option<String>,
	) -> Result<Self, DeviceError> {
		let mut config = match DeviceConfig::load_from(data_dir) {
			Ok(mut config) => {
				// For existing configs, detect and populate missing fields
				let mut needs_save = false;

				if config.hardware_model.is_none() {
					config.hardware_model = detect_hardware_model();
					needs_save = true;
				}

				if config.os_version.is_none() {
					config.os_version = detect_os_version();
					needs_save = true;
				}

				// Backfill hardware specs if missing
				if config.cpu_model.is_none()
					|| config.cpu_architecture.is_none()
					|| config.memory_total_bytes.is_none()
					|| config.gpu_models.is_none()
				{
					let system_info = crate::domain::device::detect_system_info_for_config();
					if config.cpu_model.is_none() {
						config.cpu_model = system_info.cpu_model;
						needs_save = true;
					}
					if config.cpu_architecture.is_none() {
						config.cpu_architecture = system_info.cpu_architecture;
						needs_save = true;
					}
					if config.cpu_cores_physical.is_none() {
						config.cpu_cores_physical = system_info.cpu_cores_physical;
						needs_save = true;
					}
					if config.cpu_cores_logical.is_none() {
						config.cpu_cores_logical = system_info.cpu_cores_logical;
						needs_save = true;
					}
					if config.cpu_frequency_mhz.is_none() {
						config.cpu_frequency_mhz = system_info.cpu_frequency_mhz;
						needs_save = true;
					}
					if config.memory_total_bytes.is_none() {
						config.memory_total_bytes = system_info.memory_total_bytes;
						needs_save = true;
					}
					if config.form_factor.is_none() {
						config.form_factor = system_info.form_factor;
						needs_save = true;
					}
					if config.manufacturer.is_none() {
						config.manufacturer = system_info.manufacturer;
						needs_save = true;
					}
					if config.swap_total_bytes.is_none() {
						config.swap_total_bytes = system_info.swap_total_bytes;
						needs_save = true;
					}
					// Phase 2 fields
					if config.gpu_models.is_none() {
						config.gpu_models = system_info.gpu_models;
						needs_save = true;
					}
					if config.boot_disk_capacity_bytes.is_none() {
						config.boot_disk_capacity_bytes = system_info.boot_disk_capacity_bytes;
						needs_save = true;
					}
				}

				// A disk can be replaced, and 3.20.0 guessed the type in another way than for
				// volumes. So the answer of an earlier start is not kept.
				let boot_disk_type = crate::volume::platform::boot_disk_type().to_stored();
				if config.boot_disk_type != boot_disk_type {
					config.boot_disk_type = boot_disk_type;
					needs_save = true;
				}

				// Save if we detected any new values
				if needs_save {
					config.save_to(data_dir)?;
				}

				config
			}
			Err(DeviceError::NotInitialized) => {
				// Create new device configuration
				let os = detect_os();
				let name = device_name
					.clone()
					.unwrap_or_else(crate::domain::device::get_device_name);
				let mut config = DeviceConfig::new(name, os);

				// Try to detect hardware model and OS version
				config.hardware_model = detect_hardware_model();
				config.os_version = detect_os_version();

				// Detect comprehensive hardware specs
				let system_info = crate::domain::device::detect_system_info_for_config();
				config.cpu_model = system_info.cpu_model;
				config.cpu_architecture = system_info.cpu_architecture;
				config.cpu_cores_physical = system_info.cpu_cores_physical;
				config.cpu_cores_logical = system_info.cpu_cores_logical;
				config.cpu_frequency_mhz = system_info.cpu_frequency_mhz;
				config.memory_total_bytes = system_info.memory_total_bytes;
				config.form_factor = system_info.form_factor;
				config.manufacturer = system_info.manufacturer;
				config.swap_total_bytes = system_info.swap_total_bytes;
				// Phase 2 fields
				config.gpu_models = system_info.gpu_models;
				config.boot_disk_type = system_info.boot_disk_type;
				config.boot_disk_capacity_bytes = system_info.boot_disk_capacity_bytes;

				// Save the new configuration
				config.save_to(data_dir)?;
				config
			}
			Err(e) => return Err(e),
		};

		// Update device name if provided (allows picking up name changes from system settings)
		if let Some(name) = device_name {
			if config.name != name {
				config.name = name;
				config.save_to(data_dir)?;
			}
		}

		Ok(Self {
			config: Arc::new(RwLock::new(config)),
			key_manager,
			data_dir: Some(data_dir.clone()),
			paired_device_cache: Arc::new(RwLock::new(HashMap::new())),
		})
	}

	/// Get the current device ID
	pub fn device_id(&self) -> Result<Uuid, DeviceError> {
		self.config
			.read()
			.map(|c| c.id)
			.map_err(|_| DeviceError::LockPoisoned)
	}

	/// Resolve device UUID from slug (pre-library / paired devices)
	/// Used for operations before library membership (e.g., standalone file transfers)
	/// For library operations, use Library::resolve_device_slug() instead
	pub fn resolve_by_slug(&self, slug: &str) -> Option<Uuid> {
		// Priority 1: Check if it's the current device first
		if let Ok(config) = self.config.read() {
			if config.slug == slug {
				return Some(config.id);
			}
		}

		// Priority 2: Check paired devices cache
		if let Ok(cache) = self.paired_device_cache.read() {
			cache.get(slug).copied()
		} else {
			None
		}
	}

	/// Resolve device slug from UUID (pre-library / paired devices)
	/// Inverse of resolve_by_slug - checks current device config and paired device cache
	/// For library operations, query the Library's device cache instead
	pub fn get_device_slug(&self, device_id: Uuid) -> Option<String> {
		// Check if it's the current device first
		if let Ok(config) = self.config.read() {
			if config.id == device_id {
				return Some(config.slug.clone());
			}
		}

		// Search paired device cache for matching UUID
		if let Ok(cache) = self.paired_device_cache.read() {
			for (slug, &cached_id) in cache.iter() {
				if cached_id == device_id {
					return Some(slug.clone());
				}
			}
		}

		None
	}

	/// Load devices from library database into paired device cache
	/// DEPRECATED: Use Library::load_device_cache_from_db() instead for library-scoped resolution
	/// This method is only for pre-library operations (e.g., pairing)
	#[deprecated(note = "Use Library::load_device_cache_from_db() for library-specific devices")]
	pub async fn load_library_devices(
		&self,
		db: &sea_orm::DatabaseConnection,
	) -> Result<(), DeviceError> {
		use crate::infra::db::entities::device;
		use sea_orm::EntityTrait;

		let devices = device::Entity::find().all(db).await.map_err(|e| {
			DeviceError::Io(std::io::Error::new(
				std::io::ErrorKind::Other,
				e.to_string(),
			))
		})?;

		let mut cache = self
			.paired_device_cache
			.write()
			.map_err(|_| DeviceError::LockPoisoned)?;
		cache.clear();

		for device in devices {
			cache.insert(device.slug, device.uuid);
		}

		tracing::debug!(
			"Loaded {} devices into DeviceManager paired cache",
			cache.len()
		);

		Ok(())
	}

	/// Clear the paired device cache
	/// Used for cleanup when pairing state needs to be reset
	pub fn clear_paired_device_cache(&self) -> Result<(), DeviceError> {
		let mut cache = self
			.paired_device_cache
			.write()
			.map_err(|_| DeviceError::LockPoisoned)?;
		let count = cache.len();
		cache.clear();
		tracing::debug!("Cleared {} paired devices from DeviceManager cache", count);
		Ok(())
	}

	/// Add a paired device to the pre-library cache (when new device pairs)
	/// For library-specific device caching, use Library::cache_device() instead
	///
	/// Slugs come from hostnames, so a peer can announce the slug of this
	/// device or of another peer. Paths address devices by slug, and this
	/// device always wins a lookup, which made such a peer unreachable. A
	/// colliding peer is cached under `<slug>-<first 6 hex of its UUID>`, which
	/// stays the same across restarts. Returns the slug the peer is reachable at.
	pub fn cache_paired_device(
		&self,
		slug: String,
		device_id: Uuid,
	) -> Result<String, DeviceError> {
		let own_slug = self
			.config
			.read()
			.map_err(|_| DeviceError::LockPoisoned)?
			.slug
			.clone();
		let mut cache = self
			.paired_device_cache
			.write()
			.map_err(|_| DeviceError::LockPoisoned)?;
		// A peer that renamed itself must not stay reachable at its old slug.
		cache.retain(|_, cached_id| *cached_id != device_id);
		let address = address_slug(&slug, device_id, &own_slug, &cache);
		cache.insert(address.clone(), device_id);
		crate::device::remember_device_slug(&address, device_id);
		tracing::debug!("Cached paired device: {} -> {}", address, device_id);
		Ok(address)
	}

	/// Remove a specific paired device from the cache by device ID
	/// Used when a device is unpaired/revoked
	pub fn remove_paired_device_from_cache(&self, device_id: Uuid) -> Result<(), DeviceError> {
		let mut cache = self
			.paired_device_cache
			.write()
			.map_err(|_| DeviceError::LockPoisoned)?;

		// Find and remove the device by its ID (search by value)
		cache.retain(|_slug, &mut cached_id| cached_id != device_id);

		tracing::debug!("Removed device {} from DeviceManager cache", device_id);
		Ok(())
	}

	/// Get the current device as a domain Device object
	pub async fn current_device(&self) -> Device {
		let config = self.config.read().unwrap();
		Device {
			id: config.id,
			name: config.name.clone(),
			slug: config.slug.clone(),
			os: parse_os(&config.os),
			os_version: config.os_version.clone(),
			hardware_model: config.hardware_model.clone(),
			// Hardware specs
			cpu_model: config.cpu_model.clone(),
			cpu_architecture: config.cpu_architecture.clone(),
			cpu_cores_physical: config.cpu_cores_physical,
			cpu_cores_logical: config.cpu_cores_logical,
			cpu_frequency_mhz: config.cpu_frequency_mhz,
			memory_total_bytes: config.memory_total_bytes,
			form_factor: config
				.form_factor
				.as_deref()
				.map(crate::domain::device::parse_device_form_factor_from_string),
			manufacturer: config.manufacturer.clone(),
			gpu_models: config.gpu_models.clone(),
			boot_disk_type: config.boot_disk_type.clone(),
			boot_disk_capacity_bytes: config.boot_disk_capacity_bytes,
			swap_total_bytes: config.swap_total_bytes,
			network_addresses: vec![],
			capabilities: serde_json::json!({
				"indexing": true,
				"p2p": true,
				"volume_detection": true
			}),
			is_online: true,
			last_seen_at: crate::timestamp::Timestamp::now(),
			sync_enabled: true,
			created_at: crate::timestamp::Timestamp::now(),
			updated_at: crate::timestamp::Timestamp::now(),
			// Ephemeral fields
			is_current: true,
			is_paired: false,
			is_connected: false,
			connection_method: None, // Current device doesn't connect to itself
		}
	}

	/// Get the current device configuration
	pub fn config(&self) -> Result<DeviceConfig, DeviceError> {
		self.config
			.read()
			.map(|c| c.clone())
			.map_err(|_| DeviceError::LockPoisoned)
	}

	/// Create a Device domain object from current configuration
	pub fn to_device(&self) -> Result<Device, DeviceError> {
		let config = self.config()?;

		// Create device with loaded configuration
		let mut device = Device::new(config.name.clone());
		device.id = config.id;
		device.slug = config.slug.clone();
		device.os = parse_os(&config.os);
		device.os_version = config.os_version.clone();
		device.hardware_model = config.hardware_model.clone();
		device.created_at = config.created_at;

		Ok(device)
	}

	/// Update device name
	pub fn set_name(&self, name: String) -> Result<(), DeviceError> {
		let mut config = self.config.write().map_err(|_| DeviceError::LockPoisoned)?;

		config.name = name.clone();
		// Regenerate slug based on new name
		config.set_slug(crate::domain::device::Device::generate_slug(&name));

		// Save to the appropriate location based on whether we have a custom data dir
		if let Some(data_dir) = &self.data_dir {
			config.save_to(data_dir)?;
		} else {
			config.save()?;
		}

		// Update the global device slug
		crate::device::set_current_device_slug(config.slug.clone());

		Ok(())
	}

	/// Update device name and/or slug independently, without the automatic
	/// slug-from-name regeneration that `set_name` performs.
	///
	/// Writes through the in-memory config used by `core.status` and other
	/// queries, then persists to disk, so callers observe the change
	/// immediately instead of only after a restart re-reads the config file.
	pub fn update(
		&self,
		name: Option<String>,
		slug: Option<String>,
	) -> Result<DeviceConfig, DeviceError> {
		let mut config = self.config.write().map_err(|_| DeviceError::LockPoisoned)?;

		if let Some(name) = name {
			config.name = name;
		}
		if let Some(slug) = slug {
			config.set_slug(slug);
		}

		if let Some(data_dir) = &self.data_dir {
			config.save_to(data_dir)?;
		} else {
			config.save()?;
		}

		crate::device::set_current_device_slug(config.slug.clone());

		Ok(config.clone())
	}

	/// Get the effective slug for this device in a specific library context
	/// Returns library-specific override if set, otherwise returns global slug
	pub fn slug_for_library(&self, library_id: Uuid) -> Result<String, DeviceError> {
		let config = self.config.read().map_err(|_| DeviceError::LockPoisoned)?;

		// Check for library-specific override first
		if let Some(override_slug) = config.library_slug_overrides.get(&library_id) {
			return Ok(override_slug.clone());
		}

		// Fall back to global slug
		Ok(config.slug.clone())
	}

	/// Set a library-specific slug override (for collision resolution)
	/// This allows the device to have different slugs in different libraries
	/// without modifying the global slug or affecting other libraries
	pub fn set_library_slug(&self, library_id: Uuid, slug: String) -> Result<(), DeviceError> {
		let mut config = self.config.write().map_err(|_| DeviceError::LockPoisoned)?;

		config.library_slug_overrides.insert(library_id, slug);
		if config.is_renamed_by_a_library() {
			crate::device::address_this_device_by_id();
		}

		// Save to the appropriate location based on whether we have a custom data dir
		if let Some(data_dir) = &self.data_dir {
			config.save_to(data_dir)?;
		} else {
			config.save()?;
		}

		Ok(())
	}

	/// Get the master encryption key from KeyManager
	pub async fn master_key(&self) -> Result<[u8; 32], DeviceError> {
		self.key_manager
			.get_device_key()
			.await
			.map_err(|e| DeviceError::MasterKey(e.to_string()))
	}

	/// Get the master encryption key as hex string
	pub async fn master_key_hex(&self) -> Result<String, DeviceError> {
		let key = self.master_key().await?;
		Ok(hex::encode(key))
	}
}

/// Detect the operating system
fn detect_os() -> String {
	if cfg!(target_os = "macos") {
		"macOS".to_string()
	} else if cfg!(target_os = "windows") {
		"Windows".to_string()
	} else if cfg!(target_os = "linux") {
		"Linux".to_string()
	} else if cfg!(target_os = "ios") {
		"iOS".to_string()
	} else if cfg!(target_os = "android") {
		"Android".to_string()
	} else {
		"Unknown".to_string()
	}
}

/// Parse OS string back to enum
fn parse_os(os: &str) -> OperatingSystem {
	match os {
		"macOS" => OperatingSystem::MacOS,
		"Windows" => OperatingSystem::Windows,
		"Linux" => OperatingSystem::Linux,
		"iOS" => OperatingSystem::IOs,
		"Android" => OperatingSystem::Android,
		_ => OperatingSystem::Other,
	}
}

/// Try to detect hardware model
fn detect_hardware_model() -> Option<String> {
	#[cfg(target_os = "macos")]
	{
		use std::process::Command;

		let output = Command::new("sysctl")
			.args(["-n", "hw.model"])
			.output()
			.ok()?;

		if output.status.success() {
			let model = String::from_utf8_lossy(&output.stdout).trim().to_string();
			if !model.is_empty() {
				return Some(model);
			}
		}
	}

	#[cfg(target_os = "windows")]
	{
		if let Some(model) = crate::domain::device::reg_read_hklm(
			"HARDWARE\\DESCRIPTION\\System\\BIOS",
			"SystemProductName",
		) {
			if !model.is_empty() {
				return Some(model);
			}
		}
	}

	#[cfg(target_os = "linux")]
	{
		use std::fs;

		if let Ok(model) = fs::read_to_string("/sys/devices/virtual/dmi/id/product_name") {
			let model = model.trim().to_string();
			if !model.is_empty() && model != "System Product Name" {
				return Some(model);
			}
		}
	}

	#[cfg(target_os = "ios")]
	{
		return crate::domain::device::ios_hardware_model();
	}

	#[cfg(not(target_os = "ios"))]
	None
}

/// Try to detect OS version
fn detect_os_version() -> Option<String> {
	#[cfg(target_os = "macos")]
	{
		use std::process::Command;

		let output = Command::new("sw_vers")
			.args(["-productVersion"])
			.output()
			.ok()?;

		if output.status.success() {
			let version = String::from_utf8_lossy(&output.stdout).trim().to_string();
			if !version.is_empty() {
				return Some(version);
			}
		}
	}

	#[cfg(target_os = "windows")]
	{
		use std::process::Command;

		let output =
			crate::common::process::hide_console_window(Command::new("cmd").args(["/c", "ver"]))
				.output()
				.ok()?;

		if output.status.success() {
			let stdout = String::from_utf8_lossy(&output.stdout);
			if let Some(version) = crate::domain::device::parse_windows_ver_output(&stdout) {
				return Some(version);
			}
		}
	}

	#[cfg(target_os = "linux")]
	{
		use std::fs;

		if let Ok(contents) = fs::read_to_string("/etc/os-release") {
			for line in contents.lines() {
				if line.starts_with("VERSION=") || line.starts_with("VERSION_ID=") {
					let version = line.split('=').nth(1)?;
					let version = version.trim_matches('"').to_string();
					if !version.is_empty() {
						return Some(version);
					}
				}
			}
		}
	}

	None
}

#[cfg(test)]
mod tests {
	use super::*;
	use tempfile::TempDir;

	#[test]
	fn test_device_config() {
		let config = DeviceConfig::new("Test Device".to_string(), "Linux".to_string());
		assert_eq!(config.name, "Test Device");
		assert_eq!(config.os, "Linux");
		assert!(config.hardware_model.is_none());
	}
}

/// The slug a paired device is reached at: its own, unless that names this
/// device or another cached device, then suffixed with part of its UUID.
fn address_slug(
	slug: &str,
	device_id: Uuid,
	own_slug: &str,
	cache: &HashMap<String, Uuid>,
) -> String {
	let taken = |candidate: &str| {
		candidate == own_slug || cache.get(candidate).is_some_and(|id| *id != device_id)
	};
	if !slug.is_empty() && !taken(slug) {
		return slug.to_string();
	}
	let hex = device_id.simple().to_string();
	let base = if slug.is_empty() { "device" } else { slug };
	// Six hex digits almost never collide; the full UUID always differs.
	[&hex[..6], hex.as_str()]
		.iter()
		.map(|suffix| format!("{base}-{suffix}"))
		.find(|candidate| !taken(candidate))
		.unwrap_or_else(|| format!("{base}-{hex}"))
}

#[cfg(test)]
mod address_slug_tests {
	use super::*;

	#[test]
	fn colliding_peers_get_a_stable_distinct_slug() {
		let mut cache = HashMap::new();
		let (a, b) = (Uuid::new_v4(), Uuid::new_v4());
		assert_eq!(address_slug("laptop", a, "archlinux", &cache), "laptop");

		let own = address_slug("archlinux", a, "archlinux", &cache);
		assert_eq!(own, format!("archlinux-{}", &a.simple().to_string()[..6]));
		// The same peer always lands on the same slug.
		assert_eq!(address_slug("archlinux", a, "archlinux", &cache), own);

		cache.insert("phone".to_string(), a);
		assert_eq!(address_slug("phone", a, "archlinux", &cache), "phone");
		let other = address_slug("phone", b, "archlinux", &cache);
		assert_eq!(other, format!("phone-{}", &b.simple().to_string()[..6]));
		assert_eq!(
			address_slug("", b, "archlinux", &cache).len(),
			"device-".len() + 6
		);
	}
}
