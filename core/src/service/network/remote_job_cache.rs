//! Cache for remote device job states

use crate::infra::job::{generic_progress::GenericProgress, output::JobOutput, types::JobStatus};
use crate::service::network::protocol::job_activity::RemoteJobEvent;
use ::time::Duration;
use serde::{Deserialize, Serialize};
use specta::Type;
use std::collections::HashMap;
use std::sync::Arc;
use tokio::sync::RwLock;
use uuid::Uuid;

/// Cache for remote device job states
pub struct RemoteJobCache {
	/// Map of device_id → job_id → job state
	jobs: Arc<RwLock<HashMap<Uuid, HashMap<String, RemoteJobState>>>>,

	/// Last update timestamp per device
	last_update: Arc<RwLock<HashMap<Uuid, crate::timestamp::Timestamp>>>,
}

/// State of a job running on a remote device
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct RemoteJobState {
	pub job_id: String,
	pub job_type: String,
	pub library_id: Uuid,
	pub device_id: Uuid,
	pub device_name: String,
	pub status: JobStatus,
	pub progress: Option<f64>,
	pub message: Option<String>,
	pub generic_progress: Option<GenericProgress>,
	pub started_at: Option<crate::timestamp::Timestamp>,
	pub completed_at: Option<crate::timestamp::Timestamp>,
	pub error: Option<String>,
}

impl RemoteJobCache {
	pub fn new() -> Self {
		Self {
			jobs: Arc::new(RwLock::new(HashMap::new())),
			last_update: Arc::new(RwLock::new(HashMap::new())),
		}
	}

	/// Update cache with a remote job event
	pub async fn handle_event(
		&self,
		device_id: Uuid,
		device_name: String,
		library_id: Uuid,
		event: RemoteJobEvent,
	) {
		let mut jobs = self.jobs.write().await;
		let device_jobs = jobs.entry(device_id).or_insert_with(HashMap::new);

		match event {
			RemoteJobEvent::JobQueued {
				job_id,
				job_type,
				timestamp,
			} => {
				device_jobs.insert(
					job_id.clone(),
					RemoteJobState {
						job_id,
						job_type,
						library_id,
						device_id,
						device_name,
						status: JobStatus::Queued,
						progress: None,
						message: None,
						generic_progress: None,
						started_at: Some(timestamp),
						completed_at: None,
						error: None,
					},
				);
			}

			// Started and progress events build the row when it is missing:
			// nothing emits a queued event today, and a subscription opened
			// mid-run never saw one anyway.
			RemoteJobEvent::JobStarted {
				job_id,
				job_type,
				timestamp,
			} => {
				let job = device_jobs
					.entry(job_id.clone())
					.or_insert_with(|| RemoteJobState {
						job_id,
						job_type,
						library_id,
						device_id,
						device_name,
						status: JobStatus::Running,
						progress: None,
						message: None,
						generic_progress: None,
						started_at: None,
						completed_at: None,
						error: None,
					});
				job.status = JobStatus::Running;
				job.started_at = Some(timestamp);
			}

			RemoteJobEvent::JobProgress {
				job_id,
				job_type,
				progress,
				message,
				generic_progress,
				timestamp,
			} => {
				let job = device_jobs
					.entry(job_id.clone())
					.or_insert_with(|| RemoteJobState {
						job_id,
						job_type,
						library_id,
						device_id,
						device_name,
						status: JobStatus::Running,
						progress: None,
						message: None,
						generic_progress: None,
						started_at: Some(timestamp),
						completed_at: None,
						error: None,
					});
				job.progress = Some(progress);
				job.message = message;
				job.generic_progress = generic_progress;
			}

			RemoteJobEvent::JobCompleted {
				job_id, timestamp, ..
			} => {
				if let Some(job) = device_jobs.get_mut(&job_id) {
					job.status = JobStatus::Completed;
					job.completed_at = Some(timestamp);
					job.progress = Some(100.0);
				}
			}

			RemoteJobEvent::JobFailed {
				job_id,
				error,
				timestamp,
				..
			} => {
				if let Some(job) = device_jobs.get_mut(&job_id) {
					job.status = JobStatus::Failed;
					job.error = Some(error);
					job.completed_at = Some(timestamp);
				}
			}

			RemoteJobEvent::JobCancelled {
				job_id, timestamp, ..
			} => {
				if let Some(job) = device_jobs.get_mut(&job_id) {
					job.status = JobStatus::Cancelled;
					job.completed_at = Some(timestamp);
				}
			}

			RemoteJobEvent::JobPaused { job_id, .. } => {
				if let Some(job) = device_jobs.get_mut(&job_id) {
					job.status = JobStatus::Paused;
				}
			}

			RemoteJobEvent::JobResumed { job_id, .. } => {
				if let Some(job) = device_jobs.get_mut(&job_id) {
					job.status = JobStatus::Running;
				}
			}
		}

		self.last_update
			.write()
			.await
			.insert(device_id, crate::timestamp::Timestamp::now());
	}

	/// Get all active jobs for a device
	pub async fn get_device_jobs(&self, device_id: Uuid) -> Vec<RemoteJobState> {
		let jobs = self.jobs.read().await;
		jobs.get(&device_id)
			.map(|device_jobs| {
				device_jobs
					.values()
					.filter(|job| job.status.is_active())
					.cloned()
					.collect()
			})
			.unwrap_or_default()
	}

	/// Get all active jobs across all devices
	pub async fn get_all_active_jobs(&self) -> HashMap<Uuid, Vec<RemoteJobState>> {
		let jobs = self.jobs.read().await;
		jobs.iter()
			.map(|(device_id, device_jobs)| {
				let active: Vec<RemoteJobState> = device_jobs
					.values()
					.filter(|job| job.status.is_active())
					.cloned()
					.collect();
				(*device_id, active)
			})
			.filter(|(_, jobs)| !jobs.is_empty())
			.collect()
	}

	/// Clean up completed jobs older than threshold
	pub async fn cleanup_old_jobs(&self, max_age: Duration) {
		let now = crate::timestamp::Timestamp::now();
		let mut jobs = self.jobs.write().await;

		for device_jobs in jobs.values_mut() {
			device_jobs.retain(|_, job| {
				if job.status.is_terminal() {
					if let Some(completed_at) = job.completed_at {
						let age = now.signed_duration_since(completed_at);
						return age.whole_seconds() < max_age.whole_seconds();
					}
				}
				true
			});
		}
	}

	/// Remove all jobs for a specific device (on disconnect)
	pub async fn remove_device_jobs(&self, device_id: Uuid) {
		self.jobs.write().await.remove(&device_id);
		self.last_update.write().await.remove(&device_id);
	}
}

impl Default for RemoteJobCache {
	fn default() -> Self {
		Self::new()
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	fn now() -> crate::timestamp::Timestamp {
		crate::timestamp::Timestamp::now()
	}

	async fn send(cache: &RemoteJobCache, device: Uuid, library: Uuid, event: RemoteJobEvent) {
		cache
			.handle_event(device, "Laptop".to_string(), library, event)
			.await;
	}

	#[tokio::test]
	async fn job_events_drive_the_cached_state() {
		let cache = RemoteJobCache::default();
		let device = Uuid::new_v4();
		let library = Uuid::new_v4();

		send(
			&cache,
			device,
			library,
			RemoteJobEvent::JobQueued {
				job_id: "index".into(),
				job_type: "indexer".into(),
				timestamp: now(),
			},
		)
		.await;
		// A queued job is not active yet.
		assert!(cache.get_device_jobs(device).await.is_empty());

		send(
			&cache,
			device,
			library,
			RemoteJobEvent::JobStarted {
				job_id: "index".into(),
				job_type: "indexer".into(),
				timestamp: now(),
			},
		)
		.await;
		send(
			&cache,
			device,
			library,
			RemoteJobEvent::JobProgress {
				job_id: "index".into(),
				job_type: "indexer".into(),
				progress: 0.4,
				message: Some("walking".into()),
				generic_progress: None,
				timestamp: now(),
			},
		)
		.await;
		let jobs = cache.get_device_jobs(device).await;
		assert_eq!(jobs.len(), 1);
		assert_eq!(jobs[0].status, JobStatus::Running);
		assert_eq!(jobs[0].progress, Some(0.4));
		assert_eq!(jobs[0].message.as_deref(), Some("walking"));
		assert_eq!(jobs[0].device_name, "Laptop");
		assert_eq!(jobs[0].library_id, library);

		send(
			&cache,
			device,
			library,
			RemoteJobEvent::JobPaused {
				job_id: "index".into(),
				timestamp: now(),
			},
		)
		.await;
		assert_eq!(
			cache.get_device_jobs(device).await[0].status,
			JobStatus::Paused
		);
		send(
			&cache,
			device,
			library,
			RemoteJobEvent::JobResumed {
				job_id: "index".into(),
				timestamp: now(),
			},
		)
		.await;
		assert_eq!(
			cache.get_device_jobs(device).await[0].status,
			JobStatus::Running
		);

		send(
			&cache,
			device,
			library,
			RemoteJobEvent::JobCompleted {
				job_id: "index".into(),
				job_type: "indexer".into(),
				output: JobOutput::Success,
				timestamp: now(),
			},
		)
		.await;
		assert!(cache.get_device_jobs(device).await.is_empty());
		let stored = cache.jobs.read().await[&device]["index"].clone();
		assert_eq!(stored.status, JobStatus::Completed);
		assert_eq!(stored.progress, Some(100.0));
		assert!(stored.completed_at.is_some());
	}

	#[tokio::test]
	async fn progress_for_an_unseen_job_creates_it_and_terminal_events_need_a_known_job() {
		let cache = RemoteJobCache::new();
		let device = Uuid::new_v4();
		let library = Uuid::new_v4();

		// Events about jobs the cache never saw do not invent them.
		for event in [
			RemoteJobEvent::JobFailed {
				job_id: "ghost".into(),
				job_type: "copy".into(),
				error: "gone".into(),
				timestamp: now(),
			},
			RemoteJobEvent::JobCancelled {
				job_id: "ghost".into(),
				job_type: "copy".into(),
				timestamp: now(),
			},
			RemoteJobEvent::JobPaused {
				job_id: "ghost".into(),
				timestamp: now(),
			},
			RemoteJobEvent::JobResumed {
				job_id: "ghost".into(),
				timestamp: now(),
			},
			RemoteJobEvent::JobCompleted {
				job_id: "ghost".into(),
				job_type: "copy".into(),
				output: JobOutput::Success,
				timestamp: now(),
			},
		] {
			send(&cache, device, library, event).await;
		}
		assert!(cache.jobs.read().await[&device].is_empty());
		assert!(cache.last_update.read().await.contains_key(&device));

		// Progress mid-run, without a start event, still shows the job.
		send(
			&cache,
			device,
			library,
			RemoteJobEvent::JobProgress {
				job_id: "copy".into(),
				job_type: "copy".into(),
				progress: 0.9,
				message: None,
				generic_progress: None,
				timestamp: now(),
			},
		)
		.await;
		let all = cache.get_all_active_jobs().await;
		assert_eq!(all.len(), 1);
		assert_eq!(all[&device][0].job_type, "copy");

		send(
			&cache,
			device,
			library,
			RemoteJobEvent::JobFailed {
				job_id: "copy".into(),
				job_type: "copy".into(),
				error: "disk full".into(),
				timestamp: now(),
			},
		)
		.await;
		assert!(cache.get_all_active_jobs().await.is_empty());
		let failed = cache.jobs.read().await[&device]["copy"].clone();
		assert_eq!(failed.status, JobStatus::Failed);
		assert_eq!(failed.error.as_deref(), Some("disk full"));
	}

	#[tokio::test]
	async fn cleanup_drops_old_finished_jobs_and_disconnects_drop_the_device() {
		let cache = RemoteJobCache::new();
		let device = Uuid::new_v4();
		let library = Uuid::new_v4();
		for job in ["old", "recent", "running"] {
			send(
				&cache,
				device,
				library,
				RemoteJobEvent::JobStarted {
					job_id: job.into(),
					job_type: "indexer".into(),
					timestamp: now(),
				},
			)
			.await;
		}
		send(
			&cache,
			device,
			library,
			RemoteJobEvent::JobCancelled {
				job_id: "old".into(),
				job_type: "indexer".into(),
				timestamp: now() - Duration::hours(2),
			},
		)
		.await;
		send(
			&cache,
			device,
			library,
			RemoteJobEvent::JobCancelled {
				job_id: "recent".into(),
				job_type: "indexer".into(),
				timestamp: now(),
			},
		)
		.await;
		assert_eq!(
			cache.jobs.read().await[&device]["old"].status,
			JobStatus::Cancelled
		);

		cache.cleanup_old_jobs(Duration::hours(1)).await;
		let mut kept: Vec<_> = cache.jobs.read().await[&device].keys().cloned().collect();
		kept.sort();
		assert_eq!(kept, ["recent", "running"]);

		cache.remove_device_jobs(device).await;
		assert!(cache.get_device_jobs(device).await.is_empty());
		assert!(!cache.last_update.read().await.contains_key(&device));
	}
}
