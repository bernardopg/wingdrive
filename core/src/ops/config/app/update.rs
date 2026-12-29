//! Update app configuration action

use std::sync::Arc;

use serde::{Deserialize, Serialize};
use specta::Type;
use tracing::info;

use crate::{
	config::{
		theme::{custom_theme_id, is_theme_preference, BUILT_IN_THEMES},
		AppConfig, NotificationCategory,
	},
	context::CoreContext,
	infra::action::{error::ActionError, CoreAction, ValidationResult},
};

/// Input for updating app configuration
/// All fields are optional for partial updates
#[derive(Debug, Clone, Serialize, Deserialize, Type, Default)]
pub struct UpdateAppConfigInput {
	/// Whether telemetry is enabled
	#[serde(skip_serializing_if = "Option::is_none")]
	pub telemetry_enabled: Option<bool>,

	/// Logging level
	#[serde(skip_serializing_if = "Option::is_none")]
	pub log_level: Option<String>,

	/// Theme preference (system, light, dark)
	#[serde(skip_serializing_if = "Option::is_none")]
	pub theme: Option<String>,

	/// Language preference (ISO 639-1 code)
	#[serde(skip_serializing_if = "Option::is_none")]
	pub language: Option<String>,

	/// Whether networking is enabled
	#[serde(skip_serializing_if = "Option::is_none")]
	pub networking_enabled: Option<bool>,
	#[serde(skip_serializing_if = "Option::is_none")]
	pub network_transport: Option<crate::config::app_config::NetworkTransport>,
	#[serde(skip_serializing_if = "Option::is_none")]
	pub tailscale_peers: Option<Vec<String>>,

	/// Whether volume monitoring is enabled
	#[serde(skip_serializing_if = "Option::is_none")]
	pub volume_monitoring_enabled: Option<bool>,

	/// Whether filesystem watcher is enabled
	#[serde(skip_serializing_if = "Option::is_none")]
	pub fs_watcher_enabled: Option<bool>,
	#[serde(skip_serializing_if = "Option::is_none")]
	pub recovery_enabled: Option<bool>,

	/// Whether statistics listener is enabled
	#[serde(skip_serializing_if = "Option::is_none")]
	pub statistics_listener_enabled: Option<bool>,

	/// Mount removable drives as soon as they are plugged in
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub auto_mount_removable: Option<bool>,

	/// Whether job logging is enabled
	#[serde(skip_serializing_if = "Option::is_none")]
	pub job_logging_enabled: Option<bool>,

	/// Whether to include debug logs in job logs
	#[serde(skip_serializing_if = "Option::is_none")]
	pub job_logging_include_debug: Option<bool>,

	/// Automatically accept vouches from trusted devices
	#[serde(skip_serializing_if = "Option::is_none")]
	pub proxy_pairing_auto_accept_vouched: Option<bool>,

	/// Automatically vouch new devices to all paired devices
	#[serde(skip_serializing_if = "Option::is_none")]
	pub proxy_pairing_auto_vouch_to_all: Option<bool>,

	/// Maximum age of vouch signatures in seconds
	#[serde(skip_serializing_if = "Option::is_none")]
	pub proxy_pairing_vouch_signature_max_age: Option<u64>,

	/// Timeout for proxy confirmation in seconds
	#[serde(skip_serializing_if = "Option::is_none")]
	pub proxy_pairing_vouch_response_timeout: Option<u64>,

	/// Maximum retries for queued vouches
	#[serde(skip_serializing_if = "Option::is_none")]
	pub proxy_pairing_vouch_queue_retry_limit: Option<u32>,

	/// Whether paired devices may offer files with Wingdrop
	#[serde(skip_serializing_if = "Option::is_none")]
	pub wingdrop_enabled: Option<bool>,

	/// `false` once the user knows that every device asks again; see
	/// `WingdropConfigOutput::review_senders`
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub wingdrop_review_senders: Option<bool>,

	/// Folder that receives drops; an empty string restores Downloads
	#[serde(skip_serializing_if = "Option::is_none")]
	pub wingdrop_destination: Option<String>,

	/// Whether Wingbot features are enabled in the UI
	#[serde(skip_serializing_if = "Option::is_none")]
	pub wingbot_enabled: Option<bool>,

	/// Wingbot API base URL
	#[serde(skip_serializing_if = "Option::is_none")]
	pub wingbot_base_url: Option<String>,

	/// Optional Wingbot bearer token
	#[serde(skip_serializing_if = "Option::is_none")]
	pub wingbot_auth_token: Option<String>,

	/// Default Wingbot agent ID for embedded chat
	#[serde(skip_serializing_if = "Option::is_none")]
	pub wingbot_default_agent_id: Option<String>,

	/// Default sender name for embedded chat
	#[serde(skip_serializing_if = "Option::is_none")]
	pub wingbot_default_sender_name: Option<String>,

	/// Check the adapter store for updates of installed adapters
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub adapter_updates_check: Option<bool>,

	/// Announce each new adapter version once, as a desktop notification
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub adapter_updates_notify: Option<bool>,

	/// Install adapter updates that ask for no new permissions by themselves
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub adapter_updates_auto_install: Option<bool>,

	/// Show system notifications
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub notifications_enabled: Option<bool>,

	/// Play sounds
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub notifications_sounds: Option<bool>,

	/// Notify while the app is in front too
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub notifications_while_focused: Option<bool>,

	/// Announce work WingDrive starts by itself
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub notifications_automatic_jobs: Option<bool>,

	/// Play the pairing and 3D viewer sounds
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub notifications_interface_sounds: Option<bool>,

	/// Change one or more kinds of task; the others keep their settings
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub notifications_categories: Option<Vec<NotificationCategoryUpdate>>,
}

/// New settings for one kind of task. A field left out keeps its value.
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct NotificationCategoryUpdate {
	pub category: NotificationCategory,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub notify: Option<bool>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub sound: Option<bool>,
}

/// Output for update app configuration action
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct UpdateAppConfigOutput {
	/// Whether the update was successful
	pub success: bool,

	/// Message describing the result
	pub message: String,

	/// Whether a restart is recommended for changes to take effect
	pub requires_restart: bool,
}

/// Action to update app configuration
pub struct UpdateAppConfigAction {
	input: UpdateAppConfigInput,
}

impl UpdateAppConfigAction {
	fn persist(
		self,
		context: &CoreContext,
	) -> Result<(AppConfig, Vec<&'static str>, bool), ActionError> {
		let _guard = context
			.app_settings_write
			.lock()
			.map_err(|e| ActionError::Internal(e.to_string()))?;
		let mut config = AppConfig::load_from(&context.data_dir)
			.map_err(|e| ActionError::Internal(format!("Failed to load config: {}", e)))?;

		let mut requires_restart = false;
		let mut changes = Vec::new();

		// Apply updates
		if let Some(telemetry_enabled) = self.input.telemetry_enabled {
			if config.telemetry_enabled != telemetry_enabled {
				config.telemetry_enabled = telemetry_enabled;
				changes.push("telemetry_enabled");
			}
		}

		// Log level and theme are stored lowercase, so compare in that case.
		if let Some(log_level) = self.input.log_level.as_deref().map(str::to_lowercase) {
			if config.log_level != log_level {
				config.log_level = log_level;
				changes.push("log_level");
				requires_restart = true;
			}
		}

		if let Some(theme) = self.input.theme.as_deref().map(str::to_lowercase) {
			if let Some(id) = custom_theme_id(&theme) {
				if !config.preferences.custom_themes.iter().any(|t| t.id == id) {
					return Err(ActionError::Validation {
						field: "theme".to_string(),
						message: "This theme was deleted".to_string(),
					});
				}
			}
			if config.preferences.theme != theme {
				config.preferences.theme = theme;
				changes.push("theme");
			}
		}

		if let Some(ref language) = self.input.language {
			if config.preferences.language != *language {
				config.preferences.language = language.clone();
				changes.push("language");
			}
		}

		if let Some(mode) = self.input.network_transport {
			if config.services.network_transport != mode {
				config.services.network_transport = mode;
				changes.push("network_transport");
				requires_restart = true;
			}
		}
		if let Some(peers) = self.input.tailscale_peers {
			if config.services.tailscale_peers != peers {
				config.services.tailscale_peers = peers;
				changes.push("tailscale_peers");
				requires_restart = true;
			}
		}
		if let Some(networking_enabled) = self.input.networking_enabled {
			if config.services.networking_enabled != networking_enabled {
				config.services.networking_enabled = networking_enabled;
				changes.push("networking_enabled");
				requires_restart = true;
			}
		}

		if let Some(volume_monitoring_enabled) = self.input.volume_monitoring_enabled {
			if config.services.volume_monitoring_enabled != volume_monitoring_enabled {
				config.services.volume_monitoring_enabled = volume_monitoring_enabled;
				changes.push("volume_monitoring_enabled");
				requires_restart = true;
			}
		}

		if let Some(enabled) = self.input.recovery_enabled {
			if config.services.recovery_enabled != enabled {
				config.services.recovery_enabled = enabled;
				changes.push("recovery_enabled");
			}
		}
		if let Some(fs_watcher_enabled) = self.input.fs_watcher_enabled {
			if config.services.fs_watcher_enabled != fs_watcher_enabled {
				config.services.fs_watcher_enabled = fs_watcher_enabled;
				changes.push("fs_watcher_enabled");
				requires_restart = true;
			}
		}

		if let Some(statistics_listener_enabled) = self.input.statistics_listener_enabled {
			if config.services.statistics_listener_enabled != statistics_listener_enabled {
				config.services.statistics_listener_enabled = statistics_listener_enabled;
				changes.push("statistics_listener_enabled");
				requires_restart = true;
			}
		}

		if let Some(auto_mount_removable) = self.input.auto_mount_removable {
			if config.services.auto_mount_removable != auto_mount_removable {
				config.services.auto_mount_removable = auto_mount_removable;
				changes.push("auto_mount_removable");
				context
					.volume_manager
					.set_auto_mount_removable(auto_mount_removable);
			}
		}

		if let Some(job_logging_enabled) = self.input.job_logging_enabled {
			if config.job_logging.enabled != job_logging_enabled {
				config.job_logging.enabled = job_logging_enabled;
				changes.push("job_logging_enabled");
				context.set_job_logging(config.job_logging.clone());
			}
		}

		if let Some(job_logging_include_debug) = self.input.job_logging_include_debug {
			if config.job_logging.include_debug != job_logging_include_debug {
				config.job_logging.include_debug = job_logging_include_debug;
				changes.push("job_logging_include_debug");
				context.set_job_logging(config.job_logging.clone());
			}
		}

		if let Some(auto_accept_vouched) = self.input.proxy_pairing_auto_accept_vouched {
			if config.proxy_pairing.auto_accept_vouched != auto_accept_vouched {
				config.proxy_pairing.auto_accept_vouched = auto_accept_vouched;
				changes.push("proxy_pairing_auto_accept_vouched");
			}
		}

		if let Some(auto_vouch_to_all) = self.input.proxy_pairing_auto_vouch_to_all {
			if config.proxy_pairing.auto_vouch_to_all != auto_vouch_to_all {
				config.proxy_pairing.auto_vouch_to_all = auto_vouch_to_all;
				changes.push("proxy_pairing_auto_vouch_to_all");
			}
		}

		if let Some(max_age) = self.input.proxy_pairing_vouch_signature_max_age {
			if config.proxy_pairing.vouch_signature_max_age != max_age {
				config.proxy_pairing.vouch_signature_max_age = max_age;
				changes.push("proxy_pairing_vouch_signature_max_age");
			}
		}

		if let Some(timeout) = self.input.proxy_pairing_vouch_response_timeout {
			if config.proxy_pairing.vouch_response_timeout != timeout {
				config.proxy_pairing.vouch_response_timeout = timeout;
				changes.push("proxy_pairing_vouch_response_timeout");
			}
		}

		if let Some(retry_limit) = self.input.proxy_pairing_vouch_queue_retry_limit {
			if config.proxy_pairing.vouch_queue_retry_limit != retry_limit {
				config.proxy_pairing.vouch_queue_retry_limit = retry_limit;
				changes.push("proxy_pairing_vouch_queue_retry_limit");
			}
		}

		for (value, field, name) in [
			(
				self.input.adapter_updates_check,
				&mut config.adapter_updates.check,
				"adapter_updates_check",
			),
			(
				self.input.adapter_updates_notify,
				&mut config.adapter_updates.notify,
				"adapter_updates_notify",
			),
			(
				self.input.adapter_updates_auto_install,
				&mut config.adapter_updates.auto_install,
				"adapter_updates_auto_install",
			),
			(
				self.input.notifications_enabled,
				&mut config.notifications.enabled,
				"notifications_enabled",
			),
			(
				self.input.notifications_sounds,
				&mut config.notifications.sounds,
				"notifications_sounds",
			),
			(
				self.input.notifications_while_focused,
				&mut config.notifications.while_focused,
				"notifications_while_focused",
			),
			(
				self.input.notifications_automatic_jobs,
				&mut config.notifications.automatic_jobs,
				"notifications_automatic_jobs",
			),
			(
				self.input.notifications_interface_sounds,
				&mut config.notifications.interface_sounds,
				"notifications_interface_sounds",
			),
		] {
			if let Some(value) = value {
				if *field != value {
					*field = value;
					changes.push(name);
				}
			}
		}

		if let Some(updates) = &self.input.notifications_categories {
			let before = config.notifications.categories;
			for update in updates {
				let alerts = config.notifications.categories.get_mut(update.category);
				alerts.notify = update.notify.unwrap_or(alerts.notify);
				alerts.sound = update.sound.unwrap_or(alerts.sound);
			}
			if config.notifications.categories != before {
				changes.push("notifications_categories");
			}
		}

		if let Some(enabled) = self.input.wingdrop_enabled {
			if config.wingdrop.enabled != enabled {
				config.wingdrop.enabled = enabled;
				changes.push("wingdrop_enabled");
			}
		}

		if let Some(review_senders) = self.input.wingdrop_review_senders {
			if config.wingdrop.review_senders != review_senders {
				config.wingdrop.review_senders = review_senders;
				changes.push("wingdrop_review_senders");
			}
		}

		if let Some(ref destination) = self.input.wingdrop_destination {
			let destination = destination.trim();
			let normalized =
				(!destination.is_empty()).then(|| std::path::PathBuf::from(destination));
			if config.wingdrop.destination != normalized {
				config.wingdrop.destination = normalized;
				changes.push("wingdrop_destination");
			}
		}

		if let Some(wingbot_enabled) = self.input.wingbot_enabled {
			if config.wingbot.enabled != wingbot_enabled {
				config.wingbot.enabled = wingbot_enabled;
				changes.push("wingbot_enabled");
			}
		}

		if let Some(ref wingbot_base_url) = self.input.wingbot_base_url {
			let normalized = wingbot_base_url.trim().trim_end_matches('/').to_string();
			if config.wingbot.base_url != normalized {
				config.wingbot.base_url = normalized;
				changes.push("wingbot_base_url");
			}
		}

		if let Some(ref wingbot_auth_token) = self.input.wingbot_auth_token {
			let normalized = if wingbot_auth_token.trim().is_empty() {
				None
			} else {
				Some(wingbot_auth_token.trim().to_string())
			};
			if config.wingbot.auth_token != normalized {
				config.wingbot.auth_token = normalized;
				changes.push("wingbot_auth_token");
			}
		}

		if let Some(ref wingbot_default_agent_id) = self.input.wingbot_default_agent_id {
			let normalized = wingbot_default_agent_id.trim().to_string();
			if config.wingbot.default_agent_id != normalized {
				config.wingbot.default_agent_id = normalized;
				changes.push("wingbot_default_agent_id");
			}
		}

		if let Some(ref wingbot_default_sender_name) = self.input.wingbot_default_sender_name {
			let normalized = wingbot_default_sender_name.trim().to_string();
			if config.wingbot.default_sender_name != normalized {
				config.wingbot.default_sender_name = normalized;
				changes.push("wingbot_default_sender_name");
			}
		}

		if !changes.is_empty() {
			config
				.save()
				.map_err(|e| ActionError::Internal(format!("Failed to save config: {}", e)))?;
		}
		Ok((config, changes, requires_restart))
	}
}

impl CoreAction for UpdateAppConfigAction {
	type Input = UpdateAppConfigInput;
	type Output = UpdateAppConfigOutput;

	fn from_input(input: Self::Input) -> Result<Self, String> {
		Ok(Self { input })
	}

	async fn validate(&self, _context: Arc<CoreContext>) -> Result<ValidationResult, ActionError> {
		if let Some(ref destination) = self.input.wingdrop_destination {
			let destination = destination.trim();
			if !destination.is_empty() && !std::path::Path::new(destination).is_absolute() {
				return Err(ActionError::Validation {
					field: "wingdrop_destination".to_string(),
					message: "The Wingdrop folder must be an absolute path".to_string(),
				});
			}
		}

		if let Some(peers) = &self.input.tailscale_peers {
			if peers.len() > 64
				|| peers.iter().any(|p| {
					!p.parse::<std::net::Ipv4Addr>().is_ok_and(|ip| {
						ip.octets()[0] == 100 && (64..128).contains(&ip.octets()[1])
					})
				}) {
				return Err(ActionError::Validation {
					field: "tailscale_peers".into(),
					message: "Specify up to 64 Tailscale IPv4 addresses in 100.64.0.0/10".into(),
				});
			}
		}
		// Validate log level
		if let Some(ref level) = self.input.log_level {
			let valid_levels = ["trace", "debug", "info", "warn", "error"];
			if !valid_levels.contains(&level.to_lowercase().as_str()) {
				return Err(ActionError::Validation {
					field: "log_level".to_string(),
					message: format!(
						"Invalid log level '{}'. Must be one of: {}",
						level,
						valid_levels.join(", ")
					),
				});
			}
		}

		// Validate theme
		if let Some(ref theme) = self.input.theme {
			if !is_theme_preference(&theme.to_lowercase()) {
				return Err(ActionError::Validation {
					field: "theme".to_string(),
					message: format!(
						"Invalid theme '{}'. Must be one of: {}",
						theme,
						BUILT_IN_THEMES.join(", ")
					),
				});
			}
		}

		// Validate language (basic ISO 639-1 check)
		if let Some(ref lang) = self.input.language {
			if lang.len() != 2 || !lang.chars().all(|c| c.is_ascii_lowercase()) {
				return Err(ActionError::Validation {
					field: "language".to_string(),
					message: "Language must be a 2-letter ISO 639-1 code (e.g., 'en', 'de')"
						.to_string(),
				});
			}
		}

		if let Some(max_age) = self.input.proxy_pairing_vouch_signature_max_age {
			if max_age == 0 {
				return Err(ActionError::Validation {
					field: "proxy_pairing_vouch_signature_max_age".to_string(),
					message: "Signature max age must be greater than 0".to_string(),
				});
			}
		}

		if let Some(timeout) = self.input.proxy_pairing_vouch_response_timeout {
			if timeout == 0 {
				return Err(ActionError::Validation {
					field: "proxy_pairing_vouch_response_timeout".to_string(),
					message: "Response timeout must be greater than 0".to_string(),
				});
			}
		}

		if let Some(retry_limit) = self.input.proxy_pairing_vouch_queue_retry_limit {
			if retry_limit == 0 {
				return Err(ActionError::Validation {
					field: "proxy_pairing_vouch_queue_retry_limit".to_string(),
					message: "Retry limit must be greater than 0".to_string(),
				});
			}
		}

		if let Some(ref base_url) = self.input.wingbot_base_url {
			// Check the value that is saved, after trailing slashes are trimmed.
			if base_url.trim().trim_end_matches('/').is_empty() {
				return Err(ActionError::Validation {
					field: "wingbot_base_url".to_string(),
					message: "Wingbot base URL cannot be empty".to_string(),
				});
			}
		}

		if let Some(ref agent_id) = self.input.wingbot_default_agent_id {
			if agent_id.trim().is_empty() {
				return Err(ActionError::Validation {
					field: "wingbot_default_agent_id".to_string(),
					message: "Default agent ID cannot be empty".to_string(),
				});
			}
		}

		if let Some(ref sender_name) = self.input.wingbot_default_sender_name {
			if sender_name.trim().is_empty() {
				return Err(ActionError::Validation {
					field: "wingbot_default_sender_name".to_string(),
					message: "Default sender name cannot be empty".to_string(),
				});
			}
		}

		Ok(ValidationResult::Success { metadata: None })
	}

	async fn execute(self, context: Arc<CoreContext>) -> Result<Self::Output, ActionError> {
		let writer = context.clone();
		let (config, changes, requires_restart) =
			tokio::task::spawn_blocking(move || self.persist(&writer))
				.await
				.map_err(|e| ActionError::Internal(e.to_string()))??;
		if changes.is_empty() {
			return Ok(UpdateAppConfigOutput {
				success: true,
				message: "No changes to apply".to_string(),
				requires_restart: false,
			});
		}

		if let Some(networking) = context.get_networking().await {
			let registry = networking.protocol_registry();
			let guard = registry.read().await;
			if let Some(handler) = guard.get_handler("pairing") {
				if let Some(pairing) = handler
					.as_any()
					.downcast_ref::<crate::service::network::protocol::PairingProtocolHandler>(
				) {
					pairing.set_proxy_config(config.proxy_pairing.clone()).await;
				}
			}
		}

		if changes
			.iter()
			.any(|field| matches!(*field, "wingdrop_enabled" | "wingdrop_destination"))
		{
			// Paired devices show whether this one can receive.
			crate::service::wingdrop::check_destination(&context).await;
		}

		// Emit config change events for each changed field
		for field in &changes {
			context
				.events
				.emit(crate::infra::event::Event::ConfigChanged {
					field: field.to_string(),
				});
		}

		info!(
			changes = ?changes,
			requires_restart = requires_restart,
			"App configuration updated"
		);

		Ok(UpdateAppConfigOutput {
			success: true,
			message: format!("Updated: {}", changes.join(", ")),
			requires_restart,
		})
	}

	fn action_kind(&self) -> &'static str {
		"config.app.update"
	}
}

crate::register_core_action!(UpdateAppConfigAction, "config.app.update");
