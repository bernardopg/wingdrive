//! External-content FTS tables need the previous tokens even after entries change.

use sea_orm_migration::{prelude::*, sea_orm::TransactionTrait};

#[derive(DeriveMigrationName)]
pub struct Migration;

const REPAIR: &str = "
DROP TRIGGER IF EXISTS entries_search_update;
DROP TRIGGER IF EXISTS entries_search_delete;
CREATE TRIGGER entries_search_update AFTER UPDATE OF name, extension, id ON entries
WHEN old.name IS NOT new.name OR old.extension IS NOT new.extension OR old.id IS NOT new.id
BEGIN
 INSERT INTO search_index(search_index,rowid,name,extension) VALUES ('delete',old.id,old.name,old.extension);
 INSERT INTO search_index(rowid,name,extension) VALUES(new.id,new.name,new.extension);
END;
CREATE TRIGGER entries_search_delete AFTER DELETE ON entries
BEGIN
 INSERT INTO search_index(search_index,rowid,name,extension) VALUES ('delete',old.id,old.name,old.extension);
END;
INSERT INTO search_index(search_index) VALUES('rebuild');";

#[async_trait::async_trait]
impl MigrationTrait for Migration {
	async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
		let tx = manager.get_connection().begin().await?;
		tx.execute_unprepared(REPAIR).await?;
		tx.commit().await
	}

	async fn down(&self, _: &SchemaManager) -> Result<(), DbErr> {
		// The repaired triggers remain compatible with older clients.
		Ok(())
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use sea_orm::{ConnectionTrait, Database};

	#[tokio::test]
	async fn rebuilds_old_terms_and_removes_tokens_on_rename_and_delete() -> Result<(), DbErr> {
		let db = Database::connect("sqlite::memory:").await?;
		db.execute_unprepared("CREATE TABLE entries(id INTEGER PRIMARY KEY,name TEXT, extension TEXT);
   CREATE VIRTUAL TABLE search_index USING fts5(name,extension,content='entries',content_rowid='id');
   INSERT INTO entries VALUES(1,'old','txt'),(2,'removed',NULL);
   INSERT INTO search_index(search_index) VALUES('rebuild');
   UPDATE entries SET name='before' WHERE id=1;").await?;
		Migration.up(&SchemaManager::new(&db)).await?;
		db.execute_unprepared(
			"INSERT INTO search_index(search_index,rank) VALUES('integrity-check',1);
   UPDATE entries SET name='after',extension='pdf' WHERE id=1;
   DELETE FROM entries WHERE id=2;
   INSERT INTO search_index(search_index,rank) VALUES('integrity-check',1);",
		)
		.await?;
		Ok(())
	}
}
