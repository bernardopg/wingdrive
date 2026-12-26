//! Search over several sources: prefixes, one scale for every source, how current each source is,
//! and the upgrade of indexes written by earlier versions.

use serde_json::json;
use wing_archive::adapter::script::ScriptAdapter;
use wing_archive::source::SourceManager;
use wing_archive::{Engine, EngineConfig, SearchFilter, SourceInfo};

const MANIFEST: &str = r#"
[adapter]
id = "notes"
name = "Notes"
summary = "Prints the lines of a file"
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

[data_type]
id = "note"
name = "Note"

[models.note]
fields.title = "string"
fields.body = "text"
fields.date = "datetime"

[search]
primary_model = "note"
title = "title"
preview = "body"
search_fields = ["title", "body"]
date_field = "date"
"#;

/// Prints each note of `config.file`; a line `fail` ends the sync with an error, and a line
/// `wait` hangs it, as a slow service would.
const SYNC: &str = r#"
import json, sys, time
config = json.load(sys.stdin)["config"]
for line in open(config["file"], encoding="utf-8"):
    line = line.strip()
    if line == "fail":
        sys.exit("the service is down")
    if line == "wait":
        sys.stdout.flush()
        time.sleep(60)
    if line:
        key, title, body, date = line.split("|")
        print(json.dumps({"upsert": "note", "external_id": key,
                          "fields": {"title": title, "body": body, "date": date}}))
"#;

struct Library {
	dir: tempfile::TempDir,
	engine: Engine,
}

impl Library {
	async fn new() -> Self {
		let dir = tempfile::tempdir().unwrap();
		let adapter = dir.path().join("installed").join("notes");
		std::fs::create_dir_all(&adapter).unwrap();
		std::fs::write(adapter.join("adapter.toml"), MANIFEST).unwrap();
		std::fs::write(adapter.join("sync.py"), SYNC).unwrap();
		let engine = Self::engine(dir.path()).await;
		Self { dir, engine }
	}

	async fn engine(dir: &std::path::Path) -> Engine {
		let engine = Engine::new(EngineConfig {
			data_dir: dir.join("library"),
		})
		.await
		.unwrap();
		engine.adapters().register(std::sync::Arc::new(
			ScriptAdapter::from_dir(&dir.join("installed").join("notes")).unwrap(),
		));
		engine
	}

	/// What a new process finds after this one ends.
	async fn restart(self) -> Self {
		let Self { dir, engine } = self;
		drop(engine);
		let engine = Self::engine(dir.path()).await;
		Self { dir, engine }
	}

	fn write(&self, source: &str, notes: &str) {
		std::fs::write(self.dir.path().join(source), notes).unwrap();
	}

	async fn source(&self, name: &str, notes: &str) -> SourceInfo {
		self.write(name, notes);
		let file = self.dir.path().join(name);
		let source = self
			.engine
			.create_source(name, "notes", json!({ "file": file }))
			.await
			.unwrap();
		self.engine.sync(&source.id).await.unwrap();
		self.engine.get_source(&source.id).await.unwrap()
	}

	/// `source/external id` of each hit, in order.
	async fn search(&self, query: &str) -> Vec<String> {
		self.search_with(query, SearchFilter::default()).await
	}

	async fn search_with(&self, query: &str, filter: SearchFilter) -> Vec<String> {
		self.engine
			.search(query, Some(filter))
			.await
			.unwrap()
			.results
			.iter()
			.map(|hit| format!("{}/{}", hit.source_name, hit.external_id))
			.collect()
	}

	async fn run_sql(&self, source: &SourceInfo, sql: &'static str) {
		let db = self.engine.sources().open(&source.id).await.unwrap();
		sqlx::raw_sql(sql).execute(db.pool()).await.unwrap();
		db.pool().close().await;
	}
}

/// Turns the indexes into what versions before the prefix index wrote.
const DOWNGRADE: &str = "DROP TRIGGER search_prefix_ai; DROP TRIGGER search_prefix_ad; \
	DROP TRIGGER search_prefix_au; DROP TABLE search_prefix;";

async fn has_prefix_index(sources: &SourceManager, source: &SourceInfo) -> bool {
	// Read around `open`, which would upgrade the source.
	let path = sources.source_dir(&source.id).unwrap().join("data.db");
	let pool = sqlx::SqlitePool::connect(&format!("sqlite:{}", path.display()))
		.await
		.unwrap();
	let found: Option<(String,)> =
		sqlx::query_as("SELECT name FROM sqlite_master WHERE name = 'search_prefix'")
			.fetch_optional(&pool)
			.await
			.unwrap();
	pool.close().await;
	found.is_some()
}

#[tokio::test]
async fn prefixes_find_words_the_stemmer_shortens() {
	let library = Library::new().await;
	library
		.source("vault", "h|Test harness|Runs the gardens suite|2026-01-01")
		.await;

	for query in [
		"harn",
		"harness",
		"HARN",
		"garden",
		"gardening",
		"harn gardening",
	] {
		assert_eq!(library.search(query).await, ["vault/h"], "{query}");
	}
	assert!(library.search("harn missing").await.is_empty());

	let outcome = library.engine.search("harn gardening", None).await.unwrap();
	assert_eq!(
		outcome.results[0].snippet.as_deref(),
		Some("Test \u{2}harness\u{3}"),
		"the snippet marks the word the prefix found"
	);
	let outcome = library.engine.search("gardening", None).await.unwrap();
	assert_eq!(
		outcome.results[0].snippet.as_deref(),
		Some("Runs the \u{2}gardens\u{3} suite")
	);
}

#[tokio::test]
async fn an_index_of_an_earlier_version_is_rebuilt_when_the_source_opens() {
	let library = Library::new().await;
	let source = library
		.source(
			"vault",
			"h|Test harness|suite|2026-01-01\nq|Held harness|x|2026-01-01",
		)
		.await;
	library
		.run_sql(
			&source,
			"UPDATE notes SET _safety_verdict = 'quarantined' WHERE external_id = 'q'",
		)
		.await;
	library.run_sql(&source, DOWNGRADE).await;
	assert!(!has_prefix_index(library.engine.sources(), &source).await);

	// Several searches open the source at once; all of them get the rebuilt index.
	let (a, b, c) = tokio::join!(
		library.search("harn"),
		library.search("harn"),
		library.search("harn")
	);
	assert_eq!([&a, &b, &c], [&["vault/h"], &["vault/h"], &["vault/h"]]);

	// The rebuilt index follows later changes.
	library.write(
		"vault",
		"h|Test bench|suite|2026-01-01\nn|Harnesses|new|2026-01-01",
	);
	library.engine.sync(&source.id).await.unwrap();
	assert_eq!(library.search("harn").await, ["vault/n"]);
}

#[tokio::test]
async fn an_interrupted_rebuild_keeps_the_old_index_and_runs_again() {
	let library = Library::new().await;
	let source = library
		.source("vault", "h|Test harness|suite|2026-01-01")
		.await;
	library.run_sql(&source, DOWNGRADE).await;
	// The rebuild drops the old index before it reaches this name, where it stops: `DROP TABLE`
	// refuses a view.
	let path = library
		.engine
		.sources()
		.source_dir(&source.id)
		.unwrap()
		.join("data.db");
	let pool = sqlx::SqlitePool::connect(&format!("sqlite:{}", path.display()))
		.await
		.unwrap();
	sqlx::query("CREATE VIEW search_prefix AS SELECT 1")
		.execute(&pool)
		.await
		.unwrap();

	let outcome = library.engine.search("harness", None).await.unwrap();
	assert!(outcome.results.is_empty());
	assert!(
		outcome.sources[0].failed,
		"a source that cannot be searched says so"
	);
	let (indexed,): (i64,) =
		sqlx::query_as("SELECT COUNT(*) FROM search_index WHERE search_index MATCH 'harness'")
			.fetch_one(&pool)
			.await
			.expect("the old index is whole");
	assert_eq!(indexed, 1);

	sqlx::query("DROP VIEW search_prefix")
		.execute(&pool)
		.await
		.unwrap();
	pool.close().await;
	let library = library.restart().await;
	assert_eq!(library.search("harn").await, ["vault/h"]);
}

/// An adapter update that adds a model creates its table without leaving an empty prefix index
/// behind, which would look like an upgraded one.
#[tokio::test]
async fn an_adapter_update_with_a_new_model_still_upgrades_the_index() {
	let library = Library::new().await;
	let source = library
		.source("vault", "h|Test harness|suite|2026-01-01")
		.await;
	library.run_sql(&source, DOWNGRADE).await;

	let manifest = MANIFEST.replace(
		"[search]",
		"[models.tag]\nfields.name = \"string\"\n\n[search]",
	);
	let adapter = library.dir.path().join("installed").join("notes");
	std::fs::write(adapter.join("adapter.toml"), manifest).unwrap();
	let library = library.restart().await;
	library.write("vault", "");
	assert_eq!(library.engine.sync(&source.id).await.unwrap().error, None);
	assert_eq!(library.search("harn").await, ["vault/h"]);
}

/// Words weigh the same in every source: with each source's own statistics, `beta` was worthless
/// in the source where most notes have it, so a long note that mentions it once elsewhere won.
#[tokio::test]
async fn hits_of_every_source_are_ranked_on_one_scale() {
	let library = Library::new().await;
	let about: String = (0..6)
		.map(|n| format!("beta{n}|Beta|beta beta plan {n}|2026-01-01\n"))
		.collect();
	library.source("about", &about).await;
	let mut other: String = (0..30)
		.map(|n| format!("x{n}|Other {n}|unrelated words here|2026-01-01\n"))
		.collect();
	other.push_str("mention|Diary|a long entry about many other things that names beta once near its end|2026-01-01\n");
	library.source("other", &other).await;

	let hits = library.search("beta").await;
	assert_eq!(hits.len(), 7);
	assert_eq!(hits[6], "other/mention", "{hits:?}");
	for _ in 0..5 {
		assert_eq!(
			library.search("beta").await,
			hits,
			"the order never changes"
		);
	}

	// The limit cuts the merged order; the counts still cover every match.
	let outcome = library
		.engine
		.search(
			"beta",
			Some(SearchFilter {
				limit: Some(2),
				..Default::default()
			}),
		)
		.await
		.unwrap();
	assert_eq!(outcome.results.len(), 2);
	assert!(outcome.results[0].score >= outcome.results[1].score);
	let counts: Vec<_> = outcome
		.sources
		.iter()
		.map(|s| (s.source.name.as_str(), s.matches))
		.collect();
	assert_eq!(counts, [("about", 6), ("other", 1)]);
}

#[tokio::test]
async fn filters_keep_dates_and_data_types_inside_the_range() {
	let library = Library::new().await;
	library
		.source(
			"vault",
			"old|Plan|a|2025-01-01\nmid|Plan|a|2026-01-01\nnew|Plan|a|2027-01-01",
		)
		.await;
	let within = |after: Option<&str>, before: Option<&str>| SearchFilter {
		date_after: after.map(str::to_string),
		date_before: before.map(str::to_string),
		sort_by_date: true,
		..Default::default()
	};
	assert_eq!(
		library.search_with("plan", within(None, None)).await,
		["vault/new", "vault/mid", "vault/old"]
	);
	assert_eq!(
		library
			.search_with("plan", within(Some("2025-06-01"), Some("2026-06-01")))
			.await,
		["vault/mid"]
	);
	let other_type = SearchFilter {
		data_type: Some("email".into()),
		..Default::default()
	};
	assert!(library.search_with("plan", other_type).await.is_empty());
}

#[tokio::test]
async fn a_failed_sync_keeps_the_last_good_time_and_counts_what_is_stored() {
	let library = Library::new().await;
	let source = library
		.source("vault", "a|Plan|one|2026-01-01\nb|Plan|two|2026-01-01")
		.await;
	assert_eq!((source.item_count, source.is_stale()), (2, false));
	let good = source.last_synced.clone().expect("synced");

	library.write("vault", "c|Plan|three|2026-01-01\nfail");
	let report = library.engine.sync(&source.id).await.unwrap();
	assert!(report.error.unwrap().contains("the service is down"));

	let outcome = library.engine.search("plan", None).await.unwrap();
	let vault = &outcome.sources[0];
	assert_eq!(vault.source.status, "error");
	assert!(vault.source.is_stale());
	assert_eq!(vault.source.last_synced.as_ref(), Some(&good));
	assert_eq!(vault.source.item_count, 3, "every stored item is counted");
	assert_eq!(vault.matches, 2);
	assert_eq!(vault.pending, 1, "the new note waits for the screening");

	// The next good sync clears all of it.
	library.write("vault", "");
	library.engine.sync(&source.id).await.unwrap();
	let outcome = library.engine.search("plan", None).await.unwrap();
	let vault = &outcome.sources[0];
	assert!(!vault.source.is_stale());
	assert_ne!(vault.source.last_synced.as_ref(), Some(&good));
	assert_eq!((vault.matches, vault.pending), (3, 0));
}

/// A source whose records cannot be read loses its own hits, not those of the others.
#[tokio::test]
async fn one_broken_source_leaves_the_others_searchable() {
	let library = Library::new().await;
	library.source("good", "a|Plan|one|2026-01-01").await;
	let bad = library.source("bad", "a|Plan|one|2026-01-01").await;
	library
		.run_sql(&bad, "ALTER TABLE notes RENAME COLUMN date TO day")
		.await;

	let outcome = library.engine.search("plan", None).await.unwrap();
	let hits: Vec<_> = outcome.results.iter().map(|h| &h.source_name).collect();
	assert_eq!(hits, ["good"]);
	let sources: Vec<_> = outcome
		.sources
		.iter()
		.map(|s| (s.source.name.as_str(), s.matches, s.failed))
		.collect();
	assert_eq!(sources, [("bad", 0, true), ("good", 1, false)]);
}

/// Counting the waiting notes runs for every search, so it must not read their text.
#[tokio::test]
async fn waiting_records_are_counted_from_an_index() {
	let library = Library::new().await;
	let source = library.source("vault", "a|Plan|one|2026-01-01").await;
	let db = library.engine.sources().open(&source.id).await.unwrap();
	let plan: Vec<(i64, i64, i64, String)> = sqlx::query_as(
		"EXPLAIN QUERY PLAN SELECT COUNT(*) FROM \"notes\" \
		 WHERE _safety_verdict = 'unscreened' OR _safety_verdict IS NULL",
	)
	.fetch_all(db.pool())
	.await
	.unwrap();
	let steps: Vec<_> = plan.iter().map(|step| step.3.as_str()).collect();
	assert!(
		steps.iter().any(|step| step.contains("search_verdict")),
		"{steps:?}"
	);
}

/// A sync that cannot even start, here because the adapter is gone, is a failed one too.
#[tokio::test]
async fn a_sync_that_cannot_start_marks_the_source() {
	let library = Library::new().await;
	let source = library.source("vault", "a|Plan|one|2026-01-01").await;
	library.engine.adapters().unregister("notes");
	assert!(library.engine.sync(&source.id).await.is_err());
	let source = library.engine.get_source(&source.id).await.unwrap();
	assert_eq!((source.status.as_str(), source.item_count), ("error", 1));
	assert!(source.is_stale());
}

#[tokio::test]
async fn a_sync_cut_by_a_restart_is_reported_and_recovers() {
	let library = Library::new().await;
	let source = library.source("vault", "a|Plan|one|2026-01-01").await;
	library.write("vault", "b|Plan|two|2026-01-01\nwait");
	{
		let sync = library.engine.sync(&source.id);
		let stored = async {
			loop {
				let db = library.engine.sources().open(&source.id).await.unwrap();
				if db.count("note").await.unwrap() == 2 {
					break;
				}
				tokio::time::sleep(std::time::Duration::from_millis(20)).await;
			}
		};
		tokio::select! {
			_ = sync => panic!("the sync waits"),
			() = stored => {}
		}
	}
	let stuck = library.engine.get_source(&source.id).await.unwrap();
	assert_eq!((stuck.status.as_str(), stuck.item_count), ("syncing", 1));

	let library = library.restart().await;
	let after = library.engine.get_source(&source.id).await.unwrap();
	assert_eq!((after.status.as_str(), after.item_count), ("error", 2));
	assert!(after.is_stale());
	assert_eq!(after.last_synced, source.last_synced);

	library.write("vault", "");
	library.engine.sync(&source.id).await.unwrap();
	let after = library.engine.get_source(&source.id).await.unwrap();
	assert_eq!((after.status.as_str(), after.is_stale()), ("idle", false));
	assert_eq!(library.search("plan").await.len(), 2);
}

/// Earlier versions wrote the time of a failed sync as the last one. It is forgotten once, and
/// times written since are kept.
#[tokio::test]
async fn failure_times_of_earlier_versions_are_forgotten_once() {
	let library = Library::new().await;
	let good = library.source("good", "a|Plan|one|2026-01-01").await;
	let bad = library.source("bad", "a|Plan|one|2026-01-01").await;
	let pool = library.engine.registry().pool();
	sqlx::raw_sql(
		"UPDATE sources SET status = 'error' WHERE name = 'bad'; PRAGMA user_version = 0",
	)
	.execute(pool)
	.await
	.unwrap();

	let library = library.restart().await;
	let last_synced = |source: &SourceInfo| {
		let id = source.id.clone();
		let engine = &library.engine;
		async move { engine.get_source(&id).await.unwrap().last_synced }
	};
	assert_eq!(last_synced(&bad).await, None);
	assert_eq!(last_synced(&good).await, good.last_synced);

	library.engine.sync(&bad.id).await.unwrap();
	library.write("bad", "fail");
	library.engine.sync(&bad.id).await.unwrap();
	let library = library.restart().await;
	let bad = library.engine.get_source(&bad.id).await.unwrap();
	assert!(bad.last_synced.is_some() && bad.is_stale());
}
