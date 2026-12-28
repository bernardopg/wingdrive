use super::{input::ResetDataInput, output::ResetDataOutput};
use crate::infra::action::{error::ActionError, CoreAction};
use std::sync::Arc;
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
		let kept_libraries = library_manager.delete_everything(data_dir).await?;

		// Give services time to shut down
		tokio::time::sleep(tokio::time::Duration::from_millis(500)).await;

		// Delete all files and directories in the data directory
		info!("Removing contents of data directory");
		match std::fs::read_dir(data_dir) {
			Ok(entries) => {
				for entry in entries.flatten() {
					let path = entry.path();
					// Done above, and what is left of it has to stay. Only a link is not.
					if path == libraries_dir && !path.is_symlink() {
						continue;
					}
					info!("Removing: {:?}", path);
					let result = if path.is_dir() {
						std::fs::remove_dir_all(&path)
					} else {
						std::fs::remove_file(&path)
					};

					if let Err(e) = result {
						error!("Failed to remove {:?}: {}", path, e);
						return Err(ActionError::Internal(format!(
							"Failed to remove {:?}: {}",
							path, e
						)));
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

		info!("Data reset completed successfully");

		let message = if kept_libraries.is_empty() {
			"All data has been reset. Please restart the app.".to_string()
		} else {
			format!(
				"All data has been reset, except for libraries that another WingDrive has open: {}. \
				 Please restart the app.",
				kept_libraries.join(", ")
			)
		};
		Ok(ResetDataOutput {
			success: true,
			message,
			kept_libraries,
		})
	}

	fn action_kind(&self) -> &'static str {
		"core.reset"
	}
}

crate::register_core_action!(ResetDataAction, "core.reset");
