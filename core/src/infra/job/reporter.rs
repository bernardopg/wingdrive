//! # Progress Reporter
//!
//! Carries the progress of one job to its handles, to the clients and to its row. A job may
//! report in a tight loop, and every client redraws for each event, so events are limited to
//! one per `EVENT_INTERVAL`. The first report is sent at once, and none is lost for good: a
//! report that comes too early waits for its turn, and a newer one replaces it. `flush` sends
//! what waits, which the life cycle does before each event that says that the job stopped.

use std::{sync::Arc, time::Duration};

use tokio::{
	sync::{broadcast, mpsc, oneshot},
	time::Instant,
};
use tracing::debug;
use uuid::Uuid;

use super::{
	database::JobDb,
	generic_progress::{GenericProgress, ToGenericProgress},
	progress::Progress,
	types::JobId,
};
use crate::infra::event::{Event, EventBus};

/// The shortest time between two progress events of a job, except for the last one.
const EVENT_INTERVAL: Duration = Duration::from_millis(100);
/// The shortest time between two writes of the progress to the row of a job.
const ROW_INTERVAL: Duration = Duration::from_secs(2);

/// Where the progress of a job goes.
pub(super) struct Destination {
	pub id: JobId,
	pub name: String,
	pub device_id: Uuid,
	/// `None` for a job without a row.
	pub db: Option<Arc<JobDb>>,
	/// `None` for a job that clients do not hear of.
	pub events: Option<Arc<EventBus>>,
	pub handles: broadcast::Sender<Progress>,
}

impl Destination {
	fn emit(&self, progress: &Progress) {
		if let Some(events) = &self.events {
			events.emit(Event::JobProgress {
				job_id: self.id.to_string(),
				job_type: self.name.clone(),
				device_id: self.device_id,
				progress: progress.as_percentage().unwrap_or(0.0) as f64,
				message: Some(progress.to_string()),
				generic_progress: generic_progress(progress),
			});
		}
	}

	async fn store(&self, progress: &Progress) {
		if let Some(db) = &self.db {
			if let Err(e) = db.update_progress(self.id, progress).await {
				debug!(job = %self.id, "Failed to store job progress: {e}");
			}
		}
	}
}

/// The phase and the message that clients show, when the progress has them.
fn generic_progress(progress: &Progress) -> Option<GenericProgress> {
	match progress {
		Progress::Generic(generic) => Some(generic.clone()),
		Progress::Structured(value) => {
			serde_json::from_value::<crate::ops::files::copy::CopyProgress>(value.clone())
				.ok()
				.map(|copy| copy.to_generic_progress())
		}
		_ => None,
	}
}

/// The other end of a running reporter.
pub(super) struct ProgressReporter {
	latest: Arc<std::sync::Mutex<Option<Progress>>>,
	flushes: mpsc::UnboundedSender<oneshot::Sender<()>>,
}

impl ProgressReporter {
	/// Starts a reporter that runs until every sender of `reports` is gone.
	pub fn start(destination: Destination, reports: mpsc::UnboundedReceiver<Progress>) -> Self {
		let latest = Arc::default();
		let (flushes, flush_requests) = mpsc::unbounded_channel();
		tokio::spawn(run(
			destination,
			reports,
			flush_requests,
			Arc::clone(&latest),
		));
		Self { latest, flushes }
	}

	/// The newest report of the job.
	pub fn latest(&self) -> Option<Progress> {
		self.latest
			.lock()
			.unwrap_or_else(|e| e.into_inner())
			.clone()
	}

	/// Returns when every report that was made before this call has reached the clients.
	pub async fn flush(&self) {
		let (done, flushed) = oneshot::channel();
		// Both fail when the reporter ended, and it sends what waits before it does.
		if self.flushes.send(done).is_ok() {
			let _ = flushed.await;
		}
	}
}

async fn run(
	destination: Destination,
	mut reports: mpsc::UnboundedReceiver<Progress>,
	mut flushes: mpsc::UnboundedReceiver<oneshot::Sender<()>>,
	latest: Arc<std::sync::Mutex<Option<Progress>>>,
) {
	let mut stored_at = Instant::now();
	// When the next event may be sent.
	let mut next_event = Instant::now();
	let mut waiting: Option<Progress> = None;
	loop {
		tokio::select! {
			// A flush has to see every report that was made before it.
			biased;
			report = reports.recv() => {
				let Some(progress) = report else { break };
				*latest.lock().unwrap_or_else(|e| e.into_inner()) = Some(progress.clone());
				// Nobody has to listen.
				let _ = destination.handles.send(progress.clone());
				if stored_at.elapsed() >= ROW_INTERVAL {
					destination.store(&progress).await;
					stored_at = Instant::now();
				}
				if Instant::now() < next_event {
					waiting = Some(progress);
				} else {
					waiting = None;
					destination.emit(&progress);
					next_event = Instant::now() + EVENT_INTERVAL;
				}
			}
			Some(done) = flushes.recv() => {
				if let Some(progress) = waiting.take() {
					destination.emit(&progress);
					next_event = Instant::now() + EVENT_INTERVAL;
				}
				let _ = done.send(());
			}
			() = tokio::time::sleep_until(next_event), if waiting.is_some() => {
				if let Some(progress) = waiting.take() {
					destination.emit(&progress);
					next_event = Instant::now() + EVENT_INTERVAL;
				}
			}
		}
	}
	if let Some(progress) = waiting {
		destination.emit(&progress);
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	fn reporter() -> (
		ProgressReporter,
		mpsc::UnboundedSender<Progress>,
		crate::infra::event::EventSubscriber,
	) {
		let events = Arc::new(EventBus::default());
		let heard = events.subscribe();
		let (reports, received) = mpsc::unbounded_channel();
		let reporter = ProgressReporter::start(
			Destination {
				id: JobId::new(),
				name: "test".into(),
				device_id: Uuid::nil(),
				db: None,
				events: Some(events),
				handles: broadcast::channel(1).0,
			},
			received,
		);
		(reporter, reports, heard)
	}

	async fn next(events: &mut crate::infra::event::EventSubscriber) -> (f64, Instant) {
		match events.recv().await.unwrap() {
			Event::JobProgress { progress, .. } => ((progress * 100.0).round(), Instant::now()),
			other => panic!("unexpected event {other:?}"),
		}
	}

	#[tokio::test(start_paused = true)]
	async fn sends_the_first_report_at_once_and_the_newest_of_each_interval() {
		let (_reporter, reports, mut events) = reporter();
		let start = Instant::now();
		reports.send(Progress::percentage(0.01)).unwrap();
		assert_eq!(next(&mut events).await, (1.0, start));
		for percent in 2..=30 {
			tokio::time::sleep(Duration::from_millis(10)).await;
			reports
				.send(Progress::percentage(percent as f32 / 100.0))
				.unwrap();
		}
		// The job goes quiet at 30 %, and that report still arrives.
		let mut last = 0.0;
		let mut count = 1;
		while last < 30.0 {
			(last, _) = next(&mut events).await;
			count += 1;
		}
		assert_eq!(count, 4, "at 0, 100, 200 and 300 ms");
		assert!(events.try_recv().is_err(), "a report was sent twice");
	}

	#[tokio::test(start_paused = true)]
	async fn a_flush_sends_what_waits_and_nothing_twice() {
		let (reporter, reports, mut events) = reporter();
		assert!(reporter.latest().is_none());
		for percent in [10, 20, 30] {
			reports
				.send(Progress::percentage(percent as f32 / 100.0))
				.unwrap();
		}
		let start = Instant::now();
		reporter.flush().await;
		reporter.flush().await;
		assert_eq!(Instant::now(), start, "a flush does not wait for its turn");
		assert_eq!(next(&mut events).await.0, 10.0);
		assert_eq!(next(&mut events).await.0, 30.0);
		assert!(events.try_recv().is_err());
		assert_eq!(reporter.latest().unwrap().as_percentage(), Some(0.3));

		// A job that is gone takes its reporter with it, after the last report.
		reports.send(Progress::percentage(0.4)).unwrap();
		drop(reports);
		reporter.flush().await;
		assert_eq!(next(&mut events).await.0, 40.0);
	}
}
