use std::collections::VecDeque;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::RwLock;

use crate::infra::daemon::types::{EventFilter, EventSubscription};
use crate::infra::event::Event;

/// A buffered event with timestamp for time-based eviction
#[derive(Debug, Clone)]
struct BufferedEvent {
	event: Arc<Event>,
	timestamp: Instant,
}

/// Thread-safe event buffer with time-based eviction
///
/// Buffers recent events to handle subscription race conditions where events
/// are emitted before subscriptions are created. When a new subscription is
/// created, buffered events matching the subscription filter are replayed.
pub struct EventBuffer {
	events: Arc<RwLock<VecDeque<BufferedEvent>>>,
	retention_duration: Duration,
	max_size: usize,
}

impl EventBuffer {
	/// Create a new event buffer with default settings
	///
	/// - Retention: 5 seconds
	/// - Max size: 100 events
	pub fn new() -> Self {
		Self {
			events: Arc::new(RwLock::new(VecDeque::with_capacity(100))),
			retention_duration: Duration::from_secs(5),
			max_size: 100,
		}
	}

	/// Add an event to the buffer
	///
	/// Events are wrapped in Arc to avoid expensive clones when replaying
	/// to multiple subscriptions. If the buffer exceeds max_size, the oldest
	/// events are evicted (FIFO).
	pub async fn add_event(&self, event: Event) {
		let mut events = self.events.write().await;

		// Events from before it can name files of a library that is locked now.
		if matches!(event, Event::LibraryClosed { .. }) {
			events.clear();
		}

		events.push_back(BufferedEvent {
			event: Arc::new(event),
			timestamp: Instant::now(),
		});

		// Enforce max size (evict oldest)
		while events.len() > self.max_size {
			events.pop_front();
		}
	}

	/// Get buffered events that match the subscription filter
	///
	/// Returns Arc<Event> to avoid cloning large event payloads.
	/// Events are returned in chronological order (oldest first).
	pub async fn get_matching_events(
		&self,
		event_types: &[String],
		filter: &Option<EventFilter>,
	) -> Vec<Arc<Event>> {
		let subscription = EventSubscription {
			id: 0,
			event_types: event_types.to_vec(),
			filter: filter.clone(),
		};
		self.recent()
			.await
			.into_iter()
			.filter(|event| subscription.matches(event))
			.collect()
	}

	/// Every buffered event, oldest first.
	pub async fn recent(&self) -> Vec<Arc<Event>> {
		let events = self.events.read().await;
		events
			.iter()
			.map(|buffered| Arc::clone(&buffered.event))
			.collect()
	}

	/// Remove events older than retention_duration
	///
	/// Should be called periodically (e.g., every 1 second) to prevent
	/// unbounded memory growth.
	pub async fn cleanup_expired(&self) {
		let mut events = self.events.write().await;
		let now = Instant::now();

		events.retain(|buffered| now.duration_since(buffered.timestamp) < self.retention_duration);
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::infra::event::Event;

	#[tokio::test]
	async fn test_buffer_size_limit() {
		let buffer = EventBuffer::new();

		// Add 150 events (exceeds max_size of 100)
		for i in 0..150 {
			buffer.add_event(Event::CoreStarted).await;
		}

		// Verify only last 100 events are kept
		let events = buffer.events.read().await;
		assert_eq!(events.len(), 100);
	}

	#[tokio::test]
	async fn closing_a_library_forgets_the_events_before_it() {
		let buffer = EventBuffer::new();
		buffer.add_event(Event::CoreStarted).await;
		buffer
			.add_event(Event::LibraryClosed {
				id: uuid::Uuid::nil(),
				name: "Taxes".into(),
			})
			.await;
		buffer.add_event(Event::CoreShutdown).await;
		let events = buffer.get_matching_events(&[], &None).await;
		let names: Vec<_> = events.iter().map(|event| event.variant_name()).collect();
		assert_eq!(names, ["LibraryClosed", "CoreShutdown"]);
	}

	#[tokio::test]
	async fn test_time_based_cleanup() {
		let buffer = EventBuffer {
			events: Arc::new(RwLock::new(VecDeque::new())),
			retention_duration: Duration::from_millis(100),
			max_size: 100,
		};

		// Add event
		buffer.add_event(Event::CoreStarted).await;

		// Verify event exists
		{
			let events = buffer.events.read().await;
			assert_eq!(events.len(), 1);
		}

		// Wait for expiration
		tokio::time::sleep(Duration::from_millis(150)).await;

		// Cleanup
		buffer.cleanup_expired().await;

		// Verify event was removed
		let events = buffer.events.read().await;
		assert_eq!(events.len(), 0);
	}

	#[tokio::test]
	async fn test_empty_filter_matches_all() {
		let buffer = EventBuffer::new();

		buffer.add_event(Event::CoreStarted).await;
		buffer.add_event(Event::CoreShutdown).await;

		// Empty filter should match all events
		let matching = buffer.get_matching_events(&[], &None).await;
		assert_eq!(matching.len(), 2);
	}

	#[tokio::test]
	async fn test_event_type_filtering() {
		let buffer = EventBuffer::new();

		buffer.add_event(Event::CoreStarted).await;
		buffer.add_event(Event::CoreShutdown).await;

		// Filter for only CoreStarted
		let matching = buffer
			.get_matching_events(&["CoreStarted".to_string()], &None)
			.await;

		assert_eq!(matching.len(), 1);
		assert!(matches!(&*matching[0], Event::CoreStarted));
	}

	#[tokio::test]
	async fn test_arc_cloning_is_cheap() {
		let buffer = EventBuffer::new();

		buffer.add_event(Event::CoreStarted).await;

		// Get matching events multiple times (simulating multiple subscriptions)
		let match1 = buffer.get_matching_events(&[], &None).await;
		let match2 = buffer.get_matching_events(&[], &None).await;

		// Both should point to same underlying event (Arc cloning)
		assert_eq!(Arc::strong_count(&match1[0]), 3); // buffer + match1 + match2
	}
}
