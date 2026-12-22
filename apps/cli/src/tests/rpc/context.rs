//! The library helpers of `Context` against a scripted daemon: lookup by name, the current
//! library and its jobs, creating a library and repairing a stale selection.

use super::scripted::Script;
use super::*;
use crate::config::CliConfig;
use crate::context::Context;
use wing_core::client::CoreClient;

const SECOND: &str = "550e8400-e29b-41d4-a716-446655440031";

fn uuid(id: &str) -> uuid::Uuid {
	uuid::Uuid::parse_str(id).unwrap()
}

fn context(daemon: &super::scripted::Daemon, dir: &tempfile::TempDir) -> Context {
	Context::new(
		CoreClient::new(daemon.addr.clone()),
		OutputFormat::Json,
		dir.path().to_path_buf(),
		daemon.addr.clone(),
	)
	.unwrap()
}

fn stored(dir: &tempfile::TempDir) -> Option<uuid::Uuid> {
	CliConfig::load(&dir.path().to_path_buf())
		.unwrap()
		.current_library_id
}

fn libraries() -> Value {
	json!([
		{ "id": LIBRARY, "name": "isolated", "path": "first", "stats": null },
		{ "id": SECOND, "name": "second", "path": "second", "stats": null }
	])
}

#[tokio::test]
async fn library_selection_is_kept_in_the_cli_config() {
	let daemon = Script::default()
		.ok("query:libraries.list", libraries())
		.start()
		.await;
	let dir = tempfile::tempdir().unwrap();
	let mut ctx = context(&daemon, &dir);
	assert!(!ctx.has_active_library());
	assert!(ctx
		.require_current_library()
		.unwrap_err()
		.to_string()
		.contains("No library selected"));
	assert!(ctx.get_current_library_id_or_throw().is_err());
	assert!(ctx.get_current_library_info().await.unwrap().is_none());

	ctx.switch_to_library_named("second").await.unwrap();
	assert_eq!(ctx.get_current_library_id(), Some(uuid(SECOND)));
	assert_eq!(stored(&dir), Some(uuid(SECOND)));
	assert!(ctx
		.switch_to_library_named("missing")
		.await
		.unwrap_err()
		.to_string()
		.contains("Library 'missing' not found"));

	ctx.set_current_library(uuid(LIBRARY)).unwrap();
	assert_eq!(stored(&dir), Some(uuid(LIBRARY)));
	ctx.switch_to_library(uuid(SECOND)).unwrap();
	assert_eq!(stored(&dir), Some(uuid(SECOND)));
	assert_eq!(ctx.get_current_library_id_or_throw().unwrap(), uuid(SECOND));
	ctx.clear_current_library().unwrap();
	assert_eq!(stored(&dir), None);
	assert!(!ctx.has_active_library());
}

#[tokio::test]
async fn current_library_info_status_and_jobs_come_from_the_daemon() {
	let now = wing_core::timestamp::Timestamp::now();
	let info = wing_core::domain::Library {
		id: library(),
		name: "isolated".into(),
		description: None,
		path: "fixture".into(),
		created_at: now,
		updated_at: now,
		settings: Default::default(),
		statistics: Default::default(),
	};
	let daemon = Script::with_library()
		.ok("query:libraries.info", serde_json::to_value(&info).unwrap())
		.ok(
			"query:jobs.list",
			json!({"jobs":[{"id":TAG,"name":"indexer","device_id":LIBRARY,"status":"running",
				"progress":0.5,"action_type":null,"action_context":null,
				"created_at":"2026-01-01T00:00:00Z","started_at":null,"completed_at":null}]}),
		)
		.start()
		.await;
	let dir = tempfile::tempdir().unwrap();
	let ctx = context(&daemon, &dir).with_library_id(library());
	assert_eq!(
		ctx.get_current_library_info().await.unwrap().unwrap().name,
		"isolated"
	);
	assert_eq!(
		ctx.get_current_library_status().await.unwrap().unwrap().id,
		library()
	);
	let jobs = ctx
		.get_current_library_jobs(Some(wing_core::infra::job::types::JobStatus::Running))
		.await
		.unwrap();
	assert_eq!(jobs.len(), 1);
	assert_eq!(jobs[0].name, "indexer");
	assert_eq!(daemon.payload("query:jobs.list")["status"], "running");
	assert!(daemon
		.seen()
		.iter()
		.filter(|seen| seen.method != "query:libraries.list")
		.all(|seen| seen.library == Some(library())));
}

#[tokio::test]
async fn creating_a_library_switches_to_it_only_when_asked() {
	let daemon = Script::default()
		.ok(
			"action:libraries.create.input",
			json!({"library_id":SECOND,"name":"new","path":"/fixture/new"}),
		)
		.start()
		.await;
	let dir = tempfile::tempdir().unwrap();
	let mut ctx = context(&daemon, &dir);
	let id = ctx
		.create_and_switch_to_library("new".into(), "/fixture/new".into(), false)
		.await
		.unwrap();
	assert_eq!(id, uuid(SECOND));
	assert!(!ctx.has_active_library());
	ctx.create_and_switch_to_library("new".into(), "/fixture/new".into(), true)
		.await
		.unwrap();
	assert_eq!(ctx.get_current_library_id(), Some(uuid(SECOND)));
	let input = daemon
		.payloads("action:libraries.create.input")
		.pop()
		.unwrap();
	assert_eq!(input["name"], "new");
	assert_eq!(input["path"], "/fixture/new");
	// A core action: no library goes with the request.
	assert!(daemon.seen().iter().all(|seen| seen.library.is_none()));
}

#[tokio::test]
async fn a_stale_selection_moves_to_the_first_library_or_is_cleared() {
	let daemon = Script::default()
		.ok("query:libraries.list", libraries())
		.start()
		.await;
	let dir = tempfile::tempdir().unwrap();
	let mut ctx = context(&daemon, &dir);
	ctx.set_library_id(uuid(TAG)).unwrap();
	ctx.validate_and_fix_library().await.unwrap();
	assert_eq!(ctx.get_current_library_id(), Some(library()));
	assert_eq!(stored(&dir), Some(library()));

	// A selection that still exists stays.
	ctx.set_library_id(uuid(SECOND)).unwrap();
	ctx.validate_and_fix_library().await.unwrap();
	assert_eq!(stored(&dir), Some(uuid(SECOND)));

	let daemon = Script::default()
		.ok("query:libraries.list", json!([]))
		.start()
		.await;
	let mut ctx = context(&daemon, &dir);
	assert_eq!(ctx.get_current_library_id(), Some(uuid(SECOND)));
	ctx.validate_and_fix_library().await.unwrap();
	assert_eq!(ctx.get_current_library_id(), None);
	assert_eq!(stored(&dir), None);
}
