//! Thumbnail generation action handlers

use super::{
	config::{ThumbnailVariantConfig, ThumbnailVariants},
	job::{ThumbnailJob, ThumbnailJobConfig},
	processor::ThumbnailProcessor,
};
use crate::{
	context::CoreContext,
	domain::addressing::WingPath,
	infra::action::{error::ActionError, LibraryAction},
	ops::{indexing::path_resolver::PathResolver, media::source, sidecar::SidecarKind},
};
use sea_orm::{DbBackend, FromQueryResult, Statement};
use specta::Type;
use std::path::PathBuf;
use std::sync::Arc;
use uuid::Uuid;

/// Asks for one size of thumbnails of some files.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, Type)]
pub struct ThumbnailInput {
	/// Indexed files and folders of this device. A folder stands for every file below it, and an
	/// empty list for the whole library.
	pub paths: Vec<PathBuf>,
	/// The longest side in pixels: 128, 256, 512, 1024 or 2048
	pub size: u32,
	/// From 1 to 100, or `None` for the setting of the library. It counts for the thumbnails that
	/// this request makes. One that exists already stays as it is without `force`.
	pub quality: Option<u8>,
	/// Makes thumbnails again that exist already
	#[serde(default)]
	pub force: bool,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct ThumbnailAction {
	input: ThumbnailInput,
}

impl ThumbnailAction {
	pub fn new(input: ThumbnailInput) -> Self {
		Self { input }
	}
}

impl LibraryAction for ThumbnailAction {
	type Input = ThumbnailInput;
	type Output = crate::infra::job::handle::JobReceipt;

	fn from_input(input: ThumbnailInput) -> Result<Self, String> {
		Ok(ThumbnailAction::new(input))
	}

	async fn execute(
		self,
		library: std::sync::Arc<crate::library::Library>,
		_context: Arc<CoreContext>,
	) -> Result<Self::Output, ActionError> {
		let ThumbnailInput {
			paths,
			size,
			quality,
			force,
		} = self.input;
		let Some(variant) = ThumbnailVariants::from_size(size) else {
			let sizes = ThumbnailVariants::SIZES.map(|size| size.to_string());
			return Err(ActionError::InvalidInput(format!(
				"There are no thumbnails of {size} pixels. Choose one of {}",
				sizes.join(", ")
			)));
		};
		let variants = match quality {
			Some(quality @ 1..=100) => vec![ThumbnailVariantConfig { quality, ..variant }],
			Some(quality) => {
				return Err(ActionError::InvalidInput(format!(
					"The quality has to be from 1 to 100, not {quality}"
				)))
			}
			None => library.thumbnail_variants(vec![variant]).await,
		};
		let config = ThumbnailJobConfig {
			regenerate: force,
			..ThumbnailJobConfig::with_variants(variants)
		};
		let job = if paths.is_empty() {
			ThumbnailJob::new(config)
		} else {
			ThumbnailJob::for_entries(files_at(&library, &paths).await?, config)
		};
		let job_handle = library
			.jobs()
			.dispatch(job)
			.await
			.map_err(ActionError::Job)?;
		Ok(job_handle.into())
	}

	fn action_kind(&self) -> &'static str {
		"media.thumbnail"
	}
}

crate::register_library_action!(ThumbnailAction, "media.thumbnail");

/// The indexed files at `paths` and below the folders among them, each one once.
async fn files_at(
	library: &crate::library::Library,
	paths: &[PathBuf],
) -> Result<Vec<Uuid>, ActionError> {
	#[derive(FromQueryResult)]
	struct Row {
		uuid: Uuid,
	}

	let db = library.db().conn();
	let this_device = library.this_device();
	let mut files = std::collections::BTreeSet::new();
	for path in paths {
		let entry = PathResolver::resolve_to_entry(db, this_device, &WingPath::local(path))
			.await
			.map_err(ActionError::SeaOrm)?
			.ok_or_else(|| {
				ActionError::InvalidInput(format!("{} is not indexed", path.display()))
			})?;
		// The closure of a file is the file itself.
		let rows = Row::find_by_statement(Statement::from_sql_and_values(
			DbBackend::Sqlite,
			"SELECT e.uuid FROM entry_closure c
			 JOIN entries e ON e.id = c.descendant_id
			 WHERE c.ancestor_id = ? AND e.kind = 0 AND e.uuid IS NOT NULL",
			[entry.id.into()],
		))
		.all(db)
		.await
		.map_err(ActionError::SeaOrm)?;
		files.extend(rows.into_iter().map(|row| row.uuid));
	}
	Ok(files.into_iter().collect())
}

// ============================================================================
// Regenerate Thumbnail Action (for single file UI triggering)
// ============================================================================

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, Type)]
pub struct RegenerateThumbnailInput {
	/// UUID of the entry to regenerate thumbnails for
	pub entry_uuid: Uuid,
	/// Optional variant names (defaults to grid@1x, grid@2x, detail@1x)
	pub variants: Option<Vec<String>>,
	/// Force regeneration even if thumbnails exist
	pub force: bool,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, Type)]
pub struct RegenerateThumbnailOutput {
	pub generated_count: usize,
	pub variants: Vec<String>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct RegenerateThumbnailAction {
	input: RegenerateThumbnailInput,
}

impl RegenerateThumbnailAction {
	pub fn new(input: RegenerateThumbnailInput) -> Self {
		Self { input }
	}
}

impl LibraryAction for RegenerateThumbnailAction {
	type Input = RegenerateThumbnailInput;
	type Output = RegenerateThumbnailOutput;

	fn from_input(input: RegenerateThumbnailInput) -> Result<Self, String> {
		Ok(Self::new(input))
	}

	async fn execute(
		self,
		library: Arc<crate::library::Library>,
		_context: Arc<CoreContext>,
	) -> Result<Self::Output, ActionError> {
		let source =
			source::for_request(&library, &SidecarKind::Thumb, self.input.entry_uuid).await?;

		// Create thumbnail processor
		let mut processor =
			ThumbnailProcessor::new(library.clone()).with_regenerate(self.input.force);

		if let Some(variant_names) = &self.input.variants {
			let settings = serde_json::json!({ "variants": variant_names });
			processor = processor
				.with_settings(&settings)
				.map_err(|e| ActionError::Internal(format!("Invalid settings: {}", e)))?;
		}

		let result = processor
			.process(library.db().conn(), &source)
			.await
			.map_err(|e| ActionError::Internal(format!("Thumbnail generation failed: {}", e)))?;

		if !result.success {
			return Err(ActionError::Internal(
				result.error.unwrap_or_else(|| "Unknown error".to_string()),
			));
		}

		let variant_names: Vec<String> = processor
			.variants
			.iter()
			.map(|v| v.variant.as_str().to_string())
			.collect();

		Ok(RegenerateThumbnailOutput {
			generated_count: result.artifacts_created,
			variants: variant_names,
		})
	}

	fn action_kind(&self) -> &'static str {
		"media.thumbnail.regenerate"
	}
}

crate::register_library_action!(RegenerateThumbnailAction, "media.thumbnail.regenerate");
