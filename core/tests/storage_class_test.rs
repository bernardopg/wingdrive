//! Physical class of volumes and logical class of locations in one library.
//!
//! The volumes are fixtures: two partitions of one SSD, a USB hard disk that is unplugged and a
//! card whose medium nobody reports. The files are real and are compared by manifest.
//!
//! ```bash
//! cargo test -p wing-core --test storage_class_test
//! ```

mod helpers;

use std::{collections::BTreeMap, path::Path, sync::Arc, time::Duration};

use anyhow::Result;
use helpers::TwoDeviceHarnessBuilder;
use sea_orm::{ColumnTrait, DatabaseConnection, EntityTrait, QueryFilter};
use serde_json::{json, Value};
use tempfile::TempDir;
use uuid::Uuid;
use wing_core::{
	domain::{
		addressing::WingPath,
		resource::Identifiable,
		volume::{DiskType, MountType, Volume, VolumeFingerprint, VolumeType},
	},
	infra::{
		daemon::rpc::RpcServer,
		db::entities::{location, volume},
		sync::Syncable,
	},
	library::Library,
	Core,
};

async fn rpc(core: &Arc<Core>, library: &Library, method: &str, payload: Value) -> Result<Value> {
	RpcServer::execute_json_operation(method, Some(library.id()), payload, core)
		.await
		.map_err(anyhow::Error::msg)
}

async fn set_class(core: &Arc<Core>, library: &Library, id: Uuid, class: Value) -> Result<Value> {
	rpc(
		core,
		library,
		"action:locations.set_class.input",
		json!({ "id": id, "logical_class": class }),
	)
	.await
}

/// Location UUID to logical class, as clients read it.
async fn classes(core: &Arc<Core>, library: &Library) -> Result<BTreeMap<String, Value>> {
	let listed = rpc(core, library, "query:locations.list", json!(null)).await?;
	Ok(listed["locations"]
		.as_array()
		.unwrap()
		.iter()
		.map(|row| {
			(
				row["id"].as_str().unwrap().to_string(),
				row["logical_class"].clone(),
			)
		})
		.collect())
}

/// Every volume row without the columns that change on each check of a mounted disk.
async fn volume_identities(db: &DatabaseConnection) -> Result<BTreeMap<Uuid, (String, Uuid)>> {
	Ok(volume::Entity::find()
		.all(db)
		.await?
		.into_iter()
		.map(|row| (row.uuid, (row.fingerprint, row.device_id)))
		.collect())
}

type Manifest = BTreeMap<String, (u64, std::time::SystemTime, Option<blake3::Hash>)>;

/// Path, size, modification time and digest of everything below `root`.
fn manifest(root: &Path) -> Result<Manifest> {
	fn walk(root: &Path, dir: &Path, out: &mut Manifest) -> Result<()> {
		for entry in std::fs::read_dir(dir)? {
			let path = entry?.path();
			let info = std::fs::symlink_metadata(&path)?;
			let digest = match info.is_file() {
				true => Some(blake3::hash(&std::fs::read(&path)?)),
				false => None,
			};
			let name = path.strip_prefix(root)?.to_string_lossy().into_owned();
			out.insert(name, (info.len(), info.modified()?, digest));
			if info.is_dir() {
				walk(root, &path, out)?;
			}
		}
		Ok(())
	}
	let mut out = Manifest::new();
	walk(root, root, &mut out)?;
	Ok(out)
}

#[tokio::test]
async fn a_mixed_library_keeps_media_and_intent_apart_across_a_restart() -> Result<()> {
	let data = TempDir::new()?;
	let disks = TempDir::new()?;
	let core = Arc::new(Core::new(data.path().to_path_buf()).await.unwrap());
	let library = core.libraries.list().await[0].clone();
	let library_id = library.id();
	let device = core.device.device_id()?;

	let mut volumes = BTreeMap::new();
	let mut locations = BTreeMap::new();
	for (name, medium, kind, mount) in [
		(
			"system",
			DiskType::SSD,
			VolumeType::Primary,
			MountType::System,
		),
		(
			"data",
			DiskType::SSD,
			VolumeType::Secondary,
			MountType::System,
		),
		(
			"usb",
			DiskType::HDD,
			VolumeType::External,
			MountType::External,
		),
		(
			"card",
			DiskType::Unknown,
			VolumeType::External,
			MountType::External,
		),
	] {
		let root = disks.path().join(name);
		std::fs::create_dir_all(root.join("nested"))?;
		std::fs::write(root.join("report.txt"), format!("{name} report"))?;
		std::fs::write(root.join("nested/photo.raw"), vec![7_u8; 4096])?;

		let mut disk = Volume::new(
			device,
			VolumeFingerprint::from_primary_volume(&root, device),
			name.to_string(),
			root.clone(),
		);
		disk.disk_type = medium.clone();
		disk.volume_type = kind;
		disk.mount_type = mount;
		core.volumes.ensure_volume_in_db(&disk, &library).await?;
		volumes.insert(disk.id, medium);

		let added = rpc(
			&core,
			&library,
			"action:locations.add.input",
			json!({ "path": WingPath::local(&root), "name": name, "mode": "None", "job_policies": null }),
		)
		.await?;
		let id: Uuid = serde_json::from_value(added["location_id"].clone())?;
		locations.insert(name, id);
	}
	// The USB disk is unplugged: its files are out of reach of the library.
	std::fs::rename(disks.path().join("usb"), disks.path().join("unplugged"))?;
	core.volumes
		.mark_tracked_volume_offline(
			&library,
			&VolumeFingerprint::from_primary_volume(&disks.path().join("usb"), device),
		)
		.await?;

	let db = library.db().conn();
	let files = manifest(disks.path())?;
	assert_eq!(files.len(), 4 * 4);
	let identities = volume_identities(db).await?;
	let fresh = classes(&core, &library).await?;
	assert_eq!(fresh.len(), 4);
	assert!(fresh.values().all(Value::is_null), "{fresh:?}");

	// The intent contradicts the medium on purpose: neither one decides the other.
	let wanted = BTreeMap::from([
		("system", json!("Cold")),
		("data", json!("Warm")),
		("usb", json!("Hot")),
		("card", Value::Null),
	]);
	for (name, class) in &wanted {
		let set = set_class(&core, &library, locations[name], class.clone()).await?;
		assert_eq!(
			set,
			json!({ "id": locations[name], "logical_class": class })
		);
	}
	let expected: BTreeMap<_, _> = wanted
		.iter()
		.map(|(name, class)| (locations[name].to_string(), class.clone()))
		.collect();
	assert_eq!(classes(&core, &library).await?, expected);
	assert_eq!(
		manifest(disks.path())?,
		files,
		"setting a class moved a file"
	);
	assert_eq!(volume_identities(db).await?, identities);

	core.shutdown().await.unwrap();
	drop((library, core));

	let core = Arc::new(Core::new(data.path().to_path_buf()).await.unwrap());
	let library = core
		.libraries
		.list()
		.await
		.into_iter()
		.find(|library| library.id() == library_id)
		.expect("the library reopens");
	let db = library.db().conn();
	assert_eq!(classes(&core, &library).await?, expected);
	let ids: Vec<Uuid> = volumes.keys().copied().collect();
	let loaded = Volume::from_ids(db, &ids).await?;
	assert_eq!(loaded.len(), 4);
	for disk in loaded {
		assert!(!disk.is_mounted);
		assert_eq!(disk.disk_type, volumes[&disk.id], "{}", disk.name);
	}
	let after = volume_identities(db).await?;
	for (id, identity) in &identities {
		assert_eq!(after.get(id), Some(identity));
	}

	let cleared = set_class(&core, &library, locations["usb"], Value::Null).await?;
	assert_eq!(cleared["logical_class"], Value::Null);
	assert_eq!(
		classes(&core, &library).await?[&locations["usb"].to_string()],
		Value::Null
	);
	assert_eq!(manifest(disks.path())?, files);

	let error = set_class(&core, &library, Uuid::new_v4(), json!("Hot"))
		.await
		.unwrap_err();
	assert!(error.to_string().contains("not found"), "{error}");
	assert!(
		set_class(&core, &library, locations["data"], json!("Frozen"))
			.await
			.is_err(),
		"a class outside the enum is refused"
	);

	core.shutdown().await.unwrap();
	Ok(())
}

#[tokio::test]
async fn a_reconnected_disk_updates_the_stored_medium() -> Result<()> {
	let data = TempDir::new()?;
	let core = Core::new(data.path().to_path_buf()).await.unwrap();
	core.services.stop_volume_monitor().await?;
	let library = core.libraries.list().await[0].clone();
	let db = library.db().conn();
	let fingerprint = VolumeFingerprint("legacy-disk".into());
	let disk = Volume::new(
		core.device.device_id()?,
		fingerprint.clone(),
		"Disk".into(),
		data.path().join("disk"),
	);
	core.volumes.ensure_volume_in_db(&disk, &library).await?;
	let stored = async || -> Result<Option<String>> {
		Ok(volume::Entity::find()
			.filter(volume::Column::Uuid.eq(disk.id))
			.one(db)
			.await?
			.unwrap()
			.disk_type)
	};
	// Libraries from before the column start here too.
	assert_eq!(stored().await?, None);
	for (medium, expected) in [
		(DiskType::HDD, Some("HDD".to_string())),
		(DiskType::Unknown, None),
	] {
		let mut seen = disk.clone();
		seen.disk_type = medium;
		core.volumes
			.update_tracked_volume_state(&library, &fingerprint, &seen)
			.await?;
		assert_eq!(stored().await?, expected);
	}
	core.shutdown().await.unwrap();
	Ok(())
}

#[tokio::test]
async fn the_owner_publishes_the_class_and_peers_only_read_it() -> Result<()> {
	let harness = TwoDeviceHarnessBuilder::new("storage_class")
		.await?
		.build()
		.await?;
	let files = TempDir::new()?;
	std::fs::write(files.path().join("a.txt"), "a")?;
	let id = harness
		.add_and_index_location_alice(files.path().to_str().unwrap(), "archive")
		.await?;
	harness.wait_for_sync(Duration::from_secs(30)).await?;
	let bob = harness.library_bob.db().conn();
	let on_bob = async || -> Result<Option<String>> {
		Ok(location::Entity::find()
			.filter(location::Column::Uuid.eq(id))
			.one(bob)
			.await?
			.expect("the synced location")
			.logical_class)
	};
	assert_eq!(on_bob().await?, None);

	for (class, stored) in [(json!("Cold"), Some("cold")), (Value::Null, None)] {
		set_class(&harness.core_alice, &harness.library_alice, id, class).await?;
		tokio::time::timeout(Duration::from_secs(30), async {
			while on_bob().await?.as_deref() != stored {
				tokio::time::sleep(Duration::from_millis(50)).await;
			}
			anyhow::Ok(())
		})
		.await??;
	}

	let error = set_class(&harness.core_bob, &harness.library_bob, id, json!("Hot"))
		.await
		.unwrap_err();
	assert!(error.to_string().contains("not on this device"), "{error}");
	assert_eq!(on_bob().await?, None);

	// The medium travels with the volume row. A peer on an older version does not send it.
	let row = volume::Entity::find().one(bob).await?.expect("a volume");
	let mut payload = row.to_sync_json()?;
	payload["disk_type"] = json!("HDD");
	volume::Model::apply_state_change(payload.clone(), bob).await?;
	let applied = Volume::from_ids(bob, &[row.uuid]).await?;
	assert_eq!(applied[0].disk_type, DiskType::HDD);
	assert_eq!(applied[0].fingerprint.0, row.fingerprint);
	payload.as_object_mut().unwrap().remove("disk_type");
	volume::Model::apply_state_change(payload, bob).await?;
	assert_eq!(
		Volume::from_ids(bob, &[row.uuid]).await?[0].disk_type,
		DiskType::Unknown
	);
	Ok(())
}
