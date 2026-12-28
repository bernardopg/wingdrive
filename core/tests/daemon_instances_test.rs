//! Several `wing-daemon` processes on one computer.
//!
//! Each daemon is a process of its own, so two of them race for an address as they do at login,
//! and `SIGKILL` leaves behind what a crash would. Every daemon has a temporary data folder, and
//! none uses port 6969.
#![cfg(unix)]

use std::{
	path::{Path, PathBuf},
	process::{Child, Command, Output, Stdio},
	time::{Duration, Instant},
};

use serde_json::Value;
use wing_core::infra::daemon::{
	address::{client_address, instance_data_dir, preferred_port, recorded_address},
	client::DaemonClient,
	types::{DaemonRequest, DaemonResponse},
};

const PATIENCE: Duration = Duration::from_secs(60);

/// A daemon whose home and output are in `root`. It is killed on drop.
struct Daemon {
	child: Option<Child>,
	data_dir: PathBuf,
	instance: Option<String>,
}

impl Daemon {
	/// `port` is for the instance without a name.
	fn spawn(root: &Path, instance: Option<&str>, port: Option<u16>) -> Self {
		let home = root.join("home");
		std::fs::create_dir_all(&home).unwrap();
		let mut command = Command::new(env!("CARGO_BIN_EXE_wing-daemon"));
		command
			.arg("--data-dir")
			.arg(root.join("data"))
			.env("HOME", &home)
			.env("XDG_CONFIG_HOME", home.join("config"))
			.env("XDG_DATA_HOME", home.join("share"))
			.env("XDG_CACHE_HOME", home.join("cache"))
			.env_remove("RUST_LOG")
			.env_remove("WING_DAEMON_PORT")
			.stdin(Stdio::null())
			.stdout(Stdio::null())
			.stderr(Stdio::piped());
		if let Some(instance) = instance {
			command.args(["--instance", instance]);
		}
		if let Some(port) = port {
			command.env("WING_DAEMON_PORT", port.to_string());
		}
		Self {
			child: Some(command.spawn().expect("wing-daemon starts")),
			data_dir: instance_data_dir(&root.join("data"), instance),
			instance: instance.map(str::to_string),
		}
	}

	async fn start(root: &Path, instance: &str) -> Self {
		let mut daemon = Self::spawn(root, Some(instance), None);
		daemon.wait_until_ready().await;
		daemon
	}

	fn has_ended(&mut self) -> bool {
		let child = self.child.as_mut().expect("a running daemon");
		child.try_wait().unwrap().is_some()
	}

	/// Where a client looks for this daemon.
	async fn address(&self) -> Option<String> {
		match &self.instance {
			Some(instance) => client_address(&self.data_dir, Some(instance)).await.unwrap(),
			None => recorded_address(&self.data_dir),
		}
	}

	async fn wait_until_ready(&mut self) -> String {
		let deadline = Instant::now() + PATIENCE;
		loop {
			if let Some(address) = self.address().await {
				if status(&address).await.is_some() {
					return address;
				}
			}
			if self.has_ended() {
				panic!("the daemon ended: {:?}", self.output());
			}
			assert!(Instant::now() < deadline, "the daemon never answered");
			tokio::time::sleep(Duration::from_millis(50)).await;
		}
	}

	/// The end of a daemon that stops by itself.
	fn output(&mut self) -> Output {
		let child = self.child.take().expect("a running daemon");
		child.wait_with_output().unwrap()
	}

	fn kill(mut self) {
		let mut child = self.child.take().expect("a running daemon");
		child.kill().unwrap();
		child.wait().unwrap();
	}

	/// Whether a client of this daemon reaches the daemon of this data folder. Every folder has a
	/// random device ID.
	async fn is_reached(&self) -> bool {
		let config = std::fs::read(self.data_dir.join("device.json")).unwrap();
		let config: Value = serde_json::from_slice(&config).unwrap();
		let address = self.address().await.expect("an address");
		let status = status(&address).await.expect("an answer");
		status["device_info"]["id"].is_string() && status["device_info"]["id"] == config["id"]
	}
}

impl Drop for Daemon {
	fn drop(&mut self) {
		if let Some(child) = &mut self.child {
			let _ = child.kill();
			let _ = child.wait();
		}
	}
}

async fn status(address: &str) -> Option<Value> {
	let request = DaemonRequest::Query {
		method: "query:core.status".into(),
		library_id: None,
		payload: Value::Null,
	};
	let client = DaemonClient::new(address.to_string());
	match tokio::time::timeout(PATIENCE, client.send(&request)).await {
		Ok(Ok(DaemonResponse::JsonOk(status))) => Some(status),
		_ => None,
	}
}

/// Two names that stood for one port up to version 3.20.
fn anagrams() -> (String, String) {
	let number = std::process::id();
	let (dev, ved) = (format!("dev{number}"), format!("ved{number}"));
	assert_eq!(preferred_port(&dev), preferred_port(&ved));
	(dev, ved)
}

#[tokio::test]
async fn instances_with_the_same_letters_run_side_by_side() {
	let root = tempfile::tempdir().unwrap();
	let (dev, ved) = anagrams();
	let first = Daemon::start(root.path(), &dev).await;
	let second = Daemon::start(root.path(), &ved).await;
	assert_ne!(first.address().await, second.address().await);
	for daemon in [&first, &second] {
		assert!(daemon.is_reached().await, "{:?}", daemon.instance);
	}

	// A crash leaves the port of `dev` in its record. Its clients must neither trust that nor
	// find the other daemon, and the next start gets the port back.
	let (port_of_dev, port_of_ved) = (first.address().await, second.address().await);
	let folder = first.data_dir.clone();
	first.kill();
	assert!(folder.join("daemon.lock").exists());
	assert_eq!(client_address(&folder, Some(&dev)).await.unwrap(), None);
	let first = Daemon::start(root.path(), &dev).await;
	assert_eq!(first.address().await, port_of_dev);
	assert_eq!(second.address().await, port_of_ved);
	assert!(first.is_reached().await && second.is_reached().await);
}

/// Both used to bind the address, and the loser found out when it listened, after it had opened
/// its libraries. The start is repeated because the kernel decides who is first.
#[tokio::test]
async fn one_of_two_daemons_that_start_together_ends_before_it_opens_a_library() {
	for _ in 0..5 {
		let port = std::net::TcpListener::bind("127.0.0.1:0")
			.unwrap()
			.local_addr()
			.unwrap()
			.port();
		let roots = [tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap()];
		let mut daemons = roots
			.each_ref()
			.map(|root| Daemon::spawn(root.path(), None, Some(port)));

		let deadline = Instant::now() + PATIENCE;
		let loser = loop {
			if let Some(loser) = daemons.iter_mut().position(Daemon::has_ended) {
				break loser;
			}
			assert!(Instant::now() < deadline, "both daemons run");
			tokio::time::sleep(Duration::from_millis(10)).await;
		};
		let output = daemons[loser].output();
		let message = String::from_utf8_lossy(&output.stderr);
		assert!(!output.status.success());
		assert!(
			message.contains(&format!("Cannot listen on 127.0.0.1:{port}")),
			"{message}"
		);
		// The core writes its settings and its device ID before it looks for libraries.
		for created in ["device.json", "wingdrive.json", "libraries"] {
			let path = daemons[loser].data_dir.join(created);
			assert!(!path.exists(), "the loser opened its core: {path:?}");
		}

		let winner = &mut daemons[1 - loser];
		let address = winner.wait_until_ready().await;
		assert_eq!(address, format!("127.0.0.1:{port}"));
		assert!(winner.is_reached().await);
	}
}

/// The port of an instance is not fixed any more, so it alone would let a second daemon start.
#[tokio::test]
async fn an_instance_has_one_daemon() {
	let root = tempfile::tempdir().unwrap();
	let instance = format!("solo{}", std::process::id());
	let first = Daemon::start(root.path(), &instance).await;
	let address = first.address().await;

	let output = Daemon::spawn(root.path(), Some(&instance), None).output();
	let message = String::from_utf8_lossy(&output.stderr);
	assert!(!output.status.success());
	let process = format!("process {}", first.child.as_ref().unwrap().id());
	assert!(
		message.contains("already uses") && message.contains(&process),
		"{message}"
	);
	assert_eq!(first.address().await, address);
	assert!(first.is_reached().await);
}
