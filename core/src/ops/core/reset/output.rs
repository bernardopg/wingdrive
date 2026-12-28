use serde::{Deserialize, Serialize};
use specta::Type;

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct ResetDataOutput {
	/// Whether the reset was successful
	pub success: bool,
	/// Message describing the result
	pub message: String,
	/// Names of the libraries that another WingDrive has open. They were not deleted
	#[serde(default)]
	pub kept_libraries: Vec<String>,
}
