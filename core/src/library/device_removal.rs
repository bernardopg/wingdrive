//! Removing a device and everything it owns from a library database.
//!
//! `locations.device_id` is `ON DELETE RESTRICT`, so deleting the `devices` row of a device that
//! owns a location fails. [`remove_device_records`] first deletes the entry tree of each location
//! the device owns and the locations themselves, then the device row; its volumes, sync
//! checkpoints, tombstones and sidecar availability follow through `ON DELETE CASCADE`.
//!
//! The deletion is local. `network.device.revoke` with `remove_from_library` runs it and then
//! syncs the deletion of the `device` row, a shared model, so every other device of the library
//! runs it too when it applies that change (`device::Model::apply_shared_change`).

use sea_orm::{ColumnTrait, ConnectionTrait, DbErr, EntityTrait, QueryFilter};
use uuid::Uuid;

use crate::infra::db::entities;

/// What a removal deleted.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct RemovedDevice {
	/// The device row existed and is gone.
	pub device: bool,
	pub locations: usize,
	pub volumes: usize,
}

/// Deletes `device_uuid`, its locations with their entry trees, and (by cascade) its volumes.
/// Run it inside a write transaction. A device that is not in the database removes nothing.
pub async fn remove_device_records<C>(db: &C, device_uuid: Uuid) -> Result<RemovedDevice, DbErr>
where
	C: ConnectionTrait,
{
	let Some(device) = entities::device::Entity::find()
		.filter(entities::device::Column::Uuid.eq(device_uuid))
		.one(db)
		.await?
	else {
		return Ok(RemovedDevice::default());
	};

	let locations = entities::location::Entity::find()
		.filter(entities::location::Column::DeviceId.eq(device.id))
		.all(db)
		.await?;
	// Every row goes before the entries: a nested location that is still there
	// would keep its part of the tree.
	entities::location::Entity::delete_many()
		.filter(entities::location::Column::DeviceId.eq(device.id))
		.exec(db)
		.await?;
	for location in &locations {
		if let Some(entry_id) = location.entry_id {
			crate::location::nesting::remove_tree(db, entry_id).await?;
		}
	}

	let volumes = entities::volume::Entity::delete_many()
		.filter(entities::volume::Column::DeviceId.eq(device_uuid))
		.exec(db)
		.await?
		.rows_affected as usize;

	entities::device::Entity::delete_by_id(device.id)
		.exec(db)
		.await?;

	Ok(RemovedDevice {
		device: true,
		locations: locations.len(),
		volumes,
	})
}

impl crate::library::Library {
	/// Removes `device_id` with its locations, entries and volumes from this library, then syncs
	/// the deletion of the device so the other devices of the library remove it too. Returns
	/// whether the library had the device.
	pub async fn remove_device(&self, device_id: Uuid) -> anyhow::Result<bool> {
		let db = self.db().conn();
		let Some(model) = entities::device::Entity::find()
			.filter(entities::device::Column::Uuid.eq(device_id))
			.one(db)
			.await?
		else {
			return Ok(false);
		};
		let txn = crate::infra::db::begin_write(db).await?;
		let removed = remove_device_records(&txn, device_id).await?;
		txn.commit().await?;
		tracing::info!(
			device = %device_id,
			library = %self.id(),
			locations = removed.locations,
			volumes = removed.volumes,
			"Removed a device and what it owns from the library"
		);
		if let Err(error) = self
			.sync_model(&model, crate::infra::sync::ChangeType::Delete)
			.await
		{
			tracing::warn!(%error, device = %device_id, "The removal did not reach the sync log; other devices keep the device");
		}
		Ok(true)
	}
}
