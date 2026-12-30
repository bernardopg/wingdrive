//! What a WASM extension can read, and what stops it from taking more.
//!
//! Every case runs a real guest: the committed build of `extensions/test-extension` for what
//! the SDK offers, and WebAssembly text for guests that try to get around it.

use std::{path::Path, time::Duration};

use serde_json::{json, Value};
use tempfile::TempDir;
use uuid::Uuid;
use wing_core::infra::{extension::PluginError, job::error::JobError};

#[path = "helpers/wasm_guest.rs"]
mod wasm_guest;

use wasm_guest::{guest, in_time, manifest, run, Host};

const WORDS: &str = "test-extension:count_words";
const LIST: &str = "test-extension:list_folder";

/// A folder that is granted and the places around it that are not.
struct Disk {
	_root: TempDir,
	root: std::path::PathBuf,
}

impl Disk {
	fn new() -> Self {
		let temp = TempDir::new().unwrap();
		let root = temp.path().canonicalize().unwrap();
		for folder in ["given", "given-not", "secret"] {
			std::fs::create_dir(root.join(folder)).unwrap();
			std::fs::write(root.join(folder).join("note.txt"), "three short words").unwrap();
		}
		Self { _root: temp, root }
	}

	fn path(&self, parts: &[&str]) -> String {
		parts
			.iter()
			.fold(self.root.clone(), |path, part| path.join(part))
			.to_str()
			.unwrap()
			.to_string()
	}
}

async fn grant(host: &Host, extension: &str, paths: &[&str]) {
	host.plugins()
		.read()
		.await
		.grant_access(
			extension,
			host.library.id(),
			paths.iter().map(Into::into).collect(),
		)
		.await
		.unwrap();
}

async fn revoke(host: &Host, extension: &str) -> bool {
	host.plugins()
		.read()
		.await
		.revoke_access(extension, host.library.id())
}

async fn reader(data: &Path) -> Host {
	let host = Host::start(data).await;
	host.install_test_extension();
	host.load("test-extension").await;
	host
}

fn at(path: String) -> Value {
	json!({ "path": path })
}

#[test]
fn a_guest_reads_and_lists_only_what_it_was_given() {
	run(async {
		let (data, disk) = (TempDir::new().unwrap(), Disk::new());
		let host = reader(data.path()).await;
		let note = disk.path(&["given", "note.txt"]);

		// Loading an extension gives it nothing.
		let error = host.run(WORDS, at(note.clone())).await.unwrap_err();
		assert!(error.contains("Permission denied"), "{error}");

		grant(&host, "test-extension", &[&disk.path(&["given"])]).await;
		assert_eq!(host.run(WORDS, at(note.clone())).await.unwrap(), "3 words");
		assert_eq!(
			host.run(LIST, at(disk.path(&["given"]))).await.unwrap(),
			"note.txt"
		);

		#[cfg(unix)]
		{
			std::os::unix::fs::symlink(
				disk.path(&["secret", "note.txt"]),
				disk.path(&["given", "link.txt"]),
			)
			.unwrap();
			std::os::unix::fs::symlink(disk.path(&["secret"]), disk.path(&["given", "folder"]))
				.unwrap();
		}
		for (outside, what) in [
			(disk.path(&["given-not", "note.txt"]), "same prefix"),
			(disk.path(&["secret", "note.txt"]), "neighbour"),
			(disk.path(&["given", "..", "secret", "note.txt"]), "dots"),
			(disk.path(&["given", "link.txt"]), "link to a file"),
			(
				disk.path(&["given", "folder", "note.txt"]),
				"link to a folder",
			),
			// A missing file outside must not look different from one that exists.
			(disk.path(&["secret", "missing.txt"]), "missing outside"),
		] {
			let error = host.run(WORDS, at(outside)).await.unwrap_err();
			assert!(error.contains("Permission denied"), "{what}: {error}");
		}
		for outside in [
			disk.path(&["given-not"]),
			disk.path(&["given", ".."]),
			disk.path(&["given", "folder"]),
		] {
			let error = host.run(LIST, at(outside.clone())).await.unwrap_err();
			assert!(error.contains("Permission denied"), "{outside}: {error}");
		}

		let error = host
			.run(WORDS, at(disk.path(&["given", "missing.txt"])))
			.await
			.unwrap_err();
		assert!(error.contains("Not found"), "{error}");
		for wrong in [disk.path(&["given"]), "note.txt".to_string()] {
			let error = host.run(WORDS, at(wrong.clone())).await.unwrap_err();
			assert!(error.contains("Invalid input"), "{wrong}: {error}");
		}
		host.stop().await;
	});
}

#[test]
fn a_grant_belongs_to_one_library_and_never_covers_the_daemons_own_data() {
	run(async {
		let (data, disk) = (TempDir::new().unwrap(), Disk::new());
		let host = reader(data.path()).await;
		let given = disk.path(&["given"]);
		let note = disk.path(&["given", "note.txt"]);

		let plugins = host.plugins().read().await;
		let another_library = Uuid::from_u128(1);
		plugins
			.grant_access(
				"test-extension",
				another_library,
				vec![given.clone().into()],
			)
			.await
			.unwrap();
		let error = host.run(WORDS, at(note.clone())).await.unwrap_err();
		assert!(error.contains("Permission denied"), "{error}");

		let config = data.path().canonicalize().unwrap().join("secret.json");
		std::fs::write(&config, "a token").unwrap();
		plugins
			.grant_access("test-extension", host.library.id(), vec!["/".into()])
			.await
			.unwrap();
		assert_eq!(host.run(WORDS, at(note.clone())).await.unwrap(), "3 words");
		let error = host
			.run(WORDS, at(config.to_str().unwrap().into()))
			.await
			.unwrap_err();
		assert!(error.contains("Permission denied"), "{error}");

		for (extension, path) in [
			("nobody", given.as_str()),
			("test-extension", "given"),
			("test-extension", "/does/not/exist"),
		] {
			assert!(plugins
				.grant_access(extension, host.library.id(), vec![path.into()])
				.await
				.is_err());
		}

		// Unloading takes the access away, and loading does not bring it back.
		plugins.reload_plugin("test-extension").await.unwrap();
		let error = host.run(WORDS, at(note)).await.unwrap_err();
		assert!(error.contains("Permission denied"), "{error}");
		drop(plugins);
		host.stop().await;
	});
}

#[test]
fn a_manifest_only_narrows_what_a_grant_gives() {
	run(async {
		let (data, disk) = (TempDir::new().unwrap(), Disk::new());
		let host = Host::start(data.path()).await;
		host.install_test_extension();
		let folder = data.path().join("extensions").join("test-extension");
		let mut manifest: Value =
			serde_json::from_slice(&std::fs::read(folder.join("manifest.json")).unwrap()).unwrap();
		let mut load_with = async |field: &str, value: Value| {
			manifest["permissions"][field] = value;
			std::fs::write(folder.join("manifest.json"), manifest.to_string()).unwrap();
			let plugins = host.plugins().read().await;
			if plugins.is_loaded("test-extension").await {
				plugins.unload_plugin("test-extension").await.unwrap();
			}
			plugins.load_plugin("test-extension").await.unwrap();
			drop(plugins);
			grant(&host, "test-extension", &[&disk.path(&["given"])]).await;
		};
		let note = at(disk.path(&["given", "note.txt"]));

		load_with("methods", json!(["query:files.directory_listing"])).await;
		let error = host.run(WORDS, note.clone()).await.unwrap_err();
		assert!(error.contains("does not ask for 'vdfs.read'"), "{error}");
		assert!(host.run(LIST, at(disk.path(&["given"]))).await.is_ok());

		load_with("methods", json!(["vdfs.read"])).await;
		assert!(host.run(WORDS, note.clone()).await.is_ok());
		let error = host.run(LIST, at(disk.path(&["given"]))).await.unwrap_err();
		assert!(error.contains("does not ask for 'query:"), "{error}");

		load_with("libraries", json!([Uuid::from_u128(1)])).await;
		let error = host.run(WORDS, note.clone()).await.unwrap_err();
		assert!(error.contains("does not allow library"), "{error}");
		load_with("libraries", json!([host.library.id()])).await;
		assert!(host.run(WORDS, note).await.is_ok());
		host.stop().await;
	});
}

/// Imports and data of a guest that opens, reads and calls. The path is at 1024 and `note`
/// bytes long, and texts that it reports are read to 4096.
fn reading_guest(path: &str, functions: &str, body: &str) -> String {
	let text = guest(
		&format!(
			r#"(data (i32.const 1024) "{}")
			(data (i32.const 2048) "reading")
			(data (i32.const 2064) "expired")
			(data (i32.const 2080) "query:libraries.info")
			(data (i32.const 2112) "{{}}")
			{functions}"#,
			path.replace('\\', "\\\\")
		),
		body,
	);
	text.replacen(
		"(module",
		r#"(module
	(import "wingdrive" "vdfs_open" (func $open (param i32 i32) (result i64)))
	(import "wingdrive" "vdfs_size" (func $size (param i64) (result i64)))
	(import "wingdrive" "vdfs_read" (func $read (param i64 i64 i32 i32) (result i64)))
	(import "wingdrive" "vdfs_close" (func $close (param i64) (result i64)))
	(import "wingdrive" "wingdrive_call" (func $call (param i32 i32 i32 i32) (result i64)))
	(import "wingdrive" "take_response" (func $take (param i32 i32) (result i64)))"#,
		1,
	)
	.replace("$path_len", &format!("(i32.const {})", path.len()))
}

fn reads() -> Value {
	json!({ "methods": ["vdfs.read", "query:"] })
}

/// Data for a guest that lists `folder` with `CALL_LISTING`, after `MEASURE_LISTING`.
fn listing_data(folder: &str) -> String {
	let payload = json!({
		"path": { "Physical": { "device_slug": "local", "path": folder } },
		"limit": null,
		"include_hidden": null,
		"sort_by": "name",
		"folders_first": null,
	})
	.to_string()
	.replace('\\', "\\\\")
	.replace('"', "\\\"");
	format!(
		r#"(data (i32.const 5000) "query:files.directory_listing")
		(data (i32.const 5100) "{payload}")"#
	)
}

/// Counts the bytes of the payload in `$i`.
const MEASURE_LISTING: &str = "(loop $end
	(if (i32.load8_u (i32.add (i32.const 5100) (local.get $i))) (then
		(local.set $i (i32.add (local.get $i) (i32.const 1)))
		(br $end))))";

const CALL_LISTING: &str =
	"(call $call (i32.const 5000) (i32.const 29) (i32.const 5100) (local.get $i))";

/// Fails the job with `code` unless the two i64 values are equal.
fn expect(code: u32, value: &str, expected: i64) -> String {
	format!("(if (i64.ne {value} (i64.const {expected})) (then (return (i32.const {code}))))")
}

#[test]
fn a_handle_ends_with_its_invocation() {
	run(async {
		let (data, disk) = (TempDir::new().unwrap(), Disk::new());
		let host = Host::start(data.path()).await;
		let note = disk.path(&["given", "note.txt"]);

		// The first run opens the file, reads it, saves the handle as text in its state and waits
		// for the pause. The second run takes the handle from its state and tries it.
		let body = [
			"(if (i32.eq (local.get $state_len) (i32.const 18)) (then
			(loop $digit
				(local.set $handle (i64.or
					(i64.shl (local.get $handle) (i64.const 4))
					(i64.extend_i32_u (i32.sub
						(i32.load8_u offset=1 (i32.add (local.get $state) (local.get $i)))
						(i32.const 97)))))
				(local.set $i (i32.add (local.get $i) (i32.const 1)))
				(br_if $digit (i32.lt_u (local.get $i) (i32.const 16))))",
			&expect(11, "(call $size (local.get $handle))", -3),
			&expect(
				12,
				"(call $read (local.get $handle) (i64.const 0) (i32.const 4096) (i32.const 5))",
				-3,
			),
			&expect(13, "(call $close (local.get $handle))", -3),
			"(call $progress (f32.const 1) (i32.const 2064) (i32.const 7))
			(return (i32.const 0))))
		(local.set $handle (call $open (i32.const 1024) $path_len))",
			&expect(14, "(call $size (local.get $handle))", 17),
			&expect(
				15,
				"(call $read (local.get $handle) (i64.const 0) (i32.const 4096) (i32.const 5))",
				5,
			),
			"(i32.store8 (i32.const 3000) (i32.const 34))
		(i32.store8 (i32.const 3017) (i32.const 34))
		(loop $digit
			(i32.store8 (i32.sub (i32.const 3016) (local.get $i))
				(i32.add (i32.const 97) (i32.wrap_i64 (i64.and
					(i64.shr_u (local.get $handle) (i64.extend_i32_u
						(i32.mul (local.get $i) (i32.const 4))))
					(i64.const 15)))))
			(local.set $i (i32.add (local.get $i) (i32.const 1)))
			(br_if $digit (i32.lt_u (local.get $i) (i32.const 16))))
		(loop $wait
			(call $progress (f32.const 0.5) (i32.const 2048) (i32.const 7))
			(br_if $wait (i32.eqz (call $check_interrupt))))
		(drop (call $checkpoint (i32.const 3000) (i32.const 18)))
		(i32.const 1)",
		]
		.concat();
		host.load_guest("keeps", reads(), &reading_guest(&note, "", &body))
			.await;
		grant(&host, "keeps", &[&disk.path(&["given"])]).await;

		let mut job = host.dispatch("keeps:run", json!("")).await;
		assert_eq!(job.progress().await, "reading");
		host.library.jobs().pause_job(job.id).await.unwrap();
		// The grant is still there, so only the end of the invocation can have ended the handle.
		let mut job = host.resume(job.id).await.unwrap();
		assert_eq!(job.finish().await.unwrap(), "expired");
		host.stop().await;
	});
}

#[test]
fn nothing_is_read_after_a_revocation_even_by_a_running_job() {
	run(async {
		let (data, disk) = (TempDir::new().unwrap(), Disk::new());
		let host = Host::start(data.path()).await;
		let note = disk.path(&["given", "note.txt"]);

		// Reads through one handle until that fails, then shows that nothing else works either.
		// It spins between two reads to stay below its call rate.
		let body = [
			"(local.set $handle (call $open (i32.const 1024) $path_len))
		(loop $again
			(call $progress (f32.const 0.5) (i32.const 2048) (i32.const 7))
			(local.set $i (i32.const 1000000))
			(loop $spin (br_if $spin (local.tee $i (i32.sub (local.get $i) (i32.const 1)))))
			(if (call $check_interrupt) (then (return (i32.const 1))))
			(br_if $again (i64.eq (i64.const 5)
				(call $read (local.get $handle) (i64.const 0) (i32.const 4096) (i32.const 5)))))",
			&expect(
				11,
				"(call $read (local.get $handle) (i64.const 0) (i32.const 4096) (i32.const 5))",
				-3,
			),
			&expect(12, "(call $open (i32.const 1024) $path_len)", -1),
			"(call $progress (f32.const 1) (i32.const 2064) (i32.const 7))
		(i32.const 0)",
		]
		.concat();
		host.load_guest(
			"reads-on",
			json!({
				"methods": ["vdfs.read"],
				"rate_limits": { "requests_per_minute": 60000 },
			}),
			&reading_guest(&note, "", &body),
		)
		.await;
		let given = disk.path(&["given"]);
		grant(&host, "reads-on", &[&given]).await;

		let mut job = host.dispatch("reads-on:run", json!("")).await;
		assert_eq!(job.progress().await, "reading");
		assert!(revoke(&host, "reads-on").await);
		assert!(!revoke(&host, "reads-on").await);
		assert_eq!(job.finish().await.unwrap(), "expired");

		// A new grant for the same folder does not bring the old handle back.
		grant(&host, "reads-on", &[&given]).await;
		let mut job = host.dispatch("reads-on:run", json!("")).await;
		assert_eq!(job.progress().await, "reading");
		grant(&host, "reads-on", &[&disk.path(&["secret"])]).await;
		assert_eq!(job.finish().await.unwrap(), "expired");

		// An answer that waits at the host does not arrive any more either. The pause tells the
		// guest that the access is gone. It completes only if it gets nothing.
		let fetches_late = [
			MEASURE_LISTING,
			&format!("(if (i64.le_s {CALL_LISTING} (i64.const 0)) (then (return (i32.const 11))))"),
			"(loop $wait
			(call $progress (f32.const 0.5) (i32.const 2048) (i32.const 7))
			(br_if $wait (i32.eqz (call $check_interrupt))))",
			&expect(12, "(call $take (i32.const 8192) (i32.const 512))", -3),
			"(i32.const 0)",
		]
		.concat();
		host.load_guest(
			"fetches-late",
			reads(),
			&reading_guest("", &listing_data(&given), &fetches_late),
		)
		.await;
		grant(&host, "fetches-late", &[&given]).await;
		let mut job = host.dispatch("fetches-late:run", json!("")).await;
		assert_eq!(job.progress().await, "reading");
		assert!(revoke(&host, "fetches-late").await);
		// The guest completes instead of pausing, and the pause says so.
		let refused = host.library.jobs().pause_job(job.id).await;
		assert!(
			matches!(refused, Err(JobError::InvalidState(_))),
			"{refused:?}"
		);
		job.finish().await.unwrap();
		host.stop().await;
	});
}

#[test]
fn an_operation_that_is_not_tied_to_the_grant_is_closed() {
	run(async {
		let (data, disk) = (TempDir::new().unwrap(), Disk::new());
		let host = Host::start(data.path()).await;
		// The manifest asks for every query. The answer is an error with a text, which the guest
		// can fetch once.
		let body = [
			expect(
				11,
				"(call $call (i32.const 2080) (i32.const 20) (i32.const 2112) (i32.const 2))",
				-1,
			),
			"(call $fail (i32.const 4096)
			(i32.wrap_i64 (call $take (i32.const 4096) (i32.const 512))))"
				.into(),
			expect(12, "(call $take (i32.const 4096) (i32.const 512))", 0),
			"(i32.const 2)".into(),
		]
		.concat();
		host.load_guest("asks", reads(), &reading_guest("", "", &body))
			.await;
		grant(&host, "asks", &[&disk.path(&["given"])]).await;
		let error = host.run("asks:run", json!("")).await.unwrap_err();
		assert!(
			error.contains("'query:libraries.info' is not open to extensions"),
			"{error}"
		);
		host.stop().await;
	});
}

/// Runs one guest that must be stopped, and shows that the daemon and the next job go on.
async fn stopped(host: &Host, id: &str, permissions: Value, wat: &str, expected: &str) {
	host.load_guest(id, permissions, wat).await;
	let mut job = host.dispatch(&format!("{id}:run"), json!("")).await;
	let error = in_time(id, job.finish()).await.unwrap_err();
	assert!(error.contains(expected), "{id}: {error}");
	assert_eq!(
		host.run("test-extension:counter", json!({ "target": 3 }))
			.await
			.unwrap(),
		"Counted 3/3"
	);
}

#[test]
fn a_guest_that_uses_up_a_resource_is_stopped_and_the_daemon_goes_on() {
	run(async {
		let (data, disk) = (TempDir::new().unwrap(), Disk::new());
		let host = reader(data.path()).await;
		let note = disk.path(&["given", "note.txt"]);
		let nothing = json!({ "methods": [] });

		let endless = guest("", "(loop $forever (br $forever)) (i32.const 0)");
		let out_of_fuel = "ran out of fuel";
		let little_fuel = json!({ "methods": [], "max_fuel": 10_000_000 });
		stopped(&host, "loops", little_fuel.clone(), &endless, out_of_fuel).await;
		// The limit of the host holds without one in the manifest.
		stopped(&host, "loops-on", nothing.clone(), &endless, out_of_fuel).await;
		// Each fill is one instruction and writes 64 KiB, so it must pay for more than one.
		let fills = guest(
			"",
			"(loop $forever
			(memory.fill (i32.const 65536) (i32.const 1) (i32.const 65536))
			(br $forever))
		(i32.const 0)",
		);
		stopped(&host, "fills", little_fuel, &fills, out_of_fuel).await;

		let grows = guest(
			"",
			"(loop $forever (drop (memory.grow (i32.const 16))) (br $forever)) (i32.const 0)",
		);
		let memory = json!({ "methods": [], "max_memory_mb": 8 });
		stopped(&host, "grows", memory, &grows, "memory limit").await;

		let recurses = guest(
			"(func $deeper (param i32) (result i32)
			(i32.add (i32.const 1) (call $deeper (local.get 0))))",
			"(call $deeper (i32.const 1))",
		);
		stopped(&host, "recurses", nothing, &recurses, "stack").await;

		let opens = reading_guest(
			&note,
			"",
			"(loop $forever (drop (call $open (i32.const 1024) $path_len)) (br $forever))
		(i32.const 0)",
		);
		let rate = json!({
			"methods": ["vdfs.read"],
			"rate_limits": { "requests_per_minute": 50 },
		});
		stopped(
			&host,
			"calls",
			rate,
			&opens,
			"limit of 50 calls in a minute",
		)
		.await;

		let reads_much = reading_guest(
			&note,
			"",
			"(drop (call $read (i64.const 1) (i64.const 0) (i32.const 4096) (i32.const 2000)))
		(i32.const 0)",
		);
		let answer = json!({ "methods": ["vdfs.read"], "max_response_bytes": 1000 });
		stopped(
			&host,
			"reads-much",
			answer,
			&reads_much,
			"limit of 1000 bytes",
		)
		.await;

		// A listing has more than ten bytes, and the host knows that only once it has it.
		let lists = reading_guest(
			"",
			&listing_data(&disk.path(&["given"])),
			&format!("{MEASURE_LISTING} (drop {CALL_LISTING}) (i32.const 0)"),
		);
		host.load_guest(
			"lists-much",
			json!({ "methods": ["query:"], "max_response_bytes": 10 }),
			&lists,
		)
		.await;
		grant(&host, "lists-much", &[&disk.path(&["given"])]).await;
		let error = host.run("lists-much:run", json!("")).await.unwrap_err();
		assert!(error.contains("limit of 10 bytes"), "{error}");
		host.stop().await;
	});
}

#[test]
fn a_module_that_needs_more_than_its_limits_does_not_load() {
	run(async {
		let data = TempDir::new().unwrap();
		let host = Host::start(data.path()).await;
		for (id, change, expected) in [
		(
			"memory",
			("\"memory\") 2)", "\"memory\") 200)"),
			"may use 8 MiB",
		),
		(
			"table",
			("(global $heap", "(table 20000 funcref) (global $heap"),
			"may use 10000",
		),
		(
			"init",
			(
				"(func (export \"plugin_init\") (result i32)",
				"(func (export \"plugin_init\") (result i32) (loop $forever (br $forever))",
			),
			"ran out of fuel",
		),
		(
			"start",
			(
				"(global $heap",
				"(start $early) (func $early (call $log (i32.const 1) (i32.const 0) (i32.const 1)))
				(global $heap",
			),
			"memory that it does not own",
		),
		(
			"calls-early",
			(
				"(func (export \"plugin_init\") (result i32)",
				"(func (export \"plugin_init\") (result i32) (drop (call $check_interrupt))",
			),
			"only allowed in a job",
		),
		(
			// Changes the first letter of the name for each job.
			"many-jobs",
			(
				"(func (export \"plugin_init\") (result i32)",
				"(func (export \"plugin_init\") (result i32) (local $i i32)
				(loop $next
					(local.set $i (i32.add (local.get $i) (i32.const 1)))
					(i32.store8 (i32.const 16) (local.get $i))
					(drop (call $register_job
						(i32.const 16) (i32.const 3) (i32.const 16) (i32.const 3) (i32.const 1)))
					(br_if $next (i32.lt_u (local.get $i) (i32.const 120))))",
			),
			"more than 100 jobs",
		),
	] {
		let wat = guest("", "(i32.const 0)").replace(change.0, change.1);
		let permissions = json!({
			"methods": [],
			"max_memory_mb": 8,
			"max_fuel": 1_000_000,
		});
		host.install(id, &manifest(id, permissions), wat.as_bytes());
		let error = host
			.plugins()
			.read()
			.await
			.load_plugin(id)
			.await
			.expect_err(id);
		assert!(
			matches!(
				error,
				PluginError::CompilationFailed(_) | PluginError::InstantiationFailed(_)
			),
			"{id}: {error}"
		);
		assert!(error.to_string().contains(expected), "{id}: {error}");
	}
		let plugins = host.plugins().read().await;
		assert!(plugins.job_registry().list_all_jobs().is_empty());
		drop(plugins);
		host.stop().await;
	});
}

#[test]
fn a_flood_of_log_lines_is_cut() {
	run(async {
		let data = TempDir::new().unwrap();
		let host = Host::start(data.path()).await;
		let floods = guest(
			r#"(data (i32.const 1024) "a line of the guest")"#,
			"(call $warn (i32.const 1024) (i32.const 19))
		(loop $next
			(call $log (i32.const 1) (i32.const 1024) (i32.const 19))
			(local.set $i (i32.add (local.get $i) (i32.const 1)))
			(br_if $next (i32.lt_u (local.get $i) (i32.const 5000))))
		(i32.const 0)",
		);
		// Imports come before everything else in a module.
		let import = r#"(import "wingdrive" "job_add_warning" (func $warn (param i32 i32)))"#;
		let floods = floods.replacen("(module", &format!("(module {import}"), 1);
		host.load_guest("floods", json!({ "methods": [] }), &floods)
			.await;
		let mut job = host.dispatch("floods:run", json!("")).await;
		job.finish().await.unwrap();
		let log = std::fs::read_to_string(&job.log).unwrap();
		assert!(log.contains("Warning: a line of the guest"));
		assert_eq!(log.matches("a line of the guest").count(), 600);
		let dropped: usize = log
			.lines()
			.filter_map(|line| line.strip_suffix(" log lines dropped"))
			.filter_map(|line| line.rsplit(' ').next()?.parse::<usize>().ok())
			.sum();
		assert_eq!(dropped, 4401, "{log}");
		host.stop().await;
	});
}

#[test]
fn a_guest_that_passes_a_bad_pointer_or_text_is_stopped() {
	run(async {
		let (data, disk) = (TempDir::new().unwrap(), Disk::new());
		let host = reader(data.path()).await;
		let not_owned = "memory that it does not own";
		// The guest has two pages, so its memory ends at 131072. The last pair overflows an i32.
		for (index, (ptr, len)) in [(131072, 1), (131070, 3), (-1, 2), (1024, -1)]
			.into_iter()
			.enumerate()
		{
			let range = format!("(i32.const {ptr}) (i32.const {len})");
			for (name, call, expected) in [
				(
					"log",
					format!("(call $log (i32.const 1) {range})"),
					not_owned,
				),
				(
					"progress",
					format!("(call $progress (f32.const 0) {range})"),
					not_owned,
				),
				("fail", format!("(call $fail {range})"), not_owned),
				(
					"read",
					format!("(drop (call $read (i64.const 1) (i64.const 0) {range}))"),
					not_owned,
				),
				("take", format!("(drop (call $take {range}))"), not_owned),
				(
					"checkpoint",
					format!("(drop (call $checkpoint {range}))"),
					if len == -1 { "are allowed" } else { not_owned },
				),
				(
					"open",
					format!("(drop (call $open {range}))"),
					if len == -1 { "are allowed" } else { not_owned },
				),
				(
					"method",
					format!("(drop (call $call {range} (i32.const 0) (i32.const 0)))"),
					if len == -1 { "are allowed" } else { not_owned },
				),
				(
					"payload",
					format!("(drop (call $call (i32.const 0) (i32.const 0) {range}))"),
					if len == -1 { "are allowed" } else { not_owned },
				),
			] {
				let id = format!("{name}-{index}");
				let wat = reading_guest("", "", &format!("{call} (i32.const 0)"));
				host.load_guest(&id, reads(), &wat).await;
				let result = host.run(&format!("{id}:run"), json!("")).await;
				assert!(
					result.as_ref().is_err_and(|error| error.contains(expected)),
					"{id}: {result:?}"
				);
			}
		}

		let not_text = reading_guest(
			"",
			r#"(data (i32.const 5000) "\ff\fe")"#,
			"(drop (call $open (i32.const 5000) (i32.const 2))) (i32.const 0)",
		);
		stopped(&host, "not-text", reads(), &not_text, "not UTF-8").await;

		let registers_late = guest(
			"",
			"(call $register_job
			(i32.const 16) (i32.const 3) (i32.const 16) (i32.const 3) (i32.const 1))",
		);
		stopped(
			&host,
			"registers-late",
			json!({ "methods": [] }),
			&registers_late,
			"only allowed while the extension loads",
		)
		.await;

		// An allocator that hands out memory outside the guest does not make the host write there.
		let bad_alloc =
			guest("", "(i32.const 0)").replace("(global.get $heap)\n", "(i32.const 131071)\n");
		stopped(
			&host,
			"bad-alloc",
			json!({ "methods": [] }),
			&bad_alloc,
			"memory outside the guest",
		)
		.await;
		let _ = disk;
		host.stop().await;
	});
}

#[test]
fn a_guest_that_ignores_a_cancel_is_stopped() {
	run(async {
		let data = TempDir::new().unwrap();
		let host = Host::start(data.path()).await;
		for (id, body) in [
			// Never calls the host again, so it runs out of fuel.
			("deaf", "(loop $forever (br $forever))"),
			// Calls the host all the time and never looks at the answer.
			(
				"stubborn",
				"(loop $forever (drop (call $check_interrupt)) (br $forever))",
			),
		] {
			let wat = guest(
				r#"(data (i32.const 1024) "working")"#,
				&format!(
					"(call $progress (f32.const 0.5) (i32.const 1024) (i32.const 7))
				{body} (i32.const 0)"
				),
			);
			host.load_guest(id, json!({ "methods": [] }), &wat).await;
			let job = host.dispatch(&format!("{id}:run"), json!("")).await;
			tokio::time::sleep(Duration::from_millis(300)).await;
			host.cancel(job.id).await;
			assert!(host.library.jobs().get_job(job.id).await.is_none());
		}
		host.stop().await;
	});
}
