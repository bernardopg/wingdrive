//! Location remove action handler

use super::output::LocationRemoveOutput;
use crate::{
	context::CoreContext,
	domain::addressing::WingPath,
	infra::action::{error::ActionError, LibraryAction},
	library::Library,
	location::{
		manager::LocationManager,
		nesting::{Root, Roots},
	},
	ops::indexing::IndexerJob,
};
use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use specta::Type;
use std::sync::Arc;
use uuid::Uuid;

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct LocationRemoveInput {
	pub location_id: Uuid,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LocationRemoveAction {
	input: LocationRemoveInput,
}

impl LocationRemoveAction {
	/// Create a new location remove action
	pub fn new(input: LocationRemoveInput) -> Self {
		Self { input }
	}
}

// Implement the unified LibraryAction (replaces ActionHandler)
impl LibraryAction for LocationRemoveAction {
	type Input = LocationRemoveInput;
	type Output = LocationRemoveOutput;

	fn from_input(input: LocationRemoveInput) -> Result<Self, String> {
		Ok(LocationRemoveAction::new(input))
	}

	async fn execute(
		self,
		library: std::sync::Arc<crate::library::Library>,
		context: Arc<CoreContext>,
	) -> Result<Self::Output, ActionError> {
		let _guard = library.recovery.dispatch.lock().await;
		// Stop new work before the rows go: the watcher would queue indexing
		// for the tree, and live jobs keep writing while the delete waits for
		// the write lock.
		if let Some(watcher) = context.get_fs_watcher().await {
			if let Err(e) = watcher.unwatch_location(self.input.location_id).await {
				tracing::warn!(
					"Failed to unwatch location {}: {}",
					self.input.location_id,
					e
				);
			}
		}
		let cancelled = library
			.jobs()
			.cancel_location_jobs(self.input.location_id)
			.await;
		if cancelled > 0 {
			tracing::info!(
				"Cancelled {} jobs of location {}",
				cancelled,
				self.input.location_id
			);
		}

		// The outer location, if one takes the folder over, is found by path.
		let roots = Roots::beside(library.db().conn(), self.input.location_id)
			.await
			.map_err(ActionError::SeaOrm)?;
		let location_manager = LocationManager::new(context.events.as_ref().clone());
		let kept = location_manager
			.remove_location(&library, self.input.location_id)
			.await
			.map_err(|e| ActionError::Internal(e.to_string()))?;

		library.recovery.remove_worker(self.input.location_id).await;
		let removed = roots.get(self.input.location_id);
		if let Some(removed) = removed.filter(|removed| kept && removed.indexes()) {
			if let Err(e) = take_over(&library, &roots, removed).await {
				tracing::warn!(
					"Failed to rescan {} for its outer location: {e}",
					removed.path
				);
			}
		}
		Ok(LocationRemoveOutput::new(self.input.location_id, None))
	}

	fn action_kind(&self) -> &'static str {
		"locations.remove"
	}
}

/// Scans the folder of a removed location for the one around it, whose mode and
/// exclusions apply there from now on.
async fn take_over(library: &Library, roots: &Roots, removed: &Root) -> anyhow::Result<()> {
	let Some(outer) = roots
		.iter()
		.filter(|root| root.id != removed.id && root.indexes())
		.filter(|root| removed.path().starts_with(root.path()))
		.max_by_key(|root| root.path().components().count())
	else {
		return Ok(());
	};
	let mut job = IndexerJob::from_location(
		outer.uuid,
		WingPath::local(removed.path().to_path_buf()),
		outer.mode(),
	);
	job.config.rule_toggles = outer.rules(library).await;
	library.jobs().dispatch(job).await?;
	Ok(())
}

// Register action
crate::register_library_action!(LocationRemoveAction, "locations.remove");
