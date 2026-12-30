//! Class of a volume: what detection suggests, what the user chose and what the probe may do.
//!
//! The rules for an SSD, a USB bridge, a network mount and missing metadata are tested with a
//! fake sysfs next to the code, in `volume::platform::linux` and `volume::medium`. Here a real
//! ext4 image on a loop device is unplugged, plugged in again and mounted read-only. Mounting
//! needs root, directly or through `sudo -n`. Without either, those cases say so and return,
//! except in CI, where they fail.
//!
//! ```bash
//! cargo test -p wing-core --test volume_class_test -- --test-threads=1
//! ```

mod helpers;

use std::{sync::Arc, time::Duration};

use anyhow::{Context, Result};
use helpers::TwoDeviceHarnessBuilder;
use sea_orm::{ColumnTrait, EntityTrait, QueryFilter};
use serde_json::{json, Value};
use wing_core::{
	infra::{
		daemon::rpc::RpcServer,
		db::entities::volume,
		sync::{ChangeType, Syncable},
	},
	library::Library,
	Core,
};

const LIMIT: Duration = Duration::from_secs(60);

async fn rpc(core: &Arc<Core>, library: &Library, method: &str, payload: Value) -> Result<Value> {
	tokio::time::timeout(
		LIMIT,
		RpcServer::execute_json_operation(method, Some(library.id()), payload, core),
	)
	.await
	.context(method.to_string())?
	.map_err(anyhow::Error::msg)
}

async fn set_class(core: &Arc<Core>, library: &Library, id: &Value, class: Value) -> Result<Value> {
	let payload = json!({ "volume_id": id, "class": class });
	rpc(core, library, "action:volumes.set_class.input", payload).await
}

#[cfg(target_os = "linux")]
mod mounted {
	use std::{
		path::{Path, PathBuf},
		process::Command,
	};

	use anyhow::ensure;
	use tempfile::TempDir;
	use wing_core::infra::event::Event;

	use super::*;

	fn root_command(args: &[&str]) -> Result<()> {
		// SAFETY: geteuid has no preconditions.
		let mut command = if unsafe { libc::geteuid() } == 0 {
			Command::new(args[0])
		} else {
			let mut sudo = Command::new("sudo");
			sudo.arg("-n").arg(args[0]);
			sudo
		};
		let output = command.args(&args[1..]).output()?;
		ensure!(
			output.status.success(),
			"{args:?}: {}",
			String::from_utf8_lossy(&output.stderr)
		);
		Ok(())
	}

	/// Whether this machine can mount the disk images. CI has to.
	fn can_mount() -> bool {
		if root_command(&["true"]).is_ok() {
			return true;
		}
		assert!(
			std::env::var_os("CI").is_none(),
			"CI must be able to mount loop devices"
		);
		eprintln!("SKIPPED: mounting a disk image needs root or passwordless sudo");
		false
	}

	/// An ext4 image that can be mounted and unmounted at one place.
	struct Disk {
		image: PathBuf,
		mount_point: PathBuf,
		_dir: TempDir,
	}

	impl Disk {
		fn new() -> Result<Self> {
			let dir = tempfile::tempdir()?;
			let mount_point = dir.path().canonicalize()?.join("disk");
			std::fs::create_dir(&mount_point)?;
			let image = dir.path().join("disk.img");
			std::fs::File::create(&image)?.set_len(64 << 20)?;
			// SAFETY: neither call has preconditions.
			let (uid, gid) = unsafe { (libc::geteuid(), libc::getegid()) };
			let made = Command::new("mkfs.ext4")
				.args(["-q", "-F", "-E", &format!("root_owner={uid}:{gid}")])
				.arg(&image)
				.output()?;
			ensure!(made.status.success(), "mkfs.ext4 failed");
			Ok(Self {
				image,
				mount_point,
				_dir: dir,
			})
		}

		fn mount(&self, options: &str) -> Result<()> {
			root_command(&[
				"mount",
				"-o",
				options,
				arg(&self.image),
				arg(&self.mount_point),
			])
		}

		fn unmount(&self) -> Result<()> {
			for _ in 0..50 {
				if root_command(&["umount", arg(&self.mount_point)]).is_ok() {
					return Ok(());
				}
				std::thread::sleep(Duration::from_millis(100));
			}
			root_command(&["umount", arg(&self.mount_point)])
		}

		fn files(&self) -> Result<std::collections::BTreeSet<std::ffi::OsString>> {
			std::fs::read_dir(&self.mount_point)?
				.map(|entry| Ok(entry?.file_name()))
				.collect()
		}

		fn digest(&self) -> Result<blake3::Hash> {
			Ok(blake3::hash(&std::fs::read(&self.image)?))
		}
	}

	impl Drop for Disk {
		fn drop(&mut self) {
			while root_command(&["umount", "-l", arg(&self.mount_point)]).is_ok() {}
		}
	}

	fn arg(path: &Path) -> &str {
		path.to_str().expect("a UTF-8 path")
	}

	async fn start(data: &TempDir) -> (Arc<Core>, Arc<Library>) {
		let core = Arc::new(Core::new(data.path().to_path_buf()).await.unwrap());
		let library = core.libraries.list().await[0].clone();
		(core, library)
	}

	/// The mounted disk as clients read it.
	async fn listed(core: &Arc<Core>, library: &Library, disk: &Disk) -> Result<Option<Value>> {
		core.volumes.refresh_volumes().await?;
		let payload = json!({ "filter": "All" });
		let list = rpc(core, library, "query:volumes.list", payload).await?;
		let volumes = list["volumes"].as_array().context("no volumes")?;
		Ok(volumes
			.iter()
			.find(|volume| volume["mount_point"] == json!(disk.mount_point))
			.cloned())
	}

	async fn found(core: &Arc<Core>, library: &Library, disk: &Disk) -> Result<Value> {
		let volume = listed(core, library, disk).await?;
		volume.context("the mounted disk is not listed")
	}

	async fn track(core: &Arc<Core>, library: &Library, disk: &Disk) -> Result<Value> {
		let volume = found(core, library, disk).await?;
		let payload = json!({ "fingerprint": volume["fingerprint"], "display_name": "USB" });
		rpc(core, library, "action:volumes.track.input", payload).await?;
		found(core, library, disk).await
	}

	fn signal<'a>(volume: &'a Value, kind: &str) -> Option<&'a Value> {
		let signals = volume["class_evidence"]["signals"].as_array()?;
		signals.iter().find(|signal| signal["type"] == kind)
	}

	#[tokio::test]
	async fn a_chosen_class_survives_a_remount_and_a_restart_until_it_is_removed() -> Result<()> {
		if !can_mount() {
			return Ok(());
		}
		let disk = Disk::new()?;
		disk.mount("loop")?;
		let data = TempDir::new()?;
		let (core, library) = start(&data).await;

		let volume = found(&core, &library, &disk).await?;
		let error = set_class(&core, &library, &volume["id"], json!("HDD"))
			.await
			.unwrap_err();
		assert!(error.to_string().contains("not tracked"), "{error}");

		let volume = track(&core, &library, &disk).await?;
		let id = &volume["id"];
		// A loop device hides the disk under the image, so nothing here may look certain.
		let suggested = volume["disk_type"].clone();
		let confidence = volume["class_evidence"]["confidence"].clone();
		assert!(confidence == "Low" || confidence == "Unknown", "{volume}");
		assert_eq!(signal(&volume, "VirtualDisk").unwrap()["name"], "loop");
		assert_eq!(signal(&volume, "FileSystem").unwrap()["name"], "ext4");
		assert_eq!(volume["user_class"], Value::Null);

		let set = set_class(&core, &library, id, json!("HDD")).await?;
		assert_eq!(set["volume"]["user_class"], "HDD");
		let check = async |core: &Arc<Core>, library: &Library, class: Value, when: &str| {
			let volume = found(core, library, &disk).await?;
			assert_eq!(volume["user_class"], class, "{when}");
			assert_eq!(volume["disk_type"], suggested, "{when}");
			assert_eq!(volume["class_evidence"]["confidence"], confidence, "{when}");
			assert_eq!(&volume["id"], id, "{when}");
			// What the core itself decides by, for example the size of a copy buffer.
			let volumes = core.volumes.get_all_volumes().await;
			let live = volumes
				.iter()
				.find(|volume| volume.mount_point == disk.mount_point)
				.context(when.to_string())?;
			assert_eq!(json!(live.user_class), class, "{when}");
			anyhow::Ok(())
		};
		check(&core, &library, json!("HDD"), "after it was set").await?;

		disk.unmount()?;
		core.volumes.refresh_volumes().await?;
		let volumes = core.volumes.get_all_volumes().await;
		assert!(volumes.iter().all(|v| v.mount_point != disk.mount_point));
		disk.mount("loop")?;
		check(&core, &library, json!("HDD"), "after a remount").await?;

		core.shutdown().await.unwrap();
		drop((library, core));
		disk.unmount()?;
		let (core, library) = start(&data).await;
		disk.mount("loop")?;
		check(&core, &library, json!("HDD"), "after a restart").await?;

		// Detection writes the row of the volume every hour, and the choice has to outlive that.
		let row = async || -> Result<volume::Model> {
			volume::Entity::find()
				.filter(volume::Column::Uuid.eq(serde_json::from_value::<uuid::Uuid>(id.clone())?))
				.one(library.db().conn())
				.await?
				.context("no row")
		};
		let fingerprint = wing_core::volume::VolumeFingerprint(row().await?.fingerprint);
		let live = core.volumes.get_volume(&fingerprint).await.unwrap();
		core.volumes
			.update_tracked_volume_state(&library, &fingerprint, &live)
			.await?;
		assert_eq!(row().await?.user_class.as_deref(), Some("HDD"));

		let error = set_class(&core, &library, id, json!("Unknown")).await;
		assert!(error.is_err(), "a choice that says nothing is refused");
		let cleared = set_class(&core, &library, id, Value::Null).await?;
		assert_eq!(cleared["volume"]["user_class"], Value::Null);
		check(&core, &library, Value::Null, "after it was removed").await?;
		assert_eq!(row().await?.user_class, None);
		core.shutdown().await.unwrap();
		Ok(())
	}

	#[tokio::test]
	async fn the_name_given_with_track_is_shown_sent_to_clients_and_kept() -> Result<()> {
		if !can_mount() {
			return Ok(());
		}
		let disk = Disk::new()?;
		disk.mount("loop")?;
		let data = TempDir::new()?;
		let (core, library) = start(&data).await;
		let unnamed = found(&core, &library, &disk).await?;
		assert_eq!(unnamed["display_name"], "disk", "the name of its folder");

		// `track` names it "USB", as `wing volume track --name USB` does.
		let mut events = core.events.subscribe();
		let volume = track(&core, &library, &disk).await?;
		assert_eq!(volume["display_name"], "USB");
		let mut sent = Vec::new();
		let mut names = || {
			while let Ok(event) = events.try_recv() {
				if let Event::ResourceChanged { resource, .. } = event {
					if resource["mount_point"] == json!(disk.mount_point) {
						sent.push((resource["id"].clone(), resource["display_name"].clone()));
					}
				}
			}
			std::mem::take(&mut sent)
		};
		assert!(
			names().contains(&(volume["id"].clone(), json!("USB"))),
			"clients did not hear the name"
		);

		// A tracked volume takes another name the same way, and none keeps the one it has.
		let method = "action:volumes.track.input";
		for (given, expected) in [
			(json!("Film archive"), "Film archive"),
			(Value::Null, "Film archive"),
		] {
			let payload = json!({ "fingerprint": volume["fingerprint"], "display_name": given });
			let tracked = rpc(&core, &library, method, payload).await?;
			assert_eq!(tracked["name"], expected);
			assert_eq!(tracked["volume_id"], volume["id"]);
			let heard = names();
			assert!(!heard.is_empty(), "clients did not hear the change");
			for name in heard {
				assert_eq!(name, (volume["id"].clone(), json!(expected)));
			}
			let listed = found(&core, &library, &disk).await?;
			assert_eq!(listed["display_name"], expected);
			assert_eq!(listed["id"], volume["id"]);
		}
		core.shutdown().await.unwrap();
		drop((library, core));

		let (core, library) = start(&data).await;
		let listed = found(&core, &library, &disk).await?;
		assert_eq!(listed["display_name"], "Film archive");
		// Somebody changes the name in the library, as the row of a restored library does.
		let mut events = core.events.subscribe();
		let id: uuid::Uuid = serde_json::from_value(volume["id"].clone())?;
		volume::Entity::update_many()
			.col_expr(
				volume::Column::DisplayName,
				sea_orm::sea_query::Expr::value("Restored"),
			)
			.filter(volume::Column::Uuid.eq(id))
			.exec(library.db().conn())
			.await?;
		core.volumes.refresh_volumes().await?;
		let mut heard = false;
		while let Ok(event) = events.try_recv() {
			if let Event::ResourceChanged { resource, .. } = event {
				heard |= resource["id"] == volume["id"] && resource["display_name"] == "Restored";
			}
		}
		assert!(heard, "a refresh kept the change to itself");
		core.shutdown().await.unwrap();
		Ok(())
	}

	#[tokio::test]
	async fn a_read_only_volume_is_never_written_by_the_probe() -> Result<()> {
		if !can_mount() {
			return Ok(());
		}
		let disk = Disk::new()?;
		// Without a replay of the journal, the kernel leaves every byte of the image alone.
		disk.mount("loop,ro,noload")?;
		let before = disk.digest()?;
		let data = TempDir::new()?;
		let (core, library) = start(&data).await;

		let volume = track(&core, &library, &disk).await?;
		assert_eq!(volume["is_read_only"], true);
		let payload = json!({ "fingerprint": volume["fingerprint"] });
		let error = rpc(&core, &library, "action:volumes.speed_test.input", payload)
			.await
			.unwrap_err();
		assert!(error.to_string().contains("read-only"), "{error}");
		let after = found(&core, &library, &disk).await?;
		assert_eq!(after["read_speed_mbps"], Value::Null);
		assert_eq!(signal(&after, "Probe"), None);
		assert_eq!(disk.digest()?, before);
		core.shutdown().await.unwrap();
		Ok(())
	}

	#[tokio::test]
	async fn the_probe_runs_on_request_only_and_its_result_outlives_a_remount() -> Result<()> {
		if !can_mount() {
			return Ok(());
		}
		let disk = Disk::new()?;
		let data = TempDir::new()?;
		let (core, library) = start(&data).await;
		let mut events = core.events.subscribe();
		disk.mount("loop")?;
		let volume = track(&core, &library, &disk).await?;
		// The defect: every volume that appeared got a 10 MB test file right away.
		tokio::time::sleep(Duration::from_secs(5)).await;
		while let Ok(event) = events.try_recv() {
			assert!(
				!matches!(
					event,
					Event::VolumeSpeedTested { .. } | Event::VolumeError { .. }
				),
				"a probe ran on its own: {event:?}"
			);
		}
		let idle = found(&core, &library, &disk).await?;
		assert_eq!(idle["write_speed_mbps"], Value::Null);
		assert_eq!(signal(&idle, "Probe"), None);

		let files = disk.files()?;
		let payload = json!({ "fingerprint": volume["fingerprint"] });
		let method = "action:volumes.speed_test.input";
		let speeds = rpc(&core, &library, method, payload).await?;
		assert!(speeds["write_speed_mbps"].as_u64() > Some(0), "{speeds}");
		let measured = found(&core, &library, &disk).await?;
		let probe = signal(&measured, "Probe").context("no probe")?.clone();
		assert!(probe["read_us"].is_u64() && probe["write_us"].is_u64());
		// The file cache behind the image answered, which says nothing about a disk.
		assert_eq!(measured["disk_type"], volume["disk_type"], "{measured}");
		assert_eq!(disk.files()?, files, "the probe left a file behind");

		disk.unmount()?;
		core.volumes.refresh_volumes().await?;
		disk.mount("loop")?;
		let again = found(&core, &library, &disk).await?;
		assert_eq!(signal(&again, "Probe"), Some(&probe));
		core.shutdown().await.unwrap();
		drop((library, core));

		// The disk is there before the library opens. Regression: the update went out with an id
		// that no client knew, so the overview showed the disk twice and never the result.
		let (core, library) = start(&data).await;
		let mut events = core.events.subscribe();
		let payload = json!({ "fingerprint": volume["fingerprint"] });
		rpc(&core, &library, method, payload).await?;
		let mut updates = 0;
		while let Ok(event) = events.try_recv() {
			let Event::ResourceChanged { resource, .. } = event else {
				continue;
			};
			if signal(&resource, "Probe").is_some() {
				assert_eq!(resource["id"], volume["id"]);
				assert_eq!(resource["is_tracked"], true);
				updates += 1;
			}
		}
		assert!(updates > 0, "nobody heard of the result");
		let set = set_class(&core, &library, &volume["id"], json!("SSD")).await?;
		assert_eq!(set["volume"]["id"], volume["id"]);
		assert_eq!(set["volume"]["is_tracked"], true);
		core.shutdown().await.unwrap();
		Ok(())
	}
}

#[tokio::test]
async fn peers_read_the_evidence_and_the_choice_but_only_the_owner_sets_it() -> Result<()> {
	let harness = TwoDeviceHarnessBuilder::new("volume_class")
		.await?
		.build()
		.await?;
	let files = tempfile::tempdir()?;
	std::fs::write(files.path().join("a.txt"), "a")?;
	harness
		.add_and_index_location_alice(files.path().to_str().unwrap(), "archive")
		.await?;
	harness.wait_for_sync(Duration::from_secs(30)).await?;

	let (alice, bob) = (&harness.library_alice, &harness.library_bob);
	let device = harness.core_alice.device.device_id()?;
	let owned = volume::Entity::find()
		.filter(volume::Column::DeviceId.eq(device))
		.one(alice.db().conn())
		.await?
		.context("no volume")?;
	let evidence = r#"{"confidence":"Low","signals":[{"type":"UsbBridge"}]}"#;
	let mut stored: volume::ActiveModel = owned.clone().into();
	stored.class_evidence = sea_orm::Set(Some(evidence.into()));
	let stored = sea_orm::ActiveModelTrait::update(stored, alice.db().conn()).await?;
	alice.sync_model(&stored, ChangeType::Update).await?;

	let on_bob = async || -> Result<volume::Model> {
		volume::Entity::find()
			.filter(volume::Column::Uuid.eq(owned.uuid))
			.one(bob.db().conn())
			.await?
			.context("the volume did not sync")
	};
	let id = json!(owned.uuid);
	for (class, stored) in [(json!("HDD"), Some("HDD")), (Value::Null, None)] {
		set_class(&harness.core_alice, alice, &id, class).await?;
		tokio::time::timeout(LIMIT, async {
			while on_bob().await?.user_class.as_deref() != stored {
				tokio::time::sleep(Duration::from_millis(50)).await;
			}
			anyhow::Ok(())
		})
		.await??;
	}
	assert!(on_bob().await?.class_evidence.is_some());

	let error = set_class(&harness.core_bob, bob, &id, json!("SSD"))
		.await
		.unwrap_err();
	assert!(error.to_string().contains("another device"), "{error}");
	assert_eq!(on_bob().await?.user_class, None);

	// A device on an older version sends neither column, and one on a newer version can send a
	// signal that this one does not know.
	let mut payload = on_bob().await?.to_sync_json()?;
	payload["class_evidence"] = json!(r#"{"confidence":"High","signals":[{"type":"New"}]}"#);
	payload.as_object_mut().unwrap().remove("user_class");
	volume::Model::apply_state_change(payload, bob.db().conn()).await?;
	let applied = on_bob().await?.to_tracked_volume().to_offline_volume();
	assert_eq!(applied.class_evidence, Default::default());
	assert_eq!(applied.user_class, None);
	Ok(())
}
