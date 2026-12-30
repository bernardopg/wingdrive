//! Redundancy CLI domain
//!
//! Commands for inspecting data redundancy across physical disks:
//! - `summary` — bytes and files by redundancy status, per volume, and the replication score
//! - `at-risk` — list the files of one status, by default those that only one disk holds
//! - `compare` — diff two volumes (unique-to-A, unique-to-B, shared)
//! - `protect` — copy at-risk files to another physical disk, after a preview
//! - `runs` — what earlier `protect` runs did and which files they left at risk

mod args;
mod protect;

use anyhow::Result;
use clap::Subcommand;
use comfy_table::{presets::UTF8_BORDERS_ONLY, Attribute, Cell, Table};

use crate::context::Context;
use crate::util::prelude::*;

use wing_core::ops::redundancy::summary::{RedundancySummaryInput, RedundancySummaryOutput};
use wing_core::ops::search::{
	input::{
		FileSearchInput, PaginationOptions, SearchFilters, SearchMode, SearchScope, SortDirection,
		SortField, SortOptions,
	},
	output::FileSearchOutput,
};

use self::args::*;

#[derive(Subcommand, Debug)]
pub enum RedundancyCmd {
	/// Show redundancy summary (replication score + per-volume breakdown)
	Summary(SummaryArgs),
	/// List at-risk files (content that only one physical disk holds) or another status
	AtRisk(AtRiskArgs),
	/// Compare two volumes (unique-to-A, unique-to-B, or shared)
	Compare(CompareArgs),
	/// Make one verified copy of at-risk files on another physical disk
	Protect(ProtectArgs),
	/// Show protect runs and the files that they left at risk
	Runs(RunsArgs),
}

pub async fn run(ctx: &Context, cmd: RedundancyCmd) -> Result<()> {
	match cmd {
		RedundancyCmd::Summary(args) => run_summary(ctx, args).await,
		RedundancyCmd::AtRisk(args) => run_at_risk(ctx, args).await,
		RedundancyCmd::Compare(args) => run_compare(ctx, args).await,
		RedundancyCmd::Protect(args) => protect::run_protect(ctx, args).await,
		RedundancyCmd::Runs(args) => protect::run_runs(ctx, args).await,
	}
}

async fn run_summary(ctx: &Context, args: SummaryArgs) -> Result<()> {
	let input: RedundancySummaryInput = args.into();
	let out: RedundancySummaryOutput = execute_query!(ctx, input);

	print_output!(ctx, &out, |o: &RedundancySummaryOutput| {
		render_summary(o);
	});
	Ok(())
}

async fn run_at_risk(ctx: &Context, args: AtRiskArgs) -> Result<()> {
	let input = FileSearchInput {
		query: String::new(),
		scope: SearchScope::Library,
		mode: SearchMode::Fast,
		filters: SearchFilters {
			redundancy: Some(vec![args.status().into()]),
			volumes: args.volume.map(|v| vec![v]),
			..Default::default()
		},
		sort: SortOptions {
			field: SortField::Size,
			direction: SortDirection::Desc,
		},
		pagination: PaginationOptions {
			limit: args.limit,
			offset: args.offset,
		},
	};

	let out: FileSearchOutput = execute_query!(ctx, input);
	let label = args.status().label();

	print_output!(ctx, &out, |o: &FileSearchOutput| {
		render_file_list(o, label);
	});
	Ok(())
}

async fn run_compare(ctx: &Context, args: CompareArgs) -> Result<()> {
	// The files listed are those stored on the volumes named by the mode. A third volume can hold
	// the same content, but it is not part of the comparison.
	let (stored_on, not_on, label) = match args.mode {
		CompareMode::UniqueA => (
			vec![args.volume_a],
			Some(vec![args.volume_b]),
			"unique to A",
		),
		CompareMode::UniqueB => (
			vec![args.volume_b],
			Some(vec![args.volume_a]),
			"unique to B",
		),
		CompareMode::Shared => (vec![args.volume_a, args.volume_b], None, "shared"),
	};

	let input = FileSearchInput {
		query: String::new(),
		scope: SearchScope::Library,
		mode: SearchMode::Fast,
		filters: SearchFilters {
			volumes: Some(stored_on.clone()),
			on_volumes: Some(stored_on),
			not_on_volumes: not_on,
			..Default::default()
		},
		sort: SortOptions {
			field: SortField::Size,
			direction: SortDirection::Desc,
		},
		pagination: PaginationOptions {
			limit: args.limit,
			offset: args.offset,
		},
	};

	let out: FileSearchOutput = execute_query!(ctx, input);

	print_output!(ctx, &out, |o: &FileSearchOutput| {
		render_file_list(o, label);
	});
	Ok(())
}

// ─── rendering helpers ────────────────────────────────────────────────────────

fn render_summary(o: &RedundancySummaryOutput) {
	let totals = &o.library_totals;

	// Library-wide header
	let mut overview = Table::new();
	overview.load_style(UTF8_BORDERS_ONLY);
	overview.set_header(vec![
		Cell::new("Redundancy Summary").add_attribute(Attribute::Bold),
		Cell::new(""),
	]);
	overview.add_row(vec![
		Cell::new("Unique content"),
		Cell::new(format_bytes_i64(totals.total_unique_content_bytes)),
	]);
	let every_byte = totals.total_unique_content_bytes + totals.total_unhashed_bytes;
	for (name, bytes, files) in [
		(
			"At risk",
			totals.total_at_risk_bytes,
			totals.at_risk_file_count,
		),
		(
			"Redundant",
			totals.total_redundant_bytes,
			totals.redundant_file_count,
		),
		(
			"Second copy offline",
			totals.total_offline_copy_bytes,
			totals.offline_copy_file_count,
		),
		(
			"Disk unknown",
			totals.total_unknown_disk_bytes,
			totals.unknown_disk_file_count,
		),
		(
			"No content hash",
			totals.total_unhashed_bytes,
			totals.unhashed_file_count,
		),
	] {
		overview.add_row(vec![
			Cell::new(name),
			Cell::new(format!(
				"{} ({}), {files} files",
				format_bytes_i64(bytes),
				percent_of(bytes, every_byte),
			)),
		]);
	}
	if totals.files_without_volume > 0 {
		overview.add_row(vec![
			Cell::new("Volume removed"),
			Cell::new(format!("{} files", totals.files_without_volume)),
		]);
	}
	overview.add_row(vec![
		Cell::new("Replication score"),
		Cell::new(format!(
			"{:.2} ({:.1}%)",
			totals.replication_score,
			totals.replication_score * 100.0
		)),
	]);
	println!("{}", overview);
	println!();

	// Per-volume breakdown
	if o.volumes.is_empty() {
		println!("No volumes with indexed content found.");
		return;
	}

	let mut table = Table::new();
	table.load_style(UTF8_BORDERS_ONLY);
	table.set_header(
		[
			"Volume",
			"Total",
			"At-Risk",
			"Redundant",
			"Offline copy",
			"Disk unknown",
			"No hash",
			"Files",
		]
		.map(|title| Cell::new(title).add_attribute(Attribute::Bold)),
	);

	for v in &o.volumes {
		let mut name = v
			.display_name
			.clone()
			.unwrap_or_else(|| v.volume_uuid.to_string());
		if !v.is_online {
			name.push_str(" (offline)");
		}

		let mut row = vec![Cell::new(name), Cell::new(format_bytes_i64(v.total_bytes))];
		for bytes in [
			v.at_risk_bytes,
			v.redundant_bytes,
			v.offline_copy_bytes,
			v.unknown_disk_bytes,
			v.unhashed_bytes,
		] {
			row.push(Cell::new(format!(
				"{} ({})",
				format_bytes_i64(bytes),
				percent_of(bytes, v.total_bytes),
			)));
		}
		row.push(Cell::new(format!(
			"{} ({} at-risk / {} redundant)",
			v.total_file_count, v.at_risk_file_count, v.redundant_file_count
		)));
		table.add_row(row);

		// UUID on a subline for precision, with the disk to spot volumes that share one
		let disk = v
			.physical_disk
			.as_deref()
			.map_or("unknown disk".to_string(), |disk| {
				format!("disk {}", wing_core::volume::physical_disk::short(disk))
			});
		table.add_row(vec![
			Cell::new(format!("  {}", v.volume_uuid)),
			Cell::new(disk),
		]);
	}

	println!("{}", table);
}

fn render_file_list(o: &FileSearchOutput, label: &str) {
	if o.files.is_empty() {
		println!("No {} files found.", label);
		return;
	}

	println!(
		"Showing {} of {} {} file(s) ({}ms)",
		o.files.len(),
		o.total_found,
		label,
		o.execution_time_ms
	);
	println!();

	let mut table = Table::new();
	table.load_style(UTF8_BORDERS_ONLY);
	table.set_header(vec![
		Cell::new("#").add_attribute(Attribute::Bold),
		Cell::new("Name").add_attribute(Attribute::Bold),
		Cell::new("Size").add_attribute(Attribute::Bold),
		Cell::new("Ext").add_attribute(Attribute::Bold),
		Cell::new("Modified").add_attribute(Attribute::Bold),
		Cell::new("Path").add_attribute(Attribute::Bold),
	]);

	for (i, f) in o.files.iter().enumerate() {
		table.add_row(vec![
			Cell::new((i + 1).to_string()),
			Cell::new(truncate(&f.name, 48)),
			Cell::new(format_bytes_u64(f.size)),
			Cell::new(f.extension.clone().unwrap_or_default()),
			Cell::new(f.modified_at.format("%Y-%m-%d %H:%M")),
			Cell::new(truncate(&f.wing_path.display().to_string(), 60)),
		]);
	}

	println!("{}", table);
}

fn percent_of(part: i64, total: i64) -> String {
	if total <= 0 {
		return "0%".into();
	}
	format!("{:.1}%", (part as f64 / total as f64) * 100.0)
}

fn format_bytes_i64(bytes: i64) -> String {
	if bytes < 0 {
		return format!("-{}", format_bytes_u64(bytes.unsigned_abs()));
	}
	format_bytes_u64(bytes as u64)
}

fn format_bytes_u64(bytes: u64) -> String {
	const UNITS: &[&str] = &["B", "KB", "MB", "GB", "TB", "PB"];
	let mut size = bytes as f64;
	let mut unit = 0;
	while size >= 1024.0 && unit < UNITS.len() - 1 {
		size /= 1024.0;
		unit += 1;
	}
	if unit == 0 {
		format!("{} {}", bytes, UNITS[unit])
	} else {
		format!("{:.1} {}", size, UNITS[unit])
	}
}

fn truncate(s: &str, max: usize) -> String {
	if s.chars().count() <= max {
		s.to_string()
	} else {
		let mut out: String = s.chars().take(max.saturating_sub(1)).collect();
		out.push('…');
		out
	}
}
