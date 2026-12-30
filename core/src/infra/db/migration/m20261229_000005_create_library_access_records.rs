//! # Access records
//!
//! The signed records that say who may use the library, so that a backup has
//! them. The key store of the device has them too, and it is asked first. The
//! devices that are registered at this moment get no record: a paired device
//! could register itself, so being in the list was never a choice of the owner.

use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
	async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
		manager
			.create_table(
				Table::create()
					.table(LibraryAccessRecords::Table)
					.col(
						ColumnDef::new(LibraryAccessRecords::Id)
							.string()
							.not_null()
							.primary_key(),
					)
					.col(
						ColumnDef::new(LibraryAccessRecords::Record)
							.text()
							.not_null(),
					)
					.col(
						ColumnDef::new(LibraryAccessRecords::IsRoot)
							.boolean()
							.not_null(),
					)
					.to_owned(),
			)
			.await
	}

	async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
		manager
			.drop_table(Table::drop().table(LibraryAccessRecords::Table).to_owned())
			.await
	}
}

#[derive(DeriveIden)]
enum LibraryAccessRecords {
	Table,
	Id,
	Record,
	IsRoot,
}
