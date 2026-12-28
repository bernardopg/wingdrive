//! # Protect job
//!
//! Makes the copies of one run, a file at a time. The state of each file is saved before the
//! step that depends on it, and an unfinished file always starts from the beginning: its
//! temporary file is deleted, and a copy that already has its final name is recognized by its
//! bytes. That is why a restart after any step still ends with one copy.

use std::{
	path::{Path, PathBuf},
	sync::{atomic::AtomicBool, Arc, Mutex as StdMutex},
	time::Duration,
};

use anyhow::Context;
use sea_orm::{sea_query::Expr, ColumnTrait, DbErr, EntityTrait, QueryFilter};
use serde::{Deserialize, Serialize};
use tokio::fs;
use tracing::{debug, warn};
use uuid::Uuid;

use super::{
	output::ProtectProblem,
	plan::{blocked_by_index, indexed_file},
	store,
	target::{held_by, location_of, locations, volume_of, Held, Target},
	PARTIAL_PREFIX,
};
use crate::{
	domain::{addressing::WingPath, content_identity::ContentHashGenerator},
	infra::{
		db::entities::entry,
		fs::free_space::ensure_space_for,
		job::{database::protect_file, hold, prelude::*},
	},
	library::Library,
	ops::{
		files::{
			copy::{
				job::SpeedTracker,
				strategy::{already_published, is_interruption, write_file_contents},
			},
			plan::names_like,
			undo::rename_no_replace_blocking,
		},
		indexing::{
			change_detection::{
				apply_batch, build_dir_entry, ChangeConfig, ChangeHandler, ChangeType,
				DatabaseAdapter,
			},
			presence::Presence,
		},
		redundancy::copies::{CopyIndex, RedundancyStatus},
	},
};

/// Copies are made one at a time in the whole process. Two runs can hold the same content, and
/// the second one has to see what the first one added to the index.
static ONE_COPY: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// Waits until no run copies or cleans up. A pause or a cancel ends the wait.
async fn turn(ctx: &JobContext<'_>) -> JobResult<tokio::sync::MutexGuard<'static, ()>> {
	loop {
		tokio::select! {
			turn = ONE_COPY.lock() => return Ok(turn),
			() = tokio::time::sleep(Duration::from_millis(100)) => ctx.check_interrupt().await?,
		}
	}
}

/// Makes the verified second copies of one approved run
#[derive(Debug, Serialize, Deserialize, Job)]
pub struct RedundancyProtectJob {
	/// The run in the job database, which has the files and the target
	pub run_id: Uuid,
}

impl Job for RedundancyProtectJob {
	const NAME: &'static str = "redundancy_protect";
	const RESUMABLE: bool = true;
	const DESCRIPTION: Option<&'static str> =
		Some("Make a verified copy of files that only one disk holds");
}

impl crate::infra::job::traits::DynJob for RedundancyProtectJob {
	fn job_name(&self) -> &'static str {
		Self::NAME
	}

	fn dedup_key(&self) -> Option<String> {
		Some(self.run_id.to_string())
	}
}

/// Result of a protect job
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProtectJobOutput {
	pub run_id: Uuid,
	pub protected_count: u32,
	pub failed_count: u32,
	pub total_bytes: u64,
}

impl From<ProtectJobOutput> for JobOutput {
	fn from(output: ProtectJobOutput) -> Self {
		Self::custom(output)
	}
}

/// Why a file has no result yet, or why the whole run ends.
enum Stop {
	/// This file stays at risk. The others go on.
	File(ProtectProblem, Option<String>),
	/// Nothing more can be copied to the target.
	Target(String),
	/// Paused or cancelled.
	Interrupted,
	Database(DbErr),
}

impl From<DbErr> for Stop {
	fn from(error: DbErr) -> Self {
		Self::Database(error)
	}
}

impl From<JobError> for Stop {
	fn from(_: JobError) -> Self {
		// Only the checks for an interruption are converted.
		Self::Interrupted
	}
}

fn file(problem: ProtectProblem) -> Stop {
	Stop::File(problem, None)
}

fn because(problem: ProtectProblem, detail: impl ToString) -> Stop {
	Stop::File(problem, Some(detail.to_string()))
}

/// What a file looked like before it was copied.
#[derive(PartialEq)]
struct Seen {
	size: u64,
	modified: Option<std::time::SystemTime>,
	/// Changes with every write on Unix, also when the program puts the time back.
	#[cfg(unix)]
	inode: (u64, i64, i64),
}

impl Seen {
	fn of(metadata: &std::fs::Metadata) -> Self {
		#[cfg(unix)]
		use std::os::unix::fs::MetadataExt;
		Self {
			size: metadata.len(),
			modified: metadata.modified().ok(),
			#[cfg(unix)]
			inode: (metadata.ino(), metadata.ctime(), metadata.ctime_nsec()),
		}
	}
}

#[async_trait::async_trait]
impl JobHandler for RedundancyProtectJob {
	type Output = ProtectJobOutput;

	async fn run(&mut self, ctx: JobContext<'_>) -> JobResult<Self::Output> {
		let library = ctx.library();
		let run = store::run(store::db(library), self.run_id)
			.await?
			.ok_or_else(|| JobError::execution("The run is not on record anymore"))?;
		store::set_job(store::db(library), self.run_id, ctx.id()).await?;
		store::take_over(store::db(library), self.run_id).await?;

		let gone = match self.target(&ctx, Path::new(&run.target), &run.disk).await {
			Ok(target) => {
				delete_leftovers(&ctx, &target).await?;
				self.copy_files(&ctx, &target).await?
			}
			Err(reason) => Some(reason),
		};
		if let Some(reason) = &gone {
			ctx.log(format!("The run stops: {reason}"));
			store::fail_rest(
				store::db(library),
				self.run_id,
				ProtectProblem::TargetUnavailable,
				reason,
			)
			.await?;
		}
		hold::at("finished", Path::new(&run.target)).await;
		store::finish(store::db(library), self.run_id).await?;

		let id = self.run_id.to_string();
		let counts = store::counts(store::db(library), &id).await?;
		let failed = counts.failed;
		ctx.log(format!(
			"{} protected, {failed} still at risk",
			counts.protected
		));
		// Clients read the status of the job. One that protected nothing, or that lost its disk,
		// must not look like a success.
		if failed > 0 && (gone.is_some() || counts.protected == 0) {
			let reason = match gone {
				Some(reason) => reason,
				None => store::failures(store::db(library), &id, 1)
					.await?
					.first()
					.map(|first| {
						let name = first.path.file_name().unwrap_or(first.path.as_os_str());
						format!("{}: {}", name.to_string_lossy(), first.problem.message())
					})
					.unwrap_or_default(),
			};
			return Err(JobError::execution(format!(
				"{failed} of {} files are still at risk. {reason}",
				counts.files - counts.retried,
			)));
		}
		Ok(ProtectJobOutput {
			run_id: self.run_id,
			protected_count: counts.protected,
			failed_count: failed,
			total_bytes: counts.protected_bytes,
		})
	}
}

impl RedundancyProtectJob {
	/// The approved target, or why it cannot be used now.
	async fn target(
		&self,
		ctx: &JobContext<'_>,
		folder: &Path,
		disk: &str,
	) -> Result<Target, String> {
		// The run can start long after its approval. The volumes are detected again, so that the
		// comparison is with the disk that is there now.
		let mut seen = None;
		if let Some(volumes) = ctx.volume_manager() {
			if let Err(error) = volumes.refresh_volumes().await {
				warn!(%error, "Could not detect the volumes again before a protect run");
			}
			seen = volumes.volume_for_path(folder).await;
		}
		let library = ctx.library();
		let db = library.db().conn();
		let copies = CopyIndex::load(db).await.map_err(|e| e.to_string())?;
		let locations = locations(db).await.map_err(|e| e.to_string())?;
		let mut target = Target::find(library, &copies, &locations, folder)
			.await
			.map_err(|problem| problem.message().to_string())?;
		let seen = seen.and_then(|volume| volume.physical_disk);
		if target.disk != disk || seen.is_some_and(|seen| seen != disk) {
			return Err("another disk is at the place of the approved one".to_string());
		}
		target.hold().await?;
		target.recheck(library).await?;
		Ok(target)
	}

	/// Copies every file without a result. Returns the reason when the target is gone.
	async fn copy_files(&self, ctx: &JobContext<'_>, target: &Target) -> JobResult<Option<String>> {
		let library = ctx.library();
		let run = self.run_id.to_string();
		let mut progress = RunProgress::new(store::counts(store::db(library), &run).await?);
		let mut last = 0;
		while let Some(row) = store::next(store::db(library), self.run_id, last).await? {
			crate::infra::job::budget::pace(ctx).await?;
			ctx.check_interrupt().await?;
			last = row.id;
			progress.start(ctx, &row);
			match self.copy_one(ctx, target, &row, &progress).await {
				Ok(copy) => {
					store::protected(store::db(library), row.id, copy.as_deref()).await?;
					progress.finish(&row, false);
				}
				Err(Stop::File(problem, detail)) => {
					ctx.add_non_critical_error(format!(
						"{} stays at risk: {}{}",
						row.source,
						problem.message(),
						detail
							.as_ref()
							.map(|d| format!(" ({d})"))
							.unwrap_or_default(),
					));
					store::failed(store::db(library), row.id, problem, detail).await?;
					progress.finish(&row, true);
				}
				Err(Stop::Target(reason)) => return Ok(Some(reason)),
				Err(Stop::Interrupted) => return Err(JobError::Interrupted),
				Err(Stop::Database(error)) => return Err(error.into()),
			}
		}
		progress.report(ctx, None, 0);
		Ok(None)
	}

	/// Makes one content redundant. Returns the path of the copy, or None when another copy
	/// already did it.
	async fn copy_one(
		&self,
		ctx: &JobContext<'_>,
		target: &Target,
		row: &protect_file::Model,
		progress: &RunProgress,
	) -> Result<Option<PathBuf>, Stop> {
		let _turn = turn(ctx).await?;
		let library = ctx.library();
		let db = library.db().conn();
		target.recheck(library).await.map_err(Stop::Target)?;
		if let Some(partial) = &row.partial {
			delete_partial(library, target, row.id, Path::new(partial))
				.await
				.map_err(|error| because(ProtectProblem::WriteFailed, error))?;
		}

		let entry = row
			.entry
			.parse()
			.map_err(|_| file(ProtectProblem::SourceMissing))?;
		let mut is_hashed_again = false;
		let (source, content, before) = loop {
			let indexed = indexed_file(db, entry)
				.await?
				.ok_or_else(|| file(ProtectProblem::SourceMissing))?;
			let copies = CopyIndex::load(db).await?;
			// The file can have moved since the preview. The index knows where it is now.
			let source = indexed.path();
			let content = indexed.content_id.unwrap_or_default();
			let status = copies.statuses(db, &[content]).await?.remove(&content);
			match blocked_by_index(&copies, target, &indexed, status) {
				// An earlier start of this run made the copy and stopped before it could say so,
				// or somebody else made one. A hash from before the last change proves neither.
				Some(ProtectProblem::AlreadyProtected) => {
					let hash = ContentHashGenerator::generate_content_hash(&source).await;
					if is_hashed_again || hash.is_err() || hash.ok() == indexed.content_hash {
						return Ok(None);
					}
					is_hashed_again = true;
					hash_again(library, entry, &source).await;
					continue;
				}
				Some(problem) => return Err(file(problem)),
				None => {}
			}
			let mount_point = volume_of(&copies, indexed.volume_id)
				.and_then(|volume| volume.model.mount_point.clone())
				.ok_or_else(|| file(ProtectProblem::SourceDiskUnknown))?;
			let seen = match look_at(&source, Path::new(&mount_point), row).await {
				Ok(seen) => seen,
				Err(stop) => {
					if matches!(stop, Stop::File(ProtectProblem::SourceChanged, _)) {
						hash_again(library, entry, &source).await;
					}
					return Err(stop);
				}
			};
			match ContentHashGenerator::generate_content_hash(&source).await {
				Ok(hash) if indexed.content_hash.as_ref() == Some(&hash) => {
					break (source, content, seen);
				}
				// The file is the one of the preview, but the index still has the hash from
				// before its last change. Whether it has a copy is only known after another one.
				Ok(_) if !is_hashed_again => {
					is_hashed_again = true;
					hash_again(library, entry, &source).await;
				}
				Ok(_) => return Err(file(ProtectProblem::SourceChanged)),
				Err(error) => return Err(because(ProtectProblem::SourceUnreadable, error)),
			}
		};

		let size = before.size;
		ensure_space_for(&target.folder, size)
			.map_err(|error| because(ProtectProblem::NoSpace, error))?;
		let wanted = target.folder.join(&row.place);
		let parent = wanted.parent().unwrap_or(&target.folder).to_path_buf();
		self.make_folders(library, target, &parent, &source).await?;

		let published = self
			.publish(ctx, target, row, &source, &wanted, before, progress)
			.await;
		if let Err(Stop::File(ProtectProblem::SourceChanged, _)) = &published {
			hash_again(library, entry, &source).await;
		}
		let copy = published?;
		hold::at("published", &copy).await;
		self.count(ctx, target, &copy, content, row).await?;
		hold::at("indexed", &copy).await;
		Ok(Some(copy))
	}

	/// Creates the folders of a copy one by one. A link among them could lead to another disk,
	/// and `create_dir_all` would follow it.
	///
	/// A new folder gets the permissions of the source folder that it stands for. The files of a
	/// private folder are often readable by themselves.
	async fn make_folders(
		&self,
		library: &Library,
		target: &Target,
		parent: &Path,
		source: &Path,
	) -> Result<(), Stop> {
		let below = parent.strip_prefix(&target.root).unwrap_or(Path::new(""));
		let mut folder = target.root.clone();
		for part in below.components() {
			let above = folder.clone();
			folder.push(part);
			match fs::symlink_metadata(&folder).await {
				Ok(metadata) if metadata.is_dir() => continue,
				Ok(_) => {
					return Err(because(ProtectProblem::FolderTaken, folder.display()));
				}
				Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
				Err(error) => {
					return Err(self.target_error(library, target, Step::Name, error).await)
				}
			}
			match fs::create_dir(&folder).await {
				Ok(()) => {
					let below_target = folder.strip_prefix(&target.folder).map(Path::components);
					if below_target.is_ok_and(|parts| parts.count() > 0) {
						let level = parent.components().count() - folder.components().count();
						if let Some(original) = source.ancestors().nth(level + 1) {
							keep_permissions(&folder, original).await;
						}
					}
					sync_folder(&above).await;
				}
				Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
				Err(error) => {
					return Err(self.target_error(library, target, Step::Name, error).await)
				}
			}
		}
		// The disk can have left between the last check and the first new folder, which is then
		// on the disk below the mount point.
		let (path, point) = (parent.to_path_buf(), target.mount_point.clone());
		let held = tokio::task::spawn_blocking(move || held_by(&path, &point)).await;
		if !matches!(held, Ok(Held::Here)) {
			return Err(Stop::Target(format!(
				"{} is not on the target disk",
				parent.display()
			)));
		}
		Ok(())
	}

	/// Copies the file to a name that is free, or finds an equal file on one of the names.
	#[allow(clippy::too_many_arguments)]
	async fn publish(
		&self,
		ctx: &JobContext<'_>,
		target: &Target,
		row: &protect_file::Model,
		source: &Path,
		wanted: &Path,
		before: Seen,
		progress: &RunProgress,
	) -> Result<PathBuf, Stop> {
		let library = ctx.library();
		let mut place = self
			.find_place(ctx, target, source, wanted, before.size)
			.await?;
		if let Place::Equal(copy) = place {
			self.unchanged(source, &before).await?;
			return Ok(copy);
		}

		let folder = wanted.parent().unwrap_or(&target.folder);
		let partial = folder.join(format!("{PARTIAL_PREFIX}{}", Uuid::new_v4().simple()));
		store::copying(store::db(library), row.id, &partial).await?;
		hold::at("planned", &partial).await;

		let volumes = match ctx.volume_manager() {
			Some(manager) => manager
				.volume_for_path(source)
				.await
				.zip(manager.volume_for_path(&target.root).await),
			None => None,
		};
		let report = |copied: u64, _total: u64| progress.report(ctx, Some(row), copied);
		let written = write_file_contents(
			source,
			&partial,
			volumes.as_ref().map(|(from, to)| (from, to)),
			ctx,
			true,
			before.size,
			Some(&(Box::new(report) as Box<dyn Fn(u64, u64) + Send + Sync + '_>)),
			&AtomicBool::new(false),
		)
		.await;
		let result = match written {
			Ok(bytes) => {
				hold::at("verified", &partial).await;
				async {
					self.unchanged(source, &before).await?;
					if bytes != before.size {
						return Err(file(ProtectProblem::SourceChanged));
					}
					keep_time(library, &partial, before.modified).await;
					loop {
						let name = match &place {
							Place::Free(name) => name.clone(),
							Place::Equal(copy) => return Ok(copy.clone()),
						};
						let (from, to) = (partial.clone(), name.clone());
						let renamed = tokio::task::spawn_blocking(move || {
							rename_no_replace_blocking(&from, &to)
						})
						.await
						.unwrap_or_else(|error| Err(std::io::Error::other(error)));
						match renamed {
							Ok(()) => {
								sync_folder(folder).await;
								return Ok(name);
							}
							// Somebody took the name while the file was copied.
							Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
								place = self
									.find_place(ctx, target, source, wanted, before.size)
									.await?;
							}
							Err(error) => {
								return Err(self
									.target_error(library, target, Step::Name, error)
									.await)
							}
						}
					}
				}
				.await
			}
			Err(error) => Err(self.copy_error(library, target, source, error).await),
		};
		// Gone already after a rename. Anywhere else nothing may stay behind.
		if let Err(error) = delete_partial(library, target, row.id, &partial).await {
			note(
				library,
				"Could not delete an unfinished copy",
				&partial,
				&error,
			);
		}
		result
	}

	/// The first name of `file`, `file (1)`, ... that is free or that an equal file has.
	async fn find_place(
		&self,
		ctx: &JobContext<'_>,
		target: &Target,
		source: &Path,
		wanted: &Path,
		size: u64,
	) -> Result<Place, Stop> {
		let library = ctx.library();
		let names = match names_like(wanted) {
			Ok(names) => names.collect::<Vec<_>>(),
			Err(error) => return Err(because(ProtectProblem::WriteFailed, error)),
		};
		for name in names {
			let metadata = match fs::symlink_metadata(&name).await {
				Ok(metadata) => metadata,
				Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
					return Ok(Place::Free(name));
				}
				Err(error) => {
					return Err(self.target_error(library, target, Step::Name, error).await)
				}
			};
			if !metadata.is_file() || metadata.len() != size {
				continue;
			}
			// Bytes that are still in memory say nothing about the disk.
			if let Ok(copy) = fs::File::open(&name).await {
				let _ = copy.sync_all().await;
				crate::infra::fs::page_cache::forget(&copy);
			}
			match already_published(source, &name, ctx).await {
				Ok(true) => return Ok(Place::Equal(name)),
				Ok(false) => {}
				Err(error) => {
					return Err(self.copy_error(library, target, source, error).await);
				}
			}
		}
		Err(because(ProtectProblem::WriteFailed, "no free name is left"))
	}

	async fn unchanged(&self, source: &Path, before: &Seen) -> Result<(), Stop> {
		match fs::symlink_metadata(source).await {
			Ok(metadata) if Seen::of(&metadata) == *before => Ok(()),
			_ => Err(file(ProtectProblem::SourceChanged)),
		}
	}

	/// Adds the copy to the index and confirms that the content is on two disks now.
	///
	/// The watcher can index the same file at the same moment. Whoever comes second changes
	/// nothing, so only the state of the index afterwards counts.
	async fn count(
		&self,
		ctx: &JobContext<'_>,
		target: &Target,
		copy: &Path,
		content: i32,
		row: &protect_file::Model,
	) -> Result<(), Stop> {
		const ATTEMPTS: u32 = 6;
		let library = ctx.library();
		let mut reason = String::new();
		for attempt in 0..ATTEMPTS {
			if attempt > 0 {
				tokio::time::sleep(Duration::from_millis(100 << attempt)).await;
			}
			if let Err(error) = index_copy(library, target, copy).await {
				if target.recheck(library).await.is_err() {
					return Err(Stop::Target(format!("{error:#}")));
				}
				reason = format!("{error:#}");
				continue;
			}
			let db = library.db().conn();
			let copies = CopyIndex::load(db).await?;
			let status = copies.statuses(db, &[content]).await?.remove(&content);
			let problem = match status {
				Some(RedundancyStatus::Redundant) => return Ok(()),
				// The copy is there and verified. One of the two disks left just now.
				Some(RedundancyStatus::OfflineCopy) => ProtectProblem::OfflineCopy,
				Some(RedundancyStatus::UnknownDisk) => ProtectProblem::UnknownDisk,
				_ => ProtectProblem::NotIndexed,
			};
			if problem != ProtectProblem::NotIndexed {
				return Err(file(problem));
			}
			reason = "the index does not have the content of the copy".to_string();
		}
		ctx.log(format!(
			"{} is verified but not indexed: {reason}",
			row.source
		));
		Err(because(ProtectProblem::NotIndexed, reason))
	}

	/// Tells an error of the target disk from one of the file.
	async fn target_error(
		&self,
		library: &Library,
		target: &Target,
		step: Step,
		error: std::io::Error,
	) -> Stop {
		if let Err(reason) = target.recheck(library).await {
			return Stop::Target(reason);
		}
		because(problem_of(&error, step), error)
	}

	/// An error of a step that reads the source and writes or reads the copy.
	async fn copy_error(
		&self,
		library: &Library,
		target: &Target,
		source: &Path,
		error: std::io::Error,
	) -> Stop {
		let error = anyhow::Error::from(error);
		if is_interruption(&error) {
			return Stop::Interrupted;
		}
		let error = match error.downcast::<std::io::Error>() {
			Ok(error) => error,
			Err(error) => std::io::Error::other(error),
		};
		match self.target_error(library, target, Step::Data, error).await {
			Stop::File(ProtectProblem::WriteFailed, detail) => {
				let problem = match fs::File::open(source).await {
					Ok(_) => ProtectProblem::WriteFailed,
					Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
						ProtectProblem::SourceMissing
					}
					Err(_) => ProtectProblem::SourceUnreadable,
				};
				Stop::File(problem, detail)
			}
			stop => stop,
		}
	}
}

/// Confirms that the source is the file of the preview, on the disk that the index names.
async fn look_at(
	source: &Path,
	mount_point: &Path,
	row: &protect_file::Model,
) -> Result<Seen, Stop> {
	let found = fs::symlink_metadata(source).await;
	let (path, point) = (source.to_path_buf(), mount_point.to_path_buf());
	let held = tokio::task::spawn_blocking(move || held_by(&path, &point))
		.await
		.unwrap_or(Held::NotMounted);
	if held == Held::NotMounted {
		return Err(file(ProtectProblem::SourceOffline));
	}
	let metadata = match found {
		Ok(metadata) => metadata,
		Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
			return Err(file(ProtectProblem::SourceMissing));
		}
		Err(error) => return Err(because(ProtectProblem::SourceUnreadable, error)),
	};
	if held == Held::Elsewhere {
		return Err(because(
			ProtectProblem::SourceDiskUnknown,
			format!("it is not on the volume at {}", mount_point.display()),
		));
	}
	let seen = Seen::of(&metadata);
	let modified_ms = seen.modified.and_then(|time| {
		let since = time.duration_since(std::time::UNIX_EPOCH).ok()?;
		i64::try_from(since.as_millis()).ok()
	});
	// The index keeps the time in milliseconds on some platforms.
	let is_same_time = modified_ms.is_none_or(|time| (time - row.modified_ms).abs() <= 1);
	if metadata.is_file() && seen.size == row.size as u64 && is_same_time {
		Ok(seen)
	} else {
		Err(file(ProtectProblem::SourceChanged))
	}
}

/// Brings the entry of a source up to date, with a new content hash.
///
/// The watcher keeps the hash of a file that changes, so the file would look like its old
/// content until the next scan, and a retry would plan the wrong one. Best effort: without it,
/// the file stays at risk with a reason.
async fn hash_again(library: &Library, entry: Uuid, source: &Path) {
	let updated = async {
		let db = library.db().conn();
		let locations = locations(db).await?;
		let location = location_of(source, &locations).context("the file is in no location")?;
		entry::Entity::update_many()
			.filter(entry::Column::Uuid.eq(entry))
			.col_expr(entry::Column::ContentId, Expr::value(None::<i32>))
			.exec(db)
			.await?;
		let event = wing_fs_watcher::FsEvent::modify(source.to_path_buf());
		crate::ops::indexing::responder::apply(
			library.core_context(),
			library.id(),
			location.uuid,
			event,
			location.rules(library).await,
			location.root(),
			None,
		)
		.await
	};
	if let Err(error) = updated.await {
		note(
			library,
			"Could not index a changed file again",
			source,
			&error,
		);
	}
}

/// What a step did on the target disk when it failed.
#[derive(Clone, Copy)]
enum Step {
	/// It looked a name up, or gave one to a file or a folder.
	Name,
	/// It wrote or read bytes.
	Data,
}

/// The problem behind an error of the target disk.
///
/// Every filesystem has its own rules for names. Linux answers a name that exFAT or NTFS cannot
/// store with "invalid argument", which means something else for a write.
fn problem_of(error: &std::io::Error, step: Step) -> ProtectProblem {
	use std::io::ErrorKind;
	#[cfg(unix)]
	if matches!(step, Step::Name) && error.raw_os_error() == Some(libc::EILSEQ) {
		return ProtectProblem::NameRefused;
	}
	match (error.kind(), step) {
		(ErrorKind::InvalidFilename, _) | (ErrorKind::InvalidInput, Step::Name) => {
			ProtectProblem::NameRefused
		}
		(ErrorKind::StorageFull | ErrorKind::QuotaExceeded, _) => ProtectProblem::NoSpace,
		(ErrorKind::InvalidData, _) => ProtectProblem::VerificationFailed,
		_ => ProtectProblem::WriteFailed,
	}
}

/// A name for a copy.
enum Place {
	Free(PathBuf),
	/// A file with the same bytes has it, so the copy is already there.
	Equal(PathBuf),
}

/// Adds a file and the folders above it to the index, as the watcher would.
///
/// The folders are written here and not reported as new, because the watcher answers to a new
/// folder with a scan of it.
async fn index_copy(library: &Library, target: &Target, copy: &Path) -> anyhow::Result<()> {
	let presence = Presence::check(library, target.location, &target.root).await?;
	let mut index = DatabaseAdapter::new(
		library.core_context().clone(),
		library.id(),
		target.location,
		&target.root,
		None,
	)
	.await?;
	let mut folders: Vec<&Path> = copy
		.ancestors()
		.skip(1)
		.take_while(|folder| *folder != target.root && folder.starts_with(&target.root))
		.collect();
	folders.reverse();
	for folder in folders {
		if index.find_by_path(folder).await?.is_some() {
			continue;
		}
		let metadata = build_dir_entry(folder, None).await?;
		anyhow::ensure!(
			metadata.kind == crate::ops::indexing::state::EntryKind::Directory,
			"{} is not a folder",
			folder.display()
		);
		let parent = folder.parent().unwrap_or(&target.root);
		let entry = index.create(&metadata, parent).await?;
		index.emit_change_event(&entry, ChangeType::Created).await?;
	}
	let config = ChangeConfig {
		rule_toggles: target.rules.clone(),
		location_root: &target.root,
		volume_backend: None,
		away: presence.away(),
	};
	let event = wing_fs_watcher::FsEvent::create(copy.to_path_buf());
	apply_batch(&mut index, vec![event], &config).await
}

/// Deletes an unfinished copy, then its name from the record.
///
/// While the disk is away the file looks deleted. Its name stays on record then, and the next run
/// to this disk deletes it.
async fn delete_partial(
	library: &Library,
	target: &Target,
	file: i64,
	partial: &Path,
) -> anyhow::Result<()> {
	// The name comes from a database. Nothing but an unfinished copy may be deleted.
	let is_partial = partial
		.file_name()
		.is_some_and(|name| name.to_string_lossy().starts_with(PARTIAL_PREFIX));
	if is_partial {
		match fs::remove_file(partial).await {
			Ok(()) => {}
			Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
				if target.recheck(library).await.is_err() {
					return Ok(());
				}
			}
			Err(error) => return Err(error.into()),
		}
	}
	store::forget_partial(store::db(library), file).await?;
	Ok(())
}

/// Deletes unfinished copies that earlier runs had to leave on this disk.
///
/// This run may have taken over a file that another one is copying right now. Its temporary file
/// is on record like a leftover, so the list is read when nobody copies.
async fn delete_leftovers(ctx: &JobContext<'_>, target: &Target) -> JobResult<()> {
	let library = ctx.library();
	hold::at("cleaning", &target.root).await;
	let _turn = turn(ctx).await?;
	for (file, partial) in store::leftovers(store::db(library)).await? {
		let partial = PathBuf::from(partial);
		if !partial.starts_with(&target.root) {
			continue;
		}
		if let Err(error) = delete_partial(library, target, file, &partial).await {
			note(
				library,
				"Could not delete an unfinished copy",
				&partial,
				&error,
			);
		}
	}
	Ok(())
}

/// Logs a problem that does not stop the run. The daemon log is a plain file, so it never names
/// the files of a protected library.
fn note(library: &Library, what: &str, path: &Path, error: &dyn std::fmt::Display) {
	if library.is_protected() {
		debug!(path = %path.display(), %error, "{what}");
	} else {
		warn!(path = %path.display(), %error, "{what}");
	}
}

/// Gives the copy the time of the file, so that both look the same in a folder. Best effort.
async fn keep_time(library: &Library, path: &Path, modified: Option<std::time::SystemTime>) {
	let (Some(modified), path) = (modified, path.to_path_buf()) else {
		return;
	};
	let shown = path.clone();
	let kept = tokio::task::spawn_blocking(move || {
		// Windows needs write access for this, and a read-only copy on Unix has none.
		let file = std::fs::OpenOptions::new()
			.write(true)
			.open(&path)
			.or_else(|_| std::fs::File::open(&path))?;
		file.set_modified(modified)
	})
	.await;
	if let Ok(Err(error)) = kept {
		note(library, "Could not keep the time of a copy", &shown, &error);
	}
}

/// Gives a new folder the permissions of another one. The owner can always write, or the copies
/// could not go into it.
async fn keep_permissions(folder: &Path, original: &Path) {
	#[cfg(unix)]
	{
		use std::os::unix::fs::PermissionsExt;
		if let Ok(metadata) = fs::metadata(original).await {
			let mode = (metadata.permissions().mode() & 0o777) | 0o700;
			let _ = fs::set_permissions(folder, std::fs::Permissions::from_mode(mode)).await;
		}
	}
	#[cfg(not(unix))]
	let _ = (folder, original);
}

/// Writes the names in a folder to the disk. Without it, a power cut can take a name away after
/// the file was reported as protected.
async fn sync_folder(folder: &Path) {
	#[cfg(unix)]
	if let Ok(folder) = fs::File::open(folder).await {
		let _ = folder.sync_all().await;
	}
	#[cfg(not(unix))]
	let _ = folder;
}

/// Progress of a run by bytes, across restarts.
struct RunProgress {
	files: u64,
	bytes: u64,
	done_files: u64,
	done_bytes: u64,
	failed: u64,
	speed: Arc<StdMutex<SpeedTracker>>,
}

impl RunProgress {
	fn new(counts: store::Counts) -> Self {
		let open = u64::from(counts.waiting);
		let files = u64::from(counts.files - counts.retried);
		Self {
			files,
			bytes: counts.bytes - counts.retried_bytes,
			done_files: files - open,
			done_bytes: counts.protected_bytes + counts.failed_bytes,
			failed: u64::from(counts.failed),
			speed: Arc::default(),
		}
	}

	fn start(&self, ctx: &JobContext<'_>, row: &protect_file::Model) {
		self.report(ctx, Some(row), 0);
	}

	fn finish(&mut self, row: &protect_file::Model, is_failure: bool) {
		self.done_files += 1;
		self.done_bytes += row.size as u64;
		self.failed += u64::from(is_failure);
	}

	fn report(&self, ctx: &JobContext<'_>, row: Option<&protect_file::Model>, copied: u64) {
		let done = (self.done_bytes + copied).min(self.bytes);
		let (rate, elapsed, left) = {
			let mut speed = self.speed.lock().unwrap_or_else(|error| error.into_inner());
			let rate = speed.update(self.done_bytes + copied);
			(
				rate,
				speed.elapsed(),
				speed.calculate_eta(self.bytes - done),
			)
		};
		let share = match (self.bytes, self.files) {
			(0, 0) => 1.0,
			(0, files) => self.done_files as f32 / files as f32,
			(bytes, _) => done as f32 / bytes as f32,
		};
		let mut progress = GenericProgress::new(
			share,
			"Copying",
			format!("{} of {} files", self.done_files, self.files),
		)
		.with_completion(self.done_files, self.files)
		.with_bytes(done, self.bytes)
		.with_performance(rate, left, Some(elapsed))
		.with_errors(self.failed, 0);
		// `with_completion` counts files. One large file would show 0 % until its end.
		progress.percentage = share;
		if let Some(row) = row {
			progress = progress.with_current_path(WingPath::local(&row.source));
		}
		ctx.progress(Progress::generic(progress));
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use std::io::{Error, ErrorKind};

	#[test]
	fn a_refused_name_is_not_a_general_write_error() {
		for (kind, name, data) in [
			(
				ErrorKind::InvalidInput,
				ProtectProblem::NameRefused,
				ProtectProblem::WriteFailed,
			),
			(
				ErrorKind::InvalidFilename,
				ProtectProblem::NameRefused,
				ProtectProblem::NameRefused,
			),
			(
				ErrorKind::StorageFull,
				ProtectProblem::NoSpace,
				ProtectProblem::NoSpace,
			),
			(
				ErrorKind::PermissionDenied,
				ProtectProblem::WriteFailed,
				ProtectProblem::WriteFailed,
			),
		] {
			assert_eq!(problem_of(&Error::from(kind), Step::Name), name, "{kind}");
			assert_eq!(problem_of(&Error::from(kind), Step::Data), data, "{kind}");
		}
		// What the system calls answer.
		#[cfg(unix)]
		for code in [libc::EINVAL, libc::ENAMETOOLONG, libc::EILSEQ] {
			assert_eq!(
				problem_of(&Error::from_raw_os_error(code), Step::Name),
				ProtectProblem::NameRefused,
				"{code}"
			);
		}
	}
}
