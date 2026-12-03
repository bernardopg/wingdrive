//! `WingDriveClient` against a mock daemon on a loopback socket.

use serde_json::{json, Value};
use tokio::{
	io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
	net::TcpListener,
	sync::oneshot,
};
use wing_client::{Sidecar, WingDriveClient, WingPath};

/// A daemon that accepts one connection, hands over the request it reads and
/// answers with `reply` (nothing at all when `reply` is `None`).
async fn mock_daemon(reply: Option<&'static [u8]>) -> (String, oneshot::Receiver<Value>) {
	let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
	let addr = listener.local_addr().unwrap().to_string();
	let (tx, rx) = oneshot::channel();
	tokio::spawn(async move {
		let (stream, _) = listener.accept().await.unwrap();
		let (reader, mut writer) = stream.into_split();
		let mut line = String::new();
		BufReader::new(reader).read_line(&mut line).await.unwrap();
		let _ = tx.send(serde_json::from_str(line.trim()).unwrap());
		if let Some(reply) = reply {
			writer.write_all(reply).await.unwrap();
		}
	});
	(addr, rx)
}

fn client(addr: String) -> WingDriveClient {
	WingDriveClient::new(addr, "http://localhost:8080".into())
}

#[tokio::test]
async fn queries_send_the_library_and_read_json_ok() {
	let (addr, request) = mock_daemon(Some(b"{\"JsonOk\":{\"count\":3}}\n")).await;
	let mut client = client(addr);
	assert_eq!(client.get_library_id(), None);
	client.set_library("lib-1".into());
	assert_eq!(client.get_library_id(), Some("lib-1"));

	let output: Value = client
		.execute("query:files.count", json!({ "path": "/" }))
		.await
		.unwrap();
	assert_eq!(output, json!({ "count": 3 }));
	assert_eq!(
		request.await.unwrap(),
		json!({ "Query": {
			"method": "query:files.count",
			"library_id": "lib-1",
			"payload": { "path": "/" },
		}})
	);
}

#[tokio::test]
async fn actions_are_sent_as_actions_and_read_json() {
	let (addr, request) = mock_daemon(Some(b"{\"json\":5}\n")).await;
	let output: u32 = client(addr)
		.execute("action:files.copy.input", json!(null))
		.await
		.unwrap();
	assert_eq!(output, 5);
	let request = request.await.unwrap();
	assert_eq!(request["Action"]["method"], "action:files.copy.input");
	assert_eq!(request["Action"]["library_id"], Value::Null);
}

#[tokio::test]
async fn a_bare_reply_is_read_as_the_output() {
	let (addr, _) = mock_daemon(Some(b"\"Pong\"\n")).await;
	let output: String = client(addr).execute("query:ping", ()).await.unwrap();
	assert_eq!(output, "Pong");
}

async fn execute_error(reply: &'static [u8]) -> String {
	let (addr, _) = mock_daemon(Some(reply)).await;
	client(addr)
		.execute::<_, u32>("query:x", ())
		.await
		.unwrap_err()
		.to_string()
}

#[tokio::test]
async fn daemon_errors_keep_their_message() {
	assert_eq!(
		execute_error(b"{\"Error\":\"boom\"}\n").await,
		"Daemon error: boom"
	);
	assert_eq!(
		execute_error(b"{\"error\":\"lower case\"}\n").await,
		"Daemon error: lower case"
	);
}

#[tokio::test]
async fn structured_daemon_errors_keep_their_message() {
	let message = execute_error(b"{\"Error\":{\"OperationFailed\":\"disk full\"}}\n").await;
	assert!(message.contains("disk full"), "{message}");

	let message = execute_error(b"{\"Error\":{\"code\":7}}\n").await;
	assert!(message.contains("\"code\":7"), "{message}");
}

#[tokio::test]
async fn malformed_replies_are_errors() {
	let message = execute_error(b"{\"JsonOk\":\"text\"}\n").await;
	assert!(
		message.contains("Failed to deserialize 'JsonOk' field"),
		"{message}"
	);

	let message = execute_error(b"{\"json\":[1]}\n").await;
	assert!(
		message.contains("Failed to deserialize 'json' field"),
		"{message}"
	);

	let message = execute_error(b"{\"Other\":1}\n").await;
	assert!(message.contains("Failed to parse response"), "{message}");

	let message = execute_error(b"not json\n").await;
	assert!(message.contains("expected"), "{message}");

	let (addr, _) = mock_daemon(None).await;
	let err = client(addr)
		.execute::<_, u32>("query:x", ())
		.await
		.unwrap_err();
	assert_eq!(err.to_string(), "Empty response from daemon");
}

#[tokio::test]
async fn an_unreachable_daemon_is_an_error() {
	let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
	let addr = listener.local_addr().unwrap().to_string();
	drop(listener);
	assert!(client(addr)
		.execute::<_, Value>("query:x", ())
		.await
		.is_err());
}

#[tokio::test]
async fn media_listing_asks_for_media_below_a_path() {
	let (addr, request) = mock_daemon(Some(
		b"{\"JsonOk\":{\"files\":[],\"has_more\":false,\"total_count\":0}}\n",
	))
	.await;
	let files = client(addr)
		.media_listing(WingPath::local("/photos"), Some(10))
		.await
		.unwrap();
	assert!(files.is_empty());

	let request = request.await.unwrap();
	let query = &request["Query"];
	assert_eq!(query["method"], "query:files.media_listing");
	assert_eq!(query["payload"]["include_descendants"], true);
	assert_eq!(query["payload"]["limit"], 10);
	assert_eq!(query["payload"]["sort_by"], "datetaken");

	let (addr, _) = mock_daemon(Some(b"{\"JsonOk\":{\"files\":1}}\n")).await;
	assert!(client(addr)
		.media_listing(WingPath::local("/photos"), None)
		.await
		.is_err());
}

#[tokio::test]
async fn the_http_url_is_not_available_yet() {
	assert!(client("127.0.0.1:1".into()).get_http_url().await.is_err());
}

#[test]
fn thumbnail_urls_name_the_library() {
	let mut client = client("127.0.0.1:1".into());
	client.set_library("lib-1".into());
	assert_eq!(
		client.thumbnail_url("uuid-1", "grid@2x", "webp"),
		"http://localhost:8080/sidecar/lib-1/uuid-1/thumb/grid@2x.webp"
	);
}

fn sidecar(id: i32, kind: &str, variant: &str, status: &str) -> Sidecar {
	serde_json::from_value(json!({
		"id": id,
		"content_uuid": "00000000-0000-0000-0000-000000000001",
		"kind": kind,
		"variant": variant,
		"format": "webp",
		"status": status,
		"size": 1,
		"created_at": "2024-01-01T00:00:00Z",
		"updated_at": "2024-01-01T00:00:00Z",
	}))
	.expect("sidecar json")
}

#[test]
fn the_best_thumbnail_is_ready_close_to_the_size_and_at_1x() {
	let client = client("127.0.0.1:1".into());
	let sidecars = [
		sidecar(1, "thumb", "icon@1x", "ready"),
		sidecar(2, "thumb", "grid@1x", "ready"),
		sidecar(3, "thumb", "grid@2x", "ready"),
		sidecar(4, "thumb", "detail@1x", "ready"),
		sidecar(5, "thumb", "detail@2x", "pending"),
		sidecar(6, "proxy", "detail@1x", "ready"),
		sidecar(7, "thumb", "custom", "ready"),
	];

	// Small targets prefer about 60% of the size: 180px is closest to icon (128).
	let best = client.select_best_thumbnail(&sidecars, 300.0).unwrap();
	assert_eq!(best.id, 1);
	// 400px wants 240px: grid (256) at 1x.
	let best = client.select_best_thumbnail(&sidecars, 400.0).unwrap();
	assert_eq!(best.id, 2);
	// Large targets use the full size: detail (1024) at 1x.
	let best = client.select_best_thumbnail(&sidecars, 1000.0).unwrap();
	assert_eq!(best.id, 4);
	// An unknown variant counts as size 0.
	let best = client.select_best_thumbnail(&sidecars, 10.0).unwrap();
	assert_eq!(best.id, 7);

	assert!(client
		.select_best_thumbnail(&sidecars[4..6], 300.0)
		.is_none());
	assert!(client.select_best_thumbnail(&[], 300.0).is_none());
}
