//! Create folder action handler

use super::input::CreateFolderInput;
use super::output::CreateFolderOutput;
use crate::{
	context::CoreContext,
	domain::addressing::{WingPath, WingPathBatch},
	infra::{
		action::{context::ActionContext, error::ActionError, LibraryAction, ValidationResult},
		job::types::JobPriority,
	},
	ops::files::{
		copy::job::{FileCopyJob, MoveMode},
		journal,
		rename::validation::validate_filename,
	},
	volume::{LocalBackend, VolumeBackend},
};
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use tracing::debug;

/// Action for creating a new folder
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreateFolderAction {
	/// Parent directory where the folder will be created
	pub parent: WingPath,
	/// Name for the new folder
	pub name: String,
	/// Optional items to move into the new folder after creation
	pub items: Vec<WingPath>,
}

impl CreateFolderAction {
	/// Create a new folder action
	pub fn new(parent: WingPath, name: impl Into<String>) -> Self {
		Self {
			parent,
			name: name.into(),
			items: Vec::new(),
		}
	}

	/// Create a folder action with items to move
	pub fn with_items(parent: WingPath, name: impl Into<String>, items: Vec<WingPath>) -> Self {
		Self {
			parent,
			name: name.into(),
			items,
		}
	}
}

impl LibraryAction for CreateFolderAction {
	type Input = CreateFolderInput;
	type Output = CreateFolderOutput;

	fn from_input(input: Self::Input) -> Result<Self, String> {
		Ok(CreateFolderAction {
			parent: input.parent,
			name: input.name,
			items: input.items,
		})
	}

	async fn validate(
		&self,
		_library: &Arc<crate::library::Library>,
		_context: Arc<CoreContext>,
	) -> Result<ValidationResult, ActionError> {
		// Validate folder name
		validate_filename(&self.name).map_err(|e| ActionError::Validation {
			field: "name".to_string(),
			message: e.to_string(),
		})?;

		// Validate parent is a physical or cloud path (not Content/Sidecar)
		match &self.parent {
			// The other device can have a folder at this path too, and it is the one that is meant.
			WingPath::Physical { .. } if !self.parent.is_local() => {
				return Err(ActionError::Validation {
					field: "parent".to_string(),
					message: format!("{} is not on this device", self.parent.display()),
				});
			}
			WingPath::Physical { .. } | WingPath::Cloud { .. } => {}
			WingPath::Content { .. } => {
				return Err(ActionError::Validation {
					field: "parent".to_string(),
					message: "Cannot create folders in content-addressed storage".to_string(),
				});
			}
			WingPath::Sidecar { .. } => {
				return Err(ActionError::Validation {
					field: "parent".to_string(),
					message: "Cannot create folders in sidecar storage".to_string(),
				});
			}
		}

		Ok(ValidationResult::Success { metadata: None })
	}

	async fn execute(
		self,
		library: Arc<crate::library::Library>,
		context: Arc<CoreContext>,
	) -> Result<Self::Output, ActionError> {
		// Construct the destination folder path
		let folder_path = self.parent.join(&self.name);

		debug!(
			"Creating folder: {} in parent: {}",
			self.name,
			self.parent.display()
		);

		// Create the directory based on path type
		match &folder_path {
			WingPath::Physical { path, .. } => {
				// Use LocalBackend to create the directory
				let backend = LocalBackend::new(path.parent().unwrap_or(path));
				backend.create_directory(path, false).await.map_err(|e| {
					ActionError::Internal(format!("Failed to create directory: {}", e))
				})?;
			}
			WingPath::Cloud { .. } => {
				let (backend, remote_path) =
					crate::ops::cloud_sync::resolve_remote(&context, &folder_path)
						.await
						.map_err(ActionError::InvalidInput)?;
				let failed = |e: crate::volume::VolumeError| {
					ActionError::Internal(format!("Failed to create folder: {e}"))
				};
				if backend.exists(&remote_path).await.map_err(failed)? {
					return Err(ActionError::Validation {
						field: "name".to_string(),
						message: format!("An item named \"{}\" already exists", self.name),
					});
				}
				backend
					.create_directory(&remote_path, false)
					.await
					.map_err(failed)?;
			}
			_ => {
				return Err(ActionError::Internal(
					"Unexpected path type after validation".to_string(),
				));
			}
		}

		crate::ops::files::forget_listing_around(&context, &folder_path);

		// If items were provided, dispatch a move job
		if !self.items.is_empty() {
			debug!(
				"Moving {} items into new folder: {}",
				self.items.len(),
				folder_path.display()
			);

			// Shaped like a copy action's input, so the job list says "Moving" and names
			// the first item, as it does for a move.
			let action_context = ActionContext::new(
				"files.move",
				serde_json::json!({
					"sources": { "paths": &self.items },
					"destination": &folder_path,
				}),
				serde_json::json!({
					"sources": self.items.len(),
					"destination": folder_path.to_string(),
				}),
			);
			let job = FileCopyJob::new_move(
				WingPathBatch::new(self.items),
				folder_path.clone(),
				MoveMode::Move,
			);

			let job_handle = library
				.jobs()
				.dispatch_with_priority(job, JobPriority::NORMAL, Some(action_context))
				.await
				.map_err(ActionError::Job)?;

			Ok(CreateFolderOutput::with_items(
				folder_path,
				job_handle.into(),
			))
		} else {
			// Moved items are journaled by their job; an empty folder by itself.
			let undo_id = match folder_path.as_local_path() {
				Some(path) => {
					journal::record_created(library.jobs().database().conn(), "create", path).await
				}
				None => None,
			};
			Ok(CreateFolderOutput::without_items(folder_path).with_undo(undo_id))
		}
	}

	fn action_kind(&self) -> &'static str {
		"files.createFolder"
	}
}

// Register with the action-centric registry
crate::register_library_action!(CreateFolderAction, "files.createFolder");

#[cfg(test)]
mod tests {
	use super::*;
	use std::path::PathBuf;

	#[test]
	fn test_action_creation() {
		let parent = WingPath::local(PathBuf::from("/test"));
		let action = CreateFolderAction::new(parent, "new_folder");
		assert_eq!(action.name, "new_folder");
		assert!(action.items.is_empty());
	}

	#[test]
	fn test_action_with_items() {
		let parent = WingPath::local(PathBuf::from("/test"));
		let items = vec![
			WingPath::local(PathBuf::from("/test/file1.txt")),
			WingPath::local(PathBuf::from("/test/file2.txt")),
		];
		let action = CreateFolderAction::with_items(parent, "new_folder", items);
		assert_eq!(action.name, "new_folder");
		assert_eq!(action.items.len(), 2);
	}
}
