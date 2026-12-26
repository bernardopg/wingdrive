//! CLI-specific configuration management

use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use uuid::Uuid;

/// CLI configuration stored in the data directory
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CliConfig {
	/// Current library ID
	pub current_library_id: Option<Uuid>,
	/// Update configuration
	#[serde(default)]
	pub update: UpdateConfig,
}

/// Update configuration
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UpdateConfig {
	/// GitHub repository that publishes WingDrive releases.
	pub repo: String,
	/// Update channel (stable, beta, nightly)
	pub channel: String,
}

impl Default for UpdateConfig {
	fn default() -> Self {
		Self {
			// Placeholder - users should set this to their releases repo
			repo: "bernardopg/wingdrive".to_string(),
			channel: "stable".to_string(),
		}
	}
}

impl Default for CliConfig {
	fn default() -> Self {
		Self {
			current_library_id: None,
			update: UpdateConfig::default(),
		}
	}
}

impl CliConfig {
	/// Get the CLI config file path
	pub fn config_path(data_dir: &PathBuf) -> PathBuf {
		data_dir.join("cli.json")
	}

	/// Load CLI config from the data directory
	pub fn load(data_dir: &PathBuf) -> Result<Self> {
		let config_path = Self::config_path(data_dir);

		if config_path.exists() {
			let json = std::fs::read_to_string(&config_path)?;
			let config: CliConfig = serde_json::from_str(&json)?;
			Ok(config)
		} else {
			// Create default config if it doesn't exist
			let config = Self::default();
			config.save(data_dir)?;
			Ok(config)
		}
	}

	/// Save CLI config to the data directory
	pub fn save(&self, data_dir: &PathBuf) -> Result<()> {
		// Ensure directory exists
		std::fs::create_dir_all(data_dir)?;

		let config_path = Self::config_path(data_dir);
		let json = serde_json::to_string_pretty(self)?;
		std::fs::write(&config_path, json)?;
		Ok(())
	}

	/// Set the current library ID and save
	pub fn set_current_library(&mut self, library_id: Uuid, data_dir: &PathBuf) -> Result<()> {
		self.current_library_id = Some(library_id);
		self.save(data_dir)
	}

	/// Clear the current library ID and save
	pub fn clear_current_library(&mut self, data_dir: &PathBuf) -> Result<()> {
		self.current_library_id = None;
		self.save(data_dir)
	}

	/// Set update repository and save
	pub fn set_update_repo(&mut self, repo: String, data_dir: &PathBuf) -> Result<()> {
		self.update.repo = repo;
		self.save(data_dir)
	}

	/// Set update channel and save
	pub fn set_update_channel(&mut self, channel: String, data_dir: &PathBuf) -> Result<()> {
		self.update.channel = channel;
		self.save(data_dir)
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	fn data_dir() -> (tempfile::TempDir, PathBuf) {
		let root = tempfile::tempdir().unwrap();
		let data_dir = root.path().join("data");
		(root, data_dir)
	}

	fn write_config(data_dir: &PathBuf, json: &str) {
		std::fs::create_dir_all(data_dir).unwrap();
		std::fs::write(CliConfig::config_path(data_dir), json).unwrap();
	}

	#[test]
	fn first_load_writes_the_defaults_to_a_new_data_directory() {
		let (_root, data_dir) = data_dir();

		let config = CliConfig::load(&data_dir).unwrap();

		assert_eq!(config.current_library_id, None);
		assert_eq!(config.update.repo, "bernardopg/wingdrive");
		assert_eq!(config.update.channel, "stable");
		let written: serde_json::Value =
			serde_json::from_str(&std::fs::read_to_string(data_dir.join("cli.json")).unwrap())
				.unwrap();
		assert_eq!(written, serde_json::to_value(&config).unwrap());
	}

	#[test]
	fn the_current_library_survives_a_reload_until_it_is_cleared() {
		let (_root, data_dir) = data_dir();
		let library_id = Uuid::new_v4();

		CliConfig::load(&data_dir)
			.unwrap()
			.set_current_library(library_id, &data_dir)
			.unwrap();
		let mut reloaded = CliConfig::load(&data_dir).unwrap();
		assert_eq!(reloaded.current_library_id, Some(library_id));

		reloaded.clear_current_library(&data_dir).unwrap();
		let reloaded = CliConfig::load(&data_dir).unwrap();
		assert_eq!(reloaded.current_library_id, None);
	}

	#[test]
	fn update_settings_change_one_at_a_time_and_keep_the_library() {
		let (_root, data_dir) = data_dir();
		let library_id = Uuid::new_v4();
		let mut config = CliConfig::load(&data_dir).unwrap();
		config.set_current_library(library_id, &data_dir).unwrap();

		config
			.set_update_repo("example/releases".to_string(), &data_dir)
			.unwrap();
		let mut reloaded = CliConfig::load(&data_dir).unwrap();
		assert_eq!(reloaded.update.repo, "example/releases");
		assert_eq!(reloaded.update.channel, "stable");

		reloaded
			.set_update_channel("beta".to_string(), &data_dir)
			.unwrap();
		let reloaded = CliConfig::load(&data_dir).unwrap();
		assert_eq!(reloaded.update.repo, "example/releases");
		assert_eq!(reloaded.update.channel, "beta");
		assert_eq!(reloaded.current_library_id, Some(library_id));
	}

	#[test]
	fn a_file_without_update_settings_gets_the_defaults() {
		let (_root, data_dir) = data_dir();
		let library_id = Uuid::new_v4();
		write_config(
			&data_dir,
			&format!(r#"{{"current_library_id":"{library_id}"}}"#),
		);

		let config = CliConfig::load(&data_dir).unwrap();

		assert_eq!(config.current_library_id, Some(library_id));
		assert_eq!(config.update.repo, "bernardopg/wingdrive");
		assert_eq!(config.update.channel, "stable");
	}

	#[test]
	fn a_damaged_file_is_an_error_and_is_left_as_it_was() {
		let (_root, data_dir) = data_dir();
		let damaged = r#"{"current_library_id": "#;
		write_config(&data_dir, damaged);

		assert!(CliConfig::load(&data_dir).is_err());
		assert_eq!(
			std::fs::read_to_string(CliConfig::config_path(&data_dir)).unwrap(),
			damaged
		);
	}
}
