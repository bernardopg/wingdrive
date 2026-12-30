//! Application configuration

use super::{default_data_dir, Preferences};
use crate::config::migration::Migrate;
use anyhow::{anyhow, Result};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::PathBuf;
use tracing::{info, warn};

/// Main application configuration
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppConfig {
	/// Config schema version
	pub version: u32,

	/// Data directory path
	pub data_dir: PathBuf,

	/// Logging level
	pub log_level: String,

	/// Whether telemetry is enabled
	pub telemetry_enabled: bool,

	/// User preferences
	pub preferences: Preferences,

	/// Job logging configuration
	#[serde(default)]
	pub job_logging: JobLoggingConfig,

	/// Service configuration
	#[serde(default)]
	pub services: ServiceConfig,

	/// Daemon logging configuration with multi-stream support
	#[serde(default)]
	pub logging: LoggingConfig,

	/// Proxy pairing configuration
	#[serde(default)]
	pub proxy_pairing: ProxyPairingConfig,

	/// Wingbot companion runtime configuration. Configs written before the
	/// rename stored it under `spacebot`.
	#[serde(default, alias = "spacebot")]
	pub wingbot: WingbotConfig,

	/// Receiving files from paired devices with Wingdrop
	#[serde(default)]
	pub wingdrop: WingdropConfig,

	/// Checking, announcing and installing adapter updates
	#[serde(default)]
	pub adapter_updates: AdapterUpdatesConfig,

	/// What the apps on this device announce with a system notification or a sound
	#[serde(default)]
	pub notifications: NotificationsConfig,
}

/// What the apps on this device announce with a system notification or a sound.
///
/// The core only stores these settings: the desktop, web and mobile apps read them when a job
/// ends. They belong to the device and never sync.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(default)]
pub struct NotificationsConfig {
	/// Show system notifications at all
	pub enabled: bool,
	/// Play sounds at all
	pub sounds: bool,
	/// Notify while the app is in front too, not only in the background
	pub while_focused: bool,
	/// Announce work WingDrive starts by itself, such as rescans and scheduled syncs
	pub automatic_jobs: bool,
	/// Pairing and 3D viewer sounds
	pub interface_sounds: bool,
	pub categories: NotificationCategories,
}

impl Default for NotificationsConfig {
	fn default() -> Self {
		Self {
			enabled: true,
			sounds: true,
			while_focused: false,
			automatic_jobs: false,
			interface_sounds: true,
			categories: NotificationCategories::default(),
		}
	}
}

/// The kinds of task a person can silence on their own.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum NotificationCategory {
	/// Copies and moves
	Transfers,
	Deletions,
	/// Creating and extracting archives
	Archives,
	Undo,
	Wingdrop,
	Indexing,
	/// Thumbnails, video strips and proxies
	Previews,
	/// Cloud sync pairs and Google Photos
	Cloud,
	/// Adapters
	Sources,
	/// OCR, speech to text, 3D splats, duplicates and searches
	Analysis,
	/// Extension jobs, model downloads and jobs of an unknown type
	Other,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(default)]
pub struct CategoryAlerts {
	/// Show a system notification
	pub notify: bool,
	/// Play a sound
	pub sound: bool,
}

impl Default for CategoryAlerts {
	fn default() -> Self {
		Self {
			notify: true,
			sound: true,
		}
	}
}

/// One entry per [`NotificationCategory`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(default)]
pub struct NotificationCategories {
	pub transfers: CategoryAlerts,
	pub deletions: CategoryAlerts,
	pub archives: CategoryAlerts,
	pub undo: CategoryAlerts,
	pub wingdrop: CategoryAlerts,
	pub indexing: CategoryAlerts,
	pub previews: CategoryAlerts,
	pub cloud: CategoryAlerts,
	pub sources: CategoryAlerts,
	pub analysis: CategoryAlerts,
	pub other: CategoryAlerts,
}

impl NotificationCategories {
	pub fn get_mut(&mut self, category: NotificationCategory) -> &mut CategoryAlerts {
		match category {
			NotificationCategory::Transfers => &mut self.transfers,
			NotificationCategory::Deletions => &mut self.deletions,
			NotificationCategory::Archives => &mut self.archives,
			NotificationCategory::Undo => &mut self.undo,
			NotificationCategory::Wingdrop => &mut self.wingdrop,
			NotificationCategory::Indexing => &mut self.indexing,
			NotificationCategory::Previews => &mut self.previews,
			NotificationCategory::Cloud => &mut self.cloud,
			NotificationCategory::Sources => &mut self.sources,
			NotificationCategory::Analysis => &mut self.analysis,
			NotificationCategory::Other => &mut self.other,
		}
	}
}

/// What the daemon does when the adapter store publishes an update of an installed adapter.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AdapterUpdatesConfig {
	/// Refresh the signed index shortly after start and every six hours
	pub check: bool,
	/// Announce each new version once (`Event::AdapterUpdatesAvailable`), which the desktop app
	/// shows as a notification
	pub notify: bool,
	/// Install updates by themselves. Never for an update that asks for more permissions.
	pub auto_install: bool,
}

impl Default for AdapterUpdatesConfig {
	fn default() -> Self {
		Self {
			check: true,
			notify: true,
			auto_install: false,
		}
	}
}

/// How this device answers Wingdrop offers.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WingdropConfig {
	/// Whether paired devices may offer files at all
	pub enabled: bool,
	/// Until 3.17 this accepted offers of every paired device. It has no effect
	/// and is turned off when the settings load. It stays in the file so that
	/// 3.17, which requires it, can still read the settings.
	#[serde(default)]
	auto_accept: bool,
	/// The switch above was on, and nobody confirmed yet that every device asks
	/// again
	#[serde(default)]
	pub review_senders: bool,
	/// Folder that receives drops; Downloads when unset
	pub destination: Option<PathBuf>,
}

impl Default for WingdropConfig {
	fn default() -> Self {
		Self {
			enabled: true,
			auto_accept: false,
			review_senders: false,
			destination: None,
		}
	}
}

impl WingdropConfig {
	/// Turns off the switch that accepted every paired device. Nobody becomes
	/// trusted in its place: the user chooses each device. Returns whether it
	/// was on.
	fn retire_auto_accept(&mut self) -> bool {
		let was_on = std::mem::take(&mut self.auto_accept);
		self.review_senders |= was_on;
		was_on
	}
}

/// Wingbot integration configuration.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WingbotConfig {
	/// Whether Wingbot features are visible in the UI.
	pub enabled: bool,

	/// Base URL for the Wingbot HTTP API.
	pub base_url: String,

	/// Optional bearer token used for Wingbot API requests.
	pub auth_token: Option<String>,

	/// Default agent to target from the embedded chat.
	pub default_agent_id: String,

	/// Default sender name used by the embedded chat.
	pub default_sender_name: String,
}

impl Default for WingbotConfig {
	fn default() -> Self {
		Self {
			enabled: false,
			base_url: "http://127.0.0.1:19898".to_string(),
			auth_token: None,
			default_agent_id: "main".to_string(),
			default_sender_name: "user".to_string(),
		}
	}
}

/// Restrict how the device advertises and reaches peers.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "kebab-case")]
pub enum NetworkTransport {
	#[default]
	Auto,
	Tailscale,
	LocalOnly,
	RelayOnly,
}

/// Configuration for core services
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ServiceConfig {
	/// Whether networking is enabled
	pub networking_enabled: bool,
	#[serde(default)]
	pub network_transport: crate::config::app_config::NetworkTransport,
	#[serde(default)]
	pub tailscale_peers: Vec<String>,

	/// Whether volume monitoring is enabled
	pub volume_monitoring_enabled: bool,

	/// Whether filesystem watcher is enabled
	pub fs_watcher_enabled: bool,
	#[serde(default = "default_true")]
	pub recovery_enabled: bool,

	/// Whether statistics listener is enabled
	#[serde(default = "default_true")]
	pub statistics_listener_enabled: bool,

	/// Mount removable drives (USB drives, SD cards) as soon as they are plugged in. Linux only;
	/// other systems mount them themselves.
	#[serde(default = "default_true")]
	pub auto_mount_removable: bool,
}

fn default_true() -> bool {
	true
}

impl Default for ServiceConfig {
	fn default() -> Self {
		Self {
			networking_enabled: true,
			network_transport: NetworkTransport::Auto,
			tailscale_peers: Vec::new(),
			volume_monitoring_enabled: true,
			fs_watcher_enabled: true,
			recovery_enabled: true,
			statistics_listener_enabled: true,
			auto_mount_removable: true,
		}
	}
}

/// Configuration for job-specific logging
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JobLoggingConfig {
	/// Whether jobs write a log file. A change counts for jobs that start after it.
	pub enabled: bool,

	/// Maximum log file size in bytes (0 = unlimited)
	pub max_file_size: u64,

	/// Whether to include debug logs
	pub include_debug: bool,

	/// Whether to create log files for ephemeral (non-persistent) jobs
	#[serde(default)]
	pub log_ephemeral_jobs: bool,
}

impl Default for JobLoggingConfig {
	fn default() -> Self {
		Self {
			enabled: true,
			max_file_size: 10 * 1024 * 1024, // 10MB default
			include_debug: false,
			log_ephemeral_jobs: false,
		}
	}
}

/// Configuration for a single log stream
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LogStreamConfig {
	/// Name of the log stream
	pub name: String,

	/// Output file name (relative to logs directory)
	pub file_name: String,

	/// RUST_LOG-style filter for this stream
	/// Examples:
	/// - "wing_core::service::watcher=debug" - all watcher logs at debug+
	/// - "wing_core::infra::event=trace" - event system at trace level
	/// - "wing_core::service::watcher=debug,wing_core::service::watcher::platform=trace" - multiple targets
	pub filter: String,

	/// Whether this stream is enabled
	pub enabled: bool,
}

/// Configuration for daemon-level logging with multiple streams
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LoggingConfig {
	/// Main daemon log filter (used for daemon.log and stdout)
	pub main_filter: String,

	/// Additional log streams with custom filters
	#[serde(default)]
	pub streams: Vec<LogStreamConfig>,
}

/// Proxy pairing configuration
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProxyPairingConfig {
	/// Automatically accept vouches from trusted devices
	pub auto_accept_vouched: bool,
	/// Automatically vouch new devices to all paired devices
	pub auto_vouch_to_all: bool,
	/// Maximum age of vouch signatures in seconds
	pub vouch_signature_max_age: u64,
	/// Timeout for proxy confirmation in seconds
	pub vouch_response_timeout: u64,
	/// Maximum retries for queued vouches
	pub vouch_queue_retry_limit: u32,
}

impl Default for ProxyPairingConfig {
	fn default() -> Self {
		Self {
			auto_accept_vouched: true,
			auto_vouch_to_all: false,
			vouch_signature_max_age: 300,
			vouch_response_timeout: 60,
			vouch_queue_retry_limit: 5,
		}
	}
}

impl Default for LoggingConfig {
	fn default() -> Self {
		Self {
			main_filter: "wing_core=info,wingdrive=info".to_string(),
			streams: vec![],
		}
	}
}

impl AppConfig {
	/// Load configuration from the default location
	pub fn load() -> Result<Self> {
		let data_dir = default_data_dir()?;
		Self::load_from(&data_dir)
	}

	/// Load configuration from a specific data directory
	pub fn load_from(data_dir: &PathBuf) -> Result<Self> {
		let wingdrive_path = data_dir.join("wingdrive.json");
		let legacy_path = data_dir.join("spacedrive.json");
		let config_path = if !wingdrive_path.exists() && legacy_path.exists() {
			legacy_path
		} else {
			wingdrive_path
		};

		if config_path.exists() {
			info!("Loading config from {:?}", config_path);
			let json = fs::read_to_string(&config_path)?;
			let mut config: AppConfig = serde_json::from_str(&json)?;

			// Update data_dir if it doesn't match the current directory
			// This handles iOS container changes during development
			if config.data_dir != *data_dir {
				info!(
					"Updating config data_dir from {:?} to {:?}",
					config.data_dir, data_dir
				);
				config.data_dir = data_dir.clone();
				config.save()?;
			}

			// Apply migrations if needed
			if config.version < Self::target_version() {
				info!(
					"Migrating config from v{} to v{}",
					config.version,
					Self::target_version()
				);
				config.migrate()?;
				config.save()?;
			}

			// Not tied to a version: 3.17 can turn it on again after a downgrade.
			if config.wingdrop.retire_auto_accept() {
				warn!("Accepting Wingdrops of every paired device was removed; each device asks again until you trust it");
				config.save()?;
			}

			Ok(config)
		} else {
			warn!("No config found, creating default at {:?}", config_path);
			let config = Self::default_with_dir(data_dir.clone());
			config.save()?;
			Ok(config)
		}
	}

	/// Load or create configuration
	pub fn load_or_create(data_dir: &PathBuf) -> Result<Self> {
		// load_from creates missing files. Resetting an unreadable one could publish a private endpoint.
		Self::load_from(data_dir)
	}

	/// Create default configuration with specific data directory
	pub fn default_with_dir(data_dir: PathBuf) -> Self {
		Self {
			version: Self::target_version(),
			data_dir,
			log_level: "info".to_string(),
			telemetry_enabled: true,
			preferences: Preferences::default(),
			job_logging: JobLoggingConfig::default(),
			services: ServiceConfig::default(),
			logging: LoggingConfig::default(),
			proxy_pairing: ProxyPairingConfig::default(),
			wingbot: WingbotConfig::default(),
			wingdrop: WingdropConfig::default(),
			adapter_updates: AdapterUpdatesConfig::default(),
			notifications: NotificationsConfig::default(),
		}
	}

	/// Save configuration to disk
	pub fn save(&self) -> Result<()> {
		// Ensure directory exists
		fs::create_dir_all(&self.data_dir)?;

		let config_path = self.data_dir.join("wingdrive.json");
		let mut json = serde_json::to_value(self)?;
		// Nothing ever read this one, but versions up to 3.20 do not start without it.
		json["job_logging"]["log_directory"] = "job_logs".into();
		let json = serde_json::to_string_pretty(&json)?;
		let mut staging = tempfile::NamedTempFile::new_in(&self.data_dir)?;
		std::io::Write::write_all(&mut staging, json.as_bytes())?;
		staging.as_file().sync_all()?;
		staging.persist(&config_path)?;
		info!("Saved config to {:?}", config_path);
		Ok(())
	}

	/// Get the path for logs directory
	pub fn logs_dir(&self) -> PathBuf {
		self.data_dir.join("logs")
	}

	/// Get the path for libraries directory
	pub fn libraries_dir(&self) -> PathBuf {
		self.data_dir.join("libraries")
	}

	/// Ensure all required directories exist
	///
	/// Note: On iOS, create_dir_all() can fail with "Operation not permitted" due to sandboxing
	/// restrictions, even on new directories. We skip directory creation on iOS since directories
	/// are created properly during first run and maintained by the system.
	pub fn ensure_directories(&self) -> Result<()> {
		#[cfg(target_os = "ios")]
		{
			// On iOS, skip directory creation to avoid sandboxing permission errors
			// Directories are created during first run and maintained by iOS
			return Ok(());
		}

		#[cfg(not(target_os = "ios"))]
		{
			fs::create_dir_all(&self.data_dir)?;
			// The data directory holds the device key, the secrets database,
			// library databases and logs. It used to keep the default 0755, so
			// any local user could read the device key and decrypt the secrets.
			#[cfg(unix)]
			{
				use std::os::unix::fs::PermissionsExt;
				fs::set_permissions(&self.data_dir, fs::Permissions::from_mode(0o700))?;
			}
			fs::create_dir_all(self.logs_dir())?;
			fs::create_dir_all(self.libraries_dir())?;
			// Job logs are now stored per-library
		}

		Ok(())
	}
}

impl Default for AppConfig {
	fn default() -> Self {
		let data_dir = default_data_dir().unwrap_or_else(|_| PathBuf::from("."));
		Self::default_with_dir(data_dir)
	}
}

impl Migrate for AppConfig {
	fn current_version(&self) -> u32 {
		self.version
	}

	fn target_version() -> u32 {
		8 // Job logs can be turned off
	}

	fn migrate(&mut self) -> Result<()> {
		match self.version {
			0 => {
				// Future migration from v0 to v1 would go here
				self.version = 1;
				self.migrate() // Continue migration chain
			}
			1 => {
				// Migration from v1 to v2: Add job logging config
				self.job_logging = JobLoggingConfig::default();
				self.version = 2;
				self.migrate()
			}
			2 => {
				// Migration from v2 to v3: Add service configuration and remove P2P config
				self.services = ServiceConfig::default();
				self.version = 3;
				self.migrate()
			}
			3 => {
				// Migration from v3 to v4: Add multi-stream logging configuration
				self.logging = LoggingConfig::default();
				self.version = 4;
				Ok(())
			}
			4 => {
				// Migration from v4 to v5: Add proxy pairing configuration
				self.proxy_pairing = ProxyPairingConfig::default();
				self.version = 5;
				self.migrate()
			}
			5 => {
				// Migration from v5 to v6: Add Wingbot companion configuration
				self.wingbot = WingbotConfig::default();
				self.version = 6;
				self.migrate()
			}
			6 => {
				// Migration from v6 to v7: crates were renamed, so the old
				// targets matched nothing and the daemon logged nothing.
				self.logging.main_filter = self
					.logging
					.main_filter
					.replace("sd_core=", "wing_core=")
					.replace("spacedrive=", "wingdrive=");
				self.version = 7;
				self.migrate()
			}
			7 => {
				// Migration from v7 to v8: every start turned job logs on again, so a stored
				// "off" never meant anything, and an update must not make the logs disappear.
				self.job_logging.enabled = true;
				self.version = 8;
				Ok(())
			}
			8 => Ok(()), // Already at target version
			v => Err(anyhow!("Unknown config version: {}", v)),
		}
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	/// The data directory holds the device key and secrets; other users must not enter it.
	#[cfg(unix)]
	#[test]
	fn data_directory_is_private() {
		use std::os::unix::fs::PermissionsExt;

		let root = tempfile::tempdir().unwrap();
		let data_dir = root.path().join("data");
		std::fs::create_dir(&data_dir).unwrap();
		std::fs::set_permissions(&data_dir, fs::Permissions::from_mode(0o755)).unwrap();

		AppConfig::default_with_dir(data_dir.clone())
			.ensure_directories()
			.unwrap();

		let mode = std::fs::metadata(&data_dir).unwrap().permissions().mode() & 0o777;
		assert_eq!(mode, 0o700);
	}

	#[test]
	fn job_logs_stay_off_once_turned_off() {
		let root = tempfile::tempdir().unwrap();
		let dir = root.path().to_path_buf();
		let path = dir.join("wingdrive.json");
		let stored = || -> serde_json::Value {
			serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap()
		};

		// Up to 3.20 a stored "off" had no effect, so the update does not start to obey it.
		AppConfig::default_with_dir(dir.clone()).save().unwrap();
		let mut old = stored();
		old["version"] = 7.into();
		old["job_logging"]["enabled"] = false.into();
		std::fs::write(&path, old.to_string()).unwrap();
		let mut config = AppConfig::load_from(&dir).unwrap();
		assert_eq!(config.version, 8);
		assert!(config.job_logging.enabled);

		config.job_logging.enabled = false;
		config.save().unwrap();
		assert!(!AppConfig::load_from(&dir).unwrap().job_logging.enabled);

		// An older version still finds what it asks for.
		assert_eq!(stored()["job_logging"]["log_directory"], "job_logs");
	}

	#[test]
	fn invalid_transport_never_resets_to_public_discovery() {
		let root = tempfile::tempdir().unwrap();
		let dir = root.path().to_path_buf();
		let path = dir.join("wingdrive.json");
		let mut json = serde_json::to_value(AppConfig::default_with_dir(dir.clone())).unwrap();
		json["services"]["network_transport"] = "tailcale".into();
		let bytes = serde_json::to_vec(&json).unwrap();
		std::fs::write(&path, &bytes).unwrap();
		assert!(AppConfig::load_or_create(&dir).is_err());
		assert_eq!(std::fs::read(path).unwrap(), bytes);
	}

	#[test]
	fn fresh_directory_creates_wingdrive_config_not_legacy() {
		let root = tempfile::tempdir().unwrap();
		let data_dir = root.path().to_path_buf();

		let loaded = AppConfig::load_from(&data_dir).unwrap();

		assert!(
			data_dir.join("wingdrive.json").exists(),
			"a fresh directory must create wingdrive.json"
		);
		assert!(
			!data_dir.join("spacedrive.json").exists(),
			"a fresh directory must never create the legacy spacedrive.json"
		);
		assert_eq!(loaded.data_dir, data_dir);
	}

	#[test]
	fn reads_legacy_config_but_writes_wingdrive_config() {
		let root = tempfile::tempdir().unwrap();
		let data_dir = root.path().to_path_buf();
		let legacy_path = data_dir.join("spacedrive.json");
		let config = AppConfig::default_with_dir(data_dir.clone());
		fs::write(&legacy_path, serde_json::to_vec(&config).unwrap()).unwrap();

		let loaded = AppConfig::load_from(&data_dir).unwrap();
		loaded.save().unwrap();

		assert!(legacy_path.exists());
		assert!(data_dir.join("wingdrive.json").exists());
	}

	#[test]
	fn reads_wingbot_settings_saved_under_the_legacy_key() {
		let root = tempfile::tempdir().unwrap();
		let data_dir = root.path().to_path_buf();
		let mut json = serde_json::to_value(AppConfig::default_with_dir(data_dir.clone())).unwrap();
		let object = json.as_object_mut().unwrap();
		let mut legacy = object.remove("wingbot").unwrap();
		legacy["enabled"] = true.into();
		legacy["base_url"] = "http://127.0.0.1:4000".into();
		object.insert("spacebot".into(), legacy);
		fs::write(data_dir.join("wingdrive.json"), json.to_string()).unwrap();

		let loaded = AppConfig::load_from(&data_dir).unwrap();
		assert!(loaded.wingbot.enabled);
		assert_eq!(loaded.wingbot.base_url, "http://127.0.0.1:4000");
		loaded.save().unwrap();
		let saved: serde_json::Value =
			serde_json::from_slice(&fs::read(data_dir.join("wingdrive.json")).unwrap()).unwrap();
		assert!(saved.get("spacebot").is_none());
		assert_eq!(saved["wingbot"]["enabled"], true);
	}

	#[test]
	fn the_global_wingdrop_switch_turns_off_and_leaves_a_notice() {
		let root = tempfile::tempdir().unwrap();
		let data_dir = root.path().to_path_buf();
		let path = data_dir.join("wingdrive.json");
		let written_by_3_17 = |auto_accept: bool| {
			let mut json =
				serde_json::to_value(AppConfig::default_with_dir(data_dir.clone())).unwrap();
			json["wingdrop"] = serde_json::json!({
				"enabled": true, "auto_accept": auto_accept, "destination": "/srv/drops",
			});
			fs::write(&path, json.to_string()).unwrap();
		};
		let saved = || -> serde_json::Value {
			serde_json::from_slice::<serde_json::Value>(&fs::read(&path).unwrap()).unwrap()
				["wingdrop"]
				.clone()
		};

		written_by_3_17(false);
		assert!(
			!AppConfig::load_from(&data_dir)
				.unwrap()
				.wingdrop
				.review_senders
		);

		written_by_3_17(true);
		let mut config = AppConfig::load_from(&data_dir).unwrap();
		assert!(config.wingdrop.review_senders && config.wingdrop.enabled);
		assert_eq!(config.wingdrop.destination, Some("/srv/drops".into()));
		// 3.17 cannot read the file without the old key.
		assert_eq!(saved()["auto_accept"], false);
		assert_eq!(saved()["review_senders"], true);

		config.wingdrop.review_senders = false;
		config.save().unwrap();
		assert!(
			!AppConfig::load_from(&data_dir)
				.unwrap()
				.wingdrop
				.review_senders
		);
	}

	#[test]
	fn migration_renames_legacy_log_filter_targets() {
		let root = tempfile::tempdir().unwrap();
		let mut config = AppConfig::default_with_dir(root.path().to_path_buf());
		config.version = 6;
		config.logging.main_filter = "sd_core=info,spacedrive=info,iroh=warn".to_string();

		config.migrate().unwrap();

		assert_eq!(config.version, 8);
		assert_eq!(
			config.logging.main_filter,
			"wing_core=info,wingdrive=info,iroh=warn"
		);
	}
}
