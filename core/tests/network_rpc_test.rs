//! Networking actions and queries driven through the daemon's RPC entry point.
//!
//! Each case starts isolated cores with networking on and calls the `network.*`
//! operations through `RpcServer::execute_json_operation`, the path the desktop app,
//! `wing` and the web UI take. The pairing case pairs two cores in this process over
//! the local network, then discovers, shares and revokes through that pairing.
//!
//! ```bash
//! cargo test -p wing-core --test network_rpc_test -- --test-threads=1
//! ```

#[macro_use]
#[path = "helpers/erased_job.rs"]
mod erased_job;

use std::{
	sync::{
		atomic::{AtomicUsize, Ordering},
		Arc,
	},
	time::Duration,
};

use anyhow::{anyhow, Result};
use serde_json::{json, Value};
use tempfile::TempDir;
use uuid::Uuid;
use wing_core::{
	domain::addressing::WingPath,
	infra::{
		daemon::rpc::RpcServer,
		job::{
			context::JobContext,
			error::JobResult,
			output::JobOutput,
			traits::{DynJob, Job, JobHandler},
			types::JobStatus,
		},
		sync::NetworkTransport,
	},
	library::SharingPolicy,
	ops::files::delete::{strategy::FileDeleteMessage, DeleteMode},
	service::network::{
		device::{DeviceInfo, DeviceType, PairingType, SessionKeys},
		protocol::{
			sync::messages::SyncMessage, FileDeleteProtocolHandler, MessagingProtocolHandler,
			ProtocolHandler,
		},
		utils::identity::NetworkFingerprint,
	},
	Core,
};

struct Node {
	core: Arc<Core>,
	_dir: TempDir,
}

async fn node(name: &str) -> Result<Node> {
	let dir = TempDir::new()?;
	let core = Core::new(dir.path().to_path_buf())
		.await
		.map_err(|e| anyhow!(e.to_string()))?;
	core.device
		.set_name(name.to_string())
		.map_err(|e| anyhow!(e.to_string()))?;
	assert!(
		core.networking().is_some(),
		"networking starts with the core"
	);
	Ok(Node {
		core: Arc::new(core),
		_dir: dir,
	})
}

async fn rpc(core: &Arc<Core>, method: &str, payload: Value) -> Result<Value> {
	RpcServer::execute_json_operation(method, None, payload, core)
		.await
		.map_err(anyhow::Error::msg)
}

async fn rpc_error(core: &Arc<Core>, method: &str, payload: Value) -> String {
	match rpc(core, method, payload).await {
		Ok(output) => panic!("{method} succeeded with {output}"),
		Err(error) => error.to_string(),
	}
}

fn session_ids(status: &Value) -> Vec<Uuid> {
	status["sessions"]
		.as_array()
		.unwrap()
		.iter()
		.map(|s| serde_json::from_value(s["id"].clone()).unwrap())
		.collect()
}

fn stranger_info(device_id: Uuid) -> DeviceInfo {
	DeviceInfo {
		device_id,
		device_name: "Offline Laptop".to_string(),
		device_slug: "offline-laptop".to_string(),
		device_type: DeviceType::Laptop,
		os_version: "linux".to_string(),
		app_version: "3.9.0".to_string(),
		network_fingerprint: NetworkFingerprint {
			node_id: iroh::SecretKey::generate().public().to_string(),
			public_key_hash: "hash".to_string(),
		},
		last_seen: wing_core::timestamp::Timestamp::now(),
	}
}

#[tokio::test]
async fn pairing_sessions_are_listed_and_cancelled() -> Result<()> {
	let alice = node("Alice").await?;
	let core = &alice.core;

	let status = rpc(core, "query:network.status", Value::Null).await?;
	assert_eq!(status["running"], true);
	assert_eq!(
		status["node_id"].as_str().unwrap(),
		core.networking().unwrap().node_id().to_string()
	);
	assert_eq!(status["paired_devices"], 0);
	assert_eq!(status["connected_devices"], 0);

	let devices = rpc(core, "query:network.devices.list", json!({})).await?;
	assert_eq!(devices["total"], 0);

	let generated = rpc(core, "action:network.pair.generate.input", json!({})).await?;
	let code = generated["code"].as_str().unwrap();
	assert_eq!(code.split_whitespace().count(), 12);
	let session_id: Uuid = serde_json::from_value(generated["session_id"].clone())?;
	let qr: Value = serde_json::from_str(generated["qr_json"].as_str().unwrap())?;
	assert_eq!(qr["words"], code);
	assert_eq!(qr["node_id"], generated["node_id"]);

	let status = rpc(core, "query:network.pair.status", Value::Null).await?;
	assert_eq!(session_ids(&status), vec![session_id]);
	assert_eq!(status["sessions"][0]["state"], "WaitingForConnection");

	// No vouching session exists until a pairing completes.
	let vouching = rpc(
		core,
		"query:network.pair.vouching_session",
		json!({ "session_id": session_id }),
	)
	.await?;
	assert!(vouching["session"].is_null());
	let error = rpc_error(
		core,
		"action:network.pair.vouch.input",
		json!({ "session_id": session_id, "target_device_ids": [] }),
	)
	.await;
	assert!(error.contains("not completed"), "{error}");
	// The confirm action reports a refusal in its output instead of failing.
	let confirmed = rpc(
		core,
		"action:network.pair.confirmProxy.input",
		json!({ "session_id": session_id, "accepted": true }),
	)
	.await?;
	assert_eq!(confirmed["success"], false);
	assert!(confirmed["error"]
		.as_str()
		.unwrap()
		.contains("No pending proxy confirmation"));

	let cancelled = rpc(
		core,
		"action:network.pair.cancel.input",
		json!({ "session_id": session_id }),
	)
	.await?;
	assert_eq!(cancelled["cancelled"], true);
	let status = rpc(core, "query:network.pair.status", Value::Null).await?;
	assert!(session_ids(&status).is_empty());

	// Networking starts with the core, so the start action only confirms it.
	let started = rpc(core, "action:network.start.input", json!({})).await?;
	assert_eq!(started["started"], true);
	Ok(())
}

#[tokio::test]
async fn malformed_pairing_codes_are_refused() -> Result<()> {
	let alice = node("Alice").await?;
	let core = &alice.core;
	for (code, node_id, expected) in [
		(
			"one two three",
			None,
			"A code has 12 words, and this one has 3",
		),
		("{ not json", None, "Invalid QR code"),
		(r#"{"version":2}"#, None, "Invalid QR code"),
		(
			"legal winner thank year wave sausage worth useful legal winner thank yellow",
			Some("not-a-node"),
			"Invalid node ID",
		),
	] {
		let error = rpc_error(
			core,
			"action:network.pair.join.input",
			json!({ "code": code, "node_id": node_id }),
		)
		.await;
		assert!(error.contains(expected), "{code}: {error}");
	}
	let status = rpc(core, "query:network.pair.status", Value::Null).await?;
	assert!(session_ids(&status).is_empty());
	Ok(())
}

#[tokio::test]
async fn an_unreachable_paired_device_is_listed_refused_and_revoked() -> Result<()> {
	let alice = node("Alice").await?;
	let core = &alice.core;
	let net = core.networking().unwrap();
	let device_id = Uuid::new_v4();
	net.device_registry()
		.write()
		.await
		.complete_pairing(
			device_id,
			stranger_info(device_id),
			SessionKeys::from_shared_secret(vec![5; 32]),
			None,
			PairingType::Direct,
			None,
			None,
		)
		.await?;

	let devices = rpc(core, "query:network.devices.list", json!({})).await?;
	assert_eq!(devices["total"], 1);
	assert_eq!(devices["connected"], 0);
	assert_eq!(devices["devices"][0]["name"], "Offline Laptop");
	assert_eq!(devices["devices"][0]["isConnected"], false);
	let connected = rpc(
		core,
		"query:network.devices.list",
		json!({ "connectedOnly": true }),
	)
	.await?;
	assert_eq!(connected["total"], 0);
	let status = rpc(core, "query:network.status", Value::Null).await?;
	assert_eq!(status["paired_devices"], 1);

	// Unknown devices are refused before anything is sent.
	let unknown = Uuid::new_v4();
	let error = rpc_error(
		core,
		"query:network.sync_setup.discover",
		json!({ "deviceId": unknown }),
	)
	.await;
	assert!(error.contains("Device not found"), "{error}");

	let library = core
		.libraries
		.create_library("Notes".to_string(), None, core.context.clone())
		.await?;
	let local_device = core.device.device_id()?;
	let setup = |remote: Uuid, action: Value| {
		json!({
			"localDeviceId": local_device,
			"remoteDeviceId": remote,
			"localLibraryId": library.id(),
			"remoteLibraryId": null,
			"action": action,
			"leaderDeviceId": local_device,
		})
	};
	let error = rpc_error(
		core,
		"action:network.sync_setup.input",
		setup(
			unknown,
			json!({ "type": "shareLocalLibrary", "libraryName": "Notes" }),
		),
	)
	.await;
	assert!(!error.is_empty());
	let error = rpc_error(
		core,
		"action:network.sync_setup.input",
		setup(
			device_id,
			json!({
				"type": "mergeLibraries",
				"localLibraryId": library.id(),
				"remoteLibraryId": Uuid::new_v4(),
				"mergedName": "Both",
			}),
		),
	)
	.await;
	assert!(!error.is_empty());

	// The sharing policy answers before the other device is asked.
	library
		.update_config(|config| config.settings.sharing = Some(SharingPolicy::Off))
		.await?;
	let error = rpc_error(
		core,
		"action:network.sync_setup.input",
		setup(
			device_id,
			json!({ "type": "shareLocalLibrary", "libraryName": "Notes" }),
		),
	)
	.await;
	assert!(error.contains("\"Notes\" is \"off\""), "{error}");

	// Revoking an unreachable device still forgets it locally.
	let revoked = tokio::time::timeout(
		Duration::from_secs(30),
		rpc(
			core,
			"action:network.device.revoke.input",
			json!({ "device_id": device_id, "remove_from_library": true }),
		),
	)
	.await??;
	assert_eq!(revoked["revoked"], true);
	assert_eq!(revoked["peer_notified"], false);
	let devices = rpc(core, "query:network.devices.list", json!({})).await?;
	assert_eq!(devices["total"], 0);
	assert!(net
		.device_registry()
		.read()
		.await
		.get_persisted_device(device_id)
		.await?
		.is_none());

	// Wingdrop has nothing pending and refuses unknown drops.
	let pending = rpc(core, "query:network.wingdrop.pending", Value::Null).await?;
	assert_eq!(pending, json!([]));
	let drop_id = Uuid::new_v4();
	rpc_error(
		core,
		"action:network.wingdrop.respond.input",
		json!({ "drop_id": drop_id, "accept": true }),
	)
	.await;
	let cancelled = rpc(
		core,
		"action:network.wingdrop.cancel.input",
		json!({ "drop_id": drop_id }),
	)
	.await?;
	assert_eq!(cancelled["cancelled"], false);
	Ok(())
}

async fn library_has_device(library: &wing_core::library::Library, device: Uuid) -> Result<bool> {
	use sea_orm::{ColumnTrait, EntityTrait, QueryFilter};
	use wing_core::infra::db::entities;
	Ok(entities::device::Entity::find()
		.filter(entities::device::Column::Uuid.eq(device))
		.one(library.db().conn())
		.await?
		.is_some())
}

async fn wait_for_paired(core: &Arc<Core>, device_id: Uuid) -> Result<Value> {
	let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
	loop {
		let devices = rpc(core, "query:network.devices.list", json!({})).await?;
		let found = devices["devices"]
			.as_array()
			.unwrap()
			.iter()
			.find(|d| d["id"] == json!(device_id))
			.cloned();
		if let Some(device) = found {
			return Ok(device);
		}
		if tokio::time::Instant::now() > deadline {
			return Err(anyhow!("{device_id} never appeared in {devices}"));
		}
		tokio::time::sleep(Duration::from_millis(200)).await;
	}
}

#[tokio::test]
async fn two_cores_pair_discover_libraries_and_revoke() -> Result<()> {
	let alice = node("Alice").await?;
	// Library rows record the process-wide current device, so Alice creates hers
	// before Bob's core takes that slot.
	let shared = alice
		.core
		.libraries
		.create_library("Shared Notes".to_string(), None, alice.core.context.clone())
		.await?;
	let journal = alice
		.core
		.libraries
		.create_library("Journal".to_string(), None, alice.core.context.clone())
		.await?;
	let bob = node("Bob").await?;
	let alice_id = alice.core.device.device_id()?;
	let bob_id = bob.core.device.device_id()?;

	let generated = rpc(&alice.core, "action:network.pair.generate.input", json!({})).await?;
	let joined = tokio::time::timeout(
		Duration::from_secs(90),
		rpc(
			&bob.core,
			"action:network.pair.join.input",
			json!({ "code": generated["qr_json"], "node_id": null }),
		),
	)
	.await??;
	assert_eq!(joined["paired_device_id"], json!(alice_id));
	assert_eq!(joined["device_name"], "Alice");

	let bob_on_alice = wait_for_paired(&alice.core, bob_id).await?;
	assert_eq!(bob_on_alice["name"], "Bob");
	wait_for_paired(&bob.core, alice_id).await?;
	for (core, peer) in [(&alice.core, bob_id), (&bob.core, alice_id)] {
		let stored = core
			.networking()
			.unwrap()
			.device_registry()
			.read()
			.await
			.get_persisted_device(peer)
			.await?
			.expect("the pairing is persisted");
		assert!(matches!(stored.pairing_type, PairingType::Direct));
	}

	// The initiator opened a vouching session for Bob.
	let session_id = generated["session_id"].clone();
	let vouching = rpc(
		&alice.core,
		"query:network.pair.vouching_session",
		json!({ "session_id": session_id }),
	)
	.await?;
	assert_eq!(vouching["session"]["vouchee_device_id"], json!(bob_id));
	let vouched = rpc(
		&alice.core,
		"action:network.pair.vouch.input",
		json!({ "session_id": session_id, "target_device_ids": [] }),
	)
	.await?;
	assert_eq!(vouched["success"], true);
	assert_eq!(vouched["pending_count"], 0);

	let discover = || async {
		tokio::time::timeout(
			Duration::from_secs(30),
			rpc(
				&bob.core,
				"query:network.sync_setup.discover",
				json!({ "deviceId": alice_id }),
			),
		)
		.await?
	};
	// Being paired shows nothing. Alice says what Bob may see.
	assert_eq!(discover().await?["libraries"], json!([]));
	rpc(
		&alice.core,
		"action:access.set_device.input",
		json!({
			"device_id": bob_id,
			"choice": { "type": "everything", "role": "editor" },
		}),
	)
	.await?;
	let discovered = discover().await?;
	assert_eq!(discovered["deviceId"], json!(alice_id));
	assert_eq!(discovered["deviceName"], "Alice");
	assert_eq!(discovered["isOnline"], true);
	let names: Vec<_> = discovered["libraries"]
		.as_array()
		.unwrap()
		.iter()
		.map(|l| l["name"].as_str().unwrap().to_string())
		.collect();
	assert!(names.contains(&"Shared Notes".to_string()), "{names:?}");

	// Alice shares a library: Bob creates it under the same id and both list each other.
	let setup = |local: Uuid, remote: Uuid, library: Uuid, leader: Uuid, action: Value| {
		json!({
			"localDeviceId": local,
			"remoteDeviceId": remote,
			"localLibraryId": library,
			"remoteLibraryId": null,
			"action": action,
			"leaderDeviceId": leader,
		})
	};
	let error = rpc_error(
		&alice.core,
		"action:network.sync_setup.input",
		setup(
			alice_id,
			bob_id,
			shared.id(),
			Uuid::new_v4(),
			json!({ "type": "shareLocalLibrary", "libraryName": "Shared Notes" }),
		),
	)
	.await;
	assert!(error.contains("Leader device"), "{error}");
	let error = rpc_error(
		&alice.core,
		"action:network.sync_setup.input",
		setup(
			alice_id,
			bob_id,
			Uuid::new_v4(),
			alice_id,
			json!({ "type": "shareLocalLibrary", "libraryName": "Shared Notes" }),
		),
	)
	.await;
	assert!(error.contains("Local library not found"), "{error}");
	let shared_out = tokio::time::timeout(
		Duration::from_secs(60),
		rpc(
			&alice.core,
			"action:network.sync_setup.input",
			setup(
				alice_id,
				bob_id,
				shared.id(),
				alice_id,
				json!({ "type": "shareLocalLibrary", "libraryName": "Shared Notes" }),
			),
		),
	)
	.await??;
	assert_eq!(shared_out["success"], true);
	assert_eq!(shared_out["remoteLibraryId"], json!(shared.id()));
	assert_eq!(shared_out["devicesRegistered"], true);
	let bob_copy = bob
		.core
		.libraries
		.get_library(shared.id())
		.await
		.ok_or_else(|| anyhow!("Bob did not create the shared library"))?;
	assert_eq!(bob_copy.name().await, "Shared Notes");
	assert!(library_has_device(&bob_copy, alice_id).await?);

	// Bob joins Alice's other library and registers himself in it.
	let bob_library = bob
		.core
		.libraries
		.create_library("Bob's own".to_string(), None, bob.core.context.clone())
		.await?;
	let joined_out = tokio::time::timeout(
		Duration::from_secs(60),
		rpc(
			&bob.core,
			"action:network.sync_setup.input",
			setup(
				bob_id,
				alice_id,
				bob_library.id(),
				alice_id,
				json!({
					"type": "joinRemoteLibrary",
					"remoteLibraryId": journal.id(),
					"remoteLibraryName": "Journal",
				}),
			),
		),
	)
	.await??;
	assert_eq!(joined_out["success"], true);
	assert_eq!(joined_out["localLibraryId"], json!(journal.id()));
	let bob_journal = bob
		.core
		.libraries
		.get_library(journal.id())
		.await
		.ok_or_else(|| anyhow!("Bob did not create the joined library"))?;
	assert_eq!(bob_journal.name().await, "Journal");
	assert!(library_has_device(&journal, bob_id).await?);

	// The sync transport reaches Bob's handler for the shared library over the network.
	let net = alice.core.networking().unwrap();
	assert_eq!(net.transport_name(), "NetworkingService");
	let heartbeat = |library_id| SyncMessage::Heartbeat {
		library_id,
		device_id: alice_id,
		timestamp: wing_core::timestamp::Timestamp::now(),
		state_watermark: None,
		shared_watermark: None,
	};
	let reply = tokio::time::timeout(
		Duration::from_secs(60),
		net.send_sync_request(bob_id, heartbeat(shared.id())),
	)
	.await??;
	assert!(
		matches!(reply, SyncMessage::Heartbeat { device_id, .. } if device_id == bob_id),
		"{reply:?}"
	);
	net.send_sync_message(bob_id, heartbeat(shared.id()))
		.await?;
	let stranger = Uuid::new_v4();
	let error = net
		.send_sync_message(stranger, heartbeat(shared.id()))
		.await
		.unwrap_err();
	assert!(
		error.to_string().contains("not found in registry"),
		"{error}"
	);
	assert!(net
		.send_sync_request(stranger, heartbeat(shared.id()))
		.await
		.is_err());
	// Bob registers himself in Alice's copy of the shared library after creating his.
	let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
	loop {
		let partners = net
			.get_connected_sync_partners(shared.id(), shared.db().conn())
			.await?;
		assert!(!partners.contains(&alice_id));
		if partners == vec![bob_id] {
			break;
		}
		assert!(
			tokio::time::Instant::now() < deadline,
			"Bob never became a sync partner: {partners:?}"
		);
		tokio::time::sleep(Duration::from_millis(100)).await;
	}
	assert!(!net.is_device_reachable(stranger).await);

	// Revoking tells the peer, which drops the pairing on its side too.
	let revoked = tokio::time::timeout(
		Duration::from_secs(30),
		rpc(
			&bob.core,
			"action:network.device.revoke.input",
			json!({ "device_id": alice_id }),
		),
	)
	.await??;
	assert_eq!(revoked["revoked"], true);
	assert_eq!(revoked["peer_notified"], true);
	let devices = rpc(&bob.core, "query:network.devices.list", json!({})).await?;
	assert_eq!(devices["total"], 0);
	let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
	loop {
		let devices = rpc(&alice.core, "query:network.devices.list", json!({})).await?;
		if devices["total"] == 0 {
			break;
		}
		assert!(
			tokio::time::Instant::now() < deadline,
			"Alice still lists Bob: {devices}"
		);
		tokio::time::sleep(Duration::from_millis(200)).await;
	}
	Ok(())
}

/// Sends a library message to a messaging handler bound to `core`, as a
/// paired peer would, and returns the decoded reply.
async fn library_request(
	handler: &MessagingProtocolHandler,
	from: Uuid,
	message: Value,
) -> Result<Value> {
	let reply = handler
		.handle_request(from, serde_json::to_vec(&json!({ "Library": message }))?)
		.await?;
	if reply.is_empty() {
		return Ok(Value::Null);
	}
	Ok(serde_json::from_slice::<Value>(&reply)?["Library"].clone())
}

#[tokio::test]
async fn library_messages_are_answered_from_the_core() -> Result<()> {
	let alice = node("Alice").await?;
	let core = &alice.core;
	let net = core.networking().unwrap();
	let mut handler = MessagingProtocolHandler::new(
		net.device_registry(),
		None,
		Arc::new(tokio::sync::RwLock::new(Default::default())),
	);
	handler.set_context(core.context.clone());
	let peer = Uuid::new_v4();
	let info = DeviceInfo {
		device_id: peer,
		device_name: "Bob".into(),
		device_slug: "bob".into(),
		device_type: DeviceType::Mobile,
		os_version: "14".into(),
		app_version: "3".into(),
		network_fingerprint: NetworkFingerprint {
			node_id: iroh::SecretKey::generate().public().to_string(),
			public_key_hash: String::new(),
		},
		last_seen: wing_core::timestamp::Timestamp::now(),
	};
	let keys = SessionKeys::from_shared_secret(vec![7; 32]);
	net.device_registry()
		.write()
		.await
		.complete_pairing(peer, info, keys, None, PairingType::Direct, None, None)
		.await?;

	let library = core
		.libraries
		.create_library("Photos".to_string(), None, core.context.clone())
		.await?;

	let discover = || {
		library_request(
			&handler,
			peer,
			json!({ "type": "discovery_request", "request_id": Uuid::new_v4() }),
		)
	};
	// Paired, and nobody said what it may see.
	let discovered = discover().await?;
	assert_eq!(discovered["type"], "discovery_response");
	assert_eq!(discovered["libraries"], json!([]));
	let libraries = json!([{ "library_id": library.id(), "role": "viewer" }]);
	rpc(
		core,
		"action:access.set_device.input",
		json!({
			"device_id": peer,
			"choice": { "type": "libraries", "libraries": libraries },
		}),
	)
	.await?;
	let discovered = discover().await?;
	assert_eq!(discovered["type"], "discovery_response");
	let libraries = discovered["libraries"].as_array().unwrap();
	let photos = libraries
		.iter()
		.find(|l| l["id"] == json!(library.id()))
		.expect("the new library is discovered");
	assert_eq!(photos["name"], "Photos");
	assert!(photos["device_count"].as_u64().unwrap() >= 1);

	// Registering a device inserts it, and a second registration updates it.
	for name in ["Bob's Phone", "Bob's Pixel"] {
		let registered = library_request(
			&handler,
			peer,
			json!({
				"type": "register_device_request",
				"request_id": Uuid::new_v4(),
				"library_id": library.id(),
				"device_id": peer,
				"device_name": name,
				"device_slug": "bobs-phone",
				"os_name": "Android",
				"os_version": "14",
				"cpu_cores_logical": 8,
				"gpu_models": ["Adreno"],
			}),
		)
		.await?;
		assert_eq!(registered["type"], "register_device_response");
		assert_eq!(registered["success"], true, "{registered}");
	}
	let state = library_request(
		&handler,
		peer,
		json!({
			"type": "library_state_request",
			"request_id": Uuid::new_v4(),
			"library_id": library.id(),
		}),
	)
	.await?;
	assert_eq!(state["library_name"], "Photos");
	let slugs: Vec<_> = state["device_slugs"]
		.as_array()
		.unwrap()
		.iter()
		.map(|s| s.as_str().unwrap().to_string())
		.collect();
	assert!(slugs.contains(&"bobs-phone".to_string()), "{slugs:?}");
	assert_eq!(state["device_count"], slugs.len());

	// Unknown libraries have no state, and nobody can register in them.
	let unknown = Uuid::new_v4();
	let state = library_request(
		&handler,
		peer,
		json!({
			"type": "library_state_request",
			"request_id": Uuid::new_v4(),
			"library_id": unknown,
		}),
	)
	.await?;
	assert!(state.is_null());
	let registered = library_request(
		&handler,
		peer,
		json!({
			"type": "register_device_request",
			"request_id": Uuid::new_v4(),
			"library_id": unknown,
			"device_id": peer,
			"device_name": "Bob",
			"device_slug": "bob",
			"os_name": "Linux",
		}),
	)
	.await?;
	assert_eq!(registered["success"], false);
	assert_eq!(registered["message"], "Access denied");

	// A shared library is created with the requested ID, and asking again succeeds.
	let shared = Uuid::new_v4();
	let request = json!({
		"type": "create_shared_library_request",
		"request_id": Uuid::new_v4(),
		"library_id": shared,
		"library_name": "Family",
		"description": "Shared from Bob",
		"requesting_device_id": peer,
		"requesting_device_name": "Bob's Pixel",
		"requesting_device_slug": "bobs-pixel",
		"requesting_device_os": "Android",
	});
	let created = library_request(&handler, peer, request.clone()).await?;
	assert_eq!(created["type"], "create_shared_library_response");
	assert_eq!(created["success"], true, "{created}");
	assert!(created["message"].is_null());
	let family = core
		.libraries
		.get_library(shared)
		.await
		.expect("the shared library exists locally");
	assert_eq!(family.name().await, "Family");
	let again = library_request(&handler, peer, request).await?;
	assert_eq!(again["success"], true);
	assert_eq!(again["message"], "Library already exists");

	// Responses that arrive as requests are ignored.
	for response in [
		json!({ "type": "create_shared_library_response", "request_id": Uuid::new_v4(), "success": true }),
		json!({
			"type": "library_state_response",
			"request_id": Uuid::new_v4(),
			"library_id": shared,
			"library_name": "Family",
			"device_slugs": [],
			"device_count": 0,
		}),
	] {
		assert!(library_request(&handler, peer, response).await?.is_null());
	}
	Ok(())
}

/// Pairs `bob` with `alice` through a pairing code and waits until both list the other.
async fn pair(alice: &Node, bob: &Node) -> Result<(Uuid, Uuid)> {
	let alice_id = alice.core.device.device_id()?;
	let bob_id = bob.core.device.device_id()?;
	let generated = rpc(&alice.core, "action:network.pair.generate.input", json!({})).await?;
	tokio::time::timeout(
		Duration::from_secs(90),
		rpc(
			&bob.core,
			"action:network.pair.join.input",
			json!({ "code": generated["qr_json"], "node_id": null }),
		),
	)
	.await??;
	wait_for_paired(&alice.core, bob_id).await?;
	wait_for_paired(&bob.core, alice_id).await?;
	Ok((alice_id, bob_id))
}

async fn pending_offers(core: &Arc<Core>, count: usize) -> Result<Vec<Value>> {
	let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
	loop {
		let pending = rpc(core, "query:network.wingdrop.pending", Value::Null).await?;
		let offers = pending.as_array().cloned().unwrap_or_default();
		if offers.len() >= count {
			return Ok(offers);
		}
		anyhow::ensure!(
			tokio::time::Instant::now() < deadline,
			"only {} offers arrived",
			offers.len()
		);
		tokio::time::sleep(Duration::from_millis(100)).await;
	}
}

async fn send_drop(
	alice: &Node,
	library: Uuid,
	bob_id: Uuid,
	path: &std::path::Path,
) -> Result<Value> {
	RpcServer::execute_json_operation(
		"action:network.wingdrop.send.input",
		Some(library),
		json!({
			"device_id": bob_id,
			"paths": [{ "Physical": { "device_slug": "local", "path": path } }],
		}),
		&alice.core,
	)
	.await
	.map_err(anyhow::Error::msg)
}

#[tokio::test]
async fn wingdrop_offers_reach_a_paired_core_and_accepted_files_arrive() -> Result<()> {
	let alice = node("Alice").await?;
	let library = alice
		.core
		.libraries
		.create_library("Drops".to_string(), None, alice.core.context.clone())
		.await?;
	let bob = node("Bob").await?;
	let (alice_id, bob_id) = pair(&alice, &bob).await?;

	let inbox = TempDir::new()?;
	rpc(
		&bob.core,
		"action:config.app.update.input",
		json!({ "wingdrop_destination": inbox.path() }),
	)
	.await?;

	let outbox = TempDir::new()?;
	let folder = outbox.path().join("Holiday");
	std::fs::create_dir_all(folder.join("day one"))?;
	std::fs::create_dir_all(folder.join("empty"))?;
	std::fs::write(folder.join("notes.txt"), "beach")?;
	std::fs::write(folder.join("day one").join("photo.raw"), vec![7u8; 300_000])?;
	let single = outbox.path().join("ticket.pdf");
	std::fs::write(&single, "boarding pass")?;

	// Sending needs files, existing ones, and another device.
	let error = RpcServer::execute_json_operation(
		"action:network.wingdrop.send.input",
		Some(library.id()),
		json!({ "device_id": bob_id, "paths": [] }),
		&alice.core,
	)
	.await
	.unwrap_err();
	assert!(error.to_string().contains("Nothing to send"), "{error}");
	assert!(
		send_drop(&alice, library.id(), bob_id, &outbox.path().join("missing"))
			.await
			.is_err()
	);
	assert!(send_drop(&alice, library.id(), alice_id, &single)
		.await
		.is_err());

	// Bob sees the folder offer, accepts it, and the files land in his inbox.
	send_drop(&alice, library.id(), bob_id, &folder).await?;
	let offers = pending_offers(&bob.core, 1).await?;
	let offer = &offers[0];
	assert_eq!(offer["from_device_id"], json!(alice_id));
	assert_eq!(offer["from_device_name"], "Alice");
	assert_eq!(offer["file_count"], 2);
	assert_eq!(offer["total_bytes"], 300_005);
	assert_eq!(offer["items"][0]["name"], "Holiday");
	assert_eq!(offer["items"][0]["is_dir"], true);
	let accepted = rpc(
		&bob.core,
		"action:network.wingdrop.respond.input",
		json!({ "drop_id": offer["id"], "accept": true }),
	)
	.await?;
	let destination = std::path::PathBuf::from(
		accepted["destinations"][0]
			.as_str()
			.ok_or_else(|| anyhow!("no destination in {accepted}"))?,
	);
	assert!(destination.starts_with(inbox.path()));
	let photo = destination.join("day one").join("photo.raw");
	let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
	loop {
		let done = std::fs::read(&photo).map(|b| b.len()).unwrap_or(0) == 300_000
			&& std::fs::read_to_string(destination.join("notes.txt"))
				.ok()
				.as_deref()
				== Some("beach")
			// Made last, when the sender says it finished.
			&& destination.join("empty").is_dir();
		if done {
			break;
		}
		anyhow::ensure!(
			tokio::time::Instant::now() < deadline,
			"the drop did not arrive in {}",
			destination.display()
		);
		tokio::time::sleep(Duration::from_millis(100)).await;
	}

	// A declined offer leaves nothing behind; a pending one can be cancelled by Bob.
	send_drop(&alice, library.id(), bob_id, &single).await?;
	let offers = pending_offers(&bob.core, 1).await?;
	let declined = rpc(
		&bob.core,
		"action:network.wingdrop.respond.input",
		json!({ "drop_id": offers[0]["id"], "accept": false }),
	)
	.await?;
	assert_eq!(declined["destinations"], json!([]));
	assert!(!inbox.path().join("ticket.pdf").exists());
	let again = rpc_error(
		&bob.core,
		"action:network.wingdrop.respond.input",
		json!({ "drop_id": offers[0]["id"], "accept": true }),
	)
	.await;
	assert!(!again.is_empty());

	send_drop(&alice, library.id(), bob_id, &single).await?;
	let offers = pending_offers(&bob.core, 1).await?;
	let accepted = rpc(
		&bob.core,
		"action:network.wingdrop.respond.input",
		json!({ "drop_id": offers[0]["id"], "accept": true }),
	)
	.await?;
	let ticket = std::path::PathBuf::from(accepted["destinations"][0].as_str().unwrap());
	let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
	while std::fs::read_to_string(&ticket).ok().as_deref() != Some("boarding pass") {
		anyhow::ensure!(
			tokio::time::Instant::now() < deadline,
			"the ticket did not arrive"
		);
		tokio::time::sleep(Duration::from_millis(100)).await;
	}

	// With Wingdrop turned off, Bob refuses offers and the send fails.
	rpc(
		&bob.core,
		"action:config.app.update.input",
		json!({ "wingdrop_enabled": false }),
	)
	.await?;
	send_drop(&alice, library.id(), bob_id, &single).await?;
	tokio::time::sleep(Duration::from_millis(500)).await;
	let pending = rpc(&bob.core, "query:network.wingdrop.pending", Value::Null).await?;
	assert_eq!(pending, json!([]));

	let stopped = rpc(&alice.core, "action:network.stop.input", json!({})).await?;
	assert_eq!(stopped["stopped"], true);
	Ok(())
}

/// Waits until a drop of Bob's reaches `state`, and returns it.
async fn incoming_in_state(core: &Arc<Core>, state: &str, name: &str) -> Result<Value> {
	let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
	loop {
		let drops = rpc(core, "query:network.wingdrop.incoming", Value::Null).await?;
		let found = drops.as_array().and_then(|drops| {
			drops
				.iter()
				.find(|drop| drop["state"] == state && drop["offer"]["items"][0]["name"] == name)
		});
		if let Some(drop) = found {
			return Ok(drop.clone());
		}
		anyhow::ensure!(
			tokio::time::Instant::now() < deadline,
			"no {state} drop of {name} in {drops}"
		);
		tokio::time::sleep(Duration::from_millis(100)).await;
	}
}

/// Waits until the newest drop of `core` to someone reaches `state`.
async fn outgoing_in_state(core: &Arc<Core>, state: &str) -> Result<Value> {
	let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
	loop {
		let drops = rpc(core, "query:network.wingdrop.outgoing", Value::Null).await?;
		let newest = drops.as_array().and_then(|drops| {
			drops
				.iter()
				.max_by_key(|drop| drop["started_at"].as_str().unwrap_or_default().to_owned())
		});
		if let Some(drop) = newest.filter(|drop| drop["state"] == state) {
			return Ok(drop.clone());
		}
		anyhow::ensure!(
			tokio::time::Instant::now() < deadline,
			"no {state} drop in {drops}"
		);
		tokio::time::sleep(Duration::from_millis(20)).await;
	}
}

/// Every way a drop can end reads the same on both devices, from queries alone.
#[tokio::test]
async fn both_sides_report_the_same_ending_of_a_drop() -> Result<()> {
	let alice = node("Alice").await?;
	let library = alice
		.core
		.libraries
		.create_library("Drops".to_string(), None, alice.core.context.clone())
		.await?;
	let bob = node("Bob").await?;
	bob.core
		.context
		.wingdrop
		.set_time_to_answer(Duration::from_secs(8));
	let (_, bob_id) = pair(&alice, &bob).await?;
	let inbox = TempDir::new()?;
	rpc(
		&bob.core,
		"action:config.app.update.input",
		json!({ "wingdrop_destination": inbox.path() }),
	)
	.await?;
	let outbox = TempDir::new()?;
	let small = outbox.path().join("small.txt");
	std::fs::write(&small, "small")?;
	// Long enough to be stopped halfway.
	let large = outbox.path().join("large.bin");
	std::fs::File::create(&large)?.set_len(2 << 30)?;

	let offer = |path: &std::path::Path| {
		let path = path.to_path_buf();
		let (alice, bob, library) = (&alice, &bob, library.id());
		async move {
			send_drop(alice, library, bob_id, &path).await?;
			let id = pending_offers(&bob.core, 1).await?[0]["id"].clone();
			let sent = outgoing_in_state(&alice.core, "waiting").await?;
			assert_eq!(sent["drop_id"], id);
			Ok::<_, anyhow::Error>((id, sent))
		}
	};
	let answer = |id: Value, accept: bool| {
		rpc(
			&bob.core,
			"action:network.wingdrop.respond.input",
			json!({ "drop_id": id, "accept": accept }),
		)
	};
	let cancel_job = |sent: Value| {
		RpcServer::execute_json_operation(
			"action:jobs.cancel.input",
			Some(library.id()),
			json!({ "job_id": sent["job_id"] }),
			&alice.core,
		)
	};
	let nothing_left = || async {
		let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
		while std::fs::read_dir(inbox.path())?.next().is_some() {
			anyhow::ensure!(
				tokio::time::Instant::now() < deadline,
				"a stopped drop left {:?}",
				std::fs::read_dir(inbox.path())?.collect::<Vec<_>>()
			);
			tokio::time::sleep(Duration::from_millis(50)).await;
		}
		Ok(())
	};

	// The wait has a deadline the sender can show, and no bytes yet.
	let (id, sent) = offer(&small).await?;
	assert_eq!(sent["sent_bytes"], 0);
	assert_eq!(sent["device_name"], "Bob");
	assert!(sent["expires_at"].is_string());
	answer(id, false).await?;
	assert_eq!(
		outgoing_in_state(&alice.core, "declined").await?["cause"],
		Value::Null
	);
	incoming_in_state(&bob.core, "declined", "small.txt").await?;

	// Nobody answers: the receiver decides, and both say so.
	offer(&small).await?;
	let sent = outgoing_in_state(&alice.core, "expired").await?;
	assert_eq!(sent["cause"], "no_answer");
	let received = incoming_in_state(&bob.core, "expired", "small.txt").await?;
	assert_eq!(received["cause"], "no_answer");
	assert_eq!(received["offer"]["id"], sent["drop_id"]);

	// The sender withdraws the offer before it is answered.
	let (_, sent) = offer(&small).await?;
	cancel_job(sent).await.map_err(anyhow::Error::msg)?;
	let sent = outgoing_in_state(&alice.core, "cancelled").await?;
	assert_eq!(sent["cause"], "sender_cancelled");
	let received = incoming_in_state(&bob.core, "cancelled", "small.txt").await?;
	assert_eq!(received["cause"], "sender_cancelled");

	// Either side stops the transfer halfway; nothing stays at the destination.
	for by_sender in [true, false] {
		let (id, sent) = offer(&large).await?;
		answer(id.clone(), true).await?;
		let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
		loop {
			let drop = incoming_in_state(&bob.core, "receiving", "large.bin").await?;
			if drop["received_bytes"].as_u64() > Some(0) {
				break;
			}
			anyhow::ensure!(
				tokio::time::Instant::now() < deadline,
				"no bytes arrived: {drop}, {}",
				rpc(&alice.core, "query:network.wingdrop.outgoing", Value::Null).await?
			);
			tokio::time::sleep(Duration::from_millis(20)).await;
		}
		assert!(outgoing_in_state(&alice.core, "sending").await?["expires_at"].is_null());
		let cause = if by_sender {
			cancel_job(sent).await.map_err(anyhow::Error::msg)?;
			"sender_cancelled"
		} else {
			rpc(
				&bob.core,
				"action:network.wingdrop.cancel.input",
				json!({ "drop_id": id }),
			)
			.await?;
			"receiver_cancelled"
		};
		let sent = outgoing_in_state(&alice.core, "cancelled").await?;
		assert_eq!((&sent["drop_id"], &sent["cause"]), (&id, &json!(cause)));
		let received = incoming_in_state(&bob.core, "cancelled", "large.bin").await?;
		assert_eq!(received["offer"]["id"], id);
		assert_eq!(received["cause"], cause);
		nothing_left().await?;
	}

	// Turned off, then gone.
	rpc(
		&bob.core,
		"action:config.app.update.input",
		json!({ "wingdrop_enabled": false }),
	)
	.await?;
	send_drop(&alice, library.id(), bob_id, &small).await?;
	let sent = outgoing_in_state(&alice.core, "failed").await?;
	assert_eq!(sent["cause"], "turned_off");
	rpc(&bob.core, "action:network.stop.input", json!({})).await?;
	send_drop(&alice, library.id(), bob_id, &small).await?;
	let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
	loop {
		let sent = outgoing_in_state(&alice.core, "failed").await?;
		if sent["cause"] == "unreachable" {
			break;
		}
		assert_eq!(sent["cause"], "turned_off");
		anyhow::ensure!(tokio::time::Instant::now() < deadline, "still {sent}");
		tokio::time::sleep(Duration::from_millis(100)).await;
	}
	Ok(())
}

#[tokio::test]
async fn a_trusted_device_skips_the_prompt_until_revoked_or_unpaired() -> Result<()> {
	// The current device ID is one per process, that of the last core started.
	// Alice revokes Bob below, so it has to be hers.
	let bob = node("Bob").await?;
	let alice = node("Alice").await?;
	let library = alice
		.core
		.libraries
		.create_library("Drops".to_string(), None, alice.core.context.clone())
		.await?;

	let inbox = TempDir::new()?;
	rpc(
		&bob.core,
		"action:config.app.update.input",
		json!({ "wingdrop_destination": inbox.path() }),
	)
	.await?;
	let outbox = TempDir::new()?;
	let file = |name: &str| -> Result<std::path::PathBuf> {
		let path = outbox.path().join(name);
		std::fs::write(&path, name)?;
		Ok(path)
	};
	let trust = |device_id: Uuid, auto_accept: bool| {
		rpc(
			&bob.core,
			"action:network.wingdrop.trust.input",
			json!({ "device_id": device_id, "auto_accept": auto_accept }),
		)
	};

	// Nobody is trusted without a pairing, and a new pairing asks.
	let stranger = trust(Uuid::new_v4(), true).await.unwrap_err();
	assert!(stranger.to_string().contains("not paired"), "{stranger}");
	let (alice_id, bob_id) = pair(&alice, &bob).await?;
	let peers = rpc(&bob.core, "query:network.wingdrop.peers", Value::Null).await?;
	assert_eq!(peers[0]["device_id"], json!(alice_id));
	assert_eq!(peers[0]["auto_accept"], false);
	send_drop(&alice, library.id(), bob_id, &file("asked.txt")?).await?;
	pending_offers(&bob.core, 1).await?;
	assert!(!inbox.path().join("asked.txt").exists());

	// Trusted: it arrives with nobody answering, beside a file of that name.
	let trusted = trust(alice_id, true).await?;
	assert_eq!(trusted["auto_accept"], true);
	assert!(trusted["auto_accept_since"].is_string());
	std::fs::write(inbox.path().join("trusted.txt"), "mine")?;
	send_drop(&alice, library.id(), bob_id, &file("trusted.txt")?).await?;
	let drop = incoming_in_state(&bob.core, "completed", "trusted.txt").await?;
	assert_eq!(drop["offer"]["auto_accepted"], true);
	assert_eq!(drop["received_bytes"], drop["offer"]["total_bytes"]);
	assert_eq!(
		std::fs::read_to_string(inbox.path().join("trusted.txt"))?,
		"mine"
	);
	assert_eq!(
		std::fs::read_to_string(inbox.path().join("trusted 2.txt"))?,
		"trusted.txt"
	);

	// Trust is one way: Alice still asks when Bob sends.
	let peers = rpc(&alice.core, "query:network.wingdrop.peers", Value::Null).await?;
	assert_eq!(peers[0]["auto_accept"], false);

	// Revoked: asks again.
	assert_eq!(trust(alice_id, false).await?["auto_accept"], false);
	send_drop(&alice, library.id(), bob_id, &file("revoked.txt")?).await?;
	incoming_in_state(&bob.core, "pending", "revoked.txt").await?;
	assert!(!inbox.path().join("revoked.txt").exists());

	// Unpaired by the other side: the trust and the waiting offers end, and
	// pairing again starts from asking.
	trust(alice_id, true).await?;
	rpc(
		&alice.core,
		"action:network.device.revoke.input",
		json!({ "device_id": bob_id, "remove_from_library": false }),
	)
	.await?;
	incoming_in_state(&bob.core, "cancelled", "revoked.txt").await?;
	let peers = rpc(&bob.core, "query:network.wingdrop.peers", Value::Null).await?;
	assert_eq!(peers, json!([]));
	assert!(trust(alice_id, true).await.is_err());

	pair(&alice, &bob).await?;
	let peers = rpc(&bob.core, "query:network.wingdrop.peers", Value::Null).await?;
	assert_eq!(peers[0]["auto_accept"], false);
	send_drop(&alice, library.id(), bob_id, &file("again.txt")?).await?;
	incoming_in_state(&bob.core, "pending", "again.txt").await?;
	assert!(!inbox.path().join("again.txt").exists());
	Ok(())
}

fn delete_request(paths: Vec<WingPath>) -> Result<Vec<u8>> {
	Ok(rmp_serde::to_vec(&FileDeleteMessage::Request {
		paths,
		mode: DeleteMode::Permanent,
		request_id: Uuid::new_v4(),
	})?)
}

fn delete_results(reply: &[u8]) -> Result<Vec<(bool, u64, Option<String>)>> {
	match rmp_serde::from_slice::<FileDeleteMessage>(reply)? {
		FileDeleteMessage::Response { results, .. } => Ok(results
			.into_iter()
			.map(|r| (r.success, r.bytes_freed, r.error))
			.collect()),
		other => Err(anyhow!("unexpected reply {other:?}")),
	}
}

#[tokio::test]
async fn file_delete_requests_remove_only_files_of_a_shared_library() -> Result<()> {
	// The device that started last is the current one of this process.
	let bob = node("Bob").await?;
	let alice = node("Alice").await?;
	let core = &alice.core;
	pair(&bob, &alice).await?;
	let library = core
		.libraries
		.create_library("Deletes".to_string(), None, core.context.clone())
		.await?;
	let located = TempDir::new()?;
	let doomed = located.path().join("doomed.txt");
	std::fs::write(&doomed, "12345")?;
	RpcServer::execute_json_operation(
		"action:locations.add.input",
		Some(library.id()),
		json!({
			"path": WingPath::local(located.path()),
			"name": "Deletable",
			"mode": "Shallow",
			"job_policies": null,
		}),
		core,
	)
	.await
	.map_err(anyhow::Error::msg)?;
	let outside = TempDir::new()?;
	let kept = outside.path().join("kept.txt");
	std::fs::write(&kept, "keep me")?;
	let bob_id = bob.core.device.device_id()?;
	let bob_node = bob.core.networking().unwrap().node_id();

	// Without a core the handler refuses everything.
	let bare = FileDeleteProtocolHandler::new();
	assert_eq!(bare.protocol_name(), "file_delete");
	assert!(bare
		.handle_request(bob_id, delete_request(vec![WingPath::local(&doomed)])?)
		.await
		.is_err());

	let handler = FileDeleteProtocolHandler::with_context(core.context.clone());
	let remote = WingPath::Physical {
		device_slug: "someone-else".to_string(),
		path: kept.clone(),
	};
	let refused = (false, 0, Some("Access denied".to_string()));
	let ask = async |device: Uuid, paths: Vec<WingPath>| {
		let reply = handler
			.handle_request(device, delete_request(paths)?)
			.await?;
		delete_results(&reply)
	};
	// Paired without access, and not paired at all.
	for device in [bob_id, Uuid::nil()] {
		let results = ask(device, vec![WingPath::local(&doomed)]).await?;
		assert_eq!(results, std::slice::from_ref(&refused));
	}
	assert!(doomed.exists());

	rpc(
		core,
		"action:access.set_device.input",
		json!({
			"device_id": bob_id,
			"choice": {"type": "libraries", "libraries": [
				{"library_id": library.id(), "role": "editor"},
			]},
		}),
	)
	.await?;
	let results = ask(
		bob_id,
		vec![
			WingPath::local(&doomed),
			WingPath::local(&kept),
			WingPath::local(outside.path().join("missing.txt")),
			remote,
		],
	)
	.await?;
	assert_eq!(results[0], (true, 5, None));
	assert_eq!(results[1..], [refused.clone(), refused.clone(), refused]);
	assert!(!doomed.exists());
	assert!(kept.exists());

	// Replies and junk are refused.
	let reply_message = rmp_serde::to_vec(&FileDeleteMessage::Response {
		request_id: Uuid::new_v4(),
		results: vec![],
	})?;
	for junk in [reply_message.clone(), vec![1, 2, 3]] {
		assert!(handler.handle_request(bob_id, junk).await.is_err());
	}
	handler
		.handle_response(bob_id, bob_node, reply_message.clone())
		.await?;

	// Over a stream: each request gets a length-prefixed reply until the peer stops.
	use tokio::io::{AsyncReadExt, AsyncWriteExt};
	let again = located.path().join("again.txt");
	std::fs::write(&again, "xy")?;
	let (client, server) = tokio::io::duplex(1 << 16);
	let (server_read, server_write) = tokio::io::split(server);
	let (mut client_read, mut client_write) = tokio::io::split(client);
	for message in [
		reply_message,
		delete_request(vec![WingPath::local(&again)])?,
	] {
		client_write
			.write_all(&(message.len() as u32).to_be_bytes())
			.await?;
		client_write.write_all(&message).await?;
	}
	client_write.write_all(&3u32.to_be_bytes()).await?;
	client_write.write_all(b"bad").await?;
	client_write.shutdown().await?;
	handler
		.handle_stream(Box::new(server_write), Box::new(server_read), bob_node)
		.await;
	let mut len = [0u8; 4];
	client_read.read_exact(&mut len).await?;
	let mut reply = vec![0u8; u32::from_be_bytes(len) as usize];
	client_read.read_exact(&mut reply).await?;
	assert_eq!(delete_results(&reply)?, vec![(true, 2, None)]);
	assert!(!again.exists());
	Ok(())
}

/// Stops the core of a node and starts another one on the same data.
async fn restart(node: Node) -> Result<Node> {
	let Node { core, _dir } = node;
	stop(&core).await?;
	drop(core);
	start(_dir).await
}

async fn stop(core: &Arc<Core>) -> Result<()> {
	core.shutdown().await.map_err(|e| anyhow!(e.to_string()))
}

async fn start(dir: TempDir) -> Result<Node> {
	let core = Core::new(dir.path().to_path_buf())
		.await
		.map_err(|e| anyhow!(e.to_string()))?;
	Ok(Node {
		core: Arc::new(core),
		_dir: dir,
	})
}

/// Waits until the list of paired devices satisfies `check`.
async fn devices_until(
	core: &Arc<Core>,
	what: &str,
	check: impl Fn(&Value) -> bool,
) -> Result<Value> {
	let deadline = tokio::time::Instant::now() + Duration::from_secs(90);
	loop {
		let devices = rpc(core, "query:network.devices.list", json!({})).await?;
		if check(&devices) {
			return Ok(devices);
		}
		anyhow::ensure!(
			tokio::time::Instant::now() < deadline,
			"never {what}: {devices}"
		);
		tokio::time::sleep(Duration::from_millis(200)).await;
	}
}

fn known_there(devices: &Value, known: bool) -> bool {
	devices["devices"][0]["knownThere"] == known
}

/// Sends a file from `from` and accepts it on `to`.
async fn deliver(from: &Node, to: &Node, name: &str) -> Result<()> {
	let library = match from.core.libraries.list().await.first() {
		Some(library) => library.id(),
		None => from
			.core
			.libraries
			.create_library("Drops".to_string(), None, from.core.context.clone())
			.await?
			.id(),
	};
	let (outbox, inbox) = (TempDir::new()?, TempDir::new()?);
	let file = outbox.path().join(name);
	std::fs::write(&file, name)?;
	send_drop(from, library, to.core.device.device_id()?, &file).await?;
	let offer = incoming_in_state(&to.core, "pending", name).await?;
	rpc(
		&to.core,
		"action:config.app.update.input",
		json!({ "wingdrop_destination": inbox.path() }),
	)
	.await?;
	rpc(
		&to.core,
		"action:network.wingdrop.respond.input",
		json!({ "drop_id": offer["offer"]["id"], "accept": true }),
	)
	.await?;
	incoming_in_state(&to.core, "completed", name).await?;
	assert_eq!(std::fs::read_to_string(inbox.path().join(name))?, name);
	Ok(())
}

#[tokio::test]
async fn a_pairing_only_one_side_remembers_is_reported_and_repaired() -> Result<()> {
	let alice = node("Alice").await?;
	let bob = node("Bob").await?;
	let (alice_id, bob_id) = pair(&alice, &bob).await?;
	for core in [&alice.core, &bob.core] {
		devices_until(core, "confirmed", |devices| known_there(devices, true)).await?;
	}

	// Bob loses his record, and WingDrive starts again there.
	let alice_node = alice.core.networking().unwrap().node_id();
	bob.core
		.networking()
		.unwrap()
		.device_registry()
		.write()
		.await
		.forget_paired_device(alice_id)
		.await?;
	let bob = restart(bob).await?;

	// Alice calls again and hears it. Bob lists the caller, and is not paired by it.
	devices_until(&alice.core, "a mismatch", |devices| {
		known_there(devices, false)
	})
	.await?;
	let on_bob = devices_until(&bob.core, "a caller", |devices| {
		devices["unpairedCallers"][0]["name"] == "Alice"
	})
	.await?;
	assert_eq!(on_bob["total"], 0);
	assert_eq!(
		on_bob["unpairedCallers"][0]["nodeId"],
		alice_node.to_string()
	);
	let refused = deliver(&alice, &bob, "refused.txt");
	tokio::select! {
		result = refused => panic!("an unpaired device took a drop: {result:?}"),
		failed = outgoing_in_state(&alice.core, "failed") => {
			assert_eq!(failed?["cause"], "not_paired");
		}
	}

	// A new pairing under the same device IDs repairs it, for good.
	assert_eq!(pair(&alice, &bob).await?, (alice_id, bob_id));
	for core in [&alice.core, &bob.core] {
		let devices =
			devices_until(core, "confirmed", |devices| known_there(devices, true)).await?;
		assert_eq!(devices["total"], 1);
		assert_eq!(devices["unpairedCallers"], json!([]));
	}
	deliver(&alice, &bob, "repaired.txt").await?;
	deliver(&bob, &alice, "back.txt").await?;

	let alice = restart(alice).await?;
	let bob = restart(bob).await?;
	for core in [&alice.core, &bob.core] {
		devices_until(core, "connected", |devices| devices["connected"] == 1).await?;
	}
	deliver(&alice, &bob, "restarted.txt").await?;
	deliver(&bob, &alice, "restarted-back.txt").await?;

	// Bob ends the pairing while Alice is away. She hears it when she is back.
	stop(&alice.core).await?;
	let Node { core, _dir: dir } = alice;
	drop(core);
	let revoked = rpc(
		&bob.core,
		"action:network.device.revoke.input",
		json!({ "device_id": alice_id, "remove_from_library": false }),
	)
	.await?;
	assert_eq!(revoked["peer_notified"], false);
	let alice = start(dir).await?;
	devices_until(&alice.core, "unpaired", |devices| devices["total"] == 0).await?;
	let on_bob = rpc(&bob.core, "query:network.devices.list", json!({})).await?;
	assert_eq!(on_bob["total"], 0);
	assert_eq!(on_bob["unpairedCallers"], json!([]));
	Ok(())
}

/// 3.17.0 closes the stream on a device message from a node it does not know,
/// and refuses its Wingdrop messages in words.
#[tokio::test]
async fn a_peer_on_3_17_that_forgot_the_pairing_is_found_out() -> Result<()> {
	use tokio::io::AsyncWriteExt;

	let alice = node("Alice").await?;
	let networking = alice.core.networking().unwrap();
	let secret = iroh::SecretKey::generate();
	let old = iroh::Endpoint::builder(iroh::endpoint::presets::Minimal)
		.relay_mode(iroh::RelayMode::Disabled)
		.secret_key(secret.clone())
		.bind()
		.await?;

	let device_id = Uuid::new_v4();
	let mut info = stranger_info(device_id);
	info.network_fingerprint.node_id = secret.public().to_string();
	networking
		.device_registry()
		.write()
		.await
		.complete_pairing(
			device_id,
			info,
			SessionKeys::from_shared_secret(vec![5; 32]),
			None,
			PairingType::Direct,
			None,
			None,
		)
		.await?;

	let address = networking.get_node_addr()?.expect("Alice listens");
	let connection = old.connect(address, b"wingdrive/messaging/1").await?;
	let answering = tokio::spawn(async move {
		while let Ok((mut send, mut recv)) = connection.accept_bi().await {
			let mut length = [0u8; 4];
			recv.read_exact(&mut length).await.unwrap();
			let mut body = vec![0u8; u32::from_be_bytes(length) as usize];
			recv.read_exact(&mut body).await.unwrap();
			let message: Value = serde_json::from_slice(&body).unwrap();
			let Some(drop_id) = message.pointer("/Wingdrop/Cancelled/drop_id") else {
				continue;
			};
			let reply = json!({ "Wingdrop": { "Rejected": {
				"drop_id": drop_id, "reason": "Unknown device"
			} } })
			.to_string();
			send.write_all(&(reply.len() as u32).to_be_bytes())
				.await
				.unwrap();
			send.write_all(reply.as_bytes()).await.unwrap();
			send.flush().await.unwrap();
		}
	});
	devices_until(&alice.core, "a mismatch", |devices| {
		known_there(devices, false)
	})
	.await?;
	answering.abort();
	Ok(())
}

fn health(devices: &Value) -> Value {
	devices["devices"][0]["health"].clone()
}

/// A peer that vanishes in the middle of its handshake keeps nobody else waiting.
#[tokio::test]
async fn a_handshake_that_never_ends_does_not_hold_up_the_others() -> Result<()> {
	use iroh::{endpoint::presets, Endpoint, EndpointAddr, RelayMode, TransportAddr};
	use wing_core::service::network::core::MESSAGING_ALPN;

	let caller = || {
		Endpoint::builder(presets::Minimal)
			.relay_mode(RelayMode::Disabled)
			.bind()
	};
	let alice = node("Alice").await?;
	let endpoint = alice.core.networking().unwrap().endpoint().unwrap().clone();
	let port = endpoint
		.bound_sockets()
		.into_iter()
		.find(|address| address.is_ipv4())
		.unwrap()
		.port();
	let address = std::net::SocketAddr::from(([127, 0, 0, 1], port));

	// Alice hears the first caller, and her answers get lost.
	let lossy = tokio::net::UdpSocket::bind("127.0.0.1:0").await?;
	let through = lossy.local_addr()?;
	let lost = caller().await?;
	let to_alice = |address| EndpointAddr::from_parts(endpoint.id(), [TransportAddr::Ip(address)]);
	let dial = lost.connect(to_alice(through), MESSAGING_ALPN);
	let answered = async {
		let mut packet = [0u8; 65536];
		loop {
			let (length, from) = lossy.recv_from(&mut packet).await?;
			if from == address {
				return Ok::<_, anyhow::Error>(());
			}
			lossy.send_to(&packet[..length], address).await?;
		}
	};
	tokio::pin!(dial);
	tokio::select! {
		_ = &mut dial => panic!("nobody answered this one"),
		answered = tokio::time::timeout(Duration::from_secs(20), answered) => answered??,
	}

	let other = caller().await?;
	tokio::time::timeout(
		Duration::from_secs(10),
		other.connect(to_alice(address), MESSAGING_ALPN),
	)
	.await
	.map_err(|_| anyhow!("the lost handshake held up the next one"))??;
	Ok(())
}

/// The state follows the last connection, not any single one, and a peer's own
/// trouble is part of it.
#[tokio::test]
async fn a_device_is_offline_only_without_any_connection() -> Result<()> {
	use wing_core::service::network::core::{
		liveness::{OFFLINE_GRACE, SILENCE_LIMIT},
		EventLoopCommand, FILE_TRANSFER_ALPN,
	};

	let alice = node("Alice").await?;
	let bob = node("Bob").await?;
	pair(&alice, &bob).await?;
	let ok = json!({ "severity": "ok", "reasons": [] });
	let connected = devices_until(&alice.core, "ok", |devices| {
		health(devices) == ok && devices["devices"][0]["latencyMs"].is_number()
	})
	.await?;
	assert_eq!(connected["devices"][0]["isConnected"], true);
	// Any address of this machine will do, a public or a Tailscale one too, but not the relay.
	let method = &connected["devices"][0]["connectionMethod"];
	assert!(method.is_string() && method != "RelayProxy", "{method}");

	// One of several connections ends. The state holds, also after the grace.
	let networking = alice.core.networking().unwrap();
	let bob_node = bob.core.networking().unwrap().node_id();
	let extra = networking
		.endpoint()
		.unwrap()
		.connect(bob_node, FILE_TRANSFER_ALPN)
		.await?;
	networking
		.command_sender()
		.unwrap()
		.send(EventLoopCommand::TrackOutboundConnection {
			node_id: bob_node,
			conn: extra.clone(),
		})?;
	tokio::time::sleep(Duration::from_secs(1)).await;
	extra.close(0u32.into(), b"done");
	let held = tokio::time::Instant::now();
	while held.elapsed() < OFFLINE_GRACE + Duration::from_secs(3) {
		let devices = rpc(&alice.core, "query:network.devices.list", json!({})).await?;
		assert_eq!(health(&devices), ok);
		tokio::time::sleep(Duration::from_millis(250)).await;
	}

	// Bob cannot store files any more, and says so by himself.
	let in_the_way = bob._dir.path().join("in-the-way");
	std::fs::write(&in_the_way, b"")?;
	rpc(
		&bob.core,
		"action:config.app.update.input",
		json!({ "wingdrop_destination": in_the_way }),
	)
	.await?;
	devices_until(&alice.core, "unable to receive", |devices| {
		health(devices) == json!({ "severity": "error", "reasons": ["destination_not_writable"] })
	})
	.await?;
	rpc(
		&bob.core,
		"action:config.app.update.input",
		json!({ "wingdrop_destination": bob._dir.path() }),
	)
	.await?;
	devices_until(&alice.core, "ok again", |devices| health(devices) == ok).await?;

	// Bob vanishes without a goodbye.
	let gone = tokio::time::Instant::now();
	bob.core
		.networking()
		.unwrap()
		.endpoint()
		.unwrap()
		.close()
		.await;
	let away = json!({ "severity": "offline", "reasons": ["unreachable"] });
	devices_until(&alice.core, "offline", |devices| health(devices) == away).await?;
	let took = gone.elapsed();
	assert!(
		took >= OFFLINE_GRACE - Duration::from_secs(1),
		"no time to connect again: {took:?}"
	);
	assert!(
		took <= OFFLINE_GRACE + SILENCE_LIMIT + Duration::from_secs(5),
		"later than documented: {took:?}"
	);

	// He comes back, and this time he says that he quits.
	let bob = restart(bob).await?;
	devices_until(&alice.core, "back", |devices| health(devices) == ok).await?;
	stop(&bob.core).await?;
	let gone = tokio::time::Instant::now();
	devices_until(&alice.core, "offline", |devices| health(devices) == away).await?;
	assert!(gone.elapsed() < OFFLINE_GRACE, "a goodbye needs no grace");
	Ok(())
}

/// Alice with a library, Bob with an inbox, both paired.
struct Drops {
	alice: Node,
	bob: Node,
	library: Uuid,
	bob_id: Uuid,
	inbox: TempDir,
	outbox: TempDir,
}

async fn drops() -> Result<Drops> {
	let alice = node("Alice").await?;
	let library = alice
		.core
		.libraries
		.create_library("Drops".to_string(), None, alice.core.context.clone())
		.await?
		.id();
	let bob = node("Bob").await?;
	let (_, bob_id) = pair(&alice, &bob).await?;
	let inbox = TempDir::new()?;
	rpc(
		&bob.core,
		"action:config.app.update.input",
		json!({ "wingdrop_destination": inbox.path() }),
	)
	.await?;
	Ok(Drops {
		alice,
		bob,
		library,
		bob_id,
		inbox,
		outbox: TempDir::new()?,
	})
}

impl Drops {
	/// Makes `folder` the one that receives Bob's drops.
	async fn receive_in(&self, folder: &std::path::Path) -> Result<()> {
		rpc(
			&self.bob.core,
			"action:config.app.update.input",
			json!({ "wingdrop_destination": folder }),
		)
		.await?;
		Ok(())
	}

	/// Sends `path` and checks that it fails with `cause`, and that Bob is not
	/// asked.
	async fn refused(&self, path: &std::path::Path, cause: &str) -> Result<()> {
		let job = send_drop(&self.alice, self.library, self.bob_id, path).await?;
		let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
		let sent = loop {
			// An earlier drop may be the newest one until the job starts.
			let sent = outgoing_in_state(&self.alice.core, "failed").await?;
			if sent["job_id"] == job["id"] {
				break sent;
			}
			anyhow::ensure!(
				tokio::time::Instant::now() < deadline,
				"{path:?} did not fail"
			);
			tokio::time::sleep(Duration::from_millis(20)).await;
		};
		assert_eq!(sent["cause"], cause, "{sent}");
		assert!(sent["reason"].as_str().is_some_and(|r| !r.is_empty()));
		let received = rpc(
			&self.bob.core,
			"query:network.wingdrop.incoming",
			Value::Null,
		)
		.await?;
		assert_eq!(received, json!([]));
		Ok(())
	}

	/// Sends `path` and accepts it. Returns the ID of the drop.
	async fn send_and_accept(&self, path: &std::path::Path) -> Result<Value> {
		let name = path.file_name().unwrap().to_str().unwrap();
		send_drop(&self.alice, self.library, self.bob_id, path).await?;
		let offer = incoming_in_state(&self.bob.core, "pending", name).await?;
		rpc(
			&self.bob.core,
			"action:network.wingdrop.respond.input",
			json!({ "drop_id": offer["offer"]["id"], "accept": true }),
		)
		.await?;
		Ok(offer["offer"]["id"].clone())
	}

	/// Sends `path`, accepts it and returns once `bytes` of it arrived.
	async fn send_until(&self, path: &std::path::Path, bytes: u64) -> Result<Value> {
		let name = path.file_name().unwrap().to_str().unwrap();
		self.send_and_accept(path).await?;
		loop {
			let drop = incoming_in_state(&self.bob.core, "receiving", name).await?;
			if drop["received_bytes"].as_u64() >= Some(bytes) {
				return Ok(drop["offer"]["id"].clone());
			}
			tokio::time::sleep(Duration::from_millis(10)).await;
		}
	}
}

/// What tells whether a file was written again.
fn written(path: &std::path::Path) -> Result<(u64, std::time::SystemTime)> {
	let meta = std::fs::metadata(path)?;
	Ok((meta.len(), meta.modified()?))
}

/// Either device restarts in the middle of a folder. The drop goes on without a
/// new question, and the files that had arrived stay as they are.
#[tokio::test]
async fn an_accepted_drop_goes_on_after_either_device_restarts() -> Result<()> {
	const FILES: usize = 6;
	const SIZE: usize = 8 << 20;

	let mut drops = drops().await?;
	for receiver_restarts in [true, false] {
		let name = format!("set-{receiver_restarts}");
		let folder = drops.outbox.path().join(&name);
		std::fs::create_dir(&folder)?;
		for file in 0..FILES {
			let content: Vec<u8> = (0..SIZE).map(|at| (at / 7 + file) as u8).collect();
			std::fs::write(folder.join(format!("{file}.bin")), content)?;
		}
		let id = drops
			.send_until(&folder, (SIZE * 2 + SIZE / 2) as u64)
			.await?;

		let arrived = drops.inbox.path().join(&name);
		let landed = || -> Result<Vec<_>> {
			let mut landed = Vec::new();
			for file in 0..FILES {
				let path = arrived.join(format!("{file}.bin"));
				if path.exists() && written(&path)?.0 == SIZE as u64 {
					landed.push((path.clone(), written(&path)?));
				}
			}
			Ok(landed)
		};
		let before;
		if receiver_restarts {
			stop(&drops.bob.core).await?;
			before = landed()?;
			assert!(before.len() < FILES, "the drop was over before the restart");
			outgoing_in_state(&drops.alice.core, "paused").await?;
			drops.bob = restart(drops.bob).await?;
		} else {
			stop(&drops.alice.core).await?;
			before = landed()?;
			assert!(before.len() < FILES, "the drop was over before the restart");
			incoming_in_state(&drops.bob.core, "paused", &name).await?;
			drops.alice = restart(drops.alice).await?;
		}
		assert!(!before.is_empty());

		let received = incoming_in_state(&drops.bob.core, "completed", &name).await?;
		assert_eq!(received["offer"]["id"], id);
		let sent = outgoing_in_state(&drops.alice.core, "completed").await?;
		assert_eq!(sent["drop_id"], id);
		for file in 0..FILES {
			let file = format!("{file}.bin");
			assert!(
				std::fs::read(arrived.join(&file))? == std::fs::read(folder.join(&file))?,
				"{file} differs"
			);
		}
		for (path, was) in before {
			assert_eq!(written(&path)?, was, "{} was sent again", path.display());
		}
		assert_eq!(std::fs::read_dir(&arrived)?.count(), FILES);
	}
	Ok(())
}

/// A file that changes while the drop is paused never joins the part that was
/// already there.
#[tokio::test]
async fn a_paused_drop_refuses_a_file_that_changed() -> Result<()> {
	let mut drops = drops().await?;
	let file = drops.outbox.path().join("draft.bin");
	std::fs::write(&file, vec![1; 32 << 20])?;
	let id = drops.send_until(&file, 6 << 20).await?;
	stop(&drops.bob.core).await?;
	outgoing_in_state(&drops.alice.core, "paused").await?;
	assert!(
		std::fs::read_dir(drops.inbox.path())?.count() > 0,
		"nothing kept"
	);

	std::fs::write(&file, vec![2; 32 << 20])?;
	drops.bob = restart(drops.bob).await?;
	let sent = outgoing_in_state(&drops.alice.core, "failed").await?;
	assert_eq!(
		(&sent["drop_id"], &sent["cause"]),
		(&id, &json!("source_changed"))
	);
	let received = incoming_in_state(&drops.bob.core, "cancelled", "draft.bin").await?;
	assert_eq!(received["cause"], "source_changed");
	// The end is recorded before the partial file goes.
	let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
	while std::fs::read_dir(drops.inbox.path())?.count() > 0 {
		anyhow::ensure!(
			tokio::time::Instant::now() < deadline,
			"the partial file stays"
		);
		tokio::time::sleep(Duration::from_millis(20)).await;
	}
	Ok(())
}

/// Keeps a worker busy until it is cancelled or paused.
#[derive(Debug, serde::Serialize, serde::Deserialize)]
struct BusyJob;

/// How many workers run a `BusyJob`.
static BUSY: AtomicUsize = AtomicUsize::new(0);

impl Job for BusyJob {
	const NAME: &'static str = "test_busy_job";
}

impl DynJob for BusyJob {
	fn job_name(&self) -> &'static str {
		Self::NAME
	}
}

#[async_trait::async_trait]
impl JobHandler for BusyJob {
	type Output = JobOutput;

	async fn run(&mut self, ctx: JobContext<'_>) -> JobResult<JobOutput> {
		BUSY.fetch_add(1, Ordering::SeqCst);
		loop {
			ctx.check_interrupt().await?;
			tokio::time::sleep(Duration::from_millis(10)).await;
		}
	}
}

erased_job!(BusyJob);

/// Nothing of a job runs while it waits for a worker, so nothing of it could tell the receiver
/// that it was cancelled.
#[tokio::test]
async fn the_receiver_hears_of_the_cancel_of_a_resumed_drop_that_waits() -> Result<()> {
	let drops = drops().await?;
	let library = drops
		.alice
		.core
		.libraries
		.get_library(drops.library)
		.await
		.unwrap();
	let control = |request: &'static str, job: Value| {
		RpcServer::execute_json_operation(
			match request {
				"pause" => "action:jobs.pause.input",
				"resume" => "action:jobs.resume.input",
				_ => "action:jobs.cancel.input",
			},
			Some(drops.library),
			json!({ "job_id": job }),
			&drops.alice.core,
		)
	};
	let file = drops.outbox.path().join("halfway.bin");
	std::fs::File::create(&file)?.set_len(2 << 30)?;
	let id = drops.send_until(&file, 1 << 20).await?;
	let sent = outgoing_in_state(&drops.alice.core, "sending").await?;
	assert_eq!(sent["drop_id"], id);
	let job = sent["job_id"].clone();
	let answer = control("pause", job.clone())
		.await
		.map_err(anyhow::Error::msg)?;
	assert_eq!(answer["success"], true);
	outgoing_in_state(&drops.alice.core, "paused").await?;

	// Every worker gets one of these, however many jobs went before.
	let workers = std::thread::available_parallelism()?.get().div_ceil(2);
	for _ in 0..2 * workers {
		library.jobs().dispatch(BusyJob).await?;
	}
	let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
	while BUSY.load(Ordering::SeqCst) < (std::thread::available_parallelism()?.get() / 2).max(1) {
		anyhow::ensure!(tokio::time::Instant::now() < deadline, "a worker is free");
		tokio::time::sleep(Duration::from_millis(10)).await;
	}

	let answer = control("resume", job.clone())
		.await
		.map_err(anyhow::Error::msg)?;
	assert_eq!(answer["success"], true);
	let info = library
		.jobs()
		.get_job_info(serde_json::from_value(job.clone())?)
		.await?
		.unwrap();
	assert_eq!(serde_json::to_value(info.status)?, "queued");
	let answer = control("cancel", job).await.map_err(anyhow::Error::msg)?;
	assert_eq!(answer["success"], true);
	let sent = outgoing_in_state(&drops.alice.core, "cancelled").await?;
	assert_eq!(
		(&sent["drop_id"], &sent["cause"]),
		(&id, &json!("sender_cancelled"))
	);
	let received = incoming_in_state(&drops.bob.core, "cancelled", "halfway.bin").await?;
	assert_eq!(received["offer"]["id"], id);
	assert_eq!(received["cause"], "sender_cancelled");

	// A drop that no worker took yet has offered nothing, so there is nobody to tell.
	let small = drops.outbox.path().join("small.txt");
	std::fs::write(&small, "small")?;
	let job = send_drop(&drops.alice, drops.library, drops.bob_id, &small).await?;
	let answer = control("cancel", job["id"].clone())
		.await
		.map_err(anyhow::Error::msg)?;
	assert_eq!(answer["success"], true);
	let known = |drops: Value| drops.as_array().map_or(0, Vec::len);
	let query = "query:network.wingdrop.outgoing";
	assert_eq!(known(rpc(&drops.alice.core, query, Value::Null).await?), 1);
	let query = "query:network.wingdrop.incoming";
	assert_eq!(known(rpc(&drops.bob.core, query, Value::Null).await?), 1);
	Ok(())
}

/// The cancel comes while the job stops for its pause. Either the job ends its drop, or the job
/// manager does it afterwards.
#[tokio::test]
async fn a_drop_that_is_cancelled_with_its_pause_ends_once() -> Result<()> {
	let drops = drops().await?;
	let library = drops
		.alice
		.core
		.libraries
		.get_library(drops.library)
		.await
		.unwrap();
	let file = drops.outbox.path().join("halfway.bin");
	std::fs::File::create(&file)?.set_len(2 << 30)?;
	let id = drops.send_until(&file, 1 << 20).await?;
	let sent = outgoing_in_state(&drops.alice.core, "sending").await?;
	let job = serde_json::from_value(sent["job_id"].clone())?;

	let jobs = library.jobs();
	let handle = jobs.get_job(job).await.unwrap();
	let cancel = async {
		while handle.status() != JobStatus::Paused {
			tokio::task::yield_now().await;
		}
		jobs.cancel_job(job).await
	};
	let (_, cancelled) = tokio::join!(jobs.pause_job(job), cancel);
	cancelled?;

	let sent = outgoing_in_state(&drops.alice.core, "cancelled").await?;
	assert_eq!(
		(&sent["drop_id"], &sent["cause"]),
		(&id, &json!("sender_cancelled"))
	);
	let received = incoming_in_state(&drops.bob.core, "cancelled", "halfway.bin").await?;
	assert_eq!(received["offer"]["id"], id);
	assert_eq!(received["cause"], "sender_cancelled");
	for core in [&drops.alice.core, &drops.bob.core] {
		let ended = history(core).await?;
		assert_eq!(ended.len(), 1, "{ended:?}");
	}
	Ok(())
}

/// A server nobody looks at must not keep a sender waiting for an answer that
/// cannot be given.
#[tokio::test(flavor = "multi_thread")]
async fn a_drop_that_cannot_be_stored_is_refused_before_anybody_answers() -> Result<()> {
	let drops = drops().await?;
	let status = rpc(&drops.bob.core, "query:core.status", Value::Null).await?;
	let folder = &status["wingdrop"];
	assert_eq!(folder["path"], json!(drops.inbox.path()));
	assert_eq!(folder["source"], "settings");
	assert_eq!(folder["lost_with_container"], false);
	let free = folder["free_bytes"]
		.as_u64()
		.ok_or_else(|| anyhow!("no free space in {folder}"))?;

	// One byte more than the disk holds, without writing it.
	let large = drops.outbox.path().join("large.bin");
	std::fs::File::create(&large)?.set_len(free + 1)?;
	drops.refused(&large, "no_space").await?;

	let small = drops.outbox.path().join("small.txt");
	std::fs::write(&small, "hello")?;
	let in_the_way = drops.bob._dir.path().join("in-the-way");
	std::fs::write(&in_the_way, b"")?;
	drops.receive_in(&in_the_way).await?;
	drops.refused(&small, "not_writable").await?;
	let status = rpc(&drops.bob.core, "query:core.status", Value::Null).await?;
	assert_eq!(status["wingdrop"]["state"], "not_writable");

	// With the folder back, the same file is offered as usual.
	drops.receive_in(drops.inbox.path()).await?;
	drops.send_and_accept(&small).await?;
	incoming_in_state(&drops.bob.core, "completed", "small.txt").await?;
	Ok(())
}

/// The drops of `core` that ended, newest first.
async fn history(core: &Arc<Core>) -> Result<Vec<Value>> {
	let page = rpc(core, "query:network.wingdrop.history", json!({})).await?;
	assert_eq!(page["next"], Value::Null);
	let entries = page["entries"].as_array().cloned().unwrap_or_default();
	assert_eq!(page["total"], entries.len());
	Ok(entries)
}

/// Every way a drop ends is still known on both devices after a restart, and
/// what a failed one did not deliver joins the files that arrived.
#[tokio::test(flavor = "multi_thread")]
async fn both_devices_remember_their_drops_and_send_what_is_missing() -> Result<()> {
	let mut drops = drops().await?;
	let small = drops.outbox.path().join("small.txt");
	std::fs::write(&small, "hello")?;
	let offer = |name: &'static str| {
		let (alice, bob) = (&drops.alice, &drops.bob);
		let (library, bob_id, path) = (drops.library, drops.bob_id, drops.outbox.path().join(name));
		async move {
			send_drop(alice, library, bob_id, &path).await?;
			let received = incoming_in_state(&bob.core, "pending", name).await?;
			Ok::<_, anyhow::Error>(received["offer"]["id"].clone())
		}
	};
	let respond = |id: Value, accept: bool| {
		rpc(
			&drops.bob.core,
			"action:network.wingdrop.respond.input",
			json!({ "drop_id": id, "accept": accept }),
		)
	};

	// Delivered.
	drops.send_and_accept(&small).await?;
	outgoing_in_state(&drops.alice.core, "completed").await?;
	// Declined.
	respond(offer("small.txt").await?, false).await?;
	outgoing_in_state(&drops.alice.core, "declined").await?;
	// Stopped by the sender.
	offer("small.txt").await?;
	let sent = outgoing_in_state(&drops.alice.core, "waiting").await?;
	RpcServer::execute_json_operation(
		"action:jobs.cancel.input",
		Some(drops.library),
		json!({ "job_id": sent["job_id"] }),
		&drops.alice.core,
	)
	.await
	.map_err(anyhow::Error::msg)?;
	outgoing_in_state(&drops.alice.core, "cancelled").await?;
	incoming_in_state(&drops.bob.core, "cancelled", "small.txt").await?;
	// Nobody answered.
	drops
		.bob
		.core
		.context
		.wingdrop
		.set_time_to_answer(Duration::from_secs(2));
	offer("small.txt").await?;
	outgoing_in_state(&drops.alice.core, "expired").await?;
	drops
		.bob
		.core
		.context
		.wingdrop
		.set_time_to_answer(Duration::from_secs(300));
	// Failed after the first of three files.
	let set = drops.outbox.path().join("set");
	std::fs::create_dir(&set)?;
	for name in ["a.txt", "b.txt", "c.txt"] {
		std::fs::write(set.join(name), name)?;
	}
	let failed = offer("set").await?;
	std::fs::remove_file(set.join("b.txt"))?;
	respond(failed.clone(), true).await?;
	outgoing_in_state(&drops.alice.core, "failed").await?;
	incoming_in_state(&drops.bob.core, "cancelled", "set").await?;

	let arrived = drops.inbox.path().join("set");
	let first = written(&arrived.join("a.txt"))?;
	assert_eq!(std::fs::read_dir(&arrived)?.count(), 1);

	stop(&drops.alice.core).await?;
	stop(&drops.bob.core).await?;
	drops.alice = restart(drops.alice).await?;
	drops.bob = restart(drops.bob).await?;
	let expected = ["failed", "expired", "cancelled", "declined", "completed"];
	for (core, direction, name) in [
		(&drops.alice.core, "sent", "Bob"),
		(&drops.bob.core, "received", "Alice"),
	] {
		let entries = history(core).await?;
		let results: Vec<_> = entries.iter().map(|entry| &entry["result"]).collect();
		assert_eq!(results, expected, "{direction}");
		for entry in &entries {
			assert_eq!(entry["direction"], direction);
			assert_eq!(entry["device_name"], name);
		}
		assert_eq!(entries[0]["drop_id"], failed);
		assert_eq!(
			(&entries[0]["arrived_files"], &entries[0]["file_count"]),
			(&json!(1), &json!(3))
		);
		assert_eq!(entries[2]["cause"], "sender_cancelled");
		assert_eq!(entries[4]["arrived_files"], 1);
	}
	let files = |core: &Arc<Core>| {
		let core = core.clone();
		let input = json!({ "drop_id": failed });
		async move {
			let page = rpc(&core, "query:network.wingdrop.history_files", input).await?;
			let names: Vec<_> = page["files"]
				.as_array()
				.cloned()
				.unwrap_or_default()
				.iter()
				.map(|file| {
					let name = file["name"].as_str().unwrap_or_default();
					(name.replace('\\', "/"), file["arrived"] == true)
				})
				.collect();
			Ok::<_, anyhow::Error>((names, page["unlisted"].clone()))
		}
	};
	let (a, b, c) = ("set/a.txt", "set/b.txt", "set/c.txt");
	assert_eq!(
		files(&drops.alice.core).await?,
		(
			vec![(b.into(), false), (c.into(), false), (a.into(), true)],
			json!(0)
		)
	);
	// Bob never heard the names of the others.
	assert_eq!(
		files(&drops.bob.core).await?,
		(vec![(a.into(), true)], json!(2))
	);

	// Only the two missing files go out, into the folder that is there.
	std::fs::write(set.join("b.txt"), "b.txt")?;
	let entries = history(&drops.alice.core).await?;
	assert_eq!(entries[0]["can_retry"], true);
	devices_until(&drops.alice.core, "connected", |devices| {
		devices["devices"][0]["isConnected"] == true
	})
	.await?;
	let retry = RpcServer::execute_json_operation(
		"action:network.wingdrop.retry.input",
		Some(drops.library),
		json!({ "drop_id": failed }),
		&drops.alice.core,
	)
	.await
	.map_err(anyhow::Error::msg)?;
	assert_eq!(retry["gone_files"], 0);
	let offer = incoming_in_state(&drops.bob.core, "pending", "set").await?;
	assert_eq!(offer["offer"]["id"], retry["drop_id"]);
	assert_eq!(offer["offer"]["file_count"], 2);
	rpc(
		&drops.bob.core,
		"action:network.wingdrop.respond.input",
		json!({ "drop_id": retry["drop_id"], "accept": true }),
	)
	.await?;
	incoming_in_state(&drops.bob.core, "completed", "set").await?;
	outgoing_in_state(&drops.alice.core, "completed").await?;
	for name in ["a.txt", "b.txt", "c.txt"] {
		assert_eq!(std::fs::read_to_string(arrived.join(name))?, name);
	}
	assert_eq!(std::fs::read_dir(&arrived)?.count(), 3);
	assert_eq!(std::fs::read_dir(drops.inbox.path())?.count(), 2);
	assert_eq!(written(&arrived.join("a.txt"))?, first);

	// The newer drop takes over from the one it continues.
	let entries = history(&drops.alice.core).await?;
	assert_eq!(entries[0]["continues"], failed);
	assert_eq!(entries[0]["result"], "completed");
	assert!(entries[..2].iter().all(|entry| entry["can_retry"] == false));

	// Forgetting is for one device alone, and leaves the files.
	let cleared = rpc(
		&drops.bob.core,
		"action:network.wingdrop.clear_history.input",
		json!({}),
	)
	.await?;
	assert_eq!(cleared["removed"], 6);
	assert_eq!(history(&drops.bob.core).await?, Vec::<Value>::new());
	assert_eq!(std::fs::read_dir(&arrived)?.count(), 3);
	assert_eq!(history(&drops.alice.core).await?.len(), 6);
	Ok(())
}
