//! Thumbstrip generation action handlers

use crate::{
	context::CoreContext,
	infra::action::{error::ActionError, LibraryAction},
};
use specta::Type;
use std::sync::Arc;
use uuid::Uuid;

#[cfg(feature = "ffmpeg")]
use {
	super::processor::ThumbstripProcessor,
	crate::ops::{media::source, sidecar::SidecarKind},
};

/// Generate thumbstrip for a single video file
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, Type)]
pub struct GenerateThumbstripInput {
	/// UUID of the entry to generate thumbstrip for
	pub entry_uuid: Uuid,
	/// Optional variant names (defaults to thumbstrip_preview)
	pub variants: Option<Vec<String>>,
	/// Force regeneration even if thumbstrip exists
	pub force: bool,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, Type)]
pub struct GenerateThumbstripOutput {
	/// Number of thumbstrips generated
	pub generated_count: usize,
	/// Variant names that were generated
	pub variants: Vec<String>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct GenerateThumbstripAction {
	input: GenerateThumbstripInput,
}

impl GenerateThumbstripAction {
	pub fn new(input: GenerateThumbstripInput) -> Self {
		Self { input }
	}
}

impl LibraryAction for GenerateThumbstripAction {
	type Input = GenerateThumbstripInput;
	type Output = GenerateThumbstripOutput;

	fn from_input(input: GenerateThumbstripInput) -> Result<Self, String> {
		Ok(Self::new(input))
	}

	async fn execute(
		self,
		library: Arc<crate::library::Library>,
		_context: Arc<CoreContext>,
	) -> Result<Self::Output, ActionError> {
		#[cfg(feature = "ffmpeg")]
		{
			let source =
				source::for_request(&library, &SidecarKind::Thumbstrip, self.input.entry_uuid)
					.await?;

			// Create thumbstrip processor with custom settings
			let mut processor =
				ThumbstripProcessor::new(library.clone()).with_regenerate(self.input.force);

			// Apply custom variants if provided
			if let Some(variant_names) = &self.input.variants {
				let settings = serde_json::json!({
					"variants": variant_names,
				});
				processor = processor
					.with_settings(&settings)
					.map_err(|e| ActionError::Internal(format!("Invalid settings: {}", e)))?;
			}

			// Process the file
			let result = processor
				.process(library.db().conn(), &source)
				.await
				.map_err(|e| {
					ActionError::Internal(format!("Thumbstrip generation failed: {}", e))
				})?;

			if !result.success {
				return Err(ActionError::Internal(
					result.error.unwrap_or_else(|| "Unknown error".to_string()),
				));
			}

			// Get variant names
			let variant_names: Vec<String> = processor
				.variants
				.iter()
				.map(|v| v.variant.as_str().to_string())
				.collect();

			Ok(GenerateThumbstripOutput {
				generated_count: result.artifacts_created,
				variants: variant_names,
			})
		}

		#[cfg(not(feature = "ffmpeg"))]
		{
			Err(ActionError::InvalidInput(
				"Thumbstrip generation feature is not enabled. Please rebuild the daemon with --features ffmpeg".to_string()
			))
		}
	}

	fn action_kind(&self) -> &'static str {
		"media.thumbstrip.generate"
	}
}

crate::register_library_action!(GenerateThumbstripAction, "media.thumbstrip.generate");
