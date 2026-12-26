//! Jobs of WASM extensions: they run in the guest, report, pause, cancel, resume and fail.
//!
//! The tests use the single-threaded runtime of `#[tokio::test]` on purpose. A guest that
//! ran on an async worker would stop the whole test there.

use std::{
	path::Path,
	time::{Duration, Instant},
};

use sea_orm::{ActiveModelTrait, ActiveValue::Set, EntityTrait};
use serde_json::json;
use tempfile::TempDir;
use wing_core::{
	infra::{
		daemon::rpc::RpcServer,
		job::{
			database::jobs,
			error::JobError,
			types::{JobId, JobStatus},
		},
	},
	library::Library,
};

#[path = "helpers/wasm_guest.rs"]
mod wasm_guest;

use wasm_guest::{guest, in_time, Host, RunningJob};

const COUNTER: &str = "test-extension:counter";

/// A target that the counter does not reach while a test runs.
const FAR: u32 = u32::MAX;

/// Works until it is interrupted, saves "done" as its state and, once it starts from that
/// state, finishes. Started from any other state it never finishes, so a job that ends has
/// continued from its checkpoint.
fn waits_for_an_interruption() -> String {
	guest(
		r#"(data (i32.const 1024) "working")
		(data (i32.const 1040) "\"done\"")
		(data (i32.const 1056) "continued")"#,
		r#"
		(if (i32.eq (local.get $state_len) (i32.const 6)) (then
			(call $progress (f32.const 1) (i32.const 1056) (i32.const 9))
			(return (i32.const 0))))
		(loop $wait
			(call $progress (f32.const 0.5) (i32.const 1024) (i32.const 7))
			(br_if $wait (i32.eqz (call $check_interrupt))))
		(drop (call $checkpoint (i32.const 1040) (i32.const 6)))
		(i32.const 1)"#,
	)
}

async fn host_with_counter(data: &Path) -> Host {
	let host = Host::start(data).await;
	host.install_test_extension();
	host.load("test-extension").await;
	host
}

/// The number in a "Counted 12/99" message.
fn counted(message: &str) -> u32 {
	message
		.split_once("Counted ")
		.and_then(|(_, rest)| rest.split('/').next())
		.and_then(|number| number.parse().ok())
		.unwrap_or_else(|| panic!("not a counter message: {message}"))
}

async fn row(library: &Library, id: JobId) -> Option<jobs::Model> {
	jobs::Entity::find_by_id(id.to_string())
		.one(library.jobs().database().conn())
		.await
		.unwrap()
}

/// Pauses a job and waits until its state is stored.
async fn pause(host: &Host, job: &RunningJob) {
	let before = row(&host.library, job.id).await.unwrap().state;
	host.library.jobs().pause_job(job.id).await.unwrap();
	in_time("the paused state", async {
		while row(&host.library, job.id).await.unwrap().state == before {
			tokio::time::sleep(Duration::from_millis(20)).await;
		}
	})
	.await;
}

#[tokio::test]
async fn the_counter_counts_to_its_target() {
	let data = TempDir::new().unwrap();
	let host = host_with_counter(data.path()).await;

	let mut job = host.dispatch(COUNTER, json!({ "target": 25 })).await;
	assert_eq!(job.finish().await.unwrap(), "Counted 25/25");

	// The guest's own log lines land in the log of its job.
	let log = std::fs::read_to_string(host.library.job_logs_dir().join(format!("{}.log", job.id)))
		.unwrap();
	assert!(
		log.contains("Starting counter (current: 0, target: 25)"),
		"{log}"
	);
	assert!(log.contains("Completed counting to 25"), "{log}");
	host.stop().await;
}

#[tokio::test]
async fn an_error_a_panic_and_a_trap_fail_the_job_with_their_message() {
	let data = TempDir::new().unwrap();
	let host = host_with_counter(data.path()).await;

	let error = host
		.run(COUNTER, json!({ "target": 25, "fail_at": 7 }))
		.await
		.unwrap_err();
	assert!(error.contains("cannot count 7"), "{error}");

	let error = host
		.run(COUNTER, json!({ "target": 25, "panic_at": 8 }))
		.await
		.unwrap_err();
	assert!(error.contains("panicked at 8"), "{error}");

	let error = host
		.run(COUNTER, json!({ "target": "many" }))
		.await
		.unwrap_err();
	assert!(error.contains("job state"), "{error}");

	host.load_guest("traps", json!({ "methods": [] }), &guest("", "unreachable"))
		.await;
	let error = host.run("traps:run", json!(null)).await.unwrap_err();
	assert!(error.contains("the guest trapped: unreachable"), "{error}");

	for (code, expected) in [
		(1, "stopped without being asked"),
		(2, "gave no reason"),
		(9, "unknown exit code 9"),
	] {
		let id = format!("exits-{code}");
		host.load_guest(
			&id,
			json!({ "methods": [] }),
			&guest("", &format!("(i32.const {code})")),
		)
		.await;
		let error = host
			.run(&format!("{id}:run"), json!(null))
			.await
			.unwrap_err();
		assert!(error.contains(expected), "{error}");
	}
	host.stop().await;
}

#[tokio::test]
async fn cancelling_stops_the_guest() {
	let data = TempDir::new().unwrap();
	let host = host_with_counter(data.path()).await;
	let mut job = host.dispatch(COUNTER, json!({ "target": FAR })).await;
	job.progress().await;

	host.cancel(job.id).await;

	assert!(host.library.jobs().get_job(job.id).await.is_none());
	assert!(row(&host.library, job.id).await.is_none());
	host.stop().await;
}

#[tokio::test]
async fn a_paused_job_continues_from_its_checkpoint() {
	let data = TempDir::new().unwrap();
	let host = host_with_counter(data.path()).await;

	let mut job = host.dispatch(COUNTER, json!({ "target": FAR })).await;
	let reached = counted(&job.progress().await);
	pause(&host, &job).await;
	let mut job = host.resume(job.id).await.unwrap();
	assert!(counted(&job.progress().await) > reached);
	host.cancel(job.id).await;

	host.load_guest(
		"waits",
		json!({ "methods": [] }),
		&waits_for_an_interruption(),
	)
	.await;
	let mut job = host.dispatch("waits:run", json!("")).await;
	assert_eq!(job.progress().await, "working");
	pause(&host, &job).await;
	let mut job = host.resume(job.id).await.unwrap();
	assert_eq!(job.finish().await.unwrap(), "continued");
	host.stop().await;
}

#[tokio::test]
async fn a_job_continues_after_a_restart_once_its_extension_is_loaded() {
	let data = TempDir::new().unwrap();
	let host = Host::start(data.path()).await;
	host.load_guest(
		"waits",
		json!({ "methods": [] }),
		&waits_for_an_interruption(),
	)
	.await;
	let mut job = host.dispatch("waits:run", json!("")).await;
	job.progress().await;
	let id = job.id;
	drop(job);
	host.stop().await;

	let host = Host::start(data.path()).await;
	assert_eq!(row(&host.library, id).await.unwrap().status, "paused");

	// Without the extension the job would fail and lose what it did.
	let refused = host.resume(id).await.err().expect("the resume is refused");
	assert!(matches!(refused, JobError::InvalidState(_)), "{refused}");
	assert!(refused.to_string().contains("'waits'"), "{refused}");
	assert_eq!(row(&host.library, id).await.unwrap().status, "paused");

	host.load("waits").await;
	host.resume(id).await.unwrap().finish().await.unwrap();
	host.stop().await;
}

#[tokio::test]
async fn a_job_continues_from_its_last_checkpoint_after_a_crash() {
	let data = TempDir::new().unwrap();
	let host = host_with_counter(data.path()).await;
	let mut job = host.dispatch(COUNTER, json!({ "target": FAR })).await;
	let id = job.id;
	let dispatched = row(&host.library, id).await.unwrap().state;
	let reached = counted(&job.progress().await);
	pause(&host, &job).await;

	// A crash leaves the row as it was while the job ran: running, with its first state.
	jobs::ActiveModel {
		id: Set(id.to_string()),
		status: Set("running".into()),
		state: Set(dispatched),
		..Default::default()
	}
	.update(host.library.jobs().database().conn())
	.await
	.unwrap();
	drop(job);
	host.stop().await;

	let host = Host::start(data.path()).await;
	assert_eq!(row(&host.library, id).await.unwrap().status, "paused");
	host.load("test-extension").await;
	let mut job = host.resume(id).await.unwrap();
	assert!(counted(&job.progress().await) > reached);
	host.cancel(id).await;
	host.stop().await;
}

#[tokio::test]
async fn the_daemon_answers_while_a_guest_runs() {
	let data = TempDir::new().unwrap();
	let host = host_with_counter(data.path()).await;
	let job = host.dispatch(COUNTER, json!({ "target": FAR })).await;
	let status = |id| {
		let jobs = host.library.jobs();
		async move { jobs.get_job(id).await.map(|job| job.status()) }
	};
	in_time("the job to start", async {
		while status(job.id).await != Some(JobStatus::Running) {
			tokio::time::sleep(Duration::from_millis(10)).await;
		}
	})
	.await;

	for _ in 0..20 {
		let asked = Instant::now();
		in_time(
			"core.status",
			RpcServer::execute_json_operation("query:core.status", None, json!({}), &host.core),
		)
		.await
		.unwrap();
		assert!(asked.elapsed() < Duration::from_secs(5));
		assert_eq!(status(job.id).await, Some(JobStatus::Running));
	}
	host.cancel(job.id).await;
	host.stop().await;
}
