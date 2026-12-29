//! OCR action handlers

use crate::{
	context::CoreContext,
	infra::action::{error::ActionError, LibraryAction},
};
use serde::{Deserialize, Serialize};
use specta::Type;
use std::sync::Arc;
use uuid::Uuid;

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct ExtractTextInput {
	/// UUID of the entry to extract text from
	pub entry_uuid: Uuid,
	/// Languages to use for OCR (e.g., ["eng", "spa"])
	pub languages: Option<Vec<String>>,
	/// Force re-extraction even if text exists
	pub force: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct ExtractTextOutput {
	/// Job ID for tracking OCR progress
	pub job_id: String,
}

/// Refuses every request, because nothing can read text yet.
///
/// The operation stays for clients that know it: they get a reason instead of an unknown method.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExtractTextAction {
	input: ExtractTextInput,
}

impl ExtractTextAction {
	pub fn new(input: ExtractTextInput) -> Self {
		Self { input }
	}
}

impl LibraryAction for ExtractTextAction {
	type Input = ExtractTextInput;
	type Output = ExtractTextOutput;

	fn from_input(input: ExtractTextInput) -> Result<Self, String> {
		Ok(Self::new(input))
	}

	async fn execute(
		self,
		_library: Arc<crate::library::Library>,
		_context: Arc<CoreContext>,
	) -> Result<Self::Output, ActionError> {
		Err(ActionError::InvalidInput(super::NO_ENGINE.to_string()))
	}

	fn action_kind(&self) -> &'static str {
		"media.ocr.extract"
	}
}

crate::register_library_action!(ExtractTextAction, "media.ocr.extract");
