//! # Owners of recent jobs
//!
//! Job events carry a job ID and no library. Paired devices receive those
//! events with file names and paths in them, so the network layer has to ask
//! the library a job works for before it forwards anything about it. The gate
//! keeps answering after the library closes, when its last jobs stop.
//!
//! Only the most recent jobs are remembered. A job that is not in here has no
//! known owner, and callers must treat it as one they may not share.

use std::{
	collections::{HashMap, VecDeque},
	sync::Mutex,
};

use crate::library::SharingGate;

/// Far more jobs than run at once, at about 100 bytes each.
const REMEMBERED: usize = 4096;

#[derive(Default)]
pub struct JobOwners(Mutex<Recent>);

#[derive(Default)]
struct Recent {
	gates: HashMap<String, SharingGate>,
	order: VecDeque<String>,
}

impl JobOwners {
	pub fn record(&self, job_id: impl ToString, gate: SharingGate) {
		let job_id = job_id.to_string();
		let mut recent = self.0.lock().unwrap_or_else(|e| e.into_inner());
		// A resumed job keeps its ID and moves to the end of the queue.
		if recent.gates.insert(job_id.clone(), gate).is_some() {
			recent.order.retain(|known| *known != job_id);
		}
		recent.order.push_back(job_id);
		if recent.order.len() > REMEMBERED {
			if let Some(oldest) = recent.order.pop_front() {
				recent.gates.remove(&oldest);
			}
		}
	}

	pub fn gate_of(&self, job_id: &str) -> Option<SharingGate> {
		let recent = self.0.lock().unwrap_or_else(|e| e.into_inner());
		recent.gates.get(job_id).cloned()
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn remembers_a_bounded_number_of_jobs_and_keeps_resumed_ones() {
		let owners = JobOwners::default();
		let gate = SharingGate::for_tests(true, None);
		owners.record("resumed", gate.clone());
		for job in 0..REMEMBERED - 1 {
			owners.record(job, gate.clone());
		}
		owners.record("resumed", gate.clone());
		owners.record("one more", gate);
		assert!(owners.gate_of("resumed").is_some());
		assert!(owners.gate_of("one more").is_some());
		assert!(owners.gate_of("0").is_none());
		assert!(owners.gate_of("1").is_some());
		assert!(owners.gate_of("never ran").is_none());
	}
}
