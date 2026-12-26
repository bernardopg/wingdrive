//! The two folders of a conduit, and whether the index can be trusted for them.
//!
//! A sync plans from the index, so it refuses to start while the index of
//! either folder may be behind the disk:
//!
//! - the location holding the folder belongs to another device (its entries
//!   arrive through library sync, and file jobs here cannot reach its disk);
//! - the location, or one nested in the folder, is still being scanned, or its last
//!   scan failed. Files of a nested location that are missing from the index would
//!   look deleted.
//!
//! A folder outside every location (an entry created by hand, as some tests do)
//! has nothing to check and is accepted.

use std::path::PathBuf;

use anyhow::Result;
use sea_orm::{prelude::*, DatabaseConnection, QueryOrder};

use crate::{
	infra::db::entities::{device, entry_closure, location},
	location::nesting::Roots,
	ops::indexing::path_resolver::PathResolver,
};

/// One side of a conduit.
#[derive(Debug, Clone)]
pub struct Endpoint {
	pub entry_id: i32,
	pub path: PathBuf,
	/// The nearest location that indexes this folder, or that holds it, if any.
	pub location: Option<location::Model>,
}

impl Endpoint {
	pub async fn resolve(db: &DatabaseConnection, entry_id: i32) -> Result<Self> {
		let path = PathResolver::get_full_path(db, entry_id).await?;
		let location = nearest_location(db, entry_id).await?;
		Ok(Self {
			entry_id,
			path,
			location,
		})
	}

	/// Fails with a reason a person can act on when the index of this folder
	/// cannot be trusted for planning.
	pub async fn ensure_ready(&self, db: &DatabaseConnection) -> Result<()> {
		let Some(location) = &self.location else {
			return Ok(());
		};
		let current = current_device_db_id(db).await?;
		anyhow::ensure!(
			Some(location.device_id) == current,
			"{} is on another device; folder sync between devices is not supported yet",
			self.name_of(location)
		);
		self.ensure_scanned(location)?;
		let roots = Roots::load(db, location.device_id).await?;
		let nested: Vec<i32> = roots.below(&self.path).map(|root| root.id).collect();
		for location in location::Entity::find()
			.filter(location::Column::Id.is_in(nested))
			.all(db)
			.await?
		{
			self.ensure_scanned(&location)?;
		}
		Ok(())
	}

	fn name_of(&self, location: &location::Model) -> String {
		location
			.name
			.clone()
			.unwrap_or_else(|| self.path.display().to_string())
	}

	fn ensure_scanned(&self, location: &location::Model) -> Result<()> {
		let name = self.name_of(location);
		match location.scan_state.as_str() {
			"completed" => Ok(()),
			"error" => anyhow::bail!(
				"The last scan of {name} failed{}; rescan it before syncing",
				location
					.error_message
					.as_deref()
					.map(|message| format!(" ({message})"))
					.unwrap_or_default()
			),
			state => anyhow::bail!(
				"The index of {name} is not up to date (scan state: {state}); sync once the scan finishes"
			),
		}
	}
}

/// The location whose root is the closest ancestor of `entry_id` (or the
/// entry itself). One that indexes the folder goes before a closer shortcut.
async fn nearest_location(
	db: &DatabaseConnection,
	entry_id: i32,
) -> Result<Option<location::Model>> {
	let ancestors: Vec<i32> = entry_closure::Entity::find()
		.filter(entry_closure::Column::DescendantId.eq(entry_id))
		.order_by_asc(entry_closure::Column::Depth)
		.all(db)
		.await?
		.into_iter()
		.map(|row| row.ancestor_id)
		.collect();
	let mut candidates: Vec<i32> = vec![entry_id];
	candidates.extend(ancestors.into_iter().filter(|id| *id != entry_id));

	let locations = location::Entity::find()
		.filter(location::Column::EntryId.is_in(candidates.clone()))
		.all(db)
		.await?;
	let nearest = |indexes: bool| {
		candidates.iter().find_map(|id| {
			locations.iter().find(|location| {
				location.entry_id == Some(*id) && (!indexes || location.index_mode != "none")
			})
		})
	};
	Ok(nearest(true).or_else(|| nearest(false)).cloned())
}

async fn current_device_db_id(db: &DatabaseConnection) -> Result<Option<i32>> {
	Ok(device::Entity::find()
		.filter(device::Column::Uuid.eq(crate::device::get_current_device_id()))
		.one(db)
		.await?
		.map(|device| device.id))
}
