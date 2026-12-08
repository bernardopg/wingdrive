//! File delete action handler

use super::input::FileDeleteInput;
use super::job::{DeleteJob, DeleteOptions};
use crate::{
	context::CoreContext,
	domain::addressing::{WingPath, WingPathBatch},
	infra::{
		action::{
			context::{sanitize_action_input, ActionContext, ActionContextProvider},
			error::ActionError,
			LibraryAction,
		},
		job::{handle::JobHandle, types::JobPriority},
	},
};
use serde::{Deserialize, Serialize};
use std::{path::PathBuf, sync::Arc};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FileDeleteAction {
	pub targets: WingPathBatch,
	pub options: DeleteOptions,
}

impl FileDeleteAction {
	/// Create a new file delete action
	pub fn new(targets: WingPathBatch, options: DeleteOptions) -> Self {
		Self { targets, options }
	}

	/// Create a delete action with default options
	pub fn with_defaults(targets: WingPathBatch) -> Self {
		Self::new(targets, DeleteOptions::default())
	}
}

impl ActionContextProvider for FileDeleteAction {
	fn create_action_context(&self) -> ActionContext {
		ActionContext::new(
			Self::action_type_name(),
			sanitize_action_input(self),
			serde_json::json!({
				"targets": self.targets.paths.len(),
				"permanent": self.options.permanent,
			}),
		)
	}

	fn action_type_name() -> &'static str
	where
		Self: Sized,
	{
		"files.delete"
	}
}

// Implement the unified LibraryAction
impl LibraryAction for FileDeleteAction {
	type Input = FileDeleteInput;
	type Output = crate::infra::job::handle::JobReceipt;

	fn from_input(input: Self::Input) -> Result<Self, String> {
		Ok(FileDeleteAction {
			targets: input.targets,
			options: DeleteOptions {
				permanent: input.permanent,
				recursive: input.recursive,
			},
		})
	}

	async fn execute(
		self,
		library: std::sync::Arc<crate::library::Library>,
		context: Arc<CoreContext>,
	) -> Result<Self::Output, ActionError> {
		// The context names the job after the first item in the job list and notifications.
		let action_context = self.create_action_context();
		// `permanent` arrives only after the client confirmed it (the UI
		// dialog or the CLI prompt), so the action carries that confirmation.
		let job = if self.options.permanent {
			DeleteJob::permanent(self.targets, true)
		} else {
			DeleteJob::trash(self.targets)
		};

		let job_handle = library
			.jobs()
			.dispatch_with_priority(job, JobPriority::NORMAL, Some(action_context))
			.await
			.map_err(ActionError::Job)?;

		Ok(job_handle.into())
	}

	fn action_kind(&self) -> &'static str {
		"files.delete"
	}

	async fn validate(
		&self,
		_library: &std::sync::Arc<crate::library::Library>,
		context: std::sync::Arc<crate::context::CoreContext>,
	) -> Result<crate::infra::action::ValidationResult, ActionError> {
		// Validate targets
		if self.targets.paths.is_empty() {
			return Err(ActionError::Validation {
				field: "targets".to_string(),
				message: "At least one target file must be specified".to_string(),
			});
		}

		// The delete job always removes folders with everything in them, so a
		// caller that asked for no recursion is refused before anything is lost.
		if !self.options.recursive {
			for path in self
				.targets
				.paths
				.iter()
				.filter_map(WingPath::as_local_path)
			{
				if folder_has_contents(path).await {
					return Err(ActionError::Validation {
						field: "recursive".to_string(),
						message: format!(
							"{} is a folder with contents; deleting it needs recursive",
							path.display()
						),
					});
				}
			}
			// Cloud backends delete a folder with everything in it too, and the check
			// above only read local paths.
			for path in self.targets.paths.iter().filter(|p| p.is_cloud()) {
				if cloud_folder_has_contents(&context, path).await {
					return Err(ActionError::Validation {
						field: "recursive".to_string(),
						message: format!(
							"{path} is a folder with contents; deleting it needs recursive"
						),
					});
				}
			}
		}

		Ok(crate::infra::action::ValidationResult::Success { metadata: None })
	}
}

// Register this action with the new registry
crate::register_library_action!(FileDeleteAction, "files.delete");

/// Whether `path` is a real folder, not a link to one, with at least one entry.
async fn folder_has_contents(path: &std::path::Path) -> bool {
	let is_folder = tokio::fs::symlink_metadata(path)
		.await
		.is_ok_and(|metadata| metadata.is_dir());
	if !is_folder {
		return false;
	}
	match tokio::fs::read_dir(path).await {
		Ok(mut entries) => entries.next_entry().await.ok().flatten().is_some(),
		// An unreadable folder may still hold files, so treat it as not empty.
		Err(_) => true,
	}
}

/// Whether a cloud path names a folder that holds anything.
///
/// A path whose volume or metadata cannot be read counts as empty, so the job reports
/// the failure itself.
async fn cloud_folder_has_contents(context: &CoreContext, path: &WingPath) -> bool {
	let Some((service, identifier, cloud_path)) = path.as_cloud() else {
		return false;
	};
	let Some(volume) = context
		.volume_manager
		.find_cloud_volume(service, identifier)
		.await
	else {
		return false;
	};
	let Some(backend) = volume.backend.as_ref() else {
		return false;
	};
	let cloud_path = std::path::Path::new(cloud_path);
	match backend.metadata(cloud_path).await {
		Ok(metadata) if metadata.kind == crate::ops::indexing::state::EntryKind::Directory => {
			backend
				.read_dir(cloud_path)
				.await
				.is_ok_and(|entries| !entries.is_empty())
		}
		_ => false,
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn the_job_context_names_the_first_target() {
		let action = FileDeleteAction::with_defaults(WingPathBatch::new(vec![
			WingPath::local(PathBuf::from("/test/a.txt")),
			WingPath::local(PathBuf::from("/test/b.txt")),
		]));
		let context = action.create_action_context();
		assert_eq!(context.action_type, "files.delete");
		assert_eq!(
			context.action_input["targets"]["paths"][0]["Physical"]["path"],
			"/test/a.txt"
		);
		assert_eq!(context.context["targets"], 2);
	}
}
