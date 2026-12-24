//! Delete a custom theme action

use std::sync::Arc;

use serde::{Deserialize, Serialize};
use specta::Type;
use uuid::Uuid;

use crate::{
	context::CoreContext,
	infra::action::{error::ActionError, CoreAction},
};

use super::change_config;

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct DeleteThemeInput {
	pub id: Uuid,
}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct DeleteThemeOutput {
	/// The active theme after the deletion
	pub active_theme: String,
}

/// Action to delete a custom theme. The active theme falls back to its base
pub struct DeleteThemeAction {
	input: DeleteThemeInput,
}

impl CoreAction for DeleteThemeAction {
	type Input = DeleteThemeInput;
	type Output = DeleteThemeOutput;

	fn from_input(input: Self::Input) -> Result<Self, String> {
		Ok(Self { input })
	}

	async fn execute(self, context: Arc<CoreContext>) -> Result<Self::Output, ActionError> {
		change_config(&context, move |config| {
			let preferences = &mut config.preferences;
			let mut fields = Vec::new();
			if let Some(at) = preferences
				.custom_themes
				.iter()
				.position(|theme| theme.id == self.input.id)
			{
				let theme = preferences.custom_themes.remove(at);
				fields.push("custom_themes");
				if preferences.theme == theme.preference() {
					preferences.theme = theme.base.theme().to_string();
					fields.push("theme");
				}
			}
			let active_theme = preferences.theme.clone();
			Ok((DeleteThemeOutput { active_theme }, fields))
		})
		.await
	}

	fn action_kind(&self) -> &'static str {
		"config.themes.delete"
	}
}

crate::register_core_action!(DeleteThemeAction, "config.themes.delete");
