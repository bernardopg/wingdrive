//! # Storage classes
//!
//! `volumes.disk_type` keeps the medium that detection reported, so an unplugged disk still says
//! what it is. `locations.logical_class` keeps what the user wants from a folder. Both start as
//! NULL: an existing library has no evidence for either, and no identity column is touched.

use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

const COLUMNS: [(&str, &str); 2] = [("volumes", "disk_type"), ("locations", "logical_class")];

#[async_trait::async_trait]
impl MigrationTrait for Migration {
	async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
		for (table, column) in COLUMNS {
			manager
				.alter_table(
					Table::alter()
						.table(Alias::new(table))
						.add_column(ColumnDef::new(Alias::new(column)).string().null())
						.to_owned(),
				)
				.await?;
		}
		Ok(())
	}

	async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
		for (table, column) in COLUMNS {
			manager
				.alter_table(
					Table::alter()
						.table(Alias::new(table))
						.drop_column(Alias::new(column))
						.to_owned(),
				)
				.await?;
		}
		Ok(())
	}
}
