//! Gaussian splat processor - generates 3D splats from images

use crate::library::Library;
use crate::ops::indexing::processor::{ProcessorEntry, ProcessorResult};
use crate::ops::indexing::state::EntryKind;
use crate::ops::sidecar::types::{SidecarFormat, SidecarKind, SidecarVariant};
use anyhow::Result;
use serde_json::Value;
use std::sync::Arc;
use tracing::{debug, warn};

pub struct GaussianSplatProcessor {
	library: Arc<Library>,
	model_path: Option<String>,
}

impl GaussianSplatProcessor {
	pub fn new(library: Arc<Library>) -> Self {
		Self {
			library,
			model_path: None,
		}
	}

	pub fn with_model_path(mut self, path: String) -> Self {
		self.model_path = Some(path);
		self
	}

	pub fn with_settings(mut self, settings: &Value) -> Result<Self> {
		if let Some(path) = settings.get("model_path").and_then(|v| v.as_str()) {
			self.model_path = Some(path.to_string());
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

		crate::ops::media::formats::cover_type(
			&SidecarKind::GaussianSplat,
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

		debug!("→ Generating Gaussian splat for: {}", entry.path.display());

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
				&SidecarKind::GaussianSplat,
				&SidecarVariant::new("ply"),
				&SidecarFormat::Ply,
				false,
			)
			.await?
		else {
			debug!("Gaussian splat already exists for {}", content_uuid);
			return Ok(ProcessorResult::success(0, 0));
		};

		// SHARP names the file after its input.
		let generated = async {
			let model = self.model_path.as_deref().map(std::path::Path::new);
			let ply = super::generate_splat_from_image(&entry.path, draft.folder(), model).await?;
			tokio::fs::rename(ply, draft.path()).await?;
			anyhow::Ok(())
		};
		if let Err(e) = generated.await {
			sidecar_manager.abandon(&self.library, draft).await;
			return Err(anyhow::anyhow!("Failed to generate Gaussian splat: {}", e));
		}
		let size = sidecar_manager.publish(&self.library, draft).await?;
		debug!("✓ Generated Gaussian splat for {content_uuid} ({size} bytes)");

		Ok(ProcessorResult::success(1, size))
	}

	pub fn name(&self) -> &'static str {
		"gaussian_splat"
	}
}
