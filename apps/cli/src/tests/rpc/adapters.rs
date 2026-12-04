use super::*;

fn card(id: &str, installed: Option<&str>, update: bool, consent: bool) -> Value {
	json!({"id":id,"name":id,"summary":"A fixture","description":"Fixture adapter",
		"translations":{},"version":"2.0","author":"Test","license":"MIT","homepage":null,
		"categories":[],"trust":"community","permissions":{"read":["/fixture"],"network":["example.invalid"],"secrets":["token"],"tools":["python"]},
		"platforms":[],"supported_here":true,"runtime_available":true,"installed_version":installed,
		"update_available":update,"update_needs_consent":consent,"revoked_reason":null,"icon_svg":null})
}

fn store(cards: Vec<Value>) -> Value {
	json!({"sequence":42,"isolation":"none","generated_at":null,"adapters":cards,"updates":1})
}

#[tokio::test]
async fn browse_list_and_outdated_use_expected_rpc() {
	for (command, method) in [
		("browse", "action:adapters.store.refresh.input"),
		("list", "query:adapters.store.list"),
		("outdated", "action:adapters.store.refresh.input"),
	] {
		let (result, requests) = run(
			&["wing", "adapters", command],
			OutputFormat::Human,
			vec![
				listing(),
				success(
					method,
					None,
					store(vec![card("alpha", Some("1.0"), true, false)]),
				),
			],
		)
		.await;
		result.unwrap();
		assert_eq!(requests[1], json!({}));
	}
}

#[tokio::test]
async fn install_and_update_forward_consent_and_select_targets() {
	for (command, installed, consent, expected_consent) in [
		("install", None, false, true),
		("update", Some("1.0"), false, false),
		("update", Some("1.0"), true, true),
	] {
		let (result, requests) = run(
			&["wing", "adapters", command, "alpha", "--yes"],
			OutputFormat::Human,
			vec![
				listing(),
				success(
					"action:adapters.store.refresh.input",
					None,
					store(vec![
						card("alpha", installed, true, consent),
						card("other", Some("1.0"), true, false),
					]),
				),
				success(
					"action:adapters.store.install.input",
					None,
					json!({"id":"alpha","version":"2.0","previous_version":installed}),
				),
			],
		)
		.await;
		result.unwrap();
		assert_eq!(
			requests[2],
			json!({"id":"alpha","accept_permissions":expected_consent})
		);
	}
}

#[tokio::test]
async fn missing_install_and_update_arguments_return_errors() {
	for (args, expected) in [
		(
			vec!["wing", "adapters", "install", "missing"],
			"missing is not in the adapter store",
		),
		(
			vec!["wing", "adapters", "update"],
			"Name an adapter or pass --all",
		),
	] {
		let (result, _) = run(
			&args,
			OutputFormat::Human,
			vec![
				listing(),
				success("action:adapters.store.refresh.input", None, store(vec![])),
			],
		)
		.await;
		assert!(result.unwrap_err().to_string().contains(expected));
	}
}

#[tokio::test]
async fn update_all_and_remove_send_expected_payloads() {
	let (result, requests) = run(
		&["wing", "adapters", "update", "--all", "-y"],
		OutputFormat::Human,
		vec![
			listing(),
			success(
				"action:adapters.store.refresh.input",
				None,
				store(vec![
					card("alpha", Some("1.0"), true, false),
					card("current", Some("2.0"), false, false),
				]),
			),
			success(
				"action:adapters.store.install.input",
				None,
				json!({"id":"alpha","version":"2.0","previous_version":"1.0"}),
			),
		],
	)
	.await;
	result.unwrap();
	assert_eq!(requests[2]["id"], "alpha");
	let (result, requests) = run(
		&["wing", "adapters", "remove", "alpha", "-y"],
		OutputFormat::Json,
		vec![
			listing(),
			success(
				"action:adapters.store.remove.input",
				None,
				json!({"id":"alpha"}),
			),
		],
	)
	.await;
	result.unwrap();
	assert_eq!(requests[1], json!({"id":"alpha"}));
}

fn restore_result(id: &str, outcome: &str, permissions: Value) -> Value {
	json!({"id":id,"locked_version":"1.0","outcome":outcome,"version":"1.0","message":null,
		"permissions":permissions,"registry":"local"})
}

fn no_permissions() -> Value {
	json!({"read":[],"network":[],"secrets":[],"tools":[]})
}

#[tokio::test]
async fn lock_prints_or_writes_the_lockfile() {
	let lock = json!({"lockfile":"{\"lockfile_version\": 1, \"adapters\": {}}","adapters":0});
	let (result, requests) = run(
		&["wing", "adapters", "lock"],
		OutputFormat::Human,
		vec![
			listing(),
			success("query:adapters.store.lock", None, lock.clone()),
		],
	)
	.await;
	result.unwrap();
	assert_eq!(requests[1], json!({}));
	let dir = tempfile::tempdir().unwrap();
	let path = dir.path().join("adapters.lock.json");
	let (result, _) = run(
		&["wing", "adapters", "lock", "-o", path.to_str().unwrap()],
		OutputFormat::Human,
		vec![listing(), success("query:adapters.store.lock", None, lock)],
	)
	.await;
	result.unwrap();
	assert!(std::fs::read_to_string(&path)
		.unwrap()
		.contains("lockfile_version"));
}

#[tokio::test]
async fn restore_plans_first_and_sends_consent_only_when_needed() {
	let dir = tempfile::tempdir().unwrap();
	let path = dir.path().join("adapters.lock.json");
	std::fs::write(&path, "{\"lockfile_version\":1,\"adapters\":{}}").unwrap();
	let file = path.to_str().unwrap();

	// One adapter asks for permissions: the second call accepts them.
	let plan = json!({"results":[
		restore_result("notes", "would_install", json!({"read":["~/Notes"],"network":[],"secrets":[],"tools":[]})),
		restore_result("done", "already_installed", no_permissions()),
	]});
	let done = json!({"results":[
		restore_result("notes", "installed", no_permissions()),
		restore_result("done", "already_installed", no_permissions()),
	]});
	let (result, requests) = run(
		&[
			"wing",
			"adapters",
			"restore",
			file,
			"--yes",
			"--allow-newer",
		],
		OutputFormat::Human,
		vec![
			listing(),
			success("action:adapters.store.restore.input", None, plan),
			success("action:adapters.store.restore.input", None, done),
		],
	)
	.await;
	result.unwrap();
	assert_eq!(requests[1]["dry_run"], true);
	assert_eq!(requests[1]["accept_permissions"], false);
	assert_eq!(requests[1]["allow_newer"], true);
	assert_eq!(requests[2]["dry_run"], false);
	assert_eq!(requests[2]["accept_permissions"], true);

	// Nothing asks for permissions: no consent is sent. A failed install fails the command.
	let plan = json!({"results":[restore_result("plain", "would_install", no_permissions())]});
	let failed = json!({"results":[restore_result("plain", "failed", no_permissions())]});
	let (result, requests) = run(
		&["wing", "adapters", "restore", file],
		OutputFormat::Human,
		vec![
			listing(),
			success("action:adapters.store.restore.input", None, plan.clone()),
			success("action:adapters.store.restore.input", None, failed),
		],
	)
	.await;
	assert!(result
		.unwrap_err()
		.to_string()
		.contains("could not be installed"));
	assert_eq!(requests[2]["accept_permissions"], false);

	// A dry run stops after the plan.
	let (result, requests) = run(
		&["wing", "adapters", "restore", file, "--dry-run"],
		OutputFormat::Json,
		vec![
			listing(),
			success("action:adapters.store.restore.input", None, plan),
		],
	)
	.await;
	result.unwrap();
	assert_eq!(requests.len(), 2);

	let (result, _) = run(
		&[
			"wing",
			"adapters",
			"restore",
			"/nonexistent/adapters.lock.json",
		],
		OutputFormat::Human,
		vec![listing()],
	)
	.await;
	assert!(result.unwrap_err().to_string().contains("cannot read"));
}

#[tokio::test]
async fn registry_commands_send_expected_payloads() {
	let (result, requests) = run(
		&["wing", "adapters", "registry", "list"],
		OutputFormat::Human,
		vec![
			listing(),
			success(
				"query:adapters.store.registries.list",
				None,
				json!([{"name":"local","url":"https://r.test/index.json","public_key":"RWabc",
					"sequence":3,"adapters":2},
					{"name":"new","url":"https://n.test/index.json","public_key":"RWdef",
					"sequence":null,"adapters":0}]),
			),
		],
	)
	.await;
	result.unwrap();
	assert_eq!(requests[1], json!({}));
	let dir = tempfile::tempdir().unwrap();
	let key = dir.path().join("local.pub");
	std::fs::write(&key, "untrusted comment: k\nRWabc\n").unwrap();
	let key_arg = format!("@{}", key.display());
	let (result, requests) = run(
		&[
			"wing",
			"adapters",
			"registry",
			"add",
			"local",
			"https://r.test/index.json",
			"--key",
			&key_arg,
			"-y",
		],
		OutputFormat::Human,
		vec![
			listing(),
			success(
				"action:adapters.store.registries.add.input",
				None,
				json!({"name":"local"}),
			),
		],
	)
	.await;
	result.unwrap();
	assert_eq!(requests[1]["name"], "local");
	assert_eq!(requests[1]["url"], "https://r.test/index.json");
	assert!(requests[1]["public_key"]
		.as_str()
		.unwrap()
		.contains("RWabc"));
	let (result, requests) = run(
		&["wing", "adapters", "registry", "remove", "local", "-y"],
		OutputFormat::Json,
		vec![
			listing(),
			success(
				"action:adapters.store.registries.remove.input",
				None,
				json!({"name":"local"}),
			),
		],
	)
	.await;
	result.unwrap();
	assert_eq!(requests[1], json!({"name":"local"}));
}
