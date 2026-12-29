#![allow(warnings)]
use anyhow::Result;
use clap::{Parser, Subcommand};
use comfy_table::{presets::UTF8_BORDERS_ONLY, Attribute, Cell, Table};
use std::path::Path;
use wing_core::client::CoreClient;
use wing_core::infra::daemon::address::{client_address, instance_data_dir};
use wing_core::infra::daemon::types::{DaemonRequest, DaemonResponse};

// First, so that its macros reach everything below.
#[macro_use]
mod stdio;

fn format_bytes(bytes: u64) -> String {
	const UNITS: &[&str] = &["B", "KB", "MB", "GB", "TB"];
	let mut size = bytes as f64;
	let mut unit_index = 0;

	while size >= 1024.0 && unit_index < UNITS.len() - 1 {
		size /= 1024.0;
		unit_index += 1;
	}

	if unit_index == 0 {
		format!("{} {}", bytes, UNITS[unit_index])
	} else {
		format!("{:.1} {}", size, UNITS[unit_index])
	}
}

/// Validate instance name to prevent path traversal attacks
fn validate_instance_name(instance: &str) -> Result<(), String> {
	if instance.is_empty() {
		return Err("Instance name cannot be empty".to_string());
	}
	if instance.len() > 64 {
		return Err("Instance name too long (max 64 characters)".to_string());
	}
	if !instance
		.chars()
		.all(|c| c.is_alphanumeric() || c == '-' || c == '_')
	{
		return Err("Instance name contains invalid characters. Only alphanumeric, dash, and underscore allowed".to_string());
	}
	Ok(())
}

mod config;
mod context;
mod domains;
mod ui;
mod util;

#[cfg(test)]
mod tests;

use crate::context::{Context, OutputFormat};
use crate::domains::{
	adapter::{self, AdapterCmd},
	adapters::{self, AdaptersCmd},
	archive::{self, ArchiveCmd},
	cloud, config as config_cmd,
	daemon::{self, DaemonCmd},
	devices::{self, DevicesCmd},
	events::{self, EventsCmd},
	file::{self, FileCmd},
	index::{self, IndexCmd},
	integrations::{self, IntegrationsCmd},
	job::{self, JobCmd},
	library::{self, LibraryCmd},
	location::{self, LocationCmd},
	logs::{self, LogsCmd},
	media::{self, MediaCmd},
	network::{self, NetworkCmd},
	redundancy::{self, RedundancyCmd},
	search::{self, SearchCmd},
	settings::{self, SettingsCmd},
	sources::{self, SourcesCmd},
	sync::{self, SyncCmd},
	tag::{self, TagCmd},
	trash::{self, TrashCmd},
	update,
	volume::{self, VolumeCmd},
	wings::{self, WingsCmd},
};
use crate::util::error::CliError;

use config_cmd::ConfigCmd;

// OutputFormat is defined in context.rs and shared across domains

/// Removes only the files and directories WingDrive itself writes.
/// Anything else in the data directory (a backup, for example) stays, and so does
/// a library that another WingDrive has open.
async fn reset_wingdrive_data(data_dir: &Path) -> Result<()> {
	let mut removed_items = Vec::new();
	let mut errors = Vec::new();

	let owned_items = [
		"wingdrive.json", // Main app config
		"device.json",    // Device config
		"libraries",      // All libraries
		"logs",           // Application logs
		"job_logs",       // Job logs
	];

	for item in &owned_items {
		let path = data_dir.join(item);
		if path.exists() {
			let result = if *item == "libraries" {
				let left = wing_core::library::reset::delete_libraries(&path).await;
				if !left.in_use.is_empty() {
					println!(
						"   Kept, because another WingDrive has them open: {}",
						left.in_use.join(", ")
					);
				}
				for (path, error) in &left.failed {
					errors.push(format!("Failed to remove {}: {}", path.display(), error));
					println!("    Failed to remove {}: {}", path.display(), error);
				}
				if !left.is_empty() {
					continue;
				}
				Ok(())
			} else if path.is_dir() {
				std::fs::remove_dir_all(&path)
			} else {
				std::fs::remove_file(&path)
			};

			match result {
				Ok(()) => {
					removed_items.push(item.to_string());
					println!("   Removed: {}", item);
				}
				Err(e) => {
					errors.push(format!("Failed to remove {}: {}", item, e));
					println!("    Failed to remove {}: {}", item, e);
				}
			}
		} else {
			println!("    Not found: {}", item);
		}
	}

	if !removed_items.is_empty() {
		println!(
			"Reset complete. Removed {} items: {}",
			removed_items.len(),
			removed_items.join(", ")
		);
	} else {
		println!(" No WingDrive data found to reset.");
	}

	if !errors.is_empty() {
		println!(" {} errors occurred during reset:", errors.len());
		for error in &errors {
			println!("   • {}", error);
		}
		// Don't fail the entire operation for partial cleanup failures
	}

	Ok(())
}

#[derive(Parser, Debug)]
#[command(name = "wing", version, about = "WingDrive CLI (daemon client)")]
struct Cli {
	/// Path to wingdrive data directory
	#[arg(long)]
	data_dir: Option<std::path::PathBuf>,

	/// Daemon instance name
	#[arg(long)]
	instance: Option<String>,

	/// Output format
	#[arg(long, value_enum, default_value = "human")]
	format: OutputFormat,

	#[command(subcommand)]
	command: Commands,
}

#[derive(Subcommand, Debug)]
enum Commands {
	/// Start the WingDrive daemon
	Start {
		/// Run daemon in foreground (show logs)
		#[arg(long)]
		foreground: bool,
	},
	/// Stop the WingDrive daemon
	Stop {
		/// Reset all data (requires confirmation)
		#[arg(long)]
		reset: bool,
	},
	/// Restart the WingDrive daemon
	Restart {
		/// Run daemon in foreground after restart (show logs)
		#[arg(long)]
		foreground: bool,
		/// Reset all data before restart (requires confirmation)
		#[arg(long)]
		reset: bool,
	},
	/// Core info
	Status,
	/// Configuration management
	#[command(subcommand)]
	Config(ConfigCmd),
	/// Daemon management (auto-start, etc)
	#[command(subcommand)]
	Daemon(DaemonCmd),
	/// Device operations (library database)
	#[command(subcommand)]
	Devices(DevicesCmd),
	/// Monitor event bus in real-time
	#[command(subcommand)]
	Events(EventsCmd),
	/// Libraries operations
	#[command(subcommand)]
	Library(LibraryCmd),
	/// File operations
	#[command(subcommand)]
	File(FileCmd),
	/// Indexing operations
	#[command(subcommand)]
	Index(IndexCmd),
	/// Connected accounts (Google Drive and Photos) and cloud folder sync
	#[command(subcommand)]
	Integrations(IntegrationsCmd),
	/// Location operations
	#[command(subcommand)]
	Location(LocationCmd),
	/// Networking and pairing
	#[command(subcommand)]
	Network(NetworkCmd),
	/// Job commands
	#[command(subcommand)]
	Job(JobCmd),
	/// View and follow logs
	#[command(subcommand)]
	Logs(LogsCmd),
	/// Redundancy / cross-volume replication awareness
	#[command(subcommand)]
	Redundancy(RedundancyCmd),
	/// Search operations
	#[command(subcommand)]
	Search(SearchCmd),
	/// Wings operations (sidebar collections)
	#[command(subcommand, name = "wings", alias = "spaces")]
	Wings(WingsCmd),
	/// Sync operations and metrics
	#[command(subcommand)]
	Sync(SyncCmd),
	/// Tag operations
	#[command(subcommand)]
	Tag(TagCmd),
	/// List, restore and empty the trash
	#[command(subcommand)]
	Trash(TrashCmd),
	/// The daemon's settings (theme, networking, Wingdrop, Wingbot)
	#[command(subcommand)]
	Settings(SettingsCmd),
	/// Adapter store: browse, install, update and remove data source adapters
	#[command(subcommand)]
	Adapters(AdaptersCmd),
	/// Tools for writing an adapter: run it against its fixtures (no daemon needed)
	#[command(subcommand)]
	Adapter(AdapterCmd),
	/// Data sources that adapters fill: add, sync, read and search them
	#[command(subcommand)]
	Sources(SourcesCmd),
	/// Volume operations
	#[command(subcommand)]
	Volume(VolumeCmd),
	/// Compress and extract archives
	#[command(subcommand)]
	Archive(ArchiveCmd),
	/// Thumbnails, OCR, transcription and the other media processors
	#[command(subcommand)]
	Media(MediaCmd),
	/// Interactive cloud storage setup
	Cloud,
	/// Check for a newer WingDrive release and print how to install it
	Update,
}

#[tokio::main]
async fn main() -> std::process::ExitCode {
	match run().await {
		Ok(()) => {
			// The standard library drops what it cannot write at exit.
			stdio::flush();
			std::process::ExitCode::SUCCESS
		}
		Err(error) => {
			crate::util::exit::report(&error);
			crate::util::exit::code_of(&error).into()
		}
	}
}

async fn run() -> Result<()> {
	let cli = Cli::parse();
	// Keep temporary transfers independent of device keys, daemon state and libraries.
	if let Commands::Network(NetworkCmd::Nearby(cmd)) = cli.command {
		return network::nearby::run(cmd, matches!(cli.format, OutputFormat::Json)).await;
	}
	// Only resolve the default when needed: it creates the production directory.
	let data_dir = match cli.data_dir {
		Some(data_dir) => data_dir,
		None => wing_core::config::default_data_dir()?,
	};
	let instance = cli.instance;

	// Validate instance name for security
	if let Some(ref inst) = instance {
		validate_instance_name(inst)
			.map_err(|e| anyhow::anyhow!("Invalid instance name: {}", e))?;
	}

	let daemon_dir = instance_data_dir(&data_dir, instance.as_deref());
	// Asked for again after each start: the daemon of a named instance can move to another port.
	let daemon_address = async || {
		client_address(&daemon_dir, instance.as_deref())
			.await
			.map_err(anyhow::Error::msg)
	};

	match cli.command {
		Commands::Start { foreground } => {
			crate::ui::print_compact_logo();
			println!("Starting daemon...");

			if answers(daemon_address().await?).await {
				println!("Daemon is already running");
				return Ok(());
			}

			if !foreground {
				if let Some(service) =
					domains::daemon::installed_service(&data_dir, instance.as_deref())
				{
					if domains::daemon::service_active(&service) {
						println!("{service} is running; the daemon is still starting up");
					} else {
						domains::daemon::start_service(&service).await?;
						println!("Daemon started through {service}");
					}
					return Ok(());
				}
			}

			// Start daemon using std::process::Command
			let current_exe = std::env::current_exe()?;
			let daemon_path = current_exe.parent().unwrap().join("wing-daemon");
			let mut command = std::process::Command::new(daemon_path);

			// Pass data directory
			command.arg("--data-dir").arg(&data_dir);

			// Pass instance name if specified
			if let Some(ref inst) = instance {
				command.arg("--instance").arg(inst);
			}

			// Set working directory to current directory
			command.current_dir(std::env::current_dir()?);

			if foreground {
				// Foreground mode: inherit stdout/stderr so logs are visible
				println!("Starting daemon in foreground mode...");
				println!("Press Ctrl+C to stop the daemon");
				println!("═══════════════════════════════════════════════════════");

				match command.status() {
					Ok(status) => {
						if status.success() {
							println!("Daemon exited successfully");
						} else {
							return Err(anyhow::anyhow!("Daemon exited with error: {}", status));
						}
					}
					Err(e) => {
						return Err(anyhow::anyhow!("Failed to start daemon: {}", e));
					}
				}
			} else {
				// Background mode: redirect the standard streams to null, and no console window on
				// Windows. The daemon must not hold the caller's pipes either, or a script that
				// reads the output of `wing start` waits until the daemon exits.
				wing_core::common::process::keep_standard_handles_from_children();
				command.stdin(std::process::Stdio::null());
				command.stdout(std::process::Stdio::null());
				command.stderr(std::process::Stdio::null());
				wing_core::common::process::hide_console_window(&mut command);

				match command.spawn() {
					Ok(child) => {
						println!("Daemon started (PID: {})", child.id());

						// Wait a moment for daemon to start up
						tokio::time::sleep(tokio::time::Duration::from_millis(500)).await;

						if answers(daemon_address().await?).await {
							println!("Daemon is ready and responding");
							println!("Use 'wing logs follow' to view daemon logs");
						} else {
							println!("Warning: Daemon may not be fully initialized yet");
							println!("Use 'wing logs follow' to check daemon status");
						}
					}
					Err(e) => {
						return Err(anyhow::anyhow!("Failed to start daemon: {}", e));
					}
				}
			}
		}
		Commands::Stop { reset } => {
			if reset {
				use crate::util::confirm::confirm_or_abort;
				confirm_or_abort(
					" This will permanently delete WingDrive data (libraries, settings, logs). Other files in the data directory will be preserved. Are you sure?",
					false
				)?;
			}

			println!("Stopping daemon...");
			match request_shutdown(daemon_address().await?).await {
				Ok(()) => {
					println!("Daemon shutdown initiated.");
					println!("Note: If jobs are running, the daemon will wait for them to pause before fully shutting down.");
					println!("Use 'wing logs follow' to monitor shutdown progress.");
				}
				Err(_) => {
					if reset {
						println!(" Daemon was not running, proceeding with reset...");
					} else {
						println!(" Daemon was not running or already stopped.");
					}
				}
			}

			if reset {
				println!("Resetting WingDrive data...");
				reset_wingdrive_data(&data_dir).await?;
			}
		}
		Commands::Restart { foreground, reset } => {
			if reset {
				use crate::util::confirm::confirm_or_abort;
				confirm_or_abort(
					" This will permanently delete WingDrive data (libraries, settings, logs) before restart. Other files in the data directory will be preserved. Are you sure?",
					false
				)?;
			}

			// First, try to stop the daemon if it's running
			println!("Stopping daemon...");
			match request_shutdown(daemon_address().await?).await {
				Ok(()) => {
					println!("Daemon shutdown initiated.");
					println!("Waiting for daemon to fully shut down before restart...");
					// Give some time for shutdown to complete
					tokio::time::sleep(tokio::time::Duration::from_secs(2)).await;
				}
				Err(_) => println!(" Daemon was not running or already stopped."),
			}

			// Reset data if requested
			if reset {
				println!("Resetting WingDrive data...");
				reset_wingdrive_data(&data_dir).await?;
			}

			// Wait a moment for cleanup
			tokio::time::sleep(std::time::Duration::from_millis(500)).await;

			// Start the daemon again
			println!("Starting daemon...");
			if !foreground {
				if let Some(service) =
					domains::daemon::installed_service(&data_dir, instance.as_deref())
				{
					domains::daemon::start_service(&service).await?;
					println!("Daemon restarted through {service}");
					return Ok(());
				}
			}
			let current_exe = std::env::current_exe()?;
			let daemon_path = current_exe.parent().unwrap().join("wing-daemon");
			let mut cmd = std::process::Command::new(daemon_path);

			// Pass data directory
			cmd.arg("--data-dir").arg(&data_dir);

			// Pass instance name if specified
			if let Some(ref inst) = instance {
				cmd.arg("--instance").arg(inst);
			}

			// Set working directory to current directory
			cmd.current_dir(std::env::current_dir()?);

			if foreground {
				// Foreground mode: inherit stdout/stderr so logs are visible
				println!("Starting daemon in foreground mode...");
				println!("Press Ctrl+C to stop the daemon");
				println!("═══════════════════════════════════════════════════════");

				match cmd.status() {
					Ok(status) => {
						if status.success() {
							println!("Daemon exited successfully");
						} else {
							return Err(anyhow::anyhow!("Daemon exited with error: {}", status));
						}
					}
					Err(e) => {
						return Err(anyhow::anyhow!("Failed to start daemon: {}", e));
					}
				}
			} else {
				// Run in background, with no console window on Windows
				cmd.stdout(std::process::Stdio::null());
				cmd.stderr(std::process::Stdio::null());
				wing_core::common::process::hide_console_window(&mut cmd);

				let child = cmd.spawn()?;
				println!("Daemon restarted (PID: {})", child.id());

				// Wait a moment and check if it's still running
				tokio::time::sleep(std::time::Duration::from_millis(1000)).await;

				if answers(daemon_address().await?).await {
					println!("Daemon restart successful");
				} else {
					println!(" Warning: The daemon does not answer yet");
					println!("Use 'wing status' to check daemon status");
				}
			}
		}
		Commands::Config(cmd) => {
			// Config management doesn't need the client
			config_cmd::run(data_dir, cmd).await?;
		}
		Commands::Daemon(cmd) => {
			// Daemon management doesn't need the client, handle directly
			daemon::run(data_dir, instance, cmd).await?;
		}
		Commands::Update => {
			// The app check needs no daemon; the adapter check asks it, as `wing adapters outdated` does.
			update::run(data_dir.clone()).await?;
			println!();
			let checked = match daemon_address().await? {
				Some(address) => {
					let core = CoreClient::new(address.clone());
					let ctx = Context::new(core, cli.format, data_dir, address)?;
					adapters::report_updates(&ctx).await
				}
				None => Err(CliError::DaemonNotRunning.into()),
			};
			if let Err(error) = checked {
				println!(
					"Adapters: not checked. {}",
					adapter_check_failure(&error.to_string())
				);
			}
		}
		Commands::Adapter(cmd) => {
			// Adapter development runs locally, without a daemon
			adapter::run(cmd).await?;
		}
		_ => {
			let address = daemon_address().await?.ok_or(CliError::DaemonNotRunning)?;
			run_client_command(cli.command, cli.format, data_dir, instance, address).await?;
		}
	}

	Ok(())
}

/// Whether a daemon answers at `address`.
async fn answers(address: Option<String>) -> bool {
	let Some(address) = address else {
		return false;
	};
	let pong = CoreClient::new(address)
		.send_raw_request(&DaemonRequest::Ping)
		.await;
	matches!(pong, Ok(DaemonResponse::Pong))
}

async fn request_shutdown(address: Option<String>) -> Result<()> {
	let address = address.ok_or(CliError::DaemonNotRunning)?;
	CoreClient::new(address)
		.send_raw_request(&DaemonRequest::Shutdown)
		.await?;
	Ok(())
}

/// Why `wing update` could not list adapter updates, in one line.
fn adapter_check_failure(error: &str) -> String {
	if error.contains("daemon is not running") {
		"The daemon is not running; start it with `wing start`.".to_string()
	} else {
		error.lines().next().unwrap_or(error).to_string()
	}
}

async fn run_client_command(
	command: Commands,
	format: OutputFormat,
	data_dir: std::path::PathBuf,
	instance: Option<String>,
	socket_addr: String,
) -> Result<()> {
	// Initialize device ID and slug from device.json if it exists
	let device_config_path = instance_data_dir(&data_dir, instance.as_deref()).join("device.json");
	if let Ok(device_config) = std::fs::read_to_string(device_config_path) {
		if let Ok(device_json) = serde_json::from_str::<serde_json::Value>(&device_config) {
			if let Some(device_id_str) = device_json.get("id").and_then(|v| v.as_str()) {
				if let Ok(device_id) = uuid::Uuid::parse_str(device_id_str) {
					wing_core::device::set_current_device_id(device_id);
				}
			}
			if let Some(device_slug) = device_json.get("slug").and_then(|v| v.as_str()) {
				wing_core::device::set_current_device_slug(device_slug.to_string());
			}
		}
	}

	let core = CoreClient::new(socket_addr.clone());
	let mut ctx = Context::new(core, format, data_dir, socket_addr)?;
	ctx.daemon_data_dir = instance_data_dir(&ctx.data_dir, instance.as_deref());

	ctx.validate_and_fix_library().await?;

	match command {
		Commands::Status => {
			let status: wing_core::ops::core::status::output::CoreStatus =
				execute_core_query!(ctx, ());
			match ctx.format {
				OutputFormat::Human => {
					// Display logo
					crate::ui::logo::print_logo_colored();
					println!();

					// Device Information
					let mut device_table = Table::new();
					device_table.load_style(UTF8_BORDERS_ONLY);
					device_table.set_header(vec![
						Cell::new("Device Information").add_attribute(Attribute::Bold),
						Cell::new(""),
					]);
					device_table.add_row(vec!["Name", &status.device_info.name]);
					device_table.add_row(vec!["ID", &status.device_info.id.to_string()]);
					device_table.add_row(vec!["OS", &status.device_info.os]);
					if let Some(model) = &status.device_info.hardware_model {
						device_table.add_row(vec!["Hardware", model]);
					}
					device_table.add_row(vec![
						"Created",
						&status
							.device_info
							.created_at
							.format("%Y-%m-%d %H:%M:%S UTC")
							.to_string(),
					]);
					println!("{}", device_table);
					println!();

					// System Status
					let mut system_table = Table::new();
					system_table.load_style(UTF8_BORDERS_ONLY);
					system_table.set_header(vec![
						Cell::new("System Status").add_attribute(Attribute::Bold),
						Cell::new(""),
					]);
					system_table.add_row(vec!["Core Version", &status.version]);
					system_table.add_row(vec!["Built At", &status.built_at]);
					system_table.add_row(vec!["Data Directory", &status.system.data_directory]);
					if let Some(instance) = &status.system.instance_name {
						system_table.add_row(vec!["Instance", instance]);
					}
					if let Some(current_lib) = &status.system.current_library {
						system_table.add_row(vec!["Current Library", current_lib]);
					} else {
						system_table.add_row(vec!["Current Library", "None"]);
					}
					if let Some(uptime) = status.system.uptime {
						let hours = uptime / 3600;
						let minutes = (uptime % 3600) / 60;
						system_table.add_row(vec!["Uptime", &format!("{}h {}m", hours, minutes)]);
					}
					if let Some(folder) = &status.wingdrop {
						system_table.add_row(vec![
							"Wingdrop Folder",
							&crate::domains::network::wingdrop_folder(folder),
						]);
					}
					system_table.add_row(vec!["Status", "● Running"]);
					println!("{}", system_table);
					println!();

					// Libraries
					let mut libraries_table = Table::new();
					libraries_table.load_style(UTF8_BORDERS_ONLY);
					libraries_table.set_header(vec![
						Cell::new(format!("Libraries ({})", status.library_count))
							.add_attribute(Attribute::Bold),
						Cell::new(""),
					]);
					if status.libraries.is_empty() {
						libraries_table
							.add_row(vec!["No libraries found".to_string(), "".to_string()]);
					} else {
						for lib in &status.libraries {
							let lib_name = format!("● {}", lib.name);
							libraries_table.add_row(vec![lib_name, lib.id.to_string()]);
							libraries_table.add_row(vec![
								format!("  Path: {}", lib.path.display()),
								"".to_string(),
							]);
							if let Some(stats) = &lib.stats {
								libraries_table.add_row(vec![
									format!("  Files: {}", stats.total_files),
									"".to_string(),
								]);
								libraries_table.add_row(vec![
									format!("  Size: {}", format_bytes(stats.total_size)),
									"".to_string(),
								]);
								libraries_table.add_row(vec![
									format!("  Locations: {}", stats.location_count),
									"".to_string(),
								]);
							}
						}
					}
					println!("{}", libraries_table);
					println!();

					// Services
					let mut services_table = Table::new();
					services_table.load_style(UTF8_BORDERS_ONLY);
					services_table.set_header(vec![
						Cell::new("Services").add_attribute(Attribute::Bold),
						Cell::new(""),
					]);
					let services = &status.services;

					let watcher_status = if services.location_watcher.running {
						"● Running"
					} else {
						"○ Stopped"
					};
					services_table.add_row(vec!["Location Watcher", watcher_status]);

					let net_status = if services.networking.running {
						"● Running"
					} else {
						"○ Stopped"
					};
					services_table.add_row(vec!["Networking", net_status]);

					let vol_status = if services.volume_monitor.running {
						"● Running"
					} else {
						"○ Stopped"
					};
					services_table.add_row(vec!["Volume Monitor", vol_status]);

					let share_status = if services.file_sharing.running {
						"● Running"
					} else {
						"○ Stopped"
					};
					services_table.add_row(vec!["File Sharing", share_status]);
					println!("{}", services_table);
					println!();

					// Network
					let mut network_table = Table::new();
					network_table.load_style(UTF8_BORDERS_ONLY);
					network_table.set_header(vec![
						Cell::new("Network").add_attribute(Attribute::Bold),
						Cell::new(""),
					]);
					if status.network.running {
						network_table.add_row(vec!["Status", "● Running"]);

						if let Some(node_id) = &status.network.node_id {
							let node_id_display = if node_id.chars().count() > 50 {
								format!("{}...", node_id.chars().take(47).collect::<String>())
							} else {
								node_id.clone()
							};
							network_table.add_row(vec!["Node ID", &node_id_display]);
						}

						network_table.add_row(vec![
							"Connected Devices",
							&status.network.connected_devices.to_string(),
						]);

						network_table.add_row(vec![
							"Paired Devices",
							&status.network.paired_devices.to_string(),
						]);

						if !status.network.addresses.is_empty() {
							network_table.add_row(vec![
								"Addresses",
								&format!("{} address(es)", status.network.addresses.len()),
							]);
							for addr in &status.network.addresses {
								network_table.add_row(vec![format!("  {}", addr), "".to_string()]);
							}
						}

						network_table.add_row(vec!["Version", &status.network.version]);
					} else {
						network_table.add_row(vec!["Status", "○ Stopped"]);
					}
					println!("{}", network_table);
				}
				OutputFormat::Json => println!("{}", serde_json::to_string_pretty(&status)?),
			}
		}
		Commands::Devices(cmd) => devices::run(&ctx, cmd).await?,
		Commands::Events(cmd) => events::run(&ctx, cmd).await?,
		Commands::Library(cmd) => library::run(&ctx, cmd).await?,
		Commands::File(cmd) => file::run(&ctx, cmd).await?,
		Commands::Index(cmd) => index::run(&ctx, cmd).await?,
		Commands::Integrations(cmd) => integrations::run(&ctx, cmd).await?,
		Commands::Location(cmd) => location::run(&ctx, cmd).await?,
		Commands::Network(cmd) => network::run(&ctx, cmd).await?,
		Commands::Job(cmd) => job::run(&ctx, cmd).await?,
		Commands::Sync(cmd) => sync::run(&ctx, cmd).await?,
		Commands::Logs(cmd) => logs::run(&ctx, cmd).await?,
		Commands::Redundancy(cmd) => redundancy::run(&ctx, cmd).await?,
		Commands::Search(cmd) => search::run(&ctx, cmd).await?,
		Commands::Wings(cmd) => wings::exec(cmd, &ctx).await?,
		Commands::Tag(cmd) => tag::run(&ctx, cmd).await?,
		Commands::Trash(cmd) => trash::run(&ctx, cmd).await?,
		Commands::Settings(cmd) => settings::run(&ctx, cmd).await?,
		Commands::Adapters(cmd) => adapters::run(&ctx, cmd).await?,
		Commands::Volume(cmd) => volume::run(&ctx, cmd).await?,
		Commands::Sources(cmd) => sources::run(&ctx, cmd).await?,
		Commands::Archive(cmd) => archive::run(&ctx, cmd).await?,
		Commands::Media(cmd) => media::run(&ctx, cmd).await?,
		Commands::Cloud => cloud::run(&ctx).await?,
		_ => {} // Start and Stop are handled in main
	}
	Ok(())
}
