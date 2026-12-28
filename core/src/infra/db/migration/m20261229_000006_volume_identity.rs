//! # Volumes keep their row under the new rules
//!
//! 3.20.0 made two mistakes about what a volume is, and a third one about what it stored:
//!
//! - A share was an external or internal disk when it was mounted below `/mnt`, `/media` or
//!   `/Volumes`. Detection calls it a network volume now, under another fingerprint, and would not
//!   find its row. The row has everything that the new fingerprint is made of, so it moves here, for
//!   the volumes of every device in the library. Peers come to the same result on their own.
//! - The digest of the physical disk was a fast hash of the serial number, which can be found again
//!   by trying all of them. It gets a slow hash on top. It no longer counts for redundancy, and
//!   proves one last thing when its disk is seen again: that this is the disk of the row.
//! - An internal disk was its mount point. Only the mounted disk can say its new name, so that part
//!   happens at detection, in `adopt_former_rows` of the volume manager.
//!
//! No row is added or removed, and no id changes, so locations, entries and tags stay where they
//! are. There is no way back: the fast hash is gone on purpose, and 3.20.0 detects a share as a new
//! volume.

use sea_orm_migration::{
	prelude::*,
	sea_orm::{DbBackend, FromQueryResult, Statement},
};

use crate::volume::{physical_disk, utils::is_network_mount};

#[derive(DeriveMigrationName)]
pub struct Migration;

#[derive(FromQueryResult)]
struct Row {
	id: i32,
	fingerprint: String,
	device_id: uuid::Uuid,
	device_model: Option<String>,
	file_system: Option<String>,
	mount_point: Option<String>,
	physical_disk: Option<String>,
}

impl Row {
	/// The fingerprint of a mounted share, or `None` for every other volume.
	fn share(&self) -> Option<String> {
		let (source, mount_point) = (self.device_model.as_ref()?, self.mount_point.as_ref()?);
		// Provider storage is mounted at `s3://bucket` and keeps the fingerprint that its
		// credentials are stored under.
		if mount_point.contains("://") {
			return None;
		}
		is_network_mount(self.file_system.as_deref().unwrap_or_default(), source)
			.then(|| share_fingerprint(source, mount_point))
	}
}

/// What `VolumeFingerprint::from_network_volume` returned when this was written. A migration must
/// give the same result forever.
fn share_fingerprint(source: &str, mount_point: &str) -> String {
	let mut hasher = blake3::Hasher::new();
	hasher.update(b"stable_network_v1:");
	hasher.update(source.as_bytes());
	hasher.update(mount_point.as_bytes());
	hasher.finalize().to_hex().to_string()
}

#[async_trait::async_trait]
impl MigrationTrait for Migration {
	async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
		let db = manager.get_connection();
		let rows = Row::find_by_statement(Statement::from_string(
			DbBackend::Sqlite,
			"SELECT id, fingerprint, device_id, device_model, file_system, mount_point, physical_disk
			 FROM volumes ORDER BY id",
		))
		.all(db)
		.await?;

		for row in &rows {
			let Some(fingerprint) = row.share() else {
				continue;
			};
			// Two rows of one share would fight for its detection.
			let is_taken = rows.iter().any(|other| {
				other.id != row.id
					&& other.device_id == row.device_id
					&& (other.fingerprint == fingerprint
						|| (other.id < row.id && other.share().as_ref() == Some(&fingerprint)))
			});
			if is_taken {
				continue;
			}
			db.execute_raw(Statement::from_sql_and_values(
				DbBackend::Sqlite,
				"UPDATE volumes SET fingerprint = ?, volume_type = 'Network', is_network_drive = 1,
				 is_removable = 0, auto_track_eligible = 0 WHERE id = ?",
				[fingerprint.into(), row.id.into()],
			))
			.await?;
		}

		for row in &rows {
			let retired = row.physical_disk.as_deref().and_then(physical_disk::retire);
			let Some(retired) = retired else {
				continue;
			};
			db.execute_raw(Statement::from_sql_and_values(
				DbBackend::Sqlite,
				"UPDATE volumes SET physical_disk = ? WHERE id = ?",
				[retired.into(), row.id.into()],
			))
			.await?;
		}
		Ok(())
	}

	/// The rows stay as they are. 3.20.0 reads them, and tracks its shares again.
	async fn down(&self, _manager: &SchemaManager) -> Result<(), DbErr> {
		Ok(())
	}
}

#[cfg(test)]
mod tests {
	use std::path::Path;

	use super::*;
	use crate::volume::VolumeFingerprint;

	#[test]
	fn a_migrated_share_has_the_fingerprint_that_detection_gives_it() {
		let (source, point) = ("//nas/share", "/mnt/share");
		assert_eq!(
			share_fingerprint(source, point),
			VolumeFingerprint::from_network_volume(source, &Path::new(point).to_string_lossy()).0
		);
	}
}
