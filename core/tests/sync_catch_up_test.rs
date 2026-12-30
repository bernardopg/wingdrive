//! LSYNC-026: a catch-up loses no change of a peer.
//!
//! The devices talk through the hub of `helpers/sync_hub.rs`.
//!
//! ```bash
//! cargo test -p wing-core --test sync_catch_up_test -- --test-threads=1
//! ```

mod helpers;

#[path = "helpers/sync_hub.rs"]
mod sync_hub;

use std::{
	path::Path,
	sync::{atomic::Ordering, Arc},
	time::Duration,
};

use sea_orm::{
	ActiveModelTrait, ColumnTrait, ConnectionTrait, DatabaseConnection, DbBackend, EntityTrait,
	NotSet, QueryFilter, QueryOrder, QuerySelect, Set, Statement,
};
use sync_hub::{
	devices, eventually, within, within_limit, Device, Hub, Sent, LARGE_LIMIT, MAX_PAGE,
};
use tempfile::TempDir;
use uuid::Uuid;
use wing_core::{
	infra::{
		db::entities::{tag, tag_relationship},
		event::Event,
		sync::{
			registry, ChangeType, LogPosition, SharedChangeEntry, SyncableModelRegistration, HLC,
		},
	},
	ops::tags::manager::TagManager,
	service::{
		network::protocol::{sync::messages::SyncMessage, ProtocolHandler},
		Service,
	},
	timestamp::Timestamp,
};

fn clock_in(device: &Device, seconds: i64) -> HLC {
	HLC {
		timestamp: (Timestamp::now() + time::Duration::seconds(seconds)).timestamp_millis() as u64,
		// Apart from the changes that the device makes in the same millisecond
		counter: 1_000,
		device_id: device.id,
	}
}

/// A change of a model that this version does not have. Each case has its own model, because
/// the registry belongs to the whole process.
fn future_note(model: &str, device: &Device) -> SharedChangeEntry {
	SharedChangeEntry {
		hlc: clock_in(device, 0),
		model_type: model.into(),
		record_uuid: Uuid::new_v4(),
		change_type: ChangeType::Insert,
		data: serde_json::json!({ "text": "from a newer version" }),
	}
}

/// What an update does that brings the model: from now on each device can apply it.
async fn learn_future_notes(model: &'static str) {
	registry::SYNCABLE_REGISTRY.write().await.insert(
		model.into(),
		SyncableModelRegistration::shared(model, "future_notes", |entry, db| {
			Box::pin(async move {
				db.execute_unprepared(
					"CREATE TABLE IF NOT EXISTS future_notes (uuid TEXT PRIMARY KEY, text TEXT)",
				)
				.await?;
				db.execute_raw(Statement::from_sql_and_values(
					DbBackend::Sqlite,
					"INSERT INTO future_notes (uuid, text) VALUES (?, ?)",
					[
						entry.record_uuid.to_string().into(),
						entry.data["text"].as_str().into(),
					],
				))
				.await?;
				Ok(())
			})
		}),
	);
}

async fn future_notes(device: &Device) -> Vec<(String, String)> {
	let db: &DatabaseConnection = device.library.db().conn();
	let rows = db
		.query_all_raw(Statement::from_string(
			DbBackend::Sqlite,
			"SELECT uuid, text FROM future_notes",
		))
		.await
		.unwrap();
	rows.iter()
		.map(|row| {
			(
				row.try_get("", "uuid").unwrap(),
				row.try_get("", "text").unwrap(),
			)
		})
		.collect()
}

#[tokio::test]
async fn a_change_of_an_unknown_model_waits_for_an_update_and_the_others_arrive() {
	const MODEL: &str = "future_note_in_log";
	within_limit(async {
		let dir = TempDir::new().unwrap();
		let (hub, [alice, mut bob, carol]) = devices(&dir, false).await;
		let before = alice.create_tag("before").await;
		let note = future_note(MODEL, &alice);
		alice.log_change(note.clone()).await;
		let after = alice.create_tag("after").await;

		bob.try_catch_up(&alice)
			.await
			.expect("the catch-up goes on");
		assert!(bob.tag(before).await.is_some());
		assert!(bob.tag(after).await.is_some());
		assert_eq!(bob.waiting(MODEL).await, std::slice::from_ref(&note));

		// Bob passes it on, although he cannot read it.
		hub.disconnect(&alice, &carol);
		carol.catch_up(&bob).await;
		assert_eq!(carol.waiting(MODEL).await, std::slice::from_ref(&note));

		// Both have it on disk, so Alice drops it. They keep it, whatever is confirmed.
		hub.connect(&alice, &carol);
		assert!(alice.has_logged(note.hlc).await);
		for _ in 0..2 {
			carol.catch_up(&alice).await;
			bob.catch_up(&alice).await;
			alice.catch_up(&bob).await;
			carol.catch_up(&bob).await;
		}
		assert!(!alice.has_logged(note.hlc).await);
		assert!(bob.has_logged(note.hlc).await);

		// The update comes when nobody else is there any more.
		alice.close().await;
		carol.close().await;
		learn_future_notes(MODEL).await;
		for _ in 0..2 {
			bob.restart(false).await;
			let text = "from a newer version".to_string();
			assert_eq!(
				future_notes(&bob).await,
				[(note.record_uuid.to_string(), text)]
			);
			assert!(bob.waiting(MODEL).await.is_empty());
		}
	})
	.await;
}

#[tokio::test]
async fn the_state_of_an_unknown_model_is_fetched_after_an_update() {
	const MODEL: &str = "future_note_in_state";
	within_limit(async {
		let dir = TempDir::new().unwrap();
		let (hub, [alice, mut bob]) = devices(&dir, false).await;
		let record = Uuid::new_v4();
		*hub.extra_state.lock().unwrap() = Some((
			MODEL.into(),
			serde_json::json!([{ "uuid": record, "data": { "text": "in the state" } }]),
		));
		// Not in the way yet: an incremental catch-up has no state.
		bob.catch_up(&alice).await;
		assert_eq!(hub.take_sent(&bob).rows, 0);
		let manager = bob.sync().backfill_manager().clone();
		manager.reconcile_with_peer(alice.id).await.unwrap();
		assert!(hub.take_sent(&bob).rows > 0);
		bob.catch_up(&alice).await;
		assert_eq!(hub.take_sent(&bob).rows, 0);

		learn_future_notes(MODEL).await;
		bob.restart(false).await;
		bob.catch_up(&alice).await;
		let text = "in the state".to_string();
		assert_eq!(future_notes(&bob).await, [(record.to_string(), text)]);
		// Once is enough.
		hub.take_sent(&bob);
		bob.catch_up(&alice).await;
		assert_eq!(hub.take_sent(&bob), Sent::default());
	})
	.await;
}

#[tokio::test]
async fn an_offline_change_arrives_although_another_peer_sent_a_newer_one() {
	within_limit(async {
		let dir = TempDir::new().unwrap();
		let (hub, [alice, bob, carol]) = devices(&dir, false).await;
		hub.disconnect(&alice, &bob);
		hub.disconnect(&bob, &carol);
		let offline = bob.create_tag("offline").await;
		let newer = carol.create_tag("newer").await;
		alice.catch_up(&carol).await;
		assert!(alice.tag(newer).await.is_some());

		hub.connect(&alice, &bob);
		alice.catch_up(&bob).await;
		assert!(alice.tag(offline).await.is_some());
	})
	.await;
}

#[tokio::test]
async fn an_old_change_that_a_peer_got_late_is_passed_on() {
	within_limit(async {
		let dir = TempDir::new().unwrap();
		let (hub, [alice, bob, carol]) = devices(&dir, false).await;
		// Alice and Carol never meet: Bob is between them.
		hub.disconnect(&alice, &carol);
		hub.disconnect(&bob, &carol);
		let offline = carol.create_tag("offline").await;
		let newer = bob.create_tag("newer").await;
		alice.catch_up(&bob).await;
		assert!(alice.tag(newer).await.is_some());

		hub.connect(&bob, &carol);
		bob.catch_up(&carol).await;
		assert!(bob.tag(offline).await.is_some());
		alice.catch_up(&bob).await;
		assert!(alice.tag(offline).await.is_some());
	})
	.await;
}

#[tokio::test]
async fn a_live_change_does_not_drop_the_missed_one_before_it() {
	within_limit(async {
		let dir = TempDir::new().unwrap();
		let (hub, [mut alice, bob]) = devices(&dir, true).await;
		hub.disconnect(&alice, &bob);
		let missed = alice.create_tag("missed").await;
		// The messages that wait for Bob are gone with the daemon.
		alice.restart(true).await;
		hub.connect(&alice, &bob);
		let live = alice.create_tag("live").await;
		eventually("the live change", || async {
			bob.tag(live).await.is_some()
		})
		.await;

		bob.catch_up(&alice).await;
		assert!(bob.tag(missed).await.is_some());
	})
	.await;
}

#[tokio::test]
async fn a_change_wins_over_the_one_made_before_the_clock_went_back() {
	within_limit(async {
		let dir = TempDir::new().unwrap();
		let (_, [mut alice, bob]) = devices(&dir, false).await;
		let tag = alice.create_tag("clock").await;
		bob.catch_up(&alice).await;

		// The clock of Alice was two hours ahead when she gave the tag its first label.
		alice.rename(tag, "first").await;
		let mut ahead = alice.log().await.pop().unwrap();
		ahead.hlc = clock_in(&alice, 7200);
		alice.log_change(ahead).await;
		bob.catch_up(&alice).await;
		assert_eq!(bob.label(tag).await.as_deref(), Some("first"));

		// Now it is right again, in the same run and after a restart.
		alice.rename(tag, "second").await;
		bob.catch_up(&alice).await;
		assert_eq!(bob.label(tag).await.as_deref(), Some("second"));
		alice.restart(false).await;
		alice.rename(tag, "third").await;
		bob.catch_up(&alice).await;
		assert_eq!(bob.label(tag).await.as_deref(), Some("third"));
	})
	.await;
}

#[tokio::test]
async fn a_peer_with_a_wrong_year_changes_its_record_and_not_the_clock() {
	within_limit(async {
		let dir = TempDir::new().unwrap();
		let (_, [alice, bob]) = devices(&dir, false).await;
		let tag = alice.create_tag("clock").await;
		alice.rename(tag, "first").await;
		let mut ahead = alice.log().await.pop().unwrap();
		ahead.hlc = clock_in(&alice, 10 * 365 * 86_400);
		alice.log_change(ahead).await;
		bob.catch_up(&alice).await;

		// Bob can still change the tag, and Alice takes it.
		bob.rename(tag, "second").await;
		alice.catch_up(&bob).await;
		assert_eq!(alice.label(tag).await.as_deref(), Some("second"));

		// His other changes carry the time of his own computer.
		let other = bob.create_tag("other").await;
		let log = bob.log().await;
		let entry = log.iter().find(|entry| entry.record_uuid == other).unwrap();
		assert!(entry.hlc < clock_in(&bob, 60));
		alice.catch_up(&bob).await;
		assert!(alice.tag(other).await.is_some());
	})
	.await;
}

#[tokio::test]
async fn a_library_that_came_back_from_a_backup_gets_everything_again() {
	within_limit(async {
		let dir = TempDir::new().unwrap();
		let (hub, [alice, mut bob]) = devices(&dir, false).await;
		let kept = alice.create_tag("kept").await;
		let deleted = alice.create_tag("deleted").await;
		bob.catch_up(&alice).await;
		let backup = dir.path().join("backup");
		bob.copy_library(&backup).await;

		// Bob gets both changes and confirms them, so Alice's log drops them.
		alice.rename(kept, "new").await;
		alice.delete_tag(deleted).await;
		let own = bob.create_tag("made by bob").await;
		alice.catch_up(&bob).await;
		for _ in 0..2 {
			bob.catch_up(&alice).await;
		}
		assert!(bob.tag(deleted).await.is_none());
		assert_eq!(alice.log().await.len(), 0);

		bob.roll_back(&backup).await;
		assert!(bob.tag(deleted).await.is_some());
		assert!(bob.tag(own).await.is_none());
		hub.take_sent(&bob);
		bob.catch_up(&alice).await;
		assert!(hub.take_sent(&bob).rows > 0, "the log cannot help any more");
		assert_eq!(bob.label(kept).await.as_deref(), Some("new"));
		assert!(bob.tag(deleted).await.is_none());
		assert!(bob.tag(own).await.is_some());

		// Alice still hears of what Bob does now, under numbers his log gave before.
		let later = bob.create_tag("later").await;
		alice.catch_up(&bob).await;
		assert!(alice.tag(later).await.is_some());
	})
	.await;
}

#[tokio::test]
async fn a_log_that_was_started_again_is_read_from_its_start() {
	within_limit(async {
		let dir = TempDir::new().unwrap();
		let (_, [mut alice, bob]) = devices(&dir, false).await;
		for n in 0..5 {
			alice.create_tag(&format!("before {n}")).await;
		}
		bob.catch_up(&alice).await;

		let path = alice.close().await;
		for file in ["sync.db", "sync.db-wal", "sync.db-shm"] {
			let _ = std::fs::remove_file(path.join(file));
		}
		alice.open(&path, false).await;
		let after = alice.create_tag("after").await;
		bob.catch_up(&alice).await;
		assert!(bob.tag(after).await.is_some());
	})
	.await;
}

/// The library folder of 3.20: it asked every peer for what is newer than one clock.
async fn turn_into_3_20(path: &Path, device: Uuid, watermarks: &[(Uuid, HLC)]) {
	let url = format!("sqlite://{}?mode=rw", path.join("sync.db").display());
	let db = sea_orm::Database::connect(&url).await.unwrap();
	db.execute_unprepared(
		"DROP TRIGGER number_shared_change;
		DROP TRIGGER preserve_pruned_clock;
		DROP INDEX idx_shared_changes_seq;
		DROP INDEX idx_shared_changes_pending;
		ALTER TABLE shared_changes DROP COLUMN seq;
		ALTER TABLE shared_changes DROP COLUMN pending;
		ALTER TABLE pruned_record_clocks DROP COLUMN deleted_model;
		DROP TABLE sync_log_state;
		DROP TABLE sync_log_epochs;
		DROP TABLE peer_log_cursors;
		DROP TABLE peer_log_receipts;
		DROP TABLE unknown_models;
		DELETE FROM peer_received_watermarks;
		CREATE TRIGGER preserve_pruned_clock AFTER DELETE ON shared_changes BEGIN
			INSERT INTO pruned_record_clocks (record_uuid, hlc)
			VALUES (OLD.record_uuid, OLD.hlc)
			ON CONFLICT(record_uuid) DO UPDATE SET hlc = excluded.hlc
			WHERE excluded.hlc > pruned_record_clocks.hlc;
		END;",
	)
	.await
	.unwrap();
	for (peer, hlc) in watermarks {
		db.execute_unprepared(&format!(
			"INSERT INTO peer_received_watermarks VALUES
			('{device}', '{peer}', '{hlc}', '2026-12-01T00:00:00Z');
			INSERT INTO peer_acks VALUES ('{peer}', '{hlc}', '2026-12-01T00:00:00Z');"
		))
		.await
		.unwrap();
	}
	db.close().await.unwrap();
}

#[tokio::test]
async fn an_upgraded_library_gets_what_its_old_watermark_skipped() {
	within_limit(async {
		let dir = TempDir::new().unwrap();
		let (hub, [mut alice, bob, carol]) = devices(&dir, false).await;
		hub.disconnect(&alice, &bob);
		let skipped = bob.create_tag("skipped").await;
		carol.create_tag("newer").await;
		alice.catch_up(&carol).await;
		let newest = alice.log().await.pop().unwrap().hlc;

		let path = alice.close().await;
		turn_into_3_20(&path, alice.id, &[(bob.id, newest), (carol.id, newest)]).await;
		let logged = {
			alice.open(&path, false).await;
			alice.log().await.len()
		};
		assert!(logged > 0, "the upgrade keeps the log");
		hub.connect(&alice, &bob);
		hub.take_sent(&alice);
		alice.catch_up(&bob).await;
		alice.catch_up(&carol).await;
		assert!(alice.tag(skipped).await.is_some());
		assert!(hub.take_sent(&alice).rows > 0, "once in full");
		for peer in [&bob, &carol] {
			alice.catch_up(peer).await;
		}
		assert_eq!(hub.take_sent(&alice).rows, 0, "and never again");
	})
	.await;
}

#[tokio::test]
async fn a_change_that_waits_for_another_record_survives_a_restart() {
	within_limit(async {
		let dir = TempDir::new().unwrap();
		let (_, [alice, mut bob]) = devices(&dir, false).await;
		let parent = alice.create_tag("parent").await;
		let parent = alice.tag(parent).await.unwrap();
		let child = alice.create_quiet_tag("child").await;
		let db = alice.library.db().conn();
		let relation = tag_relationship::ActiveModel {
			id: NotSet,
			parent_tag_id: Set(parent.id),
			child_tag_id: Set(child.id),
			relationship_type: Set("parent_child".into()),
			strength: Set(1.0),
			created_at: Set(Timestamp::now()),
			uuid: Set(Uuid::new_v4()),
			version: Set(1),
			updated_at: Set(Timestamp::now()),
		}
		.insert(db)
		.await
		.unwrap();
		alice
			.library
			.sync_model_with_db(&relation, ChangeType::Insert, db)
			.await
			.unwrap();

		bob.catch_up(&alice).await;
		assert_eq!(bob.waiting("tag_relationship").await.len(), 1);
		bob.restart(false).await;
		alice
			.library
			.sync_model(&child, ChangeType::Insert)
			.await
			.unwrap();
		bob.catch_up(&alice).await;
		let arrived = tag_relationship::Entity::find()
			.filter(tag_relationship::Column::Uuid.eq(relation.uuid))
			.one(bob.library.db().conn())
			.await
			.unwrap();
		assert!(arrived.is_some());
		assert!(bob.waiting("tag_relationship").await.is_empty());
	})
	.await;
}

/// The shared messages as 3.20 defines them.
mod v3_20 {
	use serde::{Deserialize, Serialize};
	use uuid::Uuid;
	use wing_core::infra::sync::{SharedChangeEntry, HLC};

	#[derive(Debug, Serialize, Deserialize)]
	pub enum SyncMessage {
		SharedChange {
			library_id: Uuid,
			entry: SharedChangeEntry,
		},
		SharedChangeRequest {
			library_id: Uuid,
			since_hlc: Option<HLC>,
			limit: usize,
		},
		SharedChangeResponse {
			library_id: Uuid,
			entries: Vec<SharedChangeEntry>,
			current_state: Option<serde_json::Value>,
			has_more: bool,
		},
		AckSharedChanges {
			library_id: Uuid,
			from_device: Uuid,
			up_to_hlc: HLC,
		},
	}
}

#[tokio::test]
async fn a_device_on_3_20_reads_this_version_as_before() {
	use v3_20::SyncMessage as Old;
	within_limit(async {
		let dir = TempDir::new().unwrap();
		let (hub, [alice, bob]) = devices(&dir, false).await;
		let library_id = alice.library.id();
		let first = alice.create_tag("first").await;
		let note = future_note("future_note_for_3_20", &alice);
		let log = alice.sync().peer_sync().peer_log().clone();
		assert!(log.keep_unknown(&note).await.unwrap());
		let second = alice.create_tag("second").await;

		// Bob runs 3.20 from here on: his handler is gone, and these are his messages.
		let (handler, hub, bob_id, alice_id) = (
			hub.handler(bob.id, alice.id).unwrap(),
			&hub,
			bob.id,
			alice.id,
		);
		let ask = |message: Old| {
			let handler = handler.clone();
			async move {
				let bytes = serde_json::to_vec(&message).unwrap();
				if !matches!(message, Old::SharedChangeRequest { .. }) {
					handler.handle_request(bob_id, bytes).await.unwrap();
					return None;
				}
				let answer = hub.ask(bob_id, alice_id, &bytes).await.unwrap();
				Some(serde_json::from_slice::<Old>(&answer).unwrap())
			}
		};
		let request = |since_hlc| Old::SharedChangeRequest {
			library_id,
			since_hlc,
			limit: 100,
		};
		let Some(Old::SharedChangeResponse {
			entries,
			current_state,
			has_more,
			..
		}) = ask(request(None)).await
		else {
			panic!("no answer");
		};
		let state = current_state.unwrap();
		assert!(state["tag"].as_array().unwrap().len() >= 2);
		let records: Vec<_> = entries.iter().map(|entry| entry.record_uuid).collect();
		assert!(
			records.ends_with(&[first, second]),
			"in the order of the clocks"
		);
		assert!(!has_more && !records.contains(&note.record_uuid));

		// He acknowledges by clock, and the log drops what he has, but not what waits.
		let last = entries.last().unwrap().hlc;
		let acknowledged = Old::AckSharedChanges {
			library_id,
			from_device: bob.id,
			up_to_hlc: last,
		};
		assert!(ask(acknowledged).await.is_none());
		assert!(alice.log().await.is_empty());
		assert_eq!(alice.waiting("future_note_for_3_20").await.len(), 1);
		let Some(Old::SharedChangeResponse {
			entries,
			current_state,
			..
		}) = ask(request(Some(last))).await
		else {
			panic!("no answer");
		};
		assert!(entries.is_empty() && current_state.is_none());

		// Live changes go both ways.
		let live = SharedChangeEntry {
			hlc: clock_in(&bob, 0),
			model_type: "tag".into(),
			record_uuid: first,
			change_type: ChangeType::Delete,
			data: serde_json::json!({ "uuid": first }),
		};
		let message = Old::SharedChange {
			library_id,
			entry: live.clone(),
		};
		assert!(ask(message).await.is_none());
		assert!(alice.tag(first).await.is_none());
		let ours = SyncMessage::SharedChange {
			library_id,
			entry: live.clone(),
			position: Some(LogPosition {
				epoch: Uuid::new_v4(),
				seq: 1,
				state_seq: 0,
				deletions_after: None,
			}),
		};
		let read = serde_json::from_slice(&serde_json::to_vec(&ours).unwrap()).unwrap();
		assert!(matches!(read, Old::SharedChange { entry, .. } if entry == live));
	})
	.await;
}

#[tokio::test]
async fn this_version_catches_up_with_a_device_on_3_20() {
	within_limit(async {
		let dir = TempDir::new().unwrap();
		let (hub, [alice, mut bob, carol]) = devices(&dir, false).await;
		// Bob is on 3.20. He forgets that he ever knew positions.
		hub.older.lock().unwrap().insert(bob.id);
		for _ in 0..2 {
			for (a, b) in [
				(&alice, &bob),
				(&bob, &alice),
				(&bob, &carol),
				(&carol, &bob),
			] {
				a.catch_up(b).await;
			}
		}

		hub.disconnect(&alice, &bob);
		let offline = bob.create_tag("offline").await;
		let newer = carol.create_tag("newer").await;
		alice.catch_up(&carol).await;
		assert!(alice.tag(newer).await.is_some());
		hub.connect(&alice, &bob);
		hub.take_sent(&alice);
		alice.catch_up(&bob).await;
		assert!(alice.tag(offline).await.is_some());
		let sent = hub.take_sent(&alice);
		assert_eq!((sent.entries, sent.rows), (1, 0));

		// With nothing new, no catch-up sends anything.
		for _ in 0..3 {
			alice.catch_up(&bob).await;
		}
		assert_eq!(hub.take_sent(&alice), Sent::default());

		// An edit that Carol made before that reaches Bob late. His clock cannot say so, but
		// he still has it when Alice reads his whole log.
		hub.disconnect(&alice, &carol);
		hub.disconnect(&bob, &carol);
		carol.rename(newer, "late").await;
		// In the same millisecond the IDs of the two would decide which one is later.
		tokio::time::sleep(Duration::from_millis(5)).await;
		let after = bob.create_tag("after the edit").await;
		alice.catch_up(&bob).await;
		assert!(alice.tag(after).await.is_some());
		hub.connect(&bob, &carol);
		bob.catch_up(&carol).await;
		alice.catch_up(&bob).await;
		assert_eq!(alice.label(newer).await, None);
		let manager = alice.sync().backfill_manager().clone();
		manager.reconcile_with_peer(bob.id).await.unwrap();
		assert_eq!(alice.label(newer).await.as_deref(), Some("late"));

		// A log that is empty after everybody acknowledged it sends no full state either.
		manager.reconcile_with_peer(bob.id).await.unwrap();
		let carols = carol.sync().backfill_manager().clone();
		carols.reconcile_with_peer(bob.id).await.unwrap();
		assert!(bob.log().await.is_empty());
		hub.take_sent(&alice);
		for _ in 0..3 {
			alice.catch_up(&bob).await;
		}
		assert_eq!(hub.take_sent(&alice), Sent::default());

		// After his update Alice reads his log by position, from its start once.
		hub.older.lock().unwrap().clear();
		bob.restart(false).await;
		let updated = bob.create_tag("updated").await;
		alice.catch_up(&bob).await;
		assert!(alice.tag(updated).await.is_some());
		assert!(hub.take_sent(&alice).rows > 0);
		alice.catch_up(&bob).await;
		assert_eq!(hub.take_sent(&alice), Sent::default());
	})
	.await;
}

/// The sync loop of Bob runs in this case, and Alice sends nothing by herself.
#[tokio::test]
async fn a_change_made_offline_arrives_at_the_next_connection() {
	within_limit(async {
		let dir = TempDir::new().unwrap();
		let (hub, [alice, bob]) = devices(&dir, false).await;
		// Before the loop starts, because after its first pass it waits a minute.
		let first = alice.create_tag("first").await;
		bob.sync().start().await.unwrap();
		eventually("the first catch-up of the loop", || async {
			bob.tag(first).await.is_some()
		})
		.await;

		hub.disconnect(&alice, &bob);
		let looked = |hub: &Hub| hub.looked.lock().unwrap()[&bob.id];
		let before = looked(&hub);
		eventually("the loop seeing that Alice is away", || async {
			looked(&hub) > before + 2
		})
		.await;
		let offline = alice.create_tag("offline").await;
		hub.connect(&alice, &bob);
		eventually("the change made offline", || async {
			bob.tag(offline).await.is_some()
		})
		.await;
		bob.sync().stop().await.unwrap();
	})
	.await;
}

/// What the catch-ups of LSYNC-026 cost. Before it, the numbers of the same steps were
/// measured with 3.20; the pull request has both.
#[tokio::test]
async fn a_catch_up_sends_only_what_is_missing() {
	const CHANGES: usize = 40;
	within_limit(async {
		let dir = TempDir::new().unwrap();
		let (hub, [mut alice, bob, carol]) = devices(&dir, true).await;
		let make = |device: &Device, step: &'static str| {
			let names: Vec<_> = (0..CHANGES).map(|n| format!("{step} {n}")).collect();
			let library = device.library.clone();
			let id = device.id;
			async move {
				let tags = TagManager::new(Arc::new(library.db().conn().clone()));
				let mut last = Uuid::nil();
				for name in names {
					let tag = tags.create_tag_entity(name, None, id).await.unwrap();
					library.sync_model(&tag, ChangeType::Insert).await.unwrap();
					last = tag.uuid;
				}
				last
			}
		};
		let mut costs = Vec::new();

		bob.catch_up(&alice).await;
		costs.push(("nothing new", hub.take_sent(&bob)));

		// Live to both, then the usual catch-up.
		let last = make(&alice, "live").await;
		for device in [&bob, &carol] {
			eventually("the last live change", || async {
				device.tag(last).await.is_some()
			})
			.await;
		}
		bob.catch_up(&alice).await;
		costs.push(("live from Alice, Bob asks Alice", hub.take_sent(&bob)));
		bob.catch_up(&carol).await;
		costs.push(("live from Alice, Bob asks Carol", hub.take_sent(&bob)));
		alice.catch_up(&bob).await;
		costs.push(("live from Alice, Alice asks Bob", hub.take_sent(&alice)));
		for (a, b) in [(&alice, &carol), (&carol, &alice), (&carol, &bob)] {
			a.catch_up(b).await;
		}

		// Carol stays away. Bob misses changes and asks again and again.
		for device in [&alice, &bob] {
			hub.disconnect(&carol, device);
		}
		hub.disconnect(&alice, &bob);
		make(&alice, "missed").await;
		alice.restart(true).await;
		hub.connect(&alice, &bob);
		hub.take_sent(&bob);
		bob.catch_up(&alice).await;
		costs.push(("missed by Bob, first catch-up", hub.take_sent(&bob)));
		for _ in 0..5 {
			bob.catch_up(&alice).await;
		}
		costs.push(("missed by Bob, five more", hub.take_sent(&bob)));

		// Carol gets it from Alice too. Bob has it, but not from her.
		hub.connect(&alice, &carol);
		hub.connect(&bob, &carol);
		carol.catch_up(&alice).await;
		for _ in 0..3 {
			bob.catch_up(&carol).await;
		}
		costs.push((
			"known to Bob, Bob asks Carol three times",
			hub.take_sent(&bob),
		));

		for (step, sent) in &costs {
			eprintln!("{step}: {} entries, {} rows", sent.entries, sent.rows);
		}
		let entries: Vec<_> = costs.iter().map(|(_, sent)| sent.entries).collect();
		assert!(costs.iter().all(|(_, sent)| sent.rows == 0), "{costs:?}");
		assert_eq!(
			entries,
			[0, 0, CHANGES, CHANGES, CHANGES + 1, 0, CHANGES + 1],
			"{costs:?}"
		);
	})
	.await;
}

#[tokio::test]
async fn a_page_over_the_frame_limit_arrives_in_parts() {
	within(LARGE_LIMIT, async {
		let dir = TempDir::new().unwrap();
		let (_, [alice, bob]) = devices(&dir, false).await;
		alice.create_tag("small").await;
		let small = alice.log().await.pop().unwrap();
		let text = "x".repeat(MAX_PAGE / 50);
		let mut sent = Vec::new();
		// Together a little more than one answer may take.
		for n in 0..52 {
			let mut large = small.clone();
			large.hlc.counter += 1 + n;
			large.record_uuid = Uuid::new_v4();
			large.data["uuid"] = serde_json::json!(large.record_uuid);
			large.data["canonical_name"] = serde_json::json!(format!("large {n}"));
			large.data["description"] = serde_json::json!(text);
			sent.push(large.record_uuid);
			alice.log_change(large).await;
		}

		bob.catch_up(&alice).await;
		bob.catch_up(&alice).await;
		let received: Vec<Uuid> = tag::Entity::find()
			.select_only()
			.column(tag::Column::Uuid)
			.filter(tag::Column::CanonicalName.starts_with("large "))
			.order_by_asc(tag::Column::Id)
			.into_tuple()
			.all(bob.library.db().conn())
			.await
			.unwrap();
		assert_eq!(received.len(), sent.len(), "every change arrives");
		assert_eq!(received, sent, "in the order of the log");
	})
	.await;
}

#[tokio::test]
async fn a_full_state_over_the_frame_limit_arrives_for_every_cursor() {
	within(LARGE_LIMIT, async {
		let dir = TempDir::new().unwrap();
		let (hub, [alice, bob]) = devices(&dir, false).await;
		// The log dropped what Bob misses, and he comes with his position.
		let dropped = alice.create_tag("dropped").await;
		let log = alice.sync().peer_sync().peer_log().clone();
		let empty = "DELETE FROM shared_changes";
		log.conn().execute_unprepared(empty).await.unwrap();
		bob.catch_up(&alice).await;
		assert!(bob.tag(dropped).await.is_some());
		assert!(hub.take_sent(&bob).rows > 0);

		// Alice ran 3.20 at the last catch-up, so Bob knows a clock of hers and no position.
		// The state is larger than an answer may be.
		let mut last = Uuid::nil();
		for n in 0..52 {
			let tag = alice.create_quiet_tag(&format!("large {n}")).await;
			last = tag.uuid;
			let mut tag: tag::ActiveModel = tag.into();
			tag.description = Set(Some("x".repeat(MAX_PAGE / 50)));
			tag.update(alice.library.db().conn()).await.unwrap();
		}
		let bobs = bob.sync().peer_sync().peer_log().clone();
		bobs.forget_cursor(alice.id).await.unwrap();
		bob.catch_up(&alice).await;
		assert!(bob.tag(last).await.is_some());
		assert!(hub.largest.swap(0, Ordering::Relaxed) < MAX_PAGE / 10);

		// From here on he asks by position again, and gets small answers.
		hub.take_sent(&bob);
		bob.catch_up(&alice).await;
		assert_eq!(hub.take_sent(&bob), Sent::default());
		assert!(hub.largest.load(Ordering::Relaxed) < 10_000);
	})
	.await;
}

#[tokio::test]
async fn a_library_with_a_long_life_of_deletions_catches_up() {
	const GONE: usize = 25_000;
	within_limit(async {
		let dir = TempDir::new().unwrap();
		let (hub, [alice, bob]) = devices(&dir, false).await;
		// Bob has a tag that Alice deleted so long ago that her log forgot it.
		let zombie = bob.create_quiet_tag("zombie").await;
		let clock = clock_in(&alice, 0);
		let gone = (0..GONE - 1).map(|_| Uuid::new_v4()).chain([zombie.uuid]);
		let log = alice.sync().peer_sync().peer_log().clone();
		log.remember_clocks(gone.map(|uuid| (uuid, clock, Some("tag".into()))))
			.await
			.unwrap();
		let after = alice.create_tag("after").await;

		// An incremental catch-up does not carry them.
		bob.catch_up(&alice).await;
		assert!(bob.tag(after).await.is_some());
		assert!(hub.deletions.lock().unwrap().is_empty());

		let manager = bob.sync().backfill_manager().clone();
		let mut events = bob.core.events.subscribe();
		manager.reconcile_with_peer(alice.id).await.unwrap();
		assert!(bob.tag(zombie.uuid).await.is_none());
		// His clients hear of it once for each answer. One event for each record would push
		// out what they still have to read.
		let mut refreshes = 0;
		while let Ok(event) = events.try_recv() {
			match event {
				Event::Refresh => refreshes += 1,
				Event::ResourceDeleted { .. } => panic!("one of many: {event:?}"),
				_ => {}
			}
		}
		assert_eq!(refreshes, 3);
		// In answers of the usual size, 10,000 records each. The first one also has the rows.
		let answers = hub.deletions.lock().unwrap().clone();
		assert_eq!(answers.iter().sum::<usize>(), GONE);
		assert_eq!(answers.len(), 3);
		assert!(answers.iter().all(|deleted| *deleted <= 10_000));
		assert!(hub.largest.load(Ordering::Relaxed) < 4 * 1024 * 1024);

		bob.catch_up(&alice).await;
		assert_eq!(hub.deletions.lock().unwrap().len(), 3, "and only once");
	})
	.await;
}
