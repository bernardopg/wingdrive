use super::{
	data::{self, Outcome},
	input::ResetDataInput,
	output::ResetDataOutput,
};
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

		// A library that another process lets go of now must not open here again.
		let library_manager = context.libraries().await;
		if let Err(e) = library_manager.stop_watching().await {
			warn!("Failed to stop the library watcher: {}", e);
		}
		let libraries = library_manager.delete_everything(data_dir).await;
		let kept_libraries = libraries.in_use;
		let mut remaining = Vec::new();
		for (path, e) in libraries.failed {
			error!("Failed to delete {path:?}: {e}");
			let name = path.strip_prefix(data_dir).unwrap_or(&path);
			remaining.push(name.to_string_lossy().into_owned());
		}

		// Give services time to shut down
		tokio::time::sleep(tokio::time::Duration::from_millis(500)).await;

		info!("Deleting the other data of this instance");
		let folder = data_dir.clone();
		let outcomes = tokio::task::spawn_blocking(move || data::remove_own_data(&folder))
			.await
			.map_err(|e| ActionError::Internal(format!("Failed to delete the data: {e}")))?;
		for (name, outcome) in outcomes {
			match outcome {
				Outcome::Failed(e) => {
					error!("Failed to delete {name}: {e}");
					remaining.push(name);
				}
				outcome => info!("Deleted {name}: {outcome:?}"),
			}
		}

		let mut message = Vec::new();
		if !kept_libraries.is_empty() {
			message.push(format!(
				"All data has been reset, except for libraries that another WingDrive has open: {}.",
				kept_libraries.join(", ")
			));
		}
		if !remaining.is_empty() {
			message.push(format!(
				"The data has been reset, except for what is in use: {}. \
				 Run `wing stop --reset` to delete it too.",
				remaining.join(", ")
			));
		}
		if message.is_empty() {
			message.push("All data has been reset.".to_string());
		}
		if remaining.is_empty() {
			message.push("Please restart the app.".to_string());
		}
		let message = message.join(" ");
		info!("{message}");
		Ok(ResetDataOutput {
			success: remaining.is_empty(),
			message,
			kept_libraries,
			remaining,
		})
	}

	fn action_kind(&self) -> &'static str {
		"core.reset"
	}
}

crate::register_core_action!(ResetDataAction, "core.reset");
