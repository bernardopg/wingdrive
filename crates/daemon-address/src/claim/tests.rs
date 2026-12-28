use tempfile::TempDir;
use tokio::{
	io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
	net::TcpListener,
	sync::{Mutex, MutexGuard},
};

use super::*;
use crate::{client_address, instance_data_dir, recorded_address};

/// Two names with the same letters, whose common port nothing uses. The tests share the range of
/// ports, so the guard keeps them apart.
async fn anagrams() -> (MutexGuard<'static, ()>, String, String) {
	static ONE_AT_A_TIME: Mutex<()> = Mutex::const_new(());
	let alone = ONE_AT_A_TIME.lock().await;
	for number in std::process::id().. {
		let (dev, ved) = (format!("dev{number}"), format!("ved{number}"));
		if reserve(&loopback(preferred_port(&dev))).await.is_ok() {
			return (alone, dev, ved);
		}
	}
	unreachable!()
}

async fn claim(base: &TempDir, name: &str) -> Result<Claim, ClaimError> {
	let data_dir = instance_data_dir(base.path(), Some(name));
	Claim::take(&data_dir, Listen::Instance(name.into())).await
}

async fn client(base: &TempDir, name: &str) -> Option<String> {
	let data_dir = instance_data_dir(base.path(), Some(name));
	client_address(&data_dir, Some(name)).await.unwrap()
}

fn write_device_id(base: &TempDir, name: &str, id: &str) {
	let data_dir = instance_data_dir(base.path(), Some(name));
	std::fs::create_dir_all(&data_dir).unwrap();
	let config = serde_json::json!({ "id": id }).to_string();
	std::fs::write(data_dir.join("device.json"), config).unwrap();
}

/// Answers `core.status` as the daemon whose device ID is `id`.
fn answer_as(listener: TcpListener, id: &'static str) -> tokio::task::JoinHandle<()> {
	tokio::spawn(async move {
		while let Ok((stream, _)) = listener.accept().await {
			let (reader, mut writer) = stream.into_split();
			let mut request = String::new();
			let _ = BufReader::new(reader).read_line(&mut request).await;
			let status = serde_json::json!({ "JsonOk": { "device_info": { "id": id } } });
			let _ = writer.write_all(format!("{status}\n").as_bytes()).await;
		}
	})
}

#[tokio::test]
async fn names_with_the_same_letters_run_side_by_side() {
	let base = tempfile::tempdir().unwrap();
	let (_alone, dev, ved) = anagrams().await;
	assert_eq!(preferred_port(&dev), preferred_port(&ved));
	assert_eq!(client(&base, &dev).await, None);

	let first = claim(&base, &dev).await.unwrap();
	assert_eq!(first.address(), loopback(preferred_port(&dev)));
	// Its client must not end up at the other daemon.
	assert_eq!(client(&base, &ved).await, None);

	let second = claim(&base, &ved).await.unwrap();
	assert_ne!(first.address(), second.address());
	assert_eq!(client(&base, &dev).await.as_deref(), Some(first.address()));
	assert_eq!(client(&base, &ved).await.as_deref(), Some(second.address()));
}

#[tokio::test]
async fn an_instance_gets_its_port_back_in_any_order() {
	let base = tempfile::tempdir().unwrap();
	let (_alone, dev, ved) = anagrams().await;
	let (first, second) = (
		claim(&base, &dev).await.unwrap(),
		claim(&base, &ved).await.unwrap(),
	);
	let (dev_address, ved_address) = (first.address().to_string(), second.address().to_string());
	drop((first, second));
	assert_eq!(client(&base, &dev).await, None);

	let second = claim(&base, &ved).await.unwrap();
	let first = claim(&base, &dev).await.unwrap();
	assert_eq!(second.address(), ved_address);
	assert_eq!(first.address(), dev_address);
}

#[tokio::test]
async fn a_copied_folder_does_not_take_the_port_of_the_original() {
	let base = tempfile::tempdir().unwrap();
	let (_alone, dev, ved) = anagrams().await;
	let address = claim(&base, &dev).await.unwrap().address().to_string();
	let copy = instance_data_dir(base.path(), Some(&ved));
	std::fs::create_dir_all(&copy).unwrap();
	std::fs::copy(
		instance_data_dir(base.path(), Some(&dev)).join("daemon.lock"),
		copy.join("daemon.lock"),
	)
	.unwrap();

	let copied = claim(&base, &ved).await.unwrap();
	assert_ne!(copied.address(), address);
	assert_eq!(claim(&base, &dev).await.unwrap().address(), address);
}

#[tokio::test]
async fn a_folder_has_one_daemon() {
	let base = tempfile::tempdir().unwrap();
	let first = Claim::take(base.path(), "127.0.0.1:0".to_string())
		.await
		.unwrap();
	let error = Claim::take(base.path(), "127.0.0.1:0".to_string())
		.await
		.err()
		.unwrap()
		.to_string();
	let process = format!("process {}", std::process::id());
	assert!(
		error.contains("already uses") && error.contains(&process),
		"{error}"
	);
	// The refused one left the record alone.
	assert_eq!(
		recorded_address(base.path()).as_deref(),
		Some(first.address())
	);

	drop(first);
	assert_eq!(recorded_address(base.path()), None);
	Claim::take(base.path(), "127.0.0.1:0".to_string())
		.await
		.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn one_of_the_daemons_that_start_together_gets_the_address() {
	let address = {
		let free = reserve("127.0.0.1:0").await.unwrap();
		free.address().unwrap().to_string()
	};
	for _ in 0..10 {
		let folders: Vec<_> = (0..4).map(|_| tempfile::tempdir().unwrap()).collect();
		let starts: Vec<_> = folders
			.iter()
			.map(|folder| {
				let (folder, address) = (folder.path().to_path_buf(), address.clone());
				tokio::spawn(async move { Claim::take(&folder, address).await })
			})
			.collect();
		let mut claims = Vec::new();
		for start in starts {
			match start.await.unwrap() {
				Ok(claim) => claims.push(claim),
				Err(error) => {
					let error = error.to_string();
					assert!(error.contains(&address), "{error}");
				}
			}
		}
		assert_eq!(claims.len(), 1);
	}
}

/// After a crash the file still names a port, and by then another instance can have it.
#[tokio::test]
async fn the_record_of_a_crashed_daemon_is_not_trusted() {
	let base = tempfile::tempdir().unwrap();
	let (_alone, dev, _) = anagrams().await;
	write_device_id(&base, &dev, "dev");
	let elsewhere = TcpListener::bind("127.0.0.1:0").await.unwrap();
	let port = elsewhere.local_addr().unwrap().port();
	answer_as(elsewhere, "ved");
	let record = serde_json::json!({
		"instance": dev, "port": port, "is_taken": true, "process_id": 1,
	});
	let data_dir = instance_data_dir(base.path(), Some(&dev));
	std::fs::write(data_dir.join("daemon.lock"), record.to_string()).unwrap();

	assert_eq!(recorded_address(&data_dir), None);
	assert_eq!(client(&base, &dev).await, None);
	// The port is gone, so the next start gets the one of its name.
	let next = claim(&base, &dev).await.unwrap();
	assert_eq!(next.address(), loopback(preferred_port(&dev)));
}

#[tokio::test]
async fn a_daemon_without_a_record_is_found_by_its_device_id() {
	let base = tempfile::tempdir().unwrap();
	let (_alone, dev, ved) = anagrams().await;
	let address = loopback(preferred_port(&dev));
	write_device_id(&base, &dev, "dev");
	write_device_id(&base, &ved, "ved");
	let older = answer_as(TcpListener::bind(&address).await.unwrap(), "dev");

	assert_eq!(client(&base, &dev).await.as_deref(), Some(address.as_str()));
	assert_eq!(client(&base, &ved).await, None);
	// It has the libraries open, so it must not get company.
	let error = claim(&base, &dev).await.err().unwrap().to_string();
	assert!(error.contains("already runs on"), "{error}");
	let other = claim(&base, &ved).await.unwrap();
	assert_ne!(other.address(), address);
	drop(other);

	// Also when the other instance had that port before.
	let record = serde_json::json!({ "instance": ved, "port": preferred_port(&ved) });
	let folder = instance_data_dir(base.path(), Some(&ved));
	std::fs::write(folder.join("daemon.lock"), record.to_string()).unwrap();
	let error = claim(&base, &dev).await.err().unwrap().to_string();
	assert!(error.contains("already runs on"), "{error}");
	older.abort();
}

/// `wing restart` starts the new daemon while the old one still closes its libraries.
#[tokio::test]
async fn the_first_start_waits_for_a_daemon_that_shuts_down() {
	let base = tempfile::tempdir().unwrap();
	let (_alone, dev, _) = anagrams().await;
	let address = loopback(preferred_port(&dev));
	write_device_id(&base, &dev, "dev");
	let listener = TcpListener::bind(&address).await.unwrap();
	let shutdown = tokio::spawn(async move {
		// Hears the question about its identity and closes without an answer.
		let (stream, _) = listener.accept().await.unwrap();
		tokio::time::sleep(Duration::from_millis(300)).await;
		drop((stream, listener));
	});

	let next = claim(&base, &dev).await.unwrap();
	assert!(shutdown.is_finished());
	assert_eq!(next.address(), address);
}

/// A program that is no daemon has the port: the instance does not have to wait for it.
#[tokio::test]
async fn a_port_of_another_program_is_left_alone() {
	let base = tempfile::tempdir().unwrap();
	let (_alone, dev, _) = anagrams().await;
	let address = loopback(preferred_port(&dev));
	let program = TcpListener::bind(&address).await.unwrap();
	let started = Instant::now();
	let first = claim(&base, &dev).await.unwrap();
	assert_ne!(first.address(), address);
	assert!(started.elapsed() < PREDECESSOR_PATIENCE);
	assert_eq!(client(&base, &dev).await.as_deref(), Some(first.address()));
	drop(program);
}
