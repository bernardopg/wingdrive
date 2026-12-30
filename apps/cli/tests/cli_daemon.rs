#![cfg(unix)]

use std::{
	fs,
	io::Read,
	net::TcpStream,
	path::{Path, PathBuf},
	process::{Child, Command, Output, Stdio},
	thread,
	time::{Duration, Instant},
};

use wing_core::infra::daemon::address::{instance_data_dir, preferred_port, recorded_address};

/// A folder under Cargo's per-target temporary directory: on disk, not a RAM
/// `/tmp`, and the same on every machine.
fn test_tempdir() -> tempfile::TempDir {
	let base = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("cli-daemon");
	fs::create_dir_all(&base).expect("create cli-daemon tmp base");
	tempfile::Builder::new()
		.prefix("cov10-")
		.tempdir_in(&base)
		.expect("tempdir")
}
struct Daemon {
	child: Child,
	data_dir: tempfile::TempDir,
	instance: String,
	address: String,
}

impl Daemon {
	fn start() -> Self {
		let data_dir = test_tempdir();
		let instance = unique_instance();
		let base = data_dir.path().to_path_buf();
		Self::start_in(&base, instance, data_dir)
	}

	/// Starts `instance` below `base`. `data_dir` goes with the daemon.
	fn start_in(base: &Path, instance: String, data_dir: tempfile::TempDir) -> Self {
		let mut daemon = Self {
			child: spawn_daemon(base, &instance),
			data_dir,
			instance,
			address: String::new(),
		};
		daemon.address = wait_for_address(base, &daemon.instance, &mut daemon.child);
		daemon
	}

	fn data_dir(&self) -> &Path {
		self.data_dir.path()
	}

	fn run(&self, args: &[&str]) -> Output {
		let mut cmd = Command::new(env!("CARGO_BIN_EXE_wing"));
		cmd.arg("--data-dir")
			.arg(self.data_dir())
			.arg("--instance")
			.arg(&self.instance)
			.args(args);
		cmd.output().expect("run wing")
	}

	fn run_json(&self, args: &[&str]) -> (Output, serde_json::Value) {
		let mut full = vec!["--format", "json"];
		full.extend_from_slice(args);
		let out = self.run(&full);
		let stdout = String::from_utf8_lossy(&out.stdout);
		let mut values: Vec<serde_json::Value> = serde_json::Deserializer::from_str(&stdout)
			.into_iter()
			.filter_map(Result::ok)
			.collect();
		let value = if values.len() == 1 {
			values.pop().unwrap()
		} else if values.is_empty() {
			panic!(
				"json parse failed\nstdout: {}\nstderr: {}",
				stdout,
				String::from_utf8_lossy(&out.stderr)
			);
		} else {
			serde_json::Value::Array(values)
		};
		(out, value)
	}
}

impl Drop for Daemon {
	fn drop(&mut self) {
		let _ = self.child.kill();
		let _ = self.child.wait();
	}
}

/// The `wing-daemon` built next to this test.
///
/// Cargo places test binaries in `target/<profile>/deps` or, with the newer
/// build-dir layout, `target/<profile>/build/<pkg>/<hash>/out`; the daemon is in
/// `target/<profile>`. `WING_DAEMON_BIN` overrides the search.
fn daemon_bin() -> PathBuf {
	if let Ok(path) = std::env::var("WING_DAEMON_BIN") {
		return PathBuf::from(path);
	}
	let name = format!("wing-daemon{}", std::env::consts::EXE_SUFFIX);
	let exe = std::env::current_exe().expect("current exe");
	// The build cache can hold stale binaries. Prefer the daemon beside the CLI under test.
	let candidates: Vec<PathBuf> =
		std::iter::once(PathBuf::from(env!("CARGO_BIN_EXE_wing")).with_file_name(&name))
			.chain(exe.ancestors().skip(1).map(|dir| dir.join(&name)))
			.collect();
	candidates
		.iter()
		.find(|path| path.is_file())
		.cloned()
		.unwrap_or_else(|| {
			panic!(
				"wing-daemon not found next to {}; build it (cargo build -p wing-core --bin wing-daemon) or set WING_DAEMON_BIN",
				exe.display()
			)
		})
}

fn unique_instance() -> String {
	use std::sync::atomic::{AtomicU64, Ordering};
	static N: AtomicU64 = AtomicU64::new(0);
	let n = N.fetch_add(1, Ordering::Relaxed);
	format!("cov10_{}_{}_{n}", std::process::id(), n)
}

fn spawn_daemon(data_dir: &Path, instance: &str) -> Child {
	let daemon_bin = daemon_bin();
	Command::new(&daemon_bin)
		.arg("--data-dir")
		.arg(data_dir)
		.arg("--instance")
		.arg(instance)
		.stdin(Stdio::null())
		.stdout(Stdio::null())
		.stderr(Stdio::null())
		.spawn()
		.unwrap_or_else(|e| panic!("spawn {}: {e}", daemon_bin.display()))
}

/// Waits until the daemon has recorded its port and listens there.
fn wait_for_address(data_dir: &Path, instance: &str, child: &mut Child) -> String {
	let data_dir = instance_data_dir(data_dir, Some(instance));
	let deadline = Instant::now() + Duration::from_secs(30);
	while Instant::now() < deadline {
		if let Some(status) = child.try_wait().expect("try_wait") {
			panic!("daemon exited early: {status}");
		}
		if let Some(address) = recorded_address(&data_dir) {
			if TcpStream::connect(&address).is_ok() {
				return address;
			}
		}
		thread::sleep(Duration::from_millis(50));
	}
	panic!(
		"the daemon in {} did not listen within 30s",
		data_dir.display()
	);
}

fn assert_success(out: &Output) -> String {
	assert!(
		out.status.success(),
		"status: {:?}\nstdout: {}\nstderr: {}",
		out.status.code(),
		String::from_utf8_lossy(&out.stdout),
		String::from_utf8_lossy(&out.stderr)
	);
	String::from_utf8_lossy(&out.stdout).into_owned()
}

fn assert_failure(out: &Output) -> String {
	assert!(
		!out.status.success(),
		"expected failure, got success\nstdout: {}\nstderr: {}",
		String::from_utf8_lossy(&out.stdout),
		String::from_utf8_lossy(&out.stderr)
	);
	String::from_utf8_lossy(&out.stderr).into_owned()
}

fn create_library(daemon: &Daemon, name: &str) -> String {
	let out = daemon.run(&["library", "create", name]);
	let stdout = assert_success(&out);
	// Output contains "Created library <name> with ID <uuid> ..."
	for token in stdout.split_whitespace() {
		if uuid::Uuid::parse_str(token).is_ok() {
			return token.to_string();
		}
	}
	panic!("no library uuid in output: {stdout}");
}

fn add_location(daemon: &Daemon, path: &Path) -> String {
	let out = daemon.run(&["location", "add", path.to_str().unwrap()]);
	let stdout = assert_success(&out);
	for token in stdout.split_whitespace() {
		if uuid::Uuid::parse_str(token).is_ok() {
			return token.to_string();
		}
	}
	panic!("no location uuid in output: {stdout}");
}

fn wait_for_job(daemon: &Daemon, job_id: &str) {
	let deadline = Instant::now() + Duration::from_secs(60);
	while Instant::now() < deadline {
		let out = daemon.run(&["--format", "json", "job", "info", job_id]);
		if out.status.success() {
			let value: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap_or_default();
			let status = value
				.get("status")
				.or_else(|| value.get("job").and_then(|j| j.get("status")))
				.and_then(|s| s.as_str())
				.unwrap_or("");
			match status {
				"Completed" | "completed" => return,
				"Failed" | "failed" | "Cancelled" | "cancelled" => {
					panic!("job {job_id} ended with status {status}: {value}");
				}
				_ => {}
			}
		}
		thread::sleep(Duration::from_millis(100));
	}
	panic!("job {job_id} did not complete within 60s");
}

fn extract_job_id(text: &str) -> Option<String> {
	for token in text.split_whitespace() {
		let cleaned = token.trim_matches(|c: char| !c.is_alphanumeric() && c != '-');
		if uuid::Uuid::parse_str(cleaned).is_ok() {
			return Some(cleaned.to_string());
		}
	}
	None
}

#[test]
fn daemon_isolated_library_location_file_flow() {
	let daemon = Daemon::start();
	let lib_id = create_library(&daemon, "cov10-lib");

	let (out, json) = daemon.run_json(&["library", "list"]);
	assert_success(&out);
	assert!(json.as_array().unwrap().iter().any(|l| l["id"] == lib_id));

	let status = daemon.run(&["status"]);
	let status_text = assert_success(&status);
	assert!(!status_text.is_empty());

	let workspace = test_tempdir();
	let root = workspace.path().join("root");
	fs::create_dir(&root).unwrap();
	fs::write(root.join("a.txt"), "alpha").unwrap();
	let _loc_id = add_location(&daemon, &root);

	// mkdir
	let mkdir_out = daemon.run(&["file", "mkdir", root.to_str().unwrap(), "sub"]);
	let mkdir_text = assert_success(&mkdir_out);
	assert!(mkdir_text.to_lowercase().contains("created") || mkdir_text.contains("sub"));
	assert!(root.join("sub").is_dir());

	// mkdir error: existing
	let mkdir_err = daemon.run(&["file", "mkdir", root.to_str().unwrap(), "sub"]);
	assert!(!mkdir_err.status.success());

	// copy
	let dest = root.join("sub").join("a-copy.txt");
	let copy_out = daemon.run(&[
		"file",
		"copy",
		root.join("a.txt").to_str().unwrap(),
		"--destination",
		dest.to_str().unwrap(),
	]);
	let copy_text = assert_success(&copy_out);
	if let Some(job_id) = extract_job_id(&copy_text) {
		wait_for_job(&daemon, &job_id);
	}
	assert_eq!(fs::read_to_string(&dest).unwrap(), "alpha");

	// file list
	let list_out = daemon.run(&["file", "list", root.to_str().unwrap()]);
	let list_text = assert_success(&list_out);
	assert!(list_text.contains("a.txt"), "list: {list_text}");

	// file info
	let info_out = daemon.run(&["file", "info", root.join("a.txt").to_str().unwrap()]);
	let info_text = assert_success(&info_out);
	assert!(
		info_text.contains("a.txt") || info_text.to_lowercase().contains("file"),
		"info: {info_text}"
	);

	// search (may return empty if indexing hasn't completed, but command must work)
	let (search_out, search_json) = daemon.run_json(&["search", "files", "a.txt"]);
	assert_success(&search_out);
	assert!(
		search_json.get("results").is_some() || search_json.get("total_found").is_some(),
		"search: {search_json}"
	);

	// copy error: missing source
	let bad_copy = daemon.run(&[
		"file",
		"copy",
		root.join("missing.txt").to_str().unwrap(),
		"--destination",
		root.join("sub/missing-copy.txt").to_str().unwrap(),
	]);
	// may fail immediately or as failed job; accept either
	if bad_copy.status.success() {
		let text = String::from_utf8_lossy(&bad_copy.stdout);
		if let Some(job_id) = extract_job_id(&text) {
			let deadline = Instant::now() + Duration::from_secs(30);
			let mut failed = false;
			while Instant::now() < deadline {
				let out = daemon.run(&["--format", "json", "job", "info", &job_id]);
				if out.status.success() {
					let v: serde_json::Value =
						serde_json::from_slice(&out.stdout).unwrap_or_default();
					let status = v
						.get("status")
						.or_else(|| v.get("job").and_then(|j| j.get("status")))
						.and_then(|s| s.as_str())
						.unwrap_or("");
					if matches!(status, "Failed" | "failed") {
						failed = true;
						break;
					}
					if matches!(status, "Completed" | "completed") {
						break;
					}
				}
				thread::sleep(Duration::from_millis(100));
			}
			assert!(failed, "expected copy of missing source to fail");
		} else {
			panic!("copy missing source succeeded unexpectedly: {text}");
		}
	}

	// rename
	let rename_out = daemon.run(&["file", "rename", dest.to_str().unwrap(), "b.txt"]);
	let rename_text = assert_success(&rename_out);
	if let Some(job_id) = extract_job_id(&rename_text) {
		wait_for_job(&daemon, &job_id);
	}
	assert!(!dest.exists());
	assert_eq!(fs::read_to_string(root.join("sub/b.txt")).unwrap(), "alpha");

	// rename error: missing target
	let rename_err = daemon.run(&[
		"file",
		"rename",
		root.join("sub/nope.txt").to_str().unwrap(),
		"nope2.txt",
	]);
	if rename_err.status.success() {
		let text = String::from_utf8_lossy(&rename_err.stdout);
		if let Some(job_id) = extract_job_id(&text) {
			let deadline = Instant::now() + Duration::from_secs(30);
			let mut failed = false;
			while Instant::now() < deadline {
				let out = daemon.run(&["--format", "json", "job", "info", &job_id]);
				if out.status.success() {
					let v: serde_json::Value =
						serde_json::from_slice(&out.stdout).unwrap_or_default();
					let status = v
						.get("status")
						.or_else(|| v.get("job").and_then(|j| j.get("status")))
						.and_then(|s| s.as_str())
						.unwrap_or("");
					if matches!(status, "Failed" | "failed") {
						failed = true;
						break;
					}
					if matches!(status, "Completed" | "completed") {
						break;
					}
				}
				thread::sleep(Duration::from_millis(100));
			}
			assert!(failed, "expected rename of missing file to fail");
		}
	} else {
		assert_failure(&rename_err);
	}

	// move (copy --move-files)
	let move_dest = root.join("moved.txt");
	let move_out = daemon.run(&[
		"file",
		"copy",
		root.join("sub/b.txt").to_str().unwrap(),
		"--destination",
		move_dest.to_str().unwrap(),
		"--move-files",
	]);
	let move_text = assert_success(&move_out);
	if let Some(job_id) = extract_job_id(&move_text) {
		wait_for_job(&daemon, &job_id);
	}
	assert_eq!(fs::read_to_string(&move_dest).unwrap(), "alpha");
	assert!(!root.join("sub/b.txt").exists());

	// move error: missing source
	let bad_move = daemon.run(&[
		"file",
		"copy",
		root.join("sub/gone.txt").to_str().unwrap(),
		"--destination",
		root.join("gone2.txt").to_str().unwrap(),
		"--move-files",
	]);
	if bad_move.status.success() {
		let text = String::from_utf8_lossy(&bad_move.stdout);
		if let Some(job_id) = extract_job_id(&text) {
			let deadline = Instant::now() + Duration::from_secs(30);
			let mut failed = false;
			while Instant::now() < deadline {
				let out = daemon.run(&["--format", "json", "job", "info", &job_id]);
				if out.status.success() {
					let v: serde_json::Value =
						serde_json::from_slice(&out.stdout).unwrap_or_default();
					let status = v
						.get("status")
						.or_else(|| v.get("job").and_then(|j| j.get("status")))
						.and_then(|s| s.as_str())
						.unwrap_or("");
					if matches!(status, "Failed" | "failed") {
						failed = true;
						break;
					}
					if matches!(status, "Completed" | "completed") {
						break;
					}
				}
				thread::sleep(Duration::from_millis(100));
			}
			assert!(failed, "expected move of missing source to fail");
		}
	}

	// delete (trash by default) - needs -y? permanent needs confirm; default is trash, no confirm
	let delete_out = daemon.run(&["file", "delete", move_dest.to_str().unwrap()]);
	let delete_text = assert_success(&delete_out);
	if let Some(job_id) = extract_job_id(&delete_text) {
		wait_for_job(&daemon, &job_id);
	}
	assert!(!move_dest.exists());

	// delete error: missing path with permanent + yes
	let delete_err = daemon.run(&[
		"file",
		"delete",
		root.join("already-gone.txt").to_str().unwrap(),
		"--permanent",
		"-y",
	]);
	if delete_err.status.success() {
		let text = String::from_utf8_lossy(&delete_err.stdout);
		if let Some(job_id) = extract_job_id(&text) {
			let deadline = Instant::now() + Duration::from_secs(30);
			let mut failed = false;
			while Instant::now() < deadline {
				let out = daemon.run(&["--format", "json", "job", "info", &job_id]);
				if out.status.success() {
					let v: serde_json::Value =
						serde_json::from_slice(&out.stdout).unwrap_or_default();
					let status = v
						.get("status")
						.or_else(|| v.get("job").and_then(|j| j.get("status")))
						.and_then(|s| s.as_str())
						.unwrap_or("");
					if matches!(status, "Failed" | "failed") {
						failed = true;
						break;
					}
					if matches!(status, "Completed" | "completed") {
						break;
					}
				}
				thread::sleep(Duration::from_millis(100));
			}
			assert!(
				failed,
				"expected delete of missing file to fail, job {job_id}"
			);
		} else {
			// No job id - command itself should have signaled error in output
			assert!(
				text.to_lowercase().contains("error") || text.to_lowercase().contains("fail"),
				"expected delete failure signal: {text}"
			);
		}
	} else {
		assert_failure(&delete_err);
	}
}

#[test]
fn daemon_unavailable_reports_error() {
	let dir = test_tempdir();
	// use an instance name that is unlikely to have a daemon; don't start one
	let instance = unique_instance();
	let out = Command::new(env!("CARGO_BIN_EXE_wing"))
		.arg("--data-dir")
		.arg(dir.path())
		.arg("--instance")
		.arg(&instance)
		.args(["library", "list"])
		.output()
		.unwrap();
	assert!(!out.status.success());
	let stderr = String::from_utf8_lossy(&out.stderr);
	assert!(!stderr.trim().is_empty(), "stderr should explain failure");
}

#[test]
fn missing_library_reports_error() {
	let daemon = Daemon::start();
	// Querying a nonexistent library should fail with a clear error.
	let out = daemon.run(&["library", "info", "00000000-0000-0000-0000-000000000001"]);
	assert!(
		!out.status.success(),
		"stdout: {}\nstderr: {}",
		String::from_utf8_lossy(&out.stdout),
		String::from_utf8_lossy(&out.stderr)
	);
	let stderr = String::from_utf8_lossy(&out.stderr).to_lowercase();
	let stdout = String::from_utf8_lossy(&out.stdout).to_lowercase();
	assert!(
		stderr.contains("library") || stderr.contains("not found") || stdout.contains("not found"),
		"stderr: {}\nstdout: {}",
		String::from_utf8_lossy(&out.stderr),
		String::from_utf8_lossy(&out.stdout)
	);
}

#[test]
fn status_and_job_json_work_with_isolated_daemon() {
	let daemon = Daemon::start();
	let _lib_id = create_library(&daemon, "cov10-status");
	let status = daemon.run(&["status"]);
	assert_success(&status);

	let (out, json) = daemon.run_json(&["job", "list"]);
	assert_success(&out);
	assert!(json.is_array() || json.get("jobs").is_some());
}

/// What `docker exec <container> wing` relies on: the server's daemon has its
/// own port, and the container's environment names it.
#[test]
fn the_environment_names_the_port_of_the_default_daemon() {
	let daemon = Daemon::start();
	let elsewhere = test_tempdir();
	let run = |port: &str| {
		Command::new(env!("CARGO_BIN_EXE_wing"))
			.arg("--data-dir")
			.arg(elsewhere.path())
			.args(["--format", "json", "status"])
			.env("WING_DAEMON_PORT", port)
			.output()
			.expect("run wing")
	};
	let port = daemon.address.rsplit_once(':').unwrap().1;
	let status = assert_success(&run(port));
	assert!(status.contains("device_info"), "{status}");
	let error = assert_failure(&run("no-port"));
	assert!(error.contains("WING_DAEMON_PORT"), "{error}");
}

#[test]
fn daemon_timeout_reports_error() {
	use std::net::TcpListener;
	let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
	let port = listener.local_addr().unwrap().port();
	listener.set_nonblocking(false).ok();
	let dir = test_tempdir();
	let handle = std::thread::spawn(move || {
		if let Ok((mut stream, _)) = listener.accept() {
			let mut buf = [0u8; 1024];
			let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
			let _ = stream.read(&mut buf);
			// drop without responding - CLI should report error
			thread::sleep(Duration::from_millis(200));
		}
	});
	let out = Command::new(env!("CARGO_BIN_EXE_wing"))
		.arg("--data-dir")
		.arg(dir.path())
		.args(["library", "list"])
		.env("WING_DAEMON_PORT", port.to_string())
		.output()
		.unwrap();
	assert!(!out.status.success());
	let stderr = String::from_utf8_lossy(&out.stderr);
	assert!(
		!stderr.trim().is_empty(),
		"timeout should report error: {stderr}"
	);
	let _ = handle.join();
}

/// Runs `wing --format json <args>` and parses stdout as exactly one JSON
/// document, as a script piping it to `jq` would.
fn strict_json(daemon: &Daemon, args: &[&str]) -> serde_json::Value {
	let mut full = vec!["--format", "json"];
	full.extend_from_slice(args);
	let out = daemon.run(&full);
	let stdout = assert_success(&out);
	serde_json::from_str(&stdout).unwrap_or_else(|e| {
		panic!(
			"`wing {}` is not one JSON document: {e}\nstdout: {stdout}",
			args.join(" ")
		)
	})
}

#[test]
fn read_commands_print_one_json_document() {
	let daemon = Daemon::start();
	let lib_id = create_library(&daemon, "cov10-json");
	let folder = daemon.data_dir().join("json-location");
	fs::create_dir_all(&folder).unwrap();
	fs::write(folder.join("notes.txt"), "hello").unwrap();
	add_location(&daemon, &folder);

	let libraries = strict_json(&daemon, &["library", "list"]);
	assert!(
		libraries
			.as_array()
			.expect("library list is an array")
			.iter()
			.any(|lib| lib["id"] == lib_id.as_str() && lib["name"] == "cov10-json"),
		"{libraries}"
	);

	let locations = strict_json(&daemon, &["location", "list"]);
	let folder_text = folder.to_string_lossy();
	assert!(
		locations["locations"]
			.as_array()
			.expect("locations array")
			.iter()
			.any(|location| location.to_string().contains(folder_text.as_ref())),
		"{locations}"
	);

	// One document even with several libraries, and no job listed twice.
	let jobs = strict_json(&daemon, &["job", "list"]);
	let ids: Vec<&str> = jobs["jobs"]
		.as_array()
		.expect("jobs array")
		.iter()
		.map(|job| job["id"].as_str().expect("job id"))
		.collect();
	let mut unique = ids.clone();
	unique.sort_unstable();
	unique.dedup();
	assert_eq!(ids.len(), unique.len(), "duplicate jobs: {jobs}");

	let volumes = strict_json(&daemon, &["volume", "list"]);
	assert!(volumes["volumes"].is_array(), "{volumes}");

	let wings = strict_json(&daemon, &["wings", "list"]);
	assert!(wings["wings"].is_array(), "{wings}");

	assert!(strict_json(&daemon, &["sync", "metrics"]).is_object());

	for args in [
		&["status"][..],
		&["devices", "list"],
		&["library", "info"],
		&["network", "status"],
		&["network", "devices"],
		&["redundancy", "summary"],
		&["redundancy", "runs"],
		&["integrations", "list"],
		&["search", "files", "notes"],
	] {
		strict_json(&daemon, args);
	}
}

#[test]
fn added_operations_work_against_isolated_daemon() {
	let daemon = Daemon::start();
	let lib_id = create_library(&daemon, "cov10-ops");

	assert_success(&daemon.run(&["library", "rename", "cov10-renamed"]));
	let libraries = strict_json(&daemon, &["library", "list"]);
	assert!(
		libraries
			.as_array()
			.unwrap()
			.iter()
			.any(|lib| lib["id"] == lib_id.as_str() && lib["name"] == "cov10-renamed"),
		"{libraries}"
	);

	let renamed = strict_json(&daemon, &["devices", "rename", "cov10-device"]);
	assert_eq!(renamed["name"], "cov10-device");

	assert_success(&daemon.run(&["library", "config", "set", "--no-hidden", "true"]));
	let config = strict_json(&daemon, &["library", "config", "show"]);
	assert_eq!(config["indexer"]["no_hidden"], true, "{config}");

	assert_success(&daemon.run(&["settings", "set", "--theme", "dark"]));
	let settings = strict_json(&daemon, &["settings", "show"]);
	assert_eq!(settings["preferences"]["theme"], "dark", "{settings}");

	let tag = strict_json(&daemon, &["tag", "create", "cov10-tag"]);
	let tag_id = tag["tag_id"].as_str().expect("tag id").to_string();
	let shown = strict_json(&daemon, &["tag", "show", &tag_id]);
	assert_eq!(shown["tag"]["canonical_name"], "cov10-tag", "{shown}");
	for args in [
		&["tag", "children", tag_id.as_str()][..],
		&["tag", "ancestors", tag_id.as_str()],
		&["tag", "files", tag_id.as_str()],
	] {
		strict_json(&daemon, args);
	}
	let deleted = strict_json(&daemon, &["tag", "delete", &tag_id, "-y"]);
	assert_eq!(deleted["deleted"], true, "{deleted}");

	let left = daemon.data_dir().join("cov10-left");
	let right = daemon.data_dir().join("cov10-right");
	fs::create_dir_all(&left).unwrap();
	fs::create_dir_all(&right).unwrap();
	fs::write(left.join("only-left.txt"), "a").unwrap();
	let created = strict_json(
		&daemon,
		&["file", "touch", left.join("new.txt").to_str().unwrap()],
	);
	assert!(created["path"].to_string().contains("new.txt"), "{created}");
	assert!(left.join("new.txt").exists());
	let compared = strict_json(
		&daemon,
		&[
			"file",
			"compare",
			left.to_str().unwrap(),
			right.to_str().unwrap(),
		],
	);
	assert!(
		compared["entries"].to_string().contains("only-left.txt"),
		"{compared}"
	);
	#[cfg(unix)]
	{
		use std::os::unix::fs::PermissionsExt;
		let target = left.join("only-left.txt");
		assert_success(&daemon.run(&["file", "chmod", "600", target.to_str().unwrap()]));
		let mode = fs::metadata(&target).unwrap().permissions().mode();
		assert_eq!(mode & 0o777, 0o600);
		let perms = strict_json(&daemon, &["file", "perms", target.to_str().unwrap()]);
		assert_eq!(perms["mode"].as_u64().unwrap() & 0o777, 0o600, "{perms}");
	}

	for args in [
		&["trash", "list"][..],
		&["location", "suggested"],
		&["file", "kinds"],
		&["file", "templates"],
		&["job", "active"],
		&["sync", "activity"],
		&["events", "kinds"],
		&["media", "models", "list"],
		&["sources", "list"],
		&["sources", "adapters"],
		&["volume", "list", "--all"],
	] {
		strict_json(&daemon, args);
	}
}

#[test]
fn mirror_review_cancellation_and_configuration_preserve_both_roots() {
	let daemon = Daemon::start();
	create_library(&daemon, "mirror-review");
	let workspace = test_tempdir();
	let source = workspace.path().join("source");
	let target = workspace.path().join("target");
	for root in [&source, &target] {
		fs::create_dir(root).unwrap();
		fs::write(
			root.join("note.txt"),
			root.file_name().unwrap().as_encoded_bytes(),
		)
		.unwrap();
		add_location(&daemon, root);
	}
	let mirror = |args: &[&str]| {
		let mut command = vec!["sync", "mirror"];
		command.extend_from_slice(args);
		strict_json(&daemon, &command)["mirrors"].clone()
	};
	assert_eq!(mirror(&["status"]), serde_json::json!([]));
	let deadline = Instant::now() + Duration::from_secs(40);
	let created = loop {
		let output = daemon.run(&[
			"--format",
			"json",
			"sync",
			"mirror",
			"create",
			source.to_str().unwrap(),
			target.to_str().unwrap(),
		]);
		if output.status.success() {
			break serde_json::from_slice::<serde_json::Value>(&output.stdout).unwrap();
		}
		assert!(
			Instant::now() < deadline
				&& String::from_utf8_lossy(&output.stderr).contains("completed local index"),
			"{output:?}"
		);
		thread::sleep(Duration::from_millis(200));
	};
	let id = created["mirrors"][0]["id"].as_str().unwrap();
	assert_eq!(mirror(&["disable", id])[0]["enabled"], false);
	assert_eq!(mirror(&["enable", id])[0]["enabled"], true);
	assert_eq!(mirror(&["edit", id, "true"])[0]["use_index_rules"], true);
	assert_eq!(mirror(&["schedule", id, "0"])[0]["policy"]["minutes"], 0);
	let planned = mirror(&["plan", id]);
	let plan = planned[0]["plan"].as_str().unwrap();
	assert!(mirror(&["cancel", id, plan])[0]["plan"].is_null());
	assert_failure(&daemon.run(&["sync", "mirror", "confirm", id, plan]));
	assert_failure(&daemon.run(&["sync", "mirror", "recover", id]));
	assert_eq!(mirror(&["remove", id]), serde_json::json!([]));
	assert_eq!(fs::read(source.join("note.txt")).unwrap(), b"source");
	assert_eq!(fs::read(target.join("note.txt")).unwrap(), b"target");
}

#[test]
fn background_search_survives_client_exit_and_rejects_late_cancellation() {
	let daemon = Daemon::start();
	create_library(&daemon, "background-search");
	let receipt = strict_json(&daemon, &["search", "files", "absent.txt", "--background"]);
	let id = receipt["query_id"].as_str().unwrap();
	let result = strict_json(&daemon, &["search", "results", id, "--wait"]);
	assert_eq!(result["phase"], "Complete", "{result}");
	assert_eq!(result["output"]["files"], serde_json::json!([]));
	let text = assert_success(&daemon.run(&["search", "results", id]));
	assert!(text.contains(id) && text.contains("Complete"), "{text}");
	let text = assert_success(&daemon.run(&["search", "cancel", id]));
	assert!(text.contains("no longer active"), "{text}");
	assert_eq!(
		strict_json(&daemon, &["search", "cancel", id])["cancelled"],
		false
	);
}

/// Asks `question` until it has an answer.
fn until<T>(what: &str, mut question: impl FnMut() -> Option<T>) -> T {
	let deadline = Instant::now() + Duration::from_secs(60);
	loop {
		if let Some(answer) = question() {
			return answer;
		}
		assert!(Instant::now() < deadline, "timed out: {what}");
		thread::sleep(Duration::from_millis(100));
	}
}

impl Daemon {
	fn wingdrop(&self, args: &[&str]) -> serde_json::Value {
		let args: Vec<_> = ["network", "wingdrop"]
			.iter()
			.chain(args)
			.copied()
			.collect();
		let (out, value) = self.run_json(&args);
		assert_success(&out);
		value
	}

	/// The ID of the offer that waits for an answer here.
	fn offered(&self) -> String {
		until("an offer", || {
			let pending = self.wingdrop(&["pending"]);
			pending[0]["id"].as_str().map(str::to_string)
		})
	}

	fn nothing_offered(&self) {
		until("no offer", || {
			(self.wingdrop(&["pending"]) == serde_json::json!([])).then_some(())
		});
	}

	/// Starts a command that waits for the end of a drop.
	fn start_send(&self, device: &str, path: &Path, options: &[&str]) -> Child {
		Command::new(env!("CARGO_BIN_EXE_wing"))
			.arg("--data-dir")
			.arg(self.data_dir())
			.args(["--instance", &self.instance, "--format", "json"])
			.args(["network", "wingdrop", "send", device])
			.arg(path)
			.arg("--wait")
			.args(options)
			.stdin(Stdio::null())
			.stdout(Stdio::piped())
			.stderr(Stdio::piped())
			.spawn()
			.expect("run wing")
	}
}

/// How a waiting command ended: its exit code, the drop on stdout, and stderr.
fn ending(child: Child) -> (Option<i32>, serde_json::Value, String) {
	let out = child.wait_with_output().unwrap();
	let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
	let drop = serde_json::from_slice(&out.stdout)
		.unwrap_or_else(|error| panic!("{error}: {:?}\n{stderr}", out.stdout));
	(out.status.code(), drop, stderr)
}

fn signal(child: &Child, name: &str) {
	let sent = Command::new("kill")
		.args([name, &child.id().to_string()])
		.status()
		.unwrap();
	assert!(sent.success());
}

#[test]
fn a_script_sends_a_drop_and_reads_how_it_ended() {
	let (alice, bob) = (Daemon::start(), Daemon::start());
	create_library(&alice, "drops");
	let folder = test_tempdir();
	let (inbox, blocked) = (folder.path().join("inbox"), folder.path().join("blocked"));
	fs::write(&blocked, "").unwrap();
	let receive_in = |folder: &Path| {
		let folder = folder.to_str().unwrap();
		assert_success(&bob.run(&["settings", "set", "--wingdrop-destination", folder]));
	};
	receive_in(&inbox);
	let file = folder.path().join("report.txt");
	fs::write(&file, "report").unwrap();

	let code = until("a pairing code", || {
		let out = bob.run(&["--format", "json", "network", "pair", "generate"]);
		let code: serde_json::Value = serde_json::from_slice(&out.stdout).ok()?;
		code["qr_json"].as_str().map(str::to_string)
	});
	assert_success(&alice.run(&["network", "pair", "join", &code]));
	let peer = until("a connected device", || {
		let peer = alice.wingdrop(&["peers"])[0].clone();
		(peer["is_connected"] == true).then_some(peer)
	});
	let (id, name) = (
		peer["device_id"].as_str().unwrap(),
		peer["device_name"].as_str().unwrap(),
	);

	// By name, into a folder named with the answer. One that is in the way of a
	// file is refused, and the offer still waits.
	let waiting = alice.start_send(name, &file, &["--timeout", "2m"]);
	let drop_id = bob.offered();
	let refused = bob.run(&[
		"network",
		"wingdrop",
		"accept",
		&drop_id,
		"--to",
		blocked.to_str().unwrap(),
	]);
	assert_eq!(refused.status.code(), Some(1));
	assert!(assert_failure(&refused).contains("not a folder this device can write to"));
	assert_eq!(bob.offered(), drop_id);
	let chosen = folder.path().join("chosen/today");
	let answer = bob.wingdrop(&["accept", &drop_id, "--to", chosen.to_str().unwrap()]);
	let there = chosen.join("report.txt");
	assert_eq!(
		answer["destinations"],
		serde_json::json!([there.to_str().unwrap()])
	);
	let (code, drop, progress) = ending(waiting);
	assert_eq!((code, &drop["state"]), (Some(0), &"completed".into()));
	assert_eq!(drop["drop_id"], drop_id.as_str());
	assert!(progress.contains("Waiting for an answer on"), "{progress}");
	assert_eq!(fs::read_to_string(there).unwrap(), "report");
	assert!(!inbox.exists());

	let waiting = alice.start_send(id, &file, &[]);
	bob.wingdrop(&["decline", &bob.offered()]);
	let (code, drop, _) = ending(waiting);
	assert_eq!((code, &drop["state"]), (Some(3), &"declined".into()));

	let waiting = alice.start_send(id, &file, &[]);
	bob.wingdrop(&["cancel", &bob.offered()]);
	let (code, drop, _) = ending(waiting);
	assert_eq!((code, &drop["state"]), (Some(5), &"cancelled".into()));
	assert_eq!(drop["cause"], "receiver_cancelled");

	receive_in(&blocked);
	let (code, drop, _) = ending(alice.start_send(id, &file, &[]));
	assert_eq!((code, &drop["cause"]), (Some(6), &"not_writable".into()));
	receive_in(&inbox);

	// Whoever stops waiting hears that the drop goes on, and it does.
	let waiting = alice.start_send(id, &file, &[]);
	let drop_id = bob.offered();
	signal(&waiting, "-INT");
	let (code, drop, message) = ending(waiting);
	assert_eq!((code, &drop["state"]), (Some(130), &"waiting".into()));
	assert!(
		message.contains("The drop goes on in the daemon"),
		"{message}"
	);
	assert_eq!(bob.offered(), drop_id);
	let going_on = alice.wingdrop(&["list", "--active"]);
	assert_eq!(going_on["outgoing"][0]["drop_id"], drop_id.as_str());
	assert_eq!(
		alice.wingdrop(&["cancel", &drop_id]),
		serde_json::json!({"cancelled": true})
	);
	bob.nothing_offered();

	let waiting = alice.start_send(id, &file, &["--cancel-on-interrupt"]);
	bob.offered();
	signal(&waiting, "-TERM");
	let (code, drop, message) = ending(waiting);
	assert_eq!(
		(code, &drop["cause"]),
		(Some(143), &"sender_cancelled".into())
	);
	assert!(message.contains("The drop was stopped, too"), "{message}");
	bob.nothing_offered();

	let waiting = alice.start_send(id, &file, &["--timeout", "3s", "--cancel-on-interrupt"]);
	let (code, drop, _) = ending(waiting);
	assert_eq!((code, &drop["state"]), (Some(7), &"cancelled".into()));
	bob.nothing_offered();

	// Without a prompt, once the other device is trusted there.
	let sender = bob.wingdrop(&["peers"])[0]["device_id"].clone();
	let sender = sender.as_str().unwrap();
	let asked = bob.run(&["network", "wingdrop", "trust", sender]);
	assert!(assert_failure(&asked).contains("Add `--yes` to agree."));
	assert_eq!(bob.wingdrop(&["trusted"]), serde_json::json!([]));
	bob.wingdrop(&["trust", sender, "--yes"]);
	assert_eq!(bob.wingdrop(&["trusted"])[0]["device_id"], sender);
	let (code, ..) = ending(alice.start_send(id, &file, &[]));
	assert_eq!(code, Some(0));
	assert_eq!(
		fs::read_to_string(inbox.join("report.txt")).unwrap(),
		"report"
	);

	// Every drop that ended is in the list, newest first.
	let listed = alice.wingdrop(&["list"]);
	let results: Vec<_> = listed["ended"]
		.as_array()
		.unwrap()
		.iter()
		.map(|entry| entry["result"].as_str().unwrap())
		.collect();
	assert_eq!(
		results,
		[
			"completed",
			"cancelled",
			"cancelled",
			"cancelled",
			"failed",
			"cancelled",
			"declined",
			"completed"
		]
	);
}

/// The port that both names stand for goes to the daemon that starts first. `wing` used to talk
/// to that one for either name, and the second daemon could not start.
#[test]
fn instances_with_the_same_letters_have_a_daemon_each() {
	let data_dir = test_tempdir();
	let number = std::process::id();
	let (dev, ved) = (format!("dev{number}"), format!("ved{number}"));
	assert_eq!(preferred_port(&dev), preferred_port(&ved));
	let wing = |instance: &str, args: &[&str]| {
		Command::new(env!("CARGO_BIN_EXE_wing"))
			.arg("--data-dir")
			.arg(data_dir.path())
			.args(["--instance", instance, "--format", "json"])
			.args(args)
			.output()
			.expect("run wing")
	};
	let running =
		|instance: &str| Daemon::start_in(data_dir.path(), instance.to_string(), test_tempdir());
	// Every data folder has a random device ID, which its daemon reports.
	let reaches_its_daemon = |instance: &str| {
		let status = assert_success(&wing(instance, &["status"]));
		let status: serde_json::Value = serde_json::from_str(&status).unwrap();
		let folder = instance_data_dir(data_dir.path(), Some(instance));
		let config = fs::read(folder.join("device.json")).unwrap();
		let config: serde_json::Value = serde_json::from_slice(&config).unwrap();
		config["id"].is_string() && status["device_info"]["id"] == config["id"]
	};

	let first = running(&dev);
	let error = assert_failure(&wing(&ved, &["status"]));
	assert!(error.contains("daemon is not running"), "{error}");

	let second = running(&ved);
	assert_ne!(first.address, second.address);
	assert!(reaches_its_daemon(&dev));
	assert!(reaches_its_daemon(&ved));

	// A killed daemon leaves its port in the record, and the other one must not answer for it.
	drop(first);
	let error = assert_failure(&wing(&dev, &["status"]));
	assert!(error.contains("daemon is not running"), "{error}");
	assert!(reaches_its_daemon(&ved));

	assert_success(&wing(&ved, &["stop"]));
	drop(second);
}

/// `wing location list` prints `local://<device>/<path>`, and the other commands take that form.
#[test]
fn both_forms_of_a_path_name_the_same_file() {
	let daemon = Daemon::start();
	create_library(&daemon, "cov10-paths");
	let folder = daemon.data_dir().join("wb fat").join("wt");
	fs::create_dir_all(&folder).unwrap();
	fs::write(folder.join("notes.txt"), "hello").unwrap();
	add_location(&daemon, &folder);

	let list = assert_success(&daemon.run(&["location", "list"]));
	// "- <id> <address>", and the folder's name has a space.
	let line = list.lines().find(|line| line.ends_with("wt"));
	let address = line.and_then(|line| line.splitn(3, ' ').nth(2)).unwrap();
	assert!(address.starts_with("local://"), "{list}");

	let deadline = Instant::now() + Duration::from_secs(60);
	let plain = loop {
		let path = folder.join("notes.txt");
		let info = strict_json(&daemon, &["file", "info", path.to_str().unwrap()]);
		if info["content_identity"].is_object() {
			break info;
		}
		assert!(Instant::now() < deadline, "never indexed: {info}");
		thread::sleep(Duration::from_millis(100));
	};
	for (address, expected) in [
		(format!("{address}/notes.txt"), "notes"),
		(address.to_string(), "wt"),
	] {
		let info = strict_json(&daemon, &["file", "info", &address]);
		assert_eq!(info["name"], expected, "{address}: {info}");
		if expected == "notes" {
			assert_eq!(info, plain);
		}
	}
	let text = assert_success(&daemon.run(&["file", "info", "local://elsewhere/nowhere"]));
	assert!(text.contains("not indexed"), "{text}");
}

/// An empty name is what a form sends that was left empty.
#[test]
fn a_location_without_a_name_has_the_name_of_its_folder() {
	let daemon = Daemon::start();
	create_library(&daemon, "cov10-names");
	for (folder, name) in [("wt", None), ("empty", Some("")), ("named", Some("Photos"))] {
		let path = daemon.data_dir().join("mnt").join(folder);
		fs::create_dir_all(&path).unwrap();
		let mut args = vec!["location", "add", path.to_str().unwrap()];
		if let Some(name) = name {
			args.extend(["--name", name]);
		}
		assert_success(&daemon.run(&args));
		let locations = strict_json(&daemon, &["location", "list"]);
		let added = locations["locations"]
			.as_array()
			.unwrap()
			.iter()
			.find(|location| location["wing_path"]["Physical"]["path"] == path.to_str().unwrap())
			.unwrap_or_else(|| panic!("no {folder} in {locations}"));
		let expected = name.filter(|name| !name.is_empty()).unwrap_or(folder);
		assert_eq!(added["name"], expected, "{added}");
	}
}

/// `wing` in `folder`, for the daemon of `instance` below `base`. Nobody is asked to confirm.
fn wing_in(folder: &Path, base: &Path, instance: Option<&str>, args: &[&str]) -> Output {
	let mut command = Command::new(env!("CARGO_BIN_EXE_wing"));
	command
		.current_dir(folder)
		.env("WING_CLI_YES", "1")
		.env("HOME", base)
		.env_remove("XDG_CONFIG_HOME")
		.arg("--data-dir")
		.arg(base);
	if let Some(instance) = instance {
		command.args(["--instance", instance]);
	}
	command.args(args).output().expect("run wing")
}

fn write(path: &Path, text: &str) {
	fs::create_dir_all(path.parent().unwrap()).unwrap();
	fs::write(path, text).unwrap();
}

/// What the default instance, another instance and the person at the computer have in `base`.
fn data_of_others(base: &Path) -> Vec<PathBuf> {
	let files: Vec<PathBuf> = [
		"libraries/Default.winglibrary/library.db",
		"wingdrive.json",
		"device.json",
		"secrets.redb",
		"logs/daemon.log",
		"instances/other/libraries/Other.winglibrary/library.db",
		"instances/other/device.json",
		"backup of mine/library.db",
	]
	.iter()
	.map(|name| base.join(name))
	.collect();
	for file in &files {
		write(file, "keep");
	}
	files
}

fn assert_kept(files: &[PathBuf]) {
	for file in files {
		assert_eq!(
			fs::read_to_string(file).ok().as_deref(),
			Some("keep"),
			"{file:?}"
		);
	}
}

/// It used to delete the data of the default instance, whatever instance was named.
#[test]
fn a_reset_deletes_the_data_of_the_named_instance_only() {
	for command in ["stop", "restart"] {
		let base = test_tempdir();
		let kept = data_of_others(base.path());
		let instance = unique_instance();
		let daemon = Daemon::start_in(base.path(), instance.clone(), test_tempdir());
		let folder = instance_data_dir(base.path(), Some(&instance));
		let wing = |args: &[&str]| wing_in(base.path(), base.path(), Some(&instance), args);
		assert_success(&wing(&["library", "create", "gone"]));
		let before = fs::read(folder.join("device.json")).unwrap();
		write(&folder.join("notes of mine.txt"), "keep");

		let out = wing(&[command, "--reset"]);
		let text = assert_success(&out);
		assert_kept(&kept);
		assert_kept(&[folder.join("notes of mine.txt")]);
		assert!(
			!folder.join("libraries/gone.winglibrary").exists(),
			"{text}"
		);
		// The port belongs to the instance for good.
		let record: serde_json::Value =
			serde_json::from_slice(&fs::read(folder.join("daemon.lock")).unwrap()).unwrap();
		let port = daemon.address.rsplit_once(':').unwrap().1;
		assert_eq!(record["port"].to_string(), port, "{record}");

		drop(daemon);
		if command == "stop" {
			for name in [
				"libraries",
				"device.json",
				"wingdrive.json",
				"secrets.redb",
				"logs",
			] {
				assert!(!folder.join(name).exists(), "{name}: {text}");
			}
			assert_success(&wing(&["start"]));
		}
		let deadline = Instant::now() + Duration::from_secs(30);
		while !wing(&["status"]).status.success() {
			assert!(Instant::now() < deadline, "the daemon did not come back");
			thread::sleep(Duration::from_millis(100));
		}
		assert_ne!(fs::read(folder.join("device.json")).unwrap(), before);
		assert_success(&wing(&["stop"]));
	}
}

#[test]
fn a_reset_of_the_default_instance_leaves_the_others_alone() {
	let base = test_tempdir();
	let others = [
		base.path()
			.join("instances/other/libraries/Other.winglibrary/library.db"),
		base.path().join("instances/other/device.json"),
		base.path().join("Wingdrop/received.txt"),
		base.path().join("cli.json"),
	];
	for file in &others {
		write(file, "keep");
	}
	write(
		&base.path().join("libraries/A.winglibrary/library.db"),
		"gone",
	);
	write(&base.path().join("wingdrive.json"), "gone");
	assert_success(&wing_in(
		base.path(),
		base.path(),
		None,
		&["stop", "--reset"],
	));
	assert_kept(&others);
	assert!(!base.path().join("libraries").exists());
	assert!(!base.path().join("wingdrive.json").exists());
}

/// A person has to see what is about to go.
#[test]
fn the_question_before_a_reset_names_the_instance_and_its_folder() {
	let base = test_tempdir();
	for instance in [None, Some("dev")] {
		let folder = instance_data_dir(base.path(), instance);
		write(&folder.join("libraries/A.winglibrary/library.db"), "keep");
		let mut command = Command::new(env!("CARGO_BIN_EXE_wing"));
		command.arg("--data-dir").arg(base.path());
		if let Some(instance) = instance {
			command.args(["--instance", instance]);
		}
		let out = command
			.args(["stop", "--reset"])
			.env_remove("WING_CLI_YES")
			.stdin(Stdio::null())
			.output()
			.unwrap();
		let question = assert_failure(&out);
		let folder = folder.canonicalize().unwrap();
		assert!(question.contains(folder.to_str().unwrap()), "{question}");
		let name = instance.map_or("the default instance".into(), |name| {
			format!("instance \"{name}\"")
		});
		assert!(question.contains(&name), "{question}");
		assert_kept(&[folder.join("libraries/A.winglibrary/library.db")]);
	}
}

/// Somebody can keep the libraries on another disk, behind a link.
#[test]
fn a_reset_never_follows_a_link_out_of_the_folder() {
	use std::os::unix::fs::symlink;

	let base = test_tempdir();
	let elsewhere = test_tempdir();
	let kept: Vec<_> = [
		"libraries/A.winglibrary/library.db",
		"logs/old.log",
		"settings.json",
		"nested/file",
	]
	.iter()
	.map(|name| elsewhere.path().join(name))
	.collect();
	for file in &kept {
		write(file, "keep");
	}
	let folder = instance_data_dir(base.path(), Some("dev"));
	fs::create_dir_all(folder.join("cache")).unwrap();
	symlink(elsewhere.path().join("libraries"), folder.join("libraries")).unwrap();
	symlink(elsewhere.path().join("logs"), folder.join("logs")).unwrap();
	symlink(
		elsewhere.path().join("settings.json"),
		folder.join("wingdrive.json"),
	)
	.unwrap();
	symlink(elsewhere.path().join("nested"), folder.join("cache/nested")).unwrap();
	symlink(elsewhere.path().join("gone"), folder.join("device.json")).unwrap();
	assert_success(&wing_in(
		base.path(),
		base.path(),
		Some("dev"),
		&["stop", "--reset"],
	));
	assert_kept(&kept);
	for name in [
		"libraries",
		"logs",
		"wingdrive.json",
		"cache",
		"device.json",
	] {
		assert!(
			folder.join(name).symlink_metadata().is_err(),
			"{name} is still there"
		);
	}

	// The folder of the instance itself is a link.
	symlink(elsewhere.path(), base.path().join("instances/linked")).unwrap();
	let out = wing_in(
		base.path(),
		base.path(),
		Some("linked"),
		&["stop", "--reset"],
	);
	let error = assert_failure(&out);
	assert!(error.contains("is a link to"), "{error}");
	assert_kept(&kept);
}

/// A daemon writes its libraries and settings until it has ended.
#[tokio::test]
async fn a_reset_deletes_nothing_while_a_daemon_uses_the_folder() {
	use wing_core::{
		infra::daemon::address::{Claim, Listen},
		library::LibraryLock,
	};

	let base = test_tempdir();
	let instance = unique_instance();
	let folder = instance_data_dir(base.path(), Some(&instance));
	let library = folder.join("libraries/A.winglibrary");
	let kept = [library.join("library.db"), folder.join("wingdrive.json")];
	for file in &kept {
		write(file, "keep");
	}
	let refused = |command: &str| {
		let args = [command, "--reset", "--timeout", "1s"];
		let error = assert_failure(&wing_in(base.path(), base.path(), Some(&instance), &args));
		assert!(error.contains("Nothing was deleted"), "{error}");
		assert!(error.contains(folder.to_str().unwrap()), "{error}");
		assert_kept(&kept);
	};

	let daemon = Claim::take(&folder, Listen::Instance(instance.clone()))
		.await
		.unwrap();
	refused("stop");
	refused("restart");

	// It takes the request and does nothing. The listener ends by itself if `wing` waits for it.
	let (reserved, running) = daemon.split();
	let listener = reserved.listen(8).unwrap();
	let (done, end) = std::sync::mpsc::channel::<()>();
	let listening = thread::spawn(move || {
		let _ = end.recv_timeout(Duration::from_secs(20));
		drop(listener);
	});
	let start = Instant::now();
	refused("stop");
	assert!(start.elapsed() < Duration::from_secs(15));
	drop(done);
	listening.join().unwrap();
	drop(running);

	// One of version 3.20 or earlier has no lock on the folder, but one on every open library.
	let open = LibraryLock::acquire(&library).unwrap();
	let owner = LibraryLock::read_lock_info(&library).unwrap().unwrap();
	let device = serde_json::json!({ "id": owner.device_id });
	write(&folder.join("device.json"), &device.to_string());
	refused("stop");
	drop(open);
	let args = ["stop", "--reset"];
	assert_success(&wing_in(base.path(), base.path(), Some(&instance), &args));
	assert!(!library.exists());
}

/// The libraries folder can be shared with a daemon on another computer or in a container, and a
/// library can be on a disk that is not there.
#[test]
fn a_reset_leaves_what_others_use_and_goes_on_after_what_it_cannot_delete() {
	let base = test_tempdir();
	let libraries = base.path().join("libraries");
	let library = |name: &str| libraries.join(name).with_extension("winglibrary");
	for name in ["Free", "Used"] {
		write(&library(name).join("library.db"), "keep");
	}
	std::os::unix::fs::symlink(base.path().join("nowhere"), library("Away")).unwrap();
	// Another daemon than the one that these settings are of.
	let device = serde_json::json!({ "id": uuid::Uuid::new_v4() });
	write(&base.path().join("device.json"), &device.to_string());
	let owner = wing_core::library::LibraryLock::acquire(&library("Used")).unwrap();
	let reset = || wing_in(base.path(), base.path(), None, &["stop", "--reset"]);

	let text = assert_success(&reset());
	assert!(
		text.contains("Kept, because another WingDrive has them open: Used"),
		"{text}"
	);
	assert_kept(&[library("Used").join("library.db")]);
	assert!(!library("Free").exists());
	assert!(
		library("Away").symlink_metadata().is_err(),
		"the link stays"
	);
	assert!(!base.path().join("device.json").exists());

	// No file can be written where a folder is, so nobody gets this lock.
	write(&library("Stuck").join(".winglibrary.lock/x"), "keep");
	write(&base.path().join("wingdrive.json"), "gone");
	let out = reset();
	let error = assert_failure(&out);
	assert!(error.contains("The reset is not complete"), "{error}");
	assert!(
		error.contains(library("Stuck").to_str().unwrap()),
		"{error}"
	);
	assert!(String::from_utf8_lossy(&out.stdout).contains("has them open: Used"));
	assert!(!base.path().join("wingdrive.json").exists());

	fs::remove_dir_all(library("Stuck")).unwrap();
	drop(owner);
	assert_success(&reset());
	assert!(!libraries.exists());
}

/// Paths mean the folder of the shell. The daemon runs in another one, and it used to look there.
#[test]
fn a_relative_path_means_the_folder_of_the_shell() {
	let daemon = Daemon::start();
	create_library(&daemon, "cov10-relative");
	let shell = test_tempdir();
	let folder = shell.path().join("photos of mine");
	write(&folder.join("a.txt"), "a");
	let run = |args: &[&str]| {
		Command::new(env!("CARGO_BIN_EXE_wing"))
			.current_dir(shell.path())
			.arg("--data-dir")
			.arg(daemon.data_dir())
			.args(["--instance", &daemon.instance, "--format", "json"])
			.args(args)
			.output()
			.unwrap()
	};
	assert_success(&run(&["location", "add", "photos of mine"]));
	let locations: serde_json::Value =
		serde_json::from_str(&assert_success(&run(&["location", "list"]))).unwrap();
	let id = locations["locations"]
		.as_array()
		.unwrap()
		.iter()
		.find(|location| location["wing_path"]["Physical"]["path"] == folder.to_str().unwrap())
		.unwrap_or_else(|| panic!("{folder:?} is not in {locations}"))["id"]
		.as_str()
		.unwrap()
		.to_string();
	assert_success(&run(&["location", "export", &id, "--output", "dump.sql"]));
	assert!(shell.path().join("dump.sql").is_file());
	assert_success(&run(&["index", "verify", "photos of mine"]));
}

#[test]
fn status_names_the_folder_and_the_instance_of_the_daemon() {
	let daemon = Daemon::start();
	let status = strict_json(&daemon, &["status"]);
	let folder = instance_data_dir(daemon.data_dir(), Some(&daemon.instance));
	assert_eq!(status["system"]["data_directory"], folder.to_str().unwrap());
	assert_eq!(status["system"]["instance_name"], daemon.instance.as_str());
}

/// A library gives a device another slug when a member already had the same one. `wing location
/// list` prints that slug, so every command has to take it back.
#[test]
fn an_address_from_the_list_works_when_the_library_renamed_this_device() {
	let base = test_tempdir();
	let instance = unique_instance();
	let files = test_tempdir();
	let write_pair = |name: &str, text: &str| {
		for side in ["left", "right"] {
			write(&files.path().join(side).join(name), text);
		}
	};
	write_pair("same.txt", &"the same bytes".repeat(200));
	let daemon = Daemon::start_in(base.path(), instance.clone(), test_tempdir());
	let run = |args: &[&str]| {
		let args = [&["--format", "json"], args].concat();
		wing_in(base.path(), base.path(), Some(&instance), &args)
	};
	let json = |args: &[&str]| -> serde_json::Value {
		serde_json::from_str(&assert_success(&run(args))).unwrap()
	};
	let library = json(&["library", "create", "renamed"])["library_id"]
		.as_str()
		.expect("a library ID")
		.to_string();
	drop(daemon);

	let file = instance_data_dir(base.path(), Some(&instance)).join("device.json");
	let mut device: serde_json::Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
	assert_ne!(device["slug"], "renamed-here");
	device["library_slug_overrides"] = serde_json::json!({ library: "renamed-here" });
	let this_device = device["id"].as_str().expect("a device ID").to_string();
	fs::write(&file, device.to_string()).unwrap();
	let _daemon = Daemon::start_in(base.path(), instance.clone(), test_tempdir());

	for side in ["left", "right"] {
		assert_success(&run(&[
			"location",
			"add",
			files.path().join(side).to_str().unwrap(),
		]));
	}
	let mut addresses: Vec<String> = json(&["location", "list"])["locations"]
		.as_array()
		.unwrap()
		.iter()
		.map(|location| {
			let place = &location["wing_path"]["Physical"];
			// Another device has the slug that this one would have.
			assert_eq!(place["device_slug"], this_device, "{location}");
			format!("local://{this_device}/{}", place["path"].as_str().unwrap())
		})
		.filter(|address| address.contains(files.path().to_str().unwrap()))
		.collect();
	addresses.sort();
	let [left, right] = addresses.try_into().unwrap();
	// The slug that the library gave this device means it too.
	let right = right.replacen(&this_device, "renamed-here", 1);

	let compared = json(&["file", "compare", &left, &right]);
	assert_eq!(compared["identical"], 1, "{compared}");
	let job = json(&["file", "duplicates", &left, &right])["id"].to_string();
	let job = job.trim_matches('"');
	let deadline = Instant::now() + Duration::from_secs(30);
	// What it finds is not in this answer. `files_rpc_e2e_test` looks at it.
	loop {
		let info = json(&["job", "info", job]);
		if info["status"] == "completed" {
			break;
		}
		assert!(Instant::now() < deadline, "{info}");
		thread::sleep(Duration::from_millis(50));
	}
	let deadline = Instant::now() + Duration::from_secs(30);
	while !json(&["index", "verify", &left])["is_valid"]
		.as_bool()
		.unwrap()
	{
		assert!(Instant::now() < deadline, "the location is not indexed");
		thread::sleep(Duration::from_millis(100));
	}
	let gone = format!("{right}/same.txt");
	assert_success(&run(&["file", "delete", &gone, "--permanent", "--yes"]));
	let file = files.path().join("right/same.txt");
	let deadline = Instant::now() + Duration::from_secs(30);
	while file.exists() {
		assert!(Instant::now() < deadline, "the file is still there");
		thread::sleep(Duration::from_millis(50));
	}
}
