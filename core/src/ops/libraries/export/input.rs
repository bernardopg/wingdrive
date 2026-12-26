//! Input types for library export operations

use serde::{Deserialize, Serialize};
use specta::Type;
use std::path::PathBuf;
use uuid::Uuid;

/// Input for exporting a library
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct LibraryExportInput {
	pub library_id: Uuid,
	/// A folder that does not exist yet or is empty
	pub export_path: PathBuf,
	/// Also copy generated thumbnails and other sidecars, which are not encrypted
	pub include_thumbnails: bool,
	/// Also copy generated previews, which are not encrypted
	pub include_previews: bool,
}
