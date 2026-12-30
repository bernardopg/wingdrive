//! An import that is large, slow, cut short or killed.
//!
//! The killed imports are real: this test binary starts itself as another process, which imports
//! until the test kills it.

mod support;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::time::Duration;

use serde_json::json;
use sqlx::SqlitePool;
use support::{wait_for, Stuck};
use wing_archive::adapter::script::ScriptAdapter;
use wing_archive::{Engine, EngineConfig, Error, SyncPhase};

const MANIFEST: &str = r#"
[adapter]
id = "notes"
name = "Notes"
version = "1.0.0"
contract = 1
platforms = ["linux", "macos", "windows"]
[adapter.runtime]
kind = "python3"
entry = "sync.py"
timeout = TIMEOUT
[adapter.permissions]
read = ["{config.folder}"]
[data_type]
id = "note"
name = "Note"
[models.note]
fields.title = "string"
fields.body = "text"
many_to_many = ["note"]
[search]
primary_model = "note"
title = "title"
preview = "body"
search_fields = ["title", "body"]
"#;

/// Prints `notes` notes, each linked to the one before it, and a cursor after every 100. It goes on
/// from the cursor it gets. Before note `hold` it waits for the file `go` in its folder.
const SYNC: &str = r#"
import json, os, sys, time
job = json.load(sys.stdin)
config, first = job["config"], int(job["cursor"] or 0)
for n in range(first, config["notes"]):
    if n == config.get("hold"):
        sys.stdout.flush()
        while not os.path.exists(os.path.join(config["folder"], "go")):
            time.sleep(0.01)
    print(json.dumps({"upsert": "note", "external_id": f"n{n}", "fields": {
        "title": f"Note {n}", "body": f"unique{n}x " + "some words of a note " * 40}}))
    if n > 0:
        print(json.dumps({"link": "note", "id": f"n{n}", "to": "note", "to_id": f"n{n - 1}"}))
    if n % 100 == 99:
        print(json.dumps({"cursor": str(n + 1)}))
print(json.dumps({"cursor": str(config["notes"])}))
"#;

async fn engine(dir: &Path) -> Engine {
	let engine = Engine::new(EngineConfig {
		data_dir: dir.join("library"),
	})
	.await
	.unwrap();
	let adapter = ScriptAdapter::from_dir(&dir.join("adapter")).unwrap();
	engine.adapters().register(Arc::new(adapter));
	engine
}

/// An engine with a source that has not synced yet.
async fn library(dir: &Path, timeout: u32, config: serde_json::Value) -> (Engine, String) {
	let adapter = dir.join("adapter");
	std::fs::create_dir_all(&adapter).unwrap();
	std::fs::create_dir_all(dir.join("folder")).unwrap();
	let manifest = MANIFEST.replace("TIMEOUT", &timeout.to_string());
	std::fs::write(adapter.join("adapter.toml"), manifest).unwrap();
	std::fs::write(adapter.join("sync.py"), SYNC).unwrap();
	let engine = engine(dir).await;
	let config = with_folder(dir, config);
	let source = engine
		.create_source("Notes", "notes", config)
		.await
		.unwrap();
	(engine, source.id)
}

fn with_folder(dir: &Path, mut config: serde_json::Value) -> serde_json::Value {
	config["folder"] = json!(dir.join("folder"));
	config
}

fn database(engine: &Engine, source: &str) -> PathBuf {
	engine.sources().source_dir(source).unwrap().join("data.db")
}

async fn number(pool: &SqlitePool, sql: &'static str) -> i64 {
	sqlx::query_scalar(sql).fetch_one(pool).await.unwrap()
}

/// Longer than anything here takes, so that a test which waits in vain ends.
const LIMIT: Duration = Duration::from_secs(60);

const STORED: &str = "SELECT COUNT(*) FROM notes";
const SCREENED: &str = "SELECT COUNT(*) FROM notes WHERE _safety_verdict = 'safe'";

/// While an adapter is slow, what it printed is already stored and counted, the source says that
/// it is importing, and a search answers.
#[tokio::test]
async fn an_import_shows_its_progress_and_searches_answer() {
	let dir = tempfile::tempdir().unwrap();
	let (engine, source) = library(dir.path(), 60, json!({"notes": 700, "hold": 650})).await;
	let before = engine.get_source(&source).await.unwrap();
	assert_eq!((before.item_count, before.progress), (0, None));

	let engine = Arc::new(engine);
	let sync = tokio::spawn({
		let (engine, source) = (engine.clone(), source.clone());
		async move { engine.sync(&source).await }
	});
	let importing = wait_for("650 stored notes", || async {
		let source = engine.get_source(&source).await.unwrap();
		(source.item_count == 650).then_some(source)
	})
	.await;
	assert_eq!(importing.status, "syncing");
	assert!(!importing.is_stale());
	let progress = importing.progress.expect("progress");
	assert_eq!(progress.phase, SyncPhase::Importing);
	assert_eq!((progress.done, progress.total), (650, None));
	assert_eq!(
		engine.list_sources().await.unwrap()[0].progress,
		Some(progress)
	);
	let found = engine.search("unique600x", None).await.unwrap();
	assert!(!found.sources[0].failed);
	assert_eq!(found.sources[0].pending, 650, "stored, not screened yet");
	assert!(found.sources[0].source.progress.is_some());

	std::fs::write(dir.path().join("folder").join("go"), "").unwrap();
	assert_eq!(sync.await.unwrap().unwrap().records_upserted, 700);
	let done = engine.get_source(&source).await.unwrap();
	assert_eq!((done.item_count, done.progress), (700, None));
	assert_eq!(done.status, "idle");
	let found = engine.search("unique600x", None).await.unwrap();
	assert_eq!(found.results[0].external_id, "n600");
}

/// Somebody who reads the source, such as a backup, keeps no record from being stored.
#[tokio::test]
async fn a_reader_does_not_stop_an_import() {
	let dir = tempfile::tempdir().unwrap();
	let (engine, source) = library(dir.path(), 60, json!({"notes": 3})).await;
	let db = engine.sources().open(&source).await.unwrap();
	let mut read = db.pool().begin().await.unwrap();
	let stored: i64 = sqlx::query_scalar(STORED)
		.fetch_one(&mut *read)
		.await
		.unwrap();
	assert_eq!(stored, 0);

	let report = engine.sync(&source).await.unwrap();
	assert_eq!((report.error, report.records_upserted), (None, 3));
	assert_eq!(report.links_created, 2);
	read.rollback().await.unwrap();
	assert_eq!(number(db.pool(), STORED).await, 3);
	assert_eq!(number(db.pool(), SCREENED).await, 3);
}

/// A database that refuses a record ends the import. Before, the import went on and stored a
/// cursor past the record, which no later sync brought back.
#[tokio::test]
async fn an_import_that_cannot_write_fails_and_loses_nothing() {
	let dir = tempfile::tempdir().unwrap();
	let (engine, source) = library(dir.path(), 60, json!({"notes": 250})).await;
	let db = engine.sources().open(&source).await.unwrap();
	sqlx::raw_sql(
		"CREATE TRIGGER full BEFORE INSERT ON notes WHEN new.external_id = 'n150' \
		 BEGIN SELECT RAISE(ABORT, 'the disk is full'); END",
	)
	.execute(db.pool())
	.await
	.unwrap();
	let error = engine.sync(&source).await.unwrap_err();
	assert!(error.to_string().contains("the disk is full"), "{error}");
	let failed = engine.get_source(&source).await.unwrap();
	assert_eq!((failed.status.as_str(), failed.item_count), ("error", 150));
	assert_eq!(number(db.pool(), SCREENED).await, 150);
	assert_eq!(
		db.get_cursor("default").await.unwrap().as_deref(),
		Some("100")
	);

	sqlx::raw_sql("DROP TRIGGER full")
		.execute(db.pool())
		.await
		.unwrap();
	engine.sync(&source).await.unwrap();
	assert_eq!(number(db.pool(), STORED).await, 250);
	assert_eq!(number(db.pool(), SCREENED).await, 250);
}

/// An adapter that hangs is stopped at its timeout, and what it printed stays.
#[tokio::test]
async fn an_import_that_hangs_keeps_what_it_stored() {
	let dir = tempfile::tempdir().unwrap();
	let (engine, source) = library(dir.path(), 2, json!({"notes": 700, "hold": 120})).await;
	let report = engine.sync(&source).await.unwrap();
	assert!(report.error.unwrap().contains("adapter stopped after 2 s"));
	assert_eq!(report.records_upserted, 120);
	let db = engine.sources().open(&source).await.unwrap();
	assert_eq!(number(db.pool(), SCREENED).await, 120);
	let source = engine.get_source(&source).await.unwrap();
	assert_eq!((source.status.as_str(), source.item_count), ("error", 120));
}

/// Whether a process whose arguments name a file in `dir` runs.
#[cfg(target_os = "linux")]
fn adapter_runs(dir: &Path) -> bool {
	let dir = dir.to_str().unwrap().as_bytes();
	let processes = std::fs::read_dir("/proc").unwrap().flatten();
	processes
		.filter_map(|process| std::fs::read(process.path().join("cmdline")).ok())
		.any(|line| line.windows(dir.len()).any(|part| part == dir))
}

/// A person who stops an import does not wait for it. The adapter ends, the source says that its
/// sync did not finish, and what was stored stays and can be screened without the adapter.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_stopped_import_ends_at_once() {
	let dir = tempfile::tempdir().unwrap();
	let (engine, source) = library(dir.path(), 300, json!({"notes": 700, "hold": 650})).await;
	let stop = tokio::sync::Notify::new();
	let sync = engine.sync_until(&source, serde_json::Map::new(), stop.notified());
	let stopping = async {
		wait_for("650 stored notes", || async {
			let source = engine.get_source(&source).await.unwrap();
			(source.item_count == 650).then_some(())
		})
		.await;
		assert!(adapter_runs(dir.path()));
		stop.notify_one();
		std::time::Instant::now()
	};
	let both = async { tokio::join!(sync, stopping) };
	let (result, stopped) = tokio::time::timeout(LIMIT, both)
		.await
		.expect("the import stops");
	assert!(matches!(result, Err(Error::Stopped)), "{result:?}");
	let took = stopped.elapsed();
	assert!(took.as_secs() < 5, "stopping took {took:?}");
	wait_for("the end of the adapter", || async {
		(!adapter_runs(dir.path())).then_some(())
	})
	.await;

	let after = engine.get_source(&source).await.unwrap();
	assert_eq!((after.status.as_str(), after.progress), ("error", None));
	assert_eq!(after.item_count, 650);
	assert_eq!(engine.screen_pending().await.unwrap(), 650);
	let found = engine.search("unique600x", None).await.unwrap();
	assert_eq!(found.results[0].external_id, "n600");

	std::fs::write(dir.path().join("folder").join("go"), "").unwrap();
	assert_eq!(engine.sync(&source).await.unwrap().error, None);
	let done = engine.get_source(&source).await.unwrap();
	assert_eq!((done.status.as_str(), done.item_count), ("idle", 700));
}

/// The second sync of a source waits for the first, and stopping it leaves the first alone.
#[tokio::test]
async fn a_sync_that_waits_for_its_turn_can_be_stopped() {
	let dir = tempfile::tempdir().unwrap();
	let (engine, source) = library(dir.path(), 60, json!({"notes": 3, "hold": 2})).await;
	let engine = Arc::new(engine);
	let first = tokio::spawn({
		let (engine, source) = (engine.clone(), source.clone());
		async move { engine.sync(&source).await }
	});
	wait_for("the first sync", || async {
		let source = engine.get_source(&source).await.unwrap();
		(source.status == "syncing").then_some(())
	})
	.await;
	let second = engine.sync_until(&source, serde_json::Map::new(), async {});
	let second = tokio::time::timeout(LIMIT, second)
		.await
		.expect("the second sync stops");
	assert!(matches!(second, Err(Error::Stopped)), "{second:?}");
	assert_eq!(engine.get_source(&source).await.unwrap().status, "syncing");
	std::fs::write(dir.path().join("folder").join("go"), "").unwrap();
	assert_eq!(first.await.unwrap().unwrap().records_upserted, 3);
	assert_eq!(engine.get_source(&source).await.unwrap().status, "idle");
}

/// A sync that brings the same records writes neither the records nor the search indexes, and
/// storing that a record was embedded does not write the indexes either.
#[tokio::test]
async fn unchanged_records_are_not_written_again() {
	let dir = tempfile::tempdir().unwrap();
	let (engine, source) = library(dir.path(), 60, json!({"notes": 50})).await;
	engine.sync(&source).await.unwrap();
	let db = engine.sources().open(&source).await.unwrap();
	let state = || async {
		let index = "SELECT group_concat(id || ':' || length(block)) FROM \
			(SELECT * FROM search_index_data ORDER BY id)";
		let index: String = sqlx::query_scalar(index)
			.fetch_one(db.pool())
			.await
			.unwrap();
		let times = "SELECT group_concat(indexed_at || _embedded_at) FROM notes";
		let times: String = sqlx::query_scalar(times)
			.fetch_one(db.pool())
			.await
			.unwrap();
		(index, times)
	};
	sqlx::raw_sql("UPDATE notes SET indexed_at = '2026-01-01 00:00:00'")
		.execute(db.pool())
		.await
		.unwrap();
	let before = state().await;
	sqlx::raw_sql("DELETE FROM _sync_state")
		.execute(db.pool())
		.await
		.unwrap();
	let report = engine.sync(&source).await.unwrap();
	assert_eq!(report.records_upserted, 50);
	assert_eq!(state().await, before);

	let ids: Vec<String> = sqlx::query_scalar("SELECT id FROM notes")
		.fetch_all(db.pool())
		.await
		.unwrap();
	db.mark_embedded(&ids).await.unwrap();
	assert_eq!(state().await.0, before.0);
}

const CHILD_FOLDER: &str = "WING_IMPORT_TEST_FOLDER";
const CHILD_READS: &str = "WING_IMPORT_TEST_READS";

/// Not a test of its own: the process that [`a_killed_import_goes_on`] starts and kills.
#[tokio::test]
async fn import_in_another_process() {
	let Some(dir) = std::env::var_os(CHILD_FOLDER) else {
		return;
	};
	let mut engine = engine(Path::new(&dir)).await;
	if let Ok(reads) = std::env::var(CHILD_READS) {
		engine = engine.with_screener(Arc::new(Stuck::after(reads.parse().unwrap())));
	}
	let source = engine.list_sources().await.unwrap().remove(0);
	engine.sync(&source.id).await.unwrap();
}

fn start_import(dir: &Path, reads: Option<usize>) -> Child {
	let mut command = Command::new(std::env::current_exe().unwrap());
	command
		.args(["--exact", "import_in_another_process", "--test-threads=1"])
		.env(CHILD_FOLDER, dir)
		.stdout(Stdio::null())
		.stderr(Stdio::null());
	if let Some(reads) = reads {
		command.env(CHILD_READS, reads.to_string());
	}
	command.spawn().unwrap()
}

/// Where a killed import had come.
enum KillAt {
	/// The adapter waits before this note, and what it printed is stored.
	Waiting(i64),
	/// In the middle of the work: as soon as this many notes are stored.
	Storing(i64),
	/// The screening waits after this many batches of 64 notes.
	ScreeningStuck(usize),
	/// In the middle of the screening: as soon as this many notes have a verdict.
	Screening(i64),
}

/// Kills an import at six points. After each the database is whole and its cursor covers only
/// notes that are there, and at the end every note is there once, with the id it had.
#[tokio::test]
async fn a_killed_import_goes_on() {
	const NOTES: i64 = 3000;
	let dir = tempfile::tempdir().unwrap();
	let (engine, source) = library(dir.path(), 300, json!({ "notes": NOTES })).await;
	let database = database(&engine, &source);
	let url = format!("sqlite:{}", database.display());
	let mut ids: HashMap<String, String> = HashMap::new();
	let mut killed = 0;

	for kill_at in [
		KillAt::Waiting(150),
		KillAt::Storing(600),
		KillAt::Waiting(1730),
		KillAt::Storing(2300),
		KillAt::ScreeningStuck(20),
		KillAt::Screening(1800),
	] {
		let (hold, reads) = match kill_at {
			KillAt::Waiting(note) => (Some(note), None),
			KillAt::ScreeningStuck(reads) => (None, Some(reads)),
			_ => (None, None),
		};
		let config = with_folder(dir.path(), json!({ "notes": NOTES, "hold": hold }));
		engine
			.update_source(&source, None, Some(&config))
			.await
			.unwrap();

		let mut child = start_import(dir.path(), reads);
		let pool = SqlitePool::connect(&url).await.unwrap();
		let reached = || async {
			let done = match kill_at {
				KillAt::Waiting(notes) => number(&pool, STORED).await == notes,
				KillAt::Storing(notes) => number(&pool, STORED).await >= notes,
				// Of 1,280 verdicts at least the first full batch is committed.
				KillAt::ScreeningStuck(_) => number(&pool, SCREENED).await >= 512,
				KillAt::Screening(notes) => number(&pool, SCREENED).await >= notes,
			};
			done.then_some(())
		};
		wait_for("the point to kill the import at", reached).await;
		pool.close().await;
		// SIGKILL, or TerminateProcess on Windows: nothing in the process can react to it.
		child.kill().unwrap();
		if !child.wait().unwrap().success() {
			killed += 1;
		}

		let pool = SqlitePool::connect(&url).await.unwrap();
		let check: String = sqlx::query_scalar("PRAGMA integrity_check")
			.fetch_one(&pool)
			.await
			.unwrap();
		assert_eq!(check, "ok");
		let covered = "SELECT CAST(value AS INTEGER) FROM _sync_state WHERE key = 'default'";
		let covered: i64 = sqlx::query_scalar(covered)
			.fetch_optional(&pool)
			.await
			.unwrap()
			.unwrap_or(0);
		let kept: i64 = sqlx::query_scalar(
			"SELECT COUNT(*) FROM notes WHERE CAST(substr(external_id, 2) AS INTEGER) < ?",
		)
		.bind(covered)
		.fetch_one(&pool)
		.await
		.unwrap();
		assert_eq!(kept, covered, "the cursor covers a note that was lost");
		let rows: Vec<(String, String)> = sqlx::query_as("SELECT external_id, id FROM notes")
			.fetch_all(&pool)
			.await
			.unwrap();
		for (external_id, id) in &rows {
			if let Some(earlier) = ids.get(external_id) {
				assert_eq!(id, earlier, "{external_id} was stored again");
			}
		}
		assert!(rows.len() >= ids.len(), "a stored note is gone");
		ids = rows.into_iter().collect();
		pool.close().await;
	}
	// The four that wait cannot have ended on their own; the others may win the race.
	assert!(killed >= 3, "only {killed} imports were killed");

	drop(engine);
	let engine = self::engine(dir.path()).await;
	let interrupted = engine.get_source(&source).await.unwrap();
	assert_eq!(interrupted.status, "error");
	assert_eq!(interrupted.item_count, NOTES);
	let config = with_folder(dir.path(), json!({ "notes": NOTES }));
	engine
		.update_source(&source, None, Some(&config))
		.await
		.unwrap();
	assert_eq!(engine.sync(&source).await.unwrap().error, None);

	let db = engine.sources().open(&source).await.unwrap();
	assert_eq!(number(db.pool(), STORED).await, NOTES);
	assert_eq!(number(db.pool(), SCREENED).await, NOTES);
	let links = "SELECT COUNT(*) FROM note_note";
	assert_eq!(number(db.pool(), links).await, NOTES - 1);
	let rows: Vec<(String, String)> = sqlx::query_as("SELECT external_id, id FROM notes")
		.fetch_all(db.pool())
		.await
		.unwrap();
	assert_eq!(rows.into_iter().collect::<HashMap<_, _>>(), ids);
	for index in ["search_index", "search_prefix"] {
		let sql = format!("INSERT INTO {index}({index}) VALUES ('integrity-check')");
		sqlx::query(sqlx::AssertSqlSafe(sql))
			.execute(db.pool())
			.await
			.unwrap();
	}
	for note in [0, 149, 150, 599, 1729, 2999] {
		let found = engine.search(&format!("unique{note}x"), None).await;
		let found: Vec<String> = found
			.unwrap()
			.results
			.into_iter()
			.map(|hit| hit.external_id)
			.collect();
		assert_eq!(found, [format!("n{note}")]);
	}
}
