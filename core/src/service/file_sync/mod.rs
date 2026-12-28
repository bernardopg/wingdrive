//! # Folder sync
//! One-way writes require a reviewed mirror. Bidirectional copies use file jobs.

use crate::{
	domain::addressing::{WingPath, WingPathBatch},
	infra::{
		db::entities::{entry, sync_conduit},
		job::{handle::JobHandle, types::JobId},
	},
	library::Library,
	location::nesting::Roots,
	ops::{
		files::copy::{
			action::FileConflictResolution,
			job::{CopyOptions, FileCopyJob},
		},
		indexing::{IndexMode, IndexerJob, IndexerJobConfig},
	},
};
use anyhow::Result;
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tokio::sync::RwLock;
use tracing::{error, info, warn};

pub mod conduit;
pub mod conflict;
pub mod endpoint;
pub mod mirror;
pub mod resolver;

use conduit::{ConduitManager, GenerationStats};
use endpoint::Endpoint;
use resolver::{DirectionalOps, EntryWithPath, SyncResolver};

/// File sync orchestration service
pub struct FileSyncService {
	library: Arc<Library>,
	conduit_manager: Arc<ConduitManager>,
	resolver: Arc<SyncResolver>,

	/// Conduits with a sync running, by conduit ID.
	active_syncs: Arc<RwLock<HashMap<i32, i64>>>,
}

/// The jobs started for one sync direction.
#[derive(Debug, Clone, Default)]
pub struct JobBatch {
	/// One copy job per destination folder.
	pub copy_job_ids: Vec<JobId>,
	/// Retained for compatibility. Reviewed mirrors never queue permanent deletes.
	pub delete_job_id: Option<JobId>,
}

/// One direction of a running sync: what to copy where, and what to delete.
struct DirectionPlan {
	label: &'static str,
	/// The folder this direction writes to.
	destination: Endpoint,
	/// Folder the copies land in, matching each item's relative path.
	destination_root: PathBuf,
	copies: Vec<EntryWithPath>,
	deletes: Vec<EntryWithPath>,
	copy_handles: Vec<JobHandle>,
}

impl FileSyncService {
	pub fn new(library: Arc<Library>) -> Self {
		let db = Arc::new(library.db().conn().clone());
		let conduit_manager = Arc::new(ConduitManager::new(db.clone()));
		let resolver = Arc::new(SyncResolver::new(db));

		Self {
			library,
			conduit_manager,
			resolver,
			active_syncs: Arc::new(RwLock::new(HashMap::new())),
		}
	}

	/// Preview what a sync would do without dispatching jobs.
	pub async fn preview_sync(&self, conduit_id: i32) -> Result<resolver::SyncOperations> {
		let conduit = self.conduit_manager.get_conduit(conduit_id).await?;
		self.endpoints(&conduit).await?;
		anyhow::ensure!(
			conduit.use_index_rules,
			"Use preview_mirror for a full disk preview"
		);
		self.resolver.calculate_operations(&conduit).await
	}

	/// Queue bidirectional copy jobs. For one-way sync use [`Self::preview_mirror`].
	///
	/// Verification and bookkeeping runs in the background;
	/// [`Self::is_syncing`] turns false when it is over, and
	/// [`Self::wait_for_sync`] waits for that.
	pub async fn sync_now(&self, conduit_id: i32) -> Result<SyncHandle> {
		let conduit = self.conduit_manager.get_conduit(conduit_id).await?;
		anyhow::ensure!(conduit.enabled, "Conduit is disabled");

		// Claim the conduit before any await that plans, so two calls cannot both start.
		{
			let mut active = self.active_syncs.write().await;
			anyhow::ensure!(
				!active.contains_key(&conduit_id),
				"Sync already in progress for this conduit"
			);
			active.insert(conduit_id, conduit.sync_generation + 1);
		}

		match self.start_sync(&conduit).await {
			Ok((handle, Some(plans))) => {
				let service = self.clone();
				let generation_id = handle.generation_id;
				tokio::spawn(async move {
					service.finish_sync(conduit, generation_id, plans).await;
				});
				Ok(handle.into_public())
			}
			Ok((handle, None)) => {
				self.active_syncs.write().await.remove(&conduit_id);
				Ok(handle.into_public())
			}
			Err(e) => {
				self.active_syncs.write().await.remove(&conduit_id);
				let _ = self
					.conduit_manager
					.record_sync_error(conduit_id, e.to_string())
					.await;
				Err(e)
			}
		}
	}

	/// Plans the sync and queues its copies. Returns no plans when there is
	/// nothing to do, in which case the generation is already counted.
	async fn start_sync(
		&self,
		conduit: &sync_conduit::Model,
	) -> Result<(StartedSync, Option<Vec<DirectionPlan>>)> {
		info!(conduit = conduit.id, "Calculating sync operations");
		let (source, target) = self.endpoints(conduit).await?;
		anyhow::ensure!(
			sync_conduit::SyncMode::from_str(&conduit.sync_mode)
				== Some(sync_conduit::SyncMode::Bidirectional),
			"Use preview_mirror and commit_mirror for a one-way sync"
		);
		self.resolver
			.ensure_index_coverage(&self.library, conduit)
			.await?;
		let operations = self.resolver.calculate_operations(conduit).await?;
		anyhow::ensure!(
			operations.source_to_target.to_delete.is_empty()
				&& operations
					.target_to_source
					.as_ref()
					.is_none_or(|ops| ops.to_delete.is_empty()),
			"Deletion requires reviewed mirror approval"
		);
		for conflict in &operations.conflicts {
			warn!(
				conduit = conduit.id,
				path = %conflict.relative_path.display(),
				kind = ?conflict.conflict_type,
				"Sync conflict left as it is"
			);
		}

		let mut plans = vec![direction_plan(
			"source → target",
			target,
			operations.source_to_target,
		)];
		if let Some(ops) = operations.target_to_source {
			plans.push(direction_plan("target → source", source, ops));
		}

		let copies: usize = plans.iter().map(|plan| plan.copies.len()).sum();
		let deletes: usize = plans.iter().map(|plan| plan.deletes.len()).sum();
		info!(
			conduit = conduit.id,
			mode = %conduit.sync_mode,
			copies,
			deletes,
			conflicts = operations.conflicts.len(),
			"Sync plan"
		);

		if copies == 0 && deletes == 0 {
			self.conduit_manager.update_after_sync(conduit.id).await?;
			return Ok((
				StartedSync {
					conduit_id: conduit.id,
					generation: conduit.sync_generation + 1,
					generation_id: 0,
					batches: plans.iter().map(|_| JobBatch::default()).collect(),
				},
				None,
			));
		}

		let generation = self
			.conduit_manager
			.create_generation(conduit.id, conduit.sync_generation + 1)
			.await?;

		let mut batches = Vec::with_capacity(plans.len());
		for plan in &mut plans {
			plan.copy_handles = self.dispatch_copies(plan).await?;
			batches.push(JobBatch {
				copy_job_ids: plan.copy_handles.iter().map(JobHandle::id).collect(),
				delete_job_id: None,
			});
		}

		Ok((
			StartedSync {
				conduit_id: conduit.id,
				generation: generation.generation,
				generation_id: generation.id,
				batches,
			},
			Some(plans),
		))
	}

	/// Queue one copy job per destination folder of `plan`.
	async fn dispatch_copies(&self, plan: &DirectionPlan) -> Result<Vec<JobHandle>> {
		let mut by_folder: BTreeMap<PathBuf, Vec<WingPath>> = BTreeMap::new();
		for item in &plan.copies {
			let folder = match item.relative_path.parent() {
				Some(parent) => plan.destination_root.join(parent),
				None => plan.destination_root.clone(),
			};
			by_folder
				.entry(folder)
				.or_default()
				.push(WingPath::local(item.full_path.clone()));
		}

		let mut handles = Vec::with_capacity(by_folder.len());
		for (folder, sources) in by_folder {
			// The copy lands inside the folder only when it exists; otherwise a
			// single source would be written under the folder's own name.
			tokio::fs::create_dir_all(&folder).await?;
			info!(
				direction = plan.label,
				folder = %folder.display(),
				items = sources.len(),
				"Dispatching sync copy"
			);
			let job = FileCopyJob::new(WingPathBatch::new(sources), WingPath::local(folder))
				.with_options(CopyOptions {
					overwrite: true,
					conflict_resolution: Some(FileConflictResolution::Overwrite),
					..Default::default()
				});
			handles.push(self.library.jobs().dispatch(job).await?);
		}
		Ok(handles)
	}

	/// Both folders of `conduit`, refused when their index cannot be trusted.
	async fn endpoints(&self, conduit: &sync_conduit::Model) -> Result<(Endpoint, Endpoint)> {
		let db = self.library.db().conn();
		let source = Endpoint::resolve(db, conduit.source_entry_id).await?;
		let target = Endpoint::resolve(db, conduit.target_entry_id).await?;
		source.ensure_ready(db).await?;
		target.ensure_ready(db).await?;
		Ok((source, target))
	}

	/// Waits for the copies, verifies and records the
	/// outcome. Always releases the conduit.
	async fn finish_sync(
		&self,
		conduit: sync_conduit::Model,
		generation_id: i32,
		plans: Vec<DirectionPlan>,
	) {
		let conduit_id = conduit.id;
		let outcome = self.run_remaining_steps(&plans).await;
		if let Err(e) = self
			.record_outcome(&conduit, generation_id, &plans, outcome)
			.await
		{
			error!(
				conduit = conduit_id,
				"Could not record the sync outcome: {e}"
			);
		}
		self.active_syncs.write().await.remove(&conduit_id);
	}

	async fn run_remaining_steps(&self, plans: &[DirectionPlan]) -> Result<()> {
		// Every copy has to end first. The conduit is free after this, and another
		// sync would then write to the same folders.
		let mut outcome = Ok(());
		for plan in plans {
			for handle in &plan.copy_handles {
				if let Err(e) = handle.wait().await {
					outcome = outcome.and(Err(anyhow::anyhow!("{}: copy failed: {e}", plan.label)));
				}
			}
		}
		outcome
	}

	async fn record_outcome(
		&self,
		conduit: &sync_conduit::Model,
		generation_id: i32,
		plans: &[DirectionPlan],
		outcome: Result<()>,
	) -> Result<()> {
		let conduit_id = conduit.id;
		let manager = &self.conduit_manager;
		if let Err(e) = outcome {
			warn!(conduit = conduit_id, "Sync failed: {e}");
			manager
				.complete_generation_with_stats(
					generation_id,
					GenerationStats {
						errors_encountered: 1,
						..Default::default()
					},
				)
				.await?;
			manager
				.update_verification_status(generation_id, &format!("failed:{e}"))
				.await?;
			manager.record_sync_error(conduit_id, e.to_string()).await?;
			return Ok(());
		}

		let stats = generation_stats(plans);
		manager
			.complete_generation_with_stats(generation_id, stats)
			.await?;
		manager.update_after_sync(conduit_id).await?;
		manager.add_transfer_totals(conduit_id, stats).await?;

		let mismatches = verify_on_disk(plans).await;
		for path in &mismatches {
			warn!(conduit = conduit_id, path = %path.display(), "Sync result differs on disk");
		}
		let status = match self.verify_with_index(conduit, plans).await {
			Ok(0) if mismatches.is_empty() => "verified".to_string(),
			Ok(remaining) => {
				let mut problems = Vec::new();
				if !mismatches.is_empty() {
					problems.push(format!("{} paths differ", mismatches.len()));
				}
				if remaining > 0 {
					problems.push(format!("{remaining} operations remain"));
				}
				format!("failed:{}", problems.join(", "))
			}
			Err(e) => format!("failed:index check: {e}"),
		};
		manager
			.update_verification_status(generation_id, &status)
			.await?;
		info!(conduit = conduit_id, status, "Sync finished");
		Ok(())
	}

	/// Refresh the index after publishing files or restoring retained versions.
	async fn reindex_destination(&self, destination: &Endpoint) -> Result<()> {
		let Some(location) = &destination.location else {
			return Ok(());
		};
		// A scan stops at nested locations, and the sync wrote into those too.
		let roots = Roots::beside(self.library.db().conn(), location.uuid).await?;
		let nested = roots
			.below(&destination.path)
			.map(|root| (root.uuid, root.path().to_path_buf(), root.mode()));
		let own = (
			location.uuid,
			destination.path.clone(),
			index_mode(&location.index_mode),
		);
		for (location, path, mode) in std::iter::once(own).chain(nested) {
			let config = IndexerJobConfig::new(location, WingPath::local(path.clone()), mode);
			self.library
				.jobs()
				.dispatch(IndexerJob::new(config))
				.await?
				.wait()
				.await
				.map_err(|e| anyhow::anyhow!("reindexing {} failed: {e}", path.display()))?;
		}
		Ok(())
	}

	async fn verify_with_index(
		&self,
		conduit: &sync_conduit::Model,
		plans: &[DirectionPlan],
	) -> Result<usize> {
		for plan in plans {
			self.reindex_destination(&plan.destination).await?;
		}

		if sync_conduit::SyncMode::from_str(&conduit.sync_mode)
			== Some(sync_conduit::SyncMode::Bidirectional)
		{
			return Ok(0);
		}
		let again = self.resolver.calculate_operations(conduit).await?;
		Ok(again.source_to_target.to_copy.len() + again.source_to_target.to_delete.len())
	}

	/// Check if a conduit is currently syncing
	pub async fn is_syncing(&self, conduit_id: i32) -> bool {
		self.active_syncs.read().await.contains_key(&conduit_id)
	}

	/// Wait until no sync of `conduit_id` is running, or `timeout` passes.
	/// Returns whether the sync finished.
	pub async fn wait_for_sync(&self, conduit_id: i32, timeout: std::time::Duration) -> bool {
		let deadline = tokio::time::Instant::now() + timeout;
		while self.is_syncing(conduit_id).await {
			if tokio::time::Instant::now() >= deadline {
				return false;
			}
			tokio::time::sleep(std::time::Duration::from_millis(50)).await;
		}
		true
	}

	/// Get the conduit manager
	pub fn conduit_manager(&self) -> &Arc<ConduitManager> {
		&self.conduit_manager
	}
}

fn direction_plan(
	label: &'static str,
	destination: Endpoint,
	ops: DirectionalOps,
) -> DirectionPlan {
	DirectionPlan {
		label,
		destination_root: destination.path.clone(),
		destination,
		copies: ops.to_copy,
		deletes: ops.to_delete,
		copy_handles: Vec::new(),
	}
}

/// A location's stored index mode; unknown values index content, like the
/// location default.
fn index_mode(stored: &str) -> IndexMode {
	match stored {
		"shallow" => IndexMode::Shallow,
		"deep" => IndexMode::Deep,
		_ => IndexMode::Content,
	}
}

/// Files and bytes a finished sync moved. A copied folder counts the files the
/// index knows below it.
fn generation_stats(plans: &[DirectionPlan]) -> GenerationStats {
	let mut stats = GenerationStats::default();
	for plan in plans {
		for item in &plan.copies {
			let (files, bytes) = match item.entry.entry_kind() {
				entry::EntryKind::Directory => (item.entry.file_count, item.entry.aggregate_size),
				_ => (1, item.entry.size),
			};
			stats.files_copied += files;
			stats.bytes_transferred += bytes;
		}
		for item in &plan.deletes {
			stats.files_deleted += match item.entry.entry_kind() {
				entry::EntryKind::Directory => item.entry.file_count,
				_ => 1,
			};
		}
	}
	stats
}

/// Paths whose state on disk does not match the plan after the jobs ran.
async fn verify_on_disk(plans: &[DirectionPlan]) -> Vec<PathBuf> {
	let mut mismatches = Vec::new();
	for plan in plans {
		for item in &plan.copies {
			let destination = plan.destination_root.join(&item.relative_path);
			if !same_on_disk(&item.full_path, &destination).await {
				mismatches.push(destination);
			}
		}
		for item in &plan.deletes {
			if tokio::fs::symlink_metadata(&item.full_path).await.is_ok() {
				mismatches.push(item.full_path.clone());
			}
		}
	}
	mismatches
}

/// Whether `copy` exists with the same kind as `original`, and the same size
/// for a file.
async fn same_on_disk(original: &Path, copy: &Path) -> bool {
	let (Ok(original), Ok(copy)) = (
		tokio::fs::metadata(original).await,
		tokio::fs::metadata(copy).await,
	) else {
		return false;
	};
	if original.is_dir() {
		copy.is_dir()
	} else {
		copy.is_file() && original.len() == copy.len()
	}
}

impl Clone for FileSyncService {
	fn clone(&self) -> Self {
		Self {
			library: self.library.clone(),
			conduit_manager: self.conduit_manager.clone(),
			resolver: self.resolver.clone(),
			active_syncs: self.active_syncs.clone(),
		}
	}
}

/// The start of a sync, before it is handed to the background task.
struct StartedSync {
	conduit_id: i32,
	generation: i64,
	generation_id: i32,
	batches: Vec<JobBatch>,
}

impl StartedSync {
	fn into_public(self) -> SyncHandle {
		let mut batches = self.batches.into_iter();
		SyncHandle {
			conduit_id: self.conduit_id,
			generation: self.generation,
			source_to_target: batches.next().unwrap_or_default(),
			target_to_source: batches.next(),
		}
	}
}

/// Handle to a running sync operation
#[derive(Debug, Clone)]
pub struct SyncHandle {
	pub conduit_id: i32,
	pub generation: i64,
	pub source_to_target: JobBatch,
	pub target_to_source: Option<JobBatch>,
}
