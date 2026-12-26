//! Indexer job implementation.
//!
//! This module contains the main `IndexerJob` struct that orchestrates the multi-phase
//! indexing pipeline. The job supports both persistent indexing (for managed locations)
//! and ephemeral indexing (for external drives, network shares, and temporary browsing).
//!

use crate::{
	domain::addressing::WingPath,
	infra::db::entities,
	infra::job::{prelude::*, traits::DynJob},
};

// Re-export IndexMode from domain for backwards compatibility
pub use crate::domain::location::IndexMode;
use sea_orm::{ColumnTrait, ConnectionTrait, EntityTrait, QueryFilter, Statement};
use serde::{Deserialize, Serialize};
use specta::Type;
use std::{
	path::{Path, PathBuf},
	sync::Arc,
	time::Duration,
};
use tokio::sync::RwLock;
use tracing::info;
use uuid::Uuid;

use super::{
	ephemeral::EphemeralIndex,
	metrics::{IndexerMetrics, PhaseTimer},
	phases,
	state::{IndexError, IndexPhase, IndexerProgress, IndexerState, IndexerStats, Phase},
	PathResolver,
};

use crate::library::Library;

/// Whether to index just one directory level or recurse through subdirectories.
///
/// Current scope is used for UI navigation where users expand folders on-demand,
/// while Recursive scope is used for full location indexing. Current scope with
/// persistent storage enables progressive indexing where the UI drives which
/// directories get indexed based on user interaction.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
pub enum IndexScope {
	/// Index only the current directory (single level)
	Current,
	/// Index recursively through all subdirectories
	Recursive,
}

impl Default for IndexScope {
	fn default() -> Self {
		IndexScope::Recursive
	}
}

impl From<&str> for IndexScope {
	fn from(s: &str) -> Self {
		match s.to_lowercase().as_str() {
			"current" => IndexScope::Current,
			"recursive" => IndexScope::Recursive,
			_ => IndexScope::Recursive,
		}
	}
}

impl std::fmt::Display for IndexScope {
	fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		match self {
			IndexScope::Current => write!(f, "current"),
			IndexScope::Recursive => write!(f, "recursive"),
		}
	}
}

/// Whether to write indexing results to the database or keep them in memory.
///
/// Ephemeral persistence allows users to browse external drives and network shares
/// without adding them as managed locations. The in-memory index survives for the
/// session duration and provides the same API surface as persistent entries, enabling
/// features like search and navigation to work identically for both modes. If an
/// ephemeral path is later promoted to a managed location, UUIDs are preserved to
/// maintain continuity for user metadata.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
pub enum IndexPersistence {
	/// Write all results to database (normal operation)
	Persistent,
	/// Keep results in memory only (for unmanaged paths)
	Ephemeral,
}

impl Default for IndexPersistence {
	fn default() -> Self {
		IndexPersistence::Persistent
	}
}

/// Configuration for an indexer job, supporting both persistent and ephemeral indexing.
///
/// Persistent jobs require a location_id to identify which managed location they're
/// indexing. Ephemeral jobs (browsing unmanaged paths) use location_id = None and
/// store results in memory instead of the database.
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct IndexerJobConfig {
	pub location_id: Option<Uuid>,
	pub path: WingPath,
	pub mode: IndexMode,
	pub scope: IndexScope,
	pub persistence: IndexPersistence,
	pub max_depth: Option<u32>,
	#[serde(default)]
	pub rule_toggles: super::rules::RuleToggles,
	/// Whether to run this job in the background (not persisted to database, no UI updates)
	#[serde(default)]
	pub run_in_background: bool,
	/// Whether this is indexing a full volume (for progress tracking)
	#[serde(default)]
	pub is_volume_indexing: bool,
}

impl IndexerJobConfig {
	pub fn new(location_id: Uuid, path: WingPath, mode: IndexMode) -> Self {
		Self {
			location_id: Some(location_id),
			path,
			mode,
			scope: IndexScope::Recursive,
			persistence: IndexPersistence::Persistent,
			max_depth: None,
			rule_toggles: Default::default(),
			run_in_background: false,
			is_volume_indexing: false,
		}
	}

	pub fn ui_navigation(location_id: Uuid, path: WingPath) -> Self {
		Self {
			location_id: Some(location_id),
			path,
			mode: IndexMode::Shallow,
			scope: IndexScope::Current,
			persistence: IndexPersistence::Persistent,
			max_depth: Some(1),
			rule_toggles: Default::default(),
			run_in_background: false,
			is_volume_indexing: false,
		}
	}

	pub fn ephemeral_browse(path: WingPath, scope: IndexScope, is_volume: bool) -> Self {
		Self {
			location_id: None,
			path,
			mode: IndexMode::Shallow,
			scope,
			persistence: IndexPersistence::Ephemeral,
			max_depth: if scope == IndexScope::Current {
				Some(1)
			} else {
				None
			},
			rule_toggles: Default::default(),
			run_in_background: false,
			is_volume_indexing: is_volume,
		}
	}

	/// Ephemeral scan with every filtering rule disabled.
	///
	/// File sync and smart copy need full filesystem state; browsing keeps
	/// `ephemeral_browse` and its default rules.
	pub fn complete_scan(path: WingPath, scope: IndexScope) -> Self {
		Self {
			rule_toggles: super::rules::RuleToggles::complete(),
			..Self::ephemeral_browse(path, scope, false)
		}
	}

	/// Check if this is an ephemeral (non-persistent) job
	pub fn is_ephemeral(&self) -> bool {
		self.persistence == IndexPersistence::Ephemeral
	}

	/// Check if this is a current scope (single level) job
	pub fn is_current_scope(&self) -> bool {
		self.scope == IndexScope::Current
	}
}

/// Orchestrates multi-phase file indexing for both persistent and ephemeral modes.
///
/// The job executes as a state machine progressing through Discovery, Processing,
/// Aggregation, and ContentIdentification phases. State is automatically serialized
/// between phases, allowing the job to survive app restarts and resume from the last
/// completed phase. Ephemeral jobs (browsing unmanaged paths) skip aggregation and
/// content identification, storing results in memory via `EphemeralIndex`.
#[derive(Debug, Serialize, Deserialize, Job)]
pub struct IndexerJob {
	pub config: IndexerJobConfig,
	state: Option<IndexerState>,
	#[serde(skip)]
	ephemeral_index: Option<Arc<RwLock<EphemeralIndex>>>,
	#[serde(skip)]
	timer: Option<PhaseTimer>,
	#[serde(skip)]
	db_operations: (u64, u64),
	#[serde(skip)]
	batch_info: (u64, usize),
}

impl Job for IndexerJob {
	const NAME: &'static str = "indexer";
	const RESUMABLE: bool = true;
	const DESCRIPTION: Option<&'static str> = Some("Index files in a location");

	fn location_scope(&self) -> Option<Uuid> {
		self.config.location_id
	}
}

impl DynJob for IndexerJob {
	fn job_name(&self) -> &'static str {
		Self::NAME
	}

	/// One walk per root at a time. A second track of the same root while a
	/// walk is running would race the sweep it is part of.
	fn dedup_key(&self) -> Option<String> {
		// A caller-owned index cannot receive the output of another walk.
		if self.config.is_ephemeral() && self.ephemeral_index.is_some() {
			return None;
		}
		Some(self.config.path.display())
	}

	fn should_persist(&self) -> bool {
		// Database persistence only for truly persistent jobs
		!self.config.is_ephemeral() && !self.config.run_in_background
	}

	fn should_emit_events(&self) -> bool {
		// Emit events for persistent jobs AND volume indexing jobs
		if self.config.is_volume_indexing {
			return true;
		}
		self.should_persist()
	}
}

impl JobProgress for IndexerProgress {}

impl IndexerJob {
	async fn run_job_phases(&mut self, ctx: &JobContext<'_>) -> JobResult<IndexerOutput> {
		if self.state.is_none() {
			ctx.log(format!(
				"Starting new indexer job (scope: {}, persistence: {:?})",
				self.config.scope, self.config.persistence
			));
			ctx.log_debug("Job starting with no saved state - creating new state");
			self.state = Some(IndexerState::new(&self.config.path));
		} else {
			ctx.log("Resuming indexer from saved state");
			ctx.log_debug(format!(
				"Job resuming with saved state - phase: {:?}, entry_batches: {}, entries_for_content: {}, seen_paths: {}",
				self.state.as_ref().unwrap().phase,
				self.state.as_ref().unwrap().entry_batches.len(),
				self.state.as_ref().unwrap().entries_for_content.len(),
				self.state.as_ref().unwrap().seen_paths.len()
			));
		}

		let state = self.state.as_mut().unwrap();

		let root_path_buf = if let Some(p) = self.config.path.as_local_path() {
			p.to_path_buf()
		} else if let Some(cloud_path) = self.config.path.cloud_path() {
			PathBuf::from(cloud_path)
		} else if !self.config.is_ephemeral() {
			let loc_uuid = self
				.config
				.location_id
				.ok_or_else(|| JobError::execution("Missing location id".to_string()))?;
			let db = ctx.library().db();
			let location = entities::location::Entity::find()
				.filter(entities::location::Column::Uuid.eq(loc_uuid))
				.one(db.conn())
				.await
				.map_err(|e| JobError::execution(e.to_string()))?
				.ok_or_else(|| JobError::execution("Location not found".to_string()))?;
			let entry_id = location
				.entry_id
				.ok_or_else(|| JobError::execution("Location has no entry_id".to_string()))?;
			let path_str = PathResolver::get_directory_path(db.conn(), entry_id)
				.await
				.map_err(|e| JobError::execution(e.to_string()))?;
			std::path::PathBuf::from(path_str)
		} else {
			return Err(JobError::execution(
				"Location root path is not local".to_string(),
			));
		};
		let root_path = root_path_buf.as_path();

		// The walk drops everything inside the daemon's own data folder (see
		// `read_directory_with_backend`), so a location there would finish with zero
		// entries and no error, which reads as an empty folder (CORE-021).
		if !self.config.is_ephemeral() {
			let canonical = root_path
				.canonicalize()
				.unwrap_or_else(|_| root_path.to_path_buf());
			if crate::config::is_own_data(&canonical) {
				return Err(JobError::execution(format!(
					"{} is inside WingDrive's own data folder, which is never indexed",
					root_path.display()
				)));
			}
		}

		// A disk that is away leaves an empty or failing folder. Scanning it would take every
		// entry for deleted.
		let mut presence = match self.config.location_id {
			Some(id) if !self.config.is_ephemeral() && !self.config.path.is_cloud() => {
				Some(location_presence(ctx, id).await?)
			}
			_ => None,
		};

		// Resolve volume backend for I/O operations and get capacity for progress
		let mut volume_total_capacity: Option<u64> = None;
		let volume_backend: Option<Arc<dyn crate::volume::VolumeBackend>> =
			if let Some(vm) = ctx.volume_manager() {
				match vm
					.resolve_volume_for_wdpath(&self.config.path, ctx.library())
					.await
				{
					Ok(Some(mut volume)) => {
						ctx.log(format!(
							"Using volume backend: {} for path: {}",
							volume.name, self.config.path
						));

						// Store volume capacity for progress calculations if indexing full volume
						if self.config.is_volume_indexing {
							volume_total_capacity = Some(volume.total_capacity);
							ctx.log(format!(
								"Volume indexing: total capacity {} GB",
								volume.total_capacity / (1024 * 1024 * 1024)
							));
						}

						Some(vm.backend_for_volume(&mut volume))
					}
					Ok(None) => {
						if self.config.path.is_cloud() {
							ctx.log(format!(
								"Cloud volume not found for path: {}",
								self.config.path
							));
							return Err(JobError::execution(format!(
							"Cloud volume not found for path: {}. The cloud volume may not be registered yet.",
							self.config.path
						)));
						}

						ctx.log(format!(
							"No volume found for path: {}, will use LocalBackend fallback",
							self.config.path
						));
						None
					}
					Err(e) => {
						ctx.log(format!("Failed to resolve volume: {}", e));
						return Err(JobError::execution(format!(
							"Failed to resolve volume: {}",
							e
						)));
					}
				}
			} else {
				ctx.log("No volume manager available, will use LocalBackend fallback");
				None
			};

		// Store volume capacity in state for progress calculations
		state.volume_total_capacity = volume_total_capacity;

		if state.dirs_to_walk.is_empty() {
			state.dirs_to_walk.push_back(root_path.to_path_buf());
		}

		loop {
			ctx.check_interrupt().await?;

			// Unattended whole-volume scans (auto-triggered, no user watching a
			// progress bar for a specific folder) get a hard wall-clock ceiling.
			// Without this, a worker stuck on a huge/virtual directory tree (or any
			// other stall) leaves the job spinning at "Running" forever instead of
			// failing visibly.
			if self.config.is_volume_indexing {
				const MAX_VOLUME_SCAN_DURATION: std::time::Duration =
					std::time::Duration::from_secs(30 * 60);
				if state.started_at.elapsed() > MAX_VOLUME_SCAN_DURATION {
					return Err(JobError::execution(format!(
						"Volume scan of {} exceeded the {}s safety limit and was aborted",
						root_path.display(),
						MAX_VOLUME_SCAN_DURATION.as_secs()
					)));
				}
			}

			let current_phase = state.phase.clone();
			match current_phase {
				Phase::Discovery => {
					let cloud_url_base =
						if let Some((service, identifier, _)) = self.config.path.as_cloud() {
							Some(format!("{}://{}/", service.scheme(), identifier))
						} else {
							None
						};

					if self.config.mode.uses_mtime_pruning() {
						let id = self.config.location_id.ok_or_else(|| {
							JobError::execution("Recovery requires a managed location")
						})?;
						crate::service::stale::check_root(ctx.library(), id, root_path)
							.await
							.map_err(|e| JobError::execution(e.to_string()))?;
						phases::discovery::recover(
							state,
							&ctx,
							root_path,
							self.config.rule_toggles.clone(),
							volume_backend.as_ref(),
							id,
						)
						.await?;
					} else if self.config.is_current_scope() {
						Self::run_current_scope_discovery_static(state, &ctx, root_path).await?;
					} else {
						phases::run_discovery_phase(
							state,
							&ctx,
							root_path,
							self.config.rule_toggles.clone(),
							volume_backend.as_ref(),
							cloud_url_base,
						)
						.await?;
					}

					if let Some(presence) = &mut presence {
						if let Err(error) = presence.recheck().await {
							return Err(disk_left(ctx, presence.location(), error.into()).await);
						}
					}

					self.batch_info.0 = state.entry_batches.len() as u64;
					self.batch_info.1 = state.entry_batches.iter().map(|b| b.len()).sum();

					if let Some(timer) = &mut self.timer {
						timer.start_processing();
					}
				}

				Phase::Processing => {
					if self.config.is_ephemeral() {
						let ephemeral_index = self.ephemeral_index.clone().ok_or_else(|| {
							JobError::execution("Ephemeral index not initialized".to_string())
						})?;
						Self::run_ephemeral_processing_static(
							state,
							&ctx,
							ephemeral_index,
							root_path,
							volume_backend.as_ref(),
							self.config.is_volume_indexing,
						)
						.await?;
					} else {
						if self.config.mode.uses_mtime_pruning() {
							crate::service::stale::check_root(
								ctx.library(),
								self.config.location_id.unwrap(),
								root_path,
							)
							.await
							.map_err(|e| JobError::execution(e.to_string()))?;
						}
						phases::run_processing_phase(
							self.config
								.location_id
								.expect("Location ID required for persistent jobs"),
							state,
							&ctx,
							&self.config.mode,
							root_path,
							volume_backend.as_ref(),
							&self.config.rule_toggles,
							presence.as_mut(),
						)
						.await?;

						self.db_operations.1 += state.entry_batches.len() as u64 * 100;
					}
				}

				Phase::Aggregation => {
					if !self.config.is_ephemeral() {
						phases::run_aggregation_phase(
							self.config
								.location_id
								.expect("Location ID required for persistent jobs"),
							state,
							&ctx,
						)
						.await?;
					} else {
						ctx.log("Skipping aggregation and content phases for ephemeral job (content kind identified by extension)");
						state.phase = Phase::Complete;
						continue;
					}

					if let Some(timer) = &mut self.timer {
						timer.start_content();
					}
				}

				Phase::ContentIdentification => {
					if *self.config.mode.inner_mode() >= IndexMode::Content {
						if self.config.is_ephemeral() {
							ctx.log("Skipping content identification for ephemeral job");
							state.phase = Phase::Complete;
							continue;
						} else {
							let library_id = ctx.library().id();
							phases::run_content_phase(
								state,
								&ctx,
								library_id,
								volume_backend.as_ref(),
							)
							.await?;
							self.db_operations.1 += state.entries_for_content.len() as u64;
						}
					} else {
						ctx.log("Skipping content identification phase (mode=Shallow)");
						state.phase = Phase::Complete;
					}
				}

				Phase::Complete => break,
			}
		}

		if let Some(presence) = &presence {
			if let Err(error) = presence.remember(ctx.library_db()).await {
				ctx.log(format!(
					"Could not save the mounts of the location: {error}"
				));
			}
		}

		let final_progress = IndexerProgress {
			phase: IndexPhase::Finalizing {
				processed: 0,
				total: 0,
			},
			current_path: "Completed".to_string(),
			total_found: state.stats,
			processing_rate: 0.0,
			estimated_remaining: None,
			scope: None,
			persistence: None,
			is_ephemeral: false,
			action_context: None,
			volume_total_capacity,
		};
		ctx.progress(Progress::generic(final_progress.to_generic_progress()));

		let metrics = if let Some(timer) = &self.timer {
			IndexerMetrics::calculate(&state.stats, timer, self.db_operations, self.batch_info)
		} else {
			IndexerMetrics::default()
		};

		ctx.log(&metrics.format_summary());

		#[cfg(feature = "ffmpeg")]
		if *self.config.mode.inner_mode() == IndexMode::Deep && !self.config.is_ephemeral() {
			use crate::ops::media::thumbnail::{ThumbnailJob, ThumbnailJobConfig};

			ctx.log("Deep mode enabled - dispatching thumbnail generation job");

			// Query entry UUIDs for this location to avoid processing all database entries
			let entry_uuids = if let Some(location_id) = self.config.location_id {
				use crate::infra::db::entities::{entry, location};

				// Find the location's entry_id (root entry)
				let db = ctx.library_db();
				let location_record = location::Entity::find()
					.filter(location::Column::Uuid.eq(location_id))
					.one(db)
					.await;

				match location_record {
					Ok(Some(loc)) => {
						if let Some(root_entry_id) = loc.entry_id {
							// Query all entry IDs that are descendants of this location's root entry
							// using the entry_closure table
							let entry_ids_result: Result<Vec<i32>, _> = db
								.query_all_raw(Statement::from_sql_and_values(
									sea_orm::DbBackend::Sqlite,
									"SELECT descendant_id FROM entry_closure WHERE ancestor_id = ?",
									vec![root_entry_id.into()],
								))
								.await
								.map(|rows| {
									rows.iter()
										.filter_map(|row| row.try_get_by_index::<i32>(0).ok())
										.collect()
								});

							match entry_ids_result {
								Ok(entry_ids) => {
									if entry_ids.is_empty() {
										ctx.log(
											"No entries found in location for thumbnail generation",
										);
										None
									} else {
										// Now get the UUIDs for these entry IDs
										let entries_result = entry::Entity::find()
											.filter(entry::Column::Id.is_in(entry_ids))
											.all(db)
											.await;

										match entries_result {
											Ok(entry_models) => {
												let uuids: Vec<Uuid> = entry_models
													.into_iter()
													.filter_map(|e| e.uuid)
													.collect();

												if !uuids.is_empty() {
													ctx.log(format!(
														"Found {} entries in location {} for thumbnail generation",
														uuids.len(),
														location_id
													));
													Some(uuids)
												} else {
													ctx.log("No entry UUIDs found in location for thumbnail generation");
													None
												}
											}
											Err(e) => {
												ctx.add_warning(format!(
													"Failed to query entry UUIDs for location: {}",
													e
												));
												None
											}
										}
									}
								}
								Err(e) => {
									ctx.log(format!(
										"Warning: Failed to query entry closure for location: {}",
										e
									));
									None
								}
							}
						} else {
							ctx.log("Location has no root entry, skipping thumbnail generation");
							None
						}
					}
					Ok(None) => {
						ctx.add_warning(format!(
							"Location {} not found, dispatching thumbnail job for all entries",
							location_id
						));
						None
					}
					Err(e) => {
						ctx.log(format!(
							"Warning: Failed to query location: {}, dispatching thumbnail job for all entries",
							e
						));
						None
					}
				}
			} else {
				ctx.log("No location_id in config, dispatching thumbnail job for all entries");
				None
			};

			let mut thumbnail_config = ThumbnailJobConfig::default();
			// Inherit background flag from the indexer job
			thumbnail_config.run_in_background = self.config.run_in_background;

			let mut thumbnail_job = if let Some(uuids) = entry_uuids {
				ThumbnailJob::for_entries(uuids, thumbnail_config)
			} else {
				ThumbnailJob::new(thumbnail_config)
			};
			if let Some(location_id) = self.config.location_id {
				thumbnail_job = thumbnail_job.for_location(location_id);
			}

			match ctx.library().jobs().dispatch(thumbnail_job).await {
				Ok(_handle) => {
					ctx.log("Successfully dispatched thumbnail generation job");
				}
				Err(e) => {
					ctx.add_warning(format!("Failed to dispatch thumbnail job: {}", e));
				}
			}
		}

		Ok(IndexerOutput {
			location_id: self.config.location_id,
			stats: state.stats,
			duration: state.started_at.elapsed(),
			errors: state.errors.clone(),
			metrics: Some(metrics),
			ephemeral_results: if self.config.is_ephemeral() {
				self.ephemeral_index.clone()
			} else {
				None
			},
		})
	}
}

/// Presence of the disk under the root folder of a location, whatever part of it is indexed.
async fn location_presence(ctx: &JobContext<'_>, id: Uuid) -> JobResult<super::presence::Presence> {
	let location = entities::location::Entity::find()
		.filter(entities::location::Column::Uuid.eq(id))
		.one(ctx.library_db())
		.await?
		.ok_or_else(|| JobError::execution("Location not found"))?;
	let entry_id = location
		.entry_id
		.ok_or_else(|| JobError::execution("Location has no entry_id"))?;
	let root = PathResolver::get_directory_path(ctx.library_db(), entry_id).await?;
	match super::presence::Presence::check(ctx.library(), id, Path::new(&root)).await {
		Ok(presence) => Ok(presence),
		Err(error) => Err(disk_left(ctx, id, error).await),
	}
}

/// Ends a job whose disk is not there. The recovery service takes the location from here.
async fn disk_left(ctx: &JobContext<'_>, id: Uuid, error: anyhow::Error) -> JobError {
	if error.is::<super::presence::Unavailable>() {
		crate::service::stale::disk_left(ctx.library(), id).await;
	}
	JobError::execution(error)
}

// JobHandler trait implementation
impl IndexerJob {
	/// Reconcile scan-time v4 UUIDs with persistent entries in the background.
	///
	/// Runs after ephemeral indexing completes (or a snapshot is restored) so
	/// browsing a managed path surfaces stable persistent UUIDs instead of
	/// orphans. Spawned as a task because the extraction queries the library
	/// database and must never block job completion; tag/sidebar updates arrive
	/// via the ResourceChanged events emitted for swapped UUIDs.
	fn spawn_uuid_reconciliation(library: &Library, root: PathBuf) {
		let library_id = library.id();
		let conn = library.db().conn().clone();
		let event_bus = library.event_bus().clone();
		let cache = library.core_context().ephemeral_cache().clone();

		tokio::spawn(async move {
			let overlay =
				match super::ephemeral::extract_persistent_uuids_for_path(&conn, &root).await {
					Ok(overlay) => overlay,
					Err(e) => {
						tracing::warn!("UUID reconciliation skipped for {}: {}", root.display(), e);
						return;
					}
				};

			let result = cache
				.reconcile_with_persistent(library_id, &root, overlay)
				.await;

			if result.stats.uuid_changed == 0 {
				return;
			}

			tracing::info!(
				"Reconciled {} ephemeral UUIDs ({} matched, {} orphans) for {}",
				result.stats.uuid_changed,
				result.stats.matched,
				result.stats.orphans_detected,
				root.display()
			);

			let mut persistent_files = Vec::new();
			for chunk in result.changes.chunks(250) {
				let ids: Vec<_> = chunk.iter().map(|(_, _, uuid)| *uuid).collect();
				match crate::domain::file::File::from_entry_uuids(&conn, &ids).await {
					Ok(files) => persistent_files.extend(files),
					Err(error) => {
						tracing::warn!(%error, "Could not load metadata for reconciled UUIDs")
					}
				}
			}

			let index = cache.get_global_index();
			let index_guard = index.read().await;
			super::ephemeral::emit_uuid_reconciled_events(
				&event_bus,
				&index_guard,
				&result.changes,
				&persistent_files,
			);
		});
	}
}

#[async_trait::async_trait]
impl JobHandler for IndexerJob {
	type Output = IndexerOutput;

	async fn run(&mut self, ctx: JobContext<'_>) -> JobResult<Self::Output> {
		if let Some(id) = self
			.config
			.location_id
			.filter(|_| !self.config.is_ephemeral() && !self.config.is_volume_indexing)
		{
			use entities::location;
			if let Some(loc) = location::Entity::find()
				.filter(location::Column::Uuid.eq(id))
				.one(ctx.library_db())
				.await
				.map_err(|e| JobError::execution(e.to_string()))?
			{
				if let Some(rules) = crate::domain::location::JobPolicies::indexing_rules(
					loc.job_policies.as_deref(),
				) {
					self.config.rule_toggles = rules;
				}
			}
		}
		if self.timer.is_none() {
			self.timer = Some(PhaseTimer::new());
		}

		if self.config.is_ephemeral() && self.ephemeral_index.is_none() {
			// Try to load from snapshot first
			let cache = ctx.library().core_context().ephemeral_cache();
			let snapshot_loaded = if let Some(local_path) = self.config.path.as_local_path() {
				match cache.try_load_snapshot_or_create(local_path).await {
					Ok(true) => {
						ctx.log(format!(
							"Loaded ephemeral index from snapshot for: {}",
							local_path.display()
						));
						true
					}
					Ok(false) => {
						ctx.log("No snapshot found, will perform full index");
						false
					}
					Err(e) => {
						ctx.log(format!(
							"Failed to load snapshot, will perform full index: {}",
							e
						));
						false
					}
				}
			} else {
				false
			};

			// A loaded snapshot, or a path the cache already indexed, lives in the
			// cache's global index; without it the processing phase has no index.
			if snapshot_loaded {
				self.ephemeral_index = Some(cache.get_global_index());
			} else {
				let index = EphemeralIndex::new().map_err(|e| {
					JobError::Other(format!("Failed to create ephemeral index: {}", e))
				})?;
				self.ephemeral_index = Some(Arc::new(RwLock::new(index)));
				ctx.log("Initialized ephemeral index for non-persistent job");
			}
		}

		let attempt = if let Some(id) = self
			.config
			.location_id
			.filter(|_| !self.config.is_ephemeral() && !self.config.is_volume_indexing)
		{
			crate::ops::locations::history::begin(ctx.library_db(), id, ctx.id().to_string()).await
		} else {
			None
		};
		let result = self.run_job_phases(&ctx).await;
		if let Some(row) = attempt {
			let (status, files) = match &result {
				Ok(out) if out.errors.is_empty() && out.stats.errors == 0 => {
					("completed", Some(out.stats.files as i64))
				}
				Ok(out) => ("partial", Some(out.stats.files as i64)),
				Err(e) if e.is_interrupted() => ("interrupted", None),
				Err(_) => ("failed", None),
			};
			crate::ops::locations::history::finish(ctx.library_db(), row, status, files).await;
		}

		// Mark ephemeral indexing complete even on failure to prevent the indexing
		// flag from being stuck forever. Without this, a failed ephemeral job would
		// block all future indexing attempts for that path until app restart.
		if self.config.is_ephemeral() {
			if let Some(local_path) = self.config.path.as_local_path() {
				ctx.library()
					.core_context()
					.ephemeral_cache()
					// A failed recursive walk is partial, so it must not claim
					// coverage of (and subsume) the paths beneath it.
					.mark_indexing_complete(
						local_path,
						if result.is_ok() {
							self.config.scope
						} else {
							IndexScope::Current
						},
					);
				match &result {
					Ok(_) => {
						ctx.log(format!(
							"Marked ephemeral indexing complete for: {}",
							local_path.display()
						));

						// Save snapshot for fast restoration next time
						if let Err(e) = ctx
							.library()
							.core_context()
							.ephemeral_cache()
							.save_snapshot(local_path)
							.await
						{
							ctx.log(format!(
								"Warning: Failed to save snapshot for {}: {}",
								local_path.display(),
								e
							));
						} else {
							ctx.log(format!("Saved snapshot for: {}", local_path.display()));
						}

						// Automatically add filesystem watch for successfully indexed ephemeral paths
						// This enables real-time updates when files change in browsed directories
						if let Some(watcher) = ctx.library().core_context().get_fs_watcher().await {
							if let Err(e) = watcher.watch_ephemeral(local_path.to_path_buf()).await
							{
								ctx.add_warning(format!(
									"Failed to add ephemeral watch for {}: {}",
									local_path.display(),
									e
								));
							} else {
								ctx.log(format!(
									"Added ephemeral watch for: {}",
									local_path.display()
								));
							}
						}

						// Swap scan-time v4 UUIDs for persistent identities where the
						// browsed path overlaps an indexed location.
						Self::spawn_uuid_reconciliation(ctx.library(), local_path.to_path_buf());
					}
					Err(e) => ctx.log(format!(
						"Marked ephemeral indexing complete (job failed: {}) for: {}",
						e,
						local_path.display()
					)),
				}
			}
		}

		result
	}

	async fn on_resume(&mut self, ctx: &JobContext<'_>) -> JobResult {
		if self.config.mode.uses_mtime_pruning() {
			// A paused walk cannot vouch for names observed before the interruption.
			self.state = Some(IndexerState::new(&self.config.path));
		}
		if let Some(state) = &self.state {
			ctx.log(format!("Resuming indexer in {:?} phase", state.phase));
			ctx.log(format!(
				"Progress: {} files, {} dirs, {} errors so far",
				state.stats.files, state.stats.dirs, state.stats.errors
			));

			self.timer = Some(PhaseTimer::new());
		} else {
			self.state = Some(IndexerState::new(&self.config.path));
		}
		Ok(())
	}

	async fn on_pause(&mut self, ctx: &JobContext<'_>) -> JobResult {
		ctx.log("Pausing indexer job");
		Ok(())
	}

	async fn on_cancel(&mut self, ctx: &JobContext<'_>) -> JobResult {
		ctx.log("Cancelling indexer job");
		if let Some(state) = &self.state {
			ctx.log(format!(
				"Final stats: {} files, {} dirs indexed before cancellation",
				state.stats.files, state.stats.dirs
			));
		}
		Ok(())
	}

	fn is_resuming(&self) -> bool {
		self.state.is_some()
	}
}

impl IndexerJob {
	pub fn new(config: IndexerJobConfig) -> Self {
		Self {
			config,
			state: None,
			ephemeral_index: None,
			timer: None,
			db_operations: (0, 0),
			batch_info: (0, 0),
		}
	}

	pub fn from_location(location_id: Uuid, root_path: WingPath, mode: IndexMode) -> Self {
		Self::new(IndexerJobConfig::new(location_id, root_path, mode))
	}

	pub fn shallow(location_id: Uuid, root_path: WingPath) -> Self {
		Self::from_location(location_id, root_path, IndexMode::Shallow)
	}

	pub fn with_content(location_id: Uuid, root_path: WingPath) -> Self {
		Self::from_location(location_id, root_path, IndexMode::Content)
	}

	pub fn deep(location_id: Uuid, root_path: WingPath) -> Self {
		Self::from_location(location_id, root_path, IndexMode::Deep)
	}

	pub fn ui_navigation(location_id: Uuid, path: WingPath) -> Self {
		Self::new(IndexerJobConfig::ui_navigation(location_id, path))
	}

	/// Sets the ephemeral index storage that the job will use.
	///
	/// This must be called before dispatching ephemeral jobs. It allows external code
	/// (like the ephemeral cache manager) to maintain a reference to the same storage
	/// the job uses, enabling direct access to indexing results without job-to-caller
	/// communication overhead.
	pub fn set_ephemeral_index(&mut self, index: Arc<RwLock<EphemeralIndex>>) {
		self.ephemeral_index = Some(index);
	}

	pub fn ephemeral_browse(path: WingPath, scope: IndexScope, is_volume: bool) -> Self {
		Self::new(IndexerJobConfig::ephemeral_browse(path, scope, is_volume))
	}

	async fn run_current_scope_discovery_static(
		state: &mut IndexerState,
		ctx: &JobContext<'_>,
		root_path: &std::path::Path,
	) -> JobResult<()> {
		use super::database_storage::DatabaseStorage;
		use super::state::{DirEntry, EntryKind};
		use tokio::fs;

		let mut entries = fs::read_dir(root_path)
			.await
			.map_err(|e| JobError::execution(format!("Failed to read directory: {}", e)))?;

		while let Some(entry) = entries
			.next_entry()
			.await
			.map_err(|e| JobError::execution(format!("Failed to read directory entry: {}", e)))?
		{
			let path = entry.path();
			let metadata = entry
				.metadata()
				.await
				.map_err(|e| JobError::execution(format!("Failed to read metadata: {}", e)))?;

			let entry_kind = if metadata.is_dir() {
				EntryKind::Directory
			} else if metadata.is_symlink() {
				EntryKind::Symlink
			} else {
				EntryKind::File
			};

			let dir_entry = DirEntry {
				path: path.clone(),
				kind: entry_kind,
				size: metadata.len(),
				modified: metadata.modified().ok(),
				created: metadata.created().ok(),
				inode: DatabaseStorage::get_inode(&path, &metadata),
			};

			state.pending_entries.push(dir_entry);
			state.items_since_last_update += 1;

			match entry_kind {
				EntryKind::File => state.stats.files += 1,
				EntryKind::Directory => state.stats.dirs += 1,
				EntryKind::Symlink => state.stats.symlinks += 1,
			}
		}

		if !state.pending_entries.is_empty() {
			let batch = state.create_batch();
			state.entry_batches.push(batch);
		}

		state.phase = Phase::Processing;
		ctx.log(format!(
			"Current scope discovery complete: {} entries found",
			state.stats.files + state.stats.dirs
		));

		Ok(())
	}

	async fn run_ephemeral_processing_static(
		state: &mut IndexerState,
		ctx: &JobContext<'_>,
		ephemeral_index: Arc<RwLock<EphemeralIndex>>,
		root_path: &Path,
		_volume_backend: Option<&Arc<dyn crate::volume::VolumeBackend>>,
		is_volume_indexing: bool,
	) -> JobResult<()> {
		use super::database_storage::{is_hidden_path, EntryMetadata};
		use crate::domain::File;

		ctx.log("Starting ephemeral processing");

		let event_bus = ctx.library().event_bus().clone();
		let total_batches = state.entry_batches.len();
		let mut batch_number = 0;

		while let Some(batch) = state.entry_batches.pop() {
			ctx.check_interrupt().await?;

			batch_number += 1;

			// Emit progress
			let indexer_progress = IndexerProgress {
				phase: IndexPhase::Processing {
					batch: batch_number,
					total_batches,
				},
				current_path: format!("Batch {}/{}", batch_number, total_batches),
				total_found: state.stats,
				processing_rate: state.calculate_rate(),
				estimated_remaining: state.estimate_remaining(),
				scope: None,
				persistence: None,
				is_ephemeral: false,
				action_context: None,
				volume_total_capacity: state.volume_total_capacity,
			};
			ctx.progress(Progress::generic(indexer_progress.to_generic_progress()));

			// Convert DirEntry to (PathBuf, Option<Uuid>, EntryMetadata) tuples
			// For volume indexing, pass None to skip UUID generation (lazy generation on access)
			// For directory browsing, generate UUIDs upfront (needed for events)
			let entries_with_metadata: Vec<(PathBuf, Option<Uuid>, EntryMetadata)> = batch
				.iter()
				.map(|entry| {
					// Only generate UUID for directory browsing (needs events)
					let uuid = if !is_volume_indexing {
						Some(Uuid::new_v4())
					} else {
						None
					};

					let metadata = EntryMetadata {
						path: entry.path.clone(),
						kind: entry.kind,
						size: entry.size,
						modified: entry.modified,
						accessed: None,
						created: entry.created,
						inode: entry.inode,
						permissions: None,
						is_hidden: is_hidden_path(&entry.path),
					};
					(entry.path.clone(), uuid, metadata)
				})
				.collect();

			// Batch add to index - use spawn_blocking for CPU-intensive work
			// This allows the task to be interrupted even during blocking operations
			let index_clone = ephemeral_index.clone();
			let entries_clone = entries_with_metadata.clone();
			let library_id = ctx.library().id();
			let (content_kinds, uuid_map) = tokio::task::spawn_blocking(move || {
				let rt = tokio::runtime::Handle::current();
				let mut index = rt.block_on(index_clone.write());
				let paths: Vec<_> = entries_clone
					.iter()
					.filter_map(|(path, uuid, _)| uuid.map(|_| path.clone()))
					.collect();
				let content_kinds = index.add_entries_batch(entries_clone)?;
				// Claim UUIDs for the scanning library before emitting UI events.
				// Otherwise a second library can inherit the first library's v4.
				let uuids = paths
					.into_iter()
					.map(|path| {
						let uuid = index.get_or_assign_uuid_scoped(library_id, &path);
						(path, uuid)
					})
					.collect::<std::collections::HashMap<_, _>>();
				Ok::<_, std::io::Error>((content_kinds, uuids))
			})
			.await
			.map_err(|e| JobError::execution(format!("Failed to add entries to index: {}", e)))??;

			// Only emit file events for directory browsing, not volume indexing
			// Volume indexing only needs job progress events (emitted above)
			// Directory browsing needs ResourceChangedBatch events to populate UI
			if !is_volume_indexing {
				// Build event files using the UUID map (no lock acquisitions)
				let files_for_event: Vec<File> = batch
					.iter()
					.zip(content_kinds.iter())
					.filter_map(|(entry, content_kind_opt)| {
						let content_kind = (*content_kind_opt)?;

						// Skip hidden files from events
						let is_hidden = is_hidden_path(&entry.path);

						if is_hidden {
							return None;
						}

						// Get UUID from our map (no lock acquisition needed!)
						let uuid = *uuid_map.get(&entry.path)?;

						let metadata = EntryMetadata::from(entry.clone());
						let mut file = File::from_ephemeral(
							uuid,
							&metadata,
							crate::domain::addressing::WingPath::local(entry.path.clone()),
						);
						file.content_kind = content_kind;
						Some(file)
					})
					.collect();

				// Emit single ResourceChangedBatch event for entire batch
				if !files_for_event.is_empty() {
					event_bus.emit(crate::infra::event::Event::ResourceChangedBatch {
						resource_type: "file".to_string(),
						resources: serde_json::to_value(&files_for_event).unwrap_or_default(),
						metadata: Some(crate::infra::event::ResourceMetadata {
							no_merge_fields: vec![],
							alternate_ids: vec![],
							affected_paths: files_for_event
								.iter()
								.map(|f| f.wing_path.clone())
								.collect(),
						}),
					});
				}
			}
		}

		state.phase = Phase::Complete;

		ctx.log("Ephemeral processing complete");
		Ok(())
	}
}

/// Job output with comprehensive results
#[derive(Debug, Serialize, Deserialize)]
pub struct IndexerOutput {
	pub location_id: Option<Uuid>,
	pub stats: IndexerStats,
	pub duration: Duration,
	pub errors: Vec<IndexError>,
	pub metrics: Option<IndexerMetrics>,
	#[serde(skip)]
	pub ephemeral_results: Option<Arc<RwLock<EphemeralIndex>>>,
}

impl From<IndexerOutput> for JobOutput {
	fn from(output: IndexerOutput) -> Self {
		JobOutput::Indexed {
			stats: output.stats,
			metrics: output.metrics.unwrap_or_default(),
		}
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn private_ephemeral_output_never_reuses_a_persistent_walk() {
		let path = WingPath::local("/project");
		let persisted =
			IndexerJob::from_location(uuid::Uuid::new_v4(), path.clone(), IndexMode::Shallow);
		assert_eq!(persisted.dedup_key(), Some(path.display()));
		let mut scan =
			IndexerJob::new(IndexerJobConfig::complete_scan(path, IndexScope::Recursive));
		scan.set_ephemeral_index(Arc::new(RwLock::new(EphemeralIndex::new().unwrap())));
		assert_eq!(scan.dedup_key(), None);
	}

	#[test]
	fn complete_scan_is_ephemeral_without_rules() {
		let path = WingPath::local("/project");
		let config = IndexerJobConfig::complete_scan(path.clone(), IndexScope::Recursive);
		let toggles = &config.rule_toggles;

		assert!(config.is_ephemeral());
		assert_eq!(config.scope, IndexScope::Recursive);
		assert_eq!(config.max_depth, None);
		assert!(!config.is_volume_indexing);
		assert!(
			!(toggles.no_system_files
				|| toggles.no_hidden
				|| toggles.no_git
				|| toggles.gitignore
				|| toggles.only_images
				|| toggles.no_dev_dirs)
		);

		let browse = IndexerJobConfig::ephemeral_browse(path, IndexScope::Current, false);
		assert!(browse.rule_toggles.no_dev_dirs && browse.rule_toggles.gitignore);
	}
}
