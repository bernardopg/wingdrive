//! The `wing-server` binary end to end: the health check exit codes, a server that starts its
//! own daemon in a temporary home, and the shutdown on SIGTERM and on a second SIGINT.
#![cfg(unix)]

use std::io::{BufRead, Read, Write};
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

/// The device ID in `data_dir`, which its daemon reports.
fn device_id(data_dir: &Path) -> serde_json::Value {
	let config = std::fs::read(data_dir.join("device.json")).expect("device.json");
	serde_json::from_slice::<serde_json::Value>(&config).unwrap()["id"].clone()
}

fn served_device_id(server: &Server) -> serde_json::Value {
	answer(server.port, "query:core.status", serde_json::Value::Null)["device_info"]["id"].clone()
}

/// Both names stand for one port up to version 3.20, and the second server served the data of the
/// first.
#[test]
fn servers_of_instances_with_the_same_letters_serve_their_own_data() {
	let data = tempfile::tempdir().unwrap();
	let start = |instance: &str| {
		Server::start_with(false, |command, _| {
			command.arg("--data-dir").arg(data.path());
			command.args(["--instance", instance]);
		})
	};
	let number = std::process::id();
	let names = [format!("dev{number}"), format!("ved{number}")];
	let servers = names.each_ref().map(|name| start(name));
	for (name, server) in names.iter().zip(&servers) {
		let own = device_id(&data.path().join("instances").join(name));
		assert!(own.is_string());
		assert_eq!(served_device_id(server), own, "{name}");
	}
}

/// The name is part of a path, so `../x` would leave the data folder.
#[test]
fn an_instance_name_that_leaves_the_data_folder_is_refused() {
	let root = tempfile::tempdir().unwrap();
	let data = root.path().join("data");
	for name in ["../outside", "a/b", "", "."] {
		let mut child = Command::new(SERVER)
			.args(["--host", "127.0.0.1", "--port", &free_port().to_string()])
			.args(["--instance", name, "--auth", "disabled", "--data-dir"])
			.arg(&data)
			.env("HOME", root.path())
			.env("WING_P2P", "false")
			.stdout(Stdio::null())
			.stderr(Stdio::piped())
			.spawn()
			.expect("wing-server starts");
		let deadline = Instant::now() + Duration::from_secs(20);
		while child.try_wait().unwrap().is_none() && Instant::now() < deadline {
			std::thread::sleep(Duration::from_millis(50));
		}
		let _ = child.kill();
		let output = child.wait_with_output().unwrap();
		let error = String::from_utf8_lossy(&output.stderr);
		assert_eq!(output.status.code(), Some(1), "{name:?}: {error}");
		assert!(error.contains("nstance name"), "{name:?}: {error}");
		assert!(!data.exists(), "{name:?} created {data:?}");
	}
}

/// The daemon of a folder can be on another port than the one that this server was told.
#[test]
fn a_second_server_uses_the_daemon_that_its_folder_has() {
	let data = tempfile::tempdir().unwrap();
	let start = || {
		Server::start_with(false, |command, _| {
			command.arg("--data-dir").arg(data.path());
		})
	};
	let (first, second) = (start(), start());
	assert!(first.log().contains("Starting embedded daemon"));
	assert!(second.log().contains("Daemon already running"));
	assert_eq!(served_device_id(&second), device_id(data.path()));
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

/// An SSE response that is read message by message.
struct EventStream {
	reader: std::io::BufReader<TcpStream>,
}

impl EventStream {
	fn open(port: u16, path: &str) -> Self {
		let mut stream = TcpStream::connect(("127.0.0.1", port)).expect("connect");
		stream
			.set_read_timeout(Some(Duration::from_secs(20)))
			.unwrap();
		write!(
			stream,
			"GET {path} HTTP/1.1\r\nHost: localhost\r\nAccept: text/event-stream\r\n\r\n"
		)
		.unwrap();
		Self {
			reader: std::io::BufReader::new(stream),
		}
	}

	/// The next message, which the server writes on one line.
	fn next(&mut self) -> serde_json::Value {
		let mut line = String::new();
		loop {
			line.clear();
			let read = self.reader.read_line(&mut line).expect("an event in 20 s");
			assert!(read > 0, "the event stream ended");
			if let Some(data) = line.strip_prefix("data: ") {
				return serde_json::from_str(data).expect("a JSON message");
			}
		}
	}
}

/// `POST /events/stream/{id}` with the list of a browser. The HTTP status.
fn follow(port: u16, stream: &str, subscriptions: &serde_json::Value) -> Option<u16> {
	let body = subscriptions.to_string();
	let mut connection = TcpStream::connect(("127.0.0.1", port)).expect("connect");
	connection
		.set_read_timeout(Some(Duration::from_secs(20)))
		.unwrap();
	write!(
		connection,
		"POST /events/stream/{stream} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\
		 Content-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
		body.len()
	)
	.expect("request");
	let mut reply = String::new();
	connection.read_to_string(&mut reply).expect("reply");
	status_of(Some(reply))
}

/// The web UI has one stream for all its filters, and gets nothing that no filter asked for.
#[test]
fn a_browser_gets_only_the_events_that_match_one_of_its_subscriptions() {
	let mut server = Server::start(true);
	let port = server.port;
	let library = answer(
		port,
		"action:libraries.create.input",
		serde_json::json!({ "name": "Photos", "path": null }),
	);
	let id = library["library_id"].as_str().unwrap().to_string();
	let list = |folder: &str| {
		let folder = server.root().join(folder);
		let body = serde_json::json!({ "Query": {
			"method": "query:files.directory_listing",
			"library_id": id,
			"payload": {
				"path": { "Physical": { "device_slug": "local", "path": folder } },
				"sort_by": "name"
			}
		}});
		let mut connection = TcpStream::connect(("127.0.0.1", port)).expect("connect");
		connection
			.set_read_timeout(Some(Duration::from_secs(20)))
			.unwrap();
		let body = body.to_string();
		write!(
			connection,
			"POST /rpc HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\
			 Content-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
			body.len()
		)
		.expect("request");
		let mut reply = String::new();
		connection.read_to_string(&mut reply).expect("reply");
		assert_eq!(status_of(Some(reply)), Some(200), "{}", folder.display());
	};
	for folder in ["shown", "hidden"] {
		let folder = server.root().join(folder);
		std::fs::create_dir(&folder).unwrap();
		std::fs::write(folder.join("photo.jpg"), folder.display().to_string()).unwrap();
	}

	let mut events = EventStream::open(port, "/events/stream");
	let stream = events.next()["Stream"]["id"].as_str().unwrap().to_string();
	let on = |folder: &str| {
		serde_json::json!({
			"resource_type": "file",
			"path_scope": { "Physical": { "device_slug": "local", "path": server.root().join(folder) } },
			"include_descendants": false
		})
	};
	let both = serde_json::json!(["ResourceChanged", "ResourceChangedBatch"]);
	let subscriptions = serde_json::json!([
		{ "id": 7, "event_types": both, "filter": on("shown") },
		{ "id": 8, "event_types": ["JobFailed"], "filter": null },
	]);
	assert_eq!(follow(port, &stream, &subscriptions), Some(204));
	let nobody = "00000000-0000-0000-0000-000000000000";
	assert_eq!(follow(port, nobody, &subscriptions), Some(404));
	assert_eq!(
		follow(port, &stream, &serde_json::json!([{ "id": "seven" }])),
		Some(422),
		"a list the daemon cannot read does not reach it"
	);

	// Listing a folder for the first time scans it: that starts a job and announces its files.
	// Those of `hidden` and all the job events have no subscriber, so none comes before `shown`.
	list("hidden");
	list("shown");
	let message = events.next();
	let event = &message["SubscriptionEvent"];
	assert_eq!(event["subscriptions"], serde_json::json!([7]), "{message}");
	let shown = server.root().join("shown").join("photo.jpg");
	assert!(
		event["event"].to_string().contains(shown.to_str().unwrap()),
		"{message}"
	);

	// The page moves to the other folder on the same stream. The files that were announced a
	// moment ago come from the buffer of the daemon.
	let subscriptions = serde_json::json!([
		{ "id": 9, "event_types": both, "filter": on("hidden") },
	]);
	assert_eq!(follow(port, &stream, &subscriptions), Some(204));
	loop {
		let message = events.next();
		let event = &message["SubscriptionEvent"];
		// What was on its way for the old folder.
		if event["subscriptions"] == serde_json::json!([7]) {
			continue;
		}
		assert_eq!(event["subscriptions"], serde_json::json!([9]), "{message}");
		let hidden = server.root().join("hidden").join("photo.jpg");
		assert!(
			event["event"]
				.to_string()
				.contains(hidden.to_str().unwrap()),
			"{message}"
		);
		break;
	}

	// A closed stream gives its name up, also when no event comes that could fail to arrive.
	drop(events);
	let deadline = Instant::now() + Duration::from_secs(20);
	while follow(port, &stream, &subscriptions) != Some(404) {
		assert!(Instant::now() < deadline, "the stream outlived its browser");
		std::thread::sleep(Duration::from_millis(50));
	}
	server.signal("TERM");
	server.wait_for_exit();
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
	for path in ["/events", "/events/stream"] {
		let events = get(server.port, path).expect("answer");
		assert!(events.starts_with("HTTP/1.1 401"), "{path}");
	}
	assert_eq!(
		follow(server.port, nobody, &serde_json::json!([])),
		Some(401)
	);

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

/// The body of an RPC reply that succeeded.
fn answer(port: u16, method: &str, payload: serde_json::Value) -> serde_json::Value {
	let (status, reply) = rpc(port, None, method, &payload.to_string());
	assert_eq!(status, 200, "{method}");
	let body = reply.split_once("\r\n\r\n").expect("a body").1;
	let mut body: serde_json::Value = serde_json::from_str(body).expect("a JSON body");
	assert!(body.get("JsonOk").is_some(), "{method} failed: {body}");
	body["JsonOk"].take()
}

fn status_of(reply: Option<String>) -> Option<u16> {
	reply?.get(9..12)?.parse().ok()
}

/// A preview is a readable file in the folder of the library. It is served only
/// while the library is unlocked, also by a server that starts afterwards.
#[test]
fn previews_stop_when_a_protected_library_is_locked_and_after_a_restart() {
	let root = tempfile::tempdir().unwrap();
	let data = root.path().join("shared-data");
	let start = || {
		let data = data.clone();
		Server::start_with(false, move |command, _| {
			command.env("DATA_DIR", data);
		})
	};
	let mut server = start();
	let password = "preview-test-only";
	let library = answer(
		server.port,
		"action:libraries.create.input",
		serde_json::json!({ "name": "Taxes", "path": null, "password": password }),
	);
	let id = library["library_id"].as_str().unwrap();
	let folder = PathBuf::from(library["path"].as_str().unwrap());
	let content = "0cc0b48f-a475-53ec-a580-bc7d47b486a9";
	let thumbs = folder
		.join("sidecars/content/0c/c0")
		.join(content)
		.join("thumbs");
	std::fs::create_dir_all(&thumbs).unwrap();
	// Larger than the buffers between the two ends, so that a slow reader is
	// still in the middle of the file when the library is locked.
	std::fs::write(thumbs.join("large.webp"), vec![b'p'; 32 * 1024 * 1024]).unwrap();
	let preview = format!("/sidecar/{id}/{content}/thumb/large.webp");

	let mut slow = TcpStream::connect(("127.0.0.1", server.port)).unwrap();
	slow.set_read_timeout(Some(Duration::from_secs(20)))
		.unwrap();
	write!(
		slow,
		"GET {preview} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n"
	)
	.unwrap();
	let mut head = [0u8; 1024];
	slow.read_exact(&mut head).unwrap();
	let head = String::from_utf8_lossy(&head);
	assert!(head.starts_with("HTTP/1.1 200"));
	assert!(head.contains("cache-control: no-store"));

	let locked = answer(
		server.port,
		"action:libraries.lock.input",
		serde_json::json!({ "library_id": id }),
	);
	assert_eq!(locked["unlocked"], false);
	assert_eq!(status_of(get(server.port, &preview)), Some(423));
	drop(slow);

	server.signal("TERM");
	server.wait_for_exit();
	let mut server = start();
	assert_eq!(status_of(get(server.port, &preview)), Some(423));
	answer(
		server.port,
		"action:libraries.open.input",
		serde_json::json!({ "path": folder, "password": password }),
	);
	assert_eq!(status_of(get(server.port, &preview)), Some(200));
	assert!(!server.log().contains(password));
	server.signal("TERM");
	server.wait_for_exit();
}
