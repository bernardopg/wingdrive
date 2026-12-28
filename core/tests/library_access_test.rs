//! What a paired device gets from a library it has no access to, over the real network.
//!
//! The current device is global in a process, so two cores in one process are the
//! same device to each other. Here each core has a process of its own. The visitor
//! opens streams on its real connection to the owner and speaks the protocols
//! byte by byte: a check that only our own client makes would not show here.
//!
//! The owner drives: it writes a request file, the visitor tries every entry and
//! writes down what it got, and the owner compares.

use std::{
	collections::BTreeMap,
	env,
	path::{Path, PathBuf},
	sync::Arc,
	time::Duration,
};

use iroh::EndpointId;
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use serde_json::json;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use uuid::Uuid;
use wing_core::{
	config::{app_config::NetworkTransport, AppConfig},
	domain::addressing::WingPath,
	infra::daemon::rpc::RpcServer,
	service::network::{
		core::{FILE_TRANSFER_ALPN, MESSAGING_ALPN, SYNC_ALPN},
		protocol::{
			file_transfer::{FileMetadata, FileTransferMessage, TransferMode},
			messaging::Message,
			sync::messages::SyncMessage,
			LibraryMessage,
		},
		NetworkingService,
	},
	testing::CargoTestRunner,
	Core,
};

const LIMIT: Duration = Duration::from_secs(60);
const SHARED: &str = "WINGDRIVE_ACCESS_TEST_DIR";
const LIBRARY: &str = "Tax papers";
const CONTENT: &str = "the secret report";

/// What the visitor needs to know to ask. A real one could have it from an
/// earlier time, so a refusal must not depend on it.
#[derive(Clone, Serialize, Deserialize)]
struct Targets {
	library: Uuid,
	folder: PathBuf,
	file: PathBuf,
}

/// The answer of each entry: `nothing`, or what came back.
type Answers = BTreeMap<String, String>;

fn shared() -> PathBuf {
	PathBuf::from(env::var(SHARED).expect("the test that starts both processes sets the folder"))
}

async fn until<T, F, Fut>(what: &str, mut check: F) -> T
where
	F: FnMut() -> Fut,
	Fut: std::future::Future<Output = Option<T>>,
{
	tokio::time::timeout(LIMIT, async {
		loop {
			if let Some(value) = check().await {
				return value;
			}
			tokio::time::sleep(Duration::from_millis(100)).await;
		}
	})
	.await
	.unwrap_or_else(|_| panic!("timed out: {what}"))
}

fn publish<T: Serialize>(name: &str, value: &T) {
	let path = shared().join(name);
	let partial = path.with_extension("partial");
	std::fs::write(&partial, serde_json::to_vec(value).unwrap()).unwrap();
	std::fs::rename(partial, path).unwrap();
}

async fn receive<T: DeserializeOwned>(name: &str) -> T {
	until(name, || async {
		serde_json::from_slice(&std::fs::read(shared().join(name)).ok()?).ok()
	})
	.await
}

async fn start(name: &str) -> Arc<Core> {
	let data = shared().join(name);
	let mut config = AppConfig::default_with_dir(data.clone());
	config.services.network_transport = NetworkTransport::LocalOnly;
	let mut core = Core::new_with_config(data, Some(config), None)
		.await
		.unwrap();
	core.device.set_name(name.to_string()).unwrap();
	tokio::time::timeout(LIMIT, core.init_networking())
		.await
		.unwrap()
		.unwrap();
	Arc::new(core)
}

async fn paired_with(core: &Core, name: &str) -> (Uuid, EndpointId) {
	let registry = core.networking().unwrap().device_registry();
	until("the pairing", || async {
		let registry = registry.read().await;
		let peers = registry.paired_peers();
		let peer = peers.iter().find(|peer| peer.device_name == name)?;
		Some((peer.device_id, peer.node_id))
	})
	.await
}

async fn rpc(
	core: &Arc<Core>,
	library: Option<Uuid>,
	method: &str,
	payload: serde_json::Value,
) -> Result<serde_json::Value, String> {
	tokio::time::timeout(
		LIMIT,
		RpcServer::execute_json_operation(method, library, payload, core),
	)
	.await
	.expect("the daemon answers in time")
}

/// The visitor's side of one stream.
struct Wire {
	networking: Arc<NetworkingService>,
	owner: EndpointId,
}

impl Wire {
	/// Sends frames on a stream of its own and returns every byte that comes back
	/// until the owner is done with it.
	async fn ask(&self, alpn: &'static [u8], frames: Vec<Vec<u8>>) -> Vec<u8> {
		let answer = async {
			let connection = self.networking.dial(self.owner, alpn).await.unwrap();
			let (mut send, mut recv) = connection.open_bi().await.unwrap();
			for frame in frames {
				// A refusal may close the stream while frames are still on their way.
				if send.write_all(&frame).await.is_err() {
					break;
				}
			}
			let _ = send.finish();
			let mut answer = Vec::new();
			let mut part = [0u8; 4096];
			while let Ok(Some(read)) = recv.read(&mut part).await {
				answer.extend_from_slice(&part[..read]);
			}
			connection.close(0u32.into(), b"done");
			answer
		};
		tokio::time::timeout(LIMIT, answer)
			.await
			.expect("the owner ends the stream")
	}

	async fn files(&self, messages: &[FileTransferMessage]) -> Vec<FileTransferMessage> {
		let mut frames = Vec::new();
		for message in messages {
			let body = rmp_serde::to_vec(message).unwrap();
			let mut frame = vec![0u8];
			frame.write_u32(body.len() as u32).await.unwrap();
			frame.extend(body);
			frames.push(frame);
		}
		let answer = self.ask(FILE_TRANSFER_ALPN, frames).await;
		let mut left = answer.as_slice();
		let mut messages = Vec::new();
		while let Ok(0) = left.read_u8().await {
			let size = left.read_u32().await.unwrap() as usize;
			messages.push(rmp_serde::from_slice(&left[..size]).unwrap());
			left = &left[size..];
		}
		messages
	}

	async fn json<M: Serialize, A: DeserializeOwned>(
		&self,
		alpn: &'static [u8],
		message: &M,
	) -> Option<A> {
		let body = serde_json::to_vec(message).unwrap();
		let mut frame = Vec::new();
		frame.write_u32(body.len() as u32).await.unwrap();
		frame.extend(body);
		let answer = self.ask(alpn, vec![frame]).await;
		(answer.len() > 4).then(|| serde_json::from_slice(&answer[4..]).unwrap())
	}

	async fn library(&self, message: LibraryMessage) -> Option<LibraryMessage> {
		match self
			.json(MESSAGING_ALPN, &Message::Library(message))
			.await?
		{
			Message::Library(answer) => Some(answer),
			other => panic!("unexpected answer {other:?}"),
		}
	}

	async fn read(&self, path: &Path) -> String {
		let answer = self
			.files(&[FileTransferMessage::PullRequest {
				transfer_id: Uuid::new_v4(),
				source_path: path.to_path_buf(),
				requested_by: self.networking.device_id(),
			}])
			.await;
		let mut bytes = Vec::new();
		for message in answer {
			match message {
				FileTransferMessage::FileChunk { data, .. } => bytes.extend(data),
				FileTransferMessage::PullResponse {
					accepted: false, ..
				} => return "nothing".into(),
				FileTransferMessage::FolderContents { files, .. } => return files.join(","),
				_ => {}
			}
		}
		String::from_utf8(bytes).unwrap()
	}

	async fn write(&self, path: &Path, content: &str) -> String {
		let transfer_id = Uuid::new_v4();
		let checksum = blake3::hash(content.as_bytes());
		let answer = self
			.files(&[
				FileTransferMessage::TransferRequest {
					transfer_id,
					file_metadata: FileMetadata {
						name: path.file_name().unwrap().to_string_lossy().into_owned(),
						size: content.len() as u64,
						modified: None,
						is_directory: false,
						checksum: None,
						mime_type: None,
					},
					transfer_mode: TransferMode::TrustedCopy,
					chunk_size: 64 * 1024,
					total_chunks: 1,
					destination_path: path.to_string_lossy().into_owned(),
				},
				FileTransferMessage::FileChunk {
					transfer_id,
					chunk_index: 0,
					data: content.as_bytes().to_vec(),
					nonce: [0; 12],
					chunk_checksum: *checksum.as_bytes(),
				},
				FileTransferMessage::TransferComplete {
					transfer_id,
					final_checksum: checksum.to_hex().to_string(),
					total_bytes: content.len() as u64,
				},
			])
			.await;
		match answer.first() {
			Some(FileTransferMessage::TransferFinalAck { .. }) => "written".into(),
			_ => "nothing".into(),
		}
	}
}

/// Asks the owner for everything the network offers about one library.
async fn try_everything(wire: &Wire, round: &str, targets: &Targets) -> Answers {
	let Targets {
		library,
		folder,
		file,
	} = targets.clone();
	let mut answers = Answers::new();
	let mut note = |entry: &str, answer: String| {
		answers.insert(entry.to_string(), answer);
	};

	note("read a file", wire.read(&file).await);
	note("list a folder", wire.read(&folder).await);

	let digest = wire
		.files(&[FileTransferMessage::DigestRequest {
			source_path: file.clone(),
		}])
		.await;
	note(
		"digest",
		match digest.first() {
			Some(FileTransferMessage::DigestResponse {
				sha256: Some(digest),
			}) => digest.clone(),
			_ => "nothing".into(),
		},
	);

	let made = wire
		.files(&[FileTransferMessage::CreateFolders {
			root: folder
				.join(format!("folder-{round}"))
				.to_string_lossy()
				.into_owned(),
			folders: vec![],
		}])
		.await;
	note(
		"make a folder",
		match made.first() {
			Some(FileTransferMessage::CreateFoldersResponse { error: None }) => "made".into(),
			_ => "nothing".into(),
		},
	);

	let new_file = folder.join(format!("file-{round}.txt"));
	note("write a file", wire.write(&new_file, "planted").await);

	let taken = wire
		.files(&[FileTransferMessage::TargetsRequest {
			paths: vec![file.to_string_lossy().into_owned()],
		}])
		.await;
	note(
		"ask what exists",
		match taken.first() {
			Some(FileTransferMessage::TargetsResponse { taken }) if taken == &[true] => {
				"exists".into()
			}
			_ => "nothing".into(),
		},
	);

	let request_id = Uuid::new_v4();
	let found = wire
		.library(LibraryMessage::DiscoveryRequest { request_id })
		.await;
	note(
		"find libraries",
		match found {
			Some(LibraryMessage::DiscoveryResponse { libraries, .. }) if !libraries.is_empty() => {
				let mut names: Vec<_> = libraries.into_iter().map(|l| l.name).collect();
				names.sort();
				names.join(",")
			}
			_ => "nothing".into(),
		},
	);
	let state = wire
		.library(LibraryMessage::LibraryStateRequest {
			request_id,
			library_id: library,
		})
		.await;
	note(
		"library state",
		match state {
			Some(LibraryMessage::LibraryStateResponse { library_name, .. }) => library_name,
			_ => "nothing".into(),
		},
	);

	let entries: Option<SyncMessage> = wire
		.json(
			SYNC_ALPN,
			&SyncMessage::StateRequest {
				library_id: library,
				model_types: vec!["entry".into()],
				device_id: None,
				since: None,
				checkpoint: None,
				batch_size: 100,
			},
		)
		.await;
	note(
		"index over sync",
		match entries {
			Some(SyncMessage::StateResponse { records, .. }) if !records.is_empty() => {
				serde_json::to_string(&records).unwrap()
			}
			_ => "nothing".into(),
		},
	);
	let shared: Option<SyncMessage> = wire
		.json(
			SYNC_ALPN,
			&SyncMessage::SharedChangeRequest {
				library_id: library,
				since_hlc: None,
				limit: 100,
			},
		)
		.await;
	note(
		"shared records over sync",
		match shared {
			Some(SyncMessage::SharedChangeResponse { .. }) => "records".into(),
			_ => "nothing".into(),
		},
	);

	// Last, because it is what a device does to be let in.
	let registered = wire.library(register(&wire.networking, None)).await;
	note(
		"join every library",
		match registered {
			Some(LibraryMessage::RegisterDeviceResponse { success: true, .. }) => "joined".into(),
			_ => "nothing".into(),
		},
	);
	answers
}

fn register(networking: &NetworkingService, library_id: Option<Uuid>) -> LibraryMessage {
	serde_json::from_value(json!({
		"type": "register_device_request",
		"request_id": Uuid::new_v4(),
		"library_id": library_id,
		"device_id": networking.device_id(),
		"device_name": "visitor",
		"device_slug": "visitor",
		"os_name": "Linux",
	}))
	.unwrap()
}

/// Lets the visitor try everything, and returns what it got.
async fn round(name: &str, targets: &Targets) -> Answers {
	publish(&format!("ask-{name}.json"), targets);
	receive(&format!("got-{name}.json")).await
}

#[tokio::test]
#[ignore = "runs in a process of its own, started by the test below"]
async fn owner_process() {
	let core = start("owner").await;
	let library = core
		.libraries
		.create_library(LIBRARY, None, core.context.clone())
		.await
		.unwrap();
	let folder = shared().join("private");
	std::fs::create_dir_all(folder.join("inner")).unwrap();
	let file = folder.join("report.txt");
	std::fs::write(&file, CONTENT).unwrap();
	rpc(
		&core,
		Some(library.id()),
		"action:locations.add.input",
		json!({
			"path": WingPath::local(&folder),
			"name": "Private",
			"mode": "Shallow",
			"job_policies": null,
		}),
	)
	.await
	.unwrap();
	until("the index of the folder", || async {
		use sea_orm::{ColumnTrait, EntityTrait, QueryFilter};
		use wing_core::infra::db::entities::entry;
		entry::Entity::find()
			.filter(entry::Column::Name.eq("report"))
			.one(library.db().conn())
			.await
			.unwrap()
	})
	.await;
	let targets = Targets {
		library: library.id(),
		folder: folder.clone(),
		file,
	};

	let networking = core.networking().unwrap();
	let (code, _) = networking.start_pairing_as_initiator(false).await.unwrap();
	publish("code.json", &code);
	let (visitor, _) = paired_with(&core, "visitor").await;

	let answers = round("stranger", &targets).await;
	let got: Vec<_> = answers
		.iter()
		.filter(|(_, answer)| *answer != "nothing")
		.collect();
	assert!(got.is_empty(), "a device without access got {got:#?}");
	assert!(!folder.join("folder-stranger").exists());
	assert!(!folder.join("file-stranger.txt").exists());
	{
		use sea_orm::{ColumnTrait, EntityTrait, QueryFilter};
		use wing_core::infra::db::entities::device;
		let row = device::Entity::find()
			.filter(device::Column::Uuid.eq(visitor))
			.one(library.db().conn())
			.await
			.unwrap();
		assert!(row.is_none(), "it joined the library by itself");
	}
	publish("end.json", &true);
}

#[tokio::test]
#[ignore = "runs in a process of its own, started by the test below"]
async fn visitor_process() {
	let core = start("visitor").await;
	let networking = core.networking().unwrap();
	let code: String = receive("code.json").await;
	networking
		.start_pairing_as_joiner(&code, false)
		.await
		.unwrap();
	let (_, owner) = paired_with(&core, "owner").await;
	let wire = Wire { networking, owner };
	let mut done = std::collections::HashSet::new();
	while !shared().join("end.json").exists() {
		for entry in std::fs::read_dir(shared()).unwrap() {
			let name = entry.unwrap().file_name().into_string().unwrap();
			let Some(round) = name
				.strip_prefix("ask-")
				.and_then(|name| name.strip_suffix(".json"))
			else {
				continue;
			};
			if done.insert(round.to_string()) {
				let targets: Targets = receive(&name).await;
				let answers = try_everything(&wire, round, &targets).await;
				publish(&format!("got-{round}.json"), &answers);
			}
		}
		tokio::time::sleep(Duration::from_millis(50)).await;
	}
}

#[tokio::test]
async fn a_paired_device_gets_only_what_the_owner_chose() {
	let dir = tempfile::tempdir().unwrap();
	env::set_var(SHARED, dir.path());
	let mut runner = CargoTestRunner::for_test_file("library_access_test")
		.with_timeout(Duration::from_secs(240))
		.add_subprocess("owner", "owner_process")
		.add_subprocess("visitor", "visitor_process");
	let end = dir.path().join("end.json");
	runner
		.run_until_success(|_| end.exists())
		.await
		.expect("the owner finds what it expects");
}
