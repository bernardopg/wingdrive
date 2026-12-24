//! `wing network sync`: share a library with a paired device.
//!
//! This is the terminal version of the desktop's sync setup dialog. You name the device and
//! the library by ID or by name, and the command fills in what the dialog fills in: this
//! device's ID from the daemon, the library name for a shared library, and the remote
//! library's name when you join one.

use anyhow::{bail, Result};
use clap::{Args, Subcommand, ValueEnum};
use uuid::Uuid;

use crate::context::Context;
use crate::domains::library::{daemon_device_id, print_discovered_libraries};
use crate::util::prelude::*;

use wing_core::ops::libraries::list::{output::LibraryInfo, query::ListLibrariesInput};
use wing_core::ops::network::devices::{
	output::{ListPairedDevicesOutput, PairedDeviceInfo},
	query::ListPairedDevicesInput,
};
use wing_core::ops::network::sync_setup::{
	discovery::{
		output::{DiscoverRemoteLibrariesOutput, RemoteLibraryInfo},
		query::DiscoverRemoteLibrariesInput,
	},
	input::{LibrarySyncAction, LibrarySyncSetupInput},
	output::LibrarySyncSetupOutput,
};

#[derive(Subcommand, Debug)]
pub enum NetworkSyncCmd {
	/// List the libraries a paired device has
	Libraries {
		/// Paired device, by ID or name (see `wing network devices`)
		device: String,
	},
	/// Sync a library with a paired device
	Setup(NetworkSyncSetupArgs),
}

/// What `wing network sync setup` does with the library.
#[derive(ValueEnum, Clone, Copy, Debug, PartialEq, Eq)]
pub enum NetworkSyncAction {
	/// Share a library from this device with the other device
	Share,
	/// Join a library the other device already has (needs --remote-library)
	Join,
}

#[derive(Args, Debug)]
pub struct NetworkSyncSetupArgs {
	/// Paired device, by ID or name
	pub device: String,
	/// Library on this device, by ID or name; the current library if left out
	#[arg(long)]
	pub library: Option<String>,
	/// Share this device's library, or join one from the other device
	#[arg(long, value_enum, default_value_t = NetworkSyncAction::Share)]
	pub action: NetworkSyncAction,
	/// Library on the other device to join, by ID or name
	#[arg(long)]
	pub remote_library: Option<String>,
	/// Name of the shared library; defaults to the local library's name
	#[arg(long)]
	pub name: Option<String>,
}

pub async fn run(ctx: &Context, cmd: NetworkSyncCmd) -> Result<()> {
	match cmd {
		NetworkSyncCmd::Libraries { device } => {
			let device = resolve_device(ctx, &device).await?;
			let out: DiscoverRemoteLibrariesOutput = execute_core_query!(
				ctx,
				DiscoverRemoteLibrariesInput {
					device_id: device.id
				}
			);
			print_output!(ctx, &out, print_discovered_libraries);
		}
		NetworkSyncCmd::Setup(args) => {
			let device = resolve_device(ctx, &args.device).await?;
			let libraries: Vec<LibraryInfo> = execute_core_query!(
				ctx,
				ListLibrariesInput {
					include_stats: false
				}
			);
			let library = resolve_library(&libraries, args.library.as_deref(), ctx.library_id)?;
			let remote = match args.action {
				NetworkSyncAction::Share => None,
				NetworkSyncAction::Join => {
					let Some(wanted) = args.remote_library.as_deref() else {
						bail!("--remote-library is required with --action join");
					};
					let found: DiscoverRemoteLibrariesOutput = execute_core_query!(
						ctx,
						DiscoverRemoteLibrariesInput {
							device_id: device.id
						}
					);
					Some(resolve_remote_library(&found.libraries, wanted)?)
				}
			};
			let local_device_id = daemon_device_id(ctx).await?;
			let input = setup_input(&args, local_device_id, &device, library, remote.as_ref());
			let out: LibrarySyncSetupOutput = execute_core_action!(ctx, input);
			print_output!(ctx, &out, |o: &LibrarySyncSetupOutput| {
				if o.success {
					println!(
						"Library {} now syncs with {}",
						o.local_library_id, device.name
					);
					if let Some(remote) = o.remote_library_id {
						println!("Remote library: {remote}");
					}
				} else {
					println!("Sync setup failed");
				}
				println!("{}", o.message);
			});
		}
	}
	Ok(())
}

/// Builds the same input the desktop's sync setup dialog sends.
///
/// The leader device is deprecated in the core but still required, and the dialog always
/// sends this device, so the command does too.
pub fn setup_input(
	args: &NetworkSyncSetupArgs,
	local_device_id: Uuid,
	device: &PairedDeviceInfo,
	library: &LibraryInfo,
	remote: Option<&RemoteLibraryInfo>,
) -> LibrarySyncSetupInput {
	let action = match remote {
		Some(remote) => LibrarySyncAction::JoinRemoteLibrary {
			remote_library_id: remote.id,
			remote_library_name: args.name.clone().unwrap_or_else(|| remote.name.clone()),
		},
		None => LibrarySyncAction::ShareLocalLibrary {
			library_name: args.name.clone().unwrap_or_else(|| library.name.clone()),
		},
	};
	LibrarySyncSetupInput {
		local_device_id,
		remote_device_id: device.id,
		local_library_id: library.id,
		remote_library_id: remote.map(|r| r.id),
		action,
		leader_device_id: local_device_id,
	}
}

/// Finds a paired device by ID or by name, ignoring case.
pub async fn resolve_device(ctx: &Context, wanted: &str) -> Result<PairedDeviceInfo> {
	let out: ListPairedDevicesOutput = execute_core_query!(
		ctx,
		ListPairedDevicesInput {
			connected_only: false
		}
	);
	pick_device(out.devices, wanted)
}

pub fn pick_device(devices: Vec<PairedDeviceInfo>, wanted: &str) -> Result<PairedDeviceInfo> {
	let id = Uuid::parse_str(wanted).ok();
	let mut matches: Vec<PairedDeviceInfo> = devices
		.into_iter()
		.filter(|d| Some(d.id) == id || d.name.eq_ignore_ascii_case(wanted))
		.collect();
	match matches.len() {
		0 => bail!("No paired device matches '{wanted}'. See `wing network devices`."),
		1 => Ok(matches.remove(0)),
		n => bail!("{n} paired devices are named '{wanted}'. Use the device ID instead."),
	}
}

/// Picks a local library by ID or name, or the current library when none is given.
pub fn resolve_library<'a>(
	libraries: &'a [LibraryInfo],
	wanted: Option<&str>,
	current: Option<Uuid>,
) -> Result<&'a LibraryInfo> {
	let Some(wanted) = wanted else {
		let Some(current) = current else {
			bail!("No current library. Pass --library or run `wing library switch`.");
		};
		return libraries
			.iter()
			.find(|l| l.id == current)
			.ok_or_else(|| anyhow::anyhow!("The current library {current} no longer exists"));
	};
	let id = Uuid::parse_str(wanted).ok();
	let matches: Vec<&LibraryInfo> = libraries
		.iter()
		.filter(|l| Some(l.id) == id || l.name.eq_ignore_ascii_case(wanted))
		.collect();
	match matches.as_slice() {
		[] => bail!("No library matches '{wanted}'. See `wing library list`."),
		[one] => Ok(one),
		_ => bail!("Several libraries are named '{wanted}'. Use the library ID instead."),
	}
}

pub fn resolve_remote_library(
	libraries: &[RemoteLibraryInfo],
	wanted: &str,
) -> Result<RemoteLibraryInfo> {
	let id = Uuid::parse_str(wanted).ok();
	let matches: Vec<&RemoteLibraryInfo> = libraries
		.iter()
		.filter(|l| Some(l.id) == id || l.name.eq_ignore_ascii_case(wanted))
		.collect();
	match matches.as_slice() {
		[] => bail!(
			"The device has no library matching '{wanted}'. See `wing network sync libraries`."
		),
		[one] => Ok((*one).clone()),
		_ => {
			bail!("The device has several libraries named '{wanted}'. Use the library ID instead.")
		}
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use clap::Parser;

	#[derive(Parser)]
	struct Cli {
		#[command(subcommand)]
		cmd: NetworkSyncCmd,
	}

	fn device(name: &str) -> PairedDeviceInfo {
		PairedDeviceInfo {
			id: Uuid::new_v4(),
			name: name.into(),
			device_type: "phone".into(),
			os_version: "iOS".into(),
			app_version: "3".into(),
			is_connected: true,
			last_seen: wing_core::timestamp::Timestamp::now(),
			known_there: Some(true),
			health: Default::default(),
			connection_method: None,
			latency_ms: None,
		}
	}

	fn library(name: &str) -> LibraryInfo {
		LibraryInfo {
			id: Uuid::new_v4(),
			name: name.into(),
			path: "fixture".into(),
			stats: None,
		}
	}

	fn setup(args: &[&str]) -> NetworkSyncSetupArgs {
		let mut argv = vec!["wing", "setup"];
		argv.extend_from_slice(args);
		match Cli::try_parse_from(argv).unwrap().cmd {
			NetworkSyncCmd::Setup(args) => args,
			other => panic!("parsed {other:?}"),
		}
	}

	#[test]
	fn setup_defaults_to_sharing_the_current_library() {
		let args = setup(&["iPhone"]);
		assert_eq!(args.device, "iPhone");
		assert_eq!(args.action, NetworkSyncAction::Share);
		assert!(args.library.is_none() && args.remote_library.is_none());
	}

	#[test]
	fn setup_accepts_only_share_and_join() {
		let args = setup(&["phone", "--action", "join", "--remote-library", "Photos"]);
		assert_eq!(args.action, NetworkSyncAction::Join);
		assert!(Cli::try_parse_from(["wing", "setup", "phone", "--action", "merge"]).is_err());
		assert!(Cli::try_parse_from(["wing", "setup"]).is_err());
		assert!(Cli::try_parse_from(["wing", "libraries"]).is_err());
	}

	#[test]
	fn share_uses_the_library_name_and_this_device_as_leader() {
		let local = Uuid::new_v4();
		let phone = device("iPhone");
		let lib = library("Photos");
		let input = setup_input(&setup(&["iPhone"]), local, &phone, &lib, None);
		assert_eq!(input.local_device_id, local);
		assert_eq!(input.leader_device_id, local);
		assert_eq!(input.remote_device_id, phone.id);
		assert_eq!(input.local_library_id, lib.id);
		assert!(input.remote_library_id.is_none());
		assert!(matches!(
			input.action,
			LibrarySyncAction::ShareLocalLibrary { ref library_name } if library_name == "Photos"
		));

		let named = setup_input(
			&setup(&["iPhone", "--name", "Shared"]),
			local,
			&phone,
			&lib,
			None,
		);
		assert!(matches!(
			named.action,
			LibrarySyncAction::ShareLocalLibrary { ref library_name } if library_name == "Shared"
		));
	}

	#[test]
	fn device_lookup_takes_an_id_or_a_name() {
		let phone = device("iPhone");
		let id = phone.id;
		let devices = vec![phone, device("Laptop")];
		assert_eq!(pick_device(devices.clone(), "iphone").unwrap().id, id);
		assert_eq!(
			pick_device(devices.clone(), &id.to_string()).unwrap().id,
			id
		);
		assert!(pick_device(devices.clone(), "tablet")
			.unwrap_err()
			.to_string()
			.contains("No paired device"));
		let twins = vec![device("Phone"), device("phone")];
		assert!(pick_device(twins, "PHONE")
			.unwrap_err()
			.to_string()
			.contains("Use the device ID"));
	}

	#[test]
	fn library_lookup_falls_back_to_the_current_library() {
		let libs = vec![library("Photos"), library("Work")];
		let work = libs[1].id;
		assert_eq!(resolve_library(&libs, None, Some(work)).unwrap().id, work);
		assert_eq!(
			resolve_library(&libs, Some("photos"), None).unwrap().name,
			"Photos"
		);
		assert_eq!(
			resolve_library(&libs, Some(&work.to_string()), None)
				.unwrap()
				.id,
			work
		);
		assert!(resolve_library(&libs, None, None).is_err());
		assert!(resolve_library(&libs, None, Some(Uuid::new_v4())).is_err());
		assert!(resolve_library(&libs, Some("Music"), None).is_err());
		let twins = vec![library("A"), library("a")];
		assert!(resolve_library(&twins, Some("a"), None).is_err());
	}
}
