//! Volume class output

use serde::{Deserialize, Serialize};
use specta::Type;

use crate::domain::volume::Volume;

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct VolumeSetClassOutput {
	/// The volume with the choice, the suggestion that it wins over and the evidence for that.
	pub volume: Volume,
}
