//! LSYNC-030: a device gets the whole state of a library, or the sync status says why not.
//!
//! The devices talk through the hub of `helpers/sync_hub.rs`.
//!
//! ```bash
//! cargo test -p wing-core --test sync_full_state_test -- --test-threads=1
//! ```

mod helpers;
#[path = "helpers/sync_hub.rs"]
mod sync_hub;

use std::{collections::HashSet, sync::atomic::Ordering, time::Duration};

use sea_orm::{
	ActiveModelTrait, ColumnTrait, ConnectionTrait, DbBackend, EntityTrait, QueryFilter, Set,
	Statement, Value,
};
use sync_hub::{
	devices, eventually, eventually_in, within, within_limit, Device, Hold, LARGE_LIMIT, LIMIT,
};
use tempfile::TempDir;
use uuid::Uuid;
use wing_core::{
	infra::{
		db::entities::{content_identity, entry, user_metadata_tag},
		event::Event,
		sync::{ChangeType, LogCursor, HLC},
	},
	service::{
		network::protocol::{sync::messages::SyncMessage, ProtocolHandler},
		sync::{
			metrics::{snapshot::SyncMetricsSnapshot, types::ErrorEvent},
			state::{DeviceSyncState, PeerInfo},
			BackfillOutcome,
		},
		Service,
	},
	timestamp::Timestamp,
};

async fn run(device: &Device, sql: &str, values: impl IntoIterator<Item = Value>) {
	let db = device.library.db().conn();
	let statement = Statement::from_sql_and_values(DbBackend::Sqlite, sql, values);
	db.execute_raw(statement).await.unwrap();
}

async fn count(device: &Device, rows: &str) -> i64 {
	let db = device.library.db().conn();
	let statement =
		Statement::from_string(DbBackend::Sqlite, format!("SELECT COUNT(*) FROM {rows}"));
	let row = db.query_one_raw(statement).await.unwrap().unwrap();
	row.try_get_by_index(0).unwrap()
}

/// Gives each of `files` files each of `tags` tags, as rows that no log knows.
async fn tag_files(device: &Device, files: u32, tags: u32) {
	let now = || Timestamp::now().into();
	run(
		device,
		"WITH RECURSIVE n(value) AS (SELECT 1 UNION ALL SELECT value + 1 FROM n WHERE value < ?)
		 INSERT INTO user_metadata (uuid, entry_uuid, favorite, hidden, custom_data, created_at, updated_at)
		 SELECT randomblob(16), randomblob(16), 0, 0, '{}', ?, ? FROM n",
		[files.into(), now(), now()],
	)
	.await;
	for n in 0..tags {
		device.create_quiet_tag(&format!("tag {n}")).await;
	}
	run(
		device,
		"INSERT INTO user_metadata_tag (user_metadata_id, tag_id, confidence, source, device_uuid,
			uuid, version, created_at, updated_at)
		 SELECT m.id, t.id, 1.0, 'user', ?, randomblob(16), 1, ?, ? FROM user_metadata m, tag t",
		[device.id.into(), now(), now()],
	)
	.await;
}

/// A folder of `device` with `files` files in it, at most 999, which a catch-up gets in the order
/// of their names.
async fn index_files(device: &Device, files: u32) {
	let volume = helpers::create_test_volume(&device.library, device.id, "disk", "Disk")
		.await
		.unwrap();
	let now = || Timestamp::now().into();
	run(
		device,
		"INSERT INTO entries (uuid, name, kind, size, aggregate_size, child_count, file_count,
			created_at, modified_at, indexed_at, volume_id)
		 SELECT randomblob(16), 'root', 1, 0, 0, 0, 0, ?1, ?1, '2026-12-01T00:00:00+00:00', id
			FROM volumes WHERE uuid = ?2",
		[now(), volume.into()],
	)
	.await;
	run(
		device,
		"WITH RECURSIVE n(value) AS (SELECT 1 UNION ALL SELECT value + 1 FROM n WHERE value < ?2)
		 INSERT INTO entries (uuid, name, kind, extension, size, aggregate_size, child_count,
			file_count, created_at, modified_at, indexed_at, parent_id, volume_id)
		 SELECT randomblob(16), printf('file %05d', value), 0, 'txt', 1, 0, 0, 0, ?1, ?1,
			printf('2026-12-01T00:00:00.%03d+00:00', value), e.id, e.volume_id
			FROM n, entries e WHERE e.name = 'root'",
		[now(), files.into()],
	)
	.await;
}

/// Puts an entry into a folder. Kind 0 is a file and 1 a folder.
async fn add_entry(device: &Device, name: &str, kind: i32, folder: &str) {
	run(
		device,
		"INSERT INTO entries (uuid, name, kind, size, aggregate_size, child_count, file_count,
			created_at, modified_at, indexed_at, parent_id, volume_id)
		 SELECT randomblob(16), ?1, ?2, 1, 0, 0, 0, ?3, ?3, ?3, id, volume_id
			FROM entries WHERE name = ?4",
		[
			name.into(),
			kind.into(),
			Timestamp::now().into(),
			folder.into(),
		],
	)
	.await;
}

/// Each entry with the folder it is in and the number of folders that the closure puts above it.
async fn tree(device: &Device) -> Vec<(String, Option<String>, i64)> {
	let statement = Statement::from_string(
		DbBackend::Sqlite,
		"SELECT e.name, p.name, (SELECT COUNT(*) FROM entry_closure c
			WHERE c.descendant_id = e.id AND c.depth > 0)
		 FROM entries e LEFT JOIN entries p ON p.id = e.parent_id ORDER BY e.name",
	);
	let db = device.library.db().conn();
	let rows = db.query_all_raw(statement).await.unwrap();
	let row = |row: &sea_orm::QueryResult| {
		Ok::<_, sea_orm::DbErr>((
			row.try_get_by_index(0)?,
			row.try_get_by_index(1)?,
			row.try_get_by_index(2)?,
		))
	};
	rows.iter().map(|found| row(found).unwrap()).collect()
}

/// Links a file to a content that does not exist, so no other device could store the file.
async fn break_link(device: &Device, name: &str) {
	let sql = format!(
		"PRAGMA foreign_keys = OFF;
		UPDATE entries SET content_id = 999999 WHERE name = '{name}';
		PRAGMA foreign_keys = ON;"
	);
	let db = device.library.db().conn();
	db.execute_unprepared(&sql).await.unwrap();
}

/// Links a file to a content that no log knows, and changes its size.
async fn link_quiet_content(device: &Device, name: &str, size: i64) {
	run(
		device,
		"INSERT INTO content_identities (uuid, content_hash, kind_id, total_size, entry_count,
			first_seen_at, last_verified_at) VALUES (randomblob(16), 'quiet', 1, 1, 1, ?1, ?1)",
		[Timestamp::now().into()],
	)
	.await;
	run(
		device,
		"UPDATE entries SET content_id = (SELECT id FROM content_identities
			WHERE content_hash = 'quiet') WHERE name = ?",
		[name.into()],
	)
	.await;
	touch(device, name, size).await;
}

async fn log_quiet_content(device: &Device) {
	let content = content_identity::Entity::find()
		.filter(content_identity::Column::ContentHash.eq("quiet"))
		.one(device.library.db().conn())
		.await
		.unwrap()
		.unwrap();
	let logged = device.library.sync_model(&content, ChangeType::Insert);
	logged.await.unwrap();
}

/// Without one of its columns, a table cannot be read.
async fn rename_column(device: &Device, table: &str, from: &str, to: &str) {
	// A connection of its own: one of the library can remember the old name.
	let path = device.library.path().join("library.db");
	let url = format!("sqlite://{}", path.display());
	let db = sea_orm::Database::connect(url).await.unwrap();
	let sql = format!("ALTER TABLE {table} RENAME COLUMN {from} TO {to}");
	db.execute_unprepared(&sql).await.unwrap();
	db.close().await.unwrap();
}

/// What `sync.metrics` shows as the errors of a device.
async fn errors(device: &Device) -> Vec<ErrorEvent> {
	let metrics = device.sync().metrics().metrics();
	SyncMetricsSnapshot::from_metrics(metrics)
		.await
		.errors
		.recent_errors
}

async fn assert_reported(device: &Device, model: &str, about: &[&str]) {
	let errors = errors(device).await;
	assert!(
		errors.iter().any(|error| {
			error.model_type.as_deref() == Some(model)
				&& about.iter().all(|text| error.message.contains(text))
		}),
		"no error about {about:?} in {errors:#?}"
	);
}

const TAGGED: &str = "user_metadata_tag";

/// Changes a file of `device` so that a catch-up sends it again.
async fn touch(device: &Device, name: &str, size: i64) {
	run(
		device,
		"UPDATE entries SET size = ?, indexed_at = ? WHERE name = ?",
		[size.into(), Timestamp::now().into(), name.into()],
	)
	.await;
}

async fn size(device: &Device, name: &str) -> i64 {
	let db = device.library.db().conn();
	let statement = Statement::from_sql_and_values(
		DbBackend::Sqlite,
		"SELECT size FROM entries WHERE name = ?",
		[name.into()],
	);
	let row = db.query_one_raw(statement).await.unwrap();
	row.map_or(-1, |row| row.try_get_by_index(0).unwrap())
}

/// Sends a file from `from` to `to` as it happens, apart from any catch-up.
async fn send_live(from: &Device, to: &Device, name: &str) {
	let db = from.library.db().conn();
	let statement = Statement::from_sql_and_values(
		DbBackend::Sqlite,
		"SELECT uuid FROM entries WHERE name = ?",
		[name.into()],
	);
	let row = db.query_one_raw(statement).await.unwrap().unwrap();
	send_record_live(from, to, "entry", row.try_get_by_index(0).unwrap()).await;
}

async fn send_record_live(from: &Device, to: &Device, model: &str, uuid: Uuid) {
	let request = SyncMessage::StateRequest {
		library_id: from.library.id(),
		model_types: vec![model.into()],
		device_id: Some(from.id),
		since: None,
		checkpoint: None,
		batch_size: 1000,
	};
	let bytes = serde_json::to_vec(&request).unwrap();
	let answer = from.hub.ask(to.id, from.id, &bytes).await.unwrap();
	let answer: SyncMessage = serde_json::from_slice(&answer).unwrap();
	let SyncMessage::StateResponse { records, .. } = answer else {
		panic!("no answer: {answer:?}");
	};
	let record = records.into_iter().find(|r| r.uuid == uuid).unwrap();
	let live = SyncMessage::StateChange {
		library_id: from.library.id(),
		model_type: model.into(),
		record_uuid: uuid,
		device_id: from.id,
		data: record.data,
		timestamp: record.timestamp,
	};
	let handler = from.hub.handler(from.id, to.id).unwrap();
	from.hub.node(from.id, to.id).await;
	assert!(handler
		.handle_request(from.id, serde_json::to_vec(&live).unwrap())
		.await
		.unwrap()
		.is_empty());
}

/// Renames a volume and tells `to` about it as it happens.
async fn rename_volume_live(from: &Device, to: &Device, uuid: Uuid) {
	run(
		from,
		"UPDATE volumes SET display_name = 'renamed', last_seen_at = ? WHERE uuid = ?",
		[Timestamp::now().into(), uuid.into()],
	)
	.await;
	send_record_live(from, to, "volume", uuid).await;
}

/// Reads the state as a new device does, but does not store it, which takes minutes in a debug
/// build.
#[tokio::test]
async fn a_table_of_more_than_100_000_rows_is_sent_complete() {
	within(LARGE_LIMIT, async {
		let dir = TempDir::new().unwrap();
		let (hub, [alice, bob]) = devices(&dir, false).await;
		tag_files(&alice, 201, 500).await;
		assert_eq!(count(&alice, TAGGED).await, 100_500);

		let mut request = SyncMessage::SharedChangeRequest {
			library_id: alice.library.id(),
			since_hlc: None,
			limit: 10_000,
			cursor: Some(LogCursor::Start),
		};
		let mut rows = HashSet::new();
		loop {
			let answer = hub.request(bob.id, alice.id, &request).await.unwrap();
			let SyncMessage::SharedChangeResponse {
				current_state,
				position: Some(position),
				state,
				has_more,
				..
			} = answer
			else {
				panic!("no answer: {answer:?}");
			};
			let page = current_state.unwrap_or_default();
			for row in page[TAGGED].as_array().into_iter().flatten() {
				rows.insert(row["uuid"].as_str().unwrap().to_owned());
			}
			if !has_more {
				break;
			}
			let SyncMessage::SharedChangeRequest {
				since_hlc, cursor, ..
			} = &mut request
			else {
				unreachable!()
			};
			*cursor = Some(LogCursor::next(position, state));
			*since_hlc = Some(HLC::ZERO);
		}
		assert_eq!(rows.len(), 100_500);
		let largest = hub.largest.load(Ordering::Relaxed);
		assert!(largest < 20 * 1024 * 1024, "an answer of {largest} bytes");

		// A device on 3.20 cannot read pages. It gets as much as before, and Alice says so.
		let request = SyncMessage::SharedChangeRequest {
			library_id: alice.library.id(),
			since_hlc: None,
			limit: 10_000,
			cursor: None,
		};
		let answer = hub.request(bob.id, alice.id, &request).await.unwrap();
		let SyncMessage::SharedChangeResponse { current_state, .. } = answer else {
			panic!("no answer: {answer:?}");
		};
		let state = current_state.unwrap();
		assert_eq!(state[TAGGED].as_array().unwrap().len(), 100_000);
		assert_eq!(state["tag"].as_array().unwrap().len(), 500);
		assert_reported(&alice, TAGGED, &["100000", "older version"]).await;
	})
	.await;
}

/// The files of Alice take four pages, and the second one has a file that she cannot send.
#[tokio::test]
async fn a_record_without_its_reference_does_not_end_the_catch_up() {
	within_limit(async {
		for older in [false, true] {
			let dir = TempDir::new().unwrap();
			let (hub, [alice, bob]) = devices(&dir, false).await;
			*hub.page.lock().unwrap() = Some(10);
			if older {
				hub.older.lock().unwrap().insert(alice.id);
			}
			index_files(&alice, 35).await;
			break_link(&alice, "file 00015").await;

			bob.catch_up(&alice).await;
			let received = count(&bob, "entries").await;
			assert_eq!(received, 35, "sent by 3.20: {older}");
			assert_eq!(size(&bob, "file 00015").await, -1);
			if !older {
				for device in [&alice, &bob] {
					assert_reported(device, "entry", &["content_id"]).await;
				}
			}

			// A comparison keeps the copy that Bob has of a file that Alice cannot send now.
			break_link(&alice, "file 00020").await;
			let manager = bob.sync().backfill_manager().clone();
			manager.reconcile_with_peer(alice.id).await.unwrap();
			if !older {
				assert_eq!(count(&bob, "entries").await, 35);
			}
			run(&alice, "UPDATE entries SET content_id = NULL", []).await;
			manager.reconcile_with_peer(alice.id).await.unwrap();
			assert_eq!(count(&bob, "entries").await, 36, "sent by 3.20: {older}");
		}
	})
	.await;
}

#[tokio::test]
async fn a_shared_record_without_its_reference_is_named_and_the_others_arrive() {
	within_limit(async {
		let dir = TempDir::new().unwrap();
		let (hub, [alice, bob]) = devices(&dir, false).await;
		*hub.page.lock().unwrap() = Some(10);
		tag_files(&alice, 5, 9).await;
		alice
			.library
			.db()
			.conn()
			.execute_unprepared(
				"PRAGMA foreign_keys = OFF;
				DELETE FROM tag WHERE canonical_name = 'tag 3';
				PRAGMA foreign_keys = ON;",
			)
			.await
			.unwrap();
		let manager = bob.sync().backfill_manager().clone();
		manager.reconcile_with_peer(alice.id).await.unwrap();
		assert_eq!(count(&bob, "tag").await, 8);
		assert_eq!(count(&bob, TAGGED).await, 40);
		for device in [&alice, &bob] {
			assert_reported(device, TAGGED, &["tag_id"]).await;
			// One error for each page with such records, and none is named twice.
			manager.reconcile_with_peer(alice.id).await.unwrap();
			let errors = errors(device).await;
			let named = errors
				.iter()
				.filter(|e| e.model_type.as_deref() == Some(TAGGED));
			let named = named.map(|error| {
				let count = error.message.split(" records").next().unwrap();
				count.rsplit(' ').next().unwrap().parse::<usize>().unwrap()
			});
			assert_eq!(named.sum::<usize>(), 5, "{errors:#?}");
		}
	})
	.await;
}

/// A query that fails looked like a table without rows, and a comparison with an empty table
/// removes everything.
#[tokio::test]
async fn a_failed_query_is_an_error_on_both_devices_and_not_an_empty_table() {
	within_limit(async {
		let dir = TempDir::new().unwrap();
		let (_, [alice, bob]) = devices(&dir, false).await;
		index_files(&alice, 20).await;
		bob.catch_up(&alice).await;
		assert_eq!(count(&bob, "entries").await, 21);
		tag_files(&alice, 5, 4).await;

		for (model, table, column) in [
			("entry", "entries", "size"),
			(TAGGED, "user_metadata_tag", "source"),
			("user_metadata", "user_metadata", "notes"),
		] {
			rename_column(&alice, table, column, "gone").await;
			let manager = bob.sync().backfill_manager().clone();
			let failed = manager.reconcile_with_peer(alice.id).await;
			assert_eq!(
				count(&bob, "entries").await,
				21,
				"{model}: nothing is removed"
			);
			let failed = failed.expect_err(model).to_string();
			assert!(failed.contains(model), "{failed}");
			assert_reported(&alice, model, &["no such column"]).await;
			let reported = errors(&bob).await;
			assert!(
				reported
					.iter()
					.any(|error| error.device_id == Some(alice.id)
						&& error.message.contains(model)
						&& error.message.contains("no such column")),
				"{reported:#?}"
			);
			rename_column(&alice, table, "gone", column).await;
		}

		// Nothing counts as compared, so the next catch-up fetches it all.
		bob.catch_up(&alice).await;
		assert_eq!(count(&bob, TAGGED).await, 20);
	})
	.await;
}

/// The loop of Bob runs: it reports the failure and asks again by itself.
#[tokio::test]
async fn the_sync_loop_reports_a_failed_catch_up_and_tries_again() {
	within_limit(async {
		let dir = TempDir::new().unwrap();
		let (_, [alice, bob]) = devices(&dir, false).await;
		let tag = alice.create_quiet_tag("quiet").await;
		let bobs = bob.sync().peer_sync().peer_log().clone();
		bobs.forget_cursor(alice.id).await.unwrap();
		let forget = "DELETE FROM peer_received_watermarks";
		bobs.conn().execute_unprepared(forget).await.unwrap();
		rename_column(&alice, "tag", "namespace", "gone").await;

		bob.sync().start().await.unwrap();
		eventually("the error in the status of Bob", || async {
			errors(&bob)
				.await
				.iter()
				.any(|error| error.device_id == Some(alice.id) && error.message.contains("tag"))
		})
		.await;
		assert!(bob.tag(tag.uuid).await.is_none());

		rename_column(&alice, "tag", "gone", "namespace").await;
		// The loop waits 20 seconds after the first failure.
		eventually_in(LIMIT / 2, "the tag after the next try", || async {
			bob.tag(tag.uuid).await.is_some()
		})
		.await;
		bob.sync().stop().await.unwrap();
	})
	.await;
}

/// A file of Alice refers to a content that Bob does not have yet.
#[tokio::test]
async fn a_record_that_waits_for_another_one_survives_a_restart() {
	within_limit(async {
		for live in [false, true] {
			let dir = TempDir::new().unwrap();
			let (_, [alice, mut bob]) = devices(&dir, false).await;
			index_files(&alice, 3).await;
			bob.catch_up(&alice).await;
			link_quiet_content(&alice, "file 00002", 2).await;
			if live {
				send_live(&alice, &bob, "file 00002").await;
			} else {
				bob.catch_up(&alice).await;
			}
			assert_eq!(size(&bob, "file 00002").await, 1, "it waits");
			touch(&alice, "file 00003", 3).await;
			bob.catch_up(&alice).await;
			assert_eq!(size(&bob, "file 00003").await, 3);

			bob.restart(false).await;
			log_quiet_content(&alice).await;
			bob.catch_up(&alice).await;
			assert_eq!(size(&bob, "file 00002").await, 2, "live: {live}");
			assert_eq!(
				count(&bob, "entries WHERE content_id IS NOT NULL").await,
				1,
				"live: {live}"
			);
		}
	})
	.await;
}

/// Of two versions of a file, the one that waited does not come back over the newer one.
#[tokio::test]
async fn a_record_that_waited_does_not_replace_a_newer_version() {
	within_limit(async {
		for restart in [false, true] {
			let dir = TempDir::new().unwrap();
			let (_, [alice, mut bob]) = devices(&dir, false).await;
			index_files(&alice, 3).await;
			bob.catch_up(&alice).await;
			link_quiet_content(&alice, "file 00002", 2).await;
			bob.catch_up(&alice).await;
			assert_eq!(size(&bob, "file 00002").await, 1, "it waits");

			// The file changes and has no content any more.
			run(&alice, "UPDATE entries SET content_id = NULL", []).await;
			touch(&alice, "file 00002", 4).await;
			bob.catch_up(&alice).await;
			assert_eq!(size(&bob, "file 00002").await, 4);
			// The last record always comes again, so let it be another one.
			touch(&alice, "file 00003", 3).await;
			bob.catch_up(&alice).await;
			if restart {
				bob.restart(false).await;
			}
			log_quiet_content(&alice).await;
			bob.catch_up(&alice).await;
			assert_eq!(count(&bob, "content_identities").await, 1);
			assert_eq!(size(&bob, "file 00002").await, 4, "restart: {restart}");
		}
	})
	.await;
}

/// Bob was away. Before he catches up, he hears about a newer change as it happens.
#[tokio::test]
async fn a_live_change_does_not_hide_the_ones_that_were_missed() {
	within_limit(async {
		for restart in [false, true] {
			let dir = TempDir::new().unwrap();
			let (hub, [alice, mut bob]) = devices(&dir, false).await;
			index_files(&alice, 3).await;
			bob.catch_up(&alice).await;
			hub.disconnect(&alice, &bob);
			if restart {
				bob.restart(false).await;
			} else {
				// The loop tried in between, and it failed.
				touch(&alice, "file 00003", 9).await;
				assert!(bob.try_catch_up(&alice).await.is_err());
			}
			touch(&alice, "file 00001", 2).await;
			tokio::time::sleep(Duration::from_millis(2)).await;
			touch(&alice, "file 00002", 2).await;
			hub.connect(&alice, &bob);
			send_live(&alice, &bob, "file 00002").await;
			assert_eq!(size(&bob, "file 00002").await, 2);
			bob.catch_up(&alice).await;
			assert_eq!(size(&bob, "file 00001").await, 2, "restart: {restart}");
		}
	})
	.await;
}

/// Bob fetches the whole library of Alice again. When he has her volumes, more changes of volumes
/// come live than he can keep, from her or from Carol, with whom he was caught up before.
#[tokio::test]
async fn changes_that_a_backfill_had_no_room_for_come_with_the_next_catch_up() {
	within_limit(async {
		for from_carol in [false, true] {
			let dir = TempDir::new().unwrap();
			let (hub, [alice, bob, carol]) = devices(&dir, false).await;
			let owner = if from_carol { &carol } else { &alice };
			let mut volumes = Vec::new();
			for name in ["one", "two", "three", "four", "five"] {
				let volume = helpers::create_test_volume(&owner.library, owner.id, name, name);
				volumes.push(volume.await.unwrap());
			}
			for peer in [&alice, &carol] {
				bob.catch_up(peer).await;
			}
			let renamed = "volumes WHERE display_name = 'renamed'";
			assert_eq!(count(&bob, "volumes").await, count(owner, "volumes").await);

			let hold = Hold {
				model: "entry",
				reached: Default::default(),
				release: Default::default(),
			};
			*hub.hold.lock().unwrap() = Some(hold.clone());
			let peer_sync = bob.sync().peer_sync();
			peer_sync.limit_buffer_for_test(2);
			peer_sync
				.set_state_for_test(DeviceSyncState::Uninitialized)
				.await;
			let peer = PeerInfo {
				device_id: alice.id,
				is_online: true,
				latency_ms: 1.0,
				has_complete_state: true,
				active_syncs: 0,
			};
			let live = async {
				hold.reached.notified().await;
				for volume in &volumes[..4] {
					rename_volume_live(owner, &bob, *volume).await;
				}
				hold.release.notify_one();
			};
			let manager = bob.sync().backfill_manager();
			let (backfill, ()) = tokio::join!(manager.start_backfill(vec![peer]), live);
			assert_eq!(backfill.unwrap(), BackfillOutcome::Completed);
			assert_eq!(count(&bob, renamed).await, 2, "there was room for two");

			// Before the sync loop comes to its next catch-up, one more change arrives.
			rename_volume_live(owner, &bob, volumes[4]).await;
			assert_eq!(count(&bob, renamed).await, 3);
			bob.catch_up(owner).await;
			let received = count(&bob, renamed).await;
			assert_eq!(received, 5, "from Carol: {from_carol}");
		}
	})
	.await;
}

/// Alice removed a folder that had two levels, and kept one file of it in another folder. No
/// deletion tells Bob. He has a file in there that he could not send himself.
#[tokio::test]
async fn a_full_comparison_removes_and_reports_each_entry_of_a_folder_that_is_gone() {
	within_limit(async {
		for folder_first in [true, false] {
			let dir = TempDir::new().unwrap();
			let (_, [alice, bob]) = devices(&dir, false).await;
			index_files(&alice, 1).await;
			add_entry(&alice, "old", 1, "root").await;
			add_entry(&alice, "deep", 1, "old").await;
			for (name, folder) in [
				("a", "old"),
				("b", "deep"),
				("broken", "deep"),
				("kept", "deep"),
			] {
				add_entry(&alice, name, 0, folder).await;
			}
			bob.catch_up(&alice).await;
			break_link(&bob, "broken").await;
			let kept = || async {
				let db = bob.library.db().conn();
				let kept = entry::Entity::find().filter(entry::Column::Name.eq("kept"));
				kept.one(db).await.unwrap().unwrap().id
			};
			let row = kept().await;

			run(
				&alice,
				"UPDATE entries SET parent_id = (SELECT id FROM entries WHERE name = 'root'),
					indexed_at = ? WHERE name = 'kept'",
				[Timestamp::now().into()],
			)
			.await;
			const GONE: [&str; 5] = ["old", "deep", "a", "b", "broken"];
			let mut gone = HashSet::new();
			// The comparison removes them in the order of the time Bob stored them.
			for (name, depth) in GONE.into_iter().zip([1, 2, 2, 3, 3]) {
				let second = if folder_first { depth } else { 9 - depth };
				let time = format!("2026-12-01T00:00:0{second}+00:00");
				let sql = "UPDATE entries SET indexed_at = ? WHERE name = ?";
				run(&bob, sql, [time.into(), name.into()]).await;
				let found = entry::Entity::find().filter(entry::Column::Name.eq(name));
				let found = found.one(bob.library.db().conn()).await.unwrap().unwrap();
				gone.insert(found.uuid.unwrap());
			}
			let sql = "DELETE FROM entries WHERE name IN ('old', 'deep', 'a', 'b', 'broken')";
			run(&alice, sql, []).await;

			let mut events = bob.core.events.subscribe();
			let manager = bob.sync().backfill_manager().clone();
			manager.reconcile_with_peer(alice.id).await.unwrap();
			let root = || Some("root".to_string());
			let left = [
				("file 00001".into(), root(), 1),
				("kept".into(), root(), 1),
				("root".into(), None, 0),
			];
			assert_eq!(tree(&bob).await, left, "folder first: {folder_first}");
			assert_eq!(kept().await, row, "the file is still the same row");
			let mut reported = HashSet::new();
			while let Ok(event) = events.try_recv() {
				if let Event::ResourceDeleted { resource_id, .. } = event {
					reported.insert(resource_id);
				}
			}
			assert_eq!(reported, gone, "folder first: {folder_first}");
		}
	})
	.await;
}

/// The connection breaks after every fifth answer and Bob starts again each time. A pass without
/// news takes four.
#[tokio::test]
async fn a_catch_up_in_many_parts_loses_nothing_and_goes_on_where_it_was() {
	within_limit(async {
		let dir = TempDir::new().unwrap();
		let (hub, [alice, mut bob]) = devices(&dir, false).await;
		tag_files(&alice, 6, 8).await;
		index_files(&alice, 60).await;
		// The log still has a change of a record that the state sends early.
		let bobs = bob.sync().peer_sync().peer_log().clone();
		bobs.forget_cursor(alice.id).await.unwrap();
		let forget = "DELETE FROM peer_received_watermarks";
		bobs.conn().execute_unprepared(forget).await.unwrap();
		*hub.page.lock().unwrap() = Some(10);

		let mut attempts = 0;
		loop {
			attempts += 1;
			assert!(attempts < 40, "it starts over each time");
			*hub.answers_left.lock().unwrap() = Some(5);
			let done = bob.try_catch_up(&alice).await.is_ok();
			*hub.answers_left.lock().unwrap() = None;
			if done {
				break;
			}
			if attempts == 2 {
				// In the middle: a record that already came changes, another one goes.
				alice.create_tag("late").await;
				touch(&alice, "file 00001", 7).await;
			}
			bob.restart(false).await;
		}
		assert!(attempts > 2, "it was not interrupted");
		assert_eq!(count(&bob, "tag").await, 9);
		assert_eq!(count(&bob, TAGGED).await, 48);
		assert_eq!(count(&bob, "entries").await, 61);
		assert_eq!(size(&bob, "file 00001").await, 7);
	})
	.await;
}

/// Alice never logged her tags of files, so her rows have no clock. Bob changed one of them since.
#[tokio::test]
async fn a_row_without_a_clock_does_not_replace_a_newer_change() {
	within_limit(async {
		let dir = TempDir::new().unwrap();
		let (_, [alice, bob]) = devices(&dir, false).await;
		tag_files(&alice, 5, 4).await;
		let manager = bob.sync().backfill_manager().clone();
		manager.reconcile_with_peer(alice.id).await.unwrap();
		assert_eq!(count(&bob, TAGGED).await, 20);

		let db = bob.library.db().conn();
		let link = user_metadata_tag::Entity::find().one(db).await.unwrap();
		let mut link: user_metadata_tag::ActiveModel = link.unwrap().into();
		link.applied_context = Set(Some("newer".into()));
		let link = link.update(db).await.unwrap();
		let logged = bob
			.library
			.sync_model_with_db(&link, ChangeType::Update, db);
		logged.await.unwrap();

		manager.reconcile_with_peer(alice.id).await.unwrap();
		let newer = "user_metadata_tag WHERE applied_context = 'newer'";
		assert_eq!(count(&bob, newer).await, 1);
		alice.catch_up(&bob).await;
		assert_eq!(count(&alice, newer).await, 1);
	})
	.await;
}

/// Bob's library refuses one file of Alice, in the second of four pages.
#[tokio::test]
async fn a_record_that_cannot_be_stored_does_not_hold_up_the_others() {
	within_limit(async {
		let dir = TempDir::new().unwrap();
		let (hub, [alice, mut bob]) = devices(&dir, false).await;
		*hub.page.lock().unwrap() = Some(10);
		index_files(&alice, 35).await;
		let refuse = "CREATE TRIGGER refuse BEFORE INSERT ON entries WHEN NEW.name = 'file 00015'
			BEGIN SELECT RAISE(ABORT, 'refused here'); END";
		run(&bob, refuse, []).await;
		bob.catch_up(&alice).await;
		assert_eq!(count(&bob, "entries").await, 35);
		assert_reported(&bob, "entry", &["1 records", "refused here"]).await;

		// It waits, and the next catch-up does not fetch everything after it again.
		run(&bob, "DROP TRIGGER refuse", []).await;
		bob.restart(false).await;
		assert_eq!(size(&bob, "file 00015").await, 1);
		assert_eq!(count(&bob, "entries").await, 36);
	})
	.await;
}

/// A device that never comes back does not keep the log of the others for ever.
#[tokio::test]
async fn the_log_waits_for_a_device_only_as_long_as_the_setting_says() {
	within_limit(async {
		let dir = TempDir::new().unwrap();
		let (hub, [alice, bob, carol]) = devices(&dir, false).await;
		for device in [&alice, &bob] {
			hub.disconnect(&carol, device);
		}
		// Neither does one that acknowledges by clock, as 3.20 does.
		let old = Uuid::new_v4();
		let registered = helpers::register_device(&alice.library, old, "old");
		registered.await.unwrap();
		alice.create_tag("known").await;
		let clock = alice.log().await.pop().unwrap().hlc;
		let peer_sync = alice.sync().peer_sync().clone();
		peer_sync.on_ack_received(old, clock).await.unwrap();
		let missed = alice.create_tag("missed").await;
		let gone = alice.create_tag("gone").await;
		bob.catch_up(&alice).await;
		bob.catch_up(&alice).await;
		alice.delete_tag(gone).await;
		bob.catch_up(&alice).await;
		bob.catch_up(&alice).await;
		assert!(alice.log().await.len() >= 3, "Carol still needs them");

		// The pruning task runs when sync starts. Within the time, nothing goes.
		let log = alice.sync().peer_sync().peer_log().clone();
		let away = |days: i64| {
			let since = Timestamp::now() - time::Duration::days(days);
			let sql = "UPDATE peer_log_receipts SET updated_at = ? WHERE peer_device_id <> ?";
			let values = [since.to_rfc3339().into(), bob.id.to_string().into()];
			let statement = Statement::from_sql_and_values(DbBackend::Sqlite, sql, values);
			let conn = log.conn().clone();
			async move { conn.execute_raw(statement).await.unwrap() }
		};
		away(6).await;
		alice.sync().start().await.unwrap();
		tokio::time::sleep(Duration::from_millis(500)).await;
		alice.sync().stop().await.unwrap();
		assert!(alice.log().await.len() >= 3, "Carol was away for 6 days");
		away(8).await;
		alice.sync().start().await.unwrap();
		eventually("an empty log", || async { alice.log().await.is_empty() }).await;
		alice.sync().stop().await.unwrap();

		// Carol comes back and misses nothing.
		hub.connect(&carol, &alice);
		carol.catch_up(&alice).await;
		assert!(carol.tag(missed).await.is_some());
		assert!(carol.tag(gone).await.is_none());
		assert!(hub.take_sent(&carol).rows > 0, "she gets the state");

		// The other one asks by its clock, which cannot say that something is gone.
		for gets_state in [true, false] {
			let answer = peer_sync.answer_shared_request(old, Some(clock), None, 100);
			let SyncMessage::SharedChangeResponse { current_state, .. } = answer.await.unwrap()
			else {
				panic!("no answer");
			};
			let tags = current_state.map(|state| state["tag"].as_array().map_or(0, Vec::len));
			assert_eq!(tags, gets_state.then_some(2));
		}
	})
	.await;
}
