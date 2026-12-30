use std::process::{Command, Output};

use wing_core::infra::daemon::types::{DaemonError, DaemonResponse};

fn run(args: &[&str]) -> Output {
	Command::new(env!("CARGO_BIN_EXE_wing"))
		.args(args)
		.output()
		.unwrap()
}

#[test]
fn unknown_subcommand_exits_with_clap_error() {
	let out = run(&["not-a-command"]);
	assert_eq!(out.status.code(), Some(2));
	assert!(String::from_utf8_lossy(&out.stderr).contains("unrecognized subcommand"));
}

#[test]
fn help_exits_successfully() {
	let out = run(&["--help"]);
	assert!(out.status.success());
	let text = String::from_utf8(out.stdout).unwrap();
	assert!(text.contains("--instance"));
	assert!(text.contains("--data-dir"));
}

#[test]
fn invalid_instance_exits_with_explanation() {
	let dir = tempfile::tempdir().unwrap();
	let out = run(&[
		"--data-dir",
		dir.path().to_str().unwrap(),
		"--instance",
		"../bad",
		"config",
		"show",
	]);
	assert_eq!(out.status.code(), Some(1));
	assert!(String::from_utf8_lossy(&out.stderr).contains("instance name"));
	assert!(!dir.path().join("cli.json").exists());
}

#[test]
fn config_table_uses_explicit_data_directory() {
	let dir = tempfile::tempdir().unwrap();
	let out = run(&["--data-dir", dir.path().to_str().unwrap(), "config", "show"]);
	assert!(out.status.success());
	let text = String::from_utf8(out.stdout).unwrap();
	assert!(text.contains("current_library_id"));
	assert!(text.contains("update.repo"));
	assert!(text.contains("bernardopg/wingdrive"));
	assert!(dir.path().join("cli.json").is_file());
}

#[test]
fn unknown_config_key_exits_with_error() {
	let dir = tempfile::tempdir().unwrap();
	let out = run(&[
		"--data-dir",
		dir.path().to_str().unwrap(),
		"config",
		"get",
		"invalid.key",
	]);
	assert_eq!(out.status.code(), Some(1));
	assert!(String::from_utf8_lossy(&out.stderr).contains("Unknown config key: invalid.key"));
}

fn json_rpc_fixture(
	expected_methods: &[&str],
	responses: Vec<serde_json::Value>,
) -> (
	String,
	tempfile::TempDir,
	std::thread::JoinHandle<Vec<serde_json::Value>>,
) {
	rpc_fixture(
		expected_methods,
		responses.into_iter().map(DaemonResponse::JsonOk).collect(),
	)
}

fn rpc_fixture(
	expected_methods: &[&str],
	responses: Vec<DaemonResponse>,
) -> (
	String,
	tempfile::TempDir,
	std::thread::JoinHandle<Vec<serde_json::Value>>,
) {
	assert_eq!(expected_methods.len(), responses.len());
	use std::io::{Read, Write};
	use std::time::{Duration, Instant};
	use wing_core::infra::daemon::address::{instance_data_dir, Claim, Listen};

	let dir = tempfile::tempdir().unwrap();
	let instance = "cli_json_fixture".to_string();
	// Takes and records a port as the instance's daemon does.
	let runtime = tokio::runtime::Runtime::new().unwrap();
	let data_dir = instance_data_dir(dir.path(), Some(&instance));
	let claim = runtime
		.block_on(Claim::take(&data_dir, Listen::Instance(instance.clone())))
		.unwrap();
	let (reserved, running) = claim.split();
	let (listener, guard) = {
		let _runtime = runtime.enter();
		let (listener, guard) = reserved.listen(16).unwrap();
		(listener.into_std().unwrap(), guard)
	};
	let expected: Vec<String> = expected_methods.iter().map(|s| (*s).to_owned()).collect();
	let server = std::thread::spawn(move || {
		let _daemon = (running, guard, runtime);
		let deadline = Instant::now() + Duration::from_secs(15);
		let mut payloads = Vec::new();
		for (method, response) in expected.into_iter().zip(responses) {
			let mut stream = loop {
				match listener.accept() {
					Ok((stream, _)) => break stream,
					Err(error)
						if error.kind() == std::io::ErrorKind::WouldBlock
							&& Instant::now() < deadline =>
					{
						std::thread::sleep(Duration::from_millis(10));
					}
					Err(error) => panic!("mock RPC accept failed: {error}"),
				}
			};
			stream
				.set_read_timeout(Some(Duration::from_secs(5)))
				.unwrap();
			let mut request = Vec::new();
			stream.read_to_end(&mut request).unwrap();
			let request: wing_core::infra::daemon::types::DaemonRequest =
				serde_json::from_slice(&request).unwrap();
			let (got_method, payload) = match request {
				wing_core::infra::daemon::types::DaemonRequest::Query {
					method, payload, ..
				}
				| wing_core::infra::daemon::types::DaemonRequest::Action {
					method, payload, ..
				} => (method, payload),
				other => panic!("unexpected request: {other:?}"),
			};
			assert_eq!(got_method, method);
			payloads.push(payload);
			stream
				.write_all(&serde_json::to_vec(&response).unwrap())
				.unwrap();
		}
		payloads
	});
	(instance, dir, server)
}

#[test]
fn library_list_json_is_valid_and_instance_reaches_isolated_rpc() {
	let (instance, dir, server) = json_rpc_fixture(
		&["query:libraries.list", "query:libraries.list"],
		vec![
			serde_json::json!([
				{"id": "550e8400-e29b-41d4-a716-446655440000", "name": "fixture", "path": "fixture", "stats": null}
			]),
			serde_json::json!([
				{"id": "550e8400-e29b-41d4-a716-446655440000", "name": "fixture", "path": "fixture", "stats": null}
			]),
		],
	);
	let out = run(&[
		"--data-dir",
		dir.path().to_str().unwrap(),
		"--instance",
		&instance,
		"--format",
		"json",
		"library",
		"list",
	]);
	server.join().unwrap();
	assert!(
		out.status.success(),
		"{}",
		String::from_utf8_lossy(&out.stderr)
	);
	let value: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
	assert!(value.is_array());
	assert_eq!(value[0]["name"], "fixture");
	assert_eq!(value[0]["id"], "550e8400-e29b-41d4-a716-446655440000");
}

/// A service may put an escape sequence in a title to change the window or hide a line. People
/// see that something is there, and a program that reads JSON gets the text as it is.
#[test]
fn text_of_a_source_cannot_command_the_terminal() {
	use serde_json::{json, Value};
	const LIBRARY: &str = "550e8400-e29b-41d4-a716-446655440000";
	let evil = "\u{1b}]0;owned\u{7}Plan\u{1b}[8m\u{9b}2K\r\u{202e}";
	let item = json!({"id": "i1", "position": 1, "external_id": evil, "title": evil, "subtitle": evil,
		"preview": format!("first {evil}\nsecond"), "date": evil, "quarantined": true});
	let source = json!({"id": LIBRARY, "name": evil, "data_type": "mail", "adapter_id": "mail",
		"item_count": 1, "last_synced": null, "status": "idle", "stale": true, "progress": null});
	let hit = json!({"id": "i1", "external_id": evil, "title": evil, "subtitle": null,
		"preview": null, "snippet": format!("the \u{2}Plan\u{3} {evil}"), "date": null,
		"source_id": LIBRARY, "source_name": evil, "adapter_id": "mail", "data_type": "mail",
		"flagged": false});
	let found = json!({"hits": [hit], "sources": [
		{"source": source, "match_count": 1, "pending_count": 0, "failed": false}]});
	let config = json!({"adapter_id": "mail", "config": {"folder": evil}, "stored_secrets": []});
	for (args, method, answer) in [
		(vec!["list"], "query:sources.list", json!([source])),
		(vec!["show", LIBRARY], "query:sources.get", source.clone()),
		(
			vec!["items", LIBRARY],
			"query:sources.list_items",
			json!([item]),
		),
		(
			vec!["item", LIBRARY, "i1"],
			"query:sources.get_item",
			item.clone(),
		),
		(vec!["search", "plan"], "query:sources.search", found),
		(vec!["config", LIBRARY], "query:sources.config", config),
	] {
		for format in ["human", "json"] {
			let libraries = json!([{"id": LIBRARY, "name": "Home", "path": "home", "stats": null}]);
			let (instance, dir, server) = json_rpc_fixture(
				&["query:libraries.list", method],
				vec![libraries, answer.clone()],
			);
			let data_dir = dir.path().to_str().unwrap();
			let mut all = vec!["--data-dir", data_dir, "--instance", &instance];
			all.extend(["--format", format, "sources"]);
			all.extend(&args);
			let out = run(&all);
			server.join().unwrap();
			assert!(out.status.success(), "{args:?}: {out:?}");
			let text = String::from_utf8(out.stdout).unwrap();
			if format == "json" {
				let printed: Value = serde_json::from_str(&text).unwrap();
				assert_eq!(printed, answer, "{args:?}");
				continue;
			}
			let commands = |c: char| (c.is_control() && c != '\n') || c == '\u{202e}';
			assert!(!text.contains(commands), "{args:?}: {text:?}");
			assert!(text.contains("Plan"), "{args:?}: {text:?}");
			assert!(
				text.contains('�') || args[0] == "config",
				"{args:?}: {text:?}"
			);
		}
	}
}

/// A `wing` whose stdout is a pipe that nobody reads any more.
fn run_into_closed_pipe(args: &[&str]) -> Output {
	let (reader, writer) = std::io::pipe().unwrap();
	drop(reader);
	Command::new(env!("CARGO_BIN_EXE_wing"))
		.args(args)
		.stdout(writer)
		.output()
		.unwrap()
}

/// 128 plus the number of `SIGPIPE`, as a shell reports `ls | head`. A panic would end with 101,
/// or with a signal and no code where it aborts.
const PIPE_CLOSED: Option<i32> = Some(141);

#[test]
fn a_closed_pipe_ends_the_command_without_a_message() {
	let dir = tempfile::tempdir().unwrap();
	let data_dir = dir.path().to_str().unwrap();
	let out = run_into_closed_pipe(&["--data-dir", data_dir, "config", "show"]);
	assert_eq!(out.status.code(), PIPE_CLOSED, "{out:?}");
	assert!(out.stderr.is_empty(), "{out:?}");
	// The parser of the arguments prints this one itself.
	let out = run_into_closed_pipe(&["--help"]);
	assert_eq!(out.status.code(), Some(0), "{out:?}");
	assert!(out.stderr.is_empty(), "{out:?}");
}

/// `wing location list | head -1`, with more output than a pipe holds.
#[test]
fn a_reader_that_stops_early_gets_its_line_and_no_panic() {
	use std::io::{BufRead, BufReader, Read};
	use std::process::Stdio;

	let folder = "folder".repeat(20);
	let locations: Vec<_> = (0..5000)
		.map(|n| {
			serde_json::json!({
				"id": "550e8400-e29b-41d4-a716-446655440000",
				"library_id": "550e8400-e29b-41d4-a716-446655440000",
				"wing_path": {"Physical": {"device_slug": "local", "path": format!("/{folder}/{n}")}},
				"name": "fixture",
				"index_mode": "None",
				"scan_interval": null,
				"total_size": 0,
				"file_count": 0,
				"directory_count": 0,
				"scan_state": "Idle",
				"created_at": "2026-12-27T00:00:00Z",
				"updated_at": "2026-12-27T00:00:00Z",
				"last_scan_at": null,
				"is_available": true,
				"ignore_patterns": [],
				"job_policies": {},
				"logical_class": null,
			})
		})
		.collect();
	for (format, first_line) in [("human", "- 550e8400"), ("json", "{")] {
		let (instance, dir, server) = json_rpc_fixture(
			&["query:libraries.list", "query:locations.list"],
			vec![
				serde_json::json!([
					{"id": "550e8400-e29b-41d4-a716-446655440000", "name": "fixture", "path": "fixture", "stats": null}
				]),
				serde_json::json!({ "locations": locations }),
			],
		);
		let mut wing = Command::new(env!("CARGO_BIN_EXE_wing"))
			.arg("--data-dir")
			.arg(dir.path())
			.args(["--instance", &instance, "--format", format])
			.args(["location", "list"])
			.stdout(Stdio::piped())
			.stderr(Stdio::piped())
			.spawn()
			.unwrap();
		let mut line = String::new();
		let mut stdout = BufReader::new(wing.stdout.take().unwrap());
		stdout.read_line(&mut line).unwrap();
		drop(stdout);
		let mut stderr = String::new();
		wing.stderr
			.take()
			.unwrap()
			.read_to_string(&mut stderr)
			.unwrap();
		let status = wing.wait().unwrap();
		server.join().unwrap();
		assert!(line.starts_with(first_line), "{format}: {line:?} {stderr}");
		assert_eq!(status.code(), PIPE_CLOSED, "{format}: {status} {stderr}");
		assert_eq!(stderr, "", "{format}");
	}
}

#[cfg(target_os = "linux")]
#[test]
fn a_full_disk_is_an_error_with_a_message() {
	let dir = tempfile::tempdir().unwrap();
	let out = Command::new(env!("CARGO_BIN_EXE_wing"))
		.arg("--data-dir")
		.arg(dir.path())
		.args(["config", "show"])
		.stdout(
			std::fs::File::options()
				.write(true)
				.open("/dev/full")
				.unwrap(),
		)
		.output()
		.unwrap();
	assert_eq!(out.status.code(), Some(1), "{out:?}");
	let stderr = String::from_utf8_lossy(&out.stderr);
	assert!(
		stderr.contains("cannot write the output") && !stderr.contains("panicked"),
		"{stderr}"
	);
}

/// `wing ... 2>&1 | head -1`: the error cannot be shown, but the exit code still tells it.
#[test]
fn an_error_nobody_reads_keeps_its_exit_code() {
	let dir = tempfile::tempdir().unwrap();
	let (reader, writer) = std::io::pipe().unwrap();
	drop(reader);
	let status = Command::new(env!("CARGO_BIN_EXE_wing"))
		.arg("--data-dir")
		.arg(dir.path())
		.args(["config", "get", "invalid.key"])
		.stderr(writer)
		.status()
		.unwrap();
	assert_eq!(status.code(), Some(1));
}

#[test]
fn json_pairing_decisions_distinguish_rejection_from_a_failed_request() {
	use serde_json::{json, Value};
	let session = "550e8400-e29b-41d4-a716-446655440001";
	for accepted in [true, false] {
		let result = json!({"success": true, "error": null});
		let (instance, dir, server) = json_rpc_fixture(
			&[
				"query:libraries.list",
				"action:network.pair.confirmProxy.input",
			],
			vec![
				json!([{"id": "550e8400-e29b-41d4-a716-446655440000", "name": "fixture", "path": "fixture", "stats": null}]),
				result.clone(),
			],
		);
		let mut args = vec![
			"--data-dir",
			dir.path().to_str().unwrap(),
			"--instance",
			&instance,
			"--format",
			"json",
			"network",
			"pair",
			"confirm",
			session,
		];
		if !accepted {
			args.push("--reject");
		}
		let out = run(&args);
		let requests = server.join().unwrap();
		assert_eq!(out.status.code(), Some(0), "{out:?}");
		assert!(out.stderr.is_empty(), "{out:?}");
		assert_eq!(
			serde_json::from_slice::<Value>(&out.stdout).unwrap(),
			result
		);
		assert_eq!(requests[1]["session_id"], session);
		assert_eq!(requests[1]["accepted"], accepted);
	}
}

#[test]
fn tag_search_json_output_is_structurally_valid() {
	let library = "550e8400-e29b-41d4-a716-446655440000";
	let (instance, dir, server) = json_rpc_fixture(
		&["query:libraries.list", "query:tags.search"],
		vec![
			serde_json::json!([
				{"id": library, "name": "fixture", "path": "fixture", "stats": null}
			]),
			serde_json::json!({
				"tags": [],
				"total_found": 0,
				"disambiguated": false,
				"query": "report",
				"filters": {
					"namespace": "work",
					"tag_type": null,
					"include_archived": true,
					"limit": 5
				}
			}),
		],
	);
	let out = run(&[
		"--data-dir",
		dir.path().to_str().unwrap(),
		"--instance",
		&instance,
		"--format",
		"json",
		"tag",
		"search",
		"report",
		"--namespace",
		"work",
		"--limit",
		"5",
		"--include-archived",
	]);
	let payloads = server.join().unwrap();
	assert!(
		out.status.success(),
		"{}",
		String::from_utf8_lossy(&out.stderr)
	);
	let value: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
	assert_eq!(value["query"], "report");
	assert_eq!(value["total_found"], 0);
	assert_eq!(value["filters"]["namespace"], "work");
	assert_eq!(value["filters"]["include_archived"], true);
	assert_eq!(value["filters"]["limit"], 5);
	assert!(value["tags"].is_array());
	assert_eq!(payloads[1]["query"], "report");
	assert_eq!(payloads[1]["namespace"], "work");
}

#[test]
fn json_error_preserves_daemon_context_on_stderr() {
	for (denial, expected) in [
		(
			DaemonError::ValidationError("duplicate tag: report".into()),
			"duplicate tag: report",
		),
		(
			DaemonError::SecurityError("permission denied for tag".into()),
			"permission denied for tag",
		),
		// It used to be taken for a daemon that does not run.
		(
			DaemonError::OperationFailed("No such file or directory (os error 2)".into()),
			"No such file or directory",
		),
	] {
		let (instance, dir, server) = rpc_fixture(
			&["query:libraries.list", "action:tags.create.input"],
			vec![
				DaemonResponse::JsonOk(serde_json::json!([
					{"id": "550e8400-e29b-41d4-a716-446655440000", "name": "fixture", "path": "fixture", "stats": null}
				])),
				DaemonResponse::Error(denial),
			],
		);
		let out = run(&[
			"--data-dir",
			dir.path().to_str().unwrap(),
			"--instance",
			&instance,
			"--format",
			"json",
			"tag",
			"create",
			"report",
		]);
		server.join().unwrap();
		assert_eq!(out.status.code(), Some(1));
		let stderr = String::from_utf8_lossy(&out.stderr);
		assert!(stderr.contains(expected), "{stderr}");
		assert!(out.stdout.is_empty(), "unexpected stdout: {out:?}");
	}
}

#[test]
fn stop_reset_honors_wing_cli_yes_without_prompting() {
	let dir = tempfile::tempdir().unwrap();
	let folder = dir.path().join("instances").join("cov09-confirm-fixture");
	std::fs::create_dir_all(folder.join("libraries")).unwrap();
	std::fs::write(folder.join("wingdrive.json"), b"data").unwrap();
	let kept = [
		folder.join("personal.txt"),
		dir.path().join("wingdrive.json"),
	];
	for file in &kept {
		std::fs::write(file, b"keep").unwrap();
	}
	let out = Command::new(env!("CARGO_BIN_EXE_wing"))
		.args([
			"--data-dir",
			dir.path().to_str().unwrap(),
			"--instance",
			"cov09-confirm-fixture",
			"stop",
			"--reset",
		])
		.env("WING_CLI_YES", "1")
		.output()
		.unwrap();
	assert!(
		out.status.success(),
		"status={:?}\nstderr={}",
		out.status.code(),
		String::from_utf8_lossy(&out.stderr)
	);
	assert!(!folder.join("wingdrive.json").exists());
	assert!(!folder.join("libraries").exists());
	for file in &kept {
		assert_eq!(std::fs::read(file).unwrap(), b"keep", "{file:?}");
	}
	let stderr = String::from_utf8_lossy(&out.stderr);
	assert!(!stderr.contains("Aborted by user"), "{stderr}");
}

#[test]
fn adapters_list_renders_states_and_permissions() {
	let card = |id: &str,
	            installed: Option<&str>,
	            update: bool,
	            revoked: Option<&str>,
	            supported: bool,
	            runtime: bool| {
		serde_json::json!({
			"id":id,"name":id,"summary":"Fixture summary","description":"Fixture","translations":{},"version":"2.0",
			"author":"Test","license":"MIT","homepage":null,"categories":[],"trust":"community",
			"permissions":{"read":["/fixture"],"network":["example.invalid"],"secrets":["token"],"tools":["python"]},
			"platforms":[],"supported_here":supported,"runtime_available":runtime,"installed_version":installed,
			"update_available":update,"update_needs_consent":false,"revoked_reason":revoked,"icon_svg":null
		})
	};
	let (instance, dir, server) = json_rpc_fixture(
		&["query:libraries.list", "query:adapters.store.list"],
		vec![
			serde_json::json!([]),
			serde_json::json!({"sequence":42,"isolation":"none","generated_at":null,"updates":2,"adapters":[
				card("available",None,false,None,true,true), card("updated",Some("1.0"),true,None,false,true),
				card("revoked",Some("1.0"),true,Some("unsafe"),true,false), card("current",Some("2.0"),false,None,true,true)
			]}),
		],
	);
	let out = run(&[
		"--data-dir",
		dir.path().to_str().unwrap(),
		"--instance",
		&instance,
		"adapters",
		"list",
	]);
	server.join().unwrap();
	assert!(
		out.status.success(),
		"{}",
		String::from_utf8_lossy(&out.stderr)
	);
	let text = String::from_utf8(out.stdout).unwrap();
	for expected in [
		"available 2.0",
		"installed 1.0, update to 2.0",
		"installed 1.0, REVOKED: unsafe",
		"installed 2.0",
		"reads: /fixture; network: example.invalid; secrets: token; runs: python",
		"does not run on this system",
		"needs Python 3",
		"Index 42",
	] {
		assert!(text.contains(expected), "missing {expected:?} in {text}");
	}
}

/// `wing adapter validate` in a child process whose cache folder, `PATH` and registry are
/// temporary, so the lookup of the registry copy and of Python can be steered.
#[cfg(unix)]
mod adapter_validate {
	use std::os::unix::fs::PermissionsExt;
	use std::path::{Path, PathBuf};
	use std::process::{Command, Output};

	const REGISTRY_URL: &str = "https://github.com/bernardopg/wingdrive-adapters";

	fn fixture_adapter() -> PathBuf {
		Path::new(env!("CARGO_MANIFEST_DIR"))
			.join("../../crates/archive/tests/fixtures/harness/notes")
	}

	/// An executable shell script at `dir/name`.
	fn script(dir: &Path, name: &str, body: &str) -> PathBuf {
		std::fs::create_dir_all(dir).unwrap();
		let path = dir.join(name);
		std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
		std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
		path
	}

	/// A registry tree with the checks package; the checks themselves are never run here.
	fn registry_tree(dir: &Path) {
		let package = dir.join("tools/wingreg");
		std::fs::create_dir_all(&package).unwrap();
		std::fs::write(package.join("__main__.py"), "").unwrap();
	}

	fn git(dir: &Path, args: &[&str]) {
		let status = Command::new("git")
			.args(args)
			.current_dir(dir)
			.env("GIT_CONFIG_GLOBAL", "/dev/null")
			.env("GIT_CONFIG_NOSYSTEM", "1")
			.status()
			.unwrap();
		assert!(status.success(), "git {args:?}");
	}

	/// A local repository with the registry tree committed on `main`.
	fn registry_repo(dir: &Path) -> PathBuf {
		let repo = dir.join("registry.git");
		std::fs::create_dir_all(&repo).unwrap();
		registry_tree(&repo);
		git(&repo, &["init", "--quiet", "--initial-branch", "main"]);
		git(&repo, &["add", "."]);
		git(
			&repo,
			&[
				"-c",
				"user.name=fixture",
				"-c",
				"user.email=fixture@example.invalid",
				"commit",
				"--quiet",
				"-m",
				"registry",
			],
		);
		repo
	}

	struct Sandbox {
		root: tempfile::TempDir,
	}

	impl Sandbox {
		fn new() -> Self {
			Self {
				root: tempfile::tempdir().unwrap(),
			}
		}

		fn path(&self) -> &Path {
			self.root.path()
		}

		fn cache_copy(&self) -> PathBuf {
			self.path().join("cache/wingdrive/adapter-registry")
		}

		/// Runs `wing adapter validate --static <fixture>` with `PATH` set to `path` and the
		/// extra environment `env`.
		fn validate(&self, path: &str, env: &[(&str, &str)]) -> Output {
			let mut command = Command::new(env!("CARGO_BIN_EXE_wing"));
			command
				.args(["--data-dir", self.path().join("data").to_str().unwrap()])
				.args(["adapter", "validate", "--static"])
				.arg(fixture_adapter())
				.env("PATH", path)
				.env("HOME", self.path())
				.env("XDG_CACHE_HOME", self.path().join("cache"))
				.env("GIT_CONFIG_GLOBAL", "/dev/null")
				.env("GIT_CONFIG_NOSYSTEM", "1")
				.env("GIT_TERMINAL_PROMPT", "0")
				// Never the network: git may only use local repositories, and the registry URL
				// points at `registry.git` in the sandbox, which a test may create.
				.env("GIT_ALLOW_PROTOCOL", "file")
				.env("GIT_CONFIG_COUNT", "1")
				.env(
					"GIT_CONFIG_KEY_0",
					format!(
						"url.{}.insteadOf",
						self.path().join("registry.git").display()
					),
				)
				.env("GIT_CONFIG_VALUE_0", REGISTRY_URL)
				.env_remove("WINGDRIVE_ADAPTER_PYTHON")
				.env_remove("WINGDRIVE_ADAPTER_REGISTRY");
			for (key, value) in env {
				command.env(key, value);
			}
			command.output().unwrap()
		}
	}

	fn stderr(output: &Output) -> String {
		String::from_utf8_lossy(&output.stderr).into_owned()
	}

	/// `PATH` with only the system folders that hold `git` and `sh`.
	fn system_path(extra: &Path) -> String {
		format!("{}:/usr/bin:/bin", extra.display())
	}

	#[test]
	fn the_registry_from_the_environment_runs_through_uv_or_a_python_with_jsonschema() {
		let sandbox = Sandbox::new();
		let registry = sandbox.path().join("registry");
		registry_tree(&registry);
		let registry = registry.to_str().unwrap().to_string();

		// `uv` is found first; its run hands the remaining arguments to Python.
		let uv_bin = sandbox.path().join("uv-bin");
		let log = sandbox.path().join("uv.log");
		script(
			&uv_bin,
			"uv",
			&format!(
				"[ \"$1\" = --version ] && exit 0\necho \"$@\" > {}\nexit 0",
				log.display()
			),
		);
		let output = sandbox.validate(
			&uv_bin.display().to_string(),
			&[("WINGDRIVE_ADAPTER_REGISTRY", &registry)],
		);
		assert!(output.status.success(), "{}", stderr(&output));
		let call = std::fs::read_to_string(&log).unwrap();
		assert!(
			call.starts_with(
				"run --quiet --python 3.12 --with jsonschema python -m wingreg check "
			),
			"{call}"
		);
		assert!(!call.contains("--run-code"), "{call}");

		// Without `uv`, a `python3` that passes the probe runs the checks; failing checks fail.
		let python_bin = sandbox.path().join("python-bin");
		script(&python_bin, "python3", "[ \"$1\" = -c ] && exit 0\nexit 3");
		let output = sandbox.validate(
			&python_bin.display().to_string(),
			&[("WINGDRIVE_ADAPTER_REGISTRY", &registry)],
		);
		assert!(!output.status.success());
		assert!(
			stderr(&output).contains("the adapter does not pass the registry checks"),
			"{}",
			stderr(&output)
		);

		// Neither: the error says what to install.
		let empty_bin = sandbox.path().join("empty-bin");
		std::fs::create_dir_all(&empty_bin).unwrap();
		let output = sandbox.validate(
			&empty_bin.display().to_string(),
			&[("WINGDRIVE_ADAPTER_REGISTRY", &registry)],
		);
		assert!(!output.status.success());
		assert!(
			stderr(&output).contains("the registry checks need uv"),
			"{}",
			stderr(&output)
		);
	}

	#[test]
	fn the_cached_registry_is_cloned_then_updated_or_used_offline() {
		let sandbox = Sandbox::new();
		let repo = registry_repo(sandbox.path());
		let python = script(&sandbox.path().join("bin"), "python", "exit 0");
		let python = python.to_str().unwrap();
		let path = system_path(&sandbox.path().join("bin"));

		// No copy yet: the registry URL is cloned (redirected to the sandbox repository).
		let output = sandbox.validate(&path, &[("WINGDRIVE_ADAPTER_PYTHON", python)]);
		assert!(output.status.success(), "{}", stderr(&output));
		assert!(sandbox
			.cache_copy()
			.join("tools/wingreg/__main__.py")
			.is_file());

		// A copy that can reach its origin is brought up to date with `main`.
		std::fs::write(sandbox.cache_copy().join("stray.txt"), "x").unwrap();
		std::fs::write(
			sandbox.cache_copy().join("tools/wingreg/__main__.py"),
			"# edited",
		)
		.unwrap();
		let output = sandbox.validate(&path, &[("WINGDRIVE_ADAPTER_PYTHON", python)]);
		assert!(output.status.success(), "{}", stderr(&output));
		assert_eq!(
			std::fs::read_to_string(sandbox.cache_copy().join("tools/wingreg/__main__.py"))
				.unwrap(),
			""
		);

		// Offline, the copy is used as it is, with a warning.
		std::fs::remove_dir_all(&repo).unwrap();
		let output = sandbox.validate(&path, &[("WINGDRIVE_ADAPTER_PYTHON", python)]);
		assert!(output.status.success(), "{}", stderr(&output));
		assert!(
			stderr(&output).contains("Could not update the registry checks (git fetch failed)"),
			"{}",
			stderr(&output)
		);
	}

	#[test]
	fn a_registry_that_cannot_be_cloned_asks_for_a_local_checkout() {
		let sandbox = Sandbox::new();
		let python = script(&sandbox.path().join("bin"), "python", "exit 0");
		let output = sandbox.validate(
			&system_path(&sandbox.path().join("bin")),
			&[("WINGDRIVE_ADAPTER_PYTHON", python.to_str().unwrap())],
		);
		assert!(!output.status.success());
		assert!(
			stderr(&output)
				.contains("could not clone the registry; pass --registry with a local checkout"),
			"{}",
			stderr(&output)
		);

		// Without git on `PATH` the same command says git is missing.
		let empty_bin = sandbox.path().join("empty-bin");
		std::fs::create_dir_all(&empty_bin).unwrap();
		let output = sandbox.validate(
			&empty_bin.display().to_string(),
			&[("WINGDRIVE_ADAPTER_PYTHON", python.to_str().unwrap())],
		);
		assert!(!output.status.success());
		assert!(
			stderr(&output).contains("git is not installed"),
			"{}",
			stderr(&output)
		);
	}
}

#[cfg(target_os = "linux")]
#[test]
fn nearby_json_controls_two_isolated_processes() {
	// Some container runtimes disallow user namespaces. Never bind a real LAN as a fallback.
	if !Command::new("unshare")
		.args(["-Urn", "true"])
		.status()
		.is_ok_and(|status| status.success())
	{
		eprintln!("Skipping Wingdrop process test because user namespaces are unavailable");
		return;
	}
	let dir = tempfile::tempdir().unwrap();
	let output = Command::new("timeout")
		.current_dir(dir.path())
		.args([
			"45",
			"unshare",
			"-Urn",
			"sh",
			"-ec",
			r#"ip link set lo up && ip addr add 10.12.0.1/32 dev lo && exec python3 -I "$1" "$2""#,
			"nearby",
			concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/nearby.py"),
			env!("CARGO_BIN_EXE_wing"),
		])
		.output()
		.unwrap();
	assert!(output.status.success(), "{output:?}");
}
