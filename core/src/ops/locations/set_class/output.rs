//! Location storage intent output

use serde::{Deserialize, Serialize};
use specta::Type;
use uuid::Uuid;

use crate::domain::location::LogicalClass;

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct LocationSetClassOutput {
	/// UUID of the location
	pub id: Uuid,

	/// Class the location has now. Empty when none is set.
	pub logical_class: Option<LogicalClass>,
}
