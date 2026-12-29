//! The daemon's JSON-over-TCP RPC server, driven through `DaemonClient` and raw sockets.
//!
//! Each test starts a Core and an `RpcServer` on a free loopback port, the way
//! `wing-daemon` runs them, and checks what a client sees: replies to one-shot
//! requests, errors for bad input, and the event and log streams.

use std::{
	sync::{
		atomic::{AtomicBool, Ordering},
		Arc,
	},
	time::{Duration, Instant},
};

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
			bootstrap::start_server_until,
			client::DaemonClient,
			rpc::RpcServer,
			types::{
				DaemonError, DaemonRequest, DaemonResponse, EventFilter, EventSubscription,
				LogFilter,
			},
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
	/// Reads the next response line as sent, or `None` once the server closed the connection.
	async fn next_line(&mut self) -> Option<String> {
		let mut line = String::new();
		let read = tokio::time::timeout(Duration::from_secs(10), self.reader.read_line(&mut line))
			.await
			.expect("server sent nothing for 10 s")
			.expect("read from server");
		(read > 0).then(|| line.trim().to_string())
	}

	/// Reads the next response, or `None` once the server closed the connection.
	async fn next(&mut self) -> Option<DaemonResponse> {
		self.next_line()
			.await
			.map(|line| serde_json::from_str(&line).expect("response JSON"))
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

/// The error replies clients rely on, shared with the TypeScript client's tests.
const ERROR_FIXTURE: &str = concat!(
	env!("CARGO_MANIFEST_DIR"),
	"/../packages/ts-client/src/__fixtures__/daemon-errors.json"
);

/// `wing-server`, the desktop app and the CLI tests wait for the daemon by connecting until
/// it works once, so its address must refuse everyone until a core can answer. The check for
/// a free address used to listen for an instant, and a client let in then found no daemon.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_daemon_that_has_no_core_yet_accepts_no_connection() -> TestResult {
	const STARTS: usize = 200;
	let temp = TempDir::new()?;
	// Damaged settings end each start right after it took its address.
	let data_dir = temp.path().join("core");
	tokio::fs::create_dir(&data_dir).await?;
	tokio::fs::write(data_dir.join("wingdrive.json"), "{").await?;
	let address = {
		let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
		listener.local_addr()?
	};

	let stop = Arc::new(AtomicBool::new(false));
	let client = tokio::task::spawn_blocking({
		let stop = stop.clone();
		// The deadline ends the client when a start below panics.
		let deadline = Instant::now() + Duration::from_secs(30);
		move || {
			let (mut accepted, mut refused) = (0, 0);
			while !stop.load(Ordering::Relaxed) && Instant::now() < deadline {
				match std::net::TcpStream::connect(address) {
					Ok(_) => accepted += 1,
					Err(_) => refused += 1,
				}
			}
			(accepted, refused)
		}
	});
	let (mut without_core, mut others) = (0, Vec::new());
	for _ in 0..STARTS {
		let start = start_server_until(
			address.to_string(),
			data_dir.clone(),
			false,
			std::future::pending(),
		);
		let error = start.await.unwrap_err().to_string();
		if error.contains("Failed to create core") {
			without_core += 1;
		} else {
			others.push(error);
		}
	}
	stop.store(true, Ordering::Relaxed);
	let (accepted, refused) = client.await?;

	// The first start in a process also sets up the log files, and stops there.
	assert!(without_core >= STARTS - 1, "{others:?}");
	assert!(refused > 0);
	assert_eq!(accepted, 0, "connections accepted with no daemon behind");
	Ok(())
}

/// Each bad request in the shared fixture gets exactly the recorded reply.
///
/// The TypeScript client turns these replies into the text a person reads
/// (`describeDaemonError`), and the CLI and the apps match on their prefixes, so a
/// changed variant, field or message breaks clients even when the Rust side still
/// compiles. Run with `WING_UPDATE_ERROR_FIXTURE=1` to rewrite the fixture after an
/// intended change.
#[tokio::test]
async fn error_replies_match_the_client_fixture() -> TestResult {
	let daemon = start_daemon().await?;
	let library = daemon
		.core
		.libraries
		.create_library("Errors", None, daemon.core.context.clone())
		.await?;
	let fill = |text: String| {
		text.replace("{library}", &library.id().to_string())
			.replace("{missing}", &Uuid::nil().to_string())
	};

	let mut fixture: serde_json::Value =
		serde_json::from_str(&std::fs::read_to_string(ERROR_FIXTURE)?)?;
	let mut mismatches = Vec::new();
	for case in fixture["cases"].as_array_mut().expect("cases") {
		let line = match case.get("line") {
			Some(line) => line.as_str().expect("line").to_string(),
			None => fill(serde_json::to_string(&case["request"])?),
		};
		let mut raw = daemon.raw(&line).await?;
		let sent = raw.next_line().await.expect("a reply");
		let reply: serde_json::Value =
			serde_json::from_str(&fill_back(&sent, &library.id().to_string()))?;
		if reply != case["response"] {
			mismatches.push(format!("{}: got {reply}", case["name"]));
			case["response"] = reply;
		}
	}

	if std::env::var_os("WING_UPDATE_ERROR_FIXTURE").is_some() {
		std::fs::write(
			ERROR_FIXTURE,
			serde_json::to_string_pretty(&fixture)? + "\n",
		)?;
	}
	assert!(
		mismatches.is_empty(),
		"error replies changed; update the fixture and the clients:\n{}",
		mismatches.join("\n")
	);
	daemon.stop().await
}

/// Put the placeholders back where a reply names the test's library or the missing one.
fn fill_back(text: &str, library: &str) -> String {
	text.replace(library, "{library}")
		.replace(&Uuid::nil().to_string(), "{missing}")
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

/// Subscribers that join while events stream get each event exactly once, in order.
///
/// A new subscriber gets the buffered events, then live ones. The broadcaster used to
/// buffer an event before it looked up the subscribers, and a subscriber read the
/// buffer before it registered: an event in that window was sent twice (live and
/// replayed) or not at all, and replayed events could follow newer live ones.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn subscribers_joining_mid_stream_get_each_event_once_in_order() -> TestResult {
	const EVENTS: u128 = 1_500;
	const SUBSCRIBERS: u128 = 24;
	let daemon = start_daemon().await?;
	let last = Uuid::from_u128(u128::MAX);
	let subscribe = serde_json::to_string(&DaemonRequest::Subscribe {
		event_types: vec!["LibraryClosed".into(), "Refresh".into()],
		filter: None,
	})?;

	let emitted = Arc::new(std::sync::atomic::AtomicU64::new(0));
	let core = daemon.core.clone();
	let counter = emitted.clone();
	let emitter = tokio::spawn(async move {
		for i in 0..EVENTS {
			core.events.emit(Event::LibraryClosed {
				id: Uuid::from_u128(i),
				name: String::new(),
			});
			counter.store(i as u64 + 1, std::sync::atomic::Ordering::SeqCst);
			if i % 20 == 0 {
				tokio::time::sleep(Duration::from_millis(1)).await;
			} else {
				tokio::task::yield_now().await;
			}
		}
	});

	let mut readers = Vec::new();
	for n in 0..SUBSCRIBERS {
		// Join at evenly spread points of the stream.
		let at = (EVENTS * n / SUBSCRIBERS) as u64;
		while emitted.load(std::sync::atomic::Ordering::SeqCst) < at {
			tokio::task::yield_now().await;
		}
		let mut raw = daemon.raw(&subscribe).await?;
		readers.push(tokio::spawn(async move {
			let mut seen = Vec::new();
			let mut lagged = false;
			while let Some(response) = raw.next().await {
				match response {
					DaemonResponse::Event(Event::LibraryClosed { id, .. }) if id == last => break,
					DaemonResponse::Event(Event::LibraryClosed { id, .. }) => {
						seen.push(id.as_u128())
					}
					DaemonResponse::Event(Event::Refresh) => lagged = true,
					_ => {}
				}
			}
			(n, seen, lagged)
		}));
	}
	emitter.await?;
	daemon.core.events.emit(Event::LibraryClosed {
		id: last,
		name: String::new(),
	});

	for reader in readers {
		let (n, seen, lagged) = tokio::time::timeout(Duration::from_secs(30), reader).await??;
		let mut unique = seen.clone();
		unique.sort_unstable();
		unique.dedup();
		assert_eq!(
			unique.len(),
			seen.len(),
			"subscriber {n} got an event twice"
		);
		assert!(
			seen.windows(2).all(|pair| pair[0] < pair[1]),
			"subscriber {n} got events out of order"
		);
		if !lagged {
			assert!(
				seen.windows(2).all(|pair| pair[1] == pair[0] + 1),
				"subscriber {n} missed events between {:?} and {:?}",
				seen.first(),
				seen.last()
			);
			assert_eq!(
				seen.last(),
				Some(&(EVENTS - 1)),
				"subscriber {n} missed the end"
			);
		}
	}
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

/// A refresh stands for lost events, and a listing with a filter can have lost some of them.
#[tokio::test]
async fn a_refresh_reaches_a_subscription_with_a_resource_filter() -> TestResult {
	let daemon = start_daemon().await?;
	let mut connection = daemon
		.raw(&serde_json::to_string(&DaemonRequest::Subscribe {
			event_types: vec!["ResourceDeleted".into(), "Refresh".into()],
			filter: Some(EventFilter {
				library_id: None,
				job_id: None,
				device_id: None,
				resource_type: Some("file".into()),
				path_scope: Some(wing_core::domain::WingPath::local("/photos")),
				include_descendants: None,
			}),
		})?)
		.await?;
	assert!(matches!(
		connection.next().await,
		Some(DaemonResponse::Subscribed)
	));
	daemon.core.events.emit(Event::Refresh);
	// Without the refresh this event would be the next one.
	daemon.core.events.emit(Event::ResourceDeleted {
		resource_type: "file".into(),
		resource_id: Uuid::new_v4(),
	});
	assert!(matches!(
		connection.next().await,
		Some(DaemonResponse::Event(Event::Refresh))
	));
	daemon.stop().await
}

/// The next tagged event, as the ids it was sent for and the library it is about.
async fn next_tagged(connection: &mut RawConnection) -> (Vec<u64>, Event) {
	loop {
		match connection.next().await {
			Some(DaemonResponse::SubscriptionEvent {
				subscriptions,
				event,
			}) => return (subscriptions, event),
			Some(DaemonResponse::Subscribed) => continue,
			other => panic!("expected a tagged event, got {other:?}"),
		}
	}
}

#[tokio::test]
async fn one_connection_follows_several_filters_and_changes_them() -> TestResult {
	let daemon = start_daemon().await?;
	let tags = |id| EventSubscription {
		id,
		event_types: vec!["ResourceDeleted".into(), "Refresh".into()],
		filter: Some(EventFilter {
			library_id: None,
			job_id: None,
			device_id: None,
			resource_type: Some("tag".into()),
			path_scope: None,
			include_descendants: None,
		}),
	};
	let deletions = |id| EventSubscription {
		id,
		event_types: vec!["ResourceDeleted".into()],
		filter: None,
	};
	let deleted = |resource_type: &str| Event::ResourceDeleted {
		resource_type: resource_type.into(),
		resource_id: Uuid::new_v4(),
	};
	let kind = |event: &Event| event.resource_type().map(str::to_string);

	let mut connection = daemon
		.raw(&serde_json::to_string(&DaemonRequest::SetSubscriptions {
			subscriptions: vec![tags(1), deletions(2)],
		})?)
		.await?;
	assert!(matches!(
		connection.next().await,
		Some(DaemonResponse::Subscribed)
	));

	// Each event comes once, with every subscription that wants it.
	daemon.core.events.emit(Event::CoreStarted);
	daemon.core.events.emit(deleted("file"));
	daemon.core.events.emit(deleted("tag"));
	let (ids, event) = next_tagged(&mut connection).await;
	assert_eq!((ids, kind(&event)), (vec![2], Some("file".into())));
	let (ids, event) = next_tagged(&mut connection).await;
	assert_eq!((ids, kind(&event)), (vec![1, 2], Some("tag".into())));

	// Lost events could have been about tags, so a resource filter lets the refresh through.
	daemon.core.events.emit(Event::Refresh);
	let (ids, event) = next_tagged(&mut connection).await;
	assert_eq!(ids, [1]);
	assert!(matches!(event, Event::Refresh));

	// A new list drops 1, keeps 2 and adds 3. Only 3 gets what the buffer still holds.
	connection
		.send(&DaemonRequest::SetSubscriptions {
			subscriptions: vec![deletions(2), tags(3)],
		})
		.await;
	let (ids, event) = next_tagged(&mut connection).await;
	assert_eq!((ids, kind(&event)), (vec![3], Some("tag".into())));
	let (ids, event) = next_tagged(&mut connection).await;
	assert_eq!(ids, [3]);
	assert!(matches!(event, Event::Refresh));
	daemon.core.events.emit(deleted("tag"));
	assert_eq!(next_tagged(&mut connection).await.0, [2, 3]);

	connection
		.send(&DaemonRequest::SetSubscriptions {
			subscriptions: vec![],
		})
		.await;
	assert!(matches!(
		connection.next().await,
		Some(DaemonResponse::Subscribed)
	));
	daemon.core.events.emit(deleted("tag"));
	connection.send(&DaemonRequest::Unsubscribe).await;
	assert!(matches!(
		connection.next().await,
		Some(DaemonResponse::Unsubscribed)
	));
	daemon.stop().await
}

/// A list of subscriptions is long enough to arrive in parts, and events go out meanwhile.
#[tokio::test]
async fn a_request_that_arrives_in_parts_between_events_stays_whole() -> TestResult {
	let daemon = start_daemon().await?;
	let everything = EventSubscription {
		id: 1,
		event_types: vec!["ResourceDeleted".into()],
		filter: None,
	};
	let mut connection = daemon
		.raw(&serde_json::to_string(&DaemonRequest::SetSubscriptions {
			subscriptions: vec![everything.clone()],
		})?)
		.await?;
	assert!(matches!(
		connection.next().await,
		Some(DaemonResponse::Subscribed)
	));

	let request = serde_json::to_string(&DaemonRequest::SetSubscriptions {
		subscriptions: vec![EventSubscription {
			id: 2,
			..everything
		}],
	})? + "\n";
	let (start, end) = request.split_at(request.len() / 2);
	connection.writer.write_all(start.as_bytes()).await?;
	// This event wins against the half request that the daemon is waiting on.
	daemon.core.events.emit(Event::ResourceDeleted {
		resource_type: "tag".into(),
		resource_id: Uuid::new_v4(),
	});
	assert_eq!(next_tagged(&mut connection).await.0, [1]);
	connection.writer.write_all(end.as_bytes()).await?;
	// The new subscription starts with the buffered event.
	assert_eq!(next_tagged(&mut connection).await.0, [2]);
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
				timestamp: wing_core::timestamp::Timestamp::now(),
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

	// The client helper streams log lines too. Without a filter these are the lines of the whole
	// process, so the other tests of this file add theirs.
	let (log_tx, mut logs) = mpsc::unbounded_channel();
	let client = daemon.client.clone();
	let stream = tokio::spawn(async move {
		client
			.stream_logs(&DaemonRequest::SubscribeLogs { filter: None }, log_tx)
			.await
			.map_err(|e| e.to_string())
	});
	let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
	loop {
		daemon
			.core
			.logs
			.emit(line("INFO", "wing_core", None, None, "unfiltered"));
		match tokio::time::timeout(Duration::from_millis(100), logs.recv()).await {
			Ok(Some(log)) if log.message == "unfiltered" => break,
			Ok(None) => panic!("the log stream ended"),
			Ok(Some(_)) | Err(_) => {}
		}
		assert!(
			tokio::time::Instant::now() < deadline,
			"no log line streamed"
		);
	}

	stream.abort();
	daemon.stop().await
}
