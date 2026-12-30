//! Every entry of the network asks who may do what.
//!
//! The first test knows all messages of all protocols, from the code itself. A
//! message that is new and not in its table fails it, and so does one in the
//! table that is answered without a question. The other cases are about who
//! counts as the device that asks, and about what outlives a restart or a backup.
//!
//! One core runs, and the devices that talk to it are made up: a key that is
//! paired, and streams on the real protocol handlers.

use std::{
	collections::BTreeSet,
	path::{Path, PathBuf},
	sync::Arc,
	time::Duration,
};

use iroh::EndpointId;
use serde::{de::DeserializeOwned, Serialize};
use serde_json::{json, Value};
use tempfile::TempDir;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use uuid::Uuid;
use wing_core::{
	config::{app_config::NetworkTransport, AppConfig},
	domain::addressing::WingPath,
	infra::{
		daemon::rpc::RpcServer,
		event::Event,
		sync::{time_source::SystemTimeSource, HLC},
	},
	library::Library,
	ops::files::delete::{strategy::FileDeleteMessage, DeleteMode},
	service::network::{
		device::{DeviceInfo, DeviceType, PairingType, SessionKeys},
		protocol::{
			file_transfer::{
				CopyAnswer, CopyStep, FileMetadata, FileTransferMessage, TransferMode,
			},
			messaging::Message,
			sync::messages::SyncMessage,
			AccessMessage, FileDeleteProtocolHandler, JobActivityMessage, LibraryMessage,
			PairingMessage, ProtocolHandler, RemoteJobEvent,
		},
		utils::identity::NetworkFingerprint,
	},
	timestamp::Timestamp,
	Core,
};

const LIMIT: Duration = Duration::from_secs(60);

struct Fixture {
	core: Arc<Core>,
	library: Arc<Library>,
	/// Location of the library, with one file in it.
	folder: PathBuf,
	dir: TempDir,
}

/// A paired device that speaks for itself.
#[derive(Clone, Copy)]
struct Peer {
	id: Uuid,
	node: EndpointId,
}

async fn open_core(data: PathBuf) -> Arc<Core> {
	let mut config = AppConfig::default_with_dir(data.clone());
	config.services.network_transport = NetworkTransport::LocalOnly;
	config.services.fs_watcher_enabled = false;
	let mut core = Core::new_with_config(data, Some(config), None)
		.await
		.unwrap();
	core.init_networking().await.unwrap();
	Arc::new(core)
}

async fn rpc(core: &Arc<Core>, library: Option<Uuid>, method: &str, payload: Value) -> Value {
	try_rpc(core, library, method, payload).await.unwrap()
}

async fn try_rpc(
	core: &Arc<Core>,
	library: Option<Uuid>,
	method: &str,
	payload: Value,
) -> Result<Value, String> {
	let call = RpcServer::execute_json_operation(method, library, payload, core);
	tokio::time::timeout(LIMIT, call).await.unwrap()
}

async fn unindexed_fixture() -> Fixture {
	let dir = TempDir::new().unwrap();
	let core = open_core(dir.path().join("core")).await;
	let library = core
		.libraries
		.create_library("Taxes", None, core.context.clone())
		.await
		.unwrap();
	let folder = dir.path().join("private");
	std::fs::create_dir(&folder).unwrap();
	std::fs::write(folder.join("report.txt"), "the report").unwrap();
	Fixture {
		core,
		library,
		folder,
		dir,
	}
}

async fn fixture() -> Fixture {
	let f = unindexed_fixture().await;
	let Fixture {
		core,
		library,
		folder,
		..
	} = &f;
	let payload = json!({
		"path": WingPath::local(folder),
		"name": "Private",
		"mode": "Shallow",
		"job_policies": null,
	});
	rpc(
		core,
		Some(library.id()),
		"action:locations.add.input",
		payload,
	)
	.await;
	f
}

impl Fixture {
	async fn pair(&self, how: PairingType) -> Peer {
		let node = iroh::SecretKey::generate().public();
		self.pair_as(Uuid::new_v4(), node, how).await
	}

	async fn pair_as(&self, id: Uuid, node: EndpointId, how: PairingType) -> Peer {
		let info = DeviceInfo {
			device_id: id,
			device_name: "Visitor".into(),
			device_slug: "visitor".into(),
			device_type: DeviceType::Laptop,
			os_version: "1".into(),
			app_version: "1".into(),
			network_fingerprint: NetworkFingerprint {
				node_id: node.to_string(),
				public_key_hash: hex::encode(&blake3::hash(node.as_bytes()).as_bytes()[..16]),
			},
			last_seen: Timestamp::now(),
		};
		let keys = SessionKeys::from_shared_secret(vec![7; 32]);
		let registry = self.core.networking().unwrap().device_registry();
		let mut registry = registry.write().await;
		registry
			.complete_pairing(id, info, keys, None, how, None, None)
			.await
			.unwrap();
		Peer { id, node }
	}

	async fn choose(&self, peer: Peer, choice: Value) -> Value {
		let payload = json!({ "device_id": peer.id, "choice": choice });
		rpc(&self.core, None, "action:access.set_device.input", payload).await
	}

	async fn give(&self, peer: Peer, role: &str) {
		let libraries = json!([{ "library_id": self.library.id(), "role": role }]);
		let choice = json!({ "type": "libraries", "libraries": libraries });
		self.choose(peer, choice).await;
	}

	/// Sends frames to a protocol on a stream of its own and returns the answer.
	async fn send(&self, peer: Peer, protocol: &str, frames: Vec<Vec<u8>>) -> Vec<u8> {
		let registry = self.core.networking().unwrap().protocol_registry();
		let handler = registry.read().await.get_handler(protocol).unwrap();
		speak(handler, peer.node, frames).await
	}

	async fn read(&self, peer: Peer, path: &Path) -> bool {
		let request = FileTransferMessage::PullRequest {
			transfer_id: Uuid::new_v4(),
			source_path: path.to_path_buf(),
			requested_by: peer.id,
		};
		let answer = self
			.send(peer, "file_transfer", vec![file_frame(&request)])
			.await;
		contains(&answer, b"the report")
	}

	async fn can_read(&self, peer: Peer) -> bool {
		self.read(peer, &self.folder.join("report.txt")).await
	}
}

/// Runs one stream to its end.
async fn speak(
	handler: Arc<dyn ProtocolHandler>,
	node: EndpointId,
	frames: Vec<Vec<u8>>,
) -> Vec<u8> {
	let (client, server) = tokio::io::duplex(1 << 20);
	let (server_read, server_write) = tokio::io::split(server);
	let (mut client_read, mut client_write) = tokio::io::split(client);
	let serve = handler.handle_stream(Box::new(server_write), Box::new(server_read), node);
	let ask = async {
		for frame in frames {
			if client_write.write_all(&frame).await.is_err() {
				break;
			}
		}
		let _ = client_write.shutdown().await;
		let mut answer = Vec::new();
		let _ = client_read.read_to_end(&mut answer).await;
		answer
	};
	let both = async { tokio::join!(serve, ask).1 };
	tokio::time::timeout(LIMIT, both).await.unwrap()
}

fn framed(body: Vec<u8>) -> Vec<u8> {
	[(body.len() as u32).to_be_bytes().to_vec(), body].concat()
}

fn file_frame(message: &FileTransferMessage) -> Vec<u8> {
	[vec![0], framed(rmp_serde::to_vec(message).unwrap())].concat()
}

fn copy_frame(step: CopyStep) -> Vec<u8> {
	let copy_id = Uuid::from_u128(77);
	file_frame(&FileTransferMessage::Copy { copy_id, step })
}

fn json_frame(message: &impl Serialize) -> Vec<u8> {
	framed(serde_json::to_vec(message).unwrap())
}

fn contains(bytes: &[u8], wanted: &[u8]) -> bool {
	bytes.windows(wanted.len()).any(|part| part == wanted)
}

/// The names of all variants of an enum, from the error for one that is none.
fn variants<T: DeserializeOwned>(tag: Option<&str>) -> BTreeSet<String> {
	let nonsense = match tag {
		Some(tag) => json!({ tag: "no such variant" }),
		None => json!("no such variant"),
	};
	let Err(error) = serde_json::from_value::<T>(nonsense) else {
		panic!("this is no enum");
	};
	let error = error.to_string();
	let (_, names) = error.split_once("expected").expect("a list of variants");
	names
		.split('`')
		.skip(1)
		.step_by(2)
		.map(str::to_string)
		.collect()
}

/// What an entry has to do with the question who may do what.
enum Rule {
	/// It asks before it does anything. The frames name a library and a path.
	Asks(fn(Uuid, &Path, Peer) -> Vec<Vec<u8>>),
	/// It asks later, or its own case shows how.
	Elsewhere(&'static str),
	/// It says nothing about a library and changes none.
	Harmless(&'static str),
}
use Rule::*;

fn rules() -> Vec<(&'static str, &'static str, Rule)> {
	let within = "part of a transfer, which another message has to start";
	let answer = "an answer; it does nothing when nobody waits for it";
	let identity = "about the pairing, which gives no access";
	vec![
		(
			"messaging",
			"Ping",
			Harmless("says that the device is there"),
		),
		("messaging", "Pong", Harmless(answer)),
		("messaging", "Data", Harmless("is acknowledged and dropped")),
		("messaging", "Ack", Harmless(answer)),
		("messaging", "Goodbye", Harmless("ends the connection")),
		("messaging", "Library", Elsewhere("its messages are below")),
		("messaging", "Access", Elsewhere("its messages are below")),
		(
			"messaging",
			"Wingdrop",
			Harmless("an offer, which the user of this device answers"),
		),
		("messaging", "Device", Harmless(identity)),
		(
			"library",
			"discovery_request",
			Asks(|_, _, _| {
				let request_id = Uuid::nil();
				vec![library_frame(LibraryMessage::DiscoveryRequest {
					request_id,
				})]
			}),
		),
		("library", "discovery_response", Harmless(answer)),
		(
			"library",
			"register_device_request",
			Asks(|library, _, peer| vec![register(Some(library), peer.id)]),
		),
		("library", "register_device_response", Harmless(answer)),
		(
			"library",
			"create_shared_library_request",
			Elsewhere("a_library_from_another_device_waits_for_the_user"),
		),
		(
			"library",
			"create_shared_library_response",
			Harmless(answer),
		),
		(
			"library",
			"library_state_request",
			Asks(|library_id, _, _| {
				let request_id = Uuid::nil();
				vec![library_frame(LibraryMessage::LibraryStateRequest {
					request_id,
					library_id,
				})]
			}),
		),
		("library", "library_state_response", Harmless(answer)),
		(
			"access",
			"offer",
			Elsewhere("records_reach_only_devices_with_access"),
		),
		("access", "answer", Harmless(answer)),
		(
			"access",
			"records",
			Elsewhere("records_reach_only_devices_with_access"),
		),
		("access", "received", Harmless(answer)),
		(
			"file_transfer",
			"TransferRequest",
			Asks(|_, path, _| push(&path.with_file_name("planted.txt"))),
		),
		("file_transfer", "TransferResponse", Harmless(answer)),
		("file_transfer", "FileChunk", Harmless(within)),
		("file_transfer", "ChunkAck", Harmless(answer)),
		(
			"file_transfer",
			"TransferComplete",
			Elsewhere("access_that_ends_stops_a_file_on_its_way"),
		),
		("file_transfer", "TransferError", Harmless(answer)),
		("file_transfer", "TransferFinalAck", Harmless(answer)),
		(
			"file_transfer",
			"PullRequest",
			Asks(|_, path, peer| {
				vec![file_frame(&FileTransferMessage::PullRequest {
					transfer_id: Uuid::nil(),
					source_path: path.to_path_buf(),
					requested_by: peer.id,
				})]
			}),
		),
		("file_transfer", "PullResponse", Harmless(answer)),
		(
			"file_transfer",
			"DigestRequest",
			Asks(|_, path, _| {
				let source_path = path.to_path_buf();
				vec![file_frame(&FileTransferMessage::DigestRequest {
					source_path,
				})]
			}),
		),
		("file_transfer", "DigestResponse", Harmless(answer)),
		(
			"file_transfer",
			"CreateFolders",
			Asks(|_, path, _| {
				vec![file_frame(&FileTransferMessage::CreateFolders {
					root: path.with_file_name("planted").to_string_lossy().into(),
					folders: vec!["inner".into()],
				})]
			}),
		),
		("file_transfer", "CreateFoldersResponse", Harmless(answer)),
		(
			"file_transfer",
			"TargetsRequest",
			Asks(|_, path, _| {
				let paths = vec![path.to_string_lossy().into()];
				vec![file_frame(&FileTransferMessage::TargetsRequest { paths })]
			}),
		),
		("file_transfer", "TargetsResponse", Harmless(answer)),
		("file_transfer", "FolderContents", Harmless(answer)),
		("file_transfer", "TransferLandedAs", Harmless(answer)),
		("file_transfer", "Copy", Elsewhere("its steps are below")),
		("file_transfer", "CopyAnswer", Harmless(answer)),
		(
			"copy",
			"Open",
			Asks(|_, path, _| {
				let folder = path.parent().unwrap().to_string_lossy().into();
				let landed = vec!["report.txt".into()];
				vec![copy_frame(CopyStep::Open { folder, landed })]
			}),
		),
		(
			"copy",
			"Landed",
			Elsewhere("a_copy_stops_when_the_access_ends"),
		),
		(
			"copy",
			"Begin",
			Elsewhere("a_copy_stops_when_the_access_ends"),
		),
		("copy", "Continue", Harmless("the file behind it asks")),
		(
			"copy",
			"End",
			Harmless("puts back what this device set aside for the copy"),
		),
		(
			"copy",
			"Close",
			Harmless("forgets a copy of the same device"),
		),
		(
			"sync",
			"StateChange",
			Asks(|library_id, _, peer| {
				vec![json_frame(&SyncMessage::StateChange {
					library_id,
					model_type: "volume".into(),
					record_uuid: Uuid::new_v4(),
					device_id: peer.id,
					data: json!({}),
					timestamp: Timestamp::now(),
				})]
			}),
		),
		(
			"sync",
			"StateBatch",
			Asks(|library_id, _, peer| {
				vec![json_frame(&SyncMessage::StateBatch {
					library_id,
					model_type: "volume".into(),
					device_id: peer.id,
					records: vec![],
				})]
			}),
		),
		(
			"sync",
			"StateRequest",
			Asks(|library_id, _, _| {
				vec![json_frame(&SyncMessage::StateRequest {
					library_id,
					model_types: vec!["location".into()],
					device_id: None,
					since: None,
					checkpoint: None,
					batch_size: 10,
				})]
			}),
		),
		(
			"sync",
			"StateResponse",
			Asks(|library_id, _, peer| {
				vec![json_frame(&SyncMessage::StateResponse {
					library_id,
					model_type: "volume".into(),
					device_id: peer.id,
					records: vec![],
					deleted_uuids: vec![],
					left_out: vec![],
					checkpoint: None,
					has_more: false,
				})]
			}),
		),
		(
			"sync",
			"SharedChange",
			Asks(|library_id, _, _| {
				vec![json_frame(&SyncMessage::SharedChange {
					library_id,
					entry: shared_tag(),
					position: None,
				})]
			}),
		),
		(
			"sync",
			"SharedChangeBatch",
			Asks(|library_id, _, _| {
				let entries = vec![shared_tag()];
				vec![json_frame(&SyncMessage::SharedChangeBatch {
					library_id,
					entries,
				})]
			}),
		),
		(
			"sync",
			"SharedChangeRequest",
			Asks(|library_id, _, _| {
				vec![json_frame(&SyncMessage::SharedChangeRequest {
					library_id,
					since_hlc: None,
					limit: 10,
					cursor: None,
				})]
			}),
		),
		(
			"sync",
			"SharedChangeResponse",
			Asks(|library_id, _, _| {
				vec![json_frame(&SyncMessage::SharedChangeResponse {
					library_id,
					entries: vec![shared_tag()],
					current_state: None,
					has_more: false,
					position: None,
					deleted: vec![],
					state: None,
					left_out: vec![],
				})]
			}),
		),
		(
			"sync",
			"AckSharedChanges",
			Asks(|library_id, _, peer| {
				vec![json_frame(&SyncMessage::AckSharedChanges {
					library_id,
					from_device: peer.id,
					up_to_hlc: HLC::now(peer.id, &SystemTimeSource),
				})]
			}),
		),
		(
			"sync",
			"Heartbeat",
			Asks(|library_id, _, peer| {
				vec![json_frame(&SyncMessage::Heartbeat {
					library_id,
					device_id: peer.id,
					timestamp: Timestamp::now(),
					state_watermark: None,
					shared_watermark: None,
				})]
			}),
		),
		(
			"sync",
			"WatermarkExchangeRequest",
			Asks(|library_id, _, peer| {
				vec![json_frame(&SyncMessage::WatermarkExchangeRequest {
					library_id,
					device_id: peer.id,
					my_state_watermark: None,
					my_shared_watermark: None,
				})]
			}),
		),
		(
			"sync",
			"EventLogRequest",
			Asks(|library_id, _, peer| {
				vec![json_frame(&SyncMessage::EventLogRequest {
					library_id,
					requesting_device: peer.id,
					since: None,
					event_types: None,
					correlation_id: None,
					limit: 10,
				})]
			}),
		),
		(
			"sync",
			"EventLogResponse",
			Asks(|library_id, _, peer| {
				vec![json_frame(&SyncMessage::EventLogResponse {
					library_id,
					responding_device: peer.id,
					events: vec![],
				})]
			}),
		),
		(
			"sync",
			"Error",
			Asks(|library_id, _, _| {
				let message = "no".into();
				vec![json_frame(&SyncMessage::Error {
					library_id,
					message,
				})]
			}),
		),
		(
			"job_activity",
			"Subscribe",
			Elsewhere("jobs_of_a_library_are_told_only_to_devices_with_access"),
		),
		("job_activity", "Unsubscribe", Harmless("ends the stream")),
		("job_activity", "JobEvent", Harmless(answer)),
		("pairing", "PairingRequest", Harmless(identity)),
		("pairing", "Challenge", Harmless(identity)),
		("pairing", "Response", Harmless(identity)),
		("pairing", "Complete", Harmless(identity)),
		("pairing", "ProxyPairingRequest", Harmless(identity)),
		("pairing", "ProxyPairingResponse", Harmless(identity)),
		("pairing", "ProxyPairingComplete", Harmless(identity)),
		(
			"file_delete",
			"Request",
			Elsewhere("a_delete_asks_before_it_is_ever_delivered"),
		),
		("file_delete", "Response", Harmless(answer)),
	]
}

fn library_frame(message: LibraryMessage) -> Vec<u8> {
	json_frame(&Message::Library(message))
}

fn register(library: Option<Uuid>, device: Uuid) -> Vec<u8> {
	let message = json!({
		"type": "register_device_request",
		"request_id": Uuid::nil(),
		"library_id": library,
		"device_id": device,
		"device_name": "Visitor",
		"device_slug": "visitor",
		"os_name": "Linux",
	});
	library_frame(serde_json::from_value(message).unwrap())
}

fn shared_tag() -> wing_core::infra::sync::SharedChangeEntry {
	let device = Uuid::from_u128(9);
	wing_core::infra::sync::SharedChangeEntry {
		hlc: HLC::now(device, &SystemTimeSource),
		model_type: "tag".into(),
		record_uuid: Uuid::new_v4(),
		change_type: wing_core::infra::sync::ChangeType::Insert,
		data: json!({}),
	}
}

/// A whole file on its way to `path`.
fn push(path: &Path) -> Vec<Vec<u8>> {
	let transfer_id = Uuid::nil();
	let content = b"planted";
	let checksum = blake3::hash(content);
	[
		FileTransferMessage::TransferRequest {
			transfer_id,
			file_metadata: FileMetadata {
				name: "planted.txt".into(),
				size: content.len() as u64,
				modified: None,
				is_directory: false,
				checksum: None,
				mime_type: None,
			},
			transfer_mode: TransferMode::TrustedCopy,
			chunk_size: 64 * 1024,
			total_chunks: 1,
			destination_path: path.to_string_lossy().into(),
		},
		FileTransferMessage::FileChunk {
			transfer_id,
			chunk_index: 0,
			data: content.to_vec(),
			nonce: [0; 12],
			chunk_checksum: *checksum.as_bytes(),
		},
		FileTransferMessage::TransferComplete {
			transfer_id,
			final_checksum: checksum.to_hex().to_string(),
			total_bytes: content.len() as u64,
		},
	]
	.iter()
	.map(file_frame)
	.collect()
}

fn names(folder: &Path) -> BTreeSet<String> {
	std::fs::read_dir(folder)
		.unwrap()
		.map(|entry| entry.unwrap().file_name().into_string().unwrap())
		.collect()
}

#[tokio::test]
async fn every_entry_of_the_network_asks_and_a_refusal_reveals_nothing() {
	let f = fixture().await;
	let registry = f.core.networking().unwrap().protocol_registry();
	let mut protocols = registry.read().await.get_protocol_names();
	protocols.sort();
	assert_eq!(
		protocols,
		[
			"file_transfer",
			"job_activity",
			"messaging",
			"pairing",
			"sync"
		],
		"a new protocol needs its messages in the table"
	);

	let known = [
		("messaging", variants::<Message>(None)),
		("library", variants::<LibraryMessage>(Some("type"))),
		("access", variants::<AccessMessage>(Some("type"))),
		("file_transfer", variants::<FileTransferMessage>(None)),
		("copy", variants::<CopyStep>(None)),
		("sync", variants::<SyncMessage>(None)),
		("job_activity", variants::<JobActivityMessage>(None)),
		("pairing", variants::<PairingMessage>(None)),
		("file_delete", variants::<FileDeleteMessage>(None)),
	];
	for (protocol, variants) in &known {
		let listed: BTreeSet<String> = rules()
			.iter()
			.filter(|(of, ..)| of == protocol)
			.map(|(_, name, _)| name.to_string())
			.collect();
		assert_eq!(
			&listed, variants,
			"each message of {protocol} needs a rule in the table"
		);
	}

	let stranger = f.pair(PairingType::Direct).await;
	let here = f.folder.join("report.txt");
	// As long as the real one, so that the answers have the same length.
	let nowhere = f.dir.path().join("nowhere").join("report.txt");
	let before = names(&f.folder);
	for (protocol, name, rule) in rules() {
		let Asks(frames) = rule else {
			let (Elsewhere(why) | Harmless(why)) = rule else {
				unreachable!()
			};
			assert!(!why.is_empty());
			continue;
		};
		let handler = match protocol {
			"library" => "messaging",
			"copy" => "file_transfer",
			other => other,
		};
		let asked = f.core.context.access.times_asked();
		let real = f
			.send(stranger, handler, frames(f.library.id(), &here, stranger))
			.await;
		assert!(
			f.core.context.access.times_asked() > asked,
			"{protocol} {name} did not ask"
		);
		assert!(
			!contains(&real, b"Taxes") && !contains(&real, b"the report"),
			"{protocol} {name} answered"
		);

		// The same about something that is not here gives the same answer.
		let missing = Uuid::new_v4();
		let answer = f
			.send(stranger, handler, frames(missing, &nowhere, stranger))
			.await;
		let plain = |answer: &[u8], library: Uuid, path: &Path| {
			String::from_utf8_lossy(answer)
				.replace(&library.to_string(), "<library>")
				.replace(&*path.parent().unwrap().to_string_lossy(), "<folder>")
		};
		assert_eq!(
			plain(&real, f.library.id(), &here),
			plain(&answer, missing, &nowhere),
			"{protocol} {name} tells what exists"
		);
	}
	assert_eq!(names(&f.folder), before);
	f.core.shutdown().await.unwrap();
}

#[tokio::test]
async fn the_key_of_the_connection_decides_and_no_field_of_a_message() {
	let f = fixture().await;
	let friend = f.pair(PairingType::Direct).await;
	let stranger = f.pair(PairingType::Direct).await;
	f.give(friend, "editor").await;
	assert!(f.can_read(friend).await);

	// The stranger names the friend in every place where a message has room.
	let as_friend = Peer {
		id: friend.id,
		node: stranger.node,
	};
	assert!(!f.can_read(as_friend).await);
	let answer = f
		.send(stranger, "messaging", vec![register(None, friend.id)])
		.await;
	assert!(contains(&answer, br#""success":false"#));
	// Also the friend describes only itself.
	let answer = f
		.send(friend, "messaging", vec![register(None, stranger.id)])
		.await;
	assert!(contains(&answer, br#""success":false"#));
	let answer = f
		.send(friend, "messaging", vec![register(None, friend.id)])
		.await;
	assert!(contains(&answer, br#""success":true"#));

	// Pairing under the ID of the friend is another key, and another device.
	let thief = iroh::SecretKey::generate().public();
	let thief = f.pair_as(friend.id, thief, PairingType::Direct).await;
	assert!(!f.can_read(thief).await);
	assert!(!f.can_read(friend).await, "it is not paired any more");
	// The friend pairs again and has its access.
	f.pair_as(friend.id, friend.node, PairingType::Direct).await;
	assert!(f.can_read(friend).await);

	// A node that is only pairing has a device ID and no pairing.
	let registry = f.core.networking().unwrap().device_registry();
	let node = iroh::SecretKey::generate().public();
	registry
		.write()
		.await
		.start_pairing(
			Uuid::new_v4(),
			node,
			Uuid::new_v4(),
			iroh::EndpointAddr::new(node),
		)
		.unwrap();
	let id = Uuid::new_v4();
	assert!(!f.can_read(Peer { id, node }).await);
	let state = library_frame(LibraryMessage::DiscoveryRequest {
		request_id: Uuid::nil(),
	});
	assert!(f
		.send(Peer { id, node }, "messaging", vec![state])
		.await
		.is_empty());
	f.core.shutdown().await.unwrap();
}

#[tokio::test]
async fn a_path_that_leads_out_of_the_library_is_refused() {
	let f = fixture().await;
	let friend = f.pair(PairingType::Direct).await;
	f.give(friend, "editor").await;
	let outside = f.dir.path().join("outside");
	std::fs::create_dir(&outside).unwrap();
	std::fs::write(outside.join("secret.txt"), "the report").unwrap();
	assert!(!f.read(friend, &outside.join("secret.txt")).await);
	let around = f.folder.join("..").join("outside").join("secret.txt");
	assert!(!f.read(friend, &around).await);
	#[cfg(unix)]
	{
		let link = f.folder.join("link");
		std::os::unix::fs::symlink(&outside, &link).unwrap();
		assert!(!f.read(friend, &link.join("secret.txt")).await);
		f.send(friend, "file_transfer", push(&link.join("planted.txt")))
			.await;
		assert!(!outside.join("planted.txt").exists());
	}
	f.send(friend, "file_transfer", push(&f.folder.join("planted.txt")))
		.await;
	assert!(f.folder.join("planted.txt").exists());
	f.core.shutdown().await.unwrap();
}

#[tokio::test]
async fn an_introduced_device_gets_nothing_before_the_user_answers() {
	let f = fixture().await;
	let introduced = f.pair(PairingType::Proxied).await;
	let paired = f.pair(PairingType::Direct).await;
	let switch = json!({ "library_id": f.library.id(), "role": "viewer" });
	let method = "action:access.set_every_paired_device.input";
	rpc(&f.core, None, method, switch).await;
	assert!(f.can_read(paired).await);
	assert!(!f.can_read(introduced).await);
	let listed = rpc(&f.core, None, "query:access.devices", json!({})).await;
	let row = |peer: Peer| {
		let devices = listed.as_array().unwrap();
		devices
			.iter()
			.find(|d| d["device_id"] == json!(peer.id))
			.unwrap()
			.clone()
	};
	assert_eq!(row(introduced)["introduced"], true);
	assert_eq!(row(introduced)["choice"], json!(null));
	assert_eq!(row(paired)["introduced"], false);

	// An answer is what was missing, also one that adds nothing of its own.
	let none = json!({ "type": "libraries", "libraries": [] });
	f.choose(introduced, none).await;
	assert!(f.can_read(introduced).await);

	// Paired again is another pairing, and asked about again.
	f.pair_as(introduced.id, introduced.node, PairingType::Proxied)
		.await;
	assert!(
		f.can_read(introduced).await,
		"the same secret, the same pairing"
	);
	let registry = f.core.networking().unwrap().device_registry();
	registry
		.write()
		.await
		.forget_paired_device(introduced.id)
		.await
		.unwrap();
	f.core.context.access.forget_device(introduced.id).await;
	f.pair_as(introduced.id, introduced.node, PairingType::Proxied)
		.await;
	assert!(!f.can_read(introduced).await);
	f.core.shutdown().await.unwrap();
}

#[tokio::test]
async fn a_revocation_outlives_a_restart_and_an_older_backup() {
	let f = fixture().await;
	let friend = f.pair(PairingType::Direct).await;
	let gone = f.pair(PairingType::Direct).await;
	f.give(friend, "viewer").await;
	f.give(gone, "editor").await;
	let backup = f.dir.path().join("backup");
	f.library
		.export_backup(&backup, false, false)
		.await
		.unwrap();
	f.choose(gone, json!({ "type": "libraries", "libraries": [] }))
		.await;
	assert!(f.can_read(friend).await && !f.can_read(gone).await);

	// The library is replaced by its backup, on the same device.
	let folder = f.library.path().to_path_buf();
	let Fixture {
		core,
		library,
		dir,
		folder: location,
	} = f;
	core.libraries.close_library(library.id()).await.unwrap();
	drop(library);
	std::fs::remove_dir_all(&folder).unwrap();
	let context = core.context.clone();
	let library = core
		.libraries
		.restore_library(&backup, context, None)
		.await
		.unwrap();
	let f = Fixture {
		core,
		library,
		folder: location,
		dir,
	};
	assert!(f.can_read(friend).await);
	assert!(!f.can_read(gone).await, "the backup knows an older state");

	// A restart reads the same from the key store.
	let Fixture {
		core,
		library,
		dir,
		folder,
	} = f;
	let (id, data) = (library.id(), dir.path().join("core"));
	drop(library);
	core.shutdown().await.unwrap();
	drop(core);
	let core = open_core(data).await;
	let library = core.libraries.get_library(id).await.unwrap();
	let f = Fixture {
		core,
		library,
		folder,
		dir,
	};
	assert!(f.can_read(friend).await);
	assert!(!f.can_read(gone).await);

	// On another computer the backup has the records and no rights.
	let other = open_core(f.dir.path().join("other")).await;
	let context = other.context.clone();
	let library = other
		.libraries
		.restore_library(&backup, context, None)
		.await
		.unwrap();
	let about = json!({ "library_id": id });
	let access = rpc(&other, None, "query:access.library", about).await;
	assert_eq!(access["managed_here"], false);
	assert!(access["manager_name"].is_string());
	let elsewhere = Fixture {
		core: other,
		library,
		folder: f.folder.clone(),
		dir: TempDir::new().unwrap(),
	};
	for peer in [friend, gone] {
		elsewhere
			.pair_as(peer.id, peer.node, PairingType::Direct)
			.await;
		let library = elsewhere.library.id();
		let state = library_frame(LibraryMessage::LibraryStateRequest {
			request_id: Uuid::nil(),
			library_id: library,
		});
		let answer = elsewhere.send(peer, "messaging", vec![state]).await;
		assert!(answer.is_empty(), "a computer without access gives none");
	}
	elsewhere.core.shutdown().await.unwrap();
	f.core.shutdown().await.unwrap();
}

#[tokio::test]
async fn access_that_ends_stops_a_file_on_its_way() {
	let f = fixture().await;
	let friend = f.pair(PairingType::Direct).await;
	f.give(friend, "editor").await;
	let target = f.folder.join("planted.txt");
	let [start, chunk, end]: [Vec<u8>; 3] = push(&target).try_into().unwrap();

	let registry = f.core.networking().unwrap().protocol_registry();
	let handler = registry.read().await.get_handler("file_transfer").unwrap();
	let (client, server) = tokio::io::duplex(1 << 20);
	let (server_read, server_write) = tokio::io::split(server);
	let (mut client_read, mut client_write) = tokio::io::split(client);
	let stream = tokio::spawn(async move {
		handler
			.handle_stream(Box::new(server_write), Box::new(server_read), friend.node)
			.await
	});
	client_write.write_all(&start).await.unwrap();
	client_write.write_all(&chunk).await.unwrap();
	// The partial says that the chunk was taken.
	tokio::time::timeout(LIMIT, async {
		while names(&f.folder).len() < 2 {
			tokio::time::sleep(Duration::from_millis(20)).await;
		}
	})
	.await
	.unwrap();
	f.choose(friend, json!({ "type": "nothing" })).await;
	client_write.write_all(&end).await.unwrap();
	client_write.shutdown().await.unwrap();
	let mut answer = Vec::new();
	client_read.read_to_end(&mut answer).await.unwrap();
	tokio::time::timeout(LIMIT, stream).await.unwrap().unwrap();
	assert!(contains(&answer, b"Access denied"));
	// The partial is deleted in the background.
	tokio::time::timeout(LIMIT, async {
		while names(&f.folder).len() > 1 {
			tokio::time::sleep(Duration::from_millis(20)).await;
		}
	})
	.await
	.unwrap();
	assert_eq!(names(&f.folder), BTreeSet::from(["report.txt".into()]));
	f.core.shutdown().await.unwrap();
}

#[tokio::test]
async fn a_copy_stops_when_the_access_ends() {
	let f = fixture().await;
	let friend = f.pair(PairingType::Direct).await;
	f.give(friend, "editor").await;
	let step = async |step: CopyStep| {
		let answer = f
			.send(friend, "file_transfer", vec![copy_frame(step)])
			.await;
		match rmp_serde::from_slice(&answer[5..]).unwrap() {
			FileTransferMessage::CopyAnswer(answer) => answer,
			other => panic!("unexpected {other:?}"),
		}
	};
	let text = |path: &Path| path.to_string_lossy().into_owned();
	let open = || CopyStep::Open {
		folder: text(&f.folder),
		landed: Vec::new(),
	};
	let replace = |item: u64, path: &Path, folder: bool| CopyStep::Begin {
		item,
		path: text(path),
		folder,
		replace: true,
	};
	let end = |item: u64| CopyStep::End {
		item,
		arrived: false,
	};
	let refused = |answer: CopyAnswer| matches!(answer, CopyAnswer::Refused { .. });
	let report = f.folder.join("report.txt");

	assert!(matches!(step(open()).await, CopyAnswer::Ready { .. }));
	let whole = step(replace(1, &f.folder, false)).await;
	assert!(refused(whole), "nothing replaces a location");
	// For a folder, the file that is in its place goes aside at once.
	let answer = step(replace(2, &report, true)).await;
	assert!(matches!(answer, CopyAnswer::Ready { .. }), "{answer:?}");
	assert!(!report.exists(), "the file was set aside");
	// The access ends in the middle. What was set aside still comes back, and the
	// copy that is open does nothing new.
	f.give(friend, "viewer").await;
	assert_eq!(step(end(2)).await, CopyAnswer::PutBack);
	assert!(f.can_read(friend).await);
	for (item, folder) in [(3, false), (4, true)] {
		assert!(refused(step(replace(item, &report, folder)).await));
	}
	let names = vec!["report.txt".into()];
	assert!(refused(step(CopyStep::Landed { names }).await));
	assert!(refused(step(open()).await));
	assert_eq!(std::fs::read(&report).unwrap(), b"the report");
	f.core.shutdown().await.unwrap();
}

/// Version 3.20 writes the messages about shared changes without a place in the log,
/// and later ones with it. The table above has one form of each.
#[tokio::test]
async fn both_forms_of_the_messages_about_shared_changes_ask() {
	use sea_orm::EntityTrait;
	use wing_core::infra::db::entities::tag;
	let f = fixture().await;
	let id = f.library.id();
	let payload = json!({ "canonical_name": "deductible", "aliases": [] });
	rpc(&f.core, Some(id), "action:tags.create.input", payload).await;
	let sync = f.library.sync_service().unwrap();
	let (changes, _) = sync
		.peer_sync()
		.get_shared_changes(None, 100)
		.await
		.unwrap();
	let real = changes.into_iter().find(|c| c.model_type == "tag").unwrap();
	let real = serde_json::to_value(real).unwrap();

	let place = json!({ "epoch": Uuid::from_u128(1), "seq": 1 });
	let requests = |library: Uuid| {
		let old = json!({ "library_id": library, "since_hlc": null, "limit": 100 });
		let mut start = old.clone();
		start["cursor"] = json!("Start");
		let mut after = old.clone();
		after["cursor"] = json!({ "After": place });
		// A clock cannot place the reader in a different epoch.
		let mut over = after.clone();
		over["since_hlc"] = real["hlc"].clone();
		[old, start, after, over].map(|body| json!({ "SharedChangeRequest": body }))
	};
	let stranger = f.pair(PairingType::Direct).await;
	let ask = async |peer: Peer, message: &Value| {
		assert!(serde_json::from_value::<SyncMessage>(message.clone()).is_ok());
		let asked = f.core.context.access.times_asked();
		let answer = f.send(peer, "sync", vec![json_frame(message)]).await;
		let answer = String::from_utf8_lossy(&answer).into_owned();
		(answer, f.core.context.access.times_asked() > asked)
	};

	let nowhere = Uuid::new_v4();
	for (here, missing) in requests(id).iter().zip(&requests(nowhere)) {
		let (answer, asked) = ask(stranger, here).await;
		assert!(asked, "{here}");
		assert!(answer.contains("not present on this device"), "{answer}");
		let (same, _) = ask(stranger, missing).await;
		assert_eq!(
			answer.replace(&id.to_string(), "<library>"),
			same.replace(&nowhere.to_string(), "<library>")
		);
	}

	// The switch of the library lets every paired device read, also an old one.
	let switch = json!({ "library_id": id, "role": "viewer" });
	let method = "action:access.set_every_paired_device.input";
	rpc(&f.core, None, method, switch).await;
	let [old, start, after, over] = requests(id);
	let (answer, _) = ask(stranger, &old).await;
	assert!(answer.contains("deductible"), "{answer}");
	let response = |answer: &str| {
		let json = &answer[answer.find('{').unwrap()..];
		let mut answer: Value = serde_json::from_str(json).unwrap();
		answer["SharedChangeResponse"].take()
	};
	let legacy = response(&answer);
	for field in ["position", "state", "deleted", "left_out"] {
		assert!(legacy.get(field).is_none(), "legacy response has {field}");
	}
	for message in [start, after, over] {
		let (answer, _) = ask(stranger, &message).await;
		let page = response(&answer);
		let epoch: Uuid = serde_json::from_value(page["position"]["epoch"].clone()).unwrap();
		assert_ne!(json!(epoch), place["epoch"]);
		let tags = page["current_state"]["tag"].as_array().unwrap();
		assert!(tags
			.iter()
			.any(|row| row["data"]["canonical_name"] == "deductible"));
	}

	// A viewer changes nothing, whatever form its change has.
	let planted = |name: &str| {
		let mut entry = real.clone();
		entry["record_uuid"] = json!(Uuid::new_v4());
		entry["data"]["uuid"] = entry["record_uuid"].clone();
		entry["data"]["canonical_name"] = json!(name);
		entry
	};
	let writes = |who: &str| {
		let (old, new) = (format!("{who} old"), format!("{who} new"));
		let gone = json!({
			"model_type": "tag",
			"record_uuid": real["record_uuid"],
			"hlc": HLC::now(Uuid::from_u128(9), &SystemTimeSource).to_string(),
		});
		let answer = json!({
			"library_id": id,
			"entries": [planted(&format!("{who} answer"))],
			"current_state": null,
			"has_more": false,
			"position": place,
			"deleted": [gone],
		});
		[
			json!({ "SharedChange": { "library_id": id, "entry": planted(&old) } }),
			json!({ "SharedChange": {
				"library_id": id, "entry": planted(&new), "position": place,
			} }),
			json!({ "SharedChangeResponse": answer }),
		]
	};
	let tags = async || {
		let rows = tag::Entity::find().all(f.library.db().conn()).await;
		let names = rows.unwrap().into_iter().map(|row| row.canonical_name);
		names.collect::<BTreeSet<_>>()
	};
	let mut expected = tags().await;
	assert!(expected.contains("deductible"));
	for message in writes("viewer") {
		let (answer, asked) = ask(stranger, &message).await;
		assert!(asked && answer.is_empty(), "{answer}");
	}
	assert_eq!(tags().await, expected);
	f.give(stranger, "editor").await;
	for message in &writes("editor")[..2] {
		ask(stranger, message).await;
	}
	expected.extend(["editor old".into(), "editor new".into()]);
	tokio::time::timeout(LIMIT, async {
		while tags().await != expected {
			tokio::time::sleep(Duration::from_millis(50)).await;
		}
	})
	.await
	.expect("the changes of an editor arrive");
	f.core.shutdown().await.unwrap();
}

#[tokio::test]
async fn jobs_of_a_library_are_told_only_to_devices_with_access() {
	// Indexing a location would add unrelated job reports to both subscriptions.
	let f = unindexed_fixture().await;
	let library = f.library.id();
	let friend = f.pair(PairingType::Direct).await;
	let stranger = f.pair(PairingType::Direct).await;
	f.give(friend, "viewer").await;
	let registry = f.core.networking().unwrap().protocol_registry();
	let handler = registry.read().await.get_handler("job_activity").unwrap();
	let subscribe = |peer: Peer| {
		let handler = handler.clone();
		async move {
			let (mut client, server) = tokio::io::duplex(1 << 16);
			let (read, write) = tokio::io::split(server);
			tokio::spawn(async move {
				handler
					.handle_stream(Box::new(write), Box::new(read), peer.node)
					.await
			});
			let message = JobActivityMessage::Subscribe {
				library_id: Some(library),
			};
			let frame = framed(rmp_serde::to_vec(&message).unwrap());
			client.write_all(&frame).await.unwrap();
			client
		}
	};
	// A task of its own reads each stream, so that no wait cuts a frame in two.
	let hears = async |peer: Peer| {
		let mut stream = subscribe(peer).await;
		let (heard, hears) = tokio::sync::mpsc::unbounded_channel();
		tokio::spawn(async move {
			let mut size = [0; 4];
			while stream.read_exact(&mut size).await.is_ok() {
				let mut body = vec![0; u32::from_be_bytes(size) as usize];
				if stream.read_exact(&mut body).await.is_err() {
					return;
				}
				let message = rmp_serde::from_slice::<JobActivityMessage>(&body).unwrap();
				let JobActivityMessage::JobEvent {
					library_id,
					event: RemoteJobEvent::JobQueued {
						job_id, job_type, ..
					},
					..
				} = message
				else {
					continue;
				};
				if job_id == "job" && heard.send((library_id, job_type)).is_err() {
					return;
				}
			}
		});
		hears
	};
	let mut friend_hears = hears(friend).await;
	let mut stranger_hears = hears(stranger).await;

	f.core
		.context
		.job_owners
		.record("job", f.library.sharing_gate());
	let tell = |job_type: &str| {
		f.core.events.emit(Event::JobQueued {
			job_id: "job".into(),
			job_type: job_type.into(),
			device_id: Uuid::nil(),
		})
	};
	// Repeated until the subscription is stored.
	tokio::time::timeout(LIMIT, async {
		loop {
			tell("indexer");
			let wait = Duration::from_millis(200);
			if let Ok(heard) = tokio::time::timeout(wait, friend_hears.recv()).await {
				assert_eq!(heard.unwrap(), (library, "indexer".into()));
				break;
			}
		}
	})
	.await
	.unwrap();
	// Events keep their order, so nothing from before is on its way after this one.
	tell("the last one");
	tokio::time::timeout(LIMIT, async {
		while friend_hears.recv().await.unwrap().1 != "the last one" {}
	})
	.await
	.unwrap();

	// The stranger is let in now. The first job that it hears of is a later one.
	f.give(stranger, "viewer").await;
	let heard = tokio::time::timeout(LIMIT, async {
		loop {
			tell("later");
			let wait = Duration::from_millis(200);
			if let Ok(heard) = tokio::time::timeout(wait, stranger_hears.recv()).await {
				break heard.unwrap();
			}
		}
	})
	.await
	.unwrap();
	assert_eq!(heard, (library, "later".into()));
	f.core.shutdown().await.unwrap();
}

#[tokio::test]
async fn a_delete_asks_before_it_is_ever_delivered() {
	let f = fixture().await;
	let friend = f.pair(PairingType::Direct).await;
	let stranger = f.pair(PairingType::Direct).await;
	f.give(friend, "viewer").await;
	let file = f.folder.join("report.txt");
	let delete = |path: &Path| {
		framed(
			rmp_serde::to_vec(&FileDeleteMessage::Request {
				paths: vec![WingPath::local(path)],
				mode: DeleteMode::Permanent,
				request_id: Uuid::nil(),
			})
			.unwrap(),
		)
	};
	let handler: Arc<dyn ProtocolHandler> = Arc::new(FileDeleteProtocolHandler::with_context(
		f.core.context.clone(),
	));
	for peer in [stranger, friend] {
		let answer = speak(handler.clone(), peer.node, vec![delete(&file)]).await;
		assert!(!answer.is_empty());
		assert!(file.exists(), "neither a stranger nor a viewer deletes");
	}
	let missing = f.folder.join("missing.txt");
	let same = |answer: Vec<u8>, path: &Path| {
		String::from_utf8_lossy(&answer).replace(&*path.to_string_lossy(), "")
	};
	let real = speak(handler.clone(), stranger.node, vec![delete(&file)]).await;
	let none = speak(handler.clone(), stranger.node, vec![delete(&missing)]).await;
	assert_eq!(
		same(real, &file).contains("Access denied"),
		same(none, &missing).contains("Access denied")
	);
	f.give(friend, "editor").await;
	speak(handler, friend.node, vec![delete(&file)]).await;
	assert!(!file.exists());
	f.core.shutdown().await.unwrap();
}

#[tokio::test]
async fn a_library_from_another_device_waits_for_the_user() {
	let f = fixture().await;
	let introduced = f.pair(PairingType::Proxied).await;
	let refused = f.pair(PairingType::Direct).await;
	f.choose(refused, json!({ "type": "nothing" })).await;
	let create = |peer: Peer, device: Uuid| {
		let id = Uuid::new_v4();
		let message = json!({
			"type": "create_shared_library_request",
			"request_id": Uuid::nil(),
			"library_id": id,
			"library_name": "Theirs",
			"requesting_device_id": device,
			"requesting_device_name": "Visitor",
			"requesting_device_slug": "visitor",
			"requesting_device_os": "Linux",
		});
		let frame = library_frame(serde_json::from_value(message).unwrap());
		let f = &f;
		async move {
			let answer = f.send(peer, "messaging", vec![frame]).await;
			let here = f.core.libraries.get_library(id).await.is_some();
			(here, String::from_utf8_lossy(&answer).into_owned())
		}
	};
	let (here, answer) = create(introduced, introduced.id).await;
	assert!(
		!here && answer.contains("Waiting for an answer"),
		"{answer}"
	);
	let (here, answer) = create(refused, refused.id).await;
	assert!(!here && answer.contains("Access denied"), "{answer}");
	let requests = rpc(&f.core, None, "query:access.requests", json!(null)).await;
	assert_eq!(requests.as_array().unwrap().len(), 1, "{requests}");
	assert_eq!(requests[0]["question"]["type"], "library");
	assert_eq!(requests[0]["question"]["library_name"], "Theirs");
	let no = json!({ "request_id": requests[0]["id"], "accept": false });
	rpc(&f.core, None, "action:access.answer_request.input", no).await;
	let requests = rpc(&f.core, None, "query:access.requests", json!(null)).await;
	assert_eq!(requests, json!([]));

	// A device that this user paired brings one without a question. It is not a
	// manager of anything here by that, and gives no other device's name.
	let paired = f.pair(PairingType::Direct).await;
	let (here, answer) = create(paired, introduced.id).await;
	assert!(!here, "in the name of another device: {answer}");
	let (here, answer) = create(paired, paired.id).await;
	assert!(here, "{answer}");
	assert!(!f.can_read(paired).await);
	f.core.shutdown().await.unwrap();
}

#[tokio::test]
async fn records_reach_only_devices_with_access() {
	let f = fixture().await;
	let friend = f.pair(PairingType::Direct).await;
	let stranger = f.pair(PairingType::Direct).await;
	f.give(friend, "viewer").await;
	let offer = |library_id: Uuid| {
		json_frame(&Message::Access(AccessMessage::Offer {
			library_id,
			root: None,
			have: vec![],
		}))
	};
	let library = f.library.id();
	let asked = f.core.context.access.times_asked();
	let answer = f.send(stranger, "messaging", vec![offer(library)]).await;
	assert!(f.core.context.access.times_asked() > asked);
	let missing = f
		.send(stranger, "messaging", vec![offer(Uuid::new_v4())])
		.await;
	assert_eq!(answer, missing);
	let answer = f.send(friend, "messaging", vec![offer(library)]).await;
	assert!(contains(&answer, b"signatures"));

	// A stranger cannot leave anything, and a viewer cannot make itself more.
	let count = async || {
		f.core
			.context
			.access
			.records(library)
			.await
			.unwrap()
			.1
			.len()
	};
	let before = count().await;
	let records = AccessMessage::Records {
		library_id: library,
		records: vec!["{\"version\":7}".into(), "junk".into()],
	};
	let frame = json_frame(&Message::Access(records));
	f.send(stranger, "messaging", vec![frame.clone()]).await;
	assert_eq!(count().await, before);
	f.send(friend, "messaging", vec![frame]).await;
	assert_eq!(count().await, before + 1, "a later version is passed on");
	f.core.shutdown().await.unwrap();
}

#[tokio::test]
async fn messages_about_access_have_a_limit_of_their_own() {
	let f = fixture().await;
	let friend = f.pair(PairingType::Direct).await;
	f.give(friend, "viewer").await;
	let answer_to = async |mebibytes: usize| {
		let records = AccessMessage::Records {
			library_id: f.library.id(),
			records: vec!["x".repeat(1 << 20); mebibytes],
		};
		let frame = json_frame(&Message::Access(records));
		f.send(friend, "messaging", vec![frame]).await
	};
	assert!(contains(&answer_to(11).await, b"received"));
	// Below the limit of other messages, which is 16 MiB.
	assert!(answer_to(13).await.is_empty(), "the stream ends");
	assert!(
		contains(&answer_to(1).await, b"received"),
		"only the stream"
	);
	f.core.shutdown().await.unwrap();
}

#[tokio::test]
async fn a_device_that_is_removed_from_the_library_has_no_grant_left() {
	let f = fixture().await;
	let friend = f.pair(PairingType::Direct).await;
	f.give(friend, "editor").await;
	assert!(f.can_read(friend).await);
	let payload = json!({ "device_id": friend.id, "remove_from_library": true });
	rpc(&f.core, None, "action:network.device.revoke.input", payload).await;
	// Paired again with the same key, it starts from nothing.
	f.pair_as(friend.id, friend.node, PairingType::Direct).await;
	assert!(!f.can_read(friend).await);
	f.core.shutdown().await.unwrap();
}

#[tokio::test]
async fn a_copy_finds_its_device_while_another_one_connects() {
	let f = fixture().await;
	let friend = f.pair(PairingType::Direct).await;
	let registry = f.core.networking().unwrap().device_registry();
	let connecting = registry.write().await;
	assert_eq!(f.library.resolve_device_slug("visitor"), Some(friend.id));
	drop(connecting);
	f.core.shutdown().await.unwrap();
}

#[tokio::test]
async fn what_every_paired_device_has_does_not_stay_in_silence() {
	let f = fixture().await;
	let friend = f.pair(PairingType::Direct).await;
	let id = f.library.id();
	let switch = async |role: Value| {
		let payload = json!({ "library_id": id, "role": role });
		let method = "action:access.set_every_paired_device.input";
		rpc(&f.core, None, method, payload).await
	};
	let only = async |role: Option<&str>| {
		let libraries: Vec<Value> = role
			.iter()
			.map(|role| json!({ "library_id": id, "role": role }))
			.collect();
		let choice = json!({ "type": "libraries", "libraries": libraries });
		f.choose(friend, choice).await
	};
	// The default library is listed too.
	let shown = |answer: &Value| {
		let libraries = answer["access"]["libraries"].as_array().unwrap();
		let library = libraries.iter().find(|l| l["library_id"] == json!(id));
		library.unwrap().clone()
	};
	switch(json!("editor")).await;

	// Not on the list, and it still sees the library: that has to be said.
	let left_out = only(None).await;
	assert!(f.can_read(friend).await);
	assert_eq!(left_out["unchanged"][0]["library_id"], json!(id));
	let cause = json!({ "type": "every_paired_device", "role": "editor" });
	assert_eq!(left_out["unchanged"][0]["cause"], cause, "{left_out}");
	let reason = left_out["unchanged"][0]["reason"].as_str().unwrap();
	assert!(reason.contains("every paired device"), "{reason}");
	let library = shown(&left_out);
	assert_eq!(library["role"], "editor");
	assert_eq!(library["given"], json!(null), "{library}");
	assert_eq!(library["every_paired_device"], "editor");

	// The smaller role is written down, and the larger one counts.
	let viewer = only(Some("viewer")).await;
	assert_eq!(viewer["unchanged"][0]["cause"], cause, "{viewer}");
	let library = shown(&viewer);
	assert_eq!(library["role"], "editor");
	assert_eq!(library["given"], "viewer");

	// Nothing is left to report when the choice and the switch agree.
	assert_eq!(only(Some("editor")).await["unchanged"], json!([]));
	assert_eq!(shown(&only(Some("viewer")).await)["given"], "viewer");
	switch(json!(null)).await;
	let viewer = only(Some("viewer")).await;
	assert_eq!(viewer["unchanged"], json!([]));
	let library = shown(&viewer);
	assert_eq!(library["role"], "viewer");
	assert_eq!(library["every_paired_device"], json!(null));

	// "Nothing" is stronger than the switch.
	switch(json!("viewer")).await;
	let nothing = f.choose(friend, json!({ "type": "nothing" })).await;
	assert_eq!(nothing["unchanged"], json!([]));
	assert_eq!(shown(&nothing)["role"], json!(null));
	assert!(!f.can_read(friend).await);
	f.core.shutdown().await.unwrap();
}

#[tokio::test]
async fn a_library_that_cannot_be_made_here_says_nothing_about_this_device() {
	let f = fixture().await;
	let friend = f.pair(PairingType::Direct).await;
	// No file system takes a folder with such a name.
	let message = json!({
		"type": "create_shared_library_request",
		"request_id": Uuid::nil(),
		"library_id": Uuid::new_v4(),
		"library_name": "x".repeat(4000),
		"requesting_device_id": friend.id,
		"requesting_device_name": "Visitor",
		"requesting_device_slug": "visitor",
		"requesting_device_os": "Linux",
	});
	let frame = library_frame(serde_json::from_value(message).unwrap());
	let answer = f.send(friend, "messaging", vec![frame]).await;
	let answer = String::from_utf8(answer[4..].to_vec()).unwrap();
	let answer: Value = serde_json::from_str(&answer).unwrap();
	let answer = &answer["Library"];
	assert_eq!(answer["success"], false, "{answer}");
	assert_eq!(
		answer["message"], "The other device could not make the library",
		"no path and no error of the system"
	);
	f.core.shutdown().await.unwrap();
}

/// A device announces the slug of its own `device.json` each time, also when the library gave it
/// another one. The library refuses two devices with one slug, so the whole update was lost.
#[tokio::test]
async fn a_device_that_registers_again_keeps_the_slug_that_the_library_gave_it() {
	use sea_orm::{ActiveModelTrait, ActiveValue::Set, EntityTrait};
	use wing_core::infra::db::entities::device;

	let f = unindexed_fixture().await;
	let db = f.library.db().conn();
	let own = device::Entity::find().one(db).await.unwrap().unwrap();
	let slug = own.slug.clone();
	let own_slug = format!("{slug}-2");
	let mut renamed = device::ActiveModel::from(own);
	renamed.slug = Set(own_slug.clone());
	renamed.update(db).await.unwrap();

	let first = f.pair(PairingType::Direct).await;
	let third = f.pair(PairingType::Direct).await;
	for peer in [first, third] {
		f.give(peer, "editor").await;
	}
	let register = async |peer: Peer, announced: &str, name: &str| {
		let request = LibraryMessage::RegisterDeviceRequest {
			request_id: Uuid::new_v4(),
			library_id: Some(f.library.id()),
			device_id: peer.id,
			device_name: name.to_string(),
			device_slug: announced.to_string(),
			os_name: "Linux".to_string(),
			os_version: None,
			hardware_model: None,
			cpu_model: None,
			cpu_architecture: None,
			cpu_cores_physical: None,
			cpu_cores_logical: None,
			cpu_frequency_mhz: None,
			memory_total_bytes: None,
			form_factor: None,
			manufacturer: None,
			gpu_models: None,
			boot_disk_type: None,
			boot_disk_capacity_bytes: None,
			swap_total_bytes: None,
		};
		let answer = f
			.send(peer, "messaging", vec![library_frame(request)])
			.await;
		assert!(contains(&answer, br#""success":true"#), "{announced}");
	};
	register(first, &slug, "First").await;
	register(third, "laptop", "Laptop").await;
	for (announced, name, expected) in [
		(slug.as_str(), "Third", format!("{slug}-3")),
		("desk", "Desk", "desk".to_string()),
		(&own_slug, "Second", format!("{own_slug}-2")),
	] {
		register(third, announced, name).await;
		let devices = device::Entity::find().all(db).await.unwrap();
		let row = devices
			.iter()
			.find(|device| device.uuid == third.id)
			.unwrap();
		assert_eq!((&*row.name, &*row.slug), (name, &*expected));
		let own = devices.iter().find(|d| d.slug == own_slug).unwrap();
		assert_eq!(own.uuid, f.library.this_device());
	}
	f.core.shutdown().await.unwrap();
}

#[tokio::test]
async fn a_device_that_registers_again_takes_no_address_of_another_one() {
	use sea_orm::EntityTrait;
	use wing_core::infra::db::entities::device;
	let f = fixture().await;
	let laptop = f.pair(PairingType::Direct).await;
	let thief = f.pair(PairingType::Direct).await;
	for peer in [laptop, thief] {
		f.give(peer, "editor").await;
	}
	let register = async |peer: Peer, slug: &str| {
		let message = json!({
			"type": "register_device_request",
			"request_id": Uuid::nil(),
			"library_id": f.library.id(),
			"device_id": peer.id,
			"device_name": slug,
			"device_slug": slug,
			"os_name": "Linux",
		});
		let frame = library_frame(serde_json::from_value(message).unwrap());
		let answer = f.send(peer, "messaging", vec![frame]).await;
		assert!(contains(&answer, br#""success":true"#));
	};
	let slugs = async || {
		let rows = device::Entity::find().all(f.library.db().conn()).await;
		let rows = rows.unwrap().into_iter().map(|row| (row.uuid, row.slug));
		rows.collect::<std::collections::HashMap<_, _>>()
	};
	register(laptop, "laptop").await;
	register(thief, "phone").await;
	let own = f.core.device.device_id().unwrap();
	let mut expected = slugs().await;
	assert_eq!(expected[&laptop.id], "laptop");

	register(thief, "laptop").await;
	expected.insert(thief.id, "laptop-2".into());
	assert_eq!(slugs().await, expected);
	let taken = expected[&own].clone();
	register(thief, &taken).await;
	expected.insert(thief.id, format!("{taken}-2"));
	assert_eq!(slugs().await, expected);
	// Its own address is not taken from it.
	register(laptop, "laptop").await;
	register(thief, &taken).await;
	assert_eq!(slugs().await, expected);
	f.library.reload_device_cache().await.unwrap();
	assert_eq!(f.library.resolve_device_slug("laptop"), Some(laptop.id));
	f.core.shutdown().await.unwrap();
}

/// Collects what is logged on this thread.
#[derive(Clone, Default)]
struct Log(Arc<std::sync::Mutex<Vec<u8>>>);

impl std::io::Write for Log {
	fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
		self.0.lock().unwrap().extend(bytes);
		Ok(bytes.len())
	}

	fn flush(&mut self) -> std::io::Result<()> {
		Ok(())
	}
}

#[tokio::test]
async fn no_part_of_a_session_key_is_logged() {
	use wing_core::service::network::protocol::FileTransferProtocolHandler;
	let f = fixture().await;
	let friend = f.pair(PairingType::Direct).await;
	let registry = f.core.networking().unwrap().protocol_registry();
	let handler = registry.read().await.get_handler("file_transfer").unwrap();
	let handler = handler
		.as_any()
		.downcast_ref::<FileTransferProtocolHandler>()
		.unwrap();

	let log = Log::default();
	let writer = log.clone();
	let everything = tracing_subscriber::fmt()
		.with_max_level(tracing::Level::TRACE)
		.with_writer(move || writer.clone())
		.finish();
	let listening = tracing::subscriber::set_default(everything);
	tracing::debug!("the log is on");
	let keys = handler
		.get_session_keys_for_device(friend.id)
		.await
		.unwrap();
	drop(listening);

	let log = String::from_utf8(log.0.lock().unwrap().clone()).unwrap();
	assert!(log.contains("the log is on"));
	for key in [&keys.send_key, &keys.receive_key] {
		let start = &key[..3];
		assert!(!log.contains(&hex::encode(start)), "{log}");
		let numbers = format!("{start:?}");
		assert!(!log.contains(numbers.trim_matches(['[', ']'])), "{log}");
	}
	f.core.shutdown().await.unwrap();
}

#[tokio::test]
async fn no_operation_names_a_second_manager() {
	let f = fixture().await;
	let friend = f.pair(PairingType::Direct).await;
	let manager = json!([{ "library_id": f.library.id(), "role": "manager" }]);
	for choice in [
		json!({ "type": "everything", "role": "manager" }),
		json!({ "type": "libraries", "libraries": manager }),
	] {
		let payload = json!({ "device_id": friend.id, "choice": choice });
		let method = "action:access.set_device.input";
		let error = try_rpc(&f.core, None, method, payload).await.unwrap_err();
		assert!(error.contains("recovery way"), "{error}");
	}
	let payload = json!({ "library_id": f.library.id(), "role": "manager" });
	let method = "action:access.set_every_paired_device.input";
	assert!(try_rpc(&f.core, None, method, payload).await.is_err());
	assert!(!f.can_read(friend).await);
	f.core.shutdown().await.unwrap();
}

#[tokio::test]
async fn a_joining_device_waits_for_the_manager_records() {
	let f = fixture().await;
	let friend = f.pair(PairingType::Direct).await;
	let registry = f.core.networking().unwrap().device_registry();
	let peer = registry.read().await.paired_peer(friend.id).unwrap();
	let access = &f.core.context.access;
	access.joined(&f.library, &peer).await.unwrap();
	for alone in [false, true] {
		assert!(access.manage(&f.library, alone).await.is_err());
		assert!(access
			.overview(f.library.id())
			.await
			.unwrap()
			.decision
			.is_none());
	}
	f.core.shutdown().await.unwrap();
}
