//! Commands that follow a daemon stream: `job monitor`, `events monitor`, `logs follow` and
//! `sync metrics --watch`.

use super::scripted::{capture, capture_in, run_in_process, Script};
use super::*;
use wing_core::infra::event::{log_emitter::LogMessage, Event};

const JOB: &str = "550e8400-e29b-41d4-a716-446655440010";
const OTHER_JOB: &str = "550e8400-e29b-41d4-a716-446655440011";

fn job(id: &str, name: &str, status: &str, progress: f32) -> Value {
	json!({"id":id,"name":name,"device_id":LIBRARY,"status":status,"progress":progress,
		"action_type":null,"action_context":null,"created_at":"2026-01-01T00:00:00Z",
		"started_at":null,"completed_at":null})
}

fn job_events(id: &str) -> Vec<Event> {
	let device_id = uuid::Uuid::nil();
	vec![
		Event::JobStarted {
			job_id: id.into(),
			job_type: "indexer".into(),
			device_id,
		},
		Event::JobProgress {
			job_id: id.into(),
			job_type: "indexer".into(),
			device_id,
			progress: 0.5,
			message: Some("halfway".into()),
			generic_progress: None,
		},
		Event::JobPaused {
			job_id: id.into(),
			device_id,
		},
		Event::JobResumed {
			job_id: id.into(),
			device_id,
		},
		Event::JobCompleted {
			job_id: id.into(),
			job_type: "indexer".into(),
			device_id,
			output: wing_core::infra::job::output::JobOutput::Success,
		},
		Event::CoreStarted,
	]
}

#[tokio::test]
async fn simple_job_monitor_follows_each_job_event_until_the_stream_ends() {
	let mut script = Script::with_library().ok(
		"query:jobs.list",
		json!({"jobs":[
			job(OTHER_JOB, "thumbnails", "running", 0.25),
			job(TAG, "finished copy", "completed", 1.0),
		]}),
	);
	for event in job_events(JOB) {
		script = script.event(event);
	}
	let device_id = uuid::Uuid::nil();
	script = script
		// A progress event for a job that started before the monitor connected.
		.event(Event::JobProgress {
			job_id: TAG.into(),
			job_type: "copy".into(),
			device_id,
			progress: 0.75,
			message: None,
			generic_progress: None,
		})
		.event(Event::JobFailed {
			job_id: TAG.into(),
			job_type: "copy".into(),
			device_id,
			error: "disk full".into(),
		})
		.event(Event::JobCancelled {
			job_id: OTHER_JOB.into(),
			job_type: "thumbnails".into(),
			device_id,
		});
	let daemon = script.start().await;

	let out = capture(
		&daemon,
		&["wing", "job", "monitor", "--simple", "--status", "running"],
		OutputFormat::Human,
		None,
	)
	.await;
	out.ok()
		.has("Connected to real-time event stream")
		.has("Job started: indexer [550e8400]")
		.has("Job paused: [550e8400]")
		.has("Job resumed: [550e8400]")
		.has("Job completed: indexer [550e8400]")
		.has("Job failed: copy [550e8400] - disk full")
		.has("Job cancelled: thumbnails [550e8400]");

	let subscription = daemon.payload("subscribe");
	assert_eq!(subscription["filter"], Value::Null);
	let types = subscription["event_types"].as_array().unwrap();
	for kind in [
		"JobProgress",
		"JobStarted",
		"JobCompleted",
		"JobFailed",
		"JobCancelled",
		"JobPaused",
		"JobResumed",
	] {
		assert!(types.contains(&json!(kind)), "{kind}");
	}
	assert_eq!(daemon.payload("query:jobs.list")["status"], "running");
}

#[tokio::test]
async fn simple_job_monitor_for_one_job_filters_the_subscription_and_the_preload() {
	let daemon = Script::with_library()
		.ok(
			"query:jobs.list",
			json!({"jobs":[job(JOB, "index", "running", 0.1), job(OTHER_JOB, "other", "running", 0.2)]}),
		)
		.start()
		.await;
	let out = capture(
		&daemon,
		&["wing", "job", "monitor", "--simple", "--job-id", JOB],
		OutputFormat::Human,
		None,
	)
	.await;
	out.ok();
	assert_eq!(daemon.payload("subscribe")["filter"]["job_id"], JOB);
}

#[tokio::test]
async fn simple_job_monitor_prints_jobs_whose_id_is_shorter_than_eight_bytes() {
	// Jobs reported by another device or an older daemon may carry any string as their id.
	let mut script = Script::with_library().ok("query:jobs.list", json!({"jobs":[]}));
	for event in job_events("job-1") {
		script = script.event(event);
	}
	let device_id = uuid::Uuid::nil();
	script = script
		.event(Event::JobFailed {
			job_id: "é".repeat(5),
			job_type: "copy".into(),
			device_id,
			error: "gone".into(),
		})
		.event(Event::JobCancelled {
			job_id: "x".into(),
			job_type: "copy".into(),
			device_id,
		});
	let daemon = script.start().await;
	let out = capture(
		&daemon,
		&["wing", "job", "monitor", "--simple"],
		OutputFormat::Human,
		None,
	)
	.await;
	out.ok()
		.has("Job started: indexer [job-1]")
		.has("Job completed: indexer [job-1]")
		.has("Job paused: [job-1]")
		.has(&format!("Job failed: copy [{}] - gone", "é".repeat(5)))
		.has("Job cancelled: copy [x]");
}

#[tokio::test]
async fn job_monitor_without_simple_explains_how_to_follow_jobs() {
	let daemon = Script::with_library().start().await;
	capture(
		&daemon,
		&["wing", "job", "monitor"],
		OutputFormat::Human,
		None,
	)
	.await
	.ok()
	.has("TUI Job Monitor")
	.has("wing job monitor --simple");
	assert!(!daemon.called("subscribe"));
}

#[tokio::test]
async fn events_monitor_filters_by_type_and_sends_the_filter_to_the_daemon() {
	let library_id = library();
	let device_id = uuid::Uuid::nil();
	let daemon = Script::with_library()
		.event(Event::LibraryCreated {
			id: library_id,
			name: "kept".into(),
			path: "fixture".into(),
			source: Default::default(),
		})
		.event(Event::ConfigChanged {
			field: "dropped".into(),
		})
		.event(Event::JobStarted {
			job_id: JOB.into(),
			job_type: "indexer".into(),
			device_id,
		})
		.start()
		.await;
	let out = capture(
		&daemon,
		&[
			"wing",
			"events",
			"monitor",
			"--event-type",
			"LibraryCreated, JobStarted",
			"--library-id",
			LIBRARY,
			"--job-id",
			JOB,
			"--device-id",
			TAG,
			"--timestamps",
		],
		OutputFormat::Human,
		None,
	)
	.await;
	out.ok()
		.has("Filtering by library: 550e8400-e29b-41d4-a716-446655440000")
		.has("Filtering by job: 550e8400-e29b-41d4-a716-446655440010")
		.has("Filtering by device: 550e8400-e29b-41d4-a716-446655440001")
		.has("Connected to event stream")
		.has("LibraryCreated: Library 'kept' created")
		.has("JobStarted: Job started: indexer (550e8400)")
		.lacks("dropped");
	let subscription = daemon.payload("subscribe");
	assert_eq!(subscription["event_types"], json!([]));
	assert_eq!(subscription["filter"]["library_id"], LIBRARY);
	assert_eq!(subscription["filter"]["job_id"], JOB);
	assert_eq!(subscription["filter"]["device_id"], TAG);
}

#[tokio::test]
async fn events_monitor_prints_full_json_in_json_verbose_and_pretty_modes() {
	for (flags, expected) in [
		(
			vec!["--format", "json"],
			"ConfigChanged: {\"ConfigChanged\":{\"field\":\"theme\"}}",
		),
		(
			vec!["--verbose"],
			"ConfigChanged: {\"ConfigChanged\":{\"field\":\"theme\"}}",
		),
		(vec!["--pretty"], "\"field\": \"theme\""),
		(vec!["--format", "json-pretty"], "\"field\": \"theme\""),
	] {
		let daemon = Script::with_library()
			.event(Event::ConfigChanged {
				field: "theme".into(),
			})
			.start()
			.await;
		let mut args = vec!["wing", "events", "monitor"];
		args.extend(flags.iter().copied());
		capture(&daemon, &args, OutputFormat::Human, None)
			.await
			.ok()
			.has(expected);
	}
}

#[tokio::test]
async fn events_monitor_stops_when_the_daemon_reports_a_stream_error() {
	let error = serde_json::to_string(&DaemonResponse::Error(DaemonError::OperationFailed(
		"bus closed".into(),
	)))
	.unwrap();
	let daemon = Script::with_library()
		.event(Event::ConfigChanged {
			field: "before".into(),
		})
		.event_line(&error)
		.event(Event::ConfigChanged {
			field: "after".into(),
		})
		.start()
		.await;
	capture(
		&daemon,
		&["wing", "events", "monitor"],
		OutputFormat::Human,
		None,
	)
	.await
	.ok()
	.has("Configuration changed: before")
	.lacks("Configuration changed: after");
}

#[tokio::test]
async fn event_kinds_mark_noisy_events() {
	let daemon = Script::with_library()
		.ok(
			"query:core.events.list",
			json!({"all_events":["JobProgress","LibraryCreated"],"noisy_events":["JobProgress"],
			"event_info":[
				{"variant":"JobProgress","description":"Progress of a job","is_noisy":true},
				{"variant":"LibraryCreated","description":"A library was created","is_noisy":false}
			]}),
		)
		.start()
		.await;
	capture(
		&daemon,
		&["wing", "events", "kinds"],
		OutputFormat::Human,
		None,
	)
	.await
	.ok()
	.has("JobProgress (noisy): Progress of a job")
	.has("LibraryCreated: A library was created");
}

fn log(level: &str, message: &str, job_id: Option<&str>) -> LogMessage {
	LogMessage {
		timestamp: chrono::DateTime::parse_from_rfc3339("2026-01-02T03:04:05.678Z")
			.unwrap()
			.with_timezone(&chrono::Utc),
		level: level.into(),
		target: "wing_core::ops".into(),
		message: message.into(),
		job_id: job_id.map(Into::into),
		library_id: Some(library()),
	}
}

#[tokio::test]
async fn logs_follow_shows_history_then_streams_messages_with_requested_details() {
	let daemon = Script::with_library()
		.log(log("INFO", "indexing started", Some("abcdefghijkl")))
		.log(log("ERROR", "indexing failed", None))
		.start()
		.await;
	let root = tempfile::tempdir().unwrap();
	std::fs::create_dir(root.path().join("logs")).unwrap();
	std::fs::write(
		root.path().join("logs/daemon.log"),
		"2026-01-02T03:04:05Z INFO ThreadId(1) wing_core::job: old job_id=abcdefghijkl\n\
		 2026-01-02T03:04:06Z DEBUG ThreadId(1) wing_core::job: other job_id=zzz\n",
	)
	.unwrap();
	let out = capture_in(
		&daemon,
		&[
			"wing",
			"logs",
			"follow",
			"--level",
			"info",
			"--component",
			"wing_core",
			"--job-id",
			"abcdefghijkl",
			"--timestamps",
			"--verbose",
			"--show-job-id",
			"--show-library-id",
		],
		OutputFormat::Human,
		None,
		root.path(),
	)
	.await;
	out.ok()
		.has("Filtering by level: info")
		.has("Filtering by component: wing_core")
		.has("Filtering by job: abcdefghijkl")
		.has("Recent logs:")
		.has("old job_id=abcdefghijkl")
		.lacks("other job_id=zzz")
		.has("Connected to real-time log stream")
		.has("[03:04:05.678]  INFO  wing_core::ops [job:abcdefgh] [lib:550e8400] indexing started")
		.has("ERROR wing_core::ops [lib:550e8400] indexing failed");
	let filter = &daemon.payload("subscribe_logs")["filter"];
	assert_eq!(filter["job_id"], "abcdefghijkl");
	assert_eq!(filter["level"], "info");
	assert_eq!(filter["target"], "wing_core");
}

#[tokio::test]
async fn logs_follow_without_history_or_filters_streams_plain_messages() {
	let daemon = Script::with_library()
		.log(log("WARN", "low disk", Some("job")))
		.start()
		.await;
	capture(
		&daemon,
		&["wing", "logs", "follow"],
		OutputFormat::Human,
		None,
	)
	.await
	.ok()
	.has("No historical logs found")
	.has(" WARN  low disk")
	.lacks("[job:");
	assert_eq!(daemon.payload("subscribe_logs")["filter"], Value::Null);
}

#[tokio::test]
async fn logs_show_prints_the_filtered_tail_of_the_newest_rotated_log() {
	let root = tempfile::tempdir().unwrap();
	let logs = root.path().join("logs");
	std::fs::create_dir(&logs).unwrap();
	let old = logs.join("daemon.log.2020-01-01");
	let new = logs.join("daemon.log.2020-01-02");
	std::fs::write(
		&old,
		"2020-01-01T00:00:00Z INFO ThreadId(1) wing_core::old: stale\n",
	)
	.unwrap();
	std::fs::write(
		&new,
		"2020-01-02T00:00:00Z INFO ThreadId(1) wing_core::net: first\n\
		 2020-01-02T00:00:01Z TRACE ThreadId(1) wing_core::net: too verbose\n\
		 2020-01-02T00:00:02Z WARN ThreadId(1) wing_core::net: second\n",
	)
	.unwrap();
	let earlier = std::time::SystemTime::now() - Duration::from_secs(3600);
	std::fs::File::options()
		.write(true)
		.open(&old)
		.unwrap()
		.set_modified(earlier)
		.unwrap();
	let daemon = Script::with_library().start().await;
	capture_in(
		&daemon,
		&[
			"wing",
			"logs",
			"show",
			"--lines",
			"3",
			"--level",
			"info",
			"--verbose",
		],
		OutputFormat::Human,
		None,
		root.path(),
	)
	.await
	.ok()
	.has("Recent logs (last 3 lines)")
	.has(" INFO  wing_core::net first")
	.has(" WARN  wing_core::net second")
	.lacks("too verbose")
	.lacks("stale");
}

#[tokio::test]
async fn sync_metrics_watch_keeps_refreshing_after_a_failed_fetch() {
	let daemon = Script::with_library()
		.fail(
			"query:sync.metrics",
			DaemonError::OperationFailed("metrics unavailable".into()),
		)
		.start()
		.await;
	let watched = tokio::time::timeout(
		Duration::from_millis(700),
		run_in_process(
			&daemon,
			&["wing", "sync", "metrics", "--watch"],
			OutputFormat::Human,
		),
	)
	.await;
	assert!(watched.is_err(), "watch mode returned: {watched:?}");
	assert!(daemon.called("query:sync.metrics"));
}

#[tokio::test]
async fn sync_metrics_watch_requires_a_library() {
	let daemon = Script::default()
		.ok("query:libraries.list", json!([]))
		.start()
		.await;
	let error = run_in_process(
		&daemon,
		&["wing", "sync", "metrics", "--watch"],
		OutputFormat::Human,
	)
	.await
	.unwrap_err();
	assert!(error.to_string().contains("No library selected"), "{error}");
}
