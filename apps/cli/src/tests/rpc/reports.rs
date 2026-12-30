//! What each command prints and sends for the daemon answers the older RPC cases left out:
//! empty and failed results, optional fields, confirmations and the error paths of each domain.

use super::scripted::{capture, capture_in, run_in_dir, run_in_process, Script};
use super::*;
use wing_core::domain::addressing::WingPath;

const PEER: &str = "550e8400-e29b-41d4-a716-446655440030";
const SECOND_LIBRARY: &str = "550e8400-e29b-41d4-a716-446655440031";

fn receipt() -> Value {
	json!({"id":TAG,"job_name":"fixture"})
}

fn two_libraries() -> Script {
	Script::default().ok(
		"query:libraries.list",
		json!([
			{ "id": LIBRARY, "name": "first", "path": "first", "stats": null },
			{ "id": SECOND_LIBRARY, "name": "second", "path": "second", "stats": null }
		]),
	)
}

fn no_libraries() -> Script {
	Script::default().ok("query:libraries.list", json!([]))
}

async fn human(daemon: &super::scripted::Daemon, args: &[&str]) -> super::scripted::Captured {
	capture(daemon, args, OutputFormat::Human, None).await
}

async fn error_of(daemon: &super::scripted::Daemon, args: &[&str]) -> String {
	format!(
		"{:#}",
		run_in_process(daemon, args, OutputFormat::Human)
			.await
			.unwrap_err()
	)
}

// --- library ---------------------------------------------------------------------------------

fn library_info(device_count: u32) -> Value {
	let now = wing_core::timestamp::Timestamp::parse_from_rfc3339("2026-02-03T04:05:06Z").unwrap();
	let mut info = wing_core::domain::Library {
		id: library(),
		name: "isolated".into(),
		description: None,
		path: "fixture".into(),
		created_at: now,
		updated_at: now,
		settings: Default::default(),
		statistics: Default::default(),
	};
	info.statistics.device_count = device_count;
	info.statistics.last_indexed = Some(now);
	info.settings.max_file_size = Some(1024);
	serde_json::to_value(info).unwrap()
}

#[tokio::test]
async fn library_list_without_libraries_says_so() {
	let daemon = no_libraries().start().await;
	human(&daemon, &["wing", "library", "list"])
		.await
		.ok()
		.has("No libraries found");
}

#[tokio::test]
async fn library_commands_without_a_library_explain_what_is_missing() {
	let daemon = no_libraries().start().await;
	for args in [
		vec!["wing", "library", "info"],
		vec!["wing", "library", "rename", "new name"],
		vec!["wing", "library", "export", "out"],
	] {
		let error = error_of(&daemon, &args).await;
		assert!(
			error.contains("No library specified and no current library set"),
			"{args:?}: {error}"
		);
	}
}

#[tokio::test]
async fn library_info_reports_sharing_size_limit_and_last_index() {
	let daemon = Script::with_library()
		.ok("query:libraries.info", library_info(3))
		.start()
		.await;
	human(&daemon, &["wing", "library", "info"])
		.await
		.ok()
		.has("Sync: shared with 2 other device(s)")
		.has("Max file size: 1024 bytes")
		.has("Last indexed: 2026-02-03 04:05:06 UTC");
}

#[tokio::test]
async fn library_switch_by_id_persists_the_choice() {
	let daemon = two_libraries().start().await;
	let root = tempfile::tempdir().unwrap();
	run_in_dir(
		&daemon,
		&["wing", "library", "switch", "--library-id", SECOND_LIBRARY],
		OutputFormat::Human,
		root.path(),
	)
	.await
	.unwrap();
	let config = crate::config::CliConfig::load(&root.path().to_path_buf()).unwrap();
	assert_eq!(
		config.current_library_id,
		Some(uuid::Uuid::parse_str(SECOND_LIBRARY).unwrap())
	);
}

#[tokio::test]
async fn library_switch_without_arguments_shows_the_current_library() {
	let daemon = Script::with_library()
		.ok("query:libraries.info", library_info(1))
		.start()
		.await;
	human(&daemon, &["wing", "library", "switch"])
		.await
		.ok()
		.has("Current library: isolated (550e8400-e29b-41d4-a716-446655440000)");

	let daemon = no_libraries().start().await;
	human(&daemon, &["wing", "library", "switch"])
		.await
		.ok()
		.has("No library selected");
}

#[tokio::test]
async fn library_delete_asks_before_removing_and_keeps_data_by_default() {
	let daemon = Script::with_library()
		.ok(
			"action:libraries.delete.input",
			json!({"library_id":TAG,"name":"old"}),
		)
		.start()
		.await;
	let out = capture(
		&daemon,
		&["wing", "library", "delete", TAG],
		OutputFormat::Human,
		Some("y\n"),
	)
	.await;
	out.ok().has("Deleted library");
	assert!(out
		.stderr
		.contains("This will remove library 550e8400-e29b-41d4-a716-446655440001 from WingDrive (data will remain). Continue?"));
	assert_eq!(
		daemon.payload("action:libraries.delete.input")["delete_data"],
		false
	);

	let daemon = Script::with_library().start().await;
	capture(
		&daemon,
		&["wing", "library", "delete", TAG],
		OutputFormat::Human,
		Some("no\n"),
	)
	.await
	.failed_with("Aborted by user");
	assert!(!daemon.called("action:libraries.delete.input"));
}

fn sync_result(success: bool, remote: Option<&str>) -> Value {
	json!({"success":success,"localLibraryId":LIBRARY,"remoteLibraryId":remote,
		"devicesRegistered":success,"message":"fixture message"})
}

#[tokio::test]
async fn library_sync_setup_asks_the_daemon_for_this_device_and_reports_the_result() {
	let daemon = Script::with_library()
		.ok("query:core.status", core_status("node"))
		.ok("action:network.sync_setup.input", sync_result(false, None))
		.start()
		.await;
	human(
		&daemon,
		&[
			"wing",
			"library",
			"sync-setup",
			"setup",
			"--local-library",
			LIBRARY,
			"--remote-device",
			PEER,
			"--name",
			"shared",
			"--leader",
			"remote",
		],
	)
	.await
	.ok()
	.has("Library sync setup failed")
	.has("fixture message");
	let input = daemon.payload("action:network.sync_setup.input");
	assert_eq!(input["localDeviceId"], LIBRARY);
	assert_eq!(input["leaderDeviceId"], PEER);

	let daemon = Script::with_library()
		.ok(
			"action:network.sync_setup.input",
			sync_result(true, Some(SECOND_LIBRARY)),
		)
		.start()
		.await;
	human(
		&daemon,
		&[
			"wing",
			"library",
			"sync-setup",
			"setup",
			"--local-library",
			LIBRARY,
			"--remote-device",
			PEER,
			"--local-device",
			TAG,
			"--action",
			"merge",
			"--remote-library",
			SECOND_LIBRARY,
			"--name",
			"merged",
		],
	)
	.await
	.ok()
	.has("Library sync setup successful")
	.has("Remote library: 550e8400-e29b-41d4-a716-446655440031");
	let input = daemon.payload("action:network.sync_setup.input");
	assert_eq!(input["action"]["type"], "mergeLibraries");
	assert_eq!(input["action"]["localLibraryId"], LIBRARY);
	assert_eq!(input["action"]["remoteLibraryId"], SECOND_LIBRARY);
	assert_eq!(input["action"]["mergedName"], "merged");
	assert!(!daemon.called("query:core.status"));
}

#[tokio::test]
async fn library_sync_setup_rejects_incomplete_arguments_before_any_change() {
	let base = [
		"wing",
		"library",
		"sync-setup",
		"setup",
		"--local-device",
		TAG,
	];
	for (extra, expected) in [
		(vec!["--remote-device", PEER], "--local-library is required"),
		(
			vec!["--local-library", LIBRARY],
			"--remote-device is required",
		),
		(
			vec!["--local-library", LIBRARY, "--remote-device", PEER],
			"--name is required for share-local action",
		),
		(
			vec![
				"--local-library",
				LIBRARY,
				"--remote-device",
				PEER,
				"--action",
				"join-remote",
				"--remote-library",
				SECOND_LIBRARY,
			],
			"--name is required for join-remote action",
		),
		(
			vec![
				"--local-library",
				LIBRARY,
				"--remote-device",
				PEER,
				"--action",
				"join-remote",
			],
			"--remote-library is required for join-remote action",
		),
		(
			vec![
				"--local-library",
				LIBRARY,
				"--remote-device",
				PEER,
				"--action",
				"merge",
				"--name",
				"merged",
			],
			"--remote-library is required for merge action",
		),
		(
			vec![
				"--local-library",
				LIBRARY,
				"--remote-device",
				PEER,
				"--action",
				"merge",
				"--remote-library",
				SECOND_LIBRARY,
			],
			"--name is required for merge action",
		),
		(
			vec![
				"--local-library",
				LIBRARY,
				"--remote-device",
				PEER,
				"--name",
				"shared",
				"--leader",
				"both",
			],
			"Leader must be 'local' or 'remote'",
		),
	] {
		let daemon = Script::with_library().start().await;
		let mut args = base.to_vec();
		args.extend(extra.iter().copied());
		let error = error_of(&daemon, &args).await;
		assert!(error.contains(expected), "{args:?}: {error}");
		assert!(!daemon.called("action:network.sync_setup.input"));
	}
}

#[tokio::test]
async fn library_sync_discovery_without_remote_libraries_says_so() {
	let daemon = Script::with_library()
		.ok(
			"query:network.sync_setup.discover",
			json!({"deviceId":PEER,"deviceName":"Laptop","libraries":[],"isOnline":false}),
		)
		.start()
		.await;
	human(
		&daemon,
		&["wing", "library", "sync-setup", "discover", PEER],
	)
	.await
	.ok()
	.has("Device: Laptop")
	.has("Online: false")
	.has("No libraries found on remote device");
}

// --- location --------------------------------------------------------------------------------

#[tokio::test]
async fn location_list_prints_each_location_path() {
	let location = wing_core::domain::Location::new(
		library(),
		"Photos".into(),
		WingPath::local("/fixture/photos"),
		wing_core::domain::IndexMode::Content,
	);
	let id = location.id;
	let daemon = Script::with_library()
		.ok("query:locations.list", json!({ "locations": [location] }))
		.start()
		.await;
	human(&daemon, &["wing", "location", "list"])
		.await
		.ok()
		.has(&format!("- {id} "))
		.has("/fixture/photos");
}

#[tokio::test]
async fn location_remove_waits_for_an_explicit_yes() {
	let daemon = Script::with_library()
		.ok(
			"action:locations.remove.input",
			json!({"location_id":TAG,"path":null}),
		)
		.start()
		.await;
	capture(
		&daemon,
		&["wing", "location", "remove", TAG],
		OutputFormat::Human,
		Some("yes\n"),
	)
	.await
	.ok()
	.has("Removed location 550e8400-e29b-41d4-a716-446655440001");

	let daemon = Script::with_library().start().await;
	capture(
		&daemon,
		&["wing", "location", "remove", TAG],
		OutputFormat::Human,
		None,
	)
	.await
	.failed_with("Aborted by user: end of input");
	assert!(!daemon.called("action:locations.remove.input"));
}

// --- network ---------------------------------------------------------------------------------

#[tokio::test]
async fn network_status_start_and_stop_report_each_state() {
	let daemon = Script::with_library()
		.ok(
			"query:network.status",
			json!({"running":false,"node_id":null,"addresses":["10.0.0.2:4000"],
				"paired_devices":0,"connected_devices":0,"version":"test","relay_url":null}),
		)
		.ok("action:network.start.input", json!({"started":false}))
		.ok("action:network.stop.input", json!({"stopped":false}))
		.start()
		.await;
	human(&daemon, &["wing", "network", "status"])
		.await
		.ok()
		.has("Networking: stopped")
		.lacks("Node ID")
		.has("  10.0.0.2:4000");
	human(&daemon, &["wing", "network", "start"])
		.await
		.ok()
		.has("Networking did not start");
	human(&daemon, &["wing", "network", "stop"])
		.await
		.ok()
		.has("Networking was not running");
}

#[tokio::test]
async fn network_pairing_commands_render_sessions_and_answers() {
	let daemon = Script::with_library()
		.ok(
			"query:network.pair.status",
			json!({"sessions":[{"id":TAG,"state":"Completed","remote_device_id":PEER,"expires_at":null}]}),
		)
		.ok(
			"action:network.pair.confirmProxy.input",
			json!({"success":true,"error":null}),
		)
		.ok(
			"action:network.pair.vouch.input",
			json!({"success":false,"pending_count":0}),
		)
		.start()
		.await;
	human(&daemon, &["wing", "network", "pair", "status"])
		.await
		.ok()
		.has("- 550e8400-e29b-41d4-a716-446655440001 Completed");
	human(
		&daemon,
		&["wing", "network", "pair", "confirm", TAG, "--reject"],
	)
	.await
	.ok()
	.has("Device rejected");
	assert_eq!(
		daemon.payload("action:network.pair.confirmProxy.input")["accepted"],
		false
	);
	human(&daemon, &["wing", "network", "pair", "vouch", TAG, PEER])
		.await
		.ok()
		.has("Vouching failed");
}

#[tokio::test]
async fn network_devices_and_revoke_report_peer_state() {
	let daemon = Script::with_library()
		.ok(
			"query:network.devices.list",
			json!({"devices":[{"id":PEER,"name":"Laptop","deviceType":"desktop","osVersion":"Linux",
				"appVersion":"3.12.0","isConnected":false,"lastSeen":"2026-01-01T00:00:00Z"}],
				"total":1,"connected":0}),
		)
		.ok(
			"action:network.device.revoke.input",
			json!({"revoked":true,"peer_notified":true}),
		)
		.start()
		.await;
	human(&daemon, &["wing", "network", "devices"])
		.await
		.ok()
		.has("Paired Devices (1 total, 0 connected):")
		.has("Status: Offline")
		.has("Last Seen: 2026-01-01 00:00:00");
	human(&daemon, &["wing", "network", "revoke", PEER, "--yes"])
		.await
		.ok()
		.has("Revoked: true")
		.has("The device dropped the pairing on its side.");
}

#[tokio::test]
async fn wingdrop_commands_render_offers_destinations_and_misses() {
	let offer = json!({"id":TAG,"from_device_id":PEER,"from_device_name":"Phone",
		"items":[{"name":"Photos","is_dir":true,"size":20,"file_count":2},
			{"name":"note.txt","is_dir":false,"size":5,"file_count":1}],
		"total_bytes":25,"file_count":3,"expires_at":"2026-01-01T10:11:12Z"});
	let daemon = Script::with_library()
		.ok("query:network.wingdrop.pending", json!([offer]))
		.ok(
			"action:network.wingdrop.respond.input",
			json!({"destinations":["/home/fixture/Downloads"]}),
		)
		.ok(
			"action:network.wingdrop.cancel.input",
			json!({"cancelled":false}),
		)
		.ok("query:network.wingdrop.outgoing", json!([]))
		.ok(
			"action:network.wingdrop.send.input",
			json!({"id":TAG,"job_name":"wingdrop_send","drop_id":TAG}),
		)
		.start()
		.await;
	human(&daemon, &["wing", "network", "wingdrop", "pending"])
		.await
		.ok()
		.has("from Phone: 3 files, 25 bytes, expires 10:11:12")
		.has("    Photos/")
		.has("    note.txt");
	human(&daemon, &["wing", "network", "wingdrop", "accept", TAG])
		.await
		.ok()
		.has("Receiving into /home/fixture/Downloads");
	human(&daemon, &["wing", "network", "wingdrop", "cancel", TAG])
		.await
		.ok()
		.has("No such drop.");
	human(
		&daemon,
		&["wing", "network", "wingdrop", "send", PEER, "report.txt"],
	)
	.await
	.ok()
	.has("Offer sent; the transfer starts once the device accepts.")
	.has("wing job info 550e8400-e29b-41d4-a716-446655440001");
	let sent = daemon.payload("action:network.wingdrop.send.input");
	assert_eq!(sent["device_id"], PEER);
}

// --- jobs ------------------------------------------------------------------------------------

fn remote_job(device: &str, name: &str, progress: Option<f64>) -> Value {
	json!({"job_id":"remote-1","job_type":"indexer","library_id":LIBRARY,"device_id":device,
		"device_name":name,"status":"running","progress":progress,"message":"scanning",
		"generic_progress":null,"started_at":null,"completed_at":null,"error":null})
}

#[tokio::test]
async fn job_commands_report_missing_libraries_jobs_and_remote_activity() {
	let daemon = no_libraries().start().await;
	human(&daemon, &["wing", "job", "list"])
		.await
		.ok()
		.has("No libraries found");
	assert!(error_of(&daemon, &["wing", "job", "info", TAG])
		.await
		.contains("No libraries found"));

	let daemon = Script::with_library()
		.ok("query:jobs.info", Value::Null)
		.ok(
			"action:jobs.resume.input",
			json!({"job_id":TAG,"success":true}),
		)
		.ok(
			"query:jobs.remote.all_devices",
			json!({"jobs_by_device":{PEER:[remote_job(PEER, "Laptop", Some(0.5))]}}),
		)
		.ok(
			"query:jobs.remote.for_device",
			json!({"jobs":[remote_job(PEER, "Laptop", None)]}),
		)
		.ok(
			"query:jobs.active",
			json!({"jobs":[{"id":TAG,"name":"thumbnails","status":"paused","progress":0.4,
				"action_type":null,"action_context":null,"created_at":"2026-01-01T00:00:00Z",
				"started_at":null}],"running_count":0,"paused_count":1}),
		)
		.start()
		.await;
	human(&daemon, &["wing", "job", "info", TAG])
		.await
		.ok()
		.has("Job not found");
	human(&daemon, &["wing", "job", "resume", TAG])
		.await
		.ok()
		.has("resumed successfully");
	human(&daemon, &["wing", "job", "remote"])
		.await
		.ok()
		.has("Laptop:")
		.has("remote-1");
	human(&daemon, &["wing", "job", "remote", "--device", PEER])
		.await
		.ok()
		.has("remote-1");
	assert_eq!(
		daemon.payload("query:jobs.remote.for_device")["device_id"],
		PEER
	);
	human(&daemon, &["wing", "job", "active"])
		.await
		.ok()
		.has("0 running, 1 paused")
		.has("thumbnails Paused 40%");

	let daemon = Script::with_library()
		.ok(
			"query:jobs.remote.all_devices",
			json!({"jobs_by_device":{}}),
		)
		.ok("query:jobs.remote.for_device", json!({"jobs":[]}))
		.start()
		.await;
	human(&daemon, &["wing", "job", "remote"])
		.await
		.ok()
		.has("No remote job activity");
	human(&daemon, &["wing", "job", "remote", "--device", PEER])
		.await
		.ok()
		.has("No job activity reported by 550e8400-e29b-41d4-a716-446655440030");
}

// --- sync ------------------------------------------------------------------------------------

#[tokio::test]
async fn sync_activity_lists_each_peer_with_traffic() {
	use wing_core::ops::sync::get_activity::output::{GetSyncActivityOutput, PeerActivity};
	let output = GetSyncActivityOutput {
		current_state: wing_core::service::sync::state::DeviceSyncState::Ready,
		peers: vec![PeerActivity {
			device_id: uuid::Uuid::parse_str(PEER).unwrap(),
			device_name: "Laptop".into(),
			is_online: false,
			last_seen: wing_core::timestamp::Timestamp::parse_from_rfc3339("2026-01-01T02:03:04Z")
				.unwrap(),
			entries_received: 7,
			bytes_received: 100,
			bytes_sent: 50,
			watermark_lag_ms: None,
		}],
		error_count: 2,
	};
	let daemon = Script::with_library()
		.ok("query:sync.activity", serde_json::to_value(output).unwrap())
		.start()
		.await;
	human(&daemon, &["wing", "sync", "activity"])
		.await
		.ok()
		.has("State: Ready")
		.has("Errors: 2")
		.has("- Laptop (550e8400-e29b-41d4-a716-446655440030) offline: 7 entries in, 100 bytes in, 50 bytes out, last seen 2026-01-01 02:03:04");
}

fn partners(partners: Vec<(&str, bool)>, details: bool) -> Value {
	use wing_core::ops::sync::get_sync_partners::output::{
		DeviceDebugInfo, GetSyncPartnersOutput, SyncPartnerInfo, SyncPartnersDebugInfo,
	};
	let output = GetSyncPartnersOutput {
		partners: partners
			.into_iter()
			.map(|(name, paired)| SyncPartnerInfo {
				device_uuid: uuid::Uuid::new_v4(),
				device_name: name.into(),
				is_paired: paired,
			})
			.collect(),
		debug_info: SyncPartnersDebugInfo {
			total_devices: 3,
			sync_enabled_devices: 2,
			paired_devices: 1,
			final_sync_partners: 1,
			device_details: if details {
				vec![
					DeviceDebugInfo {
						uuid: uuid::Uuid::new_v4(),
						name: "Desk".into(),
						sync_enabled: true,
						has_node_id: true,
						node_id: Some("node-desk".into()),
					},
					DeviceDebugInfo {
						uuid: uuid::Uuid::new_v4(),
						name: "Old".into(),
						sync_enabled: false,
						has_node_id: false,
						node_id: None,
					},
				]
			} else {
				vec![]
			},
		},
	};
	serde_json::to_value(output).unwrap()
}

#[tokio::test]
async fn sync_partners_lists_partners_and_membership_details() {
	let daemon = Script::with_library()
		.ok(
			"query:sync.partners",
			partners(vec![("Desk", true), ("Phone", false)], true),
		)
		.start()
		.await;
	human(&daemon, &["wing", "sync", "partners"])
		.await
		.ok()
		.has("2 sync partner(s) available")
		.has("Desk")
		.has("Not Paired")
		.has("Total devices in library: 3")
		.has("node-desk");

	let daemon = Script::with_library()
		.ok("query:sync.partners", partners(vec![], false))
		.start()
		.await;
	human(&daemon, &["wing", "sync", "partners"])
		.await
		.ok()
		.has("No connected sync partners found")
		.has("Final sync partners: 1");
}

#[tokio::test]
async fn sync_library_commands_need_a_selected_library() {
	let daemon = no_libraries().start().await;
	for args in [
		vec!["wing", "sync", "partners"],
		vec!["wing", "sync", "metrics"],
		vec!["wing", "sync", "events"],
	] {
		let error = error_of(&daemon, &args).await;
		assert!(error.contains("No library selected"), "{args:?}: {error}");
	}
	assert!(error_of(&daemon, &["wing", "sync", "fetch", TAG, "."])
		.await
		.contains("Select a library first"));
}

fn metrics(
	state: wing_core::service::sync::state::DeviceSyncState,
	active_backfill: u64,
	errors: bool,
) -> Value {
	use wing_core::service::sync::metrics::{
		snapshot::{
			DataVolumeSnapshot, ErrorSnapshot, OperationSnapshot, PerformanceSnapshot,
			SyncMetricsSnapshot, SyncStateSnapshot,
		},
		ErrorEvent, StateTransition,
	};
	use wing_core::service::sync::state::DeviceSyncState;
	let now = wing_core::timestamp::Timestamp::now();
	let state = SyncStateSnapshot {
		current_state: state,
		state_entered_at: now,
		uptime_seconds: 3725,
		state_history: vec![StateTransition {
			from: DeviceSyncState::Uninitialized,
			to: DeviceSyncState::Backfilling {
				peer: uuid::Uuid::nil(),
				progress: 40,
			},
			timestamp: now,
			reason: None,
		}],
		total_time_in_state: vec![],
		transition_count: vec![],
	};
	let mut operations = OperationSnapshot::default();
	operations.active_backfill_sessions = active_backfill;
	let mut error_snapshot = ErrorSnapshot::default();
	if errors {
		error_snapshot.total_errors = 3;
		error_snapshot.network_errors = 2;
		error_snapshot.apply_errors = 1;
		error_snapshot.recent_errors =
			vec![ErrorEvent::new("network".into(), "peer went away".into())];
	}
	let mut data = DataVolumeSnapshot::default();
	data.bytes_received = 5 * 1024 * 1024 * 1024;
	data.bytes_sent = 3 * 1024 * 1024;
	serde_json::to_value(SyncMetricsSnapshot {
		timestamp: now,
		state,
		operations,
		data_volume: data,
		performance: PerformanceSnapshot::default(),
		errors: error_snapshot,
	})
	.unwrap()
}

#[tokio::test]
async fn sync_metrics_report_shows_state_transitions_backfill_and_errors() {
	use wing_core::service::sync::state::DeviceSyncState;
	let daemon = Script::with_library()
		.ok(
			"query:sync.metrics",
			json!({"metrics": metrics(DeviceSyncState::CatchingUp { buffered_count: 4 }, 2, true)}),
		)
		.start()
		.await;
	human(&daemon, &["wing", "sync", "metrics"])
		.await
		.ok()
		.has("CatchingUp (4 buffered)")
		.has("Uptime: 1h 2m")
		.has("Last transition: Uninitialized → Backfilling (40%)")
		.has("In Progress (2 active)")
		.has("5.00 GB")
		.has("3.0 MB")
		.has("Network: 2 · Database: 0 · Apply: 1 · Validation: 0")
		.has("peer went away");

	// The section flags leave out the other sections.
	human(&daemon, &["wing", "sync", "metrics", "--state"])
		.await
		.ok()
		.has("SYNC STATUS")
		.lacks("ACTIVITY")
		.lacks("peer went away");
	human(&daemon, &["wing", "sync", "metrics", "--errors"])
		.await
		.ok()
		.has("peer went away")
		.lacks("ACTIVITY");

	for (state, label) in [
		(DeviceSyncState::Uninitialized, "Uninitialized"),
		(DeviceSyncState::Paused, "Paused"),
		(
			DeviceSyncState::Backfilling {
				peer: uuid::Uuid::nil(),
				progress: 70,
			},
			"Backfilling (70%)",
		),
		(
			DeviceSyncState::CatchingUp { buffered_count: 0 },
			"CatchingUp ",
		),
	] {
		let daemon = Script::with_library()
			.ok(
				"query:sync.metrics",
				json!({ "metrics": metrics(state, 0, false) }),
			)
			.start()
			.await;
		human(&daemon, &["wing", "sync", "metrics"])
			.await
			.ok()
			.has(label)
			.has("Not started")
			.has("No errors");
	}
}

#[tokio::test]
async fn sync_events_validate_filters_and_formats_before_printing() {
	let daemon = Script::with_library()
		.ok("query:sync.eventLog", json!({ "events": [sync_event()] }))
		.start()
		.await;
	for (args, expected) in [
		(
			vec!["--event-type", "nonsense"],
			"Invalid event type: nonsense",
		),
		(vec!["--format", "csv"], "Unknown format: csv"),
		(vec!["--correlation-id", "not-a-uuid"], "invalid"),
		(vec!["--since", "yesterday"], "Invalid time format"),
	] {
		let mut command = vec!["wing", "sync", "events"];
		command.extend(args.iter().copied());
		let error = error_of(&daemon, &command).await;
		assert!(
			error.to_lowercase().contains(&expected.to_lowercase()),
			"{command:?}: {error}"
		);
	}

	human(
		&daemon,
		&[
			"wing",
			"sync",
			"events",
			"--event-type",
			"state_transition",
			"--severity",
			"info",
			"--correlation-id",
			TAG,
			"--since",
			"2 hours ago",
			"--all-devices",
			"--format",
			"markdown",
			"--with-device",
		],
	)
	.await
	.ok()
	.has("# Sync Event Log")
	.has("**Event Count**: 1")
	.has("## Devices")
	.has(&format!("- {LIBRARY}"));
	let query = daemon.payloads("query:sync.eventLog").pop().unwrap();
	assert_eq!(query["event_types"], json!(["state_transition"]));
	assert_eq!(query["severities"], json!(["info"]));
	assert_eq!(query["correlation_id"], TAG);
	assert_eq!(query["include_remote_peers"], true);
	assert!(query["start_time"].is_string());

	human(
		&daemon,
		&[
			"wing",
			"sync",
			"events",
			"--format",
			"json",
			"--with-device",
		],
	)
	.await
	.ok()
	.has("\"device_id\"");
}

// --- sync fetch ------------------------------------------------------------------------------

/// A catalog entry for `source`, a file on the device with `slug`.
fn catalog_file(source: &std::path::Path, slug: &str, digest: Option<String>) -> Value {
	use wing_core::domain::file::EntryKind;
	let mut file = fixture_file(EntryKind::File, "report");
	file.wing_path = WingPath::Physical {
		device_slug: slug.into(),
		path: source.to_path_buf(),
	};
	file.size = std::fs::metadata(source).map(|m| m.len()).unwrap_or(7);
	file.content_identity = digest.map(|integrity_hash| {
		let now = wing_core::timestamp::Timestamp::now();
		wing_core::domain::ContentIdentity {
			uuid: uuid::Uuid::new_v4(),
			kind: wing_core::domain::ContentKind::Text,
			content_hash: "content".into(),
			integrity_hash: Some(integrity_hash),
			mime_type_id: None,
			text_content: None,
			total_size: 7,
			entry_count: 1,
			first_seen_at: now,
			last_verified_at: now,
		}
	});
	serde_json::to_value(file).unwrap()
}

fn device(slug: &str, current: bool, online: bool) -> Value {
	let mut device = wing_core::domain::Device::new(slug.into());
	device.slug = slug.into();
	device.is_current = current;
	device.is_online = online;
	serde_json::to_value(device).unwrap()
}

struct Fetch {
	_root: tempfile::TempDir,
	source: std::path::PathBuf,
	target: std::path::PathBuf,
}

/// A source file `report.txt` and an empty destination folder.
fn fetch_paths(content: &str) -> Fetch {
	let root = tempfile::tempdir().unwrap();
	let source = root.path().join("source").join("report.txt");
	std::fs::create_dir_all(source.parent().unwrap()).unwrap();
	std::fs::write(&source, content).unwrap();
	let target = root.path().join("target");
	std::fs::create_dir(&target).unwrap();
	Fetch {
		_root: root,
		source,
		target: target.canonicalize().unwrap(),
	}
}

fn fetch_script(file: Value, devices: Vec<Value>) -> Script {
	Script::with_library()
		.ok("query:files.by_id", file)
		.ok("query:devices.list", json!(devices))
		.ok("action:files.copy.input", receipt())
}

async fn fetch_out(
	daemon: &super::scripted::Daemon,
	target: &std::path::Path,
	apply: bool,
) -> super::scripted::Captured {
	let target = target.to_str().unwrap();
	let mut args = vec!["wing", "sync", "fetch", TAG, target];
	if apply {
		args.push("--apply");
	}
	capture(daemon, &args, OutputFormat::Human, None).await
}

/// The plan the command printed as one JSON line.
fn plan_of(out: &super::scripted::Captured) -> Value {
	let line = out
		.stdout
		.lines()
		.find(|line| line.contains("\"already_verified\""))
		.unwrap_or_else(|| panic!("no plan in output:\n{}", out.stdout));
	serde_json::from_str(&line[line.find('{').unwrap()..]).unwrap()
}

#[tokio::test]
async fn sync_fetch_plans_a_copy_and_dispatches_it_only_with_apply() {
	let paths = fetch_paths("fixture");
	let daemon = fetch_script(
		catalog_file(&paths.source, "peer", None),
		vec![device("peer", false, true)],
	)
	.start()
	.await;
	let out = fetch_out(&daemon, &paths.target, false).await;
	out.ok();
	let plan = plan_of(&out);
	assert_eq!(plan["peer_online"], true);
	assert_eq!(plan["already_verified"], false);
	assert_eq!(plan["bytes_to_copy"], 7);
	assert_eq!(
		plan["destination"],
		paths.target.join("report.txt").to_str().unwrap()
	);
	assert!(!daemon.called("action:files.copy.input"));
	assert_eq!(daemon.payload("query:files.by_id")["file_id"], TAG);

	fetch_out(&daemon, &paths.target, true).await.ok().has(TAG);
	let copy = daemon.payload("action:files.copy.input");
	assert_eq!(copy["verify_checksum"], true);
	assert_eq!(
		copy["sources"]["paths"][0],
		serde_json::to_value(WingPath::Physical {
			device_slug: "peer".into(),
			path: paths.source.clone(),
		})
		.unwrap()
	);
}

#[tokio::test]
async fn sync_fetch_verifies_an_existing_copy_on_this_device_by_hash() {
	let paths = fetch_paths("fixture");
	std::fs::write(paths.target.join("report.txt"), "fixture").unwrap();
	let daemon = fetch_script(
		catalog_file(&paths.source, "this-device", None),
		vec![device("this-device", true, true)],
	)
	.start()
	.await;
	let out = fetch_out(&daemon, &paths.target, true).await;
	out.ok();
	let plan = plan_of(&out);
	assert_eq!(plan["already_verified"], true);
	assert_eq!(plan["bytes_to_copy"], 0);
	assert!(!daemon.called("action:files.copy.input"));

	// Same size, other bytes: not verified, and an apply refuses to overwrite it.
	std::fs::write(paths.target.join("report.txt"), "FIXTURE").unwrap();
	let out = fetch_out(&daemon, &paths.target, true).await;
	out.failed_with("An existing destination could not be verified");
	assert!(!daemon.called("action:files.copy.input"));
}

#[tokio::test]
async fn sync_fetch_compares_checksums_with_an_online_peer() {
	let paths = fetch_paths("fixture");
	std::fs::write(paths.target.join("report.txt"), "fixture").unwrap();
	let daemon = fetch_script(
		catalog_file(&paths.source, "peer", None),
		vec![device("peer", false, true)],
	)
	.ok("query:files.checksum", json!({"sha256":"same"}))
	.start()
	.await;
	let out = fetch_out(&daemon, &paths.target, false).await;
	out.ok();
	assert_eq!(plan_of(&out)["already_verified"], true);
	let checks = daemon.payloads("query:files.checksum");
	assert_eq!(checks.len(), 2);
	assert_eq!(
		checks[1]["path"],
		serde_json::to_value(WingPath::local(paths.target.join("report.txt"))).unwrap()
	);
}

#[tokio::test]
async fn sync_fetch_uses_the_catalog_digest_when_the_owner_is_unknown_or_offline() {
	let paths = fetch_paths("fixture");
	std::fs::write(paths.target.join("report.txt"), "fixture").unwrap();
	let digest = wing_core::domain::ContentHashGenerator::generate_integrity_hash(&paths.source)
		.await
		.unwrap();
	let daemon = fetch_script(catalog_file(&paths.source, "gone", Some(digest)), vec![])
		.start()
		.await;
	let out = fetch_out(&daemon, &paths.target, false).await;
	out.ok();
	let plan = plan_of(&out);
	assert_eq!(plan["already_verified"], true);
	assert_eq!(plan["peer_online"], Value::Null);

	// An offline owner without a digest: nothing to verify against, and no copy.
	let daemon = fetch_script(
		catalog_file(&paths.source, "peer", None),
		vec![device("peer", false, false)],
	)
	.start()
	.await;
	let out = fetch_out(&daemon, &paths.target, true).await;
	out.failed_with("Source device is offline");
	assert!(!daemon.called("action:files.copy.input"));
}

#[tokio::test]
async fn sync_fetch_rejects_entries_and_destinations_it_cannot_use() {
	use wing_core::domain::file::EntryKind;
	let paths = fetch_paths("fixture");

	let daemon = fetch_script(Value::Null, vec![]).start().await;
	fetch_out(&daemon, &paths.target, false)
		.await
		.failed_with("Entry missing from the local catalog");

	let mut folder = fixture_file(EntryKind::Directory, "folder");
	folder.wing_path = WingPath::local(paths.source.parent().unwrap());
	let daemon = fetch_script(serde_json::to_value(folder).unwrap(), vec![])
		.start()
		.await;
	fetch_out(&daemon, &paths.target, false)
		.await
		.failed_with("Select a regular file");

	let daemon = fetch_script(catalog_file(&paths.source, "peer", None), vec![])
		.start()
		.await;
	fetch_out(&daemon, &paths.source, false)
		.await
		.failed_with("Destination must be a directory");

	std::fs::create_dir(paths.target.join("report.txt")).unwrap();
	fetch_out(&daemon, &paths.target, false)
		.await
		.failed_with("Destination exists and is not a regular file");

	let mut named = fixture_file(EntryKind::File, "../escape");
	named.wing_path = WingPath::local(&paths.source);
	let daemon = fetch_script(serde_json::to_value(named).unwrap(), vec![])
		.start()
		.await;
	fetch_out(&daemon, &paths.target, false)
		.await
		.failed_with("Invalid file name");
}

// --- index -----------------------------------------------------------------------------------

#[tokio::test]
async fn index_start_runs_in_the_library_named_by_library() {
	let daemon = two_libraries()
		.ok("action:indexing.start.input", receipt())
		.start()
		.await;
	run_in_process(
		&daemon,
		&[
			"wing",
			"index",
			"start",
			"folder",
			"--library",
			SECOND_LIBRARY,
		],
		OutputFormat::Human,
	)
	.await
	.unwrap();
	let request = daemon
		.seen()
		.into_iter()
		.find(|seen| seen.method == "action:indexing.start.input")
		.unwrap();
	assert_eq!(request.payload["library_id"], SECOND_LIBRARY);
	assert_eq!(
		request.library,
		Some(uuid::Uuid::parse_str(SECOND_LIBRARY).unwrap())
	);
}

#[tokio::test]
async fn index_commands_need_exactly_one_library_unless_one_is_named() {
	let daemon = no_libraries().start().await;
	assert!(error_of(&daemon, &["wing", "index", "start", "folder"])
		.await
		.contains("No libraries found; specify --library after creating one"));

	let daemon = two_libraries().start().await;
	for (args, expected) in [
		(
			vec!["wing", "index", "start", "folder"],
			"Multiple libraries found",
		),
		(
			vec!["wing", "index", "quick-scan", "folder"],
			"Specify --library for quick-scan",
		),
		(
			vec!["wing", "index", "browse", "folder"],
			"Specify --library for browse",
		),
	] {
		let error = error_of(&daemon, &args).await;
		assert!(error.contains(expected), "{args:?}: {error}");
	}
	assert!(!daemon
		.seen()
		.iter()
		.any(|seen| seen.method.starts_with("action:")));
}

#[tokio::test]
async fn index_verify_lists_each_kind_of_divergence_in_detail() {
	use wing_core::ops::indexing::verify::output::{
		IndexVerifyOutput, IntegrityDifference, IntegrityReport,
	};
	let mut report = IntegrityReport::new();
	report.missing_from_index = (0..7)
		.map(|i| IntegrityDifference::missing_from_index(format!("missing-{i}").into()))
		.collect();
	report.stale_in_index = (0..6)
		.map(|i| IntegrityDifference::stale_in_index(format!("stale-{i}").into()))
		.collect();
	report.metadata_mismatches = vec![IntegrityDifference::size_mismatch("sized".into(), 10, 20)];
	report.hierarchy_errors = vec![IntegrityDifference::parent_mismatch(
		"child".into(),
		"a".into(),
		"b".into(),
	)];
	report.generate_summary();
	let output = IndexVerifyOutput {
		is_valid: false,
		report,
		path: "fixture".into(),
		duration_secs: 1.5,
	};
	let daemon = Script::with_library()
		.ok(
			"action:indexing.verify.input",
			serde_json::to_value(output).unwrap(),
		)
		.start()
		.await;
	human(
		&daemon,
		&["wing", "index", "verify", "fixture", "--detailed"],
	)
	.await
	.ok()
	.has("STATUS: DIVERGED - 15 issues found")
	.has("Missing from index: 7")
	.has("missing-4")
	.lacks("missing-5")
	.has("... and 2 more")
	.has("Stale in index: 6")
	.has("... and 1 more")
	.has("Metadata mismatches: 1")
	.has("SizeMismatch")
	.has("Hierarchy errors: 1");
}

#[tokio::test]
async fn index_cache_without_paths_and_cache_reset_report_their_state() {
	let status = json!({
	  "indexed_paths_count":0,"indexing_in_progress_count":0,
	  "index_stats":{"total_entries":0,"path_index_count":0,"unique_names":0,"interned_strings":0,"content_kinds":0,"uuid_count":0,"memory_bytes":0,"total_file_bytes":0,"age_seconds":0.0,"idle_seconds":0.0,
	  "memory_breakdown":{"arena":0,"cache":0,"registry":0,"path_index_overhead":0,"path_index_entries":0,"entry_uuids_overhead":0,"entry_uuids_entries":0,"content_kinds_overhead":0,"content_kinds_entries":0}},
	  "indexed_paths":[],"paths_in_progress":[],"total_indexes":null,"indexing_in_progress":null,"indexes":[]
	});
	let daemon = Script::with_library()
		.ok("query:core.ephemeral_status", status)
		.ok(
			"action:core.ephemeral_reset.input",
			json!({"cleared_paths":4,"message":"Ephemeral cache reset. Cleared 4 paths"}),
		)
		.start()
		.await;
	human(&daemon, &["wing", "index", "ephemeral-cache"])
		.await
		.ok()
		.has("No paths indexed yet.");
	human(&daemon, &["wing", "index", "reset-cache"])
		.await
		.ok()
		.has("Cleared 4 paths");
	assert_eq!(
		daemon.payload("action:core.ephemeral_reset.input")["confirm"],
		true
	);
}

// --- files -----------------------------------------------------------------------------------

fn conflict_plan(destination: &std::path::Path) -> Value {
	json!({"files":1,"bytes":7,"conflicts":1,"items":[{
		"source":WingPath::local("source"),
		"destination":WingPath::local(destination.join("report.txt")),
		"decision":{"kind":"Ask"},"files":1,"bytes":7}],
		"truncated":false,"last_copies":null,"unknown_files":null})
}

#[tokio::test]
async fn file_copy_asks_what_to_do_with_an_existing_destination() {
	let root = tempfile::tempdir().unwrap();
	let source = root.path().join("report.txt");
	let destination = root.path().join("out");
	std::fs::write(&source, "fixture").unwrap();
	std::fs::create_dir(&destination).unwrap();
	std::fs::write(destination.join("report.txt"), "older").unwrap();
	let args = [
		"wing",
		"file",
		"copy",
		source.to_str().unwrap(),
		"--destination",
		destination.to_str().unwrap(),
	];
	for (answer, resolution) in [("1\n", "Overwrite"), ("2\n", "AutoModifyName")] {
		let daemon = Script::with_library()
			.ok("query:files.preflight", conflict_plan(&destination))
			.ok("action:files.copy.input", receipt())
			.start()
			.await;
		capture(&daemon, &args, OutputFormat::Human, Some(answer))
			.await
			.ok()
			.has("1 destination(s) already exist:")
			.has("report.txt")
			.has("Destination file(s) already exist. What would you like to do?")
			.has("Dispatched copy job");
		assert_eq!(
			daemon.payload("action:files.copy.input")["on_conflict"],
			resolution
		);
	}

	let daemon = Script::with_library()
		.ok("query:files.preflight", conflict_plan(&destination))
		.start()
		.await;
	capture(&daemon, &args, OutputFormat::Human, Some("3\n"))
		.await
		.failed_with("Operation aborted by user");
	assert!(!daemon.called("action:files.copy.input"));
	assert_eq!(
		std::fs::read_to_string(destination.join("report.txt")).unwrap(),
		"older"
	);
}

#[tokio::test]
async fn file_copy_uses_the_daemons_conflict_total_for_a_device_address() {
	let root = tempfile::tempdir().unwrap();
	std::fs::write(
		root.path().join("device.json"),
		json!({"id":TAG,"slug":"studio"}).to_string(),
	)
	.unwrap();
	let source = root.path().join("report.txt");
	std::fs::write(&source, "fixture").unwrap();
	let address = WingPath::physical("studio".into(), root.path().join("out")).to_uri();
	let mut args = vec![
		"wing",
		"file",
		"copy",
		source.to_str().unwrap(),
		"--destination",
		&address,
	];
	// A conflict can be outside the rows returned in the preview.
	let mut plan = conflict_plan(root.path());
	plan["items"] = json!([]);
	let daemon = Script::with_library()
		.ok("query:files.preflight", plan.clone())
		.ok("action:files.copy.input", receipt())
		.start()
		.await;
	capture_in(
		&daemon,
		&args,
		OutputFormat::Human,
		Some("2\n"),
		root.path(),
	)
	.await
	.ok()
	.has("Destination file(s) already exist");
	let input = daemon.payload("action:files.copy.input");
	assert_eq!(input["on_conflict"], "AutoModifyName");
	assert_eq!(input["destination"]["Physical"]["device_slug"], "studio");

	args.push("--overwrite");
	let daemon = Script::with_library()
		.ok("query:files.preflight", plan)
		.ok("action:files.copy.input", receipt())
		.start()
		.await;
	capture_in(&daemon, &args, OutputFormat::Human, None, root.path())
		.await
		.ok()
		.lacks("Destination file(s) already exist");
	assert_eq!(daemon.payload("action:files.copy.input")["overwrite"], true);
}

#[tokio::test]
async fn file_copy_skips_the_prompt_when_the_daemon_reports_no_conflicts() {
	let root = tempfile::tempdir().unwrap();
	let source = root.path().join("report.txt");
	let destination = root.path().join("out");
	std::fs::write(&source, "fixture").unwrap();
	std::fs::create_dir(&destination).unwrap();
	std::fs::write(destination.join("report.txt"), "local").unwrap();
	let mut plan = conflict_plan(&destination);
	plan["conflicts"] = json!(0);
	plan["items"][0]["decision"] = json!({"kind":"Write"});
	let daemon = Script::with_library()
		.ok("query:files.preflight", plan)
		.ok("action:files.copy.input", receipt())
		.start()
		.await;
	human(
		&daemon,
		&[
			"wing",
			"file",
			"copy",
			source.to_str().unwrap(),
			"--destination",
			destination.to_str().unwrap(),
		],
	)
	.await
	.ok()
	.lacks("Destination file(s) already exist");
	assert!(daemon.payload("action:files.copy.input")["on_conflict"].is_null());
}

#[tokio::test]
async fn file_copy_dry_run_prints_each_planned_decision() {
	let decisions = [
		json!({"kind":"Overwrite"}),
		json!({"kind":"Skip"}),
		json!({"kind":"Rename","path":"/out/report (1).txt"}),
		json!({"kind":"Abort"}),
		json!({"kind":"Write"}),
	];
	let items: Vec<Value> = decisions
		.iter()
		.enumerate()
		.map(|(i, decision)| {
			json!({"source":WingPath::local(format!("in-{i}")),
				"destination":WingPath::local(format!("/out/file-{i}")),
				"decision":decision,"files":1,"bytes":1})
		})
		.collect();
	let plan = json!({"files":5,"bytes":2048,"conflicts":4,"items":items,"truncated":true,
		"last_copies":2,"unknown_files":1});
	let daemon = Script::with_library()
		.ok("query:files.preflight", plan)
		.start()
		.await;
	human(
		&daemon,
		&[
			"wing",
			"file",
			"copy",
			"in-0",
			"--destination",
			"/out",
			"--dry-run",
		],
	)
	.await
	.ok()
	.has("Plan: at least 5 file(s)")
	.has("4 destination(s) already exist:")
	.has("/out/file-0: overwrite")
	.has("/out/file-1: skip")
	.has("/out/file-2: rename to /out/report (1).txt")
	.has("/out/file-3: abort")
	.lacks("/out/file-4")
	.has("2 file(s) are the last copy of their content in this library")
	.has("1 file(s) are not indexed with their content");
	assert!(!daemon.called("action:files.copy.input"));
}

#[tokio::test]
async fn file_list_and_history_handle_types_names_and_empty_results() {
	use wing_core::domain::file::EntryKind;
	let mut plain = fixture_file(EntryKind::File, "Makefile");
	plain.extension = None;
	let daemon = Script::with_library()
		.ok(
			"query:files.directory_listing",
			json!({"files":[plain],"total_count":1,"has_more":false}),
		)
		.ok(
			"query:files.undo_history",
			json!({"operations":[],"retention_days":30}),
		)
		.start()
		.await;
	human(
		&daemon,
		&["wing", "file", "list", "/fixture", "--sort-by", "type"],
	)
	.await
	.ok()
	.has("Makefile")
	.lacks("Makefile.");
	assert_eq!(
		daemon.payload("query:files.directory_listing")["sort_by"],
		"type"
	);
	assert!(error_of(
		&daemon,
		&["wing", "file", "list", "/fixture", "--sort-by", "colour"]
	)
	.await
	.contains("Invalid sort option: colour"));
	human(&daemon, &["wing", "file", "history"])
		.await
		.ok()
		.has("No file operations recorded");
}

// --- redundancy, search, devices -------------------------------------------------------------

fn search_output(with_results: bool) -> Value {
	use wing_core::domain::file::EntryKind;
	use wing_core::ops::search::output::{
		FileSearchOutput, FileSearchResult, ScoreBreakdown, TextHighlight,
	};
	let mut output = FileSearchOutput::empty("report");
	if with_results {
		let mut long = fixture_file(EntryKind::File, &"a".repeat(60));
		long.size = 3 * 1024 * 1024;
		let file = fixture_file(EntryKind::File, "report");
		output.files = vec![long, file.clone()];
		output.total_found = 9;
		output.execution_time_ms = 12;
		output.results = vec![FileSearchResult {
			file,
			score: 0.5,
			score_breakdown: ScoreBreakdown {
				temporal_score: 0.0,
				semantic_score: None,
				metadata_score: 0.0,
				recency_boost: 0.0,
				user_preference_boost: 0.0,
				final_score: 0.5,
			},
			highlights: vec![TextHighlight {
				field: "name".into(),
				text: "<report>".into(),
				start: 0,
				end: 6,
			}],
			matched_content: Some("quarterly report".into()),
		}];
		output.facets.file_types.insert("txt".into(), 1);
	}
	serde_json::to_value(output).unwrap()
}

#[tokio::test]
async fn search_prints_results_highlights_facets_and_suggestions() {
	let daemon = Script::with_library()
		.ok("query:search.files", search_output(true))
		.start()
		.await;
	human(&daemon, &["wing", "search", "files", "report"])
		.await
		.ok()
		.has("Found 1 files (9 total)")
		.has("Extension: txt")
		.has("Size: 2048 bytes")
		.has("name: <report>")
		.has("Matched content: quarterly report")
		.has("File types:")
		.has("txt: 1")
		.has("Suggestions:");
}

#[tokio::test]
async fn redundancy_lists_at_risk_files_and_compares_each_side() {
	let daemon = Script::with_library()
		.ok("query:search.files", search_output(true))
		.start()
		.await;
	human(&daemon, &["wing", "redundancy", "at-risk"])
		.await
		.ok()
		.has("Showing 2 of 9 at-risk file(s) (12ms)")
		.has("3.0 MB")
		.has("…");
	for (mode, on, not_on) in [("unique-a", LIBRARY, TAG), ("unique-b", TAG, LIBRARY)] {
		let daemon = Script::with_library()
			.ok("query:search.files", search_output(false))
			.start()
			.await;
		human(
			&daemon,
			&[
				"wing",
				"redundancy",
				"compare",
				LIBRARY,
				TAG,
				"--mode",
				mode,
			],
		)
		.await
		.ok()
		.has("No unique to");
		let filters = &daemon.payload("query:search.files")["filters"];
		assert_eq!(filters["volumes"], json!([on]), "{mode}");
		assert_eq!(filters["not_on_volumes"], json!([not_on]), "{mode}");
	}
	let daemon = Script::with_library()
		.ok("query:search.files", search_output(false))
		.start()
		.await;
	human(&daemon, &["wing", "redundancy", "at-risk", "--redundant"])
		.await
		.ok()
		.has("No redundant files found.");
	let daemon = Script::with_library()
		.ok("query:search.files", search_output(false))
		.start()
		.await;
	human(
		&daemon,
		&["wing", "redundancy", "at-risk", "--status", "offline-copy"],
	)
	.await
	.ok()
	.has("No offline-copy files found.");
	assert_eq!(
		daemon.payload("query:search.files")["filters"]["redundancy"],
		json!(["OfflineCopy"])
	);
}

#[tokio::test]
async fn redundancy_summary_keeps_what_it_cannot_prove_apart() {
	let daemon = Script::with_library()
		.ok("query:redundancy.summary", redundancy_summary())
		.start()
		.await;
	let printed = human(&daemon, &["wing", "redundancy", "summary"]).await;
	printed.ok();
	for text in [
		"400 B (20.0%), 2 files",
		"600 B (30.0%), 3 files",
		"700 B (35.0%), 4 files",
		"200 B (10.0%), 1 files",
		"100 B (5.0%), 5 files",
		"15 (2 at-risk / 3 redundant)",
		"disk 01234567",
	] {
		printed.has(text);
	}
	printed.lacks("Volume removed").lacks("offline)");
}

#[tokio::test]
async fn redundancy_summary_handles_unnamed_and_missing_volumes() {
	let mut summary = redundancy_summary();
	let volume = &mut summary["volumes"][0];
	volume["display_name"] = Value::Null;
	volume["physical_disk"] = Value::Null;
	volume["is_online"] = json!(false);
	volume["at_risk_bytes"] = json!(0);
	volume["total_bytes"] = json!(0);
	summary["library_totals"]["files_without_volume"] = json!(7);
	let daemon = Script::with_library()
		.ok("query:redundancy.summary", summary.clone())
		.start()
		.await;
	human(&daemon, &["wing", "redundancy", "summary"])
		.await
		.ok()
		.has(&format!("{TAG} (offline)"))
		.has("unknown disk")
		.has("0 B (0%)")
		.has("Volume removed")
		.has("7 files");
	summary["volumes"] = json!([]);
	let daemon = Script::with_library()
		.ok("query:redundancy.summary", summary)
		.start()
		.await;
	human(&daemon, &["wing", "redundancy", "summary"])
		.await
		.ok()
		.has("No volumes with indexed content found.");
}

#[tokio::test]
async fn devices_list_marks_current_online_and_offline_devices() {
	let mut current = wing_core::domain::Device::new("Desk".into());
	current.is_current = true;
	current.hardware_model = Some("Framework 13".into());
	current.network_addresses = vec!["10.0.0.5".into()];
	current.capabilities = json!({"indexing": true});
	let mut online = wing_core::domain::Device::new("Phone".into());
	online.is_online = true;
	let mut offline = wing_core::domain::Device::new("Old".into());
	offline.is_online = false;
	let daemon = Script::with_library()
		.ok("query:devices.list", json!([current, online, offline]))
		.start()
		.await;
	human(&daemon, &["wing", "devices", "list", "--detailed"])
		.await
		.ok()
		.has("Desk (*CURRENT*)")
		.has("Phone (online)")
		.has("Old (offline)")
		.has("Hardware: Framework 13")
		.has("    10.0.0.5")
		.has("Capabilities: {\"indexing\":true}");
	let daemon = Script::with_library()
		.ok("query:devices.list", json!([]))
		.start()
		.await;
	human(&daemon, &["wing", "devices", "list"])
		.await
		.ok()
		.has("No devices found in library database");
}

// --- status and the shared request macros ----------------------------------------------------

#[tokio::test]
async fn status_shows_stopped_services_and_the_current_library() {
	let mut status = core_status("node");
	status["system"]["current_library"] = json!("isolated");
	status["network"]["running"] = json!(false);
	for service in [
		"location_watcher",
		"networking",
		"volume_monitor",
		"file_sharing",
	] {
		status["services"][service]["running"] = json!(false);
	}
	let stats = library_info(1)["statistics"].clone();
	status["libraries"] = json!([{"id":LIBRARY,"name":"isolated","path":"fixture","stats":stats}]);
	let daemon = Script::with_library()
		.ok("query:core.status", status)
		.start()
		.await;
	human(&daemon, &["wing", "status"])
		.await
		.ok()
		.has("Current Library")
		.has("isolated")
		.has("○ Stopped")
		.has("Files: 0")
		.lacks("Node ID");
}

#[tokio::test]
async fn malformed_daemon_replies_become_serialization_errors() {
	// One reply of the wrong shape for each request macro: library and core actions and
	// queries, and a query sent to a named library.
	let daemon = Script::with_library()
		.ok("action:tags.create.input", json!("not an object"))
		.ok("action:network.start.input", json!([]))
		.ok("query:locations.list", json!(42))
		.ok("query:network.status", json!(null))
		.ok("query:jobs.list", json!({"jobs": "none"}))
		.start()
		.await;
	for args in [
		vec!["wing", "tag", "create", "report"],
		vec!["wing", "network", "start"],
		vec!["wing", "location", "list"],
		vec!["wing", "network", "status"],
		vec!["wing", "job", "list"],
	] {
		let error = error_of(&daemon, &args).await;
		assert!(
			error.contains("Failed to deserialize response"),
			"{args:?}: {error}"
		);
	}
}

#[tokio::test]
async fn daemon_errors_reach_the_caller_for_core_actions_and_named_libraries() {
	let daemon = Script::with_library()
		.fail(
			"action:network.start.input",
			DaemonError::OperationFailed("port busy".into()),
		)
		.fail(
			"query:jobs.list",
			DaemonError::OperationFailed("library closed".into()),
		)
		.start()
		.await;
	assert!(error_of(&daemon, &["wing", "network", "start"])
		.await
		.contains("port busy"));
	assert!(error_of(&daemon, &["wing", "job", "list"])
		.await
		.contains("library closed"));
}

#[tokio::test]
async fn device_file_of_the_daemon_sets_this_process_identity() {
	// `run_client_command` reads the daemon's device.json; a malformed one is ignored.
	let daemon = Script::with_library()
		.ok("query:locations.list", json!({"locations":[]}))
		.start()
		.await;
	for content in [
		json!({"id":"550e8400-e29b-41d4-a716-446655440040","slug":"fixture-device"}).to_string(),
		"{not json".to_string(),
	] {
		let root = tempfile::tempdir().unwrap();
		std::fs::write(root.path().join("device.json"), &content).unwrap();
		capture_in(
			&daemon,
			&["wing", "location", "list"],
			OutputFormat::Human,
			None,
			root.path(),
		)
		.await
		.ok()
		.has("No locations found");
	}
}

// --- second copies ----------------------------------------------------------------------------

const RUN: &str = "550e8400-e29b-41d4-a716-4466554400aa";

/// The folder of `--to /mnt/backup` as the command sends it. Windows adds the drive.
fn backup() -> String {
	let folder = std::path::absolute("/mnt/backup").unwrap();
	folder.display().to_string()
}

fn protect_preview() -> Value {
	json!({
		"plan": "plan-1", "can_start": true, "problem": null, "target": "/mnt/backup",
		"file_count": 3, "total_bytes": 3072, "covered_count": 2, "left_out_count": 7,
		"available_bytes": 1_073_741_824u64, "reserve_bytes": 268_435_456u64,
		"files": [
			{ "file_id": TAG, "source": "/home/sam/Photos/a.jpg",
			  "destination": "/mnt/backup/Photos/a.jpg", "is_name_taken": true, "size": 1024 },
		],
		"blocked": [{
			"problem": "SameDisk", "file_count": 4, "total_bytes": 2048,
			"files": [{ "file_id": TAG, "path": "/mnt/backup/old.txt", "size": 1024 }],
		}],
	})
}

#[tokio::test]
async fn a_dry_run_shows_the_plan_and_starts_nothing() {
	let args = [
		"wing",
		"redundancy",
		"protect",
		"--to",
		"/mnt/backup",
		"--dry-run",
	];
	let daemon = Script::with_library()
		.ok("query:redundancy.protect_preview", protect_preview())
		.start()
		.await;
	let printed = human(&daemon, &args).await;
	printed.ok();
	for text in [
		"3 files, 3.0 KB",
		"2 more files",
		"7 files",
		"1.0 GB, of which 256.0 MB stay free",
		"/mnt/backup/Photos/a.jpg (name taken)",
		"and 2 more",
		"4 files not copied, 2.0 KB: on the same physical disk as the target",
		"/mnt/backup/old.txt",
		"and 3 more",
	] {
		printed.has(text);
	}
	printed.lacks("Cannot start");
	assert_eq!(
		daemon.payload("query:redundancy.protect_preview"),
		json!({ "selection": "AtRisk", "target": backup(), "limit": 20 })
	);
	assert!(daemon
		.payloads("action:redundancy.protect.input")
		.is_empty());
}

#[tokio::test]
async fn protect_sends_back_the_plan_that_it_showed() {
	let daemon = Script::with_library()
		.ok("query:redundancy.protect_preview", protect_preview())
		.ok(
			"action:redundancy.protect.input",
			json!({ "run_id": RUN, "job_id": TAG, "file_count": 3, "total_bytes": 3072 }),
		)
		.start()
		.await;
	human(
		&daemon,
		&[
			"wing",
			"redundancy",
			"protect",
			"--to",
			"/mnt/backup",
			"--retry",
			LIBRARY,
			"--yes",
		],
	)
	.await
	.ok()
	.has(&format!("Started run {RUN} as job {TAG}"));
	assert_eq!(
		daemon.payload("action:redundancy.protect.input"),
		json!({ "selection": { "Run": LIBRARY }, "target": backup(), "plan": "plan-1" })
	);
}

#[tokio::test]
async fn protect_explains_why_nothing_can_be_copied() {
	for (problem, message) in [
		(
			json!("DiskUnknown"),
			"an unknown disk is never counted as independent",
		),
		(Value::Null, "no selected file can be copied to it"),
	] {
		let mut preview = protect_preview();
		preview["can_start"] = json!(false);
		preview["problem"] = problem;
		preview["files"] = json!([]);
		preview["covered_count"] = json!(0);
		preview["left_out_count"] = json!(0);
		preview["available_bytes"] = Value::Null;
		let daemon = Script::with_library()
			.ok("query:redundancy.protect_preview", preview)
			.start()
			.await;
		human(
			&daemon,
			&[
				"wing",
				"redundancy",
				"protect",
				"--to",
				"/mnt/backup",
				"--yes",
			],
		)
		.await
		.failed_with(&format!("Nothing was copied to {}", backup()))
		.failed_with(message);
		assert!(daemon
			.payloads("action:redundancy.protect.input")
			.is_empty());
	}
}

#[tokio::test]
async fn runs_name_the_files_that_are_still_at_risk() {
	let run = json!({
		"run_id": RUN, "job_id": TAG, "job_status": "failed", "target": "/mnt/My Backup",
		"created_at": "2026-12-28T10:00:00Z", "finished_at": "2026-12-28T10:05:00Z",
		"file_count": 5, "total_bytes": 5120, "protected_count": 1, "protected_bytes": 1024,
		"waiting_count": 1, "failed_count": 2, "retried_count": 1,
		"failures": [{
			"file_id": TAG, "path": "/home/sam/a.jpg", "size": 1024,
			"problem": "VerificationFailed", "detail": "one bad byte",
		}],
	});
	let daemon = Script::with_library()
		.ok("query:redundancy.protect_runs", json!({ "runs": [run] }))
		.start()
		.await;
	let printed = human(&daemon, &["wing", "redundancy", "runs", "--run", RUN]).await;
	let quoted = if cfg!(windows) {
		"\"/mnt/My Backup\""
	} else {
		"'/mnt/My Backup'"
	};
	printed.ok();
	for text in [
		"failed",
		"1 of 5 files, 1.0 KB",
		"/home/sam/a.jpg: the copy did not match the file and was deleted (one bad byte)",
		"and 1 more",
		&format!("wing redundancy protect --to {quoted} --retry {RUN}"),
	] {
		printed.has(text);
	}
	assert_eq!(
		daemon.payload("query:redundancy.protect_runs"),
		json!({ "run_id": RUN, "limit": 10 })
	);
	let daemon = Script::with_library()
		.ok("query:redundancy.protect_runs", json!({ "runs": [] }))
		.start()
		.await;
	human(&daemon, &["wing", "redundancy", "runs"])
		.await
		.ok()
		.has("No protect runs found.");
}
