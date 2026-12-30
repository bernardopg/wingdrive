mod accept_disk;
mod args;

use anyhow::Result;
use clap::Subcommand;

use crate::util::prelude::*;

use crate::context::Context;
use wing_core::ops::locations::{
	add::{action::LocationAddInput, output::LocationAddOutput},
	export::LocationExportOutput,
	import::LocationImportOutput,
	list::{output::LocationsListOutput, query::LocationsListQueryInput},
	remove::output::LocationRemoveOutput,
	rescan::output::LocationRescanOutput,
};

use self::args::*;
use wing_core::ops::locations::{
	EnableIndexingInput, EnableIndexingOutput, LocationSetClassInput, LocationSetClassOutput,
	LocationTriggerJobInput, LocationTriggerJobOutput, LocationUpdateInput, LocationUpdateOutput,
	SuggestedLocationsOutput, SuggestedLocationsQueryInput,
};

#[derive(Subcommand, Debug)]
pub enum LocationCmd {
	/// Add a new location to the library
	Add(LocationAddArgs),
	/// List all locations in the library
	List,
	/// Remove a location from the library
	Remove(LocationRemoveArgs),
	/// Rescan a location
	Rescan(LocationRescanArgs),
	/// Keep a location whose files you copied to a new disk: compare first, then --apply
	AcceptDisk(LocationAcceptDiskArgs),
	/// Export a location to a SQL dump file
	Export(LocationExportArgs),
	/// Import a location from a SQL dump file
	Import(LocationImportArgs),
	/// Rename a location
	Rename(LocationRenameArgs),
	/// Say how you use a location: hot, warm, cold, or none to clear it
	SetClass(LocationSetClassArgs),
	/// Turn indexing on for a location added without it
	EnableIndexing(LocationEnableIndexingArgs),
	/// Run a media job (thumbnails, proxies, transcription) on a location
	Run(LocationRunArgs),
	/// List common folders worth adding, such as Documents and Pictures
	Suggested,
}

pub async fn run(ctx: &Context, cmd: LocationCmd) -> Result<()> {
	match cmd {
		LocationCmd::Add(args) => {
			let input = if args.is_interactive() {
				// Interactive mode
				run_interactive_add(ctx).await?
			} else {
				// Non-interactive mode
				let wing_path = args.build_wing_path()?;
				let mode = args
					.mode
					.map(|m| m.into())
					.unwrap_or(wing_core::ops::indexing::IndexMode::Content);

				LocationAddInput {
					path: wing_path,
					name: args.name,
					mode,
					job_policies: None,
				}
			};

			let out: LocationAddOutput = execute_action!(ctx, input);
			print_output!(ctx, &out, |o: &LocationAddOutput| {
				println!("Added location {} -> {}", o.location_id, o.path);
			});
		}
		LocationCmd::List => {
			let out: wing_core::ops::locations::list::output::LocationsListOutput =
				execute_query!(ctx, LocationsListQueryInput {});
			print_output!(ctx, &out, |o: &LocationsListOutput| {
				if o.locations.is_empty() {
					println!("No locations found");
					return;
				}
				for loc in &o.locations {
					let class = loc
						.logical_class
						.map(|class| format!(" [{}]", class.as_str()))
						.unwrap_or_default();
					println!("- {} {}{class}", loc.id, loc.wing_path);
				}
			});
		}
		LocationCmd::Remove(args) => {
			confirm_or_abort(
				&format!(
					"This will remove location {} from the library. Continue?",
					args.location_id
				),
				args.yes,
			)?;
			let input: wing_core::ops::locations::remove::action::LocationRemoveInput = args.into();
			let out: LocationRemoveOutput = execute_action!(ctx, input);
			print_output!(ctx, &out, |o: &LocationRemoveOutput| {
				println!("Removed location {}", o.location_id);
			});
		}
		LocationCmd::Rescan(args) => {
			let input: wing_core::ops::locations::rescan::action::LocationRescanInput = args.into();
			let out: LocationRescanOutput = execute_action!(ctx, input);
			print_output!(ctx, &out, |o: &LocationRescanOutput| {
				println!("Rescan requested for {}", o.location_id);
			});
		}
		LocationCmd::AcceptDisk(args) => accept_disk::run(ctx, args).await?,
		LocationCmd::Export(args) => {
			let output_path = args.output.clone();
			let input: wing_core::ops::locations::export::LocationExportInput = args.into();
			let out: LocationExportOutput = execute_action!(ctx, input);
			print_output!(ctx, &out, |o: &LocationExportOutput| {
				println!(
					"Exported location {} to {}",
					o.location_uuid,
					output_path.display()
				);
				println!(
					"  {} entries, {} content identities, {} bytes",
					o.stats.entries, o.stats.content_identities, o.file_size_bytes
				);
			});
		}
		LocationCmd::Import(args) => {
			let input: wing_core::ops::locations::import::LocationImportInput = args.into();
			let out: LocationImportOutput = execute_action!(ctx, input);
			print_output!(ctx, &out, |o: &LocationImportOutput| {
				println!(
					"Imported location {} ({})",
					o.location_uuid,
					o.location_name.as_deref().unwrap_or("unnamed")
				);
				println!(
					"  {} entries imported, {} skipped",
					o.stats.entries_imported, o.stats.entries_skipped
				);
				if o.stats.content_identities > 0 {
					println!("  {} content identities", o.stats.content_identities);
				}
			});
		}
		LocationCmd::Rename(args) => {
			let out: LocationUpdateOutput = execute_action!(ctx, LocationUpdateInput::from(args));
			print_output!(ctx, &out, |o: &LocationUpdateOutput| {
				println!("Renamed location {}", o.id);
			});
		}
		LocationCmd::SetClass(args) => {
			let out: LocationSetClassOutput =
				execute_action!(ctx, LocationSetClassInput::from(args));
			print_output!(ctx, &out, |o: &LocationSetClassOutput| {
				match o.logical_class {
					Some(class) => println!("Location {} is now {}", o.id, class.as_str()),
					None => println!("Location {} has no class", o.id),
				}
			});
		}
		LocationCmd::EnableIndexing(args) => {
			let out: EnableIndexingOutput = execute_action!(ctx, EnableIndexingInput::from(args));
			print_output!(ctx, &out, |o: &EnableIndexingOutput| {
				println!("Indexing {} (job {})", o.location_id, o.job_id);
			});
		}
		LocationCmd::Run(args) => {
			let out: LocationTriggerJobOutput =
				execute_action!(ctx, LocationTriggerJobInput::from(args));
			print_output!(ctx, &out, |o: &LocationTriggerJobOutput| {
				println!(
					"Started {:?} on {} (job {})",
					o.job_type, o.location_id, o.job_id
				);
			});
		}
		LocationCmd::Suggested => {
			let out: SuggestedLocationsOutput = execute_query!(ctx, SuggestedLocationsQueryInput);
			print_output!(ctx, &out, |o: &SuggestedLocationsOutput| {
				if o.locations.is_empty() {
					println!("No suggestions");
				}
				for loc in &o.locations {
					println!("{}  {}", loc.name, loc.path.display());
				}
			});
		}
	}
	Ok(())
}

async fn run_interactive_add(ctx: &Context) -> Result<LocationAddInput> {
	use crate::domains::file::args::shell_path;
	use crate::util::confirm::{select, text};
	use wing_core::domain::addressing::WingPath;
	use wing_core::ops::indexing::IndexMode;

	println!("\n=== Add New Location ===\n");

	// 1. Location type
	let location_type = select(
		"What type of location would you like to add?",
		&["Local filesystem".to_string(), "Cloud storage".to_string()],
	)?;

	let wing_path = if location_type == 0 {
		// Local filesystem
		let path_str = text("Enter the local path", false)?.unwrap();
		let path_buf = std::path::PathBuf::from(path_str);

		// Validate that path exists
		if !path_buf.exists() {
			anyhow::bail!("Path does not exist: {}", path_buf.display());
		}
		if !path_buf.is_dir() {
			anyhow::bail!("Path must be a directory: {}", path_buf.display());
		}

		WingPath::local(shell_path(&path_buf))
	} else {
		// Cloud storage
		use wing_core::ops::volumes::list::VolumeListQueryInput;

		let volumes: wing_core::ops::volumes::list::VolumeListOutput = execute_query!(
			ctx,
			VolumeListQueryInput {
				filter: wing_core::ops::volumes::VolumeFilter::TrackedOnly
			}
		);

		if volumes.volumes.is_empty() {
			anyhow::bail!(
				"No cloud volumes found. Add a cloud volume first with:\n  wing volume add-cloud"
			);
		}

		// Present volume choices (showing service-based URIs)
		let volume_choices: Vec<String> = volumes
			.volumes
			.iter()
			.map(|v| {
				format!(
					"{} ({}) - {}",
					v.name,
					v.mount_point.display(), // Show mount point like "s3://bucket"
					v.volume_type
				)
			})
			.collect();

		if volume_choices.is_empty() {
			anyhow::bail!(
				"No cloud volumes with mount points found. Cloud volumes must have mount points."
			);
		}

		let volume_idx = select("Select cloud volume", &volume_choices)?;

		// Get the mount point for the selected volume
		let selected_volume = &volumes.volumes[volume_idx];
		let mount_point = &selected_volume.mount_point;

		// Get cloud path within the volume
		let cloud_path = text(
			"Enter path within volume (e.g., / for root or /photos)",
			false,
		)?
		.unwrap();

		// Construct service-based URI: mount_point + path
		let mount_point_str = mount_point.to_string_lossy();
		let full_uri = if cloud_path.starts_with('/') {
			format!("{}{}", mount_point_str, cloud_path)
		} else {
			format!("{}/{}", mount_point_str, cloud_path)
		};

		// Parse the URI to create WingPath
		WingPath::from_uri(&full_uri)
			.map_err(|e| anyhow::anyhow!("Failed to parse cloud path: {}", e))?
	};

	// 2. Name (optional)
	let name = text("Location name", true)?;

	// 3. Index mode
	let mode_idx = select(
		"Select indexing mode",
		&[
			"Content (recommended - indexes file metadata and content hashes)".to_string(),
			"Shallow (metadata only - faster)".to_string(),
			"Deep (full analysis - slowest)".to_string(),
		],
	)?;

	let mode = match mode_idx {
		0 => IndexMode::Content,
		1 => IndexMode::Shallow,
		2 => IndexMode::Deep,
		_ => IndexMode::Content,
	};

	println!();

	Ok(LocationAddInput {
		path: wing_path,
		name,
		mode,
		job_policies: None,
	})
}
