//! Files without an extension that an older library holds twice (INDEX-015).

use sea_orm::{ConnectionTrait, DbBackend, Statement};
use serde_json::json;
use tempfile::TempDir;
use uuid::Uuid;

use super::{assert_foreign_keys_clean, create_library, migrate_until, revert, Database};
use wing_core::infra::{db::entities::entry, sync::Syncable};

const NAME: &str = "m20261229_000004_unique_files_without_extension";
const THEN: &str = "2026-12-01T00:00:00+00:00";

/// A UUID as SQL text. Small numbers sort first.
fn id(number: u128) -> String {
	format!("x'{}'", Uuid::from_u128(number).simple())
}

async fn rows(db: &Database, sql: &str) -> Vec<String> {
	db.conn()
		.query_all_raw(Statement::from_string(DbBackend::Sqlite, sql))
		.await
		.unwrap()
		.iter()
		.map(|row| row.try_get_by_index(0).unwrap())
		.collect()
}

/// Entries by local id: UUID, name, extension and folder.
type File<'a> = (i32, u128, &'a str, Option<&'a str>, i32);

async fn insert_files(db: &Database, files: &[File<'_>]) {
	for (row, uuid, name, extension, folder) in files {
		let extension = extension.map_or("NULL".into(), |text| format!("'{text}'"));
		db.conn()
			.execute_unprepared(&format!(
				"INSERT INTO entries (id, uuid, name, kind, extension, size, aggregate_size,
				  child_count, file_count, created_at, modified_at, indexed_at, parent_id)
				 VALUES ({row}, {}, '{name}', 0, {extension}, 5, 0, 0, 0, '{THEN}', '{THEN}',
				  '{THEN}', {folder});
				 INSERT INTO entry_closure (ancestor_id, descendant_id, depth)
				 VALUES ({row}, {row}, 0), ({folder}, {row}, 1);",
				id(*uuid)
			))
			.await
			.unwrap();
	}
}

/// A library just before the migration, with the folders `docs` (1) and `other` (2).
async fn old_library(dir: &TempDir) -> Database {
	let db = Database::create(&dir.path().join("library.db"))
		.await
		.unwrap();
	migrate_until(&db, NAME).await;
	db.conn()
		.execute_unprepared(&format!(
			"INSERT INTO devices (id, uuid, name, slug, os, network_addresses, capabilities,
			  is_online, last_seen_at, sync_enabled, created_at, updated_at)
			 VALUES (1, {}, 'Studio', 'studio', 'Linux', '[]', '{{}}', 1, '{THEN}', 1, '{THEN}', '{THEN}');
			 INSERT INTO entries (id, uuid, name, kind, size, aggregate_size, child_count,
			  file_count, created_at, modified_at, indexed_at)
			 VALUES (1, {}, 'docs', 1, 0, 0, 0, 0, '{THEN}', '{THEN}', '{THEN}'),
			  (2, {}, 'other', 1, 0, 0, 0, 0, '{THEN}', '{THEN}', '{THEN}');
			 INSERT INTO entry_closure (ancestor_id, descendant_id, depth) VALUES (1, 1, 0), (2, 2, 0);
			 INSERT INTO directory_paths (entry_id, path) VALUES (1, '/docs'), (2, '/other');
			 INSERT INTO tag (id, uuid, canonical_name, created_at, updated_at)
			 VALUES (1, {}, 'work', '{THEN}', '{THEN}'), (2, {}, 'home', '{THEN}', '{THEN}');",
			id(0xd1),
			id(1),
			id(2),
			id(0xa1),
			id(0xa2),
		))
		.await
		.unwrap();
	db
}

/// Metadata of the file with `uuid`: notes, favorite and tags.
async fn insert_metadata(
	db: &Database,
	uuid: u128,
	notes: Option<&str>,
	favorite: bool,
	tags: &[i32],
) {
	let notes = notes.map_or("NULL".into(), |text| format!("'{text}'"));
	let own = 0x1000 + uuid;
	db.conn()
		.execute_unprepared(&format!(
			"INSERT INTO user_metadata (uuid, entry_uuid, notes, favorite, hidden, custom_data, created_at, updated_at)
			 VALUES ({}, {}, {notes}, {favorite}, 0, '{{}}', '{THEN}', '{THEN}')",
			id(own),
			id(uuid)
		))
		.await
		.unwrap();
	for tag in tags {
		db.conn()
			.execute_unprepared(&format!(
				"INSERT INTO user_metadata_tag (uuid, user_metadata_id, tag_id, confidence, source,
				  created_at, updated_at, device_uuid, version)
				 SELECT {}, id, {tag}, 1.0, 'user', '{THEN}', '{THEN}', {}, 1
				 FROM user_metadata WHERE uuid = {}",
				id(own * 16 + *tag as u128),
				id(0xd1),
				id(own)
			))
			.await
			.unwrap();
	}
}

const FILES: &str = "SELECT p.name || '/' || e.name || COALESCE('.' || e.extension, '') || ' ' ||
	ltrim(hex(e.uuid), '0') FROM entries e JOIN entries p ON p.id = e.parent_id ORDER BY 1";
const METADATA: &str =
	"SELECT ltrim(hex(m.entry_uuid), '0') || ' ' || COALESCE(m.notes, '-') || ' ' ||
	m.favorite || ' ' || COALESCE((SELECT group_concat(t.canonical_name, ',' ORDER BY t.canonical_name)
		FROM user_metadata_tag l JOIN tag t ON t.id = l.tag_id WHERE l.user_metadata_id = m.id), '-')
	FROM user_metadata m ORDER BY 1";

/// The rows of one library, in an order of its own. Paired devices number them differently.
async fn library_with_duplicates(dir: &TempDir, reverse: bool) -> Database {
	let db = old_library(dir).await;
	let mut files: Vec<(u128, &str, Option<&str>, i32)> = vec![
		// Tags win over the smallest UUID, also when the oldest row has none.
		(0x10, "Makefile", None, 1),
		(0x11, "Makefile", None, 1),
		(0x12, "Makefile", None, 1),
		// Without anything of the user the smallest UUID stays.
		(0x21, "LICENSE", None, 1),
		(0x20, "LICENSE", None, 1),
		// A favorite wins over nothing.
		(0x30, "README", None, 1),
		(0x31, "README", None, 1),
		// None of these is another one's copy.
		(0x40, "LICENSE", None, 2),
		(0x50, "notes", Some("txt"), 1),
		(0x51, "notes", None, 1),
		(0x52, "notes", Some(""), 1),
	];
	if reverse {
		files.reverse();
	}
	let files: Vec<File> = files
		.into_iter()
		.zip(3..)
		.map(|((uuid, name, extension, folder), row)| (row, uuid, name, extension, folder))
		.collect();
	insert_files(&db, &files).await;
	insert_metadata(&db, 0x11, Some("from the scan"), false, &[1]).await;
	insert_metadata(&db, 0x12, Some("from the watcher"), true, &[1, 2]).await;
	insert_metadata(&db, 0x31, None, true, &[]).await;
	insert_metadata(&db, 0x51, Some("mine"), false, &[2]).await;
	db
}

/// Acceptance: a library with duplicate rows upgrades without losing a tag. Two devices with the
/// same rows in another order keep the same ones.
#[tokio::test]
async fn duplicates_merge_into_the_entry_with_the_tags_on_every_device() {
	for reverse in [false, true] {
		let dir = TempDir::new().unwrap();
		let db = library_with_duplicates(&dir, reverse).await;
		drop(db);
		let db = Database::open(&dir.path().join("library.db"))
			.await
			.unwrap();
		db.migrate().await.unwrap();

		assert_eq!(
			rows(&db, FILES).await,
			[
				"docs/LICENSE 20",
				"docs/Makefile 11",
				"docs/README 31",
				"docs/notes 51",
				"docs/notes. 52",
				"docs/notes.txt 50",
				"other/LICENSE 40",
			],
			"reverse: {reverse}"
		);
		assert_eq!(
			rows(&db, METADATA).await,
			[
				"11 from the scan\n\nfrom the watcher 1 home,work",
				"31 - 1 -",
				"51 mine 0 home",
			],
			"reverse: {reverse}"
		);
		// The rows that stayed are sent again, and only those.
		assert_eq!(
			rows(
				&db,
				&format!("SELECT name FROM entries WHERE indexed_at <> '{THEN}' ORDER BY 1")
			)
			.await,
			["LICENSE", "Makefile", "README"]
		);
		let closure = rows(
			&db,
			"SELECT COUNT(*) || '' FROM entry_closure WHERE depth = 1",
		)
		.await;
		assert_eq!(closure, ["7"]);
		assert_foreign_keys_clean(db.conn()).await;
	}
}

/// What else points at a removed row moves to the one that stays.
#[tokio::test]
async fn collections_pins_links_and_content_follow_the_file() {
	let dir = TempDir::new().unwrap();
	let db = old_library(&dir).await;
	insert_files(
		&db,
		&[
			(3, 0x10, "Makefile", None, 1),
			(4, 0x11, "Makefile", None, 1),
			(5, 0x12, "Makefile", None, 1),
		],
	)
	.await;
	insert_metadata(&db, 0x12, None, false, &[1]).await;
	let gone = Uuid::from_u128(0x10);
	db.conn()
		.execute_unprepared(&format!(
			"INSERT INTO content_identities (id, uuid, content_hash, kind_id, total_size, first_seen_at, last_verified_at)
			 VALUES (1, {}, 'hash', 6, 5, '{THEN}', '{THEN}');
			 UPDATE entries SET content_id = 1 WHERE id = 4;
			 INSERT INTO collection (id, uuid, name, created_at, updated_at)
			 VALUES (1, {}, 'one', '{THEN}', '{THEN}'), (2, {}, 'two', '{THEN}', '{THEN}');
			 INSERT INTO collection_entry (collection_id, entry_id, uuid, version, added_at, updated_at)
			 VALUES (1, 3, {}, 1, '{THEN}', '{THEN}'), (1, 5, {}, 1, '{THEN}', '{THEN}'),
			  (2, 4, {}, 1, '{THEN}', '{THEN}');
			 INSERT INTO wings (id, uuid, name, icon, color, \"order\", created_at, updated_at)
			 VALUES (1, {}, 'Wing', 'x', 'x', 0, '{THEN}', '{THEN}');
			 INSERT INTO wing_items (uuid, wing_id, entry_uuid, item_type, \"order\", created_at)
			 VALUES ({}, 1, {}, '{{}}', 0, '{THEN}');
			 INSERT INTO public_shares (uuid, token_hash, owner_device, target, password_required,
			  created_at, updated_at, announced)
			 VALUES ({}, 'hash', {}, '{{\"entry\":\"{gone}\"}}', 0, '{THEN}', '{THEN}', 1);",
			id(0xc1),
			id(0xb1),
			id(0xb2),
			id(0xe1),
			id(0xe2),
			id(0xe3),
			id(0xf1),
			id(0xf2),
			id(0x10),
			id(0xf3),
			id(0xd1),
		))
		.await
		.unwrap();

	db.migrate().await.unwrap();
	assert_eq!(rows(&db, FILES).await, ["docs/Makefile 12"]);
	assert_eq!(
		rows(&db, "SELECT c.name || e.id FROM collection_entry l JOIN collection c ON c.id = l.collection_id
			JOIN entries e ON e.id = l.entry_id ORDER BY 1").await,
		["one5", "two5"]
	);
	assert_eq!(
		rows(&db, "SELECT ltrim(hex(entry_uuid), '0') FROM wing_items").await,
		["12"]
	);
	assert_eq!(
		rows(&db, "SELECT target FROM public_shares").await,
		[json!({"entry": Uuid::from_u128(0x12)}).to_string()]
	);
	assert_eq!(
		rows(&db, "SELECT content_id || '' FROM entries WHERE id = 5").await,
		["1"]
	);
	assert_foreign_keys_clean(db.conn()).await;
}

/// The scan and the watcher can meet at a file. The second insert fails, as it does for a file
/// with an extension, and the index can be taken back.
#[tokio::test]
async fn a_file_without_an_extension_has_one_row_from_now_on() {
	let dir = TempDir::new().unwrap();
	let db = create_library(&dir).await;
	let insert = |uuid: u128, name: &str, extension: &str| {
		format!(
			"INSERT INTO entries (uuid, name, kind, extension, size, aggregate_size, child_count,
			  file_count, created_at, modified_at, parent_id)
			 VALUES ({}, '{name}', 0, {extension}, 0, 0, 0, 0, '{THEN}', '{THEN}', 1)",
			id(uuid)
		)
	};
	db.conn()
		.execute_unprepared(&format!(
			"INSERT INTO entries (id, uuid, name, kind, size, aggregate_size, child_count,
			  file_count, created_at, modified_at)
			 VALUES (1, {}, 'docs', 1, 0, 0, 0, 0, '{THEN}', '{THEN}')",
			id(1)
		))
		.await
		.unwrap();
	for (number, extension) in [(0x10, "NULL"), (0x20, "''"), (0x30, "'txt'")] {
		db.conn()
			.execute_unprepared(&insert(number, "file", extension))
			.await
			.unwrap();
		let again = db
			.conn()
			.execute_unprepared(&insert(number + 1, "file", extension))
			.await;
		let error = again.expect_err(extension).to_string();
		assert!(error.contains("UNIQUE"), "{error}");
	}

	revert(&db, NAME).await;
	db.conn()
		.execute_unprepared(&insert(0x11, "file", "NULL"))
		.await
		.unwrap();
}

/// The owner sends a file whose name another row still has: an old version of the owner holds the
/// file twice, or it deleted the file and created it again. That used to stop the whole catch-up
/// with a UNIQUE error, each time.
#[tokio::test]
async fn a_peer_takes_a_second_state_of_a_name_for_the_same_file() {
	let dir = TempDir::new().unwrap();
	let db = create_library(&dir).await;
	let conn = db.conn();
	conn.execute_unprepared(&format!(
		"INSERT INTO entries (id, uuid, name, kind, size, aggregate_size, child_count,
		  file_count, created_at, modified_at)
		 VALUES (1, {}, 'docs', 1, 0, 0, 0, 0, '{THEN}', '{THEN}');
		 INSERT INTO entry_closure (ancestor_id, descendant_id, depth) VALUES (1, 1, 0);",
		id(1)
	))
	.await
	.unwrap();
	insert_files(
		&db,
		&[
			(2, 0x10, "Makefile", None, 1),
			(3, 0x20, "notes", Some("txt"), 1),
			(4, 0x30, "moved", None, 1),
		],
	)
	.await;
	let state = |uuid: u128, name: &str, extension: Option<&str>| {
		json!({
			"uuid": Uuid::from_u128(uuid), "name": name, "kind": 0, "extension": extension,
			"metadata_uuid": null, "content_uuid": null, "volume_uuid": null,
			"parent_uuid": Uuid::from_u128(1), "size": 9, "aggregate_size": 0, "child_count": 0,
			"file_count": 0, "created_at": THEN, "modified_at": THEN, "accessed_at": null,
			"permissions": null, "inode": 7
		})
	};
	for (uuid, name, extension) in [
		(0x11, "Makefile", None),
		(0x21, "notes", Some("txt")),
		// A known file that took the name of another one.
		(0x30, "Makefile", None),
	] {
		entry::Model::apply_state_change(state(uuid, name, extension), conn)
			.await
			.unwrap();
	}
	assert_eq!(
		rows(&db, FILES).await,
		["docs/Makefile 30", "docs/notes.txt 21"]
	);
	assert_eq!(
		rows(
			&db,
			"SELECT COUNT(*) || '' FROM entry_closure WHERE depth = 1"
		)
		.await,
		["2"]
	);

	// The deletion of the old row arrives afterwards and changes nothing.
	for uuid in [0x10, 0x20] {
		entry::Model::apply_deletion(Uuid::from_u128(uuid), conn)
			.await
			.unwrap();
	}
	assert_eq!(rows(&db, FILES).await.len(), 2);
	assert_foreign_keys_clean(conn).await;
}
