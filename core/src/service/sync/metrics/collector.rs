//! Central metrics collector for sync operations

use crate::infra::sync::SyncEventLogger;
use crate::service::sync::metrics::types::*;
use crate::service::sync::state::DeviceSyncState;
use anyhow::Result;

use std::sync::atomic::AtomicU64;
use std::sync::Arc;
use tokio::sync::RwLock;
use tracing::{debug, warn};
use uuid::Uuid;

/// Central collector for all sync metrics
#[derive(Debug)]
pub struct SyncMetricsCollector {
	metrics: Arc<SyncMetrics>,
	max_history_size: usize,
	event_logger: Arc<RwLock<Option<Arc<SyncEventLogger>>>>,
}

impl SyncMetricsCollector {
	pub fn new() -> Self {
		Self {
			metrics: Arc::new(SyncMetrics::default()),
			max_history_size: 100,
			event_logger: Arc::new(RwLock::new(None)),
		}
	}

	/// Set the event logger (called after initialization)
	pub async fn set_event_logger(&self, logger: Arc<SyncEventLogger>) {
		*self.event_logger.write().await = Some(logger);
	}

	/// Get the event logger
	pub fn event_logger(&self) -> &Arc<RwLock<Option<Arc<SyncEventLogger>>>> {
		&self.event_logger
	}

	pub fn with_history_size(mut self, size: usize) -> Self {
		self.max_history_size = size;
		self
	}

	/// Get the underlying metrics
	pub fn metrics(&self) -> &Arc<SyncMetrics> {
		&self.metrics
	}

	/// Record a state transition
	pub async fn record_state_transition(
		&self,
		from: DeviceSyncState,
		to: DeviceSyncState,
		reason: Option<String>,
	) -> Result<()> {
		let now = crate::timestamp::Timestamp::now();

		// Update current state
		{
			let mut current_state = self.metrics.state.current_state.write().await;
			*current_state = to;
		}

		// Record transition
		let transition = StateTransition {
			from,
			to,
			timestamp: now,
			reason: reason.clone(),
		};

		// Add to history
		{
			let mut history = self.metrics.state.state_history.write().await;
			history.push_back(transition.clone());

			// Trim to max size
			while history.len() > self.max_history_size {
				history.pop_front();
			}
		}

		// Update transition count
		{
			let mut transition_count = self.metrics.state.transition_count.write().await;
			*transition_count.entry((from, to)).or_insert(0) += 1;
		}

		// Update time in previous state
		{
			let mut state_entered_at = self.metrics.state.state_entered_at.write().await;
			let mut total_time = self.metrics.state.total_time_in_state.write().await;

			// Calculate duration BEFORE updating the entry time
			let duration = now.signed_duration_since(*state_entered_at);
			*total_time.entry(from).or_insert(std::time::Duration::ZERO) +=
				std::time::Duration::from_millis(duration.whole_milliseconds().max(0) as u64);

			// Update entry time for new state AFTER calculating duration
			*state_entered_at = now;
		}

		debug!(
			from = ?from,
			to = ?to,
			reason = ?reason,
			"Recorded sync state transition"
		);

		// Emit persistent event
		if let Some(event_logger) = self.event_logger.read().await.as_ref() {
			use crate::infra::sync::{SyncEventLog, SyncEventType};
			use serde_json::json;

			let device_id = event_logger.device_id();
			let summary = format!("{:?} → {:?}", from, to);

			let mut event = SyncEventLog::new(device_id, SyncEventType::StateTransition, summary);

			if let Some(reason_str) = reason {
				event = event.with_details(json!({ "reason": reason_str }));
			}

			// Fire and forget - errors already logged in logger
			let _ = event_logger.log(event).await;
		}

		Ok(())
	}

	/// Record a broadcast operation
	pub fn record_broadcast(&self, is_state_change: bool, batch_size: Option<u64>) {
		self.metrics
			.operations
			.broadcasts_sent
			.fetch_add(1, std::sync::atomic::Ordering::Relaxed);

		if is_state_change {
			self.metrics
				.operations
				.state_changes_broadcast
				.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
		} else {
			self.metrics
				.operations
				.shared_changes_broadcast
				.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
		}

		if let Some(size) = batch_size {
			self.metrics
				.operations
				.broadcast_batches_sent
				.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
		}
	}

	/// Record a failed broadcast
	pub fn record_failed_broadcast(&self) {
		self.metrics
			.operations
			.failed_broadcasts
			.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
	}

	/// Record received changes
	pub fn record_changes_received(&self, count: u64) {
		self.metrics
			.operations
			.changes_received
			.fetch_add(count, std::sync::atomic::Ordering::Relaxed);
	}

	/// Record applied changes
	pub fn record_changes_applied(&self, count: u64) {
		self.metrics
			.operations
			.changes_applied
			.fetch_add(count, std::sync::atomic::Ordering::Relaxed);
	}

	/// Record rejected changes
	pub fn record_changes_rejected(&self, count: u64) {
		self.metrics
			.operations
			.changes_rejected
			.fetch_add(count, std::sync::atomic::Ordering::Relaxed);
	}

	/// Record buffer queue depth
	pub fn record_buffer_queue_depth(&self, depth: u64) {
		self.metrics
			.operations
			.buffer_queue_depth
			.store(depth, std::sync::atomic::Ordering::Relaxed);
	}

	/// Marks a backfill session as active until the returned guard is dropped.
	///
	/// The guard keeps `active_backfill_sessions` balanced on every exit path. A
	/// backfill that fails or is skipped still leaves the gauge, so the CLI does not
	/// report a backfill that ended long ago. Only `complete` counts the session in
	/// `backfill_sessions_completed`.
	pub fn begin_backfill_session(&self) -> BackfillSessionGuard {
		self.metrics
			.operations
			.active_backfill_sessions
			.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
		BackfillSessionGuard {
			metrics: self.metrics.clone(),
		}
	}

	/// Record backfill pagination round
	pub fn record_backfill_pagination_round(&self) {
		self.metrics
			.operations
			.backfill_pagination_rounds
			.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
	}

	/// Record retry queue depth
	pub fn record_retry_queue_depth(&self, depth: u64) {
		self.metrics
			.operations
			.retry_queue_depth
			.store(depth, std::sync::atomic::Ordering::Relaxed);
	}

	/// Record retry attempt
	pub fn record_retry_attempt(&self) {
		self.metrics
			.operations
			.retry_attempts
			.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
	}

	/// Record retry success
	pub fn record_retry_success(&self) {
		self.metrics
			.operations
			.retry_successes
			.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
	}

	/// Record data volume by model type
	pub async fn record_entries_synced(&self, model_type: &str, count: u64) {
		let mut entries_synced = self.metrics.data_volume.entries_synced.write().await;
		entries_synced
			.entry(model_type.to_string())
			.or_insert_with(|| AtomicU64::new(0))
			.fetch_add(count, std::sync::atomic::Ordering::Relaxed);
	}

	/// Record data volume by device
	pub async fn record_device_entries(&self, device_id: Uuid, device_name: &str, count: u64) {
		let mut entries_by_device = self.metrics.data_volume.entries_by_device.write().await;

		let device_metrics = entries_by_device
			.entry(device_id)
			.or_insert_with(|| DeviceMetrics::new(device_id, device_name.to_string()));

		device_metrics
			.entries_received
			.fetch_add(count, std::sync::atomic::Ordering::Relaxed);
		device_metrics.last_seen.store(
			crate::timestamp::Timestamp::now().timestamp() as u64,
			std::sync::atomic::Ordering::Relaxed,
		);
	}

	/// Record bytes transferred
	pub fn record_bytes_sent(&self, bytes: u64) {
		self.metrics
			.data_volume
			.bytes_sent
			.fetch_add(bytes, std::sync::atomic::Ordering::Relaxed);
	}

	/// Record bytes received
	pub fn record_bytes_received(&self, bytes: u64) {
		self.metrics
			.data_volume
			.bytes_received
			.fetch_add(bytes, std::sync::atomic::Ordering::Relaxed);
	}

	/// Record last sync time for peer
	pub async fn record_last_sync_peer(&self, peer_id: Uuid) {
		let mut last_sync_per_peer = self.metrics.data_volume.last_sync_per_peer.write().await;
		last_sync_per_peer.insert(peer_id, crate::timestamp::Timestamp::now());
	}

	/// Record last sync time for model
	pub async fn record_last_sync_model(&self, model_type: &str) {
		let mut last_sync_per_model = self.metrics.data_volume.last_sync_per_model.write().await;
		last_sync_per_model.insert(model_type.to_string(), crate::timestamp::Timestamp::now());
	}

	/// Record latency for broadcast operations
	pub fn record_broadcast_latency(&self, latency_ms: u64) {
		self.metrics
			.performance
			.broadcast_latency_ms
			.record(latency_ms);
	}

	/// Record latency for apply operations
	pub fn record_apply_latency(&self, latency_ms: u64) {
		self.metrics.performance.apply_latency_ms.record(latency_ms);
	}

	/// Record latency for backfill requests
	pub fn record_backfill_request_latency(&self, latency_ms: u64) {
		self.metrics
			.performance
			.backfill_request_latency_ms
			.record(latency_ms);
	}

	/// Record database query duration
	pub fn record_db_query_duration(&self, duration_ms: u64) {
		self.metrics
			.performance
			.db_query_duration_ms
			.record(duration_ms);
		self.metrics
			.performance
			.db_query_count
			.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
	}

	/// Update state watermark
	pub fn update_state_watermark(&self, timestamp: u64) {
		self.metrics
			.performance
			.state_watermark
			.store(timestamp, std::sync::atomic::Ordering::Relaxed);
	}

	/// Update shared watermark
	pub async fn update_shared_watermark(&self, hlc: &str) {
		let mut shared_watermark = self.metrics.performance.shared_watermark.write().await;
		*shared_watermark = hlc.to_string();
	}

	/// Update watermark lag for peer
	pub async fn update_watermark_lag(&self, peer_id: Uuid, lag_ms: u64) {
		let mut watermark_lag = self.metrics.performance.watermark_lag_ms.write().await;
		watermark_lag
			.entry(peer_id)
			.or_insert_with(|| AtomicU64::new(0))
			.store(lag_ms, std::sync::atomic::Ordering::Relaxed);
	}

	/// Update HLC drift
	pub fn update_hlc_drift(&self, drift_ms: i64) {
		self.metrics
			.performance
			.hlc_physical_drift_ms
			.store(drift_ms, std::sync::atomic::Ordering::Relaxed);
	}

	/// Update HLC counter max
	pub fn update_hlc_counter_max(&self, max: u64) {
		self.metrics
			.performance
			.hlc_counter_max
			.store(max, std::sync::atomic::Ordering::Relaxed);
	}

	/// Record an error event
	pub async fn record_error(&self, error: ErrorEvent) {
		// Update error counts
		self.metrics
			.errors
			.total_errors
			.fetch_add(1, std::sync::atomic::Ordering::Relaxed);

		match error.error_type.as_str() {
			"network" => {
				self.metrics
					.errors
					.network_errors
					.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
			}
			"database" => {
				self.metrics
					.errors
					.database_errors
					.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
			}
			"apply" => {
				self.metrics
					.errors
					.apply_errors
					.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
			}
			"validation" => {
				self.metrics
					.errors
					.validation_errors
					.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
			}
			_ => {}
		}

		// Add to recent errors
		{
			let mut recent_errors = self.metrics.errors.recent_errors.write().await;
			recent_errors.push_back(error.clone());

			// Trim to max size
			while recent_errors.len() > self.max_history_size {
				recent_errors.pop_front();
			}
		}

		warn!(
			error_type = %error.error_type,
			message = %error.message,
			"Recorded sync error"
		);
	}

	/// Record conflict detection
	pub fn record_conflict_detected(&self) {
		self.metrics
			.errors
			.conflicts_detected
			.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
	}

	/// Record conflict resolution by HLC
	pub fn record_conflict_resolved_by_hlc(&self) {
		self.metrics
			.errors
			.conflicts_resolved_by_hlc
			.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
	}

	/// Set device online status
	pub async fn set_device_online(&self, device_id: Uuid, is_online: bool) {
		let mut entries_by_device = self.metrics.data_volume.entries_by_device.write().await;
		if let Some(device_metrics) = entries_by_device.get_mut(&device_id) {
			device_metrics
				.is_online
				.store(is_online, std::sync::atomic::Ordering::Relaxed);
		}
	}

	/// Record peer RTT latency from health check ping
	pub async fn record_peer_rtt(&self, peer_id: Uuid, rtt_ms: f32) {
		let mut peer_rtt = self.metrics.performance.peer_rtt_ms.write().await;
		peer_rtt.insert(peer_id, rtt_ms);
	}

	/// Get peer RTT latency (returns None if never measured)
	pub async fn get_peer_rtt(&self, peer_id: &Uuid) -> Option<f32> {
		let peer_rtt = self.metrics.performance.peer_rtt_ms.read().await;
		peer_rtt.get(peer_id).copied()
	}

	/// Get all peer RTT latencies
	pub async fn get_all_peer_rtts(&self) -> std::collections::HashMap<Uuid, f32> {
		let peer_rtt = self.metrics.performance.peer_rtt_ms.read().await;
		peer_rtt.clone()
	}

	/// Remove peer RTT (when peer disconnects)
	pub async fn remove_peer_rtt(&self, peer_id: &Uuid) {
		let mut peer_rtt = self.metrics.performance.peer_rtt_ms.write().await;
		peer_rtt.remove(peer_id);
	}
}

impl Default for SyncMetricsCollector {
	fn default() -> Self {
		Self::new()
	}
}

/// An active backfill session, counted in `active_backfill_sessions` while it lives.
#[must_use = "dropping the guard ends the backfill session at once"]
#[derive(Debug)]
pub struct BackfillSessionGuard {
	metrics: Arc<SyncMetrics>,
}

impl BackfillSessionGuard {
	/// Ends the session as completed.
	pub fn complete(self) {
		self.metrics
			.operations
			.backfill_sessions_completed
			.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
	}
}

impl Drop for BackfillSessionGuard {
	fn drop(&mut self) {
		// Saturate so a gauge reset elsewhere can never wrap to u64::MAX.
		let _ = self
			.metrics
			.operations
			.active_backfill_sessions
			.fetch_update(
				std::sync::atomic::Ordering::Relaxed,
				std::sync::atomic::Ordering::Relaxed,
				|active| Some(active.saturating_sub(1)),
			);
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::infra::sync::{SyncEventQuery, SyncEventType};
	use crate::service::sync::metrics::snapshot::SyncMetricsSnapshot;
	use sea_orm::{ConnectionTrait, Database, DbBackend, Statement};
	use std::sync::atomic::Ordering;

	async fn event_logger(device_id: Uuid) -> Arc<SyncEventLogger> {
		let conn = Database::connect("sqlite::memory:").await.unwrap();
		conn.execute_raw(Statement::from_string(
			DbBackend::Sqlite,
			r#"
			CREATE TABLE sync_event_log (
				id INTEGER PRIMARY KEY AUTOINCREMENT,
				timestamp TEXT NOT NULL,
				device_id TEXT NOT NULL,
				event_type TEXT NOT NULL,
				category TEXT NOT NULL,
				severity TEXT NOT NULL,
				summary TEXT NOT NULL,
				details TEXT,
				correlation_id TEXT,
				peer_device_id TEXT,
				model_types TEXT,
				record_count INTEGER,
				duration_ms INTEGER
			)
			"#
			.to_string(),
		))
		.await
		.unwrap();
		Arc::new(SyncEventLogger::new(
			Uuid::new_v4(),
			device_id,
			Arc::new(conn),
		))
	}

	#[tokio::test]
	async fn state_transition_accumulates_time_in_the_previous_state() {
		let collector = SyncMetricsCollector::new();
		// Pretend the device entered Uninitialized five seconds ago.
		*collector.metrics().state.state_entered_at.write().await =
			crate::timestamp::Timestamp::now() - ::time::Duration::seconds(5);

		collector
			.record_state_transition(
				DeviceSyncState::Uninitialized,
				DeviceSyncState::Ready,
				Some("backfill finished".into()),
			)
			.await
			.unwrap();

		let total = collector.metrics().state.total_time_in_state.read().await;
		let uninitialized = total[&DeviceSyncState::Uninitialized];
		assert!(
			uninitialized >= std::time::Duration::from_secs(5),
			"time in Uninitialized was {uninitialized:?}"
		);
		drop(total);

		assert_eq!(
			*collector.metrics().state.current_state.read().await,
			DeviceSyncState::Ready
		);
		let history = collector.metrics().state.state_history.read().await;
		assert_eq!(history.len(), 1);
		assert_eq!(history[0].reason.as_deref(), Some("backfill finished"));
	}

	#[tokio::test]
	async fn state_history_is_trimmed_and_transitions_are_counted() {
		let collector = SyncMetricsCollector::new().with_history_size(3);
		for _ in 0..5 {
			collector
				.record_state_transition(DeviceSyncState::Ready, DeviceSyncState::Paused, None)
				.await
				.unwrap();
		}
		collector
			.record_state_transition(DeviceSyncState::Paused, DeviceSyncState::Ready, None)
			.await
			.unwrap();

		let history = collector.metrics().state.state_history.read().await;
		assert_eq!(history.len(), 3);
		assert_eq!(history.back().unwrap().to, DeviceSyncState::Ready);
		drop(history);

		let counts = collector.metrics().state.transition_count.read().await;
		assert_eq!(
			counts[&(DeviceSyncState::Ready, DeviceSyncState::Paused)],
			5
		);
		assert_eq!(
			counts[&(DeviceSyncState::Paused, DeviceSyncState::Ready)],
			1
		);
	}

	#[tokio::test]
	async fn state_transition_is_written_to_the_event_log() {
		let device_id = Uuid::new_v4();
		let logger = event_logger(device_id).await;
		let collector = SyncMetricsCollector::new();
		collector.set_event_logger(logger.clone()).await;
		assert!(collector.event_logger().read().await.is_some());

		collector
			.record_state_transition(
				DeviceSyncState::Uninitialized,
				DeviceSyncState::Paused,
				Some("user paused".into()),
			)
			.await
			.unwrap();
		collector
			.record_state_transition(DeviceSyncState::Paused, DeviceSyncState::Ready, None)
			.await
			.unwrap();

		let events = logger
			.query(SyncEventQuery::new(Uuid::new_v4()))
			.await
			.unwrap();
		assert_eq!(events.len(), 2);
		assert!(events
			.iter()
			.all(|event| event.event_type == SyncEventType::StateTransition
				&& event.device_id == device_id));
		let with_reason = events
			.iter()
			.find(|event| event.details.is_some())
			.expect("the paused transition carries its reason");
		assert_eq!(
			with_reason.details.as_ref().unwrap()["reason"],
			"user paused"
		);
	}

	#[test]
	fn operation_counters_track_broadcasts_receives_and_retries() {
		let collector = SyncMetricsCollector::default();
		collector.record_broadcast(true, None);
		collector.record_broadcast(false, Some(10));
		collector.record_broadcast(false, None);
		collector.record_failed_broadcast();
		collector.record_changes_received(7);
		collector.record_changes_applied(5);
		collector.record_changes_rejected(2);
		collector.record_buffer_queue_depth(9);
		collector.record_buffer_queue_depth(4);
		collector.record_backfill_pagination_round();
		collector.record_backfill_pagination_round();
		collector.record_retry_queue_depth(3);
		collector.record_retry_attempt();
		collector.record_retry_attempt();
		collector.record_retry_success();

		let ops = &collector.metrics().operations;
		assert_eq!(ops.broadcasts_sent.load(Ordering::Relaxed), 3);
		assert_eq!(ops.state_changes_broadcast.load(Ordering::Relaxed), 1);
		assert_eq!(ops.shared_changes_broadcast.load(Ordering::Relaxed), 2);
		assert_eq!(ops.broadcast_batches_sent.load(Ordering::Relaxed), 1);
		assert_eq!(ops.failed_broadcasts.load(Ordering::Relaxed), 1);
		assert_eq!(ops.changes_received.load(Ordering::Relaxed), 7);
		assert_eq!(ops.changes_applied.load(Ordering::Relaxed), 5);
		assert_eq!(ops.changes_rejected.load(Ordering::Relaxed), 2);
		// Queue depths are gauges, so the last value wins.
		assert_eq!(ops.buffer_queue_depth.load(Ordering::Relaxed), 4);
		assert_eq!(ops.backfill_pagination_rounds.load(Ordering::Relaxed), 2);
		assert_eq!(ops.retry_queue_depth.load(Ordering::Relaxed), 3);
		assert_eq!(ops.retry_attempts.load(Ordering::Relaxed), 2);
		assert_eq!(ops.retry_successes.load(Ordering::Relaxed), 1);
	}

	#[test]
	fn backfill_session_guard_balances_the_active_gauge() {
		let collector = SyncMetricsCollector::new();
		let ops = &collector.metrics().operations;

		let first = collector.begin_backfill_session();
		let second = collector.begin_backfill_session();
		assert_eq!(ops.active_backfill_sessions.load(Ordering::Relaxed), 2);

		first.complete();
		assert_eq!(ops.active_backfill_sessions.load(Ordering::Relaxed), 1);
		assert_eq!(ops.backfill_sessions_completed.load(Ordering::Relaxed), 1);

		// A failed or skipped backfill drops its guard without completing it.
		drop(second);
		assert_eq!(ops.active_backfill_sessions.load(Ordering::Relaxed), 0);
		assert_eq!(ops.backfill_sessions_completed.load(Ordering::Relaxed), 1);

		// A gauge reset while a session runs must not wrap when that session ends.
		let late = collector.begin_backfill_session();
		ops.active_backfill_sessions.store(0, Ordering::Relaxed);
		late.complete();
		assert_eq!(ops.active_backfill_sessions.load(Ordering::Relaxed), 0);
	}

	#[tokio::test]
	async fn data_volume_and_device_metrics_are_recorded() {
		let collector = SyncMetricsCollector::new();
		let device = Uuid::new_v4();
		let unknown = Uuid::new_v4();

		collector.record_entries_synced("entry", 10).await;
		collector.record_entries_synced("entry", 5).await;
		collector.record_entries_synced("tag", 1).await;
		collector.record_device_entries(device, "Laptop", 3).await;
		collector.record_device_entries(device, "Laptop", 4).await;
		collector.record_bytes_sent(100);
		collector.record_bytes_received(250);
		collector.record_last_sync_peer(device).await;
		collector.record_last_sync_model("entry").await;
		collector.set_device_online(device, false).await;
		// A device that never sent data has no metrics to update.
		collector.set_device_online(unknown, false).await;

		let snapshot = SyncMetricsSnapshot::from_metrics(collector.metrics()).await;
		let volume = &snapshot.data_volume;
		assert_eq!(volume.entries_synced["entry"], 15);
		assert_eq!(volume.entries_synced["tag"], 1);
		assert_eq!(volume.bytes_sent, 100);
		assert_eq!(volume.bytes_received, 250);
		assert!(volume.last_sync_per_peer.contains_key(&device));
		assert!(volume.last_sync_per_model.contains_key("entry"));
		let laptop = &volume.entries_by_device[&device];
		assert_eq!(laptop.device_name, "Laptop");
		assert_eq!(laptop.entries_received, 7);
		assert!(!laptop.is_online);
		assert!(!volume.entries_by_device.contains_key(&unknown));
	}

	#[tokio::test]
	async fn performance_metrics_reach_the_snapshot() {
		let collector = SyncMetricsCollector::new();
		let peer = Uuid::new_v4();

		collector.record_broadcast_latency(10);
		collector.record_broadcast_latency(30);
		collector.record_apply_latency(7);
		collector.record_backfill_request_latency(100);
		collector.record_db_query_duration(4);
		collector.record_db_query_duration(6);
		collector.update_state_watermark(1_700_000_000);
		collector.update_shared_watermark("hlc-42").await;
		collector.update_watermark_lag(peer, 1_500).await;
		collector.update_watermark_lag(peer, 900).await;
		collector.update_hlc_drift(-25);
		collector.update_hlc_counter_max(12);

		let snapshot = SyncMetricsSnapshot::from_metrics(collector.metrics()).await;
		let perf = &snapshot.performance;
		assert_eq!(perf.broadcast_latency.count, 2);
		assert_eq!(perf.broadcast_latency.min_ms, 10);
		assert_eq!(perf.broadcast_latency.max_ms, 30);
		assert!((perf.broadcast_latency.avg_ms - 20.0).abs() < f64::EPSILON);
		assert_eq!(perf.apply_latency.count, 1);
		assert_eq!(perf.backfill_request_latency.max_ms, 100);
		assert_eq!(perf.db_query_duration.count, 2);
		assert_eq!(perf.db_query_count, 2);
		assert_eq!(perf.state_watermark.timestamp(), 1_700_000_000);
		assert_eq!(perf.shared_watermark, "hlc-42");
		assert_eq!(perf.watermark_lag_ms[&peer], 900);
		assert_eq!(perf.hlc_physical_drift_ms, -25);
		assert_eq!(perf.hlc_counter_max, 12);
	}

	#[tokio::test]
	async fn errors_are_counted_by_type_and_trimmed() {
		let collector = SyncMetricsCollector::new().with_history_size(2);
		for error_type in ["network", "database", "apply", "validation", "other"] {
			collector
				.record_error(ErrorEvent::new(error_type.into(), "boom".into()))
				.await;
		}
		collector.record_conflict_detected();
		collector.record_conflict_detected();
		collector.record_conflict_resolved_by_hlc();

		let snapshot = SyncMetricsSnapshot::from_metrics(collector.metrics()).await;
		let errors = &snapshot.errors;
		assert_eq!(errors.total_errors, 5);
		assert_eq!(errors.network_errors, 1);
		assert_eq!(errors.database_errors, 1);
		assert_eq!(errors.apply_errors, 1);
		assert_eq!(errors.validation_errors, 1);
		assert_eq!(errors.conflicts_detected, 2);
		assert_eq!(errors.conflicts_resolved_by_hlc, 1);
		let kept: Vec<_> = errors
			.recent_errors
			.iter()
			.map(|error| error.error_type.as_str())
			.collect();
		assert_eq!(kept, ["validation", "other"]);
	}

	#[tokio::test]
	async fn peer_rtt_can_be_recorded_listed_and_removed() {
		let collector = SyncMetricsCollector::new();
		let peer = Uuid::new_v4();
		assert_eq!(collector.get_peer_rtt(&peer).await, None);

		collector.record_peer_rtt(peer, 12.5).await;
		collector.record_peer_rtt(peer, 8.0).await;
		assert_eq!(collector.get_peer_rtt(&peer).await, Some(8.0));
		assert_eq!(collector.get_all_peer_rtts().await.len(), 1);

		collector.remove_peer_rtt(&peer).await;
		assert_eq!(collector.get_peer_rtt(&peer).await, None);
		assert!(collector.get_all_peer_rtts().await.is_empty());
	}

	#[test]
	fn histogram_reports_zero_until_a_value_is_recorded() {
		let histogram = HistogramMetric::new();
		assert_eq!(histogram.count(), 0);
		assert_eq!(histogram.min(), 0);
		assert_eq!(histogram.max(), 0);
		assert_eq!(histogram.avg(), 0.0);

		histogram.record(50);
		histogram.record(5);
		histogram.record(20);
		assert_eq!(histogram.count(), 3);
		assert_eq!(histogram.min(), 5);
		assert_eq!(histogram.max(), 50);
		assert!((histogram.avg() - 25.0).abs() < f64::EPSILON);
	}

	#[test]
	fn error_event_builders_set_model_and_device() {
		let device = Uuid::new_v4();
		let event = ErrorEvent::new("apply".into(), "bad row".into())
			.with_model_type("entry".into())
			.with_device_id(device);
		assert_eq!(event.model_type.as_deref(), Some("entry"));
		assert_eq!(event.device_id, Some(device));
		assert_eq!(event.message, "bad row");
	}
}
