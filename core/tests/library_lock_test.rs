//! Locking a protected library in the real `wing-daemon`.
//!
//! The daemon runs as its own process, so its log files are the ones a user
//! gets, `SIGKILL` leaves behind what a crash would, and a restart is a new
//! process. Each case ends with a search of every file below the daemon's home,
//! data folder and temporary folder for text that only the library knew.
#![cfg(unix)]

use std::{
	path::{Path, PathBuf},
	process::{Child, Command, Stdio},
	sync::{
		atomic::{AtomicBool, AtomicUsize, Ordering},
		Arc,
	},
	time::{Duration, Instant},
};

use serde_json::{json, Value};
use uuid::Uuid;
use wing_core::{
	domain::addressing::WingPath,
	infra::daemon::{
		client::DaemonClient,
		types::{DaemonRequest, DaemonResponse},
	},
};

const PASSWORD: &str = "pw-marker-71f3c0";
const CONTENT: &str = "content-marker-b84d19";
const MEMBER: &str = "member-marker-e02a55";
const FILE_NAME: &str = "name-marker-5cc810";
const TAG: &str = "tag-marker-90ad37";
const QUERY: &str = "query-marker-3e66f1";

struct Daemon {
	root: PathBuf,
	port: u16,
	child: Child,
}

impl Daemon {
	fn start(root: &Path) -> Self {
		let port = std::net::TcpListener::bind("127.0.0.1:0")
			.unwrap()
			.local_addr()
			.unwrap()
			.port();
		for folder in ["home", "tmp", "data"] {
			std::fs::create_dir_all(root.join(folder)).unwrap();
		}
		let home = root.join("home");
		let output = std::fs::OpenOptions::new()
			.create(true)
			.append(true)
			.open(root.join("output.log"))
			.unwrap();
		let child = Command::new(env!("CARGO_BIN_EXE_wing-daemon"))
			.arg("--data-dir")
			.arg(root.join("data"))
			.env("HOME", &home)
			.env("XDG_CONFIG_HOME", home.join("config"))
			.env("XDG_DATA_HOME", home.join("share"))
			.env("XDG_CACHE_HOME", home.join("cache"))
			.env("TMPDIR", root.join("tmp"))
			.env("WING_DAEMON_PORT", port.to_string())
			.env_remove("RUST_LOG")
			.stdin(Stdio::null())
			.stdout(output)
			.stderr(Stdio::null())
			.spawn()
			.expect("wing-daemon starts");
		let mut daemon = Self {
			root: root.to_path_buf(),
			port,
			child,
		};
		let deadline = Instant::now() + Duration::from_secs(60);
		while std::net::TcpStream::connect(("127.0.0.1", port)).is_err() {
			if let Some(status) = daemon.child.try_wait().unwrap() {
				panic!("the daemon exited with {status}");
			}
			assert!(Instant::now() < deadline, "the daemon never listened");
			std::thread::sleep(Duration::from_millis(100));
		}
		daemon
	}

	fn client(&self) -> Client {
		Client(DaemonClient::new(format!("127.0.0.1:{}", self.port)))
	}

	/// Ends the process without giving it a chance to clean up.
	fn kill(mut self) {
		self.child.kill().unwrap();
		self.child.wait().unwrap();
	}

	fn terminate(mut self) {
		let status = Command::new("kill")
			.args(["-TERM", &self.child.id().to_string()])
			.status()
			.unwrap();
		assert!(status.success());
		let deadline = Instant::now() + Duration::from_secs(60);
		while self.child.try_wait().unwrap().is_none() {
			assert!(Instant::now() < deadline, "the daemon did not stop");
			std::thread::sleep(Duration::from_millis(50));
		}
	}
}

impl Drop for Daemon {
	fn drop(&mut self) {
		let _ = self.child.kill();
		let _ = self.child.wait();
		if std::thread::panicking() {
			let log = std::fs::read_to_string(self.root.join("output.log")).unwrap_or_default();
			let from = log.len().saturating_sub(4000);
			eprintln!("{}", log.get(from..).unwrap_or(&log));
		}
	}
}

#[derive(Clone)]
struct Client(DaemonClient);

impl Client {
	async fn call(
		&self,
		library: Option<Uuid>,
		method: &str,
		payload: Value,
	) -> Result<Value, String> {
		let method = method.to_string();
		let request = if method.starts_with("query:") {
			DaemonRequest::Query {
				method,
				library_id: library,
				payload,
			}
		} else {
			DaemonRequest::Action {
				method,
				library_id: library,
				payload,
			}
		};
		let answer = tokio::time::timeout(Duration::from_secs(60), self.0.send(&request))
			.await
			.expect("the daemon answers in time")
			.map_err(|e| e.to_string())?;
		match answer {
			DaemonResponse::JsonOk(value) => Ok(value),
			other => Err(format!("{other:?}")),
		}
	}

	async fn protection(&self, library: Uuid) -> Value {
		self.call(
			None,
			"query:libraries.protection",
			json!({ "library_id": library }),
		)
		.await
		.unwrap()[0]
			.clone()
	}

	async fn unlock(&self, path: &str, password: Option<&str>) -> Result<Value, String> {
		self.call(
			None,
			"action:libraries.open.input",
			json!({ "path": path, "password": password }),
		)
		.await
	}
}

/// Files below `root` that contain `marker`, in their name or their bytes.
fn find(root: &Path, marker: &str) -> Vec<PathBuf> {
	let mut found = Vec::new();
	let mut pending = vec![root.to_path_buf()];
	while let Some(folder) = pending.pop() {
		for entry in std::fs::read_dir(&folder).unwrap().flatten() {
			let path = entry.path();
			let named = entry.file_name().to_string_lossy().contains(marker);
			let kind = entry.file_type().unwrap();
			if kind.is_dir() {
				pending.push(path.clone());
			}
			let written = kind.is_file()
				&& std::fs::read(&path)
					.unwrap_or_default()
					.windows(marker.len())
					.any(|bytes| bytes == marker.as_bytes());
			if named || written {
				found.push(path);
			}
		}
	}
	found
}

/// Nothing the library knew may be readable in what the daemon wrote.
fn assert_no_trace(root: &Path) {
	for folder in ["home", "tmp", "data"] {
		for marker in [PASSWORD, CONTENT, MEMBER, TAG, QUERY, FILE_NAME] {
			assert_eq!(
				find(&root.join(folder), marker),
				Vec::<PathBuf>::new(),
				"{marker} is readable below {folder}"
			);
		}
	}
	// What a terminal or a service manager records.
	let output = std::fs::read_to_string(root.join("output.log")).unwrap();
	for marker in [PASSWORD, CONTENT, MEMBER, TAG, QUERY, FILE_NAME] {
		assert!(!output.contains(marker), "{marker} is in the output");
	}
}

struct Library {
	id: Uuid,
	path: String,
	folder: PathBuf,
	slug: String,
}

/// A protected library with an indexed folder, a tag and a search behind it.
async fn protected_library(client: &Client, root: &Path) -> Library {
	let created = client
		.call(
			None,
			"action:libraries.create.input",
			json!({ "name": "Taxes", "path": null, "password": PASSWORD }),
		)
		.await
		.unwrap();
	let id: Uuid = created["library_id"].as_str().unwrap().parse().unwrap();
	let status = client
		.call(None, "query:core.status", json!(null))
		.await
		.unwrap();
	let slug = status["device_info"]["slug"].as_str().unwrap_or("local");

	let folder = root.join("files");
	std::fs::create_dir_all(&folder).unwrap();
	std::fs::write(folder.join(format!("{FILE_NAME}.txt")), CONTENT).unwrap();
	let mut archive = zip::ZipWriter::new(std::fs::File::create(folder.join("pack.zip")).unwrap());
	archive
		.start_file("inside.txt", zip::write::SimpleFileOptions::default())
		.unwrap();
	std::io::Write::write_all(&mut archive, MEMBER.as_bytes()).unwrap();
	archive.finish().unwrap();

	let library = Library {
		id,
		path: created["path"].as_str().unwrap().to_string(),
		folder,
		slug: slug.to_string(),
	};
	client
		.call(
			Some(id),
			"action:locations.add.input",
			json!({
				"path": library.wing_path(&library.folder),
				"name": "Papers",
				"mode": "Deep",
				"job_policies": null,
			}),
		)
		.await
		.unwrap();
	client
		.call(
			Some(id),
			"action:tags.create.input",
			json!({ "canonical_name": TAG, "aliases": [] }),
		)
		.await
		.unwrap();

	let deadline = Instant::now() + Duration::from_secs(60);
	loop {
		let found = client
			.call(Some(id), "query:search.files", library.search(FILE_NAME))
			.await
			.unwrap();
		let jobs = client
			.call(Some(id), "query:jobs.active", json!({}))
			.await
			.unwrap();
		if found["total_found"].as_u64().is_some_and(|total| total > 0)
			&& jobs["jobs"].as_array().is_some_and(Vec::is_empty)
		{
			break;
		}
		assert!(
			Instant::now() < deadline,
			"the folder was not indexed: {found}"
		);
		tokio::time::sleep(Duration::from_millis(200)).await;
	}
	client
		.call(Some(id), "query:search.files", library.search(QUERY))
		.await
		.unwrap();
	library.change_files(client).await;
	library
}

impl Library {
	fn wing_path(&self, path: &Path) -> Value {
		serde_json::to_value(WingPath::new(self.slug.clone(), path)).unwrap()
	}

	fn search(&self, text: &str) -> Value {
		serde_json::to_value(wing_core::ops::search::input::FileSearchInput::simple(
			text.to_string(),
		))
		.unwrap()
	}

	fn listing(&self) -> Value {
		json!({
			"path": self.wing_path(&self.folder),
			"limit": 100,
			"include_hidden": false,
			"sort_by": "name",
			"folders_first": false,
		})
	}

	async fn wait_for_jobs(&self, client: &Client) {
		let deadline = Instant::now() + Duration::from_secs(60);
		loop {
			// A job shows up shortly after the action that starts it.
			tokio::time::sleep(Duration::from_millis(500)).await;
			let jobs = client
				.call(Some(self.id), "query:jobs.active", json!({}))
				.await
				.unwrap();
			if jobs["jobs"].as_array().is_some_and(Vec::is_empty) {
				return;
			}
			assert!(Instant::now() < deadline, "jobs still run: {jobs}");
		}
	}

	/// Copies, renames and deletes a file, as each names it to the log.
	async fn change_files(&self, client: &Client) {
		let target = self.folder.join("copies");
		std::fs::create_dir(&target).unwrap();
		let copy = target.join(format!("{FILE_NAME}.txt"));
		let renamed = format!("{FILE_NAME}-renamed.txt");
		for (method, payload) in [
			(
				"action:files.copy.input",
				json!({
					"sources": { "paths": [self.wing_path(&self.folder.join(format!("{FILE_NAME}.txt")))] },
					"destination": self.wing_path(&target),
					"overwrite": false,
					"verify_checksum": false,
					"preserve_timestamps": true,
					"move_files": false,
					"copy_method": "Auto",
					"on_conflict": null,
				}),
			),
			(
				"action:files.rename.input",
				json!({ "target": self.wing_path(&copy), "new_name": renamed }),
			),
			(
				"action:files.delete.input",
				json!({
					"targets": { "paths": [self.wing_path(&target.join(&renamed))] },
					"permanent": true,
					"recursive": true,
				}),
			),
		] {
			client.call(Some(self.id), method, payload).await.unwrap();
			self.wait_for_jobs(client).await;
		}
		assert_eq!(std::fs::read_dir(&target).unwrap().count(), 0);
	}

	/// Opens a file inside the archive, which needs a readable copy on disk.
	async fn open_member(&self, client: &Client) -> PathBuf {
		let opened = client
			.call(
				Some(self.id),
				"action:archive.open_member.input",
				json!({ "path": self.wing_path(&self.folder.join("pack.zip/inside.txt")) }),
			)
			.await
			.unwrap();
		let copy = PathBuf::from(opened["path"].as_str().unwrap());
		assert_eq!(std::fs::read_to_string(&copy).unwrap(), MEMBER);
		copy
	}

	async fn assert_denied(&self, client: &Client) {
		for (method, payload) in [
			("query:files.directory_listing", self.listing()),
			("query:search.files", self.search(FILE_NAME)),
			("query:libraries.info", json!(null)),
			("query:locations.list", json!(null)),
			(
				"action:tags.create.input",
				json!({ "canonical_name": "late", "aliases": [] }),
			),
		] {
			let error = client
				.call(Some(self.id), method, payload)
				.await
				.expect_err(method);
			assert!(error.contains("is locked"), "{method}: {error}");
		}
		let state = client.protection(self.id).await;
		assert_eq!(state["encrypted_at_rest"], true);
		assert_eq!(state["unlocked"], false);
	}
}

#[tokio::test(flavor = "multi_thread")]
async fn locking_during_reads_denies_new_requests_and_leaves_no_trace() {
	let temp = tempfile::tempdir().unwrap();
	let root = temp.path().canonicalize().unwrap();
	let daemon = Daemon::start(&root);
	let client = daemon.client();
	let library = Arc::new(protected_library(&client, &root).await);
	let copy = library.open_member(&client).await;

	// Several clients read without a pause while the library is locked.
	let locked = Arc::new(AtomicBool::new(false));
	let stop = Arc::new(AtomicBool::new(false));
	let reads = Arc::new(AtomicUsize::new(0));
	let mut readers = Vec::new();
	for reader in 0..6 {
		let (client, library) = (client.clone(), library.clone());
		let (locked, stop, reads) = (locked.clone(), stop.clone(), reads.clone());
		readers.push(tokio::spawn(async move {
			let mut denied = 0;
			while !stop.load(Ordering::SeqCst) {
				let began_after_lock = locked.load(Ordering::SeqCst);
				let (method, payload) = if reader % 2 == 0 {
					("query:files.directory_listing", library.listing())
				} else {
					("query:search.files", library.search(FILE_NAME))
				};
				let answer = client.call(Some(library.id), method, payload).await;
				if answer.is_ok() {
					assert!(!began_after_lock, "{method} answered after the lock");
					reads.fetch_add(1, Ordering::SeqCst);
				} else if began_after_lock {
					denied += 1;
				}
			}
			denied
		}));
	}
	while reads.load(Ordering::SeqCst) < 30 {
		assert!(readers.iter().all(|r| !r.is_finished()), "a reader ended");
		tokio::time::sleep(Duration::from_millis(10)).await;
	}
	let state = client
		.call(
			None,
			"action:libraries.lock.input",
			json!({ "library_id": library.id }),
		)
		.await
		.unwrap();
	locked.store(true, Ordering::SeqCst);
	assert_eq!(state["encrypted_at_rest"], true);
	assert_eq!(state["unlocked"], false);
	tokio::time::sleep(Duration::from_millis(500)).await;
	stop.store(true, Ordering::SeqCst);
	for reader in readers {
		let denied = tokio::time::timeout(Duration::from_secs(60), reader)
			.await
			.unwrap()
			.unwrap();
		assert!(denied > 0, "a reader made no request after the lock");
	}

	library.assert_denied(&client).await;
	assert!(!copy.exists(), "the readable copy outlived the lock");
	assert_no_trace(&root);

	// A restart does not open it either, and only the password does.
	daemon.terminate();
	let daemon = Daemon::start(&root);
	let client = daemon.client();
	library.assert_denied(&client).await;
	assert_no_trace(&root);
	let missing = client.unlock(&library.path, None).await.unwrap_err();
	assert!(missing.contains("password required"), "{missing}");
	let wrong = client.unlock(&library.path, Some("wrong")).await;
	assert!(wrong.unwrap_err().contains("Incorrect library password"));
	library.assert_denied(&client).await;

	client.unlock(&library.path, Some(PASSWORD)).await.unwrap();
	let found = client
		.call(
			Some(library.id),
			"query:search.files",
			library.search(FILE_NAME),
		)
		.await
		.unwrap();
	assert!(found["total_found"].as_u64() >= Some(1), "{found}");
	assert_eq!(client.protection(library.id).await["unlocked"], true);
	daemon.terminate();
	assert_no_trace(&root);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_daemon_that_was_killed_starts_with_the_library_locked_and_no_copies() {
	let temp = tempfile::tempdir().unwrap();
	let root = temp.path().canonicalize().unwrap();
	let daemon = Daemon::start(&root);
	let client = daemon.client();
	let library = protected_library(&client, &root).await;
	let copy = library.open_member(&client).await;
	daemon.kill();
	assert!(copy.exists(), "the crash left nothing to clean up");

	let daemon = Daemon::start(&root);
	library.assert_denied(&daemon.client()).await;
	assert!(!copy.exists(), "the readable copy outlived the crash");
	assert_no_trace(&root);
	daemon.terminate();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_library_without_a_password_is_not_locked() {
	let temp = tempfile::tempdir().unwrap();
	let root = temp.path().canonicalize().unwrap();
	let daemon = Daemon::start(&root);
	let client = daemon.client();
	let all = client
		.call(None, "query:libraries.protection", json!({}))
		.await
		.unwrap();
	let id: Uuid = all[0]["library_id"].as_str().unwrap().parse().unwrap();
	assert_eq!(all[0]["encrypted_at_rest"], false);
	let error = client
		.call(
			None,
			"action:libraries.lock.input",
			json!({ "library_id": id }),
		)
		.await
		.unwrap_err();
	assert!(error.contains("has no password"), "{error}");
	client
		.call(Some(id), "query:libraries.info", json!(null))
		.await
		.unwrap();
	daemon.terminate();
}
