//! Source listing output

use crate::infra::query::QueryError;
use serde::{Deserialize, Serialize};
use specta::Type;
use uuid::Uuid;

/// Information about a source
#[derive(Debug, Clone, Serialize, Deserialize, Type, PartialEq)]
pub struct SourceInfo {
	/// Source ID
	pub id: Uuid,
	/// Display name
	pub name: String,
	/// Data type (e.g., "email", "bookmark", "note")
	pub data_type: String,
	/// Adapter ID
	pub adapter_id: String,
	/// Number of items
	pub item_count: i64,
	/// When the last sync that finished without an error ended; a failed one does not move it
	pub last_synced: Option<String>,
	/// `idle`, `syncing`, or `error` when the last sync failed or was interrupted
	pub status: String,
	/// The last sync failed or none ever finished, so changes may be missing
	pub stale: bool,
}

impl TryFrom<wing_archive::SourceInfo> for SourceInfo {
	type Error = QueryError;

	fn try_from(source: wing_archive::SourceInfo) -> Result<Self, Self::Error> {
		let id = Uuid::parse_str(&source.id)
			.map_err(|e| QueryError::Internal(format!("Invalid source ID: {e}")))?;
		Ok(Self {
			id,
			stale: source.is_stale(),
			name: source.name,
			data_type: source.data_type,
			adapter_id: source.adapter_id,
			item_count: source.item_count,
			last_synced: source.last_synced,
			status: source.status,
		})
	}
}
