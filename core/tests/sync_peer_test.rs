//! Peer sync paths the realtime and backfill suites do not reach.
//!
//! Alice and Bob share a library over the in-memory transport. These tests call the
//! `PeerSync` entry points directly: a device-owned change broadcast by hand, the
//! buffering of own changes while backfilling, and the watermark exchange a device
//! runs when it reconnects to catch up on what it missed.
//!
//! ```bash
//! cargo test -p wing-core --test sync_peer_test
//! ```

mod helpers;

use std::{sync::atomic::Ordering, time::Duration};

use anyhow::{anyhow, Result};
use helpers::{TwoDeviceHarness, TwoDeviceHarnessBuilder};
use sea_orm::{ColumnTrait, EntityTrait, PaginatorTrait, QueryFilter};
use uuid::Uuid;
use wing_core::{
	infra::db::entities,
	service::{
		network::protocol::sync::messages::SyncMessage,
		sync::state::{DeviceSyncState, StateChangeMessage},
	},
};

/// The last state change Alice sent Bob for the entry with this UUID.
async fn last_entry_change(harness: &TwoDeviceHarness, uuid: Uuid) -> Result<StateChangeMessage> {
	let sent = harness
		.transport_alice
		.get_messages_between(harness.device_alice_id, harness.device_bob_id)
		.await;
	let mut found = None;
	for message in sent {
		match message {
			SyncMessage::StateChange {
				model_type,
				record_uuid,
				device_id,
				data,
				timestamp,
				..
			} if model_type == "entry" && record_uuid == uuid => {
				found = Some(StateChangeMessage {
					model_type,
					record_uuid,
					device_id,
					data,
					timestamp,
				});
			}
			SyncMessage::StateBatch {
				model_type,
				device_id,
				records,
				..
			} if model_type == "entry" => {
				for record in records.into_iter().filter(|r| r.uuid == uuid) {
					found = Some(StateChangeMessage {
						model_type: model_type.clone(),
						record_uuid: record.uuid,
						device_id,
						data: record.data,
						timestamp: record.timestamp,
					});
				}
			}
			_ => {}
		}
	}
	found.ok_or_else(|| anyhow!("alice never sent entry {uuid} to bob"))
}

async fn entry_named(
	library: &wing_core::library::Library,
	name: &str,
) -> Result<Option<entities::entry::Model>> {
	Ok(entities::entry::Entity::find()
		.filter(entities::entry::Column::Name.eq(name))
		.one(library.db().conn())
		.await?)
}

async fn count_named_like(library: &wing_core::library::Library, prefix: &str) -> Result<u64> {
	Ok(entities::entry::Entity::find()
		.filter(entities::entry::Column::Name.starts_with(prefix))
		.count(library.db().conn())
		.await?)
}

#[tokio::test]
async fn broadcast_state_change_reaches_bob_and_waits_during_backfill() -> Result<()> {
	let harness = TwoDeviceHarnessBuilder::new("sync_peer_broadcast")
		.await?
		.build()
		.await?;

	let fixture = tempfile::tempdir()?;
	std::fs::write(fixture.path().join("broadcast.txt"), "first")?;
	harness
		.add_and_index_location_alice(fixture.path().to_str().unwrap(), "broadcast")
		.await?;
	harness.wait_for_sync(Duration::from_secs(60)).await?;

	let on_alice = entry_named(&harness.library_alice, "broadcast")
		.await?
		.ok_or_else(|| anyhow!("broadcast.txt missing on alice"))?;
	let uuid = on_alice.uuid.expect("indexed entries have a UUID");
	assert!(entry_named(&harness.library_bob, "broadcast")
		.await?
		.is_some());

	// Send the same entry again under a new name, newer than anything Bob has.
	let mut change = last_entry_change(&harness, uuid).await?;
	change.data["name"] = serde_json::json!("broadcast-renamed");
	change.timestamp = chrono::Utc::now();

	let alice_sync = harness
		.library_alice
		.sync_service()
		.ok_or_else(|| anyhow!("alice has no sync service"))?;
	let peer = alice_sync.peer_sync().clone();
	let metrics = alice_sync.metrics().metrics().clone();
	let sent_before = metrics
		.operations
		.state_changes_broadcast
		.load(Ordering::Relaxed);

	peer.broadcast_state_change(change.clone()).await?;
	assert_eq!(
		metrics
			.operations
			.state_changes_broadcast
			.load(Ordering::Relaxed),
		sent_before + 1
	);

	let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
	loop {
		let renamed = entities::entry::Entity::find()
			.filter(entities::entry::Column::Uuid.eq(uuid))
			.one(harness.library_bob.db().conn())
			.await?
			.map(|entry| entry.name);
		if renamed.as_deref() == Some("broadcast-renamed") {
			break;
		}
		if tokio::time::Instant::now() > deadline {
			anyhow::bail!("bob still names the entry {renamed:?}");
		}
		tokio::time::sleep(Duration::from_millis(100)).await;
	}

	// While Alice backfills, her own changes wait in the buffer instead of going out.
	peer.set_state_for_test(DeviceSyncState::Backfilling {
		peer: harness.device_bob_id,
		progress: 10,
	})
	.await;
	let messages_before = harness
		.transport_alice
		.get_messages_between(harness.device_alice_id, harness.device_bob_id)
		.await
		.len();
	let mut buffered = change.clone();
	buffered.data["name"] = serde_json::json!("broadcast-buffered");
	buffered.timestamp = chrono::Utc::now();
	peer.broadcast_state_change(buffered).await?;

	assert_eq!(
		metrics
			.operations
			.state_changes_broadcast
			.load(Ordering::Relaxed),
		sent_before + 1,
		"a buffered change was counted as broadcast"
	);
	assert_eq!(
		harness
			.transport_alice
			.get_messages_between(harness.device_alice_id, harness.device_bob_id)
			.await
			.len(),
		messages_before,
		"a change was sent while backfilling"
	);
	assert!(peer.state().await.should_buffer());

	peer.set_state_for_test(DeviceSyncState::Ready).await;
	Ok(())
}

#[tokio::test]
async fn watermark_exchange_catches_up_on_missed_changes() -> Result<()> {
	let harness = TwoDeviceHarnessBuilder::new("sync_peer_watermarks")
		.await?
		.build()
		.await?;

	harness
		.transport_alice
		.block_device(harness.device_bob_id)
		.await;
	harness
		.transport_bob
		.block_device(harness.device_alice_id)
		.await;

	let offline = tempfile::tempdir()?;
	for i in 0..6 {
		std::fs::write(
			offline.path().join(format!("missed-{i:02}.txt")),
			format!("missed {i}"),
		)?;
	}
	harness
		.add_and_index_location_alice(offline.path().to_str().unwrap(), "missed")
		.await?;
	assert_eq!(
		count_named_like(&harness.library_alice, "missed-").await?,
		6
	);
	assert_eq!(count_named_like(&harness.library_bob, "missed-").await?, 0);

	harness
		.transport_alice
		.unblock_device(harness.device_bob_id)
		.await;
	harness
		.transport_bob
		.unblock_device(harness.device_alice_id)
		.await;

	// Bob reconnects and compares watermarks; Alice's are newer, so Bob catches up.
	let bob_sync = harness
		.library_bob
		.sync_service()
		.ok_or_else(|| anyhow!("bob has no sync service"))?;
	bob_sync
		.peer_sync()
		.exchange_watermarks_and_catchup(harness.device_alice_id)
		.await?;

	let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
	loop {
		let received = count_named_like(&harness.library_bob, "missed-").await?;
		if received == 6 {
			break;
		}
		if tokio::time::Instant::now() > deadline {
			anyhow::bail!("bob caught up {received} of 6 missed entries");
		}
		tokio::time::sleep(Duration::from_millis(100)).await;
	}

	// The catch-up session ended, so no backfill is reported as active.
	let operations = &bob_sync.metrics().metrics().operations;
	let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
	while operations.active_backfill_sessions.load(Ordering::Relaxed) != 0 {
		assert!(
			tokio::time::Instant::now() < deadline,
			"bob still reports {} active backfill sessions",
			operations.active_backfill_sessions.load(Ordering::Relaxed)
		);
		tokio::time::sleep(Duration::from_millis(50)).await;
	}
	assert!(
		operations
			.backfill_sessions_completed
			.load(Ordering::Relaxed)
			>= 1
	);
	Ok(())
}

#[tokio::test]
async fn shared_log_answers_requests_and_applies_batches_in_clock_order() -> Result<()> {
	let harness = TwoDeviceHarnessBuilder::new("sync_peer_shared_log")
		.await?
		.build()
		.await?;

	// Bob misses Alice's tags while the two are apart.
	harness
		.transport_alice
		.block_device(harness.device_bob_id)
		.await;
	harness
		.transport_bob
		.block_device(harness.device_alice_id)
		.await;

	let mut tags = Vec::new();
	for name in ["Alpha", "Beta", "Gamma"] {
		let created = wing_core::infra::daemon::rpc::RpcServer::execute_json_operation(
			"action:tags.create.input",
			Some(harness.library_alice.id()),
			serde_json::json!({ "canonical_name": name, "aliases": [] }),
			&harness.core_alice,
		)
		.await
		.map_err(anyhow::Error::msg)?;
		tags.push(serde_json::from_value::<Uuid>(created["tag_id"].clone())?);
	}

	let alice_sync = harness
		.library_alice
		.sync_service()
		.ok_or_else(|| anyhow!("alice has no sync service"))?;
	let alice_log = alice_sync.backfill_manager().log_handler().clone();

	assert!(alice_log.handle_shared_request(None, 0).await.is_err());

	let SyncMessage::SharedChangeResponse {
		entries: all,
		current_state,
		has_more,
		..
	} = alice_log.handle_shared_request(None, 10_000).await?
	else {
		anyhow::bail!("unexpected response to a shared change request");
	};
	assert!(!has_more);
	// A request without a watermark also carries the current shared state.
	assert!(current_state.is_some());
	let tag_entries: Vec<_> = all
		.iter()
		.filter(|entry| entry.model_type == "tag" && tags.contains(&entry.record_uuid))
		.cloned()
		.collect();
	assert_eq!(tag_entries.len(), 3);

	// Paging: one row, with more to come, and no state snapshot after a watermark.
	let SyncMessage::SharedChangeResponse {
		entries: first_page,
		has_more,
		..
	} = alice_log.handle_shared_request(None, 1).await?
	else {
		anyhow::bail!("unexpected response to a shared change request");
	};
	assert_eq!(first_page.len(), 1);
	assert!(has_more);
	let SyncMessage::SharedChangeResponse {
		entries: rest,
		current_state,
		..
	} = alice_log
		.handle_shared_request(Some(first_page[0].hlc), 10_000)
		.await?
	else {
		anyhow::bail!("unexpected response to a shared change request");
	};
	assert!(current_state.is_none());
	assert_eq!(rest.len(), all.len() - 1);
	assert!(rest.iter().all(|entry| entry.hlc > first_page[0].hlc));

	// Bob gets the batch newest first and with repeats; it applies in clock order once.
	let mut batch: Vec<_> = tag_entries.iter().rev().cloned().collect();
	batch.extend(tag_entries.iter().cloned());
	let bob_sync = harness
		.library_bob
		.sync_service()
		.ok_or_else(|| anyhow!("bob has no sync service"))?;
	bob_sync
		.backfill_manager()
		.log_handler()
		.handle_shared_batch(batch)
		.await?;

	let mut names: Vec<String> = entities::tag::Entity::find()
		.filter(entities::tag::Column::Uuid.is_in(tags.clone()))
		.all(harness.library_bob.db().conn())
		.await?
		.into_iter()
		.map(|tag| tag.canonical_name)
		.collect();
	names.sort();
	assert_eq!(names, ["Alpha", "Beta", "Gamma"]);

	// The event log answers a peer's request for its sync events.
	let SyncMessage::EventLogResponse {
		responding_device, ..
	} = alice_log
		.handle_event_log_request(
			harness.device_bob_id,
			Some(chrono::Utc::now() - chrono::Duration::hours(1)),
			Some(vec!["state_transition".into(), "not_an_event".into()]),
			None,
			50,
		)
		.await?
	else {
		anyhow::bail!("unexpected response to an event log request");
	};
	assert_eq!(responding_device, harness.device_alice_id);
	Ok(())
}
