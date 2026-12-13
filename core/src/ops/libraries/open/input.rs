//! Input type for library open action

use serde::{Deserialize, Serialize};
use specta::Type;
use std::path::PathBuf;

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct LibraryOpenInput {
	/// Optional passphrase for this session only.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	#[specta(optional, type = Option<String>)]
	pub password: Option<crate::infra::db::cipher::LibraryPassword>,
	/// Path to the library directory to open
	pub path: PathBuf,
}
