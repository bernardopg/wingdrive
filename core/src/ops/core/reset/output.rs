use serde::{Deserialize, Serialize};
use specta::Type;

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct ResetDataOutput {
	/// Whether nothing of the data is left, except for `kept_libraries`
	pub success: bool,
	/// Message describing the result
	pub message: String,
	/// Names of the libraries that another WingDrive has open. They were not deleted
	#[serde(default)]
	pub kept_libraries: Vec<String>,
	/// What could not be deleted and is still in the data folder
	#[serde(default)]
	pub remaining: Vec<String>,
}
