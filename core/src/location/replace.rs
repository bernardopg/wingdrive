//! # A disk that was replaced on purpose
//!
//! A person copies `/home` to a larger disk and mounts that one at the same place. WingDrive sees
//! another disk there and keeps the locations closed, because an index that follows a mount point
//! by itself ends up on the wrong files, see [`presence`](crate::ops::indexing::presence). Only the
//! person knows that the new disk holds the same ones. [`find`] names the two disks, [`compare`]
//! says which indexed files the new one has, and [`accept`] gives it the locations.
//!
//! Every entry stays, with its UUID, tags and collections. The scan that follows removes what the
//! new disk does not have, by the rules for any missing file. It reads every folder: a copy keeps
//! the dates of the folders, so the quick check for missed changes would skip one with gaps.

use std::{
	collections::{HashMap, HashSet},
	path::{Path, PathBuf},
	time::{Duration, Instant},
};

use anyhow::{ensure, Context, Result};
use sea_orm::{
	ColumnTrait, ConnectionTrait, DbBackend, EntityTrait, FromQueryResult, QueryFilter, Statement,
};
use serde::{Deserialize, Serialize};
use specta::Type;
use uuid::Uuid;

use super::nesting::{self, Roots};
use crate::{
	infra::{
		db::{
			begin_write,
			entities::{location, volume},
		},
		sync::ChangeType,
	},
	library::Library,
	ops::indexing::presence::{is_away, Presence, Unavailable},
	service::stale,
	timestamp::Timestamp,
	volume::{types::Volume, VolumeFingerprint},
};

/// How many entries one call of [`compare`] looks at, and for how long. A hard disk answers about
/// a hundred questions a second when nothing is in memory yet.
const PAGE: usize = 4096;
const PAGE_TIME: Duration = Duration::from_secs(2);

/// A disk with another one in its place.
pub struct Replacement {
	/// Where the new disk is mounted.
	pub mount_point: PathBuf,
	/// Volume that the locations belong to. It is still mounted when a folder of it got a disk of
	/// its own, as when `/home` moves out of the system disk.
	pub old: Option<volume::Model>,
	pub new: Volume,
	/// The locations of the old volume whose folder is on the new disk now, outer ones first.
	pub locations: Vec<(location::Model, PathBuf)>,
}

/// The disk that took the place of the one under a location, or `None` when nothing did.
pub async fn find(library: &Library, id: Uuid) -> Result<Option<Replacement>> {
	let asked = stale::local(library, id).await?;
	let Some((_, mount_point)) = another_disk(library, &asked).await? else {
		return Ok(None);
	};
	let db = library.db().conn();
	let volumes = &library.core_context().volume_manager;
	volumes.refresh_volumes().await?;
	let new = volumes
		.volume_at(&mount_point)
		.await
		.with_context(|| unknown_disk(&mount_point))?;

	let of_volume = match asked.volume_id {
		Some(volume) => location::Column::VolumeId.eq(volume),
		None => location::Column::VolumeId.is_null(),
	};
	let beside = location::Entity::find()
		.filter(location::Column::DeviceId.eq(asked.device_id))
		.filter(of_volume)
		.all(db)
		.await?;
	let mut locations = Vec::new();
	for row in beside {
		// One that cannot be asked now does not hide the others.
		if let Ok(Some((root, point))) = another_disk(library, &row).await {
			if point == mount_point {
				locations.push((row, root));
			}
		}
	}
	locations.sort_by_key(|(_, root)| root.components().count());
	let old = match asked.volume_id {
		Some(id) => volume::Entity::find_by_id(id).one(db).await?,
		None => None,
	};
	Ok(Some(Replacement {
		mount_point,
		old,
		new,
		locations,
	}))
}

/// The folder of a location, and where another disk than its own is mounted.
async fn another_disk(
	library: &Library,
	location: &location::Model,
) -> Result<Option<(PathBuf, PathBuf)>> {
	let root = stale::root(library, location).await?;
	match Presence::check(library, location.uuid, &root).await {
		Ok(_) => Ok(None),
		Err(error) => match error.downcast::<Unavailable>() {
			Ok(missing) => Ok(missing.another_at.map(|point| (root, point))),
			Err(error) => Err(error),
		},
	}
}

fn unknown_disk(mount_point: &Path) -> String {
	format!(
		"WingDrive does not know the disk at {} yet. Try again in a moment",
		mount_point.display()
	)
}

/// How many entries the locations have, to show how far a comparison is.
pub async fn count_entries(
	library: &Library,
	locations: &[(location::Model, PathBuf)],
) -> Result<i64> {
	let roots: Vec<_> = locations
		.iter()
		.filter_map(|(row, _)| row.entry_id)
		.collect();
	let row = library
		.db()
		.conn()
		.query_one_raw(Statement::from_sql_and_values(
			DbBackend::Sqlite,
			"SELECT COUNT(DISTINCT descendant_id) FROM entry_closure
			 WHERE ancestor_id IN (SELECT value FROM json_each(?))",
			[serde_json::to_string(&roots)?.into()],
		))
		.await?
		.context("No count")?;
	Ok(row.try_get_by_index(0)?)
}

/// The locations a person confirmed, with the disk under them, if it is still the one that was
/// shown. Nothing else may be changed in the name of that person.
///
/// Detection can be behind by a swap. With `looks_again` it runs after the mount under each location
/// was read. If [`Presence::recheck`] finds the same mount later, detection saw that one.
async fn confirmed(
	library: &Library,
	ids: &[Uuid],
	disk: &VolumeFingerprint,
	looks_again: bool,
) -> Result<(Volume, Vec<(location::Model, PathBuf, Presence)>)> {
	let mut locations = Vec::new();
	let mut mount_point = None;
	let mut known = HashSet::new();
	for id in ids.iter().filter(|id| known.insert(**id)) {
		let row = stale::local(library, *id).await?;
		let (root, point) = another_disk(library, &row).await?.with_context(|| {
			format!("No other disk took the place of the one under location {id}")
		})?;
		ensure!(
			mount_point.get_or_insert_with(|| point.clone()) == &point,
			"The locations are on two different disks"
		);
		let presence = Presence::of_another_disk(library, row.uuid, &root).await?;
		locations.push((row, root, presence));
	}
	let mount_point = mount_point.context("Name at least one location")?;
	let volumes = &library.core_context().volume_manager;
	if looks_again {
		volumes.refresh_volumes().await?;
	}
	let there = volumes
		.volume_at(&mount_point)
		.await
		.with_context(|| unknown_disk(&mount_point))?;
	ensure!(
		there.fingerprint == *disk,
		"The disk at {} is not the one that was compared. Compare it again",
		mount_point.display()
	);
	Ok((there, locations))
}

/// What the new disk has in place of an indexed file or folder.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum DifferenceKind {
	/// Nothing is there, or something else than a file, folder or link of that name.
	Missing,
	/// A file of another size.
	OtherSize,
	/// The system refused to say.
	Unreadable,
}

/// An indexed file or folder that the new disk does not have in the same form.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct Difference {
	pub path: PathBuf,
	pub kind: DifferenceKind,
	pub is_folder: bool,
}

/// One part of a comparison.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct Comparison {
	/// Entries that this part went through.
	pub entries: u32,
	/// Files and links with the same path and size.
	pub same_files: u32,
	/// Everything else, by name.
	pub differences: Vec<Difference>,
	/// Where the next part starts. `None` when this was the last one.
	pub next: Option<i32>,
}

#[derive(FromQueryResult)]
struct Indexed {
	id: i32,
	name: String,
	extension: Option<String>,
	kind: i32,
	size: i64,
	own_path: Option<String>,
	folder: Option<String>,
}

impl Indexed {
	fn path(&self) -> Option<PathBuf> {
		if let Some(own) = &self.own_path {
			return Some(own.into());
		}
		let name = match self.extension.as_deref() {
			Some(extension) if !extension.is_empty() => format!("{}.{extension}", self.name),
			_ => self.name.clone(),
		};
		Some(Path::new(self.folder.as_ref()?).join(name))
	}
}

/// Compares the index of the locations with the names and sizes on the new disk.
///
/// It opens no file. Each call looks at a part and returns after a few seconds, so whoever asks can
/// show how far it is and stop at any time: nothing runs between two calls.
pub async fn compare(
	library: &Library,
	ids: &[Uuid],
	disk: &VolumeFingerprint,
	after: Option<i32>,
) -> Result<Comparison> {
	let db = library.db().conn();
	let (_, locations) = confirmed(library, ids, disk, after.is_none()).await?;
	let entries: Vec<_> = locations
		.iter()
		.filter_map(|(row, ..)| row.entry_id)
		.collect();
	let rows = Indexed::find_by_statement(Statement::from_sql_and_values(
		DbBackend::Sqlite,
		"SELECT e.id, e.name, e.extension, e.kind, e.size, own.path AS own_path,
		  above.path AS folder
		 FROM entries e
		 LEFT JOIN directory_paths own ON own.entry_id = e.id
		 LEFT JOIN directory_paths above ON above.entry_id = e.parent_id
		 WHERE e.id > ? AND EXISTS (
			SELECT 1 FROM entry_closure c WHERE c.descendant_id = e.id
			AND c.ancestor_id IN (SELECT value FROM json_each(?)))
		 ORDER BY e.id LIMIT ?",
		[
			after.unwrap_or(0).into(),
			serde_json::to_string(&entries)?.into(),
			(PAGE as i64).into(),
		],
	))
	.all(db)
	.await?;

	// A location nested in one of these has its own answer, unless it is confirmed as well.
	let roots = Roots::beside(db, ids[0]).await?;
	let chosen: HashSet<_> = locations.iter().map(|(row, ..)| row.uuid).collect();
	// Entries on a disk inside the location that is away stay in the index.
	let away: Vec<PathBuf> = locations
		.iter()
		.flat_map(|(.., presence)| presence.away().to_vec())
		.collect();
	tokio::task::spawn_blocking(move || {
		let started = Instant::now();
		let mut part = Comparison::default();
		let is_last = rows.len() < PAGE;
		for row in &rows {
			if part.entries > 0 && started.elapsed() > PAGE_TIME {
				part.next = Some(rows[part.entries as usize - 1].id);
				return part;
			}
			part.entries += 1;
			let Some(path) = row.path() else {
				continue;
			};
			let is_theirs = roots
				.owner(&path)
				.is_some_and(|owner| chosen.contains(&owner.uuid));
			if !is_theirs || is_away(&path, &away) {
				continue;
			}
			let is_folder = row.kind == 1;
			match difference(row, &path) {
				Some(kind) => part.differences.push(Difference {
					path,
					kind,
					is_folder,
				}),
				None if is_folder => {}
				None => part.same_files += 1,
			}
		}
		part.next = rows.last().filter(|_| !is_last).map(|row| row.id);
		part
	})
	.await
	.context("The comparison stopped")
}

/// How the disk differs from an entry, without following a link or opening a file.
fn difference(entry: &Indexed, path: &Path) -> Option<DifferenceKind> {
	let there = match std::fs::symlink_metadata(path) {
		Ok(there) => there,
		Err(error) => {
			return Some(match error.kind() {
				std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory => {
					DifferenceKind::Missing
				}
				_ => DifferenceKind::Unreadable,
			})
		}
	};
	let is_same_kind = match entry.kind {
		0 => there.is_file(),
		1 => there.is_dir(),
		_ => there.is_symlink(),
	};
	if !is_same_kind {
		Some(DifferenceKind::Missing)
	} else if entry.kind == 0 && there.len() != entry.size as u64 {
		Some(DifferenceKind::OtherSize)
	} else {
		None
	}
}

/// Gives the locations to the disk that is under them now, and returns them, outer ones first.
///
/// The caller holds the lock of the recovery service until the full scan of each has started. The
/// quick check of that service would trust the dates of the folders.
pub(crate) async fn accept(
	library: &Library,
	ids: &[Uuid],
	disk: &VolumeFingerprint,
) -> Result<Vec<location::Model>> {
	let db = library.db().conn();
	let (volume, mut locations) = confirmed(library, ids, disk, true).await?;
	for (.., presence) in &mut locations {
		presence.recheck().await?;
	}
	for (row, ..) in &locations {
		ensure!(
			!library.jobs().has_active_indexer(row.uuid).await,
			"A scan of {} is still running",
			row.name.as_deref().unwrap_or("the location")
		);
	}
	locations.sort_by_key(|(_, root, _)| root.components().count());
	let volume_id = library
		.core_context()
		.volume_manager
		.ensure_volume_in_db(&volume, library)
		.await?;

	let now = Timestamp::now();
	let change = begin_write(db).await?;
	for (row, _, presence) in &locations {
		let entry_id = row.entry_id.context("The location has no folder")?;
		nesting::give_to_disk(&change, entry_id, volume_id).await?;
		location::Entity::update_many()
			.col_expr(
				location::Column::VolumeId,
				sea_orm::sea_query::Expr::value(volume_id),
			)
			.col_expr(
				location::Column::ErrorMessage,
				sea_orm::sea_query::Expr::value(None::<String>),
			)
			.col_expr(
				location::Column::UpdatedAt,
				sea_orm::sea_query::Expr::value(now),
			)
			.filter(location::Column::Id.eq(row.id))
			.exec(&change)
			.await?;
		presence.remember(&change).await?;
	}
	change.commit().await?;

	let uuids: Vec<Uuid> = locations.iter().map(|(row, ..)| row.uuid).collect();
	let mut saved: HashMap<Uuid, location::Model> = location::Entity::find()
		.filter(location::Column::Uuid.is_in(uuids.clone()))
		.all(db)
		.await?
		.into_iter()
		.map(|row| (row.uuid, row))
		.collect();
	let mut accepted = Vec::with_capacity(uuids.len());
	for uuid in uuids {
		let Some(row) = saved.remove(&uuid) else {
			continue;
		};
		tracing::info!(id = %uuid, volume = %volume.name, "A location moved to the disk that replaced its own");
		// Peers read it on their next catch-up when this fails, and the entries with it.
		if let Err(error) = library
			.sync_model_with_db(&row, ChangeType::Update, db)
			.await
		{
			tracing::warn!(%error, id = %uuid, "Failed to sync the new disk of a location");
		}
		stale::set_available(library, uuid, true).await;
		stale::disk_left(library, uuid).await;
		super::emit_location_changed(library, uuid).await;
		accepted.push(row);
	}
	Ok(accepted)
}
