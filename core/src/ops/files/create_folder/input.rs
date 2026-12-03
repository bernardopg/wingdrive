//! Input types for create folder operations

use crate::domain::addressing::WingPath;
use serde::{Deserialize, Serialize};
use specta::Type;

/// Input for creating a new folder
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct CreateFolderInput {
	/// Parent directory where the folder will be created
	pub parent: WingPath,
	/// Name for the new folder
	pub name: String,
	/// Optional items to move into the new folder after creation
	#[serde(default)]
	pub items: Vec<WingPath>,
}

impl CreateFolderInput {
	/// Create a new folder input without items
	pub fn new(parent: WingPath, name: impl Into<String>) -> Self {
		Self {
			parent,
			name: name.into(),
			items: Vec::new(),
		}
	}

	/// Create a new folder input with items to move into it
	pub fn with_items(parent: WingPath, name: impl Into<String>, items: Vec<WingPath>) -> Self {
		Self {
			parent,
			name: name.into(),
			items,
		}
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn items_are_kept_and_default_to_empty_when_absent() {
		let parent = WingPath::local("/home/me");
		let items = vec![WingPath::local("/home/me/a.txt")];
		let input = CreateFolderInput::with_items(parent.clone(), "Projects", items.clone());
		assert_eq!(input.name, "Projects");
		assert_eq!(input.parent, parent);
		assert_eq!(input.items, items);

		let decoded: CreateFolderInput =
			serde_json::from_value(serde_json::json!({ "parent": parent, "name": "Empty" }))
				.unwrap();
		assert!(decoded.items.is_empty());
		assert!(CreateFolderInput::new(parent, "Empty").items.is_empty());
	}
}
