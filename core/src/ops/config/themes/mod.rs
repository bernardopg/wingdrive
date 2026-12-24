//! Create, change and delete the themes that a person makes.

pub mod delete;
pub mod save;

pub use delete::{DeleteThemeAction, DeleteThemeInput, DeleteThemeOutput};
pub use save::{SaveThemeAction, SaveThemeInput, SaveThemeOutput};

use std::sync::Arc;

use crate::{
	config::AppConfig,
	context::CoreContext,
	infra::{action::error::ActionError, event::Event},
};

/// Changes the saved configuration under the lock that every settings action takes,
/// then tells the clients about each field that `change` returns.
async fn change_config<T: Send + 'static>(
	context: &Arc<CoreContext>,
	change: impl FnOnce(&mut AppConfig) -> Result<(T, Vec<&'static str>), ActionError> + Send + 'static,
) -> Result<T, ActionError> {
	let writer = context.clone();
	let (output, fields) = tokio::task::spawn_blocking(move || {
		let _guard = writer
			.app_settings_write
			.lock()
			.map_err(|e| ActionError::Internal(e.to_string()))?;
		let mut config = AppConfig::load_from(&writer.data_dir)
			.map_err(|e| ActionError::Internal(format!("Failed to load config: {e}")))?;
		let (output, fields) = change(&mut config)?;
		if !fields.is_empty() {
			config
				.save()
				.map_err(|e| ActionError::Internal(format!("Failed to save config: {e}")))?;
		}
		Ok::<_, ActionError>((output, fields))
	})
	.await
	.map_err(|e| ActionError::Internal(e.to_string()))??;
	for field in fields {
		context.events.emit(Event::ConfigChanged {
			field: field.to_string(),
		});
	}
	Ok(output)
}
