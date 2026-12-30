//! Deleting a source: only the folder of a registered source goes, whatever the id says, and a
//! deletion that was cut short can be repeated. Work on a source ends when it is deleted.

mod support;

use std::future::Future;
use std::path::Path;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use serde_json::json;
use support::Stuck;
use wing_archive::adapter::script::ScriptAdapter;
use wing_archive::adapter::Adapter;
use wing_archive::db::SourceDb;
use wing_archive::source::SourceManager;
use wing_archive::{DataTypeSchema, Engine, EngineConfig, Error, SourceInfo, SyncReport};

const MANIFEST: &str = r#"
[adapter]
id = "lines"
name = "Lines"
summary = "Prints nothing"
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

[search]
primary_model = "note"
title = "title"
preview = "title"
search_fields = ["title"]
"#;

/// The engine of the library `name`, with the adapter `lines`.
async fn library(root: &Path, name: &str) -> Engine {
	let adapter = root.join("lines");
	std::fs::create_dir_all(&adapter).unwrap();
	std::fs::write(adapter.join("adapter.toml"), MANIFEST).unwrap();
	std::fs::write(adapter.join("sync.py"), "").unwrap();
	let data_dir = root.join(name);
	let engine = Engine::new(EngineConfig { data_dir }).await.unwrap();
	let adapter = ScriptAdapter::from_dir(&adapter).unwrap();
	engine.adapters().register(Arc::new(adapter));
	engine
}

async fn add(engine: &Engine, name: &str) -> SourceInfo {
	engine
		.create_source(name, "lines", json!({}))
		.await
		.unwrap()
}

async fn names(engine: &Engine) -> Vec<String> {
	let sources = engine.list_sources().await.unwrap();
	sources.into_iter().map(|source| source.name).collect()
}

#[tokio::test]
async fn an_id_that_is_a_path_deletes_nothing() {
	let dir = tempfile::tempdir().unwrap();
	let documents = dir.path().join("Documents");
	std::fs::create_dir_all(&documents).unwrap();
	std::fs::write(documents.join("thesis.txt"), "years of work").unwrap();
	let home = library(dir.path(), "home").await;
	let work = library(dir.path(), "work").await;
	let diary = add(&home, "Diary").await;
	let mail = add(&work, "Mail").await;
	let diary_db = home
		.sources()
		.source_dir(&diary.id)
		.unwrap()
		.join("data.db");
	let mail_db = work.sources().source_dir(&mail.id).unwrap().join("data.db");

	let to_diary = format!("../../home/sources/{}", diary.id);
	let through_mail = format!("{}/../../../Documents", mail.id);
	for id in [
		"../../Documents",
		documents.to_str().unwrap(),
		&to_diary,
		diary_db.parent().unwrap().to_str().unwrap(),
		&through_mail,
		"..",
		".",
		"",
		// The id of another library's source is a plain name, but not one of this library.
		&diary.id,
	] {
		let error = work.delete_source(id).await.unwrap_err();
		assert!(
			matches!(&error, Error::SourceNotFound(named) if named == id),
			"{id:?}: {error}"
		);
		assert!(documents.join("thesis.txt").is_file(), "{id:?}");
		assert!(diary_db.is_file(), "{id:?}");
		assert!(mail_db.is_file(), "{id:?}");
	}
	assert_eq!(names(&home).await, ["Diary"]);
	assert_eq!(names(&work).await, ["Mail"]);

	work.delete_source(&mail.id).await.unwrap();
	assert!(!mail_db.parent().unwrap().exists());
	assert!(names(&work).await.is_empty());
	assert!(diary_db.is_file() && documents.join("thesis.txt").is_file());
}

/// The registry protects the engine; this protects every other caller of the source manager.
#[tokio::test]
async fn the_source_manager_refuses_an_id_that_is_not_a_plain_name() {
	let dir = tempfile::tempdir().unwrap();
	let outside = dir.path().join("outside");
	std::fs::create_dir_all(&outside).unwrap();
	std::fs::write(outside.join("file.txt"), "keep").unwrap();
	let sources_dir = dir.path().join("sources");
	let sources = SourceManager::new(sources_dir.clone());
	let schema = wing_archive::schema::parser::parse(
		MANIFEST
			.split_once("[data_type]")
			.map(|(_, schema)| format!("[data_type]{schema}"))
			.unwrap()
			.as_str(),
	)
	.unwrap();
	sources.create("kept", &schema).await.unwrap();

	let refused = |result: Result<(), Error>, id: &str| {
		assert!(
			matches!(&result, Err(Error::InvalidSourceId(named)) if named == id),
			"{id:?}: {result:?}"
		);
	};
	for id in [
		"../outside",
		outside.to_str().unwrap(),
		"",
		".",
		"..",
		"kept/",
		"kept/../../outside",
		"..\\outside",
		"\\\\server\\share",
		"C:",
		"C:outside",
		"kept?mode=memory",
		"kept\0",
		"kept ",
	] {
		refused(sources.delete(id).await, id);
		refused(sources.create(id, &schema).await, id);
		refused(sources.open(id).await.map(drop), id);
		refused(sources.open_with_migration(id, &schema).await.map(drop), id);
		refused(sources.source_dir(id).map(drop), id);
		assert!(outside.join("file.txt").is_file(), "{id:?}");
		assert!(sources_dir.join("kept").join("data.db").is_file(), "{id:?}");
	}
	let folders = std::fs::read_dir(&sources_dir).unwrap().count();
	assert_eq!(folders, 1, "no refused id created a folder");
	assert!(!outside.join("data.db").exists());

	sources.delete("kept").await.unwrap();
	assert!(!sources_dir.join("kept").exists());
	// A folder that is already gone is what the caller asked for.
	sources.delete("kept").await.unwrap();
}

#[tokio::test]
async fn a_deletion_that_was_cut_short_finishes_when_repeated() {
	let dir = tempfile::tempdir().unwrap();
	let engine = library(dir.path(), "home").await;
	let gone = add(&engine, "Gone").await;
	let partly = add(&engine, "Partly").await;
	let stuck = add(&engine, "Stuck").await;
	let folder = |source: &SourceInfo| engine.sources().source_dir(&source.id).unwrap();
	let (gone_dir, partly_dir, stuck_dir) = (folder(&gone), folder(&partly), folder(&stuck));

	// What a crash leaves after the folder of one source and during that of another.
	std::fs::remove_dir_all(&gone_dir).unwrap();
	std::fs::create_dir_all(partly_dir.join("state")).unwrap();
	std::fs::write(partly_dir.join("state").join("token"), "x").unwrap();
	std::fs::remove_file(partly_dir.join("data.db")).unwrap();
	// And a folder that the system does not let go: here, a file where the folder was.
	std::fs::remove_dir_all(&stuck_dir).unwrap();
	std::fs::write(&stuck_dir, "x").unwrap();
	drop(engine);

	// The next start still lists them, so the person can delete them again.
	let engine = library(dir.path(), "home").await;
	assert_eq!(names(&engine).await.len(), 3);
	assert!(engine.list_items(&gone.id, 10, 0).await.is_err());
	engine.delete_source(&gone.id).await.unwrap();
	engine.delete_source(&partly.id).await.unwrap();
	assert!(!partly_dir.exists());

	assert!(engine.delete_source(&stuck.id).await.is_err());
	assert_eq!(
		names(&engine).await,
		["Stuck"],
		"an entry goes only after its folder"
	);
	std::fs::remove_file(&stuck_dir).unwrap();
	engine.delete_source(&stuck.id).await.unwrap();
	assert!(names(&engine).await.is_empty());
	assert!(matches!(
		engine.delete_source(&stuck.id).await,
		Err(Error::SourceNotFound(_))
	));
}

/// Files of the source `id` that this process has open, also those already deleted. Windows
/// needs no list: it does not delete a folder with an open file.
fn open_files(id: &str) -> Vec<String> {
	let Ok(files) = std::fs::read_dir("/proc/self/fd") else {
		return Vec::new();
	};
	files
		.flatten()
		.filter_map(|file| std::fs::read_link(file.path()).ok())
		.map(|file| file.to_string_lossy().into_owned())
		.filter(|file| file.contains(id))
		.collect()
}

/// Deletes a source that something works on, and checks that nothing is left of it.
async fn delete_at_once(engine: &Engine, source: &SourceInfo) {
	let folder = engine.sources().source_dir(&source.id).unwrap();
	tokio::time::timeout(Duration::from_secs(10), engine.delete_source(&source.id))
		.await
		.expect("the deletion waits for the work")
		.unwrap();
	assert_eq!(open_files(&source.id), Vec::<String>::new());
	assert!(!folder.exists());
}

/// The screening of a large source can take minutes, and starts by itself. A deletion ends it,
/// and the screening goes on with the other sources.
#[tokio::test]
async fn a_source_is_deleted_while_it_is_screened() {
	let dir = tempfile::tempdir().unwrap();
	let screener = Arc::new(Stuck::after(0));
	let engine = library(dir.path(), "home").await;
	let engine = Arc::new(engine.with_screener(screener.clone()));
	let (kept, gone) = (add(&engine, "Kept").await, add(&engine, "Gone").await);
	for source in [&kept, &gone] {
		let db = engine.sources().open(&source.id).await.unwrap();
		db.upsert("note", "1", &json!({ "title": source.name }))
			.await
			.unwrap();
		db.close().await;
	}

	let screening = tokio::spawn({
		let engine = engine.clone();
		async move { engine.screen_pending().await }
	});
	let waiting = tokio::time::timeout(Duration::from_secs(60), screener.waiting.notified());
	waiting.await.expect("the screening starts");
	// The screening decides which source comes first; that one is read now.
	let reads_kept = screener.asked.lock().unwrap()[0].contains("Kept");
	let (first, second) = if reads_kept {
		(&kept, &gone)
	} else {
		(&gone, &kept)
	};
	delete_at_once(&engine, first).await;
	let screened = tokio::time::timeout(Duration::from_secs(10), screening)
		.await
		.expect("the screening goes on")
		.unwrap();
	assert_eq!(screened.unwrap(), 1, "the record of the other source");
	assert_eq!(names(&engine).await, [second.name.as_str()]);
}

/// Stores one record, writes another one and then waits for a service that never answers, unless
/// it `answers`.
struct Service {
	schema: DataTypeSchema,
	answers: bool,
	waiting: tokio::sync::Notify,
}

impl Adapter for Service {
	fn id(&self) -> &str {
		"service"
	}
	fn name(&self) -> &str {
		"Service"
	}
	fn data_type(&self) -> &str {
		"note"
	}
	fn schema(&self) -> Option<&DataTypeSchema> {
		Some(&self.schema)
	}
	fn sync<'a>(
		&'a self,
		db: &'a SourceDb,
		_config: &'a serde_json::Value,
	) -> Pin<Box<dyn Future<Output = wing_archive::Result<SyncReport>> + Send + 'a>> {
		Box::pin(async move {
			let mut writer = db.writer().await?;
			let stored = json!({"title": "Stored"});
			writer.upsert("note", "1", &stored).await?;
			writer.commit().await?;
			let waits = json!({"title": "In a batch"});
			writer.upsert("note", "2", &waits).await?;
			if !self.answers {
				self.waiting.notify_one();
				std::future::pending::<()>().await;
			}
			writer.finish().await?;
			Ok(SyncReport::default())
		})
	}
}

/// A library with one source of [`Service`].
async fn service(root: &Path, answers: bool) -> (Arc<Engine>, Arc<Service>, SourceInfo) {
	let engine = library(root, "home").await;
	let lines = ScriptAdapter::from_dir(&root.join("lines")).unwrap();
	let service = Arc::new(Service {
		schema: lines.schema().clone(),
		answers,
		waiting: tokio::sync::Notify::new(),
	});
	engine.adapters().register(service.clone());
	let source = engine.create_source("Service", "service", json!({}));
	let source = source.await.unwrap();
	(Arc::new(engine), service, source)
}

/// A deletion ends an import, however long it would take, and the sync says why it ended.
#[tokio::test]
async fn a_source_is_deleted_while_it_imports() {
	let dir = tempfile::tempdir().unwrap();
	let (engine, service, source) = service(dir.path(), false).await;
	let sync = tokio::spawn({
		let (engine, id) = (engine.clone(), source.id.clone());
		async move { engine.sync(&id).await }
	});
	tokio::time::timeout(Duration::from_secs(60), service.waiting.notified())
		.await
		.expect("the import starts");
	delete_at_once(&engine, &source).await;
	let report = tokio::time::timeout(Duration::from_secs(10), sync)
		.await
		.expect("the import ends")
		.unwrap()
		.unwrap();
	let error = report.error.expect("not a good sync");
	assert!(error.contains("being deleted"), "{error}");
	assert!(names(&engine).await.is_empty());
	assert!(matches!(
		engine.sync(&source.id).await,
		Err(Error::SourceNotFound(_))
	));
}

/// A deletion that the system refused leaves a source that syncs like before.
#[tokio::test]
async fn a_source_that_could_not_be_deleted_syncs_again() {
	let dir = tempfile::tempdir().unwrap();
	let (engine, _, source) = service(dir.path(), true).await;
	let folder = engine.sources().source_dir(&source.id).unwrap();
	let aside = dir.path().join("aside");
	std::fs::rename(&folder, &aside).unwrap();
	std::fs::write(&folder, "x").unwrap();
	assert!(engine.delete_source(&source.id).await.is_err());
	std::fs::remove_file(&folder).unwrap();
	std::fs::rename(&aside, &folder).unwrap();

	let report = engine.sync(&source.id).await.unwrap();
	assert_eq!(report.error, None);
	let source = engine.get_source(&source.id).await.unwrap();
	assert_eq!((source.status.as_str(), source.item_count), ("idle", 2));
	delete_at_once(&engine, &source).await;
}
