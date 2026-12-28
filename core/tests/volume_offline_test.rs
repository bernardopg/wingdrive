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
	// Detection does not know the drives inserted below.
	core.services.stop_volume_monitor().await?;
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
	// The core runs a monitor of its own; this test starts another one by hand.
	core.services.stop_volume_monitor().await?;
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

/// The core has to run the monitor: without it a drive that stays mounted keeps the
/// `last_seen_at` of the day it was tracked, and so does the sync watermark of every peer.
#[tokio::test]
async fn a_running_core_renews_the_state_of_a_mounted_volume() -> anyhow::Result<()> {
	use std::time::Duration;
	use wing_core::service::Service;

	let temp_dir = TempDir::new()?;
	let core = Core::new(temp_dir.path().to_path_buf()).await.unwrap();
	let library = core.libraries.list().await[0].clone();
	let monitor = core.services.volume_monitor.clone().expect("a monitor");
	assert!(monitor.is_running());

	let mounted = core
		.volumes
		.get_all_volumes()
		.await
		.into_iter()
		.find(|volume| volume.is_mounted)
		.expect("the system volume");
	let db = library.db().conn();
	let old = wing_core::timestamp::Timestamp::now() - ::time::Duration::days(27);
	if core
		.volumes
		.is_volume_tracked(&library, &mounted.fingerprint)
		.await?
	{
		let row = entities::volume::Entity::find()
			.filter(entities::volume::Column::Fingerprint.eq(mounted.fingerprint.0.clone()))
			.one(db)
			.await?
			.expect("volume row");
		let mut row: entities::volume::ActiveModel = row.into();
		row.last_seen_at = Set(old);
		row.update(db).await?;
	} else {
		insert_volume(db, core.device.device_id()?, &mounted.fingerprint.0).await?;
		entities::volume::Entity::update_many()
			.col_expr(
				entities::volume::Column::LastSeenAt,
				sea_orm::sea_query::Expr::value(old),
			)
			.exec(db)
			.await?;
	}

	// The next start checks every tracked volume at once instead of after 30 seconds.
	monitor.stop().await?;
	monitor.start().await?;
	tokio::time::timeout(Duration::from_secs(20), async {
		loop {
			let row = entities::volume::Entity::find()
				.filter(entities::volume::Column::Fingerprint.eq(mounted.fingerprint.0.clone()))
				.one(db)
				.await?
				.expect("volume row");
			if row.last_seen_at > old + ::time::Duration::days(26) {
				assert!(row.is_online);
				assert!(row.available_capacity.is_some());
				return anyhow::Ok(());
			}
			tokio::time::sleep(Duration::from_millis(50)).await;
		}
	})
	.await??;

	core.shutdown().await.unwrap();
	Ok(())
}

/// Two computers that mount one share at the same path give it the same fingerprint.
#[tokio::test]
async fn a_share_on_two_computers_is_two_volumes_and_gets_no_file() -> anyhow::Result<()> {
	use std::sync::Arc;

	use serde_json::json;
	use wing_core::{
		infra::daemon::rpc::RpcServer,
		volume::{types::VolumeType, MountType, Volume},
	};

	let temp_dir = TempDir::new()?;
	let core = Arc::new(Core::new(temp_dir.path().to_path_buf()).await.unwrap());
	core.services.stop_volume_monitor().await?;
	let library = core.libraries.list().await[0].clone();
	let db = library.db().conn();
	let this_device = core.device.device_id()?;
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

	// A folder that takes files stands for the server. 3.20.0 left its marker there.
	let server = TempDir::new()?;
	let marker = wing_core::branding::volume_id_file(server.path());
	std::fs::write(&marker, "from 3.20.0")?;
	let empty = TempDir::new()?;
	let mount = |root: &TempDir| {
		let place = root.path().to_path_buf();
		let name = VolumeFingerprint::from_network_volume("//nas/share", &place.to_string_lossy());
		let mut share = Volume::new(this_device, name, "nas".into(), place);
		share.volume_type = VolumeType::Network;
		share.mount_type = MountType::Network;
		share
	};
	let share = mount(&server);
	insert_volume(db, peer_device, &share.fingerprint.0).await?;
	entities::volume::Entity::update_many()
		.col_expr(
			entities::volume::Column::IsUserVisible,
			sea_orm::sea_query::Expr::value(true),
		)
		.filter(entities::volume::Column::DeviceId.eq(peer_device))
		.exec(db)
		.await?;
	for root in [&server, &empty] {
		let share = mount(root);
		core.volumes.register_cloud_volume(share.clone()).await;
		core.volumes
			.track_volume(&library, &share.fingerprint, None)
			.await?;
	}
	assert_eq!(std::fs::read_dir(empty.path())?.count(), 0);
	assert_eq!(std::fs::read_to_string(&marker)?, "from 3.20.0");

	let owners = async || -> anyhow::Result<Vec<Uuid>> {
		let list = RpcServer::execute_json_operation(
			"query:volumes.list",
			Some(library.id()),
			json!({ "filter": "TrackedOnly" }),
			&core,
		)
		.await
		.map_err(anyhow::Error::msg)?;
		let mut owners = Vec::new();
		for volume in list["volumes"].as_array().expect("a list") {
			if volume["fingerprint"] == json!(share.fingerprint) {
				owners.push(serde_json::from_value(volume["device_id"].clone())?);
			}
		}
		owners.sort();
		Ok(owners)
	};
	let mut both = vec![this_device, peer_device];
	both.sort();
	assert_eq!(owners().await?, both);

	// Untracking is about the volume of this computer, not about the row that came first.
	core.volumes
		.untrack_volume(&library, &share.fingerprint)
		.await?;
	assert_eq!(owners().await?, [peer_device]);
	core.shutdown().await.unwrap();
	Ok(())
}
