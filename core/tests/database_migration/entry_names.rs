//! States of files and folders that take each other's names, as a peer receives them (INDEX-015,
//! INDEX-017).
//!
//! The library allows one file and one folder per name in a folder. The owner renames in one step,
//! but its states arrive one by one and in any order, so a name can be taken here by an entry whose
//! own state has not arrived yet.

use sea_orm::{ConnectionTrait, EntityTrait};
use serde_json::json;
use tempfile::TempDir;
use uuid::Uuid;

use super::{
	assert_foreign_keys_clean, create_library,
	duplicate_files::{id, rows, THEN},
	Database,
};
use wing_core::infra::{
	db::entities::{directory_paths, entry},
	sync::{in_backfill, Syncable},
};

const DOCS: u128 = 1;
const OTHER: u128 = 2;
/// The files of the user: each is in a collection, has a tag and a thumbnail of its own. The
/// second one has the smaller UUID.
const FIRST: u128 = 0x20;
const SECOND: u128 = 0x10;

/// What the user gave the entry `e`: collections, a tag and thumbnails.
macro_rules! belongings {
	() => {
		"COALESCE((SELECT ' ' || group_concat(c.name, ' ' ORDER BY c.name) FROM collection_entry l
			JOIN collection c ON c.id = l.collection_id WHERE l.entry_id = e.id), '') ||
		COALESCE((SELECT ' ' || t.canonical_name FROM user_metadata m
			JOIN user_metadata_tag l ON l.user_metadata_id = m.id JOIN tag t ON t.id = l.tag_id
			WHERE m.entry_uuid = e.uuid), '') ||
		COALESCE((SELECT ' ' || group_concat(s.variant, ' ' ORDER BY s.variant) FROM sidecar s
			WHERE s.source_entry_id = e.id), '') || ' ' ||
		(SELECT COUNT(*) FROM entry_closure c WHERE c.descendant_id = e.id AND c.depth > 0)"
	};
}

/// Every file with its folder, what the user gave it, and how many folders the closure puts
/// above it.
const FILES: &str = concat!(
	"SELECT COALESCE(p.name, '(no folder)') || '/' || e.name ||
	COALESCE('.' || e.extension, '') || ' ' || ltrim(hex(e.uuid), '0') || ",
	belongings!(),
	" FROM entries e LEFT JOIN entries p ON p.id = e.parent_id WHERE e.kind = 0 ORDER BY 1"
);

/// The same for what is below `docs` and `other`, folders included, with the full stored path.
/// What waits without a folder is marked.
const TREE: &str = concat!(
	"SELECT CASE WHEN e.parent_id IS NULL THEN '(no folder) ' ELSE '' END ||
	COALESCE(own.path, COALESCE(above.path || '/', '') || e.name || COALESCE('.' || e.extension, ''))
	|| ' ' || ltrim(hex(e.uuid), '0') || ",
	belongings!(),
	" FROM entries e LEFT JOIN directory_paths own ON own.entry_id = e.id
	LEFT JOIN directory_paths above ON above.entry_id = e.parent_id WHERE e.id > 2 ORDER BY 1"
);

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
		give_belongings(&db, *uuid).await;
	}
	db
}

/// Puts a file of the user in a collection and gives it a tag and a thumbnail.
async fn give_belongings(db: &Database, uuid: u128) {
	let label = match uuid {
		FIRST => "first",
		_ => "second",
	};
	db.conn()
		.execute_unprepared(&format!(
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
			file = id(uuid),
			metadata = id(0x4000 + uuid),
			content = id(0x6000 + uuid),
		))
		.await
		.unwrap();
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

/// Folders of the owner, all in `docs`. `WORK` is deleted and created again as `AGAIN`.
const WORK: u128 = 0x40;
const DEEP: u128 = 0x41;
const AGAIN: u128 = 0x42;

/// The state of a folder as its owner sends it.
fn folder(uuid: u128, parent: u128, name: &str, path: &str) -> serde_json::Value {
	let mut state = state(uuid, parent, name, None);
	state["kind"] = json!(1);
	state["directory_path"] = json!(path);
	state
}

/// A peer that holds `docs/work` with the first file and the folder `deep`, which has the second.
async fn peer_with_folders(dir: &TempDir) -> Database {
	let db = peer(dir, &[]).await;
	db.conn()
		.execute_unprepared(
			"INSERT INTO directory_paths (entry_id, path) VALUES (1, '/docs'), (2, '/other')",
		)
		.await
		.unwrap();
	for state in [
		folder(WORK, DOCS, "work", "/docs/work"),
		folder(DEEP, WORK, "deep", "/docs/work/deep"),
		state(FIRST, WORK, "a", Some("txt")),
		state(SECOND, DEEP, "b", Some("txt")),
	] {
		entry::Model::apply_state_change(state, db.conn())
			.await
			.unwrap();
	}
	for uuid in [FIRST, SECOND] {
		give_belongings(&db, uuid).await;
	}
	db
}

/// What the owner sends about an entry.
#[derive(Clone)]
enum Word {
	State(serde_json::Value),
	Deleted(u128),
}

impl Word {
	async fn apply(self, db: &Database) -> Result<(), sea_orm::DbErr> {
		match self {
			Self::State(state) => entry::Model::apply_state_change(state, db.conn()).await,
			Self::Deleted(uuid) => {
				entry::Model::apply_deletion(Uuid::from_u128(uuid), db.conn()).await
			}
		}
	}
}

/// Every order of `count` things.
fn orders(count: usize) -> Vec<Vec<usize>> {
	if count == 0 {
		return vec![Vec::new()];
	}
	let mut all = Vec::new();
	for shorter in orders(count - 1) {
		for place in 0..count {
			let mut order = shorter.clone();
			order.insert(place, count - 1);
			all.push(order);
		}
	}
	all
}

/// Applies the words in this order, one by one or as a catch-up does, and returns the tree.
async fn tree_after(words: &[Word], order: &[usize], catch_up: bool) -> Vec<String> {
	let dir = TempDir::new().unwrap();
	let db = peer_with_folders(&dir).await;
	let context = format!("order {order:?}, catch-up: {catch_up}");
	let apply = async {
		for &word in order {
			words[word]
				.clone()
				.apply(&db)
				.await
				.unwrap_or_else(|error| panic!("{context}: {error}"));
		}
	};
	if catch_up {
		in_backfill(apply).await;
		entry::Model::post_backfill_rebuild(db.conn())
			.await
			.unwrap();
	} else {
		apply.await;
	}
	assert_foreign_keys_clean(db.conn()).await;
	rows(&db, TREE).await
}

/// The owner took everything out of a folder, deleted the folder, created it again and put
/// everything back. The files keep their UUIDs, so they keep what the user gave them, whether the
/// word about them comes before or after the deletion of the old folder.
#[tokio::test]
async fn files_put_back_into_a_folder_created_again_keep_what_belongs_to_them() {
	let words = [
		Word::State(folder(AGAIN, DOCS, "work", "/docs/work")),
		Word::State(state(FIRST, AGAIN, "a", Some("txt"))),
		// The owner sends the folder that moved, and nothing about the file in it.
		Word::State(folder(DEEP, AGAIN, "deep", "/docs/work/deep")),
		Word::Deleted(WORK),
	];
	for order in orders(words.len()) {
		// A state waits for its folder (`DependencyTracker`), so it never comes first.
		let place = |word| order.iter().position(|&at| at == word).unwrap();
		if place(0) > place(1) || place(0) > place(2) {
			continue;
		}
		for catch_up in [false, true] {
			assert_eq!(
				tree_after(&words, &order, catch_up).await,
				[
					"/docs/work 42 1",
					"/docs/work/a.txt 20 first-collection first-tag first-thumb 2",
					"/docs/work/deep 41 2",
					"/docs/work/deep/b.txt 10 second-collection second-tag second-thumb 3",
				],
				"order {order:?}, catch-up: {catch_up}"
			);
		}
	}
}

/// The owner deleted a folder with everything in it, and created an empty one. Every entry has a
/// deletion of its own, and nothing of the old folder is left when the last one arrived.
#[tokio::test]
async fn a_folder_created_again_replaces_the_deleted_one_in_any_order() {
	let words = [
		Word::State(folder(AGAIN, DOCS, "work", "/docs/work")),
		Word::Deleted(WORK),
		Word::Deleted(FIRST),
		Word::Deleted(DEEP),
		Word::Deleted(SECOND),
	];
	for order in orders(words.len()) {
		for catch_up in [false, true] {
			assert_eq!(
				tree_after(&words, &order, catch_up).await,
				["/docs/work 42 1"],
				"order {order:?}, catch-up: {catch_up}"
			);
		}
	}
}

/// Until the word about the old folder arrives, both have the same stored path. A listing opens the
/// one that is there, also when it is the root of a location, which has no folder either.
#[tokio::test]
async fn a_path_leads_to_the_folder_that_is_in_place() {
	let dir = TempDir::new().unwrap();
	let db = peer_with_folders(&dir).await;
	let state = folder(AGAIN, DOCS, "work", "/docs/work");
	entry::Model::apply_state_change(state, db.conn())
		.await
		.unwrap();
	assert_eq!(
		rows(&db, TREE).await[0],
		"(no folder) /docs/work 40 0",
		"the old folder still waits"
	);
	for root_of_a_location in [false, true] {
		if root_of_a_location {
			db.conn()
				.execute_unprepared(&format!(
					"UPDATE entries SET parent_id = NULL WHERE uuid = {again};
					 INSERT INTO locations (uuid, device_id, entry_id, index_mode, scan_state,
					  total_file_count, total_byte_size, created_at, updated_at)
					 SELECT {}, 1, id, 'deep', 'completed', 0, 0, '{THEN}', '{THEN}'
					 FROM entries WHERE uuid = {again};",
					id(0xa1),
					again = id(AGAIN),
				))
				.await
				.unwrap();
		}
		let at_path = directory_paths::Entity::at("/docs/work")
			.one(db.conn())
			.await
			.unwrap()
			.unwrap();
		let folder = entry::Entity::find_by_id(at_path.entry_id)
			.one(db.conn())
			.await
			.unwrap()
			.unwrap();
		assert_eq!(
			folder.uuid,
			Some(Uuid::from_u128(AGAIN)),
			"root of a location: {root_of_a_location}"
		);
	}
}

/// The owner renamed folders, and one has the name that the other had. It sends the two folders
/// and nothing below them, so each keeps its files, and the paths below follow.
#[tokio::test]
async fn renamed_folders_keep_their_files_in_any_order() {
	const PLAY: u128 = 0x43;
	const THIRD: u128 = 0x44;
	for (case, work, play) in [
		("the name moves on", "old", "work"),
		("two names are swapped", "play", "work"),
	] {
		for play_known in [true, false] {
			for order in orders(2) {
				for catch_up in [false, true] {
					let context =
						format!("{case}, known: {play_known}, {order:?}, catch-up: {catch_up}");
					let dir = TempDir::new().unwrap();
					let db = peer_with_folders(&dir).await;
					let path = |name: &str| format!("/docs/{name}");
					let (work_path, play_path) = (path(work), path(play));
					if play_known {
						for state in [
							folder(PLAY, DOCS, "play", "/docs/play"),
							state(THIRD, PLAY, "c", None),
						] {
							entry::Model::apply_state_change(state, db.conn())
								.await
								.unwrap();
						}
					}
					let states = [
						folder(WORK, DOCS, work, &work_path),
						folder(PLAY, DOCS, play, &play_path),
					];
					let apply = async {
						for &at in &order {
							entry::Model::apply_state_change(states[at].clone(), db.conn())
								.await
								.unwrap_or_else(|error| panic!("{context}: {error}"));
						}
					};
					if catch_up {
						in_backfill(apply).await;
						entry::Model::post_backfill_rebuild(db.conn())
							.await
							.unwrap();
					} else {
						apply.await;
					}

					let mut expected = vec![
						format!("{work_path} 40 1"),
						format!("{work_path}/a.txt 20 first-collection first-tag first-thumb 2"),
						format!("{work_path}/deep 41 2"),
						format!(
							"{work_path}/deep/b.txt 10 second-collection second-tag second-thumb 3"
						),
						format!("{play_path} 43 1"),
					];
					if play_known {
						expected.push(format!("{play_path}/c 44 2"));
					}
					expected.sort();
					assert_eq!(rows(&db, TREE).await, expected, "{context}");
					assert_foreign_keys_clean(db.conn()).await;
				}
			}
		}
	}
}

/// A folder without a UUID becomes the folder that has its name, with the files in it. A file that
/// both have stays in the folder with the UUID, and the other one waits for its owner.
#[tokio::test]
async fn a_folder_without_a_uuid_becomes_the_folder_that_has_its_name() {
	for known in [false, true] {
		let dir = TempDir::new().unwrap();
		let db = peer_with_folders(&dir).await;
		let conn = db.conn();
		if known {
			for state in [
				folder(AGAIN, OTHER, "work", "/other/work"),
				state(0x50, AGAIN, "a", Some("txt")),
				state(0x51, AGAIN, "c", None),
			] {
				entry::Model::apply_state_change(state, conn).await.unwrap();
			}
		}
		conn.execute_unprepared(&format!(
			"UPDATE entries SET uuid = NULL WHERE uuid = {}",
			id(WORK)
		))
		.await
		.unwrap();

		for _ in 0..2 {
			entry::Model::apply_state_change(folder(AGAIN, DOCS, "work", "/docs/work"), conn)
				.await
				.unwrap_or_else(|error| panic!("known: {known}: {error}"));
		}

		let mut expected = vec![
			"/docs/work 42 1",
			"/docs/work/deep 41 2",
			"/docs/work/deep/b.txt 10 second-collection second-tag second-thumb 3",
		];
		if known {
			expected.extend([
				"(no folder) a.txt 20 first-collection first-tag first-thumb 0",
				"/docs/work/a.txt 50 2",
				"/docs/work/c 51 2",
			]);
		} else {
			expected.push("/docs/work/a.txt 20 first-collection first-tag first-thumb 2");
		}
		expected.sort();
		assert_eq!(rows(&db, TREE).await, expected, "known: {known}");
		assert_foreign_keys_clean(conn).await;
	}
}
