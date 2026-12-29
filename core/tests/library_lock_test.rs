//! The two locks of a library, in the real `wing-daemon`.
//!
//! The daemon runs as its own process, so its log files are the ones a user
//! gets, `SIGKILL` leaves behind what a crash would, and a restart is a new
//! process.
//!
//! The cases that lock a protected library end with a search of every file below
//! the daemon's home, data folder and temporary folder for text that only the
//! library knew. The others run two daemons that see the same libraries folder:
//! only one of them may have a library open.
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
	library::LibraryLock,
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
		Self::start_with(root, |_| {})
	}

	fn start_with(root: &Path, configure: impl FnOnce(&mut Command)) -> Self {
		let mut daemon = Self::spawn(root, configure);
		let deadline = Instant::now() + Duration::from_secs(60);
		while std::net::TcpStream::connect(("127.0.0.1", daemon.port)).is_err() {
			if let Some(status) = daemon.child.try_wait().unwrap() {
				panic!("the daemon exited with {status}");
			}
			assert!(Instant::now() < deadline, "the daemon never listened");
			std::thread::sleep(Duration::from_millis(100));
		}
		daemon
	}

	fn spawn(root: &Path, configure: impl FnOnce(&mut Command)) -> Self {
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
		let mut command = Command::new(env!("CARGO_BIN_EXE_wing-daemon"));
		command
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
			.stderr(Stdio::null());
		configure(&mut command);
		let child = command.spawn().expect("wing-daemon starts");
		Self {
			root: root.to_path_buf(),
			port,
			child,
		}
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

	async fn slug(&self) -> String {
		let status = self
			.call(None, "query:core.status", json!(null))
			.await
			.unwrap();
		let slug = status["device_info"]["slug"].as_str();
		slug.unwrap_or("local").to_string()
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
		slug: client.slug().await,
	};
	library.add_location(client).await;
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
	async fn add_location(&self, client: &Client) -> Value {
		client
			.call(
				Some(self.id),
				"action:locations.add.input",
				json!({
					"path": self.wing_path(&self.folder),
					"name": "Papers",
					"mode": "Deep",
					"job_policies": null,
				}),
			)
			.await
			.unwrap()
	}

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

/// Longer than any age at which a lock file ever counted as abandoned.
const TWO_HOURS: Duration = Duration::from_secs(2 * 60 * 60);

/// Makes a file look as if nobody had written to it for two hours.
fn backdate(path: &Path) {
	std::fs::OpenOptions::new()
		.write(true)
		.open(path)
		.unwrap()
		.set_modified(std::time::SystemTime::now() - TWO_HOURS)
		.unwrap();
}

/// Two homes for daemons whose libraries folder is the same, as on a shared volume.
fn two_roots(temp: &Path) -> (PathBuf, PathBuf) {
	let temp = temp.canonicalize().unwrap();
	let roots = (temp.join("first"), temp.join("second"));
	std::fs::create_dir(temp.join("libraries")).unwrap();
	for root in [&roots.0, &roots.1] {
		std::fs::create_dir_all(root.join("data")).unwrap();
		std::os::unix::fs::symlink(temp.join("libraries"), root.join("data/libraries")).unwrap();
	}
	roots
}

impl Client {
	/// The folder and ID of the only library, whether this daemon has it open or not.
	async fn only_library(&self) -> (PathBuf, Uuid) {
		let all = self
			.call(None, "query:libraries.protection", json!({}))
			.await
			.unwrap();
		assert_eq!(all.as_array().unwrap().len(), 1, "{all}");
		(
			all[0]["path"].as_str().unwrap().into(),
			all[0]["library_id"].as_str().unwrap().parse().unwrap(),
		)
	}

	async fn has_open(&self, library: Uuid) -> bool {
		self.call(Some(library), "query:libraries.info", json!(null))
			.await
			.is_ok()
	}
}

/// The second daemon finds a lock file older than any time limit.
///
/// Whoever opens a library treats the unfinished work in it as left by a crash.
/// A second daemon that got in would delete what the first one is writing.
#[tokio::test(flavor = "multi_thread")]
async fn a_library_belongs_to_the_first_daemon_until_its_process_ends() {
	let temp = tempfile::tempdir().unwrap();
	let (root, other_root) = two_roots(temp.path());
	let first = Daemon::start(&root);
	let (path, id) = first.client().only_library().await;
	let lock = path.join(".winglibrary.lock");
	let library = path.to_str().unwrap();
	let draft = path.join("sidecars/.generating/run-of-the-first/draft.webp");
	std::fs::create_dir_all(draft.parent().unwrap()).unwrap();
	std::fs::write(&draft, "half a picture").unwrap();
	backdate(&lock);

	let second = Daemon::start(&other_root);
	let client = second.client();
	assert!(
		!client.has_open(id).await,
		"the second daemon opened the library at its start"
	);
	let refused = client.unlock(library, None).await.unwrap_err();
	assert!(refused.contains("already in use"), "{refused}");
	assert!(first.client().has_open(id).await);
	assert!(draft.exists(), "the second daemon deleted unfinished work");
	let info: Value = serde_json::from_slice(&std::fs::read(&lock).unwrap()).unwrap();
	assert_eq!(info["process_id"], first.child.id());

	// One on the same data folder does not even start, as the secrets have a lock too.
	let mut same_folder = Daemon::spawn(&root, |_| {});
	let deadline = Instant::now() + Duration::from_secs(60);
	let status = loop {
		if let Some(status) = same_folder.child.try_wait().unwrap() {
			break status;
		}
		assert!(Instant::now() < deadline, "two daemons on one data folder");
		std::thread::sleep(Duration::from_millis(50));
	};
	assert!(!status.success());

	// The kernel frees the library with the process, so nobody waits for a timeout.
	first.kill();
	assert!(lock.exists(), "a killed daemon cannot remove its lock file");
	client.unlock(library, None).await.unwrap();
	assert!(!draft.exists(), "work of a dead daemon stays behind");

	second.kill();
	let restarted = Daemon::start(&root);
	assert!(restarted.client().has_open(id).await);
	restarted.terminate();
	assert!(!lock.exists(), "a clean stop left the lock file");
}

/// Makes every `flock` of a daemon fail as on a mount whose server keeps no locks.
#[cfg(target_os = "linux")]
fn without_file_locks(command: &mut Command) {
	use std::os::unix::process::CommandExt;

	let step = |code: u32, skip_if_false: u8, k: u32| libc::sock_filter {
		code: code as u16,
		jt: 0,
		jf: skip_if_false,
		k,
	};
	let program = [
		// The number of the system call is the first field that the filter sees.
		step(libc::BPF_LD | libc::BPF_W | libc::BPF_ABS, 0, 0),
		step(
			libc::BPF_JMP | libc::BPF_JEQ | libc::BPF_K,
			1,
			libc::SYS_flock as u32,
		),
		step(
			libc::BPF_RET | libc::BPF_K,
			0,
			libc::SECCOMP_RET_ERRNO | libc::ENOLCK as u32,
		),
		step(libc::BPF_RET | libc::BPF_K, 0, libc::SECCOMP_RET_ALLOW),
	];
	// SAFETY: between fork and exec it only makes two system calls, on data of its own.
	unsafe {
		command.pre_exec(move || {
			let filter = libc::sock_fprog {
				len: program.len() as u16,
				filter: program.as_ptr().cast_mut(),
			};
			if libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) != 0
				|| libc::prctl(libc::PR_SET_SECCOMP, libc::SECCOMP_MODE_FILTER, &filter) != 0
			{
				return Err(std::io::Error::last_os_error());
			}
			Ok(())
		});
	}
}

/// On a filesystem without locks the file alone decides, and the log says so.
///
/// To a daemon that has locks, the first one looks like an older version of
/// WingDrive: it has the library open and holds nothing in the kernel.
#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread")]
async fn without_file_locks_a_second_daemon_is_still_refused() {
	let temp = tempfile::tempdir().unwrap();
	let (root, other_root) = two_roots(temp.path());
	let first = Daemon::start_with(&root, without_file_locks);
	let (path, id) = first.client().only_library().await;
	let lock = path.join(".winglibrary.lock");
	backdate(&lock);

	for has_locks in [false, true] {
		let second = Daemon::start_with(&other_root, |command| {
			if !has_locks {
				without_file_locks(command);
			}
		});
		let client = second.client();
		assert!(!client.has_open(id).await, "opened, has_locks: {has_locks}");
		let refused = client.unlock(path.to_str().unwrap(), None).await;
		let refused = refused.unwrap_err();
		assert!(refused.contains("already in use"), "{refused}");
		second.kill();
	}
	assert!(first.client().has_open(id).await);
	let info: Value = serde_json::from_slice(&std::fs::read(&lock).unwrap()).unwrap();
	assert_eq!(info["process_id"], first.child.id());
	assert_eq!(info["os_lock"], false);
	let log = std::fs::read_to_string(root.join("output.log")).unwrap();
	assert!(log.contains("has no file locks"), "nobody was warned");

	first.kill();
	let third = Daemon::start_with(&root, without_file_locks);
	assert!(third.client().has_open(id).await);
	third.terminate();
	assert!(!lock.exists());
}

/// Logs every try of a daemon to open a library that another one has.
fn with_library_log(command: &mut Command) {
	command.env("RUST_LOG", "info,wing_core::library=debug");
}

/// Waits for what the other process does on its own time.
async fn until(what: &str, mut check: impl AsyncFnMut() -> bool) {
	let deadline = Instant::now() + Duration::from_secs(60);
	while !check().await {
		assert!(Instant::now() < deadline, "{what}");
		tokio::time::sleep(Duration::from_millis(50)).await;
	}
}

impl Daemon {
	fn log(&self) -> String {
		std::fs::read_to_string(self.root.join("output.log")).unwrap()
	}

	/// How often the log mentions `text`, in lines that a user gets.
	fn messages(&self, text: &str) -> usize {
		self.log()
			.lines()
			.filter(|line| line.contains(text) && !line.contains("DEBUG"))
			.count()
	}
}

impl Client {
	/// The libraries this daemon opens from now on, and those of the last seconds.
	fn opened(&self) -> tokio::sync::mpsc::UnboundedReceiver<wing_core::infra::event::Event> {
		let (sender, receiver) = tokio::sync::mpsc::unbounded_channel();
		let client = self.0.clone();
		tokio::spawn(async move {
			let subscribe = DaemonRequest::Subscribe {
				event_types: vec!["LibraryOpened".into()],
				filter: None,
			};
			let _ = client.stream(&subscribe, sender).await;
		});
		receiver
	}

	async fn create(&self, name: &str) -> Result<(PathBuf, Uuid), String> {
		let created = self
			.call(
				None,
				"action:libraries.create.input",
				json!({ "name": name, "path": null }),
			)
			.await?;
		Ok((
			created["path"].as_str().unwrap().into(),
			created["library_id"].as_str().unwrap().parse().unwrap(),
		))
	}

	/// The folder names of all libraries, open or not, that this daemon shows.
	async fn shown(&self) -> Vec<String> {
		let all = self
			.call(None, "query:libraries.protection", json!({}))
			.await
			.unwrap();
		let mut names: Vec<_> = all
			.as_array()
			.unwrap()
			.iter()
			.map(|library| {
				let path = Path::new(library["path"].as_str().unwrap());
				path.file_stem().unwrap().to_str().unwrap().to_string()
			})
			.collect();
		names.sort();
		names
	}
}

async fn wait_for_opened(
	events: &mut tokio::sync::mpsc::UnboundedReceiver<wing_core::infra::event::Event>,
	library: Uuid,
) {
	tokio::time::timeout(Duration::from_secs(60), async {
		loop {
			match events.recv().await.expect("the daemon sends events") {
				wing_core::infra::event::Event::LibraryOpened { id, .. } if id == library => return,
				_ => {}
			}
		}
	})
	.await
	.expect("the clients never heard that the library opened");
}

/// The daemon that was refused opens the library by itself, after a crash and after a
/// clean stop, and tells its clients. Until then it says once that it waits.
#[tokio::test(flavor = "multi_thread")]
async fn a_waiting_daemon_opens_the_library_when_the_other_one_ends() {
	let temp = tempfile::tempdir().unwrap();
	let (root, other_root) = two_roots(temp.path());
	let first = Daemon::start(&root);
	let (path, id) = first.client().only_library().await;
	first
		.client()
		.call(
			Some(id),
			"action:tags.create.input",
			json!({ "canonical_name": TAG, "aliases": [] }),
		)
		.await
		.unwrap();

	let second = Daemon::start_with(&other_root, with_library_log);
	let client = second.client();
	let mut opened = client.opened();
	assert!(!client.has_open(id).await);
	let said = second.messages("in use");
	until("the second daemon never asked again", async || {
		second.log().matches("is still in use").count() >= 3
	})
	.await;
	assert_eq!(second.messages("in use"), said, "every try is in the log");
	assert!(said <= 2, "one refusal takes {said} lines");
	assert!(first.client().has_open(id).await);

	first.kill();
	wait_for_opened(&mut opened, id).await;
	assert!(client.has_open(id).await);
	let tags = client
		.call(
			Some(id),
			"query:tags.search",
			json!({
				"query": TAG,
				"namespace": null,
				"tag_type": null,
				"include_archived": null,
				"limit": null,
				"resolve_ambiguous": null,
				"context_tag_ids": null,
			}),
		)
		.await
		.unwrap();
	assert!(tags.to_string().contains(TAG), "{tags}");

	// A daemon that waits still stops, and without the library it never had.
	let first = Daemon::start(&root);
	assert!(!first.client().has_open(id).await);
	first.terminate();
	assert!(client.has_open(id).await);

	// The other way round, and with a clean stop.
	let first = Daemon::start(&root);
	let mut opened = first.client().opened();
	assert!(!first.client().has_open(id).await);
	second.terminate();
	wait_for_opened(&mut opened, id).await;
	assert!(first.client().has_open(id).await);
	first.terminate();
	assert!(!path.join(".winglibrary.lock").exists());
}

#[cfg(target_os = "linux")]
impl Daemon {
	/// Stops the process in the middle of its work, as soon as `reached` holds.
	fn freeze_when(&self, what: &str, reached: impl Fn() -> bool) {
		tokio::task::block_in_place(|| {
			let deadline = Instant::now() + Duration::from_secs(60);
			while !reached() {
				assert!(Instant::now() < deadline, "never reached: {what}");
				std::thread::sleep(Duration::from_micros(100));
			}
			let pid = self.child.id();
			// SAFETY: sends a signal to the child, which nobody has waited for yet.
			assert_eq!(unsafe { libc::kill(pid as i32, libc::SIGSTOP) }, 0);
			let is_stopped = || {
				let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).unwrap();
				stat[stat.rfind(')').unwrap() + 1..]
					.trim_start()
					.starts_with('T')
			};
			while !is_stopped() {
				assert!(Instant::now() < deadline, "the daemon still runs");
				std::thread::sleep(Duration::from_millis(1));
			}
		});
	}
}

/// Every step of a creation is cut by a crash, while a second daemon watches the folder.
///
/// It never shows the library before that is whole. After the crash it opens a whole one
/// and removes the rest.
#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_second_daemon_never_sees_half_of_a_new_library() {
	let temp = tempfile::tempdir().unwrap();
	let (root, other_root) = two_roots(temp.path());
	let second = Daemon::start_with(&other_root, with_library_log);
	let client = second.client();
	let (default, default_id) = client.only_library().await;
	let libraries = default.parent().unwrap().to_path_buf();
	let mut opened = client.opened();

	let mut cut = Vec::new();
	for (name, step) in [
		("Whole", "library.json"),
		("Folder", ".winglibrary.lock"),
		("Marker", ".winglibrary.creating"),
		("Database", "library.db"),
	] {
		let first = Daemon::start(&root);
		let path = libraries.join(format!("{name}.winglibrary"));
		let creator = first.client();
		let creating = tokio::spawn(async move { creator.create(name).await });
		// The lock comes a moment after its file. To ask for the lock is to hold it for a
		// moment, which can keep the daemon from getting it. The text only names who has it.
		let owner = || {
			let info = LibraryLock::read_lock_info(&path).ok().flatten();
			info.map(|info| info.process_id)
		};
		first.freeze_when(name, || {
			path.join(step).exists()
				&& (step != ".winglibrary.lock" || owner() == Some(first.child.id()))
		});

		assert!(
			LibraryLock::is_locked(&path) && owner() == Some(first.child.id()),
			"{name}: a file is there before the lock, whose owner is {:?}",
			owner()
		);
		let is_whole = path.join("library.json").exists();
		until("the second daemon never looked at the folder", async || {
			let log = second.log();
			log.lines()
				.any(|line| line.contains(name) && line.contains("looking again later"))
				|| log
					.lines()
					.any(|line| line.contains(name) && line.contains("in use"))
		})
		.await;
		let shown = client.shown().await;
		assert_eq!(
			shown.contains(&name.to_string()),
			is_whole,
			"{name}: {shown:?}"
		);
		cut.push(is_whole);

		first.kill();
		creating.await.unwrap().unwrap_err();
		if !is_whole {
			until("the rest of the library stays", async || !path.exists()).await;
			continue;
		}
		let config = std::fs::read(path.join("library.json")).unwrap();
		let config: Value = serde_json::from_slice(&config).unwrap();
		let id = config["id"].as_str().unwrap().parse().unwrap();
		wait_for_opened(&mut opened, id).await;
		let wings = client
			.call(Some(id), "query:wings.list", json!(null))
			.await
			.unwrap();
		assert_eq!(wings["wings"].as_array().unwrap().len(), 1, "{wings}");
	}
	assert!(cut.contains(&false) && cut.contains(&true), "{cut:?}");
	assert!(client.has_open(default_id).await);

	// Without a crash each daemon has its own, also when both want the same name.
	let first = Daemon::start(&root);
	let creator = first.client();
	let (one, other) = tokio::join!(creator.create("Same"), client.create("Same"));
	let (one, other) = (one.unwrap(), other.unwrap());
	assert_ne!(one.0.file_name(), other.0.file_name());
	assert!(first.client().has_open(one.1).await && client.has_open(other.1).await);
	assert!(!first.client().has_open(other.1).await && !client.has_open(one.1).await);
	first.terminate();
	second.terminate();
}

/// The first start of all is cut while it creates the default library.
#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_first_start_that_was_cut_still_ends_with_a_library() {
	let temp = tempfile::tempdir().unwrap();
	let root = temp.path().canonicalize().unwrap();
	let path = root.join("data/libraries/My Library.winglibrary");
	let daemon = Daemon::spawn(&root, |_| {});
	daemon.freeze_when("the default library", || {
		path.join(".winglibrary.creating").exists() || path.join("library.json").exists()
	});
	assert!(!path.join("jobs.db").exists(), "the library is complete");
	daemon.kill();

	let daemon = Daemon::start(&root);
	let (found, id) = daemon.client().only_library().await;
	assert_eq!(found, path);
	assert!(daemon.client().has_open(id).await);
	daemon.terminate();
}

/// A deletion is cut by a crash. The rest is no library to anybody, and whoever finds it
/// first finishes the deletion: a second daemon, or the next start of the same one.
#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_second_daemon_never_sees_half_of_a_deleted_library() {
	for with_second in [true, false] {
		let temp = tempfile::tempdir().unwrap();
		let (root, other_root) = two_roots(temp.path());
		let first = Daemon::start(&root);
		let client = first.client();
		let (kept, kept_id) = client.only_library().await;
		let (path, id) = client.create("Large").await.unwrap();
		for folder in 0..100 {
			let folder = path.join("sidecars/many").join(folder.to_string());
			std::fs::create_dir_all(&folder).unwrap();
			for file in 0..200 {
				std::fs::write(folder.join(file.to_string()), "x").unwrap();
			}
		}
		let second = with_second.then(|| Daemon::start_with(&other_root, with_library_log));
		if let Some(second) = &second {
			assert_eq!(second.client().shown().await, ["Large", "My Library"]);
		}

		let deleting = tokio::spawn(async move {
			client
				.call(
					None,
					"action:libraries.delete.input",
					json!({ "library_id": id, "delete_data": true }),
				)
				.await
		});
		let lock = path.join(".winglibrary.lock");
		first.freeze_when("the deletion", || {
			!path.join("library.json").exists() || !lock.exists()
		});
		assert!(
			path.join("sidecars").exists(),
			"the deletion was over before it was cut"
		);
		assert!(
			LibraryLock::is_locked(&path),
			"the lock went before the files"
		);
		if let Some(second) = &second {
			assert_eq!(second.client().shown().await, ["My Library"]);
			assert!(!second.client().has_open(id).await);
		}

		first.kill();
		deleting.await.unwrap().unwrap_err();
		assert!(path.exists(), "the crash left nothing to clean up");
		let survivor = second.unwrap_or_else(|| Daemon::start(&root));
		until("the rest of the library stays", async || !path.exists()).await;
		until("the other library is gone", async || {
			survivor.client().has_open(kept_id).await
		})
		.await;
		assert!(kept.join("library.json").exists());
		assert_eq!(survivor.client().shown().await, ["My Library"]);
		survivor.terminate();
	}
}

/// Reported from a phone: a deleted library failed its statistics every five seconds
/// until the app was started again.
#[tokio::test(flavor = "multi_thread")]
async fn a_deleted_library_is_not_heard_of_again() {
	let temp = tempfile::tempdir().unwrap();
	let root = temp.path().canonicalize().unwrap();
	let daemon = Daemon::start_with(&root, |command| {
		command.env(
			"RUST_LOG",
			"info,wing_core::service::statistics_listener=debug",
		);
	});
	let client = daemon.client();
	let (_, kept) = client.only_library().await;
	let deleted = protected_library(&client, &root).await;
	let recalculated = |library: Uuid, after: usize| {
		let log = daemon.log();
		log[after..]
			.lines()
			.filter(|line| {
				line.contains("Triggered statistics recalculation")
					&& line.contains(&library.to_string())
			})
			.count()
	};
	until("the library never had statistics", async || {
		recalculated(deleted.id, 0) > 0
	})
	.await;

	client
		.call(
			None,
			"action:libraries.delete.input",
			json!({ "library_id": deleted.id, "delete_data": true }),
		)
		.await
		.unwrap();
	let after = daemon.log().len();
	// The other library gets its statistics on the same beat, and only while something
	// changes. Files change in the folder that the deleted one had watched, too.
	let mut change = 0;
	until("the other library has no statistics", async || {
		change += 1;
		std::fs::write(deleted.folder.join(format!("{change}.txt")), "new").unwrap();
		client
			.call(
				Some(kept),
				"action:tags.create.input",
				json!({ "canonical_name": format!("change {change}"), "aliases": [] }),
			)
			.await
			.unwrap();
		recalculated(kept, after) >= 3
	})
	.await;

	let log = daemon.log();
	assert!(
		!log.contains("Failed to calculate library statistics"),
		"the statistics of a closed database"
	);
	let heard: Vec<_> = log[after..]
		.lines()
		.filter(|line| line.contains(&deleted.id.to_string()))
		.filter(|line| !line.contains("statistics listener stopped"))
		.collect();
	assert!(heard.is_empty(), "{heard:#?}");
	daemon.terminate();
}

/// A user deletes something and looks at the numbers, which are of before.
///
/// They come from `library.json`, as the query for them counts again by itself.
#[tokio::test(flavor = "multi_thread")]
async fn a_deletion_updates_the_statistics() {
	let temp = tempfile::tempdir().unwrap();
	let root = temp.path().canonicalize().unwrap();
	// The monitor reports a volume when its free bytes change, which starts the statistics.
	let daemon = Daemon::start(&root);
	daemon
		.client()
		.call(
			None,
			"action:config.app.update.input",
			json!({ "volume_monitoring_enabled": false }),
		)
		.await
		.unwrap();
	daemon.terminate();
	let daemon = Daemon::start_with(&root, |command| {
		command.env(
			"RUST_LOG",
			"info,wing_core::service::statistics_listener=debug",
		);
	});
	let client = daemon.client();
	let (path, id) = client.create("Counted").await.unwrap();
	let library = Library {
		id,
		path: path.to_str().unwrap().to_string(),
		folder: root.join("files"),
		slug: client.slug().await,
	};
	std::fs::create_dir(&library.folder).unwrap();
	for name in ["one.txt", "two.txt", "three.txt"] {
		std::fs::write(library.folder.join(name), name).unwrap();
	}
	let location = library.add_location(&client).await;
	let tag = client
		.call(
			Some(id),
			"action:tags.create.input",
			json!({ "canonical_name": "blue", "aliases": [] }),
		)
		.await
		.unwrap();

	let count = |what: &str| {
		let config = std::fs::read(path.join("library.json")).unwrap();
		let config: Value = serde_json::from_slice(&config).unwrap();
		config["statistics"][what].as_u64().unwrap()
	};
	until("the library was not counted", async || {
		count("total_files") == 3 && count("tag_count") == 1
	})
	.await;
	// The listener counts on until nothing changed for a while, which would hide that it
	// did not hear of a deletion.
	let is_quiet = || {
		let log = daemon.log();
		log.lines()
			.rev()
			.filter(|line| line.contains(&id.to_string()))
			.find(|line| {
				line.contains("Triggered statistics recalculation")
					|| line.contains("No changes any more")
			})
			.is_some_and(|line| line.contains("No changes any more"))
	};

	until("the statistics never end", async || is_quiet()).await;
	client
		.call(
			Some(id),
			"action:files.delete.input",
			json!({
				"targets": { "paths": [library.wing_path(&library.folder.join("one.txt"))] },
				"permanent": true,
				"recursive": true,
			}),
		)
		.await
		.unwrap();
	until("a deleted file still counts", async || {
		count("total_files") == 2
	})
	.await;

	until("the statistics never end", async || is_quiet()).await;
	std::fs::remove_file(library.folder.join("two.txt")).unwrap();
	until(
		"a file that another program deleted still counts",
		async || count("total_files") == 1,
	)
	.await;

	until("the statistics never end", async || is_quiet()).await;
	client
		.call(
			Some(id),
			"action:tags.delete.input",
			json!({ "tag_id": tag["tag_id"] }),
		)
		.await
		.unwrap();
	until("a deleted tag still counts", async || {
		count("tag_count") == 0
	})
	.await;

	until("the statistics never end", async || is_quiet()).await;
	client
		.call(
			Some(id),
			"action:locations.remove.input",
			json!({ "location_id": location["location_id"] }),
		)
		.await
		.unwrap();
	until("a removed location still counts", async || {
		count("location_count") == 0 && count("total_files") == 0
	})
	.await;
	daemon.terminate();
}

/// A daemon that dies during a backup or a restore. Its next start removes the copy.
#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_cut_backup_and_a_cut_restore_leave_nothing() {
	let temp = tempfile::tempdir().unwrap();
	let root = temp.path().canonicalize().unwrap();
	let daemon = Daemon::start(&root);
	let client = daemon.client();
	let (path, id) = client.create("Saved").await.unwrap();
	// Each file is flushed to the disk, so this takes long enough to be cut.
	let many = path.join("sidecars/many");
	std::fs::create_dir_all(&many).unwrap();
	for file in 0..500 {
		std::fs::write(many.join(format!("{file}.webp")), "x").unwrap();
	}
	let backups = root.join("backups");
	std::fs::create_dir(&backups).unwrap();
	let hidden = |folder: &Path| -> Vec<PathBuf> {
		std::fs::read_dir(folder)
			.unwrap()
			.map(|entry| entry.unwrap().path())
			.filter(|path| {
				let name = path.file_name().unwrap().to_str().unwrap();
				name.starts_with(".wing-")
			})
			.collect()
	};
	let export = |client: Client, name: &str| {
		let destination = backups.join(name);
		tokio::spawn(async move {
			client
				.call(
					Some(id),
					"action:libraries.export.input",
					json!({
						"library_id": id,
						"export_path": destination,
						"include_thumbnails": true,
						"include_previews": false,
					}),
				)
				.await
		})
	};
	let whole = export(client.clone(), "whole");
	whole.await.unwrap().unwrap();
	assert_eq!(hidden(&backups), Vec::<PathBuf>::new());

	let cut = export(client.clone(), "cut");
	daemon.freeze_when("the copied files of the backup", || {
		hidden(&backups)
			.first()
			.is_some_and(|hidden| hidden.join("sidecars/many").exists())
	});
	daemon.kill();
	cut.await.unwrap().unwrap_err();
	assert_eq!(
		hidden(&backups).len(),
		1,
		"the crash left nothing to clean up"
	);

	let daemon = Daemon::start(&root);
	let client = daemon.client();
	assert_eq!(hidden(&backups), Vec::<PathBuf>::new());
	assert!(!backups.join("cut").exists());
	assert!(client.has_open(id).await);

	// The library itself has to go first, as only one with its ID can be here.
	client
		.call(
			None,
			"action:libraries.delete.input",
			json!({ "library_id": id, "delete_data": true }),
		)
		.await
		.unwrap();
	let restore = |client: Client| {
		let backup = backups.join("whole");
		tokio::spawn(async move {
			client
				.call(
					None,
					"action:libraries.restore.input",
					json!({ "backup_path": backup }),
				)
				.await
		})
	};
	let cut = restore(client.clone());
	let libraries = path.parent().unwrap();
	daemon.freeze_when("the copied files of the library", || {
		many.exists()
			|| hidden(libraries)
				.first()
				.is_some_and(|hidden| hidden.join("sidecars/many").exists())
	});
	daemon.kill();
	cut.await.unwrap().unwrap_err();
	let daemon = Daemon::start(&root);
	assert_eq!(hidden(libraries), Vec::<PathBuf>::new());
	assert!(!path.exists(), "half of the restored library stays");
	restore(daemon.client()).await.unwrap().unwrap();
	assert!(daemon.client().has_open(id).await);
	assert_eq!(std::fs::read_dir(&many).unwrap().count(), 500);
	daemon.terminate();
}
