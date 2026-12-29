//! What a paired device gets from a library it has no access to, over the real network.
//!
//! The current device is global in a process, so two cores in one process are the
//! same device to each other. Here each core has a process of its own. The visitor
//! opens streams on its real connection to the owner and speaks the protocols
//! byte by byte: a check that only our own client makes would not show here.
//!
//! The owner drives: it writes a request file, and the visitor tries every entry,
//! or runs an operation of its own, and writes down what it got.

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
	library::{access::record::Record, Library},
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
	/// A record as this library sends it, to plant one like it.
	record: serde_json::Value,
}

/// An operation for the visitor to run in its own daemon.
#[derive(Serialize, Deserialize)]
struct Call {
	library: Option<Uuid>,
	method: String,
	payload: serde_json::Value,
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
				requested_by: wing_core::device::get_current_device_id(),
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
		mut record,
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
				cursor: None,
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

	// A change that nobody asked for. Nothing answers it; the owner looks for it.
	record["record_uuid"] = json!(Uuid::new_v4());
	record["data"]["uuid"] = record["record_uuid"].clone();
	record["data"]["canonical_name"] = json!(planted(round));
	let change = json!({"SharedChange": {"library_id": library, "entry": record}});
	assert!(serde_json::from_value::<SyncMessage>(change.clone()).is_ok());
	assert!(wire
		.json::<_, SyncMessage>(SYNC_ALPN, &change)
		.await
		.is_none());

	// Last, because it is what a device does to be let in.
	let registered = wire.library(register(None)).await;
	note(
		"join every library",
		match registered {
			Some(LibraryMessage::RegisterDeviceResponse { success: true, .. }) => "joined".into(),
			_ => "nothing".into(),
		},
	);
	answers
}

fn planted(round: &str) -> String {
	format!("planted by {round}")
}

fn register(library_id: Option<Uuid>) -> LibraryMessage {
	serde_json::from_value(json!({
		"type": "register_device_request",
		"request_id": Uuid::new_v4(),
		"library_id": library_id,
		"device_id": wing_core::device::get_current_device_id(),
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

/// Runs an operation in the daemon of the visitor.
async fn visitor_rpc(
	library: Option<Uuid>,
	method: &str,
	payload: serde_json::Value,
) -> Result<serde_json::Value, String> {
	let name = Uuid::new_v4();
	let call = Call {
		library,
		method: method.into(),
		payload,
	};
	publish(&format!("do-{name}.json"), &call);
	receive(&format!("did-{name}.json")).await
}

/// The entries that gave something.
fn given(answers: &Answers) -> Vec<&str> {
	let answered = answers.iter().filter(|(_, answer)| *answer != "nothing");
	answered.map(|(entry, _)| entry.as_str()).collect()
}

const READING: [&str; 8] = [
	"digest",
	"find libraries",
	"index over sync",
	"join every library",
	"library state",
	"list a folder",
	"read a file",
	"shared records over sync",
];
const EVERYTHING: [&str; 11] = [
	"ask what exists",
	"digest",
	"find libraries",
	"index over sync",
	"join every library",
	"library state",
	"list a folder",
	"make a folder",
	"read a file",
	"shared records over sync",
	"write a file",
];

async fn has_tag(library: &Library, name: &str) -> bool {
	use sea_orm::{ColumnTrait, EntityTrait, QueryFilter};
	use wing_core::infra::db::entities::tag;
	tag::Entity::find()
		.filter(tag::Column::CanonicalName.eq(name))
		.one(library.db().conn())
		.await
		.unwrap()
		.is_some()
}

async fn create_tag(core: &Arc<Core>, library: Uuid, name: &str) {
	let payload = json!({ "canonical_name": name, "aliases": [] });
	rpc(core, Some(library), "action:tags.create.input", payload)
		.await
		.unwrap();
}

/// Waits until a tag that the other device made is here.
async fn arrives(library: &Library, name: &str) {
	until(name, || async {
		has_tag(library, name).await.then_some(())
	})
	.await;
}

async fn visitor_has_tag(library: Uuid, name: &str) -> bool {
	let found = visitor_rpc(Some(library), "query:tags.search", json!({ "query": name }))
		.await
		.unwrap();
	found["tags"].to_string().contains(name)
}

async fn arrives_there(library: Uuid, name: &str) {
	until(name, || async {
		visitor_has_tag(library, name).await.then_some(())
	})
	.await;
}

#[tokio::test]
#[ignore = "runs in a process of its own, started by the test below"]
async fn chosen_owner_process() {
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
	create_tag(&core, library.id(), "taxes").await;
	let (changes, _) = library
		.sync_service()
		.unwrap()
		.peer_sync()
		.get_shared_changes(None, 100)
		.await
		.unwrap();
	let record = changes.into_iter().find(|c| c.model_type == "tag").unwrap();
	let targets = Targets {
		library: library.id(),
		folder: folder.clone(),
		file,
		record: serde_json::to_value(record).unwrap(),
	};

	let networking = core.networking().unwrap();
	let (code, _) = networking.start_pairing_as_initiator(false).await.unwrap();
	publish("code.json", &code);
	let (visitor, _) = paired_with(&core, "visitor").await;

	let answers = round("stranger", &targets).await;
	let got = given(&answers);
	assert!(
		got.is_empty(),
		"a device without access got {got:?}: {answers:#?}"
	);
	assert!(!folder.join("folder-stranger").exists());
	assert!(!folder.join("file-stranger.txt").exists());
	assert!(!has_tag(&library, &planted("stranger")).await);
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
	// The owner hears once that it asked.
	let requests = rpc(&core, None, "query:access.requests", json!(null)).await;
	let requests = requests.unwrap();
	assert_eq!(requests.as_array().unwrap().len(), 1, "{requests}");
	assert_eq!(requests[0]["question"]["type"], "look");
	assert_eq!(requests[0]["device_name"], "visitor");

	let choose = |choice: serde_json::Value| {
		let payload = json!({ "device_id": visitor, "choice": choice });
		let core = core.clone();
		async move {
			rpc(&core, None, "action:access.set_device.input", payload)
				.await
				.unwrap()
		}
	};
	let only = |role: &str| {
		let libraries = json!([{ "library_id": library.id(), "role": role }]);
		choose(json!({ "type": "libraries", "libraries": libraries }))
	};

	// A viewer reads and sends no change, not even as somebody else's.
	only("viewer").await;
	let answers = round("viewer", &targets).await;
	assert_eq!(given(&answers), READING, "{answers:#?}");
	assert_eq!(answers["read a file"], CONTENT);
	assert_eq!(
		answers["find libraries"], LIBRARY,
		"the other library has no name"
	);
	assert!(!folder.join("folder-viewer").exists());
	assert!(!folder.join("file-viewer.txt").exists());
	assert!(!has_tag(&library, &planted("viewer")).await);

	only("editor").await;
	let answers = round("editor", &targets).await;
	assert_eq!(given(&answers), EVERYTHING, "{answers:#?}");
	assert_eq!(
		std::fs::read_to_string(folder.join("file-editor.txt")).unwrap(),
		"planted"
	);
	arrives(&library, &planted("editor")).await;

	// "Off" is off, also for a device with access, and also for writes.
	let share = |policy: &str| {
		let payload = json!({ "policy": policy });
		let (core, id) = (core.clone(), library.id());
		async move {
			rpc(
				&core,
				Some(id),
				"action:libraries.set_sharing.input",
				payload,
			)
			.await
			.unwrap()
		}
	};
	share("off").await;
	let answers = round("off", &targets).await;
	assert!(given(&answers).is_empty(), "{answers:#?}");
	assert!(!folder.join("folder-off").exists());
	assert!(!folder.join("file-off.txt").exists());
	assert!(!has_tag(&library, &planted("off")).await);
	share("paired_devices").await;

	choose(json!({ "type": "nothing" })).await;
	let answers = round("nothing", &targets).await;
	assert!(given(&answers).is_empty(), "{answers:#?}");
	assert!(!folder.join("file-nothing.txt").exists());

	// The switch of the library covers it, unless the user said "nothing".
	let switch = |role: serde_json::Value| {
		let payload = json!({ "library_id": library.id(), "role": role });
		let core = core.clone();
		async move {
			rpc(
				&core,
				None,
				"action:access.set_every_paired_device.input",
				payload,
			)
			.await
			.unwrap()
		}
	};
	assert_eq!(
		switch(json!("viewer")).await["every_paired_device"],
		"viewer"
	);
	assert!(given(&round("vetoed", &targets).await).is_empty());
	choose(json!({ "type": "libraries", "libraries": [] })).await;
	let answers = round("everybody", &targets).await;
	assert_eq!(given(&answers), READING, "{answers:#?}");
	switch(json!(null)).await;
	assert!(given(&round("switched-off", &targets).await).is_empty());

	// "Everything" is also a library that is created later.
	choose(json!({ "type": "everything", "role": "editor" })).await;
	core.libraries
		.create_library("Later", None, core.context.clone())
		.await
		.unwrap();
	let answers = round("everything", &targets).await;
	assert_eq!(given(&answers), EVERYTHING, "{answers:#?}");
	assert_eq!(answers["find libraries"], "Later,My Library,Tax papers");
	publish("end.json", &true);
}

/// The devices of one library as a version before the access records left them:
/// each one is registered at the other, and nobody was asked.
async fn register_visitor(library: &Library, id: Uuid, name: &str) {
	use sea_orm::{ActiveModelTrait, ActiveValue::Set};
	use wing_core::{infra::db::entities::device, timestamp::Timestamp};
	let now = Timestamp::now();
	let row = device::ActiveModel {
		id: sea_orm::ActiveValue::NotSet,
		uuid: Set(id),
		name: Set(name.into()),
		slug: Set(name.into()),
		os: Set("Linux".into()),
		network_addresses: Set(json!([])),
		capabilities: Set(json!({})),
		is_online: Set(false),
		last_seen_at: Set(now),
		created_at: Set(now),
		updated_at: Set(now),
		sync_enabled: Set(true),
		..Default::default()
	};
	row.insert(library.db().conn()).await.unwrap();
}

#[tokio::test]
#[ignore = "runs in a process of its own, started by the test below"]
async fn sharing_owner_process() {
	let core = start("owner").await;
	let networking = core.networking().unwrap();
	let (code, _) = networking.start_pairing_as_initiator(false).await.unwrap();
	publish("code.json", &code);
	let (visitor, _) = paired_with(&core, "visitor").await;
	let own = core.device.device_id().unwrap();

	// A library that is shared from here, as the app and the command line do it.
	// Nobody at the visitor has to do anything.
	let library = core
		.libraries
		.create_library(LIBRARY, None, core.context.clone())
		.await
		.unwrap();
	create_tag(&core, library.id(), "before sharing").await;
	let setup = |library: Uuid| {
		json!({
			"localDeviceId": own,
			"remoteDeviceId": visitor,
			"localLibraryId": library,
			"remoteLibraryId": null,
			"action": { "type": "shareLocalLibrary", "libraryName": LIBRARY },
			"leaderDeviceId": own,
		})
	};
	let method = "action:network.sync_setup.input";
	let shared = rpc(&core, None, method, setup(library.id())).await.unwrap();
	assert_eq!(shared["success"], true, "{shared}");
	arrives_there(library.id(), "before sharing").await;
	let about = |id: Uuid| json!({ "library_id": id });
	let there = visitor_rpc(None, "query:access.library", about(library.id())).await;
	let there = there.unwrap();
	let here = rpc(&core, None, "query:access.library", about(library.id())).await;
	let here = here.unwrap();
	assert_eq!(there["manager_name"], "owner", "{there}");
	assert_eq!(there["managed_here"], false);
	assert_eq!(here["managed_here"], true);
	assert_eq!(there["code"], here["code"]);
	let tag = |name: &str| json!({ "canonical_name": name, "aliases": [] });
	let make = "action:tags.create.input";
	visitor_rpc(Some(library.id()), make, tag("from the visitor"))
		.await
		.unwrap();
	arrives(&library, "from the visitor").await;

	// Only the manager decides, also about its own copy at the visitor.
	let payload = json!({
		"device_id": own,
		"choice": { "type": "everything", "role": "viewer" },
	});
	let answer = visitor_rpc(None, "action:access.set_device.input", payload).await;
	let answer = answer.unwrap();
	let kept = answer["unchanged"].to_string();
	assert!(kept.contains("Only the computer that manages"), "{answer}");

	// Without access nothing moves in either direction, and nothing is lost.
	let choose = |choice: serde_json::Value| {
		let payload = json!({ "device_id": visitor, "choice": choice });
		let core = core.clone();
		async move {
			rpc(&core, None, "action:access.set_device.input", payload)
				.await
				.unwrap()
		}
	};
	choose(json!({ "type": "nothing" })).await;
	create_tag(&core, library.id(), "made while closed").await;
	visitor_rpc(Some(library.id()), make, tag("made there while closed"))
		.await
		.unwrap();
	let editor = json!([{ "library_id": library.id(), "role": "editor" }]);
	// The visitor answers here long after a broadcast would have arrived.
	assert!(!visitor_has_tag(library.id(), "made while closed").await);
	assert!(!has_tag(&library, "made there while closed").await);
	choose(json!({ "type": "libraries", "libraries": editor })).await;
	arrives_there(library.id(), "made while closed").await;
	arrives(&library, "made there while closed").await;

	// An existing installation. Both devices have the library since before the
	// update, and both go on working while nobody answers.
	let old = core
		.libraries
		.create_library("Old", None, core.context.clone())
		.await
		.unwrap();
	publish("old.json", &(old.id(), own));
	let _: bool = receive("old-there.json").await;
	register_visitor(&old, visitor, "visitor").await;
	create_tag(&core, old.id(), "owner waited").await;
	visitor_rpc(Some(old.id()), make, tag("visitor waited"))
		.await
		.unwrap();
	let listed = rpc(&core, None, "query:access.library", about(old.id())).await;
	let listed = listed.unwrap();
	assert_eq!(listed["manager_name"], json!(null));
	let registered = listed["devices"].as_array().unwrap();
	let row = registered.iter().find(|d| d["name"] == "visitor").unwrap();
	assert_eq!(
		row["role"],
		json!(null),
		"being registered is no permission"
	);
	assert_eq!(row["paired"], true);
	// Sharing it once more names no manager by the way.
	let refused = rpc(&core, None, method, setup(old.id())).await.unwrap_err();
	assert!(refused.contains("wing access manage"), "{refused}");

	// The visitor makes itself the manager. That is a question here, and no more.
	let all = json!({ "library_id": old.id(), "all": true });
	visitor_rpc(None, "action:access.manage_library.input", all.clone())
		.await
		.unwrap();
	let claim = until("the claim of the visitor", || async {
		let requests = rpc(&core, None, "query:access.requests", json!(null)).await;
		let requests = requests.unwrap();
		let requests = requests.as_array().unwrap().clone();
		requests
			.into_iter()
			.find(|r| r["question"]["type"] == "manager")
	})
	.await;
	assert_eq!(claim["question"]["replaces"], false);
	assert!(!has_tag(&old, "visitor waited").await);
	let listed = rpc(&core, None, "query:access.library", about(old.id())).await;
	assert_eq!(listed.unwrap()["manager_name"], json!(null));

	// The code is the one that the visitor shows. After the yes, what both made in
	// the meantime arrives.
	let there = visitor_rpc(None, "query:access.library", about(old.id())).await;
	assert_eq!(there.unwrap()["code"], claim["question"]["code"]);
	let yes = json!({ "request_id": claim["id"], "accept": true });
	rpc(&core, None, "action:access.answer_request.input", yes)
		.await
		.unwrap();
	arrives(&old, "visitor waited").await;
	arrives_there(old.id(), "owner waited").await;
	publish("end.json", &true);
}

/// The devices that a library syncs with, on both sides.
async fn partners(core: &Arc<Core>, library: Uuid) -> [Vec<String>; 2] {
	let method = "query:sync.partners";
	let here = rpc(core, Some(library), method, json!({})).await;
	let there = visitor_rpc(Some(library), method, json!({})).await;
	[here, there].map(|found| {
		let Ok(found) = found else { return Vec::new() };
		let partners = found["partners"].as_array().unwrap();
		let names = partners.iter().map(|p| p["device_name"].as_str().unwrap());
		names.map(str::to_string).collect()
	})
}

/// A library may start to share long after two devices connected. Each of the
/// three ways here has to reach the other device without a new connection.
#[tokio::test]
#[ignore = "runs in a process of its own, started by the test below"]
async fn late_owner_process() {
	let core = start("owner").await;
	let networking = core.networking().unwrap();
	let (code, _) = networking.start_pairing_as_initiator(false).await.unwrap();
	publish("code.json", &code);
	let (visitor, _) = paired_with(&core, "visitor").await;
	let own = core.device.device_id().unwrap();
	let choose = |core: &Arc<Core>, choice: serde_json::Value| {
		let payload = json!({ "device_id": visitor, "choice": choice });
		let core = core.clone();
		async move {
			rpc(&core, None, "action:access.set_device.input", payload)
				.await
				.unwrap()
		}
	};
	let mut ids = Vec::new();
	for name in ["Vetoed", "Off", "Closed"] {
		let context = core.context.clone();
		let library = core.libraries.create_library(name, None, context).await;
		let library = library.unwrap();
		let id = library.id();
		let payload = json!({
			"localDeviceId": own,
			"remoteDeviceId": visitor,
			"localLibraryId": id,
			"remoteLibraryId": null,
			"action": { "type": "shareLocalLibrary", "libraryName": name },
			"leaderDeviceId": own,
		});
		let shared = rpc(&core, None, "action:network.sync_setup.input", payload).await;
		assert_eq!(shared.unwrap()["success"], true);
		let everybody = json!({ "library_id": id, "role": "editor" });
		let method = "action:access.set_every_paired_device.input";
		rpc(&core, None, method, everybody).await.unwrap();
		until(name, || async {
			(partners(&core, id).await == [["visitor"], ["owner"]]).then_some(())
		})
		.await;
		ids.push(id);
	}
	let [vetoed, off, closed] = ids[..] else {
		unreachable!()
	};

	// Everything closes, and both devices connect again only after that.
	choose(&core, json!({ "type": "nothing" })).await;
	let policy = |policy: &str| (Some(off), json!({ "policy": policy }));
	let set_sharing = "action:libraries.set_sharing.input";
	let (library, payload) = policy("off");
	rpc(&core, library, set_sharing, payload).await.unwrap();
	let folder = core.libraries.get_library(closed).await.unwrap();
	let folder = folder.path().to_path_buf();
	core.shutdown().await.unwrap();
	drop(core);
	let elsewhere = shared().join("Closed.winglibrary");
	std::fs::rename(&folder, &elsewhere).unwrap();
	let core = start("owner").await;
	assert!(core.libraries.get_library(closed).await.is_none());
	// Both greet each other when they connect. That is over when nobody asks any
	// more, and then nothing but the three changes below can start sync.
	let registry = core.networking().unwrap().device_registry();
	until("the devices to connect", || async {
		registry.read().await.is_connected(visitor).then_some(())
	})
	.await;
	let access = &core.context.access;
	until("the greeting to end", || async {
		let before = access.times_asked();
		tokio::time::sleep(Duration::from_secs(2)).await;
		(before > 0 && access.times_asked() == before).then_some(())
	})
	.await;
	for id in &ids {
		until("the visitor to ask in vain", || async {
			partners(&core, *id).await[1].is_empty().then_some(())
		})
		.await;
		let tag = json!({ "canonical_name": "from the visitor", "aliases": [] });
		visitor_rpc(Some(*id), "action:tags.create.input", tag)
			.await
			.unwrap();
	}
	create_tag(&core, vetoed, "from the owner").await;
	create_tag(&core, off, "from the owner").await;

	let mut silent = Vec::new();
	let mut check = async |name: &str, id: Uuid| {
		let library = core.libraries.get_library(id).await.unwrap();
		let open = async {
			let both = async || partners(&core, id).await == [["visitor"], ["owner"]];
			while !both().await {
				tokio::time::sleep(Duration::from_millis(100)).await;
			}
			while !has_tag(&library, "from the visitor").await {
				tokio::time::sleep(Duration::from_millis(100)).await;
			}
			while id != closed && !visitor_has_tag(id, "from the owner").await {
				tokio::time::sleep(Duration::from_millis(100)).await;
			}
		};
		if tokio::time::timeout(LIMIT / 2, open).await.is_err() {
			silent.push(name.to_string());
		}
	};
	// The choice of this device changes, and no record does.
	let nobody = json!({ "type": "libraries", "libraries": [] });
	choose(&core, nobody).await;
	check("the veto ends", vetoed).await;
	// The policy of the library changes.
	let (library, payload) = policy("paired_devices");
	rpc(&core, library, set_sharing, payload).await.unwrap();
	check("the policy shares again", off).await;
	// The library opens.
	let context = core.context.clone();
	core.libraries
		.open_library(&elsewhere, context)
		.await
		.unwrap();
	check("the library opens", closed).await;
	assert!(silent.is_empty(), "no sync after: {silent:?}");

	// More records than fit in one message, as from a later version.
	let library = core.libraries.get_library(closed).await.unwrap();
	let who = core.networking().unwrap().device_registry();
	let who = who.read().await.paired_peer(visitor).unwrap();
	let long = "x".repeat(100_000);
	let later: Vec<_> = (0..40)
		.map(|number| format!(r#"{{"version":7,"number":{number},"text":"{long}"}}"#))
		.filter_map(|text| Record::read(&text))
		.collect();
	assert_eq!(later.len(), 40);
	assert!(access.take(&library, &who, later.clone()).await.unwrap());
	wing_core::service::network::protocol::access::changed(&core.context, &library);
	publish("records-of.json", &(closed, later.len()));
	let _: bool = receive("records-there.json").await;
	publish("end.json", &true);
}

#[tokio::test]
#[ignore = "runs in a process of its own, started by the test below"]
async fn sharing_visitor_process() {
	let core = start("visitor").await;
	let networking = core.networking().unwrap();
	let code: String = receive("code.json").await;
	networking
		.start_pairing_as_joiner(&code, false)
		.await
		.unwrap();
	let (_, owner) = paired_with(&core, "owner").await;
	let wire = Wire { networking, owner };
	let old = async {
		let (id, device): (Uuid, Uuid) = receive("old.json").await;
		let library = core
			.libraries
			.create_library_with_id(id, "Old", None, core.context.clone())
			.await
			.unwrap();
		register_visitor(&library, device, "owner").await;
		publish("old-there.json", &true);
	};
	tokio::join!(serve(&core, &wire), old);
}

#[tokio::test]
#[ignore = "runs in a process of its own, started by the test below"]
async fn chosen_visitor_process() {
	let core = start("visitor").await;
	let networking = core.networking().unwrap();
	let code: String = receive("code.json").await;
	networking
		.start_pairing_as_joiner(&code, false)
		.await
		.unwrap();
	let (_, owner) = paired_with(&core, "owner").await;
	let wire = Wire { networking, owner };
	serve(&core, &wire).await;
}

#[tokio::test]
#[ignore = "runs in a process of its own, started by the test below"]
async fn late_visitor_process() {
	let core = start("visitor").await;
	let networking = core.networking().unwrap();
	let code: String = receive("code.json").await;
	networking
		.start_pairing_as_joiner(&code, false)
		.await
		.unwrap();
	let (_, owner) = paired_with(&core, "owner").await;
	let wire = Wire { networking, owner };
	let count = async {
		while !shared().join("records-of.json").exists() {
			tokio::time::sleep(Duration::from_millis(100)).await;
		}
		let (library, expected): (Uuid, usize) = receive("records-of.json").await;
		until("the records of a later version", || async {
			let (_, records) = core.context.access.records(library).await.unwrap();
			let unknown = records.iter().filter(|r| r.statement(library).is_none());
			(unknown.count() == expected).then_some(())
		})
		.await;
		publish("records-there.json", &true);
	};
	tokio::join!(serve(&core, &wire), count);
}

/// Does what the owner writes down, until the owner is done.
async fn serve(core: &Arc<Core>, wire: &Wire) {
	let mut done = std::collections::HashSet::new();
	while !shared().join("end.json").exists() {
		for entry in std::fs::read_dir(shared()).unwrap() {
			let name = entry.unwrap().file_name().into_string().unwrap();
			let Some(asked) = name.strip_suffix(".json") else {
				continue;
			};
			if let Some(round) = asked.strip_prefix("ask-") {
				if done.insert(name.clone()) {
					let targets: Targets = receive(&name).await;
					let answers = try_everything(wire, round, &targets).await;
					publish(&format!("got-{round}.json"), &answers);
				}
			} else if let Some(call) = asked.strip_prefix("do-") {
				if done.insert(name.clone()) {
					let Call {
						library,
						method,
						payload,
					} = receive(&name).await;
					let answer = rpc(core, library, &method, payload).await;
					publish(&format!("did-{call}.json"), &answer);
				}
			}
		}
		tokio::time::sleep(Duration::from_millis(50)).await;
	}
}

/// Runs an owner and a visitor until the owner has what it expects.
async fn between_two_devices(owner: &str, visitor: &str) {
	let dir = tempfile::tempdir().unwrap();
	env::set_var(SHARED, dir.path());
	let mut runner = CargoTestRunner::for_test_file("library_access_test")
		.with_timeout(Duration::from_secs(300))
		.add_subprocess("owner", owner)
		.add_subprocess("visitor", visitor);
	let end = dir.path().join("end.json");
	runner
		.run_until_success(|_| end.exists())
		.await
		.expect("the owner finds what it expects");
}

/// All cases, one after the other: the folder of a case is in the environment.
#[tokio::test]
async fn a_paired_device_gets_only_what_the_owner_chose() {
	between_two_devices("chosen_owner_process", "chosen_visitor_process").await;
	between_two_devices("sharing_owner_process", "sharing_visitor_process").await;
	between_two_devices("late_owner_process", "late_visitor_process").await;
}
