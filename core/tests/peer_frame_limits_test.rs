//! What a paired device can make this one allocate.
//!
//! A core runs with real networking. A bare iroh endpoint in this process plays a device
//! that is paired with it and speaks the peer protocols by hand, so that it can announce
//! frames no WingDrive sends. The allocator of this binary counts every byte in use, which
//! shows an allocation that the operating system would not back with memory yet.
//!
//! ```bash
//! cargo test -p wing-core --test peer_frame_limits_test -- --test-threads=1
//! ```

use std::{
	alloc::{GlobalAlloc, Layout, System},
	future::Future,
	sync::{
		atomic::{AtomicUsize, Ordering},
		Arc,
	},
	time::Duration,
};

use anyhow::{anyhow, Context, Result};
use iroh::{
	endpoint::{Connection, RecvStream, SendStream},
	Endpoint, RelayMode,
};
use serde_json::{json, Value};
use tempfile::TempDir;
use uuid::Uuid;
use wing_core::{
	infra::sync::NetworkTransport,
	library::access::{record::Subject, Role},
	service::network::{
		core::{FILE_TRANSFER_ALPN, JOB_ACTIVITY_ALPN, MESSAGING_ALPN, PAIRING_ALPN, SYNC_ALPN},
		device::{DeviceInfo, DeviceType, PairingType, SessionKeys},
		protocol::{
			sync::messages::{StateRecord, SyncMessage},
			FileTransferMessage, LibraryMessage,
		},
		utils::identity::NetworkFingerprint,
		NetworkingService,
	},
	timestamp::Timestamp,
	Core,
};

const MIB: usize = 1024 * 1024;

/// What the rest of a running core may allocate while a frame is refused. The frames
/// here announce 2 GiB or more, so a wide margin still tells the two apart.
const NOISE: usize = 64 * MIB;

/// The length that a stream begins with when it announces 4 GiB.
const FOUR_GIB: [u8; 4] = u32::MAX.to_be_bytes();

struct Counting;

static IN_USE: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);

fn grown(by: usize) {
	let now = IN_USE.fetch_add(by, Ordering::Relaxed) + by;
	PEAK.fetch_max(now, Ordering::Relaxed);
}

unsafe impl GlobalAlloc for Counting {
	unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
		grown(layout.size());
		unsafe { System.alloc(layout) }
	}

	unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
		grown(layout.size());
		unsafe { System.alloc_zeroed(layout) }
	}

	unsafe fn dealloc(&self, pointer: *mut u8, layout: Layout) {
		IN_USE.fetch_sub(layout.size(), Ordering::Relaxed);
		unsafe { System.dealloc(pointer, layout) }
	}

	unsafe fn realloc(&self, pointer: *mut u8, layout: Layout, size: usize) -> *mut u8 {
		grown(size);
		IN_USE.fetch_sub(layout.size(), Ordering::Relaxed);
		unsafe { System.realloc(pointer, layout, size) }
	}
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

/// Runs `work` and returns the most memory that was in use on top of what was before.
async fn peak_of<T>(work: impl Future<Output = T>) -> (T, usize) {
	let before = IN_USE.load(Ordering::Relaxed);
	PEAK.store(before, Ordering::Relaxed);
	let output = work.await;
	(output, PEAK.load(Ordering::Relaxed).saturating_sub(before))
}

async fn soon<T>(what: &str, work: impl Future<Output = T>) -> Result<T> {
	tokio::time::timeout(Duration::from_secs(20), work)
		.await
		.map_err(|_| anyhow!("{what}: nothing happened in 20s"))
}

/// A core and a device that is paired with it.
struct Paired {
	core: Arc<Core>,
	device: Endpoint,
	device_id: Uuid,
	_dir: TempDir,
}

impl Paired {
	async fn start() -> Result<Self> {
		let dir = TempDir::new()?;
		let core = Core::new(dir.path().to_path_buf())
			.await
			.map_err(|e| anyhow!(e.to_string()))?;
		let secret = iroh::SecretKey::generate();
		let device = Endpoint::builder(iroh::endpoint::presets::Minimal)
			.relay_mode(RelayMode::Disabled)
			.secret_key(secret.clone())
			.bind()
			.await?;
		let device_id = Uuid::new_v4();
		let paired = Self {
			core: Arc::new(core),
			device,
			device_id,
			_dir: dir,
		};
		paired
			.network()
			.device_registry()
			.write()
			.await
			.complete_pairing(
				device_id,
				DeviceInfo {
					device_id,
					device_name: "Phone".into(),
					device_slug: "phone".into(),
					device_type: DeviceType::Mobile,
					os_version: "linux".into(),
					app_version: "3.19.0".into(),
					network_fingerprint: NetworkFingerprint {
						node_id: secret.public().to_string(),
						public_key_hash: "hash".into(),
					},
					last_seen: Timestamp::now(),
				},
				SessionKeys::from_shared_secret(vec![5; 32]),
				None,
				PairingType::Direct,
				None,
				None,
			)
			.await?;
		Ok(paired)
	}

	fn network(&self) -> Arc<NetworkingService> {
		self.core
			.networking()
			.expect("networking starts with the core")
	}

	async fn connect(&self, alpn: &[u8]) -> Result<Connection> {
		let address = self
			.network()
			.get_node_addr()?
			.context("the core listens")?;
		Ok(soon("connecting", self.device.connect(address, alpn)).await??)
	}
}

/// Opens a stream, sends `bytes` and leaves the stream open.
async fn open(connection: &Connection, bytes: &[u8]) -> Result<(SendStream, RecvStream)> {
	let (mut send, recv) = connection.open_bi().await?;
	send.write_all(bytes).await?;
	Ok((send, recv))
}

fn framed(message: &[u8]) -> Vec<u8> {
	let mut frame = (message.len() as u32).to_be_bytes().to_vec();
	frame.extend_from_slice(message);
	frame
}

async fn read_reply(recv: &mut RecvStream) -> Result<Vec<u8>> {
	let mut length = [0u8; 4];
	recv.read_exact(&mut length).await?;
	let mut reply = vec![0u8; u32::from_be_bytes(length) as usize];
	recv.read_exact(&mut reply).await?;
	Ok(reply)
}

/// The core ends a stream it refuses, whatever the device does with its side.
async fn ended(mut stream: (SendStream, RecvStream)) -> Result<()> {
	let answer = soon("the stream ends", stream.1.read_to_end(MIB)).await?;
	assert!(
		answer.map(|bytes| bytes.is_empty()).unwrap_or(true),
		"a refused frame gets no answer"
	);
	soon("the core stops reading", stream.0.stopped()).await??;
	Ok(())
}

/// A request to the sync protocol that any core answers, about a library it does not have.
fn sync_request(padding: usize) -> Vec<u8> {
	serde_json::to_vec(&SyncMessage::StateRequest {
		library_id: Uuid::new_v4(),
		model_types: vec!["x".repeat(padding)],
		device_id: None,
		since: None,
		checkpoint: None,
		batch_size: 10,
	})
	.unwrap()
}

async fn sync_answer(connection: &Connection, request: &[u8]) -> Result<SyncMessage> {
	let (_send, mut recv) = open(connection, &framed(request)).await?;
	let reply = soon("a sync answer", read_reply(&mut recv)).await??;
	Ok(serde_json::from_slice(&reply)?)
}

#[tokio::test(flavor = "multi_thread")]
async fn a_frame_of_4_gib_costs_nothing_and_ends_only_its_stream() -> Result<()> {
	let paired = Paired::start().await?;

	for alpn in [
		SYNC_ALPN,
		MESSAGING_ALPN,
		PAIRING_ALPN,
		FILE_TRANSFER_ALPN,
		JOB_ACTIVITY_ALPN,
	] {
		let name = String::from_utf8_lossy(alpn).into_owned();
		let connection = paired.connect(alpn).await?;
		// A file transfer names the kind of the message first.
		let kind: &[u8] = if alpn == FILE_TRANSFER_ALPN {
			&[0]
		} else {
			&[]
		};
		let announcement = [kind, &FOUR_GIB].concat();

		// Twice: the second one proves that the connection still serves streams.
		for _ in 0..2 {
			let (refused, peak) = peak_of(async {
				let stream = open(&connection, &announcement).await?;
				ended(stream).await
			})
			.await;
			assert!(peak < NOISE, "{name}: {peak} bytes for a refused frame");
			refused.with_context(|| name.clone())?;
		}
		assert!(connection.close_reason().is_none(), "{name}");

		// A frame that is cut off ends its stream as well.
		let cut = [kind, &framed(b"0123456789")[..8]].concat();
		let mut stream = open(&connection, &cut).await?;
		stream.0.finish()?;
		let answer = soon("a cut frame", stream.1.read_to_end(MIB)).await??;
		assert!(answer.is_empty(), "{name}");
		assert!(connection.close_reason().is_none(), "{name}");

		if alpn == MESSAGING_ALPN {
			let ping = json!({ "Ping": { "timestamp": Timestamp::now(), "payload": null } });
			let (_send, mut recv) = open(&connection, &framed(ping.to_string().as_bytes())).await?;
			let reply = soon("a pong", read_reply(&mut recv)).await??;
			let reply: Value = serde_json::from_slice(&reply)?;
			assert!(reply["Pong"].is_object(), "{reply}");
		} else if alpn == SYNC_ALPN {
			let answer = sync_answer(&connection, &sync_request(1)).await?;
			assert!(matches!(answer, SyncMessage::Error { .. }), "{answer:?}");
		} else if alpn == FILE_TRANSFER_ALPN {
			let question = rmp_serde::to_vec(&FileTransferMessage::TargetsRequest {
				paths: vec!["/nowhere".into()],
			})?;
			let request = [kind, &framed(&question)].concat();
			let (_send, mut recv) = open(&connection, &request).await?;
			let mut answer_kind = [1u8];
			soon("an answer", recv.read_exact(&mut answer_kind)).await??;
			let reply = soon("an answer", read_reply(&mut recv)).await??;
			let reply: FileTransferMessage = rmp_serde::from_slice(&reply)?;
			assert!(
				matches!(&reply, FileTransferMessage::TargetsResponse { taken } if taken == &[false]),
				"{reply:?}"
			);
		}
	}
	Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn the_largest_message_that_a_device_may_send_is_read() -> Result<()> {
	let paired = Paired::start().await?;
	let connection = paired.connect(SYNC_ALPN).await?;

	let largest = 16 * MIB;
	let mut request = sync_request(largest - 1000);
	// JSON may end in blanks, which brings the frame to the exact limit.
	request.resize(largest, b' ');
	let answer = sync_answer(&connection, &request).await?;
	assert!(matches!(answer, SyncMessage::Error { .. }), "{answer:?}");

	request.push(b' ');
	ended(open(&connection, &framed(&request)[..100]).await?).await?;
	let answer = sync_answer(&connection, &sync_request(1)).await?;
	assert!(matches!(answer, SyncMessage::Error { .. }), "{answer:?}");
	Ok(())
}

/// Plays the device: answers each stream of the core with the next of `answers`.
///
/// A stream stays open after its answer, as from a device that announced more than it
/// sends, unless the answer says that it ends.
fn answer_with(connection: Connection, answers: Vec<(Vec<u8>, bool)>) {
	tokio::spawn(async move {
		let mut open = Vec::new();
		for (answer, ends) in answers {
			let Ok((mut send, mut recv)) = connection.accept_bi().await else {
				return;
			};
			let _ = read_reply(&mut recv).await;
			let _ = send.write_all(&answer).await;
			if ends {
				let _ = send.finish();
			}
			open.push((send, recv));
		}
		connection.closed().await;
	});
}

/// Waits until the core uses `connection` for its own requests.
async fn adopted(paired: &Paired, alpn: &[u8]) -> Result<()> {
	let key = (paired.device.id(), alpn.to_vec());
	let connections = paired.network().active_connections();
	soon("the core keeps the connection", async {
		while !connections.read().await.contains_key(&key) {
			tokio::time::sleep(Duration::from_millis(10)).await;
		}
	})
	.await
}

#[tokio::test(flavor = "multi_thread")]
async fn a_sync_answer_is_limited_and_the_largest_page_arrives() -> Result<()> {
	let paired = Paired::start().await?;
	let connection = paired.connect(SYNC_ALPN).await?;
	adopted(&paired, SYNC_ALPN).await?;
	// The core asks only a device that may change the library. It gets the access now,
	// after both connected, so that the core does not start to sync with it by itself.
	let context = paired.core.context.clone();
	let library = paired
		.core
		.libraries
		.create_library("Shared", None, context)
		.await?;
	let access = &paired.core.context.access;
	access.manage(&library, true).await?;
	access
		.set_role(&library, Subject::EveryPaired, "", Some(Role::Editor))
		.await?;
	let library_id = library.id();

	// The largest page a preset asks for, with entries as the index writes them.
	let page = SyncMessage::StateResponse {
		library_id,
		model_type: "entry".into(),
		device_id: paired.device_id,
		records: (0..25_000)
			.map(|i| StateRecord {
				uuid: Uuid::new_v4(),
				data: json!({
					"uuid": Uuid::new_v4(), "name": format!("{:0>255}", i), "kind": 1,
					"extension": "jpeg", "size": i, "aggregate_size": i, "child_count": 0,
					"file_count": 0, "created_at": Timestamp::now(), "modified_at": Timestamp::now(),
					"accessed_at": Timestamp::now(), "indexed_at": Timestamp::now(),
					"permissions": "755", "inode": i, "metadata_uuid": null,
					"content_uuid": Uuid::new_v4(), "parent_uuid": Uuid::new_v4(),
					"volume_uuid": Uuid::new_v4(), "directory_path": "x".repeat(300),
				}),
				timestamp: Timestamp::now(),
			})
			.collect(),
		deleted_uuids: vec![],
		checkpoint: None,
		has_more: false,
		left_out: vec![],
	};
	let page = framed(&serde_json::to_vec(&page)?);
	assert!(page.len() > 16 * MIB, "larger than an unasked message");

	// 2 GiB is as much as a first catch-up may take, and none of it comes.
	let promised = [&(2048 * MIB as u32).to_be_bytes()[..], b"{"].concat();
	answer_with(
		connection.clone(),
		vec![
			(FOUR_GIB.to_vec(), false),
			(FOUR_GIB.to_vec(), false),
			(promised, true),
			(page, true),
		],
	);

	let network = paired.network();
	let first_catch_up = SyncMessage::SharedChangeRequest {
		library_id,
		since_hlc: None,
		limit: 25_000,
		cursor: None,
	};
	let next_page = SyncMessage::StateRequest {
		library_id,
		model_types: vec!["entry".into()],
		device_id: None,
		since: None,
		checkpoint: None,
		batch_size: 25_000,
	};
	for (request, expected) in [
		(&first_catch_up, "exceeds the 2147483648 byte limit"),
		(&next_page, "exceeds the 268435456 byte limit"),
		(&first_catch_up, "ended in the middle of a frame"),
	] {
		let (answer, peak) = peak_of(soon(
			expected,
			network.send_sync_request(paired.device_id, request.clone()),
		))
		.await;
		assert!(peak < NOISE, "{expected}: {peak} bytes");
		let error = answer?.unwrap_err().to_string();
		assert!(error.contains(expected), "{error}");
	}

	let answer = network
		.send_sync_request(paired.device_id, next_page)
		.await?;
	let SyncMessage::StateResponse { records, .. } = answer else {
		anyhow::bail!("not a page: {answer:?}");
	};
	assert_eq!(records.len(), 25_000);
	assert_eq!(records[24_999].data["size"], 24_999);
	assert!(connection.close_reason().is_none());
	Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_reply_that_explodes_in_memory_is_refused() -> Result<()> {
	let paired = Paired::start().await?;
	let connection = paired.connect(MESSAGING_ALPN).await?;
	adopted(&paired, MESSAGING_ALPN).await?;

	// 14 MiB fit a message. As a tree they would take more than 1 GiB.
	let reply = format!("[{}0]", r#"{"":0},"#.repeat(2 * MIB));
	// The core describes itself on a new connection, and that stream may come first.
	let reply = (framed(reply.as_bytes()), true);
	answer_with(connection.clone(), vec![reply; 3]);

	let request = LibraryMessage::DiscoveryRequest {
		request_id: Uuid::new_v4(),
	};
	let network = paired.network();
	let answer = soon(
		"a refused reply",
		network.send_library_request(paired.device_id, request),
	)
	.await?;
	let error = answer.unwrap_err().to_string();
	assert!(error.contains("too many small values"), "{error}");
	assert!(connection.close_reason().is_none());
	Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn job_events_of_a_device_are_limited() -> Result<()> {
	let paired = Paired::start().await?;
	// The core subscribes to the jobs of a device that connects.
	let connection = paired.connect(JOB_ACTIVITY_ALPN).await?;
	let (mut send, mut recv) = soon("a subscription", connection.accept_bi()).await??;
	soon("a subscription", read_reply(&mut recv)).await??;

	let (refused, peak) = peak_of(async {
		send.write_all(&FOUR_GIB).await?;
		soon("the core stops reading", send.stopped()).await??;
		anyhow::Ok(())
	})
	.await;
	assert!(peak < NOISE, "{peak} bytes for a refused event");
	refused?;
	assert!(connection.close_reason().is_none());
	Ok(())
}
