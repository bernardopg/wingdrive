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

use std::{sync::Arc, time::Duration};

use anyhow::{anyhow, Result};
use serde_json::{json, Value};
use tempfile::TempDir;
use uuid::Uuid;
use wing_core::{
	infra::daemon::rpc::RpcServer,
	service::network::{
		device::{DeviceInfo, DeviceType, PairingType, SessionKeys},
		protocol::{MessagingProtocolHandler, ProtocolHandler},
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
		last_seen: chrono::Utc::now(),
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
		("one two three", None, "Invalid pairing code"),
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
	alice
		.core
		.libraries
		.create_library("Shared Notes".to_string(), None, alice.core.context.clone())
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

	let discovered = tokio::time::timeout(
		Duration::from_secs(30),
		rpc(
			&bob.core,
			"query:network.sync_setup.discover",
			json!({ "deviceId": alice_id }),
		),
	)
	.await??;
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

	let library = core
		.libraries
		.create_library("Photos".to_string(), None, core.context.clone())
		.await?;

	let discovered = library_request(
		&handler,
		peer,
		json!({ "type": "discovery_request", "request_id": Uuid::new_v4() }),
	)
	.await?;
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

	// Unknown libraries are errors for the state and registration requests.
	let unknown = Uuid::new_v4();
	assert!(library_request(
		&handler,
		peer,
		json!({
			"type": "library_state_request",
			"request_id": Uuid::new_v4(),
			"library_id": unknown,
		}),
	)
	.await
	.is_err());
	assert!(library_request(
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
	.await
	.is_err());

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
