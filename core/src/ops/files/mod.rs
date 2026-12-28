//! File operations - queries and actions for the File domain

pub mod compare;
pub mod copy;
pub mod create_entry;
pub mod create_folder;
pub mod delete;
pub mod diff;
pub mod duplicate_detection;
pub mod journal;
pub mod permissions;
pub mod plan;
pub mod query;
pub mod rename;
pub mod undo;

pub use create_entry::{
	CreateEntryOutput, CreateFileAction, CreateFileInput, CreateSymlinkAction, CreateSymlinkInput,
};
pub use create_folder::{CreateFolderAction, CreateFolderInput, CreateFolderOutput};
pub use query::*;
pub use rename::{FileRenameAction, FileRenameInput};

/// Makes the next listing of the folder that holds `path` read the disk again.
///
/// Phones can miss watcher events for changes that this app makes. Elsewhere the watcher keeps
/// the listing current, and a new scan would show an empty folder for a moment.
pub(crate) fn forget_listing_around(
	context: &crate::context::CoreContext,
	path: &crate::domain::addressing::WingPath,
) {
	if !cfg!(any(target_os = "android", target_os = "ios")) {
		return;
	}
	if let Some(parent) = path.as_local_path().and_then(std::path::Path::parent) {
		context.ephemeral_cache().invalidate_path(parent);
	}
}
