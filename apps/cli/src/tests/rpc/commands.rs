//! RPC cases for the commands that cover the daemon operations the CLI used to miss.

use super::*;
use wing_core::domain::addressing::WingPath;

const DEVICE: &str = "550e8400-e29b-41d4-a716-446655440002";
const NOW: &str = "2026-01-01T00:00:00Z";

fn lib() -> Option<uuid::Uuid> {
	Some(library())
}

fn receipt() -> Value {
	json!({"id":TAG,"job_name":"fixture"})
}

/// A local path as the CLI sends it: made absolute, which adds a drive on Windows.
fn path(p: &str) -> Value {
	serde_json::to_value(WingPath::local(std::path::absolute(p).unwrap())).unwrap()
}

/// A plain path string as the CLI sends it: made absolute, which adds a drive on Windows.
fn abs(p: &str) -> Value {
	Value::String(
		std::path::absolute(p)
			.unwrap()
			.to_string_lossy()
			.into_owned(),
	)
}

fn tag() -> Value {
	serde_json::to_value(wing_core::domain::tag::Tag::new(
		"report".into(),
		uuid::Uuid::new_v4(),
	))
	.unwrap()
}

fn file() -> Value {
	serde_json::to_value(fixture_file(
		wing_core::domain::file::EntryKind::File,
		"report",
	))
	.unwrap()
}

async fn ok(args: &[&str], steps: Vec<Step>) -> Vec<Value> {
	let mut all = vec![listing()];
	all.extend(steps);
	let (result, requests) = run(args, OutputFormat::Human, all).await;
	result.unwrap();
	requests
}

async fn ok_json(args: &[&str], steps: Vec<Step>) -> Vec<Value> {
	let mut all = vec![listing()];
	all.extend(steps);
	let (result, requests) = run(args, OutputFormat::Json, all).await;
	result.unwrap();
	requests
}

fn paired() -> Step {
	success(
		"query:network.devices.list",
		None,
		json!({"devices":[{"id":DEVICE,"name":"iPhone","deviceType":"phone","osVersion":"iOS 18","appVersion":"3.9.0","isConnected":true,"lastSeen":NOW}],"total":1,"connected":1}),
	)
}

fn discovered() -> Value {
	let stats = json!({"total_files":3,"total_size":10,"location_count":1,"tag_count":0,"thumbnail_count":0,"database_size":0,"last_indexed":null,"updated_at":NOW});
	json!({"deviceId":DEVICE,"deviceName":"iPhone","libraries":[{"id":TAG,"name":"Phone Photos","description":null,"createdAt":NOW,"statistics":stats}],"isOnline":true})
}

fn sync_done() -> Value {
	json!({"success":true,"localLibraryId":LIBRARY,"remoteLibraryId":TAG,"devicesRegistered":true,"message":"fixture"})
}

#[tokio::test]
async fn network_sync_libraries_resolves_the_device_by_name() {
	let req = ok(
		&["wing", "network", "sync", "libraries", "iphone"],
		vec![
			paired(),
			success("query:network.sync_setup.discover", None, discovered()),
		],
	)
	.await;
	assert_eq!(req[2]["deviceId"], DEVICE);
}

#[tokio::test]
async fn network_sync_setup_shares_the_current_library_like_the_dialog() {
	let req = ok(
		&["wing", "network", "sync", "setup", DEVICE],
		vec![
			paired(),
			listing(),
			success("query:core.status", None, core_status("node")),
			success("action:network.sync_setup.input", None, sync_done()),
		],
	)
	.await;
	let input = &req[4];
	assert_eq!(input["localLibraryId"], LIBRARY);
	assert_eq!(input["remoteDeviceId"], DEVICE);
	assert_eq!(input["localDeviceId"], LIBRARY);
	assert_eq!(input["leaderDeviceId"], LIBRARY);
	assert!(input["remoteLibraryId"].is_null());
	assert_eq!(input["action"]["type"], "shareLocalLibrary");
	assert_eq!(input["action"]["libraryName"], "isolated");
}

#[tokio::test]
async fn network_sync_setup_joins_a_remote_library_by_name() {
	let req = ok(
		&[
			"wing",
			"network",
			"sync",
			"setup",
			"iPhone",
			"--library",
			"isolated",
			"--action",
			"join",
			"--remote-library",
			"phone photos",
		],
		vec![
			paired(),
			listing(),
			success("query:network.sync_setup.discover", None, discovered()),
			success("query:core.status", None, core_status("node")),
			success(
				"action:network.sync_setup.input",
				None,
				json!({"success":false,"localLibraryId":LIBRARY,"remoteLibraryId":null,"devicesRegistered":false,"message":"offline"}),
			),
		],
	)
	.await;
	let input = &req[5];
	assert_eq!(input["remoteLibraryId"], TAG);
	assert_eq!(input["action"]["type"], "joinRemoteLibrary");
	assert_eq!(input["action"]["remoteLibraryName"], "Phone Photos");
}

#[tokio::test]
async fn network_sync_setup_reports_missing_names() {
	let (result, _) = run(
		&["wing", "network", "sync", "setup", "tablet"],
		OutputFormat::Human,
		vec![listing(), paired()],
	)
	.await;
	assert!(result
		.unwrap_err()
		.to_string()
		.contains("No paired device is called \"tablet\""));

	let (result, _) = run(
		&[
			"wing", "network", "sync", "setup", "iPhone", "--action", "join",
		],
		OutputFormat::Human,
		vec![listing(), paired(), listing()],
	)
	.await;
	assert!(result.unwrap_err().to_string().contains("--remote-library"));

	let (result, _) = run(
		&[
			"wing",
			"network",
			"sync",
			"setup",
			"iPhone",
			"--action",
			"join",
			"--remote-library",
			"Music",
		],
		OutputFormat::Human,
		vec![
			listing(),
			paired(),
			listing(),
			success("query:network.sync_setup.discover", None, discovered()),
		],
	)
	.await;
	assert!(result
		.unwrap_err()
		.to_string()
		.contains("no library matching"));
}

#[tokio::test]
async fn network_start_stop_and_proxy_pairing() {
	ok(
		&["wing", "network", "start"],
		vec![success(
			"action:network.start.input",
			None,
			json!({"started":true}),
		)],
	)
	.await;
	ok(
		&["wing", "network", "stop"],
		vec![success(
			"action:network.stop.input",
			None,
			json!({"stopped":false}),
		)],
	)
	.await;
	let req = ok(
		&["wing", "network", "pair", "vouch", TAG, DEVICE],
		vec![success(
			"action:network.pair.vouch.input",
			None,
			json!({"success":true,"pending_count":1}),
		)],
	)
	.await;
	assert_eq!(req[1]["target_device_ids"], json!([DEVICE]));
	let session = json!({"session":{"id":TAG,"vouchee_device_id":DEVICE,"vouchee_device_name":"iPhone","voucher_device_id":LIBRARY,"created_at":NOW,"state":"InProgress","vouches":[{"device_id":LIBRARY,"device_name":"Laptop","status":"Rejected","updated_at":NOW,"reason":"busy"}]}});
	ok(
		&["wing", "network", "pair", "vouching", TAG],
		vec![success(
			"query:network.pair.vouching_session",
			None,
			session,
		)],
	)
	.await;
	ok(
		&["wing", "network", "pair", "vouching", TAG],
		vec![success(
			"query:network.pair.vouching_session",
			None,
			json!({"session":null}),
		)],
	)
	.await;
	for (flag, accepted, error) in [
		(None, true, Value::Null),
		(Some("--reject"), false, json!("gone")),
	] {
		let mut args = vec!["wing", "network", "pair", "confirm", TAG];
		args.extend(flag);
		let req = ok(
			&args,
			vec![success(
				"action:network.pair.confirmProxy.input",
				None,
				json!({"success":error.is_null(),"error":error}),
			)],
		)
		.await;
		assert_eq!(req[1]["accepted"], accepted);
	}
	ok(
		&["wing", "network", "pair", "vouch", TAG, DEVICE],
		vec![success(
			"action:network.pair.vouch.input",
			None,
			json!({"success":false,"pending_count":0}),
		)],
	)
	.await;
}

#[tokio::test]
async fn devices_rename_updates_name_and_slug() {
	let req = ok(
		&["wing", "devices", "rename", "Desk", "--slug", "desk"],
		vec![success(
			"action:device.update.input",
			None,
			json!({"name":"Desk","slug":"desk"}),
		)],
	)
	.await;
	assert_eq!(req[1], json!({"name":"Desk","slug":"desk"}));
}

#[tokio::test]
async fn trash_lists_restores_and_purges() {
	let items = json!({"items":[{"id":"t1","name":"old","original_path":"/x/old","deleted_at":1767225600,"is_dir":true,"size":null}],"supported":true});
	ok(
		&["wing", "trash", "list"],
		vec![success("query:trash.list", None, items.clone())],
	)
	.await;
	ok(
		&["wing", "trash", "list"],
		vec![success(
			"query:trash.list",
			None,
			json!({"items":[],"supported":false}),
		)],
	)
	.await;
	let req = ok(
		&["wing", "trash", "restore", "t1", "--path", "/x/y"],
		vec![success(
			"action:trash.restore.input",
			None,
			json!({"restored":2}),
		)],
	)
	.await;
	// Windows adds the drive of the shell.
	let original = std::path::absolute("/x/y").unwrap();
	assert_eq!(req[1]["original_paths"], json!([original]));
	let req = ok(
		&["wing", "trash", "purge", "--all", "-y"],
		vec![
			success("query:trash.list", None, items),
			success("action:trash.purge.input", None, json!({"purged":1})),
		],
	)
	.await;
	assert_eq!(req[2]["ids"], json!(["t1"]));
	ok(
		&["wing", "trash", "purge", "--all", "-y"],
		vec![success(
			"query:trash.list",
			None,
			json!({"items":[],"supported":true}),
		)],
	)
	.await;
	let (result, _) = run(
		&["wing", "trash", "restore"],
		OutputFormat::Human,
		vec![listing()],
	)
	.await;
	assert!(result.is_err());
}

#[tokio::test]
async fn library_rename_export_open_and_config() {
	let req = ok(
		&["wing", "library", "rename", "Work"],
		vec![success(
			"action:libraries.rename.input",
			lib(),
			json!({"library_id":LIBRARY,"old_name":"isolated","new_name":"Work"}),
		)],
	)
	.await;
	assert_eq!(req[1]["library_id"], LIBRARY);
	assert_eq!(req[1]["new_name"], "Work");
	let req = ok(
		&["wing", "library", "export", "out", "--thumbnails"],
		vec![success(
			"action:libraries.export.input",
			lib(),
			json!({"library_id":LIBRARY,"library_name":"isolated","export_path":"/out","exported_files":["library.db"]}),
		)],
	)
	.await;
	assert_eq!(req[1]["include_thumbnails"], true);
	assert_eq!(req[1]["include_previews"], false);
	let req = ok(
		&["wing", "library", "open", "/libs/Work.winglibrary"],
		vec![success(
			"action:libraries.open.input",
			None,
			json!({"library_id":TAG,"name":"Work","path":"/libs/Work.winglibrary"}),
		)],
	)
	.await;
	assert_eq!(req[1]["path"], abs("/libs/Work.winglibrary"));
	let req = ok(
		&["wing", "library", "restore", "/backups/work"],
		vec![success(
			"action:libraries.restore.input",
			None,
			json!({"library_id":TAG,"name":"Work","path":"/libs/Work.winglibrary"}),
		)],
	)
	.await;
	assert_eq!(req[1]["backup_path"], abs("/backups/work"));
	assert!(req[1].get("password").is_none());
	let settings = json!({"generate_thumbnails":true,"thumbnail_quality":80,"enable_ai_tagging":false,"sync_enabled":true,"encryption_enabled":false,"auto_track_system_volumes":true,"auto_track_external_volumes":false,"indexer":{"no_system_files":true,"no_git":true,"no_dev_dirs":true,"no_hidden":false,"gitignore":true,"only_images":false}});
	ok(
		&["wing", "library", "config", "show"],
		vec![success("query:config.library.get", lib(), settings)],
	)
	.await;
	let req = ok(
		&[
			"wing",
			"library",
			"config",
			"set",
			"--sync",
			"false",
			"--thumbnail-quality",
			"90",
		],
		vec![success(
			"action:config.library.update.input",
			lib(),
			json!({"success":true,"message":"saved"}),
		)],
	)
	.await;
	assert_eq!(req[1]["sync_enabled"], false);
	assert_eq!(req[1]["thumbnail_quality"], 90);
	assert!(req[1]["encryption_enabled"].is_null());
	let (result, _) = run(
		&["wing", "library", "config", "set"],
		OutputFormat::Human,
		vec![listing()],
	)
	.await;
	assert!(result.is_err());
}

#[tokio::test]
async fn library_lock_and_sharing_policy() {
	let protection = |unlocked: bool, policy: &str, chosen: bool| json!({"library_id":LIBRARY,"name":"Taxes","path":"/libs/Taxes.winglibrary","encrypted_at_rest":true,"unlocked":unlocked,"sharing_policy":policy,"sharing_chosen":chosen});
	let req = ok(
		&["wing", "library", "lock"],
		vec![success(
			"action:libraries.lock.input",
			None,
			protection(false, "off", false),
		)],
	)
	.await;
	assert_eq!(req[1]["library_id"], LIBRARY);

	// Without a policy it only asks, also about a library that is locked.
	let req = ok(
		&["wing", "library", "sharing", "--library-id", TAG],
		vec![success(
			"query:libraries.protection",
			None,
			json!([protection(false, "off", false)]),
		)],
	)
	.await;
	assert_eq!(req[1]["library_id"], TAG);
	let (result, _) = run(
		&["wing", "library", "sharing"],
		OutputFormat::Human,
		vec![
			listing(),
			success("query:libraries.protection", None, json!([])),
		],
	)
	.await;
	assert!(result.unwrap_err().to_string().contains("not found"));

	for (argument, policy) in [
		("off", "off"),
		("paired-devices", "paired_devices"),
		("unrestricted", "unrestricted"),
	] {
		let req = ok(
			&["wing", "library", "sharing", argument],
			vec![success(
				"action:libraries.set_sharing.input",
				lib(),
				protection(true, policy, true),
			)],
		)
		.await;
		assert_eq!(req[1]["policy"], policy);
	}

	ok(
		&["wing", "library", "open", "/libs/Taxes.winglibrary"],
		vec![success(
			"action:libraries.open.input",
			None,
			json!({"library_id":TAG,"name":"Taxes","path":"/libs/Taxes.winglibrary","protection":protection(true, "off", false)}),
		)],
	)
	.await;
}

pub(super) fn app_config(token: Value) -> Value {
	json!({"version":1,"data_dir":"/data","log_level":"info","telemetry_enabled":false,
		"preferences":{"theme":"dark","language":"pt"},
		"job_logging":{"enabled":true,"log_directory":"job_logs","max_file_size":10,"include_debug":false,"log_ephemeral_jobs":false},
		"services":{"networking_enabled":true,"volume_monitoring_enabled":true,"fs_watcher_enabled":true,"statistics_listener_enabled":true},
		"logging":{"main_filter":"info","streams":[]},
		"proxy_pairing":{"auto_accept_vouched":true,"auto_vouch_to_all":false,"vouch_signature_max_age":300,"vouch_response_timeout":30,"vouch_queue_retry_limit":3},
		"wingbot":{"enabled":false,"base_url":"http://localhost","auth_token":token,"default_agent_id":"main","default_sender_name":"me"},
		"wingdrop":{"enabled":true,"destination":null,"effective_destination":"/home/me/Wingdrop"}})
}

#[tokio::test]
async fn settings_show_hides_the_wingbot_token_and_set_sends_flags() {
	let legacy: wing_core::ops::config::app::get::AppConfigOutput =
		serde_json::from_value(app_config(Value::Null)).unwrap();
	assert!(!legacy.services.recovery_enabled);
	for token in [json!("secret"), Value::Null] {
		ok(
			&["wing", "settings", "show"],
			vec![success("query:config.app.get", None, app_config(token))],
		)
		.await;
	}
	let req = ok(
		&[
			"wing",
			"settings",
			"set",
			"--theme",
			"light",
			"--recovery",
			"true",
			"--wingdrop-review-senders",
			"false",
			"--wingdrop",
			"false",
		],
		vec![success(
			"action:config.app.update.input",
			None,
			json!({"success":true,"message":"saved","requires_restart":true}),
		)],
	)
	.await;
	assert_eq!(req[1]["theme"], "light");
	assert_eq!(req[1]["wingdrop_enabled"], false);
	assert_eq!(req[1]["wingdrop_review_senders"], false);
	assert_eq!(req[1]["recovery_enabled"], true);
	assert!(req[1]["wingbot_auth_token"].is_null());
}

#[tokio::test]
async fn tag_commands_reach_their_operations() {
	let req = ok(
		&["wing", "tag", "untag", TAG, "--tags", TAG],
		vec![success(
			"action:tags.unapply.input",
			lib(),
			json!({"entries_affected":1,"tags_removed":1,"warnings":["partial"]}),
		)],
	)
	.await;
	assert_eq!(req[1]["entry_ids"], json!([TAG]));
	for body in [json!({"tag":tag()}), json!({"tag":null})] {
		ok(
			&["wing", "tag", "show", TAG],
			vec![success("query:tags.by_id", lib(), body)],
		)
		.await;
	}
	ok(
		&["wing", "tag", "children", TAG],
		vec![success(
			"query:tags.children",
			lib(),
			json!({"children":[tag()]}),
		)],
	)
	.await;
	ok(
		&["wing", "tag", "ancestors", TAG],
		vec![success(
			"query:tags.ancestors",
			lib(),
			json!({"ancestors":[]}),
		)],
	)
	.await;
	for files in [json!([file()]), json!([])] {
		ok(
			&["wing", "tag", "files", TAG, "--include-children"],
			vec![success("query:files.by_tag", lib(), json!({"files":files}))],
		)
		.await;
	}
	ok(
		&["wing", "tag", "delete", TAG, "-y"],
		vec![success(
			"action:tags.delete.input",
			lib(),
			json!({"deleted":true}),
		)],
	)
	.await;
}

#[tokio::test]
async fn tag_show_renders_a_full_tag() {
	let mut full = tag();
	full["namespace"] = json!("work");
	full["display_name"] = json!("Report");
	full["aliases"] = json!(["rpt"]);
	full["description"] = json!("Quarterly");
	ok(
		&["wing", "tag", "show", TAG],
		vec![success("query:tags.by_id", lib(), json!({"tag":full}))],
	)
	.await;
}

#[tokio::test]
async fn job_active_and_remote_for_one_device() {
	ok(
		&["wing", "job", "active"],
		vec![success(
			"query:jobs.active",
			lib(),
			json!({"jobs":[{"id":TAG,"name":"indexer","status":"running","progress":0.5,"action_type":null,"action_context":null}],"running_count":1,"paused_count":0}),
		)],
	)
	.await;
	let job = json!({"job_id":"j1","job_type":"indexer","library_id":LIBRARY,"device_id":DEVICE,"device_name":"iPhone","status":"running","progress":0.25,"message":"scanning","generic_progress":null,"started_at":null,"completed_at":null,"error":null});
	for jobs in [json!([job]), json!([])] {
		let req = ok(
			&["wing", "job", "remote", "--device", DEVICE],
			vec![success(
				"query:jobs.remote.for_device",
				None,
				json!({"jobs":jobs}),
			)],
		)
		.await;
		assert_eq!(req[1]["device_id"], DEVICE);
	}
}

#[tokio::test]
async fn location_rename_index_run_and_suggestions() {
	let req = ok(
		&["wing", "location", "rename", TAG, "Photos"],
		vec![success(
			"action:locations.update.input",
			lib(),
			json!({"id":TAG}),
		)],
	)
	.await;
	assert_eq!(req[1]["name"], "Photos");
	for (arg, class) in [
		("hot", json!("Hot")),
		("warm", json!("Warm")),
		("cold", json!("Cold")),
		("none", Value::Null),
	] {
		let req = ok(
			&["wing", "location", "set-class", TAG, arg],
			vec![success(
				"action:locations.set_class.input",
				lib(),
				json!({"id":TAG,"logical_class":class}),
			)],
		)
		.await;
		assert_eq!(req[1], json!({"id":TAG,"logical_class":class}));
	}
	let replaced = json!({"replaced":{"mount_point":"/home","old":null,
		"new":{"name":"home","total_capacity":2000},"new_disk":"fp2",
		"locations":[{"id":TAG,"name":"Docs","path":"/home/docs"},
			{"id":DEVICE,"name":"Photos","path":"/home/photos"}],"entry_count":5}});
	let part = |next: Value| {
		success(
			"query:locations.compare_disk",
			lib(),
			json!({"entries":3,"same_files":2,"differences":[],"next":next}),
		)
	};
	let find = || success("query:locations.replaced_disk", lib(), replaced.clone());
	let ids = json!([TAG, DEVICE]);
	// Without --apply the last request is a comparison.
	let preview = ["wing", "location", "accept-disk", TAG];
	let req = ok(&preview, vec![find(), part(json!(9)), part(Value::Null)]).await;
	assert_eq!(req[1], json!({"location_id":TAG}));
	assert_eq!(
		req[2],
		json!({"locations":ids,"new_disk":"fp2","after":null})
	);
	assert_eq!(req[3], json!({"locations":ids,"new_disk":"fp2","after":9}));
	assert_eq!(req.len(), 4);
	let accepted = success(
		"action:locations.accept_disk.input",
		lib(),
		json!({"locations":ids,"jobs":[TAG],"unscanned":[]}),
	);
	let req = ok_json(
		&[&preview[..], &["--apply"]].concat(),
		vec![find(), part(Value::Null), accepted],
	)
	.await;
	assert_eq!(req[3], json!({"locations":ids,"new_disk":"fp2"}));
	let nothing = success(
		"query:locations.replaced_disk",
		lib(),
		json!({"replaced":null}),
	);
	let (result, _) = run(&preview, OutputFormat::Human, vec![listing(), nothing]).await;
	let error = result.unwrap_err().to_string();
	assert!(error.contains("nothing to accept"), "{error}");
	let req = ok(
		&[
			"wing",
			"location",
			"enable-indexing",
			TAG,
			"--mode",
			"content",
		],
		vec![success(
			"action:locations.enable_indexing.input",
			lib(),
			json!({"location_id":TAG,"job_id":"j1"}),
		)],
	)
	.await;
	assert_eq!(req[1]["index_mode"], "content");
	let req = ok(
		&["wing", "location", "run", TAG, "speech-to-text", "--force"],
		vec![success(
			"action:locations.triggerJob.input",
			lib(),
			json!({"job_id":TAG,"job_type":"speech_to_text","location_id":TAG}),
		)],
	)
	.await;
	assert_eq!(req[1]["job_type"], "speech_to_text");
	assert_eq!(req[1]["force"], true);
	for locations in [
		json!([{"name":"Documents","path":"/home/me/Documents","wing_path":path("/home/me/Documents")}]),
		json!([]),
	] {
		ok(
			&["wing", "location", "suggested"],
			vec![success(
				"query:locations.suggested",
				lib(),
				json!({"locations":locations}),
			)],
		)
		.await;
	}
}

#[tokio::test]
async fn volume_commands_reach_their_operations() {
	let req = ok(
		&["wing", "volume", "list", "--all"],
		vec![success("query:volumes.list", lib(), json!({"volumes":[]}))],
	)
	.await;
	assert_eq!(req[1]["filter"], "All");
	let req = ok(
		&["wing", "volume", "track", "fp1", "--name", "USB"],
		vec![success(
			"action:volumes.track.input",
			lib(),
			json!({"volume_id":TAG,"fingerprint":"fp1","name":"USB","is_online":true}),
		)],
	)
	.await;
	assert_eq!(req[1]["display_name"], "USB");
	for success_flag in [true, false] {
		ok(
			&["wing", "volume", "untrack", TAG],
			vec![success(
				"action:volumes.untrack.input",
				lib(),
				json!({"volume_id":TAG,"success":success_flag}),
			)],
		)
		.await;
	}
	for message in [json!("busy"), Value::Null] {
		ok(
			&["wing", "volume", "eject", "fp1"],
			vec![success(
				"action:volumes.eject.input",
				lib(),
				json!({"fingerprint":"fp1","success":message.is_null(),"message":message}),
			)],
		)
		.await;
	}
	let req = ok(
		&["wing", "volume", "refresh", "--force"],
		vec![success(
			"action:volumes.refresh.input",
			lib(),
			json!({"volumes_refreshed":2,"volumes_failed":0}),
		)],
	)
	.await;
	assert_eq!(req[1]["force"], true);
	let req = ok(
		&["wing", "volume", "speed-test", "fp1"],
		vec![success(
			"action:volumes.speed_test.input",
			lib(),
			json!({"fingerprint":"fp1","read_speed_mbps":500,"write_speed_mbps":null}),
		)],
	)
	.await;
	assert_eq!(req[1]["fingerprint"], "fp1");
	let volume = wing_core::domain::Volume::new(
		TAG.parse().unwrap(),
		wing_core::volume::VolumeFingerprint("fp1".into()),
		"USB".into(),
		"/mnt/usb".into(),
	);
	for (arg, class) in [
		("ssd", json!("SSD")),
		("hdd", json!("HDD")),
		("network", json!("Network")),
		("virtual", json!("Virtual")),
		("none", Value::Null),
	] {
		let req = ok(
			&["wing", "volume", "set-class", TAG, arg],
			vec![success(
				"action:volumes.set_class.input",
				lib(),
				json!({ "volume": &volume }),
			)],
		)
		.await;
		assert_eq!(req[1], json!({"volume_id":TAG,"class":class}));
	}
	let req = ok(
		&["wing", "volume", "index", "fp1", "--scope", "current"],
		vec![success(
			"action:volumes.index.input",
			lib(),
			json!({"volume_id":TAG,"job_id":TAG,"total_files":null,"total_directories":null,"message":"Indexing"}),
		)],
	)
	.await;
	assert_eq!(req[1]["scope"], "Current");
	for drives in [
		json!([]),
		json!([{"device":"/dev/sdc1","label":"PHOTOS","file_system":"exfat","size":30000000000_u64,"removable":true},
			{"device":"/dev/nvme0n1p2","label":null,"file_system":"ntfs","size":512000000000_u64,"removable":false}]),
	] {
		let req = ok(
			&["wing", "volume", "drives"],
			vec![success(
				"query:volumes.drives",
				lib(),
				json!({"drives":drives,"auto_mount_removable":true}),
			)],
		)
		.await;
		assert_eq!(req[1], json!({}));
	}
	let req = ok(
		&["wing", "volume", "mount", "/dev/sdc1"],
		vec![success(
			"action:volumes.mount.input",
			lib(),
			json!({"device":"/dev/sdc1","mount_point":"/run/media/ana/PHOTOS"}),
		)],
	)
	.await;
	assert_eq!(req[1]["device"], "/dev/sdc1");
}

#[tokio::test]
async fn file_favorite_takes_an_id_or_an_indexed_path() {
	let req = ok(
		&["wing", "file", "favorite", TAG],
		vec![success(
			"action:metadata.set_favorite.input",
			lib(),
			json!({"entry_uuid":TAG,"favorite":true}),
		)],
	)
	.await;
	assert_eq!(req[1]["is_favorite"], true);
	let found = file();
	let id = found["id"].clone();
	let req = ok(
		&["wing", "file", "unfavorite", "report.txt"],
		vec![
			success("query:files.by_path", lib(), found),
			success(
				"action:metadata.set_favorite.input",
				lib(),
				json!({"entry_uuid":TAG,"favorite":false}),
			),
		],
	)
	.await;
	assert_eq!(req[2]["entry_uuid"], id);
	assert_eq!(req[2]["is_favorite"], false);
	let (result, _) = run(
		&["wing", "file", "favorite", "missing.txt"],
		OutputFormat::Human,
		vec![
			listing(),
			success("query:files.by_path", lib(), Value::Null),
		],
	)
	.await;
	assert!(result.unwrap_err().to_string().contains("is not indexed"));
}

#[tokio::test]
async fn file_create_commands_split_parent_and_name() {
	let created = json!({"path":path("/tmp/new.txt"),"undo_id":null});
	let req = ok(
		&["wing", "file", "touch", "/tmp/new.txt"],
		vec![success(
			"action:files.createFile.input",
			lib(),
			created.clone(),
		)],
	)
	.await;
	assert_eq!(req[1]["name"], "new.txt");
	assert_eq!(req[1]["parent"], path("/tmp"));
	let req = ok(
		&["wing", "file", "symlink", "/tmp/target", "/tmp/link"],
		vec![success(
			"action:files.createSymlink.input",
			lib(),
			created.clone(),
		)],
	)
	.await;
	assert_eq!(req[1]["target"], path("/tmp/target"));
	assert_eq!(req[1]["name"], "link");
	let req = ok(
		&["wing", "file", "from-template", "/t/a.odt", "/tmp/b.odt"],
		vec![success(
			"action:files.createFromTemplate.input",
			lib(),
			created,
		)],
	)
	.await;
	assert_eq!(req[1]["template"], path("/t/a.odt"));
	for body in [
		json!({"directory":"/t","templates":[{"name":"a.odt","path":path("/t/a.odt")}]}),
		json!({"directory":null,"templates":[]}),
	] {
		ok(
			&["wing", "file", "templates"],
			vec![success("query:files.templates", lib(), body)],
		)
		.await;
	}
}

#[tokio::test]
async fn file_permission_commands() {
	ok(
		&["wing", "file", "perms", "/tmp/x"],
		vec![success(
			"query:files.permissions",
			lib(),
			json!({"mode":0o100644,"owner":"me","group":"users","is_dir":false,"is_owner":true,"available_groups":["users","wheel"]}),
		)],
	)
	.await;
	let changed = json!({"changed":1,"failed":["/tmp/x/y"]});
	let req = ok(
		&["wing", "file", "chmod", "-R", "750", "/tmp/x"],
		vec![success(
			"action:files.setPermissions.input",
			lib(),
			changed.clone(),
		)],
	)
	.await;
	assert_eq!(req[1]["mode"], 0o750);
	assert_eq!(req[1]["recursive"], true);
	let req = ok(
		&["wing", "file", "chgrp", "wheel", "/tmp/x"],
		vec![success("action:files.setGroup.input", lib(), changed)],
	)
	.await;
	assert_eq!(req[1]["group"], "wheel");
}

#[tokio::test]
async fn file_comparison_commands() {
	use wing_core::domain::file::EntryKind;
	use wing_core::ops::files::diff::DiffEntry;
	let entry = DiffEntry {
		relative_path: "a.txt".into(),
		wing_path: WingPath::local("/src/a.txt"),
		uuid: None,
		size: 3,
		modified_at: None,
		content_id: None,
		kind: EntryKind::File,
	};
	let diff = json!({"only_in_source":[entry],"only_in_target":[],"modified":[],"matched_count":4,"copy_size":3,"total_scanned":5});
	let req = ok(
		&[
			"wing",
			"file",
			"diff",
			"/src",
			"/dst",
			"--strategy",
			"content",
		],
		vec![success("action:files.diff.input", lib(), diff.clone())],
	)
	.await;
	assert_eq!(req[1]["strategy"], "content");
	// --copy dispatches one copy per destination folder after the diff.
	let entry_json = serde_json::to_value(&diff["only_in_source"][0]).unwrap();
	let req = ok(
		&["wing", "file", "diff", "/src", "/dst", "--copy", "--yes"],
		vec![
			success("action:files.diff.input", lib(), diff.clone()),
			success(
				"action:files.copy.input",
				lib(),
				json!({"id":"00000000-0000-0000-0000-000000000001","job_name":"file_copy"}),
			),
		],
	)
	.await;
	assert_eq!(req[2]["sources"]["paths"][0], entry_json["wing_path"]);
	assert_eq!(req[2]["overwrite"], false);
	assert_eq!(
		req[2]["destination"],
		serde_json::to_value(WingPath::local(std::path::absolute("/dst").unwrap())).unwrap()
	);
	// Nothing missing: no copy is sent.
	let empty = json!({"only_in_source":[],"only_in_target":[],"modified":[],"matched_count":4,"copy_size":0,"total_scanned":4});
	let req = ok(
		&["wing", "file", "diff", "/src", "/dst", "--copy", "--yes"],
		vec![success("action:files.diff.input", lib(), empty)],
	)
	.await;
	assert_eq!(req.len(), 2);
	let req = ok(
		&["wing", "file", "compare", "/a", "/b"],
		vec![success(
			"query:files.compare_folders",
			lib(),
			json!({"entries":[{"relative_path":"x","status":"OnlyLeft","left":{"is_dir":false,"size":1,"modified":null},"right":null}],"identical":2,"unreadable":0}),
		)],
	)
	.await;
	assert_eq!(req[1], json!({"left":abs("/a"),"right":abs("/b")}));
	let req = ok(
		&[
			"wing",
			"file",
			"duplicates",
			"/a",
			"--algorithm",
			"size-only",
		],
		vec![success(
			"action:files.duplicate_detection.input",
			lib(),
			receipt(),
		)],
	)
	.await;
	assert_eq!(req[1]["algorithm"], "size_only");
	let req = ok(
		&["wing", "file", "unique", TAG, "--limit", "5"],
		vec![success(
			"query:files.unique_to_location",
			lib(),
			json!({"unique_files":[file()],"total_count":1,"total_size":2048,
				"unhashed_count":2,"unhashed_size":10}),
		)],
	)
	.await;
	assert_eq!(req[1]["limit"], 5);
	ok(
		&["wing", "file", "instances", TAG],
		vec![success(
			"query:files.alternate_instances",
			lib(),
			json!({"instances":[file()],"total_count":1}),
		)],
	)
	.await;
}

#[tokio::test]
async fn file_web_link_passes_cloud_paths_through() {
	for url in [json!("https://drive.google.com/file/d/x"), Value::Null] {
		let req = ok(
			&[
				"wing",
				"file",
				"web-link",
				"gdrive://me@gmail.com/Report.pdf",
			],
			vec![success(
				"query:files.cloud_web_link",
				lib(),
				json!({ "url": url }),
			)],
		)
		.await;
		assert!(
			req[1]["path"].to_string().contains("Report.pdf"),
			"{}",
			req[1]
		);
		assert!(
			!req[1]["path"].to_string().contains("Physical"),
			"{}",
			req[1]
		);
	}
}

#[tokio::test]
async fn file_folder_facts() {
	let image = serde_json::to_value(wing_core::domain::ContentKind::Image).unwrap();
	ok(
		&["wing", "file", "kinds"],
		vec![success(
			"query:files.content_kind_stats",
			lib(),
			json!({"stats":[{"kind":image,"name":"Image","file_count":2,"browsed_count":0}],"total_files":2}),
		)],
	)
	.await;
	ok(
		&["wing", "file", "sizes", "/a"],
		vec![success(
			"query:files.directory_sizes",
			lib(),
			json!({"sizes":{"/a/x":10,"/a/y":20},"unavailable_paths":["/a/z"]}),
		)],
	)
	.await;
	for body in [
		json!({"repository_root":"/a","inherited_status":"modified","entries":{"b":"added","a":"untracked"}}),
		json!({"repository_root":null,"inherited_status":null,"entries":{}}),
	] {
		ok(
			&["wing", "file", "vcs", "/a"],
			vec![success("query:files.vcs_status", lib(), body)],
		)
		.await;
	}
}

#[tokio::test]
async fn archive_compress_and_extract_start_jobs() {
	let req = ok(
		&[
			"wing", "archive", "compress", "/a", "/b", "--name", "out", "--to", "/dst", "--format",
			"tar-gz",
		],
		vec![success("action:archive.compress.input", lib(), receipt())],
	)
	.await;
	assert_eq!(req[1]["format"], "tar_gz");
	assert_eq!(req[1]["destination"], path("/dst"));
	let req = ok(
		&["wing", "archive", "extract", "/a.zip", "--to", "/dst"],
		vec![success("action:archive.extract.input", lib(), receipt())],
	)
	.await;
	assert_eq!(req[1]["archive"], path("/a.zip"));
}

#[tokio::test]
async fn media_commands_reach_their_operations() {
	let generated = json!({"generated_count":1,"variants":["grid"]});
	let req = ok(
		&[
			"wing",
			"media",
			"thumbnail",
			TAG,
			"--variant",
			"w256",
			"--force",
		],
		vec![success(
			"action:media.thumbnail.regenerate.input",
			lib(),
			generated.clone(),
		)],
	)
	.await;
	assert_eq!(req[1]["variants"], json!(["w256"]));
	ok(
		&["wing", "media", "thumbnails", "/a.jpg"],
		vec![success("action:media.thumbnail.input", lib(), receipt())],
	)
	.await;
	let req = ok(
		&["wing", "media", "thumbstrip", TAG],
		vec![success(
			"action:media.thumbstrip.generate.input",
			lib(),
			generated,
		)],
	)
	.await;
	assert!(req[1]["variants"].is_null());
	ok(
		&["wing", "media", "proxy", TAG, "--resolution", "quick"],
		vec![success(
			"action:media.proxy.generate.input",
			lib(),
			json!({"generated_count":1,"variants":["quick"],"encoding_time_secs":3}),
		)],
	)
	.await;
	let job = json!({"job_id":"j1"});
	let req = ok(
		&["wing", "media", "ocr", TAG, "--language", "por"],
		vec![success(
			"action:media.ocr.extract.input",
			lib(),
			job.clone(),
		)],
	)
	.await;
	assert_eq!(req[1]["languages"], json!(["por"]));
	ok(
		&["wing", "media", "transcribe", TAG, "--model", "base"],
		vec![success(
			"action:media.speech.transcribe.input",
			lib(),
			job.clone(),
		)],
	)
	.await;
	ok(
		&["wing", "media", "splat", TAG],
		vec![success("action:media.splat.generate.input", lib(), job)],
	)
	.await;
}

#[tokio::test]
async fn media_models_list_download_and_delete() {
	use wing_core::ops::models::{ModelInfo, ModelProvider, ModelType};
	let model = ModelInfo {
		id: "base".into(),
		name: "Base".into(),
		model_type: ModelType::Whisper,
		size_bytes: 142_000_000,
		provider: ModelProvider::HuggingFace {
			repo: "fixture".into(),
		},
		filename: "base.bin".into(),
		downloaded: true,
		description: None,
	};
	ok(
		&["wing", "media", "models", "list"],
		vec![success(
			"query:models.whisper.list",
			None,
			json!({"models":[model],"total_downloaded_size":142000000}),
		)],
	)
	.await;
	let req = ok(
		&["wing", "media", "models", "download", "base"],
		vec![success(
			"action:models.whisper.download.input",
			None,
			json!({"job_id":"j1"}),
		)],
	)
	.await;
	assert_eq!(req[1]["model"], "base");
	ok(
		&["wing", "media", "models", "delete", "base"],
		vec![success(
			"action:models.whisper.delete.input",
			None,
			json!({"deleted":false}),
		)],
	)
	.await;
}

fn source() -> Value {
	json!({"id":TAG,"name":"Inbox","data_type":"email","adapter_id":"mail","item_count":3,"last_synced":"today","status":"ready","stale":false,"progress":null})
}

fn item() -> Value {
	json!({"id":"i1","position":1,"external_id":"e1","title":"Hello","preview":"Body","subtitle":null,"date":"2026-01-01","quarantined":false})
}

#[tokio::test]
async fn sources_read_commands() {
	let mut syncing = source();
	syncing["status"] = json!("syncing");
	syncing["progress"] = json!({"phase":"screening","done":2,"total":3});
	for sources in [json!([source(), syncing]), json!([])] {
		ok(
			&["wing", "sources", "list", "--type", "email"],
			vec![success("query:sources.list", lib(), sources)],
		)
		.await;
	}
	ok(
		&["wing", "sources", "show", TAG],
		vec![success("query:sources.get", lib(), source())],
	)
	.await;
	let req = ok(
		&["wing", "sources", "items", TAG, "--limit", "10"],
		vec![success("query:sources.list_items", lib(), json!([item()]))],
	)
	.await;
	assert_eq!(req[1]["limit"], 10);
	let mut quarantined = item();
	quarantined["quarantined"] = json!(true);
	for found in [item(), quarantined, Value::Null] {
		ok(
			&["wing", "sources", "item", TAG, "i1"],
			vec![success("query:sources.get_item", lib(), found)],
		)
		.await;
	}
	let hit = json!({"id":"i1","external_id":"e1","title":"Hello","subtitle":null,"preview":null,"snippet":"he said hello","date":null,"source_id":TAG,"source_name":"Inbox","adapter_id":"mail","data_type":"email","flagged":false});
	let mut stale = source();
	stale["stale"] = json!(true);
	let sources = json!([
		{"source":source(),"match_count":1,"pending_count":0,"failed":false},
		{"source":stale,"match_count":0,"pending_count":2,"failed":false},
		{"source":source(),"match_count":0,"pending_count":0,"failed":true},
	]);
	for hits in [json!([hit]), json!([])] {
		ok(
			&["wing", "sources", "search", "hello"],
			vec![success(
				"query:sources.search",
				lib(),
				json!({"hits":hits,"sources":sources}),
			)],
		)
		.await;
	}
	ok(
		&["wing", "sources", "config", TAG],
		vec![success(
			"query:sources.config",
			lib(),
			json!({"adapter_id":"mail","config":{"folder":"/mail"},"stored_secrets":["password"]}),
		)],
	)
	.await;
}

#[tokio::test]
async fn sources_write_commands() {
	let req = ok(
		&[
			"wing",
			"sources",
			"add",
			"mail",
			"--name",
			"Inbox",
			"--config",
			"{\"folder\":\"/mail\"}",
		],
		vec![success(
			"action:sources.create.input",
			lib(),
			json!({"id":TAG,"name":"Inbox","adapter_id":"mail","status":"ready"}),
		)],
	)
	.await;
	assert_eq!(req[1]["config"]["folder"], "/mail");
	ok(
		&["wing", "sources", "update", TAG, "--name", "Mail"],
		vec![success(
			"action:sources.update.input",
			lib(),
			json!({"id":TAG,"name":"Mail","adapter_id":"mail","status":"ready"}),
		)],
	)
	.await;
	ok(
		&["wing", "sources", "remove", TAG, "-y"],
		vec![success(
			"action:sources.delete.input",
			lib(),
			json!({"deleted":true}),
		)],
	)
	.await;
	ok(
		&["wing", "sources", "sync", TAG],
		vec![success("action:sources.sync.input", lib(), receipt())],
	)
	.await;
	let (result, _) = run(
		&["wing", "sources", "update", TAG],
		OutputFormat::Human,
		vec![listing()],
	)
	.await;
	assert!(result.is_err());
}

#[tokio::test]
async fn sources_adapter_commands() {
	for adapters in [
		json!([{"id":"mail","name":"Mail","description":"d","version":"1.0","author":"a","data_type":"email","icon_svg":null,"update_available":true}]),
		json!([]),
	] {
		ok(
			&["wing", "sources", "adapters"],
			vec![success("query:adapters.list", lib(), adapters)],
		)
		.await;
	}
	ok(
		&["wing", "sources", "adapter-config", "mail"],
		vec![success(
			"query:adapters.config",
			lib(),
			json!([{"key":"folder","name":"Folder","description":"Mail folder","field_type":"path","required":true,"secret":false,"default":null,"path_type":null,"suggestions":[],"translations":{}}]),
		)],
	)
	.await;
	ok(
		&["wing", "sources", "reload-adapter", "mail"],
		vec![success(
			"action:adapters.update.input",
			lib(),
			json!({"adapter_id":"mail","old_version":"1.0","new_version":"1.1","schema_changed":true}),
		)],
	)
	.await;
}

#[tokio::test]
async fn sync_activity_and_event_kinds() {
	let state =
		serde_json::to_value(wing_core::service::sync::state::DeviceSyncState::Uninitialized)
			.unwrap();
	ok(
		&["wing", "sync", "activity"],
		vec![success(
			"query:sync.activity",
			lib(),
			json!({"currentState":state,"peers":[{"deviceId":DEVICE,"deviceName":"iPhone","isOnline":false,"lastSeen":NOW,"entriesReceived":1,"bytesReceived":2,"bytesSent":3,"watermarkLagMs":null}],"errorCount":0}),
		)],
	)
	.await;
	ok(
		&["wing", "events", "kinds"],
		vec![success(
			"query:core.events.list",
			None,
			json!({"all_events":["JobProgress"],"noisy_events":["JobProgress"],"event_info":[{"variant":"JobProgress","is_noisy":true,"description":"Job progress"},{"variant":"LibraryCreated","is_noisy":false,"description":"Library created"}]}),
		)],
	)
	.await;
}

#[tokio::test]
async fn new_commands_print_json_when_asked() {
	let req = ok_json(
		&["wing", "trash", "list"],
		vec![success(
			"query:trash.list",
			None,
			json!({"items":[],"supported":true}),
		)],
	)
	.await;
	assert_eq!(req.len(), 2);
	ok_json(
		&["wing", "network", "sync", "libraries", DEVICE],
		vec![
			paired(),
			success("query:network.sync_setup.discover", None, discovered()),
		],
	)
	.await;
}

#[tokio::test]
async fn mirror_commands_keep_the_reviewed_plan_and_require_explicit_removal() {
	let status = json!({"library_id": LIBRARY, "mirrors": []});
	ok_json(
		&["wing", "sync", "mirror", "status"],
		vec![success("query:sync.mirrors", lib(), status.clone())],
	)
	.await;
	for (args, expected) in [
		(
			vec!["create", "source", "target"],
			json!({"Create":{
				"source": std::path::absolute("source").unwrap(),
				"target": std::path::absolute("target").unwrap()
			}}),
		),
		(
			vec!["schedule", TAG, "0"],
			json!({"Schedule":{"id":TAG,"minutes":0}}),
		),
		(
			vec!["schedule", TAG, "1440"],
			json!({"Schedule":{"id":TAG,"minutes":1440}}),
		),
		(
			vec!["edit", TAG, "false"],
			json!({"Edit":{"id":TAG,"use_index_rules":false}}),
		),
		(
			vec!["enable", TAG],
			json!({"Enable":{"id":TAG,"enabled":true}}),
		),
		(
			vec!["disable", TAG],
			json!({"Enable":{"id":TAG,"enabled":false}}),
		),
		(vec!["remove", TAG], json!({"Remove":{"id":TAG}})),
		(vec!["plan", TAG], json!({"Plan":{"id":TAG}})),
		(
			vec!["confirm", TAG, DEVICE],
			json!({"Confirm":{"id":TAG,"plan":DEVICE,"remove":false}}),
		),
		(
			vec!["confirm", TAG, DEVICE, "--remove-target-only"],
			json!({"Confirm":{"id":TAG,"plan":DEVICE,"remove":true}}),
		),
		(
			vec!["cancel", TAG, DEVICE],
			json!({"Cancel":{"id":TAG,"plan":DEVICE}}),
		),
		(
			vec!["recover", TAG],
			json!({"Recover":{"id":TAG,"receipt":null}}),
		),
		(
			vec!["recover", TAG, DEVICE],
			json!({"Recover":{"id":TAG,"receipt":DEVICE}}),
		),
	] {
		let mut argv = vec!["wing", "sync", "mirror"];
		argv.extend(args);
		let requests = ok_json(
			&argv,
			vec![success("action:sync.mirror.input", lib(), status.clone())],
		)
		.await;
		assert_eq!(
			requests[1],
			json!({"library_id":LIBRARY,"command":expected}),
			"{argv:?}"
		);
	}
}

#[tokio::test]
async fn background_search_waits_for_the_next_revision_and_stops_on_terminal_states() {
	let start = ok(
		&[
			"wing",
			"search",
			"files",
			"report",
			"--background",
			"--limit",
			"7",
		],
		vec![success(
			"action:search.start.input",
			lib(),
			json!({"query_id":TAG,"job_id":DEVICE}),
		)],
	)
	.await;
	assert_eq!(start[1]["search"]["pagination"]["limit"], 7);
	for phase in ["Complete", "Cancelled", "Failed"] {
		let message = (phase == "Failed").then_some("index unavailable");
		let (result, requests) = run(
			&["wing", "search", "results", TAG, "--wait"],
			OutputFormat::Human,
			vec![
				listing(),
				success(
					"query:search.results",
					lib(),
					json!({"phase":"Running","revision":4,"output":null,"error":null}),
				),
				success(
					"query:search.results",
					lib(),
					json!({"phase":phase,"revision":5,"output":null,"error":message}),
				),
			],
		)
		.await;
		assert_eq!(requests[1], json!({"query_id":TAG,"after":null}));
		assert_eq!(requests[2], json!({"query_id":TAG,"after":4}));
		if phase == "Failed" {
			assert_eq!(result.unwrap_err().to_string(), "Search failed");
		} else {
			result.unwrap();
		}
	}
	for cancelled in [true, false] {
		let requests = ok(
			&["wing", "search", "cancel", TAG],
			vec![success(
				"action:search.cancel.input",
				lib(),
				json!({"cancelled":cancelled}),
			)],
		)
		.await;
		assert_eq!(requests[1], json!({"query_id":TAG}));
	}
}
