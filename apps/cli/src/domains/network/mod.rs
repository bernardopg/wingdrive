mod args;
mod device;
mod health;
pub mod nearby;
pub mod sync;
pub mod wait;

pub use args::PairCmd;
pub use sync::resolve_library;

use anyhow::Result;
use clap::Subcommand;

use crate::util::prelude::*;

use crate::context::Context;
use wing_core::ops::config::app::{get::AppConfigOutput, GetAppConfigQueryInput};
use wing_core::ops::network::{
	devices::{output::ListPairedDevicesOutput, query::ListPairedDevicesInput},
	pair::{
		cancel::output::PairCancelOutput,
		generate::output::PairGenerateOutput,
		join::output::PairJoinOutput,
		status::{output::PairStatusOutput, query::PairStatusQuery},
	},
	pair::{
		confirm_proxy::PairConfirmProxyOutput,
		vouch::PairVouchOutput,
		vouching_session::{VouchingSessionInput, VouchingSessionOutput},
	},
	revoke::output::DeviceRevokeOutput,
	start::{NetworkStartInput, NetworkStartOutput},
	status::NetworkStatusQuery,
	stop::{NetworkStopInput, NetworkStopOutput},
	wingdrop::{
		WingdropCancelInput, WingdropCancelOutput, WingdropClearHistoryInput,
		WingdropClearHistoryOutput, WingdropHistoryFilesInput, WingdropHistoryInput,
		WingdropIncomingInput, WingdropOutgoingInput, WingdropPeer, WingdropPeersInput,
		WingdropPendingInput, WingdropRespondInput, WingdropRespondOutput, WingdropRetryInput,
		WingdropRetryOutput, WingdropSendOutput, WingdropTrustInput,
	},
	DeviceRevokeInput,
};
use wing_core::service::network::device::ReceivingState;
use wing_core::service::wingdrop::{
	history::{
		WingdropDirection, WingdropHistoryEntry, WingdropHistoryFiles, WingdropHistoryPage,
		WingdropResult,
	},
	WingdropCause, WingdropFolder, WingdropIncoming, WingdropIncomingState, WingdropOffer,
	WingdropOutgoing, WingdropOutgoingState,
};

use self::args::*;
use self::wait::{Sent, Wait};
use crate::domains::settings::REVIEW_SENDERS_NOTE;
use crate::util::confirm::{confirm_on_terminal, confirm_or_abort};

/// The ID of a paired device, from its name or its ID.
pub async fn find_paired_device(ctx: &Context, wanted: &str) -> Result<uuid::Uuid> {
	device::find_id(ctx, wanted).await
}

#[derive(Subcommand, Debug)]
pub enum NetworkCmd {
	/// Show networking status
	Status,
	/// Start networking on the daemon
	Start,
	/// Stop networking on the daemon
	Stop,
	/// Pairing commands
	#[command(subcommand)]
	Pair(PairCmd),
	/// List paired devices
	Devices {
		/// Show only connected devices
		#[arg(long)]
		connected: bool,
	},
	/// Revoke a paired device
	Revoke(RevokeArgs),
	/// Share a library with a paired device
	#[command(subcommand)]
	Sync(sync::NetworkSyncCmd),
	/// Send files to a paired device, or answer offers from one
	#[command(subcommand)]
	Wingdrop(WingdropCmd),
	/// Exchange one file on a private LAN without pairing or a daemon
	#[command(subcommand)]
	Nearby(nearby::Nearby),
}

pub async fn run(ctx: &Context, cmd: NetworkCmd) -> Result<()> {
	match cmd {
		NetworkCmd::Status => {
			let status: wing_core::ops::network::status::NetworkStatus = execute_core_query!(
				ctx,
				wing_core::ops::network::status::query::NetworkStatusQueryInput
			);
			print_output!(
				ctx,
				&status,
				|s: &wing_core::ops::network::status::NetworkStatus| {
					println!(
						"Networking: {}",
						if s.running { "running" } else { "stopped" }
					);
					if let Some(id) = s.node_id.clone() {
						println!("Node ID: {}", id);
					}
					if !s.addresses.is_empty() {
						println!("Addresses:");
						for a in s.addresses.clone() {
							println!("  {}", a);
						}
					}
					println!(
						"Paired: {} | Connected: {}",
						s.paired_devices, s.connected_devices
					);
				}
			);
		}
		NetworkCmd::Start => {
			let out: NetworkStartOutput = execute_core_action!(ctx, NetworkStartInput {});
			print_output!(ctx, &out, |o: &NetworkStartOutput| {
				println!(
					"Networking {}",
					if o.started {
						"started"
					} else {
						"did not start"
					}
				);
			});
		}
		NetworkCmd::Stop => {
			let out: NetworkStopOutput = execute_core_action!(ctx, NetworkStopInput {});
			print_output!(ctx, &out, |o: &NetworkStopOutput| {
				println!(
					"Networking {}",
					if o.stopped {
						"stopped"
					} else {
						"was not running"
					}
				);
			});
		}
		NetworkCmd::Sync(cmd) => sync::run(ctx, cmd).await?,
		NetworkCmd::Pair(pc) => match pc {
			PairCmd::Generate { .. } => {
				let input = pc.to_generate_input().unwrap();
				let out: PairGenerateOutput = execute_action!(ctx, input);
				print_output!(ctx, &out, |o: &PairGenerateOutput| {
					// Show QR code for remote pairing (includes NodeId and relay URL)
					println!("Scan this QR code with your mobile app for remote pairing:");
					println!("┌─────────────────────────────────────────────────────────┐");
					if let Err(e) = qr2term::print_qr(&o.qr_json) {
						println!("Failed to generate QR code: {}", e);
					}
					println!("└─────────────────────────────────────────────────────────┘");
					println!();

					// Show raw QR JSON for debugging
					println!("QR Code JSON (for debugging):");
					println!("   {}", o.qr_json);
					println!();

					// Also show words for manual entry (local pairing)
					println!("Or type these words manually for local pairing:");
					println!("   {}", o.code);

					println!();
					println!("Session: {}", o.session_id);
					println!("Expires at: {}", o.expires_at);
				});
			}
			PairCmd::Join {
				ref code,
				ref node_id,
			} => {
				// Check if we should run interactive mode
				let input = if let Some(input) = pc.to_join_input() {
					// Non-interactive: code and possibly flags were provided
					input
				} else {
					// Interactive mode: no code provided, enter interactive flow
					run_interactive_pair_join(ctx, code.as_deref()).await?
				};

				let out: PairJoinOutput = execute_action!(ctx, input);
				print_output!(ctx, &out, |o: &PairJoinOutput| {
					println!("Paired with {} ({})", o.device_name, o.paired_device_id);
				});
			}
			PairCmd::Status => {
				let out: PairStatusOutput = execute_core_query!(
					ctx,
					wing_core::ops::network::pair::status::query::PairStatusQueryInput
				);
				print_output!(ctx, &out, |o: &PairStatusOutput| {
					if o.sessions.is_empty() {
						println!("No pairing sessions");
						return;
					}
					for s in o.sessions.clone() {
						println!("- {} {:?} remote={:?}", s.id, s.state, s.remote_device_id);
					}
				});
			}
			PairCmd::Vouch { .. } => {
				let out: PairVouchOutput = execute_core_action!(ctx, pc.to_vouch_input().unwrap());
				print_output!(ctx, &out, |o: &PairVouchOutput| {
					if o.success {
						println!(
							"Vouched; {} device(s) still have to answer",
							o.pending_count
						);
					} else {
						println!("Vouching failed");
					}
				});
			}
			PairCmd::Vouching { session_id } => {
				let out: VouchingSessionOutput =
					execute_core_query!(ctx, VouchingSessionInput { session_id });
				print_output!(ctx, &out, |o: &VouchingSessionOutput| {
					let Some(s) = &o.session else {
						println!("No vouching session {session_id}");
						return;
					};
					println!(
						"{} ({}) {:?}",
						s.vouchee_device_name, s.vouchee_device_id, s.state
					);
					for v in &s.vouches {
						println!(
							"- {} {:?}{}",
							v.device_name,
							v.status,
							v.reason
								.as_deref()
								.map(|r| format!(": {r}"))
								.unwrap_or_default()
						);
					}
				});
			}
			PairCmd::Confirm { .. } => {
				let input = pc.to_confirm_input().unwrap();
				let accepted = input.accepted;
				let out: PairConfirmProxyOutput = execute_core_action!(ctx, input);
				print_output!(ctx, &out, |o: &PairConfirmProxyOutput| {
					match (&o.error, accepted) {
						(Some(error), _) => println!("Failed: {error}"),
						(None, true) => println!("Device accepted"),
						(None, false) => println!("Device rejected"),
					}
				});
			}
			PairCmd::Cancel { .. } => {
				let input = pc.to_cancel_input().unwrap();
				let out: PairCancelOutput = execute_action!(ctx, input);
				print_output!(ctx, &out, |o: &PairCancelOutput| {
					println!("Cancelled: {}", o.cancelled);
				});
			}
		},
		NetworkCmd::Devices { connected } => {
			let input = ListPairedDevicesInput {
				connected_only: connected,
			};
			let out: ListPairedDevicesOutput = execute_core_query!(ctx, input);
			print_output!(ctx, &out, |o: &ListPairedDevicesOutput| {
				for caller in &o.unpaired_callers {
					println!(
						"A device that calls itself \"{}\" is paired with this one, which has no record of it. Pair them again with `wing network pair generate`, or unpair this device there.",
						caller.name
					);
				}
				if o.devices.is_empty() {
					println!("No paired devices");
					return;
				}
				println!(
					"Paired Devices ({} total, {} connected):",
					o.total, o.connected
				);
				println!("─────────────────────────────────────────────────────");
				for device in &o.devices {
					println!();
					println!("  Name: {}", device.name);
					println!("  ID: {}", device.id);
					println!("  Type: {}", device.device_type);
					println!("  OS Version: {}", device.os_version);
					println!("  App Version: {}", device.app_version);
					println!("  Status: {}", health::status(device));
					for line in health::reasons(device) {
						println!("  {line}");
					}
					println!(
						"  Last Seen: {}",
						device.last_seen.format("%Y-%m-%d %H:%M:%S")
					);
				}
			});
		}
		NetworkCmd::Revoke(args) => {
			confirm_or_abort(
				&format!(
					"This will revoke device {} and remove pairing. Continue?",
					args.device_id
				),
				args.yes,
			)?;
			let input: DeviceRevokeInput = args.into();
			let out: DeviceRevokeOutput = execute_action!(ctx, input);
			print_output!(ctx, &out, |o: &DeviceRevokeOutput| {
				println!("Revoked: {}", o.revoked);
				if o.peer_notified {
					println!("The device dropped the pairing on its side.");
				} else {
					println!(
						"The device could not be told. It drops the pairing when it connects again."
					);
				}
			});
		}
		NetworkCmd::Nearby(cmd) => {
			nearby::run(
				cmd,
				matches!(ctx.format, crate::context::OutputFormat::Json),
			)
			.await?
		}
		NetworkCmd::Wingdrop(cmd) => run_wingdrop(ctx, cmd).await?,
	}
	Ok(())
}

async fn run_wingdrop(ctx: &Context, cmd: WingdropCmd) -> Result<()> {
	match cmd {
		WingdropCmd::Send(args) => {
			let device_id = device::find_id(ctx, &args.device).await?;
			let wait = Wait::new(ctx, args.wait.clone()).await?;
			let out: WingdropSendOutput = execute_action!(ctx, args.into_input(device_id));
			if let Some(wait) = wait {
				let sent = Sent {
					drop_id: out.drop_id,
					job_id: out.id.0,
				};
				return wait.follow(ctx, sent).await;
			}
			print_output!(ctx, &out, |o: &WingdropSendOutput| {
				println!("Offer sent; the transfer starts once the device accepts.");
				println!(
					"Drop: {}\nJob: {} (follow it with `wing job info {}`)",
					o.drop_id, o.id, o.id
				);
			});
		}
		WingdropCmd::List(args) => {
			let drops = list_drops(ctx, &args).await?;
			print_output!(ctx, &drops, |drops: &DropList| {
				if drops.incoming.is_empty() && drops.outgoing.is_empty() && drops.ended.is_empty()
				{
					println!("No drops.");
				}
				for drop in &drops.incoming {
					println!("{}", describe_drop(drop));
				}
				for drop in &drops.outgoing {
					println!("{}", describe_sent(drop));
				}
				for entry in &drops.ended {
					println!("{}", describe_ended(entry));
				}
				if drops.older {
					println!("There are older drops. Raise `--limit` to see them.");
				}
			});
		}
		WingdropCmd::Pending => {
			let offers: Vec<WingdropOffer> = execute_core_query!(ctx, WingdropPendingInput);
			print_output!(ctx, &offers, |offers: &Vec<WingdropOffer>| {
				if offers.is_empty() {
					println!("No offers waiting.");
				}
				for offer in offers {
					println!(
						"{}  from {}: {} files, {} bytes, expires {}",
						offer.id,
						offer.from_device_name,
						offer.file_count,
						offer.total_bytes,
						offer.expires_at.format("%H:%M:%S")
					);
					for item in &offer.items {
						println!("    {}{}", item.name, if item.is_dir { "/" } else { "" });
					}
				}
			});
		}
		WingdropCmd::Accept(args) => {
			let out: WingdropRespondOutput =
				execute_core_action!(ctx, WingdropRespondInput::from(args));
			print_output!(ctx, &out, |o: &WingdropRespondOutput| {
				for destination in &o.destinations {
					println!("Receiving into {destination}");
				}
			});
		}
		WingdropCmd::Decline { drop_id } => {
			let out: WingdropRespondOutput = execute_core_action!(
				ctx,
				WingdropRespondInput {
					drop_id,
					accept: false,
					destination: None,
				}
			);
			print_output!(ctx, &out, |_: &WingdropRespondOutput| {
				println!("Declined.");
			});
		}
		WingdropCmd::Incoming => {
			let drops: Vec<WingdropIncoming> = execute_core_query!(ctx, WingdropIncomingInput);
			print_output!(ctx, &drops, |drops: &Vec<WingdropIncoming>| {
				if drops.is_empty() {
					println!("No drops.");
				}
				for drop in drops {
					println!("{}", describe_drop(drop));
					for destination in &drop.destinations {
						println!("    {destination}");
					}
				}
			});
		}
		WingdropCmd::Outgoing => {
			let drops: Vec<WingdropOutgoing> = execute_core_query!(ctx, WingdropOutgoingInput);
			print_output!(ctx, &drops, |drops: &Vec<WingdropOutgoing>| {
				if drops.is_empty() {
					println!("No drops.");
				}
				for drop in drops {
					println!("{}", describe_sent(drop));
				}
			});
		}
		WingdropCmd::History(args) => match args.drop_id {
			Some(drop_id) => {
				let files: WingdropHistoryFiles = execute_core_query!(
					ctx,
					WingdropHistoryFilesInput {
						drop_id,
						arrived: None,
						offset: None,
						limit: Some(args.limit),
					}
				);
				print_output!(ctx, &files, |files: &WingdropHistoryFiles| {
					for line in describe_files(files) {
						println!("{line}");
					}
				});
			}
			None => {
				let device_id = match &args.device {
					Some(device) => Some(device::find_id(ctx, device).await?),
					None => None,
				};
				let page: WingdropHistoryPage = execute_core_query!(
					ctx,
					WingdropHistoryInput {
						device_id,
						before: args.before,
						limit: Some(args.limit),
					}
				);
				print_output!(ctx, &page, |page: &WingdropHistoryPage| {
					if page.entries.is_empty() {
						println!("No drops.");
					}
					for entry in &page.entries {
						println!("{}", describe_ended(entry));
					}
					if page.next.is_some() {
						println!("There are older drops. Raise `--limit` to see them.");
					}
				});
			}
		},
		WingdropCmd::ClearHistory { drop_id, yes } => {
			let question = match drop_id {
				Some(_) => "Forget this drop? Its files stay where they are.",
				None => "Forget every drop that ended? Their files stay where they are.",
			};
			confirm_or_abort(question, yes)?;
			let out: WingdropClearHistoryOutput =
				execute_core_action!(ctx, WingdropClearHistoryInput { drop_id });
			print_output!(ctx, &out, |o: &WingdropClearHistoryOutput| {
				println!("Removed {} from the history.", count(o.removed, "drop"));
			});
		}
		WingdropCmd::Retry { drop_id, wait } => {
			let wait = Wait::new(ctx, wait).await?;
			let out: WingdropRetryOutput = execute_action!(ctx, WingdropRetryInput { drop_id });
			let gone = (out.gone_files > 0).then(|| {
				format!(
					"Not sent, because they are not on this device any more: {}",
					count(out.gone_files, "file")
				)
			});
			if let Some(wait) = wait {
				if let Some(gone) = gone {
					eprintln!("{gone}");
				}
				let sent = Sent {
					drop_id: out.drop_id,
					job_id: out.job.id.0,
				};
				return wait.follow(ctx, sent).await;
			}
			print_output!(ctx, &out, |o: &WingdropRetryOutput| {
				println!("Offer sent; the transfer starts once the device accepts.");
				if let Some(gone) = gone {
					println!("{gone}");
				}
				println!(
					"Drop: {}\nJob: {} (follow it with `wing job info {}`)",
					o.drop_id, o.job.id, o.job.id
				);
			});
		}
		WingdropCmd::Peers => {
			let peers: Vec<WingdropPeer> = execute_core_query!(ctx, WingdropPeersInput);
			let config: AppConfigOutput = execute_core_query!(ctx, GetAppConfigQueryInput);
			print_output!(ctx, &peers, |peers: &Vec<WingdropPeer>| {
				if peers.is_empty() {
					println!("No paired devices.");
				}
				for peer in peers {
					println!("{}", describe_peer(peer));
				}
				if config.wingdrop.review_senders {
					println!("{REVIEW_SENDERS_NOTE}");
				}
			});
		}
		WingdropCmd::Trusted => {
			let mut peers: Vec<WingdropPeer> = execute_core_query!(ctx, WingdropPeersInput);
			peers.retain(|peer| peer.auto_accept);
			print_output!(ctx, &peers, |peers: &Vec<WingdropPeer>| {
				if peers.is_empty() {
					println!("Every device has to ask.");
				}
				for peer in peers {
					println!("{}", describe_peer(peer));
				}
			});
		}
		WingdropCmd::Trust { device, yes } => {
			let peer = device::find(ctx, &device).await?;
			if !peer.auto_accept {
				let config: AppConfigOutput = execute_core_query!(ctx, GetAppConfigQueryInput);
				confirm_on_terminal(
					&format!(
						"Files from {} will be saved in {} without asking, until you run `untrust` or unpair the devices. Continue?",
						peer.device_name,
						config.wingdrop.effective_destination.display()
					),
					yes,
				)?;
			}
			set_trust(ctx, peer.device_id, true).await?;
		}
		WingdropCmd::Untrust { device } => {
			let device_id = device::find_id(ctx, &device).await?;
			set_trust(ctx, device_id, false).await?;
		}
		WingdropCmd::Cancel { drop_id } => {
			let mut out: WingdropCancelOutput =
				execute_core_action!(ctx, WingdropCancelInput { drop_id });
			if !out.cancelled {
				let sending: Vec<WingdropOutgoing> =
					execute_core_query!(ctx, WingdropOutgoingInput);
				let job = sending
					.iter()
					.find(|drop| drop.drop_id == drop_id && drop.state.is_active());
				if let Some(drop) = job {
					wait::cancel_job(ctx, drop.job_id).await?;
					out.cancelled = true;
				}
			}
			print_output!(ctx, &out, |o: &WingdropCancelOutput| {
				println!(
					"{}",
					if o.cancelled {
						"Cancelled."
					} else {
						"No such drop."
					}
				);
			});
		}
	}
	Ok(())
}

/// What goes on in both directions, and what ended.
#[derive(Debug, serde::Serialize)]
struct DropList {
	incoming: Vec<WingdropIncoming>,
	outgoing: Vec<WingdropOutgoing>,
	ended: Vec<WingdropHistoryEntry>,
	/// Whether more drops ended than `ended` has
	older: bool,
}

async fn list_drops(ctx: &Context, args: &WingdropListArgs) -> Result<DropList> {
	let mut incoming: Vec<WingdropIncoming> = execute_core_query!(ctx, WingdropIncomingInput);
	incoming.retain(|drop| {
		matches!(
			drop.state,
			WingdropIncomingState::Pending
				| WingdropIncomingState::Receiving
				| WingdropIncomingState::Paused
		)
	});
	let mut outgoing: Vec<WingdropOutgoing> = execute_core_query!(ctx, WingdropOutgoingInput);
	outgoing.retain(|drop| drop.state.is_active());
	let page = if args.active {
		WingdropHistoryPage::default()
	} else {
		let input = WingdropHistoryInput {
			limit: Some(args.limit),
			..Default::default()
		};
		execute_core_query!(ctx, input)
	};
	// Those that ended between the questions are listed once.
	let ended = |id| page.entries.iter().any(|entry| entry.drop_id == id);
	incoming.retain(|drop| !ended(drop.offer.id));
	outgoing.retain(|drop| !ended(drop.drop_id));
	Ok(DropList {
		incoming,
		outgoing,
		older: page.next.is_some(),
		ended: page.entries,
	})
}

async fn set_trust(ctx: &Context, device_id: uuid::Uuid, auto_accept: bool) -> Result<()> {
	let peer: WingdropPeer = execute_core_action!(
		ctx,
		WingdropTrustInput {
			device_id,
			auto_accept
		}
	);
	print_output!(ctx, &peer, |peer: &WingdropPeer| {
		println!("{}", describe_permission_change(peer));
	});
	Ok(())
}

/// One line on the folder that receives drops, for `wing status`.
pub(crate) fn wingdrop_folder(folder: &WingdropFolder) -> String {
	let mut line = folder.path.display().to_string();
	if let Some(free) = folder.free_bytes {
		line.push_str(&format!(", {} free", crate::format_bytes(free)));
	}
	match folder.state {
		ReceivingState::Ready => {}
		ReceivingState::LowSpace => line.push_str(" (little space left)"),
		ReceivingState::NotWritable => line.push_str(" (cannot write there, offers are refused)"),
	}
	if folder.lost_with_container {
		line.push_str(" (inside the container: files are lost when it is recreated)");
	}
	line
}

fn describe_permission_change(peer: &WingdropPeer) -> String {
	if peer.auto_accept {
		format!(
			"Permission granted: {} can send without asking. Undo with `wing network wingdrop untrust {}`.",
			peer.device_name, peer.device_id
		)
	} else {
		format!("Permission removed: {} has to ask.", peer.device_name)
	}
}

fn describe_peer(peer: &WingdropPeer) -> String {
	format!(
		"{}  {} ({}): {}",
		peer.device_id,
		peer.device_name,
		if peer.is_connected {
			"connected"
		} else {
			"not connected"
		},
		match peer.auto_accept_since {
			Some(since) => format!("permission granted on {}", since.format("%Y-%m-%d")),
			None => "has to ask".to_string(),
		}
	)
}

fn describe_drop(drop: &WingdropIncoming) -> String {
	let state = match drop.state {
		WingdropIncomingState::Pending => "waiting for an answer",
		WingdropIncomingState::Receiving => "receiving",
		WingdropIncomingState::Paused => "paused until the sender is back",
		WingdropIncomingState::Completed => "completed",
		WingdropIncomingState::Declined => "declined",
		WingdropIncomingState::Expired => "expired",
		WingdropIncomingState::Cancelled => "cancelled",
	};
	format!(
		"{}  from {}: {state}, {} of {} files, {} of {} bytes{}",
		drop.offer.id,
		drop.offer.from_device_name,
		drop.received_files,
		drop.offer.file_count,
		drop.received_bytes,
		drop.offer.total_bytes,
		drop.reason
			.as_ref()
			.map(|reason| format!(" ({reason})"))
			.unwrap_or_default()
	)
}

fn describe_sent(drop: &WingdropOutgoing) -> String {
	let state = match (drop.state, drop.expires_at) {
		(WingdropOutgoingState::Offering, _) => "reaching the device".to_string(),
		(WingdropOutgoingState::Waiting, Some(until)) => {
			format!("waiting for an answer, {} left", time_left(until))
		}
		(WingdropOutgoingState::Waiting, None) => "waiting for an answer".to_string(),
		(WingdropOutgoingState::Sending, _) => {
			format!("sending, {} of {} bytes", drop.sent_bytes, drop.total_bytes)
		}
		(WingdropOutgoingState::Paused, _) => {
			format!("paused, {} of {} bytes", drop.sent_bytes, drop.total_bytes)
		}
		(WingdropOutgoingState::Completed, _) => {
			format!("completed, {} bytes", drop.total_bytes)
		}
		(WingdropOutgoingState::Declined, _) => "declined".to_string(),
		(WingdropOutgoingState::Expired, _) => "nobody answered in time".to_string(),
		(WingdropOutgoingState::Cancelled, _) => match drop.cause {
			Some(WingdropCause::ReceiverCancelled) => "stopped by the other device".to_string(),
			_ => "stopped on this device".to_string(),
		},
		(WingdropOutgoingState::Failed, _) => {
			format!("failed: {}", drop.reason.as_deref().unwrap_or("no details"))
		}
	};
	format!(
		"{}  to {}: {} files, {state}",
		drop.drop_id, drop.device_name, drop.file_count
	)
}

fn time_left(until: wing_core::timestamp::Timestamp) -> String {
	let left = (until - wing_core::timestamp::Timestamp::now())
		.whole_seconds()
		.max(0);
	format!("{}:{:02}", left / 60, left % 60)
}

fn count(count: u64, what: &str) -> String {
	format!("{count} {what}{}", if count == 1 { "" } else { "s" })
}

fn describe_ended(entry: &WingdropHistoryEntry) -> String {
	let sent = entry.direction == WingdropDirection::Sent;
	let result = match entry.result {
		WingdropResult::Completed => "completed".to_string(),
		WingdropResult::Declined => "declined".to_string(),
		WingdropResult::Expired => "nobody answered in time".to_string(),
		WingdropResult::Cancelled => {
			let here = if sent {
				WingdropCause::SenderCancelled
			} else {
				WingdropCause::ReceiverCancelled
			};
			if entry.cause == Some(here) {
				"stopped on this device".to_string()
			} else {
				"stopped by the other device".to_string()
			}
		}
		WingdropResult::Failed => {
			let why = match entry.cause {
				Some(WingdropCause::Interrupted) => "WingDrive stopped before it ended",
				_ => entry.reason.as_deref().unwrap_or("no details"),
			};
			format!("failed after {} arrived: {why}", entry.arrived_files)
		}
	};
	format!(
		"{}  {}  {} {}: {}, {}, {result}{}",
		entry.drop_id,
		entry.ended_at.format("%Y-%m-%d %H:%M"),
		if sent { "to" } else { "from" },
		entry.device_name,
		count(entry.file_count, "file"),
		crate::format_bytes(entry.total_bytes),
		if entry.can_retry {
			" (can be sent again with `retry`)"
		} else {
			""
		}
	)
}

fn describe_files(page: &WingdropHistoryFiles) -> Vec<String> {
	let mut lines: Vec<_> = page
		.files
		.iter()
		.map(|file| {
			let state = match (file.arrived, file.exists) {
				(false, _) => "missing",
				(true, true) => "arrived",
				(true, false) => "arrived, then moved or deleted",
			};
			format!(
				"{}, {}: {state}\n    {}",
				file.name,
				crate::format_bytes(file.size),
				file.path
			)
		})
		.collect();
	let rest = page.total.saturating_sub(page.files.len() as u64) + page.unlisted;
	if rest > 0 {
		lines.push(format!("and {}", count(rest, "more file")));
	}
	if lines.is_empty() {
		lines.push("No files.".to_string());
	}
	lines
}

async fn run_interactive_pair_join(
	ctx: &Context,
	code: Option<&str>,
) -> Result<wing_core::ops::network::pair::join::input::PairJoinInput> {
	use crate::util::confirm::{select, text};

	println!("\n=== Interactive Pairing ===\n");

	// Ask for pairing code if not provided
	let code = if let Some(c) = code {
		c.to_string()
	} else {
		text("Enter the 12-word pairing code", false)?.unwrap()
	};

	// Get network status to check for relay URL
	let status: wing_core::ops::network::status::NetworkStatus = execute_core_query!(
		ctx,
		wing_core::ops::network::status::query::NetworkStatusQueryInput
	);

	// Ask if they want to use relay for internet pairing
	let use_relay = select(
		"Select pairing mode",
		&[
			"Local network pairing (LAN only)".to_string(),
			"Internet pairing (via relay server)".to_string(),
		],
	)?;

	let (final_code, node_id) = if use_relay == 1 {
		// Internet pairing - need relay info
		println!("\nFor internet pairing, you need:");
		println!("  1. Node ID (from the QR code or pairing output)");
		println!("  2. Session ID (from the QR code or pairing output)");
		if let Some(relay_url) = &status.relay_url {
			println!("  3. Relay URL (default: {})", relay_url);
		} else {
			println!("  3. Relay URL (from the QR code or pairing output)");
		}
		println!();

		let node_id = text("Node ID", false)?.unwrap();
		let session_id = text("Session ID", false)?.unwrap();

		let relay_url = if let Some(default_relay) = &status.relay_url {
			text(&format!("Relay URL (default: {})", default_relay), true)?
				.unwrap_or_else(|| default_relay.clone())
		} else {
			text("Relay URL", false)?.unwrap()
		};

		// Construct QR JSON format
		let code = serde_json::json!({
			"version": 1,
			"words": code,
			"node_id": node_id,
			"relay_url": relay_url,
			"session_id": session_id
		})
		.to_string();

		(code, Some(node_id))
	} else {
		// Local pairing - just use the words
		(code, None)
	};

	Ok(wing_core::ops::network::pair::join::input::PairJoinInput {
		code: final_code,
		node_id,
	})
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn the_status_says_when_the_folder_cannot_receive() {
		let line = |state: &str, free: Option<u64>, lost: bool| {
			let folder: WingdropFolder = serde_json::from_value(serde_json::json!({
				"path": "/data/Wingdrop", "source": "environment", "state": state,
				"free_bytes": free, "lost_with_container": lost,
			}))
			.unwrap();
			wingdrop_folder(&folder)
		};
		assert_eq!(
			line("ready", Some(3 << 30), false),
			"/data/Wingdrop, 3.0 GB free"
		);
		assert_eq!(
			line("low_space", Some(1 << 20), false),
			"/data/Wingdrop, 1.0 MB free (little space left)"
		);
		assert_eq!(
			line("not_writable", None, true),
			"/data/Wingdrop (cannot write there, offers are refused) \
			 (inside the container: files are lost when it is recreated)"
		);
	}

	#[test]
	fn a_paused_drop_says_how_far_it_is_on_both_sides() {
		let id = uuid::Uuid::nil();
		let sent: WingdropOutgoing = serde_json::from_value(serde_json::json!({
			"drop_id": id, "job_id": id, "device_id": id, "device_name": "Phone", "state": "paused",
			"cause": null, "reason": null, "file_count": 2, "total_bytes": 100, "sent_bytes": 40,
			"expires_at": null, "started_at": "2026-12-24T10:00:00Z",
		}))
		.unwrap();
		assert!(describe_sent(&sent).ends_with("to Phone: 2 files, paused, 40 of 100 bytes"));

		let received: WingdropIncoming = serde_json::from_value(serde_json::json!({
			"offer": {
				"id": id, "from_device_id": id, "from_device_name": "Desk", "items": [],
				"total_bytes": 100, "file_count": 2, "expires_at": "2026-12-24T10:05:00Z",
			},
			"state": "paused", "cause": null, "reason": null, "destinations": [],
			"received_files": 1, "received_bytes": 40,
		}))
		.unwrap();
		assert!(describe_drop(&received).ends_with(
			"from Desk: paused until the sender is back, 1 of 2 files, 40 of 100 bytes"
		));
	}

	#[test]
	fn the_history_says_how_each_drop_ended_and_what_is_missing() {
		let id = uuid::Uuid::nil();
		let entry = |direction: &str, result: &str, cause: Option<&str>, can_retry: bool| {
			let entry: WingdropHistoryEntry = serde_json::from_value(serde_json::json!({
				"drop_id": id, "direction": direction, "device_id": id, "device_name": "Phone",
				"result": result, "cause": cause, "reason": null, "items": [], "item_count": 1,
				"file_count": 3, "total_bytes": 2048, "arrived_files": 1, "arrived_bytes": 10,
				"started_at": "2026-12-24T10:00:00Z", "ended_at": "2026-12-24T10:05:00Z",
				"continues": null, "can_retry": can_retry,
			}))
			.unwrap();
			describe_ended(&entry)
		};
		assert!(entry("sent", "completed", None, false)
			.ends_with("2026-12-24 10:05  to Phone: 3 files, 2.0 KB, completed"));
		assert!(
			entry("sent", "failed", Some("interrupted"), true).ends_with(
				"failed after 1 arrived: WingDrive stopped before it ended \
			 (can be sent again with `retry`)"
			)
		);
		assert!(
			entry("received", "cancelled", Some("receiver_cancelled"), false)
				.ends_with("from Phone: 3 files, 2.0 KB, stopped on this device")
		);
		assert!(
			entry("received", "cancelled", Some("sender_cancelled"), false)
				.ends_with("stopped by the other device")
		);

		let files = |unlisted: u64| -> WingdropHistoryFiles {
			serde_json::from_value(serde_json::json!({
				"files": [
					{"name": "a", "path": "/x/a", "size": 1024, "arrived": false, "exists": false},
					{"name": "b", "path": "/x/b", "size": 1024, "arrived": true, "exists": false},
				],
				"total": 2, "unlisted": unlisted,
			}))
			.unwrap()
		};
		assert_eq!(
			describe_files(&files(1)),
			[
				"a, 1.0 KB: missing\n    /x/a",
				"b, 1.0 KB: arrived, then moved or deleted\n    /x/b",
				"and 1 more file"
			]
		);
		assert_eq!(describe_files(&files(0)).len(), 2);
	}

	#[test]
	fn permission_text_says_whether_the_device_has_to_ask() {
		let peer = |since: serde_json::Value| -> WingdropPeer {
			serde_json::from_value(serde_json::json!({
				"device_id": uuid::Uuid::nil(), "device_name": "Phone", "is_connected": true,
				"auto_accept": !since.is_null(), "auto_accept_since": since,
			}))
			.unwrap()
		};
		let granted = peer("2026-12-22T10:00:00Z".into());
		let removed = peer(serde_json::Value::Null);

		assert!(describe_permission_change(&granted).starts_with("Permission granted: Phone"));
		assert!(describe_peer(&granted).ends_with("permission granted on 2026-12-22"));
		assert_eq!(
			describe_permission_change(&removed),
			"Permission removed: Phone has to ask."
		);
		assert!(describe_peer(&removed).ends_with("has to ask"));
	}
}
