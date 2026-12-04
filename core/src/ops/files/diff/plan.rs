//! Turning a diff into copies: "copy only what is missing".
//!
//! [`copy_plan`] maps a [`PathDiffResult`] to the `files.copy` inputs that bring the target up to
//! date. A folder missing from the target is copied whole, so nothing inside it is listed again;
//! files are grouped by the folder they go into, because one copy has one destination. New
//! entries never overwrite; changed files do. Moved files and files only in the target are left
//! alone.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use super::output::{DiffEntry, PathDiffResult};
use crate::domain::addressing::{WingPath, WingPathBatch};
use crate::domain::file::EntryKind;
use crate::ops::files::copy::input::{CopyMethod, FileCopyInput};

/// The copies that make `target_root` hold what `diff` found missing or changed. Run them in
/// order: each one's destination folder exists either before the diff or because a previous
/// folder copy created it.
pub fn copy_plan(diff: &PathDiffResult, target_root: &WingPath) -> Vec<FileCopyInput> {
	let missing_folders: Vec<&Path> = diff
		.only_in_source
		.iter()
		.filter(|e| e.kind == EntryKind::Directory)
		.map(|e| e.relative_path.as_path())
		.collect();
	// Inside a folder that is copied whole: nothing to list on its own.
	let covered = |entry: &DiffEntry| {
		missing_folders
			.iter()
			.any(|folder| entry.relative_path != *folder && entry.relative_path.starts_with(folder))
	};

	let mut plan = Vec::new();
	for (entries, overwrite) in [(&diff.only_in_source, false), (&diff.modified, true)] {
		let mut by_folder: BTreeMap<PathBuf, Vec<WingPath>> = BTreeMap::new();
		for entry in entries.iter() {
			if covered(entry) || (overwrite && entry.kind == EntryKind::Directory) {
				continue;
			}
			let parent = entry
				.relative_path
				.parent()
				.map(Path::to_path_buf)
				.unwrap_or_default();
			by_folder
				.entry(parent)
				.or_default()
				.push(entry.wing_path.clone());
		}
		for (folder, mut paths) in by_folder {
			paths.sort_by_key(|p| p.to_string());
			let destination = if folder.as_os_str().is_empty() {
				target_root.clone()
			} else {
				target_root.join(&folder)
			};
			plan.push(FileCopyInput {
				sources: WingPathBatch { paths },
				destination,
				overwrite,
				verify_checksum: false,
				preserve_timestamps: true,
				move_files: false,
				copy_method: CopyMethod::Auto,
				on_conflict: None,
			});
		}
	}
	// Shallow destinations first, so a copy into a/b runs after the copy that creates a.
	plan.sort_by_key(|input| {
		input
			.destination
			.as_local_path()
			.map(|p| p.components().count())
			.unwrap_or(0)
	});
	plan
}

#[cfg(test)]
mod tests {
	use super::*;

	fn entry(rel: &str, kind: EntryKind) -> DiffEntry {
		DiffEntry {
			relative_path: PathBuf::from(rel),
			wing_path: WingPath::local(PathBuf::from("/src").join(rel)),
			uuid: None,
			size: 1,
			modified_at: Some(1),
			content_id: None,
			kind,
		}
	}

	fn destinations(plan: &[FileCopyInput]) -> Vec<(String, Vec<String>, bool)> {
		plan.iter()
			.map(|input| {
				(
					input.destination.to_string(),
					input.sources.paths.iter().map(|p| p.to_string()).collect(),
					input.overwrite,
				)
			})
			.collect()
	}

	#[test]
	fn copies_missing_folders_whole_and_groups_files_by_destination() {
		let diff = PathDiffResult {
			only_in_source: vec![
				entry("new-dir", EntryKind::Directory),
				entry("new-dir/inner.txt", EntryKind::File),
				entry("new-dir/deep", EntryKind::Directory),
				entry("top.txt", EntryKind::File),
				entry("docs/a.txt", EntryKind::File),
				entry("docs/b.txt", EntryKind::File),
			],
			modified: vec![
				entry("docs/changed.txt", EntryKind::File),
				entry("docs", EntryKind::Directory),
			],
			only_in_target: vec![entry("extra.txt", EntryKind::File)],
			..Default::default()
		};
		let plan = copy_plan(&diff, &WingPath::local("/dst"));
		let root = WingPath::local("/dst").to_string();
		let docs = WingPath::local("/dst/docs").to_string();
		let src = |rel: &str| WingPath::local(PathBuf::from("/src").join(rel)).to_string();
		assert_eq!(
			destinations(&plan),
			[
				(root, vec![src("new-dir"), src("top.txt")], false),
				(
					docs.clone(),
					vec![src("docs/a.txt"), src("docs/b.txt")],
					false
				),
				(docs, vec![src("docs/changed.txt")], true),
			]
		);
		assert!(plan
			.iter()
			.all(|input| input.preserve_timestamps && !input.move_files));
	}

	#[test]
	fn nothing_to_copy_gives_an_empty_plan() {
		let diff = PathDiffResult {
			only_in_target: vec![entry("extra.txt", EntryKind::File)],
			matched_count: 3,
			..Default::default()
		};
		assert!(copy_plan(&diff, &WingPath::local("/dst")).is_empty());
	}
}
