//! Path diff action.

use super::{
	input::{DiffStrategy, PathDiffInput},
	output::{DiffEntry, MovedEntry, PathDiffResult},
};
use crate::{
	context::CoreContext,
	domain::{addressing::WingPath, file::EntryKind},
	infra::{
		action::{error::ActionError, LibraryAction, ValidationResult},
		job::manager::JobManager,
	},
	ops::indexing::{
		ephemeral::{EphemeralIndex, EphemeralIndexCache},
		IndexScope, IndexerJob, IndexerJobConfig,
	},
};
use std::{
	collections::{HashMap, HashSet},
	path::{Path, PathBuf},
	sync::Arc,
	time::UNIX_EPOCH,
};

#[derive(Debug, Clone)]
pub struct PathDiffAction {
	input: PathDiffInput,
}

impl LibraryAction for PathDiffAction {
	type Input = PathDiffInput;
	type Output = PathDiffResult;

	fn from_input(input: Self::Input) -> Result<Self, String> {
		Ok(Self { input })
	}

	fn action_kind(&self) -> &'static str {
		"files.diff"
	}

	async fn validate(
		&self,
		_library: &Arc<crate::library::Library>,
		_context: Arc<CoreContext>,
	) -> Result<ValidationResult, ActionError> {
		for (field, path) in [
			("source", &self.input.source),
			("target", &self.input.target),
		] {
			match path {
				WingPath::Physical { .. } if path.as_local_path().is_some() => {}
				_ => {
					return Err(ActionError::Validation {
						field: field.to_string(),
						message: "Only local physical paths are supported for diff".to_string(),
					});
				}
			}
		}
		Ok(ValidationResult::Success { metadata: None })
	}

	async fn execute(
		self,
		library: Arc<crate::library::Library>,
		context: Arc<CoreContext>,
	) -> Result<Self::Output, ActionError> {
		let source_path = local_path(&self.input.source, "source")?;
		let target_path = local_path(&self.input.target, "target")?;

		ensure_indexed(
			&self.input.source,
			&source_path,
			self.input.use_index_rules,
			&library,
			&context,
		)
		.await?;
		ensure_indexed(
			&self.input.target,
			&target_path,
			self.input.use_index_rules,
			&library,
			&context,
		)
		.await?;

		let cache = context.ephemeral_cache();
		let mut source_map = build_path_map(&source_path, &self.input.source, cache).await?;
		let mut target_map = build_path_map(&target_path, &self.input.target, cache).await?;

		let (mut result, hashed) = match self.input.strategy {
			DiffStrategy::Heuristic => (diff_heuristic(&source_map, &target_map), 0),
			DiffStrategy::Content => {
				let wanted = content_candidates(&source_map, &target_map);
				let hashed = fill_content_ids(&mut source_map, &mut target_map, &wanted).await;
				(diff_content(&source_map, &target_map), hashed)
			}
			DiffStrategy::Hybrid => {
				let wanted = hybrid_candidates(&source_map, &target_map);
				let hashed = fill_content_ids(&mut source_map, &mut target_map, &wanted).await;
				(diff_hybrid(&source_map, &target_map), hashed)
			}
		};
		result.total_scanned = source_map.len().max(target_map.len());
		result.hashed_count = hashed;
		Ok(result)
	}
}

crate::register_library_action!(PathDiffAction, "files.diff");

fn local_path(path: &WingPath, field: &str) -> Result<PathBuf, ActionError> {
	path.as_local_path()
		.map(|p| p.to_path_buf())
		.ok_or_else(|| ActionError::Validation {
			field: field.to_string(),
			message: "Only local physical paths are supported for diff".to_string(),
		})
}

/// Scans `local` again into the ephemeral index, its stale entries cleared first.
///
/// A diff always rescans: a diff after a copy must see the copied files, and an earlier listing
/// cannot be trusted below the first level, because the ephemeral watcher a scan registers is
/// shallow (it follows a folder's immediate children only).
async fn ensure_indexed(
	wing_path: &WingPath,
	local: &Path,
	use_index_rules: bool,
	library: &Arc<crate::library::Library>,
	context: &Arc<CoreContext>,
) -> Result<(), ActionError> {
	let cache = context.ephemeral_cache();
	let Some(index) = cache.try_begin_indexing(local.to_path_buf()) else {
		// Another scan of this path is running: use its result.
		let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(120);
		while cache.is_indexing(local) && tokio::time::Instant::now() < deadline {
			tokio::time::sleep(std::time::Duration::from_millis(50)).await;
		}
		return if cache.is_indexed(local) {
			Ok(())
		} else {
			Err(ActionError::Internal(format!(
				"Indexing of {} did not finish",
				local.display()
			)))
		};
	};
	let cleared = cache.clear_for_reindex(local).await;
	if cleared > 0 {
		tracing::debug!(cleared, path = %local.display(), "cleared stale entries before diff");
	}

	let config = if use_index_rules {
		IndexerJobConfig::ephemeral_browse(wing_path.clone(), IndexScope::Recursive, false)
	} else {
		IndexerJobConfig::complete_scan(wing_path.clone(), IndexScope::Recursive)
	};

	let mut job = IndexerJob::new(config);
	job.set_ephemeral_index(index);

	let result = async {
		let handle = library
			.jobs()
			.dispatch(job)
			.await
			.map_err(|e| ActionError::Internal(format!("Failed to dispatch indexer: {e}")))?;
		handle
			.wait()
			.await
			.map_err(|e| ActionError::Internal(format!("Indexer failed: {e}")))
	}
	.await;
	if result.is_err() {
		// A job that never started does not mark the path; do not leave it claimed.
		cache.mark_indexing_complete(local, IndexScope::Current);
	}
	result.map(|_| ())
}

async fn build_path_map(
	root: &Path,
	root_wing: &WingPath,
	cache: &Arc<EphemeralIndexCache>,
) -> Result<HashMap<PathBuf, DiffEntry>, ActionError> {
	let index = cache
		.get_for_path(root)
		.ok_or_else(|| ActionError::Internal(format!("Path not indexed: {}", root.display())))?;
	let index_read = index.read().await;
	let entries = index_read.entries();
	drop(index_read);

	let mut map = HashMap::new();
	for (abs_path, meta) in entries {
		let Ok(relative) = abs_path.strip_prefix(root) else {
			continue;
		};
		if relative.as_os_str().is_empty() {
			continue;
		}
		let modified_at = meta
			.modified
			.and_then(|t| t.duration_since(UNIX_EPOCH).ok())
			.map(|d| d.as_secs() as i64);
		let wing_path = match root_wing {
			WingPath::Physical { device_slug, .. } => {
				WingPath::physical(device_slug.clone(), abs_path.clone())
			}
			_ => WingPath::local(abs_path.clone()),
		};
		let kind = match meta.kind {
			crate::ops::indexing::state::EntryKind::File => EntryKind::File,
			crate::ops::indexing::state::EntryKind::Directory => EntryKind::Directory,
			crate::ops::indexing::state::EntryKind::Symlink => EntryKind::Symlink,
		};
		map.insert(
			relative.to_path_buf(),
			DiffEntry {
				relative_path: relative.to_path_buf(),
				wing_path,
				uuid: None,
				size: meta.size,
				modified_at,
				content_id: None,
				kind,
			},
		);
	}
	Ok(map)
}

fn diff_heuristic(
	source: &HashMap<PathBuf, DiffEntry>,
	target: &HashMap<PathBuf, DiffEntry>,
) -> PathDiffResult {
	let mut result = PathDiffResult::default();
	for (rel, s) in source {
		match target.get(rel) {
			None => result.only_in_source.push(s.clone()),
			Some(t) => {
				// A folder's size and time say nothing about its contents, which are compared
				// entry by entry: a folder on both sides matches.
				let same = s.kind == t.kind
					&& (s.kind == EntryKind::Directory
						|| (s.size == t.size && s.modified_at == t.modified_at));
				if same {
					result.matched_count += 1;
				} else {
					result.modified.push(s.clone());
				}
			}
		}
	}
	for (rel, t) in target {
		if !source.contains_key(rel) {
			result.only_in_target.push(t.clone());
		}
	}
	for list in [
		&mut result.only_in_source,
		&mut result.only_in_target,
		&mut result.modified,
	] {
		list.sort_by(|a, b| a.relative_path.cmp(&b.relative_path));
	}
	result.copy_size = copy_size(&result);
	result
}

/// Which side of a comparison an entry is on, to hash only what a strategy needs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Side {
	Source,
	Target,
}

/// Files the content strategy has to hash: those whose size some file on the other side shares.
/// A file with a size nobody else has cannot match any content, so it is never read.
fn content_candidates(
	source: &HashMap<PathBuf, DiffEntry>,
	target: &HashMap<PathBuf, DiffEntry>,
) -> Vec<(Side, PathBuf)> {
	let sizes = |map: &HashMap<PathBuf, DiffEntry>| -> HashSet<u64> {
		map.values()
			.filter(|e| e.kind == EntryKind::File)
			.map(|e| e.size)
			.collect()
	};
	let (source_sizes, target_sizes) = (sizes(source), sizes(target));
	let mut wanted = Vec::new();
	for (side, map, other) in [
		(Side::Source, source, &target_sizes),
		(Side::Target, target, &source_sizes),
	] {
		for (rel, entry) in map {
			if entry.kind == EntryKind::File && other.contains(&entry.size) {
				wanted.push((side, rel.clone()));
			}
		}
	}
	wanted
}

/// Files the hybrid strategy has to hash: same path and size on both sides but another
/// modification time, the only case where the heuristic cannot tell.
fn hybrid_candidates(
	source: &HashMap<PathBuf, DiffEntry>,
	target: &HashMap<PathBuf, DiffEntry>,
) -> Vec<(Side, PathBuf)> {
	let mut wanted = Vec::new();
	for (rel, s) in source {
		if let Some(t) = target.get(rel) {
			if s.kind == EntryKind::File
				&& t.kind == EntryKind::File
				&& s.size == t.size
				&& s.modified_at != t.modified_at
			{
				wanted.push((Side::Source, rel.clone()));
				wanted.push((Side::Target, rel.clone()));
			}
		}
	}
	wanted
}

/// Hashes the `wanted` files with the content identity hash the index uses and stores it on
/// their entries. A file that cannot be read keeps no content id and is compared by the
/// heuristic. Returns how many files were hashed.
async fn fill_content_ids(
	source: &mut HashMap<PathBuf, DiffEntry>,
	target: &mut HashMap<PathBuf, DiffEntry>,
	wanted: &[(Side, PathBuf)],
) -> usize {
	let mut hashed = 0;
	for (side, rel) in wanted {
		let map = match side {
			Side::Source => &mut *source,
			Side::Target => &mut *target,
		};
		let Some(entry) = map.get_mut(rel) else {
			continue;
		};
		if entry.content_id.is_some() {
			continue;
		}
		let Some(path) = entry.wing_path.as_local_path().map(Path::to_path_buf) else {
			continue;
		};
		match crate::domain::content_identity::ContentHashGenerator::generate_content_hash(&path)
			.await
		{
			Ok(hash) => {
				entry.content_id = Some(hash);
				hashed += 1;
			}
			Err(error) => {
				tracing::debug!(path = %path.display(), %error, "cannot hash file for diff")
			}
		}
	}
	hashed
}

/// Whether two files hold the same content: by content id when both have one, else by the
/// heuristic (size and modification time).
fn same_file(s: &DiffEntry, t: &DiffEntry) -> bool {
	match (&s.content_id, &t.content_id) {
		(Some(a), Some(b)) => a == b,
		_ => s.size == t.size && s.modified_at == t.modified_at,
	}
}

/// Compares files by content: the same path with the same content matches, another content at
/// the same path is modified, and content found at another path on the other side is reported
/// as moved instead of missing and extra. Folders compare by path. Files without a content id
/// (unreadable, or a size the other side does not have) fall back to the heuristic.
fn diff_content(
	source: &HashMap<PathBuf, DiffEntry>,
	target: &HashMap<PathBuf, DiffEntry>,
) -> PathDiffResult {
	let mut result = PathDiffResult::default();
	// Content ids of target files that no source file at the same path accounts for.
	let mut unclaimed: HashMap<&str, Vec<&PathBuf>> = HashMap::new();
	for (rel, t) in target {
		if let Some(id) = t.content_id.as_deref() {
			let claimed_in_place = source
				.get(rel)
				.is_some_and(|s| s.content_id.as_deref() == Some(id));
			if t.kind == EntryKind::File && !claimed_in_place {
				unclaimed.entry(id).or_default().push(rel);
			}
		}
	}
	for paths in unclaimed.values_mut() {
		paths.sort();
	}
	let mut moved_targets: HashSet<PathBuf> = HashSet::new();

	let mut rels: Vec<&PathBuf> = source.keys().collect();
	rels.sort();
	for rel in rels {
		let s = &source[rel];
		match target.get(rel) {
			Some(t) if s.kind != EntryKind::File || t.kind != EntryKind::File => {
				if s.kind == t.kind {
					result.matched_count += 1;
				} else {
					result.modified.push(s.clone());
				}
			}
			Some(t) if same_file(s, t) => result.matched_count += 1,
			Some(_) => result.modified.push(s.clone()),
			None => {
				let elsewhere = s
					.content_id
					.as_deref()
					.and_then(|id| unclaimed.get_mut(id))
					.and_then(|paths| {
						let index = paths.iter().position(|p| !source.contains_key(*p))?;
						Some(paths.remove(index))
					});
				match elsewhere {
					Some(target_rel) => {
						moved_targets.insert(target_rel.clone());
						result.moved.push(MovedEntry {
							source: s.clone(),
							target: target[target_rel].clone(),
						});
					}
					None => result.only_in_source.push(s.clone()),
				}
			}
		}
	}
	for (rel, t) in target {
		if !source.contains_key(rel) && !moved_targets.contains(rel) {
			result.only_in_target.push(t.clone());
		}
	}
	result
		.only_in_target
		.sort_by(|a, b| a.relative_path.cmp(&b.relative_path));
	result.copy_size = copy_size(&result);
	result
}

/// The heuristic, then a content check of files that kept their path and size but not their
/// modification time: equal content counts as matched.
fn diff_hybrid(
	source: &HashMap<PathBuf, DiffEntry>,
	target: &HashMap<PathBuf, DiffEntry>,
) -> PathDiffResult {
	let mut result = diff_heuristic(source, target);
	let modified = std::mem::take(&mut result.modified);
	for s in modified {
		let same = target.get(&s.relative_path).is_some_and(|t| {
			s.kind == t.kind && s.content_id.is_some() && s.content_id == t.content_id
		});
		if same {
			result.matched_count += 1;
		} else {
			result.modified.push(s);
		}
	}
	result.copy_size = copy_size(&result);
	result
}

fn copy_size(result: &PathDiffResult) -> u64 {
	result
		.only_in_source
		.iter()
		.chain(result.modified.iter())
		.filter(|e| e.kind == EntryKind::File)
		.map(|e| e.size)
		.sum()
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::domain::file::EntryKind;

	fn entry(rel: &str, size: u64, modified_at: Option<i64>) -> DiffEntry {
		DiffEntry {
			relative_path: PathBuf::from(rel),
			wing_path: WingPath::local(PathBuf::from(format!("/tmp/{rel}"))),
			uuid: None,
			size,
			modified_at,
			content_id: None,
			kind: EntryKind::File,
		}
	}

	#[test]
	fn heuristic_detects_missing_extra_modified_and_matched() {
		let mut source = HashMap::new();
		source.insert(PathBuf::from("a.txt"), entry("a.txt", 10, Some(1)));
		source.insert(PathBuf::from("b.txt"), entry("b.txt", 10, Some(1)));
		source.insert(PathBuf::from("c.txt"), entry("c.txt", 20, Some(2)));

		let mut target = HashMap::new();
		target.insert(PathBuf::from("a.txt"), entry("a.txt", 10, Some(1)));
		target.insert(PathBuf::from("b.txt"), entry("b.txt", 10, Some(99)));
		target.insert(PathBuf::from("d.txt"), entry("d.txt", 5, Some(1)));

		let result = diff_heuristic(&source, &target);
		assert_eq!(result.matched_count, 1);
		assert_eq!(result.only_in_source.len(), 1);
		assert_eq!(
			result.only_in_source[0].relative_path,
			PathBuf::from("c.txt")
		);
		assert_eq!(result.only_in_target.len(), 1);
		assert_eq!(
			result.only_in_target[0].relative_path,
			PathBuf::from("d.txt")
		);
		assert_eq!(result.modified.len(), 1);
		assert_eq!(result.modified[0].relative_path, PathBuf::from("b.txt"));
		assert_eq!(result.copy_size, 30);
	}

	fn hashed(rel: &str, size: u64, modified_at: i64, id: &str) -> DiffEntry {
		DiffEntry {
			content_id: Some(id.to_string()),
			..entry(rel, size, Some(modified_at))
		}
	}

	fn map(entries: Vec<DiffEntry>) -> HashMap<PathBuf, DiffEntry> {
		entries
			.into_iter()
			.map(|e| (e.relative_path.clone(), e))
			.collect()
	}

	fn rels(entries: &[DiffEntry]) -> Vec<String> {
		entries
			.iter()
			.map(|e| e.relative_path.display().to_string())
			.collect()
	}

	#[test]
	fn folders_match_by_existence_not_by_size_or_time() {
		let folder = |size, modified| DiffEntry {
			kind: EntryKind::Directory,
			..entry("photos", size, Some(modified))
		};
		let source = map(vec![folder(4096, 1)]);
		let target = map(vec![folder(8192, 2)]);
		let result = diff_heuristic(&source, &target);
		assert_eq!(result.matched_count, 1);
		assert!(result.modified.is_empty());
		// A file where the other side has a folder is a change.
		let file = map(vec![entry("photos", 1, Some(1))]);
		assert_eq!(diff_heuristic(&file, &target).modified.len(), 1);
	}

	#[test]
	fn content_strategy_finds_moves_and_ignores_timestamps() {
		let source = map(vec![
			hashed("same.txt", 3, 1, "aaa"),
			hashed("touched.txt", 3, 1, "bbb"),
			hashed("edited.txt", 3, 1, "ccc"),
			hashed("renamed-from.txt", 4, 1, "ddd"),
			hashed("new.txt", 5, 1, "eee"),
		]);
		let target = map(vec![
			hashed("same.txt", 3, 1, "aaa"),
			hashed("touched.txt", 3, 9, "bbb"),
			hashed("edited.txt", 3, 1, "zzz"),
			hashed("renamed-to.txt", 4, 7, "ddd"),
			hashed("extra.txt", 6, 1, "fff"),
		]);
		let result = diff_content(&source, &target);
		assert_eq!(result.matched_count, 2, "same content, any timestamp");
		assert_eq!(rels(&result.modified), ["edited.txt"]);
		assert_eq!(rels(&result.only_in_source), ["new.txt"]);
		assert_eq!(rels(&result.only_in_target), ["extra.txt"]);
		let [moved] = result.moved.as_slice() else {
			panic!("one move expected: {:?}", result.moved);
		};
		assert_eq!(
			moved.source.relative_path,
			PathBuf::from("renamed-from.txt")
		);
		assert_eq!(moved.target.relative_path, PathBuf::from("renamed-to.txt"));
		assert_eq!(result.copy_size, 3 + 5);
	}

	#[test]
	fn content_strategy_pairs_each_copy_once_and_falls_back_without_hashes() {
		// Two source files with the same content and one target copy: one is moved, the other
		// still has to be copied.
		let source = map(vec![
			hashed("a.txt", 2, 1, "dup"),
			hashed("b.txt", 2, 1, "dup"),
		]);
		let target = map(vec![hashed("c.txt", 2, 1, "dup")]);
		let result = diff_content(&source, &target);
		assert_eq!(result.moved.len(), 1);
		assert_eq!(result.only_in_source.len(), 1);
		assert!(result.only_in_target.is_empty());

		// No content ids: the heuristic decides.
		let source = map(vec![entry("x.txt", 1, Some(1)), entry("y.txt", 1, Some(1))]);
		let target = map(vec![entry("x.txt", 1, Some(1)), entry("y.txt", 1, Some(2))]);
		let result = diff_content(&source, &target);
		assert_eq!(result.matched_count, 1);
		assert_eq!(rels(&result.modified), ["y.txt"]);
	}

	#[test]
	fn hybrid_strategy_clears_timestamp_only_changes() {
		let source = map(vec![
			hashed("touched.txt", 3, 1, "bbb"),
			hashed("edited.txt", 3, 1, "ccc"),
			entry("resized.txt", 3, Some(1)),
		]);
		let target = map(vec![
			hashed("touched.txt", 3, 9, "bbb"),
			hashed("edited.txt", 3, 9, "zzz"),
			entry("resized.txt", 4, Some(1)),
		]);
		let result = diff_hybrid(&source, &target);
		assert_eq!(result.matched_count, 1);
		assert_eq!(rels(&result.modified), ["edited.txt", "resized.txt"]);
		assert!(result.moved.is_empty(), "hybrid does not look for moves");
	}

	#[test]
	fn strategies_hash_only_what_can_match() {
		let source = map(vec![
			entry("a.txt", 3, Some(1)),
			entry("unique.txt", 99, Some(1)),
			entry("touched.txt", 5, Some(1)),
		]);
		let target = map(vec![
			entry("b.txt", 3, Some(1)),
			entry("touched.txt", 5, Some(2)),
		]);
		let mut content: Vec<String> = content_candidates(&source, &target)
			.into_iter()
			.map(|(side, rel)| format!("{side:?}:{}", rel.display()))
			.collect();
		content.sort();
		assert_eq!(
			content,
			[
				"Source:a.txt",
				"Source:touched.txt",
				"Target:b.txt",
				"Target:touched.txt"
			]
		);
		let hybrid: Vec<String> = hybrid_candidates(&source, &target)
			.into_iter()
			.map(|(side, rel)| format!("{side:?}:{}", rel.display()))
			.collect();
		assert_eq!(hybrid, ["Source:touched.txt", "Target:touched.txt"]);
	}

	#[tokio::test]
	async fn content_ids_are_the_index_content_hash() {
		let dir = tempfile::tempdir().unwrap();
		let file = dir.path().join("a.txt");
		std::fs::write(&file, "same bytes").unwrap();
		let mut source = map(vec![DiffEntry {
			wing_path: WingPath::local(file.clone()),
			..entry("a.txt", 10, Some(1))
		}]);
		let mut target = map(vec![DiffEntry {
			wing_path: WingPath::local(dir.path().join("missing.txt")),
			..entry("a.txt", 10, Some(2))
		}]);
		let wanted = hybrid_candidates(&source, &target);
		let hashed = fill_content_ids(&mut source, &mut target, &wanted).await;
		assert_eq!(hashed, 1, "an unreadable file is skipped, not an error");
		assert_eq!(
			source[&PathBuf::from("a.txt")].content_id.as_deref(),
			Some(
				crate::domain::content_identity::ContentHashGenerator::generate_content_hash(&file)
					.await
					.unwrap()
					.as_str()
			)
		);
		assert!(target[&PathBuf::from("a.txt")].content_id.is_none());
	}
}
