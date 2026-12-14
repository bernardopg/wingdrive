//! # Search vectors
//! Vectors share the library's encryption key and transaction boundary. Index
//! changes invalidate derived data even when they come from offline recovery.

use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
	async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
		manager.get_connection().execute_unprepared("
CREATE TABLE search_vectors (
 location_id INTEGER NOT NULL REFERENCES locations(id) ON DELETE CASCADE,
 entry_id INTEGER NOT NULL REFERENCES entries(id) ON DELETE CASCADE,
 model TEXT NOT NULL,
 embedding BLOB NOT NULL,
 PRIMARY KEY(location_id, entry_id)
) WITHOUT ROWID;
CREATE INDEX search_vectors_entry ON search_vectors(entry_id);
CREATE TRIGGER invalidate_entry_vector AFTER UPDATE OF name,extension,kind,parent_id,size,modified_at,content_id,inode ON entries
WHEN old.name IS NOT new.name OR old.extension IS NOT new.extension OR old.kind IS NOT new.kind
 OR old.parent_id IS NOT new.parent_id OR old.size IS NOT new.size OR old.modified_at IS NOT new.modified_at
 OR old.content_id IS NOT new.content_id OR old.inode IS NOT new.inode
BEGIN DELETE FROM search_vectors WHERE entry_id=old.id; END;
CREATE TRIGGER invalidate_location_vectors AFTER UPDATE OF index_mode,entry_id,device_id ON locations
WHEN old.index_mode IS NOT new.index_mode OR old.entry_id IS NOT new.entry_id OR old.device_id IS NOT new.device_id
BEGIN DELETE FROM search_vectors WHERE location_id=old.id; END;
CREATE TRIGGER invalidate_text_vectors AFTER UPDATE OF text_content ON content_identities
WHEN old.text_content IS NOT new.text_content
BEGIN DELETE FROM search_vectors WHERE entry_id IN (SELECT id FROM entries WHERE content_id=old.id); END;
").await?;
		Ok(())
	}

	async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
		manager
			.get_connection()
			.execute_unprepared(
				"
DROP TRIGGER invalidate_text_vectors;
DROP TRIGGER invalidate_location_vectors;
DROP TRIGGER invalidate_entry_vector;
DROP TABLE search_vectors;",
			)
			.await?;
		Ok(())
	}
}
