mod args;

use anyhow::Result;
use clap::Subcommand;

use crate::util::prelude::*;

use crate::context::Context;
use wing_core::library::LibraryProtection;
use wing_core::ops::config::library::{
	get::LibrarySettingsOutput, GetLibraryConfigQueryInput, UpdateLibraryConfigOutput,
};
use wing_core::ops::libraries::{
	create::{input::LibraryCreateInput, output::LibraryCreateOutput},
	delete::output::LibraryDeleteOutput,
	info::{output::LibraryInfoOutput, query::LibraryInfoQuery},
	list::query::ListLibrariesQuery,
};
use wing_core::ops::libraries::{
	export::output::LibraryExportOutput,
	lock::LibraryLockInput,
	open::{LibraryOpenInput, LibraryOpenOutput},
	protection::LibraryProtectionInput,
	rename::{action::LibraryRenameInput, output::LibraryRenameOutput},
	restore::{LibraryRestoreInput, LibraryRestoreOutput},
	sharing::LibrarySetSharingInput,
};
use wing_core::ops::network::sync_setup::{
	discovery::{output::DiscoverRemoteLibrariesOutput, query::DiscoverRemoteLibrariesInput},
	input::{LibrarySyncAction, LibrarySyncSetupInput},
	output::LibrarySyncSetupOutput,
};

use self::args::*;

#[derive(Subcommand, Debug)]
pub enum LibraryCmd {
	/// Create a new library
	Create(LibraryCreateArgs),
	/// List libraries
	List,
	/// Show detailed information about a library
	Info(LibraryInfoArgs),
	/// Switch to a library
	Switch(LibrarySwitchArgs),
	/// Delete a library
	Delete(LibraryDeleteArgs),
	/// Rename a library
	Rename(LibraryRenameArgs),
	/// Back up a library's databases and settings to a folder
	Export(LibraryExportArgs),
	/// Open a library folder from disk and add it to WingDrive
	Open(LibraryOpenArgs),
	/// Lock a password-protected library until it is opened with its password again
	Lock(LibraryLockArgs),
	/// Show or choose where a library may send its content
	Sharing(LibrarySharingArgs),
	/// Restore a library backup as a new library
	Restore(LibraryRestoreArgs),
	/// Show or change the current library's settings
	#[command(subcommand)]
	Config(LibraryConfigCmd),
	/// Library sync setup commands
	#[command(subcommand)]
	SyncSetup(SyncSetupCmd),
}

pub async fn run(ctx: &Context, cmd: LibraryCmd) -> Result<()> {
	match cmd {
		LibraryCmd::Create(args) => {
			let mut ctx = ctx.clone(); // Clone to allow mutation
			let encrypted = args.password;
			let mut input: LibraryCreateInput = args.into();
			if encrypted {
				input.password = Some(wing_core::infra::db::cipher::LibraryPassword::new(
					inquire::Password::new("Library password:").prompt()?,
				));
			}
			let out: LibraryCreateOutput = execute_core_action!(ctx, input);

			// Automatically switch to the newly created library
			ctx.set_library_id(out.library_id)?;

			print_output!(ctx, &out, |o: &LibraryCreateOutput| {
				println!(
					"Created library {} with ID {} at {}",
					o.name,
					o.library_id,
					o.path.display()
				);
				println!("Switched to library {}", o.library_id);
			});
		}
		LibraryCmd::List => {
			let out: Vec<wing_core::ops::libraries::list::output::LibraryInfo> = execute_core_query!(
				ctx,
				wing_core::ops::libraries::list::query::ListLibrariesInput {
					include_stats: false
				}
			);
			print_output!(ctx, &out, |libs: &Vec<
				wing_core::ops::libraries::list::output::LibraryInfo,
			>| {
				if libs.is_empty() {
					println!("No libraries found");
					return;
				}
				for l in libs {
					println!("- {} {}", l.id, l.path.display());
				}
			});
		}
		LibraryCmd::Info(args) => {
			let library_id = args.library_id.or(ctx.library_id).ok_or_else(|| {
				anyhow::anyhow!("No library specified and no current library set")
			})?;
			let ctx = ctx.clone().with_library_id(library_id);
			let input = args.to_input(Some(library_id))?;
			let out: LibraryInfoOutput = execute_query!(ctx, input);
			print_output!(ctx, &out, |info: &LibraryInfoOutput| {
				println!("Library Information");
				println!("==================");
				println!("ID: {}", info.id);
				println!("Name: {}", info.name);
				if let Some(desc) = &info.description {
					println!("Description: {}", desc);
				}
				println!("Path: {}", info.path.display());
				println!(
					"Created: {}",
					info.created_at.format("%Y-%m-%d %H:%M:%S UTC")
				);
				println!(
					"Updated: {}",
					info.updated_at.format("%Y-%m-%d %H:%M:%S UTC")
				);
				println!();
				println!("Settings");
				println!("--------");
				println!("Generate thumbnails: {}", info.settings.generate_thumbnails);
				println!("Thumbnail quality: {}", info.settings.thumbnail_quality);
				println!("AI tagging enabled: {}", info.settings.enable_ai_tagging);
				// Sync follows the devices that share the library, not a library setting.
				let other_devices = info.statistics.device_count.saturating_sub(1);
				if other_devices == 0 {
					println!("Sync: not shared with other devices");
				} else {
					println!("Sync: shared with {} other device(s)", other_devices);
				}
				println!("Encryption enabled: {}", info.settings.encryption_enabled);
				println!(
					"Auto track system volumes: {}",
					info.settings.auto_track_system_volumes
				);
				println!(
					"Auto track external volumes: {}",
					info.settings.auto_track_external_volumes
				);
				println!(
					"Max file size: {}",
					info.settings
						.max_file_size
						.map(|size| format!("{} bytes", size))
						.unwrap_or_else(|| "No limit".to_string())
				);
				println!();
				println!("Statistics");
				println!("----------");
				println!("Total files: {}", info.statistics.total_files);
				println!("Unique content: {}", info.statistics.unique_content_count);
				println!("Total size: {} bytes", info.statistics.total_size);
				println!("Locations: {}", info.statistics.location_count);
				println!("Tags: {}", info.statistics.tag_count);
				println!("Devices: {}", info.statistics.device_count);
				println!("Total capacity: {} bytes", info.statistics.total_capacity);
				println!(
					"Available capacity: {} bytes",
					info.statistics.available_capacity
				);
				println!("Thumbnails: {}", info.statistics.thumbnail_count);
				println!("Database size: {} bytes", info.statistics.database_size);
				if let Some(last_indexed) = info.statistics.last_indexed {
					println!(
						"Last indexed: {}",
						last_indexed.format("%Y-%m-%d %H:%M:%S UTC")
					);
				} else {
					println!("Last indexed: Never");
				}
				println!(
					"Stats updated: {}",
					info.statistics.updated_at.format("%Y-%m-%d %H:%M:%S UTC")
				);
			});
		}
		LibraryCmd::Switch(args) => {
			let mut ctx = ctx.clone(); // Clone to allow mutation
			if let Some(library_id) = args.library_id {
				ctx.switch_to_library(library_id)?;
				println!("Switched to library {}", library_id);
			} else if let Some(name) = args.name {
				ctx.switch_to_library_named(&name).await?;
				println!("Switched to library '{}'", name);
			} else {
				// Show current library
				if let Some(library_id) = ctx.get_current_library_id() {
					if let Some(info) = ctx.get_current_library_info().await? {
						println!("Current library: {} ({})", info.name, library_id);
					} else {
						println!("Current library: {}", library_id);
					}
				} else {
					println!("No library selected");
				}
			}
		}
		LibraryCmd::Delete(args) => {
			let msg = if args.delete_data {
				format!(
					"This will delete library {} and ALL its data. Continue?",
					args.library_id
				)
			} else {
				format!(
					"This will remove library {} from WingDrive (data will remain). Continue?",
					args.library_id
				)
			};
			confirm_or_abort(&msg, args.yes)?;
			let input: wing_core::ops::libraries::delete::input::LibraryDeleteInput = args.into();
			let out: LibraryDeleteOutput = execute_action!(ctx, input);
			print_output!(ctx, &out, |o: &LibraryDeleteOutput| {
				println!("Deleted library {}", o.library_id);
			});
		}
		LibraryCmd::Rename(args) => {
			let library_id = target_library(ctx, args.library_id)?;
			let ctx = ctx.clone().with_library_id(library_id);
			let out: LibraryRenameOutput = execute_action!(
				ctx,
				LibraryRenameInput {
					library_id,
					new_name: args.name,
				}
			);
			print_output!(ctx, &out, |o: &LibraryRenameOutput| {
				println!("Renamed library '{}' to '{}'", o.old_name, o.new_name);
			});
		}
		LibraryCmd::Export(args) => {
			let library_id = target_library(ctx, args.library_id)?;
			let ctx = ctx.clone().with_library_id(library_id);
			let out: LibraryExportOutput = execute_action!(ctx, args.to_input(library_id));
			print_output!(ctx, &out, |o: &LibraryExportOutput| {
				println!(
					"Exported library '{}' to {}",
					o.library_name,
					o.export_path.display()
				);
				for file in &o.exported_files {
					println!("  {file}");
				}
			});
		}
		LibraryCmd::Open(args) => {
			let encrypted = args.password;
			let mut input = LibraryOpenInput::from(args);
			if encrypted {
				input.password = Some(wing_core::infra::db::cipher::LibraryPassword::new(
					inquire::Password::new("Library password:")
						.without_confirmation()
						.prompt()?,
				));
			}
			let out: LibraryOpenOutput = execute_core_action!(ctx, input);
			print_output!(ctx, &out, |o: &LibraryOpenOutput| {
				println!(
					"Opened library {} ({}) at {}",
					o.name,
					o.library_id,
					o.path.display()
				);
				if o.protection
					.as_ref()
					.is_some_and(|p| p.encrypted_at_rest && !p.sharing_chosen)
				{
					println!("{SHARING_NOT_CHOSEN}");
				}
			});
		}
		LibraryCmd::Lock(args) => {
			let library_id = target_library(ctx, args.library_id)?;
			let out: LibraryProtection = execute_core_action!(ctx, LibraryLockInput { library_id });
			print_output!(ctx, &out, |o: &LibraryProtection| {
				println!("Locked library {} ({})", o.name, o.library_id);
				println!(
					"Unlock it with: wing library open --password \"{}\"",
					o.path.display()
				);
			});
		}
		LibraryCmd::Sharing(args) => {
			let library_id = target_library(ctx, args.library_id)?;
			let out: LibraryProtection = match args.policy {
				Some(policy) => {
					let ctx = ctx.clone().with_library_id(library_id);
					execute_action!(
						ctx,
						LibrarySetSharingInput {
							policy: policy.into()
						}
					)
				}
				None => {
					let found: Vec<LibraryProtection> = execute_core_query!(
						ctx,
						LibraryProtectionInput {
							library_id: Some(library_id)
						}
					);
					found
						.into_iter()
						.next()
						.ok_or_else(|| anyhow::anyhow!("Library {library_id} not found"))?
				}
			};
			print_output!(ctx, &out, print_protection);
		}
		LibraryCmd::Restore(args) => {
			let encrypted = args.password;
			let mut input = LibraryRestoreInput::from(args);
			if encrypted {
				input.password = Some(wing_core::infra::db::cipher::LibraryPassword::new(
					inquire::Password::new("Library password:")
						.without_confirmation()
						.prompt()?,
				));
			}
			let out: LibraryRestoreOutput = execute_core_action!(ctx, input);
			print_output!(ctx, &out, |o: &LibraryRestoreOutput| {
				println!(
					"Restored library {} ({}) to {}",
					o.name,
					o.library_id,
					o.path.display()
				);
			});
		}
		LibraryCmd::Config(LibraryConfigCmd::Show) => {
			let out: LibrarySettingsOutput = execute_query!(ctx, GetLibraryConfigQueryInput);
			print_output!(ctx, &out, |o: &LibrarySettingsOutput| {
				println!("generate-thumbnails: {}", o.generate_thumbnails);
				println!("thumbnail-quality: {}", o.thumbnail_quality);
				println!("ai-tagging: {}", o.enable_ai_tagging);
				println!("sync: {}", o.sync_enabled);
				println!("encryption: {}", o.encryption_enabled);
				println!("auto-track-system-volumes: {}", o.auto_track_system_volumes);
				println!(
					"auto-track-external-volumes: {}",
					o.auto_track_external_volumes
				);
				println!("no-system-files: {}", o.indexer.no_system_files);
				println!("no-git: {}", o.indexer.no_git);
				println!("no-dev-dirs: {}", o.indexer.no_dev_dirs);
				println!("no-hidden: {}", o.indexer.no_hidden);
				println!("gitignore: {}", o.indexer.gitignore);
				println!("only-images: {}", o.indexer.only_images);
			});
		}
		LibraryCmd::Config(LibraryConfigCmd::Set(args)) => {
			let out: UpdateLibraryConfigOutput = execute_action!(ctx, args.to_input()?);
			print_output!(ctx, &out, |o: &UpdateLibraryConfigOutput| {
				println!("{}", o.message);
			});
		}
		LibraryCmd::SyncSetup(cmd) => match cmd {
			SyncSetupCmd::Discover(args) => {
				let input: DiscoverRemoteLibrariesInput = args.into();
				let out: DiscoverRemoteLibrariesOutput = execute_core_query!(ctx, input);
				print_output!(ctx, &out, print_discovered_libraries);
			}
			SyncSetupCmd::Setup(args) => {
				let input = if args.is_interactive() {
					run_interactive_sync_setup(ctx).await?
				} else {
					// Ask the daemon only when the ID was not given: `--instance`
					// keeps `device.json` outside `ctx.data_dir`.
					let daemon_device_id = match args.local_device {
						Some(id) => id,
						None => daemon_device_id(ctx).await?,
					};
					args.to_input(daemon_device_id)?
				};

				let out: LibrarySyncSetupOutput = execute_core_action!(ctx, input);
				print_output!(ctx, &out, |o: &LibrarySyncSetupOutput| {
					if o.success {
						println!("✓ Library sync setup successful");
						println!("  Local library: {}", o.local_library_id);
						if let Some(remote) = o.remote_library_id {
							println!("  Remote library: {}", remote);
						}
						println!("  {}", o.message);
					} else {
						println!("✗ Library sync setup failed");
						println!("  {}", o.message);
					}
				});
			}
		},
	}
	Ok(())
}

/// Said when a protected library opens and when its policy is shown.
const SHARING_NOT_CHOSEN: &str = "Sharing is off for this library until you choose a policy: \
	 wing library sharing <off|paired-devices|unrestricted>";

/// Encryption on disk and an open library are different things, so both have a line.
fn print_protection(o: &LibraryProtection) {
	let yes_no = |yes| if yes { "yes" } else { "no" };
	println!("Library: {} ({})", o.name, o.library_id);
	println!("Encrypted at rest: {}", yes_no(o.encrypted_at_rest));
	println!("Unlocked in this session: {}", yes_no(o.unlocked));
	println!("Sharing policy: {}", o.sharing_policy);
	if o.encrypted_at_rest && !o.sharing_chosen {
		println!("{SHARING_NOT_CHOSEN}");
	}
}

/// The library a command names with `--library-id`, or the current one.
fn target_library(ctx: &Context, library_id: Option<uuid::Uuid>) -> Result<uuid::Uuid> {
	library_id
		.or(ctx.library_id)
		.ok_or_else(|| anyhow::anyhow!("No library specified and no current library set"))
}

/// Prints what `network.sync_setup.discover` found on a paired device.
pub(crate) fn print_discovered_libraries(o: &DiscoverRemoteLibrariesOutput) {
	println!("Device: {} ({})", o.device_name, o.device_id);
	println!("Online: {}", o.is_online);
	println!();
	if o.libraries.is_empty() {
		println!("No libraries found on remote device");
	} else {
		println!("Remote Libraries ({}):", o.libraries.len());
		println!("─────────────────────────────────────────");
		for lib in &o.libraries {
			println!();
			println!("  Name: {}", lib.name);
			println!("  ID: {}", lib.id);
			if let Some(desc) = &lib.description {
				println!("  Description: {}", desc);
			}
			println!("  Created: {}", lib.created_at.format("%Y-%m-%d %H:%M:%S"));
			println!("  Files: {}", lib.statistics.total_files);
			println!("  Locations: {}", lib.statistics.location_count);
			println!("  Thumbnails: {}", lib.statistics.thumbnail_count);
			if lib.statistics.total_size > 0 {
				println!("  Size: {} bytes", lib.statistics.total_size);
			}
		}
	}
}

/// Device ID of the daemon the CLI is connected to.
///
/// The daemon is the only reliable source: with `--instance` it keeps
/// `device.json` under `instances/<name>`, not in the CLI's data directory.
pub(crate) async fn daemon_device_id(ctx: &Context) -> Result<uuid::Uuid> {
	let status: wing_core::ops::core::status::output::CoreStatus = execute_core_query!(ctx, ());
	Ok(status.device_info.id)
}

async fn run_interactive_sync_setup(ctx: &Context) -> Result<LibrarySyncSetupInput> {
	use crate::util::confirm::{select, text};
	use wing_core::ops::network::devices::{
		output::ListPairedDevicesOutput, query::ListPairedDevicesInput,
	};

	println!("\n=== Library Sync Setup ===\n");

	let local_device_id = daemon_device_id(ctx).await?;

	// Step 1: Select local library
	let libraries: Vec<wing_core::ops::libraries::list::output::LibraryInfo> = execute_core_query!(
		ctx,
		wing_core::ops::libraries::list::query::ListLibrariesInput {
			include_stats: false
		}
	);

	if libraries.is_empty() {
		anyhow::bail!(
			"No libraries found. Create a library first with:\n  wing library create <name>"
		);
	}

	let library_choices: Vec<String> = libraries
		.iter()
		.map(|lib| format!("{} ({})", lib.name, lib.id))
		.collect();

	let library_idx = select("Select local library to sync", &library_choices)?;
	let local_library_id = libraries[library_idx].id;

	println!(
		"\n✓ Selected local library: {}\n",
		libraries[library_idx].name
	);

	// Step 2: Select remote device from paired devices
	let paired_devices: ListPairedDevicesOutput = execute_core_query!(
		ctx,
		ListPairedDevicesInput {
			connected_only: false
		}
	);

	if paired_devices.devices.is_empty() {
		anyhow::bail!(
			"No paired devices found.\n\
			Pair a device first with:\n\
			  wing network pair generate  # on this device\n\
			  wing network pair join <code>  # on the other device"
		);
	}

	let device_choices: Vec<String> = paired_devices
		.devices
		.iter()
		.map(|d| {
			let status = if d.is_connected {
				"connected"
			} else {
				"paired"
			};
			format!("{} - {} ({})", d.name, d.os_version, status)
		})
		.collect();

	let device_idx = select("Select remote device to sync with", &device_choices)?;
	let remote_device = &paired_devices.devices[device_idx];
	let remote_device_id = remote_device.id;

	println!("\n✓ Selected remote device: {}\n", remote_device.name);

	// Step 3: Discover remote libraries
	println!("Discovering libraries on remote device...\n");

	let discovery_input = DiscoverRemoteLibrariesInput {
		device_id: remote_device_id,
	};
	let discovery_out: DiscoverRemoteLibrariesOutput = execute_core_query!(ctx, discovery_input);

	if !discovery_out.is_online {
		anyhow::bail!("Remote device {} is not online", remote_device.name);
	}

	// Step 4: Select sync action
	let action_idx = select(
		"Select sync action",
		&[
			"Share my library to remote device (create shared library from local)".to_string(),
			"Join remote library (use their existing library)".to_string(),
			"Merge libraries (combine two libraries) [NOT YET IMPLEMENTED]".to_string(),
		],
	)?;

	let action = match action_idx {
		0 => {
			// Share local library
			let name = libraries[library_idx].name.clone();

			println!(
				"\n✓ Will share library '{}' to remote device '{}'\n",
				name, remote_device.name
			);

			(
				LibrarySyncAction::ShareLocalLibrary { library_name: name },
				None,
			)
		}
		1 => {
			// Join remote library
			if discovery_out.libraries.is_empty() {
				anyhow::bail!(
					"No libraries found on remote device. Use 'Share my library' instead."
				);
			}

			let remote_lib_choices: Vec<String> = discovery_out
				.libraries
				.iter()
				.map(|lib| {
					format!(
						"{} ({} entries, {} locations)",
						lib.name, lib.statistics.total_files, lib.statistics.location_count
					)
				})
				.collect();

			let remote_lib_idx = select("Select remote library to join", &remote_lib_choices)?;
			let remote_library = &discovery_out.libraries[remote_lib_idx];

			println!("\n✓ Will join remote library: {}\n", remote_library.name);

			(
				LibrarySyncAction::JoinRemoteLibrary {
					remote_library_id: remote_library.id,
					remote_library_name: remote_library.name.clone(),
				},
				Some(remote_library.id),
			)
		}
		2 => {
			anyhow::bail!("Library merging is not yet implemented");
		}
		_ => unreachable!(),
	};

	// Leader device is always local for now (deprecated concept but still in input struct)
	let leader_device_id = local_device_id;

	Ok(LibrarySyncSetupInput {
		local_device_id,
		remote_device_id,
		local_library_id,
		remote_library_id: action.1,
		action: action.0,
		leader_device_id,
	})
}
