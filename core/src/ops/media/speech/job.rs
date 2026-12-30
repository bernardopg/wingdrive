//! Speech-to-text job for batch audio transcription

use super::processor::SpeechToTextProcessor;
use crate::{
	infra::{
		db::entities::entry,
		job::{prelude::*, traits::DynJob},
	},
	location::nesting,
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

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct SpeechToTextJobConfig {
	/// Location ID to process (None = all entries in library)
	pub location_id: Option<Uuid>,
	/// Single entry UUID to process (for UI-triggered single file)
	pub entry_uuid: Option<Uuid>,
	/// Whisper model to use (tiny, base, small, medium, large)
	pub model: String,
	/// Language code (None = auto-detect)
	pub language: Option<String>,
	/// Transcribe files again that already have subtitles
	pub reprocess: bool,
}

impl Default for SpeechToTextJobConfig {
	fn default() -> Self {
		Self {
			location_id: None,
			entry_uuid: None,
			model: "base".to_string(),
			language: None,
			reprocess: false,
		}
	}
}

#[derive(Debug, Serialize, Deserialize)]
pub struct SpeechJobState {
	phase: SpeechPhase,
	entries: Vec<(i32, std::path::PathBuf, Option<String>)>,
	processed: usize,
	success_count: usize,
	error_count: usize,
	/// Last, because older MessagePack checkpoints omit it.
	#[serde(default)]
	missing_count: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
enum SpeechPhase {
	Discovery,
	Processing,
	Complete,
}

#[derive(Debug, Serialize, Deserialize, Job)]
pub struct SpeechToTextJob {
	config: SpeechToTextJobConfig,
	state: SpeechJobState,
}

impl SpeechToTextJob {
	pub fn new(config: SpeechToTextJobConfig) -> Self {
		Self {
			config,
			state: SpeechJobState {
				phase: SpeechPhase::Discovery,
				entries: Vec::new(),
				processed: 0,
				success_count: 0,
				error_count: 0,
				missing_count: 0,
			},
		}
	}

	pub fn from_location(location_id: Uuid) -> Self {
		Self::new(SpeechToTextJobConfig {
			location_id: Some(location_id),
			..Default::default()
		})
	}
}

impl Job for SpeechToTextJob {
	const NAME: &'static str = "speech_to_text";
	const RESUMABLE: bool = true;
	const CANCEL_BY_DROP: bool = true;
	const DESCRIPTION: Option<&'static str> = Some("Transcribe audio/video to text subtitles");
}

#[async_trait::async_trait]
impl JobHandler for SpeechToTextJob {
	type Output = SpeechToTextJobOutput;

	async fn run(&mut self, ctx: JobContext<'_>) -> JobResult<Self::Output> {
		match self.state.phase {
			SpeechPhase::Discovery => {
				ctx.log("Starting speech-to-text discovery phase");
				self.run_discovery(&ctx).await?;
				self.state.phase = SpeechPhase::Processing;
			}
			SpeechPhase::Processing => {}
			SpeechPhase::Complete => {
				return Ok(SpeechToTextJobOutput {
					total_processed: self.state.processed,
					success_count: self.state.success_count,
					error_count: self.state.error_count,
					missing_count: self.state.missing_count,
				});
			}
		}

		ctx.log(format!(
			"Speech-to-text processing {} entries",
			self.state.entries.len()
		));

		let processor = SpeechToTextProcessor::new(ctx.library_arc())
			.with_model(self.config.model.clone())
			.with_language(self.config.language.clone())
			.with_regenerate(self.config.reprocess);

		let total = self.state.entries.len();

		while self.state.processed < total {
			ctx.check_interrupt().await?;

			let file = &self.state.entries[self.state.processed];
			let Some(proc_entry) = source::for_job(&ctx, &SidecarKind::Transcript, file).await?
			else {
				self.state.missing_count += 1;
				self.state.processed += 1;
				continue;
			};
			let path = proc_entry.path.as_path();

			// Get audio duration for progress estimation
			let audio_duration = super::get_audio_duration_public(path).await.unwrap_or(1.0);

			// Report that we're starting to process this file
			ctx.progress(Progress::Indeterminate(format!(
				"Transcribing {}...",
				path.file_name().and_then(|n| n.to_str()).unwrap_or("file")
			)));

			// Spawn progress simulation task
			// Note: We can't easily share ctx across tasks, so we'll just use indeterminate progress
			// The percentage will be updated after completion based on files processed
			let progress_task = tokio::spawn(async move {
				// Estimate transcription takes ~2x the audio duration
				let transcription_duration = audio_duration * 2.0;

				// Just sleep for the estimated duration to keep the indeterminate progress active
				tokio::time::sleep(std::time::Duration::from_secs_f32(transcription_duration))
					.await;
			});

			let result = processor.process(ctx.library_db(), &proc_entry).await;

			// Cancel progress simulation
			progress_task.abort();

			match result {
				Ok(result) if result.success => {
					ctx.log(format!(
						"Transcribed {}: {} bytes",
						path.display(),
						result.bytes_processed
					));
					self.state.success_count += 1;
				}
				Ok(_) => {
					warn!("Transcription failed for {}", path.display());
					self.state.error_count += 1;
				}
				Err(e) => {
					ctx.log(format!(
						"ERROR: Transcription error for {}: {}",
						path.display(),
						e
					));
					self.state.error_count += 1;
				}
			}

			self.state.processed += 1;

			// Report progress with count
			ctx.progress(Progress::Count {
				current: self.state.processed,
				total,
			});

			if self.state.processed % 5 == 0 {
				ctx.checkpoint().await?;
			}
		}

		self.state.phase = SpeechPhase::Complete;
		ctx.log(format!(
			"Speech-to-text complete: {} success, {} errors, {} without a readable copy",
			self.state.success_count, self.state.error_count, self.state.missing_count
		));

		Ok(SpeechToTextJobOutput {
			total_processed: self.state.processed,
			success_count: self.state.success_count,
			error_count: self.state.error_count,
			missing_count: self.state.missing_count,
		})
	}
}

impl SpeechToTextJob {
	async fn run_discovery(&mut self, ctx: &JobContext<'_>) -> JobResult<()> {
		use crate::infra::db::entities::{content_identity, entry, mime_type};

		ctx.log("Starting speech-to-text discovery");

		// Ensure whisper model is downloaded FIRST
		let model = crate::ops::models::WhisperModel::from_str(&self.config.model)
			.ok_or_else(|| JobError::execution(format!("Invalid model: {}", self.config.model)))?;

		let data_dir = &ctx.library().core_context().data_dir;
		let _model_path = crate::ops::models::ensure_whisper_model(ctx, model, data_dir).await?;

		ctx.log("Model ready, discovering files...");

		let db = ctx.library_db();

		// Check if this is single-file mode (from UI action)
		if let Some(entry_uuid) = self.config.entry_uuid {
			ctx.log(format!("Single file mode: processing entry {}", entry_uuid));

			// Load the specific entry
			let Some(entry_model) = entry::Entity::find()
				.filter(entry::Column::Uuid.eq(entry_uuid))
				.one(db)
				.await?
			else {
				ctx.log("The file is gone");
				self.state.missing_count = 1;
				return Ok(());
			};

			if let Some(content_id) = entry_model.content_id {
				if let Ok(Some(ci)) = content_identity::Entity::find_by_id(content_id)
					.one(db)
					.await
				{
					if let Some(mime_id) = ci.mime_type_id {
						if let Ok(Some(mime)) = mime_type::Entity::find_by_id(mime_id).one(db).await
						{
							if formats::cover_type(
								&SidecarKind::Transcript,
								Some(&mime.mime_type),
								entry_model.size as u64,
							) {
								if let Ok(path) = crate::ops::indexing::PathResolver::get_full_path(
									db,
									entry_model.id,
								)
								.await
								{
									self.state.entries.push((
										entry_model.id,
										path,
										Some(mime.mime_type),
									));
								}
							}
						}
					}
				}
			}

			ctx.log(format!(
				"Single file discovered: {} entries",
				self.state.entries.len()
			));
			return Ok(());
		}

		// Batch mode - discover all eligible entries
		let mut entries = entry::Entity::find()
			.filter(entry::Column::ContentId.is_not_null())
			.all(db)
			.await?;
		if let Some(location_id) = self.config.location_id {
			nesting::keep_own_entries(db, location_id, &mut entries).await?;
		}

		ctx.log(format!("Found {} entries with content", entries.len()));

		for entry_model in entries {
			if let Some(content_id) = entry_model.content_id {
				if let Ok(Some(ci)) = content_identity::Entity::find_by_id(content_id)
					.one(db)
					.await
				{
					if let Some(mime_id) = ci.mime_type_id {
						if let Ok(Some(mime)) = mime_type::Entity::find_by_id(mime_id).one(db).await
						{
							if formats::cover_type(
								&SidecarKind::Transcript,
								Some(&mime.mime_type),
								entry_model.size as u64,
							) {
								if let Ok(path) = crate::ops::indexing::PathResolver::get_full_path(
									db,
									entry_model.id,
								)
								.await
								{
									self.state.entries.push((
										entry_model.id,
										path,
										Some(mime.mime_type),
									));
								}
							}
						}
					}
				}
			}
		}

		ctx.log(format!(
			"Discovery complete: {} audio/video files",
			self.state.entries.len()
		));

		Ok(())
	}
}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct SpeechToTextJobOutput {
	pub total_processed: usize,
	pub success_count: usize,
	pub error_count: usize,
	/// Files that are gone, or of which this device can read no copy now
	pub missing_count: usize,
}

impl From<SpeechToTextJobOutput> for JobOutput {
	fn from(output: SpeechToTextJobOutput) -> Self {
		JobOutput::SpeechToText {
			total_processed: output.total_processed,
			success_count: output.success_count,
			error_count: output.error_count,
			missing_count: output.missing_count,
		}
	}
}

impl DynJob for SpeechToTextJob {
	fn job_name(&self) -> &'static str {
		"Speech Transcription"
	}

	fn dedup_key(&self) -> Option<String> {
		let file = self.config.entry_uuid.as_ref().map(std::slice::from_ref);
		request_key(&SidecarKind::Transcript, file, &self.config)
	}
}

impl From<SpeechToTextJob> for Box<dyn DynJob> {
	fn from(job: SpeechToTextJob) -> Self {
		Box::new(job)
	}
}
