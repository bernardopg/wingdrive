//! The `wing-server` binary end to end: the health check exit codes, a server that starts its
//! own daemon in a temporary home, and the shutdown on SIGTERM and on a second SIGINT.
#![cfg(unix)]

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::time::{Duration, Instant};

const SERVER: &str = env!("CARGO_BIN_EXE_wing-server");

fn free_port() -> u16 {
	TcpListener::bind("127.0.0.1:0")
		.and_then(|listener| listener.local_addr())
		.map(|addr| addr.port())
		.expect("a free loopback port")
}

/// A `wing-server` process whose home and data live in a temporary folder. It is killed on drop.
struct Server {
	child: Child,
	port: u16,
	log: PathBuf,
	_root: tempfile::TempDir,
}

impl Server {
	/// Starts a server on free ports. `data_dir_env` sets `DATA_DIR` instead of leaving the data
	/// directory to the home folder.
	fn start(data_dir_env: bool) -> Self {
		Self::start_with(data_dir_env, |_, _| {})
	}

	/// [`Self::start`], after `change` had a look at the command and the temporary folder.
	fn start_with(data_dir_env: bool, change: impl FnOnce(&mut Command, &Path)) -> Self {
		let root = tempfile::tempdir().expect("tempdir");
		let home = root.path().join("home");
		std::fs::create_dir(&home).expect("home folder");
		let log = root.path().join("server.log");
		let port = free_port();
		let mut command = Command::new(SERVER);
		command
			.args(["--host", "127.0.0.1", "--port", &port.to_string()])
			.args(["--daemon-port", &free_port().to_string()])
			.env("HOME", &home)
			.env("XDG_CONFIG_HOME", home.join("config"))
			.env("XDG_DATA_HOME", home.join("data"))
			.env("XDG_CACHE_HOME", home.join("cache"))
			.env("WING_AUTH", "disabled")
			.env("WING_P2P", "false")
			.env("RUST_LOG", "info")
			.env_remove("DATA_DIR")
			.env_remove("WING_DATA_DIR")
			.env_remove("WING_INSTANCE")
			.env_remove("WING_WINGDROP_DIR")
			.stdin(Stdio::null())
			.stdout(std::fs::File::create(&log).expect("log file"))
			.stderr(Stdio::null());
		if data_dir_env {
			command.env("DATA_DIR", root.path().join("data-dir"));
		}
		change(&mut command, root.path());
		let child = command.spawn().expect("wing-server starts");
		let mut server = Self {
			child,
			port,
			log,
			_root: root,
		};
		server.wait_until_healthy();
		server
	}

	fn root(&self) -> &Path {
		self._root.path()
	}

	fn log(&self) -> String {
		std::fs::read_to_string(&self.log).unwrap_or_default()
	}

	fn wait_until_healthy(&mut self) {
		let deadline = Instant::now() + Duration::from_secs(60);
		while Instant::now() < deadline {
			if let Some(status) = self.child.try_wait().expect("child status") {
				panic!("wing-server exited with {status}:\n{}", self.log());
			}
			if get(self.port, "/health").is_some_and(|reply| reply.starts_with("HTTP/1.1 200")) {
				return;
			}
			std::thread::sleep(Duration::from_millis(100));
		}
		panic!("wing-server never answered /health:\n{}", self.log());
	}

	fn wait_for_log(&self, text: &str) {
		let deadline = Instant::now() + Duration::from_secs(15);
		while Instant::now() < deadline {
			if self.log().contains(text) {
				return;
			}
			std::thread::sleep(Duration::from_millis(50));
		}
		panic!("log never showed {text:?}:\n{}", self.log());
	}

	fn signal(&self, name: &str) {
		let status = Command::new("kill")
			.args([&format!("-{name}"), &self.child.id().to_string()])
			.status()
			.expect("kill runs");
		assert!(status.success(), "kill -{name} failed");
	}

	fn wait_for_exit(&mut self) -> ExitStatus {
		let deadline = Instant::now() + Duration::from_secs(20);
		while Instant::now() < deadline {
			if let Some(status) = self.child.try_wait().expect("child status") {
				return status;
			}
			std::thread::sleep(Duration::from_millis(50));
		}
		panic!("wing-server did not exit:\n{}", self.log());
	}
}

impl Drop for Server {
	fn drop(&mut self) {
		if matches!(self.child.try_wait(), Ok(None)) {
			let _ = self.child.kill();
			let _ = self.child.wait();
		}
	}
}

/// One HTTP/1.1 GET on loopback; the whole reply, or `None` when the port is closed.
fn get(port: u16, path: &str) -> Option<String> {
	let mut stream = TcpStream::connect(("127.0.0.1", port)).ok()?;
	stream.set_read_timeout(Some(Duration::from_secs(5))).ok()?;
	write!(
		stream,
		"GET {path} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n"
	)
	.ok()?;
	let mut reply = String::new();
	stream.read_to_string(&mut reply).ok()?;
	Some(reply)
}

/// One daemon request over `/rpc`, signed in as `credentials` in base64. The HTTP status and the
/// body.
fn rpc(port: u16, credentials: Option<&str>, method: &str, payload: &str) -> (u16, String) {
	let kind = if method.starts_with("query:") {
		"Query"
	} else {
		"Action"
	};
	let body =
		format!(r#"{{"{kind}":{{"method":"{method}","library_id":null,"payload":{payload}}}}}"#);
	let sign_in = credentials
		.map(|credentials| format!("Authorization: Basic {credentials}\r\n"))
		.unwrap_or_default();
	let mut stream = TcpStream::connect(("127.0.0.1", port)).expect("connect");
	stream
		.set_read_timeout(Some(Duration::from_secs(20)))
		.unwrap();
	write!(
		stream,
		"POST /rpc HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n{sign_in}\
		 Content-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
		body.len()
	)
	.expect("request");
	let mut reply = String::new();
	stream.read_to_string(&mut reply).expect("reply");
	let status = reply
		.get(9..12)
		.and_then(|code| code.parse().ok())
		.expect("status code");
	(status, reply)
}

fn health_check(port: u16) -> Option<i32> {
	Command::new(SERVER)
		.args(["--health-check", "--host", "127.0.0.1", "--port"])
		.arg(port.to_string())
		.env("RUST_LOG", "off")
		.stdout(Stdio::null())
		.stderr(Stdio::null())
		.status()
		.expect("wing-server runs")
		.code()
}

#[test]
fn health_check_fails_when_nothing_listens() {
	assert_eq!(health_check(free_port()), Some(1));
}

#[test]
fn server_starts_its_own_daemon_in_the_home_folder_and_stops_on_sigterm() {
	let mut server = Server::start(false);
	assert_eq!(health_check(server.port), Some(0));

	let page = get(server.port, "/").expect("web UI answers");
	// Only the parsed status code goes into the failure message, never the reply itself.
	let status = page
		.strip_prefix("HTTP/1.1 ")
		.and_then(|rest| rest.get(..3))
		.and_then(|code| code.parse::<u16>().ok());
	assert_eq!(status, Some(200), "the web UI answers 200");

	let log = server.log();
	assert!(log.contains("Starting embedded daemon"), "{log}");
	assert!(log.contains("Daemon started successfully"), "{log}");
	let data_dir = server.root().join("home").join(".wingdrive");
	assert!(log.contains(&data_dir.display().to_string()), "{log}");
	assert!(data_dir.is_dir());

	server.signal("TERM");
	let status = server.wait_for_exit();
	assert!(status.success(), "{status}:\n{}", server.log());
	assert!(server.log().contains("Received SIGTERM"));
}

#[test]
fn a_second_interrupt_ends_a_shutdown_held_open_by_an_event_stream() {
	let mut server = Server::start(true);
	let data_dir = server.root().join("data-dir");
	assert!(server.log().contains(&data_dir.display().to_string()));

	// An open `/events` stream keeps the graceful shutdown waiting.
	let mut events = TcpStream::connect(("127.0.0.1", server.port)).expect("connect");
	events
		.set_read_timeout(Some(Duration::from_secs(5)))
		.unwrap();
	write!(
		events,
		"GET /events HTTP/1.1\r\nHost: localhost\r\nAccept: text/event-stream\r\n\r\n"
	)
	.unwrap();
	let mut head = [0u8; 12];
	events.read_exact(&mut head).expect("event stream answers");
	assert_eq!(&head, b"HTTP/1.1 200");

	server.signal("INT");
	server.wait_for_log("Received Ctrl+C");
	// The force-exit task listens for the second interrupt once the first one is handled.
	std::thread::sleep(Duration::from_millis(300));
	server.signal("INT");
	let status = server.wait_for_exit();
	assert!(status.success(), "{status}:\n{}", server.log());
	let log = server.log();
	assert!(
		log.contains("Second signal received, forcing exit")
			|| log.contains("Graceful shutdown timed out"),
		"{log}"
	);
	drop(events);
}

/// `me:secret`
const SIGNED_IN: &str = "bWU6c2VjcmV0";

#[test]
fn wingdrop_uses_the_folder_of_the_environment_and_only_answers_signed_in_clients() {
	let mut server = Server::start_with(true, |command, root| {
		command
			.env("WING_AUTH", "me:secret")
			.env("WING_WINGDROP_DIR", root.join("volume/drops"));
	});
	let folder = server.root().join("volume/drops");
	server.wait_for_log(&format!("Wingdrop files go to {}", folder.display()));

	let nobody = "00000000-0000-0000-0000-000000000000";
	for (method, payload) in [
		("query:core.status", "null".to_string()),
		("query:network.wingdrop.pending", "null".to_string()),
		("query:network.wingdrop.incoming", "null".to_string()),
		("query:network.wingdrop.peers", "null".to_string()),
		(
			"action:network.wingdrop.respond.input",
			format!(r#"{{"drop_id":"{nobody}","accept":true}}"#),
		),
		(
			"action:network.wingdrop.trust.input",
			format!(r#"{{"device_id":"{nobody}","auto_accept":true}}"#),
		),
		(
			"action:config.app.update.input",
			r#"{"wingdrop_destination":"/tmp"}"#.to_string(),
		),
	] {
		for credentials in [None, Some("bWU6d3Jvbmc=")] {
			let (status, _) = rpc(server.port, credentials, method, &payload);
			assert_eq!(status, 401, "{method}");
		}
	}
	let events = get(server.port, "/events").expect("answer");
	assert!(events.starts_with("HTTP/1.1 401"));

	// Nothing of that changed the folder.
	let (status, reply) = rpc(server.port, Some(SIGNED_IN), "query:core.status", "null");
	assert_eq!(status, 200);
	let path = format!(r#""path":"{}""#, folder.display());
	for expected in [
		path.as_str(),
		r#""source":"environment""#,
		r#""free_bytes":"#,
	] {
		assert!(reply.contains(expected), "no {expected} in {reply}");
	}
	server.signal("TERM");
	server.wait_for_exit();
}

#[test]
fn a_folder_that_cannot_receive_is_reported_at_startup() {
	let server = Server::start_with(true, |command, _| {
		// A relative path names no folder in particular, for root too.
		command.env("WING_WINGDROP_DIR", "drops");
	});
	server.wait_for_log("Wingdrop cannot receive files: drops");
}
