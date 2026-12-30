//! The records related to one: every relation with its direction, threads that loop, parents that
//! were deleted, pages and their bounds, and sources of earlier versions.

use std::sync::Arc;
use std::time::Duration;

use serde_json::{json, Value};
use wing_archive::adapter::script::ScriptAdapter;
use wing_archive::db::SourceDb;
use wing_archive::related::{
	RelatedGroup, MAX_RELATED_COUNT, MAX_RELATED_LIMIT, MAX_RELATED_RECORDS,
};
use wing_archive::source::SourceManager;
use wing_archive::{DataTypeSchema, Engine, EngineConfig};

const TRACKER: &str = r#"
[data_type]
id = "tracker"
name = "Tracker"

[models.issue]
fields.title = "string"
fields.body = "text"
fields.closed = "boolean"
[models.issue.relations]
many_to_many = ["issue", "label"]

[models.comment]
fields.url = "string"
fields.author = "string"
fields.body = "text"
fields.created_at = "datetime"
fields.reactions = "integer"
[models.comment.relations]
belongs_to = ["issue"]
self_referential = "reply_to"

[models.label]
fields.name = "string"

[search]
primary_model = "issue"
title = "title"
preview = "body"
search_fields = ["title", "body"]
"#;

fn schema(toml: &str) -> DataTypeSchema {
	wing_archive::schema::parser::parse(toml).unwrap()
}

struct Tracker {
	_dir: tempfile::TempDir,
	sources: SourceManager,
	db: SourceDb,
}

impl Tracker {
	async fn new() -> Self {
		let dir = tempfile::tempdir().unwrap();
		let sources = SourceManager::new(dir.path().to_path_buf());
		sources.create("tracker", &schema(TRACKER)).await.unwrap();
		let db = sources.open("tracker").await.unwrap();
		Self {
			_dir: dir,
			sources,
			db,
		}
	}

	async fn add(&self, model: &str, id: &str, fields: Value) -> String {
		self.db.upsert(model, id, &fields).await.unwrap()
	}

	async fn related(&self, id: &str) -> Vec<RelatedGroup> {
		self.db.related(id, 10, None).await.unwrap().unwrap()
	}

	async fn run_sql(&self, sql: &'static str) {
		sqlx::raw_sql(sql).execute(self.db.pool()).await.unwrap();
	}
}

/// `direction label: titles` of each group.
fn summary(groups: &[RelatedGroup]) -> Vec<String> {
	groups
		.iter()
		.map(|group| {
			let titles: Vec<_> = group.records.iter().map(|r| r.title.as_str()).collect();
			let titles = match group.parent_deleted {
				true => "deleted".to_string(),
				false => titles.join(", "),
			};
			format!("{:?} {}: {titles}", group.direction, group.label)
		})
		.collect()
}

#[tokio::test]
async fn every_relation_shows_from_both_sides() {
	let tracker = Tracker::new().await;
	let crash = tracker
		.add(
			"issue",
			"1",
			json!({"title": "Crash", "body": "on start", "closed": true}),
		)
		.await;
	let slow = tracker.add("issue", "2", json!({"title": "Slow"})).await;
	let alone = tracker.add("issue", "3", json!({"title": "Alone"})).await;
	let bug = tracker.add("label", "bug", json!({"name": "bug"})).await;
	let first = tracker
		.add(
			"comment",
			"c1",
			json!({"author": "ana", "url": "https://x", "body": "me too", "created_at": "2026-01-02",
				"reactions": 4, "issue_id": "1"}),
		)
		.await;
	let answer = tracker
		.add(
			"comment",
			"c2",
			json!({"body": "\n  fixed in 2.0 \nthanks", "issue_id": "1", "reply_to": "c1"}),
		)
		.await;
	tracker.add("comment", "c3", json!({"issue_id": "1"})).await;
	let link = |from: &'static str, to_model: &'static str, to: &'static str| {
		tracker.db.link("issue", from, to_model, to)
	};
	link("1", "issue", "2").await.unwrap();
	link("1", "label", "bug").await.unwrap();
	link("2", "label", "bug").await.unwrap();
	link("3", "issue", "3").await.unwrap();

	// A comment without an author shows its first line, and one without a text its id.
	assert_eq!(
		summary(&tracker.related(&crash).await),
		[
			"Child Comments: ana, fixed in 2.0, c3",
			"LinksTo Issues: Slow",
			"LinksTo Labels: bug",
		]
	);
	assert_eq!(
		summary(&tracker.related(&slow).await),
		["LinksTo Labels: bug", "LinkedFrom Issues: Crash"]
	);
	assert_eq!(
		summary(&tracker.related(&bug).await),
		["LinkedFrom Issues: Crash, Slow"]
	);
	assert_eq!(
		summary(&tracker.related(&first).await),
		["Parent Issue: Crash", "Child Comments: fixed in 2.0"]
	);
	assert_eq!(
		summary(&tracker.related(&answer).await),
		["Parent Issue: Crash", "Parent Comment: ana"]
	);
	assert!(
		tracker.related(&alone).await.is_empty(),
		"a link to itself is no relation"
	);
	assert!(tracker
		.db
		.related("nobody", 10, None)
		.await
		.unwrap()
		.is_none());

	// Every related record opens by its id, whatever its model.
	let comment = tracker.db.get_item(&first).await.unwrap().unwrap();
	assert_eq!(comment.external_id, "c1");
	assert_eq!(comment.title, "ana");
	assert_eq!(comment.preview.as_deref(), Some("me too"));
	assert_eq!(comment.date.as_deref(), Some("2026-01-02"));
	assert!(tracker.db.get_item("nobody").await.unwrap().is_none());
	// The list shows no blank row either.
	tracker.add("issue", "4", json!({"body": "No title"})).await;
	let titles: Vec<_> = tracker
		.db
		.list_items(1, 0)
		.await
		.unwrap()
		.into_iter()
		.map(|item| item.title)
		.collect();
	assert_eq!(titles, ["No title"]);

	tracker
		.db
		.unlink("label", "bug", "issue", "1")
		.await
		.unwrap();
	assert_eq!(
		summary(&tracker.related(&bug).await),
		["LinkedFrom Issues: Slow"]
	);
}

#[tokio::test]
async fn a_cyclic_thread_shows_one_step() {
	let tracker = Tracker::new().await;
	let a = tracker.add("comment", "a", json!({"author": "a"})).await;
	let b = tracker
		.add("comment", "b", json!({"author": "b", "reply_to": "a"}))
		.await;
	tracker.add("comment", "a", json!({"reply_to": "b"})).await;
	assert_eq!(
		summary(&tracker.related(&a).await),
		["Parent Comment: b", "Child Comments: b"]
	);
	assert_eq!(
		summary(&tracker.related(&b).await),
		["Parent Comment: a", "Child Comments: a"]
	);

	let own = tracker
		.add("comment", "own", json!({"author": "own"}))
		.await;
	tracker
		.add("comment", "own", json!({"reply_to": "own"}))
		.await;
	assert!(
		tracker.related(&own).await.is_empty(),
		"a record that names itself has no parent, deleted or not"
	);
}

#[tokio::test]
async fn children_of_a_deleted_parent_say_so_until_it_returns() {
	let tracker = Tracker::new().await;
	let issue = tracker.add("issue", "1", json!({"title": "Crash"})).await;
	let comment = tracker
		.add("comment", "c1", json!({"author": "ana", "issue_id": "1"}))
		.await;
	tracker.db.delete("issue", "1").await.unwrap();

	assert!(tracker.db.get_item(&issue).await.unwrap().is_none());
	let groups = tracker.related(&comment).await;
	assert_eq!(summary(&groups), ["Parent Issue: deleted"]);
	assert_eq!((groups[0].count, groups[0].records.len()), (0, 0));

	// The adapter sends the comment again after an edit, and another one that names the parent.
	tracker
		.add(
			"comment",
			"c1",
			json!({"author": "ana b.", "issue_id": "1"}),
		)
		.await;
	let late = tracker
		.add("comment", "c2", json!({"author": "rui", "issue_id": "1"}))
		.await;
	assert_eq!(
		tracker.db.get_item(&comment).await.unwrap().unwrap().title,
		"ana b."
	);
	assert_eq!(
		summary(&tracker.related(&late).await),
		["Parent Issue: deleted"]
	);
	// A parent that never existed is still an error of the adapter, and so is a link.
	let unknown = json!({"issue_id": "9"});
	assert!(tracker.db.upsert("comment", "c3", &unknown).await.is_err());
	assert!(tracker.db.link("issue", "1", "issue", "1").await.is_err());

	// Deleting it twice or adding it again changes nothing for its children.
	assert!(tracker.db.delete("issue", "1").await.is_err());
	assert_eq!(
		tracker.add("issue", "1", json!({"title": "Crash"})).await,
		issue
	);
	assert_eq!(
		summary(&tracker.related(&late).await),
		["Parent Issue: Crash"]
	);
	assert_eq!(
		summary(&tracker.related(&issue).await),
		["Child Comments: ana b., rui"]
	);
}

#[tokio::test]
async fn pages_cover_a_group_once_and_every_answer_is_bounded() {
	let tracker = Tracker::new().await;
	let issue = tracker.add("issue", "1", json!({"title": "Crash"})).await;
	tracker
		.run_sql(
			"INSERT INTO comments (id, external_id, author, body, issue_id)
			 WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 100000)
			 SELECT 'comment-' || i, i, 'author ' || i, printf('%.*c', 2000, 'x'),
			        (SELECT id FROM issues) FROM n",
		)
		.await;
	tracker
		.run_sql(
			"INSERT INTO labels (id, external_id, name)
			 WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 150)
			 SELECT 'label-' || i, i, 'label ' || i FROM n;
			 INSERT INTO issue_label SELECT (SELECT id FROM issues), id FROM labels;",
		)
		.await;

	// The largest page asked for: both groups share the budget of one answer.
	let answer = tokio::time::timeout(
		Duration::from_secs(20),
		tracker.db.related(&issue, usize::MAX, None),
	)
	.await
	.expect("a record with 100,000 children stays cheap")
	.unwrap()
	.unwrap();
	let sizes: Vec<_> = answer.iter().map(|group| group.records.len()).collect();
	assert_eq!(sizes, [MAX_RELATED_LIMIT, MAX_RELATED_LIMIT]);
	assert!(sizes.iter().sum::<usize>() <= MAX_RELATED_RECORDS);
	let counts: Vec<_> = answer
		.iter()
		.map(|group| (group.count, group.count_capped))
		.collect();
	assert_eq!(counts, [(MAX_RELATED_COUNT, true), (150, false)]);
	let preview = answer[0].records[0].preview.as_deref().unwrap();
	assert_eq!(preview.len(), 281, "a row carries the start of the text");

	// Following the cursor of the second group reads the rest of it and nothing else.
	let cursor = answer[1].next_cursor.clone().unwrap();
	let rest = tracker
		.db
		.related(&issue, 100, Some(&cursor))
		.await
		.unwrap()
		.unwrap();
	assert_eq!(rest.len(), 1);
	assert_eq!(rest[0].next_cursor, None);
	assert_eq!(rest[0].count, 150);
	let mut names: Vec<_> = answer[1].records.iter().chain(&rest[0].records).collect();
	assert_eq!(names.len(), 150);
	names.sort_by_key(|record| record.external_id.clone());
	names.dedup_by_key(|record| record.external_id.clone());
	assert_eq!(names.len(), 150);

	// A page stays in place while a sync adds and removes records.
	let first = tracker.db.related(&issue, 2, None).await.unwrap().unwrap();
	assert_eq!(summary(&first)[0], "Child Comments: author 1, author 2");
	tracker.db.delete("comment", "2").await.unwrap();
	tracker
		.add("comment", "new", json!({"author": "new", "issue_id": "1"}))
		.await;
	let second = tracker
		.db
		.related(&issue, 2, first[0].next_cursor.as_deref())
		.await
		.unwrap()
		.unwrap();
	assert_eq!(summary(&second), ["Child Comments: author 3, author 4"]);

	for cursor in [
		"",
		"nonsense",
		"child:comment.issue_id@x",
		"child:other.id@1",
	] {
		assert!(tracker.db.related(&issue, 2, Some(cursor)).await.is_err());
	}
}

#[tokio::test]
async fn sources_of_earlier_versions_get_their_relations_when_opened() {
	let tracker = Tracker::new().await;
	tracker.add("issue", "1", json!({"title": "Crash"})).await;
	// What 3.12 wrote: no index on a relation, and no table of deleted parents.
	tracker
		.run_sql(
			"DROP INDEX rel_comments_issue_id; DROP INDEX rel_comments_reply_to;
			 DROP INDEX rel_issue_label_issue_id; DROP TABLE _deleted_parents;",
		)
		.await;
	let db = tracker.sources.open("tracker").await.unwrap();
	let (objects,): (i64,) = sqlx::query_as(
		"SELECT COUNT(*) FROM sqlite_master WHERE name IN ('rel_comments_issue_id', \
		 'rel_comments_reply_to', 'rel_issue_label_issue_id', '_deleted_parents')",
	)
	.fetch_one(db.pool())
	.await
	.unwrap();
	assert_eq!(objects, 4);
	db.delete("issue", "1").await.unwrap();

	// An adapter update adds a relation to models the source already has.
	let update = schema(
		&TRACKER
			.replace(
				"belongs_to = [\"issue\"]",
				"belongs_to = [\"issue\", \"label\"]\nmany_to_many = [\"label\"]",
			)
			.replace(
				"many_to_many = [\"issue\", \"label\"]",
				"many_to_many = [\"issue\", \"label\"]\nself_referential = \"duplicate_of\"",
			),
	);
	for _ in 0..2 {
		let (db, _) = tracker
			.sources
			.open_with_migration("tracker", &update)
			.await
			.unwrap();
		db.upsert("label", "bug", &json!({"name": "bug"}))
			.await
			.unwrap();
		db.upsert("comment", "c1", &json!({"label_id": "bug"}))
			.await
			.unwrap();
		db.link("comment", "c1", "label", "bug").await.unwrap();
	}
	// The stored schema follows, so a query that opens the source sees the new relations.
	let db = tracker.sources.open("tracker").await.unwrap();
	let (id,): (String,) = sqlx::query_as("SELECT id FROM comments")
		.fetch_one(db.pool())
		.await
		.unwrap();
	let groups = db.related(&id, 10, None).await.unwrap().unwrap();
	assert_eq!(
		summary(&groups),
		["Parent Label: bug", "LinksTo Labels: bug"]
	);
}

const MANIFEST: &str = r#"
[adapter]
id = "lines"
name = "Lines"
summary = "Prints one note"
version = "1.0.0"
author = "WingDrive"
license = "MIT"
contract = 1
platforms = ["linux", "macos", "windows"]

[adapter.runtime]
kind = "python3"
entry = "sync.py"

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
search_fields = ["title"]
"#;

/// Each engine is one library: an id from another library, or a path to its folder, reads nothing.
#[tokio::test]
async fn a_library_reads_only_the_sources_it_registered() {
	let dir = tempfile::tempdir().unwrap();
	let adapter = dir.path().join("lines");
	std::fs::create_dir_all(&adapter).unwrap();
	std::fs::write(adapter.join("adapter.toml"), MANIFEST).unwrap();
	std::fs::write(adapter.join("sync.py"), "").unwrap();
	let mut engines = Vec::new();
	for name in ["home", "work"] {
		let data_dir = dir.path().join(name);
		let engine = Engine::new(EngineConfig { data_dir }).await.unwrap();
		let adapter = ScriptAdapter::from_dir(&adapter).unwrap();
		engine.adapters().register(Arc::new(adapter));
		engines.push(engine);
	}
	let [home, work] = &engines[..] else {
		unreachable!()
	};
	let source = home
		.create_source("Diary", "lines", json!({}))
		.await
		.unwrap();
	let db = home.sources().open(&source.id).await.unwrap();
	let fields = json!({"title": "Private", "body": "secret"});
	let note = db.upsert("note", "n1", &fields).await.unwrap();
	assert!(home.get_item(&source.id, &note).await.unwrap().is_some());
	assert!(home
		.related_items(&source.id, &note, 10, None)
		.await
		.unwrap()
		.is_some());

	let folder = format!("../../home/sources/{}", source.id);
	let absolute = home.sources().source_dir(&source.id).unwrap();
	for id in [&source.id, &folder, absolute.to_str().unwrap()] {
		let failures = [
			work.get_item(id, &note).await.unwrap_err(),
			work.list_items(id, 10, 0).await.unwrap_err(),
			work.related_items(id, &note, 10, None).await.unwrap_err(),
		];
		for failure in failures {
			assert_eq!(failure.to_string(), format!("source not found: {id}"));
		}
	}
	// The folder of a source that was removed from the library does not answer either.
	home.registry().delete_source(&source.id).await.unwrap();
	assert!(absolute.join("data.db").exists());
	assert!(home.get_item(&source.id, &note).await.is_err());
}

/// `null` says that a record has no parent, in both kinds of relation: the first message of a
/// thread is stored, and an update takes a record away from its parent. A parent that is left out
/// stays.
#[tokio::test]
async fn a_null_parent_is_no_parent() {
	let tracker = Tracker::new().await;
	let issue = tracker.add("issue", "1", json!({"title": "Crash"})).await;
	let orphan = tracker
		.add(
			"comment",
			"c1",
			json!({"body": "first", "issue_id": null, "reply_to": null}),
		)
		.await;
	assert!(tracker.related(&orphan).await.is_empty());

	let attached = json!({"body": "first", "issue_id": "1"});
	assert_eq!(tracker.add("comment", "c1", attached).await, orphan);
	let answer = json!({"body": "second", "issue_id": "1", "reply_to": "c1"});
	let answer = tracker.add("comment", "c2", answer).await;
	assert_eq!(
		summary(&tracker.related(&answer).await),
		["Parent Issue: Crash", "Parent Comment: first"]
	);

	tracker
		.add("comment", "c2", json!({"body": "changed"}))
		.await;
	assert_eq!(tracker.related(&answer).await.len(), 2, "left out, so kept");
	tracker
		.add("comment", "c2", json!({"reply_to": null}))
		.await;
	assert_eq!(
		summary(&tracker.related(&answer).await),
		["Parent Issue: Crash"]
	);
	tracker
		.add("comment", "c2", json!({"issue_id": null}))
		.await;
	assert!(tracker.related(&answer).await.is_empty());
	assert_eq!(
		summary(&tracker.related(&issue).await),
		["Child Comments: first"]
	);
}

/// Detaching a record also works from a parent that was deleted, and only text or `null` names
/// a parent.
#[tokio::test]
async fn a_deleted_parent_can_be_left_and_a_number_is_none() {
	let tracker = Tracker::new().await;
	tracker.add("issue", "1", json!({"title": "Crash"})).await;
	let comment = json!({"body": "me too", "issue_id": "1"});
	let comment = tracker.add("comment", "c1", comment).await;
	tracker.db.delete("issue", "1").await.unwrap();
	assert!(tracker.related(&comment).await[0].parent_deleted);
	tracker
		.add("comment", "c1", json!({"issue_id": null}))
		.await;
	assert!(tracker.related(&comment).await.is_empty());

	for parent in [json!(1), json!(["1"]), json!("missing")] {
		let refused = tracker
			.db
			.upsert("comment", "c9", &json!({"issue_id": parent}))
			.await;
		assert!(refused.is_err(), "{parent}");
	}
	assert_eq!(tracker.db.count("comment").await.unwrap(), 1);
}

/// A message that answers another belongs to its own model: `belongs_to = ["comment"]`.
#[tokio::test]
async fn a_model_that_belongs_to_itself_takes_null_too() {
	let toml = TRACKER.replace(
		r#"belongs_to = ["issue"]"#,
		r#"belongs_to = ["issue", "comment"]"#,
	);
	let dir = tempfile::tempdir().unwrap();
	let sources = SourceManager::new(dir.path().to_path_buf());
	sources.create("tracker", &schema(&toml)).await.unwrap();
	let db = sources.open("tracker").await.unwrap();
	db.upsert(
		"comment",
		"c1",
		&json!({"body": "first", "comment_id": null}),
	)
	.await
	.unwrap();
	let answer = json!({"body": "second", "comment_id": "c1"});
	let answer = db.upsert("comment", "c2", &answer).await.unwrap();
	let parents = || async { db.related(&answer, 10, None).await.unwrap().unwrap().len() };
	assert_eq!(parents().await, 1);
	db.upsert("comment", "c2", &json!({"comment_id": null}))
		.await
		.unwrap();
	assert_eq!(parents().await, 0);
}

/// The names in a line come from the adapter, and through it from the service. Only names of the
/// manifest become part of a statement; anything else is refused before SQLite reads it.
#[tokio::test]
async fn names_that_are_no_models_never_reach_a_statement() {
	let root = tempfile::tempdir().unwrap();
	let sources = SourceManager::new(root.path().to_path_buf());
	let schema = wing_archive::schema::parser::parse(
		r#"
[data_type]
id = "note"
name = "Note"
[models.note]
fields.title = "string"
many_to_many = ["tag"]
[models.tag]
fields.title = "string"
[search]
primary_model = "note"
title = "title"
preview = "title"
search_fields = ["title"]
"#,
	)
	.unwrap();
	sources.create("notes", &schema).await.unwrap();
	let db = sources.open("notes").await.unwrap();
	let fields = json!({ "title": "x'); DROP TABLE notes; --" });
	let id = "n\"1'; DROP TABLE notes; --";
	db.upsert("note", id, &fields).await.unwrap();
	db.upsert("tag", "t", &fields).await.unwrap();
	db.link("note", id, "tag", "t").await.unwrap();

	for name in [
		"note\" WHERE 1 OR external_id = ? --",
		"notes\" --",
		"_schema",
		"",
	] {
		let refused = [
			db.upsert(name, id, &fields).await.unwrap_err(),
			db.delete(name, id).await.unwrap_err(),
			db.link(name, id, "tag", "t").await.unwrap_err(),
			db.unlink("note", id, name, "t").await.unwrap_err(),
			db.link("note", id, "note", id).await.unwrap_err(),
		];
		for error in refused {
			let database = matches!(error, wing_archive::Error::Database(_));
			assert!(!database, "{name} reached SQLite: {error}");
		}
	}
	let stored = db.records("note").await.unwrap();
	assert_eq!(stored.len(), 1);
	assert_eq!(stored[0].external_id, id);
	assert_eq!(stored[0].fields["title"], fields["title"]);
	db.unlink("note", id, "tag", "t").await.unwrap();
	db.delete("note", id).await.unwrap();
	assert_eq!(db.count("note").await.unwrap(), 0);
}

/// A person scrolls through a list while an import brings 1,000 items and takes some away, the
/// last one shown among them. Each older item that still exists is read exactly once.
#[tokio::test]
async fn pages_of_a_list_hold_each_older_item_once_while_others_arrive() {
	const PAGE: usize = 50;
	let tracker = Tracker::new().await;
	let store = |numbers: std::ops::Range<usize>| {
		let db = &tracker.db;
		async move {
			let mut writer = db.writer().await.unwrap();
			for number in numbers {
				let fields = json!({ "title": format!("Issue {number}") });
				let id = number.to_string();
				writer.upsert("issue", &id, &fields).await.unwrap();
			}
			writer.finish().await.unwrap();
		}
	};
	store(0..320).await;

	let mut read: Vec<String> = Vec::new();
	let mut after = None;
	// Seven pages hold them all, and the eighth is empty.
	for turn in 0..8 {
		let page = tracker.db.list_items_after(after, PAGE, 0).await.unwrap();
		let Some(last) = page.last() else {
			break;
		};
		after = Some(last.position);
		read.extend(page.iter().map(|item| item.external_id.clone()));
		// 200 at a time, five times, between the pages.
		if turn < 5 {
			store(1000 + turn * 200..1200 + turn * 200).await;
			tracker.db.delete("issue", &last.external_id).await.unwrap();
		}
	}
	let older: Vec<String> = (0..320).rev().map(|number| number.to_string()).collect();
	assert_eq!(read, older);

	// An item keeps its place when it changes, and the new ones are at the top.
	let changed = json!({"title": "Changed"});
	let id = tracker.db.upsert("issue", "7", &changed).await.unwrap();
	let item = tracker.db.get_item(&id).await.unwrap().unwrap();
	let below = tracker.db.list_items_after(Some(item.position + 1), 1, 0);
	assert_eq!(below.await.unwrap()[0].title, "Changed");
	let skipped = tracker.db.list_items_after(Some(item.position), 1, 2);
	assert_eq!(skipped.await.unwrap()[0].external_id, "4");
	let top = tracker.db.list_items(1, 0).await.unwrap();
	assert_eq!(top[0].external_id, "1999");
}
