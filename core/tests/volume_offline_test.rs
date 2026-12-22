//! A tracked volume that detection lost is marked offline for this device only.

use sea_orm::{ActiveModelTrait, ColumnTrait, EntityTrait, QueryFilter, Set};
use tempfile::TempDir;
use uuid::Uuid;
use wing_core::{infra::db::entities, volume::VolumeFingerprint, Core};

async fn insert_volume(
	db: &sea_orm::DatabaseConnection,
	device_id: Uuid,
	fingerprint: &str,
) -> anyhow::Result<()> {
	let now = wing_core::timestamp::Timestamp::now();
	entities::volume::ActiveModel {
		uuid: Set(Uuid::new_v4()),
		device_id: Set(device_id),
		fingerprint: Set(fingerprint.into()),
		tracked_at: Set(now),
		last_seen_at: Set(now),
		is_online: Set(true),
		..Default::default()
	}
	.insert(db)
	.await?;
	Ok(())
}

async fn is_online(
	db: &sea_orm::DatabaseConnection,
	device_id: Uuid,
	fingerprint: &str,
) -> anyhow::Result<bool> {
	Ok(entities::volume::Entity::find()
		.filter(entities::volume::Column::DeviceId.eq(device_id))
		.filter(entities::volume::Column::Fingerprint.eq(fingerprint))
		.one(db)
		.await?
		.expect("volume row")
		.is_online)
}

#[tokio::test]
async fn marks_only_this_devices_row_offline() -> anyhow::Result<()> {
	let temp_dir = TempDir::new()?;
	let core = Core::new(temp_dir.path().to_path_buf()).await.unwrap();
	let library = core.libraries.list().await[0].clone();
	let db = library.db().conn();
	let this_device = core.device.device_id()?;
	// A paired device holding a drive with the same fingerprint, synced into this library.
	let peer_device = Uuid::new_v4();
	let mut peer: entities::device::ActiveModel = entities::device::Entity::find()
		.filter(entities::device::Column::Uuid.eq(this_device))
		.one(db)
		.await?
		.expect("this device's row")
		.into();
	peer.id = sea_orm::NotSet;
	peer.uuid = Set(peer_device);
	peer.slug = Set(format!("peer-{peer_device}"));
	peer.insert(db).await?;

	insert_volume(db, this_device, "usb").await?;
	insert_volume(db, this_device, "internal").await?;
	insert_volume(db, peer_device, "usb").await?;

	core.volumes
		.mark_tracked_volume_offline(&library, &VolumeFingerprint("usb".into()))
		.await?;

	assert!(!is_online(db, this_device, "usb").await?);
	assert!(is_online(db, this_device, "internal").await?);
	assert!(
		is_online(db, peer_device, "usb").await?,
		"a peer's row is left alone"
	);

	core.shutdown().await.unwrap();
	Ok(())
}

#[tokio::test]
async fn the_volume_monitor_marks_a_vanished_drive_offline_and_stops() -> anyhow::Result<()> {
	use std::{sync::Arc, time::Duration};
	use wing_core::service::{
		volume_monitor::{VolumeMonitorConfig, VolumeMonitorService},
		Service,
	};

	let defaults = VolumeMonitorConfig::default();
	assert_eq!(defaults.refresh_interval_secs, 30);
	assert!(defaults.update_tracked_volumes);

	let temp_dir = TempDir::new()?;
	let core = Core::new(temp_dir.path().to_path_buf()).await.unwrap();
	let library = core.libraries.list().await[0].clone();
	let db = library.db().conn();
	let this_device = core.device.device_id()?;
	insert_volume(db, this_device, "unplugged-drive").await?;

	let monitor = VolumeMonitorService::new(
		core.volumes.clone(),
		Arc::downgrade(&core.libraries),
		VolumeMonitorConfig {
			refresh_interval_secs: 3600,
			update_tracked_volumes: true,
		},
	);
	assert_eq!(monitor.name(), "volume_monitor");
	// The state is readable from async code.
	assert!(!monitor.is_running());
	monitor.start().await?;
	assert!(monitor.is_running());
	// A second start keeps the loop that is already running.
	monitor.start().await?;

	// The first pass runs at once and finds the drive gone.
	tokio::time::timeout(Duration::from_secs(30), async {
		while is_online(db, this_device, "unplugged-drive").await? {
			tokio::time::sleep(Duration::from_millis(50)).await;
		}
		anyhow::Ok(())
	})
	.await??;

	monitor.stop().await?;
	assert!(!monitor.is_running());

	core.shutdown().await.unwrap();
	Ok(())
}
