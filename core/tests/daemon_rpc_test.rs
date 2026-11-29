//! The daemon's JSON-over-TCP RPC server, driven through `DaemonClient` and raw sockets.
//!
//! Each test starts a Core and an `RpcServer` on a free loopback port, the way
//! `wing-daemon` runs them, and checks what a client sees: replies to one-shot
//! requests, errors for bad input, and the event and log streams.

use std::{sync::Arc, time::Duration};

use serde_json::json;
use tempfile::TempDir;
use tokio::{
	io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
	net::TcpStream,
	sync::mpsc,
	task::JoinHandle,
};
use uuid::Uuid;
use wing_core::{
	infra::{
		daemon::{
			client::DaemonClient,
			rpc::RpcServer,
			types::{DaemonError, DaemonRequest, DaemonResponse, EventFilter, LogFilter},
		},
		event::{log_emitter::LogMessage, Event},
	},
	Core,
};

type TestResult = Result<(), Box<dyn std::error::Error + Send + Sync>>;

struct Daemon {
	_temp: TempDir,
	core: Arc<Core>,
	addr: String,
	client: DaemonClient,
	server: JoinHandle<Result<(), String>>,
}

async fn start_daemon() -> Result<Daemon, Box<dyn std::error::Error + Send + Sync>> {
	let temp = TempDir::new()?;
	let data_dir = temp.path().join("core");
	tokio::fs::create_dir_all(&data_dir).await?;
	let core = Arc::new(Core::new(data_dir).await?);

	// Reserve a free port, then hand it to the server.
	let addr = {
		let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
		listener.local_addr()?.to_string()
	};
	let mut server = RpcServer::new(addr.clone(), core.clone());
	let server = tokio::spawn(async move { server.start().await.map_err(|e| e.to_string()) });

	let client = DaemonClient::new(addr.clone());
	let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
	loop {
		if let Ok(DaemonResponse::Pong) = client.send(&DaemonRequest::Ping).await {
			break;
		}
		if tokio::time::Instant::now() > deadline {
			return Err("RPC server did not answer a ping".into());
		}
		tokio::time::sleep(Duration::from_millis(20)).await;
	}

	Ok(Daemon {
		_temp: temp,
		core,
		addr,
		client,
		server,
	})
}

impl Daemon {
	async fn stop(self) -> TestResult {
		let response = self.client.send(&DaemonRequest::Shutdown).await?;
		assert!(matches!(response, DaemonResponse::Ok(ref bytes) if bytes.is_empty()));
		tokio::time::timeout(Duration::from_secs(30), self.server)
			.await
			.map_err(|_| "server did not stop after Shutdown")??
			.map_err(|e| format!("server failed: {e}"))?;
		Ok(())
	}

	/// Opens a raw connection and sends one line.
	async fn raw(
		&self,
		line: &str,
	) -> Result<RawConnection, Box<dyn std::error::Error + Send + Sync>> {
		let mut stream = TcpStream::connect(&self.addr).await?;
		stream.write_all(format!("{line}\n").as_bytes()).await?;
		let (reader, writer) = stream.into_split();
		Ok(RawConnection {
			reader: BufReader::new(reader),
			writer,
		})
	}
}

struct RawConnection {
	reader: BufReader<tokio::net::tcp::OwnedReadHalf>,
	writer: tokio::net::tcp::OwnedWriteHalf,
}

impl RawConnection {
	/// Reads the next response, or `None` once the server closed the connection.
	async fn next(&mut self) -> Option<DaemonResponse> {
		let mut line = String::new();
		let read = tokio::time::timeout(Duration::from_secs(10), self.reader.read_line(&mut line))
			.await
			.expect("server sent nothing for 10 s")
			.expect("read from server");
		(read > 0).then(|| serde_json::from_str(line.trim()).expect("response JSON"))
	}

	async fn send(&mut self, request: &DaemonRequest) {
		let line = serde_json::to_string(request).unwrap() + "\n";
		self.writer.write_all(line.as_bytes()).await.unwrap();
	}
}

fn operation_error(response: DaemonResponse) -> String {
	match response {
		DaemonResponse::Error(DaemonError::OperationFailed(message)) => message,
		other => panic!("expected an operation error, got {other:?}"),
	}
}

#[tokio::test]
async fn one_shot_requests_get_replies_and_errors() -> TestResult {
	let daemon = start_daemon().await?;

	let response = daemon
		.client
		.send(&DaemonRequest::Query {
			method: "query:no.such.query".into(),
			library_id: None,
			payload: json!({}),
		})
		.await?;
	assert!(operation_error(response).contains("Unknown method"));

	let response = daemon
		.client
		.send(&DaemonRequest::Query {
			method: "query:adapters.list".into(),
			library_id: None,
			payload: json!({}),
		})
		.await?;
	assert!(operation_error(response).contains("Library ID required"));

	let response = daemon
		.client
		.send(&DaemonRequest::Action {
			method: "action:tags.create.input".into(),
			library_id: None,
			payload: json!({}),
		})
		.await?;
	assert!(operation_error(response).contains("Library ID required"));

	let response = daemon
		.client
		.send(&DaemonRequest::Query {
			method: "query:config.app.get".into(),
			library_id: None,
			payload: json!(null),
		})
		.await?;
	assert!(
		matches!(response, DaemonResponse::JsonOk(_)),
		"config query answered {response:?}"
	);

	// A line that is not a request gets an error and the connection closes.
	let mut raw = daemon.raw("this is not json").await?;
	assert!(matches!(
		raw.next().await,
		Some(DaemonResponse::Error(DaemonError::SerializationError(_)))
	));
	assert!(raw.next().await.is_none());

	// Unsubscribing from logs ends the connection.
	let mut raw = daemon
		.raw(&serde_json::to_string(&DaemonRequest::UnsubscribeLogs)?)
		.await?;
	assert!(matches!(
		raw.next().await,
		Some(DaemonResponse::LogsUnsubscribed)
	));
	assert!(raw.next().await.is_none());

	daemon.stop().await
}

#[tokio::test]
async fn event_subscribers_get_matching_and_buffered_events() -> TestResult {
	let daemon = start_daemon().await?;
	let early_library = Uuid::new_v4();

	// Emitted before anyone subscribes: the buffer replays it to a new subscriber.
	daemon.core.events.emit(Event::LibraryClosed {
		id: early_library,
		name: "Early".into(),
	});

	let (event_tx, mut events) = mpsc::unbounded_channel();
	let client = daemon.client.clone();
	let stream = tokio::spawn(async move {
		client
			.stream(
				&DaemonRequest::Subscribe {
					event_types: vec!["LibraryClosed".into(), "LibraryCreated".into()],
					filter: None,
				},
				event_tx,
			)
			.await
			.map_err(|e| e.to_string())
	});

	let replayed = tokio::time::timeout(Duration::from_secs(10), events.recv())
		.await?
		.expect("stream open");
	assert!(matches!(replayed, Event::LibraryClosed { id, .. } if id == early_library));

	// A live event of a subscribed type arrives; other types do not.
	daemon.core.events.emit(Event::CoreStarted);
	let library = daemon
		.core
		.libraries
		.create_library("Streamed", None, daemon.core.context.clone())
		.await?;
	let created = tokio::time::timeout(Duration::from_secs(10), async {
		loop {
			match events.recv().await {
				Some(Event::LibraryCreated { id, .. }) if id == library.id() => return id,
				Some(Event::CoreStarted) => panic!("an unsubscribed event type was forwarded"),
				Some(_) => continue,
				None => panic!("stream ended"),
			}
		}
	})
	.await?;
	assert_eq!(created, library.id());

	stream.abort();
	daemon.stop().await
}

#[tokio::test]
async fn event_filters_select_the_library_and_resource() -> TestResult {
	let daemon = start_daemon().await?;
	let wanted = Uuid::new_v4();

	let mut raw = daemon
		.raw(&serde_json::to_string(&DaemonRequest::Subscribe {
			event_types: vec![],
			filter: Some(EventFilter {
				library_id: Some(wanted),
				job_id: None,
				device_id: None,
				resource_type: None,
				path_scope: None,
				include_descendants: None,
			}),
		})?)
		.await?;
	assert!(matches!(raw.next().await, Some(DaemonResponse::Subscribed)));

	daemon.core.events.emit(Event::LibraryOpened {
		id: Uuid::new_v4(),
		name: "Other".into(),
		path: "/other".into(),
	});
	daemon.core.events.emit(Event::LibraryOpened {
		id: wanted,
		name: "Wanted".into(),
		path: "/wanted".into(),
	});
	// The library filter only narrows library events, so other core events may come first.
	loop {
		match raw.next().await {
			Some(DaemonResponse::Event(Event::LibraryOpened { id, .. })) => {
				assert_eq!(id, wanted, "an event for another library was forwarded");
				break;
			}
			Some(DaemonResponse::Event(_)) => continue,
			other => panic!("expected the wanted library, got {other:?}"),
		}
	}

	raw.send(&DaemonRequest::Unsubscribe).await;
	loop {
		match raw.next().await {
			Some(DaemonResponse::Unsubscribed) => break,
			Some(DaemonResponse::Event(_)) => continue,
			other => panic!("expected Unsubscribed, got {other:?}"),
		}
	}
	assert!(raw.next().await.is_none());

	// A resource filter drops events of other resource types and non-resource events.
	let mut raw = daemon
		.raw(&serde_json::to_string(&DaemonRequest::Subscribe {
			event_types: vec![],
			filter: Some(EventFilter {
				library_id: None,
				job_id: Some("job-1".into()),
				device_id: None,
				resource_type: Some("tag".into()),
				path_scope: None,
				include_descendants: Some(true),
			}),
		})?)
		.await?;
	assert!(matches!(raw.next().await, Some(DaemonResponse::Subscribed)));
	daemon.core.events.emit(Event::CoreStarted);
	daemon.core.events.emit(Event::ResourceDeleted {
		resource_type: "file".into(),
		resource_id: Uuid::new_v4(),
	});
	let tag = Uuid::new_v4();
	daemon.core.events.emit(Event::ResourceDeleted {
		resource_type: "tag".into(),
		resource_id: tag,
	});
	match raw.next().await {
		Some(DaemonResponse::Event(Event::ResourceDeleted {
			resource_type,
			resource_id,
		})) => {
			assert_eq!(resource_type, "tag");
			assert_eq!(resource_id, tag);
		}
		other => panic!("expected the tag deletion, got {other:?}"),
	}

	daemon.stop().await
}

#[tokio::test]
async fn log_subscribers_get_only_matching_lines() -> TestResult {
	let daemon = start_daemon().await?;
	let library_id = Uuid::new_v4();

	let mut raw = daemon
		.raw(&serde_json::to_string(&DaemonRequest::SubscribeLogs {
			filter: Some(LogFilter {
				library_id: Some(library_id),
				job_id: Some("job-7".into()),
				level: Some("warn".into()),
				target: Some("wing_core::ops".into()),
			}),
		})?)
		.await?;
	assert!(matches!(
		raw.next().await,
		Some(DaemonResponse::LogsSubscribed)
	));

	let line =
		|level: &str, target: &str, job: Option<&str>, library: Option<Uuid>, message: &str| {
			LogMessage {
				timestamp: chrono::Utc::now(),
				level: level.into(),
				target: target.into(),
				message: message.into(),
				job_id: job.map(str::to_string),
				library_id: library,
			}
		};
	// Each of these misses one filter.
	daemon.core.logs.emit(line(
		"WARN",
		"wing_core::ops::files",
		Some("job-8"),
		Some(library_id),
		"other job",
	));
	daemon.core.logs.emit(line(
		"WARN",
		"wing_core::ops::files",
		Some("job-7"),
		Some(Uuid::new_v4()),
		"other library",
	));
	daemon.core.logs.emit(line(
		"INFO",
		"wing_core::ops::files",
		Some("job-7"),
		Some(library_id),
		"other level",
	));
	daemon.core.logs.emit(line(
		"WARN",
		"wing_core::service",
		Some("job-7"),
		Some(library_id),
		"other target",
	));
	daemon.core.logs.emit(line(
		"WARN",
		"wing_core::ops::files",
		Some("job-7"),
		Some(library_id),
		"match",
	));

	match raw.next().await {
		Some(DaemonResponse::LogMessage(log)) => assert_eq!(log.message, "match"),
		other => panic!("expected the matching log line, got {other:?}"),
	}

	// The client helper streams log lines too.
	let (log_tx, mut logs) = mpsc::unbounded_channel();
	let client = daemon.client.clone();
	let stream = tokio::spawn(async move {
		client
			.stream_logs(&DaemonRequest::SubscribeLogs { filter: None }, log_tx)
			.await
			.map_err(|e| e.to_string())
	});
	let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
	let received = loop {
		daemon
			.core
			.logs
			.emit(line("INFO", "wing_core", None, None, "unfiltered"));
		if let Ok(Some(log)) = tokio::time::timeout(Duration::from_millis(100), logs.recv()).await {
			break log;
		}
		assert!(
			tokio::time::Instant::now() < deadline,
			"no log line streamed"
		);
	};
	assert_eq!(received.message, "unfiltered");

	stream.abort();
	daemon.stop().await
}
