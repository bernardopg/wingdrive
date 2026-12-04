mod args;

use anyhow::Result;
use clap::Subcommand;

use crate::context::Context;
use crate::util::prelude::*;

use wing_core::ops::devices::{
	list::{output::LibraryDeviceInfo, query::ListLibraryDevicesInput},
	UpdateDeviceOutput,
};
use wing_core::ops::network::revoke::{input::DeviceRevokeInput, output::DeviceRevokeOutput};

use self::args::*;

#[derive(Subcommand, Debug)]
pub enum DevicesCmd {
	/// List devices from library database
	List(DevicesListArgs),
	/// Rename this device or change its slug
	Rename(DevicesRenameArgs),
	/// Remove another device from every open library, with its locations, entries and volumes.
	/// The other devices of the library remove it too. Also unpairs it
	Remove(DevicesRemoveArgs),
}

pub async fn run(ctx: &Context, cmd: DevicesCmd) -> Result<()> {
	match cmd {
		DevicesCmd::List(args) => {
			let devices: Vec<LibraryDeviceInfo> = execute_query!(ctx, args.to_input());
			print_output!(ctx, &devices, |devs: &Vec<LibraryDeviceInfo>| {
				if devs.is_empty() {
					println!("No devices found in library database");
					return;
				}

				println!("Devices in library database:");
				println!("");

				for d in devs {
					let status = if d.is_current {
						"*CURRENT*"
					} else if d.is_online {
						"online"
					} else {
						"offline"
					};

					println!("- {} {} ({})", d.id, d.name, status);
					println!("  OS: {} {}", d.os, d.os_version.as_deref().unwrap_or(""));
					if let Some(model) = &d.hardware_model {
						println!("  Hardware: {}", model);
					}
					println!("  Last seen: {}", d.last_seen_at);
					println!("  Created: {}", d.created_at);

					if args.detailed && !d.network_addresses.is_empty() {
						println!("  Network addresses:");
						for addr in &d.network_addresses {
							println!("    {}", addr);
						}
					}

					if args.detailed && !d.capabilities.is_null() {
						println!("  Capabilities: {}", d.capabilities);
					}

					println!("");
				}
			});
		}
		DevicesCmd::Remove(args) => {
			confirm_or_abort(
				&format!(
					"Remove device {} and its locations from every library? Its files stay on that device.",
					args.device_id
				),
				args.yes,
			)?;
			let input = DeviceRevokeInput {
				device_id: args.device_id,
				remove_from_library: true,
			};
			let out: DeviceRevokeOutput = execute_core_action!(ctx, input);
			print_output!(ctx, &out, |_o: &DeviceRevokeOutput| {
				println!("Removed {} from the library", args.device_id);
			});
		}
		DevicesCmd::Rename(args) => {
			let out: UpdateDeviceOutput = execute_core_action!(ctx, args.to_input()?);
			print_output!(ctx, &out, |o: &UpdateDeviceOutput| {
				println!("This device is now {} ({})", o.name, o.slug);
			});
		}
	}
	Ok(())
}
