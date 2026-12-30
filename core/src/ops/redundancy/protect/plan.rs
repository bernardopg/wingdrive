//! What a run would copy, from the index.
//!
//! The preview and the action build the plan with the same code, and its digest says whether both
//! saw the same. The plan does not open the files: a library can have hundreds of thousands of
//! them on a slow disk, and only what the job sees right before it copies counts.

use std::{
	collections::{BTreeMap, HashMap, HashSet},
	path::{Component, Path, PathBuf},
};

use sea_orm::{
	ConnectionTrait, DatabaseConnection, DbBackend, DbErr, FromQueryResult, QueryResult, Statement,
	TransactionTrait,
};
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

/// Files that a plan names for each reason against a copy. The others are only counted.
pub(super) const MAX_NAMED: usize = 1000;

/// What a plan may hold. A library can have more files at risk than fit in memory.
#[derive(Debug, Clone, Copy)]
struct Limits {
	/// Most copies of one run. The state of each file is a row, and a plan has to fit in an answer
	/// that a client waits for.
	copies: usize,
	/// Rows of the index in memory at a time.
	page: usize,
	named: usize,
}

const LIMITS: Limits = Limits {
	copies: 100_000,
	page: 2000,
	named: MAX_NAMED,
};

/// A file of the index.
#[derive(Debug, Clone, FromQueryResult)]
pub(super) struct IndexedFile {
	id: i32,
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

/// Files of the index. `rest` is what follows the joins of the statement.
async fn indexed_files(db: &impl ConnectionTrait, rest: &str) -> Result<Vec<IndexedFile>, DbErr> {
	IndexedFile::find_by_statement(Statement::from_string(
		DbBackend::Sqlite,
		format!(
			"SELECT entries.id, entries.uuid, entries.name, entries.extension, entries.size, \
			   entries.modified_at, entries.volume_id, entries.content_id, c.content_hash, \
			   dp.path AS folder \
			 FROM entries LEFT JOIN content_identities c ON c.id = entries.content_id \
			 LEFT JOIN directory_paths dp ON dp.entry_id = entries.parent_id {rest}"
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
	let condition = uuid_condition(&[file]);
	let file = EntryKind::File as i32;
	let rest = format!("WHERE entries.kind = {file} AND {condition} LIMIT 1");
	Ok(indexed_files(db, &rest).await?.pop())
}

/// Conditions on `entries` that select the files. A long list of files needs several. `runs` is the
/// database with the runs.
async fn conditions(
	runs: &DatabaseConnection,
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
		ProtectSelection::Run(run) => by_uuid(&store::unprotected(runs, *run).await?),
	})
}

/// Physical disks of the selected files that only one disk holds, by their number in the index.
/// None stands for an unknown one.
pub(super) async fn source_disks(
	library: &Library,
	copies: &CopyIndex,
	selection: &ProtectSelection,
) -> Result<HashSet<Option<usize>>, QueryError> {
	#[derive(FromQueryResult)]
	struct Row {
		volume_id: Option<i32>,
	}
	let db = library.db().conn();
	let mut disks = HashSet::new();
	for condition in conditions(store::db(library), copies, selection).await? {
		let rows = Row::find_by_statement(Statement::from_string(
			DbBackend::Sqlite,
			format!("SELECT DISTINCT entries.volume_id FROM entries WHERE {condition}"),
		))
		.all(db)
		.await?;
		disks.extend(
			rows.iter()
				.filter_map(|row| Some(volume_of(copies, row.volume_id)?.disk)),
		);
	}
	Ok(disks)
}

/// The selected files in the order of their content, a page at a time.
///
/// All paths of a content follow each other. So one look at a content decides which path gets the
/// copy and that the others are covered by it, and nothing about it has to stay in memory.
enum Selected {
	/// The index says which files these are, so their number has no limit.
	AtRisk {
		volume: Option<i32>,
		/// Content, volume and entry of the last file.
		last: (i32, i32, i32),
	},
	/// Content and entry of files that a client or a run named.
	Named(std::vec::IntoIter<(Option<i32>, i32)>),
}

impl Selected {
	async fn new(
		db: &impl ConnectionTrait,
		selection: &ProtectSelection,
		copies: &CopyIndex,
		conditions: Vec<String>,
	) -> Result<Self, DbErr> {
		let volume = match selection {
			ProtectSelection::AtRisk => None,
			ProtectSelection::Volume(uuid) => copies
				.volumes
				.iter()
				.find(|volume| volume.model.uuid == *uuid)
				.map(|volume| volume.model.id),
			ProtectSelection::Files(_) | ProtectSelection::Run(_) => {
				let mut files = Vec::new();
				for condition in conditions {
					let rows = db
						.query_all_raw(Statement::from_string(
							DbBackend::Sqlite,
							format!(
								"SELECT entries.content_id, entries.id FROM entries \
								 WHERE entries.kind = {file} AND {condition}",
								file = EntryKind::File as i32,
							),
						))
						.await?;
					let pair = |row: QueryResult| {
						Ok::<_, DbErr>((row.try_get("", "content_id")?, row.try_get("", "id")?))
					};
					for row in rows {
						files.push(pair(row)?);
					}
				}
				files.sort_unstable();
				return Ok(Self::Named(files.into_iter()));
			}
		};
		Ok(Self::AtRisk {
			volume,
			last: (i32::MIN, i32::MIN, i32::MIN),
		})
	}

	/// The next files, or none after the last one.
	async fn next(
		&mut self,
		db: &impl ConnectionTrait,
		copies: &CopyIndex,
		page: usize,
	) -> Result<Vec<IndexedFile>, DbErr> {
		match self {
			Self::Named(files) => {
				let ids: Vec<String> = files.take(page).map(|(_, id)| id.to_string()).collect();
				let rest = format!(
					"WHERE entries.id IN ({}) ORDER BY entries.content_id, entries.id",
					ids.join(",")
				);
				if ids.is_empty() {
					return Ok(Vec::new());
				}
				indexed_files(db, &rest).await
			}
			Self::AtRisk { volume, last } => {
				let rest = at_risk_page_sql(copies, *volume, *last, page);
				let rows = indexed_files(db, &rest).await?;
				if let Some(row) = rows.last() {
					*last = (
						row.content_id.unwrap_or_default(),
						row.volume_id.unwrap_or_default(),
						row.id,
					);
				}
				Ok(rows)
			}
		}
	}
}

/// The files at risk after this content, volume and entry.
///
/// A page reads only its own contents, each with at least one file of the selection. The first one
/// can be used up, so there is room for one more. The unary plus keeps SQLite on
/// `idx_entries_content_volume`, which has the files in this order. Without it, each page reads
/// every file of the library.
fn at_risk_page_sql(
	copies: &CopyIndex,
	volume: Option<i32>,
	(content, on, id): (i32, i32, i32),
	page: usize,
) -> String {
	let contents = copies.contents_sql(RedundancyStatus::AtRisk, volume, content, page + 1);
	let volume = volume.map_or(String::new(), |volume| {
		format!("AND +entries.volume_id = {volume} ")
	});
	format!(
		"WHERE +entries.kind = {file} AND entries.volume_id IS NOT NULL \
		 AND +entries.volume_id IN ({volumes}) {volume}\
		 AND entries.content_id IN ({contents}) \
		 AND (entries.content_id, entries.volume_id, entries.id) > ({content}, {on}, {id}) \
		 ORDER BY entries.content_id, entries.volume_id, entries.id LIMIT {page}",
		file = EntryKind::File as i32,
		volumes = copies.volume_ids_sql(),
	)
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

#[derive(Debug, Clone, PartialEq)]
pub(super) struct BlockedEntry {
	pub file: Uuid,
	pub path: PathBuf,
	pub size: u64,
}

/// The files that one reason keeps from a copy.
#[derive(Debug, Default, PartialEq)]
pub(super) struct Blocked {
	pub count: u32,
	pub bytes: u64,
	/// The first of them, up to [`MAX_NAMED`].
	pub first: Vec<BlockedEntry>,
}

/// In the order of the reasons, so that an answer is the same every time.
type BlockedByReason = BTreeMap<ProtectProblem, Blocked>;

/// Whether a content gets a copy, as far as its paths were read.
#[derive(Debug, Default)]
struct Content {
	id: Option<i32>,
	fate: Fate,
	/// Its paths that cannot be the source.
	blocked: BlockedByReason,
}

#[derive(Debug, Default, PartialEq)]
enum Fate {
	#[default]
	Open,
	Planned,
	/// The run already has as many copies as it may make.
	LeftOut,
}

#[derive(Debug)]
pub(super) struct Plan {
	/// The folder with its disk, or why it cannot receive copies.
	pub target: Result<Target, TargetProblem>,
	pub files: Vec<PlannedFile>,
	pub blocked: BlockedByReason,
	pub covered: u32,
	/// Files that another run can still protect.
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
		let conditions = conditions(store::db(library), &copies, selection).await?;
		let mut plan = Self::empty(Target::find(library, &copies, &locations, folder).await);
		let Ok(target) = plan.target.clone() else {
			return Ok(plan);
		};
		// Every page has to show the same index. A file that gets another content between two
		// pages would be in the plan twice, or in none of its numbers.
		let snapshot = db.begin().await?;
		let mut selected = Selected::new(&snapshot, selection, &copies, conditions).await?;
		plan.fill(
			&snapshot,
			&copies,
			&locations,
			&target,
			&mut selected,
			LIMITS,
		)
		.await?;
		snapshot.rollback().await?;

		plan.available_bytes = target.free_bytes();
		let needed = plan.total_bytes.saturating_add(RESERVE_BYTES);
		if !plan.files.is_empty() && plan.available_bytes.is_some_and(|free| free < needed) {
			plan.target = Err(TargetProblem::NoSpace);
		}
		Ok(plan)
	}

	fn empty(target: Result<Target, TargetProblem>) -> Self {
		Self {
			target,
			files: Vec::new(),
			blocked: BTreeMap::new(),
			covered: 0,
			left_out: 0,
			total_bytes: 0,
			available_bytes: None,
		}
	}

	/// Reads every selected file and decides what happens to it.
	///
	/// Files that can never be copied to this target do not use up the limit, and the files after
	/// the last copy are still counted, by the reason that applies to them.
	async fn fill(
		&mut self,
		db: &impl ConnectionTrait,
		copies: &CopyIndex,
		locations: &[LocationRoot],
		target: &Target,
		selected: &mut Selected,
		limits: Limits,
	) -> Result<(), DbErr> {
		let mut rules = TargetRules::new(target).await;
		let mut current = Content::default();
		loop {
			let rows = selected.next(db, copies, limits.page).await?;
			if rows.is_empty() {
				break;
			}
			let mut contents: Vec<i32> = rows.iter().filter_map(|row| row.content_id).collect();
			contents.dedup();
			let statuses = copies.statuses(db, &contents).await?;
			for row in rows {
				let Some(file) = row.uuid else {
					continue;
				};
				// Files without a hash have nothing in common.
				if row.content_id.is_none() || row.content_id != current.id {
					self.close(std::mem::take(&mut current), limits);
					current.id = row.content_id;
				}
				match current.fate {
					Fate::Open => {}
					Fate::Planned => {
						self.covered += 1;
						continue;
					}
					Fate::LeftOut => {
						self.left_out += 1;
						continue;
					}
				}
				let status = row.content_id.and_then(|id| statuses.get(&id).copied());
				let size = u64::try_from(row.size).unwrap_or_default();
				let mut problem = blocked_by_index(copies, target, &row, status);
				let path = row.path();
				let place = place_of(&path, locations);
				if problem.is_none() && rules.reject(&target.folder.join(&place)).await {
					problem = Some(ProtectProblem::ExcludedByRules);
				}
				match (problem, row.content_hash) {
					(None, Some(_)) if self.files.len() == limits.copies => {
						current.fate = Fate::LeftOut;
						self.left_out += 1;
					}
					(None, Some(content_hash)) => {
						current.fate = Fate::Planned;
						self.total_bytes += size;
						self.files.push(PlannedFile {
							file,
							source: path,
							place,
							content_hash,
							size,
							modified_ms: row.modified_at.timestamp_millis(),
						});
					}
					(problem, _) => {
						let reason = problem.unwrap_or(ProtectProblem::Unhashed);
						let blocked = current.blocked.entry(reason).or_default();
						blocked.count += 1;
						blocked.bytes += size;
						if blocked.first.len() < limits.named {
							blocked.first.push(BlockedEntry { file, path, size });
						}
					}
				}
			}
		}
		self.close(current, limits);
		if self.files.is_empty() && self.blocked.keys().eq([&ProtectProblem::SameDisk]) {
			self.target = Err(TargetProblem::SameDisk);
		}
		Ok(())
	}

	/// Counts the paths of a content that cannot be its source. A copy of another path protects
	/// them too.
	fn close(&mut self, content: Content, limits: Limits) {
		let count = content
			.blocked
			.values()
			.map(|blocked| blocked.count)
			.sum::<u32>();
		match content.fate {
			Fate::Planned => self.covered += count,
			Fate::LeftOut => self.left_out += count,
			Fate::Open => {
				for (reason, more) in content.blocked {
					let blocked = self.blocked.entry(reason).or_default();
					blocked.count += more.count;
					blocked.bytes += more.bytes;
					let room = limits.named - blocked.first.len();
					blocked.first.extend(more.first.into_iter().take(room));
				}
			}
		}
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
	// The target is always on this device.
	let here = volume_of(copies, Some(target.volume_id))
		.map_or_else(crate::device::get_current_device_id, |volume| {
			volume.model.device_id
		});
	if volume.model.device_id != here {
		return Some(ProtectProblem::OtherDevice);
	}
	if !volume.is_reachable {
		return Some(ProtectProblem::SourceOffline);
	}
	// One disk can have two names, so only the index knows which volumes share it.
	let target_disk = volume_of(copies, Some(target.volume_id)).and_then(|volume| volume.disk);
	match (volume.disk, target_disk) {
		(None, _) => Some(ProtectProblem::SourceDiskUnknown),
		(Some(source), Some(target)) if source != target => None,
		_ => Some(ProtectProblem::SameDisk),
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
					// The files of a folder were indexed together, so an old answer is seldom
					// asked for again.
					if self.folders.len() == 10_000 {
						self.folders.clear();
					}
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
	use crate::{
		infra::db::{entities::volume, Database},
		ops::redundancy::copies::tests::volume,
	};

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

	/// An index with files on volumes that a test can choose. Each volume has the folder `/v<id>`.
	struct Index {
		db: Database,
		copies: CopyIndex,
		files: i64,
		_dir: tempfile::TempDir,
	}

	/// The disk `disk-a` has two partitions, and the second one is not mounted. The target is on
	/// `disk-b`, which has another partition whose reader knew one more name of the disk.
	const SOURCE: i32 = 1;
	const TARGET: i32 = 2;
	const PEER: i32 = 3;
	const AWAY: i32 = 4;
	const UNMOUNTED: i32 = 5;
	const BESIDE_TARGET: i32 = 6;

	impl Index {
		async fn new() -> Self {
			let dir = tempfile::tempdir().unwrap();
			let db = Database::create(&dir.path().join("library.db"))
				.await
				.unwrap();
			db.migrate().await.unwrap();
			let (here, peer) = (Uuid::from_u128(6), Uuid::from_u128(7));
			let volumes = [
				(SOURCE, here, "v2:sdisk-a", true),
				(TARGET, here, "v2:sdisk-b", true),
				(PEER, peer, "v2:sdisk-c", true),
				(AWAY, here, "v2:sdisk-d", false),
				(UNMOUNTED, here, "v2:sdisk-a", false),
				(BESIDE_TARGET, here, "v2:wnaa.sdisk-b", true),
			];
			for (id, ..) in volumes {
				let folder = format!(
					"INSERT INTO entries (id, name, kind, size, aggregate_size, child_count, \
					   file_count, created_at, modified_at) \
					 VALUES ({id}, 'v{id}', 1, 0, 0, 0, 0, '2026-01-01T00:00:00Z', \
					   '2026-01-01T00:00:00Z'); \
					 INSERT INTO directory_paths (entry_id, path) VALUES ({id}, '/v{id}')"
				);
				db.conn().execute_unprepared(&folder).await.unwrap();
			}
			let models = volumes.map(|(id, device, disk, is_reachable)| volume::Model {
				physical_disk: Some(disk.into()),
				is_online: is_reachable,
				..volume(id, device, None)
			});
			let copies = CopyIndex::new(models.into(), here, |_| true);
			Self {
				db,
				copies,
				files: 0,
				_dir: dir,
			}
		}

		/// Adds a file of 10 bytes, with the number of its content or without a hash.
		async fn add(&mut self, content: Option<i32>, volume: i32, name: &str) -> Uuid {
			self.files += 1;
			let uuid = Uuid::from_u128(1000 + self.files as u128);
			let hash = content.map_or("NULL".to_string(), |content| content.to_string());
			let known = content.map_or(String::new(), |content| {
				format!(
					"INSERT OR IGNORE INTO content_identities (id, uuid, content_hash, kind_id, \
					   total_size, first_seen_at, last_verified_at) \
					 SELECT {content}, x'{uuid}', 'hash {content}', MIN(id), 10, \
					   '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z' FROM content_kinds; ",
					uuid = Uuid::from_u128(content as u128).simple(),
				)
			});
			let file = format!(
				"{known}INSERT INTO entries (uuid, name, kind, size, aggregate_size, child_count, \
				   file_count, created_at, modified_at, parent_id, volume_id, content_id) \
				 VALUES (x'{}', '{name}', 0, 10, 10, 0, 0, '2026-01-01T00:00:00Z', \
				   '2026-01-01T00:00:00Z', {volume}, {volume}, {hash})",
				uuid.simple(),
			);
			self.db.conn().execute_unprepared(&file).await.unwrap();
			uuid
		}

		async fn plan(&self, selection: &ProtectSelection, copies: usize, page: usize) -> Plan {
			let db = self.db.conn();
			let limits = Limits {
				copies,
				page,
				named: 2,
			};
			let conditions = conditions(db, &self.copies, selection).await.unwrap();
			let mut selected = Selected::new(db, selection, &self.copies, conditions)
				.await
				.unwrap();
			let target = Target::for_test("/v2/copies".into(), Path::new("/v2"));
			let locations = [location("Photos", "/v1")];
			let mut plan = Plan::empty(Ok(target.clone()));
			plan.fill(db, &self.copies, &locations, &target, &mut selected, limits)
				.await
				.unwrap();
			plan
		}
	}

	/// The files of a plan by name, and how many files each reason keeps from a copy.
	fn summary(plan: &Plan) -> (Vec<String>, Vec<(ProtectProblem, u32)>) {
		let name = |file: &PlannedFile| file.source.file_name().unwrap().to_str().unwrap().into();
		(
			plan.files.iter().map(name).collect(),
			plan.blocked
				.iter()
				.map(|(why, b)| (*why, b.count))
				.collect(),
		)
	}

	/// The defect: the limit cut the rows of the index, so files that no run can ever copy to this
	/// target filled it, and the preview said for good that every file is on the target disk.
	#[tokio::test]
	async fn files_that_cannot_be_copied_here_do_not_use_up_the_limit() {
		let mut index = Index::new().await;
		let mut content = 0;
		for (volume, count) in [(TARGET, 7), (PEER, 4), (AWAY, 5), (SOURCE, 2)] {
			for number in 0..count {
				content += 1;
				let name = format!("{volume}-{number}");
				index.add(Some(content), volume, &name).await;
			}
		}
		let plan = index.plan(&ProtectSelection::AtRisk, 3, 2).await;
		let (files, blocked) = summary(&plan);
		assert_eq!(files, ["1-0", "1-1"]);
		assert!(plan.target.is_ok(), "{:?}", plan.target);
		assert_eq!((plan.left_out, plan.covered, plan.total_bytes), (0, 0, 20));
		assert_eq!(
			blocked,
			[
				(ProtectProblem::OtherDevice, 4),
				(ProtectProblem::SourceOffline, 5),
				(ProtectProblem::SameDisk, 7),
			]
		);
		let same_disk = &plan.blocked[&ProtectProblem::SameDisk];
		assert_eq!(same_disk.bytes, 70);
		let first: Vec<_> = same_disk.first.iter().map(|file| &file.path).collect();
		assert_eq!(first, [Path::new("/v2/2-0"), Path::new("/v2/2-1")]);

		// Files that really are all on the target disk still say so.
		let on_target = ProtectSelection::Volume(index.copies.volumes[1].model.uuid);
		let plan = index.plan(&on_target, 3, 2).await;
		assert_eq!(plan.target.unwrap_err(), TargetProblem::SameDisk);
	}

	/// Two texts can name one disk. A copy beside the original would look like a second one.
	#[tokio::test]
	async fn a_disk_with_two_names_gets_no_copy_of_its_own_files() {
		let mut index = Index::new().await;
		index
			.add(Some(1), BESIDE_TARGET, "on the target disk")
			.await;
		index.add(Some(2), SOURCE, "elsewhere").await;
		let plan = index.plan(&ProtectSelection::AtRisk, 3, 2).await;
		let (files, blocked) = summary(&plan);
		assert_eq!(files, ["elsewhere"]);
		assert_eq!(blocked, [(ProtectProblem::SameDisk, 1)]);
	}

	/// The size of a page decides only how much is in memory. The paths of a content can be on
	/// both sides of its end, and the files after the last copy still count.
	#[tokio::test]
	async fn the_pages_do_not_change_the_plan() {
		let mut index = Index::new().await;
		let mut all = Vec::new();
		for (content, volume, name) in [
			(Some(1), SOURCE, "one"),
			(Some(1), SOURCE, "one again"),
			(Some(1), SOURCE, "one more"),
			// The rules of the target exclude the first path, and the second one gets the copy.
			(Some(2), SOURCE, ".gitignore"),
			(Some(2), SOURCE, "two"),
			(Some(3), UNMOUNTED, "three on the other partition"),
			(Some(3), SOURCE, "three"),
			(Some(4), SOURCE, ".gitkeep"),
			(Some(5), TARGET, "five"),
			(Some(5), TARGET, "five again"),
			// On two disks, so not at risk.
			(Some(6), SOURCE, "six"),
			(Some(6), TARGET, "six"),
			// Over the limit of three copies.
			(Some(7), SOURCE, "seven"),
			(Some(7), SOURCE, "seven again"),
			(Some(8), SOURCE, ".gitconfig"),
			(Some(8), SOURCE, "eight"),
			(Some(9), TARGET, "nine"),
			(None, SOURCE, "no hash"),
			(None, SOURCE, "no hash either"),
			(None, SOURCE, "nor this one"),
		] {
			all.push(index.add(content, volume, name).await);
		}

		let on_source = ProtectSelection::Volume(index.copies.volumes[0].model.uuid);
		let excluded = (ProtectProblem::ExcludedByRules, 1);
		for (selection, covered, blocked) in [
			(
				ProtectSelection::AtRisk,
				4,
				vec![(ProtectProblem::SameDisk, 3), excluded],
			),
			(on_source, 3, vec![excluded]),
			(
				ProtectSelection::Files(all.iter().rev().chain(&all).copied().collect()),
				4,
				vec![
					(ProtectProblem::AlreadyProtected, 2),
					(ProtectProblem::Unhashed, 3),
					(ProtectProblem::SameDisk, 3),
					excluded,
				],
			),
		] {
			let folder = Path::new("/v2/copies");
			let whole = index.plan(&selection, 3, 1000).await;
			assert_eq!(
				summary(&whole),
				(
					vec!["one".into(), "two".into(), "three".into()],
					blocked.clone()
				),
				"{selection:?}"
			);
			assert_eq!(whole.covered, covered, "{selection:?}");
			assert_eq!(whole.left_out, 4, "{selection:?}");
			for page in 1..=all.len() {
				let paged = index.plan(&selection, 3, page).await;
				assert_eq!(paged.digest(folder), whole.digest(folder), "page {page}");
				assert_eq!(paged.blocked, whole.blocked, "page {page}");
				assert_eq!(
					(paged.covered, paged.left_out, paged.total_bytes),
					(whole.covered, whole.left_out, whole.total_bytes),
					"page {page}"
				);
			}
			// Without a limit, nothing is left out and the others keep their reasons.
			let open = index.plan(&selection, 100, 4).await;
			let (files, reasons) = summary(&open);
			assert_eq!(files, ["one", "two", "three", "seven", "eight"]);
			assert_eq!((reasons, open.left_out), (blocked, 0));
			assert_ne!(open.digest(folder), whole.digest(folder));
		}
	}

	/// SQLite chose the index on the kind by itself. The pages of a million files at risk took 69
	/// seconds with it and take 3 with the one on the content.
	#[tokio::test]
	async fn a_page_reads_only_its_own_contents() {
		let index = Index::new().await;
		for volume in [None, Some(SOURCE)] {
			let page = at_risk_page_sql(&index.copies, volume, (500, 1, 1), 2000);
			let steps = Statement::from_string(
				DbBackend::Sqlite,
				format!("EXPLAIN QUERY PLAN SELECT entries.id FROM entries {page}"),
			);
			let steps = index.db.conn().query_all_raw(steps).await.unwrap();
			let steps: Vec<String> = steps
				.iter()
				.map(|row| row.try_get("", "detail").unwrap())
				.collect();
			let by_content = |step: &&String| step.contains("idx_entries_content_volume");
			assert_eq!(steps.iter().filter(by_content).count(), 2, "{steps:?}");
			assert!(!steps.iter().any(|s| s.contains("TEMP")), "{steps:?}");
		}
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
