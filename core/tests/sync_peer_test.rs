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

use std::{
	collections::HashSet,
	path::Path,
	sync::{atomic::Ordering, Arc, Mutex},
	time::Duration,
};

use anyhow::{anyhow, Result};
use helpers::{TwoDeviceHarness, TwoDeviceHarnessBuilder};
use sea_orm::{ColumnTrait, ConnectionTrait, EntityTrait, PaginatorTrait, QueryFilter};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use uuid::Uuid;
use wing_core::{
	crypto::key_manager::KeyManager,
	device::DeviceManager,
	infra::{
		db::entities,
		sync::{ChangeType, NetworkTransport, PeerLog, SharedChangeEntry, SyncConfig},
	},
	service::{
		network::{
			device::{DeviceInfo, DeviceType, PairingType, SessionKeys},
			protocol::{
				sync::{messages::SyncMessage, SyncProtocolHandler},
				ProtocolHandler,
			},
			utils::identity::NetworkFingerprint,
			DeviceRegistry, NetworkEvent, SilentLogger,
		},
		sync::{
			metrics::snapshot::SyncMetricsSnapshot,
			state::{DeviceSyncState, StateChangeMessage},
			PeerSync, SyncMetricsCollector,
		},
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
	change.timestamp = wing_core::timestamp::Timestamp::now();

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
	buffered.timestamp = wing_core::timestamp::Timestamp::now();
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
	// Bob asks as WingDrive 3.20 does, by clock.
	let bob = harness.device_bob_id;
	let ask = |since, limit| {
		alice_sync
			.peer_sync()
			.answer_shared_request(bob, since, None, limit)
	};

	assert!(ask(None, 0).await.is_err());

	let SyncMessage::SharedChangeResponse {
		entries: all,
		current_state,
		has_more,
		..
	} = ask(None, 10_000).await?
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
	} = ask(None, 1).await?
	else {
		anyhow::bail!("unexpected response to a shared change request");
	};
	assert_eq!(first_page.len(), 1);
	assert!(has_more);
	let SyncMessage::SharedChangeResponse {
		entries: rest,
		current_state,
		..
	} = ask(Some(first_page[0].hlc), 10_000).await?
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
			Some(wing_core::timestamp::Timestamp::now() - ::time::Duration::hours(1)),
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

/// A transport that records what it sends and can be told which partners are
/// connected, unreachable or refusing messages.
#[derive(Default)]
struct RecordingTransport {
	partners: Mutex<Vec<Uuid>>,
	unreachable: Mutex<HashSet<Uuid>>,
	failing: Mutex<HashSet<Uuid>>,
	sent: Mutex<Vec<(Uuid, SyncMessage)>>,
}

impl RecordingTransport {
	fn sent_to(&self, device: Uuid) -> Vec<SyncMessage> {
		self.sent
			.lock()
			.unwrap()
			.iter()
			.filter(|(to, _)| *to == device)
			.map(|(_, message)| message.clone())
			.collect()
	}

	fn sent_count(&self) -> usize {
		self.sent.lock().unwrap().len()
	}
}

#[async_trait::async_trait]
impl NetworkTransport for RecordingTransport {
	async fn send_sync_message(&self, target: Uuid, message: SyncMessage) -> Result<()> {
		if self.failing.lock().unwrap().contains(&target) {
			anyhow::bail!("{target} refused the message");
		}
		self.sent.lock().unwrap().push((target, message));
		Ok(())
	}

	async fn send_sync_request(&self, target: Uuid, _request: SyncMessage) -> Result<SyncMessage> {
		anyhow::bail!("{target} does not answer requests")
	}

	async fn get_connected_sync_partners(
		&self,
		_library_id: Uuid,
		_db: &sea_orm::DatabaseConnection,
	) -> Result<Vec<Uuid>> {
		Ok(self.partners.lock().unwrap().clone())
	}

	async fn is_device_reachable(&self, device: Uuid) -> bool {
		!self.unreachable.lock().unwrap().contains(&device)
	}

	fn transport_name(&self) -> &'static str {
		"RecordingTransport"
	}
}

/// A second `PeerSync` for Bob's library that talks through `transport` and keeps
/// its own sync log in `dir`.
async fn probe(
	harness: &TwoDeviceHarness,
	transport: Arc<RecordingTransport>,
	dir: &Path,
) -> Result<(Arc<PeerSync>, Arc<SyncMetricsCollector>)> {
	let library = &harness.library_bob;
	let peer_log = Arc::new(PeerLog::open(library.id(), harness.device_bob_id, dir).await?);
	let metrics = Arc::new(SyncMetricsCollector::new());
	let peer = PeerSync::new(
		library,
		harness.device_bob_id,
		peer_log,
		transport,
		Arc::new(SyncConfig::default()),
		metrics.clone(),
	)
	.await?;
	Ok((Arc::new(peer), metrics))
}

async fn is_online(library: &wing_core::library::Library, device: Uuid) -> Result<bool> {
	Ok(entities::device::Entity::find()
		.filter(entities::device::Column::Uuid.eq(device))
		.one(library.db().conn())
		.await?
		.ok_or_else(|| anyhow!("device {device} missing"))?
		.is_online)
}

async fn wait_until<F, Fut>(what: &str, mut check: F) -> Result<()>
where
	F: FnMut() -> Fut,
	Fut: std::future::Future<Output = Result<bool>>,
{
	let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
	while !check().await? {
		if tokio::time::Instant::now() > deadline {
			anyhow::bail!("timed out waiting for {what}");
		}
		tokio::time::sleep(Duration::from_millis(20)).await;
	}
	Ok(())
}

#[tokio::test]
async fn connection_events_track_peers_and_start_a_watermark_exchange() -> Result<()> {
	let harness = TwoDeviceHarnessBuilder::new("sync_peer_connection_events")
		.await?
		.build()
		.await?;
	let dir = tempfile::tempdir()?;
	let transport = Arc::new(RecordingTransport::default());
	let (peer, _metrics) = probe(&harness, transport.clone(), dir.path()).await?;
	assert_eq!(peer.transport_name(), "RecordingTransport");
	let (events, receiver) = tokio::sync::broadcast::channel(16);
	peer.set_network_events(receiver).await;
	peer.start().await?;
	// Starting twice does not start a second set of listeners.
	peer.start().await?;

	let alice = harness.device_alice_id;
	let node_id = iroh::SecretKey::generate().public();
	let send = |event| {
		events
			.send(event)
			.map(|_| ())
			.map_err(|_| anyhow!("nobody listens to network events"))
	};

	// Events about other things are ignored.
	send(NetworkEvent::PeerDisconnected { node_id })?;
	send(NetworkEvent::ConnectionEstablished {
		device_id: alice,
		node_id,
	})?;
	wait_until("the watermark exchange request", || async {
		Ok(!transport.sent_to(alice).is_empty())
	})
	.await?;
	match &transport.sent_to(alice)[0] {
		SyncMessage::WatermarkExchangeRequest {
			library_id,
			device_id,
			..
		} => {
			assert_eq!(*library_id, harness.library_bob.id());
			assert_eq!(*device_id, harness.device_bob_id);
		}
		other => panic!("expected a watermark exchange request, got {other:?}"),
	}
	wait_until("alice marked online", || {
		is_online(&harness.library_bob, alice)
	})
	.await?;

	send(NetworkEvent::ConnectionLost {
		device_id: alice,
		node_id,
	})?;
	wait_until("alice marked offline", || async {
		Ok(!is_online(&harness.library_bob, alice).await?)
	})
	.await?;

	// A peer that refuses the exchange is still marked online.
	transport.failing.lock().unwrap().insert(alice);
	send(NetworkEvent::ConnectionEstablished {
		device_id: alice,
		node_id,
	})?;
	wait_until("alice back online", || {
		is_online(&harness.library_bob, alice)
	})
	.await?;
	assert_eq!(transport.sent_to(alice).len(), 1);

	peer.stop().await?;
	peer.stop().await?;
	drop(events);
	Ok(())
}

#[tokio::test]
async fn broadcasts_skip_unreachable_and_failing_partners() -> Result<()> {
	let harness = TwoDeviceHarnessBuilder::new("sync_peer_broadcast_partners")
		.await?
		.build()
		.await?;
	let dir = tempfile::tempdir()?;
	let transport = Arc::new(RecordingTransport::default());
	let (peer, metrics) = probe(&harness, transport.clone(), dir.path()).await?;
	peer.set_state_for_test(DeviceSyncState::Ready).await;
	let operations = &metrics.metrics().operations;

	let (online, refusing, offline) = (Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4());
	*transport.partners.lock().unwrap() = vec![online, refusing, offline];
	transport.failing.lock().unwrap().insert(refusing);
	transport.unreachable.lock().unwrap().insert(offline);

	let tag = Uuid::new_v4();
	peer.broadcast_shared_change(
		"tag".to_string(),
		tag,
		ChangeType::Insert,
		serde_json::json!({ "uuid": tag, "canonical_name": "Probe" }),
	)
	.await?;
	let to_online = transport.sent_to(online);
	assert_eq!(to_online.len(), 1);
	assert!(matches!(
		&to_online[0],
		SyncMessage::SharedChange { entry, .. } if entry.record_uuid == tag && entry.model_type == "tag"
	));
	assert!(transport.sent_to(refusing).is_empty());
	assert!(transport.sent_to(offline).is_empty());
	assert_eq!(
		operations.shared_changes_broadcast.load(Ordering::Relaxed),
		1
	);
	assert_eq!(operations.failed_broadcasts.load(Ordering::Relaxed), 1);
	assert_eq!(
		peer.peer_log().count().await?,
		1,
		"the change is in the log"
	);

	let record = Uuid::new_v4();
	peer.broadcast_state_change(StateChangeMessage {
		model_type: "location".to_string(),
		record_uuid: record,
		device_id: harness.device_bob_id,
		data: serde_json::json!({ "uuid": record }),
		timestamp: wing_core::timestamp::Timestamp::now(),
	})
	.await?;
	assert!(transport.sent_to(online).iter().any(|m| matches!(
		m,
		SyncMessage::StateChange { record_uuid, .. } if *record_uuid == record
	)));
	assert_eq!(
		operations.state_changes_broadcast.load(Ordering::Relaxed),
		1
	);
	assert_eq!(operations.failed_broadcasts.load(Ordering::Relaxed), 2);

	// With every partner unreachable nothing is sent and nothing counts as broadcast.
	*transport.partners.lock().unwrap() = vec![offline];
	let sent = transport.sent_count();
	let change = StateChangeMessage {
		model_type: "location".to_string(),
		record_uuid: Uuid::new_v4(),
		device_id: harness.device_bob_id,
		data: serde_json::json!({}),
		timestamp: wing_core::timestamp::Timestamp::now(),
	};
	peer.broadcast_state_change(change.clone()).await?;
	peer.broadcast_shared_change(
		"tag".to_string(),
		Uuid::new_v4(),
		ChangeType::Update,
		serde_json::json!({}),
	)
	.await?;
	// Without any partner the changes wait for the library's other devices.
	transport.partners.lock().unwrap().clear();
	peer.broadcast_state_change(change.clone()).await?;
	peer.broadcast_shared_change(
		"tag".to_string(),
		Uuid::new_v4(),
		ChangeType::Delete,
		serde_json::json!({}),
	)
	.await?;
	assert_eq!(transport.sent_count(), sent);
	assert_eq!(operations.broadcasts_sent.load(Ordering::Relaxed), 2);
	assert_eq!(peer.peer_log().count().await?, 3);

	// While catching up, own state changes wait instead of going out.
	peer.set_state_for_test(DeviceSyncState::CatchingUp { buffered_count: 0 })
		.await;
	*transport.partners.lock().unwrap() = vec![online];
	peer.broadcast_state_change(change).await?;
	assert_eq!(transport.sent_count(), sent);
	Ok(())
}

#[tokio::test]
async fn watermark_responses_request_what_this_device_is_missing() -> Result<()> {
	let harness = TwoDeviceHarnessBuilder::new("sync_peer_watermark_responses")
		.await?
		.build()
		.await?;
	let dir = tempfile::tempdir()?;
	let transport = Arc::new(RecordingTransport::default());
	let (peer, _metrics) = probe(&harness, transport.clone(), dir.path()).await?;
	let alice = harness.device_alice_id;

	// A fresh log has no watermarks.
	assert_eq!(peer.get_watermarks().await, (None, None));
	assert!(peer.get_all_watermarks_for_peer(alice).await?.is_empty());
	assert!(peer.get_reconciled_at(alice).await?.is_none());

	let peer_clock =
		wing_core::infra::sync::HLC::now(alice, &wing_core::infra::sync::SystemTimeSource);
	// The peer has shared changes and state we never saw. The catch-up fetches both, so
	// without a backfill manager it is skipped instead of failing.
	peer.on_watermark_exchange_response(
		alice,
		Some(wing_core::timestamp::Timestamp::now()),
		Some(peer_clock),
		true,
		true,
	)
	.await?;
	assert!(transport.sent_to(alice).is_empty());

	// Once our watermarks are ahead, nothing is requested.
	let later = wing_core::timestamp::Timestamp::now() + ::time::Duration::hours(1);
	peer.update_resource_watermark(alice, "location", later)
		.await?;
	peer.update_resource_watermark(alice, "entry", later - ::time::Duration::minutes(5))
		.await?;
	peer.set_initial_watermarks(alice, None, Some(peer_clock))
		.await?;
	let (state, shared) = peer.get_watermarks().await;
	assert_eq!(state.map(|t| t.timestamp()), Some(later.timestamp()));
	assert_eq!(shared, Some(peer_clock));
	assert_eq!(peer.get_all_watermarks_for_peer(alice).await?.len(), 2);
	assert_eq!(
		peer.get_resource_watermark(alice, "location")
			.await?
			.map(|t| t.timestamp()),
		Some(later.timestamp())
	);
	peer.set_reconciled_at(alice, later).await?;
	assert_eq!(
		peer.get_reconciled_at(alice).await?.map(|t| t.timestamp()),
		Some(later.timestamp())
	);

	peer.on_watermark_exchange_response(
		alice,
		Some(wing_core::timestamp::Timestamp::now()),
		Some(peer_clock),
		false,
		false,
	)
	.await?;
	peer.set_initial_watermarks(alice, Some("checkpoint".into()), None)
		.await?;
	assert!(transport.sent_to(alice).is_empty());

	// Starting an exchange sends our watermarks; a refused send is an error.
	peer.exchange_watermarks_and_catchup(alice).await?;
	assert!(matches!(
		transport.sent_to(alice).last(),
		Some(SyncMessage::WatermarkExchangeRequest { my_shared_watermark: Some(hlc), .. }) if *hlc == peer_clock
	));
	transport.failing.lock().unwrap().insert(alice);
	assert!(peer.exchange_watermarks_and_catchup(alice).await.is_err());
	Ok(())
}

#[tokio::test]
async fn applying_changes_buffers_deletes_and_reports_failures() -> Result<()> {
	let harness = TwoDeviceHarnessBuilder::new("sync_peer_apply_paths")
		.await?
		.build()
		.await?;
	let dir = tempfile::tempdir()?;
	let transport = Arc::new(RecordingTransport::default());
	let (peer, metrics) = probe(&harness, transport.clone(), dir.path()).await?;
	peer.set_state_for_test(DeviceSyncState::Ready).await;
	let alice = harness.device_alice_id;
	let mut events = harness.library_bob.event_bus().subscribe();

	// A change for a model nobody registered is refused and counted as an error.
	let unknown = StateChangeMessage {
		model_type: "no_such_model".to_string(),
		record_uuid: Uuid::new_v4(),
		device_id: alice,
		data: serde_json::json!({}),
		timestamp: wing_core::timestamp::Timestamp::now(),
	};
	let error = peer
		.on_state_change_received(unknown.clone())
		.await
		.unwrap_err();
	assert!(error.to_string().contains("Unknown model type"), "{error}");
	wait_until("the apply error metric", || async {
		Ok(metrics
			.metrics()
			.errors
			.total_errors
			.load(Ordering::Relaxed)
			>= 1)
	})
	.await?;

	// A deletion of a location announces the deleted resource.
	let gone = Uuid::new_v4();
	peer.apply_state_change(StateChangeMessage {
		model_type: "location".to_string(),
		record_uuid: gone,
		device_id: alice,
		data: wing_core::infra::sync::deletion_state(gone),
		timestamp: wing_core::timestamp::Timestamp::now(),
	})
	.await?;
	let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
	loop {
		let event = tokio::time::timeout_at(deadline, events.recv())
			.await
			.map_err(|_| anyhow!("no deletion event"))??;
		if let wing_core::infra::event::Event::ResourceDeleted {
			resource_type,
			resource_id,
		} = event
		{
			if resource_id == gone {
				assert_eq!(resource_type, "location");
				break;
			}
		}
	}
	assert!(peer
		.get_resource_watermark(alice, "location")
		.await?
		.is_some());

	// While catching up, received changes wait in the buffer and are applied after. A
	// shared one is in the log from the start, so that a crash does not lose it.
	peer.set_state_for_test(DeviceSyncState::CatchingUp { buffered_count: 0 })
		.await;
	let mut last = None;
	let mut shared = |model_type: &str| SharedChangeEntry {
		// Two entries with one clock are the same entry to the log.
		hlc: *last.insert(wing_core::infra::sync::HLC::generate(
			last,
			alice,
			&wing_core::infra::sync::SystemTimeSource,
		)),
		model_type: model_type.to_string(),
		record_uuid: Uuid::new_v4(),
		change_type: ChangeType::Insert,
		data: serde_json::json!({}),
	};
	peer.on_shared_change_received(shared("no_such_model"))
		.await?;
	peer.on_shared_change_received(shared("tag")).await?;
	peer.on_state_change_received(unknown).await?;
	assert_eq!(peer.peer_log().count().await?, 2);
	// None of them can be applied, and the catch-up still finishes. The shared ones wait
	// in the log: one for a version that knows the model, one because its data is broken.
	peer.finish_catch_up(alice, "test").await;
	assert!(peer.state().await.is_ready());
	let mut waiting = peer.peer_log().pending_models().await?;
	waiting.sort();
	assert_eq!(waiting, ["no_such_model", "tag"]);
	assert!(peer.peer_log().get_since(None, None).await?.is_empty());
	assert!(transport.sent_to(alice).is_empty());

	// Acknowledgements from ourselves are ignored; a peer's lets the log prune.
	let own = wing_core::infra::sync::HLC::now(
		harness.device_bob_id,
		&wing_core::infra::sync::SystemTimeSource,
	);
	peer.peer_log()
		.append(SharedChangeEntry {
			hlc: own,
			model_type: "tag".to_string(),
			record_uuid: Uuid::new_v4(),
			change_type: ChangeType::Insert,
			data: serde_json::json!({}),
		})
		.await?;
	peer.on_ack_received(harness.device_bob_id, own).await?;
	assert_eq!(peer.peer_log().count().await?, 3);
	peer.on_ack_received(alice, own).await?;
	assert_eq!(
		peer.peer_log().count().await?,
		2,
		"what waits here is not pruned"
	);
	Ok(())
}

/// A device registry for Bob's handler, in its own directory.
fn device_registry(dir: &Path) -> Result<Arc<tokio::sync::RwLock<DeviceRegistry>>> {
	let key_manager = Arc::new(
		KeyManager::new_with_fallback(dir.to_path_buf(), Some(dir.join("device_key")))
			.map_err(|e| anyhow!("{e}"))?,
	);
	let device_manager = Arc::new(
		DeviceManager::init(&dir.to_path_buf(), key_manager.clone(), None)
			.map_err(|e| anyhow!("{e}"))?,
	);
	Ok(Arc::new(tokio::sync::RwLock::new(DeviceRegistry::new(
		device_manager,
		key_manager,
		Arc::new(SilentLogger),
	))))
}

async fn complete_pairing(
	registry: &tokio::sync::RwLock<DeviceRegistry>,
	device_id: Uuid,
	node: iroh::EndpointId,
) -> Result<()> {
	registry
		.write()
		.await
		.complete_pairing(
			device_id,
			DeviceInfo {
				device_id,
				device_name: "Peer".into(),
				device_slug: "peer".into(),
				device_type: DeviceType::Desktop,
				os_version: "linux".into(),
				app_version: "3.12.0".into(),
				network_fingerprint: NetworkFingerprint {
					node_id: node.to_string(),
					public_key_hash: "hash".into(),
				},
				last_seen: wing_core::timestamp::Timestamp::now(),
			},
			SessionKeys::from_shared_secret(vec![9; 32]),
			None,
			PairingType::Direct,
			None,
			None,
		)
		.await?;
	Ok(())
}

async fn heartbeat_reply(handler: &SyncProtocolHandler, from: Uuid) -> Result<Uuid> {
	match handler
		.handle_sync_message(
			from,
			SyncMessage::Heartbeat {
				library_id: handler.library_id(),
				device_id: from,
				timestamp: wing_core::timestamp::Timestamp::now(),
				state_watermark: None,
				shared_watermark: None,
			},
		)
		.await?
	{
		Some(SyncMessage::Heartbeat { device_id, .. }) => Ok(device_id),
		other => Err(anyhow!("unexpected heartbeat reply {other:?}")),
	}
}

#[tokio::test]
async fn protocol_handler_routes_every_message_to_peer_sync() -> Result<()> {
	let harness = TwoDeviceHarnessBuilder::new("sync_peer_protocol_handler")
		.await?
		.build()
		.await?;
	let (alice, bob) = (harness.device_alice_id, harness.device_bob_id);
	let library_id = harness.library_bob.id();

	let fixture = tempfile::tempdir()?;
	for i in 0..3 {
		std::fs::write(fixture.path().join(format!("handled-{i}.txt")), "data")?;
	}
	harness
		.add_and_index_location_alice(fixture.path().to_str().unwrap(), "handled")
		.await?;
	harness.wait_for_sync(Duration::from_secs(60)).await?;

	let registry_dir = tempfile::tempdir()?;
	let registry = device_registry(registry_dir.path())?;
	let mut handler = SyncProtocolHandler::new(library_id, registry.clone());
	assert_eq!(handler.library_id(), library_id);
	assert_eq!(handler.protocol_name(), "sync");
	assert!(handler
		.as_any()
		.downcast_ref::<SyncProtocolHandler>()
		.is_some());

	// Nothing is handled before the handler knows Bob's peer sync.
	let error = heartbeat_reply(&handler, alice).await.unwrap_err();
	assert!(
		error.to_string().contains("PeerSync not initialized"),
		"{error}"
	);

	let bob_sync = harness
		.library_bob
		.sync_service()
		.ok_or_else(|| anyhow!("bob has no sync service"))?;
	handler.set_peer_sync(bob_sync.peer_sync().clone());

	// Responses for backfill go nowhere without a backfill manager, and event logs fail.
	handler
		.handle_sync_message(
			alice,
			SyncMessage::StateResponse {
				library_id,
				model_type: "entry".into(),
				device_id: alice,
				records: vec![],
				deleted_uuids: vec![],
				checkpoint: None,
				has_more: false,
			},
		)
		.await?;
	handler
		.handle_sync_message(
			alice,
			SyncMessage::SharedChangeResponse {
				library_id,
				entries: vec![],
				current_state: None,
				has_more: false,
				position: None,
				deleted: vec![],
				start_over: false,
			},
		)
		.await?;
	let event_log_request = SyncMessage::EventLogRequest {
		library_id,
		requesting_device: alice,
		since: None,
		event_types: None,
		correlation_id: None,
		limit: 10,
	};
	assert!(handler
		.handle_sync_message(alice, event_log_request.clone())
		.await
		.is_err());

	handler.set_backfill_manager(bob_sync.backfill_manager().clone());
	handler.set_metrics(bob_sync.metrics().clone());
	assert_eq!(heartbeat_reply(&handler, alice).await?, bob);

	// Alice's own records, as backfill would send them, apply on Bob again.
	let alice_sync = harness
		.library_alice
		.sync_service()
		.ok_or_else(|| anyhow!("alice has no sync service"))?;
	let locations = alice_sync
		.peer_sync()
		.get_device_state(vec!["location".into()], Some(alice), None, None, 10)
		.await?;
	let location = locations
		.first()
		.ok_or_else(|| anyhow!("alice has no location"))?;
	let entries = alice_sync
		.peer_sync()
		.get_device_state(vec!["entry".into()], Some(alice), None, None, 100)
		.await?;
	assert!(entries.len() >= 4, "root folder and three files");
	assert!(handler
		.handle_sync_message(
			alice,
			SyncMessage::StateChange {
				library_id,
				model_type: "location".into(),
				record_uuid: location.uuid,
				device_id: alice,
				data: location.data.clone(),
				timestamp: location.timestamp,
			},
		)
		.await?
		.is_none());
	handler
		.handle_sync_message(
			alice,
			SyncMessage::StateBatch {
				library_id,
				model_type: "entry".into(),
				device_id: alice,
				records: entries.clone(),
			},
		)
		.await?;
	assert_eq!(count_named_like(&harness.library_bob, "handled-").await?, 3);
	let refused = handler
		.handle_sync_message(
			alice,
			SyncMessage::StateChange {
				library_id,
				model_type: "no_such_model".into(),
				record_uuid: Uuid::new_v4(),
				device_id: alice,
				data: serde_json::json!({}),
				timestamp: wing_core::timestamp::Timestamp::now(),
			},
		)
		.await
		.unwrap_err();
	assert!(refused.to_string().contains("Failed to apply state change"));
	assert!(handler
		.handle_sync_message(
			alice,
			SyncMessage::StateBatch {
				library_id,
				model_type: "no_such_model".into(),
				device_id: alice,
				records: entries[..1].to_vec(),
			},
		)
		.await
		.is_err());

	// Bob answers state requests about Alice's entries page by page.
	let state_request = |checkpoint: Option<String>, since, batch_size| SyncMessage::StateRequest {
		library_id,
		model_types: vec!["entry".into()],
		device_id: Some(alice),
		since,
		checkpoint,
		batch_size,
	};
	let Some(SyncMessage::StateResponse {
		records: first,
		checkpoint,
		has_more,
		device_id,
		deleted_uuids,
		..
	}) = handler
		.handle_sync_message(alice, state_request(None, None, 2))
		.await?
	else {
		anyhow::bail!("no answer to a state request");
	};
	assert_eq!(first.len(), 2);
	assert!(has_more);
	assert_eq!(device_id, alice);
	assert!(deleted_uuids.is_empty());
	let checkpoint = checkpoint.ok_or_else(|| anyhow!("a partial page has a checkpoint"))?;
	assert!(checkpoint.contains('|'));
	let Some(SyncMessage::StateResponse {
		records: second, ..
	}) = handler
		.handle_sync_message(alice, state_request(Some(checkpoint), None, 2))
		.await?
	else {
		anyhow::bail!("no answer to the second page");
	};
	assert!(second
		.iter()
		.all(|r| first.iter().all(|f| f.uuid != r.uuid)));
	// An unreadable checkpoint starts over; an incremental request also lists deletions.
	let Some(SyncMessage::StateResponse {
		records: restarted,
		checkpoint,
		has_more,
		..
	}) = handler
		.handle_sync_message(
			alice,
			state_request(
				Some("not-a-checkpoint".into()),
				Some(wing_core::timestamp::Timestamp::now() - ::time::Duration::days(1)),
				1000,
			),
		)
		.await?
	else {
		anyhow::bail!("no answer to an incremental request");
	};
	assert!(!has_more);
	assert!(checkpoint.is_none());
	assert!(restarted.len() >= 4);
	let Some(SyncMessage::StateResponse { device_id, .. }) = handler
		.handle_sync_message(
			alice,
			SyncMessage::StateRequest {
				library_id,
				model_types: vec![],
				device_id: None,
				since: Some(wing_core::timestamp::Timestamp::now()),
				checkpoint: None,
				batch_size: 10,
			},
		)
		.await?
	else {
		anyhow::bail!("no answer to an empty request");
	};
	assert_eq!(device_id, alice, "without a device, the requester's state");
	let snapshot = SyncMetricsSnapshot::from_metrics(bob_sync.metrics().metrics()).await;
	assert!(snapshot.data_volume.bytes_sent > 0);

	// Shared changes: Alice's tag reaches Bob one at a time and in batches. The two
	// are kept apart, so Bob's acknowledgement cannot prune Alice's log first.
	harness.transport_alice.block_device(bob).await;
	harness.transport_bob.block_device(alice).await;
	let created = wing_core::infra::daemon::rpc::RpcServer::execute_json_operation(
		"action:tags.create.input",
		Some(harness.library_alice.id()),
		serde_json::json!({ "canonical_name": "Handled", "aliases": [] }),
		&harness.core_alice,
	)
	.await
	.map_err(anyhow::Error::msg)?;
	let tag_id: Uuid = serde_json::from_value(created["tag_id"].clone())?;
	let (alice_entries, _) = alice_sync
		.peer_sync()
		.get_shared_changes(None, 10_000)
		.await?;
	let tag_entries: Vec<_> = alice_entries
		.into_iter()
		.filter(|e| e.record_uuid == tag_id)
		.collect();
	assert!(!tag_entries.is_empty());
	handler
		.handle_sync_message(
			alice,
			SyncMessage::SharedChange {
				library_id,
				entry: tag_entries[0].clone(),
				position: None,
			},
		)
		.await?;
	handler
		.handle_sync_message(
			alice,
			SyncMessage::SharedChangeBatch {
				library_id,
				entries: tag_entries.clone(),
			},
		)
		.await?;
	wait_until("the tag on bob", || async {
		Ok(entities::tag::Entity::find()
			.filter(entities::tag::Column::Uuid.eq(tag_id))
			.one(harness.library_bob.db().conn())
			.await?
			.is_some())
	})
	.await?;
	// A change of a model that Bob does not know is received too: it waits in his log.
	let unknown = SharedChangeEntry {
		hlc: wing_core::infra::sync::HLC::now(alice, &wing_core::infra::sync::SystemTimeSource),
		model_type: "no_such_model".into(),
		record_uuid: Uuid::new_v4(),
		change_type: ChangeType::Insert,
		data: serde_json::json!({}),
	};
	for message in [
		SyncMessage::SharedChange {
			library_id,
			entry: unknown.clone(),
			position: None,
		},
		SyncMessage::SharedChangeBatch {
			library_id,
			entries: vec![unknown.clone()],
		},
	] {
		assert!(handler.handle_sync_message(alice, message).await?.is_none());
	}
	assert_eq!(
		bob_sync
			.peer_sync()
			.peer_log()
			.pending("no_such_model", None, 10)
			.await?,
		[unknown]
	);

	// Bob's log answers shared change requests; a first request carries the full state.
	let Some(SyncMessage::SharedChangeResponse {
		entries: bob_entries,
		current_state,
		..
	}) = handler
		.handle_sync_message(
			alice,
			SyncMessage::SharedChangeRequest {
				library_id,
				since_hlc: None,
				limit: 1000,
				cursor: None,
			},
		)
		.await?
	else {
		anyhow::bail!("no answer to a shared change request");
	};
	let state = current_state.ok_or_else(|| anyhow!("a first request carries the state"))?;
	assert!(state["tag"]
		.as_array()
		.is_some_and(|tags| tags.iter().any(|t| t["uuid"] == serde_json::json!(tag_id))));
	let latest = bob_entries
		.iter()
		.map(|e| e.hlc)
		.max()
		.ok_or_else(|| anyhow!("bob logged the tag"))?;
	let Some(SyncMessage::SharedChangeResponse {
		entries,
		current_state,
		has_more,
		..
	}) = handler
		.handle_sync_message(
			alice,
			SyncMessage::SharedChangeRequest {
				library_id,
				since_hlc: Some(latest),
				limit: 10,
				cursor: None,
			},
		)
		.await?
	else {
		anyhow::bail!("no answer to an incremental shared request");
	};
	assert!(entries.is_empty() && current_state.is_none() && !has_more);
	assert!(handler
		.handle_sync_message(
			alice,
			SyncMessage::SharedChangeRequest {
				library_id,
				since_hlc: None,
				limit: 0,
				cursor: None,
			},
		)
		.await
		.is_err());

	// Acknowledgements and responses without a waiting request are accepted.
	handler
		.handle_sync_message(
			alice,
			SyncMessage::AckSharedChanges {
				library_id,
				from_device: alice,
				up_to_hlc: latest,
			},
		)
		.await?;
	for message in [
		SyncMessage::StateResponse {
			library_id,
			model_type: "entry".into(),
			device_id: alice,
			records: vec![],
			deleted_uuids: vec![],
			checkpoint: None,
			has_more: false,
		},
		SyncMessage::SharedChangeResponse {
			library_id,
			entries: vec![],
			current_state: None,
			has_more: false,
			position: None,
			deleted: vec![],
			start_over: false,
		},
		SyncMessage::EventLogResponse {
			library_id,
			responding_device: alice,
			events: vec![],
		},
		SyncMessage::Error {
			library_id,
			message: "peer gave up".into(),
		},
	] {
		assert!(handler.handle_sync_message(alice, message).await?.is_none());
	}

	// Watermark exchange: Bob tells Alice whether she is behind.
	let exchange = |state, shared| SyncMessage::WatermarkExchangeRequest {
		library_id,
		device_id: alice,
		my_state_watermark: state,
		my_shared_watermark: shared,
	};
	let Some(SyncMessage::WatermarkExchangeResponse {
		device_id,
		needs_state_catchup,
		needs_shared_catchup,
		state_watermark,
		shared_watermark,
		..
	}) = handler
		.handle_sync_message(alice, exchange(None, None))
		.await?
	else {
		anyhow::bail!("no answer to a watermark exchange");
	};
	assert_eq!(device_id, bob);
	assert_eq!(needs_state_catchup, state_watermark.is_some());
	assert_eq!(needs_shared_catchup, shared_watermark.is_some());
	let far_future = wing_core::timestamp::Timestamp::now() + ::time::Duration::days(365);
	let future_clock = wing_core::infra::sync::HLC {
		timestamp: far_future.timestamp_millis() as u64,
		counter: 0,
		device_id: alice,
	};
	let Some(SyncMessage::WatermarkExchangeResponse {
		needs_state_catchup,
		needs_shared_catchup,
		..
	}) = handler
		.handle_sync_message(alice, exchange(Some(far_future), Some(future_clock)))
		.await?
	else {
		anyhow::bail!("no answer to a watermark exchange");
	};
	assert!(!needs_state_catchup && !needs_shared_catchup);
	handler
		.handle_sync_message(
			alice,
			SyncMessage::WatermarkExchangeResponse {
				library_id,
				device_id: alice,
				state_watermark: None,
				shared_watermark: None,
				needs_state_catchup: false,
				needs_shared_catchup: false,
			},
		)
		.await?;

	let Some(SyncMessage::EventLogResponse {
		responding_device, ..
	}) = handler
		.handle_sync_message(alice, event_log_request)
		.await?
	else {
		anyhow::bail!("no answer to an event log request");
	};
	assert_eq!(responding_device, bob);

	// The byte-level entry points decode, answer and reject what they cannot read.
	let heartbeat = serde_json::to_vec(&SyncMessage::Heartbeat {
		library_id,
		device_id: alice,
		timestamp: wing_core::timestamp::Timestamp::now(),
		state_watermark: None,
		shared_watermark: None,
	})?;
	let reply: SyncMessage =
		serde_json::from_slice(&handler.handle_request(alice, heartbeat.clone()).await?)?;
	assert!(matches!(reply, SyncMessage::Heartbeat { device_id, .. } if device_id == bob));
	let silent = serde_json::to_vec(&SyncMessage::Error {
		library_id,
		message: "x".into(),
	})?;
	assert!(handler
		.handle_request(alice, silent.clone())
		.await?
		.is_empty());
	assert!(handler.handle_request(alice, b"{".to_vec()).await.is_err());
	let node = iroh::SecretKey::generate().public();
	handler.handle_response(alice, node, Vec::new()).await?;
	handler.handle_response(alice, node, silent).await?;
	assert!(handler
		.handle_response(alice, node, b"[]".to_vec())
		.await
		.is_err());

	// Streams from unknown nodes are closed without an answer.
	let (reply, _) = stream_exchange(&handler, node, Some(&heartbeat)).await;
	assert!(reply.is_none());
	complete_pairing(&registry, alice, node).await?;
	let (reply, _) = stream_exchange(&handler, node, Some(&heartbeat)).await;
	let reply: SyncMessage = serde_json::from_slice(&reply.ok_or_else(|| anyhow!("no reply"))?)?;
	assert!(matches!(reply, SyncMessage::Heartbeat { device_id, .. } if device_id == bob));
	// A connection test, a cut request and garbage get no answer.
	assert!(stream_exchange(&handler, node, None).await.0.is_none());
	assert!(stream_exchange_raw(&handler, node, &100u32.to_be_bytes())
		.await
		.is_none());
	let mut garbage = 3u32.to_be_bytes().to_vec();
	garbage.extend_from_slice(b"{{{");
	assert!(stream_exchange_raw(&handler, node, &garbage)
		.await
		.is_none());
	let failing = serde_json::to_vec(&SyncMessage::SharedChangeRequest {
		library_id,
		since_hlc: None,
		limit: 0,
		cursor: None,
	})?;
	assert!(stream_exchange(&handler, node, Some(&failing))
		.await
		.0
		.is_none());
	Ok(())
}

/// Sends `request` (length-prefixed) on a fresh stream and returns the reply, if any.
async fn stream_exchange(
	handler: &SyncProtocolHandler,
	node: iroh::EndpointId,
	request: Option<&[u8]>,
) -> (Option<Vec<u8>>, ()) {
	let mut bytes = Vec::new();
	if let Some(request) = request {
		bytes.extend_from_slice(&(request.len() as u32).to_be_bytes());
		bytes.extend_from_slice(request);
	}
	(stream_exchange_raw(handler, node, &bytes).await, ())
}

async fn stream_exchange_raw(
	handler: &SyncProtocolHandler,
	node: iroh::EndpointId,
	bytes: &[u8],
) -> Option<Vec<u8>> {
	let (client, server) = tokio::io::duplex(1 << 20);
	let (server_read, server_write) = tokio::io::split(server);
	let (mut client_read, mut client_write) = tokio::io::split(client);
	client_write.write_all(bytes).await.unwrap();
	client_write.shutdown().await.unwrap();
	drop(client_write);
	handler
		.handle_stream(Box::new(server_write), Box::new(server_read), node)
		.await;
	let mut len = [0u8; 4];
	client_read.read_exact(&mut len).await.ok()?;
	let mut reply = vec![0u8; u32::from_be_bytes(len) as usize];
	client_read.read_exact(&mut reply).await.ok()?;
	Some(reply)
}

/// Sends `request` on a fresh stream and reads the answer while it is written, as one that
/// is larger than the stream holds would block the handler otherwise.
async fn ask(
	handler: &SyncProtocolHandler,
	node: iroh::EndpointId,
	request: &SyncMessage,
) -> Result<SyncMessage> {
	let request = serde_json::to_vec(request)?;
	let (mut client, server) = tokio::io::duplex(1 << 16);
	let (server_read, server_write) = tokio::io::split(server);
	let exchange = async {
		client.write_u32(request.len() as u32).await?;
		client.write_all(&request).await?;
		let mut reply = vec![0u8; client.read_u32().await? as usize];
		client.read_exact(&mut reply).await?;
		Ok::<_, anyhow::Error>(serde_json::from_slice(&reply)?)
	};
	let (answer, ()) = tokio::time::timeout(Duration::from_secs(120), async {
		tokio::join!(
			exchange,
			handler.handle_stream(Box::new(server_write), Box::new(server_read), node)
		)
	})
	.await?;
	answer
}

/// The peer says how many records it wants. A page stays at the largest batch any version
/// asks for, and the rest follows on the next one.
#[tokio::test]
async fn a_peer_that_asks_for_everything_gets_it_in_pages() -> Result<()> {
	const PAGE: usize = 25_000;

	let harness = TwoDeviceHarnessBuilder::new("sync_peer_pages")
		.await?
		.build()
		.await?;
	let (alice, bob) = (harness.device_alice_id, harness.device_bob_id);
	let library = &harness.library_alice;
	let fixture = tempfile::tempdir()?;
	std::fs::write(fixture.path().join("original.txt"), "data")?;
	harness
		.add_and_index_location_alice(fixture.path().to_str().unwrap(), "pages")
		.await?;

	// Entries as the index writes them, all indexed in the same moment.
	library
		.db()
		.conn()
		.execute_unprepared(&format!(
			"WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i <= {PAGE})
			INSERT INTO entries (uuid, name, kind, extension, size, aggregate_size, child_count,
				file_count, created_at, modified_at, accessed_at, indexed_at, parent_id, volume_id)
			SELECT randomblob(16), printf('%0250d', i), kind, extension, size, aggregate_size,
				child_count, file_count, created_at, modified_at, accessed_at, indexed_at, parent_id,
				volume_id
			FROM entries, n WHERE name = 'original'"
		))
		.await?;
	let sync = library
		.sync_service()
		.ok_or_else(|| anyhow!("alice has no sync service"))?;
	// A device that confirmed nothing. Bob confirms changes of the harness at any moment, and
	// the log would then drop the old entries that this test puts into it.
	let nothing = wing_core::infra::sync::HLC {
		timestamp: 0,
		counter: 0,
		device_id: alice,
	};
	sync.peer_sync()
		.peer_log()
		.record_ack(Uuid::new_v4(), nothing)
		.await?;
	sync.peer_sync()
		.peer_log()
		.conn()
		.execute_unprepared(&format!(
			"DELETE FROM shared_changes;
			WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i <= {PAGE})
			INSERT INTO shared_changes (hlc, model_type, record_uuid, change_type, data, created_at)
			SELECT printf('%016x-%016x-{alice}', 1, i), 'tag', '{alice}', 'insert',
				printf('{{\"description\":\"%0500d\"}}', i), '2026-01-01T00:00:00Z'
			FROM n"
		))
		.await?;

	let registry_dir = tempfile::tempdir()?;
	let registry = device_registry(registry_dir.path())?;
	let node = iroh::SecretKey::generate().public();
	complete_pairing(&registry, bob, node).await?;
	let mut handler = SyncProtocolHandler::new(library.id(), registry);
	handler.set_peer_sync(sync.peer_sync().clone());

	let entries = entities::entry::Entity::find()
		.count(library.db().conn())
		.await? as usize;
	assert!(entries > PAGE);
	let mut received = HashSet::new();
	let mut checkpoint = None;
	for expected in [PAGE, entries - PAGE] {
		let answer = ask(
			&handler,
			node,
			&SyncMessage::StateRequest {
				library_id: library.id(),
				model_types: vec!["entry".into()],
				device_id: Some(alice),
				since: None,
				checkpoint: checkpoint.take(),
				batch_size: usize::MAX,
			},
		)
		.await?;
		let SyncMessage::StateResponse {
			records,
			has_more,
			checkpoint: next,
			..
		} = answer
		else {
			anyhow::bail!("no page of entries");
		};
		assert_eq!(records.len(), expected);
		assert_eq!(has_more, expected == PAGE);
		received.extend(records.into_iter().map(|record| record.uuid));
		checkpoint = next;
	}
	assert_eq!(received.len(), entries, "every entry once");

	let mut since = nothing;
	for expected in [PAGE, 1] {
		let answer = ask(
			&handler,
			node,
			&SyncMessage::SharedChangeRequest {
				library_id: library.id(),
				since_hlc: Some(since),
				limit: usize::MAX,
				cursor: None,
			},
		)
		.await?;
		let SyncMessage::SharedChangeResponse {
			entries, has_more, ..
		} = answer
		else {
			anyhow::bail!("no page of changes");
		};
		// The devices of the harness log changes of their own meanwhile.
		let inserted: Vec<_> = entries
			.iter()
			.filter(|entry| entry.hlc.timestamp == 1)
			.collect();
		assert_eq!(inserted.len(), expected);
		assert!(entries.len() <= PAGE);
		assert_eq!(has_more, expected == PAGE);
		since = inserted[expected - 1].hlc;
	}
	assert_eq!(since.counter, PAGE as u64 + 1);
	Ok(())
}

/// Answers requests with a peer's own protocol handler, as the network would
/// deliver them, and records one-way messages.
struct HandlerTransport {
	from: Uuid,
	handler: SyncProtocolHandler,
	refuse: std::sync::atomic::AtomicBool,
	sent: Mutex<Vec<(Uuid, SyncMessage)>>,
}

#[async_trait::async_trait]
impl NetworkTransport for HandlerTransport {
	async fn send_sync_message(&self, target: Uuid, message: SyncMessage) -> Result<()> {
		self.sent.lock().unwrap().push((target, message));
		Ok(())
	}

	async fn send_sync_request(&self, _target: Uuid, request: SyncMessage) -> Result<SyncMessage> {
		if self.refuse.load(Ordering::Relaxed) {
			return Ok(SyncMessage::Error {
				library_id: request.library_id(),
				message: "library not found".into(),
			});
		}
		self.handler
			.handle_sync_message(self.from, request)
			.await?
			.ok_or_else(|| anyhow!("the peer did not answer"))
	}

	async fn get_connected_sync_partners(
		&self,
		_library_id: Uuid,
		_db: &sea_orm::DatabaseConnection,
	) -> Result<Vec<Uuid>> {
		Ok(Vec::new())
	}

	fn transport_name(&self) -> &'static str {
		"HandlerTransport"
	}
}

#[tokio::test]
async fn backfill_and_catch_up_through_the_peer_handler() -> Result<()> {
	let harness = TwoDeviceHarnessBuilder::new("sync_peer_handler_backfill")
		.await?
		.build()
		.await?;
	let (alice, bob) = (harness.device_alice_id, harness.device_bob_id);

	// Bob misses everything Alice does while they are apart.
	harness.transport_alice.block_device(bob).await;
	harness.transport_bob.block_device(alice).await;
	let fixture = tempfile::tempdir()?;
	std::fs::create_dir(fixture.path().join("inner"))?;
	for i in 0..4 {
		std::fs::write(fixture.path().join(format!("backfilled-{i}.txt")), "data")?;
	}
	std::fs::write(
		fixture.path().join("inner").join("backfilled-deep.txt"),
		"deep",
	)?;
	harness
		.add_and_index_location_alice(fixture.path().to_str().unwrap(), "backfilled")
		.await?;
	let mut tags = Vec::new();
	for name in ["North", "South"] {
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
	assert_eq!(
		count_named_like(&harness.library_bob, "backfilled-").await?,
		0
	);

	// Alice's handler answers Bob's requests.
	let alice_sync = harness
		.library_alice
		.sync_service()
		.ok_or_else(|| anyhow!("alice has no sync service"))?;
	let registry_dir = tempfile::tempdir()?;
	let mut handler = SyncProtocolHandler::new(
		harness.library_alice.id(),
		device_registry(registry_dir.path())?,
	);
	handler.set_peer_sync(alice_sync.peer_sync().clone());
	handler.set_backfill_manager(alice_sync.backfill_manager().clone());
	handler.set_metrics(alice_sync.metrics().clone());
	let transport = Arc::new(HandlerTransport {
		from: bob,
		handler,
		refuse: std::sync::atomic::AtomicBool::new(false),
		sent: Mutex::new(Vec::new()),
	});

	// Bob's probe starts from an empty sync log, so it backfills in full.
	let library = &harness.library_bob;
	let dir = tempfile::tempdir()?;
	let peer_log = Arc::new(PeerLog::open(library.id(), bob, dir.path()).await?);
	let metrics = Arc::new(SyncMetricsCollector::new());
	let event_logger = Arc::new(wing_core::infra::sync::SyncEventLogger::new(
		library.id(),
		bob,
		Arc::new(peer_log.conn().clone()),
	));
	metrics.set_event_logger(event_logger.clone()).await;
	let config = Arc::new(SyncConfig::default());
	let peer = Arc::new(
		PeerSync::new(
			library,
			bob,
			peer_log.clone(),
			transport.clone(),
			config.clone(),
			metrics.clone(),
		)
		.await?,
	);
	assert!(!peer.state().await.is_ready());
	let log_handler = Arc::new(wing_core::service::sync::LogSyncHandler::new(
		library.id(),
		library.db().clone(),
		peer.clone(),
	));
	let backfill = Arc::new(wing_core::service::sync::BackfillManager::new(
		library.id(),
		bob,
		peer.clone(),
		log_handler,
		config,
		metrics.clone(),
		Arc::new(wing_core::infra::sync::BatchAggregator::new(
			bob,
			event_logger,
			wing_core::infra::sync::BatchAggregatorConfig::default(),
		)),
	));
	peer.set_backfill_manager(Arc::downgrade(&backfill)).await;

	let alice_peer = wing_core::service::sync::state::PeerInfo {
		device_id: alice,
		is_online: true,
		latency_ms: 5.0,
		has_complete_state: true,
		active_syncs: 0,
	};
	assert!(backfill.start_backfill(vec![]).await.is_err());
	let outcome = backfill.start_backfill(vec![alice_peer.clone()]).await?;
	assert!(matches!(
		outcome,
		wing_core::service::sync::BackfillOutcome::Completed
	));
	assert!(peer.state().await.is_ready());
	// The log remembers the finished backfill: a restarted peer sync starts Ready.
	let restarted = PeerSync::new(
		library,
		bob,
		peer_log.clone(),
		transport.clone(),
		Arc::new(SyncConfig::default()),
		Arc::new(SyncMetricsCollector::new()),
	)
	.await?;
	assert!(restarted.state().await.is_ready());
	assert_eq!(count_named_like(library, "backfilled-").await?, 5);
	for tag in &tags {
		assert!(
			entities::tag::Entity::find()
				.filter(entities::tag::Column::Uuid.eq(*tag))
				.one(library.db().conn())
				.await?
				.is_some(),
			"tag {tag} came with the shared snapshot"
		);
	}
	let (state_watermark, _) = peer.get_watermarks().await;
	assert!(state_watermark.is_some());
	// Once Ready, another backfill is skipped.
	assert!(matches!(
		backfill.start_backfill(vec![alice_peer]).await?,
		wing_core::service::sync::BackfillOutcome::Skipped
	));

	// Catch-ups: from the start, after a recent watermark, and after an old one.
	// Each asks Alice again and changes nothing.
	backfill.catch_up_from_peer(alice, None).await?;
	let recent = wing_core::timestamp::Timestamp::now() - ::time::Duration::minutes(1);
	backfill.catch_up_from_peer(alice, Some(recent)).await?;
	// An old watermark alone forces no full comparison: the peer may have had
	// nothing new for that model since the last one.
	let old = wing_core::timestamp::Timestamp::now() - ::time::Duration::days(3650);
	let reconciled = peer.get_reconciled_at(alice).await?;
	assert!(reconciled.is_some());
	backfill.catch_up_from_peer(alice, Some(old)).await?;
	assert_eq!(peer.get_reconciled_at(alice).await?, reconciled);
	// Without a recent full comparison either, it does.
	peer.set_reconciled_at(alice, old).await?;
	backfill.catch_up_from_peer(alice, Some(old)).await?;
	assert!(peer.get_reconciled_at(alice).await? >= reconciled);
	backfill.reconcile_with_peer(alice).await?;
	assert!(peer.get_reconciled_at(alice).await?.is_some());
	assert_eq!(count_named_like(library, "backfilled-").await?, 5);
	backfill.on_peer_disconnected(alice).await?;

	// A peer that answers with an error fails the catch-up instead of looking empty.
	transport.refuse.store(true, Ordering::Relaxed);
	let error = backfill.catch_up_from_peer(alice, None).await.unwrap_err();
	assert!(
		error.to_string().contains("refused the sync request"),
		"{error}"
	);
	assert_eq!(
		backfill
			.metrics()
			.metrics()
			.operations
			.active_backfill_sessions
			.load(Ordering::Relaxed),
		0
	);
	Ok(())
}
