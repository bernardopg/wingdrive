//! File rename action handler

use super::input::FileRenameInput;
use super::validation::validate_filename;
use crate::{
	context::CoreContext,
	domain::addressing::WingPath,
	infra::{
		action::{
			context::{sanitize_action_input, ActionContext, ActionContextProvider},
			error::ActionError,
			LibraryAction, ValidationResult,
		},
		job::{handle::JobReceipt, types::JobPriority},
	},
	ops::files::copy::job::{same_entry, FileCopyJob},
};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

/// Action for renaming a file or directory
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FileRenameAction {
	/// The file or directory to rename
	pub target: WingPath,
	/// The new name (filename only, no path)
	pub new_name: String,
}

impl FileRenameAction {
	/// Create a new rename action
	pub fn new(target: WingPath, new_name: impl Into<String>) -> Self {
		Self {
			target,
			new_name: new_name.into(),
		}
	}
}

impl LibraryAction for FileRenameAction {
	type Input = FileRenameInput;
	type Output = JobReceipt;

	fn from_input(input: Self::Input) -> Result<Self, String> {
		Ok(FileRenameAction {
			target: input.target,
			new_name: input.new_name,
		})
	}

	async fn validate(
		&self,
		_library: &Arc<crate::library::Library>,
		_context: Arc<CoreContext>,
	) -> Result<ValidationResult, ActionError> {
		// Validate the new filename
		validate_filename(&self.new_name).map_err(|e| ActionError::Validation {
			field: "new_name".to_string(),
			message: e.to_string(),
		})?;

		// Validate target is not a Content or Sidecar path (these cannot be renamed directly)
		match &self.target {
			WingPath::Content { .. } => {
				return Err(ActionError::Validation {
					field: "target".to_string(),
					message: "Cannot rename content-addressed files directly".to_string(),
				});
			}
			WingPath::Sidecar { .. } => {
				return Err(ActionError::Validation {
					field: "target".to_string(),
					message: "Cannot rename sidecar files directly".to_string(),
				});
			}
			// The job renames on the disk of this device or in a cloud volume only.
			WingPath::Physical { .. } if !self.target.is_local() => {
				return Err(ActionError::Validation {
					field: "target".to_string(),
					message: format!("{} is not on this device", self.target.display()),
				});
			}
			_ => {}
		}

		// Refuse a name that is taken before queueing the job, so the person sees
		// the conflict now. A case-only rename on a case-insensitive volume finds
		// the target itself, which is not a conflict.
		if let Some(path) = self.target.as_local_path() {
			if let Some(parent) = path.parent() {
				let destination = WingPath::local(parent.join(&self.new_name));
				let taken = destination
					.as_local_path()
					.is_some_and(|path| std::fs::symlink_metadata(path).is_ok());
				if taken && !same_entry(&self.target, &destination).await {
					return Err(ActionError::Validation {
						field: "new_name".to_string(),
						message: format!("An item named \"{}\" already exists", self.new_name),
					});
				}
			}
		}

		Ok(ValidationResult::Success { metadata: None })
	}

	async fn execute(
		self,
		library: Arc<crate::library::Library>,
		_context: Arc<CoreContext>,
	) -> Result<Self::Output, ActionError> {
		// Use FileCopyJob::new_rename which handles the rename as a move operation.
		// The context names the job after the item in the job list and notifications.
		let action_context = self.create_action_context();
		let job = FileCopyJob::new_rename(self.target, self.new_name);

		let job_handle = library
			.jobs()
			.dispatch_with_priority(job, JobPriority::NORMAL, Some(action_context))
			.await
			.map_err(ActionError::Job)?;

		Ok(job_handle.into())
	}

	fn action_kind(&self) -> &'static str {
		"files.rename"
	}
}

impl ActionContextProvider for FileRenameAction {
	fn create_action_context(&self) -> ActionContext {
		ActionContext::new(
			Self::action_type_name(),
			sanitize_action_input(self),
			serde_json::json!({ "new_name": self.new_name }),
		)
	}

	fn action_type_name() -> &'static str
	where
		Self: Sized,
	{
		"files.rename"
	}
}

// Register with the action-centric registry
crate::register_library_action!(FileRenameAction, "files.rename");

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn the_job_context_names_the_renamed_item() {
		let action = FileRenameAction::new(
			WingPath::local(std::path::PathBuf::from("/test/file.txt")),
			"newname.txt",
		);
		let context = action.create_action_context();
		assert_eq!(context.action_type, "files.rename");
		assert_eq!(
			context.action_input["target"]["Physical"]["path"],
			"/test/file.txt"
		);
		assert_eq!(context.action_input["new_name"], "newname.txt");
	}

	#[test]
	fn test_action_creation() {
		let target = WingPath::local(std::path::PathBuf::from("/test/file.txt"));
		let action = FileRenameAction::new(target, "newname.txt");
		assert_eq!(action.new_name, "newname.txt");
	}

	#[test]
	fn test_cloud_rename_targets_the_same_folder() {
		let input = FileRenameInput::new(
			WingPath::Cloud {
				service: crate::volume::backend::CloudServiceType::S3,
				identifier: "bucket".into(),
				path: "docs/file.txt".into(),
			},
			"renamed.txt",
		);
		let action = FileRenameAction::from_input(input).unwrap();
		let job = FileCopyJob::new_rename(action.target, action.new_name);
		assert_eq!(
			job.destination,
			WingPath::Cloud {
				service: crate::volume::backend::CloudServiceType::S3,
				identifier: "bucket".into(),
				path: "docs/renamed.txt".into(),
			}
		);
	}
}
