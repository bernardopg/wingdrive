//! # File Copy Job
//!
//! Implements file copy and move operations using the Strategy Pattern with real-time
//! progress tracking and transfer speed calculation. Supports resume on interruption.

use super::{
	database::CopyDatabaseQuery,
	input::CopyMethod,
	landing::{merged_note, renamed_note, Landing, Written},
	peer::{name_in, Begun, Ended, LeftOpen, Receiver, IN_HISTORY},
	routing::CopyStrategyRouter,
	strategy::{is_listed, CopyRequest},
};
use crate::{
	domain::addressing::{WingPath, WingPathBatch},
	infra::job::generic_progress::{GenericProgress, ToGenericProgress},
	infra::job::prelude::*,
	library::Library,
	ops::files::{
		journal::{self, Stash},
		plan::{self, PlanDecision},
	},
};
use serde::{Deserialize, Serialize};
use specta::Type;
use std::{
	collections::HashMap,
	path::{Path, PathBuf},
	sync::{Arc, Mutex},
	time::{Duration, Instant},
};
use tracing::debug;
use uuid::Uuid;

/// Tracks transfer speed with exponential moving average for stable ETA calculation.
#[derive(Debug)]
pub struct SpeedTracker {
	start_time: Instant,
	last_update: Instant,
	last_bytes: u64,
	current_rate: f32,
	avg_rate: f32,
	/// Exponential smoothing factor (0.3 balances responsiveness and stability)
	alpha: f32,
}

impl SpeedTracker {
	pub fn new() -> Self {
		let now = Instant::now();
		Self {
			start_time: now,
			last_update: now,
			last_bytes: 0,
			current_rate: 0.0,
			avg_rate: 0.0,
			alpha: 0.3,
		}
	}

	/// Update speed tracker with current bytes copied. Returns current rate in bytes/sec.
	pub fn update(&mut self, bytes_copied: u64) -> f32 {
		let now = Instant::now();
		let elapsed = now.duration_since(self.last_update).as_secs_f32();

		// Throttle updates to at least 50ms intervals
		if elapsed < 0.05 {
			return self.current_rate;
		}

		let delta_bytes = bytes_copied.saturating_sub(self.last_bytes);
		let rate = delta_bytes as f32 / elapsed;

		// Exponential moving average for smoother ETA
		self.avg_rate = if self.avg_rate == 0.0 {
			rate
		} else {
			self.alpha * rate + (1.0 - self.alpha) * self.avg_rate
		};

		self.current_rate = rate;
		self.last_update = now;
		self.last_bytes = bytes_copied;

		rate
	}

	/// Calculate estimated time remaining based on average rate.
	pub fn calculate_eta(&self, bytes_remaining: u64) -> Option<Duration> {
		// Require minimum rate to avoid division issues
		if self.avg_rate < 1.0 {
			return None;
		}
		Some(Duration::from_secs_f32(
			bytes_remaining as f32 / self.avg_rate,
		))
	}

	/// Get elapsed time since tracker was created.
	pub fn elapsed(&self) -> Duration {
		Instant::now().duration_since(self.start_time)
	}

	/// Get current instantaneous rate in bytes/sec.
	pub fn current_rate(&self) -> f32 {
		self.current_rate
	}

	/// Get smoothed average rate in bytes/sec (better for ETA calculation).
	pub fn avg_rate(&self) -> f32 {
		self.avg_rate
	}
}

impl Default for SpeedTracker {
	fn default() -> Self {
		Self::new()
	}
}

/// Move operation modes for UI context
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub enum MoveMode {
	/// Standard move operation
	Move,
	/// Rename a single file/directory
	Rename,
	/// Cut and paste operation (same as move but different UX context)
	Cut,
}

/// Options for file copy operations
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CopyOptions {
	pub overwrite: bool,
	pub verify_checksum: bool,
	pub preserve_timestamps: bool,
	pub delete_after_copy: bool,
	pub move_mode: Option<MoveMode>,
	pub copy_method: CopyMethod,
	pub conflict_resolution: Option<super::action::FileConflictResolution>,
}

impl Default for CopyOptions {
	fn default() -> Self {
		Self {
			overwrite: false,
			verify_checksum: false,
			preserve_timestamps: true,
			delete_after_copy: false,
			move_mode: None,
			copy_method: CopyMethod::Auto,
			conflict_resolution: None,
		}
	}
}

/// File copy job using the Strategy Pattern
#[derive(Debug, Serialize, Deserialize, Job)]
pub struct FileCopyJob {
	pub sources: WingPathBatch,
	pub destination: WingPath,
	#[serde(default)]
	pub options: CopyOptions,

	// Internal state for resumption
	#[serde(default)]
	pub completed_indices: Vec<usize>,
	#[serde(skip, default = "Instant::now")]
	started_at: Instant,

	/// Queryable metadata about this copy operation (collected during preparation)
	#[serde(default)]
	pub job_metadata: super::metadata::CopyJobMetadata,

	/// The items that arrived whole
	#[serde(default)]
	landed: Vec<Landed>,
	/// The items that were left out, and how many files each has
	#[serde(default)]
	skipped: Vec<(usize, usize)>,
	/// The folder that was on its way when the job stopped: its index and its place
	#[serde(default)]
	begun: Option<(usize, PathBuf)>,
	/// What a pause left to do for the case that the job does not go on
	#[serde(default)]
	unfinished: Option<Unfinished>,
}

/// What a cancel has to do for a job that is paused.
#[derive(Debug, Clone, Serialize, Deserialize)]
enum Unfinished {
	/// A folder stopped on its way to the place of an older item. That one is aside.
	Here { aside: Stash, written: Written },
	/// Another device follows the copy.
	There(LeftOpen),
}

/// An item that arrived whole, for a resumed job.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct Landed {
	index: usize,
	/// Where it is, which is another name than its own when two items had one
	path: PathBuf,
	files: usize,
	bytes: u64,
}

impl Job for FileCopyJob {
	const NAME: &'static str = "file_copy";
	const RESUMABLE: bool = true;
	const DESCRIPTION: Option<&'static str> = Some("Copy or move files to a destination");
}

impl crate::infra::job::traits::DynJob for FileCopyJob {
	fn job_name(&self) -> &'static str {
		Self::NAME
	}
}

#[async_trait::async_trait]
impl JobHandler for FileCopyJob {
	type Output = FileCopyOutput;

	async fn run(&mut self, ctx: JobContext<'_>) -> JobResult<Self::Output> {
		let mut receiver = None;
		let result = self.copy_items(&ctx, &mut receiver).await;
		// Asked after every end, so that a cancelled job is known to have cleaned up.
		let paused = ctx.interruption() == Some(Interruption::Pause)
			&& matches!(result, Err(JobError::Interrupted));
		match receiver {
			Some(receiver) if paused => {
				self.unfinished = receiver.left_open().map(Unfinished::There);
			}
			Some(receiver) => {
				self.unfinished
					.take_if(|left| matches!(left, Unfinished::There(_)));
				// A device that is gone must not hold up the end of the job.
				tokio::spawn(receiver.close());
			}
			None => {}
		}
		if !paused {
			self.clean_up(&ctx.library_arc(), ctx.id().0).await;
		}
		result
	}
}

impl FileCopyJob {
	/// Cleans up after a job that was cancelled while nothing of it ran. `state` is the job as
	/// the database has it.
	pub(crate) async fn cancel_paused(library: &Arc<Library>, id: JobId, state: &[u8]) {
		match rmp_serde::from_slice::<Self>(state) {
			Ok(mut job) => job.clean_up(library, id.0).await,
			Err(error) => tracing::warn!(job = %id, %error, "Could not read a cancelled copy"),
		}
	}

	/// Takes back the item that a pause left half way, when the job does not go on with it.
	///
	/// An item that is to replace nothing stays as far as it arrived, as after a cancel of a job
	/// that runs.
	async fn clean_up(&mut self, library: &Arc<Library>, id: Uuid) {
		match self.unfinished.take() {
			None => {}
			Some(Unfinished::There(copy)) => {
				let library = Arc::clone(library);
				// As above, this may take as long as the device needs.
				tokio::spawn(async move {
					if let Err(error) = copy.end(library, id).await {
						tracing::warn!(job = %id, %error, "Could not end a cancelled copy on another device");
					}
				});
			}
			Some(Unfinished::Here { aside, written }) => {
				let place = aside.original().to_path_buf();
				let back = aside.is_there().await && {
					written.remove().await;
					journal::put_back(library.jobs().database().conn(), aside).await
				};
				if !back {
					tracing::warn!(job = %id, path = %place.display(), "A cancelled copy could not put back what it was to replace. Look for it in the undo history");
				}
			}
		}
	}

	/// What an earlier run of this job set aside for the folder at `place`, and the landing that
	/// goes on there. `None` when it set nothing aside, or when something else is there now.
	async fn take_over(&mut self, place: &Path) -> Option<(Stash, Landing)> {
		let is_free_or_folder = tokio::fs::symlink_metadata(place).await.map_or_else(
			|e| e.kind() == std::io::ErrorKind::NotFound,
			|meta| meta.is_dir(),
		);
		let left = self.unfinished.take_if(|left| {
			is_free_or_folder
				&& matches!(left, Unfinished::Here { aside, .. } if aside.original() == place)
		})?;
		match left {
			Unfinished::Here { aside, written } => Some((aside, Landing::that_goes_on(written))),
			Unfinished::There(_) => None,
		}
	}
}

impl FileCopyJob {
	/// Does the work of the job. `receiver` becomes the device that the items go to, when it
	/// is another one.
	async fn copy_items(
		&mut self,
		ctx: &JobContext<'_>,
		receiver: &mut Option<Receiver>,
	) -> JobResult<FileCopyOutput> {
		let validate_layout = |sources: &WingPathBatch, destination: &WingPath| -> JobResult<()> {
			let errors = super::safety::recursive_copy_errors(sources, destination);
			if errors.is_empty() {
				Ok(())
			} else {
				Err(JobError::execution(errors.join("; ")))
			}
		};

		validate_layout(&self.sources, &self.destination)?;

		let destination =
			self.destination.resolve_in_job(&ctx).await.map_err(|e| {
				JobError::execution(format!("Failed to resolve destination path: {e}"))
			})?;
		let mut sources = Vec::with_capacity(self.sources.paths.len());
		for source in &self.sources.paths {
			sources.push(
				source.resolve_in_job(&ctx).await.map_err(|e| {
					JobError::execution(format!("Failed to resolve source path: {e}"))
				})?,
			);
		}

		let resolved_sources = WingPathBatch::new(sources);
		// Here as well as in the action: a resumed job, an extension or a service
		// starts the job without the action, and the policy can change in between.
		crate::library::sharing::check_copy(
			ctx.library().core_context(),
			ctx.library(),
			&resolved_sources.paths,
			&destination,
		)
		.await
		.map_err(|denied| JobError::execution(denied.to_string()))?;
		if resolved_sources
			.paths
			.iter()
			.any(|path| matches!(path, WingPath::Cloud { .. }))
			|| matches!(destination, WingPath::Cloud { .. })
		{
			// Cloud volumes move bytes through their backend, not the filesystem
			// strategies below.
			let is_move = self.options.delete_after_copy
				|| matches!(self.options.move_mode, Some(MoveMode::Rename));
			let conflict = self
				.options
				.conflict_resolution
				.or(if self.options.overwrite {
					Some(super::action::FileConflictResolution::Overwrite)
				} else {
					None
				});
			return super::cloud::run_cloud_batch(
				&ctx,
				&resolved_sources.paths,
				&destination,
				self.options.move_mode.as_ref(),
				is_move,
				conflict,
				self.started_at,
			)
			.await;
		}
		validate_layout(&resolved_sources, &destination)?;
		self.destination = destination;

		ctx.log(format!(
			"Starting copy operation on {} files",
			self.sources.paths.len()
		));

		// Phase 1: Initializing
		let progress = CopyProgress {
			phase: CopyPhase::Initializing,
			current_file: String::new(),
			current_source_path: None,
			files_copied: 0,
			total_files: 0,
			bytes_copied: 0,
			total_bytes: 0,
			current_operation: "Initializing copy operation".to_string(),
			estimated_remaining: None,
			preparation_complete: false,
			error_count: 0,
			transfer_rate: 0.0,
			elapsed: None,
			strategy_metadata: None,
		};
		ctx.progress(Progress::generic(progress.to_generic_progress()));

		// Group by device for efficient processing
		let by_device: HashMap<String, Vec<WingPath>> = self
			.sources
			.by_device()
			.into_iter()
			.map(|(device_slug, paths)| (device_slug, paths.into_iter().cloned().collect()))
			.collect();

		let mut copied_count = 0;
		let mut skipped_count = 0;
		let mut total_bytes = 0u64;
		let mut failed_copies = Vec::new();
		let is_move = self.options.delete_after_copy;
		let volume_manager = ctx.volume_manager();

		// Phase 2: Database Query - Try to get instant estimates
		let progress = CopyProgress {
			phase: CopyPhase::DatabaseQuery,
			current_file: String::new(),
			current_source_path: None,
			files_copied: 0,
			total_files: 0,
			bytes_copied: 0,
			total_bytes: 0,
			current_operation: "Querying database for file information...".to_string(),
			estimated_remaining: None,
			preparation_complete: false,
			error_count: 0,
			transfer_rate: 0.0,
			elapsed: None,
			strategy_metadata: None,
		};
		ctx.progress(Progress::generic(progress.to_generic_progress()));

		// Try to get estimates from database
		let db_estimates = {
			let db_query =
				CopyDatabaseQuery::new(ctx.library_db().clone(), ctx.library().this_device());
			match db_query.get_estimates_for_paths(&self.sources.paths).await {
				Ok(estimates) => {
					ctx.log(format!(
						"Database estimates: {} files, {} bytes ({:.0}% coverage)",
						estimates.file_count,
						estimates.total_size,
						estimates.confidence() * 100.0
					));
					Some(estimates)
				}
				Err(e) => {
					ctx.log(format!(
						"Database query failed, will calculate from filesystem: {}",
						e
					));
					None
				}
			}
		};

		// Use database estimates if available, otherwise use source path count for initial display
		let (estimated_files, estimated_bytes) = if let Some(ref estimates) = db_estimates {
			if estimates.is_complete() {
				// We have complete information from database
				(estimates.file_count as usize, estimates.total_size)
			} else {
				// Partial information - still useful for initial display
				(
					self.sources.paths.len().max(estimates.file_count as usize),
					estimates.total_size,
				)
			}
		} else {
			(self.sources.paths.len(), 0)
		};

		// Phase 3: Preparation - Calculate actual total size
		let progress = CopyProgress {
			phase: CopyPhase::Preparation,
			current_file: String::new(),
			current_source_path: None,
			files_copied: 0,
			total_files: estimated_files,
			bytes_copied: 0,
			total_bytes: estimated_bytes,
			current_operation: if db_estimates.is_some() {
				"Verifying file sizes...".to_string()
			} else {
				"Calculating total size...".to_string()
			},
			estimated_remaining: None,
			preparation_complete: false,
			error_count: 0,
			transfer_rate: 0.0,
			elapsed: None,
			strategy_metadata: None,
		};
		ctx.progress(Progress::generic(progress.to_generic_progress()));

		// Calculate actual file count and total size, and collect file metadata
		let expected = self.expect(&ctx).await;
		let actual_file_count = expected.iter().map(|item| item.files).sum();
		let estimated_total_bytes = expected.iter().filter_map(|item| item.bytes).sum();

		// Refuse before writing anything: a copy that runs the destination out of
		// space leaves truncated files behind, and filling a system volume can take
		// the machine down with it.
		if let Some(destination) = self.destination.as_local_path() {
			if let Err(error) =
				crate::infra::fs::free_space::ensure_space_for(destination, estimated_total_bytes)
			{
				return Err(JobError::execution(format!(
					"Cannot copy to {}: {error}",
					destination.display()
				)));
			}
		}

		// Collect file metadata for queryable list
		self.collect_file_metadata(&ctx).await?;

		// Persist job metadata to database for querying
		self.persist_job_state_to_db(&ctx).await?;

		ctx.log(format!(
			"Preparing to copy {} files ({}) from {} source paths",
			actual_file_count,
			format_bytes(estimated_total_bytes),
			self.sources.paths.len()
		));

		// Update progress with calculated size and file count
		let progress = CopyProgress {
			phase: CopyPhase::Preparation,
			current_file: String::new(),
			current_source_path: None,
			files_copied: 0,
			total_files: actual_file_count,
			bytes_copied: 0,
			total_bytes: estimated_total_bytes,
			current_operation: "Preparation complete".to_string(),
			estimated_remaining: None,
			preparation_complete: true,
			error_count: 0,
			transfer_rate: 0.0,
			elapsed: None,
			strategy_metadata: None,
		};
		ctx.progress(Progress::generic(progress.to_generic_progress()));

		let operation = match (&self.options.move_mode, is_move) {
			(Some(MoveMode::Rename), _) => "rename",
			(_, true) => "move",
			_ => "copy",
		};
		let journal = crate::ops::files::journal::Journal::open(&ctx, operation).await;

		// Create progress aggregator for tracking overall progress
		let mut progress_aggregator = ProgressAggregator::new(&ctx, &expected);

		// The selected items never replace each other either. One item alone cannot.
		let mut selection: Option<Landing> = None;
		let mut notes: Vec<String> = Vec::new();
		// Where the items of this copy are, whole or not.
		let mut own: Vec<PathBuf> = self.landed.iter().map(|item| item.path.clone()).collect();

		// Process each source using the appropriate strategy
		let sources = self.sources.paths.clone();
		// Older checkpoints have no directory marker.
		let directory = ctx.load_state::<(Vec<u8>, Vec<u8>)>().await.ok().flatten();
		for (index, source) in sources.iter().enumerate() {
			crate::infra::job::budget::pace(&ctx).await?;

			// One unresolvable source must not discard the items already copied,
			// so it is reported as a failure and the batch continues.
			let resolved_source = match source.resolve_in_job(&ctx).await {
				Ok(resolved) => resolved,
				Err(e) => {
					let error = format!("Failed to resolve source path: {}", e);
					failed_copies.push(CopyError {
						source: source.path().cloned().unwrap_or_default(),
						destination: self.destination.path().cloned().unwrap_or_default(),
						error: error.clone(),
					});
					ctx.add_non_critical_error(format!("{}: {}", source.display(), error));
					continue;
				}
			};

			// An item that was skipped before the job stopped still counts as skipped.
			if let Some((_, files)) = self.skipped.iter().find(|(skipped, _)| *skipped == index) {
				skipped_count += files;
				self.job_metadata
					.update_status(&resolved_source, super::metadata::CopyFileStatus::Skipped);
				continue;
			}

			// Skip files that have already been completed (resume logic)
			if self.completed_indices.contains(&index) {
				ctx.log(format!(
					"Skipping already completed file: {}",
					resolved_source.display()
				));

				// Checkpoints of 3.20 and older do not say what arrived.
				let (files, bytes) = self
					.landed
					.iter()
					.find(|landed| landed.index == index)
					.map_or(
						(expected[index].files, expected[index].bytes.unwrap_or(0)),
						|landed| (landed.files, landed.bytes),
					);
				progress_aggregator.skip_completed_file(bytes, files);
				total_bytes += bytes;
				copied_count += files;

				// Mark as completed in metadata (already done during previous run)
				self.job_metadata
					.update_status(&resolved_source, super::metadata::CopyFileStatus::Completed);
				continue;
			}

			// Determine the final destination path for this source. The rules live in
			// `files::plan`, which the read-only preflight shares.
			// A rename names its destination exactly. Treating an existing folder
			// there as a drop target moved the item inside it.
			// A new folder created by this job becomes an existing drop target
			// after restart. Reuse only a target derived from this job's own input.
			let begun = self
				.begun
				.take_if(|(begun, _)| *begun == index)
				.map(|(_, path)| path);
			let resumed = |target: &WingPath| match (
				directory.as_ref(),
				resolved_source.path(),
				target.path(),
			) {
				(_, _, Some(dst)) if begun.as_ref() == Some(dst) => true,
				(Some(saved), Some(src), Some(dst)) => {
					*saved == super::strategy::directory_marker(src, dst)
				}
				_ => false,
			};
			let final_destination = if let Some(path) = &begun {
				WingPath::physical(
					self.destination
						.device_slug()
						.unwrap_or_default()
						.to_string(),
					path,
				)
			} else if resumed(&self.destination)
				|| matches!(self.options.move_mode, Some(MoveMode::Rename))
			{
				self.destination.clone()
			} else {
				plan::final_destination(
					&resolved_source,
					&self.destination,
					self.sources.paths.len(),
				)
				.await
			};

			ctx.log(format!(
				"Final destination calculated: {} -> {}",
				resolved_source.display(),
				final_destination.display()
			));

			let files_in_source = expected[index].files;

			// Mark file as currently copying in metadata
			self.job_metadata
				.update_status(&resolved_source, super::metadata::CopyFileStatus::Copying);

			// Persist immediately so UI can show "copying" status in real-time
			self.persist_job_state_to_db(&ctx).await?;

			// Update aggregator with current file info
			let operation_description = CopyStrategyRouter::describe_strategy(
				&resolved_source,
				&final_destination,
				is_move,
				&self.options.copy_method,
				volume_manager.as_deref(),
			)
			.await;

			progress_aggregator.start_file(
				resolved_source.display(),
				resolved_source.clone(),
				operation_description,
				&expected[index],
			);
			progress_aggregator.set_error_count(failed_copies.len());

			// Update progress - show files already completed
			progress_aggregator.report_item();

			// 1. Select the strategy with metadata
			let (strategy, strategy_metadata) = CopyStrategyRouter::select_strategy_with_metadata(
				&resolved_source,
				&final_destination,
				is_move,
				&self.options.copy_method,
				volume_manager.as_deref(),
			)
			.await;

			// Store strategy metadata for progress updates
			progress_aggregator.set_strategy_metadata(strategy_metadata);

			debug!(
				"[JOB] About to execute strategy for {} -> {}",
				resolved_source.display(),
				final_destination.display()
			);

			// Handle conflict resolution before copying, with the same decision the
			// preflight plan reports (`files::plan::decide`). An item of this copy that is in
			// the way is no conflict: this one gets another name then.
			let place = final_destination.path().cloned().unwrap_or_default();
			let is_resumed = resumed(&final_destination);
			let decision = if final_destination.as_local_path().is_none() {
				self.decide_there(
					ctx,
					receiver,
					&final_destination,
					resolved_source.as_local_path().is_some_and(|p| p.is_dir()),
					is_resumed,
				)
				.await
			} else if is_resumed {
				Ok(PlanDecision::Overwrite)
			} else {
				self.decide_here(&mut selection, &place, &own, &mut notes)
					.await
			};
			let decision = match decision {
				Ok(decision) => decision,
				Err(e) => {
					failed_copies.push(CopyError {
						source: resolved_source.path().cloned().unwrap_or_default(),
						destination: place,
						error: e.to_string(),
					});
					self.job_metadata.set_error(&resolved_source, e.to_string());
					continue;
				}
			};
			let may_replace = matches!(decision, PlanDecision::Overwrite | PlanDecision::Ask);
			let final_destination = match decision {
				PlanDecision::Skip => {
					ctx.log(format!(
						"Skipping existing file: {}",
						final_destination.display()
					));
					self.job_metadata
						.update_status(&resolved_source, super::metadata::CopyFileStatus::Skipped);
					skipped_count += files_in_source;
					self.completed_indices.push(index);
					self.skipped.push((index, files_in_source));
					continue;
				}
				PlanDecision::Rename(unique_dest) => WingPath::Physical {
					device_slug: final_destination
						.device_slug()
						.unwrap_or_default()
						.to_string(),
					path: unique_dest,
				},
				PlanDecision::Abort => {
					// Stop at the first conflict but keep what was already
					// copied visible: the rest of the batch counts as skipped.
					failed_copies.push(CopyError {
						source: resolved_source.path().cloned().unwrap_or_default(),
						destination: final_destination.path().cloned().unwrap_or_default(),
						error: "Destination already exists; operation aborted".to_string(),
					});
					skipped_count += expected[index + 1..]
						.iter()
						.map(|item| item.files)
						.sum::<usize>();
					break;
				}
				// The action asks about conflicts before queueing the job, so one found
				// here appeared since then. Keep it unless overwriting was chosen; a
				// case-only rename on a case-insensitive volume finds the source itself.
				PlanDecision::Ask
					if !self.options.overwrite
						&& !same_entry(&resolved_source, &final_destination).await =>
				{
					let error = "Destination already exists".to_string();
					failed_copies.push(CopyError {
						source: resolved_source.path().cloned().unwrap_or_default(),
						destination: final_destination.path().cloned().unwrap_or_default(),
						error: error.clone(),
					});
					self.job_metadata.set_error(&resolved_source, error);
					continue;
				}
				PlanDecision::Write | PlanDecision::Overwrite | PlanDecision::Ask => {
					final_destination
				}
			};

			// A case-only rename on a case-insensitive volume finds itself there.
			let in_place = same_entry(&resolved_source, &final_destination).await;

			// Through a link or a bind mount, a folder has a second path. An item that goes
			// from one to the other is where it was, and there is nothing to move.
			if is_move
				&& in_place
				&& resolved_source.path() != final_destination.path()
				&& resolved_source.path().and_then(|path| path.file_name())
					== final_destination.path().and_then(|path| path.file_name())
				&& is_one_item(&resolved_source, &final_destination).await
			{
				let error = "It is already there, under another path".to_string();
				failed_copies.push(CopyError {
					source: resolved_source.path().cloned().unwrap_or_default(),
					destination: final_destination.path().cloned().unwrap_or_default(),
					error: error.clone(),
				});
				self.job_metadata.set_error(&resolved_source, error);
				continue;
			}

			// What this item replaces is moved aside, not destroyed, so undo
			// can bring it back. A folder written into a folder is a merge.
			let receipt = match final_destination.as_local_path() {
				// A receipt holds the checksum of one file. The files of a folder
				// of another device are checked as they arrive.
				Some(path)
					if self.options.verify_checksum
						&& !is_move
						&& !in_place
						&& !self.job_metadata.is_directory(&resolved_source) =>
				{
					super::verified::begin(
						&ctx,
						index,
						sources.len(),
						&resolved_source,
						path,
						may_replace,
					)
					.await?
				}
				_ => None,
			};
			let mut merged = false;
			let mut stash = None;
			let mut landing = Landing::default();
			if may_replace && !in_place {
				if let Some(dest_path) = final_destination.as_local_path() {
					if let Some(selection) = &mut selection {
						selection.take(dest_path).await?;
					}
					if let Some((aside, goes_on)) = self.take_over(dest_path).await {
						stash = Some(aside);
						landing = goes_on;
					} else if let Ok(existing) = tokio::fs::symlink_metadata(dest_path).await {
						if existing.is_dir() && is_folder(ctx.library(), &resolved_source).await {
							merged = true;
						} else {
							match journal.stash(dest_path).await {
								Ok(kept) => stash = Some(kept),
								Err(e) => {
									let error =
										format!("Could not set the existing file aside: {e}");
									if let Some(row) = &receipt {
										super::verified::settle(ctx.library(), row, false, false)
											.await?;
									}
									failed_copies.push(CopyError {
										source: resolved_source.path().cloned().unwrap_or_default(),
										destination: dest_path.to_path_buf(),
										error: error.clone(),
									});
									self.job_metadata.set_error(&resolved_source, error);
									continue;
								}
							}
						}
					}
				}
			}

			let leaves_device = is_move && resolved_source.is_cross_device(&final_destination);
			let before = match resolved_source.as_local_path() {
				Some(path) if leaves_device => super::peer::Snapshot::of(path).await.ok(),
				_ => None,
			};

			// A folder that stops half way goes on under the name it has now.
			let goes_to = final_destination.path().cloned().unwrap_or_default();
			if resolved_source.as_local_path().is_some_and(|p| p.is_dir()) {
				self.begun = Some((index, goes_to.clone()));
				self.persist_job_state_to_db(&ctx).await?;
			}
			// Only what replaces something may have to be taken back.
			let landing = tokio::sync::Mutex::new(match stash {
				Some(_) => landing.that_can_be_taken_back(),
				None => landing,
			});

			// 2. Execute the strategy with progress callback
			let result = {
				let progress = progress_aggregator.create_callback();
				let files_found = |files| progress_aggregator.files_found(files);
				let request = CopyRequest {
					verify_checksum: self.options.verify_checksum,
					progress: Some(&progress),
					files_found: Some(&files_found),
					landing: &landing,
					receiver: receiver
						.as_ref()
						.filter(|_| final_destination.as_local_path().is_none()),
				};
				strategy
					.execute(&ctx, &resolved_source, &final_destination, &request)
					.await
			};
			let landing = landing.into_inner();
			let mut said: Vec<String> = landing
				.renamed()
				.iter()
				.map(|(wanted, kept_as)| renamed_note(wanted, kept_as))
				.chain(
					landing
						.merged()
						.iter()
						.map(|(wanted, kept_as)| merged_note(wanted, kept_as)),
				)
				.collect();
			said.extend(receiver.iter().flat_map(Receiver::take_notes));
			for note in &said {
				ctx.add_non_critical_error(note.clone());
			}
			notes.extend(said);
			let crosses_devices = resolved_source.is_cross_device(&final_destination);

			match result {
				Ok(bytes) => {
					if let Some(row) = &receipt {
						if !super::verified::settle(ctx.library(), row, true, false).await? {
							return Err(JobError::execution(
								"Destination could not be verified. Review both copies.",
							));
						}
					}
					// Another device says which files arrived. Here all of them did, and a
					// rename reports the whole folder as one.
					let arrived = if crosses_devices {
						progress_aggregator.arrived()
					} else {
						files_in_source
					};
					progress_aggregator.complete_item(arrived, bytes);

					// Update totals
					copied_count += arrived;
					total_bytes += bytes;

					// Track successful completion for resume
					self.completed_indices.push(index);
					self.landed.push(Landed {
						index,
						path: goes_to.clone(),
						files: arrived,
						bytes,
					});
					self.begun = None;
					own.push(goes_to.clone());
					if let Some(there) = receiver.as_ref().filter(|_| crosses_devices) {
						let folder = resolved_source.as_local_path().is_some_and(|p| p.is_dir());
						if let Err(e) = there.arrived(&goes_to, folder).await {
							ctx.log(format!(
								"Could not end the copy of {}: {e}",
								goes_to.display()
							));
						}
					}

					// Mark as completed in metadata
					self.job_metadata.update_status(
						&resolved_source,
						super::metadata::CopyFileStatus::Completed,
					);

					// A copy is a new file with a new modification time unless the
					// source's is put back. A renamed source is gone and kept its own.
					if self.options.preserve_timestamps {
						if let (Some(source_path), Some(dest_path)) = (
							resolved_source.as_local_path(),
							final_destination.as_local_path(),
						) {
							if source_path != dest_path {
								let renamed = landing.renamed().iter().cloned().collect();
								copy_modification_times(source_path, dest_path, renamed).await;
							}
						}
					}

					// Journal last, so the seal describes the finished item.
					let journal_after = |source_gone: bool| {
						let (source, destination) = (
							resolved_source.as_local_path().map(|p| p.to_path_buf()),
							final_destination.as_local_path().map(|p| p.to_path_buf()),
						);
						let journal = &journal;
						async move {
							use crate::ops::files::journal::{seal_of, Effect};
							let (Some(source), Some(destination)) = (source, destination) else {
								return;
							};
							if source == destination {
								return;
							}
							if merged {
								journal.record(&Effect::Merged { path: destination }).await;
								return;
							}
							let seal = match seal_of(&destination).await {
								Ok(seal) => seal,
								Err(error) => {
									tracing::warn!(path = %destination.display(), %error, "Could not seal a finished item; it cannot be undone");
									return;
								}
							};
							let effect = if source_gone || in_place {
								Effect::Moved {
									from: source,
									to: destination,
									seal,
								}
							} else {
								Effect::Created {
									path: destination,
									seal,
								}
							};
							journal.record(&effect).await;
						}
					};

					// A move whose strategy copied rather than renamed still has its
					// source. Whether the rename happened is read from the filesystem,
					// not inferred from volume knowledge: a streaming move on one
					// volume, or a job without a volume manager, used to skip this
					// delete and leave the file in both places while reporting success.
					// Ported from upstream Spacedrive 15d7df180.
					if is_move && !resolved_source.is_cross_device(&final_destination) {
						if let (Some(source_path), Some(dest_path)) = (
							resolved_source.as_local_path(),
							final_destination.as_local_path(),
						) {
							let still_there =
								tokio::fs::symlink_metadata(source_path).await.is_ok();
							// After a rename that changes only the case, a volume that ignores
							// case still finds the item under its old name.
							if still_there
								&& source_path != dest_path
								&& !is_one_item(&resolved_source, &final_destination).await
							{
								if let Err(e) = self.delete_source_file(source_path).await {
									// A copy is there, but nothing moved.
									copied_count -= arrived;
									failed_copies.push(CopyError {
										source: resolved_source.path().cloned().unwrap_or_default(),
										destination: final_destination
											.path()
											.cloned()
											.unwrap_or_default(),
										error: format!(
											"Copy succeeded but failed to delete source: {}",
											e
										),
									});
									ctx.add_non_critical_error(format!(
										"Failed to delete source after move {}: {}",
										resolved_source.display(),
										e
									));
								}
							}
						}
					}

					// The receiver confirmed the hash of every file, so the source of a
					// move can go. Another device keeps its own.
					if leaves_device {
						let kept_apart = receiver.as_ref().is_some_and(|r| r.copy_id().is_some());
						let kept = match (resolved_source.as_local_path(), before) {
							(Some(path), Some(before)) => {
								match before.is_still(path, kept_apart).await {
									Ok(()) => self
										.delete_source_file(path)
										.await
										.err()
										.map(|e| e.to_string()),
									Err(why) => Some(why),
								}
							}
							(Some(_), None) => Some("it could not be read".to_string()),
							(None, _) => Some("delete it on that device".to_string()),
						};
						if let Some(why) = kept {
							copied_count -= arrived;
							let error = format!("The copy arrived, but the original stays: {why}");
							ctx.add_non_critical_error(format!(
								"{}: {error}",
								resolved_source.display()
							));
							failed_copies.push(CopyError {
								source: resolved_source.path().cloned().unwrap_or_default(),
								destination: final_destination.path().cloned().unwrap_or_default(),
								error,
							});
						}
					}

					let source_gone = match resolved_source.as_local_path() {
						Some(source_path) => {
							tokio::fs::symlink_metadata(source_path).await.is_err()
						}
						None => false,
					};
					journal_after(source_gone).await;
				}
				Err(e) => {
					let interrupted = super::strategy::is_interruption(&e);
					// A paused folder goes on from here, and keeps what arrived.
					let paused = interrupted && ctx.interruption() == Some(Interruption::Pause);
					let folder = progress_aggregator.found_folder()
						|| resolved_source.as_local_path().is_some_and(|p| p.is_dir());
					let mut arrived = progress_aggregator.arrived();
					let mut error = e.to_string();
					if folder && arrived > 0 {
						error = format!(
							"{arrived} of {} files arrived. {error}",
							progress_aggregator.files_in_item()
						);
					}

					// The replacement never arrived; put the previous item back.
					if let Some(aside) = stash.take() {
						let kept = landing.written().filter(|_| paused && folder);
						if let Some(written) = kept {
							self.unfinished = Some(Unfinished::Here { aside, written });
						} else {
							landing.take_back().await;
							arrived = 0;
							if !journal.unstash(aside).await && !interrupted {
								error.push_str(". What it was to replace is in the undo history");
							}
						}
					}
					if let Some(there) = receiver.as_ref().filter(|_| crosses_devices && !paused) {
						match there.failed().await {
							Ok(Ended::AsItWas) => arrived = 0,
							Ok(Ended::Partial) => {}
							Ok(Ended::InHistory) => {
								error.push_str(&format!(". {IN_HISTORY}"));
							}
							Err(e) => ctx.log(format!("Could not end the copy: {e}")),
						}
					}

					if let Some(row) = &receipt {
						super::verified::settle(ctx.library(), row, false, false).await?;
					}

					// A cancelled or paused job stops here. Counting the item as
					// failed let the job carry on and finish as completed.
					if interrupted {
						self.begun = folder.then(|| (index, goes_to));
						return Err(JobError::Interrupted);
					}
					self.begun = None;
					// What arrived of a move is still here as well, so nothing of it moved.
					let counted = if is_move { 0 } else { arrived };
					copied_count += counted;
					total_bytes += progress_aggregator.fail_item(arrived > 0);
					if folder && arrived > 0 {
						own.push(goes_to.clone());
					}

					failed_copies.push(CopyError {
						source: resolved_source.path().cloned().unwrap_or_default(),
						destination: final_destination.path().cloned().unwrap_or_default(),
						error: error.clone(),
					});
					ctx.add_non_critical_error(format!(
						"Failed to {} {}: {}",
						if is_move { "move" } else { "copy" },
						resolved_source.display(),
						error
					));

					// Mark as failed in metadata
					self.job_metadata.set_error(&resolved_source, error);
				}
			}

			let context = ctx.library().core_context();
			crate::ops::files::forget_listing_around(context, &final_destination);
			if is_move {
				crate::ops::files::forget_listing_around(context, &resolved_source);
			}

			// Persist after every file so UI can show real-time checkbox updates
			self.persist_job_state_to_db(&ctx).await?;

			// Checkpoint every 20 files to save job state to disk
			if copied_count % 20 == 0 {
				ctx.checkpoint().await?;
			}
		}

		// Clients read the terminal job status. A job that did nothing but fail
		// has to end as failed, with the reason. An empty folder counts no files.
		if self.completed_indices.is_empty() && skipped_count == 0 {
			if let Some(reason) = first_failure(&failed_copies) {
				self.persist_job_state_to_db(&ctx).await?;
				return Err(JobError::execution(reason));
			}
		}

		// Phase 4: Complete
		let mut summary = match first_failure(&failed_copies) {
			Some(reason) => format!(
				"{copied_count} copied, {} failed. {reason}",
				failed_copies.len()
			),
			None => format!("Copy complete: {copied_count} files"),
		};
		if let Some(note) = notes.first() {
			summary.push_str(". ");
			summary.push_str(note);
			if notes.len() > 1 {
				summary.push_str(&format!(" (and {} more)", notes.len() - 1));
			}
		}
		progress_aggregator.report_end(summary, copied_count, total_bytes, failed_copies.len());

		// Persist final job state with all file statuses
		self.persist_job_state_to_db(&ctx).await?;

		ctx.log(format!(
			"Copy operation completed: {} copied, {} failed, {} skipped",
			copied_count,
			failed_copies.len(),
			skipped_count
		));

		Ok(FileCopyOutput {
			copied_count,
			failed_count: failed_copies.len(),
			skipped_count,
			total_bytes,
			duration: self.started_at.elapsed(),
			failed_copies,
			is_move_operation: self.options.delete_after_copy,
		})
	}
}

/// Copy operation phases
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Type)]
pub enum CopyPhase {
	Initializing,
	DatabaseQuery,
	Preparation,
	Copying,
	Complete,
}

impl CopyPhase {
	fn as_str(&self) -> &'static str {
		match self {
			CopyPhase::Initializing => "Initializing",
			CopyPhase::DatabaseQuery => "Database Query",
			CopyPhase::Preparation => "Preparation",
			CopyPhase::Copying => "Copying",
			CopyPhase::Complete => "Complete",
		}
	}
}

/// Copy progress information with real-time transfer metrics.
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct CopyProgress {
	pub phase: CopyPhase,
	pub current_file: String,
	/// Current source path being processed (for GenericProgress.current_path)
	#[serde(default)]
	pub current_source_path: Option<WingPath>,
	pub files_copied: usize,
	pub total_files: usize,
	pub bytes_copied: u64,
	pub total_bytes: u64,
	pub current_operation: String,
	pub estimated_remaining: Option<Duration>,
	pub preparation_complete: bool,
	pub error_count: usize,
	/// Current transfer rate in bytes per second
	#[serde(default)]
	pub transfer_rate: f32,
	/// Time elapsed since copy started
	#[serde(default)]
	pub elapsed: Option<Duration>,
	/// Strategy metadata for UI display
	#[serde(default)]
	pub strategy_metadata: Option<super::routing::CopyStrategyMetadata>,
}

impl JobProgress for CopyProgress {}

/// What a selected item holds, as far as it is known before the copy.
#[derive(Debug, Clone, Copy, Default)]
struct Expected {
	files: usize,
	/// `None` for an item on another device that is not indexed
	bytes: Option<u64>,
}

/// Files and bytes that are done, and all that there are.
///
/// The totals grow when more turns out to be there: the content of a folder on another device
/// is known only when its list arrives. What is done never passes them.
#[derive(Debug, Default)]
struct Tally {
	files: usize,
	total_files: usize,
	bytes: u64,
	total_bytes: u64,
	/// Items whose size is still unknown. The bytes have no total until there is none.
	unsized_items: usize,
	/// The item that is on its way
	item: Expected,
	/// Whether it is a folder whose content is known by now
	is_folder: bool,
	files_before_item: usize,
	bytes_before_item: u64,
}

impl Tally {
	fn new(items: &[Expected]) -> Self {
		Self {
			total_files: items.iter().map(|item| item.files).sum(),
			total_bytes: items.iter().filter_map(|item| item.bytes).sum(),
			unsized_items: items.iter().filter(|item| item.bytes.is_none()).count(),
			..Default::default()
		}
	}

	fn start_item(&mut self, item: Expected) {
		self.item = item;
		self.is_folder = false;
		self.files_before_item = self.files;
		self.bytes_before_item = self.bytes;
	}

	/// The folder that is on its way holds this many files.
	fn files_found(&mut self, files: usize) {
		self.is_folder = true;
		self.set_item(Expected { files, ..self.item });
	}

	/// Corrects the totals by what is now known about the item.
	fn set_item(&mut self, item: Expected) {
		self.total_files = (self.total_files + item.files).saturating_sub(self.item.files);
		let bytes = self.item.bytes.unwrap_or(0);
		self.total_bytes = (self.total_bytes + item.bytes.unwrap_or(0)).saturating_sub(bytes);
		if self.item.bytes.is_none() && item.bytes.is_some() {
			self.unsized_items = self.unsized_items.saturating_sub(1);
		}
		self.item = item;
	}

	/// `done` bytes of a file with `size` bytes are there. Returns the bytes of the copy.
	fn file_progress(&mut self, done: u64, size: u64) -> u64 {
		if self.item.bytes.is_none() && !self.is_folder {
			self.set_item(Expected {
				bytes: Some(size),
				..self.item
			});
		}
		self.bytes + done
	}

	fn file_done(&mut self, size: u64) {
		self.file_progress(size, size);
		self.bytes += size;
		self.files += 1;
	}

	/// The item is there, with these files and bytes.
	fn item_done(&mut self, files: usize, bytes: u64) {
		self.set_item(Expected {
			files,
			bytes: Some(bytes),
		});
		self.files = self.files_before_item + files;
		self.bytes = self.bytes_before_item + bytes;
	}

	/// The item failed. What arrived of it still counts when it is `kept`.
	fn item_failed(&mut self, kept: bool) {
		if !kept {
			self.files = self.files_before_item;
			self.bytes = self.bytes_before_item;
		}
	}

	/// All files, which are at least those that are done: a folder can grow during its copy.
	fn all_files(&self) -> usize {
		self.total_files.max(self.files)
	}

	/// All bytes, of which `done` are there. Zero stands for a size that is not known.
	fn all_bytes(&self, done: u64) -> u64 {
		if self.unsized_items == 0 {
			self.total_bytes.max(done)
		} else {
			0
		}
	}
}

/// Progress aggregator that tracks overall copy job progress with real-time speed calculation.
struct ProgressAggregator<'a> {
	ctx: &'a JobContext<'a>,
	tally: Arc<Mutex<Tally>>,
	current_file_path: String,
	current_source_path: Arc<Mutex<Option<WingPath>>>,
	current_operation: String,
	error_count: usize,
	speed_tracker: Arc<Mutex<SpeedTracker>>,
	strategy_metadata: Arc<Mutex<Option<super::routing::CopyStrategyMetadata>>>,
}

impl<'a> ProgressAggregator<'a> {
	fn new(ctx: &'a JobContext<'a>, items: &[Expected]) -> Self {
		Self {
			ctx,
			tally: Arc::new(Mutex::new(Tally::new(items))),
			current_file_path: String::new(),
			current_source_path: Arc::new(Mutex::new(None)),
			current_operation: String::new(),
			error_count: 0,
			speed_tracker: Arc::new(Mutex::new(SpeedTracker::new())),
			strategy_metadata: Arc::new(Mutex::new(None)),
		}
	}

	/// Start processing a new file with strategy metadata
	fn start_file(
		&mut self,
		file_path: String,
		source_path: WingPath,
		current_operation: String,
		item: &Expected,
	) {
		self.current_file_path = file_path;
		*self.current_source_path.lock().unwrap() = Some(source_path);
		self.current_operation = current_operation;
		self.tally.lock().unwrap().start_item(*item);
	}

	/// Set the current strategy metadata
	fn set_strategy_metadata(&mut self, metadata: super::routing::CopyStrategyMetadata) {
		*self.strategy_metadata.lock().unwrap() = Some(metadata);
	}

	/// The content of the current folder is known now.
	fn files_found(&self, files: usize) {
		self.tally.lock().unwrap().files_found(files);
	}

	/// Whether the current item turned out to be a folder.
	fn found_folder(&self) -> bool {
		self.tally.lock().unwrap().is_folder
	}

	fn files_in_item(&self) -> usize {
		self.tally.lock().unwrap().item.files
	}

	/// How many files of the current item arrived so far.
	fn arrived(&self) -> usize {
		let tally = self.tally.lock().unwrap();
		tally.files - tally.files_before_item
	}

	fn complete_item(&self, files: usize, bytes: u64) {
		self.tally.lock().unwrap().item_done(files, bytes);
	}

	/// Ends a failed item, and returns the bytes of it that stay.
	fn fail_item(&self, kept: bool) -> u64 {
		let mut tally = self.tally.lock().unwrap();
		tally.item_failed(kept);
		tally.bytes - tally.bytes_before_item
	}

	/// Account for files that were already completed (for resume)
	fn skip_completed_file(&mut self, bytes: u64, files: usize) {
		let mut tally = self.tally.lock().unwrap();
		tally.files += files;
		tally.bytes += bytes;
	}

	/// Says which item is on its way now.
	fn report_item(&self) {
		let (rate, elapsed) = {
			let tracker = self.speed_tracker.lock().unwrap();
			(tracker.current_rate(), tracker.elapsed())
		};
		let tally = self.tally.lock().unwrap();
		let progress = CopyProgress {
			phase: CopyPhase::Copying,
			current_file: self.current_file_path.clone(),
			current_source_path: self.current_source_path.lock().unwrap().clone(),
			files_copied: tally.files,
			total_files: tally.all_files(),
			bytes_copied: tally.bytes,
			total_bytes: tally.all_bytes(tally.bytes),
			current_operation: self.current_operation.clone(),
			estimated_remaining: None,
			preparation_complete: true,
			error_count: self.error_count,
			transfer_rate: rate,
			elapsed: Some(elapsed),
			strategy_metadata: self.strategy_metadata.lock().unwrap().clone(),
		};
		self.ctx
			.progress(Progress::generic(progress.to_generic_progress()));
	}

	/// The last report, with the numbers of the result.
	fn report_end(&self, summary: String, files: usize, bytes: u64, errors: usize) {
		let tally = self.tally.lock().unwrap();
		let progress = CopyProgress {
			phase: CopyPhase::Complete,
			current_file: String::new(),
			current_source_path: None,
			files_copied: files,
			total_files: tally.total_files.max(files),
			bytes_copied: bytes,
			total_bytes: tally.all_bytes(bytes),
			current_operation: summary,
			estimated_remaining: Some(Duration::ZERO),
			preparation_complete: true,
			error_count: errors,
			transfer_rate: 0.0,
			elapsed: Some(self.speed_tracker.lock().unwrap().elapsed()),
			strategy_metadata: self.strategy_metadata.lock().unwrap().clone(),
		};
		self.ctx
			.progress(Progress::generic(progress.to_generic_progress()));
	}

	/// Create a progress callback for strategy implementations with speed tracking.
	fn create_callback(&self) -> Box<dyn Fn(u64, u64) + Send + Sync + 'a> {
		let ctx = self.ctx;
		let tally = self.tally.clone();
		let current_file = self.current_file_path.clone();
		let current_source_path = self.current_source_path.clone();
		let current_operation = self.current_operation.clone();
		let error_count = self.error_count;
		let speed_tracker = self.speed_tracker.clone();
		let strategy_metadata = self.strategy_metadata.clone();
		// Index of the last 100 MiB mark logged, so a copy logs once per mark.
		let logged_mark = std::sync::atomic::AtomicU64::new(0);

		Box::new(move |bytes_value: u64, signal_value: u64| {
			// Signal: u64::MAX means a file has finished, bytes_value is its size
			let (files, total_files, total_bytes_copied, total_bytes) = {
				let mut tally = tally.lock().unwrap();
				let bytes = if signal_value == u64::MAX {
					tally.file_done(bytes_value);
					tally.bytes
				} else {
					tally.file_progress(bytes_value, signal_value)
				};
				(
					tally.files,
					tally.all_files(),
					bytes,
					tally.all_bytes(bytes),
				)
			};

			// Update speed tracker and get current rate
			let mut tracker = speed_tracker.lock().unwrap();
			let rate = tracker.update(total_bytes_copied);
			let estimated_remaining = (total_bytes > 0)
				.then(|| tracker.calculate_eta(total_bytes.saturating_sub(total_bytes_copied)))
				.flatten();
			let elapsed = tracker.elapsed();
			drop(tracker);

			let current_strategy_metadata = strategy_metadata.lock().unwrap().clone();
			let current_src_path = current_source_path.lock().unwrap().clone();

			let copy_progress = CopyProgress {
				phase: CopyPhase::Copying,
				current_file: current_file.clone(),
				current_source_path: current_src_path,
				files_copied: files,
				total_files,
				bytes_copied: total_bytes_copied,
				total_bytes,
				current_operation: current_operation.clone(),
				estimated_remaining,
				preparation_complete: true,
				error_count,
				transfer_rate: rate,
				elapsed: Some(elapsed),
				strategy_metadata: current_strategy_metadata,
			};

			// Log progress details every 100MB or on file completion
			if signal_value == u64::MAX {
				ctx.log(format!(
					"File completed. Total files: {files}/{total_files}, Total bytes: {total_bytes_copied}"
				));
			} else if total_bytes_copied / (100 * 1024 * 1024)
				> logged_mark.load(std::sync::atomic::Ordering::Relaxed)
			{
				logged_mark.store(
					total_bytes_copied / (100 * 1024 * 1024),
					std::sync::atomic::Ordering::Relaxed,
				);
				ctx.log(format!(
					"Progress: {} / {} bytes, {}/s, ETA: {}",
					total_bytes_copied,
					total_bytes,
					format_bytes(rate as u64),
					estimated_remaining
						.map(|d| format!("{:.0}s", d.as_secs_f32()))
						.unwrap_or_else(|| "calculating...".to_string())
				));
			}

			ctx.progress(Progress::generic(copy_progress.to_generic_progress()));
		})
	}

	fn set_error_count(&mut self, count: usize) {
		self.error_count = count;
	}
}

impl ToGenericProgress for CopyProgress {
	fn to_generic_progress(&self) -> GenericProgress {
		// Calculate percentage based on bytes if available, otherwise use file count
		let percentage = if self.phase == CopyPhase::Complete && self.error_count == 0 {
			1.0
		} else if self.total_bytes > 0 {
			(self.bytes_copied as f32 / self.total_bytes as f32).clamp(0.0, 1.0)
		} else if self.total_files > 0 {
			(self.files_copied as f32 / self.total_files as f32).clamp(0.0, 1.0)
		} else {
			0.0
		};

		// Create appropriate message based on phase
		let message = match self.phase {
			CopyPhase::Initializing => "Initializing copy operation...".to_string(),
			CopyPhase::DatabaseQuery => "Querying database for file information...".to_string(),
			CopyPhase::Preparation => {
				if self.total_files > 0 {
					format!("Preparing to copy {} files...", self.total_files)
				} else {
					"Preparing copy operation...".to_string()
				}
			}
			CopyPhase::Copying => {
				if !self.current_file.is_empty() {
					format!("Copying: {}", self.current_file)
				} else {
					self.current_operation.clone()
				}
			}
			CopyPhase::Complete => self.current_operation.clone(),
		};

		// Build generic progress
		let mut progress = GenericProgress::new(percentage, self.phase.as_str(), message);

		// Not `with_completion`, which would calculate the percentage again.
		progress.completion.completed = self.files_copied as u64;
		progress.completion.total = self.total_files as u64;

		progress = progress.with_bytes(self.bytes_copied, self.total_bytes);
		if self.total_bytes == 0 && self.bytes_copied > 0 {
			// The size of a folder on another device is not known before all of it is here.
			progress.completion.total_bytes = None;
		}

		// Add performance metrics with real transfer rate
		if self.phase == CopyPhase::Copying && self.bytes_copied > 0 {
			progress = progress.with_performance(
				self.transfer_rate,
				self.estimated_remaining,
				self.elapsed,
			);
		}

		// Add error count if any
		if self.error_count > 0 {
			progress = progress.with_errors(self.error_count as u64, 0);
		}

		// Add current path if available
		if let Some(ref path) = self.current_source_path {
			progress = progress.with_current_path(path.clone());
		}

		// Add strategy metadata for UI display
		if let Some(ref strategy_metadata) = self.strategy_metadata {
			progress = progress.with_metadata(serde_json::json!({
				"strategy": strategy_metadata
			}));
		}

		progress
	}
}

/// Error information for failed copies
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CopyError {
	pub source: PathBuf,
	pub destination: PathBuf,
	pub error: String,
}

impl FileCopyJob {
	/// Create a new file copy job with sources and destination
	pub fn new(sources: WingPathBatch, destination: WingPath) -> Self {
		Self {
			sources,
			destination,
			options: Default::default(),
			completed_indices: Vec::new(),
			started_at: Instant::now(),
			job_metadata: super::metadata::CopyJobMetadata::default(),
			landed: Vec::new(),
			skipped: Vec::new(),
			begun: None,
			unfinished: None,
		}
	}

	/// Create an empty job (used by derive macro)
	pub fn empty() -> Self {
		Self {
			sources: WingPathBatch::new(Vec::new()),
			destination: WingPath::local(PathBuf::new()),
			options: Default::default(),
			completed_indices: Vec::new(),
			started_at: Instant::now(),
			job_metadata: super::metadata::CopyJobMetadata::default(),
			landed: Vec::new(),
			skipped: Vec::new(),
			begun: None,
			unfinished: None,
		}
	}

	/// Create from individual paths
	pub fn from_paths(sources: Vec<WingPath>, destination: WingPath) -> Self {
		Self::new(WingPathBatch::new(sources), destination)
	}

	/// Set copy options
	pub fn with_options(mut self, options: CopyOptions) -> Self {
		self.options = options;
		self
	}

	/// Create a move job using the copy job with delete_after_copy
	pub fn new_move(sources: WingPathBatch, destination: WingPath, move_mode: MoveMode) -> Self {
		let mut options = CopyOptions::default();
		options.delete_after_copy = true;
		options.move_mode = Some(move_mode);
		Self {
			sources,
			destination,
			options,
			completed_indices: Vec::new(),
			started_at: Instant::now(),
			job_metadata: super::metadata::CopyJobMetadata::new(true),
			landed: Vec::new(),
			skipped: Vec::new(),
			begun: None,
			unfinished: None,
		}
	}

	/// Create a rename operation
	pub fn new_rename(source: WingPath, new_name: String) -> Self {
		let destination = match &source {
			WingPath::Physical { device_slug, path } => WingPath::Physical {
				device_slug: device_slug.clone(),
				path: path.with_file_name(&new_name),
			},
			WingPath::Cloud {
				service,
				identifier,
				path,
			} => WingPath::Cloud {
				service: *service,
				identifier: identifier.clone(),
				path: match path.trim_end_matches('/').rsplit_once('/') {
					Some((parent, _)) => format!("{parent}/{new_name}"),
					None => new_name.clone(),
				},
			},
			WingPath::Content { .. } => panic!("Cannot rename a content-addressed path"),
			WingPath::Sidecar { .. } => panic!("Cannot rename a sidecar path"),
		};

		Self::new_move(
			WingPathBatch::new(vec![source]),
			destination,
			MoveMode::Rename,
		)
	}

	/// What each selected item holds. An item that an earlier run finished counts as it did
	/// then, as its source may be gone.
	async fn expect(&self, ctx: &JobContext<'_>) -> Vec<Expected> {
		let mut items = Vec::with_capacity(self.sources.paths.len());
		for (index, source) in self.sources.paths.iter().enumerate() {
			if let Some(landed) = self.landed.iter().find(|landed| landed.index == index) {
				items.push(Expected {
					files: landed.files,
					bytes: Some(landed.bytes),
				});
				continue;
			}
			items.push(match source.as_local_path() {
				Some(path) => {
					let (files, bytes) = tree_totals(path).await.unwrap_or_default();
					Expected {
						files,
						bytes: Some(bytes),
					}
				}
				// One item until its device tells what is in it.
				None => Expected {
					files: 1,
					bytes: self.size_from_index(ctx, source).await,
				},
			});
		}
		items
	}

	/// The size of an item on another device, when it is indexed here.
	async fn size_from_index(&self, ctx: &JobContext<'_>, source: &WingPath) -> Option<u64> {
		use crate::ops::indexing::PathResolver;

		match PathResolver::resolve_to_entry(ctx.library_db(), ctx.library().this_device(), source)
			.await
		{
			Ok(Some(entry)) => {
				let size = match entry.kind {
					0 => entry.size as u64,           // File
					1 => entry.aggregate_size as u64, // Directory
					_ => 0,
				};
				ctx.log(format!(
					"Remote source '{}': found in database ({} bytes)",
					source.display(),
					size
				));
				Some(size)
			}
			Ok(None) => {
				ctx.log(format!(
					"Remote source '{}': not indexed, size unknown",
					source.display()
				));
				None
			}
			Err(e) => {
				ctx.log(format!(
					"Remote source '{}': database error: {}",
					source.display(),
					e
				));
				None
			}
		}
	}

	/// Whether an item that is at the destination from before this copy may go.
	fn may_replace_old_items(&self) -> bool {
		self.options.overwrite
			|| self.options.conflict_resolution
				== Some(super::action::FileConflictResolution::Overwrite)
	}

	/// Decides on an item for this device. One that has the place of an earlier item of this
	/// copy gets another name, whatever the policy is.
	async fn decide_here(
		&self,
		selection: &mut Option<Landing>,
		place: &std::path::Path,
		own: &[PathBuf],
		notes: &mut Vec<String>,
	) -> std::io::Result<PlanDecision> {
		// One item alone has nothing in its way that came with it.
		if self.sources.paths.len() > 1 {
			if let Some(folder) = place.parent() {
				if selection.is_none() {
					let mut landing = Landing::default();
					landing.open_selection(folder, own).await?;
					*selection = Some(landing);
				}
				let landing = selection.get_or_insert_default();
				if landing.is_own(place, own).await? {
					let free = landing.free_name(place).await?;
					notes.push(renamed_note(place, &free));
					return Ok(PlanDecision::Rename(free));
				}
			}
		}
		plan::decide(
			&WingPath::local(place.to_path_buf()),
			self.options.conflict_resolution,
		)
		.await
	}

	/// Decides on an item for a paired device, which says where it goes.
	async fn decide_there(
		&self,
		ctx: &JobContext<'_>,
		receiver: &mut Option<Receiver>,
		target: &WingPath,
		folder: bool,
		resumed: bool,
	) -> std::io::Result<PlanDecision> {
		let Some((slug, path)) = target.as_physical() else {
			return Ok(PlanDecision::Write);
		};
		let no_answer = |e: anyhow::Error| std::io::Error::other(format!("{e:#}"));
		if receiver.is_none() {
			// Not the parent of the item: this device may not know how the other one writes paths.
			let folder = self
				.destination
				.path()
				.map_or(path.as_path(), PathBuf::as_path);
			let landed = self
				.landed
				.iter()
				.map(|item| name_in(folder, &item.path))
				.collect();
			let opened = Receiver::open(ctx.library.clone(), slug, ctx.id().0, folder, landed)
				.await
				.map_err(no_answer)?;
			*receiver = Some(opened);
		}
		let Some(there) = receiver else {
			return Ok(PlanDecision::Write);
		};
		let replace = resumed || self.may_replace_old_items();
		let begun = there
			.begin(path, folder, replace)
			.await
			.map_err(no_answer)?;
		let place = match begun {
			Begun::Ready(place) => place,
			Begun::Taken => match self.options.conflict_resolution {
				Some(super::action::FileConflictResolution::AutoModifyName) => {
					let free = plan::free_name_on_device(ctx.library(), slug, path).await?;
					match there.begin(&free, folder, false).await.map_err(no_answer)? {
						Begun::Ready(place) => place,
						Begun::Taken => return Ok(PlanDecision::Ask),
					}
				}
				policy => return Ok(plan::for_policy(policy)),
			},
		};
		Ok(if place == *path {
			PlanDecision::Write
		} else {
			PlanDecision::Rename(place)
		})
	}

	/// Persist the job state to the database so metadata can be queried
	async fn persist_job_state_to_db(&self, ctx: &JobContext<'_>) -> JobResult<()> {
		use sea_orm::{ActiveModelTrait, ActiveValue::Set};

		// Serialize current job state
		let job_state = rmp_serde::to_vec(self).map_err(|e| {
			JobError::serialization(format!("Failed to serialize job state: {}", e))
		})?;

		// Update the jobs.state field in the database
		let job_db = ctx.library.jobs().database();
		let mut job_model = crate::infra::job::database::jobs::ActiveModel {
			id: Set(ctx.id.to_string()),
			state: Set(job_state.clone()),
			..Default::default()
		};

		job_model
			.update(job_db.conn())
			.await
			.map_err(|e| JobError::execution(format!("Failed to persist job state: {}", e)))?;

		ctx.log(format!(
			"Persisted job metadata to database ({} files in queue)",
			self.job_metadata.files.len()
		));

		Ok(())
	}

	/// Collect file metadata for the queryable file list.
	/// Directories are represented as a single entry (not flattened).
	async fn collect_file_metadata(&mut self, ctx: &JobContext<'_>) -> JobResult<()> {
		use super::metadata::{CopyFileEntry, CopyFileStatus};
		use crate::ops::indexing::PathResolver;

		self.job_metadata = super::metadata::CopyJobMetadata::new(self.options.delete_after_copy);

		for source in &self.sources.paths {
			let resolved_source = source.resolve_in_job(ctx).await.map_err(|e| {
				JobError::execution(format!("Failed to resolve source path: {}", e))
			})?;

			let (size_bytes, is_directory, entry_id) =
				if let Some(local_path) = resolved_source.as_local_path() {
					// Local path - get from filesystem
					let metadata = selection_metadata(local_path).await.map_err(|e| {
						JobError::execution(format!("Failed to read metadata: {}", e))
					})?;

					let size = if metadata.is_dir() {
						self.get_path_size(local_path).await.unwrap_or(0)
					} else {
						metadata.len()
					};

					// Try to find entry UUID for local paths too
					let entry_id = PathResolver::resolve_to_entry(
						ctx.library_db(),
						ctx.library().this_device(),
						&resolved_source,
					)
					.await
					.ok()
					.flatten()
					.and_then(|e| e.uuid);

					(size, metadata.is_dir(), entry_id)
				} else {
					// Remote path - query database for synced metadata
					match PathResolver::resolve_to_entry(
						ctx.library_db(),
						ctx.library().this_device(),
						&resolved_source,
					)
					.await
					{
						Ok(Some(entry)) => {
							let size = match entry.kind {
								0 => entry.size as u64,
								1 => entry.aggregate_size as u64,
								_ => 0,
							};
							let is_dir = entry.kind == 1;
							(size, is_dir, entry.uuid)
						}
						Ok(None) | Err(_) => {
							// Entry not found - skip this file
							ctx.log(format!(
								"Warning: Could not find metadata for remote source: {}",
								resolved_source.display()
							));
							continue;
						}
					}
				};

			// Calculate destination path
			let dest_path = if let Some(dest_local) = self.destination.as_local_path() {
				if dest_local.is_dir() || self.sources.paths.len() > 1 {
					self.destination
						.join(resolved_source.file_name().unwrap_or_default().as_ref())
				} else {
					self.destination.clone()
				}
			} else {
				self.destination
					.join(resolved_source.file_name().unwrap_or_default().as_ref())
			};

			let entry = CopyFileEntry {
				source_path: resolved_source.clone(),
				dest_path,
				size_bytes,
				is_directory,
				status: CopyFileStatus::Pending,
				error: None,
				entry_id,
			};

			self.job_metadata.add_file(entry);
		}

		ctx.log(format!(
			"Collected metadata for {} source items ({} total bytes)",
			self.job_metadata.files.len(),
			self.job_metadata.total_bytes
		));

		Ok(())
	}

	/// List all files in a directory (recursive)
	async fn list_files_in_directory(&self, path: &std::path::Path) -> JobResult<Vec<PathBuf>> {
		let mut files = Vec::new();
		let mut stack = vec![path.to_path_buf()];

		while let Some(current_path) = stack.pop() {
			let metadata = tokio::fs::metadata(&current_path)
				.await
				.map_err(|e| JobError::execution(format!("Failed to read metadata: {}", e)))?;

			if metadata.is_file() {
				files.push(current_path);
			} else if metadata.is_dir() {
				let mut dir = tokio::fs::read_dir(&current_path)
					.await
					.map_err(|e| JobError::execution(format!("Failed to read directory: {}", e)))?;
				while let Some(entry) = dir.next_entry().await.map_err(|e| {
					JobError::execution(format!("Failed to read directory entry: {}", e))
				})? {
					stack.push(entry.path());
				}
			}
		}

		Ok(files)
	}

	/// Get size of a path (file or directory) using iterative approach
	async fn get_path_size(&self, path: &std::path::Path) -> Result<u64, std::io::Error> {
		Ok(tree_totals(path).await?.1)
	}

	/// Delete the source of a move whose strategy copied it.
	///
	/// Reads the link itself, not its target, so a moved symlink to a directory
	/// is unlinked rather than followed.
	async fn delete_source_file(&self, source: &std::path::Path) -> Result<(), std::io::Error> {
		let metadata = tokio::fs::symlink_metadata(source).await?;

		if metadata.is_dir() {
			tokio::fs::remove_dir_all(source).await
		} else {
			tokio::fs::remove_file(source).await
		}
	}
}

/// Metadata of a selected path. On Unix a symbolic link is the item itself,
/// as the copy strategies treat it.
async fn selection_metadata(path: &std::path::Path) -> Result<std::fs::Metadata, std::io::Error> {
	#[cfg(unix)]
	{
		tokio::fs::symlink_metadata(path).await
	}
	#[cfg(not(unix))]
	{
		tokio::fs::metadata(path).await
	}
}

/// Gives a finished copy the modification times of its source, folders included.
///
/// Best effort: the copy is complete either way, so a failure is only logged.
/// Links are left alone.
///
/// `renamed` leads from the path of a copied file to the one it got.
async fn copy_modification_times(
	source: &std::path::Path,
	destination: &std::path::Path,
	renamed: HashMap<PathBuf, PathBuf>,
) {
	let (source, destination) = (source.to_path_buf(), destination.to_path_buf());
	let shown = destination.clone();
	match tokio::task::spawn_blocking(move || {
		keep_modification_times(&source, &destination, &renamed)
	})
	.await
	{
		Ok(Ok(())) => {}
		Ok(Err(error)) => {
			tracing::warn!(path = %shown.display(), %error, "Could not keep the modification time of a copy")
		}
		Err(error) => {
			tracing::warn!(path = %shown.display(), %error, "Could not keep the modification time of a copy")
		}
	}
}

/// Puts the modification times of `source` on `destination`.
///
/// A move that renamed the source leaves nothing behind, and the rename kept
/// the time on its own, so a source that is gone is not an error.
fn keep_modification_times(
	source: &std::path::Path,
	destination: &std::path::Path,
	renamed: &HashMap<PathBuf, PathBuf>,
) -> std::io::Result<()> {
	match std::fs::symlink_metadata(source) {
		Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
		Err(error) => Err(error),
		Ok(_) => apply_modification_times(source, destination, renamed),
	}
}

fn apply_modification_times(
	source: &std::path::Path,
	destination: &std::path::Path,
	renamed: &HashMap<PathBuf, PathBuf>,
) -> std::io::Result<()> {
	let metadata = std::fs::symlink_metadata(source)?;
	if metadata.file_type().is_symlink() {
		return Ok(());
	}
	if metadata.is_dir() {
		// Children first: writing into a folder changes its own time.
		for entry in std::fs::read_dir(source)? {
			let entry = entry?;
			let copy = destination.join(entry.file_name());
			let copy = renamed.get(&copy).unwrap_or(&copy);
			let _ = apply_modification_times(&entry.path(), copy, renamed);
		}
	}
	let modified = metadata.modified()?;
	// Windows needs write access to set times; a read-only file on Unix
	// only opens for reading, which is enough for its owner there.
	let file = std::fs::OpenOptions::new()
		.write(true)
		.open(destination)
		.or_else(|_| std::fs::File::open(destination))?;
	file.set_modified(modified)
}

/// Count the items under `path` and add up their sizes, as the copy will see them.
///
/// Links count as one item of their own size, the selected path included on
/// Unix: the copy recreates them instead of reading their targets, and
/// following them walked the whole disk for a link to `/` and never ended for a
/// link to an ancestor.
pub(crate) async fn tree_totals(path: &std::path::Path) -> Result<(usize, u64), std::io::Error> {
	let mut count = 0;
	let mut size = 0u64;
	let mut stack = vec![(path.to_path_buf(), true)];

	while let Some((current, is_selection)) = stack.pop() {
		let metadata = if is_selection {
			selection_metadata(&current).await?
		} else {
			tokio::fs::symlink_metadata(&current).await?
		};

		if metadata.is_dir() {
			let mut dir = tokio::fs::read_dir(&current).await?;
			while let Some(entry) = dir.next_entry().await? {
				stack.push((entry.path(), false));
			}
		} else {
			count += 1;
			size += metadata.len();
		}
	}

	Ok((count, size))
}

/// Whether an item is a folder, on this device or on another one, which is asked.
async fn is_folder(library: &crate::library::Library, item: &WingPath) -> bool {
	if let Some(path) = item.as_local_path() {
		return selection_metadata(path)
			.await
			.is_ok_and(|meta| meta.is_dir());
	}
	let Some((slug, path)) = item.as_physical() else {
		return false;
	};
	match library.resolve_device_slug(slug) {
		Some(peer) => super::peer::is_folder(library, peer, path).await,
		None => false,
	}
}

/// Whether both paths name the same entry on disk, without following links:
/// a link renamed to its target's name is not the target.
pub(crate) async fn same_entry(a: &WingPath, b: &WingPath) -> bool {
	let (Some(a), Some(b)) = (a.as_local_path(), b.as_local_path()) else {
		return false;
	};
	#[cfg(unix)]
	{
		use std::os::unix::fs::MetadataExt;
		match (
			tokio::fs::symlink_metadata(a).await,
			tokio::fs::symlink_metadata(b).await,
		) {
			(Ok(a), Ok(b)) => a.dev() == b.dev() && a.ino() == b.ino(),
			_ => false,
		}
	}
	#[cfg(not(unix))]
	{
		// Windows names are case-insensitive, so compare the folder and then the name.
		let (Some(a_parent), Some(b_parent)) = (a.parent(), b.parent()) else {
			return false;
		};
		let same_folder = match (
			tokio::fs::canonicalize(a_parent).await,
			tokio::fs::canonicalize(b_parent).await,
		) {
			(Ok(a), Ok(b)) => a == b,
			_ => false,
		};
		same_folder
			&& a.file_name().map(|n| n.to_string_lossy().to_lowercase())
				== b.file_name().map(|n| n.to_string_lossy().to_lowercase())
	}
}

/// Whether both paths lead to one item, so that deleting the first deletes the second too.
/// Two hard links to a file are two items. A folder that cannot be read counts as one item, as
/// nothing is lost then.
pub(super) async fn is_one_item(a: &WingPath, b: &WingPath) -> bool {
	if !same_entry(a, b).await {
		return false;
	}
	let (Some(a), Some(b)) = (a.as_local_path(), b.as_local_path()) else {
		return false;
	};
	let (Some(a_folder), Some(b_folder)) = (a.parent(), b.parent()) else {
		return true;
	};
	let (Ok(a_folder), Ok(b_folder)) = (
		tokio::fs::canonicalize(a_folder).await,
		tokio::fs::canonicalize(b_folder).await,
	) else {
		return true;
	};
	if !same_entry(&WingPath::local(&a_folder), &WingPath::local(b_folder)).await {
		return false;
	}
	if a.file_name() == b.file_name() {
		return true;
	}
	// Two names in one folder: two links, or two spellings of one name. The disk lists both
	// only when they are two.
	!matches!(
		(is_listed(a).await, is_listed(b).await),
		(Ok(true), Ok(true))
	)
}

/// Output from file copy job
#[derive(Debug, Serialize, Deserialize)]
pub struct FileCopyOutput {
	pub copied_count: usize,
	pub failed_count: usize,
	#[serde(default)]
	pub skipped_count: usize,
	pub total_bytes: u64,
	pub duration: Duration,
	pub failed_copies: Vec<CopyError>,
	pub is_move_operation: bool,
}

/// Why the first item failed, and how many more did.
fn first_failure(failed: &[CopyError]) -> Option<String> {
	let first = failed.first()?;
	let name = first.source.file_name().unwrap_or_default();
	let reason = format!("{}: {}", name.to_string_lossy(), first.error);
	Some(match failed.len() {
		1 => reason,
		count => format!("{reason} (and {} more)", count - 1),
	})
}

/// Failure messages kept in a job output; the full list stays in the job log.
const MAX_REPORTED_ERRORS: usize = 20;

fn summarize_errors<'a>(errors: impl Iterator<Item = (&'a PathBuf, &'a str)>) -> Vec<String> {
	errors
		.take(MAX_REPORTED_ERRORS)
		.map(|(source, error)| format!("{}: {}", source.display(), error))
		.collect()
}

impl From<FileCopyOutput> for JobOutput {
	fn from(output: FileCopyOutput) -> Self {
		let errors = summarize_errors(
			output
				.failed_copies
				.iter()
				.map(|e| (&e.source, e.error.as_str())),
		);
		if output.is_move_operation {
			JobOutput::FileMove {
				moved_count: output.copied_count,
				failed_count: output.failed_count,
				skipped_count: output.skipped_count,
				total_bytes: output.total_bytes,
				errors,
			}
		} else {
			JobOutput::FileCopy {
				copied_count: output.copied_count,
				failed_count: output.failed_count,
				skipped_count: output.skipped_count,
				total_bytes: output.total_bytes,
				errors,
			}
		}
	}
}

/// Backward compatibility wrapper for move operations
#[derive(Debug, Serialize, Deserialize, Job)]
pub struct MoveJob {
	pub sources: WingPathBatch,
	pub destination: WingPath,
	pub mode: MoveMode,
	pub overwrite: bool,
	pub preserve_timestamps: bool,
}

impl Job for MoveJob {
	const NAME: &'static str = "move_files";
	const RESUMABLE: bool = true;
	const DESCRIPTION: Option<&'static str> = Some("Move or rename files and directories");
}

impl crate::infra::job::traits::DynJob for MoveJob {
	fn job_name(&self) -> &'static str {
		Self::NAME
	}
}

#[async_trait::async_trait]
impl JobHandler for MoveJob {
	type Output = MoveOutput;

	async fn run(&mut self, ctx: JobContext<'_>) -> JobResult<Self::Output> {
		// Convert to FileCopyJob with move options
		let mut copy_options = CopyOptions::default();
		copy_options.delete_after_copy = true;
		copy_options.move_mode = Some(self.mode.clone());
		copy_options.overwrite = self.overwrite;
		copy_options.preserve_timestamps = self.preserve_timestamps;

		let mut copy_job = FileCopyJob {
			sources: self.sources.clone(),
			destination: self.destination.clone(),
			options: copy_options,
			completed_indices: Vec::new(),
			started_at: Instant::now(),
			job_metadata: super::metadata::CopyJobMetadata::new(true),
			landed: Vec::new(),
			skipped: Vec::new(),
			begun: None,
			unfinished: None,
		};

		// Run the copy job
		let copy_output = copy_job.run(ctx).await?;

		// Convert output to move format
		Ok(MoveOutput {
			moved_count: copy_output.copied_count,
			failed_count: copy_output.failed_count,
			skipped_count: copy_output.skipped_count,
			total_bytes: copy_output.total_bytes,
			duration: copy_output.duration,
			failed_moves: copy_output
				.failed_copies
				.into_iter()
				.map(|e| MoveError {
					source: e.source,
					destination: e.destination,
					error: e.error,
				})
				.collect(),
		})
	}
}

impl MoveJob {
	/// Create a new move job
	pub fn new(sources: WingPathBatch, destination: WingPath, mode: MoveMode) -> Self {
		Self {
			sources,
			destination,
			mode,
			overwrite: false,
			preserve_timestamps: true,
		}
	}

	/// Create an empty job (used by derive macro)
	pub fn empty() -> Self {
		Self {
			sources: WingPathBatch::new(Vec::new()),
			destination: WingPath::local(PathBuf::new()),
			mode: MoveMode::Move,
			overwrite: false,
			preserve_timestamps: true,
		}
	}

	/// Create a rename operation
	pub fn rename(source: WingPath, new_name: String) -> Self {
		let destination = match &source {
			WingPath::Physical { device_slug, path } => WingPath::Physical {
				device_slug: device_slug.clone(),
				path: path.with_file_name(&new_name),
			},
			WingPath::Cloud {
				service,
				identifier,
				path,
			} => WingPath::Cloud {
				service: *service,
				identifier: identifier.clone(),
				path: match path.trim_end_matches('/').rsplit_once('/') {
					Some((parent, _)) => format!("{parent}/{new_name}"),
					None => new_name.clone(),
				},
			},
			WingPath::Content { .. } => panic!("Cannot rename a content-addressed path"),
			WingPath::Sidecar { .. } => panic!("Cannot rename a sidecar path"),
		};

		Self::new(
			WingPathBatch::new(vec![source]),
			destination,
			MoveMode::Rename,
		)
	}
}

/// Error information for failed moves
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MoveError {
	pub source: PathBuf,
	pub destination: PathBuf,
	pub error: String,
}

/// Output from move operations
#[derive(Debug, Serialize, Deserialize)]
pub struct MoveOutput {
	pub moved_count: usize,
	pub failed_count: usize,
	#[serde(default)]
	pub skipped_count: usize,
	pub total_bytes: u64,
	pub duration: Duration,
	pub failed_moves: Vec<MoveError>,
}

impl From<MoveOutput> for JobOutput {
	fn from(output: MoveOutput) -> Self {
		JobOutput::FileMove {
			moved_count: output.moved_count,
			failed_count: output.failed_count,
			skipped_count: output.skipped_count,
			total_bytes: output.total_bytes,
			errors: summarize_errors(
				output
					.failed_moves
					.iter()
					.map(|e| (&e.source, e.error.as_str())),
			),
		}
	}
}

// Helper function to format bytes in human-readable format
fn format_bytes(bytes: u64) -> String {
	const UNITS: &[&str] = &["B", "KB", "MB", "GB", "TB"];
	let mut size = bytes as f64;
	let mut unit_idx = 0;

	while size >= 1024.0 && unit_idx < UNITS.len() - 1 {
		size /= 1024.0;
		unit_idx += 1;
	}

	if unit_idx == 0 {
		format!("{} {}", size as u64, UNITS[unit_idx])
	} else {
		format!("{:.2} {}", size, UNITS[unit_idx])
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn a_renamed_source_leaves_the_destination_time_alone() {
		let dir = tempfile::tempdir().unwrap();
		let destination = dir.path().join("moved.txt");
		std::fs::write(&destination, b"data").unwrap();
		let before = std::fs::metadata(&destination).unwrap().modified().unwrap();

		keep_modification_times(&dir.path().join("gone.txt"), &destination, &HashMap::new())
			.unwrap();

		assert_eq!(
			std::fs::metadata(&destination).unwrap().modified().unwrap(),
			before
		);
	}

	#[test]
	fn a_copy_takes_the_time_of_its_source() {
		let dir = tempfile::tempdir().unwrap();
		let (source, destination) = (dir.path().join("a.txt"), dir.path().join("b.txt"));
		std::fs::write(&source, b"data").unwrap();
		std::fs::write(&destination, b"data").unwrap();
		let old = std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000_000);
		std::fs::File::options()
			.write(true)
			.open(&source)
			.unwrap()
			.set_modified(old)
			.unwrap();

		keep_modification_times(&source, &destination, &HashMap::new()).unwrap();

		assert_eq!(
			std::fs::metadata(&destination).unwrap().modified().unwrap(),
			old
		);
	}

	/// What a report says: files and bytes that are done, each with its total.
	fn told(tally: &Tally) -> ((usize, usize), (u64, u64)) {
		let (files, total_files) = (tally.files, tally.all_files());
		let (bytes, total_bytes) = (tally.bytes, tally.all_bytes(tally.bytes));
		assert!(files <= total_files, "{tally:?}");
		assert!(total_bytes == 0 || bytes <= total_bytes, "{tally:?}");
		((files, total_files), (bytes, total_bytes))
	}

	#[test]
	fn a_folder_from_another_device_grows_the_totals() {
		let item = |files, bytes| Expected { files, bytes };
		// A local folder, a folder elsewhere and a file elsewhere, both not indexed.
		let items = [item(2, Some(10)), item(1, None), item(1, None)];
		let mut tally = Tally::new(&items);
		assert_eq!(told(&tally), ((0, 4), (0, 0)));

		tally.start_item(items[0]);
		tally.file_done(4);
		tally.file_done(6);
		tally.item_done(2, 10);
		assert_eq!(told(&tally), ((2, 4), (10, 0)));

		tally.start_item(items[1]);
		tally.files_found(200);
		assert_eq!(told(&tally), ((2, 203), (10, 0)));
		for _ in 0..200 {
			tally.file_progress(1, 2);
			tally.file_done(2);
			told(&tally);
		}
		tally.item_done(200, 400);
		assert_eq!(told(&tally), ((202, 203), (410, 0)));

		// The size of a single file comes with it, and completes the total.
		tally.start_item(items[2]);
		tally.file_progress(3, 7);
		assert_eq!(told(&tally), ((202, 203), (410, 417)));
		tally.file_done(7);
		tally.item_done(1, 7);
		assert_eq!(told(&tally), ((203, 203), (417, 417)));
	}

	#[test]
	fn a_failed_folder_counts_only_what_stays() {
		let items = [Expected {
			files: 20,
			bytes: Some(20),
		}; 2];
		let mut tally = Tally::new(&items);
		tally.start_item(items[0]);
		tally.file_done(1);
		tally.item_failed(true);
		assert_eq!(told(&tally), ((1, 40), (1, 40)));
		tally.start_item(items[1]);
		tally.file_done(1);
		tally.item_failed(false);
		assert_eq!(told(&tally), ((1, 40), (1, 40)));
	}

	/// The index can be behind, and a folder with links sends fewer files than it holds.
	#[test]
	fn the_totals_follow_what_really_came() {
		let item = Expected {
			files: 3,
			bytes: Some(5),
		};
		let mut tally = Tally::new(&[item]);
		tally.start_item(item);
		tally.file_done(9);
		assert_eq!(told(&tally), ((1, 3), (9, 9)));
		tally.item_done(1, 9);
		assert_eq!(told(&tally), ((1, 1), (9, 9)));
		// An empty folder holds nothing at all.
		let item = Expected {
			files: 1,
			bytes: None,
		};
		let mut tally = Tally::new(&[item]);
		tally.start_item(item);
		tally.files_found(0);
		tally.item_done(0, 0);
		assert_eq!(told(&tally), ((0, 0), (0, 0)));
	}

	#[test]
	fn a_size_that_is_not_known_is_not_told_as_zero() {
		let mut progress = CopyProgress {
			phase: CopyPhase::Copying,
			current_file: "photos".into(),
			current_source_path: None,
			files_copied: 50,
			total_files: 200,
			bytes_copied: 1000,
			total_bytes: 0,
			current_operation: String::new(),
			estimated_remaining: None,
			preparation_complete: true,
			error_count: 0,
			transfer_rate: 0.0,
			elapsed: None,
			strategy_metadata: None,
		};
		let generic = progress.to_generic_progress();
		assert_eq!(generic.percentage, 0.25);
		assert_eq!(generic.completion.total_bytes, None);
		assert_eq!(generic.completion.bytes_completed, Some(1000));

		progress.phase = CopyPhase::Complete;
		assert_eq!(progress.to_generic_progress().percentage, 1.0);
		progress.error_count = 1;
		assert_eq!(progress.to_generic_progress().percentage, 0.25);
	}

	use std::thread;

	#[cfg(unix)]
	#[tokio::test]
	async fn totals_count_inner_links_once_without_following_them() {
		let root = tempfile::tempdir().unwrap();
		let folder = root.path().join("folder");
		std::fs::create_dir(&folder).unwrap();
		std::fs::write(folder.join("data.bin"), [0u8; 100]).unwrap();
		// A link to an ancestor never ends when followed; one to `/` walks the disk.
		std::os::unix::fs::symlink(root.path(), folder.join("ancestor")).unwrap();
		std::os::unix::fs::symlink("/", folder.join("root")).unwrap();
		std::os::unix::fs::symlink(folder.join("missing"), folder.join("dangling")).unwrap();

		let (count, size) = tokio::time::timeout(Duration::from_secs(5), tree_totals(&folder))
			.await
			.expect("walking the folder must not follow its links")
			.unwrap();
		assert_eq!(count, 4);
		let links: u64 = ["ancestor", "root", "dangling"]
			.iter()
			.map(|name| std::fs::symlink_metadata(folder.join(name)).unwrap().len())
			.sum();
		assert_eq!(size, 100 + links);

		// A selected link is one item too, whether or not its target exists.
		let selected_link = root.path().join("selected");
		std::os::unix::fs::symlink(&folder, &selected_link).unwrap();
		let link_size = std::fs::symlink_metadata(&selected_link).unwrap().len();
		assert_eq!(tree_totals(&selected_link).await.unwrap(), (1, link_size));
		assert_eq!(tree_totals(&folder.join("dangling")).await.unwrap().0, 1);
	}

	#[test]
	fn test_speed_tracker_creation() {
		let tracker = SpeedTracker::new();
		assert_eq!(tracker.current_rate(), 0.0);
		assert_eq!(tracker.avg_rate(), 0.0);
	}

	#[test]
	fn test_speed_tracker_update() {
		let mut tracker = SpeedTracker::new();

		// Wait to ensure we exceed the 50ms throttle
		thread::sleep(Duration::from_millis(60));

		// Simulate 1MB transferred
		let rate = tracker.update(1024 * 1024);

		// Rate should be positive (bytes transferred over time)
		assert!(rate > 0.0, "Rate should be positive after transfer");
		assert!(tracker.current_rate() > 0.0);
		assert!(tracker.avg_rate() > 0.0);
	}

	#[test]
	fn test_speed_tracker_throttling() {
		let mut tracker = SpeedTracker::new();

		// First call should return 0 (no time elapsed)
		let rate1 = tracker.update(1000);
		assert_eq!(rate1, 0.0, "First immediate call should be throttled");

		// Call again immediately - should still be throttled
		let rate2 = tracker.update(2000);
		assert_eq!(rate2, 0.0, "Immediate second call should be throttled");
	}

	#[test]
	fn test_speed_tracker_eta() {
		let mut tracker = SpeedTracker::new();

		// Wait and update to establish a rate
		thread::sleep(Duration::from_millis(60));
		tracker.update(1024 * 1024); // 1MB

		// Calculate ETA for remaining bytes
		let eta = tracker.calculate_eta(1024 * 1024 * 10); // 10MB remaining

		// Should have an ETA now
		assert!(
			eta.is_some(),
			"ETA should be calculable after rate established"
		);
	}

	#[test]
	fn test_speed_tracker_eta_zero_rate() {
		let tracker = SpeedTracker::new();

		// No updates, rate is 0
		let eta = tracker.calculate_eta(1024 * 1024);

		// Should return None when rate is too low
		assert!(eta.is_none(), "ETA should be None when rate is 0");
	}

	#[test]
	fn test_speed_tracker_elapsed() {
		let tracker = SpeedTracker::new();

		thread::sleep(Duration::from_millis(50));

		let elapsed = tracker.elapsed();
		assert!(
			elapsed >= Duration::from_millis(50),
			"Elapsed time should be at least 50ms"
		);
	}

	#[test]
	fn test_speed_tracker_exponential_smoothing() {
		let mut tracker = SpeedTracker::new();

		// Simulate varying speeds
		thread::sleep(Duration::from_millis(60));
		tracker.update(1024 * 100); // 100KB

		thread::sleep(Duration::from_millis(60));
		let rate1 = tracker.update(1024 * 200); // 200KB total

		thread::sleep(Duration::from_millis(60));
		let rate2 = tracker.update(1024 * 400); // 400KB total

		// Average rate should be smoothed (not jumping wildly)
		let avg = tracker.avg_rate();
		assert!(avg > 0.0, "Average rate should be positive");

		// The smoothed average should be between the current rates
		// (exponential smoothing prevents extreme jumps)
	}

	#[test]
	fn test_copy_progress_to_generic() {
		let progress = CopyProgress {
			phase: CopyPhase::Copying,
			current_file: "test.txt".to_string(),
			current_source_path: None,
			files_copied: 5,
			total_files: 10,
			bytes_copied: 1024 * 1024 * 50, // 50MB
			total_bytes: 1024 * 1024 * 100, // 100MB
			current_operation: "Copying files".to_string(),
			estimated_remaining: Some(Duration::from_secs(30)),
			preparation_complete: true,
			error_count: 0,
			transfer_rate: 10.0 * 1024.0 * 1024.0, // 10 MB/s
			elapsed: Some(Duration::from_secs(5)),
			strategy_metadata: None,
		};

		let generic = progress.to_generic_progress();

		assert_eq!(generic.percentage, 0.5); // 50%
		assert_eq!(generic.phase, "Copying");
		assert_eq!(generic.completion.completed, 5);
		assert_eq!(generic.completion.total, 10);
		assert_eq!(generic.completion.bytes_completed, Some(1024 * 1024 * 50));
		assert_eq!(generic.performance.rate, 10.0 * 1024.0 * 1024.0);
		assert_eq!(
			generic.performance.estimated_remaining,
			Some(Duration::from_secs(30))
		);
	}

	#[test]
	fn test_copy_progress_with_strategy_metadata() {
		use crate::ops::files::copy::input::CopyMethod;
		use crate::ops::files::copy::routing::CopyStrategyMetadata;

		let metadata = CopyStrategyMetadata {
			strategy_name: "FastCopy".to_string(),
			strategy_description: "Fast copy (APFS clone)".to_string(),
			is_cross_device: false,
			is_cross_volume: false,
			is_fast_operation: true,
			copy_method: CopyMethod::Auto,
		};

		let progress = CopyProgress {
			phase: CopyPhase::Copying,
			current_file: "test.txt".to_string(),
			current_source_path: None,
			files_copied: 1,
			total_files: 5,
			bytes_copied: 1024,
			total_bytes: 5120,
			current_operation: "Fast copy (APFS clone)".to_string(),
			estimated_remaining: Some(Duration::from_secs(10)),
			preparation_complete: true,
			error_count: 0,
			transfer_rate: 512.0,
			elapsed: Some(Duration::from_secs(2)),
			strategy_metadata: Some(metadata.clone()),
		};

		assert!(progress.strategy_metadata.is_some());
		let meta = progress.strategy_metadata.unwrap();
		assert_eq!(meta.strategy_name, "FastCopy");
		assert!(meta.is_fast_operation);
		assert!(!meta.is_cross_device);
	}
}
