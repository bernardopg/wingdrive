//! Location update action handler

use super::output::LocationUpdateOutput;
use crate::{
	context::CoreContext,
	domain::location::JobPolicies,
	infra::action::{
		context::ActionContextProvider,
		error::{ActionError, ActionResult},
		LibraryAction,
	},
	infra::db::entities,
};
use async_trait::async_trait;
use sea_orm::{ActiveModelTrait, ColumnTrait, EntityTrait, QueryFilter, Set};
use serde::{Deserialize, Serialize};
use serde_json::json;
use specta::Type;
use std::sync::Arc;
use uuid::Uuid;

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct LocationUpdateInput {
	/// UUID of the location to update
	pub id: Uuid,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub index_mode: Option<crate::domain::IndexMode>,

	/// Optional new name for the location
	pub name: Option<String>,

	/// Optional job policies to update
	pub job_policies: Option<JobPolicies>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LocationUpdateAction {
	input: LocationUpdateInput,
}

impl LocationUpdateAction {
	pub fn new(input: LocationUpdateInput) -> Self {
		Self { input }
	}
}

impl LibraryAction for LocationUpdateAction {
	type Input = LocationUpdateInput;
	type Output = LocationUpdateOutput;

	fn from_input(input: LocationUpdateInput) -> Result<Self, String> {
		Ok(LocationUpdateAction::new(input))
	}

	async fn execute(
		self,
		library: std::sync::Arc<crate::library::Library>,
		context: std::sync::Arc<CoreContext>,
	) -> Result<Self::Output, ActionError> {
		let db = library.db().conn();

		// Find the location by UUID
		let location = entities::location::Entity::find()
			.filter(entities::location::Column::Uuid.eq(self.input.id))
			.one(db)
			.await
			.map_err(ActionError::SeaOrm)?
			.ok_or_else(|| ActionError::LocationNotFound(self.input.id))?;

		let indexing_changed = self.input.index_mode.is_some()
			|| self.input.job_policies.as_ref().is_some_and(|p| {
				p.indexing.is_some()
					|| JobPolicies::indexing_rules(location.job_policies.as_deref()).is_some()
			});
		if indexing_changed {
			crate::service::stale::local(&library, location.uuid)
				.await
				.map_err(|e| ActionError::InvalidInput(e.to_string()))?;
		}
		// Build the update
		let mut active: entities::location::ActiveModel = location.clone().into();

		if let Some(mode) = self.input.index_mode {
			use crate::domain::IndexMode;
			if location.index_mode == "none" {
				return Err(ActionError::InvalidInput("Enable indexing first".into()));
			}
			active.index_mode = Set(match mode {
				IndexMode::Shallow => "shallow",
				IndexMode::Content => "content",
				IndexMode::Deep => "deep",
				_ => return Err(ActionError::InvalidInput("Unsupported index mode".into())),
			}
			.to_string());
		}
		if let Some(name) = &self.input.name {
			active.name = Set(Some(name.clone()));
		}

		if let Some(ref job_policies) = self.input.job_policies {
			if let Some(rules) = &job_policies.indexing {
				crate::ops::indexing::rules::exclusions(&rules.exclude_globs)
					.map_err(|e| ActionError::InvalidInput(e.to_string()))?;
			}
			let json_str = serde_json::to_string(job_policies).map_err(|e| {
				ActionError::Internal(format!("Failed to serialize job policies: {}", e))
			})?;
			active.job_policies = Set(Some(json_str));
		}

		active.updated_at = Set(crate::timestamp::Timestamp::now());

		// Execute update
		let updated_location = active.update(db).await.map_err(ActionError::SeaOrm)?;

		if indexing_changed {
			crate::service::stale::refresh_rules(&library, &updated_location)
				.await
				.map_err(|e| ActionError::Internal(e.to_string()))?;
		}
		// Emit ResourceChanged event for UI reactivity using EventEmitter trait
		use crate::domain::resource::EventEmitter;
		crate::domain::Location::emit_changed_batch(db, &context.events, &[updated_location.uuid])
			.await
			.map_err(|e| ActionError::Internal(format!("Failed to emit location event: {}", e)))?;

		Ok(LocationUpdateOutput { id: self.input.id })
	}

	fn action_kind(&self) -> &'static str {
		"locations.update"
	}

	async fn validate(
		&self,
		library: &std::sync::Arc<crate::library::Library>,
		context: std::sync::Arc<crate::context::CoreContext>,
	) -> Result<crate::infra::action::ValidationResult, ActionError> {
		// Validate that the location exists
		let db = library.db().conn();
		let exists = entities::location::Entity::find()
			.filter(entities::location::Column::Uuid.eq(self.input.id))
			.one(db)
			.await
			.map_err(ActionError::SeaOrm)?
			.is_some();

		if !exists {
			return Err(ActionError::LocationNotFound(self.input.id));
		}

		Ok(crate::infra::action::ValidationResult::Success { metadata: None })
	}
}

impl ActionContextProvider for LocationUpdateAction {
	fn create_action_context(&self) -> crate::infra::action::context::ActionContext {
		use crate::infra::action::context::{sanitize_action_input, ActionContext};

		ActionContext::new(
			Self::action_type_name(),
			sanitize_action_input(&self.input),
			json!({
				"operation": "update_location",
				"trigger": "user_action",
				"location_id": self.input.id,
			}),
		)
	}

	fn action_type_name() -> &'static str
	where
		Self: Sized,
	{
		"locations.update"
	}
}

// Register action
crate::register_library_action!(LocationUpdateAction, "locations.update");
