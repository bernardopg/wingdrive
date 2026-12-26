//! # Job Control
//!
//! Connects the thread that runs a guest with the async job that supervises it. The guest
//! leaves its reports here, and the job collects them at a fixed pace. A guest that reports
//! in a tight loop therefore costs the daemon no more than one that reports now and then.

use std::{
	sync::{Mutex, MutexGuard, PoisonError},
	time::{Duration, Instant},
};

use wing_task_system::InterruptionKind;

pub(super) enum LogLevel {
	Debug,
	Info,
	Warning,
	Error,
}

/// What the guest reported since the last collection.
#[derive(Default)]
pub(super) struct JobReport {
	/// The newest progress. Older ones are replaced, because nobody would see them.
	pub progress: Option<(f32, String)>,
	/// The newest checkpoint, as JSON.
	pub state: Option<String>,
	pub items: u64,
	pub bytes: u64,
	pub lines: Vec<(LogLevel, String)>,
	/// Lines over the log rate of the guest.
	pub dropped_lines: usize,
	/// Why the guest says that it failed.
	pub failure: Option<String>,
}

#[derive(Default)]
pub(super) struct JobControl {
	stop: Mutex<Option<(InterruptionKind, Instant)>>,
	report: Mutex<JobReport>,
}

impl JobControl {
	pub(super) fn request_stop(&self, kind: InterruptionKind) {
		*self.stop.lock().unwrap_or_else(PoisonError::into_inner) = Some((kind, Instant::now()));
	}

	/// The answer to `job_check_interrupt`: 0 to go on, 1 for a pause, 2 for a cancel.
	pub(super) fn stop_code(&self) -> i32 {
		match self.stop() {
			None => 0,
			Some((InterruptionKind::Pause, _)) => 1,
			Some((InterruptionKind::Cancel, _)) => 2,
		}
	}

	/// How long ago the guest was asked to stop.
	pub(super) fn stopping_for(&self) -> Option<Duration> {
		self.stop().map(|(_, since)| since.elapsed())
	}

	fn stop(&self) -> Option<(InterruptionKind, Instant)> {
		*self.stop.lock().unwrap_or_else(PoisonError::into_inner)
	}

	pub(super) fn report(&self) -> MutexGuard<'_, JobReport> {
		self.report.lock().unwrap_or_else(PoisonError::into_inner)
	}

	pub(super) fn take_report(&self) -> JobReport {
		std::mem::take(&mut *self.report())
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn the_guest_can_tell_a_pause_from_a_cancel() {
		let control = JobControl::default();
		assert_eq!(control.stop_code(), 0);
		assert!(control.stopping_for().is_none());
		control.request_stop(InterruptionKind::Pause);
		assert_eq!(control.stop_code(), 1);
		control.request_stop(InterruptionKind::Cancel);
		assert_eq!(control.stop_code(), 2);
		assert!(control.stopping_for().is_some());
	}
}
