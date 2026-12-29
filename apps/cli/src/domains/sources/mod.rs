//! `wing sources`: data sources that adapters fill, such as mail or notes, in the current
//! library.
//!
//! `wing adapters` installs adapters from the store; this command adds a source that
//! uses one, syncs it and reads what it imported.

use anyhow::{Context as _, Result};
use clap::{Args, Subcommand};

use crate::context::Context;
use crate::util::prelude::*;
use crate::util::text::{printable, printable_lines};

use wing_core::infra::job::handle::JobReceipt;
use wing_core::ops::adapters::{
	AdapterConfigField, AdapterInfo, GetAdapterConfigInput, ListAdaptersInput, UpdateAdapterInput,
	UpdateAdapterOutput,
};
use wing_core::ops::sources::{
	CreateSourceInput, CreateSourceOutput, DeleteSourceInput, DeleteSourceOutput,
	GetSourceConfigInput, GetSourceInput, GetSourceItemInput, ListSourceItemsInput,
	ListSourcesInput, SearchSourcesInput, SearchSourcesOutput, SourceConfig, SourceInfo,
	SourceItem, SourceSyncPhase, SourceSyncProgress, SyncSourceInput, UpdateSourceInput,
	UpdateSourceOutput,
};

#[derive(Subcommand, Debug)]
pub enum SourcesCmd {
	/// List sources
	List {
		/// Only sources of this data type, such as email
		#[arg(long = "type")]
		data_type: Option<String>,
	},
	/// Show one source
	Show { source_id: String },
	/// List what a source imported
	Items(ItemsArgs),
	/// Show one imported item
	Item { source_id: String, item_id: String },
	/// Search everything sources imported
	Search(SearchArgs),
	/// Add a source that uses an installed adapter
	Add(AddArgs),
	/// Rename a source or replace its settings
	Update(UpdateArgs),
	/// Delete a source and what it imported
	Remove {
		source_id: String,
		/// Do not ask for confirmation
		#[arg(long, short = 'y')]
		yes: bool,
	},
	/// Import new data from a source now
	Sync { source_id: String },
	/// Show a source's settings; secrets show only their names
	Config { source_id: String },
	/// List the adapters installed in this library
	Adapters,
	/// List the settings an adapter asks for
	AdapterConfig { adapter_id: String },
	/// Reload an installed adapter after its files changed
	ReloadAdapter { adapter_id: String },
}

#[derive(Args, Debug)]
pub struct ItemsArgs {
	pub source_id: String,
	#[arg(long, default_value_t = 50)]
	pub limit: u32,
	#[arg(long, default_value_t = 0)]
	pub offset: u32,
}

#[derive(Args, Debug)]
pub struct SearchArgs {
	pub query: String,
	/// Only this source
	#[arg(long)]
	pub source: Option<String>,
	#[arg(long)]
	pub limit: Option<u32>,
}

#[derive(Args, Debug)]
pub struct AddArgs {
	/// Adapter ID, from `wing sources adapters`
	pub adapter_id: String,
	/// Name for the source
	#[arg(long)]
	pub name: String,
	/// Settings as a JSON object, keys from `wing sources adapter-config`
	#[arg(long, default_value = "{}", value_parser = parse_json)]
	pub config: serde_json::Value,
}

#[derive(Args, Debug)]
pub struct UpdateArgs {
	pub source_id: String,
	#[arg(long)]
	pub name: Option<String>,
	/// New settings as a JSON object; replaces the old ones
	#[arg(long, value_parser = parse_json)]
	pub config: Option<serde_json::Value>,
}

pub fn parse_json(text: &str) -> Result<serde_json::Value, String> {
	match serde_json::from_str::<serde_json::Value>(text) {
		Ok(value) if value.is_object() => Ok(value),
		Ok(_) => Err("settings must be a JSON object, such as {\"folder\":\"/mail\"}".into()),
		Err(e) => Err(format!("not valid JSON: {e}")),
	}
}

pub async fn run(ctx: &Context, cmd: SourcesCmd) -> Result<()> {
	match cmd {
		SourcesCmd::List { data_type } => {
			let out: Vec<SourceInfo> = execute_query!(ctx, ListSourcesInput { data_type });
			print_output!(ctx, &out, |sources: &Vec<SourceInfo>| {
				if sources.is_empty() {
					println!("No sources");
				}
				for s in sources {
					print_source(s);
				}
			});
		}
		SourcesCmd::Show { source_id } => {
			let out: SourceInfo = execute_query!(ctx, GetSourceInput { source_id });
			print_output!(ctx, &out, print_source);
		}
		SourcesCmd::Items(args) => {
			let input = ListSourceItemsInput {
				source_id: args.source_id,
				limit: args.limit,
				offset: args.offset,
				after: None,
			};
			let out: Vec<SourceItem> = execute_query!(ctx, input);
			print_output!(ctx, &out, |items: &Vec<SourceItem>| {
				for item in items {
					print_item(item);
				}
			});
		}
		SourcesCmd::Item { source_id, item_id } => {
			let out: Option<SourceItem> =
				execute_query!(ctx, GetSourceItemInput { source_id, item_id });
			print_output!(ctx, &out, |item: &Option<SourceItem>| match item {
				Some(item) => {
					print_item(item);
					if let Some(preview) = &item.preview {
						println!("{}", printable_lines(preview));
					}
				}
				None => println!("No such item"),
			});
		}
		SourcesCmd::Search(args) => {
			let input = SearchSourcesInput {
				query: args.query,
				source_id: args.source,
				limit: args.limit,
			};
			let out: SearchSourcesOutput = execute_query!(ctx, input);
			print_output!(ctx, &out, |o: &SearchSourcesOutput| {
				if o.hits.is_empty() {
					println!("No matches");
				}
				for hit in &o.hits {
					println!(
						"{}  {}  [{}]",
						hit.id,
						printable(&hit.title),
						printable(&hit.source_name)
					);
					if let Some(snippet) = &hit.snippet {
						// The search marks each match with these two characters.
						let snippet = snippet.replace(['\u{2}', '\u{3}'], "");
						println!("    {}", printable(&snippet));
					}
				}
				for searched in &o.sources {
					let name = printable(&searched.source.name);
					if searched.failed {
						println!("Could not search {name}");
					} else if searched.source.stale {
						println!("{name} did not finish its last sync, newer items may be missing");
					}
				}
			});
		}
		SourcesCmd::Add(args) => {
			let input = CreateSourceInput {
				name: args.name,
				adapter_id: args.adapter_id,
				config: args.config,
			};
			let out: CreateSourceOutput = execute_action!(ctx, input);
			print_output!(ctx, &out, |o: &CreateSourceOutput| {
				println!(
					"Added source {} ({}), {}",
					printable(&o.name),
					o.id,
					o.status
				);
			});
		}
		SourcesCmd::Update(args) => {
			if args.name.is_none() && args.config.is_none() {
				anyhow::bail!("Pass --name, --config or both");
			}
			let input = UpdateSourceInput {
				source_id: args.source_id,
				name: args.name,
				config: args.config,
			};
			let out: UpdateSourceOutput = execute_action!(ctx, input);
			print_output!(ctx, &out, |o: &UpdateSourceOutput| {
				println!("Updated source {} ({})", printable(&o.name), o.id);
			});
		}
		SourcesCmd::Remove { source_id, yes } => {
			confirm_or_abort(
				&format!("This deletes source {source_id} and everything it imported. Continue?"),
				yes,
			)?;
			let out: DeleteSourceOutput = execute_action!(ctx, DeleteSourceInput { source_id });
			print_output!(ctx, &out, |o: &DeleteSourceOutput| {
				println!(
					"{}",
					if o.deleted {
						"Deleted"
					} else {
						"No such source"
					}
				);
			});
		}
		SourcesCmd::Sync { source_id } => {
			let receipt: JobReceipt = execute_action!(ctx, SyncSourceInput { source_id });
			print_output!(ctx, &receipt, |r: &JobReceipt| {
				println!("Syncing, job {}", r.id);
			});
		}
		SourcesCmd::Config { source_id } => {
			let out: SourceConfig = execute_query!(ctx, GetSourceConfigInput { source_id });
			print_output!(ctx, &out, |o: &SourceConfig| {
				println!("Adapter: {}", o.adapter_id);
				let config = serde_json::to_string_pretty(&o.config).unwrap_or_default();
				println!("{}", printable_lines(&config));
				if !o.stored_secrets.is_empty() {
					println!("Stored secrets: {}", o.stored_secrets.join(", "));
				}
			});
		}
		SourcesCmd::Adapters => {
			let out: Vec<AdapterInfo> = execute_query!(ctx, ListAdaptersInput {});
			print_output!(ctx, &out, |adapters: &Vec<AdapterInfo>| {
				if adapters.is_empty() {
					println!("No adapters installed. See `wing adapters browse`.");
				}
				for a in adapters {
					println!(
						"{} {} ({}){}",
						a.id,
						a.version,
						a.data_type,
						if a.update_available {
							", update available"
						} else {
							""
						}
					);
				}
			});
		}
		SourcesCmd::AdapterConfig { adapter_id } => {
			let out: Vec<AdapterConfigField> =
				execute_query!(ctx, GetAdapterConfigInput { adapter_id });
			print_output!(ctx, &out, |fields: &Vec<AdapterConfigField>| {
				for f in fields {
					println!(
						"{} ({}{}{}): {}",
						f.key,
						f.field_type,
						if f.required { ", required" } else { "" },
						if f.secret { ", secret" } else { "" },
						f.description
					);
				}
			});
		}
		SourcesCmd::ReloadAdapter { adapter_id } => {
			let out: UpdateAdapterOutput = execute_action!(ctx, UpdateAdapterInput { adapter_id });
			print_output!(ctx, &out, |o: &UpdateAdapterOutput| {
				println!(
					"Reloaded {} {} -> {}",
					o.adapter_id, o.old_version, o.new_version
				);
				if o.schema_changed {
					println!("Its data schema changed; sync its sources again.");
				}
			});
		}
	}
	Ok(())
}

fn print_source(s: &SourceInfo) {
	println!(
		"{}  {}  {} via {}, {} item(s), {}{}{}{}",
		s.id,
		printable(&s.name),
		printable(&s.data_type),
		printable(&s.adapter_id),
		s.item_count,
		s.status,
		s.progress.map(describe_progress).unwrap_or_default(),
		s.last_synced
			.as_deref()
			.map(|d| format!(", synced {}", printable(d)))
			.unwrap_or_default(),
		if s.stale {
			", changes may be missing"
		} else {
			""
		}
	);
}

/// What `status` leaves out while a source syncs.
fn describe_progress(progress: SourceSyncProgress) -> String {
	match (progress.phase, progress.total) {
		(SourceSyncPhase::Screening, Some(total)) => {
			format!(" (checked {} of {total})", progress.done)
		}
		_ => String::new(),
	}
}

fn print_item(item: &SourceItem) {
	println!(
		"{}  {}{}{}",
		item.id,
		if item.quarantined {
			"[quarantined] "
		} else {
			""
		},
		printable(&item.title),
		item.date
			.as_deref()
			.map(|d| format!("  ({})", printable(d)))
			.unwrap_or_default()
	);
}

#[cfg(test)]
mod tests {
	use super::*;
	use clap::Parser;

	#[derive(Parser)]
	struct Cli {
		#[command(subcommand)]
		cmd: SourcesCmd,
	}

	#[test]
	fn settings_must_be_a_json_object() {
		assert!(parse_json("{\"a\":1}").is_ok());
		assert!(parse_json("[1]").unwrap_err().contains("JSON object"));
		assert!(parse_json("{").unwrap_err().contains("not valid JSON"));
		let Ok(Cli {
			cmd: SourcesCmd::Add(args),
		}) = Cli::try_parse_from(["wing", "add", "mail", "--name", "Inbox"])
		else {
			panic!("add did not parse");
		};
		assert_eq!(args.config, serde_json::json!({}));
		assert!(Cli::try_parse_from(["wing", "add", "mail"]).is_err());
	}

	#[test]
	fn a_syncing_source_says_what_was_checked() {
		let progress = |phase, total| {
			describe_progress(SourceSyncProgress {
				phase,
				done: 40,
				total,
			})
		};
		assert_eq!(
			progress(SourceSyncPhase::Screening, Some(90)),
			" (checked 40 of 90)"
		);
		assert_eq!(progress(SourceSyncPhase::Importing, None), "");
	}

	#[test]
	fn items_page_defaults() {
		let Ok(Cli {
			cmd: SourcesCmd::Items(args),
		}) = Cli::try_parse_from(["wing", "items", "s"])
		else {
			panic!("items did not parse");
		};
		assert_eq!((args.limit, args.offset), (50, 0));
	}
}
