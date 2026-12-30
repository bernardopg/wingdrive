//! `config.app.update` validation, normalization, persistence and change reporting.

mod helpers;

use helpers::*;
use serde_json::json;
use wing_core::{
	config::AppConfig,
	infra::action::{error::ActionError, CoreAction},
	ops::config::{
		app::{UpdateAppConfigAction, UpdateAppConfigInput, UpdateAppConfigOutput},
		themes::{DeleteThemeAction, SaveThemeAction, SaveThemeInput},
	},
};

fn action(input: serde_json::Value) -> UpdateAppConfigAction {
	let input: UpdateAppConfigInput = serde_json::from_value(input).unwrap();
	UpdateAppConfigAction::from_input(input).unwrap()
}

async fn update(harness: &IndexingHarness, input: serde_json::Value) -> UpdateAppConfigOutput {
	let action = action(input);
	action.validate(harness.core.context.clone()).await.unwrap();
	action.execute(harness.core.context.clone()).await.unwrap()
}

async fn rejected_field(harness: &IndexingHarness, input: serde_json::Value) -> String {
	match action(input.clone())
		.validate(harness.core.context.clone())
		.await
	{
		Err(ActionError::Validation { field, .. }) => field,
		other => panic!("{input} was not rejected: {other:?}"),
	}
}

fn saved(harness: &IndexingHarness) -> AppConfig {
	AppConfig::load_from(&harness.core.context.data_dir).unwrap()
}

#[tokio::test]
async fn validation_rejects_each_invalid_field() {
	let harness = IndexingHarnessBuilder::new("app_config_validation")
		.build()
		.await
		.unwrap();
	for (input, field) in [
		(
			json!({"wingdrop_destination": "relative/dir"}),
			"wingdrop_destination",
		),
		(json!({"log_level": "verbose"}), "log_level"),
		(json!({"theme": "neon"}), "theme"),
		(json!({"theme": "custom:not-an-id"}), "theme"),
		(json!({"language": "pt-BR"}), "language"),
		(json!({"language": "PT"}), "language"),
		(
			json!({"proxy_pairing_vouch_signature_max_age": 0}),
			"proxy_pairing_vouch_signature_max_age",
		),
		(
			json!({"proxy_pairing_vouch_response_timeout": 0}),
			"proxy_pairing_vouch_response_timeout",
		),
		(
			json!({"proxy_pairing_vouch_queue_retry_limit": 0}),
			"proxy_pairing_vouch_queue_retry_limit",
		),
		(json!({"wingbot_base_url": "  "}), "wingbot_base_url"),
		// Trailing slashes are trimmed before saving, so "/" would store an empty URL.
		(json!({"wingbot_base_url": "/"}), "wingbot_base_url"),
		(
			json!({"wingbot_default_agent_id": " "}),
			"wingbot_default_agent_id",
		),
		(
			json!({"wingbot_default_sender_name": ""}),
			"wingbot_default_sender_name",
		),
	] {
		assert_eq!(rejected_field(&harness, input).await, field);
	}
	harness.shutdown().await.unwrap();
}

#[tokio::test]
async fn updates_are_normalized_saved_and_reported() {
	let harness = IndexingHarnessBuilder::new("app_config_update")
		.build()
		.await
		.unwrap();

	let output = update(
		&harness,
		json!({
			"log_level": "error",
			"theme": "Dark",
			"language": "pt",
			"wingdrop_destination": "  ",
			"wingbot_base_url": " http://127.0.0.1:19898/ ",
			"wingbot_auth_token": "  ",
			"wingbot_default_agent_id": " main ",
			"fs_watcher_enabled": false,
		}),
	)
	.await;
	assert!(output.success);
	assert!(output.requires_restart);
	assert!(output.message.contains("log_level"), "{}", output.message);

	let config = saved(&harness);
	assert_eq!(config.log_level, "error");
	assert_eq!(config.preferences.theme, "dark");
	assert_eq!(config.preferences.language, "pt");
	assert_eq!(config.wingdrop.destination, None);
	assert_eq!(config.wingbot.base_url, "http://127.0.0.1:19898");
	assert_eq!(config.wingbot.auth_token, None);
	assert_eq!(config.wingbot.default_agent_id, "main");
	assert!(!config.services.fs_watcher_enabled);

	let output = update(&harness, json!({"theme": "dark", "language": "pt"})).await;
	assert_eq!(output.message, "No changes to apply");
	assert!(!output.requires_restart);

	harness.shutdown().await.unwrap();
}

/// Values are stored lowercase, so the same value in another case is no change
/// and must not ask for a restart.
#[tokio::test]
async fn same_value_in_another_case_is_not_a_change() {
	let harness = IndexingHarnessBuilder::new("app_config_case")
		.build()
		.await
		.unwrap();
	update(&harness, json!({"log_level": "warn", "theme": "nord"})).await;

	let output = update(&harness, json!({"log_level": "WARN", "theme": "Nord"})).await;

	assert_eq!(output.message, "No changes to apply");
	assert!(!output.requires_restart);
	assert_eq!(saved(&harness).log_level, "warn");
	harness.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_settings_pages_keep_independent_changes_after_shutdown() {
	let harness = IndexingHarnessBuilder::new("settings_concurrency")
		.build()
		.await
		.unwrap();
	let dir = harness.core.context.data_dir.clone();
	let patches = [
		json!({"language":"pt","theme":"nord"}),
		json!({"adapter_updates_check":false,"adapter_updates_notify":false,"adapter_updates_auto_install":true}),
		json!({"wingdrop_enabled":true,"wingdrop_review_senders":true,"wingdrop_destination":dir}),
		json!({"job_logging_enabled":false,"job_logging_include_debug":true,"wingbot_enabled":true}),
		json!({"fs_watcher_enabled":false,"networking_enabled":false,"volume_monitoring_enabled":false,
			"statistics_listener_enabled":false,"recovery_enabled":false,"auto_mount_removable":true,
			"proxy_pairing_auto_accept_vouched":true,"proxy_pairing_auto_vouch_to_all":true,
			"tailscale_peers":["100.70.0.1"]}),
	];
	let start = std::sync::Arc::new(tokio::sync::Barrier::new(patches.len()));
	let mut tasks = tokio::task::JoinSet::new();
	for patch in patches {
		let start = start.clone();
		let context = harness.core.context.clone();
		tasks.spawn(async move {
			let write = action(patch);
			write.validate(context.clone()).await.unwrap();
			start.wait().await;
			assert!(write.execute(context).await.unwrap().success);
		});
	}
	while let Some(result) = tasks.join_next().await {
		result.unwrap();
	}
	// The next job already obeys, without a restart.
	let logging = harness.core.context.job_logging();
	assert!(!logging.enabled && logging.include_debug);
	harness.core.shutdown().await.unwrap();
	let config = AppConfig::load_from(&dir).unwrap();
	assert_eq!(config.preferences.theme, "nord");
	assert_eq!(config.preferences.language, "pt");
	assert!(
		!config.adapter_updates.check
			&& !config.adapter_updates.notify
			&& config.adapter_updates.auto_install
	);
	assert!(config.wingdrop.enabled && config.wingdrop.review_senders);
	assert_eq!(config.wingdrop.destination, Some(dir));
	assert!(config.job_logging.include_debug && config.wingbot.enabled);
	assert!(!config.job_logging.enabled);
	assert!(!config.services.fs_watcher_enabled && !config.services.networking_enabled);
	assert!(
		!config.services.volume_monitoring_enabled && !config.services.statistics_listener_enabled
	);
	assert!(!config.services.recovery_enabled && config.services.auto_mount_removable);
	assert!(config.proxy_pairing.auto_accept_vouched && config.proxy_pairing.auto_vouch_to_all);
	assert_eq!(config.services.tailscale_peers, ["100.70.0.1"]);
}

/// Each kind of task keeps its own switches, and a patch for one leaves the rest alone.
#[tokio::test]
async fn notification_settings_change_one_category_at_a_time() {
	let harness = IndexingHarnessBuilder::new("app_config_notifications")
		.build()
		.await
		.unwrap();
	let defaults = saved(&harness).notifications;
	assert!(defaults.enabled && defaults.sounds && defaults.interface_sounds);
	assert!(!defaults.while_focused && !defaults.automatic_jobs);

	let output = update(
		&harness,
		json!({
			"notifications_sounds": false,
			"notifications_automatic_jobs": true,
			"notifications_categories": [
				{"category": "indexing", "sound": false},
				{"category": "wingdrop", "notify": false}
			],
		}),
	)
	.await;
	assert!(output.success && !output.requires_restart);
	assert!(output.message.contains("notifications_categories"));

	let changed = saved(&harness).notifications;
	assert!(changed.enabled && !changed.sounds && changed.automatic_jobs);
	assert!(changed.categories.indexing.notify && !changed.categories.indexing.sound);
	assert!(!changed.categories.wingdrop.notify && changed.categories.wingdrop.sound);
	assert_eq!(changed.categories.transfers, defaults.categories.transfers);

	let output = update(
		&harness,
		json!({"notifications_categories": [{"category": "indexing", "sound": false}]}),
	)
	.await;
	assert_eq!(output.message, "No changes to apply");
	harness.shutdown().await.unwrap();
}

/// A config written by an older version, or with only some categories, still loads.
#[test]
fn a_config_without_notifications_gets_the_defaults() {
	use wing_core::config::NotificationsConfig;

	let partial: NotificationsConfig = serde_json::from_value(
		json!({"sounds": false, "categories": {"copy": {}, "cloud": {"notify": false}}}),
	)
	.unwrap();
	assert!(partial.enabled && !partial.sounds);
	assert!(!partial.categories.cloud.notify && partial.categories.cloud.sound);
	assert!(partial.categories.transfers.notify);
}

async fn save_theme(
	harness: &IndexingHarness,
	input: serde_json::Value,
) -> Result<wing_core::config::CustomTheme, ActionError> {
	let input: SaveThemeInput = serde_json::from_value(input).unwrap();
	let action = SaveThemeAction::from_input(input).unwrap();
	action.validate(harness.core.context.clone()).await?;
	let output = action.execute(harness.core.context.clone()).await?;
	Ok(output.theme)
}

#[tokio::test]
async fn a_custom_theme_is_created_changed_and_deleted() {
	let harness = IndexingHarnessBuilder::new("custom_theme")
		.build()
		.await
		.unwrap();
	let mut events = harness.core.events.subscribe();

	let colors = json!({"accent": "#FF8800", "icon-folder": "original"});
	let theme = save_theme(
		&harness,
		json!({"name": "Dusk", "base": "light", "colors": colors, "activate": true}),
	)
	.await
	.unwrap();
	assert_eq!(saved(&harness).preferences.theme, theme.preference());
	assert_eq!(
		saved(&harness).preferences.custom_themes,
		std::slice::from_ref(&theme),
		"it survives a restart, because it is read from the file"
	);

	let mut fields = Vec::new();
	while fields.len() < 2 {
		let event = tokio::time::timeout(std::time::Duration::from_secs(5), events.recv())
			.await
			.expect("both changes reach the clients")
			.unwrap();
		if let wing_core::infra::event::Event::ConfigChanged { field } = event {
			fields.push(field);
		}
	}
	assert_eq!(fields, ["custom_themes", "theme"]);

	// A change replaces the colors and keeps the theme active.
	let changed = save_theme(
		&harness,
		json!({"id": theme.id, "name": "Dawn", "base": "light", "colors": {}}),
	)
	.await
	.unwrap();
	assert_eq!(changed.id, theme.id);
	assert_eq!(saved(&harness).preferences.custom_themes, [changed]);
	assert_eq!(saved(&harness).preferences.theme, theme.preference());

	for (input, field) in [
		(json!({"name": "", "base": "dark", "colors": {}}), "name"),
		(
			json!({"name": "A", "base": "dark", "colors": {"accent": "red"}}),
			"accent",
		),
		(
			json!({"id": uuid::Uuid::new_v4(), "name": "A", "base": "dark", "colors": {}}),
			"id",
		),
	] {
		match save_theme(&harness, input).await {
			Err(ActionError::Validation { field: named, .. }) => assert_eq!(named, field),
			other => panic!("{field} was not refused: {other:?}"),
		}
	}

	// A theme from another device keeps its id, so a second copy of it changes the first.
	for name in ["Harbor", "Harbor at night"] {
		let input = json!({"id": uuid::Uuid::from_u128(7), "name": name, "base": "dark", "colors": {}, "received": true});
		assert_eq!(save_theme(&harness, input).await.unwrap().name, name);
	}
	assert_eq!(saved(&harness).preferences.custom_themes.len(), 2);

	// The active theme falls back to its base, and a deleted theme cannot be chosen.
	let delete = || {
		DeleteThemeAction::from_input(serde_json::from_value(json!({"id": theme.id})).unwrap())
			.unwrap()
			.execute(harness.core.context.clone())
	};
	assert_eq!(delete().await.unwrap().active_theme, "light");
	assert_eq!(delete().await.unwrap().active_theme, "light");
	assert_eq!(saved(&harness).preferences.custom_themes.len(), 1);
	let choose = action(json!({"theme": theme.preference()}))
		.execute(harness.core.context.clone())
		.await;
	assert!(matches!(choose, Err(ActionError::Validation { field, .. }) if field == "theme"));

	harness.shutdown().await.unwrap();
}
