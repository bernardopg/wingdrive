use clap::Args;

use wing_core::ops::devices::{list::query::ListLibraryDevicesInput, UpdateDeviceInput};

#[derive(Args, Debug, Clone)]
pub struct DevicesListArgs {
	/// Include offline devices
	#[arg(long, default_value_t = true)]
	pub include_offline: bool,

	/// Include detailed information (capabilities, network addresses, etc.)
	#[arg(long, default_value_t = false)]
	pub detailed: bool,

	/// Show paired network devices in addition to library devices
	#[arg(long, default_value_t = false)]
	pub show_paired: bool,
}

impl DevicesListArgs {
	pub fn to_input(&self) -> ListLibraryDevicesInput {
		ListLibraryDevicesInput {
			include_offline: self.include_offline,
			include_details: self.detailed,
			show_paired: self.show_paired,
		}
	}
}

#[derive(Args, Debug, Clone)]
pub struct DevicesRemoveArgs {
	/// Device ID, as `wing devices list` shows it
	pub device_id: uuid::Uuid,
	/// Do not ask for confirmation
	#[arg(long, short = 'y')]
	pub yes: bool,
}

#[derive(Args, Debug, Clone)]
pub struct DevicesRenameArgs {
	/// New name for this device
	pub name: Option<String>,
	/// New slug, the device part of `local://<slug>/...` paths
	#[arg(long)]
	pub slug: Option<String>,
}

impl DevicesRenameArgs {
	pub fn to_input(&self) -> anyhow::Result<UpdateDeviceInput> {
		if self.name.is_none() && self.slug.is_none() {
			anyhow::bail!("Pass a new name, --slug, or both");
		}
		Ok(UpdateDeviceInput {
			name: self.name.clone(),
			slug: self.slug.clone(),
		})
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use clap::Parser;

	#[derive(Parser)]
	struct Cli {
		#[command(flatten)]
		args: DevicesRenameArgs,
	}

	fn parse(args: &[&str]) -> DevicesRenameArgs {
		let mut argv = vec!["rename"];
		argv.extend_from_slice(args);
		Cli::try_parse_from(argv).unwrap().args
	}

	#[test]
	fn rename_sends_only_what_was_given() {
		let input = parse(&["Desk"]).to_input().unwrap();
		assert_eq!(input.name.as_deref(), Some("Desk"));
		assert!(input.slug.is_none());
		let input = parse(&["--slug", "desk"]).to_input().unwrap();
		assert!(input.name.is_none());
		assert_eq!(input.slug.as_deref(), Some("desk"));
		assert!(parse(&[]).to_input().is_err());
	}
}
