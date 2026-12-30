//! # Independent copies
//!
//! The one definition of a copy that the redundancy summary, the search filters and every
//! drill-down share. A copy is a file on a physical disk, so two paths or two partitions of one
//! disk count once. Matching content on two volumes proves nothing by itself: the disk behind a
//! volume can be unknown, and a disconnected disk cannot be read. Those cases have their own
//! status, so no caller can add them to the redundant total by accident.

use std::collections::HashMap;

use sea_orm::{
	ConnectionTrait, DbBackend, DbErr, EntityTrait, FromQueryResult, QueryOrder, Statement,
};
use serde::{Deserialize, Serialize};
use specta::Type;
use uuid::Uuid;

use crate::{
	infra::db::entities::{entry, volume},
	volume::physical_disk::number_disks,
};

/// What the library can prove about the copies of one file.
///
/// Every indexed file on a tracked volume has exactly one status.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Type)]
pub enum RedundancyStatus {
	/// Every copy on record is on one physical disk.
	AtRisk,
	/// Copies are on two or more physical disks that are connected now.
	Redundant,
	/// Copies are on two or more physical disks, but fewer than two are connected now.
	OfflineCopy,
	/// Copies are on two or more volumes, and the physical disk of at least one is unknown.
	UnknownDisk,
	/// The file has no content hash, so its copies cannot be found. Empty files never have one.
	Unhashed,
}

impl RedundancyStatus {
	/// Every status, in the order of the codes that [`CopyIndex::status_sql`] returns.
	pub const ALL: [Self; 5] = [
		Self::AtRisk,
		Self::Redundant,
		Self::OfflineCopy,
		Self::UnknownDisk,
		Self::Unhashed,
	];

	fn code(self) -> usize {
		self as usize
	}
}

/// A tracked volume as a place where copies live.
#[derive(Debug, Clone)]
pub struct CopyVolume {
	pub model: volume::Model,
	/// Whether files on the volume can be read now, as far as this device can tell.
	pub is_reachable: bool,
	/// Number of the physical disk, the same for every volume that shares one. It is the position
	/// of the first of them in [`CopyIndex::volumes`]. `None` when the disk is unknown.
	pub disk: Option<usize>,
}

/// The tracked volumes of a library with the disk behind each one.
#[derive(Debug, Clone)]
pub struct CopyIndex {
	pub volumes: Vec<CopyVolume>,
}

impl CopyIndex {
	pub async fn load(db: &impl ConnectionTrait) -> Result<Self, DbErr> {
		Ok(Self::new(
			volume::Entity::find()
				.order_by_asc(volume::Column::Id)
				.all(db)
				.await?,
			crate::device::get_current_device_id(),
			crate::device::is_device_connected,
		))
	}

	pub(super) fn new(
		volumes: Vec<volume::Model>,
		this_device: Uuid,
		is_connected: impl Fn(Uuid) -> bool,
	) -> Self {
		let names: Vec<_> = volumes
			.iter()
			.map(|volume| volume.physical_disk.as_deref())
			.collect();
		let disks = number_disks(&names);
		let volumes = volumes
			.into_iter()
			.zip(disks)
			.map(|(model, disk)| CopyVolume {
				disk,
				is_reachable: if model.device_id == this_device {
					model.is_online
				} else {
					// Owners do not publish whether a drive is plugged in, so a removable one on
					// another device is never confirmed.
					is_connected(model.device_id) && model.is_removable != Some(true)
				},
				model,
			})
			.collect();
		Self { volumes }
	}

	/// Name of the physical disk of a volume. Volumes that share a disk get the same name, also when
	/// their devices know different names of it, so a client can compare them as text.
	pub fn disk_name(&self, volume: &CopyVolume) -> Option<String> {
		self.volumes.get(volume.disk?)?.model.physical_disk.clone()
	}

	/// Row IDs of the tracked volumes, for an `IN (...)` list.
	///
	/// Entries keep the ID of a volume that was removed from the library. Such a file is not a
	/// copy anymore, because nothing says where it is.
	pub fn volume_ids_sql(&self) -> String {
		self.volumes
			.iter()
			.map(|volume| volume.model.id.to_string())
			.collect::<Vec<_>>()
			.join(",")
	}

	/// Number of the physical disk that holds the entry `e`, NULL when it is unknown.
	///
	/// A library has few volumes, and a `CASE` costs less than a join for each entry.
	fn disk_sql(&self, only_reachable: bool) -> String {
		let mut cases = String::new();
		for volume in &self.volumes {
			let Some(disk) = volume.disk else {
				continue;
			};
			if volume.is_reachable || !only_reachable {
				cases.push_str(&format!(" WHEN {} THEN {disk}", volume.model.id));
			}
		}
		if cases.is_empty() {
			"NULL".to_string()
		} else {
			format!("CASE e.volume_id{cases} END")
		}
	}

	/// Code of the status of one hashed content. Goes with [`Self::copies_from_sql`].
	pub fn status_sql(&self) -> String {
		// MIN < MAX means "at least two different values" and skips NULL, without the temporary
		// table that COUNT(DISTINCT) needs for each content.
		format!(
			"CASE WHEN MIN({connected}) < MAX({connected}) THEN {redundant} \
			 WHEN MIN({disk}) < MAX({disk}) THEN {offline} \
			 WHEN MIN(e.volume_id) < MAX(e.volume_id) AND COUNT({disk}) < COUNT(*) THEN {unknown} \
			 ELSE {at_risk} END",
			connected = self.disk_sql(true),
			disk = self.disk_sql(false),
			redundant = RedundancyStatus::Redundant.code(),
			offline = RedundancyStatus::OfflineCopy.code(),
			unknown = RedundancyStatus::UnknownDisk.code(),
			at_risk = RedundancyStatus::AtRisk.code(),
		)
	}

	/// Every copy on a tracked volume, as entries `e` in groups of the same content.
	///
	/// The unary plus keeps SQLite on `idx_entries_content_volume`, which returns the groups in
	/// order. Without it, the planner reads the entries by volume and sorts them.
	pub fn copies_from_sql(&self) -> String {
		self.copies_of_sql("e.content_id IS NOT NULL")
	}

	fn copies_of_sql(&self, contents: &str) -> String {
		format!(
			"FROM entries e WHERE {contents} AND e.volume_id IS NOT NULL \
			 AND +e.volume_id IN ({volumes}) AND +e.kind = {file} GROUP BY e.content_id",
			volumes = self.volume_ids_sql(),
			file = entry::EntryKind::File as i32,
		)
	}

	/// Contents with this status, from the one with this ID on and in the order of the IDs. With a
	/// volume, only those that it holds.
	///
	/// The index returns the groups in this order, so a page costs only the contents that it reads.
	pub(super) fn contents_sql(
		&self,
		status: RedundancyStatus,
		volume: Option<i32>,
		from: i32,
		limit: usize,
	) -> String {
		let held = volume.map_or(String::new(), |volume| {
			format!(" AND MAX(e.volume_id = {volume})")
		});
		format!(
			"SELECT e.content_id {copies} HAVING {found} = {status}{held} \
			 ORDER BY e.content_id LIMIT {limit}",
			copies = self.copies_of_sql(&format!("e.content_id >= {from}")),
			found = self.status_sql(),
			status = status.code(),
		)
	}

	/// Status of each of these contents, by the row ID of the content identity. One that no
	/// tracked volume holds is not in the answer.
	///
	/// It costs an index lookup for each content, so a caller that needs a few does not read
	/// the copies of the whole library.
	pub async fn statuses(
		&self,
		db: &impl ConnectionTrait,
		contents: &[i32],
	) -> Result<HashMap<i32, RedundancyStatus>, DbErr> {
		#[derive(FromQueryResult)]
		struct Row {
			content_id: i32,
			status: i32,
		}
		let mut statuses = HashMap::with_capacity(contents.len());
		for chunk in contents.chunks(500) {
			let ids = chunk
				.iter()
				.map(i32::to_string)
				.collect::<Vec<_>>()
				.join(",");
			let rows = Row::find_by_statement(Statement::from_string(
				DbBackend::Sqlite,
				format!(
					"SELECT e.content_id AS content_id, {status} AS status {copies}",
					status = self.status_sql(),
					copies = self.copies_of_sql(&format!("e.content_id IN ({ids})")),
				),
			))
			.all(db)
			.await?;
			statuses.extend(rows.iter().filter_map(|row| {
				let status = RedundancyStatus::ALL.get(usize::try_from(row.status).ok()?)?;
				Some((row.content_id, *status))
			}));
		}
		Ok(statuses)
	}

	/// Condition on `entries` for the files that have one of these statuses.
	pub fn status_condition_sql(&self, statuses: &[RedundancyStatus]) -> String {
		let hashed = statuses
			.iter()
			.filter(|status| **status != RedundancyStatus::Unhashed)
			.map(|status| status.code().to_string())
			.collect::<Vec<_>>()
			.join(",");
		let mut conditions = Vec::new();
		if !hashed.is_empty() {
			conditions.push(self.content_condition_sql(&format!(
				"{status} IN ({hashed})",
				status = self.status_sql()
			)));
		}
		if statuses.contains(&RedundancyStatus::Unhashed) {
			conditions.push("entries.content_id IS NULL".to_string());
		}
		self.files_sql(&conditions.join(" OR "))
	}

	/// Condition on `entries` for the files whose number of independent copies is in a range.
	///
	/// The number is the known physical disks that hold the content, connected or not, and at
	/// least 1. A volume whose disk is unknown adds nothing, so it is what the library can prove
	/// and not what it hopes for. A file without a content hash has no number and never matches.
	pub fn copies_condition_sql(&self, min: Option<u32>, max: Option<u32>) -> String {
		self.files_sql(&self.content_condition_sql(&format!(
			"MAX(COUNT(DISTINCT {disk}), 1) BETWEEN {min} AND {max}",
			disk = self.disk_sql(false),
			min = min.unwrap_or(0),
			max = max.unwrap_or(u32::MAX),
		)))
	}

	fn content_condition_sql(&self, having: &str) -> String {
		format!(
			"entries.content_id IN (SELECT e.content_id {copies} HAVING {having})",
			copies = self.copies_from_sql()
		)
	}

	fn files_sql(&self, condition: &str) -> String {
		format!(
			"entries.kind = {file} AND entries.volume_id IN ({volumes}) AND ({condition})",
			file = entry::EntryKind::File as i32,
			volumes = self.volume_ids_sql(),
		)
	}
}

#[cfg(test)]
pub(super) mod tests {
	use super::*;
	use crate::timestamp::Timestamp;

	const HERE: Uuid = Uuid::from_u128(1);
	const PEER: Uuid = Uuid::from_u128(2);

	pub(in crate::ops::redundancy) fn volume(
		id: i32,
		device_id: Uuid,
		is_removable: Option<bool>,
	) -> volume::Model {
		let now = Timestamp::now();
		volume::Model {
			id,
			uuid: Uuid::from_u128(100 + id as u128),
			device_id,
			fingerprint: format!("volume-{id}"),
			display_name: None,
			tracked_at: now,
			last_seen_at: now,
			is_online: false,
			total_capacity: None,
			available_capacity: None,
			unique_bytes: None,
			read_speed_mbps: None,
			write_speed_mbps: None,
			last_speed_test_at: None,
			total_file_count: None,
			total_directory_count: None,
			last_indexed_at: None,
			file_system: None,
			mount_point: None,
			is_removable,
			is_network_drive: None,
			device_model: None,
			volume_type: None,
			is_user_visible: None,
			auto_track_eligible: None,
			cloud_identifier: None,
			cloud_config: None,
			disk_type: None,
			class_evidence: None,
			user_class: None,
			physical_disk: Some("disk".into()),
		}
	}

	#[test]
	fn only_a_volume_that_can_be_read_now_is_reachable() {
		let mut mounted = volume(1, HERE, Some(true));
		mounted.is_online = true;
		let rows = vec![
			mounted,
			volume(2, HERE, None),
			volume(3, PEER, Some(false)),
			volume(4, PEER, None),
			volume(5, PEER, Some(true)),
		];
		let reachable = |is_connected: bool| {
			CopyIndex::new(rows.clone(), HERE, |_| is_connected)
				.volumes
				.iter()
				.filter(|volume| volume.is_reachable)
				.map(|volume| volume.model.id)
				.collect::<Vec<_>>()
		};
		assert_eq!(reachable(false), [1]);
		assert_eq!(
			reachable(true),
			[1, 3, 4],
			"nobody says whether the peer's removable drive is plugged in"
		);
	}

	#[test]
	fn volumes_share_a_disk_when_any_name_of_it_is_the_same() {
		use crate::volume::physical_disk::{identity, DiskAnswers};

		let name = |wwn: Option<&str>, serial: &str| {
			let answers = DiskAnswers {
				wwn: wwn.map(Into::into),
				serial: Some(serial.into()),
				..Default::default()
			};
			identity(&[answers])
		};
		let with = |id, physical_disk| volume::Model {
			physical_disk,
			..volume(id, HERE, None)
		};
		let linux = name(Some("naa.5000c500a1b2c3d4"), "WL1234AB");
		let index = CopyIndex::new(
			vec![
				with(1, linux.clone()),
				with(2, name(None, "WL9999ZZ")),
				// The first disk, read by a Mac.
				with(3, name(None, "WL1234AB")),
				with(4, None),
				// What 3.20.0 stored cannot be compared.
				with(5, Some("0123456789abcdef0123456789abcdef".into())),
			],
			HERE,
			|_| true,
		);
		let disks: Vec<_> = index.volumes.iter().map(|volume| volume.disk).collect();
		assert_eq!(disks, [Some(0), Some(1), Some(0), None, None]);
		assert_eq!(index.disk_name(&index.volumes[2]), linux);
		assert_eq!(index.disk_name(&index.volumes[4]), None);
		assert_eq!(
			index.disk_sql(false),
			"CASE e.volume_id WHEN 1 THEN 0 WHEN 2 THEN 1 WHEN 3 THEN 0 END"
		);
	}

	#[test]
	fn the_codes_in_sql_are_the_positions_in_all() {
		for (position, status) in RedundancyStatus::ALL.into_iter().enumerate() {
			assert_eq!(status.code(), position);
		}
	}
}
