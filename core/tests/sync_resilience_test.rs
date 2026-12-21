//! Sync resilience coverage: disconnect/reconnect convergence and idempotent replay.

mod helpers;

use helpers::TwoDeviceHarnessBuilder;
use sea_orm::{ColumnTrait, EntityTrait, PaginatorTrait, QueryFilter};
use tokio::time::Duration;
use wing_core::infra::db::entities;

#[tokio::test]
async fn disconnect_then_reconnect_converges_after_backlog() -> anyhow::Result<()> {
	let harness = TwoDeviceHarnessBuilder::new("sync_disconnect_reconnect")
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
	for i in 0..12 {
		std::fs::write(
			offline.path().join(format!("offline-{i:02}.txt")),
			format!("offline-{i}"),
		)?;
	}
	harness
		.add_and_index_location_alice(offline.path().to_str().unwrap(), "offline")
		.await?;

	let err = harness
		.wait_for_sync(Duration::from_secs(5))
		.await
		.expect_err("sync should not complete while peers are disconnected");
	assert!(
		err.to_string().to_lowercase().contains("timeout"),
		"unexpected error: {err}"
	);

	harness
		.transport_alice
		.unblock_device(harness.device_bob_id)
		.await;
	harness
		.transport_bob
		.unblock_device(harness.device_alice_id)
		.await;

	// Unblocking the mock transport does not emit the production reconnect event.
	harness
		.library_bob
		.sync_service()
		.ok_or_else(|| anyhow::anyhow!("Bob has no sync service"))?
		.peer_sync()
		.exchange_watermarks_and_catchup(harness.device_alice_id)
		.await?;
	harness.wait_for_sync(Duration::from_secs(60)).await?;
	let offline_count = entities::entry::Entity::find()
		.filter(entities::entry::Column::Name.starts_with("offline-"))
		.count(harness.library_bob.db().conn())
		.await?;
	assert_eq!(offline_count, 12);

	let online = tempfile::tempdir()?;
	for i in 0..8 {
		std::fs::write(
			online.path().join(format!("online-{i:02}.txt")),
			format!("online-{i}"),
		)?;
	}
	harness
		.add_and_index_location_alice(online.path().to_str().unwrap(), "online")
		.await?;
	harness.wait_for_sync(Duration::from_secs(60)).await?;

	let bob_online_files = entities::entry::Entity::find()
		.filter(entities::entry::Column::Name.starts_with("online-"))
		.count(harness.library_bob.db().conn())
		.await?;
	assert_eq!(bob_online_files, 8);

	Ok(())
}

// Entries are device-owned, so peers exchange them as state changes. Replaying the
// exact record Alice sent, twice, must leave Bob with one row and no new entries.
#[tokio::test]
async fn state_change_replay_is_idempotent() -> anyhow::Result<()> {
	use wing_core::service::{
		network::protocol::sync::messages::SyncMessage, sync::state::StateChangeMessage,
	};

	let harness = TwoDeviceHarnessBuilder::new("sync_idempotent_replay")
		.await?
		.build()
		.await?;

	let fixture = tempfile::tempdir()?;
	std::fs::write(fixture.path().join("replay.txt"), "hello")?;
	harness
		.add_and_index_location_alice(fixture.path().to_str().unwrap(), "replay")
		.await?;
	harness.wait_for_sync(Duration::from_secs(30)).await?;

	// Entries store the stem and the extension apart.
	let entry = entities::entry::Entity::find()
		.filter(entities::entry::Column::Name.eq("replay"))
		.filter(entities::entry::Column::Extension.eq("txt"))
		.one(harness.library_bob.db().conn())
		.await?
		.ok_or_else(|| anyhow::anyhow!("replay.txt missing on bob"))?;
	let entry_uuid = entry.uuid.expect("indexed entries have a UUID");

	let sent = harness
		.transport_alice
		.get_messages_between(harness.device_alice_id, harness.device_bob_id)
		.await;
	let mut replays: Vec<StateChangeMessage> = Vec::new();
	for message in sent {
		match message {
			SyncMessage::StateChange {
				model_type,
				record_uuid,
				device_id,
				data,
				timestamp,
				..
			} if model_type == "entry" && record_uuid == entry_uuid => {
				replays.push(StateChangeMessage {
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
				for record in records.into_iter().filter(|r| r.uuid == entry_uuid) {
					replays.push(StateChangeMessage {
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
	let last = replays
		.pop()
		.ok_or_else(|| anyhow::anyhow!("alice never sent replay.txt to bob"))?;

	let count_before = entities::entry::Entity::find()
		.count(harness.library_bob.db().conn())
		.await?;

	let peer = harness
		.library_bob
		.sync_service()
		.ok_or_else(|| anyhow::anyhow!("bob has no sync service"))?
		.peer_sync()
		.clone();
	for _ in 0..2 {
		peer.apply_state_change(last.clone()).await?;
	}

	let count_after = entities::entry::Entity::find()
		.count(harness.library_bob.db().conn())
		.await?;
	assert_eq!(count_before, count_after);

	let replayed = entities::entry::Entity::find()
		.filter(entities::entry::Column::Uuid.eq(entry_uuid))
		.all(harness.library_bob.db().conn())
		.await?;
	assert_eq!(replayed.len(), 1);
	assert_eq!(replayed[0].content_id.is_some(), entry.content_id.is_some());
	assert_eq!(replayed[0].parent_id, entry.parent_id);

	Ok(())
}
