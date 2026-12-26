//! # Job Control
//!
//! Connects the thread that runs a guest with the async job that supervises it. The guest
//! leaves its reports here, and the job collects them at a fixed pace. A guest that reports
//! in a tight loop therefore costs the daemon no more than one that reports now and then.

use std::sync::{
	atomic::{AtomicU8, Ordering},
	Mutex, MutexGuard, PoisonError,
};

use wing_task_system::InterruptionKind;

/// Log lines kept between two collections. More than this is a flood, not a log.
const MAX_LINES: usize = 200;

const RUN: u8 = 0;
const PAUSE: u8 = 1;
const CANCEL: u8 = 2;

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
	pub dropped_lines: usize,
	/// Why the guest says that it failed.
	pub failure: Option<String>,
}

#[derive(Default)]
pub(super) struct JobControl {
	stop: AtomicU8,
	report: Mutex<JobReport>,
}

impl JobControl {
	pub(super) fn request_stop(&self, kind: InterruptionKind) {
		let stop = match kind {
			InterruptionKind::Pause => PAUSE,
			InterruptionKind::Cancel => CANCEL,
		};
		self.stop.store(stop, Ordering::Release);
	}

	/// The answer to `job_check_interrupt`: 0 to go on, 1 for a pause, 2 for a cancel.
	pub(super) fn stop_code(&self) -> i32 {
		self.stop.load(Ordering::Acquire).into()
	}

	pub(super) fn stop_requested(&self) -> bool {
		self.stop_code() != i32::from(RUN)
	}

	pub(super) fn report(&self) -> MutexGuard<'_, JobReport> {
		self.report.lock().unwrap_or_else(PoisonError::into_inner)
	}

	pub(super) fn log(&self, level: LogLevel, message: String) {
		let mut report = self.report();
		if report.lines.len() < MAX_LINES {
			report.lines.push((level, message));
		} else {
			report.dropped_lines += 1;
		}
	}

	pub(super) fn take_report(&self) -> JobReport {
		std::mem::take(&mut *self.report())
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn a_flood_of_lines_is_counted_and_not_kept() {
		let control = JobControl::default();
		for line in 0..MAX_LINES + 3 {
			control.log(LogLevel::Info, line.to_string());
		}
		let report = control.take_report();
		assert_eq!(report.lines.len(), MAX_LINES);
		assert_eq!(report.dropped_lines, 3);
		assert!(control.take_report().lines.is_empty());
	}

	#[test]
	fn the_guest_can_tell_a_pause_from_a_cancel() {
		let control = JobControl::default();
		assert!(!control.stop_requested());
		control.request_stop(InterruptionKind::Pause);
		assert_eq!(control.stop_code(), 1);
		control.request_stop(InterruptionKind::Cancel);
		assert_eq!(control.stop_code(), 2);
		assert!(control.stop_requested());
	}
}
