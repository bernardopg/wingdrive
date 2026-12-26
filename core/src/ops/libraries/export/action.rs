//! Library export action handler

use super::input::LibraryExportInput;
use crate::{
	context::CoreContext,
	infra::action::{error::ActionError, LibraryAction},
	library::{backup::written_files, sharing::ShareTarget, LibraryError},
};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LibraryExportAction {
	input: LibraryExportInput,
}

impl LibraryExportAction {
	/// Create a new library export action
	pub fn new(input: LibraryExportInput) -> Self {
		Self { input }
	}
}

// Implement LibraryAction
impl LibraryAction for LibraryExportAction {
	type Input = LibraryExportInput;
	type Output = super::output::LibraryExportOutput;

	fn from_input(input: LibraryExportInput) -> Result<Self, String> {
		Ok(LibraryExportAction::new(input))
	}

	async fn execute(
		self,
		library: std::sync::Arc<crate::library::Library>,
		_context: Arc<CoreContext>,
	) -> Result<Self::Output, ActionError> {
		// The databases in a backup keep the library password. Previews do not.
		if library.is_protected() && (self.input.include_thumbnails || self.input.include_previews)
		{
			library
				.sharing_gate()
				.check(ShareTarget::PlainExport)
				.await?;
		}
		let export_path = &self.input.export_path;
		if let Some(parent) = export_path.parent() {
			if !parent.exists() {
				return Err(ActionError::Validation {
					field: "export_path".to_string(),
					message: "Export directory does not exist".to_string(),
				});
			}
		}

		let manifest = library
			.export_backup(
				export_path,
				self.input.include_thumbnails,
				self.input.include_previews,
			)
			.await
			.map_err(|e| match e {
				LibraryError::Backup(_) | LibraryError::AlreadyExists(_) => {
					ActionError::Validation {
						field: "export_path".to_string(),
						message: e.to_string(),
					}
				}
				other => ActionError::Internal(other.to_string()),
			})?;

		Ok(super::output::LibraryExportOutput {
			library_id: manifest.library_id,
			library_name: manifest.library_name.clone(),
			exported_files: written_files(export_path, &manifest)
				.iter()
				.map(|path| path.to_string_lossy().to_string())
				.collect(),
			export_path: self.input.export_path,
		})
	}

	fn action_kind(&self) -> &'static str {
		"library.export"
	}
}

// Register action
crate::register_library_action!(LibraryExportAction, "libraries.export");
