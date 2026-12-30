//! Proxy processor - atomic operation for generating video proxies

use crate::library::Library;
use crate::ops::indexing::processor::{ProcessorEntry, ProcessorResult};
use crate::ops::indexing::state::EntryKind;
use anyhow::Result;
use serde_json::Value;
use std::sync::Arc;
use tracing::{debug, warn};

use super::{ProxyResolution, ProxyVariantConfig, ProxyVariants};
use crate::ops::{media::formats, sidecar::SidecarKind};

pub struct ProxyProcessor {
	library: Arc<Library>,
	pub variant: ProxyVariantConfig,
	enabled: bool,
	/// A lower limit than the one that every proxy has
	max_file_size_gb: Option<u64>,
	use_hardware_accel: bool,
	regenerate: bool,
}

impl ProxyProcessor {
	pub fn new(library: Arc<Library>) -> Self {
		Self {
			library,
			variant: ProxyVariants::scrubbing(), // Only scrubbing proxy
			enabled: false,                      // Disabled by default
			max_file_size_gb: None,
			use_hardware_accel: true,
			regenerate: false,
		}
	}

	pub fn with_enabled(mut self, enabled: bool) -> Self {
		self.enabled = enabled;
		self
	}

	pub fn with_variant(mut self, variant: ProxyVariantConfig) -> Self {
		self.variant = variant;
		self
	}

	pub fn with_max_file_size_gb(mut self, max_gb: u64) -> Self {
		self.max_file_size_gb = Some(max_gb);
		self
	}

	pub fn with_hardware_accel(mut self, use_hw: bool) -> Self {
		self.use_hardware_accel = use_hw;
		self
	}

	pub fn with_regenerate(mut self, regenerate: bool) -> Self {
		self.regenerate = regenerate;
		self
	}

	pub fn with_settings(mut self, settings: &Value) -> Result<Self> {
		if let Some(enabled) = settings.get("enabled").and_then(|v| v.as_bool()) {
			self.enabled = enabled;
		}

		if let Some(max_size) = settings.get("max_file_size_gb").and_then(|v| v.as_u64()) {
			self.max_file_size_gb = Some(max_size);
		}

		if let Some(use_hw) = settings.get("use_hardware_accel").and_then(|v| v.as_bool()) {
			self.use_hardware_accel = use_hw;
		}

		if let Some(resolution) = settings.get("resolution") {
			let resolution: ProxyResolution = serde_json::from_value(resolution.clone())
				.map_err(|e| anyhow::anyhow!("Unknown proxy resolution {resolution}: {e}"))?;
			self.variant = ProxyVariantConfig::new(resolution);
		}

		if let Some(regenerate) = settings.get("regenerate").and_then(|v| v.as_bool()) {
			self.regenerate = regenerate;
		}

		Ok(self)
	}

	pub fn should_process(&self, entry: &ProcessorEntry) -> bool {
		if !self.enabled {
			return false;
		}

		if !matches!(entry.kind, EntryKind::File) {
			return false;
		}

		if entry.content_id.is_none() {
			return false;
		}

		let is_small_enough = self
			.max_file_size_gb
			.is_none_or(|max| entry.size / (1024 * 1024 * 1024) <= max);
		let supported = is_small_enough
			&& formats::cover_type(&SidecarKind::Proxy, entry.mime_type.as_deref(), entry.size);
		if !supported {
			debug!(
				"Skipping proxy generation for {}: not a video or too large ({} bytes)",
				entry.path.display(),
				entry.size
			);
		}
		supported
	}

	pub async fn process(
		&self,
		db: &sea_orm::DatabaseConnection,
		entry: &ProcessorEntry,
	) -> Result<ProcessorResult> {
		self.process_and_log(db, entry, &|line| debug!("{line}"))
			.await
	}

	/// Like `process`, for a job that tells people in `log` which encoder it uses.
	pub(crate) async fn process_and_log(
		&self,
		db: &sea_orm::DatabaseConnection,
		entry: &ProcessorEntry,
		log: &(dyn Fn(String) + Send + Sync),
	) -> Result<ProcessorResult> {
		if !self.enabled {
			return Ok(ProcessorResult::success(0, 0));
		}

		// Get content UUID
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

		debug!(
			"→ Generating proxy {} for: {}",
			self.variant.variant,
			entry.path.display()
		);

		// Call shared generation function
		let count = super::generate_proxy_for_file(
			&self.library,
			&content_uuid,
			&entry.path,
			&[self.variant.clone()],
			self.use_hardware_accel,
			self.regenerate,
			log,
		)
		.await
		.map_err(|e| anyhow::anyhow!("Proxy generation failed: {}", e))?;

		if count > 0 {
			debug!(
				"✓ Generated proxy {} for: {}",
				self.variant.variant,
				entry.path.display()
			);
		}

		Ok(ProcessorResult::success(count, 0))
	}

	pub fn name(&self) -> &'static str {
		"proxy"
	}
}
