//! States of files that take each other's names, as a peer receives them (INDEX-015).
//!
//! The library allows one file per name in a folder. The owner renames in one step, but its
//! states arrive one by one and in any order, so a name can be taken here by a file whose own
//! state has not arrived yet.

use sea_orm::ConnectionTrait;
use serde_json::json;
use tempfile::TempDir;
use uuid::Uuid;

use super::{
	assert_foreign_keys_clean, create_library,
	duplicate_files::{id, rows, THEN},
	Database,
};
use wing_core::infra::{db::entities::entry, sync::Syncable};

const DOCS: u128 = 1;
const OTHER: u128 = 2;
/// The files of the user: each is in a collection, has a tag and a thumbnail of its own. The
/// second one has the smaller UUID.
const FIRST: u128 = 0x20;
const SECOND: u128 = 0x10;

/// Every file with its folder, what the user gave it, and how many folders the closure puts
/// above it.
const FILES: &str = "SELECT COALESCE(p.name, '(no folder)') || '/' || e.name ||
	COALESCE('.' || e.extension, '') || ' ' || ltrim(hex(e.uuid), '0') ||
	COALESCE((SELECT ' ' || group_concat(c.name, ' ' ORDER BY c.name) FROM collection_entry l
		JOIN collection c ON c.id = l.collection_id WHERE l.entry_id = e.id), '') ||
	COALESCE((SELECT ' ' || t.canonical_name FROM user_metadata m
		JOIN user_metadata_tag l ON l.user_metadata_id = m.id JOIN tag t ON t.id = l.tag_id
		WHERE m.entry_uuid = e.uuid), '') ||
	COALESCE((SELECT ' ' || group_concat(s.variant, ' ' ORDER BY s.variant) FROM sidecar s
		WHERE s.source_entry_id = e.id), '') || ' ' ||
	(SELECT COUNT(*) FROM entry_closure c WHERE c.descendant_id = e.id AND c.depth > 0)
	FROM entries e LEFT JOIN entries p ON p.id = e.parent_id WHERE e.kind = 0 ORDER BY 1";

/// A peer with the folders `docs` and `other`, and the given files of the user in `docs`.
async fn peer(dir: &TempDir, files: &[(u128, &str, Option<&str>)]) -> Database {
	let db = create_library(dir).await;
	let conn = db.conn();
	conn.execute_unprepared(&format!(
		"INSERT INTO devices (id, uuid, name, slug, os, network_addresses, capabilities,
		  is_online, last_seen_at, sync_enabled, created_at, updated_at)
		 VALUES (1, {}, 'Studio', 'studio', 'Linux', '[]', '{{}}', 1, '{THEN}', 1, '{THEN}', '{THEN}');
		 INSERT INTO entries (id, uuid, name, kind, size, aggregate_size, child_count,
		  file_count, created_at, modified_at)
		 VALUES (1, {}, 'docs', 1, 0, 0, 0, 0, '{THEN}', '{THEN}'),
		  (2, {}, 'other', 1, 0, 0, 0, 0, '{THEN}', '{THEN}');
		 INSERT INTO entry_closure (ancestor_id, descendant_id, depth) VALUES (1, 1, 0), (2, 2, 0);",
		id(0xd1),
		id(DOCS),
		id(OTHER)
	))
	.await
	.unwrap();
	for (uuid, name, extension) in files {
		entry::Model::apply_state_change(state(*uuid, DOCS, name, *extension), conn)
			.await
			.unwrap();
		let label = match *uuid {
			FIRST => "first",
			_ => "second",
		};
		conn.execute_unprepared(&format!(
			"INSERT INTO collection (uuid, name, created_at, updated_at)
			 VALUES ({}, '{label}-collection', '{THEN}', '{THEN}');
			 INSERT INTO collection_entry (collection_id, entry_id, uuid, version, added_at, updated_at)
			 SELECT c.id, e.id, {}, 1, '{THEN}', '{THEN}' FROM collection c, entries e
			 WHERE c.name = '{label}-collection' AND e.uuid = {file};
			 INSERT INTO tag (uuid, canonical_name, created_at, updated_at)
			 VALUES ({}, '{label}-tag', '{THEN}', '{THEN}');
			 INSERT INTO user_metadata (uuid, entry_uuid, favorite, hidden, custom_data, created_at, updated_at)
			 VALUES ({metadata}, {file}, 0, 0, '{{}}', '{THEN}', '{THEN}');
			 INSERT INTO user_metadata_tag (uuid, user_metadata_id, tag_id, confidence, source,
			  created_at, updated_at, device_uuid, version)
			 SELECT {}, m.id, t.id, 1.0, 'user', '{THEN}', '{THEN}', {}, 1 FROM user_metadata m, tag t
			 WHERE m.uuid = {metadata} AND t.canonical_name = '{label}-tag';
			 INSERT INTO content_identities (uuid, content_hash, kind_id, total_size, first_seen_at, last_verified_at)
			 VALUES ({content}, '{label}', 1, 9, '{THEN}', '{THEN}');
			 INSERT INTO sidecar (uuid, content_uuid, kind, variant, format, rel_path, source_entry_id,
			  size, status, version, created_at, updated_at)
			 SELECT {}, {content}, 'thumb', '{label}-thumb', 'webp', '{label}', id, 1, 'ready', 1,
			  '{THEN}', '{THEN}' FROM entries WHERE uuid = {file};",
			id(0x1000 + uuid),
			id(0x2000 + uuid),
			id(0x3000 + uuid),
			id(0x5000 + uuid),
			id(0xd1),
			id(0x7000 + uuid),
			file = id(*uuid),
			metadata = id(0x4000 + uuid),
			content = id(0x6000 + uuid),
		))
		.await
		.unwrap();
	}
	db
}

/// The state of a file as its owner sends it.
fn state(uuid: u128, folder: u128, name: &str, extension: Option<&str>) -> serde_json::Value {
	json!({
		"uuid": Uuid::from_u128(uuid), "name": name, "kind": 0, "extension": extension,
		"metadata_uuid": null, "content_uuid": null, "volume_uuid": null,
		"parent_uuid": Uuid::from_u128(folder), "size": 9, "aggregate_size": 0, "child_count": 0,
		"file_count": 0, "created_at": THEN, "modified_at": THEN, "accessed_at": null,
		"permissions": null, "inode": 7
	})
}

/// Files with and without an extension have an index each.
const EXTENSIONS: [Option<&str>; 2] = [Some("txt"), None];

fn full(name: &str, extension: Option<&str>) -> String {
	match extension {
		Some(extension) => format!("{name}.{extension}"),
		None => name.to_string(),
	}
}

/// The owner renamed files. Whatever arrives first, each file ends under its new name with its
/// own collection, tag and thumbnail.
#[tokio::test]
async fn renamed_files_keep_what_belongs_to_them_in_any_order() {
	// New folder and name of the first and the second file, which were "a" and "b".
	let cases = [
		("the name moves on", (DOCS, "c"), (DOCS, "a")),
		("two names are swapped", (DOCS, "b"), (DOCS, "a")),
		("the first file left the folder", (OTHER, "a"), (DOCS, "a")),
	];
	for (case, first, second) in cases {
		for extension in EXTENSIONS {
			for second_known in [true, false] {
				for second_arrives_first in [true, false] {
					let context = format!(
						"{case}, {extension:?}, second known: {second_known}, \
						 second arrives first: {second_arrives_first}"
					);
					let dir = TempDir::new().unwrap();
					let mut files = vec![(FIRST, "a", extension)];
					if second_known {
						files.push((SECOND, "b", extension));
					}
					let db = peer(&dir, &files).await;

					let mut states = [
						state(FIRST, first.0, first.1, extension),
						state(SECOND, second.0, second.1, extension),
					];
					if second_arrives_first {
						states.reverse();
					}
					for state in states {
						entry::Model::apply_state_change(state, db.conn())
							.await
							.unwrap_or_else(|error| panic!("{context}: {error}"));
					}

					let line = |uuid: u128, folder: u128, name: &str, belongings: &str| {
						let folder = if folder == DOCS { "docs" } else { "other" };
						let name = full(name, extension);
						format!("{folder}/{name} {uuid:X}{belongings} 1")
					};
					let second_has = match second_known {
						true => " second-collection second-tag second-thumb",
						false => "",
					};
					let mut expected = [
						line(
							FIRST,
							first.0,
							first.1,
							" first-collection first-tag first-thumb",
						),
						line(SECOND, second.0, second.1, second_has),
					];
					expected.sort();
					assert_eq!(rows(&db, FILES).await, expected, "{context}");
					assert_foreign_keys_clean(db.conn()).await;
				}
			}
		}
	}
}

/// The owner deleted a file and created it again. The new one arrives at once. The old one
/// leaves the folder and goes with its deletion, which can come before or after.
#[tokio::test]
async fn a_file_created_again_arrives_before_or_after_the_deletion_of_the_old_one() {
	for extension in EXTENSIONS {
		for deletion_first in [true, false] {
			let dir = TempDir::new().unwrap();
			let db = peer(&dir, &[(FIRST, "a", extension)]).await;
			let (conn, name) = (db.conn(), full("a", extension));
			let deletion = async || {
				entry::Model::apply_deletion(Uuid::from_u128(FIRST), conn)
					.await
					.unwrap();
			};

			if deletion_first {
				deletion().await;
			}
			entry::Model::apply_state_change(state(0x30, DOCS, "a", extension), conn)
				.await
				.unwrap();
			if !deletion_first {
				assert_eq!(
					rows(&db, FILES).await,
					[
						format!("(no folder)/{name} 20 first-collection first-tag first-thumb 0"),
						format!("docs/{name} 30 1"),
					]
				);
				deletion().await;
			}
			assert_eq!(rows(&db, FILES).await, [format!("docs/{name} 30 1")]);
			assert_foreign_keys_clean(conn).await;
		}
	}
}

/// An owner on an old version can hold a file without an extension twice, and sends both.
/// Neither stops the sync, one is in the folder, and the one that the owner keeps after its
/// upgrade takes the place.
#[tokio::test]
async fn an_owner_that_holds_a_name_twice_does_not_stop_the_sync() {
	let dir = TempDir::new().unwrap();
	let db = peer(&dir, &[(FIRST, "Makefile", None)]).await;
	for uuid in [SECOND, FIRST, SECOND, FIRST] {
		entry::Model::apply_state_change(state(uuid, DOCS, "Makefile", None), db.conn())
			.await
			.unwrap();
		let files = rows(&db, FILES).await;
		let in_folder: Vec<_> = files
			.iter()
			.filter(|file| file.starts_with(&format!("docs/Makefile {uuid:X}")))
			.collect();
		assert_eq!((files.len(), in_folder.len()), (2, 1), "{files:?}");
	}
	entry::Model::apply_deletion(Uuid::from_u128(SECOND), db.conn())
		.await
		.unwrap();
	assert_eq!(
		rows(&db, FILES).await,
		["docs/Makefile 20 first-collection first-tag first-thumb 1"]
	);
}

/// The column allows a row without a UUID. No state, deletion or comparison can name such a row,
/// so it would wait without a folder forever. It is the file that the owner has under that name:
/// a file that is new here takes the row over, and one that has a row takes what belongs to it.
#[tokio::test]
async fn a_row_without_a_uuid_becomes_the_file_that_has_its_name() {
	for extension in EXTENSIONS {
		for second_known in [true, false] {
			let context = format!("{extension:?}, second known: {second_known}");
			let dir = TempDir::new().unwrap();
			let mut files = vec![(FIRST, "a", extension)];
			if second_known {
				files.push((SECOND, "b", extension));
			}
			let db = peer(&dir, &files).await;
			let conn = db.conn();
			// Tags belong to a UUID, so this row has none.
			conn.execute_unprepared(&format!(
				"DELETE FROM user_metadata WHERE entry_uuid = {first};
				 UPDATE entries SET uuid = NULL WHERE uuid = {first};",
				first = id(FIRST)
			))
			.await
			.unwrap();

			for _ in 0..2 {
				entry::Model::apply_state_change(state(SECOND, DOCS, "a", extension), conn)
					.await
					.unwrap_or_else(|error| panic!("{context}: {error}"));
			}

			let belongings = match second_known {
				true => "first-collection second-collection second-tag first-thumb second-thumb",
				false => "first-collection first-thumb",
			};
			assert_eq!(
				rows(&db, FILES).await,
				[format!("docs/{} 10 {belongings} 1", full("a", extension))],
				"{context}"
			);
			assert_foreign_keys_clean(conn).await;
		}
	}
}
