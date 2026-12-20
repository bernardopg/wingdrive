//! # Directory transfer lanes
//!
//! A FIFO permit pool per volume keeps competing folder jobs fair. Acquire
//! both endpoints in fingerprint order so opposite transfers cannot deadlock.

use std::{
	collections::HashMap,
	sync::{Arc, LazyLock, Mutex, Weak},
};
use tokio::sync::Semaphore;

static LANES: LazyLock<Mutex<HashMap<String, Weak<Semaphore>>>> = LazyLock::new(Mutex::default);

pub(super) fn workers() -> usize {
	#[cfg(debug_assertions)]
	if let Some(limit @ (1 | 2 | 4)) = std::env::var("WINGDRIVE_COPY_WORKERS")
		.ok()
		.and_then(|s| s.parse::<usize>().ok())
	{
		return limit;
	}
	2
}

pub(super) fn pools(mut keys: Vec<String>) -> Vec<Arc<Semaphore>> {
	keys.sort_unstable();
	keys.dedup();
	let mut lanes = LANES.lock().unwrap();
	lanes.retain(|_, pool| pool.strong_count() > 0);
	keys.into_iter()
		.map(|key| {
			let slot = lanes.entry(key).or_default();
			slot.upgrade().unwrap_or_else(|| {
				let pool = Arc::new(Semaphore::new(workers()));
				*slot = Arc::downgrade(&pool);
				pool
			})
		})
		.collect()
}

#[cfg(test)]
mod tests {
	use super::*;

	#[tokio::test]
	async fn a_queued_job_gets_the_next_permit_before_the_current_job_requeues() {
		let pool = pools(vec!["fifo".into()]).pop().unwrap();
		let all = pool.acquire_many(workers() as u32).await.unwrap();
		let waiting = pool.acquire();
		let later = pool.acquire_many(workers() as u32);
		tokio::pin!(waiting, later);
		assert!(futures::poll!(&mut waiting).is_pending());
		assert!(futures::poll!(&mut later).is_pending());
		drop(all);
		let first = waiting.await.unwrap();
		assert!(futures::poll!(&mut later).is_pending());
		drop(first);
		assert!(later.await.is_ok());
	}

	#[tokio::test]
	async fn reverse_routes_share_limits_and_unrelated_volumes_progress() {
		let first = pools(vec!["a".into(), "b".into(), "a".into()]);
		let reverse = pools(vec!["b".into(), "a".into()]);
		assert_eq!(first.len(), 2);
		assert!(Arc::ptr_eq(&first[0], &reverse[0]));
		let held = first[0].acquire_many(workers() as u32).await.unwrap();
		assert!(reverse[0].try_acquire().is_err());
		assert!(pools(vec!["c".into()])[0].try_acquire().is_ok());
		drop(held);
		assert_eq!(reverse[0].available_permits(), workers());
	}
}
