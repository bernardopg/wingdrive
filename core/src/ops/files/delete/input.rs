//! Input types for file deletion operations

use super::action::FileDeleteAction;
use crate::domain::WingPathBatch;
use serde::{Deserialize, Serialize};
use specta::Type;

/// Input for deleting files
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct FileDeleteInput {
	/// Files or directories to delete
	pub targets: WingPathBatch,

	/// Whether to permanently delete (true) or move to trash (false)
	pub permanent: bool,

	/// Whether to delete directories recursively
	pub recursive: bool,
}

impl FileDeleteInput {
	/// Create a new file deletion input
	pub fn new(targets: WingPathBatch) -> Self {
		Self {
			targets,
			permanent: false,
			recursive: true,
		}
	}

	/// Set permanent deletion
	pub fn with_permanent(mut self, permanent: bool) -> Self {
		self.permanent = permanent;
		self
	}

	/// Set recursive deletion
	pub fn with_recursive(mut self, recursive: bool) -> Self {
		self.recursive = recursive;
		self
	}

	/// Validate the input
	pub fn validate(&self) -> Result<(), Vec<String>> {
		let mut errors = Vec::new();

		if self.targets.paths.is_empty() {
			errors.push("At least one target file must be specified".to_string());
		}

		if errors.is_empty() {
			Ok(())
		} else {
			Err(errors)
		}
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::domain::addressing::WingPath;

	#[test]
	fn new_input_trashes_recursively_until_changed() {
		let targets = WingPathBatch::new(vec![WingPath::local("/tmp/a.txt")]);
		let input = FileDeleteInput::new(targets.clone());
		assert!(!input.permanent);
		assert!(input.recursive);
		assert!(input.validate().is_ok());

		let input = input.with_permanent(true).with_recursive(false);
		assert!(input.permanent);
		assert!(!input.recursive);
		assert_eq!(input.targets, targets);
	}

	#[test]
	fn an_empty_selection_is_rejected() {
		let errors = FileDeleteInput::new(WingPathBatch::new(Vec::new()))
			.validate()
			.unwrap_err();
		assert_eq!(errors, ["At least one target file must be specified"]);
	}
}
