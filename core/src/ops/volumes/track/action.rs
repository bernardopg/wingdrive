//! Volume track action

use super::{VolumeTrackInput, VolumeTrackOutput};
use crate::{context::CoreContext, infra::action::error::ActionError, volume::VolumeFingerprint};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VolumeTrackAction {
	input: VolumeTrackInput,
}

impl VolumeTrackAction {
	pub fn new(input: VolumeTrackInput) -> Self {
		Self { input }
	}
}

crate::register_library_action!(VolumeTrackAction, "volumes.track");

impl crate::infra::action::LibraryAction for VolumeTrackAction {
	type Input = VolumeTrackInput;
	type Output = VolumeTrackOutput;

	fn from_input(input: Self::Input) -> Result<Self, String> {
		Ok(VolumeTrackAction::new(input))
	}

	async fn execute(
		self,
		library: Arc<crate::library::Library>,
		context: Arc<CoreContext>,
	) -> Result<Self::Output, ActionError> {
		let fingerprint = VolumeFingerprint::from_string(&self.input.fingerprint)
			.map_err(|e| ActionError::Internal(format!("Invalid fingerprint: {}", e)))?;

		// Verify the volume is user-visible before tracking
		let volumes = context.volume_manager.get_all_volumes().await;
		let volume_to_track = volumes
			.iter()
			.find(|v| v.fingerprint == fingerprint)
			.ok_or_else(|| ActionError::Internal("Volume not found".to_string()))?;

		if !volume_to_track.is_user_visible {
			return Err(ActionError::Internal(
				"Cannot track system volumes".to_string(),
			));
		}

		let volumes = &context.volume_manager;
		let given = self.input.display_name.clone();
		let failed = |e: crate::volume::error::VolumeError| ActionError::Internal(e.to_string());
		let mut tracked_volume = volumes
			.track_volume(&library, &fingerprint, given.clone())
			.await
			.map_err(failed)?;
		// It can be tracked already, under another name.
		if let Some(name) = given {
			tracked_volume = volumes
				.rename_volume(&library, tracked_volume, name)
				.await
				.map_err(failed)?;
		}

		// Clients know the volume by the id and the name of its row.
		let vol = volume_to_track
			.clone()
			.in_library(library.id(), &tracked_volume.to_tracked_volume());

		use crate::domain::resource::EventEmitter;
		vol.emit_changed(&context.events)
			.map_err(|e| ActionError::Internal(format!("Failed to emit volume event: {}", e)))?;

		Ok(VolumeTrackOutput {
			volume_id: tracked_volume.uuid,
			fingerprint: tracked_volume.fingerprint,
			name: tracked_volume
				.display_name
				.unwrap_or_else(|| "Unnamed".to_string()),
			is_online: tracked_volume.is_online,
		})
	}

	fn action_kind(&self) -> &'static str {
		"volumes.track"
	}
}
