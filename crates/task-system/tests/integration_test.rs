use wing_task_system::{TaskHandle, TaskOutput, TaskStatus, TaskSystem};

use std::{collections::VecDeque, time::Duration};

use futures_concurrency::future::Join;
use rand::RngExt;
use tempfile::tempdir;
use tracing::info;
use tracing_test::traced_test;

mod common;

use common::{
	actors::SampleActor,
	tasks::{
		BogusTask, BrokenTask, NeverTask, PauseOnceTask, ReadyTask, SampleError, SlowPauseTask,
		WaitSignalTask,
	},
};

use crate::common::jobs::SampleJob;

#[tokio::test]
#[traced_test]
async fn test_actor() {
	let data_dir = tempdir().unwrap();

	let system = TaskSystem::new();

	let (actor, mut actor_idle_rx) =
		SampleActor::new(data_dir.path(), "test".to_string(), system.get_dispatcher()).await;

	let mut rng = rand::rng();

	for i in 0..=250 {
		if rng.random_bool(0.1) {
			info!("dispatching priority task {i}");
			actor
				.process_with_priority(Duration::from_millis(rng.random_range(50..150)))
				.await;
		} else {
			info!("dispatching task {i}");
			actor
				.process(Duration::from_millis(rng.random_range(200..500)))
				.await;
		}
	}

	info!("all tasks dispatched, now we wait a bit...");

	actor_idle_rx.recv().await.unwrap();

	system.shutdown().await;

	info!("done");
}

#[tokio::test]
#[traced_test]
async fn shutdown_test() {
	let system = TaskSystem::new();

	let handle = system.dispatch(NeverTask::default()).await.unwrap();

	system.shutdown().await;

	assert!(matches!(handle.await, Ok(TaskStatus::Shutdown(_))));
}

#[tokio::test]
#[traced_test]
async fn cancel_test() {
	let system = TaskSystem::new();

	let handle = system.dispatch(NeverTask::default()).await.unwrap();

	info!("issuing cancel");
	handle.cancel().await.unwrap();

	assert!(matches!(handle.await, Ok(TaskStatus::Canceled)));

	system.shutdown().await;
}

#[tokio::test]
#[traced_test]
async fn done_test() {
	let system = TaskSystem::new();

	let handle = system.dispatch(ReadyTask::default()).await.unwrap();

	assert!(matches!(
		handle.await,
		Ok(TaskStatus::Done((_task_id, TaskOutput::Empty)))
	));

	system.shutdown().await;
}

#[tokio::test]
#[traced_test]
async fn abort_test() {
	let system = TaskSystem::new();

	let (task, began_rx) = BrokenTask::new();

	let handle = system.dispatch(task).await.unwrap();

	began_rx.await.unwrap();

	handle.force_abortion().await.unwrap();

	assert!(matches!(handle.await, Ok(TaskStatus::ForcedAbortion)));

	system.shutdown().await;
}

#[tokio::test]
#[traced_test]
async fn error_test() {
	let system = TaskSystem::new();

	let handle = system.dispatch(BogusTask::default()).await.unwrap();

	assert!(matches!(
		handle.await,
		Ok(TaskStatus::Error(SampleError::SampleError))
	));

	system.shutdown().await;
}

#[tokio::test]
#[traced_test]
async fn pause_test() {
	let system = TaskSystem::new();

	let (task, began_rx) = PauseOnceTask::new();

	let handle = system.dispatch(task).await.unwrap();

	info!("Task dispatched, now we wait for it to begin...");

	began_rx.await.unwrap();

	handle.pause().await.unwrap();

	info!("Paused task, now we resume it...");

	handle.resume().await.unwrap();

	info!("Resumed task, now we wait for it to complete...");

	assert!(matches!(
		handle.await,
		Ok(TaskStatus::Done((_task_id, TaskOutput::Empty)))
	));

	system.shutdown().await;
}

// A global subscriber set here made every `traced_test` that ran later panic.
#[test]
#[traced_test]
fn many_pauses_test() {
	std::thread::spawn(|| {
		tokio::runtime::Builder::new_multi_thread()
			.enable_all()
			.build()
			.unwrap()
			.block_on(async move {
				let system = TaskSystem::<SampleError>::new();

				let (tasks, signalers) = (0..50)
					.map(|_| WaitSignalTask::new())
					.unzip::<_, _, Vec<_>, Vec<_>>();

				info!(total_tasks = %tasks.len());

				let handles = system.dispatch_many(tasks).await.unwrap();

				info!("all tasks dispatched");

				for i in 1..=20 {
					handles
						.iter()
						.map(TaskHandle::pause)
						.collect::<Vec<_>>()
						.join()
						.await;

					info!(%i, "all tasks paused");

					handles
						.iter()
						.map(TaskHandle::resume)
						.collect::<Vec<_>>()
						.join()
						.await;

					info!(%i, "all tasks resumed");
				}

				signalers
					.into_iter()
					.enumerate()
					.map(|(task_idx, signal_tx)| async move {
						signal_tx.send(()).await.unwrap_or_else(|e| {
							panic!("failed to send signal for task {task_idx}: {e:#?}")
						})
					})
					.collect::<Vec<_>>()
					.join()
					.await;

				info!("all tasks signaled for completion");

				assert!(handles
					.join()
					.await
					.into_iter()
					.all(|res| matches!(res, Ok(TaskStatus::Done((_task_id, TaskOutput::Empty))))));

				info!("all tasks done");

				system.shutdown().await;
			})
	})
	.join()
	.unwrap();
}

#[tokio::test]
#[traced_test]
async fn jobs_test() {
	let system = TaskSystem::new();

	let task_dispatcher = system.get_dispatcher();

	let job = SampleJob::new(256, task_dispatcher.clone());

	job.run().await.unwrap();

	system.shutdown().await;
}

#[tokio::test]
#[traced_test]
async fn steal_test() {
	let system = TaskSystem::new();

	let workers_count = system.workers_count();

	let (pause_tasks, pause_begans) = (0..workers_count)
		.map(|_| PauseOnceTask::new())
		.unzip::<_, _, Vec<_>, Vec<_>>();

	// With this, all workers will be busy
	let mut pause_handles = VecDeque::from(system.dispatch_many(pause_tasks).await.unwrap());

	let ready_handles = system
		.dispatch_many((0..100).map(|_| ReadyTask::default()))
		.await
		.unwrap();

	pause_begans
		.into_iter()
		.map(|began_rx| async move { began_rx.await.unwrap() })
		.collect::<Vec<_>>()
		.join()
		.await;

	let first_paused_handle = pause_handles.pop_front().unwrap();

	info!("All tasks dispatched, will now release the first one, so the first worker can steal everything...");

	first_paused_handle.pause().await.unwrap();

	first_paused_handle.resume().await.unwrap();

	first_paused_handle.await.unwrap();

	ready_handles.join().await.into_iter().for_each(|res| {
		res.unwrap();
	});

	pause_handles
		.into_iter()
		.map(|handle| async move {
			handle.pause().await.unwrap();
			handle.resume().await.unwrap();
			handle.await.unwrap();
		})
		.collect::<Vec<_>>()
		.join()
		.await;

	system.shutdown().await;
}

/// The pause was acknowledged, but the task has not returned from its run yet.
#[tokio::test]
#[traced_test]
async fn resume_of_a_task_that_is_pausing_runs_it_again() {
	let system = TaskSystem::new();
	let (task, slow) = SlowPauseTask::new();
	let handle = system.dispatch(task).await.unwrap();
	let task = handle.remote_controller();
	slow.began.await.unwrap();
	task.pause().await.unwrap();
	slow.asked.await.unwrap();

	task.resume().await.unwrap();
	slow.go.send(()).unwrap();
	let done = tokio::time::timeout(Duration::from_secs(5), handle).await;
	assert!(matches!(done.unwrap(), Ok(TaskStatus::Done(_))));
	system.shutdown().await;
}

/// The task does not read the cancel any more, so the worker has to act on it.
#[tokio::test]
#[traced_test]
async fn cancel_of_a_task_that_is_pausing_ends_it() {
	let system = TaskSystem::new();
	let (task, slow) = SlowPauseTask::new();
	let handle = system.dispatch(task).await.unwrap();
	let task = handle.remote_controller();
	slow.began.await.unwrap();
	task.pause().await.unwrap();
	slow.asked.await.unwrap();

	task.resume().await.unwrap();
	let cancel = tokio::spawn(async move { task.cancel().await });
	for _ in 0..100 {
		tokio::task::yield_now().await;
	}
	slow.go.send(()).unwrap();
	let ended = tokio::time::timeout(Duration::from_secs(5), handle).await;
	assert!(matches!(ended.unwrap(), Ok(TaskStatus::Canceled)));
	cancel.await.unwrap().unwrap();
	system.shutdown().await;
}
