//! # Filtered event streams
//!
//! A browser keeps one SSE stream open and follows as many filters on it as the page
//! needs: HTTP/1.1 allows six connections per host, and the daemon a hundred in all, so
//! a connection per filter would run out of both. The first message names the stream,
//! `{"Stream":{"id":"..."}}`, and the browser POSTs its list of subscriptions to that
//! name. The daemon applies the filters, because only the daemon knows all the names of
//! its devices, and tags each event with the ids of the subscriptions it matches.
//!
//! ```bash
//! curl -N http://127.0.0.1:8080/events/stream
//! curl http://127.0.0.1:8080/events/stream/$ID -H 'Content-Type: application/json' \
//!   -d '[{"id": 1, "event_types": ["JobCompleted"], "filter": null}]'
//! ```

use std::{
	collections::HashMap,
	convert::Infallible,
	sync::{Arc, Mutex, PoisonError},
};

use axum::{
	extract::{Path, State},
	http::StatusCode,
	response::sse::{Event as SseEvent, Sse},
	Json,
};
use futures::stream::Stream;
use tokio::{
	io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
	net::TcpStream,
	sync::{mpsc, watch},
};
use uuid::Uuid;
use wing_core::infra::daemon::types::{DaemonRequest, EventSubscription};

use crate::{sse, AppState};

type Lists = HashMap<Uuid, watch::Sender<Vec<EventSubscription>>>;

/// The open streams, each with the last list its browser sent.
#[derive(Clone, Default)]
pub struct EventStreams(Arc<Mutex<Lists>>);

impl EventStreams {
	fn with<T>(&self, run: impl FnOnce(&mut Lists) -> T) -> T {
		run(&mut self.0.lock().unwrap_or_else(PoisonError::into_inner))
	}

	fn open(&self) -> (OpenStream, watch::Receiver<Vec<EventSubscription>>) {
		let id = Uuid::new_v4();
		let (sender, lists) = watch::channel(Vec::new());
		self.with(|open| open.insert(id, sender));
		let streams = self.clone();
		(OpenStream { id, streams }, lists)
	}
}

/// Forgets a stream when its bridge ends.
struct OpenStream {
	id: Uuid,
	streams: EventStreams,
}

impl Drop for OpenStream {
	fn drop(&mut self) {
		self.streams.with(|open| open.remove(&self.id));
	}
}

/// `GET /events/stream`: opens a stream that carries nothing until it gets subscriptions.
pub async fn open(
	State(state): State<AppState>,
) -> Sse<impl Stream<Item = Result<SseEvent, Infallible>>> {
	let (messages, receiver) = mpsc::channel::<String>(64);
	let (stream, lists) = state.event_streams.open();
	tokio::spawn(async move {
		if let Err(e) = bridge(&state.socket_addr, stream.id, lists, messages).await {
			tracing::warn!("event stream ended: {e}");
		}
		drop(stream);
	});
	sse(receiver)
}

/// `POST /events/stream/{id}`: replaces the subscriptions of a stream.
pub async fn subscribe(
	State(state): State<AppState>,
	Path(id): Path<Uuid>,
	Json(subscriptions): Json<Vec<EventSubscription>>,
) -> StatusCode {
	let taken = state.event_streams.with(|open| {
		open.get(&id)
			.is_some_and(|lists| lists.send(subscriptions).is_ok())
	});
	if taken {
		StatusCode::NO_CONTENT
	} else {
		StatusCode::NOT_FOUND
	}
}

/// Passes the lists of one browser to the daemon and the matching events back.
async fn bridge(
	socket_addr: &str,
	id: Uuid,
	mut lists: watch::Receiver<Vec<EventSubscription>>,
	messages: mpsc::Sender<String>,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
	let (reader, mut writer) = TcpStream::connect(socket_addr).await?.into_split();
	// `next_line` keeps the part of a line that already arrived when another branch wins.
	let mut lines = BufReader::new(reader).lines();
	let name = serde_json::json!({ "Stream": { "id": id } }).to_string();
	if messages.send(name).await.is_err() {
		return Ok(());
	}

	loop {
		tokio::select! {
			// With a filter the next event can be hours away. Waiting for it to notice that the
			// browser left would hold one of the daemon's connections all that time.
			() = messages.closed() => return Ok(()),
			changed = lists.changed() => {
				changed?;
				let subscriptions = lists.borrow_and_update().clone();
				let mut request =
					serde_json::to_string(&DaemonRequest::SetSubscriptions { subscriptions })?;
				request.push('\n');
				writer.write_all(request.as_bytes()).await?;
			}
			line = lines.next_line() => {
				let Some(line) = line? else {
					// The daemon is gone. The browser opens a new stream by itself.
					return Ok(());
				};
				let reply: serde_json::Value = serde_json::from_str(&line)?;
				if reply.get("SubscriptionEvent").is_some() {
					if messages.send(line).await.is_err() {
						return Ok(());
					}
				} else if let Some(error) = reply.get("Error") {
					return Err(format!("the daemon refused the subscriptions: {error}").into());
				}
			}
		}
	}
}
