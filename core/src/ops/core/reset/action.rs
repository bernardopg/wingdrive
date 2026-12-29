use super::{input::ResetDataInput, output::ResetDataOutput};
use crate::infra::action::{error::ActionError, CoreAction};
use std::{path::Path, sync::Arc};
use tracing::{error, info, warn};

pub struct ResetDataAction {
	input: ResetDataInput,
}

impl CoreAction for ResetDataAction {
	type Output = ResetDataOutput;
	type Input = ResetDataInput;

	fn from_input(input: Self::Input) -> std::result::Result<Self, String> {
		Ok(Self { input })
	}

	async fn execute(
		self,
		context: Arc<crate::context::CoreContext>,
	) -> std::result::Result<Self::Output, ActionError> {
		if !self.input.confirm {
			return Err(ActionError::InvalidInput(
				"Reset must be confirmed".to_string(),
			));
		}

		info!("Starting data reset operation");

		let data_dir = &context.data_dir;

		if !data_dir.exists() {
			warn!("Data directory does not exist: {:?}", data_dir);
			return Ok(ResetDataOutput {
				success: false,
				message: "Data directory does not exist".to_string(),
				kept_libraries: Vec::new(),
				remaining: Vec::new(),
			});
		}

		info!("Resetting data directory: {:?}", data_dir);

		// Stop networking to release any file handles
		if let Some(networking) = context.get_networking().await {
			info!("Stopping networking service");
			if let Err(e) = networking.shutdown().await {
				warn!("Failed to shutdown networking: {}", e);
			}
		}

		// Each library goes under its lock, because another daemon can have some of them.
		let library_manager = context.libraries().await;
		if let Err(e) = library_manager.stop_watching().await {
			warn!("Failed to stop the library watcher: {}", e);
		}
		let libraries_dir = library_manager.default_location();
		let libraries = library_manager.delete_everything(data_dir).await;
		let kept_libraries = libraries.in_use;
		let mut remaining = Vec::new();
		let mut stays = |path: &Path, error: String| {
			error!("Failed to remove {:?}: {}", path, error);
			let name = path.strip_prefix(data_dir).unwrap_or(path);
			remaining.push(name.to_string_lossy().into_owned());
		};
		for (path, error) in libraries.failed {
			stays(&path, error.to_string());
		}

		// Give services time to shut down
		tokio::time::sleep(tokio::time::Duration::from_millis(500)).await;

		// Delete all files and directories in the data directory
		info!("Removing contents of data directory");
		match std::fs::read_dir(data_dir) {
			Ok(entries) => {
				for entry in entries.flatten() {
					let path = entry.path();
					// Done above, and what is left of it has to stay.
					if path == libraries_dir {
						continue;
					}
					info!("Removing: {:?}", path);
					let result = if path.is_dir() {
						std::fs::remove_dir_all(&path)
					} else {
						std::fs::remove_file(&path)
					};

					if let Err(e) = result {
						stays(&path, e.to_string());
					}
				}
			}
			Err(e) => {
				error!("Failed to read data directory: {}", e);
				return Err(ActionError::Internal(format!(
					"Failed to read data directory: {}",
					e
				)));
			}
		}

		let mut message = "All data has been reset".to_string();
		if !kept_libraries.is_empty() {
			message += &format!(
				", except for libraries that another WingDrive has open: {}",
				kept_libraries.join(", ")
			);
		}
		if !remaining.is_empty() {
			message += &format!(". These could not be deleted: {}", remaining.join(", "));
		}
		info!("{message}");
		Ok(ResetDataOutput {
			success: remaining.is_empty(),
			message: message + ". Please restart the app.",
			kept_libraries,
			remaining,
		})
	}

	fn action_kind(&self) -> &'static str {
		"core.reset"
	}
}

crate::register_core_action!(ResetDataAction, "core.reset");
