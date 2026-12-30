//! Thumbstrip generation job for batch operations

use super::processor::ThumbstripProcessor;
use super::{ThumbstripJobConfig, ThumbstripPhase, ThumbstripState};
use crate::{
	infra::job::{prelude::*, traits::DynJob},
	ops::{
		media::{request_key, source},
		sidecar::types::SidecarKind,
	},
};
use sea_orm::{ColumnTrait, EntityTrait, QueryFilter};
use serde::{Deserialize, Serialize};
use specta::Type;
use std::sync::Arc;
use tracing::{info, warn};
use uuid::Uuid;

/// Thumbstrip generation job
#[derive(Debug, Serialize, Deserialize, Job)]
pub struct ThumbstripJob {
	/// Entry IDs to process for thumbstrips (if None, process all suitable entries)
	pub entry_ids: Option<Vec<Uuid>>,
	config: ThumbstripJobConfig,
	state: ThumbstripState,
}

impl ThumbstripJob {
	pub fn new(config: ThumbstripJobConfig) -> Self {
		Self {
			entry_ids: None,
			config,
			state: ThumbstripState::new(),
		}
	}

	/// Create a thumbstrip job for specific entry IDs
	pub fn for_entries(entry_ids: Vec<Uuid>, config: ThumbstripJobConfig) -> Self {
		Self {
			entry_ids: Some(entry_ids),
			config,
			state: ThumbstripState::new(),
		}
	}

	pub fn with_defaults() -> Self {
		Self::new(ThumbstripJobConfig::default())
	}

	async fn run_discovery(&mut self, ctx: &JobContext<'_>) -> JobResult<()> {
		use crate::infra::db::entities::{content_identity, entry, mime_type};
		use sea_orm::{
			ColumnTrait, EntityTrait, FromQueryResult, JoinType, QueryFilter, QuerySelect,
			RelationTrait,
		};

		ctx.log("Starting thumbstrip discovery phase");

		let db = ctx.library_db();

		#[derive(Debug, FromQueryResult)]
		struct EntryWithMimeType {
			entry_id: i32,
			mime_type: Option<String>,
		}

		// Query for video entries with MIME types in one go
		let videos = entry::Entity::find()
			.select_only()
			.column_as(entry::Column::Id, "entry_id")
			.column_as(mime_type::Column::MimeType, "mime_type")
			.filter(entry::Column::Kind.eq(0)) // Files only
			.join(JoinType::InnerJoin, entry::Relation::ContentIdentity.def())
			.join(
				JoinType::LeftJoin,
				content_identity::Relation::MimeType.def(),
			)
			.filter(content_identity::Column::KindId.eq(2)) // Video kind
			.filter(content_identity::Column::Uuid.is_not_null());

		let mut results = Vec::new();
		for ids in source::parts(self.entry_ids.as_deref()) {
			let mut query = videos.clone();
			if let Some(ids) = ids {
				query = query.filter(entry::Column::Uuid.is_in(ids.iter().copied()));
			}
			results.extend(
				query
					.into_model::<EntryWithMimeType>()
					.all(db)
					.await
					.map_err(|e| JobError::execution(format!("Database query failed: {}", e)))?,
			);
		}
		if let Some(ids) = &self.entry_ids {
			self.state.missing_count = source::count_gone(db, ids).await?;
		}

		ctx.log(format!("Found {} video entries", results.len()));

		// Build entry list
		for result in results {
			let path = crate::ops::indexing::PathResolver::get_full_path(db, result.entry_id)
				.await
				.map_err(|e| JobError::execution(format!("Failed to resolve path: {}", e)))?;

			self.state
				.entries
				.push((result.entry_id, path, result.mime_type));
		}

		ctx.log(format!(
			"Discovery complete: {} entries to process",
			self.state.entries.len()
		));

		Ok(())
	}
}

impl Job for ThumbstripJob {
	const NAME: &'static str = "thumbstrip_generation";
	const RESUMABLE: bool = true;
	const CANCEL_BY_DROP: bool = true;
	const DESCRIPTION: Option<&'static str> =
		Some("Generate video thumbstrips (storyboard thumbnails)");
}

impl DynJob for ThumbstripJob {
	fn job_name(&self) -> &'static str {
		Self::NAME
	}

	fn dedup_key(&self) -> Option<String> {
		let files = self.entry_ids.as_deref();
		request_key(&SidecarKind::Thumbstrip, files, &self.config)
	}
}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct ThumbstripJobOutput {
	pub total_processed: usize,
	pub success_count: usize,
	pub error_count: usize,
	/// Files that are gone, or of which this device can read no copy now
	pub missing_count: usize,
}

impl From<ThumbstripJobOutput> for JobOutput {
	fn from(output: ThumbstripJobOutput) -> Self {
		JobOutput::Custom(serde_json::json!({
			"type": "thumbstrip_generation",
			"total_processed": output.total_processed,
			"success_count": output.success_count,
			"error_count": output.error_count,
			"missing_count": output.missing_count,
		}))
	}
}

#[async_trait::async_trait]
impl JobHandler for ThumbstripJob {
	type Output = ThumbstripJobOutput;

	async fn run(&mut self, ctx: JobContext<'_>) -> JobResult<Self::Output> {
		// Derived data has no size estimate up front, so guard on headroom: a full
		// library volume otherwise fails after writing thousands of files.
		if let Err(error) = crate::infra::fs::free_space::ensure_headroom(ctx.library().path()) {
			return Err(JobError::execution(format!(
				"Cannot generate thumbstrips: {error}"
			)));
		}
		// Discovery phase
		if self.state.phase == ThumbstripPhase::Discovery {
			ctx.log("Starting thumbstrip discovery phase");
			self.run_discovery(&ctx).await?;
			self.state.phase = ThumbstripPhase::Processing;
		}

		// Processing phase
		ctx.log(format!(
			"Thumbstrip processing phase starting with {} entries",
			self.state.entries.len()
		));

		// Create processor instance
		let processor = ThumbstripProcessor::new(ctx.library_arc())
			.with_variants(self.config.variants.clone())
			.with_regenerate(self.config.regenerate);

		let total = self.state.entries.len();

		// Process each entry
		while self.state.processed < total {
			ctx.check_interrupt().await?;

			let file = &self.state.entries[self.state.processed];
			let path = &file.1;
			let Some(proc_entry) = source::for_job(&ctx, &SidecarKind::Thumbstrip, file).await?
			else {
				self.state.missing_count += 1;
				self.state.processed += 1;
				continue;
			};

			// Process entry using processor
			match processor.process(ctx.library_db(), &proc_entry).await {
				Ok(result) if result.success => {
					ctx.log(format!(
						"Generated {} thumbstrip variants for {}",
						result.artifacts_created,
						path.display()
					));
					self.state.success_count += 1;
				}
				Ok(_) => {
					warn!("Thumbstrip generation failed for {}", path.display());
					self.state.error_count += 1;
				}
				Err(e) => {
					ctx.log(format!(
						"ERROR: Thumbstrip error for {}: {}",
						path.display(),
						e
					));
					self.state.error_count += 1;
				}
			}

			self.state.processed += 1;

			// Report progress
			ctx.progress(Progress::Count {
				current: self.state.processed,
				total,
			});

			// Checkpoint every 10 files
			if self.state.processed % 10 == 0 {
				ctx.checkpoint().await?;
			}
		}

		self.state.phase = ThumbstripPhase::Complete;
		ctx.log(format!(
			"Thumbstrip complete: {} success, {} errors, {} without a readable copy",
			self.state.success_count, self.state.error_count, self.state.missing_count
		));

		Ok(ThumbstripJobOutput {
			total_processed: self.state.processed,
			success_count: self.state.success_count,
			error_count: self.state.error_count,
			missing_count: self.state.missing_count,
		})
	}

	async fn on_resume(&mut self, ctx: &JobContext<'_>) -> JobResult {
		ctx.log(format!(
			"Resuming thumbstrip job at {}/{}",
			self.state.processed,
			self.state.entries.len()
		));
		Ok(())
	}
}
