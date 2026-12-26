//! # Class chosen by the user
//!
//! `volumes.set_class` records what a disk is when detection does not know or is wrong. The
//! choice is kept apart from the suggestion, so that removing it brings the suggestion back.

use std::sync::Arc;

use serde::{Deserialize, Serialize};
use specta::Type;
use uuid::Uuid;

use super::output::VolumeSetClassOutput;
use crate::{
	context::CoreContext,
	infra::action::{error::ActionError, LibraryAction},
	library::Library,
	volume::DiskType,
};

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct VolumeSetClassInput {
	/// UUID of a tracked volume of this device
	pub volume_id: Uuid,

	/// Class to set. `null` removes the choice.
	pub class: Option<DiskType>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VolumeSetClassAction {
	input: VolumeSetClassInput,
}

impl LibraryAction for VolumeSetClassAction {
	type Input = VolumeSetClassInput;
	type Output = VolumeSetClassOutput;

	fn from_input(input: Self::Input) -> Result<Self, String> {
		// The library stores an unknown class as no choice, which is what `null` asks for.
		if input.class == Some(DiskType::Unknown) {
			return Err("Unknown is not a class to choose. Send null to remove the choice.".into());
		}
		Ok(Self { input })
	}

	async fn execute(
		self,
		library: Arc<Library>,
		context: Arc<CoreContext>,
	) -> Result<Self::Output, ActionError> {
		let VolumeSetClassInput { volume_id, class } = self.input;
		let volume = context
			.volume_manager
			.set_user_class(&library, volume_id, class)
			.await
			.map_err(|e| ActionError::InvalidInput(e.to_string()))?;
		Ok(VolumeSetClassOutput { volume })
	}

	fn action_kind(&self) -> &'static str {
		"volumes.set_class"
	}
}

crate::register_library_action!(VolumeSetClassAction, "volumes.set_class");
