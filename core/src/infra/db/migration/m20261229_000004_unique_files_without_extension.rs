//! Make files without an extension unique per folder.
//!
//! `idx_entries_unique_file` covers the extension, and SQLite treats two NULLs as different, so
//! the scan and the watcher could both insert `Makefile`, and each scan of a cloud folder added
//! it once more. This migration merges such rows and adds an index that needs no extension. A
//! file named `file.` has an empty extension, not NULL, and stays apart from `file`.
//!
//! The row with tags stays, then one with other data of the user, then the one with the smallest
//! UUID. Paired devices hold the same rows and choose the same one, whatever their local ids.
//! What the user added to the others moves to it: tags and collections are joined, a favorite
//! stays one, and different notes follow each other.
//!
//! No tombstone is written. A peer whose copy of the tags differs could keep the other row, and
//! a tombstone would then hide the file there for good. The rows that stay count as changed
//! instead, so the owner sends them, and a peer takes a file with the same name for the same one
//! (see `entry::Model::apply_state_change`).
//!
//! Totals of folders that counted a file twice are corrected by the next scan.

use sea_orm_migration::{
	prelude::*,
	sea_orm::{ConnectionTrait, DbBackend, Statement, TransactionTrait},
};
use uuid::Uuid;

use crate::timestamp::Timestamp;

#[derive(DeriveMigrationName)]
pub struct Migration;

/// `merged_files` maps every row that goes to the one that stays, and `merged_metadata` every
/// metadata row of both to the one that stays.
const FIND: &str = "
	CREATE TEMP TABLE same_files AS
	SELECT e.id, e.uuid, e.parent_id, e.name,
		e.uuid IN (
			SELECT m.entry_uuid FROM user_metadata m
			JOIN user_metadata_tag t ON t.user_metadata_id = m.id WHERE m.entry_uuid IS NOT NULL
		) AS tagged,
		e.uuid IN (
			SELECT entry_uuid FROM user_metadata WHERE entry_uuid IS NOT NULL
				AND (favorite OR hidden OR COALESCE(notes, '') <> '')
			UNION SELECT entry_uuid FROM wing_items WHERE entry_uuid IS NOT NULL
		) OR e.id IN (SELECT entry_id FROM collection_entry) AS used
	FROM entries e
	WHERE e.kind = 0 AND e.extension IS NULL AND (e.parent_id, e.name) IN (
		SELECT parent_id, name FROM entries
		WHERE kind = 0 AND extension IS NULL AND parent_id IS NOT NULL
		GROUP BY parent_id, name HAVING COUNT(*) > 1
	);

	CREATE TEMP TABLE merged_files (
		dup_id INTEGER PRIMARY KEY, dup_uuid BLOB, keep_id INTEGER NOT NULL, keep_uuid BLOB
	);
	INSERT INTO merged_files
	SELECT id, uuid, first_value(id) OVER best, first_value(uuid) OVER best FROM same_files
	WINDOW best AS (
		PARTITION BY parent_id, name
		ORDER BY COALESCE(tagged, 0) DESC, COALESCE(used, 0) DESC, uuid IS NULL, uuid, id
	);
	DELETE FROM merged_files WHERE dup_id = keep_id;
	CREATE INDEX temp.merged_files_keep ON merged_files(keep_id);

	CREATE TEMP TABLE merged_metadata (
		id INTEGER PRIMARY KEY, target_id INTEGER NOT NULL, position INTEGER NOT NULL,
		entry_uuid BLOB NOT NULL
	);
	INSERT INTO merged_metadata
	SELECT m.id, first_value(m.id) OVER own_first, row_number() OVER own_first, f.keep_uuid
	FROM (
		SELECT dup_uuid AS uuid, keep_uuid FROM merged_files WHERE dup_uuid IS NOT NULL
		UNION SELECT keep_uuid, keep_uuid FROM merged_files WHERE keep_uuid IS NOT NULL
	) f
	JOIN user_metadata m ON m.entry_uuid = f.uuid
	WINDOW own_first AS (PARTITION BY f.keep_uuid ORDER BY f.uuid <> f.keep_uuid, m.uuid);
	CREATE INDEX temp.merged_metadata_target ON merged_metadata(target_id);
";

const MERGE: &str = "
	DELETE FROM user_metadata_tag WHERE id IN (
		SELECT id FROM (
			SELECT t.id, row_number() OVER (
				PARTITION BY m.target_id, t.tag_id ORDER BY m.position, t.uuid
			) AS copy
			FROM merged_metadata m JOIN user_metadata_tag t ON t.user_metadata_id = m.id
		) WHERE copy > 1
	);
	UPDATE user_metadata_tag SET user_metadata_id = m.target_id, updated_at = ?1
	FROM merged_metadata m
	WHERE m.id = user_metadata_tag.user_metadata_id AND m.id <> m.target_id;

	UPDATE user_metadata SET
		entry_uuid = all_of.entry_uuid, favorite = all_of.favorite, hidden = all_of.hidden,
		notes = COALESCE(all_of.notes, user_metadata.notes),
		custom_data = COALESCE(all_of.custom_data, user_metadata.custom_data),
		updated_at = ?1
	FROM (
		SELECT m.target_id, MIN(m.entry_uuid) AS entry_uuid,
			MAX(COALESCE(d.favorite, 0)) AS favorite, MAX(COALESCE(d.hidden, 0)) AS hidden,
			(
				SELECT group_concat(notes, char(10, 10) ORDER BY position) FROM (
					SELECT n.notes, MIN(o.position) AS position
					FROM merged_metadata o JOIN user_metadata n ON n.id = o.id
					WHERE o.target_id = m.target_id AND n.notes <> '' GROUP BY n.notes
				)
			) AS notes,
			(
				SELECT n.custom_data FROM merged_metadata o JOIN user_metadata n ON n.id = o.id
				WHERE o.target_id = m.target_id AND n.custom_data NOT IN ('{}', 'null', '')
				ORDER BY o.position LIMIT 1
			) AS custom_data
		FROM merged_metadata m JOIN user_metadata d ON d.id = m.id GROUP BY m.target_id
	) all_of
	WHERE user_metadata.id = all_of.target_id;
	UPDATE entries SET metadata_id = m.target_id
	FROM merged_metadata m WHERE m.id = entries.metadata_id AND m.id <> m.target_id;
	DELETE FROM user_metadata
	WHERE id IN (SELECT id FROM merged_metadata WHERE id <> target_id);

	UPDATE OR IGNORE collection_entry SET entry_id = f.keep_id, updated_at = ?1
	FROM merged_files f WHERE f.dup_id = collection_entry.entry_id;
	UPDATE sidecar SET source_entry_id = f.keep_id
	FROM merged_files f WHERE f.dup_id = sidecar.source_entry_id;
	UPDATE wing_items SET entry_uuid = f.keep_uuid
	FROM merged_files f WHERE f.dup_uuid = wing_items.entry_uuid;

	UPDATE entries SET
		indexed_at = ?1,
		metadata_id = COALESCE(entries.metadata_id, other.metadata_id),
		content_id = COALESCE(entries.content_id, (
			SELECT d.content_id FROM merged_files f JOIN entries d ON d.id = f.dup_id
			WHERE f.keep_id = entries.id AND d.content_id IS NOT NULL
				AND d.size = entries.size AND d.modified_at = entries.modified_at
			ORDER BY d.content_id LIMIT 1
		))
	FROM (
		SELECT f.keep_id, MIN(d.metadata_id) AS metadata_id
		FROM merged_files f JOIN entries d ON d.id = f.dup_id GROUP BY f.keep_id
	) other
	WHERE entries.id = other.keep_id;
";

const REMOVE: &str = "
	DELETE FROM entry_closure WHERE descendant_id IN (SELECT dup_id FROM merged_files);
	DELETE FROM entries WHERE id IN (SELECT dup_id FROM merged_files);
	DROP TABLE merged_metadata;
	DROP TABLE merged_files;
	DROP TABLE same_files;

	CREATE UNIQUE INDEX idx_entries_unique_file_without_extension
	ON entries(parent_id, name)
	WHERE kind = 0 AND parent_id IS NOT NULL AND extension IS NULL;
";

#[async_trait::async_trait]
impl MigrationTrait for Migration {
	async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
		// The temporary tables exist on one connection only, and a transaction holds one.
		let db = manager.get_connection().begin().await?;
		db.execute_unprepared(FIND).await?;

		// A public link names its file inside JSON, where each kind of target has its own form.
		let removed = db
			.query_all_raw(Statement::from_string(
				DbBackend::Sqlite,
				"SELECT dup_uuid, keep_uuid FROM merged_files
				 WHERE dup_uuid IS NOT NULL AND keep_uuid IS NOT NULL
				   AND EXISTS (SELECT 1 FROM public_shares)",
			))
			.await?;
		for row in removed {
			let (from, to): (Uuid, Uuid) = (row.try_get_by_index(0)?, row.try_get_by_index(1)?);
			db.execute_raw(Statement::from_sql_and_values(
				DbBackend::Sqlite,
				"UPDATE public_shares SET target = replace(target, ?1, ?2)
				 WHERE instr(target, ?1) > 0",
				[from.to_string().into(), to.to_string().into()],
			))
			.await?;
		}

		let now = Timestamp::now();
		for statement in MERGE.split_inclusive(';') {
			if statement.trim().is_empty() {
				continue;
			}
			let values = statement.contains("?1").then(|| Value::from(now));
			db.execute_raw(Statement::from_sql_and_values(
				DbBackend::Sqlite,
				statement,
				values,
			))
			.await?;
		}
		db.execute_unprepared(REMOVE).await?;
		db.commit().await
	}

	async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
		manager
			.get_connection()
			.execute_unprepared("DROP INDEX IF EXISTS idx_entries_unique_file_without_extension")
			.await?;
		Ok(())
	}
}
