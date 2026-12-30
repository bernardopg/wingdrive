use serde::{Deserialize, Serialize};
use specta::Type;

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct ResetDataOutput {
	/// Whether nothing of the data is left
	pub success: bool,
	/// Message describing the result
	pub message: String,
	/// What is still in the data folder, because the daemon or another program has it open
	pub remaining: Vec<String>,
}
