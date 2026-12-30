//! The sharing policy of a library, asked for through the daemon's RPC entry point.
//!
//! Each case runs the operations that send content out of a library and checks
//! which of them the policy refuses. The refusal happens before any network or
//! cloud access, so the cases need neither.

use std::{
	path::{Path, PathBuf},
	sync::{Arc, Mutex},
	time::Duration,
};

use sea_orm::{ActiveModelTrait, ActiveValue::Set, EntityTrait};
use serde_json::{json, Value};
use tempfile::TempDir;
use tokio::io::AsyncReadExt;
use uuid::Uuid;
use wing_core::{
	config::AppConfig,
	crypto::key_manager::KeyManager,
	device::DeviceManager,
	domain::addressing::{WingPath, WingPathBatch},
	infra::{
		daemon::rpc::RpcServer,
		db::{cipher::LibraryPassword, entities::cloud_sync_pair},
		job::handle::JobHandle,
		sync::NetworkTransport,
	},
	library::{
		access::{
			record::{Key, Subject},
			Role,
		},
		Library,
	},
	ops::{
		cloud_sync::job::CloudSyncJob,
		files::copy::{input::FileCopyInput, FileCopyJob},
		integrations::photos::PhotosUploadJob,
		network::wingdrop::job::WingdropSendJob,
	},
	service::network::{
		device::{DeviceInfo, DeviceType, PairingType, SessionKeys},
		protocol::{
			file_transfer::FileTransferMessage,
			messaging::Message,
			sync::{messages::SyncMessage, SyncMultiplexer},
			FileTransferProtocolHandler, LibraryMessage, MessagingProtocolHandler, ProtocolHandler,
		},
		utils::identity::NetworkFingerprint,
		DeviceRegistry, SilentLogger,
	},
	timestamp::Timestamp,
	volume::backend::CloudServiceType,
	Core,
};

const LIMIT: Duration = Duration::from_secs(60);

struct Fixture {
	dir: TempDir,
	core: Arc<Core>,
	protected: Arc<Library>,
	plain: Uuid,
	/// Location of the protected library, with one file in it.
	folder: PathBuf,
}

async fn rpc(
	core: &Arc<Core>,
	library: Uuid,
	method: &str,
	payload: Value,
) -> Result<Value, String> {
	tokio::time::timeout(
		LIMIT,
		RpcServer::execute_json_operation(method, Some(library), payload, core),
	)
	.await
	.expect("the daemon answers in time")
}

fn password() -> LibraryPassword {
	LibraryPassword::new("sharing-test-only".into())
}

async fn add_location(core: &Arc<Core>, library: Uuid, folder: &Path) {
	rpc(
		core,
		library,
		"action:locations.add.input",
		json!({
			"path": WingPath::local(folder),
			"name": "Private",
			"mode": "Shallow",
			"job_policies": null,
		}),
	)
	.await
	.unwrap();
}

async fn fixture() -> Fixture {
	let dir = TempDir::new().unwrap();
	// The cases bring their own peers, so no real endpoint starts.
	let data = dir.path().join("core");
	let mut config = AppConfig::default_with_dir(data.clone());
	config.services.networking_enabled = false;
	let core = Core::new_with_config(data, Some(config), None).await;
	let core = Arc::new(core.unwrap());
	let plain = core.libraries.list().await[0].id();
	let protected = core
		.libraries
		.create_library_with_password("Taxes", None, core.context.clone(), Some(&password()))
		.await
		.unwrap();
	let folder = dir.path().join("private");
	std::fs::create_dir(&folder).unwrap();
	std::fs::write(folder.join("report.jpg"), "the report").unwrap();
	add_location(&core, protected.id(), &folder).await;
	Fixture {
		dir,
		core,
		protected,
		plain,
		folder,
	}
}

fn copy(source: &Path, destination: WingPath) -> Value {
	let mut input = FileCopyInput::new(vec![source.to_path_buf()], "/unused");
	input.destination = destination;
	serde_json::to_value(input).unwrap()
}

fn drive(path: &str) -> WingPath {
	WingPath::Cloud {
		service: CloudServiceType::GoogleDrive,
		identifier: "nobody".into(),
		path: path.into(),
	}
}

fn other_device() -> WingPath {
	WingPath::new("other-laptop".to_string(), "/tmp/inbox")
}

/// Every operation that sends `source` out, with the policy it needs at least.
fn routes(source: &Path) -> Vec<(&'static str, Value, &'static str)> {
	vec![
		(
			"action:files.copy.input",
			copy(source, other_device()),
			"paired_devices",
		),
		(
			"action:network.wingdrop.send.input",
			json!({"device_id": Uuid::new_v4(), "paths": [WingPath::local(source)]}),
			"paired_devices",
		),
		(
			"action:cloud_sync.create.input",
			json!({
				"name": "Backup",
				"local_path": source.parent().unwrap(),
				"remote": drive("backup"),
				"mode": "upload",
				"propagate_deletes": false,
				"interval_minutes": null,
				"run_now": false,
			}),
			"unrestricted",
		),
		(
			"action:integrations.google.photos.upload.input",
			json!({
				"account_id": "nobody",
				"paths": [WingPath::local(source)],
				"album_id": null,
				"new_album_title": null,
			}),
			"unrestricted",
		),
	]
}

/// The refusal of the sharing policy, if that is why a request failed.
fn refusal(result: Result<Value, String>) -> Option<String> {
	result
		.err()
		.filter(|error| error.contains("sharing policy"))
}

async fn choose(f: &Fixture, library: Uuid, policy: &str) {
	let chosen = rpc(
		&f.core,
		library,
		"action:libraries.set_sharing.input",
		json!({ "policy": policy }),
	)
	.await
	.unwrap();
	assert_eq!(chosen["sharing_policy"], policy);
	assert_eq!(chosen["sharing_chosen"], true);
}

async fn protection(core: &Arc<Core>, library: Uuid) -> Value {
	let all = rpc(
		core,
		library,
		"query:libraries.protection",
		json!({ "library_id": library }),
	)
	.await
	.unwrap();
	all[0].clone()
}

#[tokio::test]
async fn a_protected_library_shares_nothing_until_its_owner_chooses() {
	let f = fixture().await;
	let id = f.protected.id();
	let source = f.folder.join("report.jpg");

	for (method, payload, _) in routes(&source) {
		let error = refusal(rpc(&f.core, id, method, payload.clone()).await)
			.unwrap_or_else(|| panic!("{method} was not refused"));
		assert!(error.contains("\"Taxes\" is \"off\""), "{method}: {error}");
		assert!(error.contains("has not chosen"), "{method}: {error}");

		// Switching to a library without a password is not a way around it.
		let error = refusal(rpc(&f.core, f.plain, method, payload).await)
			.unwrap_or_else(|| panic!("{method} was not refused in another library"));
		assert!(error.contains("\"Taxes\" is \"off\""), "{method}: {error}");
	}
	let state = protection(&f.core, id).await;
	assert_eq!(state["encrypted_at_rest"], true);
	assert_eq!(state["unlocked"], true);
	assert_eq!(state["sharing_policy"], "off");
	assert_eq!(state["sharing_chosen"], false);

	for (policy, allowed) in [
		("paired_devices", &["paired_devices"][..]),
		("unrestricted", &["paired_devices", "unrestricted"][..]),
		("off", &[][..]),
	] {
		choose(&f, id, policy).await;
		for (method, payload, needs) in routes(&source) {
			for library in [id, f.plain] {
				let refused = refusal(rpc(&f.core, library, method, payload.clone()).await);
				assert_eq!(
					refused.is_none(),
					allowed.contains(&needs),
					"{method} with {policy}: {refused:?}"
				);
				if let Some(error) = refused {
					assert!(error.contains(&format!("\"{policy}\"")), "{error}");
					assert!(!error.contains("has not chosen"), "{error}");
				}
			}
		}
	}
	f.core.shutdown().await.unwrap();
}

#[tokio::test]
async fn an_unprotected_library_keeps_sharing_until_its_owner_restricts_it() {
	let f = fixture().await;
	let open = f.dir.path().join("open");
	std::fs::create_dir(&open).unwrap();
	std::fs::write(open.join("holiday.jpg"), "beach").unwrap();
	add_location(&f.core, f.plain, &open).await;
	let source = open.join("holiday.jpg");

	for (method, payload, _) in routes(&source) {
		let refused = refusal(rpc(&f.core, f.plain, method, payload).await);
		assert_eq!(refused, None, "{method}");
	}
	let state = protection(&f.core, f.plain).await;
	assert_eq!(state["encrypted_at_rest"], false);
	assert_eq!(state["sharing_policy"], "unrestricted");
	assert_eq!(state["sharing_chosen"], false);

	choose(&f, f.plain, "off").await;
	for (method, payload, _) in routes(&source) {
		let refused = refusal(rpc(&f.core, f.plain, method, payload).await);
		assert!(refused.is_some_and(|e| e.contains("\"off\"")), "{method}");
	}
	f.core.shutdown().await.unwrap();
}

#[tokio::test]
async fn only_encrypted_copies_leave_a_protected_library_by_export() {
	let f = fixture().await;
	let id = f.protected.id();
	let export = |name: &str, previews: bool| {
		json!({
			"library_id": id,
			"export_path": f.dir.path().join(name),
			"include_thumbnails": previews,
			"include_previews": previews,
		})
	};
	let method = "action:libraries.export.input";
	// The databases of a backup keep the password, so a backup is always possible.
	rpc(&f.core, id, method, export("encrypted", false))
		.await
		.unwrap();
	let refused = refusal(rpc(&f.core, id, method, export("readable", true)).await);
	assert!(refused.is_some_and(|e| e.contains("\"off\"")));
	assert!(!f.dir.path().join("readable").exists());

	let locations = rpc(&f.core, id, "query:locations.list", json!(null))
		.await
		.unwrap();
	let location = json!({
		"location_uuid": locations["locations"][0]["id"],
		"export_path": f.dir.path().join("location.sql"),
	});
	let method = "action:locations.export.input";
	let refused = refusal(rpc(&f.core, id, method, location.clone()).await);
	assert!(refused.is_some_and(|e| e.contains("\"off\"")));
	assert!(!f.dir.path().join("location.sql").exists());

	choose(&f, id, "unrestricted").await;
	rpc(&f.core, id, method, location).await.unwrap();
	rpc(
		&f.core,
		id,
		"action:libraries.export.input",
		export("readable", true),
	)
	.await
	.unwrap();
	f.core.shutdown().await.unwrap();
}

/// The error a job ends with.
async fn job_error(handle: JobHandle) -> String {
	tokio::time::timeout(LIMIT, handle.wait())
		.await
		.expect("the job ends")
		.unwrap_err()
		.to_string()
}

/// A job can start without its action: resumed, by an extension or a service.
#[tokio::test]
async fn jobs_check_the_policy_by_themselves() {
	let f = fixture().await;
	let source = f.folder.join("report.jpg");
	for library in [f.protected.id(), f.plain] {
		let library = f.core.libraries.get_library(library).await.unwrap();
		let now = wing_core::timestamp::Timestamp::now();
		let pair = Uuid::new_v4();
		cloud_sync_pair::ActiveModel {
			uuid: Set(pair),
			name: Set("Backup".into()),
			local_path: Set(f.folder.to_string_lossy().into_owned()),
			remote_service: Set("gdrive".into()),
			remote_identifier: Set("nobody".into()),
			remote_path: Set("backup".into()),
			mode: Set("upload".into()),
			propagate_deletes: Set(false),
			enabled: Set(true),
			paused_by_reconnect: Set(false),
			created_at: Set(now),
			updated_at: Set(now),
			..Default::default()
		}
		.insert(library.db().conn())
		.await
		.unwrap();

		let jobs = library.jobs();
		let copy = FileCopyJob::new(
			WingPathBatch::new(vec![WingPath::local(&source)]),
			other_device(),
		);
		let drop = WingdropSendJob {
			drop_id: Uuid::new_v4(),
			device_id: Uuid::new_v4(),
			sources: vec![source.clone()],
			rest: None,
		};
		let photos = PhotosUploadJob {
			account_id: "nobody".into(),
			paths: vec![source.clone()],
			album_id: None,
			done: Vec::new(),
		};
		for (name, handle) in [
			("copy", jobs.dispatch(copy).await.unwrap()),
			("wingdrop", jobs.dispatch(drop).await.unwrap()),
			("photos", jobs.dispatch(photos).await.unwrap()),
			(
				"cloud sync",
				jobs.dispatch(CloudSyncJob::new(pair)).await.unwrap(),
			),
		] {
			let error = job_error(handle).await;
			assert!(error.contains("\"Taxes\" is \"off\""), "{name}: {error}");
		}
		// The pair remembers why it did not run.
		let pair = cloud_sync_pair::Entity::find()
			.one(library.db().conn())
			.await
			.unwrap()
			.unwrap();
		assert_eq!(pair.last_status.as_deref(), Some("failed"));
		assert!(pair.last_error.unwrap().contains("sharing policy"));
	}
	f.core.shutdown().await.unwrap();
}

/// What an update does to libraries written by a version without policies.
#[tokio::test]
async fn an_update_says_that_the_policy_is_not_chosen_and_writes_no_choice() {
	let f = fixture().await;
	let id = f.protected.id();
	let folder = f.protected.path().to_path_buf();
	let config = folder.join("library.json");
	let source = f.folder.join("report.jpg");
	f.core.libraries.close_library(id).await.unwrap();

	let mut old: Value = serde_json::from_slice(&std::fs::read(&config).unwrap()).unwrap();
	old["settings"].as_object_mut().unwrap().remove("sharing");
	std::fs::write(&config, serde_json::to_vec_pretty(&old).unwrap()).unwrap();

	let opened = RpcServer::execute_json_operation(
		"action:libraries.open.input",
		None,
		json!({ "path": folder, "password": "sharing-test-only" }),
		&f.core,
	)
	.await
	.unwrap();
	assert_eq!(opened["protection"]["encrypted_at_rest"], true);
	assert_eq!(opened["protection"]["sharing_policy"], "off");
	assert_eq!(opened["protection"]["sharing_chosen"], false);
	let (method, payload, _) = routes(&source).remove(0);
	assert!(refusal(rpc(&f.core, id, method, payload).await).is_some());
	let stored: Value = serde_json::from_slice(&std::fs::read(&config).unwrap()).unwrap();
	assert_eq!(stored["settings"]["sharing"], Value::Null);

	// The choice is kept with the library and survives closing it.
	choose(&f, id, "paired_devices").await;
	f.core.libraries.close_library(id).await.unwrap();
	let stored: Value = serde_json::from_slice(&std::fs::read(&config).unwrap()).unwrap();
	assert_eq!(stored["settings"]["sharing"], "paired_devices");
	let closed = protection(&f.core, id).await;
	assert_eq!(closed["unlocked"], false);
	assert_eq!(closed["encrypted_at_rest"], true);
	assert_eq!(closed["sharing_policy"], "paired_devices");
	f.core.shutdown().await.unwrap();
}

async fn next_message(stream: &mut (impl AsyncReadExt + Unpin)) -> Option<FileTransferMessage> {
	stream.read_u8().await.ok()?;
	let size = stream.read_u32().await.ok()?;
	let mut body = vec![0; size as usize];
	stream.read_exact(&mut body).await.ok()?;
	Some(rmp_serde::from_slice(&body).unwrap())
}

/// Starts a pull the way a paired device with access does and returns its stream.
async fn pull(f: &Fixture, path: PathBuf) -> tokio::io::DuplexStream {
	let mut handler = FileTransferProtocolHandler::new_default(Arc::new(SilentLogger));
	let (registry, device) = paired_editor(f).await;
	handler.set_device_registry(registry);
	handler.set_context(f.core.context.clone());
	let (client, mut server) = tokio::io::duplex(64 * 1024);
	tokio::spawn(async move {
		let _ = handler
			.handle_pull_request(Uuid::new_v4(), path, device, &mut server)
			.await;
	});
	client
}

#[tokio::test]
async fn paired_devices_cannot_pull_files_the_library_keeps() {
	let f = fixture().await;
	let source = f.folder.join("report.jpg");
	let answer = |mut stream: tokio::io::DuplexStream| async move {
		tokio::time::timeout(LIMIT, next_message(&mut stream))
			.await
			.expect("the pull is answered")
	};

	match answer(pull(&f, source.clone()).await).await {
		Some(FileTransferMessage::PullResponse {
			accepted: false,
			error: Some(error),
			file_metadata: None,
			..
		}) => {
			assert!(error.contains("sharing policy"), "{error}");
			assert!(error.contains("\"off\""), "{error}");
			assert!(!error.contains("Taxes"), "{error}");
		}
		other => panic!("expected a refusal, got {other:?}"),
	}

	// The same folder in a library that shares does not open it either.
	add_location(&f.core, f.plain, &f.folder).await;
	assert!(matches!(
		answer(pull(&f, source.clone()).await).await,
		Some(FileTransferMessage::PullResponse {
			accepted: false,
			..
		})
	));

	choose(&f, f.protected.id(), "paired_devices").await;
	assert!(matches!(
		answer(pull(&f, source).await).await,
		Some(FileTransferMessage::PullResponse { accepted: true, .. })
	));
	f.core.shutdown().await.unwrap();
}

/// A pull is one request that can run for hours. The lock has to reach it.
#[tokio::test]
async fn locking_stops_a_pull_that_is_already_running() {
	let f = fixture().await;
	let id = f.protected.id();
	choose(&f, id, "paired_devices").await;
	let large = f.folder.join("film.mov");
	std::fs::File::create(&large)
		.unwrap()
		.set_len(40 * 1024 * 1024)
		.unwrap();

	let mut stream = pull(&f, large).await;
	let finished = tokio::time::timeout(LIMIT, async {
		assert!(matches!(
			next_message(&mut stream).await,
			Some(FileTransferMessage::PullResponse { accepted: true, .. })
		));
		assert!(matches!(
			next_message(&mut stream).await,
			Some(FileTransferMessage::FileChunk { .. })
		));
		RpcServer::execute_json_operation(
			"action:libraries.lock.input",
			None,
			json!({ "library_id": id }),
			&f.core,
		)
		.await
		.unwrap();

		let mut chunks = 1;
		loop {
			match next_message(&mut stream).await {
				Some(FileTransferMessage::FileChunk { .. }) => chunks += 1,
				Some(FileTransferMessage::TransferError { message, .. }) => {
					assert_eq!(message, "Access denied");
					break chunks;
				}
				other => panic!("the pull went on after the lock: {other:?}"),
			}
		}
	})
	.await
	.expect("the pull ends");
	assert!(finished < 40 * 16, "{finished} chunks left after the lock");
	f.core.shutdown().await.unwrap();
}

/// Stands in for the network: one connected partner, and a record of what it gets.
struct Partner {
	device: Uuid,
	received: Mutex<Vec<SyncMessage>>,
}

#[async_trait::async_trait]
impl NetworkTransport for Partner {
	async fn send_sync_message(&self, _to: Uuid, message: SyncMessage) -> anyhow::Result<()> {
		self.received.lock().unwrap().push(message);
		Ok(())
	}

	async fn send_sync_request(
		&self,
		_to: Uuid,
		request: SyncMessage,
	) -> anyhow::Result<SyncMessage> {
		self.received.lock().unwrap().push(request);
		anyhow::bail!("the partner answers nothing")
	}

	async fn get_connected_sync_partners(
		&self,
		_library_id: Uuid,
		_db: &sea_orm::DatabaseConnection,
	) -> anyhow::Result<Vec<Uuid>> {
		Ok(vec![self.device])
	}
}

/// A paired device that may edit both libraries, so that only the policy is left
/// to refuse it.
async fn paired_editor(f: &Fixture) -> (Arc<tokio::sync::RwLock<DeviceRegistry>>, Uuid) {
	let dir = f.dir.path().join("peer").join(Uuid::new_v4().to_string());
	std::fs::create_dir_all(&dir).unwrap();
	let registry = registry(&dir);
	let device = Uuid::new_v4();
	let node = iroh::SecretKey::generate().public();
	let info = DeviceInfo {
		device_id: device,
		device_name: "Visitor".into(),
		device_slug: "visitor".into(),
		device_type: DeviceType::Laptop,
		os_version: "1".into(),
		app_version: "1".into(),
		network_fingerprint: NetworkFingerprint {
			node_id: node.to_string(),
			public_key_hash: String::new(),
		},
		last_seen: Timestamp::now(),
	};
	let keys = SessionKeys::from_shared_secret(vec![7; 32]);
	registry
		.write()
		.await
		.complete_pairing(device, info, keys, None, PairingType::Direct, None, None)
		.await
		.unwrap();
	for library in f.core.libraries.list().await {
		let access = &f.core.context.access;
		access.manage(&library, true).await.unwrap();
		let subject = Subject::Device(Key::of_node(&node));
		access
			.set_role(&library, subject, "Visitor", Some(Role::Editor))
			.await
			.unwrap();
	}
	(registry, device)
}

fn registry(dir: &Path) -> Arc<tokio::sync::RwLock<DeviceRegistry>> {
	let keys = Arc::new(
		KeyManager::new_with_fallback(dir.to_path_buf(), Some(dir.join("device_key"))).unwrap(),
	);
	let devices = Arc::new(DeviceManager::init(&dir.to_path_buf(), keys.clone(), None).unwrap());
	Arc::new(tokio::sync::RwLock::new(DeviceRegistry::new(
		devices,
		keys,
		Arc::new(SilentLogger),
	)))
}

async fn create_tag(f: &Fixture, name: &str) {
	rpc(
		&f.core,
		f.protected.id(),
		"action:tags.create.input",
		json!({ "canonical_name": name, "aliases": [] }),
	)
	.await
	.unwrap();
}

#[tokio::test]
async fn library_sync_waits_for_the_policy_in_both_directions() {
	let f = fixture().await;
	let id = f.protected.id();
	let (registry, device) = paired_editor(&f).await;
	let partner = Arc::new(Partner {
		device,
		received: Mutex::default(),
	});
	f.protected
		.init_sync_service(f.core.device.device_id().unwrap(), partner.clone())
		.await
		.unwrap();
	let sync = f.protected.sync_service().unwrap();
	let multiplexer = SyncMultiplexer::new(registry);
	multiplexer.set_context(f.core.context.clone());
	multiplexer
		.register_library(
			id,
			sync.peer_sync().clone(),
			sync.backfill_manager().clone(),
		)
		.await;
	let ask = || async {
		let request = serde_json::to_vec(&SyncMessage::SharedChangeRequest {
			library_id: id,
			since_hlc: None,
			limit: 100,
			cursor: None,
		})
		.unwrap();
		let reply = multiplexer
			.handle_request(partner.device, request)
			.await
			.unwrap();
		serde_json::from_slice::<SyncMessage>(&reply).unwrap()
	};

	create_tag(&f, "while off").await;
	tokio::time::sleep(Duration::from_secs(3)).await;
	assert!(
		partner.received.lock().unwrap().is_empty(),
		"a library that shares nothing sent {:?}",
		partner.received.lock().unwrap()
	);
	match ask().await {
		SyncMessage::Error { message, .. } => {
			assert!(message.contains("sharing policy"), "{message}");
			assert!(message.contains("\"off\""), "{message}");
			assert!(!message.contains("Taxes"), "{message}");
		}
		other => panic!("expected a refusal, got {other:?}"),
	}

	choose(&f, id, "paired_devices").await;
	tokio::time::timeout(LIMIT, async {
		while partner.received.lock().unwrap().is_empty() {
			tokio::time::sleep(Duration::from_millis(50)).await;
		}
	})
	.await
	.expect("sync starts once the owner allows it");
	// What changed meanwhile was kept for the other device.
	match ask().await {
		SyncMessage::SharedChangeResponse { entries, .. } => assert!(
			entries
				.iter()
				.any(|e| e.data.to_string().contains("while off")),
			"{entries:?}"
		),
		other => panic!("expected the changes, got {other:?}"),
	}
	f.core.shutdown().await.unwrap();
}

#[tokio::test]
async fn paired_devices_do_not_learn_about_a_library_that_shares_nothing() {
	let f = fixture().await;
	let id = f.protected.id();
	let (registry, device) = paired_editor(&f).await;
	let mut handler = MessagingProtocolHandler::new(registry, None, Arc::default());
	handler.set_context(f.core.context.clone());
	let ask = |message: LibraryMessage| {
		let request = serde_json::to_vec(&Message::Library(message)).unwrap();
		let handler = &handler;
		async move {
			// No answer at all is the refusal of a request for the state.
			let reply = handler.handle_request(device, request).await.unwrap();
			serde_json::from_slice::<Message>(&reply)
		}
	};
	let listed = || async {
		let request_id = Uuid::new_v4();
		match ask(LibraryMessage::DiscoveryRequest { request_id }).await {
			Ok(Message::Library(LibraryMessage::DiscoveryResponse { libraries, .. })) => {
				libraries.iter().map(|l| l.id).collect::<Vec<_>>()
			}
			other => panic!("expected the libraries, got {other:?}"),
		}
	};
	let join = |library_id: Option<Uuid>| {
		serde_json::from_value::<LibraryMessage>(json!({
			"type": "register_device_request",
			"request_id": Uuid::new_v4(),
			"library_id": library_id,
			"device_id": device,
			"device_name": "Visitor",
			"device_slug": "visitor",
			"os_name": "Linux",
		}))
		.unwrap()
	};
	let state = || LibraryMessage::LibraryStateRequest {
		request_id: Uuid::new_v4(),
		library_id: id,
	};
	let members = || async {
		sqlx::query_scalar::<_, i64>("SELECT count(*) FROM devices")
			.fetch_one(f.protected.db().conn().get_sqlite_connection_pool())
			.await
			.unwrap()
	};

	assert_eq!(listed().await, [f.plain]);
	assert!(ask(state()).await.is_err());
	match ask(join(Some(id))).await.unwrap() {
		Message::Library(LibraryMessage::RegisterDeviceResponse {
			success: false,
			message: Some(message),
			..
		}) => assert!(
			message.contains("\"off\"") && !message.contains("Taxes"),
			"{message}"
		),
		other => panic!("expected a refusal, got {other:?}"),
	}
	ask(join(None)).await.unwrap();
	assert_eq!(
		members().await,
		1,
		"a device joined a library that shares nothing"
	);

	let offer = || {
		serde_json::from_value::<LibraryMessage>(json!({
			"type": "create_shared_library_request",
			"request_id": Uuid::new_v4(),
			"library_id": id,
			"library_name": "Taxes",
			"requesting_device_id": device,
			"requesting_device_name": "Visitor",
			"requesting_device_slug": "visitor",
			"requesting_device_os": "Linux",
		}))
		.unwrap()
	};
	let refused = |reply| match reply {
		Ok(Message::Library(LibraryMessage::CreateSharedLibraryResponse {
			success: false,
			message: Some(message),
			device_slug: None,
			..
		})) => message,
		other => panic!("expected a refusal, got {other:?}"),
	};
	let message = refused(ask(offer()).await);
	assert!(message.contains("\"off\""), "{message}");

	choose(&f, id, "paired_devices").await;
	assert_eq!(listed().await.len(), 2);
	assert!(ask(state()).await.is_ok());
	assert!(matches!(
		ask(join(Some(id))).await.unwrap(),
		Message::Library(LibraryMessage::RegisterDeviceResponse { success: true, .. })
	));
	assert_eq!(members().await, 2);

	// While it is locked, nobody gets a second one with its ID and no password.
	lock(&f.core, id).await;
	assert_eq!(listed().await, [f.plain]);
	let message = refused(ask(offer()).await);
	assert!(message.contains("not open there"), "{message}");
	let folders = std::fs::read_dir(f.dir.path().join("core/libraries")).unwrap();
	assert_eq!(folders.count(), 2);
	f.core.shutdown().await.unwrap();
}

async fn lock(core: &Arc<Core>, library: Uuid) {
	tokio::time::timeout(
		LIMIT,
		RpcServer::execute_json_operation(
			"action:libraries.lock.input",
			None,
			json!({ "library_id": library }),
			core,
		),
	)
	.await
	.expect("the lock ends")
	.unwrap();
}

/// A query that never returns its connection must not keep the library open.
#[tokio::test]
async fn a_read_that_holds_the_database_does_not_hold_off_the_lock() {
	let f = fixture().await;
	let pool = f.protected.db().conn().get_sqlite_connection_pool().clone();
	let mut reading = pool.acquire().await.unwrap();
	lock(&f.core, f.protected.id()).await;
	assert!(pool.is_closed());
	assert!(pool.acquire().await.is_err());
	let error = rpc(
		&f.core,
		f.protected.id(),
		"query:libraries.info",
		json!(null),
	)
	.await
	.unwrap_err();
	assert!(error.contains("is locked"), "{error}");
	// The read that was running ends normally.
	sqlx::query("SELECT count(*) FROM devices")
		.execute(&mut *reading)
		.await
		.unwrap();
	drop(reading);
	f.core.shutdown().await.unwrap();
}

/// The password lives in the library, so nothing may keep the library alive.
#[tokio::test]
async fn locking_lets_go_of_the_password() {
	let Fixture {
		dir,
		core,
		protected,
		..
	} = fixture().await;
	let id = protected.id();
	let library = Arc::downgrade(&protected);
	let database = Arc::downgrade(protected.db());
	drop(protected);
	lock(&core, id).await;
	let gone = tokio::time::timeout(Duration::from_secs(20), async {
		while library.strong_count() + database.strong_count() > 0 {
			tokio::time::sleep(Duration::from_millis(50)).await;
		}
	})
	.await;
	assert!(
		gone.is_ok(),
		"still in use: {} library, {} database",
		library.strong_count(),
		database.strong_count()
	);
	core.shutdown().await.unwrap();
	drop(dir);
}
