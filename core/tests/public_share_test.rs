//! Public share grants of an open library: an ended grant stays ended.
//!
//! Old events, repeated events, a device that missed the news and a library that
//! goes back in time must not reopen a grant. Two devices sync over a transport in
//! memory, and nothing here opens a network endpoint.
//!
//! ```bash
//! cargo test -p wing-core --test public_share_test -- --test-threads=1
//! ```

mod helpers;

use std::{
	io::Write,
	path::{Path, PathBuf},
	sync::{Arc, Mutex},
	time::Duration,
};

use helpers::{register_device, MockTransport};
use sea_orm::{ConnectionTrait, EntityTrait, QueryOrder};
use sea_orm_migration::{MigratorTrait, SchemaManager};
use tempfile::TempDir;
use uuid::Uuid;
use wing_core::{
	config::AppConfig,
	domain::addressing::WingPath,
	infra::{
		db::{cipher::LibraryPassword, entities::tag, migration::Migrator, Database},
		sync::{ChangeType, NetworkTransport, SharedChangeEntry, HLC},
	},
	library::{
		public_share::{PublicShareError, PublicShareTarget, Refusal, ShareToken},
		sharing::SharingPolicy,
		Library,
	},
	ops::tags::manager::TagManager,
	service::{sync::state::DeviceSyncState, Service},
	timestamp::Timestamp,
	Core,
};
use wing_share_protocol::password::{derive_share_key, kdf_salt};

const LIMIT: Duration = Duration::from_secs(120);
const MODEL: &str = "public_share";

/// One profile with one library, as a computer of the owner would have.
struct Device {
	core: Core,
	id: Uuid,
	library: Arc<Library>,
}

impl Device {
	/// Starts a profile. `library` is the ID of the library it shares, if any.
	async fn start(dir: &Path, library: Option<Uuid>) -> Self {
		let mut config = AppConfig::default_with_dir(dir.to_path_buf());
		config.services.networking_enabled = false;
		config.services.volume_monitoring_enabled = false;
		config.services.fs_watcher_enabled = false;
		config.services.recovery_enabled = false;
		config.services.statistics_listener_enabled = false;
		let core = Core::new_with_config(dir.to_path_buf(), Some(config), None)
			.await
			.unwrap();
		// The cases swap library folders themselves.
		core.libraries.stop_watching().await.unwrap();
		let (libraries, context) = (&core.libraries, core.context.clone());
		let library = match library {
			Some(id) => {
				libraries
					.create_library_with_id(id, "Album", None, context)
					.await
			}
			None => {
				libraries
					.create_library_no_sync("Album", None, context)
					.await
			}
		};
		Self {
			id: core.device.device_id().unwrap(),
			library: library.unwrap(),
			core,
		}
	}

	async fn close(&self) -> PathBuf {
		let path = self.library.path().to_path_buf();
		self.core
			.libraries
			.close_library(self.library.id())
			.await
			.unwrap();
		path
	}

	async fn open(&mut self, path: &Path) {
		let context = self.core.context.clone();
		self.library = self
			.core
			.libraries
			.open_library(path, context)
			.await
			.unwrap();
	}

	async fn restore(&mut self, backup: &Path) {
		let context = self.core.context.clone();
		self.library = self
			.core
			.libraries
			.restore_library(backup, context, None)
			.await
			.unwrap();
	}

	/// Puts an older copy of the library folder where the current one is.
	async fn roll_back(&mut self, copy: &Path) {
		let path = self.close().await;
		std::fs::remove_dir_all(&path).unwrap();
		copy_folder(copy, &path);
		self.open(&path).await;
	}

	/// Starts sync over `transport`, then leaves every exchange to the test.
	async fn connect(&self, transport: &Arc<MockTransport>, peer: &Device, name: &str) {
		register_device(&self.library, peer.id, name).await.unwrap();
		self.library
			.init_sync_service(self.id, transport.clone() as Arc<dyn NetworkTransport>)
			.await
			.unwrap();
		let sync = self.library.sync_service().unwrap();
		sync.stop().await.unwrap();
		tokio::time::sleep(Duration::from_millis(300)).await;
		sync.peer_sync()
			.set_state_for_test(DeviceSyncState::Ready)
			.await;
		transport
			.register_sync_service(self.id, Arc::downgrade(sync))
			.await;
	}

	/// Fetches everything `peer` has, as a device does after a long absence.
	async fn catch_up(&self, peer: &Device) {
		let sync = self.library.sync_service().unwrap();
		sync.backfill_manager()
			.catch_up_from_peer(peer.id, None)
			.await
			.unwrap();
	}

	async fn receive(&self, entry: SharedChangeEntry) {
		let sync = self.library.sync_service().unwrap();
		sync.peer_sync()
			.on_shared_change_received(entry)
			.await
			.unwrap();
	}

	/// The grant events in the sync log of this device, oldest first.
	async fn events(&self) -> Vec<SharedChangeEntry> {
		let sync = self.library.sync_service().unwrap();
		let log = sync.peer_sync().peer_log();
		let mut events = log.get_since(None, None).await.unwrap();
		events.retain(|entry| entry.model_type == MODEL);
		events
	}

	async fn check(&self, token: &ShareToken) -> Result<Uuid, Refusal> {
		match self.library.public_shares().check(token).await {
			Ok(share) => Ok(share.id()),
			Err(PublicShareError::Refused(refusal)) => Err(refusal),
			Err(error) => panic!("{error}"),
		}
	}

	async fn set_policy(&self, policy: SharingPolicy) {
		self.library
			.update_config(|config| config.settings.sharing = Some(policy))
			.await
			.unwrap();
	}
}

fn copy_folder(from: &Path, to: &Path) {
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

fn entry() -> PublicShareTarget {
	PublicShareTarget::Entry(Uuid::new_v4())
}

fn in_seconds(seconds: i64) -> Timestamp {
	Timestamp::now() + time::Duration::seconds(seconds)
}

async fn tags(library: &Library) -> Vec<tag::Model> {
	tag::Entity::find()
		.order_by_asc(tag::Column::Id)
		.all(library.db().conn())
		.await
		.unwrap()
}

/// Runs a case with a limit, so that a stuck sync ends as a failure.
async fn within_limit(case: impl std::future::Future<Output = ()>) {
	tokio::time::timeout(LIMIT, case)
		.await
		.expect("the case ends in time");
}

/// The acceptance test of SHARE-002.
#[tokio::test]
async fn no_ended_grant_comes_back_in_an_upgraded_library() {
	within_limit(async {
		let dir = TempDir::new().unwrap();
		let mut alice = Device::start(&dir.path().join("alice"), None).await;
		TagManager::new(Arc::new(alice.library.db().conn().clone()))
			.create_tag_entity("taxes".into(), None, alice.id)
			.await
			.unwrap();
		let before = tags(&alice.library).await;
		assert!(!before.is_empty());

		// Turn it into a library from before grants existed, then upgrade it.
		let path = alice.close().await;
		let db = Database::open(&path.join("library.db")).await.unwrap();
		let migrations = Migrator::migrations();
		let ours = migrations
			.iter()
			.position(|migration| migration.name() == "m20261228_000003_create_public_shares")
			.unwrap();
		let steps = u32::try_from(migrations.len() - ours).unwrap();
		Migrator::down(db.conn(), Some(steps)).await.unwrap();
		let schema = SchemaManager::new(db.conn());
		assert!(!schema.has_table("public_shares").await.unwrap());
		db.conn().clone().close().await.unwrap();
		drop(db);
		alice.open(&path).await;
		assert_eq!(tags(&alice.library).await, before);

		let bob = Device::start(&dir.path().join("bob"), Some(alice.library.id())).await;
		let (to_bob, to_alice) = MockTransport::new_pair(alice.id, bob.id);
		bob.connect(&to_alice, &alice, "Alice").await;
		alice.connect(&to_bob, &bob, "Bob").await;

		let shares = alice.library.public_shares();
		let revoked = shares.create(entry(), None, None).await.unwrap();
		let expired = shares
			.create(entry(), Some(in_seconds(3600)), None)
			.await
			.unwrap();
		let kept = shares.create(entry(), None, None).await.unwrap();
		// Bob confirms what he got, and Alice then prunes her log.
		let old_events = alice.events().await;
		assert_eq!(old_events.len(), 3);
		bob.catch_up(&alice).await;
		for device in [&alice, &bob] {
			for share in [&revoked, &expired, &kept] {
				assert_eq!(device.check(&share.token).await, Ok(share.id));
			}
		}
		// Copies of the library from while all three grants were valid.
		let backup = dir.path().join("backup");
		alice
			.library
			.export_backup(&backup, false, false)
			.await
			.unwrap();
		let folder = dir.path().join("folder");
		let path = alice.close().await;
		copy_folder(&path, &folder);
		alice.open(&path).await;
		alice.connect(&to_bob, &bob, "Bob").await;

		let shares = alice.library.public_shares();
		shares.revoke(revoked.id).await.unwrap();
		shares.expire_at(expired.id, in_seconds(1)).await.unwrap();
		tokio::time::sleep(Duration::from_millis(1200)).await;
		bob.catch_up(&alice).await;
		let expected = [
			(&revoked, Err(Refusal::Revoked)),
			(&expired, Err(Refusal::Expired)),
			(&kept, Ok(kept.id)),
		];
		let assert_ended = async |device: &Device, when: &str| {
			for (share, answer) in &expected {
				assert_eq!(device.check(&share.token).await, *answer, "{when}");
			}
		};
		assert_ended(&alice, "after the end").await;
		assert_ended(&bob, "after the end, on the other device").await;

		// The old events again: as they were, backwards, and with a newer clock,
		// which is how a device that missed the end sends its copy.
		for device in [&alice, &bob] {
			for entry in old_events.iter().chain(old_events.iter().rev()) {
				device.receive(entry.clone()).await;
				let mut newer = entry.clone();
				newer.hlc.timestamp += 3_600_000;
				newer.change_type = ChangeType::Update;
				device.receive(newer).await;
			}
			assert_ended(device, "after the old events").await;
		}

		// The same device restores the backup. It is offline until it connects.
		let path = alice.close().await;
		std::fs::rename(&path, dir.path().join("replaced")).unwrap();
		alice.restore(&backup).await;
		assert_ended(&alice, "after a restore, offline").await;
		alice.connect(&to_bob, &bob, "Bob").await;
		assert_ended(&alice, "after a restore").await;
		for entry in &old_events {
			alice.receive(entry.clone()).await;
		}
		alice.catch_up(&bob).await;
		bob.catch_up(&alice).await;
		assert_ended(&alice, "after a restore and a sync").await;
		assert_ended(&bob, "after the other device restored").await;

		// The folder itself is put back, without the restore command.
		alice.roll_back(&folder).await;
		assert_ended(&alice, "with an old folder, offline").await;
		alice.connect(&to_bob, &bob, "Bob").await;
		alice.catch_up(&bob).await;
		assert_ended(&alice, "with an old folder").await;

		// Another computer remembers nothing, so not even the third grant opens.
		let mut carol = Device::start(&dir.path().join("carol"), None).await;
		carol.restore(&backup).await;
		for share in [&revoked, &expired, &kept] {
			assert_eq!(carol.check(&share.token).await, Err(Refusal::Restored));
		}
		// Bob still has the third one, and must not vouch for it there.
		let (to_bob, _) = MockTransport::new_pair(carol.id, bob.id);
		carol.connect(&to_bob, &bob, "Bob").await;
		to_bob
			.register_sync_service(bob.id, Arc::downgrade(bob.library.sync_service().unwrap()))
			.await;
		carol.catch_up(&bob).await;
		for share in [&revoked, &expired, &kept] {
			assert_eq!(carol.check(&share.token).await, Err(Refusal::Revoked));
		}
		carol.core.shutdown().await.unwrap();
		bob.core.shutdown().await.unwrap();
		alice.core.shutdown().await.unwrap();
	})
	.await;
}

#[tokio::test]
async fn a_device_that_missed_the_revocation_cannot_bring_the_grant_back() {
	within_limit(async {
		let dir = TempDir::new().unwrap();
		let mut alice = Device::start(&dir.path().join("alice"), None).await;
		let bob = Device::start(&dir.path().join("bob"), Some(alice.library.id())).await;
		let path = alice.close().await;
		let folder = dir.path().join("folder");
		copy_folder(&path, &folder);
		alice.open(&path).await;

		let (to_bob, to_alice) = MockTransport::new_pair(alice.id, bob.id);
		bob.connect(&to_alice, &alice, "Alice").await;
		alice.connect(&to_bob, &bob, "Bob").await;
		let share = alice
			.library
			.public_shares()
			.create(entry(), Some(in_seconds(3600)), None)
			.await
			.unwrap();
		bob.catch_up(&alice).await;

		// Bob is away while Alice revokes, and his edit does not know about it.
		let shares = alice.library.public_shares();
		shares.revoke(share.id).await.unwrap();
		shares.revoke(share.id).await.unwrap();
		bob.library
			.public_shares()
			.expire_at(share.id, in_seconds(1800))
			.await
			.unwrap();
		assert_eq!(bob.check(&share.token).await, Ok(share.id));
		let edit = bob.events().await.pop().unwrap();
		assert!(edit.data["revoked_at"].is_null());
		alice.receive(edit).await;
		assert_eq!(alice.check(&share.token).await, Err(Refusal::Revoked));

		// Alice's library goes back to before the grant, so its row is gone.
		alice.roll_back(&folder).await;
		assert_eq!(alice.check(&share.token).await, Err(Refusal::Unknown));
		alice.connect(&to_bob, &bob, "Bob").await;
		alice.catch_up(&bob).await;
		assert_eq!(alice.check(&share.token).await, Err(Refusal::Revoked));

		// What Alice remembers now ends the grant on Bob too.
		bob.catch_up(&alice).await;
		assert_eq!(bob.check(&share.token).await, Err(Refusal::Revoked));
		bob.core.shutdown().await.unwrap();
		alice.core.shutdown().await.unwrap();
	})
	.await;
}

/// Most catch-ups only fetch the log, so what Alice remembers must be in hers.
#[tokio::test]
async fn a_revocation_that_only_this_device_remembers_reaches_the_log() {
	within_limit(async {
		let dir = TempDir::new().unwrap();
		let mut alice = Device::start(&dir.path().join("alice"), None).await;
		let bob = Device::start(&dir.path().join("bob"), Some(alice.library.id())).await;
		let path = alice.close().await;
		let folder = dir.path().join("folder");
		copy_folder(&path, &folder);
		alice.open(&path).await;

		let (to_bob, to_alice) = MockTransport::new_pair(alice.id, bob.id);
		bob.connect(&to_alice, &alice, "Alice").await;
		alice.connect(&to_bob, &bob, "Bob").await;
		let shares = alice.library.public_shares();
		let share = shares.create(entry(), None, None).await.unwrap();
		bob.catch_up(&alice).await;
		shares.revoke(share.id).await.unwrap();

		// Alice's library forgets the grant, and Bob, who missed the news, sends it.
		alice.roll_back(&folder).await;
		alice.connect(&to_bob, &bob, "Bob").await;
		bob.library
			.public_shares()
			.expire_at(share.id, in_seconds(1800))
			.await
			.unwrap();
		let edit = bob.events().await.pop().unwrap();
		assert!(edit.data["revoked_at"].is_null());
		alice.receive(edit.clone()).await;
		assert_eq!(alice.check(&share.token).await, Err(Refusal::Revoked));

		let events = alice.events().await;
		let news = events.last().unwrap();
		assert_eq!((news.record_uuid, news.hlc.device_id), (share.id, alice.id));
		assert!(news.hlc > edit.hlc && !news.data["revoked_at"].is_null());
		bob.receive(news.clone()).await;
		assert_eq!(bob.check(&share.token).await, Err(Refusal::Revoked));

		// Both know the same now, so an old change starts no new exchange.
		alice.receive(edit).await;
		// The log can have dropped the news, because Bob acknowledged it.
		for device in [&alice, &bob] {
			assert!(device.events().await.iter().all(|e| e.hlc <= news.hlc));
		}
		bob.core.shutdown().await.unwrap();
		alice.core.shutdown().await.unwrap();
	})
	.await;
}

#[tokio::test]
async fn a_revocation_counts_whatever_its_clock_and_route() {
	within_limit(async {
		let dir = TempDir::new().unwrap();
		let mut alice = Device::start(&dir.path().join("alice"), None).await;
		let bob = Device::start(&dir.path().join("bob"), Some(alice.library.id())).await;
		let (to_bob, to_alice) = MockTransport::new_pair(alice.id, bob.id);
		bob.connect(&to_alice, &alice, "Alice").await;
		alice.connect(&to_bob, &bob, "Bob").await;

		let shares = alice.library.public_shares();
		let slow = shares.create(entry(), None, None).await.unwrap();
		let offline = shares.create(entry(), None, None).await.unwrap();
		let pruned = shares.create(entry(), None, None).await.unwrap();
		bob.catch_up(&alice).await;

		// The clock of Alice went back before she revoked.
		shares.revoke(slow.id).await.unwrap();
		let mut event = alice.events().await.pop().unwrap();
		event.hlc = HLC {
			timestamp: event.hlc.timestamp - 86_400_000,
			..event.hlc
		};
		bob.receive(event).await;
		assert_eq!(bob.check(&slow.token).await, Err(Refusal::Revoked));

		// Revoked while sync was not running: the log gets it at the next start.
		let path = alice.close().await;
		alice.open(&path).await;
		assert!(alice.library.sync_service().is_none());
		let shares = alice.library.public_shares();
		shares.revoke(offline.id).await.unwrap();
		alice.connect(&to_bob, &bob, "Bob").await;
		let logged = alice.events().await;
		let last = logged.last().unwrap();
		assert_eq!(last.record_uuid, offline.id);
		assert!(!last.data["revoked_at"].is_null());
		bob.receive(last.clone()).await;
		assert_eq!(bob.check(&offline.token).await, Err(Refusal::Revoked));

		// The log is gone, so only the snapshot of the current state is left.
		alice
			.library
			.public_shares()
			.revoke(pruned.id)
			.await
			.unwrap();
		let sync = alice.library.sync_service().unwrap();
		sync.peer_sync()
			.peer_log()
			.conn()
			.execute_unprepared("DELETE FROM shared_changes")
			.await
			.unwrap();
		bob.catch_up(&alice).await;
		assert_eq!(bob.check(&pruned.token).await, Err(Refusal::Revoked));
		bob.core.shutdown().await.unwrap();
		alice.core.shutdown().await.unwrap();
	})
	.await;
}

#[tokio::test]
async fn the_sharing_policy_decides_whether_a_grant_can_exist() {
	within_limit(async {
		let dir = TempDir::new().unwrap();
		let device = Device::start(&dir.path().join("alice"), None).await;
		let shares = device.library.public_shares();
		let share = shares.create(entry(), None, None).await.unwrap();

		for policy in [SharingPolicy::Off, SharingPolicy::PairedDevices] {
			device.set_policy(policy).await;
			let refused = shares.create(entry(), None, None).await.unwrap_err();
			assert!(matches!(refused, PublicShareError::Policy(_)), "{refused}");
			assert!(refused.to_string().contains("public link"), "{refused}");
			let refused = shares.check(&share.token).await.unwrap_err();
			assert!(matches!(refused, PublicShareError::Policy(_)), "{refused}");
		}
		device.set_policy(SharingPolicy::Unrestricted).await;
		assert_eq!(device.check(&share.token).await, Ok(share.id));
		// Ending a grant never needs permission.
		device.set_policy(SharingPolicy::Off).await;
		shares.revoke(share.id).await.unwrap();
		device.set_policy(SharingPolicy::Unrestricted).await;
		assert_eq!(device.check(&share.token).await, Err(Refusal::Revoked));

		// A protected library shares nothing until its owner chooses.
		let password = LibraryPassword::new("public-share-test-only".into());
		let context = device.core.context.clone();
		let protected = device
			.core
			.libraries
			.create_library_with_password("Taxes", None, context, Some(&password))
			.await
			.unwrap();
		let refused = protected
			.public_shares()
			.create(entry(), None, None)
			.await
			.unwrap_err();
		assert!(refused.to_string().contains("has not chosen"), "{refused}");
		let stored = protected
			.db()
			.conn()
			.query_all_raw(sea_orm::Statement::from_string(
				sea_orm::DbBackend::Sqlite,
				"SELECT id FROM public_shares",
			))
			.await
			.unwrap();
		assert!(stored.is_empty());
		device.core.shutdown().await.unwrap();
	})
	.await;
}

#[tokio::test]
async fn an_expiry_only_moves_earlier_and_never_reopens_a_grant() {
	within_limit(async {
		let dir = TempDir::new().unwrap();
		let device = Device::start(&dir.path().join("alice"), None).await;
		let shares = device.library.public_shares();
		let refused = shares
			.create(entry(), Some(in_seconds(-1)), None)
			.await
			.unwrap_err();
		assert!(matches!(refused, PublicShareError::ExpiryPassed));
		let refused = shares.create(entry(), None, Some("  ")).await.unwrap_err();
		assert!(matches!(refused, PublicShareError::BlankPassword));

		let targets = [
			PublicShareTarget::Wing(Uuid::new_v4()),
			PublicShareTarget::Path(WingPath::local(dir.path().join("photos"))),
			entry(),
		];
		for target in targets {
			let share = shares.create(target.clone(), None, None).await.unwrap();
			let valid = shares.check(&share.token).await.unwrap();
			assert_eq!(valid.target(), &target);
			assert_eq!(valid.expires_at(), None);

			let end = in_seconds(1800);
			shares.expire_at(share.id, end).await.unwrap();
			let valid = shares.check(&share.token).await.unwrap();
			assert_eq!(valid.expires_at(), Some(end));
			let refused = shares.expire_at(share.id, in_seconds(3600)).await;
			assert!(matches!(refused, Err(PublicShareError::ExpiryOnlyEarlier)));

			shares.revoke(share.id).await.unwrap();
			for at in [in_seconds(60), in_seconds(3600)] {
				let refused = shares.expire_at(share.id, at).await.unwrap_err();
				assert!(
					matches!(refused, PublicShareError::Refused(Refusal::Revoked)),
					"{refused}"
				);
			}
			assert_eq!(device.check(&share.token).await, Err(Refusal::Revoked));
		}

		let short = shares
			.create(entry(), Some(in_seconds(1)), None)
			.await
			.unwrap();
		assert_eq!(device.check(&short.token).await, Ok(short.id));
		tokio::time::sleep(Duration::from_millis(1100)).await;
		assert_eq!(device.check(&short.token).await, Err(Refusal::Expired));
		let refused = shares.expire_at(short.id, in_seconds(60)).await;
		assert!(matches!(
			refused,
			Err(PublicShareError::Refused(Refusal::Expired))
		));
		let missing = Uuid::new_v4();
		for refused in [
			shares.revoke(missing).await,
			shares.expire_at(missing, in_seconds(60)).await,
		] {
			assert!(matches!(
				refused,
				Err(PublicShareError::Refused(Refusal::Unknown))
			));
		}
		device.core.shutdown().await.unwrap();
	})
	.await;
}

/// What every crate in this process logs, at every level.
#[derive(Clone, Default)]
struct Captured(Arc<Mutex<Vec<u8>>>);

impl Write for Captured {
	fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
		self.0.lock().unwrap().extend_from_slice(bytes);
		Ok(bytes.len())
	}

	fn flush(&mut self) -> std::io::Result<()> {
		Ok(())
	}
}

fn contains(bytes: &[u8], text: &[u8]) -> bool {
	bytes.windows(text.len()).any(|window| window == text)
}

/// Files below `root` that hold any of `needles`.
fn find(root: &Path, needles: &[Vec<u8>]) -> Vec<PathBuf> {
	let mut found = Vec::new();
	let mut pending = vec![root.to_path_buf()];
	while let Some(folder) = pending.pop() {
		for entry in std::fs::read_dir(&folder).unwrap() {
			let path = entry.unwrap().path();
			if path.is_dir() {
				pending.push(path);
			} else if let Ok(bytes) = std::fs::read(&path) {
				if needles.iter().any(|needle| contains(&bytes, needle)) {
					found.push(path);
				}
			}
		}
	}
	found
}

#[tokio::test]
async fn secrets_stay_out_of_files_logs_events_and_messages() {
	const PASSWORD: &str = "correct horse battery staple";
	let logs = Captured::default();
	let writer = logs.clone();
	tracing_subscriber::fmt()
		.with_max_level(tracing::Level::TRACE)
		.with_ansi(false)
		.with_writer(move || writer.clone())
		.init();
	within_limit(async {
		let dir = TempDir::new().unwrap();
		let alice = Device::start(&dir.path().join("alice"), None).await;
		let bob = Device::start(&dir.path().join("bob"), Some(alice.library.id())).await;
		let (to_bob, to_alice) = MockTransport::new_pair(alice.id, bob.id);
		bob.connect(&to_alice, &alice, "Alice").await;
		alice.connect(&to_bob, &bob, "Bob").await;
		let mut bus = alice.library.event_bus().subscribe();
		let mut sync_bus = alice.library.sync_events().subscribe();

		let shares = alice.library.public_shares();
		let share = shares
			.create(entry(), Some(in_seconds(3600)), Some(PASSWORD))
			.await
			.unwrap();
		let valid = shares.check(&share.token).await.unwrap();
		let key = valid.password().unwrap();
		let derived = derive_share_key(PASSWORD, &share.token, key.params()).unwrap();
		assert_eq!(key.key(), &derived);
		let wrong = derive_share_key("another", &share.token, key.params()).unwrap();
		assert_ne!(key.key(), &wrong);

		// The other device knows the grant and refuses it, because it has no key.
		bob.catch_up(&alice).await;
		assert_eq!(
			bob.check(&share.token).await,
			Err(Refusal::PasswordElsewhere)
		);
		let backup = dir.path().join("backup");
		alice
			.library
			.export_backup(&backup, true, true)
			.await
			.unwrap();

		let mut secrets = vec![
			PASSWORD.as_bytes().to_vec(),
			share.token.to_string().into_bytes(),
			share.token.as_bytes().to_vec(),
		];
		for bytes in [
			&derived[..],
			share.token.as_bytes(),
			&kdf_salt(&share.token),
		] {
			secrets.push(bytes.to_vec());
			secrets.push(hex::encode(bytes).into_bytes());
			secrets.push(serde_json::to_vec(bytes).unwrap());
		}
		let in_text = |text: &str| {
			secrets
				.iter()
				.any(|secret| contains(text.as_bytes(), secret))
		};

		// Messages between the devices, events and the text a person may read.
		let mut texts = Vec::new();
		for (from, to) in [(alice.id, bob.id), (bob.id, alice.id)] {
			for message in to_bob.get_messages_between(from, to).await {
				texts.push(serde_json::to_string(&message).unwrap());
			}
		}
		for event in alice.events().await.iter().chain(&bob.events().await) {
			texts.push(serde_json::to_string(event).unwrap());
		}
		while let Ok(event) = bus.try_recv() {
			texts.push(format!("{event:?}"));
		}
		let mut announced = false;
		while let Ok(event) = sync_bus.try_recv() {
			let text = format!("{event:?}");
			announced |= text.contains(MODEL);
			texts.push(text);
		}
		assert!(announced, "the grant went through the sync bus");
		texts.push(format!("{share:?} {valid:?}"));
		alice.set_policy(SharingPolicy::Off).await;
		for error in [
			shares.check(&share.token).await.unwrap_err(),
			shares
				.create(entry(), None, Some(PASSWORD))
				.await
				.unwrap_err(),
		] {
			texts.push(format!("{error} {error:?}"));
		}
		alice.set_policy(SharingPolicy::Unrestricted).await;
		shares.revoke(share.id).await.unwrap();
		let error = shares.check(&share.token).await.unwrap_err();
		texts.push(format!("{error} {error:?}"));
		for text in &texts {
			assert!(!in_text(text), "a secret is in {text}");
		}

		// Everything both profiles and the backup wrote, the key store included.
		alice.close().await;
		bob.close().await;
		bob.core.shutdown().await.unwrap();
		alice.core.shutdown().await.unwrap();
		assert_eq!(find(dir.path(), &secrets), Vec::<PathBuf>::new());
		let hash = alice_hash(&texts);
		assert!(
			find(&backup, &[hash.into_bytes()]).contains(&backup.join("library.db")),
			"the search finds what is there"
		);
		let logs = logs.0.lock().unwrap();
		assert!(contains(&logs, share.id.to_string().as_bytes()));
		for secret in &secrets {
			assert!(!contains(&logs, secret), "a secret is in the logs");
		}
	})
	.await;
}

/// The stored hash of the only token, taken from what the devices exchanged.
fn alice_hash(texts: &[String]) -> String {
	texts
		.iter()
		.find_map(|text| text.split_once("\"token_hash\":\""))
		.map(|(_, rest)| rest[..64].to_string())
		.expect("the grant was synced")
}
