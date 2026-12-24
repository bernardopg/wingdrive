//! `wing settings`: the daemon's app settings, the ones the desktop shows under Settings.
//!
//! `wing config` holds the CLI's own settings in `cli.json`; this command reads and writes
//! the daemon's `wingdrive.json` through the daemon, so the running services pick up the
//! change.

use anyhow::{bail, Result};
use clap::{Args, Subcommand};

use crate::context::Context;
use crate::util::prelude::*;

use wing_core::config::NotificationCategory;
use wing_core::ops::config::app::{
	get::AppConfigOutput, update::NotificationCategoryUpdate, GetAppConfigQueryInput,
	UpdateAppConfigInput, UpdateAppConfigOutput,
};

#[derive(Subcommand, Debug)]
pub enum SettingsCmd {
	/// Show the daemon's settings
	Show,
	/// Change settings; only the flags you pass change
	Set(SettingsSetArgs),
}

#[derive(Args, Debug, Default)]
pub struct SettingsSetArgs {
	/// Theme: system, light or dark
	#[arg(long, value_parser = ["system", "light", "dark"])]
	pub theme: Option<String>,
	/// Interface language as a two-letter code, such as en or pt
	#[arg(long)]
	pub language: Option<String>,
	/// Log level, such as info or debug
	#[arg(long)]
	pub log_level: Option<String>,
	/// Send anonymous usage data
	#[arg(long)]
	pub telemetry: Option<bool>,
	/// Run networking (pairing, sync, Wingdrop)
	#[arg(long)]
	pub networking: Option<bool>,
	/// Restrict discovery and routing after restart
	#[arg(long, value_parser = ["auto", "tailscale", "local-only", "relay-only"])]
	pub network_transport: Option<String>,
	/// Comma-separated Tailscale IPv4 peers, or an empty string to clear
	#[arg(long)]
	pub tailscale_peers: Option<String>,
	/// Watch for volumes being connected and removed
	#[arg(long)]
	pub volume_monitoring: Option<bool>,
	/// Watch locations for file changes
	#[arg(long)]
	pub fs_watcher: Option<bool>,
	/// Recover missed changes in local locations automatically
	#[arg(long)]
	pub recovery: Option<bool>,
	/// Keep library statistics up to date
	#[arg(long)]
	pub statistics_listener: Option<bool>,
	/// Mount USB drives and SD cards as soon as they are plugged in (Linux)
	#[arg(long)]
	pub auto_mount: Option<bool>,
	/// Write a log file for each job
	#[arg(long)]
	pub job_logging: Option<bool>,
	/// Include debug lines in job logs
	#[arg(long)]
	pub job_logging_debug: Option<bool>,
	/// Accept devices your paired devices vouch for
	#[arg(long)]
	pub auto_accept_vouched: Option<bool>,
	/// Vouch for new devices to all paired devices
	#[arg(long)]
	pub auto_vouch_to_all: Option<bool>,
	/// Seconds a vouch signature stays valid
	#[arg(long)]
	pub vouch_signature_max_age: Option<u64>,
	/// Seconds to wait for an answer to a vouch
	#[arg(long)]
	pub vouch_response_timeout: Option<u64>,
	/// Retries for queued vouches
	#[arg(long)]
	pub vouch_queue_retry_limit: Option<u32>,
	/// Check the adapter store for updates of installed adapters
	#[arg(long)]
	pub adapter_update_check: Option<bool>,
	/// Announce each new adapter version once, as a desktop notification
	#[arg(long)]
	pub adapter_update_notify: Option<bool>,
	/// Install adapter updates that ask for no new permissions by themselves
	#[arg(long)]
	pub adapter_auto_update: Option<bool>,
	/// Show system notifications in the desktop and mobile apps
	#[arg(long)]
	pub notifications: Option<bool>,
	/// Play sounds in the apps
	#[arg(long)]
	pub notification_sounds: Option<bool>,
	/// Notify while the app is in front too
	#[arg(long)]
	pub notify_while_focused: Option<bool>,
	/// Announce work WingDrive starts by itself, such as rescans
	#[arg(long)]
	pub notify_automatic_jobs: Option<bool>,
	/// Play the pairing and 3D viewer sounds
	#[arg(long)]
	pub interface_sounds: Option<bool>,
	/// Notifications of one kind of task, such as indexing=false; repeat for more
	#[arg(long, value_name = "CATEGORY=BOOL", value_parser = parse_category)]
	pub notify_category: Vec<(NotificationCategory, bool)>,
	/// Sound of one kind of task, such as transfers=false; repeat for more
	#[arg(long, value_name = "CATEGORY=BOOL", value_parser = parse_category)]
	pub sound_category: Vec<(NotificationCategory, bool)>,
	/// Let paired devices offer files with Wingdrop
	#[arg(long)]
	pub wingdrop: Option<bool>,
	/// Set to false to hide the note that every device asks again since the
	/// setting that accepted all of them was removed
	#[arg(long)]
	pub wingdrop_review_senders: Option<bool>,
	/// Folder that receives Wingdrop files
	#[arg(long)]
	pub wingdrop_destination: Option<String>,
	/// Turn Wingbot on or off
	#[arg(long)]
	pub wingbot: Option<bool>,
	/// Wingbot server URL
	#[arg(long)]
	pub wingbot_url: Option<String>,
	/// Wingbot agent that answers by default
	#[arg(long)]
	pub wingbot_agent: Option<String>,
	/// Sender name Wingbot shows for you
	#[arg(long)]
	pub wingbot_sender_name: Option<String>,
}

/// Reads `indexing=false`.
fn parse_category(value: &str) -> Result<(NotificationCategory, bool), String> {
	let (name, on) = value
		.split_once('=')
		.ok_or("write it as CATEGORY=true or CATEGORY=false")?;
	let category = serde_json::from_value(serde_json::json!(name)).map_err(|e| e.to_string())?;
	let on = on
		.parse()
		.map_err(|_| "write true or false after the =".to_string())?;
	Ok((category, on))
}

impl SettingsSetArgs {
	fn category_updates(&self) -> Option<Vec<NotificationCategoryUpdate>> {
		let notify = self
			.notify_category
			.iter()
			.map(|(category, on)| (*category, Some(*on), None));
		let sound = self
			.sound_category
			.iter()
			.map(|(category, on)| (*category, None, Some(*on)));
		let updates: Vec<_> = notify
			.chain(sound)
			.map(|(category, notify, sound)| NotificationCategoryUpdate {
				category,
				notify,
				sound,
			})
			.collect();
		(!updates.is_empty()).then_some(updates)
	}

	pub fn to_input(&self) -> Result<UpdateAppConfigInput> {
		let input = UpdateAppConfigInput {
			telemetry_enabled: self.telemetry,
			log_level: self.log_level.clone(),
			theme: self.theme.clone(),
			language: self.language.clone(),
			networking_enabled: self.networking,
			network_transport: self
				.network_transport
				.as_ref()
				.map(|s| serde_json::from_value(serde_json::json!(s)))
				.transpose()?,
			tailscale_peers: self.tailscale_peers.as_ref().map(|s| {
				s.split(',')
					.map(str::trim)
					.filter(|s| !s.is_empty())
					.map(String::from)
					.collect()
			}),
			volume_monitoring_enabled: self.volume_monitoring,
			fs_watcher_enabled: self.fs_watcher,
			recovery_enabled: self.recovery,
			statistics_listener_enabled: self.statistics_listener,
			auto_mount_removable: self.auto_mount,
			job_logging_enabled: self.job_logging,
			job_logging_include_debug: self.job_logging_debug,
			proxy_pairing_auto_accept_vouched: self.auto_accept_vouched,
			proxy_pairing_auto_vouch_to_all: self.auto_vouch_to_all,
			proxy_pairing_vouch_signature_max_age: self.vouch_signature_max_age,
			proxy_pairing_vouch_response_timeout: self.vouch_response_timeout,
			proxy_pairing_vouch_queue_retry_limit: self.vouch_queue_retry_limit,
			wingdrop_enabled: self.wingdrop,
			wingdrop_review_senders: self.wingdrop_review_senders,
			wingdrop_destination: self.wingdrop_destination.clone(),
			wingbot_enabled: self.wingbot,
			wingbot_base_url: self.wingbot_url.clone(),
			// The token stays out of the command line, where shell history would keep it.
			wingbot_auth_token: None,
			wingbot_default_agent_id: self.wingbot_agent.clone(),
			wingbot_default_sender_name: self.wingbot_sender_name.clone(),
			adapter_updates_check: self.adapter_update_check,
			adapter_updates_notify: self.adapter_update_notify,
			adapter_updates_auto_install: self.adapter_auto_update,
			notifications_enabled: self.notifications,
			notifications_sounds: self.notification_sounds,
			notifications_while_focused: self.notify_while_focused,
			notifications_automatic_jobs: self.notify_automatic_jobs,
			notifications_interface_sounds: self.interface_sounds,
			notifications_categories: self.category_updates(),
		};
		let json = serde_json::to_value(&input)?;
		if json
			.as_object()
			.is_some_and(|o| o.values().all(|v| v.is_null()))
		{
			bail!("Pass at least one setting to change. See `wing settings set --help`.");
		}
		Ok(input)
	}
}

pub async fn run(ctx: &Context, cmd: SettingsCmd) -> Result<()> {
	match cmd {
		SettingsCmd::Show => {
			let mut out: AppConfigOutput = execute_core_query!(ctx, GetAppConfigQueryInput);
			if out.wingbot.auth_token.is_some() {
				out.wingbot.auth_token = Some("(set)".into());
			}
			print_output!(ctx, &out, print_settings);
		}
		SettingsCmd::Set(args) => {
			let out: UpdateAppConfigOutput = execute_core_action!(ctx, args.to_input()?);
			print_output!(ctx, &out, |o: &UpdateAppConfigOutput| {
				println!("{}", o.message);
				if o.requires_restart {
					println!("Restart the daemon to apply it: wing restart");
				}
			});
		}
	}
	Ok(())
}

/// Shown until the user confirms it, wherever the CLI lists Wingdrop permissions.
pub const REVIEW_SENDERS_NOTE: &str = "Note: the setting that accepted Wingdrops of every paired device was removed, so each device asks again. \
	Choose devices with `wing network wingdrop trust <device-id>`; hide this note with `wing settings set --wingdrop-review-senders false`.";

fn print_settings(o: &AppConfigOutput) {
	println!("data dir: {}", o.data_dir.display());
	println!("theme: {}", o.preferences.theme);
	println!("language: {}", o.preferences.language);
	println!("log-level: {}", o.log_level);
	println!("telemetry: {}", o.telemetry_enabled);
	println!("networking: {}", o.services.networking_enabled);
	println!("network_transport: {:?}", o.services.network_transport);
	println!("tailscale_peers: {}", o.services.tailscale_peers.join(", "));
	println!(
		"volume-monitoring: {}",
		o.services.volume_monitoring_enabled
	);
	println!("fs-watcher: {}", o.services.fs_watcher_enabled);
	println!("recovery: {}", o.services.recovery_enabled);
	println!(
		"statistics-listener: {}",
		o.services.statistics_listener_enabled
	);
	println!("auto-mount: {}", o.services.auto_mount_removable);
	println!("job-logging: {}", o.job_logging.enabled);
	println!("job-logging-debug: {}", o.job_logging.include_debug);
	println!(
		"auto-accept-vouched: {}",
		o.proxy_pairing.auto_accept_vouched
	);
	println!("auto-vouch-to-all: {}", o.proxy_pairing.auto_vouch_to_all);
	println!(
		"vouch-signature-max-age: {}",
		o.proxy_pairing.vouch_signature_max_age
	);
	println!(
		"vouch-response-timeout: {}",
		o.proxy_pairing.vouch_response_timeout
	);
	println!(
		"vouch-queue-retry-limit: {}",
		o.proxy_pairing.vouch_queue_retry_limit
	);
	println!("wingdrop: {}", o.wingdrop.enabled);
	println!(
		"wingdrop-destination: {}",
		o.wingdrop.effective_destination.display()
	);
	if o.wingdrop.review_senders {
		println!("{REVIEW_SENDERS_NOTE}");
	}
	println!("adapter-update-check: {}", o.adapter_updates.check);
	println!("adapter-update-notify: {}", o.adapter_updates.notify);
	println!("adapter-auto-update: {}", o.adapter_updates.auto_install);
	let alerts = &o.notifications;
	println!("notifications: {}", alerts.enabled);
	println!("notification-sounds: {}", alerts.sounds);
	println!("notify-while-focused: {}", alerts.while_focused);
	println!("notify-automatic-jobs: {}", alerts.automatic_jobs);
	println!("interface-sounds: {}", alerts.interface_sounds);
	if let Ok(serde_json::Value::Object(categories)) = serde_json::to_value(alerts.categories) {
		for (name, value) in categories {
			println!(
				"notify {name}: {}, sound: {}",
				value["notify"], value["sound"]
			);
		}
	}
	println!("wingbot: {}", o.wingbot.enabled);
	println!("wingbot-url: {}", o.wingbot.base_url);
	println!("wingbot-agent: {}", o.wingbot.default_agent_id);
	println!("wingbot-sender-name: {}", o.wingbot.default_sender_name);
}

#[cfg(test)]
mod tests {
	use super::*;
	use clap::Parser;

	#[derive(Parser)]
	struct Cli {
		#[command(flatten)]
		args: SettingsSetArgs,
	}

	fn parse(args: &[&str]) -> Result<SettingsSetArgs, clap::Error> {
		let mut argv = vec!["set"];
		argv.extend_from_slice(args);
		Cli::try_parse_from(argv).map(|c| c.args)
	}

	#[test]
	fn set_sends_only_the_flags_given() {
		let input = parse(&["--theme", "dark", "--networking", "false"])
			.unwrap()
			.to_input()
			.unwrap();
		assert_eq!(input.theme.as_deref(), Some("dark"));
		assert_eq!(input.networking_enabled, Some(false));
		assert!(input.language.is_none() && input.wingbot_auth_token.is_none());
	}

	#[test]
	fn transport_flags_match_the_config_and_clear_the_peer_list() {
		for value in ["auto", "tailscale", "local-only", "relay-only"] {
			let input = parse(&["--network-transport", value])
				.unwrap()
				.to_input()
				.unwrap();
			assert_eq!(
				serde_json::to_value(input.network_transport).unwrap(),
				value
			);
			assert!(input.tailscale_peers.is_none());
		}
		assert!(parse(&["--network-transport", "public"]).is_err());
		let peers = |value: &str| {
			parse(&["--tailscale-peers", value])
				.unwrap()
				.to_input()
				.unwrap()
				.tailscale_peers
				.unwrap()
		};
		assert_eq!(
			peers("100.64.0.1, 100.64.0.2"),
			["100.64.0.1", "100.64.0.2"]
		);
		assert!(peers("").is_empty());
	}

	#[test]
	fn set_rejects_nothing_and_unknown_values() {
		assert!(parse(&[]).unwrap().to_input().is_err());
		assert!(parse(&["--theme", "blue"]).is_err());
		assert!(parse(&["--wingdrop", "maybe"]).is_err());
	}

	#[test]
	fn adapter_update_flags_map_to_the_config() {
		let input = parse(&[
			"--adapter-auto-update",
			"true",
			"--adapter-update-notify",
			"false",
		])
		.unwrap()
		.to_input()
		.unwrap();
		assert_eq!(input.adapter_updates_auto_install, Some(true));
		assert_eq!(input.adapter_updates_notify, Some(false));
		assert_eq!(input.adapter_updates_check, None);
	}

	#[test]
	fn category_flags_change_one_switch_each() {
		let input = parse(&[
			"--notification-sounds",
			"false",
			"--notify-category",
			"indexing=false",
			"--sound-category",
			"transfers=true",
		])
		.unwrap()
		.to_input()
		.unwrap();
		assert_eq!(input.notifications_sounds, Some(false));
		assert_eq!(
			serde_json::to_value(input.notifications_categories).unwrap(),
			serde_json::json!([
				{"category": "indexing", "notify": false},
				{"category": "transfers", "sound": true}
			])
		);
		assert!(parse(&["--notify-category", "naps=true"]).is_err());
		assert!(parse(&["--notify-category", "indexing"]).is_err());
	}
}
