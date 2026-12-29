//! File commands beyond copy, move, rename and delete: favorites, new files and links,
//! permissions, folder comparison and per-file facts the Inspector shows.

use std::path::PathBuf;

use anyhow::{bail, Result};
use clap::{Args, Subcommand, ValueEnum};
use uuid::Uuid;

use super::args::{local_path, plain_path};
use crate::context::Context;
use crate::util::prelude::*;

use wing_core::domain::addressing::WingPath;
use wing_core::infra::job::handle::JobReceipt;
use wing_core::ops::files::{
	compare::{CompareFoldersInput, CompareFoldersOutput},
	copy::input::FileCopyInput,
	create_entry::{
		CreateEntryOutput, CreateFileInput, CreateFromTemplateInput, CreateSymlinkInput,
	},
	diff::{copy_plan, DiffStrategy, PathDiffInput, PathDiffResult},
	duplicate_detection::DuplicateDetectionInput,
	permissions::{
		PermissionsChanged, PermissionsOutput, PermissionsQuery, SetGroupInput, SetPermissionsInput,
	},
	query::{
		AlternateInstancesInput, AlternateInstancesOutput, ContentKindStatsInput,
		ContentKindStatsOutput, DirectorySizesInput, DirectorySizesOutput, TemplatesInput,
		TemplatesOutput, UniqueToLocationInput, UniqueToLocationOutput, VcsStatusInput,
		VcsStatusOutput,
	},
};
use wing_core::ops::integrations::cloud_edit::{CloudWebLinkInput, CloudWebLinkOutput};
use wing_core::ops::metadata::favorite::{SetFavoriteInput, SetFavoriteOutput};

#[derive(Subcommand, Debug)]
pub enum FileMoreCmd {
	/// Mark a file as a favorite (path or file ID)
	Favorite { file: String },
	/// Remove a file from favorites (path or file ID)
	Unfavorite { file: String },
	/// Create an empty file
	Touch { path: PathBuf },
	/// Create a symbolic link at LINK that points to TARGET
	Symlink { target: PathBuf, link: PathBuf },
	/// List the templates in your templates folder
	Templates,
	/// Create a file from a template
	FromTemplate { template: PathBuf, path: PathBuf },
	/// Show a file's mode, owner and group
	Perms { path: PathBuf },
	/// Change a file's mode, in octal (for example 755)
	Chmod(FileChmodArgs),
	/// Change a file's group
	Chgrp { group: String, path: PathBuf },
	/// List what a copy from SOURCE to TARGET would add or replace
	Diff(FileDiffArgs),
	/// Compare two folders on this machine side by side
	Compare { left: PathBuf, right: PathBuf },
	/// Start a job that finds duplicate files under the given folders
	Duplicates(FileDuplicatesArgs),
	/// List files that exist only in one location
	Unique(FileUniqueArgs),
	/// Count indexed files by kind (image, video, document...)
	Kinds,
	/// Show the size of each folder inside a folder
	Sizes { path: PathBuf },
	/// Show the Git status of the files in a folder
	Vcs { path: PathBuf },
	/// List other copies of a file (path or file ID)
	Instances { file: String },
	/// Print the web page of a cloud file, such as gdrive://me@gmail.com/Report.pdf
	WebLink { path: String },
}

#[derive(Args, Debug)]
pub struct FileChmodArgs {
	/// Mode in octal, such as 644 or 0755
	#[arg(value_parser = parse_mode)]
	pub mode: u32,
	pub path: PathBuf,
	/// Change everything inside a folder too; files keep execute only where they had it
	#[arg(long, short = 'R')]
	pub recursive: bool,
}

/// Comparison strategy for `wing file diff`.
#[derive(ValueEnum, Clone, Copy, Debug, PartialEq, Eq)]
pub enum DiffStrategyArg {
	/// Size and modification time
	Heuristic,
	/// Content hashes
	Content,
	/// Size and time first, hashes when they differ
	Hybrid,
}

impl From<DiffStrategyArg> for DiffStrategy {
	fn from(arg: DiffStrategyArg) -> Self {
		match arg {
			DiffStrategyArg::Heuristic => Self::Heuristic,
			DiffStrategyArg::Content => Self::Content,
			DiffStrategyArg::Hybrid => Self::Hybrid,
		}
	}
}

#[derive(Args, Debug)]
pub struct FileDiffArgs {
	pub source: PathBuf,
	pub target: PathBuf,
	#[arg(long, value_enum, default_value_t = DiffStrategyArg::Heuristic)]
	pub strategy: DiffStrategyArg,
	/// Compare everything, including files the indexer rules skip
	#[arg(long)]
	pub all_files: bool,
	/// Then copy what is missing or changed into the target (changed files are overwritten)
	#[arg(long)]
	pub copy: bool,
	/// Do not ask before copying
	#[arg(long, short = 'y')]
	pub yes: bool,
}

impl From<FileDiffArgs> for PathDiffInput {
	fn from(args: FileDiffArgs) -> Self {
		Self {
			source: local_path(args.source),
			target: local_path(args.target),
			strategy: args.strategy.into(),
			use_index_rules: !args.all_files,
		}
	}
}

/// How `wing file duplicates` decides two files are the same.
#[derive(ValueEnum, Clone, Copy, Debug, PartialEq, Eq)]
pub enum DuplicateAlgorithmArg {
	/// Same content hash
	ContentHash,
	/// Same size
	SizeOnly,
	/// Same name and size
	NameAndSize,
	/// Byte by byte
	DeepScan,
}

#[derive(Args, Debug)]
pub struct FileDuplicatesArgs {
	#[arg(required = true)]
	pub paths: Vec<PathBuf>,
	#[arg(long, value_enum, default_value_t = DuplicateAlgorithmArg::ContentHash)]
	pub algorithm: DuplicateAlgorithmArg,
}

impl From<FileDuplicatesArgs> for DuplicateDetectionInput {
	fn from(args: FileDuplicatesArgs) -> Self {
		let algorithm = args
			.algorithm
			.to_possible_value()
			.map(|v| v.get_name().replace('-', "_"))
			.unwrap_or_default();
		Self {
			paths: args.paths.into_iter().map(plain_path).collect(),
			algorithm,
			threshold: 1.0,
		}
	}
}

#[derive(Args, Debug)]
pub struct FileUniqueArgs {
	/// Location ID from `wing location list`
	pub location_id: Uuid,
	/// Show at most this many files
	#[arg(long)]
	pub limit: Option<u32>,
}

pub fn parse_mode(text: &str) -> Result<u32, String> {
	let digits = text.strip_prefix("0o").unwrap_or(text);
	match u32::from_str_radix(digits, 8) {
		Ok(mode) if mode <= 0o7777 => Ok(mode),
		_ => Err(format!("'{text}' is not an octal mode such as 644 or 755")),
	}
}

/// Splits a path into its parent folder and file name, as the create actions take them.
fn parent_and_name(path: PathBuf) -> Result<(WingPath, String)> {
	let path = local_path(path);
	let (Some(parent), Some(name)) = (path.parent(), path.file_name()) else {
		bail!("{path} has no parent folder");
	};
	Ok((parent, name.into_owned()))
}

/// The file ID for an argument that is either a file ID or a path to an indexed file.
pub async fn resolve_entry(ctx: &Context, file: &str) -> Result<Uuid> {
	if let Ok(id) = Uuid::parse_str(file) {
		return Ok(id);
	}
	match super::get_file_info(ctx, std::path::Path::new(file)).await? {
		Some(found) => Ok(found.id),
		None => bail!("{file} is not indexed; add its folder as a location first"),
	}
}

pub async fn run(ctx: &Context, cmd: FileMoreCmd) -> Result<()> {
	match cmd {
		FileMoreCmd::Favorite { file } => set_favorite(ctx, &file, true).await?,
		FileMoreCmd::Unfavorite { file } => set_favorite(ctx, &file, false).await?,
		FileMoreCmd::Touch { path } => {
			let (parent, name) = parent_and_name(path)?;
			let out: CreateEntryOutput = execute_action!(ctx, CreateFileInput { parent, name });
			print_output!(ctx, &out, print_created);
		}
		FileMoreCmd::Symlink { target, link } => {
			let (parent, name) = parent_and_name(link)?;
			let input = CreateSymlinkInput {
				target: local_path(target),
				parent,
				name,
			};
			let out: CreateEntryOutput = execute_action!(ctx, input);
			print_output!(ctx, &out, print_created);
		}
		FileMoreCmd::Templates => {
			let out: TemplatesOutput = execute_query!(ctx, TemplatesInput {});
			print_output!(ctx, &out, |o: &TemplatesOutput| {
				match &o.directory {
					Some(directory) => println!("Templates folder: {directory}"),
					None => println!("No templates folder on this system"),
				}
				for template in &o.templates {
					println!("  {}  {}", template.name, template.path);
				}
			});
		}
		FileMoreCmd::FromTemplate { template, path } => {
			let (parent, name) = parent_and_name(path)?;
			let input = CreateFromTemplateInput {
				template: local_path(template),
				parent,
				name,
			};
			let out: CreateEntryOutput = execute_action!(ctx, input);
			print_output!(ctx, &out, print_created);
		}
		FileMoreCmd::Perms { path } => {
			let out: PermissionsOutput = execute_query!(
				ctx,
				PermissionsQuery {
					path: local_path(path)
				}
			);
			print_output!(ctx, &out, |o: &PermissionsOutput| {
				println!("Mode: {:o}", o.mode & 0o7777);
				println!("Owner: {}", o.owner);
				println!("Group: {}", o.group);
				if o.is_owner && !o.available_groups.is_empty() {
					println!("Groups you can set: {}", o.available_groups.join(", "));
				}
			});
		}
		FileMoreCmd::Chmod(args) => {
			let input = SetPermissionsInput {
				path: local_path(args.path),
				mode: args.mode,
				recursive: args.recursive,
			};
			let out: PermissionsChanged = execute_action!(ctx, input);
			print_output!(ctx, &out, print_changed);
		}
		FileMoreCmd::Chgrp { group, path } => {
			let input = SetGroupInput {
				path: local_path(path),
				group,
			};
			let out: PermissionsChanged = execute_action!(ctx, input);
			print_output!(ctx, &out, print_changed);
		}
		FileMoreCmd::Diff(args) => {
			let (copy, yes) = (args.copy, args.yes);
			let input = PathDiffInput::from(args);
			let target = input.target.clone();
			let out: PathDiffResult = execute_action!(ctx, input);
			print_output!(ctx, &out, print_diff);
			if copy {
				let plan = copy_plan(&out, &target);
				if plan.is_empty() {
					println!("Nothing to copy: the target has everything");
					return Ok(());
				}
				confirm_or_abort(
					&format!(
						"Copy {} new and {} changed entries ({} bytes) into {}?",
						out.only_in_source.len(),
						out.modified.len(),
						out.copy_size,
						target
					),
					yes,
				)?;
				for step in plan {
					let destination = step.destination.clone();
					let input: FileCopyInput = step;
					let receipt: JobReceipt = execute_action!(ctx, input);
					println!("Dispatched copy job {} into {}", receipt.id, destination);
				}
			}
		}
		FileMoreCmd::Compare { left, right } => {
			let input = CompareFoldersInput {
				left: plain_path(left),
				right: plain_path(right),
			};
			// Only the library knows an address with a slug that it gave to this device.
			let out: CompareFoldersOutput = match ctx.library_id {
				Some(library) => execute_query_in!(ctx, input, library),
				None => execute_core_query!(ctx, input),
			};
			print_output!(ctx, &out, |o: &CompareFoldersOutput| {
				for entry in &o.entries {
					println!("{:?}: {}", entry.status, entry.relative_path);
				}
				println!(
					"{} different, {} identical, {} unreadable",
					o.entries.len(),
					o.identical,
					o.unreadable
				);
			});
		}
		FileMoreCmd::Duplicates(args) => {
			let receipt: JobReceipt = execute_action!(ctx, DuplicateDetectionInput::from(args));
			print_output!(ctx, &receipt, |r: &JobReceipt| {
				println!("Started duplicate search, job {}", r.id);
			});
		}
		FileMoreCmd::Unique(args) => {
			let input = UniqueToLocationInput {
				location_id: args.location_id,
				limit: args.limit,
			};
			let out: UniqueToLocationOutput = execute_query!(ctx, input);
			print_output!(ctx, &out, |o: &UniqueToLocationOutput| {
				for file in &o.unique_files {
					println!("{}", file.wing_path);
				}
				println!(
					"{} file(s), {} bytes, exist only in this location",
					o.total_count, o.total_size
				);
				if o.unhashed_count > 0 {
					println!(
						"{} file(s), {} bytes, have no content hash and were not compared",
						o.unhashed_count, o.unhashed_size
					);
				}
			});
		}
		FileMoreCmd::Kinds => {
			let out: ContentKindStatsOutput = execute_query!(ctx, ContentKindStatsInput {});
			print_output!(ctx, &out, |o: &ContentKindStatsOutput| {
				for stat in o.stats.iter().filter(|s| s.file_count > 0) {
					println!("{}: {}", stat.name, stat.file_count);
				}
				println!("Total: {}", o.total_files);
			});
		}
		FileMoreCmd::Sizes { path } => {
			let out: DirectorySizesOutput = execute_query!(
				ctx,
				DirectorySizesInput {
					path: local_path(path)
				}
			);
			print_output!(ctx, &out, |o: &DirectorySizesOutput| {
				let mut sizes: Vec<_> = o.sizes.iter().collect();
				sizes.sort_by(|a, b| b.1.cmp(a.1).then(a.0.cmp(b.0)));
				for (path, size) in sizes {
					println!("{size:>14}  {path}");
				}
				for path in &o.unavailable_paths {
					println!("{:>14}  {path}", "unreadable");
				}
			});
		}
		FileMoreCmd::Vcs { path } => {
			let out: VcsStatusOutput = execute_query!(
				ctx,
				VcsStatusInput {
					path: local_path(path)
				}
			);
			print_output!(ctx, &out, |o: &VcsStatusOutput| {
				let Some(root) = &o.repository_root else {
					println!("Not inside a Git repository");
					return;
				};
				println!("Repository: {root}");
				if let Some(status) = &o.inherited_status {
					println!("Whole folder: {status:?}");
				}
				let mut entries: Vec<_> = o.entries.iter().collect();
				entries.sort();
				for (name, status) in entries {
					println!("{status:?}: {name}");
				}
			});
		}
		FileMoreCmd::WebLink { path } => {
			let input = CloudWebLinkInput {
				path: local_path(PathBuf::from(path)),
			};
			let out: CloudWebLinkOutput = execute_query!(ctx, input);
			print_output!(ctx, &out, |o: &CloudWebLinkOutput| match &o.url {
				Some(url) => println!("{url}"),
				None => println!("This file has no web page"),
			});
		}
		FileMoreCmd::Instances { file } => {
			let entry_uuid = resolve_entry(ctx, &file).await?;
			let out: AlternateInstancesOutput =
				execute_query!(ctx, AlternateInstancesInput { entry_uuid });
			print_output!(ctx, &out, |o: &AlternateInstancesOutput| {
				for file in &o.instances {
					println!("{}", file.wing_path);
				}
				println!("{} copies", o.total_count);
			});
		}
	}
	Ok(())
}

async fn set_favorite(ctx: &Context, file: &str, is_favorite: bool) -> Result<()> {
	let entry_uuid = resolve_entry(ctx, file).await?;
	let out: SetFavoriteOutput = execute_action!(
		ctx,
		SetFavoriteInput {
			entry_uuid,
			is_favorite
		}
	);
	print_output!(ctx, &out, |o: &SetFavoriteOutput| {
		let verb = if o.favorite { "Added" } else { "Removed" };
		println!(
			"{verb} {} {} favorites",
			o.entry_uuid,
			if o.favorite { "to" } else { "from" }
		);
	});
	Ok(())
}

fn print_created(o: &CreateEntryOutput) {
	println!("Created {}", o.path);
}

fn print_changed(o: &PermissionsChanged) {
	println!("Changed {} item(s)", o.changed);
	for failed in &o.failed {
		println!("Failed: {failed}");
	}
}

fn print_diff(o: &PathDiffResult) {
	for (label, entries) in [
		("new", &o.only_in_source),
		("changed", &o.modified),
		("only in target", &o.only_in_target),
	] {
		for entry in entries {
			println!("{label}: {}", entry.relative_path.display());
		}
	}
	for moved in &o.moved {
		println!(
			"moved: {} -> {}",
			moved.source.relative_path.display(),
			moved.target.relative_path.display()
		);
	}
	println!(
		"{} new, {} changed, {} moved, {} only in target, {} the same; {} bytes to copy",
		o.only_in_source.len(),
		o.modified.len(),
		o.moved.len(),
		o.only_in_target.len(),
		o.matched_count,
		o.copy_size
	);
}

#[cfg(test)]
mod tests {
	use super::*;
	use clap::Parser;

	#[derive(Parser)]
	struct Cli {
		#[command(subcommand)]
		cmd: FileMoreCmd,
	}

	fn parse(args: &[&str]) -> Result<FileMoreCmd, clap::Error> {
		let mut argv = vec!["file"];
		argv.extend_from_slice(args);
		Cli::try_parse_from(argv).map(|c| c.cmd)
	}

	#[test]
	fn modes_are_octal() {
		assert_eq!(parse_mode("755"), Ok(0o755));
		assert_eq!(parse_mode("0644"), Ok(0o644));
		assert_eq!(parse_mode("0o4755"), Ok(0o4755));
		assert!(parse_mode("999").is_err());
		assert!(parse_mode("17777").is_err());
		assert!(parse(&["chmod", "rwx", "f"]).is_err());
		assert!(matches!(
			parse(&["chmod", "-R", "700", "f"]),
			Ok(FileMoreCmd::Chmod(a)) if a.mode == 0o700 && a.recursive
		));
	}

	#[test]
	fn diff_uses_index_rules_unless_all_files() {
		let Ok(FileMoreCmd::Diff(args)) = parse(&["diff", "a", "b", "--strategy", "hybrid"]) else {
			panic!("diff did not parse");
		};
		let input = PathDiffInput::from(args);
		assert_eq!(input.strategy, DiffStrategy::Hybrid);
		assert!(input.use_index_rules);
		assert_eq!(
			input.source.as_local_path().unwrap(),
			std::path::absolute("a").unwrap()
		);
		let Ok(FileMoreCmd::Diff(all)) = parse(&["diff", "a", "b", "--all-files"]) else {
			panic!("diff did not parse");
		};
		assert!(!PathDiffInput::from(all).use_index_rules);
	}

	#[test]
	fn duplicates_send_the_core_algorithm_names() {
		for (arg, name) in [
			("content-hash", "content_hash"),
			("size-only", "size_only"),
			("name-and-size", "name_and_size"),
			("deep-scan", "deep_scan"),
		] {
			let Ok(FileMoreCmd::Duplicates(args)) = parse(&["duplicates", "x", "--algorithm", arg])
			else {
				panic!("duplicates did not parse");
			};
			let input = DuplicateDetectionInput::from(args);
			assert_eq!(input.algorithm, name);
			assert!(input.paths[0].is_absolute());
		}
		assert!(parse(&["duplicates"]).is_err());
	}

	#[test]
	fn new_entries_split_parent_and_name() {
		let (parent, name) = parent_and_name(PathBuf::from("dir/new.txt")).unwrap();
		assert_eq!(name, "new.txt");
		assert_eq!(
			parent.as_local_path().unwrap(),
			std::path::absolute("dir").unwrap()
		);
		assert!(parent_and_name(PathBuf::from("/")).is_err());
	}
}
