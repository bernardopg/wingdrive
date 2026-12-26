//! # Location storage intent
//!
//! `locations.set_class` records what the user wants from a location. It is separate from
//! `locations.update` because an absent field there means "keep", which leaves no way to clear.
//! The action writes one column: it moves no file, starts no job and touches no volume.

use std::sync::Arc;

use sea_orm::{ActiveModelTrait, ColumnTrait, EntityTrait, QueryFilter, Set};
use serde::{Deserialize, Serialize};
use specta::Type;
use uuid::Uuid;

use super::output::LocationSetClassOutput;
use crate::{
	context::CoreContext,
	domain::{location::LogicalClass, resource::EventEmitter, Location},
	infra::{
		action::{error::ActionError, LibraryAction},
		db::entities,
		sync::ChangeType,
	},
	library::Library,
};

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct LocationSetClassInput {
	/// UUID of the location
	pub id: Uuid,

	/// Class to set. `null` clears it.
	pub logical_class: Option<LogicalClass>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LocationSetClassAction {
	input: LocationSetClassInput,
}

impl LibraryAction for LocationSetClassAction {
	type Input = LocationSetClassInput;
	type Output = LocationSetClassOutput;

	fn from_input(input: Self::Input) -> Result<Self, String> {
		Ok(Self { input })
	}

	async fn execute(
		self,
		library: Arc<Library>,
		context: Arc<CoreContext>,
	) -> Result<Self::Output, ActionError> {
		let LocationSetClassInput { id, logical_class } = self.input;
		let db = library.db().conn();
		if entities::location::Entity::find()
			.filter(entities::location::Column::Uuid.eq(id))
			.one(db)
			.await?
			.is_none()
		{
			return Err(ActionError::LocationNotFound(id));
		}
		// Only the owner publishes a location, so a class written here for a location of another
		// device would vanish on that device's next change.
		let location = crate::service::stale::local(&library, id)
			.await
			.map_err(|e| ActionError::InvalidInput(e.to_string()))?;

		let mut active: entities::location::ActiveModel = location.into();
		active.logical_class = Set(logical_class.map(|class| class.as_str().to_string()));
		active.updated_at = Set(crate::timestamp::Timestamp::now());
		let updated = active.update(db).await?;

		// The class is saved either way. Peers read it on their next catch-up when this fails.
		if let Err(error) = library
			.sync_model_with_db(&updated, ChangeType::Update, db)
			.await
		{
			tracing::warn!(%error, location = %id, "Failed to sync the class of a location");
		}
		Location::emit_changed_batch(db, &context.events, &[id])
			.await
			.map_err(|e| ActionError::Internal(format!("Failed to emit location event: {e}")))?;

		Ok(LocationSetClassOutput { id, logical_class })
	}

	fn action_kind(&self) -> &'static str {
		"locations.set_class"
	}
}

crate::register_library_action!(LocationSetClassAction, "locations.set_class");
