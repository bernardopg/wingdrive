//! Speech-to-text processor - generates subtitle files from audio/video

use crate::library::Library;
use crate::ops::indexing::processor::{ProcessorEntry, ProcessorResult};
use crate::ops::indexing::state::EntryKind;
use crate::ops::media::formats;
use crate::ops::models::{WhisperModel, WhisperModelManager};
use crate::ops::sidecar::types::{SidecarFormat, SidecarKind, SidecarVariant};
use anyhow::Result;
use serde_json::Value;
use std::sync::Arc;
use tracing::{debug, warn};

pub struct SpeechToTextProcessor {
	library: Arc<Library>,
	model: String,
	language: Option<String>,
	regenerate: bool,
}

impl SpeechToTextProcessor {
	pub fn new(library: Arc<Library>) -> Self {
		Self {
			library,
			model: "base".to_string(), // whisper base model
			language: None,            // Auto-detect
			regenerate: false,
		}
	}

	pub fn with_model(mut self, model: String) -> Self {
		self.model = model;
		self
	}

	pub fn with_language(mut self, language: Option<String>) -> Self {
		self.language = language;
		self
	}

	/// Transcribes files again that have a transcript already
	pub fn with_regenerate(mut self, regenerate: bool) -> Self {
		self.regenerate = regenerate;
		self
	}

	pub fn with_settings(mut self, settings: &Value) -> Result<Self> {
		if let Some(model) = settings.get("model").and_then(|v| v.as_str()) {
			self.model = model.to_string();
		}

		if let Some(lang) = settings.get("language").and_then(|v| v.as_str()) {
			self.language = Some(lang.to_string());
		}

		Ok(self)
	}

	pub fn should_process(&self, entry: &ProcessorEntry) -> bool {
		if !matches!(entry.kind, EntryKind::File) {
			return false;
		}

		if entry.content_id.is_none() {
			return false;
		}

		formats::cover_type(
			&SidecarKind::Transcript,
			entry.mime_type.as_deref(),
			entry.size,
		)
	}

	pub async fn process(
		&self,
		db: &sea_orm::DatabaseConnection,
		entry: &ProcessorEntry,
	) -> Result<ProcessorResult> {
		let content_uuid = if let Some(content_id) = entry.content_id {
			use crate::infra::db::entities::content_identity;
			use sea_orm::{ColumnTrait, EntityTrait, QueryFilter};

			let ci = content_identity::Entity::find()
				.filter(content_identity::Column::Id.eq(content_id))
				.one(db)
				.await?
				.ok_or_else(|| anyhow::anyhow!("ContentIdentity not found"))?;

			ci.uuid
				.ok_or_else(|| anyhow::anyhow!("ContentIdentity missing UUID"))?
		} else {
			return Ok(ProcessorResult::failure(
				"Entry has no content_id".to_string(),
			));
		};

		debug!("→ Transcribing audio for: {}", entry.path.display());

		// Get sidecar manager
		let sidecar_manager = self
			.library
			.core_context()
			.get_sidecar_manager()
			.await
			.ok_or_else(|| anyhow::anyhow!("SidecarManager not available"))?;

		let Some(draft) = sidecar_manager
			.begin(
				&self.library,
				&content_uuid,
				&SidecarKind::Transcript,
				&SidecarVariant::new("srt"),
				&SidecarFormat::Text,
				self.regenerate,
			)
			.await?
		else {
			debug!("Transcript already exists for {}", content_uuid);
			return Ok(ProcessorResult::success(0, 0));
		};

		let transcribed = async {
			let model = WhisperModel::from_str(&self.model)
				.ok_or_else(|| anyhow::anyhow!("Unknown Whisper model: {}", self.model))?;
			let models = WhisperModelManager::new(&self.library.core_context().data_dir);
			let path = models
				.find(&model)
				.await
				.ok_or_else(|| anyhow::anyhow!("{} is not downloaded yet", model.display_name()))?;
			let language = self.language.as_deref();
			let srt = super::transcribe_audio_file(&entry.path, &path, language).await?;
			tokio::fs::write(draft.path(), &srt).await?;
			anyhow::Ok(())
		};
		if let Err(e) = transcribed.await {
			sidecar_manager.abandon(&self.library, draft).await;
			return Err(e);
		}
		let size = sidecar_manager.publish(&self.library, draft).await?;
		debug!("✓ Generated subtitles for {content_uuid} ({size} bytes)");

		Ok(ProcessorResult::success(1, size))
	}

	pub fn name(&self) -> &'static str {
		"speech_to_text"
	}
}
