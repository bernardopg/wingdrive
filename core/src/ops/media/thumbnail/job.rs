//! Thumbnail generation job implementation

use crate::{
	domain::ContentKind,
	infra::{db::begin_write, job::prelude::*},
	ops::{
		media::{formats, request_key, source},
		sidecar::types::{SidecarKind, SidecarStatus, SidecarVariant},
	},
};
use futures::StreamExt;
use serde::{Deserialize, Serialize};
use std::time::Duration;
use uuid::Uuid;

use super::{
	config::{ThumbnailVariantConfig, ThumbnailVariants},
	error::{ThumbnailError, ThumbnailResult},
	generator::ThumbnailGenerator,
	state::{ThumbnailEntry, ThumbnailPhase, ThumbnailState, ThumbnailStats},
};

/// What one generation may need while a decode is in flight. A 4K video frame
/// and the decoder's reference frames fit inside this; an image is far smaller.
const DECODE_BUDGET: u64 = 1024 * 1024 * 1024;

/// Concurrent generations: the configured limit, lowered to what free memory
/// covers, and never below one so the job always progresses.
///
/// Cores alone are the wrong bound on a host whose memory is already spoken
/// for: a ZFS box hands its ARC nearly all RAM, and a burst of decodes there
/// gets the daemon OOM-killed rather than slowed. Ported from upstream
/// Spacedrive `4d18db0ab`.
fn decode_workers(max_concurrent: usize, available_memory: u64) -> usize {
	let by_memory = usize::try_from(available_memory / DECODE_BUDGET).unwrap_or(usize::MAX);
	max_concurrent.min(by_memory).max(1)
}

/// Memory free right now, in bytes.
///
/// Reads as 0 when the platform cannot report memory, so decoding falls back to
/// a single worker instead of trusting an unknown budget.
fn available_memory() -> u64 {
	use sysinfo::{MemoryRefreshKind, RefreshKind, System};

	let Ok(mut system) = System::new_with_specifics(
		RefreshKind::nothing().with_memory(MemoryRefreshKind::nothing().with_ram()),
	) else {
		return 0;
	};
	system.refresh_memory();
	system.available_memory()
}

/// Configuration for thumbnail generation job
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ThumbnailJobConfig {
	/// Whether to regenerate existing thumbnails
	pub regenerate: bool,

	/// Batch size for processing
	pub batch_size: usize,

	/// Maximum concurrent thumbnail generations
	pub max_concurrent: usize,

	/// Whether to run this job in the background (not persisted to database, no UI updates)
	#[serde(default)]
	pub run_in_background: bool,
	// Keep this field last because older MessagePack checkpoints omitted it.
	#[serde(default = "ThumbnailVariants::defaults")]
	pub variants: Vec<ThumbnailVariantConfig>,
}

impl Default for ThumbnailJobConfig {
	fn default() -> Self {
		Self {
			variants: ThumbnailVariants::defaults(),
			regenerate: false,
			batch_size: 50,
			max_concurrent: 4,
			run_in_background: false,
		}
	}
}

impl ThumbnailJobConfig {
	/// Create a config with all standard variants
	pub fn all_variants() -> Self {
		Self {
			variants: ThumbnailVariants::all(),
			..Default::default()
		}
	}

	/// Create a config with specific variants
	pub fn with_variants(variants: Vec<ThumbnailVariantConfig>) -> Self {
		Self {
			variants,
			..Default::default()
		}
	}

	/// Create a config from legacy size list (for backward compatibility)
	pub fn from_sizes(sizes: Vec<u32>) -> Self {
		let variants = sizes
			.into_iter()
			.filter_map(|size| ThumbnailVariants::from_size(size))
			.collect();
		Self {
			variants,
			..Default::default()
		}
	}
}

/// Progress information for thumbnail generation
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ThumbnailProgress {
	pub phase: ThumbnailPhase,
	pub generated_count: u64,
	pub skipped_count: u64,
	pub error_count: u64,
	pub total_count: u64,
	pub current_file: Option<String>,
	pub estimated_time_remaining: Option<Duration>,
}

impl JobProgress for ThumbnailProgress {}

/// Where the bytes of a file come from.
enum Source {
	Local {
		path: std::path::PathBuf,
		extension: Option<String>,
	},
	Cloud,
}

/// Thumbnail generation job
#[derive(Debug, Serialize, Job)]
pub struct ThumbnailJob {
	/// Entry IDs to process for thumbnails (if None, process all suitable entries)
	pub entry_ids: Option<Vec<Uuid>>,

	/// Job configuration
	pub config: ThumbnailJobConfig,

	/// Location whose entries this job covers, when dispatched for one
	pub location_id: Option<Uuid>,

	state: Option<ThumbnailState>,
}

impl<'de> Deserialize<'de> for ThumbnailJob {
	fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
		#[derive(Deserialize)]
		#[serde(untagged)]
		enum LocationOrState {
			Location(Uuid),
			State(Box<ThumbnailState>),
		}

		#[derive(Deserialize)]
		struct Checkpoint {
			entry_ids: Option<Vec<Uuid>>,
			config: ThumbnailJobConfig,
			#[serde(default, rename = "location_id")]
			location_or_state: Option<LocationOrState>,
			#[serde(default)]
			state: Option<ThumbnailState>,
		}

		let checkpoint = Checkpoint::deserialize(deserializer)?;
		// In older positional checkpoints, state occupied the third field when location was absent.
		let (location_id, state) = match checkpoint.location_or_state {
			Some(LocationOrState::Location(id)) => (Some(id), checkpoint.state),
			Some(LocationOrState::State(state)) => (None, Some(*state)),
			None => (None, checkpoint.state),
		};
		Ok(Self {
			entry_ids: checkpoint.entry_ids,
			config: checkpoint.config,
			location_id,
			state,
		})
	}
}

impl Job for ThumbnailJob {
	const NAME: &'static str = "thumbnail_generation";
	const RESUMABLE: bool = true;
	const DESCRIPTION: Option<&'static str> = Some("Generate thumbnails for media files");

	fn location_scope(&self) -> Option<Uuid> {
		self.location_id
	}
}

impl crate::infra::job::traits::DynJob for ThumbnailJob {
	fn job_name(&self) -> &'static str {
		Self::NAME
	}

	fn should_persist(&self) -> bool {
		!self.config.run_in_background
	}

	fn dedup_key(&self) -> Option<String> {
		let files = self.entry_ids.as_deref();
		request_key(&SidecarKind::Thumb, files, &self.config)
	}
}

/// Output from thumbnail generation job
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ThumbnailOutput {
	pub stats: ThumbnailStats,
	pub duration: Duration,
	pub errors: Vec<String>,
}

impl From<ThumbnailOutput> for JobOutput {
	fn from(output: ThumbnailOutput) -> Self {
		JobOutput::ThumbnailGeneration {
			generated_count: output.stats.generated_count,
			skipped_count: output.stats.skipped_count,
			error_count: output.stats.error_count,
			missing_count: output.stats.missing_count,
			total_size_bytes: output.stats.thumbnails_size_bytes,
		}
	}
}

#[async_trait::async_trait]
impl JobHandler for ThumbnailJob {
	type Output = ThumbnailOutput;

	async fn run(&mut self, ctx: JobContext<'_>) -> JobResult<Self::Output> {
		// Derived data has no size estimate up front, so guard on headroom: a full
		// library volume otherwise fails after writing thousands of files.
		if let Err(error) = crate::infra::fs::free_space::ensure_headroom(ctx.library().path()) {
			return Err(JobError::execution(format!(
				"Cannot generate thumbnails: {error}"
			)));
		}
		// Initialize or restore state
		{
			let _state = self.get_or_create_state(&ctx).await?;
		}

		// Run each phase sequentially
		// Discovery phase
		if self.state.as_ref().unwrap().phase == ThumbnailPhase::Discovery {
			Self::run_discovery_phase_static(
				&self.config,
				&self.entry_ids,
				self.state.as_mut().unwrap(),
				&ctx,
			)
			.await?;
		}

		// Processing phase
		if self.state.as_ref().unwrap().phase == ThumbnailPhase::Processing {
			Self::run_processing_phase_static(&self.config, self.state.as_mut().unwrap(), &ctx)
				.await?;
		}

		// Cleanup phase
		if self.state.as_ref().unwrap().phase == ThumbnailPhase::Cleanup {
			Self::run_cleanup_phase_static(self.state.as_mut().unwrap(), &ctx).await?;
		}

		// Mark as complete and return results
		let state = self.state.as_mut().unwrap();
		state.phase = ThumbnailPhase::Complete;

		Ok(ThumbnailOutput {
			stats: state.stats.clone(),
			duration: state.started_at.elapsed(),
			errors: state.errors.clone(),
		})
	}

	async fn on_resume(&mut self, ctx: &JobContext<'_>) -> JobResult {
		if let Some(state) = &self.state {
			ctx.log(format!("Resuming thumbnail job in {:?} phase", state.phase));
			ctx.log(format!(
				"Progress: {} generated, {} skipped, {} errors",
				state.stats.generated_count, state.stats.skipped_count, state.stats.error_count
			));
		}
		Ok(())
	}
}

impl ThumbnailJob {
	/// Create a new thumbnail job for all suitable entries
	pub fn new(config: ThumbnailJobConfig) -> Self {
		Self {
			entry_ids: None,
			config,
			location_id: None,
			state: None,
		}
	}

	/// Create a thumbnail job for specific entry IDs
	pub fn for_entries(entry_ids: Vec<Uuid>, config: ThumbnailJobConfig) -> Self {
		Self {
			entry_ids: Some(entry_ids),
			config,
			location_id: None,
			state: None,
		}
	}

	/// Mark the job as covering one location's entries
	pub fn for_location(mut self, location_id: Uuid) -> Self {
		self.location_id = Some(location_id);
		self
	}

	/// Create a thumbnail job with default configuration
	pub fn with_defaults() -> Self {
		Self::new(ThumbnailJobConfig::default())
	}

	/// Get or create the job state
	async fn get_or_create_state(
		&mut self,
		ctx: &JobContext<'_>,
	) -> JobResult<&mut ThumbnailState> {
		if self.state.is_none() {
			ctx.log("Initializing new thumbnail generation state");
			self.state = Some(ThumbnailState::new());
		}
		Ok(self.state.as_mut().unwrap())
	}

	/// Discovery phase: Find entries that need thumbnails
	async fn run_discovery_phase_static(
		config: &ThumbnailJobConfig,
		entry_ids: &Option<Vec<Uuid>>,
		state: &mut ThumbnailState,
		ctx: &JobContext<'_>,
	) -> JobResult<()> {
		ctx.progress(Progress::indeterminate(
			"Discovering files for thumbnail generation",
		));
		ctx.log("Starting thumbnail discovery phase");

		use crate::infra::db::entities::{content_identity, entry};
		use sea_orm::{ColumnTrait, EntityTrait, QueryFilter, QueryOrder, QuerySelect};

		let library = ctx.library();
		let db = library.db().conn();

		let mut results = Vec::new();
		for ids in source::parts(entry_ids.as_deref()) {
			// 0 = File
			let mut query = entry::Entity::find()
				.find_also_related(content_identity::Entity)
				.filter(content_identity::Column::Uuid.is_not_null())
				.filter(entry::Column::Kind.eq(0));
			if let Some(ids) = ids {
				query = query.filter(entry::Column::Uuid.is_in(ids.iter().copied()));
			}
			results.extend(
				query
					.all(db)
					.await
					.map_err(|e| JobError::execution(format!("Database query failed: {}", e)))?,
			);
		}
		results.sort_by_key(|(entry, _)| std::cmp::Reverse(entry.size));
		if let Some(ids) = entry_ids {
			state.stats.missing_count = source::count_gone(db, ids).await? as u64;
		}

		ctx.log(format!(
			"Query returned {} entries with potential content",
			results.len()
		));

		// Process results and check for existing sidecars
		let sidecar_manager = library
			.core_context()
			.get_sidecar_manager()
			.await
			.ok_or_else(|| JobError::execution("SidecarManager not available"))?;

		let outdated = sidecar_manager
			.outdated(library, &SidecarKind::Thumb)
			.await
			.map_err(|e| JobError::execution(format!("Cannot read sidecar records: {e}")))?;

		let formats = formats::of(&SidecarKind::Thumb)
			.ok_or_else(|| JobError::execution("This build makes no thumbnails"))?;
		let mut skipped_no_content = 0;
		let mut skipped_no_uuid = 0;

		for (entry_model, content_opt) in results {
			let content = match content_opt {
				Some(c) => c,
				None => {
					skipped_no_content += 1;
					continue;
				}
			};

			// Skip if content doesn't have a UUID yet
			let content_uuid = match content.uuid {
				Some(uuid) => uuid,
				None => {
					skipped_no_uuid += 1;
					continue;
				}
			};

			let kind = ContentKind::try_from(content.kind_id).unwrap_or(ContentKind::Unknown);
			let extension = entry_model.extension.as_deref();
			if !formats.cover(extension, kind, entry_model.size as u64) {
				state.record_skipped();
				continue;
			}

			// Get full path for this entry
			use crate::ops::indexing::PathResolver;
			let full_path = match PathResolver::get_full_path(db, entry_model.id).await {
				Ok(p) => p,
				Err(e) => {
					ctx.log(format!(
						"Failed to resolve path for entry {}: {}",
						entry_model.id, e
					));
					continue;
				}
			};

			// Check if all required sidecar variants exist
			if !config.regenerate {
				let mut all_exist = true;
				for variant_config in &config.variants {
					let name = variant_config.variant.as_str().to_string();
					if outdated.contains(&(content_uuid, name))
						|| !sidecar_manager
							.exists(
								&library.id(),
								&content_uuid,
								&SidecarKind::Thumb,
								&variant_config.variant,
								&variant_config.format(),
							)
							.await
							.unwrap_or(false)
					{
						all_exist = false;
						break;
					}
				}

				if all_exist {
					state.record_skipped();
					continue;
				}
			}

			state.pending_entries.push(ThumbnailEntry {
				entry_id: entry_model.uuid.unwrap_or_else(Uuid::new_v4),
				content_uuid,
				content_kind_id: content.kind_id,
				extension: entry_model.extension,
				file_size: entry_model.size as u64,
				relative_path: full_path.to_string_lossy().to_string(),
			});
		}

		ctx.log(format!(
			"Discovery filtering: skipped {} (no content), {} (no UUID)",
			skipped_no_content, skipped_no_uuid
		));

		state.stats.discovered_count = state.pending_entries.len() as u64;

		// Create batches for processing
		state.batches = state
			.pending_entries
			.chunks(config.batch_size)
			.map(|chunk| chunk.to_vec())
			.collect();

		state.phase = ThumbnailPhase::Processing;

		ctx.log(format!(
			"Discovery complete: {} entries found, {} batches created",
			state.stats.discovered_count,
			state.batches.len()
		));

		// Send progress update for start of processing phase
		let progress = ThumbnailProgress {
			phase: state.phase.clone(),
			generated_count: state.stats.generated_count,
			skipped_count: state.stats.skipped_count,
			error_count: state.stats.error_count,
			total_count: state.stats.discovered_count,
			current_file: None,
			estimated_time_remaining: None,
		};

		use crate::infra::job::generic_progress::ToGenericProgress;
		ctx.progress(Progress::generic(progress.to_generic_progress()));

		Ok(())
	}

	/// Processing phase: Generate thumbnails in batches
	async fn run_processing_phase_static(
		config: &ThumbnailJobConfig,
		state: &mut ThumbnailState,
		ctx: &JobContext<'_>,
	) -> JobResult<()> {
		ctx.log("Starting thumbnail processing phase");

		let batches = state.batches.clone(); // Clone to avoid borrowing issues
		let total_batches = batches.len();
		let workers = decode_workers(config.max_concurrent, available_memory());
		let sidecar_manager = ctx
			.library()
			.core_context()
			.get_sidecar_manager()
			.await
			.ok_or_else(|| JobError::execution("SidecarManager not available"))?;
		ctx.log(format!("Generating up to {workers} thumbnails at once"));

		// A job that was paused goes on with the batch after the last finished one.
		let done = state.current_batch_index;
		for (batch_idx, batch) in batches.iter().enumerate().skip(done) {
			ctx.check_interrupt().await?;

			ctx.log_debug(format!(
				"Processing batch {} of {} ({} entries)",
				batch_idx + 1,
				total_batches,
				batch.len()
			));

			// Process entries in the batch concurrently, at most `workers` at a time.
			// `buffered` keeps results in batch order for the zip below.
			let tasks: Vec<_> = batch
				.iter()
				.map(|entry| Self::generate_thumbnails_for_entry_static(entry, config, ctx))
				.collect();
			// Stop feeding the buffer first. Dropping a blocking decoder would detach it
			// with the source still open, so let just the active workers finish.
			let mut interrupted = false;
			let results: Vec<_> = futures::stream::iter(tasks)
				.take_until(async {
					ctx.interrupted().await;
					interrupted = true;
				})
				.buffered(workers)
				.collect()
				.await;
			if interrupted {
				return Err(JobError::Interrupted);
			}
			ctx.check_interrupt().await?;

			// Process results
			for (entry, result) in batch.iter().zip(results.iter()) {
				match result {
					// Another job made them first.
					Ok(Some(0)) => state.record_skipped(),
					Ok(Some(thumbnail_size)) => {
						state.record_generated(*thumbnail_size);
						ctx.log_debug(format!("Generated thumbnail for {}", entry.relative_path));
					}
					Ok(None) => {
						state.stats.missing_count += 1;
						ctx.log(format!(
							"Skipped {}: this device can read no copy of it now",
							entry.relative_path
						));
						Self::give_up(entry, config, &sidecar_manager, ctx).await;
					}
					Err(e) => {
						let error_msg = format!(
							"Failed to generate thumbnail for {}: {}",
							entry.relative_path, e
						);
						state.add_error(error_msg.clone());
						ctx.add_non_critical_error(crate::infra::job::error::JobError::execution(
							error_msg,
						));
						Self::give_up(entry, config, &sidecar_manager, ctx).await;
					}
				}
			}

			state.current_batch_index = batch_idx + 1;

			// Update progress with generic progress
			let progress = ThumbnailProgress {
				phase: state.phase.clone(),
				generated_count: state.stats.generated_count,
				skipped_count: state.stats.skipped_count,
				error_count: state.stats.error_count,
				total_count: state.stats.discovered_count,
				current_file: batch.last().map(|e| e.relative_path.clone()),
				estimated_time_remaining: None, // TODO: Calculate ETA
			};

			use crate::infra::job::generic_progress::ToGenericProgress;
			ctx.progress(Progress::generic(progress.to_generic_progress()));

			// Emit ResourceChanged events for affected Files after each batch
			if !batch.is_empty() {
				let entry_uuids: Vec<uuid::Uuid> =
					batch.iter().map(|entry| entry.entry_id).collect();

				if !entry_uuids.is_empty() {
					let library = ctx.library();
					let events = library.event_bus().clone();
					let db = std::sync::Arc::new(ctx.library_db().clone());

					let resource_manager = crate::domain::ResourceManager::new(db, events);

					// Emit events for sidecar changes (which map to files)
					// The sidecar UUIDs are in the database, and the ResourceManager
					// will map them to the affected file entries
					if let Err(e) = resource_manager
						.emit_resource_events("entry", entry_uuids)
						.await
					{
						tracing::warn!(
							"Failed to emit resource events after thumbnail batch: {}",
							e
						);
					}
				}
			}

			// Checkpoint every 10 batches
			if batch_idx % 10 == 0 {
				ctx.checkpoint().await?;
			}
		}

		state.phase = ThumbnailPhase::Cleanup;
		ctx.log("Processing phase complete");

		Ok(())
	}

	/// Cleanup phase: Remove orphaned thumbnails
	async fn run_cleanup_phase_static(
		_state: &mut ThumbnailState,
		ctx: &JobContext<'_>,
	) -> JobResult<()> {
		ctx.log("Starting cleanup phase");
		ctx.progress(Progress::indeterminate("Cleaning up orphaned thumbnails"));

		// TODO: Implement cleanup logic
		// - Find thumbnails that don't have corresponding entries
		// - Remove old thumbnails if regenerating

		ctx.log("Cleanup phase complete");
		Ok(())
	}

	/// Strip cloud URL prefix from path to get backend-relative path
	fn to_backend_path(path: &str) -> std::path::PathBuf {
		if let Some(after_scheme) = path.strip_prefix("s3://") {
			// Strip s3://bucket/ prefix to get just the key
			if let Some(slash_pos) = after_scheme.find('/') {
				let key = &after_scheme[slash_pos + 1..];
				return std::path::PathBuf::from(key);
			}
		}
		// Add support for other cloud services if needed
		// For now, return as-is for local paths
		std::path::PathBuf::from(path)
	}

	/// Check if a path is a cloud path (starts with a cloud scheme)
	fn is_cloud_path(path: &str) -> bool {
		path.starts_with("s3://")
			|| path.starts_with("gdrive://")
			|| path.starts_with("dropbox://")
			|| path.starts_with("onedrive://")
			|| path.starts_with("gcs://")
			|| path.starts_with("azblob://")
			|| path.starts_with("b2://")
			|| path.starts_with("wasabi://")
			|| path.starts_with("spaces://")
	}

	/// Tells everyone who waits for the thumbnails of a file that this job does not make them.
	async fn give_up(
		entry: &ThumbnailEntry,
		config: &ThumbnailJobConfig,
		sidecar_manager: &crate::service::sidecar_manager::SidecarManager,
		ctx: &JobContext<'_>,
	) {
		for variant in &config.variants {
			sidecar_manager
				.record_failure(
					ctx.library(),
					&entry.content_uuid,
					&SidecarKind::Thumb,
					&variant.variant,
				)
				.await;
		}
	}

	/// The file to read for an entry: a copy on this device, or else the entry itself when it is
	/// in a cloud. `None` when there is neither.
	async fn source_of(
		entry: &ThumbnailEntry,
		ctx: &JobContext<'_>,
	) -> Result<Option<Source>, sea_orm::DbErr> {
		use crate::infra::db::entities::{content_identity, entry as entries};
		use sea_orm::{ColumnTrait, EntityTrait, QueryFilter};

		let db = ctx.library_db();
		let Some(content) = content_identity::Entity::find()
			.filter(content_identity::Column::Uuid.eq(entry.content_uuid))
			.one(db)
			.await?
		else {
			return Ok(None);
		};
		let wanted = entries::Entity::find()
			.filter(entries::Column::Uuid.eq(entry.entry_id))
			.one(db)
			.await?;
		let wanted_id = wanted.as_ref().map(|wanted| wanted.id);
		let copy = source::find_for(ctx.library(), &SidecarKind::Thumb, content.id, wanted_id);
		if let Some(copy) = copy.await? {
			return Ok(Some(Source::Local {
				path: copy.path,
				extension: copy.entry.extension,
			}));
		}
		Ok(
			(wanted.is_some() && Self::is_cloud_path(&entry.relative_path))
				.then_some(Source::Cloud),
		)
	}

	/// Makes the thumbnails of a single entry and says how many bytes they have, or `None` when
	/// there is nothing to make them of.
	async fn generate_thumbnails_for_entry_static(
		entry: &ThumbnailEntry,
		config: &ThumbnailJobConfig,
		ctx: &JobContext<'_>,
	) -> ThumbnailResult<Option<u64>> {
		use super::generator::ThumbnailGenerator;
		use super::utils::ThumbnailUtils;

		// Get library and sidecar manager
		let library = ctx.library();
		let sidecar_manager = library
			.core_context()
			.get_sidecar_manager()
			.await
			.ok_or_else(|| ThumbnailError::other("SidecarManager not available"))?;

		let source = Self::source_of(entry, ctx)
			.await
			.map_err(|e| ThumbnailError::other(format!("Cannot look for the file: {e}")))?;
		let Some(source) = source else {
			return Ok(None);
		};
		let extension = match &source {
			Source::Local { extension, .. } => extension.clone(),
			Source::Cloud => entry.extension.clone(),
		};
		// FFmpeg looks into the file. The other generators go by its name.
		let generator = if entry.content_kind_id == ContentKind::Video as i32 {
			ThumbnailGenerator::for_mime_type("video/mp4")?
		} else {
			ThumbnailGenerator::for_mime_type(extension.as_deref().unwrap_or_default())?
		};

		// For cloud files, download to temp file. For local files, use direct path
		let (source_path, temp_file): (std::path::PathBuf, Option<tempfile::NamedTempFile>) =
			if let Source::Local { path, .. } = source {
				(path, None)
			} else {
				// Cloud path - need to download via volume backend
				let volume_manager = ctx.volume_manager().ok_or_else(|| {
					ThumbnailError::other("VolumeManager not available for cloud file")
				})?;

				// Parse the cloud path to get an WingPath
				use crate::domain::addressing::WingPath;
				let wdpath =
					WingPath::from_uri_with_context(&entry.relative_path, &library.core_context())
						.await
						.map_err(|e| {
							ThumbnailError::other(format!("Failed to parse cloud path: {}", e))
						})?;

				// Resolve the volume backend for this path
				let volume = volume_manager
					.resolve_volume_for_wdpath(&wdpath, &library)
					.await
					.map_err(|e| ThumbnailError::other(format!("Failed to resolve volume: {}", e)))?
					.ok_or_else(|| ThumbnailError::other("No volume found for cloud path"))?;

				let backend = volume
					.backend
					.as_ref()
					.ok_or_else(|| ThumbnailError::other("Volume has no backend"))?;

				// Get the backend-relative path (strip s3://bucket/ prefix)
				let backend_path = Self::to_backend_path(&entry.relative_path);

				// Download file content from cloud
				let file_data = backend.read(&backend_path).await.map_err(|e| {
					ThumbnailError::other(format!("Failed to read cloud file: {}", e))
				})?;

				// Write to temporary file
				let mut temp = sidecar_manager
					.scratch_file(&library.id(), extension.as_deref())
					.await
					.map_err(|e| {
						ThumbnailError::other(format!("Failed to create temp file: {}", e))
					})?;

				use std::io::Write;
				temp.write_all(&file_data).map_err(|e| {
					ThumbnailError::other(format!("Failed to write temp file: {}", e))
				})?;
				temp.flush().map_err(|e| {
					ThumbnailError::other(format!("Failed to flush temp file: {}", e))
				})?;

				let temp_path = temp.path().to_path_buf();
				ctx.log(format!(
					"Downloaded cloud file {} to temp location",
					entry.relative_path
				));

				(temp_path, Some(temp))
			};

		let mut total_thumbnail_size = 0u64;

		// Generate thumbnails for each configured variant
		for variant_config in &config.variants {
			// Validate parameters
			ThumbnailUtils::validate_thumbnail_params(variant_config.size, variant_config.quality)?;

			// Skip if thumbnail already exists (unless regenerating)
			let Some(draft) = sidecar_manager
				.begin(
					library,
					&entry.content_uuid,
					&SidecarKind::Thumb,
					&variant_config.variant,
					&variant_config.format(),
					config.regenerate,
				)
				.await
				.map_err(|e| ThumbnailError::other(format!("Failed to start: {e:#}")))?
			else {
				continue;
			};

			// Generate the thumbnail
			let thumbnail_info = generator
				.generate(
					&source_path,
					&draft.path(),
					variant_config.size,
					variant_config.quality,
				)
				.await?;
			sidecar_manager
				.publish(library, draft)
				.await
				.map_err(|e| ThumbnailError::other(format!("Failed to store: {e:#}")))?;

			total_thumbnail_size += thumbnail_info.size_bytes as u64;

			ctx.log(format!(
				"Generated {} thumbnail ({}x{}) for {} ({}KB)",
				variant_config.variant.as_str(),
				thumbnail_info.dimensions.0,
				thumbnail_info.dimensions.1,
				entry.relative_path,
				thumbnail_info.size_bytes / 1024
			));
		}

		// Extract and store media metadata (only on first variant to avoid duplicate work)
		if !config.variants.is_empty() {
			let db = library.db().conn();

			// Use content_kind_id from the entry (1=Image, 2=Video, 3=Audio)
			match entry.content_kind_id {
				1 => {
					// Image
					let media_data_uuid = Uuid::new_v5(&entry.content_uuid, b"image");
					use crate::ops::media::extract_image_metadata;
					match extract_image_metadata(&source_path, media_data_uuid).await {
						Ok(image_data) => {
							use crate::infra::db::entities::{content_identity, image_media_data};
							use sea_orm::{
								ActiveModelTrait, ColumnTrait, EntityTrait, QueryFilter, Set,
							};

							// Both writes or none: a cancel can drop this job between them, and
							// a row without its link would stay in the way of the next job.
							let Ok(txn) = begin_write(db).await else {
								// The thumbnails are stored.
								return Ok(Some(total_thumbnail_size));
							};
							// Insert image media data
							if let Ok(inserted) = image_data.insert(&txn).await {
								// Update content identity with FK
								if let Ok(Some(content)) = content_identity::Entity::find()
									.filter(content_identity::Column::Uuid.eq(entry.content_uuid))
									.one(&txn)
									.await
								{
									let mut active: content_identity::ActiveModel = content.into();
									active.image_media_data_id = Set(Some(inserted.id));
									let _ = active.update(&txn).await;
									let _ = txn.commit().await;

									ctx.log(format!(
										"Extracted image metadata for {}",
										entry.relative_path
									));
								}
							}
						}
						Err(e) => {
							ctx.log(format!("Failed to extract image metadata: {}", e));
						}
					}
				}
				2 => {
					// Video
					#[cfg(feature = "ffmpeg")]
					{
						let media_data_uuid = Uuid::new_v5(&entry.content_uuid, b"video");
						use crate::ops::media::extract_video_metadata;
						match extract_video_metadata(&source_path, media_data_uuid).await {
							Ok(video_data) => {
								use crate::infra::db::entities::{
									content_identity, video_media_data,
								};
								use sea_orm::{
									ActiveModelTrait, ColumnTrait, EntityTrait, QueryFilter, Set,
								};

								// Both writes or none: a cancel can drop this job between them, and
								// a row without its link would stay in the way of the next job.
								let Ok(txn) = begin_write(db).await else {
									// The thumbnails are stored.
									return Ok(Some(total_thumbnail_size));
								};
								// Insert video media data
								if let Ok(inserted) = video_data.insert(&txn).await {
									// Update content identity with FK
									if let Ok(Some(content)) = content_identity::Entity::find()
										.filter(
											content_identity::Column::Uuid.eq(entry.content_uuid),
										)
										.one(&txn)
										.await
									{
										let mut active: content_identity::ActiveModel =
											content.into();
										active.video_media_data_id = Set(Some(inserted.id));
										let _ = active.update(&txn).await;
										let _ = txn.commit().await;

										ctx.log(format!(
											"Extracted video metadata for {}",
											entry.relative_path
										));
									}
								}
							}
							Err(e) => {
								ctx.log(format!("Failed to extract video metadata: {}", e));
							}
						}
					}
				}
				3 => {
					// Audio
					#[cfg(feature = "ffmpeg")]
					{
						let media_data_uuid = Uuid::new_v5(&entry.content_uuid, b"audio");
						use crate::ops::media::extract_audio_metadata;
						match extract_audio_metadata(&source_path, media_data_uuid).await {
							Ok(audio_data) => {
								use crate::infra::db::entities::{
									audio_media_data, content_identity,
								};
								use sea_orm::{
									ActiveModelTrait, ColumnTrait, EntityTrait, QueryFilter, Set,
								};

								// Both writes or none: a cancel can drop this job between them, and
								// a row without its link would stay in the way of the next job.
								let Ok(txn) = begin_write(db).await else {
									// The thumbnails are stored.
									return Ok(Some(total_thumbnail_size));
								};
								// Insert audio media data
								if let Ok(inserted) = audio_data.insert(&txn).await {
									// Update content identity with FK
									if let Ok(Some(content)) = content_identity::Entity::find()
										.filter(
											content_identity::Column::Uuid.eq(entry.content_uuid),
										)
										.one(&txn)
										.await
									{
										let mut active: content_identity::ActiveModel =
											content.into();
										active.audio_media_data_id = Set(Some(inserted.id));
										let _ = active.update(&txn).await;
										let _ = txn.commit().await;

										ctx.log(format!(
											"Extracted audio metadata for {}",
											entry.relative_path
										));
									}
								}
							}
							Err(e) => {
								ctx.log(format!("Failed to extract audio metadata: {}", e));
							}
						}
					}
				}
				_ => {}
			}
		}

		// Temp file (if any) is automatically cleaned up when dropped here
		drop(temp_file);

		Ok(Some(total_thumbnail_size))
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn checkpoint_preserves_custom_variants_and_processing_state_without_location() {
		let entry_id = Uuid::new_v4();
		let mut job = ThumbnailJob::for_entries(
			vec![entry_id],
			ThumbnailJobConfig::with_variants(vec![ThumbnailVariantConfig::new(
				320, "fixture", 73,
			)]),
		);
		let mut state = ThumbnailState::new();
		state.phase = ThumbnailPhase::Processing;
		state.current_batch_index = 2;
		state.record_generated(128);
		job.state = Some(state);

		let bytes = rmp_serde::to_vec(&job).unwrap();
		let recovered: ThumbnailJob = rmp_serde::from_slice(&bytes).unwrap();
		assert_eq!(recovered.entry_ids, Some(vec![entry_id]));
		assert_eq!(recovered.location_id, None);
		assert_eq!(recovered.config.variants.len(), 1);
		let variant = &recovered.config.variants[0];
		assert_eq!(
			(variant.size, variant.variant.as_str(), variant.quality),
			(320, "fixture", 73)
		);
		let state = recovered.state.unwrap();
		assert_eq!(state.phase, ThumbnailPhase::Processing);
		assert_eq!(state.current_batch_index, 2);
		assert_eq!(state.stats.thumbnails_size_bytes, 128);
	}

	#[test]
	fn checkpoint_configuration_preserves_selection_even_before_processing() {
		let config = ThumbnailJobConfig::from_sizes(vec![512]);
		let bytes = rmp_serde::to_vec(&config).unwrap();
		let recovered: ThumbnailJobConfig = rmp_serde::from_slice(&bytes).unwrap();
		assert_eq!(recovered.variants.len(), 1);
		assert_eq!(recovered.variants[0].size, 512);
	}

	#[test]
	fn checkpoint_preserves_an_explicitly_empty_variant_selection() {
		let job = ThumbnailJob::new(ThumbnailJobConfig::with_variants(Vec::new()));
		let bytes = rmp_serde::to_vec(&job).unwrap();
		let recovered: ThumbnailJob = rmp_serde::from_slice(&bytes).unwrap();
		assert!(recovered.config.variants.is_empty());
	}

	#[test]
	fn older_positional_checkpoints_recover_location_or_progress() {
		let entry_id = Uuid::new_v4();
		let location_id = Uuid::new_v4();
		let entry_ids = Some(vec![entry_id]);
		let old_config = (true, 7_u64, 3_u64, false);
		let mut progress = ThumbnailState::new();
		progress.phase = ThumbnailPhase::Cleanup;
		progress.record_skipped();

		let no_state = rmp_serde::to_vec(&(&entry_ids, old_config)).unwrap();
		let location_only = rmp_serde::to_vec(&(&entry_ids, old_config, location_id)).unwrap();
		let state_only = rmp_serde::to_vec(&(&entry_ids, old_config, &progress)).unwrap();
		let both = rmp_serde::to_vec(&(&entry_ids, old_config, location_id, &progress)).unwrap();

		for (bytes, location, phase) in [
			(no_state, None, None),
			(location_only, Some(location_id), None),
			(state_only, None, Some(ThumbnailPhase::Cleanup)),
			(both, Some(location_id), Some(ThumbnailPhase::Cleanup)),
		] {
			let recovered: ThumbnailJob = rmp_serde::from_slice(&bytes).unwrap();
			assert_eq!(recovered.entry_ids, entry_ids);
			assert_eq!(recovered.location_id, location);
			assert!(recovered.config.regenerate);
			assert_eq!(recovered.config.batch_size, 7);
			assert_eq!(recovered.config.max_concurrent, 3);
			assert_eq!(
				recovered
					.config
					.variants
					.iter()
					.map(|variant| variant.size)
					.collect::<Vec<_>>(),
				[256, 512, 1024],
			);
			if let Some(progress) = &recovered.state {
				assert_eq!(progress.stats.skipped_count, 1);
			}
			assert_eq!(recovered.state.map(|state| state.phase), phase);
		}
	}

	const GIB: u64 = DECODE_BUDGET;

	#[test]
	fn decode_workers_keeps_the_configured_limit_with_memory_to_spare() {
		assert_eq!(decode_workers(4, 32 * GIB), 4);
	}

	#[test]
	fn decode_workers_drops_to_what_free_memory_covers() {
		assert_eq!(decode_workers(4, 2 * GIB + GIB / 2), 2);
	}

	#[test]
	fn decode_workers_never_drops_below_one() {
		assert_eq!(decode_workers(4, GIB / 2), 1);
		assert_eq!(decode_workers(0, 32 * GIB), 1);
	}
}
