//! # The login service of an instance
//!
//! What the systemd user unit and the LaunchAgent say, and which files on the disk belong to an
//! instance. The texts and the search are here, apart from the commands in `main.rs`, so that the
//! Linux test run checks the ones for macOS too.
//!
//! The service gets the same `--data-dir` and `--instance` as a daemon that the app starts itself.
//! Versions up to 3.20 passed the folder of the instance alone, under the name of the default
//! instance. Such a service took the port and the name of the default one, so it is replaced.

use std::path::Path;
#[cfg(any(target_os = "macos", test))]
use std::path::PathBuf;

#[cfg(any(target_os = "macos", test))]
use crate::scheduled_task::xml_escape;
use crate::DaemonRuntimeConfig;

/// The unit that runs the daemon of `runtime` at login.
///
/// `wing` recognizes the `ExecStart` line and starts the daemon through the unit.
#[cfg(target_os = "linux")]
pub fn systemd_unit(daemon_path: &Path, runtime: &DaemonRuntimeConfig) -> String {
	use wing_tauri_core::systemd_exec_argument;

	let instance = runtime.instance.as_deref();
	let description = instance.map_or_else(String::new, |name| format!(" ({name})"));
	let argument = instance.map_or_else(String::new, |name| format!(" --instance {name}"));
	format!(
		r#"[Unit]
Description=WingDrive Daemon{description}
After=network.target

[Service]
Type=simple
ExecStart={} --data-dir {}{argument}
Restart=on-failure
RestartSec=5s

[Install]
WantedBy=default.target
"#,
		systemd_exec_argument(daemon_path),
		systemd_exec_argument(&runtime.base_data_dir)
	)
}

/// Units in `systemd_dir` that run the daemon of this instance.
#[cfg(target_os = "linux")]
pub fn systemd_units(systemd_dir: &Path, runtime: &DaemonRuntimeConfig) -> Vec<String> {
	let instance = runtime.instance.as_deref();
	let mut names = vec![wing_daemon_address::systemd_unit_name(instance)];
	if instance.is_none() {
		names.push(crate::FORMER_SYSTEMD_UNIT.to_string());
	}
	names.retain(|name| systemd_dir.join(name).exists());
	names.extend(misplaced_systemd_unit(systemd_dir, runtime));
	names
}

/// The unit of the default instance when it runs the folder of this named one.
#[cfg(target_os = "linux")]
pub fn misplaced_systemd_unit(systemd_dir: &Path, runtime: &DaemonRuntimeConfig) -> Option<String> {
	runtime.instance.as_ref()?;
	let name = wing_daemon_address::systemd_unit_name(None);
	let unit = std::fs::read_to_string(systemd_dir.join(&name)).ok()?;
	let folder = wing_tauri_core::systemd_exec_argument(&runtime.data_dir);
	let ending = format!(" --data-dir {folder}");
	unit.lines()
		.any(|line| line.starts_with("ExecStart=") && line.ends_with(&ending))
		.then_some(name)
}

/// The LaunchAgent that runs the daemon of `runtime` at login.
#[cfg(any(target_os = "macos", test))]
pub fn launch_agent(daemon_path: &Path, runtime: &DaemonRuntimeConfig) -> String {
	let text = |path: &Path| xml_escape(&path.to_string_lossy());
	let instance = runtime.instance.as_deref();
	let mut arguments = vec![
		text(daemon_path),
		"--data-dir".to_string(),
		text(&runtime.base_data_dir),
	];
	if let Some(name) = instance {
		arguments.extend(["--instance".to_string(), xml_escape(name)]);
	}
	let arguments: String = arguments
		.iter()
		.map(|argument| format!("\t\t<string>{argument}</string>\n"))
		.collect();
	let logs = runtime.data_dir.join("logs");
	format!(
		r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
	<key>Label</key>
	<string>{}</string>
	<key>ProgramArguments</key>
	<array>
{arguments}	</array>
	<key>RunAtLoad</key>
	<true/>
	<key>KeepAlive</key>
	<dict>
		<key>SuccessfulExit</key>
		<false/>
	</dict>
	<key>SoftResourceLimits</key>
	<dict>
		<key>NumberOfFiles</key>
		<integer>65536</integer>
	</dict>
	<key>StandardOutPath</key>
	<string>{}</string>
	<key>StandardErrorPath</key>
	<string>{}</string>
</dict>
</plist>"#,
		xml_escape(&wing_daemon_address::launch_agent_label(instance)),
		text(&logs.join("daemon.out.log")),
		text(&logs.join("daemon.err.log"))
	)
}

/// LaunchAgents in `folder` that run the daemon of this instance.
#[cfg(any(target_os = "macos", test))]
pub fn launch_agents(folder: &Path, runtime: &DaemonRuntimeConfig) -> Vec<PathBuf> {
	let instance = runtime.instance.as_deref();
	let mut labels = vec![wing_daemon_address::launch_agent_label(instance)];
	if instance.is_none() {
		labels.push(crate::FORMER_LAUNCH_AGENT.to_string());
	}
	let mut files: Vec<_> = labels
		.iter()
		.map(|label| folder.join(format!("{label}.plist")))
		.filter(|file| file.exists())
		.collect();
	files.extend(misplaced_launch_agent(folder, runtime));
	files
}

/// The LaunchAgent of the default instance when it runs the folder of this named one.
#[cfg(any(target_os = "macos", test))]
pub fn misplaced_launch_agent(folder: &Path, runtime: &DaemonRuntimeConfig) -> Option<PathBuf> {
	runtime.instance.as_ref()?;
	let label = wing_daemon_address::launch_agent_label(None);
	let file = folder.join(format!("{label}.plist"));
	let text = std::fs::read_to_string(&file).ok()?;
	// Versions up to 3.20 did not escape the path.
	let data_dir = format!("<string>{}</string>", runtime.data_dir.display());
	text.contains(&data_dir).then_some(file)
}
