//! # Sidecar recipes
//!
//! `sidecar_availability.recipe` keeps how this device made its copy of a sidecar. It starts as
//! NULL, which counts as version 1 of every recipe, so an upgrade makes no file again.

use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[derive(Iden)]
enum SidecarAvailability {
	Table,
	Recipe,
}

#[async_trait::async_trait]
impl MigrationTrait for Migration {
	async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
		manager
			.alter_table(
				Table::alter()
					.table(SidecarAvailability::Table)
					.add_column(ColumnDef::new(SidecarAvailability::Recipe).string().null())
					.to_owned(),
			)
			.await
	}

	async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
		manager
			.alter_table(
				Table::alter()
					.table(SidecarAvailability::Table)
					.drop_column(SidecarAvailability::Recipe)
					.to_owned(),
			)
			.await
	}
}
