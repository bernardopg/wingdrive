//! Input type for library restore action

use serde::{Deserialize, Serialize};
use specta::Type;
use std::path::PathBuf;

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct LibraryRestoreInput {
	/// Passphrase of a protected backup, for this session only.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	#[specta(optional, type = Option<String>)]
	pub password: Option<crate::infra::db::cipher::LibraryPassword>,
	/// Folder written by `libraries.export`
	pub backup_path: PathBuf,
}
