//! Proxy generation action handlers

use super::processor::ProxyProcessor;
use crate::{
	context::CoreContext,
	infra::action::{error::ActionError, LibraryAction},
	ops::{media::source, sidecar::SidecarKind},
};
use specta::Type;
use std::sync::Arc;
use uuid::Uuid;

/// Generate proxy for a single video file
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, Type)]
pub struct GenerateProxyInput {
	/// UUID of the entry to generate proxy for
	pub entry_uuid: Uuid,
	/// Proxy resolution (scrubbing, ultra_low, quick, editing)
	pub resolution: Option<String>,
	/// Force regeneration even if proxy exists
	pub force: bool,
	/// Use hardware acceleration if available
	pub use_hardware_accel: Option<bool>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, Type)]
pub struct GenerateProxyOutput {
	/// Number of proxies generated
	pub generated_count: usize,
	/// Variant names that were generated
	pub variants: Vec<String>,
	/// Total encoding time in seconds
	pub encoding_time_secs: u64,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct GenerateProxyAction {
	input: GenerateProxyInput,
}

impl GenerateProxyAction {
	pub fn new(input: GenerateProxyInput) -> Self {
		Self { input }
	}
}

impl LibraryAction for GenerateProxyAction {
	type Input = GenerateProxyInput;
	type Output = GenerateProxyOutput;

	fn from_input(input: GenerateProxyInput) -> Result<Self, String> {
		Ok(Self::new(input))
	}

	async fn execute(
		self,
		library: Arc<crate::library::Library>,
		_context: Arc<CoreContext>,
	) -> Result<Self::Output, ActionError> {
		let source =
			source::for_request(&library, &SidecarKind::Proxy, self.input.entry_uuid).await?;

		// Create proxy processor with custom settings
		let use_hw = self.input.use_hardware_accel.unwrap_or(true);

		let mut settings = serde_json::json!({
			"enabled": true, // Enable for manual triggering
			"use_hardware_accel": use_hw,
			"regenerate": self.input.force,
		});
		if let Some(resolution) = &self.input.resolution {
			settings["resolution"] = serde_json::json!(resolution);
		}
		let processor = ProxyProcessor::new(library.clone())
			.with_settings(&settings)
			.map_err(|e| ActionError::Internal(format!("Invalid settings: {}", e)))?;

		// Time the operation
		let start = std::time::Instant::now();

		// Process the file
		let result = processor
			.process(library.db().conn(), &source)
			.await
			.map_err(|e| ActionError::Internal(format!("Proxy generation failed: {}", e)))?;

		let encoding_time = start.elapsed().as_secs();

		if !result.success {
			return Err(ActionError::Internal(
				result.error.unwrap_or_else(|| "Unknown error".to_string()),
			));
		}

		// Get variant name
		let variant_names = vec![processor.variant.variant.as_str().to_string()];

		Ok(GenerateProxyOutput {
			generated_count: result.artifacts_created,
			variants: variant_names,
			encoding_time_secs: encoding_time,
		})
	}

	fn action_kind(&self) -> &'static str {
		"media.proxy.generate"
	}
}

crate::register_library_action!(GenerateProxyAction, "media.proxy.generate");
