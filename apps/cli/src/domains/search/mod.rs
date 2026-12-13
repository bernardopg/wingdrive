mod args;

use anyhow::Result;
use clap::Subcommand;

use crate::context::Context;
use crate::util::prelude::*;

use wing_core::ops::search::{
	job::{
		SearchCancelInput, SearchCancelOutput, SearchPhase, SearchReceipt, SearchResultsInput,
		SearchSnapshot, SearchStartInput,
	},
	output::FileSearchOutput,
};

use self::args::*;

#[derive(Subcommand, Debug)]
pub enum SearchCmd {
	/// Search for files
	Files(FileSearchArgs),
	/// Read a background search in the current library
	Results {
		query_id: uuid::Uuid,
		#[arg(long)]
		wait: bool,
	},
	/// Stop a background search in the current library
	Cancel { query_id: uuid::Uuid },
}

pub async fn run(ctx: &Context, cmd: SearchCmd) -> Result<()> {
	match cmd {
		SearchCmd::Cancel { query_id } => {
			let cancelled: SearchCancelOutput =
				execute_action!(ctx, SearchCancelInput { query_id });
			print_output!(ctx, &cancelled, |changed: &SearchCancelOutput| {
				println!(
					"{}",
					if changed.cancelled {
						"Search cancelled"
					} else {
						"Search is no longer active"
					}
				);
			});
		}
		SearchCmd::Results { query_id, wait } => {
			let mut after = None;
			let snapshot = loop {
				let state: SearchSnapshot =
					execute_query!(ctx, SearchResultsInput { query_id, after });
				if !wait
					|| matches!(
						state.phase,
						SearchPhase::Complete | SearchPhase::Cancelled | SearchPhase::Failed
					) {
					break state;
				}
				after = Some(state.revision);
			};
			print_output!(ctx, &snapshot, |s: &SearchSnapshot| {
				println!("Search {}: {:?}", query_id, s.phase);
				if let Some(message) = &s.error {
					println!("{}", message);
				}
				if let Some(output) = &s.output {
					for file in &output.files {
						println!("{}", file.wing_path.display());
					}
				}
			});
			if snapshot.phase == SearchPhase::Failed {
				anyhow::bail!("Search failed");
			}
		}
		SearchCmd::Files(args) => {
			let background = args.background;
			let input: wing_core::ops::search::input::FileSearchInput = args.into();
			if background {
				let receipt: SearchReceipt =
					execute_action!(ctx, SearchStartInput { search: input });
				print_output!(ctx, &receipt, |r: &SearchReceipt| {
					println!("Search ID: {}", r.query_id);
				});
				return Ok(());
			}
			let out: FileSearchOutput = execute_query!(ctx, input);
			print_output!(ctx, &out, |o: &FileSearchOutput| {
				if o.results.is_empty() {
					println!("No files found");
					return;
				}

				println!("Found {} files ({} total)", o.results.len(), o.total_found);
				println!("Search ID: {}", o.search_id);
				println!("Execution time: {}ms", o.execution_time_ms);
				println!();

				for (i, result) in o.results.iter().enumerate() {
					println!(
						"{}. {} (score: {:.2})",
						i + 1,
						result.file.name,
						result.score
					);

					if let Some(extension) = result.file.extension.as_deref() {
						println!("   Extension: {}", extension);
					}

					println!("   Size: {} bytes", result.file.size);
					println!(
						"   Modified: {}",
						result.file.modified_at.format("%Y-%m-%d %H:%M:%S")
					);
					println!("   Path: {}", result.file.wing_path.display());

					if !result.highlights.is_empty() {
						println!("   Highlights:");
						for highlight in &result.highlights {
							println!("     {}: {}", highlight.field, highlight.text);
						}
					}

					if let Some(content) = &result.matched_content {
						println!("   Matched content: {}", content);
					}

					println!();
				}

				// Show facets if available
				if !o.facets.file_types.is_empty() {
					println!("File types:");
					for (file_type, count) in &o.facets.file_types {
						println!("  {}: {}", file_type, count);
					}
					println!();
				}

				if !o.suggestions.is_empty() {
					println!("Suggestions:");
					for suggestion in &o.suggestions {
						println!("  {}", suggestion);
					}
				}
			});
		}
	}
	Ok(())
}
