//! Get app configuration query

use std::{path::PathBuf, sync::Arc};

use serde::{Deserialize, Serialize};
use specta::Type;

use crate::{
	config::{
		AppConfig, JobLoggingConfig, LoggingConfig, NotificationsConfig, Preferences,
		ServiceConfig, WingbotConfig,
	},
	context::CoreContext,
	infra::query::{CoreQuery, QueryError, QueryResult},
};

/// Input for getting app configuration
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct GetAppConfigQueryInput;

/// App configuration response with all fields exposed
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct AppConfigOutput {
	/// Config schema version
	pub version: u32,

	/// Data directory path
	pub data_dir: PathBuf,

	/// Logging level
	pub log_level: String,

	/// Whether telemetry is enabled
	pub telemetry_enabled: bool,

	/// User preferences
	pub preferences: PreferencesOutput,

	/// Job logging configuration
	pub job_logging: JobLoggingConfigOutput,

	/// Service configuration
	pub services: ServiceConfigOutput,

	/// Daemon logging configuration
	pub logging: LoggingConfigOutput,

	/// Proxy pairing configuration
	pub proxy_pairing: ProxyPairingConfigOutput,

	/// Wingbot companion configuration
	pub wingbot: WingbotConfigOutput,

	/// Wingdrop receiving configuration
	pub wingdrop: WingdropConfigOutput,

	/// Adapter update checks, notifications and automatic installs. A daemon older than 3.14
	/// leaves it out; clients read the defaults then.
	#[serde(default)]
	pub adapter_updates: AdapterUpdatesConfigOutput,

	/// Notifications and sounds. A daemon that predates them leaves it out; clients read the
	/// defaults then.
	#[serde(default)]
	pub notifications: NotificationsConfig,
}

/// Adapter update configuration output
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct AdapterUpdatesConfigOutput {
	pub check: bool,
	pub notify: bool,
	pub auto_install: bool,
}

impl Default for AdapterUpdatesConfigOutput {
	fn default() -> Self {
		let defaults = crate::config::AdapterUpdatesConfig::default();
		Self {
			check: defaults.check,
			notify: defaults.notify,
			auto_install: defaults.auto_install,
		}
	}
}

/// User preferences output
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct PreferencesOutput {
	/// A built-in theme, or `custom:<id>` for one in `custom_themes`
	pub theme: String,
	pub language: String,
	#[serde(default)]
	pub custom_themes: Vec<crate::config::CustomTheme>,
}

/// Job logging configuration output
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct JobLoggingConfigOutput {
	pub enabled: bool,
	pub log_directory: String,
	pub max_file_size: u64,
	pub include_debug: bool,
	pub log_ephemeral_jobs: bool,
}

/// Service configuration output
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct ServiceConfigOutput {
	pub networking_enabled: bool,
	#[serde(default)]
	pub network_transport: crate::config::app_config::NetworkTransport,
	#[serde(default)]
	pub tailscale_peers: Vec<String>,
	pub volume_monitoring_enabled: bool,
	pub fs_watcher_enabled: bool,
	// A daemon predating offline recovery cannot run it.
	#[serde(default)]
	pub recovery_enabled: bool,
	pub statistics_listener_enabled: bool,
	/// Older daemons do not send it; they did not mount drives either.
	#[serde(default = "default_auto_mount")]
	pub auto_mount_removable: bool,
}

fn default_auto_mount() -> bool {
	true
}

/// Logging configuration output
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct LoggingConfigOutput {
	pub main_filter: String,
}

/// Proxy pairing configuration output
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct ProxyPairingConfigOutput {
	pub auto_accept_vouched: bool,
	pub auto_vouch_to_all: bool,
	pub vouch_signature_max_age: u64,
	pub vouch_response_timeout: u64,
	pub vouch_queue_retry_limit: u32,
}

/// Wingdrop receiving configuration output
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct WingdropConfigOutput {
	pub enabled: bool,
	/// An earlier version accepted files of every paired device here. Each
	/// device asks again, and the user has not confirmed knowing that.
	#[serde(default)]
	pub review_senders: bool,
	/// The configured folder, if any
	pub destination: Option<PathBuf>,
	/// Where drops land now: the configured folder or the default
	pub effective_destination: PathBuf,
}

/// Wingbot companion configuration output
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct WingbotConfigOutput {
	pub enabled: bool,
	pub base_url: String,
	pub auth_token: Option<String>,
	pub default_agent_id: String,
	pub default_sender_name: String,
}

impl From<&WingbotConfig> for WingbotConfigOutput {
	fn from(config: &WingbotConfig) -> Self {
		Self {
			enabled: config.enabled,
			base_url: config.base_url.clone(),
			auth_token: config.auth_token.clone(),
			default_agent_id: config.default_agent_id.clone(),
			default_sender_name: config.default_sender_name.clone(),
		}
	}
}

impl From<&AppConfig> for AppConfigOutput {
	fn from(config: &AppConfig) -> Self {
		Self {
			version: config.version,
			data_dir: config.data_dir.clone(),
			log_level: config.log_level.clone(),
			telemetry_enabled: config.telemetry_enabled,
			preferences: PreferencesOutput {
				theme: config.preferences.theme.clone(),
				language: config.preferences.language.clone(),
				custom_themes: config.preferences.custom_themes.clone(),
			},
			job_logging: JobLoggingConfigOutput {
				enabled: config.job_logging.enabled,
				log_directory: config.job_logging.log_directory.clone(),
				max_file_size: config.job_logging.max_file_size,
				include_debug: config.job_logging.include_debug,
				log_ephemeral_jobs: config.job_logging.log_ephemeral_jobs,
			},
			services: ServiceConfigOutput {
				networking_enabled: config.services.networking_enabled,
				network_transport: config.services.network_transport,
				tailscale_peers: config.services.tailscale_peers.clone(),
				volume_monitoring_enabled: config.services.volume_monitoring_enabled,
				fs_watcher_enabled: config.services.fs_watcher_enabled,
				recovery_enabled: config.services.recovery_enabled,
				statistics_listener_enabled: config.services.statistics_listener_enabled,
				auto_mount_removable: config.services.auto_mount_removable,
			},
			logging: LoggingConfigOutput {
				main_filter: config.logging.main_filter.clone(),
			},
			proxy_pairing: ProxyPairingConfigOutput {
				auto_accept_vouched: config.proxy_pairing.auto_accept_vouched,
				auto_vouch_to_all: config.proxy_pairing.auto_vouch_to_all,
				vouch_signature_max_age: config.proxy_pairing.vouch_signature_max_age,
				vouch_response_timeout: config.proxy_pairing.vouch_response_timeout,
				vouch_queue_retry_limit: config.proxy_pairing.vouch_queue_retry_limit,
			},
			wingbot: WingbotConfigOutput::from(&config.wingbot),
			adapter_updates: AdapterUpdatesConfigOutput {
				check: config.adapter_updates.check,
				notify: config.adapter_updates.notify,
				auto_install: config.adapter_updates.auto_install,
			},
			notifications: config.notifications,
			wingdrop: WingdropConfigOutput {
				enabled: config.wingdrop.enabled,
				review_senders: config.wingdrop.review_senders,
				destination: config.wingdrop.destination.clone(),
				effective_destination: crate::service::wingdrop::destination_root(
					config.wingdrop.destination.as_deref(),
					&config.data_dir,
				),
			},
		}
	}
}

/// Query to get app configuration
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct GetAppConfigQuery;

impl CoreQuery for GetAppConfigQuery {
	type Input = GetAppConfigQueryInput;
	type Output = AppConfigOutput;

	fn from_input(_input: Self::Input) -> QueryResult<Self> {
		Ok(Self)
	}

	async fn execute(
		self,
		context: Arc<CoreContext>,
		_session: crate::infra::api::SessionContext,
	) -> QueryResult<Self::Output> {
		let config = AppConfig::load_from(&context.data_dir)
			.map_err(|e| QueryError::Internal(format!("Failed to load config: {}", e)))?;

		Ok(AppConfigOutput::from(&config))
	}
}

crate::register_core_query!(GetAppConfigQuery, "config.app.get");
