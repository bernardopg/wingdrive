//! CORE-028: the data of a device that is not online, and removing a device from a library.
//!
//! The library holds a third device, Ghost, that is never online (in the field: a second app on
//! the same phone, or a device that left for good). Alice has Ghost's location, volume and entries;
//! Bob never met Ghost.
//!
//! 1. Bob catches up with Alice and gets Ghost's location and entries through her, although each
//!    device used to ask a peer only for the records that peer owns.
//! 2. Alice removes Ghost from the library. The removal deletes its location, entries and volume
//!    first (the device row alone fails on `locations.device_id`), and reaches Bob, who drops
//!    Ghost and everything it owned.
//!
//! ```bash
//! cargo test -p wing-core --test sync_absent_device_test -- --test-threads=1
//! ```

mod helpers;

use std::time::Duration;

use anyhow::{anyhow, Result};
use helpers::{register_device, TwoDeviceHarnessBuilder};
use sea_orm::{
	ColumnTrait, ConnectionTrait, DatabaseConnection, EntityTrait, PaginatorTrait, QueryFilter,
	Statement,
};
use uuid::Uuid;
use wing_core::infra::db::entities;

async fn device_row(
	db: &DatabaseConnection,
	uuid: Uuid,
) -> Result<Option<entities::device::Model>> {
	Ok(entities::device::Entity::find()
		.filter(entities::device::Column::Uuid.eq(uuid))
		.one(db)
		.await?)
}

/// Locations, volumes and entries a device owns in `db`.
async fn owned_by(db: &DatabaseConnection, device: Uuid) -> Result<(u64, u64, u64)> {
	let Some(row) = device_row(db, device).await? else {
		return Ok((0, 0, 0));
	};
	let locations = entities::location::Entity::find()
		.filter(entities::location::Column::DeviceId.eq(row.id))
		.count(db)
		.await?;
	let volumes = entities::volume::Entity::find()
		.filter(entities::volume::Column::DeviceId.eq(device))
		.all(db)
		.await?;
	let volume_ids: Vec<i32> = volumes.iter().map(|v| v.id).collect();
	let entries = entities::entry::Entity::find()
		.filter(entities::entry::Column::VolumeId.is_in(volume_ids))
		.count(db)
		.await?;
	Ok((locations, volumes.len() as u64, entries))
}

async fn eventually<F, Fut>(what: &str, mut check: F) -> Result<()>
where
	F: FnMut() -> Fut,
	Fut: std::future::Future<Output = Result<bool>>,
{
	let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
	while !check().await? {
		if tokio::time::Instant::now() > deadline {
			return Err(anyhow!("{what} did not happen within 60s"));
		}
		tokio::time::sleep(Duration::from_millis(250)).await;
	}
	Ok(())
}

#[tokio::test]
async fn an_offline_device_reaches_a_new_peer_through_another_and_can_be_removed() -> Result<()> {
	let harness = TwoDeviceHarnessBuilder::new("absent_device_relay")
		.await?
		.build()
		.await?;
	let alice = harness.library_alice.db().conn();
	let bob = harness.library_bob.db().conn();

	// Alice indexes a folder, then hands the location, its volume and so its entries to Ghost,
	// as if Ghost had indexed them and synced them to her before going away.
	// Outside the data directories, which the indexer refuses.
	let files = tempfile::tempdir()?;
	let folder = files.path().join("ghost-files");
	for dir in ["docs", "photos"] {
		std::fs::create_dir_all(folder.join(dir))?;
		for n in 0..5 {
			std::fs::write(
				folder.join(dir).join(format!("{n}.txt")),
				format!("{dir} {n}"),
			)?;
		}
	}
	let location = harness
		.add_and_index_location_alice(folder.to_str().unwrap(), "Ghost files")
		.await?;
	let ghost = Uuid::new_v4();
	register_device(&harness.library_alice, ghost, "Ghost").await?;
	let ghost_row = device_row(alice, ghost)
		.await?
		.ok_or_else(|| anyhow!("Ghost was not registered"))?;
	let location_row = entities::location::Entity::find()
		.filter(entities::location::Column::Uuid.eq(location))
		.one(alice)
		.await?
		.ok_or_else(|| anyhow!("Alice has no location"))?;
	let root = entities::entry::Entity::find_by_id(location_row.entry_id.unwrap())
		.one(alice)
		.await?
		.ok_or_else(|| anyhow!("location without a root entry"))?;
	let volume_id = root
		.volume_id
		.ok_or_else(|| anyhow!("root entry without a volume"))?;
	alice
		.execute_raw(Statement::from_sql_and_values(
			alice.get_database_backend(),
			"UPDATE locations SET device_id = ? WHERE id = ?",
			[ghost_row.id.into(), location_row.id.into()],
		))
		.await?;
	alice
		.execute_raw(Statement::from_sql_and_values(
			alice.get_database_backend(),
			"UPDATE volumes SET device_id = ? WHERE id = ?",
			[ghost.into(), volume_id.into()],
		))
		.await?;
	let (locations, volumes, entries) = owned_by(alice, ghost).await?;
	assert_eq!((locations, volumes), (1, 1));
	assert!(entries >= 13, "Alice holds Ghost's entries: {entries}");
	assert_eq!(
		owned_by(bob, ghost).await?,
		(0, 0, 0),
		"Bob never met Ghost"
	);

	// 1. Bob catches up with Alice. Ghost is not connected, so Alice relays its records.
	harness
		.library_bob
		.sync_service()
		.unwrap()
		.backfill_manager()
		.reconcile_with_peer(harness.device_alice_id)
		.await?;
	eventually("Ghost's records reaching Bob", || async {
		Ok(owned_by(bob, ghost).await? == (locations, volumes, entries))
	})
	.await?;
	let relayed = entities::location::Entity::find()
		.filter(entities::location::Column::Uuid.eq(location))
		.one(bob)
		.await?
		.ok_or_else(|| anyhow!("Bob did not get Ghost's location"))?;
	assert_eq!(
		relayed.device_id,
		device_row(bob, ghost).await?.unwrap().id,
		"the relayed location still belongs to Ghost"
	);

	// A second catch-up relays nothing new and changes nothing.
	harness
		.library_bob
		.sync_service()
		.unwrap()
		.backfill_manager()
		.reconcile_with_peer(harness.device_alice_id)
		.await?;
	assert_eq!(owned_by(bob, ghost).await?, (locations, volumes, entries));

	let bob_volumes: Vec<i32> = entities::volume::Entity::find()
		.filter(entities::volume::Column::DeviceId.eq(ghost))
		.all(bob)
		.await?
		.iter()
		.map(|v| v.id)
		.collect();

	// 2. Alice removes Ghost: locations, entries and volume go first, then the device.
	assert!(harness.library_alice.remove_device(ghost).await?);
	assert!(device_row(alice, ghost).await?.is_none());
	assert_eq!(owned_by(alice, ghost).await?, (0, 0, 0));
	assert!(
		!harness.library_alice.remove_device(ghost).await?,
		"removing an absent device is a no-op"
	);

	// The removal reaches Bob.
	eventually("Ghost's removal reaching Bob", || async {
		Ok(device_row(bob, ghost).await?.is_none())
	})
	.await?;
	assert!(entities::location::Entity::find()
		.filter(entities::location::Column::Uuid.eq(location))
		.one(bob)
		.await?
		.is_none());
	let leftover_entries = entities::entry::Entity::find()
		.filter(entities::entry::Column::VolumeId.is_in(bob_volumes))
		.count(bob)
		.await?;
	assert_eq!(leftover_entries, 0, "Ghost's entries left Bob too");
	assert!(entities::volume::Entity::find()
		.filter(entities::volume::Column::DeviceId.eq(ghost))
		.one(bob)
		.await?
		.is_none());
	// Alice and Bob are still in the library.
	assert!(device_row(bob, harness.device_alice_id).await?.is_some());
	assert!(device_row(alice, harness.device_bob_id).await?.is_some());
	Ok(())
}
