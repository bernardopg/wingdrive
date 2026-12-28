//! `wing redundancy protect` and `wing redundancy runs`
//!
//! The preview decides everything: the start sends back the plan that was shown, and the daemon
//! refuses it when the files changed in between.

use std::path::Path;

use anyhow::Result;
use comfy_table::{presets::UTF8_BORDERS_ONLY, Attribute, Cell, Table};
use uuid::Uuid;

use wing_core::ops::redundancy::protect::{
	ProtectInput, ProtectOutput, ProtectPreviewInput, ProtectPreviewOutput, ProtectRun,
	ProtectRunsInput, ProtectRunsOutput,
};

use super::{
	args::{ProtectArgs, RunsArgs},
	format_bytes_u64, truncate,
};
use crate::{
	context::Context,
	util::{confirm::confirm_on_terminal, prelude::*},
};

pub async fn run_protect(ctx: &Context, args: ProtectArgs) -> Result<()> {
	// The daemon has another working folder.
	let target = std::path::absolute(&args.target)?;
	let selection = args.selection();
	let preview: ProtectPreviewOutput = execute_query!(
		ctx,
		ProtectPreviewInput {
			selection: selection.clone(),
			target: target.clone(),
			limit: Some(args.limit),
		}
	);
	if args.dry_run {
		print_output!(ctx, &preview, render_preview);
		return Ok(());
	}
	if matches!(ctx.format, crate::context::OutputFormat::Human) {
		render_preview(&preview);
	}
	if !preview.can_start {
		let reason = preview
			.problem
			.map_or("no selected file can be copied to it", |problem| {
				problem.message()
			});
		anyhow::bail!("Nothing was copied to {}: {reason}", target.display());
	}
	confirm_on_terminal(
		&format!(
			"Copy {} file(s), {}, to {}?",
			preview.file_count,
			format_bytes_u64(preview.total_bytes),
			target.display()
		),
		args.yes,
	)?;
	let started: ProtectOutput = execute_action!(
		ctx,
		ProtectInput {
			selection,
			target,
			plan: preview.plan,
		}
	);
	print_output!(ctx, &started, |started: &ProtectOutput| {
		println!("Started run {} as job {}", started.run_id, started.job_id);
		println!(
			"Follow it with `wing redundancy runs --run {}`",
			started.run_id
		);
	});
	Ok(())
}

pub async fn run_runs(ctx: &Context, args: RunsArgs) -> Result<()> {
	let out: ProtectRunsOutput = execute_query!(
		ctx,
		ProtectRunsInput {
			run_id: args.run,
			limit: Some(args.limit),
		}
	);
	print_output!(ctx, &out, |out: &ProtectRunsOutput| {
		if out.runs.is_empty() {
			println!("No protect runs found.");
		}
		for run in &out.runs {
			render_run(run);
		}
	});
	Ok(())
}

fn table(titles: &[&str]) -> Table {
	let mut table = Table::new();
	table.load_style(UTF8_BORDERS_ONLY);
	table.set_header(
		titles
			.iter()
			.map(|title| Cell::new(title).add_attribute(Attribute::Bold)),
	);
	table
}

fn render_preview(preview: &ProtectPreviewOutput) {
	let mut overview = table(&["Second copies", ""]);
	overview.add_row(vec!["Target folder", &preview.target.display().to_string()]);
	overview.add_row(vec![
		"Copies to make",
		&format!(
			"{} files, {}",
			preview.file_count,
			format_bytes_u64(preview.total_bytes)
		),
	]);
	if preview.covered_count > 0 {
		overview.add_row(vec![
			"Same content",
			&format!("{} more files", preview.covered_count),
		]);
	}
	if preview.left_out_count > 0 {
		overview.add_row(vec![
			"Left for another run",
			&format!("{} files", preview.left_out_count),
		]);
	}
	overview.add_row(vec![
		"Free space",
		&format!(
			"{}, of which {} stay free",
			preview
				.available_bytes
				.map_or("unknown".to_string(), format_bytes_u64),
			format_bytes_u64(preview.reserve_bytes)
		),
	]);
	println!("{overview}");
	if let Some(problem) = preview.problem {
		println!("Cannot start: {}.", problem.message());
	}

	if !preview.files.is_empty() {
		println!();
		let mut files = table(&["File", "Size", "Copy"]);
		for file in &preview.files {
			let mut copy = truncate(&file.destination.display().to_string(), 60);
			if file.is_name_taken {
				copy.push_str(" (name taken)");
			}
			files.add_row(vec![
				truncate(&file.source.display().to_string(), 60),
				format_bytes_u64(file.size),
				copy,
			]);
		}
		println!("{files}");
		print_rest(preview.file_count, preview.files.len());
	}
	for group in &preview.blocked {
		println!();
		println!(
			"{} files not copied, {}: {}",
			group.file_count,
			format_bytes_u64(group.total_bytes),
			group.problem.message()
		);
		for file in &group.files {
			println!("  {}", file.path.display());
		}
		print_rest(group.file_count, group.files.len());
	}
}

fn print_rest(total: u32, shown: usize) {
	let rest = u64::from(total).saturating_sub(shown as u64);
	if rest > 0 {
		println!("  and {rest} more");
	}
}

fn render_run(run: &ProtectRun) {
	let status = match (run.job_id, run.job_status) {
		(_, Some(status)) => status.to_string(),
		// A cancelled job leaves no record.
		(Some(_), None) => "stopped".to_string(),
		(None, None) => "not started".to_string(),
	};
	let mut overview = table(&[&format!("Run {}", run.run_id), &status]);
	let mut add = |name: &str, value: String| {
		overview.add_row(vec![name.to_string(), value]);
	};
	add(
		"Started",
		run.created_at.format("%Y-%m-%d %H:%M").to_string(),
	);
	add("Target folder", run.target.display().to_string());
	add(
		"Protected",
		format!(
			"{} of {} files, {}",
			run.protected_count,
			run.file_count,
			format_bytes_u64(run.protected_bytes)
		),
	);
	if run.waiting_count > 0 {
		add("Waiting", format!("{} files", run.waiting_count));
	}
	if run.retried_count > 0 {
		add(
			"Moved to a later run",
			format!("{} files", run.retried_count),
		);
	}
	if run.failed_count > 0 {
		add("Still at risk", format!("{} files", run.failed_count));
	}
	println!("{overview}");
	for failure in &run.failures {
		let detail = match &failure.detail {
			Some(detail) => format!(" ({detail})"),
			None => String::new(),
		};
		println!(
			"  {}: {}{detail}",
			failure.path.display(),
			failure.problem.message()
		);
	}
	print_rest(run.failed_count, run.failures.len());
	if run.failed_count > 0 {
		println!("{}", retry_hint(&run.target, run.run_id, cfg!(windows)));
	}
	println!();
}

/// How to retry a run: a command to paste, or words when no quoting is safe in every shell.
fn retry_hint(target: &Path, run: Uuid, is_windows: bool) -> String {
	let target = target.display().to_string();
	match quoted(&target, is_windows) {
		Some(target) => {
			format!("Try again with `wing redundancy protect --to {target} --retry {run}`")
		}
		None => format!(
			"Try again with `wing redundancy protect --retry {run}` and this folder for `--to`: {target}"
		),
	}
}

/// A path as one argument of a command line. None when that depends on the shell.
fn quoted(path: &str, is_windows: bool) -> Option<String> {
	let is_plain = |c: char| {
		c.is_alphanumeric()
			|| matches!(c, '/' | '.' | '_' | '-' | '+' | ',' | '=' | '@')
			|| (is_windows && matches!(c, '\\' | ':'))
	};
	if !path.is_empty() && path.chars().all(is_plain) {
		return Some(path.to_string());
	}
	if path.chars().any(char::is_control) {
		return None;
	}
	if !is_windows {
		return Some(format!("'{}'", path.replace('\'', r"'\''")));
	}
	// cmd and PowerShell agree on double quotes, except for these: `%` starts a variable in one,
	// `$` and the backtick in the other, and a backslash before the last quote escapes it.
	let is_unsafe = path.contains(['"', '%', '$', '`', '!']) || path.ends_with('\\');
	(!is_unsafe).then(|| format!("\"{path}\""))
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn a_folder_is_one_argument_of_the_shell() {
		for (path, unix) in [
			("/mnt/backup-1/a_b.c", "/mnt/backup-1/a_b.c"),
			("/mnt/cópias", "/mnt/cópias"),
			("/run/media/sam/My Drive", "'/run/media/sam/My Drive'"),
			("/mnt/Sam's $HOME `x`", r"'/mnt/Sam'\''s $HOME `x`'"),
			("/mnt/a;rm -rf b", "'/mnt/a;rm -rf b'"),
			("/mnt/~", "'/mnt/~'"),
		] {
			assert_eq!(quoted(path, false).as_deref(), Some(unix));
		}
		for (path, windows) in [
			(r"D:\backup", Some(r"D:\backup")),
			(r"D:\", Some(r"D:\")),
			(r"D:\My Backup", Some(r#""D:\My Backup""#)),
			(r"D:\My Backup\", None),
			(r"D:\100% mine", None),
			(r"D:\cash $x", None),
		] {
			assert_eq!(quoted(path, true).as_deref(), windows, "{path}");
		}
		assert_eq!(quoted("/mnt/two\nlines", false), None);
	}

	/// The shell reads the hint back as the folder that the run used.
	#[cfg(unix)]
	#[test]
	fn the_hint_works_in_a_real_shell() {
		let folder = "/run/media/sam/It's 100% \"mine\" $HOME";
		let hint = retry_hint(Path::new(folder), Uuid::nil(), false);
		let command = hint.split('`').nth(1).unwrap();
		let arguments = command.strip_prefix("wing ").unwrap();
		let output = std::process::Command::new("sh")
			.arg("-c")
			.arg(format!("printf '%s\\n' {arguments}"))
			.output()
			.unwrap();
		let nil = Uuid::nil().to_string();
		assert_eq!(
			String::from_utf8(output.stdout)
				.unwrap()
				.lines()
				.collect::<Vec<_>>(),
			["redundancy", "protect", "--to", folder, "--retry", &nil]
		);
	}

	#[test]
	fn a_folder_that_no_quoting_covers_is_said_in_words() {
		let hint = retry_hint(Path::new(r"D:\100% mine"), Uuid::nil(), true);
		assert!(!hint.contains("--to D:"), "{hint}");
		assert!(hint.ends_with(r"D:\100% mine"), "{hint}");
	}
}
