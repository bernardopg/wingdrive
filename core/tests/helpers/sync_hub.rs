//! Devices that sync through the production protocol handler, without a network.
//!
//! A [`Hub`] gives each request to the handler of the other device on a stream, so the request
//! and its answer are framed and limited as they are over the network. The sync loop is off:
//! each case decides who is connected and who catches up with whom.

// Each test uses a part of it.
#![allow(dead_code)]

use std::{
	collections::{HashMap, HashSet},
	path::{Path, PathBuf},
	sync::{
		atomic::{AtomicUsize, Ordering},
		Arc, Mutex,
	},
	time::Duration,
};

use sea_orm::{ActiveModelTrait, ColumnTrait, EntityTrait, ModelTrait, QueryFilter, Set};
use tempfile::TempDir;
use tokio::{
	io::{AsyncReadExt, AsyncWriteExt},
	sync::Notify,
};
use uuid::Uuid;
use wing_core::{
	config::AppConfig,
	crypto::key_manager::KeyManager,
	device::DeviceManager,
	infra::{
		db::entities::tag,
		sync::{ChangeType, NetworkTransport, SharedChangeEntry, HLC},
	},
	library::Library,
	ops::tags::manager::TagManager,
	service::{
		network::{
			device::{DeviceInfo, DeviceType, PairingType, SessionKeys},
			protocol::{
				sync::{messages::SyncMessage, SyncProtocolHandler},
				ProtocolHandler,
			},
			utils::identity::NetworkFingerprint,
			DeviceRegistry, SilentLogger,
		},
		sync::{state::DeviceSyncState, SyncService},
		Service,
	},
	timestamp::Timestamp,
	Core,
};

use crate::helpers::register_device;

pub const LIMIT: Duration = Duration::from_secs(120);
/// For the cases that move more than a frame of 256 MiB, which takes a debug build a while.
pub const LARGE_LIMIT: Duration = Duration::from_secs(400);

/// What one answer to a shared change request carried.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Sent {
	/// Entries of the log
	pub entries: usize,
	/// Rows of the full state
	pub rows: usize,
}

impl std::ops::AddAssign for Sent {
	fn add_assign(&mut self, other: Self) {
		self.entries += other.entries;
		self.rows += other.rows;
	}
}

/// The largest answer that a device reads: to a request that can get the full state, and to
/// any other. Both sides know it from the request.
pub const MAX_STATE: usize = 2048 * 1024 * 1024;
pub const MAX_PAGE: usize = 256 * 1024 * 1024;

pub type Registry = Arc<tokio::sync::RwLock<DeviceRegistry>>;

/// Connects the devices of a case.
#[derive(Default)]
pub struct Hub {
	pub handlers: Mutex<HashMap<Uuid, (Arc<SyncProtocolHandler>, Registry)>>,
	pub connected: Mutex<HashSet<(Uuid, Uuid)>>,
	/// Shared changes answered to each device
	pub sent: Mutex<HashMap<Uuid, Sent>>,
	/// Devices that run 3.20: they neither read nor write the fields that came later
	pub older: Mutex<HashSet<Uuid>>,
	/// Rows of a model that every full state also has, as from a newer version
	pub extra_state: Mutex<Option<(String, serde_json::Value)>>,
	/// How often each device looked who is connected
	pub looked: Mutex<HashMap<Uuid, usize>>,
	/// Bytes of the largest answer since the last look
	pub largest: AtomicUsize,
	/// Deletions that came in lists, and in how many answers
	pub deletions: Mutex<Vec<usize>>,
	/// Records that every request asks for at most, in place of what the device asks for
	pub page: Mutex<Option<usize>>,
	/// Answers that still arrive before every connection breaks
	pub answers_left: Mutex<Option<usize>>,
	/// Stops the next request for the records of a model
	pub hold: Mutex<Option<Hold>>,
}

/// Holds one request back, so that a case can do something at that moment.
#[derive(Clone)]
pub struct Hold {
	pub model: &'static str,
	pub reached: Arc<Notify>,
	pub release: Arc<Notify>,
}

impl Hub {
	pub fn connect(&self, a: &Device, b: &Device) {
		let mut connected = self.connected.lock().unwrap();
		connected.insert((a.id, b.id));
		connected.insert((b.id, a.id));
	}

	pub fn disconnect(&self, a: &Device, b: &Device) {
		let mut connected = self.connected.lock().unwrap();
		connected.remove(&(a.id, b.id));
		connected.remove(&(b.id, a.id));
	}

	pub fn handler(&self, from: Uuid, to: Uuid) -> anyhow::Result<Arc<SyncProtocolHandler>> {
		anyhow::ensure!(
			self.connected.lock().unwrap().contains(&(from, to)),
			"device {to} not connected"
		);
		let handlers = self.handlers.lock().unwrap();
		let handler = handlers.get(&to).map(|(handler, _)| handler.clone());
		handler.ok_or_else(|| anyhow::anyhow!("device {to} does not run"))
	}

	/// The key of a device on the network, which `to` knows once the two are paired.
	pub async fn node(&self, from: Uuid, to: Uuid) -> iroh::EndpointId {
		let key = [from.as_bytes().as_slice(), from.as_bytes()].concat();
		let node = iroh::SecretKey::from_bytes(&key.try_into().unwrap()).public();
		let registry = self.handlers.lock().unwrap()[&to].1.clone();
		let mut registry = registry.write().await;
		if registry.get_device_by_node(node).is_none() {
			let info = DeviceInfo {
				device_id: from,
				device_name: from.to_string(),
				device_slug: from.to_string(),
				device_type: DeviceType::Desktop,
				os_version: "linux".into(),
				app_version: "3.21.0".into(),
				network_fingerprint: NetworkFingerprint {
					node_id: node.to_string(),
					public_key_hash: "hash".into(),
				},
				last_seen: Timestamp::now(),
			};
			let keys = SessionKeys::from_shared_secret(vec![9; 32]);
			let pairing =
				registry.complete_pairing(from, info, keys, None, PairingType::Direct, None, None);
			pairing.await.unwrap();
		}
		node
	}

	/// Sends a request on a stream of its own and reads the answer up to its limit.
	pub async fn ask(&self, from: Uuid, to: Uuid, request: &[u8]) -> anyhow::Result<Vec<u8>> {
		let handler = self.handler(from, to)?;
		let node = self.node(from, to).await;
		let fields: serde_json::Value = serde_json::from_slice(request)?;
		let limit = match fields.get("SharedChangeRequest") {
			Some(fields) if fields["since_hlc"].is_null() => MAX_STATE,
			_ => MAX_PAGE,
		};

		let (mut send, received) = tokio::io::duplex(64 * 1024);
		let (answering, mut answer) = tokio::io::duplex(64 * 1024);
		let asking = async {
			send.write_u32(request.len() as u32).await?;
			send.write_all(request).await?;
			let length = answer.read_u32().await? as usize;
			anyhow::ensure!(length <= limit, "an answer of {length} bytes is refused");
			self.largest.fetch_max(length, Ordering::Relaxed);
			let mut body = vec![0; length];
			answer.read_exact(&mut body).await?;
			Ok(body)
		};
		let (body, ()) = tokio::join!(
			asking,
			handler.handle_stream(Box::new(answering), Box::new(received), node)
		);
		body
	}

	pub async fn request(
		&self,
		from: Uuid,
		to: Uuid,
		request: &SyncMessage,
	) -> anyhow::Result<SyncMessage> {
		let answer = self.ask(from, to, &serde_json::to_vec(request)?).await?;
		Ok(serde_json::from_slice(&answer)?)
	}

	/// A message as it is after it went over the network between two versions.
	pub fn over_the_wire(&self, a: Uuid, b: Uuid, message: &[u8]) -> Vec<u8> {
		let older = self.older.lock().unwrap();
		if !older.contains(&a) && !older.contains(&b) {
			return message.to_vec();
		}
		let mut message: serde_json::Value = serde_json::from_slice(message).unwrap();
		if let Some(page) = message.get_mut("StateResponse") {
			// It counts the records after it dropped those that it cannot send.
			let full = page["records"].as_array().unwrap().len()
				>= self.page.lock().unwrap().unwrap_or(10_000);
			page["has_more"] = full.into();
			if !full {
				page["checkpoint"] = serde_json::Value::Null;
			}
		}
		for fields in message.as_object_mut().into_iter().flatten() {
			let Some(fields) = fields.1.as_object_mut() else {
				continue;
			};
			for later in ["cursor", "position", "state", "deleted", "left_out"] {
				fields.remove(later);
			}
			let state = fields.get_mut("current_state");
			let state = state.and_then(|state| state.as_object_mut());
			let models = state.into_iter().flat_map(|state| state.values_mut());
			for row in models.filter_map(|rows| rows.as_array_mut()).flatten() {
				row.as_object_mut().unwrap().remove("hlc");
			}
		}
		serde_json::to_vec(&message).unwrap()
	}

	/// What `device` received in answers since the last call.
	pub fn take_sent(&self, device: &Device) -> Sent {
		self.sent
			.lock()
			.unwrap()
			.remove(&device.id)
			.unwrap_or_default()
	}
}

pub struct Link {
	pub from: Uuid,
	pub hub: Arc<Hub>,
}

#[async_trait::async_trait]
impl NetworkTransport for Link {
	async fn send_sync_message(&self, target: Uuid, message: SyncMessage) -> anyhow::Result<()> {
		let handler = self.hub.handler(self.from, target)?;
		let message = serde_json::to_vec(&message)?;
		let message = self.hub.over_the_wire(self.from, target, &message);
		// Nobody reads the answer to a message on a one-way stream, also not an error.
		let _ = handler.handle_request(self.from, message).await;
		Ok(())
	}

	async fn send_sync_request(
		&self,
		target: Uuid,
		request: SyncMessage,
	) -> anyhow::Result<SyncMessage> {
		if let SyncMessage::StateRequest { model_types, .. } = &request {
			let hold = {
				let mut hold = self.hub.hold.lock().unwrap();
				hold.take_if(|hold| model_types.iter().any(|model| model == hold.model))
			};
			if let Some(hold) = hold {
				hold.reached.notify_one();
				hold.release.notified().await;
			}
		}
		let mut request = serde_json::to_value(&request)?;
		if let Some(page) = *self.hub.page.lock().unwrap() {
			for fields in request.as_object_mut().into_iter().flatten() {
				for size in ["limit", "batch_size"] {
					if let Some(size) = fields.1.get_mut(size) {
						*size = page.into();
					}
				}
			}
		}
		let request = serde_json::to_vec(&request)?;
		let request = self.hub.over_the_wire(self.from, target, &request);
		if let Some(left) = &mut *self.hub.answers_left.lock().unwrap() {
			anyhow::ensure!(*left > 0, "the connection broke");
			*left -= 1;
		}
		let answer = self.hub.ask(self.from, target, &request).await?;
		let answer = self.hub.over_the_wire(self.from, target, &answer);
		let mut answer = serde_json::from_slice(&answer)?;
		if let SyncMessage::SharedChangeResponse {
			entries,
			current_state,
			deleted,
			..
		} = &mut answer
		{
			if !deleted.is_empty() {
				self.hub.deletions.lock().unwrap().push(deleted.len());
			}
			if let (Some(state), Some((model, rows))) =
				(&mut *current_state, &*self.hub.extra_state.lock().unwrap())
			{
				state[model] = rows.clone();
			}
			let rows = current_state.as_ref().and_then(|state| state.as_object());
			let rows = rows.into_iter().flat_map(|models| models.values());
			*self.hub.sent.lock().unwrap().entry(self.from).or_default() += Sent {
				entries: entries.len(),
				rows: rows.filter_map(|rows| rows.as_array()).map(Vec::len).sum(),
			};
		}
		Ok(answer)
	}

	async fn get_connected_sync_partners(
		&self,
		_library_id: Uuid,
		_db: &sea_orm::DatabaseConnection,
	) -> anyhow::Result<Vec<Uuid>> {
		*self
			.hub
			.looked
			.lock()
			.unwrap()
			.entry(self.from)
			.or_default() += 1;
		let connected = self.hub.connected.lock().unwrap();
		let partners = connected.iter().filter(|(from, _)| *from == self.from);
		Ok(partners.map(|(_, to)| *to).collect())
	}

	async fn is_device_reachable(&self, device: Uuid) -> bool {
		self.hub.handler(self.from, device).is_ok()
	}

	fn transport_name(&self) -> &'static str {
		"Hub"
	}
}

/// One profile with one library, as a computer of the owner would have.
pub struct Device {
	pub core: Core,
	pub id: Uuid,
	pub library: Arc<Library>,
	pub hub: Arc<Hub>,
	pub registry_dir: TempDir,
}

impl Device {
	pub async fn start(dir: &Path, library: Uuid, hub: &Arc<Hub>) -> Self {
		let mut config = AppConfig::default_with_dir(dir.to_path_buf());
		config.services.networking_enabled = false;
		config.services.volume_monitoring_enabled = false;
		config.services.fs_watcher_enabled = false;
		config.services.recovery_enabled = false;
		config.services.statistics_listener_enabled = false;
		let core = Core::new_with_config(dir.to_path_buf(), Some(config), None)
			.await
			.unwrap();
		// The cases close and open the library themselves.
		core.libraries.stop_watching().await.unwrap();
		let library = core
			.libraries
			.create_library_with_id(library, "Album", None, core.context.clone())
			.await
			.unwrap();
		Self {
			id: core.device.device_id().unwrap(),
			library,
			core,
			hub: hub.clone(),
			registry_dir: tempfile::tempdir().unwrap(),
		}
	}

	pub fn sync(&self) -> &Arc<SyncService> {
		self.library.sync_service().unwrap()
	}

	/// Starts sync without its loop. With `live`, changes also go out as they happen.
	pub async fn start_sync(&self, live: bool) {
		self.library
			.init_sync_service(
				self.id,
				Arc::new(Link {
					from: self.id,
					hub: self.hub.clone(),
				}),
			)
			.await
			.unwrap();
		let sync = self.sync();
		sync.stop().await.unwrap();
		let events = sync.peer_sync().sync_events().clone();
		eventually("the end of the event listener", || {
			let events = events.clone();
			async move { events.subscriber_count() == 0 }
		})
		.await;
		sync.peer_sync()
			.set_state_for_test(DeviceSyncState::Ready)
			.await;
		if live {
			sync.peer_sync().start().await.unwrap();
		}

		let path = self.registry_dir.path().to_path_buf();
		let keys = Arc::new(
			KeyManager::new_with_fallback(path.clone(), Some(path.join("device_key"))).unwrap(),
		);
		let manager = Arc::new(DeviceManager::init(&path, keys.clone(), None).unwrap());
		let registry = DeviceRegistry::new(manager, keys, Arc::new(SilentLogger));
		let registry = Arc::new(tokio::sync::RwLock::new(registry));
		let mut handler = SyncProtocolHandler::new(self.library.id(), registry.clone());
		handler.set_peer_sync(sync.peer_sync().clone());
		handler.set_backfill_manager(sync.backfill_manager().clone());
		self.hub
			.handlers
			.lock()
			.unwrap()
			.insert(self.id, (Arc::new(handler), registry));
	}

	pub async fn close(&self) -> PathBuf {
		self.hub.handlers.lock().unwrap().remove(&self.id);
		if let Some(sync) = self.library.sync_service() {
			sync.peer_sync().stop().await.unwrap();
		}
		let path = self.library.path().to_path_buf();
		self.core
			.libraries
			.close_library(self.library.id())
			.await
			.unwrap();
		path
	}

	pub async fn open(&mut self, path: &Path, live: bool) {
		let context = self.core.context.clone();
		self.library = self
			.core
			.libraries
			.open_library(path, context)
			.await
			.unwrap();
		self.start_sync(live).await;
	}

	/// What a restart of the daemon does to a library.
	pub async fn restart(&mut self, live: bool) {
		let path = self.close().await;
		self.open(&path, live).await;
	}

	/// Catches up with `peer` as the sync loop does.
	pub async fn try_catch_up(&self, peer: &Device) -> anyhow::Result<()> {
		let sync = self.sync();
		let state = sync
			.peer_sync()
			.get_all_watermarks_for_peer(peer.id)
			.await?
			.into_iter()
			.map(|(_, at)| at)
			.min();
		sync.backfill_manager()
			.catch_up_from_peer(peer.id, state)
			.await
	}

	pub async fn catch_up(&self, peer: &Device) {
		self.try_catch_up(peer).await.unwrap();
	}

	/// A tag that is in the library but that no other device hears about.
	pub async fn create_quiet_tag(&self, name: &str) -> tag::Model {
		TagManager::new(Arc::new(self.library.db().conn().clone()))
			.create_tag_entity(name.into(), None, self.id)
			.await
			.unwrap()
	}

	pub async fn create_tag(&self, name: &str) -> Uuid {
		let tag = self.create_quiet_tag(name).await;
		self.library
			.sync_model(&tag, ChangeType::Insert)
			.await
			.unwrap();
		tag.uuid
	}

	pub async fn delete_tag(&self, uuid: Uuid) {
		let tag = self.tag(uuid).await.unwrap();
		self.library
			.sync_model(&tag, ChangeType::Delete)
			.await
			.unwrap();
		tag.delete(self.library.db().conn()).await.unwrap();
	}

	pub async fn tag(&self, uuid: Uuid) -> Option<tag::Model> {
		tag::Entity::find()
			.filter(tag::Column::Uuid.eq(uuid))
			.one(self.library.db().conn())
			.await
			.unwrap()
	}

	/// The text that `rename` gave the tag.
	pub async fn label(&self, uuid: Uuid) -> Option<String> {
		self.tag(uuid).await.and_then(|tag| tag.display_name)
	}

	pub async fn rename(&self, uuid: Uuid, label: &str) {
		let mut active: tag::ActiveModel = self.tag(uuid).await.unwrap().into();
		active.display_name = Set(Some(label.into()));
		active.updated_at = Set(Timestamp::now());
		let tag = active.update(self.library.db().conn()).await.unwrap();
		self.library
			.sync_model(&tag, ChangeType::Update)
			.await
			.unwrap();
	}

	/// Puts an older copy of the library folder where the current one is.
	pub async fn roll_back(&mut self, copy: &Path) {
		let path = self.close().await;
		std::fs::remove_dir_all(&path).unwrap();
		copy_folder(copy, &path);
		self.open(&path, false).await;
	}

	/// Copies the library folder, as a backup does.
	pub async fn copy_library(&mut self, to: &Path) {
		let path = self.close().await;
		copy_folder(&path, to);
		self.open(&path, false).await;
	}

	/// The changes that wait in the log for a version that knows their model.
	pub async fn waiting(&self, model: &str) -> Vec<SharedChangeEntry> {
		let log = self.sync().peer_sync().peer_log().clone();
		log.pending(model, None, 100).await.unwrap()
	}

	/// Whether a change is still in the log of this device.
	pub async fn has_logged(&self, hlc: HLC) -> bool {
		let log = self.sync().peer_sync().peer_log().clone();
		log.position_of(hlc).await.unwrap().is_some()
	}

	/// The sync log of this device.
	pub async fn log(&self) -> Vec<SharedChangeEntry> {
		let log = self.sync().peer_sync().peer_log().clone();
		log.get_since(None, None).await.unwrap()
	}

	/// Puts a change into the log as if this device had made it.
	pub async fn log_change(&self, entry: SharedChangeEntry) {
		let log = self.sync().peer_sync().peer_log().clone();
		let before = log.count().await.unwrap();
		log.append(entry).await.unwrap();
		assert_eq!(log.count().await.unwrap(), before + 1, "two equal clocks");
	}
}

pub fn copy_folder(from: &Path, to: &Path) {
	std::fs::create_dir_all(to).unwrap();
	for entry in std::fs::read_dir(from).unwrap() {
		let path = entry.unwrap().path();
		let target = to.join(path.file_name().unwrap());
		if path.is_dir() {
			copy_folder(&path, &target);
		} else {
			std::fs::copy(&path, &target).unwrap();
		}
	}
}

pub async fn eventually<F, Fut>(what: &str, check: F)
where
	F: FnMut() -> Fut,
	Fut: std::future::Future<Output = bool>,
{
	eventually_in(Duration::from_secs(30), what, check).await;
}

pub async fn eventually_in<F, Fut>(limit: Duration, what: &str, mut check: F)
where
	F: FnMut() -> Fut,
	Fut: std::future::Future<Output = bool>,
{
	let deadline = tokio::time::Instant::now() + limit;
	while !check().await {
		assert!(
			tokio::time::Instant::now() < deadline,
			"{what} did not happen within {limit:?}"
		);
		tokio::time::sleep(Duration::from_millis(20)).await;
	}
}

/// Runs a case with a limit, so that a stuck sync ends as a failure.
pub async fn within_limit(case: impl std::future::Future<Output = ()>) {
	within(LIMIT, case).await;
}

pub async fn within(limit: Duration, case: impl std::future::Future<Output = ()>) {
	tokio::time::timeout(limit, case)
		.await
		.expect("the case ends in time");
}

/// Devices of one library that know each other and have caught up with each other once, so that
/// later catch-ups are the usual incremental ones.
pub async fn devices<const N: usize>(dir: &TempDir, live: bool) -> (Arc<Hub>, [Device; N]) {
	const NAMES: [&str; 3] = ["alice", "bob", "carol"];
	let hub = Arc::new(Hub::default());
	let library = Uuid::new_v4();
	let mut devices = Vec::new();
	for name in &NAMES[..N] {
		devices.push(Device::start(&dir.path().join(name), library, &hub).await);
	}
	for (at, device) in devices.iter().enumerate() {
		for (other, name) in NAMES[..N]
			.iter()
			.enumerate()
			.filter(|(other, _)| *other != at)
		{
			register_device(&device.library, devices[other].id, name)
				.await
				.unwrap();
		}
		device.start_sync(live).await;
	}
	for a in &devices {
		for b in devices.iter().filter(|b| b.id != a.id) {
			hub.connect(a, b);
		}
	}
	for _ in 0..2 {
		for a in &devices {
			for b in devices.iter().filter(|b| b.id != a.id) {
				a.catch_up(b).await;
			}
		}
	}
	for device in &devices {
		hub.take_sent(device);
	}
	(hub, devices.try_into().ok().unwrap())
}
