//! Interactive flows driven through a terminal: `library sync-setup setup`, `location add` and
//! `network pair join` without arguments.

use super::scripted::{capture_tty, Script};
use super::*;
use wing_core::domain::volume::{Volume, VolumeFingerprint, VolumeType};

const DOWN: &str = "\x1b[B";
const ENTER: &str = "\r";
const PHONE: &str = "550e8400-e29b-41d4-a716-446655440020";
const TABLET: &str = "550e8400-e29b-41d4-a716-446655440021";
const REMOTE_LIBRARY: &str = "550e8400-e29b-41d4-a716-446655440022";

fn paired_device(id: &str, connected: bool) -> Value {
	json!({"id":id,"name":"Phone","deviceType":"phone","osVersion":"iOS 18","appVersion":"3.9.0",
		"isConnected":connected,"lastSeen":"2026-01-01T00:00:00Z"})
}

fn discovery(online: bool, libraries: Vec<Value>) -> Value {
	json!({"deviceId":PHONE,"deviceName":"Phone","libraries":libraries,"isOnline":online})
}

fn remote_library() -> Value {
	let stats = json!({"total_files":3,"total_size":10,"location_count":1,"tag_count":0,
		"thumbnail_count":0,"database_size":0,"last_indexed":null,"updated_at":"2026-01-01T00:00:00Z"});
	json!({"id":REMOTE_LIBRARY,"name":"Phone Photos","description":null,
		"createdAt":"2026-01-01T00:00:00Z","statistics":stats})
}

fn setup_script(devices: Vec<Value>, discovered: Value) -> Script {
	Script::with_library()
		.ok("query:core.status", core_status("node"))
		.ok(
			"query:network.devices.list",
			json!({"devices":devices,"total":2,"connected":1}),
		)
		.ok("query:network.sync_setup.discover", discovered)
		.ok(
			"action:network.sync_setup.input",
			json!({"success":true,"localLibraryId":LIBRARY,"remoteLibraryId":REMOTE_LIBRARY,
				"devicesRegistered":true,"message":"registered"}),
		)
}

const SETUP: &[&str] = &["wing", "library", "sync-setup", "setup"];

#[tokio::test]
async fn interactive_sync_setup_joins_the_remote_library_of_the_chosen_device() {
	// Two paired devices with the same name, system and state: the second one is chosen.
	let daemon = setup_script(
		vec![paired_device(PHONE, false), paired_device(TABLET, false)],
		discovery(true, vec![remote_library()]),
	)
	.start()
	.await;
	let out = capture_tty(
		&daemon,
		SETUP,
		&[
			("Select local library to sync", ENTER),
			(
				"Select remote device to sync with",
				&format!("{DOWN}{ENTER}"),
			),
			("Select sync action", &format!("{DOWN}{ENTER}")),
			("Select remote library to join", ENTER),
		],
	)
	.await;
	out.ok()
		.has("Selected local library: isolated")
		.has("Will join remote library: Phone Photos")
		.has("Library sync setup successful")
		.has("Remote library: 550e8400-e29b-41d4-a716-446655440022");
	let input = daemon.payload("action:network.sync_setup.input");
	assert_eq!(input["remoteDeviceId"], TABLET);
	assert_eq!(input["localLibraryId"], LIBRARY);
	assert_eq!(input["remoteLibraryId"], REMOTE_LIBRARY);
	assert_eq!(input["localDeviceId"], LIBRARY);
	assert_eq!(input["leaderDeviceId"], LIBRARY);
	assert_eq!(input["action"]["type"], "joinRemoteLibrary");
	assert_eq!(input["action"]["remoteLibraryName"], "Phone Photos");
	assert_eq!(
		daemon.payload("query:network.sync_setup.discover")["deviceId"],
		TABLET
	);
}

#[tokio::test]
async fn interactive_sync_setup_shares_the_local_library() {
	let daemon = setup_script(vec![paired_device(PHONE, true)], discovery(true, vec![]))
		.start()
		.await;
	capture_tty(
		&daemon,
		SETUP,
		&[
			("Select local library to sync", ENTER),
			("Select remote device to sync with", ENTER),
			("Select sync action", ENTER),
		],
	)
	.await
	.ok()
	.has("Will share library 'isolated' to remote device 'Phone'");
	let input = daemon.payload("action:network.sync_setup.input");
	assert_eq!(input["remoteDeviceId"], PHONE);
	assert_eq!(input["remoteLibraryId"], Value::Null);
	assert_eq!(input["action"]["type"], "shareLocalLibrary");
	assert_eq!(input["action"]["libraryName"], "isolated");
}

#[tokio::test]
async fn interactive_sync_setup_stops_on_unavailable_choices() {
	// Merging is not implemented; joining needs a remote library; the device must be online.
	for (online, libraries, action, error) in [
		(
			true,
			vec![remote_library()],
			format!("{DOWN}{DOWN}{ENTER}"),
			"Library merging is not yet implemented",
		),
		(
			true,
			vec![],
			format!("{DOWN}{ENTER}"),
			"No libraries found on remote device",
		),
	] {
		let daemon = setup_script(
			vec![paired_device(PHONE, true)],
			discovery(online, libraries),
		)
		.start()
		.await;
		capture_tty(
			&daemon,
			SETUP,
			&[
				("Select local library to sync", ENTER),
				("Select remote device to sync with", ENTER),
				("Select sync action", &action),
			],
		)
		.await
		.failed_with(error);
		assert!(!daemon.called("action:network.sync_setup.input"));
	}

	let daemon = setup_script(vec![paired_device(PHONE, true)], discovery(false, vec![]))
		.start()
		.await;
	capture_tty(
		&daemon,
		SETUP,
		&[
			("Select local library to sync", ENTER),
			("Select remote device to sync with", ENTER),
		],
	)
	.await
	.failed_with("Remote device Phone is not online");

	let daemon = setup_script(vec![], discovery(true, vec![])).start().await;
	capture_tty(&daemon, SETUP, &[("Select local library to sync", ENTER)])
		.await
		.failed_with("No paired devices found");
}

fn location_added() -> Value {
	serde_json::to_value(
		wing_core::ops::locations::add::output::LocationAddOutput::new(
			library(),
			wing_core::domain::addressing::WingPath::local("fixture"),
			None,
		),
	)
	.unwrap()
}

#[tokio::test]
async fn interactive_location_add_validates_a_local_folder_and_asks_for_the_mode() {
	let folder = tempfile::tempdir().unwrap();
	let daemon = Script::with_library()
		.ok("action:locations.add.input", location_added())
		.start()
		.await;
	let path = format!("{}{ENTER}", folder.path().display());
	capture_tty(
		&daemon,
		&["wing", "location", "add"],
		&[
			("What type of location would you like to add?", ENTER),
			("Enter the local path", &path),
			("Location name", &format!("Docs{ENTER}")),
			("Select indexing mode", &format!("{DOWN}{DOWN}{ENTER}")),
		],
	)
	.await
	.ok()
	.has("Added location");
	let input = daemon.payload("action:locations.add.input");
	assert_eq!(input["name"], "Docs");
	assert_eq!(input["mode"], "Deep");
	assert_eq!(
		input["path"],
		serde_json::to_value(wing_core::domain::addressing::WingPath::local(
			folder.path()
		))
		.unwrap()
	);

	let file = folder.path().join("note.txt");
	std::fs::write(&file, "x").unwrap();
	for (target, error) in [
		(folder.path().join("missing"), "Path does not exist"),
		(file, "Path must be a directory"),
	] {
		let daemon = Script::with_library().start().await;
		capture_tty(
			&daemon,
			&["wing", "location", "add"],
			&[
				("What type of location would you like to add?", ENTER),
				(
					"Enter the local path",
					&format!("{}{ENTER}", target.display()),
				),
			],
		)
		.await
		.failed_with(error);
		assert!(!daemon.called("action:locations.add.input"));
	}
}

fn cloud_volume() -> Value {
	let mut volume = Volume::new(
		library(),
		VolumeFingerprint::from_hex("0123456789abcdef"),
		"Fixture bucket".into(),
		std::path::PathBuf::from("s3://fixture-bucket"),
	);
	volume.track(Some(library()));
	volume.volume_type = VolumeType::Network;
	serde_json::to_value(volume).unwrap()
}

#[tokio::test]
async fn interactive_location_add_builds_a_cloud_path_inside_the_chosen_volume() {
	let daemon = Script::with_library()
		.ok("query:volumes.list", json!({"volumes":[cloud_volume()]}))
		.ok("action:locations.add.input", location_added())
		.start()
		.await;
	capture_tty(
		&daemon,
		&["wing", "location", "add"],
		&[
			(
				"What type of location would you like to add?",
				&format!("{DOWN}{ENTER}"),
			),
			("Select cloud volume", ENTER),
			("Enter path within volume", &format!("photos{ENTER}")),
			("Location name", ENTER),
			("Select indexing mode", &format!("{DOWN}{ENTER}")),
		],
	)
	.await
	.ok();
	assert_eq!(
		daemon.payload("query:volumes.list"),
		json!({"filter":"TrackedOnly"})
	);
	let input = daemon.payload("action:locations.add.input");
	assert_eq!(input["name"], Value::Null);
	assert_eq!(input["mode"], "Shallow");
	let expected =
		wing_core::domain::addressing::WingPath::from_uri("s3://fixture-bucket/photos").unwrap();
	assert_eq!(input["path"], serde_json::to_value(expected).unwrap());

	let daemon = Script::with_library()
		.ok("query:volumes.list", json!({"volumes":[]}))
		.start()
		.await;
	capture_tty(
		&daemon,
		&["wing", "location", "add"],
		&[(
			"What type of location would you like to add?",
			&format!("{DOWN}{ENTER}"),
		)],
	)
	.await
	.failed_with("No cloud volumes found");
}

fn network_status(relay: Option<&str>) -> Value {
	json!({"running":true,"node_id":"local-node","addresses":[],"paired_devices":0,
		"connected_devices":0,"version":"test","relay_url":relay})
}

fn joined() -> Value {
	json!({"paired_device_id":PHONE,"device_name":"Phone"})
}

#[tokio::test]
async fn interactive_pair_join_on_the_local_network_sends_the_words() {
	let daemon = Script::with_library()
		.ok("query:network.status", network_status(None))
		.ok("action:network.pair.join.input", joined())
		.start()
		.await;
	capture_tty(
		&daemon,
		&["wing", "network", "pair", "join"],
		&[
			(
				"Enter the 12-word pairing code",
				&format!("alpha beta gamma{ENTER}"),
			),
			("Select pairing mode", ENTER),
		],
	)
	.await
	.ok()
	.has("Paired with Phone");
	let input = daemon.payload("action:network.pair.join.input");
	assert_eq!(input["code"], "alpha beta gamma");
	assert_eq!(input["node_id"], Value::Null);
}

#[tokio::test]
async fn interactive_pair_join_through_a_relay_builds_the_qr_payload() {
	for (relay, relay_answer, expected_relay) in [
		(None, "https://relay.example", "https://relay.example"),
		(
			Some("https://default.example"),
			"",
			"https://default.example",
		),
	] {
		let daemon = Script::with_library()
			.ok("query:network.status", network_status(relay))
			.ok("action:network.pair.join.input", joined())
			.start()
			.await;
		let relay_hint = match relay {
			Some(_) => "3. Relay URL (default: https://default.example)",
			None => "3. Relay URL (from the QR code or pairing output)",
		};
		capture_tty(
			&daemon,
			&["wing", "network", "pair", "join"],
			&[
				(
					"Enter the 12-word pairing code",
					&format!("alpha beta{ENTER}"),
				),
				("Select pairing mode", &format!("{DOWN}{ENTER}")),
				(relay_hint, ""),
				("Node ID", &format!("node-7{ENTER}")),
				("Session ID", &format!("session-9{ENTER}")),
				("Relay URL", &format!("{relay_answer}{ENTER}")),
			],
		)
		.await
		.ok();
		let input = daemon.payload("action:network.pair.join.input");
		assert_eq!(input["node_id"], "node-7");
		let code: Value = serde_json::from_str(input["code"].as_str().unwrap()).unwrap();
		assert_eq!(
			code,
			json!({"version":1,"words":"alpha beta","node_id":"node-7",
				"relay_url":expected_relay,"session_id":"session-9"})
		);
	}
}
