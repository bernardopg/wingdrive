//! `sources.search` over two local sources that hold the same title, through the daemon's RPC
//! entry point: one is updated while the other fails, and the daemon restarts in between. Then a
//! sync that is cancelled, paused and cut by the end of the daemon.
//!
//! The sources read files of the test's own folder, so nothing uses the network. Every case
//! starts its own `Core`, which sets the process-wide device ID, so the file runs one at a time:
//!
//! ```bash
//! cargo test -p wing-core --test source_search_test -- --test-threads=1
//! ```

use std::{path::Path, sync::Arc, time::Duration};

use serde_json::{json, Value};
use tempfile::TempDir;
use uuid::Uuid;
use wing_core::{
	infra::{daemon::rpc::RpcServer, db::cipher::LibraryPassword, job::types::JobId},
	library::Library,
	Core,
};

const MANIFEST: &str = r#"
[adapter]
id = "lines"
name = "Lines"
summary = "Prints the notes of a local file"
version = "1.0.0"
author = "WingDrive"
license = "MIT"
contract = 1
platforms = ["linux", "macos", "windows"]

[adapter.runtime]
kind = "python3"
entry = "sync.py"

[adapter.permissions]
read = ["{config.file}"]

[[adapter.config]]
key = "file"
name = "File"
type = "string"
required = true

[data_type]
id = "note"
name = "Note"

[models.note]
fields.title = "string"
fields.body = "text"

[search]
primary_model = "note"
title = "title"
preview = "body"
search_fields = ["title", "body"]
"#;

/// Each line of the file is `id|title|body`; the line `fail` ends the sync as a service that is
/// down would, after the notes above it were stored, and the line `wait` hangs like a slow one.
const SYNC: &str = r#"
import json, sys, time
for line in open(json.load(sys.stdin)["config"]["file"], encoding="utf-8"):
    line = line.strip()
    if line == "fail":
        sys.exit("the service is down")
    if line == "wait":
        sys.stdout.flush()
        time.sleep(300)
    key, title, body = line.split("|")
    print(json.dumps({"upsert": "note", "external_id": key, "fields": {"title": title, "body": body}}))
"#;

fn install_adapter(data_dir: &Path) {
	let adapter = data_dir.join("adapters/installed/lines");
	std::fs::create_dir_all(&adapter).unwrap();
	std::fs::write(adapter.join("adapter.toml"), MANIFEST).unwrap();
	std::fs::write(adapter.join("sync.py"), SYNC).unwrap();
}

struct Daemon {
	core: Arc<Core>,
	library: Uuid,
}

impl Daemon {
	async fn rpc(&self, method: &str, input: Value) -> Value {
		RpcServer::execute_json_operation(method, Some(self.library), input, &self.core)
			.await
			.unwrap_or_else(|error| panic!("{method}: {error}"))
	}

	async fn create(&self, name: &str, file: &Path) -> Value {
		let created = self
			.rpc(
				"action:sources.create.input",
				json!({ "name": name, "adapter_id": "lines", "config": { "file": file } }),
			)
			.await;
		created["id"].clone()
	}

	async fn start_sync(&self, source: &Value) -> Uuid {
		let receipt = self
			.rpc("action:sources.sync.input", json!({ "source_id": source }))
			.await;
		serde_json::from_value(receipt["id"].clone()).unwrap()
	}

	async fn library(&self) -> Arc<Library> {
		let library = self.core.libraries.get_library(self.library).await;
		library.expect("library")
	}

	/// Asks for the source until it is as `check` wants it.
	async fn wait_for(&self, source: &Value, check: impl Fn(&Value) -> bool) -> Value {
		let asks = async {
			loop {
				let source = self
					.rpc("query:sources.get", json!({ "source_id": source }))
					.await;
				if check(&source) {
					return source;
				}
				tokio::time::sleep(Duration::from_millis(20)).await;
			}
		};
		tokio::time::timeout(Duration::from_secs(60), asks)
			.await
			.expect("the source gets there")
	}

	/// Runs a sync job to its end; an adapter failure is a warning of the job, not its failure.
	async fn sync(&self, source: &Value) {
		let id = self.start_sync(source).await;
		let library = self.library().await;
		if let Some(job) = library.jobs().get_job(JobId(id)).await {
			tokio::time::timeout(Duration::from_secs(60), job.wait())
				.await
				.expect("the sync ends")
				.expect("the sync job runs");
		}
	}

	async fn search(&self, query: &str, source: Option<&Value>) -> Value {
		self.rpc(
			"query:sources.search",
			json!({ "query": query, "source_id": source, "limit": 10 }),
		)
		.await
	}
}

fn hits(found: &Value) -> Vec<(String, String)> {
	let mut hits: Vec<_> = found["hits"]
		.as_array()
		.unwrap()
		.iter()
		.map(|hit| {
			let text = |key: &str| hit[key].as_str().unwrap().to_string();
			(text("source_name"), text("external_id"))
		})
		.collect();
	hits.sort();
	hits
}

/// (name, matches, items, waiting, status, stale) of each searched source.
fn scope(found: &Value) -> Vec<(&str, u64, u64, u64, &str, bool)> {
	found["sources"]
		.as_array()
		.unwrap()
		.iter()
		.map(|searched| {
			let source = &searched["source"];
			assert_eq!(searched["failed"], false);
			(
				source["name"].as_str().unwrap(),
				searched["match_count"].as_u64().unwrap(),
				source["item_count"].as_u64().unwrap(),
				searched["pending_count"].as_u64().unwrap(),
				source["status"].as_str().unwrap(),
				source["stale"].as_bool().unwrap(),
			)
		})
		.collect()
}

fn pair(source: &str, id: &str) -> (String, String) {
	(source.to_string(), id.to_string())
}

#[tokio::test]
async fn one_source_updates_while_the_other_fails_and_recovers_after_a_restart() {
	let dir = TempDir::new().unwrap();
	let data_dir = dir.path().join("data");
	std::fs::create_dir_all(&data_dir).unwrap();
	install_adapter(&data_dir);
	let (home, work) = (dir.path().join("home.txt"), dir.path().join("work.txt"));
	std::fs::write(&home, "h1|Quarterly harness plan|at home\n").unwrap();
	std::fs::write(&work, "w1|Quarterly harness plan|at work\n").unwrap();

	let core = Arc::new(Core::new(data_dir.clone()).await.unwrap());
	let library = core
		.libraries
		.create_library("Sources", None, core.context.clone())
		.await
		.unwrap()
		.id();
	let daemon = Daemon { core, library };
	let home_id = daemon.create("Home", &home).await;
	let work_id = daemon.create("Work", &work).await;

	// Before the first sync there is nothing to find, and the answer says why.
	let found = daemon.search("harn", None).await;
	assert_eq!(
		scope(&found),
		[
			("Home", 0, 0, 0, "idle", true),
			("Work", 0, 0, 0, "idle", true)
		]
	);

	daemon.sync(&home_id).await;
	daemon.sync(&work_id).await;

	// Both sources hold the title; the hits tell them apart and `harn` finds `harness`.
	let found = daemon.search("harn", None).await;
	assert_eq!(hits(&found), [pair("Home", "h1"), pair("Work", "w1")]);
	assert_eq!(
		scope(&found),
		[
			("Home", 1, 1, 0, "idle", false),
			("Work", 1, 1, 0, "idle", false)
		]
	);
	assert_eq!(
		found,
		daemon.search("harn", None).await,
		"the order is fixed"
	);
	let work_synced = found["sources"][1]["source"]["last_synced"].clone();
	assert!(work_synced.is_string());

	// Searching one source leaves the other out of the hits and of the scope.
	let one = daemon.search("harn", Some(&work_id)).await;
	assert_eq!(hits(&one), [pair("Work", "w1")]);
	assert_eq!(scope(&one), [("Work", 1, 1, 0, "idle", false)]);

	// Home gains a note. Work stores one and then fails.
	std::fs::write(
		&home,
		"h1|Quarterly harness plan|at home\nh2|Harness review|new\n",
	)
	.unwrap();
	std::fs::write(&work, "w2|Harness budget|sent before the failure\nfail\n").unwrap();
	daemon.sync(&home_id).await;
	daemon.sync(&work_id).await;

	let expected_scope = [
		("Home", 2, 2, 0, "idle", false),
		("Work", 2, 2, 0, "error", true),
	];
	let found = daemon.search("harn", None).await;
	let expected_hits = hits(&found);
	assert!(expected_hits.contains(&pair("Work", "w2")));
	assert_eq!(expected_hits.len(), 4);
	assert_eq!(scope(&found), expected_scope);
	assert_eq!(
		found["sources"][1]["source"]["last_synced"], work_synced,
		"a failure does not count as a refresh"
	);
	let listed = daemon.rpc("query:sources.list", json!({})).await;
	let work_listed = listed
		.as_array()
		.unwrap()
		.iter()
		.find(|source| source["id"] == work_id)
		.unwrap();
	assert_eq!(work_listed["stale"], true);
	assert_eq!(work_listed["last_synced"], work_synced);

	// The state survives a restart, and the next good sync clears it.
	daemon.core.shutdown().await.unwrap();
	drop(daemon);
	let core = Arc::new(Core::new(data_dir).await.unwrap());
	let daemon = Daemon { core, library };
	let found = daemon.search("harn", None).await;
	assert_eq!(hits(&found), expected_hits);
	assert_eq!(scope(&found), expected_scope);
	assert_eq!(found["sources"][1]["source"]["last_synced"], work_synced);

	std::fs::write(&work, "w2|Harness budget|sent again\n").unwrap();
	daemon.sync(&work_id).await;
	let found = daemon.search("harn", None).await;
	assert_eq!(
		scope(&found),
		[
			("Home", 2, 2, 0, "idle", false),
			("Work", 2, 2, 0, "idle", false)
		]
	);
	assert_ne!(found["sources"][1]["source"]["last_synced"], work_synced);
	daemon.core.shutdown().await.unwrap();
}

/// Cancelling or pausing a sync, and closing the daemon, do not wait for a service that never
/// answers. The source is not left as syncing, and what was stored comes back to the search.
#[tokio::test]
async fn an_interrupted_sync_ends_at_once_and_loses_nothing() {
	const SOON: Duration = Duration::from_secs(10);
	let dir = TempDir::new().unwrap();
	let data_dir = dir.path().join("data");
	std::fs::create_dir_all(&data_dir).unwrap();
	install_adapter(&data_dir);
	let notes = dir.path().join("notes.txt");
	std::fs::write(&notes, "n1|Harness plan|old\n").unwrap();
	let core = Arc::new(Core::new(data_dir.clone()).await.unwrap());
	let library = core
		.libraries
		.create_library("Sources", None, core.context.clone())
		.await
		.unwrap()
		.id();
	let daemon = Daemon { core, library };
	let source = daemon.create("Notes", &notes).await;
	daemon.sync(&source).await;
	let good = daemon.wait_for(&source, |s| s["status"] == "idle").await;

	let ended = |source: &Value| {
		assert_eq!(source["status"], "error", "{source}");
		assert_eq!(source["progress"], Value::Null, "{source}");
		assert_eq!(source["last_synced"], good["last_synced"], "{source}");
	};
	let searchable = |count: u64| {
		let daemon = &daemon;
		async move {
			let asks = async {
				loop {
					let found = daemon.search("harness", None).await;
					let searched = &found["sources"][0];
					if searched["match_count"] == count && searched["pending_count"] == 0 {
						return;
					}
					tokio::time::sleep(Duration::from_millis(20)).await;
				}
			};
			tokio::time::timeout(Duration::from_secs(60), asks)
				.await
				.expect("the stored notes are found without another sync")
		}
	};

	std::fs::write(
		&notes,
		"n1|Harness plan|changed\nn2|Harness review|new\nwait\n",
	)
	.unwrap();
	let job = daemon.start_sync(&source).await;
	let importing = daemon.wait_for(&source, |s| s["item_count"] == 2).await;
	assert_eq!(importing["status"], "syncing");
	let jobs = daemon.library().await.jobs().clone();
	tokio::time::timeout(SOON, jobs.cancel_job(JobId(job)))
		.await
		.expect("a cancelled sync ends")
		.unwrap();
	ended(&daemon.wait_for(&source, |s| s["status"] != "syncing").await);
	searchable(2).await;

	std::fs::write(&notes, "n3|Harness notes|new\nwait\n").unwrap();
	let job = daemon.start_sync(&source).await;
	daemon.wait_for(&source, |s| s["item_count"] == 3).await;
	tokio::time::timeout(SOON, jobs.pause_job(JobId(job)))
		.await
		.expect("a paused sync ends")
		.unwrap();
	ended(&daemon.wait_for(&source, |s| s["status"] != "syncing").await);
	searchable(3).await;

	// Resuming the job syncs again from the cursor of the last good sync.
	std::fs::write(&notes, "n3|Harness notes|new\nn4|Harness end|new\n").unwrap();
	jobs.resume_job(JobId(job)).await.unwrap();
	let resumed = daemon.wait_for(&source, |s| s["status"] == "idle").await;
	assert_eq!(resumed["item_count"], 4);
	searchable(4).await;

	std::fs::write(&notes, "n5|Harness more|new\nwait\n").unwrap();
	daemon.start_sync(&source).await;
	daemon.wait_for(&source, |s| s["item_count"] == 5).await;
	drop(jobs);
	tokio::time::timeout(Duration::from_secs(30), daemon.core.shutdown())
		.await
		.expect("the daemon closes")
		.unwrap();
	drop(daemon);
	let core = Arc::new(Core::new(data_dir).await.unwrap());
	let daemon = Daemon { core, library };
	let after = daemon.wait_for(&source, |_| true).await;
	assert_eq!(
		(&after["status"], &after["item_count"]),
		(&json!("error"), &json!(5))
	);
	daemon.core.shutdown().await.unwrap();
}

/// The upgrade of the search indexes needs the library's password to read and write a source, so
/// it runs with the library's own connections.
#[tokio::test]
async fn a_protected_library_rebuilds_the_index_of_an_earlier_version() {
	let dir = TempDir::new().unwrap();
	let data_dir = dir.path().join("data");
	std::fs::create_dir_all(&data_dir).unwrap();
	install_adapter(&data_dir);
	let notes = dir.path().join("notes.txt");
	std::fs::write(&notes, "n1|Private harness plan|x\n").unwrap();

	let core = Arc::new(Core::new(data_dir).await.unwrap());
	let secret = LibraryPassword::new("correct horse".into());
	let library = core
		.libraries
		.create_library_with_password("Protected", None, core.context.clone(), Some(&secret))
		.await
		.unwrap();
	let path = library.path().to_owned();
	let daemon = Daemon {
		core,
		library: library.id(),
	};
	let source = daemon.create("Vault", &notes).await;
	daemon.sync(&source).await;
	let source_id = source.as_str().unwrap();

	let db = library
		.source_manager()
		.unwrap()
		.engine()
		.sources()
		.open(source_id)
		.await
		.unwrap();
	sqlx::raw_sql(
		"DROP TRIGGER search_prefix_ai; DROP TRIGGER search_prefix_ad; \
		 DROP TRIGGER search_prefix_au; DROP TABLE search_prefix;",
	)
	.execute(db.pool())
	.await
	.unwrap();
	db.pool().close().await;
	drop((db, library));

	let core = &daemon.core;
	core.libraries.close_library(daemon.library).await.unwrap();
	core.libraries
		.open_library_with_password(&path, core.context.clone(), Some(&secret))
		.await
		.unwrap();
	let found = daemon.search("harn", None).await;
	assert_eq!(hits(&found), [pair("Vault", "n1")]);

	let file = path.join("archive/sources").join(source_id).join("data.db");
	let bytes = std::fs::read(file).unwrap();
	assert_ne!(
		&bytes[..16],
		b"SQLite format 3\0",
		"the file stays encrypted"
	);
	for word in [&b"harness"[..], b"search_prefix"] {
		assert!(!bytes.windows(word.len()).any(|window| window == word));
	}
	daemon.core.shutdown().await.unwrap();
}
