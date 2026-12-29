//! Installing the daemon as a login service and handing the connection over to
//! it. `systemctl` is replaced by a recorder, so the user's service manager is
//! never reached.

use std::sync::Arc;

use serde_json::json;

use super::events::record;
use super::{answering_daemon, app_state, closed_address, daemon_state};
use crate::reconnect_to_service_daemon;

#[tokio::test]
async fn handing_over_to_the_service_drops_the_child_and_reconnects() {
	let address = answering_daemon(json!("Pong")).await;
	let app = tauri::test::mock_app();
	let connected = record(&app, "daemon-connected");
	let state = daemon_state(&address, None, None);
	{
		let mut state = state.write().await;
		state.started_by_us = true;
		state.daemon_process = Some(Arc::new(tokio::sync::Mutex::new(None)));
	}
	let app_state = crate::AppState {
		connection_pool: Arc::new(crate::DaemonConnectionPool::new(address.clone())),
		..app_state()
	};
	// A pool that still believes in its old connection would never reconnect.
	*app_state.connection_pool.initialized.lock().await = true;
	app_state
		.connection_pool
		.subscriptions
		.write()
		.await
		.insert(4, ());

	reconnect_to_service_daemon(app.handle(), &state, &app_state, &address, 30)
		.await
		.unwrap();

	let daemon = state.read().await;
	// Exiting the app must now leave the service's daemon running.
	assert!(!daemon.started_by_us && daemon.daemon_process.is_none());
	assert!(*app_state.connection_pool.initialized.lock().await);
	assert!(app_state
		.connection_pool
		.subscriptions
		.read()
		.await
		.is_empty());
	assert_eq!(connected.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn a_service_that_never_answers_is_reported() {
	let app = tauri::test::mock_app();
	let address = closed_address().await;
	let state = daemon_state(&address, None, None);
	let app_state = app_state();
	app_state
		.connection_pool
		.subscriptions
		.write()
		.await
		.insert(4, ());

	let error = reconnect_to_service_daemon(app.handle(), &state, &app_state, &address, 3)
		.await
		.unwrap_err();

	assert_eq!(error, "Daemon failed to start after installing service");
	// The old connection state is gone even though no daemon answered.
	assert!(app_state
		.connection_pool
		.subscriptions
		.read()
		.await
		.is_empty());
}

fn runtime(base: &str, instance: Option<&str>) -> crate::DaemonRuntimeConfig {
	crate::daemon_runtime_config_for(base.into(), instance.map(str::to_string)).unwrap()
}

#[test]
fn the_launch_agent_of_a_named_instance_names_it() {
	use crate::login_service::{launch_agent, launch_agents, misplaced_launch_agent};

	let folder = tempfile::tempdir().unwrap();
	let folder = folder.path();
	let daemon = std::path::Path::new("/Applications/A & B.app/wing-daemon");
	let default = runtime("/data", None);
	let named = runtime("/data", Some("dev"));

	let text = launch_agent(daemon, &default);
	assert!(
		text.contains("<string>com.wingdrive.daemon</string>"),
		"{text}"
	);
	assert!(
		text.contains("<string>/Applications/A &amp; B.app/wing-daemon</string>"),
		"{text}"
	);
	assert!(!text.contains("--instance"), "{text}");
	std::fs::write(folder.join("com.wingdrive.daemon.plist"), &text).unwrap();
	assert!(launch_agents(folder, &named).is_empty());

	let text = launch_agent(daemon, &named);
	assert!(
		text.contains("<string>com.wingdrive.daemon.dev</string>"),
		"{text}"
	);
	let arguments = "\t\t<string>--data-dir</string>\n\t\t<string>/data</string>\n\
		\t\t<string>--instance</string>\n\t\t<string>dev</string>\n\t</array>";
	assert!(text.contains(arguments), "{text}");
	let own = folder.join("com.wingdrive.daemon.dev.plist");
	std::fs::write(&own, &text).unwrap();
	assert_eq!(launch_agents(folder, &named), [own]);
	assert_eq!(launch_agents(folder, &default).len(), 1);

	// What a version up to 3.20 wrote for this instance.
	let misplaced = folder.join("com.wingdrive.daemon.plist");
	let data_dir = named.data_dir.display();
	std::fs::write(&misplaced, format!("<string>{data_dir}</string>")).unwrap();
	assert_eq!(misplaced_launch_agent(folder, &named), Some(misplaced));
	assert_eq!(misplaced_launch_agent(folder, &default), None);
}

#[cfg(target_os = "linux")]
mod systemd {
	use std::os::unix::process::ExitStatusExt;
	use std::path::Path;
	use std::process::{ExitStatus, Output};
	use std::sync::Mutex;

	use wing_tauri_core::systemd_exec_argument;

	use super::runtime;
	use crate::login_service::{systemd_unit, systemd_units};
	use crate::{install_systemd_service, uninstall_systemd_services};

	/// Records each `systemctl` call and fails the one whose first non-`--user`
	/// argument is `fail_on`.
	fn systemctl<'a>(
		calls: &'a Mutex<Vec<String>>,
		fail_on: Option<&'a str>,
	) -> impl Fn(&[&str]) -> std::io::Result<Output> + 'a {
		move |args| {
			calls.lock().unwrap().push(args.join(" "));
			let failed = fail_on == args.get(1).copied();
			Ok(Output {
				status: ExitStatus::from_raw(if failed { 1 << 8 } else { 0 }),
				stdout: Vec::new(),
				stderr: if failed {
					b"denied".to_vec()
				} else {
					Vec::new()
				},
			})
		}
	}

	#[test]
	fn unit_arguments_survive_spaces_and_systemd_specifiers() {
		assert_eq!(
			systemd_exec_argument(Path::new("/home/me/My Files")),
			"\"/home/me/My Files\""
		);
		assert_eq!(
			systemd_exec_argument(Path::new("/d/100% \"$HOME\" a\\b\nc")),
			"\"/d/100%% \\\"$$HOME\\\" a\\\\b\\nc\""
		);

		let unit = systemd_unit(
			Path::new("/opt/wing daemon"),
			&runtime("/data/My Files", None),
		);
		assert!(
			unit.contains("ExecStart=\"/opt/wing daemon\" --data-dir \"/data/My Files\"\n"),
			"{unit}"
		);
		assert!(unit.contains("Restart=on-failure"));
		assert!(unit.contains("WantedBy=default.target"));
	}

	#[test]
	fn installing_writes_the_unit_then_reloads_enables_and_starts_it() {
		let home = tempfile::tempdir().unwrap();
		let systemd_dir = home.path().join(".config/systemd/user");
		let runtime = runtime("/data", None);
		assert!(systemd_units(&systemd_dir, &runtime).is_empty());
		let calls = Mutex::new(Vec::new());

		install_systemd_service(
			&systemd_dir,
			Path::new("/opt/wing-daemon"),
			&runtime,
			systemctl(&calls, None),
		)
		.unwrap();

		let unit = std::fs::read_to_string(systemd_dir.join("wingdrive-daemon.service")).unwrap();
		assert!(unit.contains("ExecStart=\"/opt/wing-daemon\" --data-dir \"/data\""));
		assert_eq!(
			systemd_units(&systemd_dir, &runtime),
			["wingdrive-daemon.service"]
		);
		assert_eq!(
			*calls.lock().unwrap(),
			[
				"--user daemon-reload",
				"--user enable wingdrive-daemon.service",
				"--user start wingdrive-daemon.service",
			]
		);
	}

	#[test]
	fn installing_stops_at_the_first_failing_step() {
		let home = tempfile::tempdir().unwrap();
		let systemd_dir = home.path().join("user");
		let runtime = runtime("/data", None);
		for (step, message, made) in [
			("daemon-reload", "Failed to reload systemd: denied", 1),
			("enable", "Failed to enable service: denied", 2),
			("start", "Failed to start daemon service: denied", 3),
		] {
			let calls = Mutex::new(Vec::new());
			let error = install_systemd_service(
				&systemd_dir,
				Path::new("/d"),
				&runtime,
				systemctl(&calls, Some(step)),
			)
			.unwrap_err();
			assert_eq!(error, message);
			assert_eq!(calls.lock().unwrap().len(), made);
		}

		let error = install_systemd_service(&systemd_dir, Path::new("/d"), &runtime, |_| {
			Err(std::io::Error::from(std::io::ErrorKind::NotFound))
		})
		.unwrap_err();
		assert!(error.starts_with("Failed to reload systemd: "), "{error}");

		// A file where the unit folder should be stops before systemctl runs.
		let blocked = home.path().join("blocked");
		std::fs::write(&blocked, "").unwrap();
		let calls = Mutex::new(Vec::new());
		let error =
			install_systemd_service(&blocked, Path::new("/d"), &runtime, systemctl(&calls, None))
				.unwrap_err();
		assert!(
			error.starts_with("Failed to create systemd directory"),
			"{error}"
		);
		assert!(calls.lock().unwrap().is_empty());
	}

	#[test]
	fn uninstalling_removes_current_and_legacy_units() {
		let systemd_dir = tempfile::tempdir().unwrap();
		let runtime = runtime("/data", None);
		let legacy = crate::FORMER_SYSTEMD_UNIT;
		std::fs::write(systemd_dir.path().join(legacy), "").unwrap();
		assert_eq!(systemd_units(systemd_dir.path(), &runtime), [legacy]);
		let calls = Mutex::new(Vec::new());

		// A unit systemd refuses to stop is still deleted.
		uninstall_systemd_services(
			systemd_dir.path(),
			&runtime,
			systemctl(&calls, Some("stop")),
		)
		.unwrap();

		assert!(systemd_units(systemd_dir.path(), &runtime).is_empty());
		assert_eq!(
			*calls.lock().unwrap(),
			[
				format!("--user stop {legacy}"),
				format!("--user disable {legacy}"),
				"--user daemon-reload".to_string(),
			]
		);

		// Nothing installed: only the reload runs.
		let calls = Mutex::new(Vec::new());
		uninstall_systemd_services(systemd_dir.path(), &runtime, systemctl(&calls, None)).unwrap();
		assert_eq!(*calls.lock().unwrap(), ["--user daemon-reload"]);

		// A unit that cannot be removed is reported.
		std::fs::create_dir(systemd_dir.path().join("wingdrive-daemon.service")).unwrap();
		let error =
			uninstall_systemd_services(systemd_dir.path(), &runtime, systemctl(&calls, None))
				.unwrap_err();
		assert!(
			error.starts_with("Failed to remove service file"),
			"{error}"
		);
	}

	/// It used to run the folder of the instance as the default instance, under its name.
	#[test]
	fn a_named_instance_gets_a_unit_of_its_own() {
		let systemd_dir = tempfile::tempdir().unwrap();
		let systemd_dir = systemd_dir.path();
		let default = runtime("/data/My Files", None);
		let named = runtime("/data/My Files", Some("dev"));
		let install = |runtime| {
			let calls = Mutex::new(Vec::new());
			let daemon = Path::new("/opt/wing-daemon");
			install_systemd_service(systemd_dir, daemon, runtime, systemctl(&calls, None)).unwrap();
			calls.into_inner().unwrap()
		};
		let read = |name: &str| std::fs::read_to_string(systemd_dir.join(name)).unwrap();

		install(&default);
		let unit_of_the_default = read("wingdrive-daemon.service");
		assert_eq!(
			install(&named),
			[
				"--user daemon-reload",
				"--user enable wingdrive-daemon@dev.service",
				"--user start wingdrive-daemon@dev.service",
			]
		);
		// The form that `wing start` looks for.
		let unit = read("wingdrive-daemon@dev.service");
		let command =
			"ExecStart=\"/opt/wing-daemon\" --data-dir \"/data/My Files\" --instance dev\n";
		assert!(unit.contains(command), "{unit}");
		assert_eq!(read("wingdrive-daemon.service"), unit_of_the_default);
		assert_eq!(
			systemd_units(systemd_dir, &named),
			["wingdrive-daemon@dev.service"]
		);

		let calls = Mutex::new(Vec::new());
		uninstall_systemd_services(systemd_dir, &named, systemctl(&calls, None)).unwrap();
		assert!(systemd_units(systemd_dir, &named).is_empty());
		assert_eq!(read("wingdrive-daemon.service"), unit_of_the_default);

		// The unit that a version up to 3.20 left for this instance goes.
		std::fs::write(
			systemd_dir.join("wingdrive-daemon.service"),
			"[Service]\nExecStart=\"/d\" --data-dir \"/data/My Files/instances/dev\"\n",
		)
		.unwrap();
		assert_eq!(
			systemd_units(systemd_dir, &named),
			["wingdrive-daemon.service"]
		);
		assert!(systemd_units(systemd_dir, &runtime("/data/My Files", Some("other"))).is_empty());
		assert_eq!(
			install(&named)[..2],
			[
				"--user stop wingdrive-daemon.service",
				"--user disable wingdrive-daemon.service"
			]
		);
		assert_eq!(
			systemd_units(systemd_dir, &named),
			["wingdrive-daemon@dev.service"]
		);
	}

	#[tokio::test]
	async fn service_commands_use_only_the_daemon_units_in_the_session() {
		use std::os::unix::fs::PermissionsExt;
		use std::path::PathBuf;

		use crate::{check_daemon_installed, daemon_service_active, uninstall_daemon_service};

		const FIXTURE: &str = "WINGDRIVE_TEST_SYSTEMD_HOME";
		if let Some(home) = std::env::var_os(FIXTURE).map(PathBuf::from) {
			let systemd_dir = home.join(".config/systemd/user");
			std::fs::create_dir_all(&systemd_dir).unwrap();
			assert!(!check_daemon_installed().await.unwrap());
			let unit = systemd_dir.join("wingdrive-daemon.service");
			let other = systemd_dir.join("other.service");
			std::fs::write(&unit, "").unwrap();
			std::fs::write(&other, "untouched").unwrap();
			assert!(check_daemon_installed().await.unwrap());
			assert!(daemon_service_active(Some("named")));
			assert!(daemon_service_active(None));

			uninstall_daemon_service().await.unwrap();
			assert!(!check_daemon_installed().await.unwrap());
			assert!(!unit.exists());
			assert_eq!(std::fs::read_to_string(other).unwrap(), "untouched");
			assert_eq!(
				std::fs::read_to_string(home.join("calls")).unwrap(),
				"--user is-active --quiet wingdrive-daemon@named.service\n--user is-active --quiet wingdrive-daemon.service\n--user stop wingdrive-daemon.service\n--user disable wingdrive-daemon.service\n--user daemon-reload\n"
			);
			return;
		}

		let home = tempfile::tempdir().unwrap();
		let systemctl = home.path().join("systemctl");
		std::fs::write(
			&systemctl,
			"#!/bin/sh\nprintf '%s\\n' \"$*\" >> \"$HOME/calls\"\n",
		)
		.unwrap();
		std::fs::set_permissions(&systemctl, std::fs::Permissions::from_mode(0o700)).unwrap();
		crate::test_support::run_child_test("command_tests::service::systemd::service_commands_use_only_the_daemon_units_in_the_session", |command| {
		command
			.env(FIXTURE, home.path())
			.env("HOME", home.path())
			.env("PATH", home.path())
			.env("WINGDRIVE_DATA_DIR", home.path().join("data"))
			.env_remove("WINGDRIVE_INSTANCE")
			.env_remove("APPDIR");
	});
	}
}
