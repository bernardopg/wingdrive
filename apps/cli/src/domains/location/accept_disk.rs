//! `wing location accept-disk`: says what a new disk has of the indexed files, and gives it the
//! locations of the disk it replaced when asked to.

use anyhow::{Context as _, Result};
use serde::Serialize;

use wing_core::{
	location::replace::{Comparison, DifferenceKind},
	ops::locations::replaced_disk::{
		AcceptDiskInput, AcceptDiskOutput, CompareDiskInput, DiskSummary, ReplacedDisk,
		ReplacedDiskInput, ReplacedDiskOutput,
	},
};

use super::args::LocationAcceptDiskArgs;
use crate::{context::Context, domains::volume::human_bytes, util::prelude::*};

#[derive(Serialize)]
struct Report {
	disk: ReplacedDisk,
	comparison: Comparison,
	/// `null` without `--apply`.
	accepted: Option<AcceptDiskOutput>,
}

pub async fn run(ctx: &Context, args: LocationAcceptDiskArgs) -> Result<()> {
	let found: ReplacedDiskOutput = execute_query!(
		ctx,
		ReplacedDiskInput {
			location_id: args.location_id,
		}
	);
	let disk = found.replaced.context(
		"No other disk is mounted where the one of this location was, so there is nothing to accept",
	)?;
	let locations: Vec<_> = disk.locations.iter().map(|location| location.id).collect();
	let mut comparison = Comparison::default();
	loop {
		let part: Comparison = execute_query!(
			ctx,
			CompareDiskInput {
				locations: locations.clone(),
				new_disk: disk.new_disk.clone(),
				after: comparison.next,
			}
		);
		comparison.entries += part.entries;
		comparison.same_files += part.same_files;
		comparison.differences.extend(part.differences);
		comparison.next = part.next;
		if comparison.next.is_none() {
			break;
		}
		if u64::from(comparison.entries) < disk.entry_count {
			eprintln!("Compared {} of {}", comparison.entries, disk.entry_count);
		}
	}
	let accepted: Option<AcceptDiskOutput> = match args.apply {
		true => Some(execute_action!(
			ctx,
			AcceptDiskInput {
				locations,
				new_disk: disk.new_disk.clone(),
			}
		)),
		false => None,
	};
	let report = Report {
		disk,
		comparison,
		accepted,
	};
	print_output!(ctx, &report, |report: &Report| print!("{}", text(report)));
	Ok(())
}

/// The report for a person. Every difference has its line, because this is the last time that the
/// index and the disk are shown side by side.
fn text(report: &Report) -> String {
	let disk = &report.disk;
	let named = |disk: &DiskSummary| match disk.total_capacity {
		Some(size) => format!("{} ({})", disk.name, human_bytes(size)),
		None => disk.name.clone(),
	};
	let old = disk.old.as_ref().map_or("unknown disk".into(), named);
	let mut lines = vec![
		format!("Another disk is mounted at {}", disk.mount_point.display()),
		format!("  before: {old}"),
		format!("  now:    {}", named(&disk.new)),
		"Locations:".into(),
	];
	for location in &disk.locations {
		lines.push(format!(
			"  {}  {}  {}",
			location.id,
			location.name,
			location.path.display()
		));
	}
	let differences = &report.comparison.differences;
	lines.push(format!(
		"{} files are the same. {} files and folders differ{}",
		report.comparison.same_files,
		differences.len(),
		if differences.is_empty() { "." } else { ":" }
	));
	for difference in differences {
		let what = match difference.kind {
			DifferenceKind::Missing => "missing",
			DifferenceKind::OtherSize => "other size",
			DifferenceKind::Unreadable => "unreadable",
		};
		lines.push(format!("  {what:<10}  {}", difference.path.display()));
	}
	match &report.accepted {
		Some(accepted) => {
			lines.push(format!(
				"The new disk has {} locations now. {} scans started; missing files leave the index.",
				accepted.locations.len(),
				accepted.jobs.len()
			));
			for id in &accepted.unscanned {
				lines.push(format!(
					"The scan of {id} did not start. Run: wing location rescan {id}"
				));
			}
		}
		None => lines.push(
			"Nothing was changed. Run the command again with --apply to keep the locations on the \
			new disk. Missing files then leave the index with their tags."
				.into(),
		),
	}
	lines.join("\n") + "\n"
}

#[cfg(test)]
mod tests {
	use serde_json::json;

	use super::*;

	fn report(differences: serde_json::Value, accepted: serde_json::Value) -> String {
		let id = "550e8400-e29b-41d4-a716-446655440000";
		text(&Report {
			disk: serde_json::from_value(json!({
				"mount_point": "/home",
				"old": { "name": "Home", "total_capacity": 500_000_000_000_u64 },
				"new": { "name": "home", "total_capacity": 2_000_000_000_000_u64 },
				"new_disk": "abc",
				"locations": [{ "id": id, "name": "Photos", "path": "/home/ana/photos" }],
				"entry_count": 3,
			}))
			.unwrap(),
			comparison: serde_json::from_value(json!({
				"entries": 3, "same_files": 1, "differences": differences, "next": null,
			}))
			.unwrap(),
			accepted: serde_json::from_value(accepted).unwrap(),
		})
	}

	#[test]
	fn the_preview_names_the_disks_and_everything_that_differs() {
		let differences = json!([
			{ "path": "/home/ana/photos/a.jpg", "kind": "missing", "is_folder": false },
			{ "path": "/home/ana/photos/b.jpg", "kind": "other_size", "is_folder": false },
			{ "path": "/home/ana/photos/c", "kind": "unreadable", "is_folder": true },
		]);
		assert_eq!(
			report(differences, json!(null)),
			"Another disk is mounted at /home
  before: Home (500.0 GB)
  now:    home (2.0 TB)
Locations:
  550e8400-e29b-41d4-a716-446655440000  Photos  /home/ana/photos
1 files are the same. 3 files and folders differ:
  missing     /home/ana/photos/a.jpg
  other size  /home/ana/photos/b.jpg
  unreadable  /home/ana/photos/c
Nothing was changed. Run the command again with --apply to keep the locations on the new disk. \
Missing files then leave the index with their tags.
"
		);
	}

	#[test]
	fn the_end_says_what_happened() {
		let accepted = json!({
			"locations": ["550e8400-e29b-41d4-a716-446655440000"],
			"jobs": [],
			"unscanned": ["550e8400-e29b-41d4-a716-446655440000"],
		});
		let text = report(json!([]), accepted);
		let rescan = "Run: wing location rescan 550e8400-e29b-41d4-a716-446655440000\n";
		assert!(text.contains(rescan), "{text}");
		assert!(text.contains("0 files and folders differ.\n"), "{text}");
		assert!(text.contains("The new disk has 1 locations now."), "{text}");
		assert!(!text.contains("--apply"), "{text}");
	}
}
