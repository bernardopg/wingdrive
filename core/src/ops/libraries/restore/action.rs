//! Library restore action handler

use super::{input::LibraryRestoreInput, output::LibraryRestoreOutput};
use crate::{
	context::CoreContext,
	infra::action::{error::ActionError, CoreAction},
	library::LibraryError,
};
use std::sync::Arc;

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct LibraryRestoreAction {
	input: LibraryRestoreInput,
}

impl CoreAction for LibraryRestoreAction {
	type Input = LibraryRestoreInput;
	type Output = LibraryRestoreOutput;

	fn from_input(input: LibraryRestoreInput) -> Result<Self, String> {
		Ok(Self { input })
	}

	async fn execute(self, context: Arc<CoreContext>) -> Result<Self::Output, ActionError> {
		let library = context
			.libraries()
			.await
			.restore_library(
				&self.input.backup_path,
				context.clone(),
				self.input.password.as_ref(),
			)
			.await
			.map_err(|e| match e {
				LibraryError::Backup(_)
				| LibraryError::AlreadyOpen(_)
				| LibraryError::AlreadyExists(_) => ActionError::Validation {
					field: "backup_path".to_string(),
					message: e.to_string(),
				},
				other => ActionError::Internal(other.to_string()),
			})?;

		Ok(LibraryRestoreOutput {
			library_id: library.id(),
			name: library.name().await,
			path: library.path().to_path_buf(),
		})
	}

	fn action_kind(&self) -> &'static str {
		"library.restore"
	}
}

crate::register_core_action!(LibraryRestoreAction, "libraries.restore");
