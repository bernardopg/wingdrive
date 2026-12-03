use std::{
	io::{BufRead, BufReader},
	process::{Child, Command, Stdio},
};

pub(crate) struct PrivateBus {
	daemon: Child,
	address: String,
}

impl PrivateBus {
	pub(crate) fn start() -> Option<Self> {
		let mut daemon = Command::new("dbus-daemon")
			.args(["--session", "--nofork", "--print-address=1"])
			.stdout(Stdio::piped())
			.stderr(Stdio::null())
			.spawn()
			.ok()?;
		let mut address = String::new();
		BufReader::new(daemon.stdout.take()?)
			.read_line(&mut address)
			.ok()?;
		Some(Self {
			daemon,
			address: address.trim().to_string(),
		})
	}

	/// The bus address, for a child process's `DBUS_SESSION_BUS_ADDRESS`.
	pub(crate) fn address(&self) -> &str {
		&self.address
	}

	pub(crate) fn builder(&self) -> zbus::connection::Builder<'_> {
		zbus::connection::Builder::address(self.address.as_str())
	}

	pub(crate) async fn connect(&self) -> zbus::Connection {
		self.builder().build().await.unwrap()
	}
}

impl Drop for PrivateBus {
	fn drop(&mut self) {
		self.daemon.kill().ok();
		self.daemon.wait().ok();
	}
}

/// Exercises a command that resolves process-wide environment in an isolated child.
pub(crate) fn run_child_test(name: &str, configure: impl FnOnce(&mut Command)) {
	let mut command = Command::new(std::env::current_exe().unwrap());
	command.args(["--exact", name, "--nocapture"]);
	configure(&mut command);
	let output = command.output().unwrap();
	let stdout = String::from_utf8_lossy(&output.stdout);
	assert!(
		output.status.success() && stdout.contains("1 passed"),
		"{name} [{}]: {stdout}\n{}",
		output.status,
		String::from_utf8_lossy(&output.stderr)
	);
}

/// Reruns one ignored GTK test in a child process on its own Xvfb display.
///
/// The child sees `child_env` set and runs the GTK half of the test; the parent only starts
/// the display and checks that the child passed.
pub(crate) fn run_on_private_display(name: &str, child_env: &str) {
	let mut xvfb = Command::new("Xvfb")
		.args([
			"-displayfd",
			"1",
			"-nolisten",
			"tcp",
			"-screen",
			"0",
			"640x480x24",
		])
		.stdout(Stdio::piped())
		.stderr(Stdio::null())
		.spawn()
		.expect("Xvfb is installed");
	let mut display = String::new();
	BufReader::new(xvfb.stdout.take().unwrap())
		.read_line(&mut display)
		.unwrap();
	let home = tempfile::tempdir().unwrap();
	let output = Command::new(std::env::current_exe().unwrap())
		.args([
			"--ignored",
			"--exact",
			name,
			"--nocapture",
			"--test-threads=1",
		])
		.env(child_env, "1")
		.env("DISPLAY", format!(":{}", display.trim()))
		.env("GDK_BACKEND", "x11")
		.env("HOME", home.path())
		.env("XDG_RUNTIME_DIR", home.path())
		.env_remove("WAYLAND_DISPLAY")
		.env_remove("DBUS_SESSION_BUS_ADDRESS")
		.output()
		.unwrap();
	let _ = xvfb.kill();
	let _ = xvfb.wait();
	let stdout = String::from_utf8_lossy(&output.stdout);
	assert!(
		output.status.success() && stdout.contains("1 passed"),
		"child failed: {stdout}{}",
		String::from_utf8_lossy(&output.stderr)
	);
}
