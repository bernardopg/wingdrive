//! File duplicate detection action handler

use super::input::DuplicateDetectionInput;
use super::job::{DetectionMode, DuplicateDetectionJob};
use crate::{
	context::CoreContext,
	domain::addressing::{WingPath, WingPathBatch},
	infra::{
		action::{error::ActionError, LibraryAction},
		job::handle::JobHandle,
	},
	ops::indexing::PathResolver,
};
use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use std::{path::PathBuf, sync::Arc};

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct DuplicateDetectionAction {
	pub paths: Vec<PathBuf>,
	pub algorithm: String,
	pub threshold: f64,
}

impl DuplicateDetectionAction {
	/// Create a new duplicate detection action
	pub fn new(paths: Vec<PathBuf>, algorithm: String, threshold: f64) -> Self {
		Self {
			paths,
			algorithm,
			threshold,
		}
	}
}

pub struct DuplicateDetectionHandler;

impl DuplicateDetectionHandler {
	pub fn new() -> Self {
		Self
	}
}

// Implement the unified LibraryAction (replaces ActionHandler)
impl LibraryAction for DuplicateDetectionAction {
	type Input = DuplicateDetectionInput;
	type Output = crate::infra::job::handle::JobReceipt;

	fn from_input(i: Self::Input) -> Result<Self, String> {
		Ok(DuplicateDetectionAction {
			paths: i.paths,
			algorithm: i.algorithm,
			threshold: i.threshold,
		})
	}

	async fn execute(
		self,
		library: std::sync::Arc<crate::library::Library>,
		context: Arc<CoreContext>,
	) -> Result<Self::Output, ActionError> {
		// Library is pre-validated by ActionManager

		// Create duplicate detection job
		let mode = match self.algorithm.as_str() {
			"size_only" => DetectionMode::SizeOnly,
			"name_and_size" => DetectionMode::NameAndSize,
			"deep_scan" => DetectionMode::DeepScan,
			_ => DetectionMode::ContentHash,
		};

		let mut paths = Vec::new();
		for path in &self.paths {
			let local = PathResolver::local_path(library.db().conn(), path)
				.await
				.map_err(|message| ActionError::Validation {
					field: "paths".to_string(),
					message,
				})?;
			paths.push(WingPath::local(local));
		}
		let job = DuplicateDetectionJob::new(WingPathBatch::new(paths), mode);

		// Dispatch job and return handle directly
		let job_handle = library
			.jobs()
			.dispatch(job)
			.await
			.map_err(ActionError::Job)?;

		Ok(job_handle.into())
	}

	fn action_kind(&self) -> &'static str {
		"file.detect_duplicates"
	}

	async fn validate(
		&self,
		_library: &std::sync::Arc<crate::library::Library>,
		_context: std::sync::Arc<crate::context::CoreContext>,
	) -> Result<crate::infra::action::ValidationResult, ActionError> {
		if self.paths.is_empty() {
			return Err(ActionError::Validation {
				field: "paths".to_string(),
				message: "At least one path must be specified".to_string(),
			});
		}
		Ok(crate::infra::action::ValidationResult::Success { metadata: None })
	}
}

// Register with the registry
crate::register_library_action!(DuplicateDetectionAction, "files.duplicate_detection");

#[cfg(test)]
mod tests {
	use super::*;
	use crate::ops::files::duplicate_detection::input::DuplicateDetectionInput;

	#[test]
	fn the_input_keeps_its_paths_and_settings() {
		let action = DuplicateDetectionAction::from_input(DuplicateDetectionInput {
			paths: vec!["/photos".into(), "/backup".into()],
			algorithm: "size_only".into(),
			threshold: 0.5,
		})
		.unwrap();
		assert_eq!(
			action.paths,
			vec![PathBuf::from("/photos"), PathBuf::from("/backup")]
		);
		assert_eq!(action.algorithm, "size_only");
		assert_eq!(action.threshold, 0.5);
		assert_eq!(action.action_kind(), "file.detect_duplicates");

		let built = DuplicateDetectionAction::new(action.paths.clone(), "deep_scan".into(), 1.0);
		assert_eq!(built.paths, action.paths);
		assert_eq!(built.algorithm, "deep_scan");
		let _ = DuplicateDetectionHandler::new();
	}
}
