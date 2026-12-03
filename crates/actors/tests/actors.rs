//! Lifecycle of actors in an `ActorsCollection`.

use std::{
	fmt,
	sync::{
		atomic::{AtomicUsize, Ordering},
		Arc,
	},
	time::Duration,
};

use tokio::sync::{Mutex, Notify};
use wing_actors::{Actor, ActorsCollection, IntoActor, Stopper};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Id {
	Waiter,
	Finisher,
	Panicker,
	Ignorer,
	Stubborn,
}

impl fmt::Display for Id {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		fmt::Debug::fmt(self, f)
	}
}

/// Runs until it is told to stop.
#[derive(Default)]
struct Waiter {
	runs: Arc<AtomicUsize>,
}

impl Actor<Id> for Waiter {
	const IDENTIFIER: Id = Id::Waiter;

	async fn run(&mut self, stop: Stopper) {
		self.runs.fetch_add(1, Ordering::SeqCst);
		(&stop).await;
	}
}

/// Returns as soon as it starts.
#[derive(Default)]
struct Finisher {
	runs: Arc<AtomicUsize>,
}

impl Actor<Id> for Finisher {
	const IDENTIFIER: Id = Id::Finisher;

	async fn run(&mut self, _stop: Stopper) {
		self.runs.fetch_add(1, Ordering::SeqCst);
	}
}

struct Panicker;

impl Actor<Id> for Panicker {
	const IDENTIFIER: Id = Id::Panicker;

	async fn run(&mut self, _stop: Stopper) {
		panic!("actor failure under test");
	}
}

/// Records whether a stop was already pending when each run started, then
/// works for a moment without looking at the stopper.
#[derive(Default)]
struct Ignorer {
	stop_pending_at_start: Arc<Mutex<Vec<bool>>>,
	started: Arc<Notify>,
}

impl Actor<Id> for Ignorer {
	const IDENTIFIER: Id = Id::Ignorer;

	async fn run(&mut self, stop: Stopper) {
		self.stop_pending_at_start
			.lock()
			.await
			.push(stop.check_stop());
		self.started.notify_one();
		tokio::time::sleep(Duration::from_millis(50)).await;
	}
}

/// Never stops on its own.
struct Stubborn;

impl Actor<Id> for Stubborn {
	const IDENTIFIER: Id = Id::Stubborn;

	async fn run(&mut self, _stop: Stopper) {
		loop {
			tokio::time::sleep(Duration::from_secs(1)).await;
		}
	}
}

async fn is_running(actors: &ActorsCollection<Id>, id: Id) -> Option<bool> {
	actors
		.get_state()
		.await
		.into_iter()
		.find(|(name, _)| *name == id.to_string())
		.map(|(_, running)| running)
}

async fn wait_until_stopped(actors: &ActorsCollection<Id>, id: Id) {
	tokio::time::timeout(Duration::from_secs(10), async {
		while is_running(actors, id).await != Some(false) {
			tokio::time::sleep(Duration::from_millis(5)).await;
		}
	})
	.await
	.expect("actor should stop");
}

#[tokio::test]
async fn an_actor_runs_until_stopped() {
	let actors = ActorsCollection::<Id>::default();
	let mut invalidated = actors.invalidate_rx.resubscribe();
	let waiter = Waiter::default();
	let runs = Arc::clone(&waiter.runs);
	actors.declare(waiter).await;

	assert_eq!(is_running(&actors, Id::Waiter).await, Some(false));

	actors.start(Id::Waiter).await;
	assert_eq!(is_running(&actors, Id::Waiter).await, Some(true));
	invalidated
		.recv()
		.await
		.expect("start invalidates the state");

	// A second start while running is ignored.
	actors.start(Id::Waiter).await;

	actors.stop(Id::Waiter).await;
	assert_eq!(is_running(&actors, Id::Waiter).await, Some(false));
	assert_eq!(runs.load(Ordering::SeqCst), 1);

	// Stopping a stopped actor, and unknown actors, does nothing.
	actors.stop(Id::Waiter).await;
	actors.start(Id::Stubborn).await;
	actors.stop(Id::Stubborn).await;
	assert_eq!(actors.get_state().await.len(), 1);
}

#[tokio::test]
async fn an_actor_that_returns_can_be_started_again() {
	let actors = ActorsCollection::<Id>::default();
	let finisher = Finisher::default();
	let runs = Arc::clone(&finisher.runs);
	let (id, boxed) = finisher.into_actor();
	assert_eq!(id, Id::Finisher);
	actors.declare_many_boxed([(id, boxed)]).await;

	actors.start(Id::Finisher).await;
	wait_until_stopped(&actors, Id::Finisher).await;

	actors.start(Id::Finisher).await;
	wait_until_stopped(&actors, Id::Finisher).await;
	assert_eq!(runs.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn a_panicking_actor_is_marked_stopped() {
	let actors = ActorsCollection::<Id>::default();
	actors.declare(Panicker).await;

	actors.start(Id::Panicker).await;
	wait_until_stopped(&actors, Id::Panicker).await;

	// The clone shares the same actors.
	let clone = actors.clone();
	assert_eq!(is_running(&clone, Id::Panicker).await, Some(false));
}

#[tokio::test]
async fn a_restarted_actor_does_not_see_an_old_stop_request() {
	let actors = ActorsCollection::<Id>::default();
	let ignorer = Ignorer::default();
	let pending = Arc::clone(&ignorer.stop_pending_at_start);
	let started = Arc::clone(&ignorer.started);
	actors.declare(ignorer).await;

	actors.start(Id::Ignorer).await;
	started.notified().await;
	// The run finishes without reading the stop request.
	actors.stop(Id::Ignorer).await;

	actors.start(Id::Ignorer).await;
	started.notified().await;
	wait_until_stopped(&actors, Id::Ignorer).await;

	assert_eq!(*pending.lock().await, vec![false, false]);
}

#[tokio::test(start_paused = true)]
async fn an_actor_that_ignores_stop_is_aborted_and_marked_stopped() {
	let actors = ActorsCollection::<Id>::default();
	actors.declare(Stubborn).await;

	actors.start(Id::Stubborn).await;
	actors.stop(Id::Stubborn).await;
	assert_eq!(is_running(&actors, Id::Stubborn).await, Some(false));

	// It can run again after the forced stop.
	actors.start(Id::Stubborn).await;
	assert_eq!(is_running(&actors, Id::Stubborn).await, Some(true));
	actors.stop(Id::Stubborn).await;
	assert_eq!(is_running(&actors, Id::Stubborn).await, Some(false));
}
