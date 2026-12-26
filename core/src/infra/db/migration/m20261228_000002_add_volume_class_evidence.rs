//! # Evidence for the class of a volume
//!
//! `volumes.disk_type` says what detection suggests. `class_evidence` keeps the confidence and the
//! signals behind it, so that an unplugged disk can still explain itself. `user_class` keeps the
//! choice of the user in a column that detection never writes. Both start as NULL: an existing
//! library has neither.

use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

const COLUMNS: [&str; 2] = ["class_evidence", "user_class"];

#[async_trait::async_trait]
impl MigrationTrait for Migration {
	async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
		for column in COLUMNS {
			manager
				.alter_table(
					Table::alter()
						.table(Alias::new("volumes"))
						.add_column(ColumnDef::new(Alias::new(column)).string().null())
						.to_owned(),
				)
				.await?;
		}
		Ok(())
	}

	async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
		for column in COLUMNS {
			manager
				.alter_table(
					Table::alter()
						.table(Alias::new("volumes"))
						.drop_column(Alias::new(column))
						.to_owned(),
				)
				.await?;
		}
		Ok(())
	}
}
