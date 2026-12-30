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
	/// Items that the source's list shows. Records of other models, such as the comments of an
	/// issue, are not counted. Follows an import while it runs.
	pub item_count: i64,
	/// When the last sync that finished without an error ended; a failed one does not move it
	pub last_synced: Option<String>,
	/// `idle`, `syncing`, or `error` when the last sync failed or was interrupted
	pub status: String,
	/// The last sync failed or none ever finished, so changes may be missing
	pub stale: bool,
	/// What the sync that runs now is doing
	pub progress: Option<SourceSyncProgress>,
}

/// The part of a sync that runs
#[derive(Debug, Clone, Copy, Serialize, Deserialize, Type, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SourceSyncPhase {
	/// The adapter reads its service and the source stores what it prints
	Importing,
	/// The safety screening reads the stored records, which then become searchable
	Screening,
}

/// How far a sync is
#[derive(Debug, Clone, Copy, Serialize, Deserialize, Type, PartialEq, Eq)]
pub struct SourceSyncProgress {
	pub phase: SourceSyncPhase,
	/// Items the source holds while it imports, records checked while it screens
	pub done: u32,
	/// Records to check. Nobody knows how many an import will bring
	pub total: Option<u32>,
}

impl From<wing_archive::SyncProgress> for SourceSyncProgress {
	fn from(progress: wing_archive::SyncProgress) -> Self {
		Self {
			phase: match progress.phase {
				wing_archive::SyncPhase::Importing => SourceSyncPhase::Importing,
				wing_archive::SyncPhase::Screening => SourceSyncPhase::Screening,
			},
			done: progress.done as u32,
			total: progress.total.map(|total| total as u32),
		}
	}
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
			progress: source.progress.map(Into::into),
		})
	}
}
