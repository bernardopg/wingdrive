//! # Manual mirrors
//! Plan IDs come from the daemon so a review can continue in Explorer.

use crate::{context::Context, domains::file::args::plain_path, util::prelude::*};
use anyhow::Result;
use clap::Subcommand;
use std::path::PathBuf;
use uuid::Uuid;
use wing_core::ops::sync::mirror::{MirrorCommand, MirrorRequest, MirrorStatus, MirrorStatusQuery};

#[derive(Debug, Subcommand)]
pub enum MirrorCmd {
	/// Show plans, progress, restore receipts and recent generations
	Status,
	/// Pair two indexed folders, source first
	Create {
		source: PathBuf,
		target: PathBuf,
	},
	/// Copy new items every 1 to 1440 minutes. Zero stops scheduling.
	Schedule {
		id: Uuid,
		minutes: u32,
	},
	/// Choose whether to honor index rules
	Edit {
		id: Uuid,
		#[arg(value_parser=clap::value_parser!(bool),action=clap::ArgAction::Set)]
		use_index_rules: bool,
	},
	Enable {
		id: Uuid,
	},
	Disable {
		id: Uuid,
	},
	/// Forget the pair without changing files
	Remove {
		id: Uuid,
	},
	/// Preview changes without writing to either tree
	Plan {
		id: Uuid,
	},
	/// Consume the reviewed plan exactly once
	Confirm {
		id: Uuid,
		plan: Uuid,
		#[arg(long)]
		remove_target_only: bool,
	},
	/// Discard a plan or request rollback at the next checkpoint
	Cancel {
		id: Uuid,
		plan: Uuid,
	},
	/// Recover an interrupted mirror or undo a completed receipt
	Recover {
		id: Uuid,
		receipt: Option<Uuid>,
	},
}

pub(super) async fn run(ctx: &Context, command: MirrorCmd) -> Result<()> {
	use MirrorCmd::*;
	let request = match command {
		Status => None,
		Schedule { id, minutes } => Some(MirrorCommand::Schedule { id, minutes }),
		Create { source, target } => Some(MirrorCommand::Create {
			source: plain_path(source),
			target: plain_path(target),
		}),
		Edit {
			id,
			use_index_rules,
		} => Some(MirrorCommand::Edit {
			id,
			use_index_rules,
		}),
		Enable { id } => Some(MirrorCommand::Enable { id, enabled: true }),
		Disable { id } => Some(MirrorCommand::Enable { id, enabled: false }),
		Remove { id } => Some(MirrorCommand::Remove { id }),
		Plan { id } => Some(MirrorCommand::Plan { id }),
		Confirm {
			id,
			plan,
			remove_target_only,
		} => Some(MirrorCommand::Confirm {
			id,
			plan,
			remove: remove_target_only,
		}),
		Cancel { id, plan } => Some(MirrorCommand::Cancel { id, plan }),
		Recover { id, receipt } => Some(MirrorCommand::Recover { id, receipt }),
	};
	let status: MirrorStatus = if let Some(command) = request {
		execute_action!(
			ctx,
			MirrorRequest {
				library_id: get_current_library!(ctx),
				command
			}
		)
	} else {
		execute_query!(ctx, MirrorStatusQuery)
	};
	// Keep the receipt UUID and all paths visible in either output format.
	crate::util::output::print_json(&status);
	Ok(())
}
