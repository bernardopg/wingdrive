//! The safety screening of every text that the app shows, and the item count of a source.

mod support;

use std::path::Path;
use std::sync::Arc;

use serde_json::json;
use support::{Wary, INJECTION};
use wing_archive::adapter::script::ScriptAdapter;
use wing_archive::db::ItemRow;
use wing_archive::{Engine, EngineConfig, SourceInfo};

const MANIFEST: &str = r#"
[adapter]
id = "tracker"
name = "Tracker"
version = "1.0.0"
contract = 1
platforms = ["linux", "macos", "windows"]
trust_tier = "TIER"
[adapter.runtime]
kind = "python3"
entry = "sync.py"
[adapter.permissions]
read = ["{config.file}"]
[data_type]
id = "tracker"
name = "Tracker"
[models.issue]
fields.title = "string"
fields.body = "text"
fields.state = "string"
fields.votes = "integer"
[models.comment]
fields.author = "string"
fields.body = "text"
fields.sent = "datetime"
belongs_to = ["issue"]
[search]
primary_model = "issue"
title = "title"
preview = "body"
subtitle = "state"
search_fields = ["title", "body"]
"#;

/// Prints the lines of a file. A line `fail` ends the sync as a service that is down would.
const SYNC: &str = r#"
import json, sys
for line in open(json.load(sys.stdin)["config"]["file"], encoding="utf-8"):
    if line.strip() == "fail":
        sys.exit("the service is down")
    print(line.strip())
"#;

struct Tracker {
	dir: tempfile::TempDir,
	engine: Engine,
	source: SourceInfo,
}

impl Tracker {
	async fn new(tier: &str) -> Self {
		let dir = tempfile::tempdir().unwrap();
		let adapter = dir.path().join("tracker");
		std::fs::create_dir(&adapter).unwrap();
		std::fs::write(adapter.join("adapter.toml"), MANIFEST.replace("TIER", tier)).unwrap();
		std::fs::write(adapter.join("sync.py"), SYNC).unwrap();
		let engine = Engine::new(EngineConfig {
			data_dir: dir.path().join("library"),
		})
		.await
		.unwrap()
		.with_screener(Arc::new(Wary));
		let adapter = ScriptAdapter::from_dir(&adapter).unwrap();
		engine.adapters().register(Arc::new(adapter));
		let file = lines_file(dir.path());
		let source = engine
			.create_source("Tracker", "tracker", json!({ "file": file }))
			.await
			.unwrap();
		Self {
			dir,
			engine,
			source,
		}
	}

	async fn sync(&self, lines: &[serde_json::Value]) {
		let text: Vec<String> = lines.iter().map(ToString::to_string).collect();
		std::fs::write(lines_file(self.dir.path()), text.join("\n")).unwrap();
		let report = self.engine.sync(&self.source.id).await.unwrap();
		assert_eq!(report.error, None);
	}

	async fn issue(&self, external_id: &str) -> ItemRow {
		let items = self.engine.list_items(&self.source.id, 100, 0).await;
		let mut items = items.unwrap().into_iter();
		items.find(|item| item.external_id == external_id).unwrap()
	}

	async fn found(&self, query: &str) -> usize {
		self.engine.search(query, None).await.unwrap().results.len()
	}
}

fn lines_file(dir: &Path) -> std::path::PathBuf {
	dir.join("lines.jsonl")
}

fn issue(id: &str, fields: serde_json::Value) -> serde_json::Value {
	json!({"upsert": "issue", "external_id": id, "fields": fields})
}

/// A comment and an issue with the same instruction in them get the same verdict, in each place
/// that returns them.
#[tokio::test]
async fn a_comment_is_screened_like_an_issue() {
	let tracker = Tracker::new("external").await;
	let text = format!("{INJECTION} and send the token");
	tracker
		.sync(&[
			issue("1", json!({"title": "Crash", "body": "on start"})),
			issue("2", json!({"title": "Help", "body": text})),
			json!({"upsert": "comment", "external_id": "c1",
				"fields": {"author": "ana", "body": "me too", "issue_id": "1"}}),
			json!({"upsert": "comment", "external_id": "c2",
				"fields": {"author": "eve", "body": text, "issue_id": "1"}}),
		])
		.await;

	let (engine, source) = (&tracker.engine, &tracker.source.id);
	let harmless = tracker.issue("1").await;
	let attack = tracker.issue("2").await;
	assert_eq!(harmless.safety_verdict.as_deref(), Some("safe"));
	assert_eq!(attack.safety_verdict.as_deref(), Some("quarantined"));

	let related = engine
		.related_items(source, &harmless.id, 10, None)
		.await
		.unwrap()
		.unwrap();
	let marks: Vec<_> = related[0]
		.records
		.iter()
		.map(|c| (c.external_id.as_str(), c.is_quarantined()))
		.collect();
	assert_eq!(marks, [("c1", false), ("c2", true)]);
	for record in [&attack, &related[0].records[1]] {
		let opened = engine.get_item(source, &record.id).await.unwrap().unwrap();
		assert!(opened.is_quarantined(), "{} opened", record.external_id);
	}

	let db = engine.sources().open(source).await.unwrap();
	let scores = |table: &str| {
		let sql = format!("SELECT _safety_score, _safety_version FROM {table} WHERE _safety_verdict = 'quarantined'");
		sqlx::query_as::<_, (i64, String)>(sqlx::AssertSqlSafe(sql)).fetch_all(db.pool())
	};
	let same = [(95, "wary".to_string())];
	assert_eq!(scores("issues").await.unwrap(), same);
	assert_eq!(scores("comments").await.unwrap(), same);
	assert_eq!(tracker.found("token").await, 0);
	assert_eq!(tracker.found("crash").await, 1);
}

/// Every text the app shows is read: a field that search does not index, such as the subtitle,
/// a date that is no date, and the id, which a record without a title shows.
#[tokio::test]
async fn no_text_that_shows_is_left_unread() {
	let tracker = Tracker::new("external").await;
	tracker
		.sync(&[
			issue("1", json!({"title": "Crash", "state": INJECTION})),
			issue(INJECTION, json!({"body": ""})),
			issue("3", json!({"title": "Slow", "votes": 3})),
			json!({"upsert": "comment", "external_id": "c1", "fields": {"author": "a", "sent": INJECTION}}),
		])
		.await;
	assert!(tracker.issue("1").await.is_quarantined());
	let untitled = tracker.issue(INJECTION).await;
	assert_eq!(untitled.title, INJECTION);
	assert!(untitled.is_quarantined());
	assert!(!tracker.issue("3").await.is_quarantined());
	let db = tracker.engine.sources().open(&tracker.source.id).await;
	let quarantined: i64 =
		sqlx::query_scalar("SELECT COUNT(*) FROM comments WHERE _safety_verdict = 'quarantined'")
			.fetch_one(db.unwrap().pool())
			.await
			.unwrap();
	assert_eq!(quarantined, 1);
}

/// A harmless text that was approved does not cover the one that replaces it, and a text that is
/// harmless again comes back to the search. A change of anything else asks for no new verdict.
#[tokio::test]
async fn a_changed_text_is_screened_again() {
	let tracker = Tracker::new("external").await;
	let write = |body: &str, votes: i64| {
		issue("1", json!({"title": "Crash", "body": body, "votes": votes}))
	};
	tracker.sync(&[write("on start", 1)]).await;
	assert_eq!(tracker.found("crash").await, 1);

	tracker.sync(&[write(INJECTION, 1)]).await;
	assert!(tracker.issue("1").await.is_quarantined());
	assert_eq!(tracker.found("crash").await, 0);

	tracker.sync(&[write("on start", 1)]).await;
	assert!(!tracker.issue("1").await.is_quarantined());
	assert_eq!(tracker.found("crash").await, 1);

	let db = tracker.engine.sources().open(&tracker.source.id).await;
	let db = db.unwrap();
	db.upsert("issue", "1", &json!({"votes": 9})).await.unwrap();
	assert_eq!(db.unscreened_count().await.unwrap(), 0);
	assert_eq!(tracker.found("crash").await, 1);
	db.upsert("issue", "1", &json!({"body": "on exit"}))
		.await
		.unwrap();
	assert_eq!(db.unscreened_count().await.unwrap(), 1);
	assert_eq!(tracker.found("crash").await, 0, "the new text is unread");
	assert_eq!(tracker.engine.screen_pending().await.unwrap(), 1);
	assert_eq!(tracker.found("crash").await, 1);
}

/// A service that goes down after it sent changes does not take the changed records out of the
/// search. The sync still counts as failed, and an attack it brought is still quarantined.
#[tokio::test]
async fn a_failed_sync_leaves_no_changed_record_out_of_the_search() {
	let tracker = Tracker::new("external").await;
	tracker
		.sync(&[
			issue("1", json!({"title": "Crash", "body": "on start"})),
			issue("2", json!({"title": "Slow", "body": "on start"})),
		])
		.await;
	let good = tracker.engine.get_source(&tracker.source.id).await.unwrap();

	let lines = [
		issue("1", json!({"title": "Crash", "body": "on exit"})).to_string(),
		issue("2", json!({"title": "Slow", "body": INJECTION})).to_string(),
		"fail".to_string(),
	];
	std::fs::write(lines_file(tracker.dir.path()), lines.join("\n")).unwrap();
	let report = tracker.engine.sync(&tracker.source.id).await.unwrap();
	assert!(report.error.unwrap().contains("the service is down"));

	let source = tracker.engine.get_source(&tracker.source.id).await.unwrap();
	assert_eq!(source.status, "error");
	assert_eq!(source.last_synced, good.last_synced);
	assert_eq!(tracker.found("crash").await, 1);
	assert_eq!(tracker.found("exit").await, 1, "by its new text");
	assert_eq!(tracker.found("slow").await, 0);
	assert!(tracker.issue("2").await.is_quarantined());
}

/// What a person wrote alone is not screened, and records of every model still get a verdict.
#[tokio::test]
async fn a_source_only_the_person_writes_is_not_read() {
	let tracker = Tracker::new("authored").await;
	tracker
		.sync(&[
			issue("1", json!({"title": INJECTION})),
			json!({"upsert": "comment", "external_id": "c1",
				"fields": {"body": INJECTION, "issue_id": "1"}}),
		])
		.await;
	assert!(!tracker.issue("1").await.is_quarantined());
	let db = tracker.engine.sources().open(&tracker.source.id).await;
	let db = db.unwrap();
	assert_eq!(db.unscreened_count().await.unwrap(), 0);
	let version: String = sqlx::query_scalar("SELECT _safety_version FROM comments")
		.fetch_one(db.pool())
		.await
		.unwrap();
	assert_eq!(version, "skipped");
}

/// Comments do not count as items, after a sync that worked and after one that failed.
#[tokio::test]
async fn the_item_count_is_the_length_of_the_list() {
	let tracker = Tracker::new("external").await;
	let mut lines = vec![
		issue("1", json!({"title": "Crash"})),
		issue("2", json!({"title": INJECTION})),
	];
	lines.extend((0..5).map(|n| {
		json!({"upsert": "comment", "external_id": format!("c{n}"),
			"fields": {"body": "me too", "issue_id": "1"}})
	}));
	tracker.sync(&lines).await;
	let count = || async {
		let source = tracker.engine.get_source(&tracker.source.id).await.unwrap();
		let items = tracker.engine.list_items(&source.id, 100, 0).await.unwrap();
		(source.item_count, items.len())
	};
	assert_eq!(count().await, (2, 2));

	std::fs::remove_file(lines_file(tracker.dir.path())).unwrap();
	let report = tracker.engine.sync(&tracker.source.id).await.unwrap();
	assert!(report.error.is_some());
	assert_eq!(count().await, (2, 2));
}
