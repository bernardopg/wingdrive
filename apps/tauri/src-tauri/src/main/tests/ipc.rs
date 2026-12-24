//! The commands as the webview calls them: through IPC, with the camelCase
//! argument names the TypeScript client sends.

use std::io::{BufRead, BufReader, Write};
use std::sync::Arc;

use serde_json::{json, Value};
use tauri::test::{mock_builder, mock_context, noop_assets, MockRuntime, INVOKE_KEY};
use tauri::{Manager, WebviewUrl, WebviewWindow, WebviewWindowBuilder};

use super::{app_state, daemon_state};
use crate::launch;

fn invoke(window: &WebviewWindow<MockRuntime>, cmd: &str, body: Value) -> Result<Value, Value> {
	tauri::test::get_ipc_response(
		window,
		tauri::webview::InvokeRequest {
			cmd: cmd.into(),
			callback: tauri::ipc::CallbackFn(0),
			error: tauri::ipc::CallbackFn(1),
			url: if cfg!(windows) {
				"http://tauri.localhost"
			} else {
				"tauri://localhost"
			}
			.parse()
			.unwrap(),
			body: tauri::ipc::InvokeBody::Json(body),
			headers: Default::default(),
			invoke_key: INVOKE_KEY.to_string(),
		},
	)
	.map(|body| body.deserialize::<Value>().unwrap())
}

/// Accepts one connection on a plain thread and answers its line with `reply`.
fn daemon_thread(reply: &'static str) -> (String, std::thread::JoinHandle<String>) {
	let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
	let address = listener.local_addr().unwrap().to_string();
	let handle = std::thread::spawn(move || {
		let (stream, _) = listener.accept().unwrap();
		let mut line = String::new();
		BufReader::new(&stream).read_line(&mut line).unwrap();
		(&stream).write_all(reply.as_bytes()).unwrap();
		line
	});
	(address, handle)
}

#[test]
fn commands_answer_the_webview_with_its_argument_names() {
	let data = tempfile::tempdir().unwrap();
	let (address, daemon) = daemon_thread("{\"JsonOk\":{\"pong\":true}}\n");
	let app = mock_builder()
		.invoke_handler(tauri::generate_handler![
			crate::app_ready,
			crate::get_daemon_socket,
			crate::get_server_url,
			crate::get_file_stream_url,
			crate::set_library_id,
			crate::get_current_library_id,
			crate::set_current_library_id,
			crate::get_selected_file_ids,
			crate::set_selected_file_ids,
			crate::daemon_request,
			crate::subscribe_to_events,
			crate::unsubscribe_from_events,
			crate::cleanup_all_connections,
			crate::get_active_subscriptions,
			crate::update_menu_items,
			crate::get_daemon_status,
			crate::start_daemon_process,
			crate::stop_daemon_process,
			crate::open_macos_settings,
		])
		.build(mock_context(noop_assets()))
		.unwrap();
	let state = daemon_state(&address, Some("http://127.0.0.1:4"), Some("t"));
	tauri::async_runtime::block_on(async { state.write().await.data_dir = data.path().into() });
	app.manage(state);
	app.manage(app_state());
	app.manage(launch::StartHidden(false.into()));
	app.manage(crate::background::DesktopSettingsState::load(data.path()));
	let window = WebviewWindowBuilder::new(&app, "main", WebviewUrl::default())
		.build()
		.unwrap();

	assert_eq!(invoke(&window, "app_ready", json!({})), Ok(Value::Null));
	assert_eq!(
		invoke(&window, "get_daemon_socket", json!({})),
		Ok(json!(address))
	);
	assert_eq!(
		invoke(&window, "get_server_url", json!({})),
		Ok(json!("http://127.0.0.1:4"))
	);
	assert_eq!(
		invoke(&window, "get_file_stream_url", json!({ "path": "/a b" })),
		Ok(json!("http://127.0.0.1:4/file?path=/a%20b&token=t"))
	);

	assert_eq!(
		invoke(&window, "daemon_request", json!({ "request": "Ping" })),
		Ok(json!({ "JsonOk": { "pong": true } }))
	);
	assert_eq!(daemon.join().unwrap(), "\"Ping\"\n");

	assert_eq!(
		invoke(
			&window,
			"set_selected_file_ids",
			json!({ "fileIds": ["a", "b"] })
		),
		Ok(Value::Null)
	);
	assert_eq!(
		invoke(&window, "get_selected_file_ids", json!({})),
		Ok(json!(["a", "b"]))
	);

	assert_eq!(
		invoke(&window, "get_current_library_id", json!({})),
		Err(json!("No library selected"))
	);
	assert_eq!(
		invoke(
			&window,
			"set_current_library_id",
			json!({ "libraryId": "lib" })
		),
		Ok(Value::Null)
	);
	assert_eq!(
		invoke(&window, "get_current_library_id", json!({})),
		Ok(json!("lib"))
	);
	assert_eq!(
		std::fs::read_to_string(data.path().join("current_library_id.txt")).unwrap(),
		"lib"
	);
	assert_eq!(
		invoke(&window, "set_library_id", json!({ "libraryId": "lib" })),
		Ok(Value::Null)
	);

	assert_eq!(
		invoke(
			&window,
			"subscribe_to_events",
			json!({ "eventTypes": null, "filter": null, "channel": "no spaces" })
		),
		Err(json!("Invalid event channel: no spaces"))
	);
	assert_eq!(
		invoke(
			&window,
			"unsubscribe_from_events",
			json!({ "subscriptionId": 7 })
		),
		Err(json!("Subscription 7 not found"))
	);
	assert_eq!(
		invoke(&window, "cleanup_all_connections", json!({})),
		Ok(Value::Null)
	);
	assert_eq!(
		invoke(&window, "get_active_subscriptions", json!({})),
		Ok(json!(0))
	);
	assert_eq!(
		invoke(
			&window,
			"update_menu_items",
			json!({ "items": [{ "id": "rename", "enabled": true }] })
		),
		Err(json!("Menu state not initialized"))
	);

	// The one-shot daemon is gone, so the status reports it stopped.
	let status = invoke(&window, "get_daemon_status", json!({})).unwrap();
	assert_eq!(status["is_running"], false);
	assert_eq!(status["server_token"], "t");
	assert_eq!(
		invoke(&window, "stop_daemon_process", json!({})),
		Err(json!("Cannot stop daemon we didn't start"))
	);
	let error = invoke(&window, "start_daemon_process", json!({})).unwrap_err();
	assert!(
		error
			.as_str()
			.unwrap()
			.starts_with("Daemon binary not found"),
		"{error}"
	);
	#[cfg(not(target_os = "macos"))]
	assert_eq!(
		invoke(&window, "open_macos_settings", json!({})),
		Err(json!("Not supported on this platform"))
	);

	let state = app.state::<Arc<tokio::sync::RwLock<crate::DaemonState>>>();
	assert!(!tauri::async_runtime::block_on(state.read()).started_by_us);
}

/// The command names `with_commands` registers, as the webview calls them.
/// `read_file_clipboard` is left out: it waits for the GTK main loop, which the
/// mock runtime never runs; the Xvfb clipboard test calls it.
const REGISTERED: &[&str] = &[
	"app_ready",
	"nearby_networks",
	"nearby_start",
	"nearby_answer",
	"take_open_requests",
	"take_initial_open_request",
	"get_desktop_settings",
	"updater_info",
	"check_for_update",
	"install_update",
	"set_desktop_settings",
	"set_tray_labels",
	"set_tray_updates",
	"get_daemon_socket",
	"get_server_url",
	"get_file_stream_url",
	"set_library_id",
	"get_current_library_id",
	"set_current_library_id",
	"get_selected_file_ids",
	"set_selected_file_ids",
	"daemon_request",
	"subscribe_to_events",
	"unsubscribe_from_events",
	"cleanup_all_connections",
	"get_active_subscriptions",
	"update_menu_items",
	"get_daemon_status",
	"open_daemon_logs_folder",
	"start_daemon_process",
	"stop_daemon_process",
	"check_daemon_installed",
	"install_daemon_service",
	"uninstall_daemon_service",
	"open_macos_settings",
	"show_window",
	"close_window",
	"toggle_voice_overlay",
	"list_windows",
	"apply_macos_styling",
	"resize_overlay_window",
	"position_context_menu",
	"begin_drag",
	"end_drag",
	"get_drag_session",
	"force_clear_drag_state",
	"reveal_file",
	"share_files",
	"get_sidecar_path",
	"resolve_symlink",
	"write_file_clipboard",
	"start_file_drag",
	"drop_target_writable",
	"close_explorers",
	"close_focused_explorer",
	"sync_appearance",
	"appearance_sync",
	"save_text_file",
	"get_apps_for_paths",
	"open_path_default",
	"open_path_with_app",
	"open_paths_with_app",
	"set_default_app_for_path",
	"get_context_actions",
	"run_context_action",
	"run_as_admin",
	"open_terminal",
	"terminal_open",
	"terminal_write",
	"terminal_resize",
	"terminal_follow",
	"terminal_close",
	#[cfg(target_os = "linux")]
	"file_chooser_request",
	#[cfg(target_os = "linux")]
	"file_chooser_respond",
	#[cfg(target_os = "linux")]
	"file_chooser_cancel",
	#[cfg(target_os = "linux")]
	"file_chooser_portal_status",
	#[cfg(target_os = "linux")]
	"file_chooser_portal_set",
	#[cfg(target_os = "linux")]
	"list_network_mounts",
	#[cfg(target_os = "linux")]
	"list_mountable_volumes",
	#[cfg(target_os = "linux")]
	"mount_network_location",
	#[cfg(target_os = "linux")]
	"unmount_network_location",
	#[cfg(target_os = "linux")]
	"discover_network_servers",
	"register_keybind",
	"unregister_keybind",
	"get_registered_keybinds",
	"show_desktop_notification",
];

/// Calls every command through the app's real registration with no arguments
/// and almost no managed state. Each must answer, with a result or an argument
/// or state error, instead of "not found". The child runs with a temporary
/// HOME, an empty PATH except a recording `systemctl`, and no session bus, so
/// commands that run fully touch nothing of the user's.
#[cfg(target_os = "linux")]
#[test]
fn every_registered_command_answers_the_webview() {
	use std::os::unix::fs::PermissionsExt;

	const FIXTURE: &str = "WINGDRIVE_TEST_REGISTERED_COMMANDS";
	let Some(home) = std::env::var_os(FIXTURE).map(std::path::PathBuf::from) else {
		let home = tempfile::tempdir().unwrap();
		let bin = home.path().join("bin");
		std::fs::create_dir_all(&bin).unwrap();
		std::fs::write(
			bin.join("systemctl"),
			"#!/bin/sh\nprintf '%s\\n' \"$*\" >> \"$HOME/systemctl-calls\"\n",
		)
		.unwrap();
		std::fs::set_permissions(
			bin.join("systemctl"),
			std::fs::Permissions::from_mode(0o700),
		)
		.unwrap();
		crate::test_support::run_child_test(
			"command_tests::ipc::every_registered_command_answers_the_webview",
			|command| {
				command
					.env(FIXTURE, home.path())
					.env("HOME", home.path())
					.env("PATH", &bin)
					.env("XDG_RUNTIME_DIR", home.path().join("run"))
					.env("XDG_CONFIG_HOME", home.path().join("config"))
					.env("XDG_DATA_HOME", home.path().join("data"))
					.env(
						"DBUS_SESSION_BUS_ADDRESS",
						format!("unix:path={}", home.path().join("no-bus").display()),
					)
					.env("NO_PROXY", "127.0.0.1")
					.env_remove("APPIMAGE")
					.env_remove("APPDIR")
					.env_remove("WINGDRIVE_INSTANCE");
			},
		);
		return;
	};

	let mut context = mock_context(noop_assets());
	// A closed local port: the update check fails at once and never leaves the machine.
	context.config_mut().plugins.0.insert(
		"updater".into(),
		json!({
			"endpoints": ["http://127.0.0.1:9/latest.json"],
			"dangerousInsecureTransportProtocol": true,
			"pubkey": "fixture"
		}),
	);
	let app = crate::with_commands(mock_builder())
		.plugin(tauri_plugin_updater::Builder::new().build())
		.build(context)
		.unwrap();
	app.manage(crate::drag::DragCoordinator::new());
	let window = WebviewWindowBuilder::new(&app, "main", WebviewUrl::default())
		.build()
		.unwrap();

	let mut answers = std::collections::HashMap::new();
	for command in REGISTERED {
		let answer = invoke(&window, command, json!({}));
		if let Err(Value::String(message)) = &answer {
			assert!(
				!message.ends_with("not found"),
				"{command} is not registered: {message}"
			);
		}
		answers.insert(*command, answer);
	}
	assert_eq!(
		invoke(&window, "no_such_command", json!({})),
		Err(json!("Command no_such_command not found"))
	);

	// Missing arguments and state are refused before the command runs.
	let error = |command: &str| answers[command].clone().unwrap_err().to_string();
	assert!(
		error("get_file_stream_url").contains("missing required key path"),
		"{}",
		error("get_file_stream_url")
	);
	assert!(
		error("get_daemon_socket").contains("state not managed"),
		"{}",
		error("get_daemon_socket")
	);
	assert!(
		error("unmount_network_location").contains("missing required key path"),
		"{}",
		error("unmount_network_location")
	);

	// Commands without arguments ran against the child's own folders.
	assert_eq!(answers["check_daemon_installed"], Ok(json!(false)));
	assert_eq!(answers["uninstall_daemon_service"], Ok(Value::Null));
	assert_eq!(
		std::fs::read_to_string(home.join("systemctl-calls")).unwrap(),
		"--user daemon-reload\n"
	);
	assert_eq!(
		answers["install_update"],
		Err(json!("Updates come from your package manager"))
	);
	assert!(answers["check_for_update"].is_err());
	assert_eq!(
		answers["updater_info"].as_ref().unwrap()["channel"],
		"package_manager"
	);
	assert_eq!(
		answers["open_macos_settings"],
		Err(json!("Not supported on this platform"))
	);
	assert_eq!(answers["get_drag_session"], Ok(Value::Null));
	assert_eq!(answers["list_network_mounts"], Ok(json!([])));
	assert!(answers["list_mountable_volumes"].is_err());
	let windows = invoke(&window, "list_windows", json!({})).unwrap();
	assert!(
		windows.as_array().unwrap().contains(&json!("main")),
		"{windows}"
	);
}
