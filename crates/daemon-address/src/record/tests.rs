use super::*;

fn record(data_dir: &Path) -> (Record, Writer) {
	read(data_dir).unwrap()
}

#[test]
fn the_port_counts_from_publish_until_the_daemon_ends() {
	let dir = tempfile::tempdir().unwrap();
	assert!(read(dir.path()).is_none());

	let mut lock = Lock::take(dir.path(), Some("dev")).ok().unwrap();
	assert_eq!(lock.last_port(), None);
	assert_eq!(recorded_address(dir.path()), None);
	lock.publish(7000).unwrap();
	assert_eq!(
		recorded_address(dir.path()).as_deref(),
		Some("127.0.0.1:7000")
	);
	drop(lock);
	assert_eq!(recorded_address(dir.path()), None);

	// The next start asks for it again, and nobody takes the old port for the new one.
	let lock = Lock::take(dir.path(), Some("dev")).ok().unwrap();
	assert_eq!(lock.last_port(), Some(7000));
	assert_eq!(recorded_address(dir.path()), None);
}

#[test]
fn a_crash_leaves_a_record_without_a_writer() {
	let dir = tempfile::tempdir().unwrap();
	let mut lock = Lock::take(dir.path(), None).ok().unwrap();
	lock.publish(7000).unwrap();
	let before = std::fs::read(dir.path().join(FILE_NAME)).unwrap();
	drop(lock);
	std::fs::write(dir.path().join(FILE_NAME), before).unwrap();

	let (record, writer) = record(dir.path());
	assert_eq!(record.taken_port(), Some(7000));
	assert_eq!(writer, Writer::Gone);
	assert_eq!(recorded_address(dir.path()), None);
}

#[test]
fn a_damaged_record_is_no_record() {
	let dir = tempfile::tempdir().unwrap();
	std::fs::write(dir.path().join(FILE_NAME), "{\"port\": 7").unwrap();
	assert_eq!(record(dir.path()).0, Record::default());
	assert_eq!(last_port(dir.path()), None);
	assert_eq!(Lock::take(dir.path(), None).ok().unwrap().last_port(), None);
}

/// A client looks at the lock for an instant, and must not keep a daemon from starting.
#[test]
fn a_client_that_looks_does_not_stop_a_start() {
	let dir = tempfile::tempdir().unwrap();
	drop(Lock::take(dir.path(), None).ok().unwrap());
	let stop = std::sync::atomic::AtomicBool::new(false);
	std::thread::scope(|scope| {
		scope.spawn(|| {
			while !stop.load(std::sync::atomic::Ordering::Relaxed) {
				let _ = recorded_address(dir.path());
			}
		});
		let failed = (0..100)
			.filter(|_| Lock::take(dir.path(), None).is_err())
			.count();
		stop.store(true, std::sync::atomic::Ordering::Relaxed);
		assert_eq!(failed, 0);
	});
}
