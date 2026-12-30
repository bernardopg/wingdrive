//! A library that WingDrive 3.20.0 wrote, opened by this version.
//!
//! `fixtures/library-3.20.0/library.tar.gz` holds the archive folder after 3.20.0 synced the lines
//! of `tracker/lines.jsonl`: three issues, two comments and a label. That version counted all six
//! as items, screened only the issues and kept a rollback journal.

mod support;

use std::path::{Path, PathBuf};
use std::sync::Arc;

use support::{Wary, INJECTION};
use wing_archive::adapter::script::ScriptAdapter;
use wing_archive::db::{ItemRow, SourceDb};
use wing_archive::{Engine, EngineConfig, SourceInfo};

const INDEXES: [&str; 2] = ["search_index", "search_prefix"];

fn fixture() -> PathBuf {
	Path::new(env!("CARGO_MANIFEST_DIR"))
		.join("tests")
		.join("fixtures")
		.join("library-3.20.0")
}

async fn upgraded(dir: &Path) -> (Engine, SourceInfo) {
	let archive = std::fs::File::open(fixture().join("library.tar.gz")).unwrap();
	tar::Archive::new(flate2::read::GzDecoder::new(archive))
		.unpack(dir)
		.unwrap();
	let engine = Engine::new(EngineConfig {
		data_dir: dir.join("library"),
	})
	.await
	.unwrap()
	.with_screener(Arc::new(Wary));
	let source = engine.list_sources().await.unwrap().remove(0);
	(engine, source)
}

async fn search(engine: &Engine, query: &str) -> Vec<String> {
	let found = engine.search(query, None).await.unwrap();
	assert!(!found.sources[0].failed);
	found.results.into_iter().map(|r| r.external_id).collect()
}

async fn one<T>(db: &SourceDb, sql: &'static str) -> T
where
	T: for<'r> sqlx::Decode<'r, sqlx::Sqlite> + sqlx::Type<sqlx::Sqlite> + Send + Unpin,
{
	sqlx::query_scalar(sql).fetch_one(db.pool()).await.unwrap()
}

/// FTS5 compares each index with the table that it was built from.
async fn check_indexes(db: &SourceDb) {
	assert_eq!(one::<String>(db, "PRAGMA integrity_check").await, "ok");
	for index in INDEXES {
		let sql = format!("INSERT INTO {index}({index}) VALUES ('integrity-check')");
		sqlx::query(sqlx::AssertSqlSafe(sql))
			.execute(db.pool())
			.await
			.unwrap();
	}
}

async fn comments(engine: &Engine, source: &SourceInfo) -> Vec<ItemRow> {
	let items = engine.list_items(&source.id, 10, 0).await.unwrap();
	let issue = items.iter().find(|i| i.external_id == "issue:1").unwrap();
	let groups = engine
		.related_items(&source.id, &issue.id, 10, None)
		.await
		.unwrap()
		.unwrap();
	let group = groups.into_iter().find(|g| g.model == "comment").unwrap();
	group.records
}

/// The count above the list was six for three issues. It is right before any sync, and only
/// computed once.
#[tokio::test]
async fn the_item_count_becomes_the_length_of_the_list() {
	let dir = tempfile::tempdir().unwrap();
	let (engine, source) = upgraded(dir.path()).await;
	let items = engine.list_items(&source.id, 100, 0).await.unwrap();
	assert_eq!((source.item_count, items.len()), (3, 3));
	assert_eq!(source.status, "idle");

	engine
		.registry()
		.set_item_count(&source.id, 77)
		.await
		.unwrap();
	drop(engine);
	let engine = Engine::new(EngineConfig {
		data_dir: dir.path().join("library"),
	})
	.await
	.unwrap();
	let source = engine.get_source(&source.id).await.unwrap();
	assert_eq!(source.item_count, 77, "a counted library is not read again");
}

/// Opening the source replaces its update triggers and keeps both search indexes, so a large
/// source does not wait for a rebuild.
#[tokio::test]
async fn the_search_indexes_are_kept_and_their_triggers_replaced() {
	let dir = tempfile::tempdir().unwrap();
	let (engine, source) = upgraded(dir.path()).await;
	let old = engine
		.sources()
		.source_dir(&source.id)
		.unwrap()
		.join("data.db");
	let old = sqlx::SqlitePool::connect(&format!("sqlite:{}", old.display()))
		.await
		.unwrap();
	let tables = "SELECT group_concat(name || rootpage) FROM sqlite_master \
		WHERE name LIKE 'search_%' AND type = 'table'";
	let trigger = "SELECT sql FROM sqlite_master WHERE name = 'search_index_au'";
	let before: String = sqlx::query_scalar(tables).fetch_one(&old).await.unwrap();
	let old_trigger: String = sqlx::query_scalar(trigger).fetch_one(&old).await.unwrap();
	assert!(old_trigger.contains("AFTER UPDATE ON"), "{old_trigger}");
	old.close().await;

	assert_eq!(search(&engine, "harn").await, ["issue:1"]);
	assert_eq!(search(&engine, "garden").await, ["issue:2"]);
	let db = engine.sources().open(&source.id).await.unwrap();
	assert_eq!(one::<String>(&db, tables).await, before);
	let trigger: String = one(&db, trigger).await;
	assert!(
		trigger.contains("AFTER UPDATE OF _safety_verdict"),
		"{trigger}"
	);
	check_indexes(&db).await;

	// The new triggers still follow every change of what the indexes hold.
	let changed = serde_json::json!({"title": "Water the orchard"});
	let id = db.upsert("issue", "issue:2", &changed).await.unwrap();
	db.mark_screened(&id, 0, "safe", "test").await.unwrap();
	assert_eq!(
		search(&engine, "garden").await,
		Vec::<String>::new(),
		"the old title is still found"
	);
	assert_eq!(search(&engine, "orchard").await, ["issue:2"]);
	check_indexes(&db).await;
}

/// Comments of 3.20.0 were never screened. They are now, although the adapter is not even
/// installed, and only once.
#[tokio::test]
async fn comments_imported_before_are_screened_without_a_new_import() {
	let dir = tempfile::tempdir().unwrap();
	let (engine, source) = upgraded(dir.path()).await;
	let before = comments(&engine, &source).await;
	let verdicts = |comments: &[ItemRow]| -> Vec<Option<String>> {
		comments.iter().map(|c| c.safety_verdict.clone()).collect()
	};
	let unscreened = Some("unscreened".to_string());
	assert_eq!(verdicts(&before), [unscreened.clone(), unscreened]);

	assert_eq!(engine.screen_pending().await.unwrap(), 3);
	let after = comments(&engine, &source).await;
	assert_eq!(
		verdicts(&after),
		[Some("safe".to_string()), Some("quarantined".to_string())]
	);
	assert!(after[1].is_quarantined());
	assert!(after[1].preview.as_deref().unwrap().contains(INJECTION));
	assert_eq!(after[1].id, before[1].id);
	assert_eq!(engine.screen_pending().await.unwrap(), 0);
	let source = engine.get_source(&source.id).await.unwrap();
	assert_eq!((source.item_count, source.status.as_str()), (3, "idle"));
}

/// The next sync goes on from the cursor of 3.20.0, turns the write-ahead log on and keeps the
/// ids that other parts of the app hold.
#[tokio::test]
async fn the_next_sync_keeps_records_ids_and_relations() {
	let dir = tempfile::tempdir().unwrap();
	let (engine, source) = upgraded(dir.path()).await;
	let ids = |mut items: Vec<ItemRow>| {
		items.sort_by(|a, b| a.external_id.cmp(&b.external_id));
		items.into_iter().map(|item| item.id).collect::<Vec<_>>()
	};
	let items = ids(engine.list_items(&source.id, 10, 0).await.unwrap());
	let answers = ids(comments(&engine, &source).await);

	let adapter = ScriptAdapter::from_dir(&fixture().join("tracker")).unwrap();
	engine.adapters().register(Arc::new(adapter));
	let lines = dir.path().join("lines.jsonl");
	std::fs::copy(fixture().join("tracker").join("lines.jsonl"), &lines).unwrap();
	let config = serde_json::json!({ "file": lines });
	engine
		.update_source(&source.id, None, Some(&config))
		.await
		.unwrap();
	let report = engine.sync(&source.id).await.unwrap();
	assert_eq!(report.error, None);

	assert_eq!(
		ids(engine.list_items(&source.id, 10, 0).await.unwrap()),
		items
	);
	let after = comments(&engine, &source).await;
	assert!(after.iter().any(ItemRow::is_quarantined));
	assert_eq!(ids(after), answers);
	assert_eq!(search(&engine, "harness").await, ["issue:1"]);
	let db = engine.sources().open(&source.id).await.unwrap();
	assert_eq!(one::<String>(&db, "PRAGMA journal_mode").await, "wal");
	assert_eq!(one::<i64>(&db, "SELECT COUNT(*) FROM comments").await, 2);
	check_indexes(&db).await;
}
