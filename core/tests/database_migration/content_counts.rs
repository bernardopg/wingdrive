//! The number of files per content identity, which the database keeps (INDEX-017).

use sea_orm::ConnectionTrait;
use tempfile::TempDir;

use super::{
	assert_foreign_keys_clean,
	duplicate_files::{id, rows, THEN},
	migrate_until, revert, Database,
};

const NAME: &str = "m20261229_000006_count_content_entries";
const COUNTS: &str = "SELECT content_hash || ' ' || entry_count FROM content_identities ORDER BY 1";
const FILES: &str = "SELECT e.name || ' ' || COALESCE(c.content_hash, '-')
	FROM entries e LEFT JOIN content_identities c ON c.id = e.content_id ORDER BY 1";

/// An older version only added to the number, and let a changed file keep its old content.
#[tokio::test]
async fn the_database_counts_the_files_of_a_content() {
	let dir = TempDir::new().unwrap();
	let db = Database::create(&dir.path().join("library.db"))
		.await
		.unwrap();
	migrate_until(&db, NAME).await;
	let run = async |sql: &str| {
		db.conn().execute_unprepared(sql).await.unwrap();
	};
	for (row, hash, size, count) in [
		(1, "letter", 5, 9),
		(2, "photo", 7, 0),
		(3, "cloud", 0, 1),
		(4, "unused", 3, 2),
	] {
		run(&format!(
			"INSERT INTO content_identities (id, uuid, content_hash, kind_id, total_size,
			  entry_count, first_seen_at, last_verified_at)
			 VALUES ({row}, {}, '{hash}', 1, {size}, {count}, '{THEN}', '{THEN}')",
			id(0xc0 + row as u128)
		))
		.await;
	}
	let file = |row: i32, name: &str, size: i32, content: &str| {
		format!(
			"INSERT INTO entries (id, uuid, name, kind, size, aggregate_size, child_count,
			  file_count, created_at, modified_at, content_id)
			 VALUES ({row}, {}, '{name}', 0, {size}, 0, 0, 0, '{THEN}', '{THEN}', {content})",
			id(row as u128)
		)
	};
	for (row, name, size, content) in [
		(1, "a", 5, "1"),
		(2, "b", 5, "1"),
		// It grew, and kept the identity of its old bytes.
		(3, "grown", 6, "1"),
		(4, "c", 7, "2"),
		(5, "in the cloud", 100, "3"),
		(6, "unhashed", 1, "NULL"),
	] {
		run(&file(row, name, size, content)).await;
	}

	db.migrate().await.unwrap();
	let files = [
		"a letter",
		"b letter",
		"c photo",
		"grown -",
		"in the cloud cloud",
		"unhashed -",
	];
	assert_eq!(rows(&db, FILES).await, files);
	assert_eq!(
		rows(&db, COUNTS).await,
		["cloud 1", "letter 2", "photo 1", "unused 0"]
	);

	for (change, letter, photo) in [
		(file(7, "d", 5, "1"), 3, 1),
		(file(8, "e", 5, "NULL"), 3, 1),
		(
			"UPDATE entries SET content_id = 2 WHERE id = 8".into(),
			3,
			2,
		),
		(
			"UPDATE entries SET content_id = 2 WHERE id = 1".into(),
			2,
			3,
		),
		// Nothing changed, and another column did.
		(
			"UPDATE entries SET content_id = 2, size = 8 WHERE id = 1".into(),
			2,
			3,
		),
		(
			"UPDATE entries SET content_id = NULL WHERE id IN (1, 7)".into(),
			1,
			2,
		),
		("DELETE FROM entries WHERE id IN (2, 4, 6)".into(), 0, 1),
	] {
		run(&change).await;
		assert_eq!(
			rows(&db, COUNTS).await[1..3],
			[format!("letter {letter}"), format!("photo {photo}")],
			"{change}"
		);
	}
	assert_foreign_keys_clean(db.conn()).await;

	// The migration can be taken back and applied again.
	revert(&db, NAME).await;
	run(&file(9, "f", 5, "1")).await;
	assert_eq!(rows(&db, COUNTS).await[1], "letter 0");
	db.migrate().await.unwrap();
	assert_eq!(rows(&db, COUNTS).await[1], "letter 1");
}
