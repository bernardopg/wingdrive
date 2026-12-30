use std::time::Duration;

use serde_json::{json, Value};

use wing_core::config::AppConfig;

use super::{
	convert_daemon_response_to_jsonrpc, convert_jsonrpc_to_daemon_request, handle_json_rpc_request,
	Arc, Core, DaemonError, DaemonRequest, DaemonResponse, JsonRpcRequest, Uuid,
};

fn request(method: &str, params: Value) -> JsonRpcRequest {
	serde_json::from_value(json!({
		"jsonrpc": "2.0",
		"method": method,
		"params": params,
		"id": "mobile-42"
	}))
	.expect("valid request envelope")
}

#[test]
fn core_query_preserves_the_empty_object_without_a_library() {
	let (request, id) =
		convert_jsonrpc_to_daemon_request(&request("query:core.status", json!({ "input": {} })))
			.expect("valid query");
	let DaemonRequest::Query {
		method,
		library_id,
		payload,
	} = request
	else {
		panic!("expected a query");
	};
	assert_eq!(id, "mobile-42");
	assert_eq!(method, "query:core.status");
	assert_eq!(library_id, None);
	assert_eq!(payload, json!({}));
}

/// The shared client sends `{}` for every query without a value, on the phone as on the computer.
#[tokio::test(flavor = "multi_thread")]
async fn an_empty_object_reaches_every_kind_of_query_without_required_fields() {
	let queries = [
		// No input: `()` and a unit struct, which serde reads only from null.
		("query:core.status", json!({})),
		("query:config.app.get", json!({})),
		("query:config.app.get", Value::Null),
		// A struct without fields, and structs whose fields are all optional.
		("query:core.events.list", json!({})),
		("query:core.ephemeral_status", json!({})),
		("query:libraries.protection", json!({})),
		("query:access.devices", json!({})),
	];
	let batch: Vec<_> = (queries.iter().enumerate())
		.map(|(id, (method, input))| {
			json!({
				"jsonrpc": "2.0", "id": id.to_string(), "method": method,
				"params": { "input": input }
			})
		})
		.collect();

	let folder = std::env::temp_dir().join(format!("wing-mobile-core-{}", Uuid::new_v4()));
	let answered = tokio::time::timeout(Duration::from_secs(120), async {
		let mut config = AppConfig::default_with_dir(folder.clone());
		config.services.networking_enabled = false;
		let core = Core::new_with_config(folder.clone(), Some(config), None).await;
		let core = Arc::new(core.expect("core starts"));
		let responses = handle_json_rpc_request(Value::from(batch).to_string(), &core).await;
		core.shutdown().await.expect("core stops");
		responses
	})
	.await;
	let _ = std::fs::remove_dir_all(&folder);
	let responses = answered.expect("the core answers in time");
	let responses = responses.as_array().expect("one response for each query");
	assert_eq!(responses.len(), queries.len());
	for ((method, input), response) in queries.iter().zip(responses) {
		// This core has no networking, and says so after it read the input.
		let read = match *method {
			"query:access.devices" => response["error"]["message"]
				.as_str()
				.is_some_and(|error| error.contains("Networking not initialized")),
			_ => !response["result"].is_null(),
		};
		assert!(read, "{method} {input}: {response}");
	}
}

#[test]
fn library_query_preserves_wire_path_and_scope() {
	let library = "de305d54-75b4-431b-adb2-eb6b9e546014";
	let input = json!({ "path": { "Physical": { "device_slug": "test-phone", "path": "/DCIM/Photo album" } } });
	let (request, id) = convert_jsonrpc_to_daemon_request(&request(
		"query:files.directory_listing",
		json!({ "input": input, "library_id": library }),
	))
	.expect("valid library query");
	let DaemonRequest::Query {
		method,
		library_id,
		payload,
	} = request
	else {
		panic!("expected a query");
	};
	assert_eq!(id, "mobile-42");
	assert_eq!(method, "query:files.directory_listing");
	assert_eq!(
		library_id.map(|id| id.to_string()).as_deref(),
		Some(library)
	);
	assert_eq!(payload, input);
}

#[test]
fn action_preserves_the_empty_object_input() {
	let (request, _) = convert_jsonrpc_to_daemon_request(&request(
		"action:network.pair.generate.input",
		json!({ "input": {}, "library_id": null }),
	))
	.expect("valid action");
	let DaemonRequest::Action {
		method,
		library_id,
		payload,
	} = request
	else {
		panic!("expected an action");
	};
	assert_eq!(method, "action:network.pair.generate.input");
	assert_eq!(library_id, None);
	assert_eq!(payload, json!({}));
}

#[test]
fn rejects_unregistered_prefix_and_malformed_library_scope() {
	let unsupported = request("event:subscribe", json!({ "input": null }));
	assert_eq!(
		convert_jsonrpc_to_daemon_request(&unsupported).unwrap_err(),
		"Invalid method prefix: event:subscribe"
	);
	let malformed_scope = request(
		"query:files.directory_listing",
		json!({ "input": null, "library_id": "missing-uuid" }),
	);
	assert!(convert_jsonrpc_to_daemon_request(&malformed_scope)
		.unwrap_err()
		.starts_with("Invalid library ID:"));
}

#[test]
fn successful_response_preserves_id_and_explicit_null_result() {
	let response =
		convert_daemon_response_to_jsonrpc(DaemonResponse::JsonOk(Value::Null), "42".into());
	assert_eq!(
		serde_json::to_value(response).unwrap(),
		json!({ "jsonrpc": "2.0", "id": "42", "result": null })
	);
}

#[test]
fn daemon_errors_and_unsupported_responses_omit_result() {
	for (response, message) in [
		(
			DaemonResponse::Error(DaemonError::OperationFailed("volume missing".into())),
			"Operation failed: volume missing",
		),
		(DaemonResponse::Pong, "Unsupported response type"),
	] {
		let response = convert_daemon_response_to_jsonrpc(response, "42".into());
		assert_eq!(
			serde_json::to_value(response).unwrap(),
			json!({
				"jsonrpc": "2.0", "id": "42",
				"error": { "code": -32603, "message": message }
			})
		);
	}
}

#[test]
fn batched_queries_keep_their_individual_payloads_and_ids() {
	let batch: Vec<JsonRpcRequest> = serde_json::from_value(json!([
		{
			"jsonrpc": "2.0", "id": "status", "method": "query:core.status",
			"params": { "input": null }
		},
		{
			"jsonrpc": "2.0", "id": "volumes", "method": "query:volumes.list",
			"params": { "input": { "filter": "All" }, "library_id": null }
		}
	]))
	.expect("valid mobile batch");

	let mut requests = batch.iter().map(|request| {
		let (request, id) = convert_jsonrpc_to_daemon_request(request).expect("valid query");
		match request {
			DaemonRequest::Query {
				method,
				library_id: None,
				payload,
			} => (id, method, payload),
			request => panic!("expected an unscoped query, got {request:?}"),
		}
	});

	assert_eq!(
		requests.next(),
		Some(("status".into(), "query:core.status".into(), Value::Null))
	);
	assert_eq!(
		requests.next(),
		Some((
			"volumes".into(),
			"query:volumes.list".into(),
			json!({ "filter": "All" })
		))
	);
	assert_eq!(requests.next(), None);
}

#[test]
fn library_action_preserves_nested_paths_and_unicode_names() {
	let library = "de305d54-75b4-431b-adb2-eb6b9e546014";
	let input = json!({
		"target": { "Physical": { "device_slug": "phone", "path": "/DCIM/ação.jpg" } },
		"new_name": "記録.jpg",
	});

	let (request, _) = convert_jsonrpc_to_daemon_request(&request(
		"action:files.rename.input",
		json!({ "input": input, "library_id": library }),
	))
	.expect("valid rename");
	let DaemonRequest::Action {
		method,
		library_id,
		payload,
	} = request
	else {
		panic!("expected an action");
	};
	assert_eq!(method, "action:files.rename.input");
	assert_eq!(
		library_id.map(|id| id.to_string()).as_deref(),
		Some(library)
	);
	assert_eq!(payload, input);
}

#[test]
fn mobile_model_only_seeds_the_first_launch() {
	let dir = std::env::temp_dir().join(format!("wing-mobile-{}", uuid::Uuid::new_v4()));
	std::fs::create_dir(&dir).unwrap();
	let model = Some("Android phone".to_owned());
	assert_eq!(super::initial_device_name(&dir, model.clone()), model);
	assert_eq!(super::initial_device_name(&dir, None), None);
	std::fs::write(dir.join("device.json"), r#"{"name":"My phone"}"#).unwrap();
	assert_eq!(super::initial_device_name(&dir, model), None);
	std::fs::remove_dir_all(dir).unwrap();
}
