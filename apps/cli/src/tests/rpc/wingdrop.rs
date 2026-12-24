//! What `wing network wingdrop` prints for scripts: one JSON document on stdout for every
//! subcommand, everything else on stderr, and an exit code that says how a drop ended.

use super::scripted::{capture, Captured, Daemon, Script};
use super::*;

const DROP: &str = "550e8400-e29b-41d4-a716-446655440040";
const PHONE: &str = "550e8400-e29b-41d4-a716-446655440041";
const OTHER_PHONE: &str = "550e8400-e29b-41d4-a716-446655440042";
const WHEN: &str = "2026-12-24T10:11:12Z";

const OUTGOING: &str = "query:network.wingdrop.outgoing";
const HISTORY: &str = "query:network.wingdrop.history";
const PEERS: &str = "query:network.wingdrop.peers";
const SEND: &str = "action:network.wingdrop.send.input";
const TRUST: &str = "action:network.wingdrop.trust.input";
const CANCEL_JOB: &str = "action:jobs.cancel.input";

async fn wingdrop(daemon: &Daemon, args: &[&str], format: OutputFormat) -> Captured {
	let args: Vec<_> = ["wing", "network", "wingdrop"]
		.iter()
		.chain(args)
		.copied()
		.collect();
	capture(daemon, &args, format, None).await
}

async fn json_of(daemon: &Daemon, args: &[&str]) -> Value {
	wingdrop(daemon, args, OutputFormat::Json).await.ok().json()
}

fn peer(id: &str, name: &str, trusted: bool) -> Value {
	json!({"device_id":id,"device_name":name,"is_connected":true,"auto_accept":trusted,
		"auto_accept_since":trusted.then_some(WHEN)})
}

fn receipt() -> Value {
	json!({"id":TAG,"job_name":"wingdrop_send","drop_id":DROP})
}

fn outgoing(state: &str, cause: Option<&str>, reason: Option<&str>) -> Value {
	json!({"drop_id":DROP,"job_id":TAG,"device_id":PHONE,"device_name":"Phone","state":state,
		"cause":cause,"reason":reason,"file_count":2,"total_bytes":2000,"sent_bytes":0,
		"expires_at":null,"started_at":WHEN})
}

fn offer() -> Value {
	json!({"id":DROP,"from_device_id":PHONE,"from_device_name":"Phone",
		"items":[{"name":"note.txt","is_dir":false,"size":5,"file_count":1}],"total_bytes":5,
		"file_count":1,"expires_at":WHEN,"auto_accepted":false,"resumable":true,"continues":null})
}

fn incoming(state: &str) -> Value {
	json!({"offer":offer(),"state":state,"destinations":["/inbox/note.txt"],"received_files":0,
		"received_bytes":0,"cause":null,"reason":null})
}

fn ended(id: &str, direction: &str, result: &str) -> Value {
	json!({"drop_id":id,"direction":direction,"device_id":PHONE,"device_name":"Phone",
		"result":result,"cause":null,"reason":null,
		"items":[{"name":"note.txt","is_dir":false,"file_count":1,"arrived_files":1,
			"path":"/x/note.txt","exists":true}],
		"item_count":1,"file_count":1,"total_bytes":5,"arrived_files":1,"arrived_bytes":5,
		"started_at":WHEN,"ended_at":WHEN,"continues":null,"can_retry":false})
}

fn page(entries: Vec<Value>) -> Value {
	json!({"total":entries.len(),"entries":entries,"next":null})
}

#[tokio::test]
async fn every_subcommand_prints_one_json_document() {
	let files = json!({"files":[{"name":"note.txt","path":"/x/note.txt","size":5,"arrived":true,
		"exists":true}],"total":1,"unlisted":0});
	let answer = json!({"destinations":["/inbox/note.txt"]});
	let retried =
		json!({"job":{"id":TAG,"job_name":"wingdrop_send"},"drop_id":DROP,"gone_files":1});
	let peers = json!([
		peer(PHONE, "Phone", true),
		peer(OTHER_PHONE, "Tablet", false)
	]);
	let daemon = Script::with_library()
		.ok(SEND, receipt())
		.ok("query:network.wingdrop.pending", json!([offer()]))
		.ok("action:network.wingdrop.respond.input", answer.clone())
		.ok(
			"action:network.wingdrop.cancel.input",
			json!({"cancelled":true}),
		)
		.ok(
			"query:network.wingdrop.incoming",
			json!([incoming("receiving"), incoming("completed")]),
		)
		.ok(OUTGOING, json!([outgoing("completed", None, None)]))
		.ok(HISTORY, page(vec![ended(TAG, "sent", "completed")]))
		.ok("query:network.wingdrop.history_files", files.clone())
		.ok(
			"action:network.wingdrop.clear_history.input",
			json!({"removed":1}),
		)
		.ok("action:network.wingdrop.retry.input", retried.clone())
		.ok(PEERS, peers.clone())
		.ok(
			"query:config.app.get",
			super::commands::app_config(Value::Null),
		)
		.ok(TRUST, peer(PHONE, "Phone", true))
		.start()
		.await;

	for (args, expected) in [
		(&["send", "phone", "report.txt"] as &[&str], receipt()),
		(&["send", PHONE, "a", "b"], receipt()),
		(&["pending"], json!([offer()])),
		(&["accept", DROP], answer.clone()),
		(&["accept", DROP, "--to", "/inbox"], answer.clone()),
		(&["decline", DROP], answer),
		(&["cancel", DROP], json!({"cancelled":true})),
		(
			&["incoming"],
			json!([incoming("receiving"), incoming("completed")]),
		),
		(&["outgoing"], json!([outgoing("completed", None, None)])),
		(
			&["history", "--device", "Phone"],
			page(vec![ended(TAG, "sent", "completed")]),
		),
		(&["history", DROP], files),
		(&["clear-history", "--yes"], json!({"removed":1})),
		(&["retry", DROP], retried),
		(&["peers"], peers),
		(&["trusted"], json!([peer(PHONE, "Phone", true)])),
		(&["trust", "Tablet", "--yes"], peer(PHONE, "Phone", true)),
		(&["untrust", "Phone"], peer(PHONE, "Phone", true)),
		(
			&["list"],
			json!({"incoming":[incoming("receiving")],"outgoing":[],
				"ended":[ended(TAG, "sent", "completed")],"older":false}),
		),
		(
			&["list", "--active"],
			json!({"incoming":[incoming("receiving")],"outgoing":[],"ended":[],"older":false}),
		),
	] {
		assert_eq!(json_of(&daemon, args).await, expected, "{args:?}");
	}

	// A name reaches the daemon as the ID it stands for.
	for sent in daemon.payloads(SEND) {
		assert_eq!(sent["device_id"], PHONE);
	}
	assert_eq!(daemon.payloads(HISTORY)[0]["device_id"], PHONE);
	let trust = daemon.payloads(TRUST);
	assert_eq!(
		trust,
		[
			json!({"device_id":OTHER_PHONE,"auto_accept":true}),
			json!({"device_id":PHONE,"auto_accept":false})
		]
	);
	let answers = daemon.payloads("action:network.wingdrop.respond.input");
	assert_eq!(answers[0]["destination"], Value::Null);
	assert_eq!(
		answers[1],
		json!({"drop_id":DROP,"accept":true,
			"destination":std::path::absolute("/inbox").unwrap()})
	);
	assert_eq!(answers[2]["accept"], false);
}

#[tokio::test]
async fn waiting_ends_with_a_code_for_each_ending() {
	for (state, cause, reason, code, message) in [
		("completed", None, None, 0, ""),
		("declined", None, None, 3, "Phone declined the files."),
		(
			"expired",
			Some("no_answer"),
			None,
			4,
			"Nobody answered on Phone in time.",
		),
		(
			"cancelled",
			Some("receiver_cancelled"),
			None,
			5,
			"The drop was stopped on Phone.",
		),
		(
			"cancelled",
			Some("sender_cancelled"),
			None,
			5,
			"The drop was stopped on this device.",
		),
		(
			"failed",
			Some("no_space"),
			Some("The disk is full"),
			6,
			"The drop failed: The disk is full.",
		),
	] {
		let last = outgoing(state, cause, reason);
		let daemon = Script::with_library()
			.ok(PEERS, json!([peer(PHONE, "Phone", false)]))
			.ok(SEND, receipt())
			.ok(OUTGOING, json!([outgoing("waiting", None, None)]))
			.ok(OUTGOING, json!([outgoing("sending", None, None)]))
			.ok(OUTGOING, json!([last.clone()]))
			.start()
			.await;
		let args = ["send", "Phone", "report.txt", "--wait"];
		let out = wingdrop(&daemon, &args, OutputFormat::Json).await;
		assert_eq!((out.code, out.json()), (code, last), "{out:#?}");
		assert_eq!(out.error.is_none(), code == 0);
		assert!(out.error.unwrap_or_default().starts_with(message));
		for progress in [
			&format!("Drop: {DROP}"),
			"Waiting for an answer on Phone",
			"Sending 2 files, 2.0 KB",
		] {
			assert!(out.stderr.contains(progress), "{}", out.stderr);
			assert!(!out.stdout.contains(progress), "{}", out.stdout);
		}
	}
}

#[tokio::test]
async fn a_wait_finds_a_drop_that_ended_while_the_daemon_restarted() {
	let daemon = Script::with_library()
		.ok(
			"action:network.wingdrop.retry.input",
			json!({
			"job":{"id":TAG,"job_name":"wingdrop_send"},"drop_id":DROP,"gone_files":1}),
		)
		.ok(OUTGOING, json!([]))
		.ok(HISTORY, page(vec![]))
		.ok(HISTORY, page(vec![ended(DROP, "sent", "completed")]))
		.ok(
			"query:jobs.info",
			json!({"id":TAG,"name":"wingdrop_send","status":"queued","progress":0.0,
				"created_at":WHEN,"started_at":null,"completed_at":null,"error_message":null}),
		)
		.start()
		.await;
	let out = wingdrop(&daemon, &["retry", TAG, "--wait"], OutputFormat::Json).await;
	let drop = out.ok().json();
	assert_eq!(drop["state"], "completed");
	assert_eq!(drop["job_id"], TAG);
	assert_eq!(drop["sent_bytes"], 5);
	assert!(out.stderr.contains("not on this device any more: 1 file"));
}

#[tokio::test]
async fn a_wait_ends_when_the_job_never_offered_anything() {
	for (status, error, code) in [("cancelled", None, 5), ("failed", Some("no room"), 6)] {
		let daemon = Script::with_library()
			.ok(SEND, receipt())
			.ok(OUTGOING, json!([]))
			.ok(HISTORY, page(vec![]))
			.ok(
				"query:jobs.info",
				json!({"id":TAG,"name":"wingdrop_send","status":status,"progress":0.0,
					"created_at":WHEN,"started_at":null,"completed_at":WHEN,"error_message":error}),
			)
			.start()
			.await;
		let args = ["send", PHONE, "report.txt", "--wait"];
		let out = wingdrop(&daemon, &args, OutputFormat::Human).await;
		assert_eq!(out.code, code, "{out:#?}");
		out.failed_with(error.unwrap_or("stopped on this device"));
	}
}

#[tokio::test]
async fn a_wait_that_runs_out_of_time_leaves_the_drop_alone_unless_told() {
	let args = ["send", PHONE, "report.txt", "--wait", "--timeout", "1s"];
	let waiting = json!([outgoing("waiting", None, None)]);
	let daemon = Script::with_library()
		.ok(SEND, receipt())
		.ok(OUTGOING, waiting.clone())
		.start()
		.await;
	let out = wingdrop(&daemon, &args, OutputFormat::Json).await;
	assert_eq!(out.code, 7);
	assert_eq!(out.json(), waiting[0]);
	out.failed_with("The drop goes on in the daemon")
		.failed_with(&format!("wing network wingdrop cancel {DROP}"));
	assert!(!daemon.called(CANCEL_JOB));

	// The job stops, or it cannot.
	let args = [&args[..], &["--cancel-on-interrupt"]].concat();
	let stopped = json!([outgoing("cancelled", Some("sender_cancelled"), None)]);
	let script = || {
		Script::with_library()
			.ok(SEND, receipt())
			.ok(OUTGOING, waiting.clone())
	};
	let daemon = script()
		.ok(OUTGOING, waiting.clone())
		.ok(OUTGOING, stopped.clone())
		.ok(CANCEL_JOB, json!({"job_id":TAG,"success":true}))
		.start()
		.await;
	let out = wingdrop(&daemon, &args, OutputFormat::Json).await;
	assert_eq!((out.code, out.json()), (7, stopped[0].clone()), "{out:#?}");
	out.failed_with("The drop was stopped, too.");
	assert_eq!(daemon.payload(CANCEL_JOB)["job_id"], TAG);

	let daemon = script()
		.fail(CANCEL_JOB, DaemonError::OperationFailed("busy".into()))
		.start()
		.await;
	let out = wingdrop(&daemon, &args, OutputFormat::Human).await;
	assert_eq!(out.code, 7);
	out.failed_with("could not be stopped").failed_with("busy");
}

#[tokio::test]
async fn a_name_two_devices_share_is_refused_with_the_candidates() {
	let daemon = Script::with_library()
		.ok(
			PEERS,
			json!([
				peer(PHONE, "Phone", false),
				peer(OTHER_PHONE, "Phone", false)
			]),
		)
		.start()
		.await;
	for args in [
		&["send", "Phone", "report.txt"] as &[&str],
		&["trust", "Phone", "--yes"],
		&["untrust", "Phone"],
		&["history", "--device", "Phone"],
	] {
		let out = wingdrop(&daemon, args, OutputFormat::Human).await;
		assert_eq!(out.code, 1);
		out.failed_with("2 paired devices are called \"Phone\"")
			.has(PHONE)
			.has(OTHER_PHONE);
	}
	assert!(!daemon.called(SEND) && !daemon.called(TRUST));
}

#[tokio::test]
async fn trusting_a_device_needs_an_answer() {
	let daemon = Script::with_library()
		.ok(PEERS, json!([peer(PHONE, "Phone", false)]))
		.ok(
			"query:config.app.get",
			super::commands::app_config(Value::Null),
		)
		.start()
		.await;
	// Nobody is at a terminal here, whatever stdin says.
	let args = ["wing", "network", "wingdrop", "trust", "Phone"];
	for answer in [None, Some("y\n")] {
		let out = capture(&daemon, &args, OutputFormat::Human, answer).await;
		assert_eq!(out.code, 1);
		out.failed_with("Files from Phone will be saved in /home/me/Wingdrop without asking");
		assert!(out.stdout.contains("Add `--yes` to agree."), "{out:#?}");
	}
	assert!(!daemon.called(TRUST));
}

#[tokio::test]
async fn a_drop_this_device_sends_can_be_cancelled_too() {
	let daemon = Script::with_library()
		.ok(
			"action:network.wingdrop.cancel.input",
			json!({"cancelled":false}),
		)
		.ok(OUTGOING, json!([outgoing("sending", None, None)]))
		.ok(CANCEL_JOB, json!({"job_id":TAG,"success":true}))
		.start()
		.await;
	assert_eq!(
		json_of(&daemon, &["cancel", DROP]).await,
		json!({"cancelled":true})
	);
	assert_eq!(daemon.payload(CANCEL_JOB)["job_id"], TAG);
	assert_eq!(
		json_of(&daemon, &["cancel", TAG]).await,
		json!({"cancelled":false})
	);
}

#[tokio::test]
async fn a_drop_that_just_ended_is_listed_once() {
	let daemon = Script::with_library()
		.ok("query:network.wingdrop.incoming", json!([]))
		.ok(OUTGOING, json!([outgoing("sending", None, None)]))
		.ok(HISTORY, {
			let mut page = page(vec![ended(DROP, "sent", "completed")]);
			page["next"] = json!(WHEN);
			page
		})
		.start()
		.await;
	wingdrop(&daemon, &["list", "--limit", "1"], OutputFormat::Human)
		.await
		.ok()
		.has("to Phone: 1 file, 5 B, completed")
		.has("There are older drops.")
		.lacks("sending,");
	assert_eq!(daemon.payload(HISTORY)["limit"], 1);
}
