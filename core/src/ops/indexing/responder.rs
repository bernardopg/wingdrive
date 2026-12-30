//! Persistent location responder.
//!
//! Thin adapter over `DatabaseAdapter` that translates filesystem
//! events into database mutations. The watcher calls `apply_batch` with events;
//! this module delegates to the unified change handling infrastructure.

use crate::context::CoreContext;
use crate::ops::indexing::change_detection::{self, ChangeConfig, DatabaseAdapter};
use crate::ops::indexing::presence::Presence;
use crate::ops::indexing::rules::RuleToggles;
use anyhow::Result;
use std::path::Path;
use std::sync::Arc;
use uuid::Uuid;
use wing_fs_watcher::FsEvent;

/// Translates a single filesystem event into database mutations.
///
/// Creates a `DatabaseAdapter` and delegates to the unified change
/// handling infrastructure in `change_detection`.
pub async fn apply(
	context: &Arc<CoreContext>,
	library_id: Uuid,
	location_id: Uuid,
	event: FsEvent,
	rule_toggles: RuleToggles,
	location_root: &Path,
	volume_backend: Option<&Arc<dyn crate::volume::VolumeBackend>>,
) -> Result<()> {
	apply_batch(
		context,
		library_id,
		location_id,
		vec![event],
		rule_toggles,
		location_root,
		volume_backend,
	)
	.await
}

/// Processes multiple filesystem events as a batch.
///
/// Creates a `DatabaseAdapter` and delegates to the unified
/// `change_detection::apply_batch` which handles deduplication, ordering,
/// and correct processing sequence (removes, renames, creates, modifies).
///
/// Fails with [`Unavailable`](crate::ops::indexing::presence::Unavailable) and changes nothing
/// when the disk of the location is not there: events that were still queued when it left
/// describe files nobody can look at anymore. The scan after its return sees what they meant.
pub async fn apply_batch(
	context: &Arc<CoreContext>,
	library_id: Uuid,
	location_id: Uuid,
	events: Vec<FsEvent>,
	rule_toggles: RuleToggles,
	location_root: &Path,
	volume_backend: Option<&Arc<dyn crate::volume::VolumeBackend>>,
) -> Result<()> {
	if events.is_empty() {
		return Ok(());
	}

	tracing::debug!(
		"Responder received batch of {} events for location {}",
		events.len(),
		location_id
	);

	let library = context
		.get_library(library_id)
		.await
		.ok_or_else(|| anyhow::anyhow!("Library not found: {}", library_id))?;
	let presence = Presence::check(&library, location_id, location_root).await?;

	let mut handler = DatabaseAdapter::new(
		context.clone(),
		library_id,
		location_id,
		location_root,
		volume_backend.cloned(),
	)
	.await?;

	let config = ChangeConfig {
		rule_toggles,
		location_root,
		volume_backend,
		away: presence.away(),
	};

	change_detection::apply_batch(&mut handler, events, &config).await?;
	handler.scan_new_folders().await
}
