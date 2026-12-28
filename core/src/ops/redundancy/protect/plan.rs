//! What a run would copy, from the index.
//!
//! The preview and the action build the plan with the same code, and its digest says whether both
//! saw the same. The plan does not open the files: a library can have hundreds of thousands of
//! them on a slow disk, and only what the job sees right before it copies counts.

use std::{
	collections::{HashMap, HashSet},
	path::{Component, Path, PathBuf},
};

use sea_orm::{ConnectionTrait, DbBackend, DbErr, FromQueryResult, Statement};
use uuid::Uuid;

use super::{
	input::ProtectSelection,
	output::{ProtectProblem, TargetProblem},
	store,
	target::{location_of, locations, volume_of, LocationRoot, Target},
};
use crate::{
	domain::addressing::join_entry_path,
	infra::{db::entities::entry::EntryKind, fs::free_space::RESERVE_BYTES, query::QueryError},
	library::Library,
	ops::{
		indexing::rules::{
			build_default_ruler, IndexerRuler, MetadataForIndexerRules, RulerDecision,
		},
		redundancy::copies::{CopyIndex, RedundancyStatus},
	},
	timestamp::Timestamp,
};

/// Most copies of one run. The state of each file is a row, and a plan has to fit in an answer
/// that a client waits for.
pub(super) const MAX_FILES: usize = 100_000;

/// A file of the index.
#[derive(Debug, Clone, FromQueryResult)]
pub(super) struct IndexedFile {
	pub uuid: Option<Uuid>,
	name: String,
	extension: Option<String>,
	pub size: i64,
	pub modified_at: Timestamp,
	pub volume_id: Option<i32>,
	pub content_id: Option<i32>,
	pub content_hash: Option<String>,
	folder: Option<String>,
}

impl IndexedFile {
	/// Where the index says the file is.
	pub fn path(&self) -> PathBuf {
		let name = match self.extension.as_deref() {
			Some(extension) if !extension.is_empty() => format!("{}.{extension}", self.name),
			_ => self.name.clone(),
		};
		match &self.folder {
			Some(folder) => join_entry_path(folder, &name).into(),
			None => name.into(),
		}
	}
}

/// Files of the index that match a condition on `entries`, in the order they were indexed.
async fn indexed_files(
	db: &impl ConnectionTrait,
	condition: &str,
	limit: usize,
) -> Result<Vec<IndexedFile>, DbErr> {
	IndexedFile::find_by_statement(Statement::from_string(
		DbBackend::Sqlite,
		format!(
			"SELECT entries.uuid, entries.name, entries.extension, entries.size, \
			   entries.modified_at, entries.volume_id, entries.content_id, c.content_hash, \
			   dp.path AS folder \
			 FROM entries LEFT JOIN content_identities c ON c.id = entries.content_id \
			 LEFT JOIN directory_paths dp ON dp.entry_id = entries.parent_id \
			 WHERE entries.kind = {file} AND ({condition}) ORDER BY entries.id LIMIT {limit}",
			file = EntryKind::File as i32,
		),
	))
	.all(db)
	.await
}

fn uuid_condition(files: &[Uuid]) -> String {
	let list = files
		.iter()
		.map(|file| format!("x'{}'", file.simple()))
		.collect::<Vec<_>>()
		.join(",");
	format!("entries.uuid IN ({list})")
}

/// The file with this entry UUID, as the index has it now.
pub(super) async fn indexed_file(
	db: &impl ConnectionTrait,
	file: Uuid,
) -> Result<Option<IndexedFile>, DbErr> {
	Ok(indexed_files(db, &uuid_condition(&[file]), 1).await?.pop())
}

/// Conditions on `entries` that select the files. A long list of files needs several.
async fn conditions(
	library: &Library,
	copies: &CopyIndex,
	selection: &ProtectSelection,
) -> Result<Vec<String>, QueryError> {
	let at_risk = copies.status_condition_sql(&[RedundancyStatus::AtRisk]);
	let by_uuid = |files: &[Uuid]| {
		let mut files = files.to_vec();
		files.sort_unstable();
		files.dedup();
		files.chunks(500).map(uuid_condition).collect::<Vec<_>>()
	};
	Ok(match selection {
		ProtectSelection::AtRisk => vec![at_risk],
		ProtectSelection::Volume(uuid) => {
			let volume = copies
				.volumes
				.iter()
				.find(|volume| volume.model.uuid == *uuid)
				.ok_or_else(|| QueryError::InvalidInput(format!("Volume {uuid} not found")))?;
			vec![format!(
				"entries.volume_id = {} AND {at_risk}",
				volume.model.id
			)]
		}
		ProtectSelection::Files(files) => by_uuid(files),
		ProtectSelection::Run(run) => by_uuid(&store::unprotected(store::db(library), *run).await?),
	})
}

/// Physical disks of the selected files that only one disk holds. None stands for an unknown one.
pub(super) async fn source_disks(
	library: &Library,
	copies: &CopyIndex,
	selection: &ProtectSelection,
) -> Result<HashSet<Option<String>>, QueryError> {
	#[derive(FromQueryResult)]
	struct Row {
		volume_id: Option<i32>,
	}
	let db = library.db().conn();
	let mut disks = HashSet::new();
	for condition in conditions(library, copies, selection).await? {
		let rows = Row::find_by_statement(Statement::from_string(
			DbBackend::Sqlite,
			format!("SELECT DISTINCT entries.volume_id FROM entries WHERE {condition}"),
		))
		.all(db)
		.await?;
		disks.extend(rows.iter().filter_map(|row| {
			Some(
				volume_of(copies, row.volume_id)?
					.model
					.physical_disk
					.clone(),
			)
		}));
	}
	Ok(disks)
}

/// A copy to make.
#[derive(Debug, Clone)]
pub(super) struct PlannedFile {
	pub file: Uuid,
	pub source: PathBuf,
	/// Path below the target folder: the name of the source location, then the path inside it.
	pub place: PathBuf,
	pub content_hash: String,
	pub size: u64,
	pub modified_ms: i64,
}

#[derive(Debug, Clone)]
pub(super) struct BlockedEntry {
	pub file: Uuid,
	pub path: PathBuf,
	pub size: u64,
	pub problem: ProtectProblem,
}

#[derive(Debug)]
pub(super) struct Plan {
	/// The folder with its disk, or why it cannot receive copies.
	pub target: Result<Target, TargetProblem>,
	pub files: Vec<PlannedFile>,
	pub blocked: Vec<BlockedEntry>,
	pub covered: u32,
	pub left_out: u32,
	pub total_bytes: u64,
	pub available_bytes: Option<u64>,
}

impl Plan {
	pub async fn make(
		library: &Library,
		selection: &ProtectSelection,
		folder: &Path,
	) -> Result<Self, QueryError> {
		let db = library.db().conn();
		let copies = CopyIndex::load(db).await?;
		let locations = locations(db).await?;
		let mut plan = Self {
			target: Target::find(library, &copies, &locations, folder).await,
			files: Vec::new(),
			blocked: Vec::new(),
			covered: 0,
			left_out: 0,
			total_bytes: 0,
			available_bytes: None,
		};
		let Ok(target) = plan.target.clone() else {
			return Ok(plan);
		};
		let mut rows = Vec::new();
		let mut total = 0;
		for condition in conditions(library, &copies, selection).await? {
			let room = MAX_FILES - rows.len();
			let found = indexed_files(db, &condition, room + 1).await?;
			if found.len() > room {
				total += count(db, &condition).await?;
			} else {
				total += found.len();
			}
			rows.extend(found.into_iter().take(room));
		}
		plan.left_out = u32::try_from(total - rows.len()).unwrap_or(u32::MAX);

		let contents: Vec<i32> = rows.iter().filter_map(|row| row.content_id).collect();
		let statuses = copies.statuses(db, &contents).await?;
		let mut rules = TargetRules::new(&target).await;
		let mut planned = HashSet::new();
		let mut blocked = Vec::new();
		for row in rows {
			let Some(file) = row.uuid else {
				continue;
			};
			let content = row.content_id;
			if content.is_some_and(|content| planned.contains(&content)) {
				plan.covered += 1;
				continue;
			}
			let path = row.path();
			let place = place_of(&path, &locations);
			let status = content.and_then(|content| statuses.get(&content).copied());
			let problem = match blocked_by_index(&copies, &target, &row, status) {
				Some(problem) => Some(problem),
				None if rules.reject(&target.folder.join(&place)).await => {
					Some(ProtectProblem::ExcludedByRules)
				}
				None => None,
			};
			let size = u64::try_from(row.size).unwrap_or_default();
			match (problem, content, row.content_hash) {
				(None, Some(content), Some(content_hash)) => {
					planned.insert(content);
					plan.total_bytes += size;
					plan.files.push(PlannedFile {
						file,
						source: path,
						place,
						content_hash,
						size,
						modified_ms: row.modified_at.timestamp_millis(),
					});
				}
				(problem, content, _) => blocked.push((
					content,
					BlockedEntry {
						file,
						path,
						size,
						problem: problem.unwrap_or(ProtectProblem::Unhashed),
					},
				)),
			}
		}
		for (content, entry) in blocked {
			// Another path with the same content gets the copy, and this one is covered by it.
			if content.is_some_and(|content| planned.contains(&content)) {
				plan.covered += 1;
			} else {
				plan.blocked.push(entry);
			}
		}

		plan.available_bytes = target.free_bytes();
		let needed = plan.total_bytes.saturating_add(RESERVE_BYTES);
		if !plan.files.is_empty() && plan.available_bytes.is_some_and(|free| free < needed) {
			plan.target = Err(TargetProblem::NoSpace);
		} else if plan.files.is_empty()
			&& !plan.blocked.is_empty()
			&& (plan.blocked.iter()).all(|entry| entry.problem == ProtectProblem::SameDisk)
		{
			plan.target = Err(TargetProblem::SameDisk);
		}
		Ok(plan)
	}

	/// Names the copies of this plan. Another file, size, content or place gives another digest.
	pub fn digest(&self, folder: &Path) -> String {
		let mut hasher = blake3::Hasher::new();
		let mut add = |part: &[u8]| {
			hasher.update(&(part.len() as u64).to_le_bytes());
			hasher.update(part);
		};
		add(folder.to_string_lossy().as_bytes());
		if let Ok(target) = &self.target {
			add(target.disk.as_bytes());
		}
		for file in &self.files {
			add(file.file.as_bytes());
			add(file.content_hash.as_bytes());
			add(&file.size.to_le_bytes());
			add(&file.modified_ms.to_le_bytes());
			add(file.place.to_string_lossy().as_bytes());
		}
		hasher.finalize().to_hex()[..32].to_string()
	}
}

async fn count(db: &impl ConnectionTrait, condition: &str) -> Result<usize, DbErr> {
	let row = db
		.query_one_raw(Statement::from_string(
			DbBackend::Sqlite,
			format!(
				"SELECT COUNT(*) AS files FROM entries WHERE entries.kind = {file} AND ({condition})",
				file = EntryKind::File as i32,
			),
		))
		.await?;
	let files = row.map(|row| row.try_get::<i64>("", "files")).transpose()?;
	Ok(files.and_then(|files| files.try_into().ok()).unwrap_or(0))
}

/// Why the index already rules a file out.
///
/// The job asks the same again right before each copy, so that a disk that left or a copy that
/// somebody else made meanwhile is noticed.
pub(super) fn blocked_by_index(
	copies: &CopyIndex,
	target: &Target,
	file: &IndexedFile,
	status: Option<RedundancyStatus>,
) -> Option<ProtectProblem> {
	let Some(volume) = volume_of(copies, file.volume_id) else {
		return Some(ProtectProblem::SourceMissing);
	};
	match status {
		Some(RedundancyStatus::AtRisk) => {}
		Some(RedundancyStatus::Redundant) => return Some(ProtectProblem::AlreadyProtected),
		Some(RedundancyStatus::OfflineCopy) => return Some(ProtectProblem::OfflineCopy),
		Some(RedundancyStatus::UnknownDisk) => return Some(ProtectProblem::UnknownDisk),
		Some(RedundancyStatus::Unhashed) | None => return Some(ProtectProblem::Unhashed),
	}
	if volume.model.device_id != crate::device::get_current_device_id() {
		return Some(ProtectProblem::OtherDevice);
	}
	if !volume.is_reachable {
		return Some(ProtectProblem::SourceOffline);
	}
	match volume.model.physical_disk.as_deref() {
		None => Some(ProtectProblem::SourceDiskUnknown),
		Some(disk) if disk == target.disk => Some(ProtectProblem::SameDisk),
		Some(_) => None,
	}
}

/// Where a copy goes below the target folder. The folders stay, so that people find a file and
/// files with the same name from different folders do not meet.
fn place_of(path: &Path, locations: &[LocationRoot]) -> PathBuf {
	let Some(location) = location_of(path, locations) else {
		return path.file_name().map(PathBuf::from).unwrap_or_default();
	};
	// The name of a location is free text, and the filesystem of the target is not known here.
	// exFAT and NTFS, which external disks often have, refuse these characters, and Windows drops
	// a dot or a space at the end.
	let name = location.display_name().replace(
		|c: char| {
			c.is_control() || matches!(c, '/' | '\\' | ':' | '<' | '>' | '"' | '|' | '?' | '*')
		},
		"_",
	);
	let name = match name.trim_start().trim_end_matches(['.', ' ']) {
		"" => "_",
		name => name,
	};
	// A stored path has no `..`, but nothing may lead out of the target folder.
	path.strip_prefix(location.root())
		.unwrap_or(path)
		.components()
		.filter(|part| matches!(part, Component::Normal(_)))
		.fold(PathBuf::from(name), |place, part| place.join(part))
}

/// The indexing rules of the target location. A file that they exclude would be copied and then
/// never count.
struct TargetRules<'a> {
	target: &'a Target,
	ruler: IndexerRuler,
	folders: HashMap<PathBuf, bool>,
}

struct Kind {
	is_dir: bool,
}

impl MetadataForIndexerRules for Kind {
	fn is_dir(&self) -> bool {
		self.is_dir
	}
}

impl<'a> TargetRules<'a> {
	async fn new(target: &'a Target) -> Self {
		let ruler = build_default_ruler(target.rules.clone(), &target.root, &target.folder).await;
		Self {
			target,
			ruler,
			folders: HashMap::new(),
		}
	}

	async fn rejects(&self, path: &Path, is_dir: bool) -> bool {
		matches!(
			self.ruler.evaluate_path(path, &Kind { is_dir }).await,
			Ok(RulerDecision::Reject)
		)
	}

	/// Whether the rules exclude a file, by its own name or by that of a folder above it.
	async fn reject(&mut self, file: &Path) -> bool {
		let root = self.target.root.as_path();
		for folder in file
			.ancestors()
			.skip(1)
			.take_while(|folder| *folder != root && folder.starts_with(root))
		{
			let is_rejected = match self.folders.get(folder) {
				Some(known) => *known,
				None => {
					let is_rejected = self.rejects(folder, true).await;
					self.folders.insert(folder.to_path_buf(), is_rejected);
					is_rejected
				}
			};
			if is_rejected {
				return true;
			}
		}
		self.rejects(file, false).await
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	fn location(name: &str, path: &str) -> LocationRoot {
		LocationRoot {
			uuid: Uuid::nil(),
			name: Some(name.into()),
			index_mode: "content".into(),
			job_policies: None,
			volume_id: Some(1),
			path: path.into(),
		}
	}

	#[test]
	fn a_copy_keeps_its_folders_below_the_name_of_the_location() {
		let place = |name: &str, path: &str| {
			place_of(Path::new(path), &[location(name, "/home/sam/Pictures")])
		};
		let folder = Path::new("2019").join("beach.jpg");
		assert_eq!(
			place("Photos", "/home/sam/Pictures/2019/beach.jpg"),
			Path::new("Photos").join(&folder)
		);
		// The name of a location is free text.
		assert_eq!(
			place("a/b: c", "/home/sam/Pictures/2019/beach.jpg"),
			Path::new("a_b_ c").join(&folder)
		);
		assert_eq!(
			place("Photos?", "/home/sam/Pictures/2019/beach.jpg"),
			Path::new("Photos_").join(&folder)
		);
		assert_eq!(
			place("<\"*|>. .", "/home/sam/Pictures/2019/beach.jpg"),
			Path::new("_____").join(&folder)
		);
		// The name of a file is not changed, or nobody would find it.
		assert_eq!(
			place("Photos", "/home/sam/Pictures/what?.jpg"),
			Path::new("Photos").join("what?.jpg")
		);
		for name in ["..", " ", "."] {
			assert_eq!(
				place(name, "/home/sam/Pictures/2019/beach.jpg"),
				Path::new("_").join(&folder)
			);
		}
		assert_eq!(
			place("Photos", "/srv/removed location/notes.txt"),
			Path::new("notes.txt")
		);
	}

	#[tokio::test]
	async fn the_rules_of_the_target_apply_to_every_folder_of_a_copy() {
		let root = Path::new("/mnt/backup");
		let target = Target::for_test(root.join("copies"), root);
		let mut rules = TargetRules::new(&target).await;
		let mut rejected = async |place: &str| rules.reject(&target.folder.join(place)).await;
		assert!(!rejected("Photos/2019/beach.jpg").await);
		assert!(rejected("node_modules/index.js").await);
		assert!(rejected("Photos/node_modules/deep/index.js").await);
		assert!(rejected("Photos/.DS_Store").await);
		assert!(rejected(&format!("Photos/{}1", super::super::PARTIAL_PREFIX)).await);
	}
}
