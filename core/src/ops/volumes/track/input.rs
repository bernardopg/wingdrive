//! Volume track input

use crate::volume::VolumeFingerprint;
use serde::{Deserialize, Serialize};
use specta::Type;

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct VolumeTrackInput {
	/// Fingerprint of the volume to track
	pub fingerprint: String,

	/// Name to show for the volume. It also renames a volume that is tracked already.
	pub display_name: Option<String>,
}
