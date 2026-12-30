//! # Files per content identity
//!
//! `content_identities.entry_count` says how many files of the library have a content. Only a new
//! link counted, so an edited or deleted file stayed in the number, and a file of a peer was never
//! in it. The database counts now, whoever changes the link: a scan, the watcher, the offline
//! recovery or the sync.
//!
//! Before that, a file that changed could keep the identity of its old bytes. Another size proves
//! it, and such a link goes. The next scan that hashes gives the file its own identity.

use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
	async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
		// A cloud file was stored with a content of size 0, which proves nothing.
		manager
			.get_connection()
			.execute_unprepared(
				"
UPDATE entries SET content_id=NULL WHERE kind=0 AND EXISTS
 (SELECT 1 FROM content_identities c
  WHERE c.id=entries.content_id AND c.total_size>0 AND c.total_size<>entries.size);
UPDATE content_identities SET entry_count=0;
UPDATE content_identities SET entry_count=files.number FROM
 (SELECT content_id, COUNT(*) AS number FROM entries WHERE content_id IS NOT NULL GROUP BY content_id)
 AS files WHERE files.content_id=content_identities.id;
CREATE TRIGGER count_content_of_new_entry AFTER INSERT ON entries
WHEN new.content_id IS NOT NULL
BEGIN UPDATE content_identities SET entry_count=entry_count+1 WHERE id=new.content_id; END;
CREATE TRIGGER count_content_of_entry AFTER UPDATE OF content_id ON entries
WHEN old.content_id IS NOT new.content_id
BEGIN
 UPDATE content_identities SET entry_count=entry_count-1 WHERE id=old.content_id;
 UPDATE content_identities SET entry_count=entry_count+1 WHERE id=new.content_id;
END;
CREATE TRIGGER count_content_of_deleted_entry AFTER DELETE ON entries
WHEN old.content_id IS NOT NULL
BEGIN UPDATE content_identities SET entry_count=entry_count-1 WHERE id=old.content_id; END;",
			)
			.await?;
		Ok(())
	}

	async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
		manager
			.get_connection()
			.execute_unprepared(
				"
DROP TRIGGER count_content_of_deleted_entry;
DROP TRIGGER count_content_of_entry;
DROP TRIGGER count_content_of_new_entry;",
			)
			.await?;
		Ok(())
	}
}
