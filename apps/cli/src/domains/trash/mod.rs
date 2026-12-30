//! `wing trash`: the system trash that `wing file delete` moves files into.

use anyhow::{bail, Result};
use clap::{Args, Subcommand};

use crate::context::Context;
use crate::domains::file::args::plain_path;
use crate::util::prelude::*;

use wing_core::ops::trash::{
	TrashListInput, TrashListOutput, TrashPurgeInput, TrashPurgeOutput, TrashRestoreInput,
	TrashRestoreOutput,
};

#[derive(Subcommand, Debug)]
pub enum TrashCmd {
	/// List what is in the trash, newest first
	List,
	/// Put items back where they were deleted from
	Restore(TrashRestoreArgs),
	/// Delete items from the trash for good
	Purge(TrashPurgeArgs),
}

#[derive(Args, Debug)]
pub struct TrashRestoreArgs {
	/// Trash item IDs, as `wing trash list` shows them
	pub ids: Vec<String>,
	/// Restore by original path instead; the newest copy wins
	#[arg(long = "path")]
	pub paths: Vec<String>,
}

impl TrashRestoreArgs {
	pub fn to_input(&self) -> Result<TrashRestoreInput> {
		if self.ids.is_empty() && self.paths.is_empty() {
			bail!("Pass trash item IDs or --path <original path>");
		}
		Ok(TrashRestoreInput {
			ids: self.ids.clone(),
			original_paths: self
				.paths
				.iter()
				.map(|path| plain_path(path.into()).to_string_lossy().into_owned())
				.collect(),
		})
	}
}

#[derive(Args, Debug)]
pub struct TrashPurgeArgs {
	/// Trash item IDs to delete for good
	#[arg(required_unless_present = "all", conflicts_with = "all")]
	pub ids: Vec<String>,
	/// Empty the whole trash
	#[arg(long)]
	pub all: bool,
	/// Do not ask for confirmation
	#[arg(long, short = 'y')]
	pub yes: bool,
}

pub async fn run(ctx: &Context, cmd: TrashCmd) -> Result<()> {
	match cmd {
		TrashCmd::List => {
			let out: TrashListOutput = execute_core_query!(ctx, TrashListInput {});
			print_output!(ctx, &out, |o: &TrashListOutput| {
				if !o.supported {
					println!("This platform gives no access to its trash");
				} else if o.items.is_empty() {
					println!("The trash is empty");
				}
				for item in &o.items {
					let deleted =
						wing_core::timestamp::Timestamp::from_timestamp(item.deleted_at, 0)
							.map(|d| d.format("%Y-%m-%d %H:%M"))
							.unwrap_or_default();
					println!(
						"{}  {}{}  {}  (from {})",
						item.id,
						item.name,
						if item.is_dir { "/" } else { "" },
						deleted,
						item.original_path
					);
				}
			});
		}
		TrashCmd::Restore(args) => {
			let out: TrashRestoreOutput = execute_core_action!(ctx, args.to_input()?);
			print_output!(ctx, &out, |o: &TrashRestoreOutput| {
				println!("Restored {} item(s)", o.restored);
			});
		}
		TrashCmd::Purge(args) => {
			let ids = if args.all {
				let out: TrashListOutput = execute_core_query!(ctx, TrashListInput {});
				out.items.into_iter().map(|i| i.id).collect()
			} else {
				args.ids
			};
			if ids.is_empty() {
				println!("The trash is empty");
				return Ok(());
			}
			confirm_or_abort(
				&format!("This deletes {} item(s) for good. Continue?", ids.len()),
				args.yes,
			)?;
			let out: TrashPurgeOutput = execute_core_action!(ctx, TrashPurgeInput { ids });
			print_output!(ctx, &out, |o: &TrashPurgeOutput| {
				println!("Deleted {} item(s) for good", o.purged);
			});
		}
	}
	Ok(())
}

#[cfg(test)]
mod tests {
	use super::*;
	use clap::Parser;

	#[derive(Parser)]
	struct Cli {
		#[command(subcommand)]
		cmd: TrashCmd,
	}

	fn parse(args: &[&str]) -> Result<TrashCmd, clap::Error> {
		let mut argv = vec!["trash"];
		argv.extend_from_slice(args);
		Cli::try_parse_from(argv).map(|c| c.cmd)
	}

	#[test]
	fn restore_takes_ids_or_original_paths() {
		let Ok(TrashCmd::Restore(args)) = parse(&["restore", "a", "--path", "x/y"]) else {
			panic!("restore did not parse");
		};
		let input = args.to_input().unwrap();
		assert_eq!(input.ids, ["a"]);
		let original = std::path::absolute("x/y").unwrap();
		assert_eq!(input.original_paths, [original.to_str().unwrap()]);
		let Ok(TrashCmd::Restore(empty)) = parse(&["restore"]) else {
			panic!("restore did not parse");
		};
		assert!(empty.to_input().is_err());
	}

	#[test]
	fn purge_needs_ids_or_all_but_not_both() {
		assert!(parse(&["purge"]).is_err());
		assert!(parse(&["purge", "a", "--all"]).is_err());
		assert!(
			matches!(parse(&["purge", "--all", "-y"]), Ok(TrashCmd::Purge(a)) if a.all && a.yes)
		);
		assert!(matches!(parse(&["purge", "a", "b"]), Ok(TrashCmd::Purge(a)) if a.ids.len() == 2));
	}
}
