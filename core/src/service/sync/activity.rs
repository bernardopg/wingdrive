//! Sync Activity Aggregator
//!
//! Monitors sync metrics and emits activity events for real-time UI updates.
//! Calculates deltas between metric snapshots to generate meaningful activity events.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use tokio::sync::RwLock;
use tracing::{debug, warn};
use uuid::Uuid;

use crate::infra::event::{Event, EventBus, SyncActivityType};
use crate::service::sync::metrics::{snapshot::SyncMetricsSnapshot, SyncMetricsCollector};
use crate::service::sync::state::DeviceSyncState;

/// Aggregates sync metrics into activity events for the frontend
pub struct SyncActivityAggregator {
	library_id: Uuid,
	metrics: Arc<SyncMetricsCollector>,
	event_bus: Arc<EventBus>,
	last_snapshot: RwLock<Option<SyncMetricsSnapshot>>,
	aggregation_interval: Duration,
}

impl SyncActivityAggregator {
	pub fn new(
		library_id: Uuid,
		metrics: Arc<SyncMetricsCollector>,
		event_bus: Arc<EventBus>,
	) -> Self {
		Self {
			library_id,
			metrics,
			event_bus,
			last_snapshot: RwLock::new(None),
			aggregation_interval: Duration::from_secs(1),
		}
	}

	/// Run the aggregator loop (spawned as background task)
	pub async fn run(self: Arc<Self>) {
		let mut interval = tokio::time::interval(self.aggregation_interval);

		loop {
			interval.tick().await;

			let current = SyncMetricsSnapshot::from_metrics(self.metrics.metrics()).await;
			let previous = self.last_snapshot.read().await.clone();

			if let Some(prev) = previous {
				self.emit_activity_events(&current, &prev).await;
			}

			*self.last_snapshot.write().await = Some(current);
		}
	}

	async fn emit_activity_events(
		&self,
		current: &SyncMetricsSnapshot,
		previous: &SyncMetricsSnapshot,
	) {
		// State changes
		if current.state.current_state != previous.state.current_state {
			self.event_bus.emit(Event::SyncStateChanged {
				library_id: self.library_id,
				previous_state: format!("{:?}", previous.state.current_state),
				new_state: format!("{:?}", current.state.current_state),
				timestamp: crate::timestamp::Timestamp::now().to_rfc3339(),
			});
		}

		// Per-peer activity deltas
		self.emit_peer_activity(current, previous).await;

		// Connection changes
		self.emit_connection_changes(current, previous).await;

		// Recent errors
		self.emit_recent_errors(current, previous).await;
	}

	async fn emit_peer_activity(
		&self,
		current: &SyncMetricsSnapshot,
		previous: &SyncMetricsSnapshot,
	) {
		for (peer_id, peer_metrics) in &current.data_volume.entries_by_device {
			let prev_peer = previous.data_volume.entries_by_device.get(peer_id);

			// Calculate deltas
			let delta_received =
				peer_metrics.entries_received - prev_peer.map(|p| p.entries_received).unwrap_or(0);

			if delta_received > 0 {
				self.event_bus.emit(Event::SyncActivity {
					library_id: self.library_id,
					peer_device_id: *peer_id,
					activity_type: SyncActivityType::ChangesReceived {
						changes: delta_received,
					},
					model_type: None,
					count: delta_received,
					timestamp: crate::timestamp::Timestamp::now().to_rfc3339(),
				});
			}
		}

		// Broadcast activity (aggregate across all peers)
		let delta_broadcasts =
			current.operations.broadcasts_sent - previous.operations.broadcasts_sent;

		if delta_broadcasts > 0 {
			// Use first online peer or just emit without specific peer
			let first_online_peer = current
				.data_volume
				.entries_by_device
				.iter()
				.find(|(_, p)| p.is_online)
				.map(|(id, _)| *id);

			if let Some(peer_id) = first_online_peer {
				self.event_bus.emit(Event::SyncActivity {
					library_id: self.library_id,
					peer_device_id: peer_id,
					activity_type: SyncActivityType::BroadcastSent {
						changes: delta_broadcasts,
					},
					model_type: None,
					count: delta_broadcasts,
					timestamp: crate::timestamp::Timestamp::now().to_rfc3339(),
				});
			}
		}

		// Applied changes
		let delta_applied =
			current.operations.changes_applied - previous.operations.changes_applied;

		if delta_applied > 0 {
			let first_online_peer = current
				.data_volume
				.entries_by_device
				.iter()
				.find(|(_, p)| p.is_online)
				.map(|(id, _)| *id);

			if let Some(peer_id) = first_online_peer {
				self.event_bus.emit(Event::SyncActivity {
					library_id: self.library_id,
					peer_device_id: peer_id,
					activity_type: SyncActivityType::ChangesApplied {
						changes: delta_applied,
					},
					model_type: None,
					count: delta_applied,
					timestamp: crate::timestamp::Timestamp::now().to_rfc3339(),
				});
			}
		}

		// Backfill events (state-based detection)
		match (&previous.state.current_state, &current.state.current_state) {
			(DeviceSyncState::Ready, DeviceSyncState::Backfilling { .. }) => {
				if let Some(peer_id) = current
					.data_volume
					.entries_by_device
					.iter()
					.find(|(_, p)| p.is_online)
					.map(|(id, _)| *id)
				{
					self.event_bus.emit(Event::SyncActivity {
						library_id: self.library_id,
						peer_device_id: peer_id,
						activity_type: SyncActivityType::BackfillStarted,
						model_type: None,
						count: 0,
						timestamp: crate::timestamp::Timestamp::now().to_rfc3339(),
					});
				}
			}
			(DeviceSyncState::Backfilling { .. }, DeviceSyncState::Ready)
			| (DeviceSyncState::Backfilling { .. }, DeviceSyncState::CatchingUp { .. }) => {
				// Backfill completed
				let total_entries: u64 = current
					.data_volume
					.entries_by_device
					.values()
					.map(|p| p.entries_received)
					.sum();

				if let Some(peer_id) = current
					.data_volume
					.entries_by_device
					.iter()
					.find(|(_, p)| p.is_online)
					.map(|(id, _)| *id)
				{
					self.event_bus.emit(Event::SyncActivity {
						library_id: self.library_id,
						peer_device_id: peer_id,
						activity_type: SyncActivityType::BackfillCompleted {
							records: total_entries,
						},
						model_type: None,
						count: total_entries,
						timestamp: crate::timestamp::Timestamp::now().to_rfc3339(),
					});
				}
			}
			(DeviceSyncState::Ready, DeviceSyncState::CatchingUp { .. }) => {
				if let Some(peer_id) = current
					.data_volume
					.entries_by_device
					.iter()
					.find(|(_, p)| p.is_online)
					.map(|(id, _)| *id)
				{
					self.event_bus.emit(Event::SyncActivity {
						library_id: self.library_id,
						peer_device_id: peer_id,
						activity_type: SyncActivityType::CatchUpStarted,
						model_type: None,
						count: 0,
						timestamp: crate::timestamp::Timestamp::now().to_rfc3339(),
					});
				}
			}
			(DeviceSyncState::CatchingUp { .. }, DeviceSyncState::Ready) => {
				if let Some(peer_id) = current
					.data_volume
					.entries_by_device
					.iter()
					.find(|(_, p)| p.is_online)
					.map(|(id, _)| *id)
				{
					self.event_bus.emit(Event::SyncActivity {
						library_id: self.library_id,
						peer_device_id: peer_id,
						activity_type: SyncActivityType::CatchUpCompleted,
						model_type: None,
						count: 0,
						timestamp: crate::timestamp::Timestamp::now().to_rfc3339(),
					});
				}
			}
			_ => {}
		}
	}

	async fn emit_connection_changes(
		&self,
		current: &SyncMetricsSnapshot,
		previous: &SyncMetricsSnapshot,
	) {
		for (peer_id, peer_metrics) in &current.data_volume.entries_by_device {
			let prev_online = previous
				.data_volume
				.entries_by_device
				.get(peer_id)
				.map(|p| p.is_online)
				.unwrap_or(false);

			if peer_metrics.is_online != prev_online {
				self.event_bus.emit(Event::SyncConnectionChanged {
					library_id: self.library_id,
					peer_device_id: *peer_id,
					peer_name: peer_metrics.device_name.clone(),
					connected: peer_metrics.is_online,
					timestamp: crate::timestamp::Timestamp::now().to_rfc3339(),
				});
			}
		}
	}

	async fn emit_recent_errors(
		&self,
		current: &SyncMetricsSnapshot,
		previous: &SyncMetricsSnapshot,
	) {
		// Only emit errors that are new since last snapshot
		let new_errors = current
			.errors
			.recent_errors
			.iter()
			.filter(|e| {
				// Check if this error occurred after the previous snapshot's state timestamp
				e.timestamp > previous.state.state_entered_at
			})
			.take(5); // Limit to 5 errors per interval to avoid spam

		for error in new_errors {
			self.event_bus.emit(Event::SyncError {
				library_id: self.library_id,
				peer_device_id: error.device_id,
				error_type: error.error_type.clone(),
				message: error.message.clone(),
				timestamp: error.timestamp.to_rfc3339(),
			});
		}
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::service::sync::metrics::{
		snapshot::DeviceMetricsSnapshot, types::ErrorEvent, SyncMetricsCollector,
	};

	async fn blank() -> SyncMetricsSnapshot {
		let collector = SyncMetricsCollector::new();
		let mut snapshot = SyncMetricsSnapshot::from_metrics(collector.metrics()).await;
		snapshot.state.current_state = DeviceSyncState::Ready;
		snapshot
	}

	fn peer(snapshot: &mut SyncMetricsSnapshot, id: Uuid, received: u64, online: bool) {
		snapshot.data_volume.entries_by_device.insert(
			id,
			DeviceMetricsSnapshot {
				device_id: id,
				device_name: "Bob".to_string(),
				entries_received: received,
				last_seen: crate::timestamp::Timestamp::now(),
				is_online: online,
			},
		);
	}

	fn aggregator(bus: &Arc<EventBus>) -> SyncActivityAggregator {
		SyncActivityAggregator::new(
			Uuid::new_v4(),
			Arc::new(SyncMetricsCollector::new()),
			bus.clone(),
		)
	}

	fn drain(subscriber: &mut crate::infra::event::EventSubscriber) -> Vec<Event> {
		let mut events = Vec::new();
		while let Ok(event) = subscriber.try_recv() {
			events.push(event);
		}
		events
	}

	fn activities(events: &[Event]) -> Vec<SyncActivityType> {
		events
			.iter()
			.filter_map(|event| match event {
				Event::SyncActivity { activity_type, .. } => Some(activity_type.clone()),
				_ => None,
			})
			.collect()
	}

	#[tokio::test]
	async fn deltas_between_snapshots_become_activity_events() {
		let bus = Arc::new(EventBus::new(64));
		let mut subscriber = bus.subscribe();
		let aggregator = aggregator(&bus);
		let bob = Uuid::new_v4();

		let mut previous = blank().await;
		peer(&mut previous, bob, 10, false);
		let mut current = previous.clone();
		peer(&mut current, bob, 15, true);
		current.operations.broadcasts_sent = 4;
		current.operations.changes_applied = 2;

		aggregator.emit_activity_events(&current, &previous).await;
		let events = drain(&mut subscriber);

		let kinds = activities(&events);
		assert!(kinds
			.iter()
			.any(|k| matches!(k, SyncActivityType::ChangesReceived { changes: 5 })));
		assert!(kinds
			.iter()
			.any(|k| matches!(k, SyncActivityType::BroadcastSent { changes: 4 })));
		assert!(kinds
			.iter()
			.any(|k| matches!(k, SyncActivityType::ChangesApplied { changes: 2 })));
		assert!(events.iter().any(|e| matches!(
			e,
			Event::SyncConnectionChanged { peer_device_id, connected: true, peer_name, .. }
				if *peer_device_id == bob && peer_name == "Bob"
		)));
		assert!(
			!events
				.iter()
				.any(|e| matches!(e, Event::SyncStateChanged { .. })),
			"the state did not change"
		);

		// Nothing changed since the last snapshot: nothing to report.
		aggregator.emit_activity_events(&current, &current).await;
		assert!(drain(&mut subscriber).is_empty());
	}

	#[tokio::test]
	async fn broadcasts_need_an_online_peer_to_be_reported() {
		let bus = Arc::new(EventBus::new(64));
		let mut subscriber = bus.subscribe();
		let aggregator = aggregator(&bus);

		let mut previous = blank().await;
		peer(&mut previous, Uuid::new_v4(), 0, false);
		let mut current = previous.clone();
		current.operations.broadcasts_sent = 3;
		current.operations.changes_applied = 3;

		aggregator.emit_activity_events(&current, &previous).await;
		assert!(activities(&drain(&mut subscriber)).is_empty());
	}

	#[tokio::test]
	async fn state_transitions_report_backfill_and_catch_up() {
		let bus = Arc::new(EventBus::new(64));
		let mut subscriber = bus.subscribe();
		let aggregator = aggregator(&bus);
		let bob = Uuid::new_v4();
		let backfilling = DeviceSyncState::Backfilling {
			peer: bob,
			progress: 10,
		};
		let catching_up = DeviceSyncState::CatchingUp { buffered_count: 3 };

		let cases = [
			(DeviceSyncState::Ready, backfilling.clone()),
			(backfilling.clone(), DeviceSyncState::Ready),
			(backfilling.clone(), catching_up.clone()),
			(DeviceSyncState::Ready, catching_up.clone()),
			(catching_up.clone(), DeviceSyncState::Ready),
		];
		let mut reported = Vec::new();
		for (from, to) in cases {
			let mut previous = blank().await;
			peer(&mut previous, bob, 7, true);
			previous.state.current_state = from;
			let mut current = previous.clone();
			current.state.current_state = to;

			aggregator.emit_activity_events(&current, &previous).await;
			let events = drain(&mut subscriber);
			assert!(events
				.iter()
				.any(|e| matches!(e, Event::SyncStateChanged { .. })));
			reported.extend(activities(&events));
		}

		assert!(matches!(reported[0], SyncActivityType::BackfillStarted));
		assert!(matches!(
			reported[1],
			SyncActivityType::BackfillCompleted { records: 7 }
		));
		assert!(matches!(
			reported[2],
			SyncActivityType::BackfillCompleted { records: 7 }
		));
		assert!(matches!(reported[3], SyncActivityType::CatchUpStarted));
		assert!(matches!(reported[4], SyncActivityType::CatchUpCompleted));
		assert_eq!(reported.len(), 5);

		// Without an online peer there is no device to attribute the transition to.
		for (from, to) in [
			(DeviceSyncState::Ready, backfilling.clone()),
			(backfilling.clone(), DeviceSyncState::Ready),
			(DeviceSyncState::Ready, catching_up.clone()),
			(catching_up.clone(), DeviceSyncState::Ready),
		] {
			let mut previous = blank().await;
			peer(&mut previous, bob, 7, false);
			previous.state.current_state = from;
			let mut current = previous.clone();
			current.state.current_state = to;
			aggregator.emit_activity_events(&current, &previous).await;
			assert!(activities(&drain(&mut subscriber)).is_empty());
		}
	}

	#[tokio::test]
	async fn only_errors_newer_than_the_previous_state_are_reported_five_at_most() {
		let bus = Arc::new(EventBus::new(64));
		let mut subscriber = bus.subscribe();
		let aggregator = aggregator(&bus);
		let bob = Uuid::new_v4();

		let previous = blank().await;
		let mut current = previous.clone();
		let mut old = ErrorEvent::new("network".into(), "old failure".into());
		old.timestamp = previous.state.state_entered_at - ::time::Duration::seconds(5);
		current.errors.recent_errors.push(old);
		for n in 0..7 {
			let mut error = ErrorEvent::new("apply".into(), format!("failure {n}"));
			error.timestamp = previous.state.state_entered_at + ::time::Duration::seconds(1);
			error.device_id = Some(bob);
			current.errors.recent_errors.push(error);
		}

		aggregator.emit_activity_events(&current, &previous).await;
		let errors: Vec<_> = drain(&mut subscriber)
			.into_iter()
			.filter_map(|e| match e {
				Event::SyncError {
					message,
					peer_device_id,
					error_type,
					..
				} => Some((message, peer_device_id, error_type)),
				_ => None,
			})
			.collect();
		assert_eq!(errors.len(), 5);
		assert!(errors
			.iter()
			.all(|(m, d, t)| m.starts_with("failure") && *d == Some(bob) && t == "apply"));
	}

	#[tokio::test]
	async fn the_loop_compares_each_snapshot_with_the_last_one() {
		let bus = Arc::new(EventBus::new(64));
		let mut subscriber = bus.subscribe();
		let metrics = Arc::new(SyncMetricsCollector::new());
		let mut aggregator =
			SyncActivityAggregator::new(Uuid::new_v4(), metrics.clone(), bus.clone());
		aggregator.aggregation_interval = Duration::from_millis(20);
		let aggregator = Arc::new(aggregator);
		let task = tokio::spawn(aggregator.clone().run());

		// Wait for the first snapshot, then change the state.
		let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
		while aggregator.last_snapshot.read().await.is_none() {
			assert!(tokio::time::Instant::now() < deadline);
			tokio::time::sleep(Duration::from_millis(5)).await;
		}
		*metrics.metrics().state.current_state.write().await = DeviceSyncState::Paused;

		let event = tokio::time::timeout(Duration::from_secs(5), async {
			loop {
				if let Ok(Event::SyncStateChanged { new_state, .. }) = subscriber.recv().await {
					return new_state;
				}
			}
		})
		.await
		.expect("the state change is reported");
		task.abort();
		assert_eq!(event, "Paused");
	}
}
