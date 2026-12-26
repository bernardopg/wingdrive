//! Search index migration: an adapter update that adds a search field makes that field searchable
//! in sources created before the update.

use serde_json::json;
use wing_archive::db::SourceDb;
use wing_archive::schema::parser::parse;
use wing_archive::search::fts::terms;
use wing_archive::source::SourceManager;
use wing_archive::DataTypeSchema;

const BEFORE: &str = r#"
[data_type]
id = "github"
name = "GitHub item"

[models.item]
fields.title = "string"
fields.body = "text"

[search]
primary_model = "item"
title = "title"
preview = "body"
search_fields = ["title", "body"]
"#;

/// The update adds `comments` to the item and to the search fields, like GitHub 1.1.0.
const WITH_SEARCH_FIELD: &str = r#"
[data_type]
id = "github"
name = "GitHub item"

[models.item]
fields.title = "string"
fields.body = "text"
fields.comments = "text"

[search]
primary_model = "item"
title = "title"
preview = "body"
search_fields = ["title", "body", "comments"]
"#;

/// The update adds a field that search does not use.
const WITHOUT_SEARCH_FIELD: &str = r#"
[data_type]
id = "github"
name = "GitHub item"

[models.item]
fields.title = "string"
fields.body = "text"
fields.url = "string"

[search]
primary_model = "item"
title = "title"
preview = "body"
search_fields = ["title", "body"]
"#;

fn schema(toml: &str) -> DataTypeSchema {
	parse(toml).expect("schema")
}

/// A source created with `BEFORE` holding one screened issue.
async fn old_source(dir: &std::path::Path) -> SourceManager {
	let sources = SourceManager::new(dir.to_path_buf());
	sources
		.create("github", &schema(BEFORE))
		.await
		.expect("create");
	let db = sources.open("github").await.expect("open");
	let id = db
		.upsert(
			"item",
			"issue:1",
			&json!({"title": "Flaky harness", "body": "The contract harness times out"}),
		)
		.await
		.expect("upsert");
	db.mark_screened(&id, 0, "safe", "test")
		.await
		.expect("screen");
	db.pool().close().await;
	sources
}

/// `external_id` of the records that match `text`.
async fn found(db: &SourceDb, text: &str) -> Vec<String> {
	let terms = terms(text);
	let matches = db.term_matches(&terms).await.expect("search");
	let hits = db.hits(&matches.rowids(), &terms).await.expect("hits");
	hits.into_values().map(|hit| hit.external_id).collect()
}

async fn search_index_sql(sources: &SourceManager) -> String {
	let db = sources.open("github").await.expect("open");
	let (sql,): (String,) =
		sqlx::query_as("SELECT sql FROM sqlite_master WHERE name = 'search_index'")
			.fetch_one(db.pool())
			.await
			.expect("search index");
	db.pool().close().await;
	sql
}

#[tokio::test]
async fn an_update_that_adds_a_search_field_makes_it_searchable() {
	let dir = tempfile::tempdir().expect("tempdir");
	let sources = old_source(dir.path()).await;

	let (db, migration) = sources
		.open_with_migration("github", &schema(WITH_SEARCH_FIELD))
		.await
		.expect("migrate");
	assert!(!migration.applied.is_empty());

	// Records indexed before the update are still found.
	assert_eq!(found(&db, "harness").await, ["issue:1"]);

	// The next sync writes the comments; the word only they hold now finds the issue.
	let id = db
		.upsert(
			"item",
			"issue:1",
			&json!({"title": "Flaky harness", "body": "The contract harness times out",
				"comments": "ana: bisected it to the wobbly fixture"}),
		)
		.await
		.expect("upsert");
	db.mark_screened(&id, 0, "safe", "test")
		.await
		.expect("screen");
	assert_eq!(
		found(&db, "wobbly").await,
		["issue:1"],
		"comments are not in the search index"
	);
}

#[tokio::test]
async fn records_held_back_by_screening_stay_out_of_the_rebuilt_index() {
	let dir = tempfile::tempdir().expect("tempdir");
	let sources = old_source(dir.path()).await;
	let db = sources.open("github").await.expect("open");
	db.upsert(
		"item",
		"issue:2",
		&json!({"title": "Unscreened harness note", "body": "harness"}),
	)
	.await
	.expect("upsert");
	db.pool().close().await;

	let (db, _) = sources
		.open_with_migration("github", &schema(WITH_SEARCH_FIELD))
		.await
		.expect("migrate");
	assert_eq!(found(&db, "harness").await, ["issue:1"]);
}

#[tokio::test]
async fn an_update_without_new_search_fields_leaves_the_index_alone() {
	let dir = tempfile::tempdir().expect("tempdir");
	let sources = old_source(dir.path()).await;
	let before = search_index_sql(&sources).await;

	let (db, migration) = sources
		.open_with_migration("github", &schema(WITHOUT_SEARCH_FIELD))
		.await
		.expect("migrate");
	assert!(!migration.applied.is_empty());
	assert_eq!(found(&db, "harness").await, ["issue:1"]);
	db.pool().close().await;
	assert_eq!(search_index_sql(&sources).await, before);
}
