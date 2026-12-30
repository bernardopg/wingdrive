//! # Indexing Action Handler
//!
//! Bridges user-facing indexing requests (from CLI, API, UI) to the internal IndexerJob system.
//! Actions validate inputs, convert paths to WingPaths, dispatch jobs to the library's job queue,
//! and track execution context for observability. Each action can spawn multiple jobs (one per
//! path), but returns only the last handle for API simplicity.

use super::job::{IndexMode, IndexPersistence, IndexScope, IndexerJob, IndexerJobConfig};
use super::{IndexInput, PathResolver};
use crate::{
	context::CoreContext,
	infra::{
		action::{context::ActionContextProvider, error::ActionError, LibraryAction},
		job::{handle::JobHandle, types::JobPriority},
	},
};
use async_trait::async_trait;
use serde_json::json;
use std::sync::Arc;
use uuid::Uuid;

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct IndexingAction {
	pub input: IndexInput,
}

impl IndexingAction {
	pub fn new(input: IndexInput) -> Self {
		Self { input }
	}
}

pub struct IndexingActionBuilder {
	input: IndexInput,
}

impl IndexingActionBuilder {
	pub fn from_input(input: IndexInput) -> Self {
		Self { input }
	}
}

impl crate::infra::action::builder::ActionBuilder for IndexingActionBuilder {
	type Action = IndexingAction;
	type Error = crate::infra::action::builder::ActionBuildError;

	fn validate(&self) -> Result<(), Self::Error> {
		self.input
			.validate()
			.map_err(crate::infra::action::builder::ActionBuildError::validations)
	}

	fn build(self) -> Result<Self::Action, Self::Error> {
		self.validate()?;
		Ok(IndexingAction::new(self.input))
	}
}

impl LibraryAction for IndexingAction {
	type Input = IndexInput;
	type Output = crate::infra::job::handle::JobReceipt;

	fn from_input(input: IndexInput) -> Result<Self, String> {
		Ok(IndexingAction::new(input))
	}

	async fn validate(
		&self,
		_library: &std::sync::Arc<crate::library::Library>,
		_context: std::sync::Arc<crate::context::CoreContext>,
	) -> Result<crate::infra::action::ValidationResult, ActionError> {
		if let Err(errors) = self.input.validate() {
			return Err(ActionError::Validation {
				field: "paths".to_string(),
				message: errors.join("; "),
			});
		}
		Ok(crate::infra::action::ValidationResult::Success { metadata: None })
	}

	async fn execute(
		mut self,
		library: std::sync::Arc<crate::library::Library>,
		context: Arc<CoreContext>,
	) -> Result<Self::Output, ActionError> {
		for path in &mut self.input.paths {
			*path = PathResolver::local_path(library.db().conn(), path)
				.await
				.map_err(|message| ActionError::Validation {
					field: "paths".to_string(),
					message,
				})?;
		}
		let mut last_handle: Option<JobHandle> = None;

		// A persistent job stores its entries under a location, so each path must be
		// inside one. Without it the job has nowhere to write and cannot run.
		let locations = match self.input.persistence {
			IndexPersistence::Persistent => {
				crate::location::LocationManager::new((*context.events).clone())
					.list_locations(&library)
					.await
					.map_err(|e| ActionError::Internal(format!("Failed to list locations: {e}")))?
			}
			IndexPersistence::Ephemeral => Vec::new(),
		};

		for path in &self.input.paths {
			let wing_path = crate::domain::addressing::WingPath::local(path.clone());

			let mut config = match self.input.persistence {
				IndexPersistence::Ephemeral => {
					// Directory browsing, not volume indexing
					IndexerJobConfig::ephemeral_browse(wing_path, self.input.scope, false)
				}
				IndexPersistence::Persistent => {
					let location = locations
						.iter()
						.filter(|location| path.starts_with(&location.path))
						.max_by_key(|location| {
							// A location in mode `none` leaves its folder to the one around it.
							let indexes = location.index_mode != crate::location::IndexMode::None;
							(indexes, location.path.components().count())
						})
						.ok_or_else(|| ActionError::Validation {
							field: "paths".to_string(),
							message: format!(
								"{} is not inside a location; add it as a location to index it persistently",
								path.display()
							),
						})?;
					let mut c = IndexerJobConfig::new(
						location.id,
						wing_path,
						self.input.mode.inner_mode().clone(),
					);
					c.scope = self.input.scope;
					if self.input.scope == IndexScope::Current {
						c.max_depth = Some(1);
					}
					c
				}
			};

			config.mode = self.input.mode.inner_mode().clone();

			// TODO: Apply include_hidden via rule_toggles when available

			// Opening an unindexed folder scans it too; only a persistent scan is a task
			// a person asked for.
			let action_context = matches!(self.input.persistence, IndexPersistence::Persistent)
				.then(|| self.create_action_context());
			let job = IndexerJob::new(config);
			let handle = library
				.jobs()
				.dispatch_with_priority(job, JobPriority::NORMAL, action_context)
				.await
				.map_err(ActionError::Job)?;
			last_handle = Some(handle);
		}

		last_handle
			.ok_or(ActionError::Validation {
				field: "paths".to_string(),
				message: "No paths provided".to_string(),
			})
			.map(|handle| handle.into())
	}

	fn action_kind(&self) -> &'static str {
		"indexing.index"
	}
}

impl ActionContextProvider for IndexingAction {
	fn create_action_context(&self) -> crate::infra::action::context::ActionContext {
		use crate::infra::action::context::{sanitize_action_input, ActionContext};

		ActionContext::new(
			Self::action_type_name(),
			sanitize_action_input(&self.input),
			json!({
				"operation": "manual_scan",
				"trigger": "user_action",
				"paths_count": self.input.paths.len(),
				"mode": self.input.mode,
				"scope": self.input.scope,
				"persistence": self.input.persistence
			}),
		)
	}

	fn action_type_name() -> &'static str
	where
		Self: Sized,
	{
		"indexing.scan"
	}
}

crate::register_library_action!(IndexingAction, "indexing.start");
