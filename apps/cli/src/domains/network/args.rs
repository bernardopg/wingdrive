use std::path::PathBuf;

use clap::{Args, Subcommand};
use uuid::Uuid;

use wing_core::ops::network::{
	pair::{
		cancel::input::PairCancelInput, confirm_proxy::PairConfirmProxyInput,
		generate::input::PairGenerateInput, join::input::PairJoinInput, vouch::PairVouchInput,
	},
	revoke::input::DeviceRevokeInput,
	wingdrop::{WingdropRespondInput, WingdropSendInput},
};

use wing_core::timestamp::Timestamp;

use super::wait::{WaitArgs, EXIT_CODES};
use crate::domains::file::args::local_path;

#[derive(Subcommand, Debug)]
pub enum PairCmd {
	/// Generate a pairing code (initiator)
	Generate {},
	/// Join using a pairing code (joiner)
	Join {
		/// Pairing code (12 words or JSON). If not provided, enters interactive mode.
		code: Option<String>,
		/// Node ID for remote pairing via pkarr (optional - enables relay path)
		#[arg(long)]
		node_id: Option<String>,
	},
	/// Show pairing sessions
	Status,
	/// Cancel a pairing session
	Cancel { session_id: Uuid },
	/// Vouch for a newly paired device so your other devices trust it too
	Vouch {
		/// Pairing session of the new device
		session_id: Uuid,
		/// Paired devices that should trust it
		#[arg(required = true)]
		devices: Vec<Uuid>,
	},
	/// Show who vouched for a device in a pairing session, and their answers
	Vouching { session_id: Uuid },
	/// Accept or reject a device another paired device vouched for
	Confirm {
		session_id: Uuid,
		/// Reject the device instead of accepting it
		#[arg(long)]
		reject: bool,
	},
}

impl PairCmd {
	pub fn to_generate_input(&self) -> Option<PairGenerateInput> {
		match self {
			Self::Generate {} => Some(PairGenerateInput {}),
			_ => None,
		}
	}

	pub fn to_join_input(&self) -> Option<PairJoinInput> {
		match self {
			Self::Join { code, node_id } => {
				// Code is required for non-interactive mode
				let code = code.as_ref()?.clone();

				// If node_id provided via CLI, wrap in QR JSON format for remote pairing
				let code = if let Some(node_id) = node_id {
					if code.trim().starts_with('{') {
						// Already JSON, just use it
						code
					} else {
						// Plain words + node_id - construct QR JSON format (v2)
						serde_json::json!({
							"version": 2,
							"words": code,
							"node_id": node_id,
						})
						.to_string()
					}
				} else {
					code
				};

				Some(PairJoinInput {
					code,
					node_id: node_id.clone(),
				})
			}
			_ => None,
		}
	}

	pub fn to_vouch_input(&self) -> Option<PairVouchInput> {
		match self {
			Self::Vouch {
				session_id,
				devices,
			} => Some(PairVouchInput {
				session_id: *session_id,
				target_device_ids: devices.clone(),
			}),
			_ => None,
		}
	}

	pub fn to_confirm_input(&self) -> Option<PairConfirmProxyInput> {
		match self {
			Self::Confirm { session_id, reject } => Some(PairConfirmProxyInput {
				session_id: *session_id,
				accepted: !reject,
			}),
			_ => None,
		}
	}

	pub fn to_cancel_input(&self) -> Option<PairCancelInput> {
		match self {
			Self::Cancel { session_id } => Some(PairCancelInput {
				session_id: *session_id,
			}),
			_ => None,
		}
	}
}

#[derive(Subcommand, Debug)]
pub enum WingdropCmd {
	/// Send files or folders to a paired device; it has to accept them
	#[command(after_help = EXIT_CODES)]
	Send(WingdropSendArgs),
	/// List the drops going on in both directions, then those that ended
	List(WingdropListArgs),
	/// List offers waiting for an answer on this device
	Pending,
	/// Accept an offer; files land in the Wingdrop folder
	Accept(WingdropAcceptArgs),
	/// Decline an offer
	Decline { drop_id: Uuid },
	/// Stop a drop this device is receiving or sending
	Cancel { drop_id: Uuid },
	/// List drops waiting, arriving and recently ended on this device
	Incoming,
	/// List drops this device is sending and the last ones that ended
	Outgoing,
	/// List drops that ended, newest first, or the files of one of them
	History(WingdropHistoryArgs),
	/// Forget the drops that ended. Their files stay where they are
	ClearHistory {
		/// Only this drop
		drop_id: Option<Uuid>,
		#[arg(long, short = 'y')]
		yes: bool,
	},
	/// Offer again what a drop from this device did not deliver
	#[command(after_help = EXIT_CODES)]
	Retry {
		drop_id: Uuid,
		#[command(flatten)]
		wait: WaitArgs,
	},
	/// List paired devices and which have permission to skip the prompt
	Peers,
	/// List the devices that have permission to skip the prompt
	Trusted,
	/// Let one paired device skip the prompt, until `untrust` or until the
	/// devices are unpaired
	Trust {
		/// Name or ID of a paired device
		device: String,
		/// Do not ask. Needed without a terminal
		#[arg(long, short = 'y')]
		yes: bool,
	},
	/// Remove the permission of one device, which has to ask again
	Untrust {
		/// Name or ID of a paired device
		device: String,
	},
}

#[derive(Args, Debug, Clone)]
pub struct WingdropSendArgs {
	/// Name or ID of a paired device (see `wing network wingdrop peers`)
	pub device: String,
	/// Files or folders to send
	#[arg(required = true)]
	pub paths: Vec<String>,
	#[command(flatten)]
	pub wait: WaitArgs,
}

#[derive(Args, Debug, Clone)]
pub struct WingdropAcceptArgs {
	pub drop_id: Uuid,
	/// Folder for the files of this drop, created when it does not exist. The
	/// daemon checks it, on the device it runs on
	#[arg(long, value_name = "FOLDER")]
	pub to: Option<PathBuf>,
}

impl From<WingdropAcceptArgs> for WingdropRespondInput {
	fn from(args: WingdropAcceptArgs) -> Self {
		Self {
			drop_id: args.drop_id,
			accept: true,
			// Relative to the shell's folder, not to the daemon's.
			destination: args
				.to
				.map(|folder| std::path::absolute(&folder).unwrap_or(folder)),
		}
	}
}

#[derive(Args, Debug, Clone)]
pub struct WingdropListArgs {
	/// Only drops that wait, move or are paused
	#[arg(long, conflicts_with = "limit")]
	pub active: bool,
	/// How many drops that ended, at most 500
	#[arg(long, default_value_t = 50)]
	pub limit: u32,
}

#[derive(Args, Debug, Clone)]
pub struct WingdropHistoryArgs {
	/// Show each file of this drop, those that did not arrive first
	pub drop_id: Option<Uuid>,
	/// Only drops from and to this device, by name or ID
	#[arg(long, conflicts_with = "drop_id")]
	pub device: Option<String>,
	/// Only drops that ended before this time, as printed with `--format json`
	#[arg(long, value_name = "TIME", conflicts_with = "drop_id")]
	pub before: Option<Timestamp>,
	/// How many drops, at most 500, or files, at most 1000
	#[arg(long, default_value_t = 50)]
	pub limit: u32,
}

impl WingdropSendArgs {
	/// What to send to the device that `device` turned out to be.
	pub fn into_input(self, device_id: Uuid) -> WingdropSendInput {
		// Same rules as the file commands: relative paths mean the shell's
		// folder, not the daemon's, and `local://<device>/...` stays remote.
		let paths = self
			.paths
			.into_iter()
			.map(PathBuf::from)
			.map(local_path)
			.collect();
		WingdropSendInput { device_id, paths }
	}
}

#[derive(Args, Debug)]
pub struct RevokeArgs {
	pub device_id: Uuid,
	#[arg(long, short = 'y', default_value_t = false)]
	pub yes: bool,
}

impl From<RevokeArgs> for DeviceRevokeInput {
	fn from(args: RevokeArgs) -> Self {
		Self {
			device_id: args.device_id,
			remove_from_library: false,
		}
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use clap::Parser;
	use wing_core::domain::addressing::WingPath;

	#[derive(Parser)]
	struct SendCli {
		#[command(flatten)]
		args: WingdropSendArgs,
	}
	#[derive(Parser)]
	struct RevokeCli {
		#[command(flatten)]
		args: RevokeArgs,
	}
	const DEVICE: &str = "550e8400-e29b-41d4-a716-446655440000";

	#[test]
	fn pairing_generate_only_converts_generate_command() {
		assert!(PairCmd::Generate {}.to_generate_input().is_some());
		assert!(PairCmd::Status.to_generate_input().is_none());
	}
	#[test]
	fn pairing_without_code_enters_interactive_mode() {
		assert!(PairCmd::Join {
			code: None,
			node_id: None
		}
		.to_join_input()
		.is_none());
	}
	#[test]
	fn pairing_plain_code_without_node_is_preserved() {
		let input = PairCmd::Join {
			code: Some("one two".into()),
			node_id: None,
		}
		.to_join_input()
		.unwrap();
		assert_eq!(input.code, "one two");
		assert!(input.node_id.is_none());
	}
	#[test]
	fn pairing_node_wraps_words_in_json() {
		let input = PairCmd::Join {
			code: Some("one two".into()),
			node_id: Some("node".into()),
		}
		.to_join_input()
		.unwrap();
		let json: serde_json::Value = serde_json::from_str(&input.code).unwrap();
		assert_eq!(json["version"], 2);
		assert_eq!(json["words"], "one two");
		assert_eq!(json["node_id"], "node");
		assert_eq!(input.node_id.as_deref(), Some("node"));
	}
	#[test]
	fn pairing_json_is_not_wrapped_twice() {
		let code = "  {\"version\":2}";
		let input = PairCmd::Join {
			code: Some(code.into()),
			node_id: Some("node".into()),
		}
		.to_join_input()
		.unwrap();
		assert_eq!(input.code, code);
	}
	#[test]
	fn pairing_cancel_preserves_session() {
		let id = Uuid::parse_str(DEVICE).unwrap();
		assert_eq!(
			PairCmd::Cancel { session_id: id }
				.to_cancel_input()
				.unwrap()
				.session_id,
			id
		);
		assert!(PairCmd::Status.to_cancel_input().is_none());
	}
	#[derive(Parser)]
	struct PairCli {
		#[command(subcommand)]
		cmd: PairCmd,
	}

	#[test]
	fn vouch_needs_a_session_and_at_least_one_device() {
		let cmd = PairCli::try_parse_from(["wing", "vouch", DEVICE, DEVICE])
			.unwrap()
			.cmd;
		let input = cmd.to_vouch_input().unwrap();
		assert_eq!(input.session_id.to_string(), DEVICE);
		assert_eq!(input.target_device_ids.len(), 1);
		assert!(PairCmd::Status.to_vouch_input().is_none());
		assert!(PairCli::try_parse_from(["wing", "vouch", DEVICE]).is_err());
	}

	#[test]
	fn confirm_accepts_unless_told_to_reject() {
		let accept = PairCli::try_parse_from(["wing", "confirm", DEVICE])
			.unwrap()
			.cmd;
		assert!(accept.to_confirm_input().unwrap().accepted);
		let reject = PairCli::try_parse_from(["wing", "confirm", DEVICE, "--reject"])
			.unwrap()
			.cmd;
		assert!(!reject.to_confirm_input().unwrap().accepted);
		assert!(PairCmd::Status.to_confirm_input().is_none());
	}

	#[test]
	fn wingdrop_relative_path_is_resolved_before_sending() {
		let args = SendCli::try_parse_from([
			"wing",
			DEVICE,
			"relative-file",
			"local://other-device/folder/file",
		])
		.unwrap()
		.args;
		assert_eq!(args.device, DEVICE);
		let input = args.into_input(Uuid::nil());
		assert!(input.device_id.is_nil());
		assert_eq!(
			input.paths[0].as_local_path().unwrap(),
			std::path::absolute("relative-file").unwrap()
		);
		assert!(
			matches!(&input.paths[1], WingPath::Physical { device_slug, .. } if device_slug == "other-device")
		);
	}
	#[test]
	fn wingdrop_requires_a_path_and_waits_only_when_told() {
		assert!(SendCli::try_parse_from(["wing", DEVICE]).is_err());
		for alone in [
			&["--timeout", "5m"] as &[&str],
			&["--cancel-on-interrupt"],
			&["--wait", "--timeout", "5"],
		] {
			let args = ["wing", "Phone", "file"].iter().chain(alone);
			assert!(SendCli::try_parse_from(args).is_err(), "{alone:?}");
		}
		let args = ["wing", "Phone", "file", "--wait", "--timeout", "5m"];
		assert!(SendCli::try_parse_from(args).is_ok());
	}

	#[test]
	fn a_folder_for_a_drop_is_relative_to_the_shell() {
		let input = |to: Option<&str>| {
			WingdropRespondInput::from(WingdropAcceptArgs {
				drop_id: Uuid::nil(),
				to: to.map(PathBuf::from),
			})
		};
		assert_eq!(input(None).destination, None);
		assert_eq!(
			input(Some("inbox")).destination,
			Some(std::path::absolute("inbox").unwrap())
		);
	}
	#[test]
	fn revoke_keeps_device_without_removing_library() {
		let args = RevokeCli::try_parse_from(["wing", DEVICE, "--yes"])
			.unwrap()
			.args;
		assert!(args.yes);
		let input: DeviceRevokeInput = args.into();
		assert_eq!(input.device_id, Uuid::parse_str(DEVICE).unwrap());
		assert!(!input.remove_from_library);
	}
	#[test]
	fn revoke_requires_valid_uuid() {
		assert!(RevokeCli::try_parse_from(["wing", "not-a-uuid"]).is_err());
	}
}
