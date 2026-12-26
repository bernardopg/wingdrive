//! Output type for library restore action

use serde::{Deserialize, Serialize};
use specta::Type;
use std::path::PathBuf;
use uuid::Uuid;

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct LibraryRestoreOutput {
	/// ID of the restored library, the same as in the backup
	pub library_id: Uuid,

	/// Name of the restored library
	pub name: String,

	/// New folder of the library
	pub path: PathBuf,
}
