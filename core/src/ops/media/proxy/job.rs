//! Proxy generation job for batch operations

use super::processor::ProxyProcessor;
use super::{ProxyJobConfig, ProxyPhase, ProxyState};
use crate::{
	domain::ContentKind,
	infra::job::{prelude::*, traits::DynJob},
	ops::{
		media::{formats, request_key, source},
		sidecar::types::SidecarKind,
	},
};
use sea_orm::{ColumnTrait, EntityTrait, QueryFilter};
use serde::{Deserialize, Serialize};
use specta::Type;
use std::sync::Arc;
use tracing::{info, warn};
use uuid::Uuid;

/// Proxy generation job
#[derive(Debug, Serialize, Deserialize, Job)]
pub struct ProxyJob {
	config: ProxyJobConfig,
	state: ProxyState,
	/// Entries to process (if None, process all videos). Last, because older
	/// MessagePack checkpoints omit it.
	#[serde(default)]
	entry_ids: Option<Vec<Uuid>>,
}

impl ProxyJob {
	pub fn new(config: ProxyJobConfig) -> Self {
		Self {
			config,
			state: ProxyState::new(),
			entry_ids: None,
		}
	}

	/// Create a proxy job for specific entry IDs
	pub fn for_entries(entry_ids: Vec<Uuid>, config: ProxyJobConfig) -> Self {
		Self {
			entry_ids: Some(entry_ids),
			..Self::new(config)
		}
	}

	pub fn with_defaults() -> Self {
		Self::new(ProxyJobConfig::default())
	}

	async fn run_discovery(&mut self, ctx: &JobContext<'_>) -> JobResult<()> {
		use crate::infra::db::entities::{content_identity, entry};
		use sea_orm::{
			ColumnTrait, EntityTrait, JoinType, QueryFilter, QuerySelect, RelationTrait,
		};

		ctx.log("Starting proxy discovery phase");

		let db = ctx.library_db();

		// Query for video entries with content
		let videos = entry::Entity::find()
			.filter(entry::Column::Kind.eq(0)) // Files only
			.join(JoinType::InnerJoin, entry::Relation::ContentIdentity.def())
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
					.all(db)
					.await
					.map_err(|e| JobError::execution(format!("Database query failed: {}", e)))?,
			);
		}
		if let Some(ids) = &self.entry_ids {
			self.state.missing_count = source::count_gone(db, ids).await?;
		}
		// A file that is too large is left out on purpose, and does not count as missing.
		results.retain(|file| {
			formats::of(&SidecarKind::Proxy)
				.is_some_and(|formats| formats.cover(None, ContentKind::Video, file.size as u64))
		});

		ctx.log(format!("Found {} video entries", results.len()));

		// Build entry list
		for entry_model in results {
			let path = crate::ops::indexing::PathResolver::get_full_path(db, entry_model.id)
				.await
				.map_err(|e| JobError::execution(format!("Failed to resolve path: {}", e)))?;

			self.state
				.entries
				.push((entry_model.id, path, entry_model.extension));
		}

		ctx.log(format!(
			"Discovery complete: {} entries to process",
			self.state.entries.len()
		));

		Ok(())
	}
}

impl Job for ProxyJob {
	const NAME: &'static str = "proxy_generation";
	const RESUMABLE: bool = true;
	const CANCEL_BY_DROP: bool = true;
	const DESCRIPTION: Option<&'static str> = Some("Generate video proxies for smooth playback");
}

impl DynJob for ProxyJob {
	fn job_name(&self) -> &'static str {
		Self::NAME
	}

	fn dedup_key(&self) -> Option<String> {
		let files = self.entry_ids.as_deref();
		request_key(&SidecarKind::Proxy, files, &self.config)
	}
}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct ProxyJobOutput {
	pub total_processed: usize,
	pub success_count: usize,
	pub error_count: usize,
	/// Files that are gone, or of which this device can read no copy now
	pub missing_count: usize,
	pub total_encoding_time_secs: u64,
}

impl From<ProxyJobOutput> for JobOutput {
	fn from(output: ProxyJobOutput) -> Self {
		JobOutput::Custom(serde_json::json!({
			"type": "proxy_generation",
			"total_processed": output.total_processed,
			"success_count": output.success_count,
			"error_count": output.error_count,
			"missing_count": output.missing_count,
			"encoding_time_secs": output.total_encoding_time_secs,
		}))
	}
}

#[async_trait::async_trait]
impl JobHandler for ProxyJob {
	type Output = ProxyJobOutput;

	async fn run(&mut self, ctx: JobContext<'_>) -> JobResult<Self::Output> {
		// Derived data has no size estimate up front, so guard on headroom: a full
		// library volume otherwise fails after writing thousands of files.
		if let Err(error) = crate::infra::fs::free_space::ensure_headroom(ctx.library().path()) {
			return Err(JobError::execution(format!(
				"Cannot generate proxies: {error}"
			)));
		}
		// Discovery phase
		if self.state.phase == ProxyPhase::Discovery {
			ctx.log("Starting proxy discovery phase");
			self.run_discovery(&ctx).await?;
			self.state.phase = ProxyPhase::Processing;
		}

		// Processing phase
		ctx.log(format!(
			"Proxy processing phase starting with {} entries",
			self.state.entries.len()
		));

		// One processor per variant, enabled for job execution
		let processors: Vec<_> = self
			.config
			.variants
			.iter()
			.map(|variant| {
				ProxyProcessor::new(ctx.library_arc())
					.with_variant(variant.clone())
					.with_enabled(true)
					.with_hardware_accel(self.config.use_hardware_accel)
					.with_regenerate(self.config.regenerate)
			})
			.collect();

		let total = self.state.entries.len();

		// Process each entry ONE AT A TIME (proxies are long operations)
		while self.state.processed < total {
			ctx.check_interrupt().await?;

			let file = &self.state.entries[self.state.processed];
			let path = &file.1;

			ctx.log(format!(
				"Processing {}/{}: {}",
				self.state.processed + 1,
				total,
				path.display()
			));

			let Some(proc_entry) = source::for_job(&ctx, &SidecarKind::Proxy, file).await? else {
				self.state.missing_count += 1;
				self.state.processed += 1;
				continue;
			};

			// Time the encoding
			let start = std::time::Instant::now();

			let mut created = 0;
			let mut failure = None;
			for processor in &processors {
				let made = processor
					.process_and_log(ctx.library_db(), &proc_entry, &|line| ctx.log(line))
					.await;
				match made {
					Ok(result) if result.success => created += result.artifacts_created,
					Ok(result) => failure = Some(result.error.unwrap_or_default()),
					Err(e) => failure = Some(e.to_string()),
				}
			}
			match failure {
				None => {
					let encoding_time = start.elapsed().as_secs();
					self.state.total_encoding_time_secs += encoding_time;

					ctx.log(format!(
						"Generated {} proxy variants for {} in {}s",
						created,
						path.display(),
						encoding_time
					));
					self.state.success_count += 1;
				}
				Some(e) => {
					ctx.log(format!("ERROR: Proxy error for {}: {}", path.display(), e));
					self.state.error_count += 1;
				}
			}

			self.state.processed += 1;

			// Report progress
			ctx.progress(Progress::Count {
				current: self.state.processed,
				total,
			});

			// Checkpoint after EACH video (proxies are long operations)
			ctx.checkpoint().await?;
		}

		self.state.phase = ProxyPhase::Complete;
		ctx.log(format!(
			"Proxy generation complete: {} success, {} errors, {} without a readable copy, total encoding time: {}s",
			self.state.success_count,
			self.state.error_count,
			self.state.missing_count,
			self.state.total_encoding_time_secs
		));

		Ok(ProxyJobOutput {
			total_processed: self.state.processed,
			success_count: self.state.success_count,
			error_count: self.state.error_count,
			missing_count: self.state.missing_count,
			total_encoding_time_secs: self.state.total_encoding_time_secs,
		})
	}

	async fn on_resume(&mut self, ctx: &JobContext<'_>) -> JobResult {
		ctx.log(format!(
			"Resuming proxy job at {}/{} ({}s total encoding time)",
			self.state.processed,
			self.state.entries.len(),
			self.state.total_encoding_time_secs
		));
		Ok(())
	}
}
