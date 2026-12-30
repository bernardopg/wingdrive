//! `wing access` against a scripted daemon.

use super::*;

const DEVICE: &str = "550e8400-e29b-41d4-a716-446655440002";
const REQUEST: &str = "550e8400-e29b-41d4-a716-446655440003";
const NOW: &str = "2026-01-01T00:00:00Z";

fn device() -> Value {
	json!({
		"device_id": DEVICE,
		"device_name": "Phone",
		"choice": "chosen",
		"introduced": false,
		"libraries": [{
			"library_id": TAG,
			"library_name": "Photos",
			"role": "viewer",
			"given": "viewer",
			"every_paired_device": null,
			"can_change": true,
			"manager_name": "Desk",
		}],
	})
}

fn library_access() -> Value {
	json!({
		"library_id": LIBRARY,
		"library_name": "isolated",
		"manager_name": "Desk",
		"managed_here": true,
		"code": "1234 5678 9012",
		"every_paired_device": "viewer",
		"devices": [
			{"device_id": DEVICE, "name": "Phone", "kind": "phone", "joined_at": NOW,
			 "this_device": false, "paired": true, "role": null, "since": null},
			{"device_id": null, "name": "Old laptop", "kind": null, "joined_at": null,
			 "this_device": false, "paired": false, "role": "editor", "since": 5},
		],
	})
}

fn question(question: Value) -> Value {
	json!([{
		"id": REQUEST, "device_id": DEVICE, "device_name": "Phone", "at": NOW,
		"question": question,
	}])
}

fn manager() -> Value {
	json!({
		"type": "manager", "library_id": LIBRARY, "library_name": "isolated",
		"code": "1234 5678 9012", "replaces": false,
	})
}

fn done() -> Step {
	success(
		"action:access.set_device.input",
		None,
		json!({"access": device(), "unchanged": [
			{"library_id": TAG, "library_name": "Photos", "reason": "Only the manager",
			 "cause": {"type": "not_manager", "manager_name": "Desk"}},
		]}),
	)
}

async fn ok(args: &[&str], steps: Vec<Step>) -> Vec<Value> {
	let (result, requests) = run(args, OutputFormat::Human, steps).await;
	result.unwrap();
	requests
}

#[tokio::test]
async fn list_shows_devices_and_what_waits() {
	let steps = || {
		vec![
			listing(),
			success("query:access.devices", None, json!([device()])),
			success("query:access.requests", None, question(manager())),
		]
	};
	let sent = ok(&["wing", "access", "list", DEVICE], steps()).await;
	assert_eq!(sent[1]["device_id"], DEVICE);
	let sent = ok(&["wing", "access", "list"], steps()).await;
	assert_eq!(sent[1]["device_id"], json!(null));
	let (result, _) = run(
		&["wing", "access", "list"],
		OutputFormat::Json,
		vec![listing(), success("query:access.devices", None, json!([]))],
	)
	.await;
	result.unwrap();
}

#[tokio::test]
async fn grant_adds_one_library_or_everything() {
	let sent = ok(
		&["wing", "access", "grant", DEVICE, "--role", "viewer"],
		vec![
			listing(),
			listing(),
			success("query:access.devices", None, json!([device()])),
			done(),
		],
	)
	.await;
	assert_eq!(
		sent[3],
		json!({"device_id": DEVICE, "choice": {"type": "libraries", "libraries": [
			{"library_id": TAG, "role": "viewer"}, {"library_id": LIBRARY, "role": "viewer"},
		]}})
	);
	let sent = ok(
		&["wing", "access", "grant", DEVICE, "--everything"],
		vec![listing(), done()],
	)
	.await;
	assert_eq!(
		sent[1]["choice"],
		json!({"type": "everything", "role": "editor"})
	);
}

#[tokio::test]
async fn revoke_takes_one_library_or_everything() {
	let sent = ok(
		&["wing", "access", "revoke", DEVICE, "--yes"],
		vec![listing(), done()],
	)
	.await;
	assert_eq!(sent[1]["choice"], json!({"type": "nothing"}));
	let sent = ok(
		&[
			"wing",
			"access",
			"revoke",
			DEVICE,
			"--library",
			"isolated",
			"-y",
		],
		vec![
			listing(),
			listing(),
			success("query:access.devices", None, json!([device()])),
			done(),
		],
	)
	.await;
	assert_eq!(
		sent[3]["choice"]["libraries"],
		json!([{"library_id": TAG, "role": "viewer"}])
	);
}

#[tokio::test]
async fn the_switch_and_the_first_manager_name_the_library() {
	let method = "action:access.set_every_paired_device.input";
	for (word, role) in [("viewer", json!("viewer")), ("off", json!(null))] {
		let sent = ok(
			&["wing", "access", "everyone", word],
			vec![
				listing(),
				listing(),
				success(method, None, library_access()),
			],
		)
		.await;
		assert_eq!(sent[2], json!({"library_id": LIBRARY, "role": role}));
	}
	let (result, _) = run(
		&["wing", "access", "everyone", "owner"],
		OutputFormat::Human,
		vec![listing()],
	)
	.await;
	assert!(result.unwrap_err().to_string().contains("or off"));

	let about = || success("query:access.library", None, library_access());
	let named = || success("action:access.manage_library.input", None, library_access());
	let sent = ok(
		&["wing", "access", "manage", "--device", "phone", "--yes"],
		vec![listing(), listing(), about(), named()],
	)
	.await;
	assert_eq!(
		sent[3],
		json!({"library_id": LIBRARY, "all": false,
			"devices": [{"device_id": DEVICE, "role": "editor"}]})
	);
	let sent = ok(
		&["wing", "access", "manage", "isolated", "--all", "--yes"],
		vec![listing(), listing(), about(), named()],
	)
	.await;
	assert_eq!(sent[3]["all"], true);
	ok(
		&["wing", "access", "library"],
		vec![listing(), listing(), about()],
	)
	.await;
}

#[tokio::test]
async fn a_question_is_answered_with_yes_or_no() {
	for (word, accept) in [("accept", true), ("refuse", false)] {
		let sent = ok(
			&["wing", "access", word, "--yes"],
			vec![
				listing(),
				success("query:access.requests", None, question(manager())),
				success(
					"action:access.answer_request.input",
					None,
					question(manager())[0].clone(),
				),
			],
		)
		.await;
		assert_eq!(sent[2], json!({"request_id": REQUEST, "accept": accept}));
	}
	// "What may it see?" takes a choice and not a yes.
	let (result, _) = run(
		&["wing", "access", "accept", "phone", "--yes"],
		OutputFormat::Human,
		vec![
			listing(),
			success(
				"query:access.requests",
				None,
				question(json!({"type": "look"})),
			),
		],
	)
	.await;
	assert!(result
		.unwrap_err()
		.to_string()
		.contains("wing access grant"));
}
