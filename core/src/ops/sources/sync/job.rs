//! Source sync job implementation

use crate::infra::job::prelude::*;
use serde::{Deserialize, Serialize};
use std::time::{Duration, Instant};
use wing_archive::{SyncPhase, SyncProgress};

const PROGRESS_INTERVAL: Duration = Duration::from_secs(1);

/// What a job list shows of a running sync. An import has no end that is known, so only the
/// screening fills a bar.
fn describe(source: &str, progress: SyncProgress) -> Progress {
	let SyncProgress { phase, done, total } = progress;
	match (phase, total) {
		(SyncPhase::Screening, Some(total)) if total > 0 => Progress::Generic(
			GenericProgress::new(
				done as f32 / total as f32,
				"Checking",
				format!("Checking what {source} imported"),
			)
			.with_completion(done, total),
		),
		_ if done == 0 => Progress::indeterminate(format!("Syncing {source}...")),
		_ => Progress::indeterminate(format!("Syncing {source}: {done} items")),
	}
}

/// Job that syncs an archive data source via its adapter script.
#[derive(Debug, Serialize, Deserialize, Job)]
pub struct SourceSyncJob {
	pub source_id: String,
	pub source_name: String,

	#[serde(skip, default = "Instant::now")]
	started_at: Instant,
}

/// Output from a source sync job.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SourceSyncOutput {
	pub records_upserted: u64,
	pub records_deleted: u64,
	pub duration_ms: u64,
	pub error: Option<String>,
}

impl From<SourceSyncOutput> for JobOutput {
	fn from(o: SourceSyncOutput) -> Self {
		JobOutput::Custom(serde_json::to_value(o).unwrap_or_default())
	}
}

impl Job for SourceSyncJob {
	const NAME: &'static str = "source_sync";
	const RESUMABLE: bool = false;
	const DESCRIPTION: Option<&'static str> = Some("Sync an archive data source");
}

impl crate::infra::job::traits::DynJob for SourceSyncJob {
	fn job_name(&self) -> &'static str {
		Self::NAME
	}
}

impl SourceSyncJob {
	pub fn new(source_id: String, source_name: String) -> Self {
		Self {
			source_id,
			source_name,
			started_at: Instant::now(),
		}
	}
}

#[async_trait::async_trait]
impl JobHandler for SourceSyncJob {
	type Output = SourceSyncOutput;

	async fn run(&mut self, ctx: JobContext<'_>) -> JobResult<Self::Output> {
		ctx.log(format!("Starting sync for source '{}'", self.source_name));
		ctx.progress(Progress::Indeterminate(format!(
			"Syncing {}...",
			self.source_name
		)));

		let library = ctx.library.clone();

		// Initialize source manager if needed
		if library.source_manager().is_none() {
			library.init_source_manager().await.map_err(|e| {
				JobError::ExecutionFailed(format!("Failed to init source manager: {e}"))
			})?;
		}

		let source_manager = library
			.source_manager()
			.ok_or_else(|| JobError::ExecutionFailed("Source manager not available".to_string()))?;

		// Once a second, say how far the sync is and see whether the person paused or cancelled
		// it. An import takes minutes, and nothing in it is worth waiting for.
		let interrupted = async {
			let mut tick = tokio::time::interval(PROGRESS_INTERVAL);
			loop {
				tick.tick().await;
				if ctx.check_interrupt().await.is_err() {
					return;
				}
				if let Some(progress) = source_manager.progress(&self.source_id) {
					ctx.progress(describe(&self.source_name, progress));
				}
			}
		};
		let report = source_manager
			.sync_source_until(&self.source_id, interrupted)
			.await
			.map_err(|e| JobError::ExecutionFailed(format!("Sync failed: {e}")))?
			.ok_or(JobError::Interrupted)?;

		let duration_ms = self.started_at.elapsed().as_millis() as u64;

		if let Some(ref err) = report.error {
			ctx.add_warning(format!("Sync completed with error: {err}"));
		}

		ctx.log(format!(
			"Sync complete: {} upserted, {} deleted in {:.1}s",
			report.records_upserted,
			report.records_deleted,
			duration_ms as f64 / 1000.0,
		));

		ctx.progress(Progress::Percentage(1.0));

		Ok(SourceSyncOutput {
			records_upserted: report.records_upserted,
			records_deleted: report.records_deleted,
			duration_ms,
			error: report.error,
		})
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn a_sync_says_how_far_it_is() {
		let importing = |done| {
			let progress = SyncProgress {
				phase: SyncPhase::Importing,
				done,
				total: None,
			};
			describe("Vault", progress)
		};
		assert_eq!(importing(0).to_string(), "Syncing Vault...");
		assert_eq!(importing(1234).to_string(), "Syncing Vault: 1234 items");
		assert_eq!(importing(1234).as_percentage(), None);

		let screening = describe(
			"Vault",
			SyncProgress {
				phase: SyncPhase::Screening,
				done: 50,
				total: Some(200),
			},
		);
		assert_eq!(screening.as_percentage(), Some(0.25));
		let Progress::Generic(progress) = screening else {
			panic!("not a bar");
		};
		assert_eq!(progress.message, "Checking what Vault imported");
		assert_eq!(progress.completion.completed, 50);
		assert_eq!(progress.completion.total, 200);
	}
}
