//! # Physical disk of a volume
//!
//! `volumes.physical_disk` names the disk that holds a volume, so that two partitions of one disk
//! stop counting as two copies. It starts as NULL, which means unknown: the columns that exist
//! already hold a device path such as `/dev/sdb1`, and that name moves between disks.

use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
	async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
		manager
			.alter_table(
				Table::alter()
					.table(Alias::new("volumes"))
					.add_column(ColumnDef::new(Alias::new("physical_disk")).string().null())
					.to_owned(),
			)
			.await
	}

	async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
		manager
			.alter_table(
				Table::alter()
					.table(Alias::new("volumes"))
					.drop_column(Alias::new("physical_disk"))
					.to_owned(),
			)
			.await
	}
}
