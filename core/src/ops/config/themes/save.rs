//! Save a custom theme action

use std::{collections::BTreeMap, sync::Arc};

use serde::{Deserialize, Serialize};
use specta::Type;
use uuid::Uuid;

use crate::{
	config::{
		theme::{ThemeError, MAX_CUSTOM_THEMES},
		CustomTheme, ThemeBase,
	},
	context::CoreContext,
	infra::action::{error::ActionError, CoreAction, ValidationResult},
};

use super::change_config;

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct SaveThemeInput {
	/// The theme to change. Without it the core creates one
	#[serde(default)]
	pub id: Option<Uuid>,
	pub name: String,
	pub base: ThemeBase,
	/// Token to `#rrggbb`, or `original` for an icon color. Replaces all colors of the theme
	pub colors: BTreeMap<String, String>,
	/// Also make it the active theme
	#[serde(default)]
	pub activate: bool,
	/// The theme comes from another device: create it under `id` when this device does not have it
	#[serde(default)]
	pub received: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct SaveThemeOutput {
	pub theme: CustomTheme,
}

/// Action to create or change a custom theme
pub struct SaveThemeAction {
	theme: CustomTheme,
	is_new: bool,
	activate: bool,
}

impl From<ThemeError> for ActionError {
	fn from(error: ThemeError) -> Self {
		Self::Validation {
			field: error.field,
			message: error.message,
		}
	}
}

impl CoreAction for SaveThemeAction {
	type Input = SaveThemeInput;
	type Output = SaveThemeOutput;

	fn from_input(input: Self::Input) -> Result<Self, String> {
		Ok(Self {
			is_new: input.id.is_none() || input.received,
			activate: input.activate,
			theme: CustomTheme {
				id: input.id.unwrap_or_else(Uuid::new_v4),
				name: input.name,
				base: input.base,
				colors: input.colors,
			},
		})
	}

	async fn validate(&self, _context: Arc<CoreContext>) -> Result<ValidationResult, ActionError> {
		self.theme.clone().normalized()?;
		Ok(ValidationResult::Success { metadata: None })
	}

	async fn execute(self, context: Arc<CoreContext>) -> Result<Self::Output, ActionError> {
		let theme = self.theme.normalized()?;
		change_config(&context, move |config| {
			let preferences = &mut config.preferences;
			let is_full = preferences.custom_themes.len() >= MAX_CUSTOM_THEMES;
			let mut fields = Vec::new();
			match preferences
				.custom_themes
				.iter_mut()
				.find(|saved| saved.id == theme.id)
			{
				Some(saved) if *saved == theme => {}
				Some(saved) => {
					*saved = theme.clone();
					fields.push("custom_themes");
				}
				None if !self.is_new => {
					return Err(ActionError::Validation {
						field: "id".to_string(),
						message: "This theme was deleted. Save it as a new one".to_string(),
					});
				}
				None if is_full => {
					return Err(ActionError::Validation {
						field: "custom_themes".to_string(),
						message: format!(
							"There are already {MAX_CUSTOM_THEMES} themes. Delete one first"
						),
					});
				}
				None => {
					preferences.custom_themes.push(theme.clone());
					fields.push("custom_themes");
				}
			}
			if self.activate && preferences.theme != theme.preference() {
				preferences.theme = theme.preference();
				fields.push("theme");
			}
			Ok((SaveThemeOutput { theme }, fields))
		})
		.await
	}

	fn action_kind(&self) -> &'static str {
		"config.themes.save"
	}
}

crate::register_core_action!(SaveThemeAction, "config.themes.save");
