//! Output types for redundancy summary query

use serde::{Deserialize, Serialize};
use specta::Type;
use uuid::Uuid;

/// Complete redundancy summary for the library
///
/// The numbers of one row follow [`RedundancyStatus`](crate::ops::redundancy::copies::RedundancyStatus):
/// each file is in exactly one of at-risk, redundant, offline-copy, unknown-disk and unhashed, and
/// `search.files` with the `redundancy` filter lists the same files.
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct RedundancySummaryOutput {
	/// Per-volume redundancy breakdown
	pub volumes: Vec<VolumeRedundancySummary>,
	/// Library-wide totals
	pub library_totals: LibraryRedundancyTotals,
}

/// Redundancy breakdown for a single volume
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct VolumeRedundancySummary {
	/// Volume UUID
	pub volume_uuid: Uuid,
	/// Display name of the volume
	pub display_name: Option<String>,
	/// Whether files on the volume can be read now, as far as this device can tell
	pub is_online: bool,
	/// When the volume was last seen, which dates the numbers of a disconnected one
	pub last_seen_at: crate::timestamp::Timestamp,
	/// Physical disk that holds the volume. Volumes with the same value share one disk; None
	/// means that the disk is unknown.
	pub physical_disk: Option<String>,
	/// Total bytes of file content on this volume (deduplicated within volume)
	pub total_bytes: i64,
	/// Bytes of content that only one physical disk holds
	pub at_risk_bytes: i64,
	/// Number of files whose content only one physical disk holds
	pub at_risk_file_count: u32,
	/// Bytes of content on at least two physical disks that are connected
	pub redundant_bytes: i64,
	/// Number of files whose content is on at least two physical disks that are connected
	pub redundant_file_count: u32,
	/// Bytes of content whose second physical disk is disconnected
	pub offline_copy_bytes: i64,
	/// Number of files whose content has its second physical disk disconnected
	pub offline_copy_file_count: u32,
	/// Bytes of content on several volumes whose physical disks are not all known
	pub unknown_disk_bytes: i64,
	/// Number of files whose content is on several volumes with an unknown physical disk
	pub unknown_disk_file_count: u32,
	/// Bytes of files without a content hash, each counted on its own
	pub unhashed_bytes: i64,
	/// Number of files without a content hash, empty files included
	pub unhashed_file_count: u32,
	/// Total number of files on this volume
	pub total_file_count: u32,
}

/// Library-wide redundancy totals
///
/// Bytes count each content once. File counts are paths, so they are the sums over the volumes.
/// With `volume_uuids` in the input, both cover only the files on those volumes.
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct LibraryRedundancyTotals {
	/// Bytes of hashed content: at risk, redundant, offline copy and unknown disk together
	pub total_unique_content_bytes: i64,
	/// Content bytes that only one physical disk holds
	pub total_at_risk_bytes: i64,
	/// Content bytes on two or more physical disks that are connected
	pub total_redundant_bytes: i64,
	/// Content bytes whose second physical disk is disconnected
	pub total_offline_copy_bytes: i64,
	/// Content bytes on several volumes whose physical disks are not all known
	pub total_unknown_disk_bytes: i64,
	/// Bytes of files without a content hash, whose copies cannot be found
	pub total_unhashed_bytes: i64,
	pub at_risk_file_count: u32,
	pub redundant_file_count: u32,
	pub offline_copy_file_count: u32,
	pub unknown_disk_file_count: u32,
	pub unhashed_file_count: u32,
	/// Every file on a tracked volume
	pub total_file_count: u32,
	/// Files left in the index by a volume that the library no longer tracks. No other number here
	/// includes them, and they count as a copy of nothing.
	pub files_without_volume: u32,
	/// Redundant bytes over every byte, hashed or not (0.0 = nothing replicated, 1.0 = everything
	/// replicated)
	pub replication_score: f64,
}
