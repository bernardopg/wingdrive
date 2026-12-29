//! Per-library background listener that recalculates statistics while ResourceEvents flow

use crate::{
	domain::{resource::Identifiable, Library as LibraryResource},
	infra::event::{Event, EventBus, EventSubscriber},
	library::Library,
};
use std::future::Future;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::broadcast::error::RecvError;
use tokio::time::{interval_at, sleep, Instant, MissedTickBehavior};
use tracing::{debug, info, warn};
use uuid::Uuid;

/// Duration to wait between recalculations while events are flowing
const RECALCULATION_INTERVAL: Duration = Duration::from_secs(5);

/// Duration to wait for new events before stopping the recalculations
/// If no events arrive within this window, we consider the "activity burst" finished
const IDLE_TIMEOUT: Duration = Duration::from_secs(10);

/// Spawn a background task that recalculates library statistics periodically
/// while ResourceChanged events are flowing through the event bus
///
/// The listener uses a throttling mechanism:
/// - Recalculates at most every 5 seconds while events are flowing
/// - Stops recalculating after 10 seconds of no events
/// - Automatically restarts when new events arrive
///
/// It ends when the library closes, whoever closes it and whether or not an event
/// says so. Until then it keeps the library in memory.
///
/// Returns a JoinHandle that can be used to abort the listener
pub fn spawn_statistics_listener(
	library: Arc<Library>,
	event_bus: Arc<EventBus>,
) -> tokio::task::JoinHandle<()> {
	let library_id = library.id();
	let closed = library.closed().clone();
	let events = event_bus.subscribe();

	tokio::spawn(async move {
		info!(library_id = %library_id, "Spawning statistics recalculation listener");
		let listening = listen(events, library_id, move || {
			let library = library.clone();
			async move {
				match library.recalculate_statistics().await {
					Ok(()) => {
						debug!(library_id = %library_id, "Triggered statistics recalculation")
					}
					Err(e) => warn!(
						library_id = %library_id,
						error = %e,
						"Failed to trigger statistics recalculation"
					),
				}
			}
		});
		match closed.run_until_cancelled(listening).await {
			None => info!(library_id = %library_id, "Library closed, statistics listener stopped"),
			Some(()) => {
				info!(library_id = %library_id, "Event bus closed, statistics listener stopped")
			}
		}
	})
}

/// Calls `recalculate` during each burst of changes, until the event bus closes.
async fn listen<F: Future<Output = ()>>(
	mut events: EventSubscriber,
	library_id: Uuid,
	recalculate: impl Fn() -> F,
) {
	while next_change(&mut events, library_id).await {
		if !follow_burst(&mut events, library_id, &recalculate).await {
			return;
		}
	}
}

/// Recalculates at once, then every 5 seconds until nothing changed for 10 seconds.
///
/// The later rounds are for what the first one missed, because an event can come before
/// the last write of its change. Returns `false` when the event bus closed.
async fn follow_burst<F: Future<Output = ()>>(
	events: &mut EventSubscriber,
	library_id: Uuid,
	recalculate: &impl Fn() -> F,
) -> bool {
	recalculate().await;
	let mut again = interval_at(
		Instant::now() + RECALCULATION_INTERVAL,
		RECALCULATION_INTERVAL,
	);
	again.set_missed_tick_behavior(MissedTickBehavior::Skip);
	// One timer for the whole burst. A new one in each round never got to its end, as the
	// shorter interval always came first.
	let idle = sleep(IDLE_TIMEOUT);
	tokio::pin!(idle);

	loop {
		tokio::select! {
			biased;
			() = &mut idle => {
				debug!(library_id = %library_id, "No changes any more, statistics are done");
				return true;
			}
			// Before the changes, which can come without a pause.
			_ = again.tick() => recalculate().await,
			changed = next_change(events, library_id) => {
				if !changed {
					return false;
				}
				idle.as_mut().reset(Instant::now() + IDLE_TIMEOUT);
			}
		}
	}
}

/// Waits for a change that can matter to the statistics. `false` means that the event bus
/// closed.
async fn next_change(events: &mut EventSubscriber, library_id: Uuid) -> bool {
	loop {
		match events.recv().await {
			Ok(event) if is_change(&event) => return true,
			Ok(_) => {}
			Err(RecvError::Lagged(skipped)) => {
				warn!(
					library_id = %library_id,
					skipped = skipped,
					"Event subscriber lagged, some events were skipped"
				);
				return true;
			}
			Err(RecvError::Closed) => return false,
		}
	}
}

/// Whether something changed that the statistics count.
///
/// Each recalculation reports the library with its new statistics. Counting that as a
/// change would start the next one, for ever and in every open library.
fn is_change(event: &Event) -> bool {
	match event {
		Event::ResourceChanged { resource_type, .. }
		| Event::ResourceChangedBatch { resource_type, .. }
		| Event::ResourceDeleted { resource_type, .. } => {
			resource_type != LibraryResource::resource_type()
		}
		// Each stands for many changes that have no event of their own: the first sync with a
		// device or new volumes, and files with too many paths to name them all.
		Event::Refresh | Event::FilesModified { .. } => true,
		_ => false,
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use std::sync::atomic::{AtomicUsize, Ordering};

	fn changed(resource_type: &str) -> Event {
		Event::ResourceChanged {
			resource_type: resource_type.to_string(),
			resource: serde_json::Value::Null,
			metadata: None,
		}
	}

	/// The listener with recalculations that only count, and report the library like the
	/// real ones.
	struct Listener {
		events: Arc<EventBus>,
		count: Arc<AtomicUsize>,
		task: tokio::task::JoinHandle<()>,
	}

	impl Listener {
		fn start() -> Self {
			let events = Arc::new(EventBus::default());
			let count = Arc::new(AtomicUsize::new(0));
			let (bus, counter) = (events.clone(), count.clone());
			let task = tokio::spawn(listen(events.subscribe(), Uuid::nil(), move || {
				counter.fetch_add(1, Ordering::SeqCst);
				bus.emit(changed(LibraryResource::resource_type()));
				std::future::ready(())
			}));
			Self {
				events,
				count,
				task,
			}
		}

		/// Recalculations during the next `seconds`, with `change` at the start of each.
		async fn count(&self, seconds: u64, change: bool) -> usize {
			let before = self.count.load(Ordering::SeqCst);
			for _ in 0..seconds {
				if change {
					self.events.emit(changed("tag"));
				}
				tokio::time::sleep(Duration::from_secs(1)).await;
			}
			self.count.load(Ordering::SeqCst) - before
		}
	}

	#[tokio::test(start_paused = true)]
	async fn one_change_does_not_keep_the_statistics_busy() {
		let listener = Listener::start();
		assert_eq!(listener.count(60, false).await, 0, "nothing changed");

		// At once and after five seconds. It used to be 13, and 12 in every minute after.
		listener.events.emit(changed("tag"));
		assert_eq!(listener.count(60, false).await, 2);
		assert_eq!(listener.count(600, false).await, 0, "it never stops");

		// And the next change starts it again.
		listener.events.emit(changed("file"));
		assert_eq!(listener.count(60, false).await, 2);
		listener.task.abort();
	}

	#[tokio::test(start_paused = true)]
	async fn every_event_about_what_the_statistics_count_starts_them() {
		let deleted = |resource_type: &str| Event::ResourceDeleted {
			resource_type: resource_type.to_string(),
			resource_id: Uuid::nil(),
		};
		let listener = Listener::start();
		for event in [
			changed("volume"),
			Event::ResourceChangedBatch {
				resource_type: "file".to_string(),
				resources: serde_json::Value::Null,
				metadata: None,
			},
			deleted("file"),
			deleted("location"),
			Event::Refresh,
			Event::FilesModified {
				library_id: Uuid::nil(),
				paths: Vec::new(),
			},
		] {
			listener.events.emit(event.clone());
			assert_eq!(listener.count(60, false).await, 2, "{event:?}");
		}
		for event in [deleted("library"), changed("library"), Event::CoreStarted] {
			listener.events.emit(event.clone());
			assert_eq!(listener.count(60, false).await, 0, "{event:?}");
		}
		listener.task.abort();
	}

	#[tokio::test(start_paused = true)]
	async fn changes_that_go_on_are_counted_every_five_seconds() {
		let listener = Listener::start();
		assert_eq!(listener.count(58, true).await, 12);
		// The end of the burst is counted too.
		assert_eq!(listener.count(60, false).await, 2);
		listener.task.abort();
	}
}
