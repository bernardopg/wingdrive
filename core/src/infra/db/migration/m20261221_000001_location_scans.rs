//! # Local indexer history
//! A job attempt belongs to one location and is never replicated.

use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
	async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
		manager
			.get_connection()
			.execute_unprepared(
				"CREATE TABLE location_scans (
					id INTEGER PRIMARY KEY AUTOINCREMENT,
					location_id INTEGER NOT NULL REFERENCES locations(id) ON DELETE CASCADE,
					job TEXT NOT NULL,
					started INTEGER NOT NULL DEFAULT (unixepoch()),
					finished INTEGER,
					status TEXT NOT NULL DEFAULT 'running',
					files INTEGER
				);
				CREATE INDEX location_scan_history ON location_scans(location_id, id DESC);",
			)
			.await?;
		Ok(())
	}

	async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
		manager
			.get_connection()
			.execute_unprepared("DROP TABLE location_scans")
			.await?;
		Ok(())
	}
}
