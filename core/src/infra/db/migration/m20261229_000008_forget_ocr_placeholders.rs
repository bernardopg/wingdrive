//! Up to 3.20, a request for the text of a picture stored a placeholder with the name of the
//! file. Search read it like real text. The trigger `invalidate_text_vectors` takes the pictures
//! out of the vector index, and the next scan of it reads them again without the placeholder.

use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

/// The whole sentence, so that a text that only mentions it stays.
const FORGET: &str = "
UPDATE content_identities SET text_content = NULL
WHERE substr(text_content, 1, 19) = '[OCR placeholder - ' AND substr(text_content, -1) = ']'";

#[async_trait::async_trait]
impl MigrationTrait for Migration {
	async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
		let db = manager.get_connection();
		db.execute_unprepared(FORGET).await?;
		Ok(())
	}

	async fn down(&self, _: &SchemaManager) -> Result<(), DbErr> {
		// There is nothing worth bringing back.
		Ok(())
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::infra::db::migration::Migrator;
	use sea_orm::{ConnectionTrait, Database, DbBackend, Statement};

	#[tokio::test]
	async fn only_the_placeholder_leaves_the_library_and_its_search() -> Result<(), DbErr> {
		let db = Database::connect("sqlite::memory:").await?;
		Migrator::up(&db, None).await?;
		let texts = [
			"[OCR placeholder - tesseract integration needed for beach.png]",
			"[OCR placeholder - tesseract integration needed for a [1].png]",
			"Notes: [OCR placeholder - tesseract integration needed for x]",
			"[OCR placeholder - was the first line of this page",
			"[ocr placeholder - in small letters]",
			"A receipt",
		];
		// Only the columns that this is about: the rows they point to are not there.
		db.execute_unprepared("PRAGMA foreign_keys = OFF").await?;
		for (id, text) in texts.iter().enumerate() {
			let id = id as i32 + 1;
			let insert = |sql: &str, values: Vec<sea_orm::Value>| {
				Statement::from_sql_and_values(DbBackend::Sqlite, sql, values)
			};
			db.execute_raw(insert(
				"INSERT INTO content_identities
				 (id, uuid, content_hash, kind_id, total_size, entry_count, first_seen_at, last_verified_at, text_content)
				 VALUES (?1, randomblob(16), 'hash' || ?1, 1, 1, 1, '2026-01-01', '2026-01-01', ?2)",
				vec![id.into(), (*text).into()],
			))
			.await?;
			db.execute_raw(insert(
				"INSERT INTO entries
				 (id, uuid, name, kind, size, aggregate_size, child_count, file_count, created_at, modified_at, content_id)
				 VALUES (?1, randomblob(16), 'file' || ?1, 0, 1, 1, 0, 0, '2026-01-01', '2026-01-01', ?1)",
				vec![id.into()],
			))
			.await?;
			db.execute_raw(insert(
				"INSERT INTO search_vectors VALUES (1, ?1, 'model', x'00')",
				vec![id.into()],
			))
			.await?;
		}

		Migration.up(&SchemaManager::new(&db)).await?;
		let kept = |sql: &'static str| {
			let db = &db;
			async move {
				let rows = db
					.query_all_raw(Statement::from_string(DbBackend::Sqlite, sql))
					.await?;
				rows.iter()
					.map(|row| row.try_get_by_index::<i32>(0))
					.collect::<Result<Vec<_>, _>>()
			}
		};
		let texts = "SELECT id FROM content_identities WHERE text_content IS NOT NULL ORDER BY id";
		assert_eq!(kept(texts).await?, [3, 4, 5, 6]);
		let vectors = "SELECT entry_id FROM search_vectors ORDER BY entry_id";
		assert_eq!(kept(vectors).await?, [3, 4, 5, 6]);
		Ok(())
	}
}
