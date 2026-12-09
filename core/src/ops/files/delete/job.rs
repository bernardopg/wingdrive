//! Delete job implementation

use crate::{
	domain::addressing::WingPathBatch,
	infra::job::{generic_progress::GenericProgress, prelude::*},
	ops::indexing::{ephemeral::responder, rules::RuleToggles},
};
use serde::{Deserialize, Serialize};
use std::{
	collections::HashMap,
	path::{Path, PathBuf},
	time::{Duration, Instant},
};
use tokio::fs;
use wing_fs_watcher::FsEvent;

use super::routing::DeleteStrategyRouter;

/// Delete operation modes
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum DeleteMode {
	/// Move to trash/recycle bin
	Trash,
	/// Permanent deletion (cannot be undone)
	Permanent,
	/// Secure deletion (overwrite data)
	Secure,
}

/// Options for file delete operations
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeleteOptions {
	pub permanent: bool,
	pub recursive: bool,
}

impl Default for DeleteOptions {
	fn default() -> Self {
		Self {
			permanent: false,
			recursive: false,
		}
	}
}

/// Delete job for removing files and directories
#[derive(Debug, Serialize, Deserialize, Job)]
pub struct DeleteJob {
	pub targets: WingPathBatch,
	pub mode: DeleteMode,
	pub confirm_permanent: bool,

	// Internal state for resumption
	#[serde(skip)]
	completed_deletions: Vec<usize>,
	#[serde(skip, default = "Instant::now")]
	started_at: Instant,
}

impl Job for DeleteJob {
	const NAME: &'static str = "delete_files";
	const RESUMABLE: bool = true;
	const DESCRIPTION: Option<&'static str> = Some("Delete files and directories");
}

impl crate::infra::job::traits::DynJob for DeleteJob {
	fn job_name(&self) -> &'static str {
		Self::NAME
	}

	// DeleteJob doesn't track specific entry resources, so use default None
}

#[async_trait::async_trait]
impl JobHandler for DeleteJob {
	type Output = DeleteOutput;

	async fn run(&mut self, ctx: JobContext<'_>) -> JobResult<Self::Output> {
		let total_files = self.targets.paths.len();
		let mode_str = match self.mode {
			DeleteMode::Trash => "trash",
			DeleteMode::Permanent => "permanent",
			DeleteMode::Secure => "secure",
		};

		ctx.log(format!(
			"Starting {} deletion of {} files",
			mode_str, total_files
		));

		// Phase: Preparing
		ctx.progress(Progress::Indeterminate(format!(
			"Validating {} targets",
			total_files
		)));

		// Safety check for permanent deletion
		if matches!(self.mode, DeleteMode::Permanent | DeleteMode::Secure)
			&& !self.confirm_permanent
		{
			return Err(JobError::execution(
				"Permanent deletion requires explicit confirmation",
			));
		}

		// Validate targets exist (only for local paths)
		self.validate_targets(&ctx).await?;

		// Phase: Resolving paths
		ctx.progress(Progress::Indeterminate("Resolving paths".to_string()));

		// Resolve Content paths to Physical paths before strategy selection
		let mut resolved = Vec::with_capacity(self.targets.paths.len());
		for path in &self.targets.paths {
			resolved.push(
				path.resolve_in_job(&ctx)
					.await
					.map_err(|e| JobError::execution(format!("Failed to resolve path: {e}")))?,
			);
		}
		self.targets = WingPathBatch::new(resolved);

		// Select strategy based on path topology
		let volume_manager = ctx.volume_manager();
		let strategy =
			DeleteStrategyRouter::select_strategy(&self.targets.paths, volume_manager.as_deref())
				.await;

		let strategy_description =
			DeleteStrategyRouter::describe_strategy(&self.targets.paths).await;
		ctx.log(format!("Using strategy: {}", strategy_description));

		// Phase: Deleting
		ctx.progress(Progress::Indeterminate(format!(
			"Deleting {} files ({})",
			total_files, mode_str
		)));

		// Execute deletion using selected strategy
		let results = strategy
			.execute(&ctx, &self.targets.paths, self.mode.clone())
			.await
			.map_err(|e| JobError::execution(format!("Strategy execution failed: {}", e)))?;

		// Aggregate results
		let deleted_count = results.iter().filter(|r| r.success).count();
		let failed_count = results.len() - deleted_count;
		let total_bytes: u64 = results.iter().map(|r| r.bytes_freed).sum();

		let deleted_paths: Vec<PathBuf> = results
			.iter()
			.filter(|r| r.success)
			.filter_map(|r| r.path.as_local_path().map(|p| p.to_path_buf()))
			.collect();
		if matches!(self.mode, DeleteMode::Trash) && !deleted_paths.is_empty() {
			use crate::ops::files::journal::{Effect, Journal};
			let journal = Journal::open(&ctx, "delete").await;
			let mut trash_ids = crate::ops::trash::trashed_ids(
				ctx.library().core_context().data_dir.clone(),
				deleted_paths.clone(),
			)
			.await;
			for original in &deleted_paths {
				journal
					.record(&Effect::Trashed {
						trash_id: trash_ids.remove(original),
						original: original.clone(),
					})
					.await;
			}
		}
		forget_in_ephemeral_index(&ctx, deleted_paths).await;

		let failed_deletions: Vec<DeleteError> = results
			.into_iter()
			.filter(|r| !r.success)
			.map(|r| DeleteError {
				// Cloud paths have no local form; their URI keeps the failure traceable.
				path: r
					.path
					.as_local_path()
					.map(|p| p.to_path_buf())
					.unwrap_or_else(|| PathBuf::from(r.path.to_string())),
				error: r.error.unwrap_or_default(),
			})
			.collect();

		// Per-file reasons were only returned in the output, so a partial failure
		// looked like a clean run in the logs and gave no clue what went wrong.
		for failure in &failed_deletions {
			ctx.log(format!(
				"Failed to delete {}: {}",
				failure.path.display(),
				failure.error
			));
		}

		// Phase: Complete
		ctx.progress(Progress::Generic(
			GenericProgress::new(
				1.0,
				"Complete",
				format!("{} deleted, {} failed", deleted_count, failed_count),
			)
			.with_completion(total_files as u64, total_files as u64)
			.with_bytes(total_bytes, total_bytes)
			.with_performance(0.0, None, Some(self.started_at.elapsed()))
			.with_errors(failed_count as u64, 0),
		));

		ctx.log(format!(
			"Delete operation completed: {} deleted, {} failed",
			deleted_count, failed_count
		));

		// A run that deleted nothing is a failure, so the job list and the
		// notification say so instead of "completed".
		if deleted_count == 0 {
			if let Some(first) = failed_deletions.first() {
				return Err(JobError::execution(delete_failure_message(
					&failed_deletions,
					first,
				)));
			}
		}
		for failure in &failed_deletions {
			ctx.add_non_critical_error(format!(
				"Could not delete {}: {}",
				failure.path.display(),
				failure.error
			));
		}

		Ok(DeleteOutput {
			deleted_count,
			failed_count,
			total_bytes,
			duration: self.started_at.elapsed(),
			failed_deletions,
			mode: self.mode.clone(),
		})
	}
}

/// The job error when no item could be deleted: the reason for one item, or
/// the count and the first reason for several.
fn delete_failure_message(failures: &[DeleteError], first: &DeleteError) -> String {
	if failures.len() == 1 {
		format!("Could not delete {}: {}", first.path.display(), first.error)
	} else {
		format!(
			"None of the {} items could be deleted. {}: {}",
			failures.len(),
			first.path.display(),
			first.error
		)
	}
}

/// Drops deleted paths from the in-memory index of browsed folders.
///
/// Listings of folders outside a location are served from that index, which
/// the watcher updates one event at a time and skips when its channel lags.
/// The explorer refreshes as soon as the job reports completion, so without
/// this step it read the index before the removals landed and the deleted
/// rows stayed on screen.
async fn forget_in_ephemeral_index(ctx: &JobContext<'_>, paths: Vec<PathBuf>) {
	if paths.is_empty() {
		return;
	}
	let context = ctx.library().core_context().clone();

	let mut by_parent: HashMap<PathBuf, Vec<FsEvent>> = HashMap::new();
	for path in paths {
		let Some(parent) = path.parent().map(Path::to_path_buf) else {
			continue;
		};
		by_parent
			.entry(parent)
			.or_default()
			.push(FsEvent::remove(path));
	}

	for (parent, events) in by_parent {
		if let Err(error) =
			responder::apply_batch(&context, &parent, events, RuleToggles::default()).await
		{
			tracing::warn!(
				%error,
				parent = %parent.display(),
				"Could not drop deleted files from the ephemeral index"
			);
		}
	}
}

impl DeleteJob {
	/// Create a new delete job
	pub fn new(targets: WingPathBatch, mode: DeleteMode) -> Self {
		Self {
			targets,
			mode,
			confirm_permanent: false,
			completed_deletions: Vec::new(),
			started_at: Instant::now(),
		}
	}

	/// Create a trash operation
	pub fn trash(targets: WingPathBatch) -> Self {
		Self::new(targets, DeleteMode::Trash)
	}

	/// Create a permanent delete operation (requires confirmation)
	pub fn permanent(targets: WingPathBatch, confirmed: bool) -> Self {
		let mut job = Self::new(targets, DeleteMode::Permanent);
		job.confirm_permanent = confirmed;
		job
	}

	/// Create a secure delete operation (requires confirmation)
	pub fn secure(targets: WingPathBatch, confirmed: bool) -> Self {
		let mut job = Self::new(targets, DeleteMode::Secure);
		job.confirm_permanent = confirmed;
		job
	}

	/// Validate that all targets exist (only for local paths)
	async fn validate_targets(&self, _ctx: &JobContext<'_>) -> JobResult<()> {
		for target in &self.targets.paths {
			if let Some(local_path) = target.as_local_path() {
				// Read the link itself: a dangling link exists and can be deleted.
				if fs::symlink_metadata(local_path).await.is_err() {
					return Err(JobError::execution(format!(
						"Target does not exist: {}",
						local_path.display()
					)));
				}
			}
		}
		Ok(())
	}
}

/// Error information for failed deletions
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeleteError {
	pub path: PathBuf,
	pub error: String,
}

/// Job output for delete operations
#[derive(Debug, Serialize, Deserialize)]
pub struct DeleteOutput {
	pub deleted_count: usize,
	pub failed_count: usize,
	pub total_bytes: u64,
	pub duration: Duration,
	pub failed_deletions: Vec<DeleteError>,
	pub mode: DeleteMode,
}

impl From<DeleteOutput> for JobOutput {
	fn from(output: DeleteOutput) -> Self {
		JobOutput::FileDelete {
			deleted_count: output.deleted_count,
			failed_count: output.failed_count,
			total_bytes: output.total_bytes,
		}
	}
}
