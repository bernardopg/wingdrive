//! # Entries by inode
//!
//! The watcher looks for the inode of every new file, to see whether the file was moved, and the
//! scan of a new folder does so for all that is in it. Both read the whole table.

use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
	async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
		manager
			.get_connection()
			.execute_unprepared(
				"CREATE INDEX IF NOT EXISTS idx_entries_inode ON entries(inode) \
				 WHERE inode IS NOT NULL",
			)
			.await?;
		Ok(())
	}

	async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
		manager
			.get_connection()
			.execute_unprepared("DROP INDEX IF EXISTS idx_entries_inode")
			.await?;
		Ok(())
	}
}
