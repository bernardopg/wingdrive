//! # Disks a location was indexed from
//!
//! `mounts` names the mount points the index was read through, so that a later run can tell an
//! emptied folder from the empty mount point of a disk that left. It describes this device's
//! mounts and is never replicated.

use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
	async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
		manager
			.get_connection()
			.execute_unprepared(
				"ALTER TABLE location_watcher_state ADD COLUMN mounts TEXT;
				ALTER TABLE location_watcher_state ADD COLUMN available INTEGER NOT NULL DEFAULT 1;",
			)
			.await?;
		Ok(())
	}

	async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
		manager
			.get_connection()
			.execute_unprepared(
				"ALTER TABLE location_watcher_state DROP COLUMN mounts;
				ALTER TABLE location_watcher_state DROP COLUMN available;",
			)
			.await?;
		Ok(())
	}
}
