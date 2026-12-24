//! Built-in theme names and the themes that a person creates.
//!
//! The core stores and checks themes. The clients draw them.

use std::collections::BTreeMap;

use serde::{Deserialize, Deserializer, Serialize};
use specta::Type;
use uuid::Uuid;

/// The theme of a new profile: WingDrive Dark.
pub const DEFAULT_THEME: &str = "dark";

/// Themes that ship with the clients. packages/interface/src/theme/themes.test.ts
/// checks that this list and the interface agree.
pub const BUILT_IN_THEMES: &[&str] = &[
	"dark",
	"light",
	"system",
	"classic-dark",
	"classic-light",
	"midnight",
	"noir",
	"slate",
	"nord",
	"mocha",
	"t3-code",
	"t3-chat",
	"grove",
	"ocean",
	"ember",
	"iris",
	"catppuccin",
	"gruvbox",
	"solarized",
	"rose-pine",
	"dracula",
	"tokyo-night",
];

/// Colors that a custom theme can set, checked against the interface by the same test.
pub const THEME_TOKENS: &[&str] = &[
	"ink",
	"ink-dull",
	"ink-faint",
	"link",
	"accent",
	"accent-faint",
	"accent-deep",
	"accent-ink",
	"symbol",
	"symbol-active",
	"sidebar-symbol",
	"icon-folder",
	"icon-file",
	"icon-device",
	"app",
	"app-box",
	"app-dark-box",
	"app-darker-box",
	"app-light-box",
	"app-overlay",
	"app-input",
	"app-focus",
	"app-line",
	"app-divider",
	"app-button",
	"app-hover",
	"app-selected",
	"app-selected-item",
	"app-active",
	"app-frame",
	"app-slider",
	"app-explorer-scrollbar",
	"app-shade",
	"sidebar",
	"sidebar-box",
	"sidebar-line",
	"sidebar-ink",
	"sidebar-ink-dull",
	"sidebar-ink-faint",
	"sidebar-divider",
	"sidebar-button",
	"sidebar-selected",
	"sidebar-shade",
	"menu",
	"menu-line",
	"menu-ink",
	"menu-faint",
	"menu-hover",
	"menu-selected",
	"menu-shade",
	"status-success",
	"status-warning",
	"status-error",
	"status-info",
];

/// Keeps an icon image as drawn, for the `icon-*` colors.
const ORIGINAL_ART: &str = "original";

/// The active theme is `custom:<id>` when it is one of the custom themes.
const CUSTOM_PREFIX: &str = "custom:";

pub const MAX_CUSTOM_THEMES: usize = 50;
pub const MAX_THEME_NAME_CHARS: usize = 60;

/// The built-in theme that gives a custom theme the colors it does not set.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum ThemeBase {
	Dark,
	Light,
}

impl ThemeBase {
	pub fn theme(self) -> &'static str {
		match self {
			Self::Dark => "dark",
			Self::Light => "light",
		}
	}
}

/// A theme made by a person: a name and the colors that differ from its base.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct CustomTheme {
	pub id: Uuid,
	pub name: String,
	pub base: ThemeBase,
	/// Token to `#rrggbb`, or `original` for an icon color
	pub colors: BTreeMap<String, String>,
}

/// Why a theme was refused: the field and a sentence for the person.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThemeError {
	pub field: String,
	pub message: String,
}

impl CustomTheme {
	/// The value of the theme preference that selects this theme.
	pub fn preference(&self) -> String {
		format!("{CUSTOM_PREFIX}{}", self.id)
	}

	/// Trims the name, writes colors in lower case and refuses what a client could not draw.
	pub fn normalized(mut self) -> Result<Self, ThemeError> {
		let refuse = |field: &str, message: String| {
			Err(ThemeError {
				field: field.to_string(),
				message,
			})
		};
		self.name = self.name.trim().to_string();
		if self.name.is_empty() {
			return refuse("name", "Give the theme a name".to_string());
		}
		if self.name.chars().count() > MAX_THEME_NAME_CHARS
			|| self.name.chars().any(char::is_control)
		{
			return refuse(
				"name",
				format!("Use a name of up to {MAX_THEME_NAME_CHARS} characters in one line"),
			);
		}
		for (token, value) in &mut self.colors {
			if !THEME_TOKENS.contains(&token.as_str()) {
				return refuse(token, format!("'{token}' is not a theme color"));
			}
			*value = value.trim().to_ascii_lowercase();
			let original = value == ORIGINAL_ART && token.starts_with("icon-");
			if !original && !is_hex_color(value) {
				return refuse(token, format!("'{value}' is not a color like #7c3aed"));
			}
		}
		Ok(self)
	}
}

fn is_hex_color(value: &str) -> bool {
	value.len() == 7
		&& value.starts_with('#')
		&& value[1..].bytes().all(|byte| byte.is_ascii_hexdigit())
}

/// The id in a `custom:<id>` preference.
pub fn custom_theme_id(preference: &str) -> Option<Uuid> {
	preference.strip_prefix(CUSTOM_PREFIX)?.parse().ok()
}

/// Whether a preference names a built-in theme or has the form of a custom one.
pub fn is_theme_preference(preference: &str) -> bool {
	BUILT_IN_THEMES.contains(&preference) || custom_theme_id(preference).is_some()
}

/// Reads the saved themes and leaves out the broken ones, so a damaged theme never stops the daemon.
pub(super) fn read_saved<'de, D: Deserializer<'de>>(
	deserializer: D,
) -> Result<Vec<CustomTheme>, D::Error> {
	let saved = Vec::<serde_json::Value>::deserialize(deserializer)?;
	Ok(saved
		.into_iter()
		.filter_map(|value| {
			let theme = serde_json::from_value::<CustomTheme>(value)
				.map_err(|error| error.to_string())
				.and_then(|theme| theme.normalized().map_err(|error| error.message));
			theme
				.inspect_err(|error| tracing::warn!(%error, "Left out a saved theme"))
				.ok()
		})
		.take(MAX_CUSTOM_THEMES)
		.collect())
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::config::Preferences;

	fn theme(colors: &[(&str, &str)]) -> CustomTheme {
		CustomTheme {
			id: Uuid::nil(),
			name: " Dusk ".to_string(),
			base: ThemeBase::Dark,
			colors: colors
				.iter()
				.map(|(token, value)| (token.to_string(), value.to_string()))
				.collect(),
		}
	}

	#[test]
	fn a_theme_is_trimmed_and_written_in_lower_case() {
		let saved = theme(&[("accent", "#ABCDEF"), ("icon-file", "original")])
			.normalized()
			.unwrap();
		assert_eq!(saved.name, "Dusk");
		assert_eq!(saved.colors["accent"], "#abcdef");
		assert_eq!(
			custom_theme_id(&saved.preference()),
			Some(saved.id),
			"the preference leads back to the theme"
		);
	}

	#[test]
	fn a_refused_theme_names_the_field() {
		for (token, value) in [
			("unknown", "#000000"),
			("accent", "red"),
			("accent", "#fff"),
			("accent", "#00000g"),
			("accent", "original"),
			("accent", "#0000é"),
			("app", "url(https://example.com)"),
		] {
			let error = theme(&[(token, value)]).normalized().unwrap_err();
			assert_eq!(error.field, token, "{value}");
		}
		for name in ["  ".to_string(), "a\nb".to_string(), "x".repeat(61)] {
			let named = CustomTheme { name, ..theme(&[]) };
			assert_eq!(named.normalized().unwrap_err().field, "name");
		}
	}

	#[test]
	fn preferences_load_without_the_broken_themes() {
		let preferences: Preferences = serde_json::from_value(serde_json::json!({
			"theme": "dark",
			"language": "en",
			"custom_themes": [
				theme(&[("accent", "#112233")]),
				{ "name": "no id" },
				theme(&[("accent", "blue")]),
				7
			]
		}))
		.unwrap();
		assert_eq!(preferences.custom_themes.len(), 1);

		let old: Preferences =
			serde_json::from_value(serde_json::json!({ "theme": "nord", "language": "pt" }))
				.unwrap();
		assert_eq!(old.theme, "nord");
		assert!(old.custom_themes.is_empty());
	}

	#[test]
	fn a_preference_is_built_in_or_custom() {
		assert!(is_theme_preference(DEFAULT_THEME));
		assert!(is_theme_preference(&theme(&[]).preference()));
		assert!(!is_theme_preference("custom:"));
		assert!(!is_theme_preference("neon"));
	}
}
