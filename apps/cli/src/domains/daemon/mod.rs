use anyhow::Result;
use clap::Subcommand;
use std::path::PathBuf;

fn qualified_service_name(base: &str, instance: Option<&str>) -> String {
	instance.map_or_else(|| base.to_string(), |instance| format!("{base}.{instance}"))
}

fn systemd_service_name(base: &str, instance: Option<&str>) -> String {
	instance.map_or_else(
		|| format!("{base}.service"),
		|instance| format!("{base}@{instance}.service"),
	)
}

/// The systemd user unit installed for the daemon of `data_dir`, if any.
///
/// `wing start` and `wing restart` go through this unit so systemd keeps
/// supervising the daemon. A daemon spawned next to the unit left it inactive,
/// and nothing restarted the daemon when it crashed.
#[cfg(target_os = "linux")]
pub fn installed_service(data_dir: &std::path::Path, instance: Option<&str>) -> Option<String> {
	let service_name = systemd_service_name("wingdrive-daemon", instance);
	let unit = dirs::home_dir()?
		.join(".config/systemd/user")
		.join(&service_name);
	let content = std::fs::read_to_string(unit).ok()?;
	unit_matches_daemon(&content, data_dir, instance).then_some(service_name)
}

#[cfg(target_os = "linux")]
fn unit_matches_daemon(content: &str, data_dir: &std::path::Path, instance: Option<&str>) -> bool {
	let quoted = format!(
		" --data-dir {}",
		wing_core::branding::systemd_exec_argument(data_dir)
	);
	let path = data_dir.to_string_lossy();
	let legacy = (!path
		.chars()
		.any(|character| character.is_whitespace() || matches!(character, '"' | '\\' | '%' | '$')))
	.then(|| format!(" --data-dir {path}"));
	let instance_arg = instance.map_or_else(String::new, |name| format!(" --instance {name}"));

	content
		.lines()
		.filter_map(|line| line.trim().strip_prefix("ExecStart="))
		.filter_map(|command| command.strip_suffix(&instance_arg))
		.any(|command| {
			command.ends_with(&quoted)
				|| legacy
					.as_ref()
					.is_some_and(|legacy| command.ends_with(legacy))
		})
}

#[cfg(not(target_os = "linux"))]
pub fn installed_service(_data_dir: &std::path::Path, _instance: Option<&str>) -> Option<String> {
	None
}

/// True while systemd runs the unit, including a daemon that has not opened its socket yet.
pub fn service_active(service_name: &str) -> bool {
	std::process::Command::new("systemctl")
		.args(["--user", "is-active", "--quiet", service_name])
		.status()
		.is_ok_and(|status| status.success())
}

/// Starts the daemon through its systemd user unit.
///
/// Waits up to 30 s for a daemon that is still shutting down: starting a unit
/// that is active does nothing, and the exiting daemon would leave it stopped.
pub async fn start_service(service_name: &str) -> Result<()> {
	for _ in 0..60 {
		if !service_active(service_name) {
			break;
		}
		tokio::time::sleep(std::time::Duration::from_millis(500)).await;
	}
	let status = std::process::Command::new("systemctl")
		.args(["--user", "start", service_name])
		.status()?;
	anyhow::ensure!(
		status.success(),
		"systemctl --user start {service_name} failed: {status}"
	);
	Ok(())
}

#[derive(Subcommand, Debug)]
pub enum DaemonCmd {
	/// Install daemon to start automatically on login
	Install,
	/// Uninstall daemon auto-start
	Uninstall,
	/// Check daemon auto-start status
	Status,
}

pub async fn run(data_dir: PathBuf, instance: Option<String>, cmd: DaemonCmd) -> Result<()> {
	match cmd {
		DaemonCmd::Install => install_launchd_service(data_dir, instance).await,
		DaemonCmd::Uninstall => uninstall_launchd_service(instance).await,
		DaemonCmd::Status => check_launchd_status(instance).await,
	}
}

#[cfg(target_os = "macos")]
async fn install_launchd_service(data_dir: PathBuf, instance: Option<String>) -> Result<()> {
	use std::fs;
	use std::io::Write;

	let home =
		dirs::home_dir().ok_or_else(|| anyhow::anyhow!("Could not determine home directory"))?;
	let launch_agents_dir = home.join("Library/LaunchAgents");

	// Create LaunchAgents directory if it doesn't exist
	fs::create_dir_all(&launch_agents_dir)?;

	// Determine plist filename based on instance
	let label = qualified_service_name("com.wingdrive.daemon", instance.as_deref());
	let plist_name = format!("{label}.plist");
	let plist_path = launch_agents_dir.join(&plist_name);

	// Get the current daemon binary path
	let current_exe = std::env::current_exe()?;
	let daemon_path = current_exe
		.parent()
		.ok_or_else(|| anyhow::anyhow!("Could not determine binary directory"))?
		.join("wing-daemon");

	if !daemon_path.exists() {
		return Err(anyhow::anyhow!(
			"Daemon binary not found at {}. Ensure both 'wing' and 'wing-daemon' are in the same directory.",
			daemon_path.display()
		));
	}

	// Determine log paths
	let log_dir = data_dir.join("logs");
	fs::create_dir_all(&log_dir)?;
	let stdout_log = log_dir.join("daemon.out.log");
	let stderr_log = log_dir.join("daemon.err.log");

	// Build program arguments
	let mut program_args = vec![
		daemon_path.to_string_lossy().to_string(),
		"--data-dir".to_string(),
		data_dir.to_string_lossy().to_string(),
	];

	if let Some(ref inst) = instance {
		program_args.push("--instance".to_string());
		program_args.push(inst.clone());
	}

	// Build the plist XML
	let plist_content = format!(
		r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
	<key>Label</key>
	<string>{label}</string>
	<key>ProgramArguments</key>
	<array>
{program_args}
	</array>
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
	<string>{stdout_log}</string>
	<key>StandardErrorPath</key>
	<string>{stderr_log}</string>
	<key>WorkingDirectory</key>
	<string>{working_dir}</string>
</dict>
</plist>
"#,
		label = label,
		program_args = program_args
			.iter()
			.map(|arg| format!("\t\t<string>{}</string>", arg))
			.collect::<Vec<_>>()
			.join("\n"),
		stdout_log = stdout_log.display(),
		stderr_log = stderr_log.display(),
		working_dir = home.display(),
	);

	// Write the plist file
	let mut file = fs::File::create(&plist_path)?;
	file.write_all(plist_content.as_bytes())?;

	println!("Created LaunchAgent: {}", plist_path.display());

	// Load the service
	let output = std::process::Command::new("launchctl")
		.arg("load")
		.arg(&plist_path)
		.output()?;

	if !output.status.success() {
		let stderr = String::from_utf8_lossy(&output.stderr);
		return Err(anyhow::anyhow!("Failed to load LaunchAgent: {}", stderr));
	}

	println!("Daemon installed successfully!");
	println!("The daemon will start automatically on login.");
	println!();
	println!("Logs:");
	println!("  stdout: {}", stdout_log.display());
	println!("  stderr: {}", stderr_log.display());

	Ok(())
}

#[cfg(target_os = "macos")]
async fn uninstall_launchd_service(instance: Option<String>) -> Result<()> {
	use std::fs;

	let home =
		dirs::home_dir().ok_or_else(|| anyhow::anyhow!("Could not determine home directory"))?;
	let launch_agents_dir = home.join("Library/LaunchAgents");

	let mut removed = false;
	for label in [
		qualified_service_name("com.wingdrive.daemon", instance.as_deref()),
		qualified_service_name("com.wingdrive.daemon", instance.as_deref()),
	] {
		let plist_path = launch_agents_dir.join(format!("{label}.plist"));
		if !plist_path.exists() {
			continue;
		}

		let output = std::process::Command::new("launchctl")
			.arg("unload")
			.arg(&plist_path)
			.output()?;

		if !output.status.success() {
			let stderr = String::from_utf8_lossy(&output.stderr);
			println!(
				"Warning: Failed to unload service (it may not be running): {}",
				stderr
			);
		}

		fs::remove_file(&plist_path)?;
		removed = true;
	}

	if !removed {
		println!("Daemon auto-start is not installed.");
		return Ok(());
	}

	println!("Daemon auto-start uninstalled successfully!");

	Ok(())
}

#[cfg(target_os = "macos")]
async fn check_launchd_status(instance: Option<String>) -> Result<()> {
	let home =
		dirs::home_dir().ok_or_else(|| anyhow::anyhow!("Could not determine home directory"))?;
	let launch_agents_dir = home.join("Library/LaunchAgents");

	let service = [
		qualified_service_name("com.wingdrive.daemon", instance.as_deref()),
		qualified_service_name("com.wingdrive.daemon", instance.as_deref()),
	]
	.into_iter()
	.find_map(|label| {
		let path = launch_agents_dir.join(format!("{label}.plist"));
		path.exists().then_some((label, path))
	});

	let Some((label, plist_path)) = service else {
		println!("Daemon auto-start: Not installed");
		println!();
		println!("To install: wing daemon install");
		return Ok(());
	};

	println!("Daemon auto-start: Installed");
	println!("LaunchAgent: {}", plist_path.display());

	// Check if the service is loaded
	let output = std::process::Command::new("launchctl")
		.arg("list")
		.arg(&label)
		.output()?;

	if output.status.success() {
		let stdout = String::from_utf8_lossy(&output.stdout);
		println!("Service status: Loaded");

		// Parse PID from output if available
		if let Some(line) = stdout.lines().find(|l| l.contains("PID")) {
			println!("  {}", line.trim());
		}
	} else {
		println!("Service status: Not loaded");
		println!();
		println!("The service will start on next login, or run:");
		println!("  launchctl load {}", plist_path.display());
	}

	Ok(())
}

#[cfg(target_os = "linux")]
async fn install_launchd_service(data_dir: PathBuf, instance: Option<String>) -> Result<()> {
	use std::fs;
	use std::io::Write;

	let home =
		dirs::home_dir().ok_or_else(|| anyhow::anyhow!("Could not determine home directory"))?;
	let systemd_user_dir = home.join(".config/systemd/user");

	// Create systemd user directory if it doesn't exist
	fs::create_dir_all(&systemd_user_dir)?;

	// Determine service filename based on instance
	let service_name = systemd_service_name("wingdrive-daemon", instance.as_deref());
	let service_path = systemd_user_dir.join(&service_name);

	// Get the current daemon binary path
	let current_exe = std::env::current_exe()?;
	let daemon_path = current_exe
		.parent()
		.ok_or_else(|| anyhow::anyhow!("Could not determine binary directory"))?
		.join("wing-daemon");

	if !daemon_path.exists() {
		return Err(anyhow::anyhow!(
			"Daemon binary not found at {}. Ensure both 'wing' and 'wing-daemon' are in the same directory.",
			daemon_path.display()
		));
	}

	// Build ExecStart command
	let mut exec_start = format!(
		"{} --data-dir {}",
		wing_core::branding::systemd_exec_argument(&daemon_path),
		wing_core::branding::systemd_exec_argument(&data_dir)
	);
	if let Some(ref inst) = instance {
		exec_start.push_str(&format!(" --instance {}", inst));
	}

	// Build the systemd service unit file
	let service_content = format!(
		r#"[Unit]
Description=WingDrive Daemon{}
After=network.target

[Service]
Type=simple
ExecStart={}
Restart=on-failure
RestartSec=5s
StandardOutput=journal
StandardError=journal

[Install]
WantedBy=default.target
"#,
		if let Some(ref inst) = instance {
			format!(" ({})", inst)
		} else {
			String::new()
		},
		exec_start
	);

	// Write the service file
	let mut file = fs::File::create(&service_path)?;
	file.write_all(service_content.as_bytes())?;

	println!("Created systemd service: {}", service_path.display());

	// Reload systemd daemon
	let _ = std::process::Command::new("systemctl")
		.arg("--user")
		.arg("daemon-reload")
		.output();

	// Enable the service
	let output = std::process::Command::new("systemctl")
		.arg("--user")
		.arg("enable")
		.arg(&service_name)
		.output()?;

	if !output.status.success() {
		let stderr = String::from_utf8_lossy(&output.stderr);
		return Err(anyhow::anyhow!(
			"Failed to enable systemd service: {}",
			stderr
		));
	}

	// Start the service
	let output = std::process::Command::new("systemctl")
		.arg("--user")
		.arg("start")
		.arg(&service_name)
		.output()?;

	if !output.status.success() {
		let stderr = String::from_utf8_lossy(&output.stderr);
		return Err(anyhow::anyhow!(
			"Failed to start systemd service: {}",
			stderr
		));
	}

	println!("Daemon installed and started successfully!");
	println!("The daemon will start automatically on login.");
	println!();
	println!("Useful commands:");
	println!("  systemctl --user status {}", service_name);
	println!("  journalctl --user -u {} -f", service_name);

	Ok(())
}

#[cfg(target_os = "linux")]
async fn uninstall_launchd_service(instance: Option<String>) -> Result<()> {
	use std::fs;

	let home =
		dirs::home_dir().ok_or_else(|| anyhow::anyhow!("Could not determine home directory"))?;
	let systemd_user_dir = home.join(".config/systemd/user");

	let service_names = [
		systemd_service_name("wingdrive-daemon", instance.as_deref()),
		systemd_service_name("wingdrive-daemon", instance.as_deref()),
	];
	let mut removed = false;
	for service_name in service_names {
		let service_path = systemd_user_dir.join(&service_name);
		if !service_path.exists() {
			continue;
		}

		let _ = std::process::Command::new("systemctl")
			.arg("--user")
			.arg("stop")
			.arg(&service_name)
			.output();
		let _ = std::process::Command::new("systemctl")
			.arg("--user")
			.arg("disable")
			.arg(&service_name)
			.output();
		fs::remove_file(&service_path)?;
		removed = true;
	}

	if !removed {
		println!("Daemon auto-start is not installed.");
		return Ok(());
	}

	// Reload systemd daemon
	let _ = std::process::Command::new("systemctl")
		.arg("--user")
		.arg("daemon-reload")
		.output();

	println!("Daemon auto-start uninstalled successfully!");

	Ok(())
}

#[cfg(target_os = "linux")]
async fn check_launchd_status(instance: Option<String>) -> Result<()> {
	let home =
		dirs::home_dir().ok_or_else(|| anyhow::anyhow!("Could not determine home directory"))?;
	let systemd_user_dir = home.join(".config/systemd/user");

	let service = [
		systemd_service_name("wingdrive-daemon", instance.as_deref()),
		systemd_service_name("wingdrive-daemon", instance.as_deref()),
	]
	.into_iter()
	.find_map(|service_name| {
		let path = systemd_user_dir.join(&service_name);
		path.exists().then_some((service_name, path))
	});

	let Some((service_name, service_path)) = service else {
		println!("Daemon auto-start: Not installed");
		println!();
		println!("To install: wing daemon install");
		return Ok(());
	};

	println!("Daemon auto-start: Installed");
	println!("Service file: {}", service_path.display());
	println!();

	// Check service status
	let output = std::process::Command::new("systemctl")
		.arg("--user")
		.arg("is-active")
		.arg(&service_name)
		.output()?;

	let status = String::from_utf8_lossy(&output.stdout).trim().to_string();

	match status.as_str() {
		"active" => println!("Service status: ● Active (running)"),
		"inactive" => println!("Service status: ○ Inactive (stopped)"),
		"failed" => println!("Service status: Failed"),
		_ => println!("Service status: {}", status),
	}

	println!();
	println!("Useful commands:");
	println!("  systemctl --user status {}", service_name);
	println!("  systemctl --user start {}", service_name);
	println!("  systemctl --user stop {}", service_name);
	println!("  journalctl --user -u {} -f", service_name);

	Ok(())
}

/// Name of the scheduled task the WingDrive app registers to start the daemon at login.
#[cfg(any(target_os = "windows", test))]
const WINDOWS_DAEMON_TASK: &str = "WingDriveDaemon";

/// What `wing daemon install` says on Windows, where the app owns the login task.
#[cfg(any(target_os = "windows", test))]
fn windows_install_message() -> String {
	format!(
		"On Windows the WingDrive app starts the daemon at login: turn on Settings > General > \
		 \"Start at login\". The app can also register the {WINDOWS_DAEMON_TASK} scheduled task \
		 from its daemon screen; `wing daemon status` shows that task and `wing daemon uninstall` \
		 removes it."
	)
}

#[cfg(target_os = "windows")]
async fn install_launchd_service(_data_dir: PathBuf, _instance: Option<String>) -> Result<()> {
	Err(anyhow::anyhow!(windows_install_message()))
}

#[cfg(target_os = "windows")]
fn run_schtasks(args: &[&str]) -> Result<std::process::Output> {
	std::process::Command::new("schtasks")
		.args(args)
		.output()
		.map_err(|error| anyhow::anyhow!("Could not run schtasks: {error}"))
}

#[cfg(target_os = "windows")]
async fn uninstall_launchd_service(_instance: Option<String>) -> Result<()> {
	if !run_schtasks(&["/Query", "/TN", WINDOWS_DAEMON_TASK])?
		.status
		.success()
	{
		println!("The {WINDOWS_DAEMON_TASK} scheduled task is not registered.");
		return Ok(());
	}
	let output = run_schtasks(&["/Delete", "/TN", WINDOWS_DAEMON_TASK, "/F"])?;
	if !output.status.success() {
		return Err(anyhow::anyhow!(
			"Could not remove the {WINDOWS_DAEMON_TASK} scheduled task: {}",
			String::from_utf8_lossy(&output.stderr).trim()
		));
	}
	println!(
		"Removed the {WINDOWS_DAEMON_TASK} scheduled task. The running daemon was left alone."
	);
	Ok(())
}

#[cfg(target_os = "windows")]
async fn check_launchd_status(_instance: Option<String>) -> Result<()> {
	let output = run_schtasks(&["/Query", "/TN", WINDOWS_DAEMON_TASK, "/FO", "LIST"])?;
	if output.status.success() {
		println!("{}", String::from_utf8_lossy(&output.stdout).trim());
	} else {
		println!(
			"The {WINDOWS_DAEMON_TASK} scheduled task is not registered: the daemon does not start at login."
		);
	}
	Ok(())
}

#[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
async fn install_launchd_service(_data_dir: PathBuf, _instance: Option<String>) -> Result<()> {
	Err(anyhow::anyhow!(
		"Daemon auto-start is currently only supported on macOS, Linux and Windows."
	))
}

#[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
async fn uninstall_launchd_service(_instance: Option<String>) -> Result<()> {
	Err(anyhow::anyhow!(
		"Daemon auto-start is currently only supported on macOS, Linux and Windows."
	))
}

#[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
async fn check_launchd_status(_instance: Option<String>) -> Result<()> {
	Err(anyhow::anyhow!(
		"Daemon auto-start is currently only supported on macOS, Linux and Windows."
	))
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn windows_install_points_at_the_app_and_its_task() {
		let message = windows_install_message();
		assert!(message.contains("WingDriveDaemon"));
		assert!(message.contains("Start at login"));
		assert!(!message.contains("only supported"));
	}

	#[cfg(target_os = "linux")]
	mod service_matcher;

	#[test]
	fn preserves_named_service_instances() {
		assert_eq!(
			qualified_service_name("com.wingdrive.daemon", Some("photos")),
			"com.wingdrive.daemon.photos"
		);
		assert_eq!(
			qualified_service_name("com.wingdrive.daemon", None),
			"com.wingdrive.daemon"
		);
		assert_eq!(
			systemd_service_name("wingdrive-daemon", Some("photos")),
			"wingdrive-daemon@photos.service"
		);
		assert_eq!(
			systemd_service_name("wingdrive-daemon", None),
			"wingdrive-daemon.service"
		);
	}

	#[test]
	fn service_active_reports_false_for_unknown_unit() {
		assert!(!service_active(
			"wingdrive-nonexistent-fixture-unit.service"
		));
	}
}
