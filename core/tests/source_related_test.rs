//! `sources.related` through the daemon's RPC entry point, over records that a fixture adapter
//! wrote: a cyclic thread, a parent that was deleted, a source of a library that the caller did not
//! open, and records that the safety screening quarantined or never read.
//!
//! The adapter prints the lines of a file in the test's own folder, so nothing uses the network.
//! Every case starts its own `Core`, which sets the process-wide device ID, so the file runs one
//! at a time:
//!
//! ```bash
//! cargo test -p wing-core --test source_related_test -- --test-threads=1
//! ```

use std::{path::Path, sync::Arc, time::Duration};

use serde_json::{json, Value};
use tempfile::TempDir;
use uuid::Uuid;
use wing_core::{
	infra::{
		api::{ApiDispatcher, SessionContext},
		daemon::rpc::RpcServer,
		db::cipher::LibraryPassword,
		job::types::JobId,
	},
	ops::sources::{RelatedSourceItemsInput, RelatedSourceItemsQuery},
	Core,
};

const MANIFEST: &str = r#"
[adapter]
id = "mailbox"
name = "Mailbox"
summary = "Prints the lines of a local file"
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
id = "message"
name = "Message"

[models.message]
fields.subject = "string"
fields.body = "text"
fields.sent = "datetime"
[models.message.relations]
belongs_to = ["message"]
many_to_many = ["message"]

[models.attachment]
fields.name = "string"
[models.attachment.relations]
belongs_to = ["message"]

[search]
primary_model = "message"
title = "subject"
preview = "body"
search_fields = ["subject", "body"]
date_field = "sent"
"#;

const SYNC: &str = r#"
import json, sys
for line in open(json.load(sys.stdin)["config"]["file"], encoding="utf-8"):
    print(line.strip())
"#;

struct Daemon {
	core: Arc<Core>,
	/// The library a client has open.
	library: Uuid,
}

impl Daemon {
	async fn start(data_dir: &Path) -> Self {
		let adapter = data_dir.join("adapters").join("installed").join("mailbox");
		std::fs::create_dir_all(&adapter).unwrap();
		std::fs::write(adapter.join("adapter.toml"), MANIFEST).unwrap();
		std::fs::write(adapter.join("sync.py"), SYNC).unwrap();
		let core = Arc::new(Core::new(data_dir.to_path_buf()).await.unwrap());
		let library = core
			.libraries
			.create_library("Home", None, core.context.clone())
			.await
			.unwrap()
			.id();
		Self { core, library }
	}

	async fn call(&self, method: &str, input: Value) -> Result<Value, String> {
		RpcServer::execute_json_operation(method, Some(self.library), input, &self.core).await
	}

	async fn rpc(&self, method: &str, input: Value) -> Value {
		self.call(method, input)
			.await
			.unwrap_or_else(|error| panic!("{method}: {error}"))
	}

	/// Writes what the adapter prints and syncs the source until its job ends.
	async fn sync(&self, source: &Value, file: &Path, lines: &[Value]) {
		let text: Vec<String> = lines.iter().map(Value::to_string).collect();
		std::fs::write(file, text.join("\n")).unwrap();
		let receipt = self
			.rpc("action:sources.sync.input", json!({ "source_id": source }))
			.await;
		let id: Uuid = serde_json::from_value(receipt["id"].clone()).unwrap();
		let library = self.core.libraries.get_library(self.library).await.unwrap();
		if let Some(job) = library.jobs().get_job(JobId(id)).await {
			tokio::time::timeout(Duration::from_secs(60), job.wait())
				.await
				.expect("the sync ends")
				.expect("the sync job runs");
		}
		let source = self
			.rpc("query:sources.get", json!({ "source_id": source }))
			.await;
		assert_eq!(source["status"], "idle", "the sync finished: {source}");
	}

	async fn add_source(&self, name: &str, file: &Path, lines: &[Value]) -> Value {
		std::fs::write(file, "").unwrap();
		let created = self
			.rpc(
				"action:sources.create.input",
				json!({ "name": name, "adapter_id": "mailbox", "config": { "file": file } }),
			)
			.await;
		self.sync(&created["id"], file, lines).await;
		created["id"].clone()
	}

	/// The id a client gets for a message from the list of its source.
	async fn message(&self, source: &Value, external_id: &str) -> Value {
		let items = self
			.rpc(
				"query:sources.list_items",
				json!({ "source_id": source, "limit": 50, "offset": 0 }),
			)
			.await;
		let items = items.as_array().unwrap();
		let item = items.iter().find(|i| i["external_id"] == external_id);
		item.unwrap_or_else(|| panic!("{external_id} in {items:?}"))["id"].clone()
	}

	async fn related(&self, source: &Value, item: &Value) -> Value {
		self.rpc(
			"query:sources.related",
			json!({ "source_id": source, "item_id": item, "limit": null, "cursor": null }),
		)
		.await
	}
}

/// (direction, label, count, titles) of each group.
fn summary(related: &Value) -> Vec<(String, String, u64, Vec<String>)> {
	let text = |value: &Value| value.as_str().unwrap().to_string();
	related["groups"]
		.as_array()
		.unwrap()
		.iter()
		.map(|group| {
			let items = group["items"].as_array().unwrap();
			(
				text(&group["direction"]),
				text(&group["label"]),
				group["count"].as_u64().unwrap(),
				items.iter().map(|item| text(&item["title"])).collect(),
			)
		})
		.collect()
}

fn group(direction: &str, label: &str, titles: &[&str]) -> (String, String, u64, Vec<String>) {
	(
		direction.into(),
		label.into(),
		titles.len() as u64,
		titles.iter().map(|title| title.to_string()).collect(),
	)
}

fn message(id: &str, parent: Option<&str>) -> Value {
	let mut fields = json!({ "subject": format!("Message {id}"), "body": format!("Text of {id}") });
	if let Some(parent) = parent {
		fields["message_id"] = json!(parent);
	}
	json!({ "upsert": "message", "external_id": id, "fields": fields })
}

#[tokio::test]
async fn a_cyclic_thread_and_a_deleted_parent_are_plain_answers() {
	let dir = TempDir::new().unwrap();
	let daemon = Daemon::start(&dir.path().join("data")).await;
	let file = dir.path().join("mail.jsonl");
	let source = daemon
		.add_source(
			"Mail",
			&file,
			&[
				message("a", None),
				message("b", Some("a")),
				message("c", Some("b")),
				// The thread closes on itself: a answers c.
				message("a", Some("c")),
				message("alone", None),
				json!({ "upsert": "attachment", "external_id": "f", "fields": { "name": "plan.pdf", "message_id": "b" } }),
				json!({ "link": "message", "id": "b", "to": "message", "to_id": "c" }),
			],
		)
		.await;
	let b = daemon.message(&source, "b").await;
	let related = daemon.related(&source, &b).await;
	assert_eq!(
		summary(&related),
		[
			group("parent", "Message", &["Message a"]),
			group("child", "Attachments", &["plan.pdf"]),
			group("child", "Messages", &["Message c"]),
			group("links_to", "Messages", &["Message c"]),
		]
	);

	// Every related record opens, and from there the way back shows.
	let c = related["groups"][3]["items"][0].clone();
	assert_eq!(c["preview"], "Text of c");
	let opened = daemon
		.rpc(
			"query:sources.get_item",
			json!({ "source_id": source, "item_id": c["id"] }),
		)
		.await;
	assert_eq!(opened["external_id"], "c");
	assert_eq!(
		summary(&daemon.related(&source, &c["id"]).await),
		[
			group("parent", "Message", &["Message b"]),
			group("child", "Messages", &["Message a"]),
			group("linked_from", "Messages", &["Message b"]),
		]
	);
	let file_id = &related["groups"][1]["items"][0]["id"];
	let opened = daemon
		.rpc(
			"query:sources.get_item",
			json!({ "source_id": source, "item_id": file_id }),
		)
		.await;
	assert_eq!(opened["title"], "plan.pdf");

	let alone = daemon.message(&source, "alone").await;
	assert_eq!(
		daemon.related(&source, &alone).await,
		json!({ "groups": [] })
	);
	assert_eq!(
		daemon.related(&source, &json!("no-such-item")).await,
		Value::Null
	);
	let blank = json!({ "source_id": source, "item_id": " ", "limit": null, "cursor": null });
	let error = daemon
		.call("query:sources.related", blank)
		.await
		.unwrap_err();
	assert!(error.contains("item_id cannot be empty"), "{error}");

	// The service deletes b. Its attachment stays and says so, and c has no link to it any more.
	daemon
		.sync(
			&source,
			&file,
			&[json!({ "delete": "message", "external_id": "b" })],
		)
		.await;
	for (item, others) in [(file_id, vec![]), (&c["id"], vec!["Message a"])] {
		let related = daemon.related(&source, item).await;
		let parent = &related["groups"][0];
		assert_eq!(parent["parent_deleted"], true);
		assert_eq!(
			(&parent["count"], &parent["items"]),
			(&json!(0), &json!([]))
		);
		assert!(
			!related.to_string().contains("Message b"),
			"nothing of the deleted parent is left: {related}"
		);
		let titles: Vec<_> = summary(&related)
			.into_iter()
			.skip(1)
			.flat_map(|(.., titles)| titles)
			.collect();
		assert_eq!(titles, others);
	}
	daemon.core.shutdown().await.unwrap();
}

/// Runs one statement on a source's database, which the test's daemon may have open.
async fn run_sql(database: &Path, sql: &'static str) -> Vec<String> {
	let pool = sqlx::SqlitePool::connect(&format!("sqlite:{}", database.display()))
		.await
		.unwrap();
	let rows = sqlx::query_scalar(sql).fetch_all(&pool).await.unwrap();
	pool.close().await;
	rows
}

/// A quarantined record says so in every query that returns it. A daemon that starts screens
/// the attachments that 3.20 stored without a verdict, although the adapter is gone.
#[tokio::test]
async fn quarantined_records_are_marked_and_unread_ones_are_read_after_a_start() {
	let dir = TempDir::new().unwrap();
	let data = dir.path().join("data");
	let daemon = Daemon::start(&data).await;
	let attachment = json!({ "upsert": "attachment", "external_id": "f",
		"fields": { "name": "plan.pdf", "message_id": "a" } });
	let source = daemon
		.add_source(
			"Mail",
			&dir.path().join("mail.jsonl"),
			&[message("a", None), message("b", Some("a")), attachment],
		)
		.await;
	let page = json!({ "source_id": source, "limit": 50, "offset": 0 });
	let marks = |list: &Value| -> Vec<(String, bool)> {
		let items = list.as_array().unwrap().iter();
		items
			.map(|item| {
				let id = item["external_id"].as_str().unwrap().to_string();
				(id, item["quarantined"].as_bool().unwrap())
			})
			.collect()
	};
	let mark = |id: &str, quarantined| (id.to_string(), quarantined);
	let items = daemon.rpc("query:sources.list_items", page.clone()).await;
	assert_eq!(marks(&items), [mark("b", false), mark("a", false)]);
	let info = daemon
		.rpc("query:sources.get", json!({ "source_id": source }))
		.await;
	assert_eq!(info["item_count"], 2, "the attachment is no item: {info}");
	assert_eq!(info["progress"], Value::Null);

	let library = daemon.core.libraries.get_library(daemon.library).await;
	let database = library
		.unwrap()
		.path()
		.join("archive")
		.join("sources")
		.join(source.as_str().unwrap())
		.join("data.db");
	let verdict = "SELECT _safety_verdict FROM attachments";
	assert_eq!(run_sql(&database, verdict).await, ["safe"]);
	run_sql(
		&database,
		"UPDATE messages SET _safety_verdict = 'quarantined' WHERE external_id = 'b' RETURNING id",
	)
	.await;
	run_sql(
		&database,
		"UPDATE attachments SET _safety_verdict = 'unscreened' RETURNING id",
	)
	.await;

	let items = daemon.rpc("query:sources.list_items", page).await;
	assert_eq!(marks(&items), [mark("b", true), mark("a", false)]);
	let (a, b) = (
		daemon.message(&source, "a").await,
		daemon.message(&source, "b").await,
	);
	for (item, quarantined) in [(&a, false), (&b, true)] {
		let input = json!({ "source_id": source, "item_id": item });
		let opened = daemon.rpc("query:sources.get_item", input).await;
		assert_eq!(opened["quarantined"], quarantined);
	}
	let related = daemon.related(&source, &a).await;
	let groups = related["groups"].as_array().unwrap();
	let related: Vec<_> = groups.iter().flat_map(|g| marks(&g["items"])).collect();
	assert_eq!(related, [mark("f", false), mark("b", true)]);

	let library = daemon.library;
	daemon.core.shutdown().await.unwrap();
	drop(daemon);
	std::fs::remove_dir_all(data.join("adapters")).unwrap();
	let core = Arc::new(Core::new(data).await.unwrap());
	let daemon = Daemon { core, library };
	daemon
		.rpc("query:sources.list", json!({ "data_type": null }))
		.await;
	tokio::time::timeout(Duration::from_secs(60), async {
		while run_sql(&database, verdict).await != ["safe"] {
			tokio::time::sleep(Duration::from_millis(20)).await;
		}
	})
	.await
	.expect("the attachment is screened");
	let quarantined = "SELECT external_id FROM messages WHERE _safety_verdict = 'quarantined'";
	assert_eq!(run_sql(&database, quarantined).await, ["b"]);
	daemon.core.shutdown().await.unwrap();
}

#[tokio::test]
async fn a_source_the_caller_cannot_read_gives_nothing_away() {
	let dir = TempDir::new().unwrap();
	let mut daemon = Daemon::start(&dir.path().join("data")).await;
	let source = daemon
		.add_source(
			"Diary",
			&dir.path().join("diary.jsonl"),
			&[message("private", None), message("answer", Some("private"))],
		)
		.await;
	let item = daemon.message(&source, "private").await;
	let related = daemon.related(&source, &item).await;
	assert_eq!(summary(&related).len(), 1);
	let source_id = source.as_str().unwrap();
	let home = daemon.library;
	let core = daemon.core.clone();
	let library = core.libraries.get_library(home).await.unwrap();
	let folder = library
		.path()
		.join("archive")
		.join("sources")
		.join(source_id);
	assert!(folder.join("data.db").is_file());
	let library_folder = library.path().file_name().unwrap().to_str().unwrap();
	let relative = format!("../../../{library_folder}/archive/sources/{source_id}");

	// A session without the right to read is refused before the query runs.
	let input = || RelatedSourceItemsInput {
		source_id: source_id.to_string(),
		item_id: item.as_str().unwrap().to_string(),
		limit: None,
		cursor: None,
	};
	let api = ApiDispatcher::new(core.context.clone());
	let mut session = SessionContext::device_session(Uuid::new_v4(), "guest".into());
	session = session.with_library(home);
	let read = api
		.execute_library_query::<RelatedSourceItemsQuery>(input(), session.clone())
		.await;
	assert_eq!(read.unwrap().unwrap().groups.len(), 1);
	session.permissions.library.can_read = false;
	let refused = api
		.execute_library_query::<RelatedSourceItemsQuery>(input(), session)
		.await
		.unwrap_err();
	assert!(!refused.to_string().contains("Message"), "{refused}");

	// Another library's session knows the ids, and even where the files are.
	let secret = LibraryPassword::new("correct horse".into());
	let other = core
		.libraries
		.create_library_with_password("Work", None, core.context.clone(), Some(&secret))
		.await
		.unwrap();
	daemon.library = other.id();
	for id in [source_id, &relative, folder.to_str().unwrap()] {
		let of_item = json!({ "source_id": id, "item_id": item, "limit": null, "cursor": null });
		for (method, input) in [
			("query:sources.related", of_item.clone()),
			("query:sources.get_item", of_item.clone()),
			(
				"query:sources.list_items",
				json!({ "source_id": id, "limit": 10, "offset": 0 }),
			),
		] {
			let error = daemon
				.call(method, input)
				.await
				.expect_err("another library's source");
			assert!(error.contains("source not found"), "{method}: {error}");
			assert!(!error.contains("Message"), "{method}: {error}");
		}
	}

	// It cannot delete it either, nor any other folder of the person.
	let documents = dir.path().join("Documents");
	std::fs::create_dir_all(&documents).unwrap();
	std::fs::write(documents.join("thesis.txt"), "years of work").unwrap();
	// From `<library>/archive/sources` up to the folder that holds `data` and `Documents`.
	let depth = library.path().strip_prefix(dir.path()).unwrap();
	let up = "../".repeat(depth.components().count() + 2);
	let other_sources = other.path().join("archive").join("sources");
	let to_documents = format!("{up}Documents");
	assert!(other_sources
		.join(&to_documents)
		.join("thesis.txt")
		.is_file());
	for id in [
		source_id,
		&relative,
		folder.to_str().unwrap(),
		&to_documents,
		documents.to_str().unwrap(),
	] {
		let error = daemon
			.call("action:sources.delete.input", json!({ "source_id": id }))
			.await
			.expect_err("a folder that is no source of this library");
		assert!(error.contains("source not found"), "{id}: {error}");
		assert!(documents.join("thesis.txt").is_file(), "{id}");
		assert!(folder.join("data.db").is_file(), "{id}");
	}

	// A locked library answers nothing, not even about its own sources.
	let own = daemon
		.add_source(
			"Mail",
			&dir.path().join("mail.jsonl"),
			&[message("x", None), message("y", Some("x"))],
		)
		.await;
	let x = daemon.message(&own, "x").await;
	assert_eq!(summary(&daemon.related(&own, &x).await).len(), 1);
	drop(other);
	core.libraries.close_library(daemon.library).await.unwrap();
	let input = json!({ "source_id": own, "item_id": x, "limit": null, "cursor": null });
	let error = daemon
		.call("query:sources.related", input)
		.await
		.unwrap_err();
	assert!(!error.contains("Message"), "{error}");

	// Once a source is removed from its library, its ids open nothing there either.
	daemon.library = home;
	daemon
		.rpc(
			"action:sources.delete.input",
			json!({ "source_id": source }),
		)
		.await;
	assert!(!folder.exists());
	let input = json!({ "source_id": source, "item_id": item, "limit": null, "cursor": null });
	let error = daemon
		.call("query:sources.related", input)
		.await
		.unwrap_err();
	assert!(error.contains("source not found"), "{error}");
	drop(library);
	core.shutdown().await.unwrap();
}
