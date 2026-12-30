//! # Nested locations
//!
//! `core::location::nesting` holds the one rule for locations that contain each
//! other: a folder of a device has a single entry, and a location only points at
//! one. The entries belong to the tree, not to the location that scanned them
//! first, so adding the outer or the inner folder in any order ends in the same
//! rows with the same UUIDs.
//!
//! A location root is either attached (its entry hangs under the folder above
//! it, because an outer location indexes that folder) or detached (`parent_id`
//! is NULL). [`attach`] joins a detached root to the outer tree and [`detach`]
//! undoes it. [`remove_tree`] is the only way to delete a tree that may hold the
//! root of another location: it detaches that root first. Deleting the entry
//! instead would delete the location too, through `ON DELETE CASCADE`.
//!
//! The innermost location that indexes a path decides how it is scanned. A
//! location in mode `none` is a shortcut to a folder and decides nothing, so the
//! default locations of a new library do not hide their folders from an outer
//! location.

use std::{
	collections::HashSet,
	path::{Path, PathBuf},
};

use sea_orm::{
	ColumnTrait, ConnectionTrait, DbBackend, DbErr, EntityTrait, FromQueryResult, QueryFilter,
	Statement, Value,
};
use uuid::Uuid;

use crate::{
	infra::{
		db::entities::{entry, location},
		sync::ChangeType,
	},
	library::Library,
	ops::indexing::{DatabaseStorage, IndexMode, RuleToggles},
	timestamp::Timestamp,
};

fn sql(query: &str, args: impl IntoIterator<Item = Value>) -> Statement {
	Statement::from_sql_and_values(DbBackend::Sqlite, query, args)
}

/// The folder a location points at, with the settings that apply inside it.
#[derive(Debug, Clone, PartialEq, FromQueryResult)]
pub struct Root {
	pub id: i32,
	pub uuid: Uuid,
	pub entry_id: i32,
	pub path: String,
	pub index_mode: String,
	pub job_policies: Option<String>,
	pub watcher_enabled: bool,
}

impl Root {
	pub fn path(&self) -> &Path {
		Path::new(&self.path)
	}

	/// Whether the location scans its folder. Mode `none` leaves it to the
	/// location around it, if there is one.
	pub fn indexes(&self) -> bool {
		self.index_mode != "none"
	}

	pub fn mode(&self) -> IndexMode {
		match self.index_mode.as_str() {
			"none" => IndexMode::None,
			"shallow" => IndexMode::Shallow,
			"deep" | "full" => IndexMode::Deep,
			_ => IndexMode::Content,
		}
	}

	/// The indexing rules of this location, or the library's when it has none.
	pub async fn rules(&self, library: &Library) -> RuleToggles {
		match crate::domain::location::JobPolicies::indexing_rules(self.job_policies.as_deref()) {
			Some(rules) => rules,
			None => library.config().await.settings.indexer.into(),
		}
	}
}

/// The locations of one device.
#[derive(Debug, Clone, Default)]
pub struct Roots(Vec<Root>);

impl Roots {
	/// Loads the locations of `device_id`. Paths of other devices never take part:
	/// the same path on two computers is two folders.
	pub async fn load<C: ConnectionTrait>(db: &C, device_id: i32) -> Result<Self, DbErr> {
		Root::find_by_statement(sql(
			"SELECT l.id, l.uuid, l.entry_id, dp.path, l.index_mode, l.job_policies,
			        COALESCE(s.watcher_enabled, 1) AS watcher_enabled
			 FROM locations l
			 JOIN directory_paths dp ON dp.entry_id = l.entry_id
			 LEFT JOIN location_watcher_state s ON s.location_id = l.id
			 WHERE l.device_id = ? ORDER BY l.id",
			[device_id.into()],
		))
		.all(db)
		.await
		.map(Self)
	}

	/// Loads the locations of the device that owns `location`.
	pub async fn beside<C: ConnectionTrait>(db: &C, location: Uuid) -> Result<Self, DbErr> {
		match location::Entity::find()
			.filter(location::Column::Uuid.eq(location))
			.one(db)
			.await?
		{
			Some(location) => Self::load(db, location.device_id).await,
			None => Ok(Self::default()),
		}
	}

	pub fn iter(&self) -> impl Iterator<Item = &Root> {
		self.0.iter()
	}

	pub fn get(&self, location: Uuid) -> Option<&Root> {
		self.0.iter().find(|root| root.uuid == location)
	}

	fn innermost(&self, accept: impl Fn(&Root) -> bool) -> Option<&Root> {
		// Two locations can only index the same folder in a library from before
		// nesting was supported; the first one keeps deciding there.
		self.0
			.iter()
			.filter(|root| root.indexes() && accept(root))
			.fold(None, |best: Option<&Root>, root| match best {
				Some(best)
					if best.path().components().count() >= root.path().components().count() =>
				{
					Some(best)
				}
				_ => Some(root),
			})
	}

	/// The location that decides the mode, rules and policies of `path`.
	pub fn owner(&self, path: &Path) -> Option<&Root> {
		self.innermost(|root| path.starts_with(root.path()))
	}

	/// The location that indexes the folder holding `path`.
	pub fn enclosing(&self, path: &Path) -> Option<&Root> {
		self.innermost(|root| path != root.path() && path.starts_with(root.path()))
	}

	/// The location that handles a filesystem event on `path`.
	///
	/// A root folder is created, moved and deleted in the folder above it, so the
	/// location around it handles those events. Without one it handles its own.
	pub fn event_owner(&self, path: &Path) -> Option<&Root> {
		self.enclosing(path).or_else(|| self.owner(path))
	}

	/// Locations that index a folder strictly below `path`.
	pub fn below<'a>(&'a self, path: &'a Path) -> impl Iterator<Item = &'a Root> + 'a {
		self.0.iter().filter(move |root| {
			root.indexes() && root.path() != path && root.path().starts_with(path)
		})
	}
}

/// Folders a scan of an outer location does not enter.
///
/// The scan still records the folder itself, so the inner tree hangs from it.
#[derive(Debug, Clone, Default)]
pub struct Boundaries(HashSet<PathBuf>);

impl Boundaries {
	/// The nested roots below `scan_root` that `location` leaves to their own scans.
	///
	/// Libraries from before nesting was supported can hold the inner tree twice:
	/// once under the outer location and once under its own root. That copy has no
	/// other scan to keep it current, so its folder is not a boundary.
	pub async fn load<C: ConnectionTrait>(
		db: &C,
		location: Uuid,
		scan_root: &Path,
	) -> Result<Self, DbErr> {
		let roots = Roots::beside(db, location).await?;
		let Some(outer) = roots.get(location) else {
			return Ok(Self::default());
		};
		// A cloud scan walks keys relative to its volume and always covers the location.
		let scan_root = match outer.path.contains("://") {
			true => outer.path(),
			false => scan_root,
		};
		let mut boundaries = HashSet::new();
		for root in roots.below(scan_root) {
			if root.uuid != location && !has_own_copy(db, outer, root).await? {
				boundaries.insert(root.path().to_path_buf());
			}
		}
		Ok(Self(boundaries))
	}

	pub fn is_empty(&self) -> bool {
		self.0.is_empty()
	}

	/// Whether `path` is the folder of a nested location.
	pub fn contains(&self, path: &Path) -> bool {
		self.0.contains(path)
	}

	/// Whether `path` lies inside the folder of a nested location.
	pub fn hide(&self, path: &Path) -> bool {
		!self.0.is_empty()
			&& path
				.ancestors()
				.skip(1)
				.any(|parent| self.0.contains(parent))
	}

	/// Leaves the nested roots of `other` alone too.
	pub(crate) fn extend(&mut self, other: Self) {
		self.0.extend(other.0);
	}

	/// Follows a folder found at a new path during the scan.
	pub fn moved(&mut self, from: &Path, to: &Path) {
		if self.0.iter().any(|path| path.starts_with(from)) {
			self.0 = self
				.0
				.drain()
				.map(|path| match path.strip_prefix(from) {
					Ok(rest) if rest.as_os_str().is_empty() => to.to_path_buf(),
					Ok(rest) => to.join(rest),
					Err(_) => path,
				})
				.collect();
		}
	}
}

/// Whether the tree of `outer` has an entry of its own at the folder of `inner`.
async fn has_own_copy<C: ConnectionTrait>(
	db: &C,
	outer: &Root,
	inner: &Root,
) -> Result<bool, DbErr> {
	Ok(db
		.query_one_raw(sql(
			"SELECT 1 FROM directory_paths dp
			 JOIN entry_closure c ON c.descendant_id = dp.entry_id
			 WHERE dp.path = ? AND c.ancestor_id = ? AND dp.entry_id <> ? LIMIT 1",
			[
				inner.path.clone().into(),
				outer.entry_id.into(),
				inner.entry_id.into(),
			],
		))
		.await?
		.is_some())
}

/// Moves a job that was queued for an outer location to the location that owns
/// `path`, when that one lies between them.
///
/// Returns `None` when `location` itself owns the path.
pub(crate) async fn inner_owner<C: ConnectionTrait>(
	db: &C,
	location: Uuid,
	path: &Path,
) -> Result<Option<Root>, DbErr> {
	let roots = Roots::beside(db, location).await?;
	let (Some(outer), Some(owner)) = (roots.get(location), roots.owner(path)) else {
		return Ok(None);
	};
	let inside = owner.path() != outer.path() && owner.path().starts_with(outer.path());
	if !inside || has_own_copy(db, outer, owner).await? {
		return Ok(None);
	}
	Ok(Some(owner.clone()))
}

/// The entry of the folder at `path` in a tree of `device_id`.
///
/// The closest location wins: only a library that already held duplicate trees
/// has more than one entry for a path.
pub(crate) async fn folder_entry<C: ConnectionTrait>(
	db: &C,
	device_id: i32,
	path: &str,
) -> Result<Option<entry::Model>, DbErr> {
	// Cloud listings store folders with and without the trailing slash.
	let trimmed = match path.contains("://") {
		true => path.trim_end_matches('/'),
		false => path,
	};
	entry::Model::find_by_statement(sql(
		"SELECT e.* FROM directory_paths dp
		 JOIN entries e ON e.id = dp.entry_id
		 JOIN entry_closure c ON c.descendant_id = dp.entry_id
		 JOIN locations l ON l.entry_id = c.ancestor_id AND l.device_id = ?
		 WHERE dp.path IN (?, ? || '/') ORDER BY c.depth, l.id LIMIT 1",
		[device_id.into(), trimmed.into(), trimmed.into()],
	))
	.one(db)
	.await
}

/// The entry of the folder at `path` in the tree below `root`, or `root` itself.
///
/// Two devices can hold the same path, so the path alone finds the folder of either.
pub(crate) async fn folder_below<C: ConnectionTrait>(
	db: &C,
	root: i32,
	path: &Path,
) -> Result<Option<i32>, DbErr> {
	let path = path.to_string_lossy();
	// Cloud listings store folders with and without the trailing slash.
	let other = match path.contains("://") && !path.ends_with('/') {
		true => format!("{path}/"),
		false => path.to_string(),
	};
	db.query_one_raw(sql(
		"SELECT dp.entry_id FROM directory_paths dp
		 JOIN entry_closure c ON c.descendant_id = dp.entry_id
		 WHERE dp.path IN (?, ?) AND c.ancestor_id = ? LIMIT 1",
		[path.into_owned().into(), other.into(), root.into()],
	))
	.await?
	.map(|row| row.try_get_by_index(0))
	.transpose()
}

/// Whether the index holds anything inside a folder.
pub(crate) async fn has_children<C: ConnectionTrait>(db: &C, folder: i32) -> Result<bool, DbErr> {
	Ok(db
		.query_one_raw(sql(
			"SELECT 1 FROM entries WHERE parent_id = ? LIMIT 1",
			[folder.into()],
		))
		.await?
		.is_some())
}

/// The detached location root at `path` on the device that owns `volume_id`.
pub(crate) async fn detached_root<C: ConnectionTrait>(
	db: &C,
	volume_id: i32,
	path: &Path,
) -> Result<Option<i32>, DbErr> {
	db.query_one_raw(sql(
		"SELECT e.id FROM directory_paths dp
		 JOIN locations l ON l.entry_id = dp.entry_id
		 JOIN entries e ON e.id = l.entry_id
		 JOIN devices d ON d.id = l.device_id
		 JOIN volumes v ON v.device_id = d.uuid
		 WHERE dp.path = ? AND v.id = ? AND e.parent_id IS NULL ORDER BY l.id LIMIT 1",
		[path.to_string_lossy().into_owned().into(), volume_id.into()],
	))
	.await?
	.map(|row| row.try_get_by_index(0))
	.transpose()
}

/// The topmost folder of the tree that holds `entry_id`.
pub(crate) async fn tree_top<C: ConnectionTrait>(db: &C, entry_id: i32) -> Result<i32, DbErr> {
	Ok(db
		.query_one_raw(sql(
			"SELECT ancestor_id FROM entry_closure WHERE descendant_id = ? ORDER BY depth DESC LIMIT 1",
			[entry_id.into()],
		))
		.await?
		.map(|row| row.try_get_by_index(0))
		.transpose()?
		.unwrap_or(entry_id))
}

/// Rewrites the closure rows above `entry_id` and everything below it after its
/// parent changed. Rows inside the moved subtree stay as they are.
pub(crate) async fn relink<C: ConnectionTrait>(
	db: &C,
	entry_id: i32,
	parent_id: Option<i32>,
) -> Result<(), DbErr> {
	db.execute_raw(sql(
		"DELETE FROM entry_closure
		 WHERE descendant_id IN (SELECT descendant_id FROM entry_closure WHERE ancestor_id = ?1)
		   AND ancestor_id NOT IN (SELECT descendant_id FROM entry_closure WHERE ancestor_id = ?1)",
		[entry_id.into()],
	))
	.await?;
	if let Some(parent_id) = parent_id {
		// The parent's depth-0 row is written at the end of an indexing batch, so
		// the rows that name the parent itself do not depend on it.
		db.execute_raw(sql(
			"INSERT INTO entry_closure (ancestor_id, descendant_id, depth)
			 SELECT p.ancestor_id, c.descendant_id, p.depth + c.depth + 1
			 FROM entry_closure p JOIN entry_closure c ON c.ancestor_id = ?1
			 WHERE p.descendant_id = ?2 AND p.ancestor_id <> ?2
			 UNION ALL
			 SELECT ?2, descendant_id, depth + 1 FROM entry_closure WHERE ancestor_id = ?1",
			[entry_id.into(), parent_id.into()],
		))
		.await?;
	}
	Ok(())
}

async fn set_parent<C: ConnectionTrait>(
	db: &C,
	root: i32,
	parent_id: Option<i32>,
) -> Result<(), DbErr> {
	// Peers fetch what changed since they were last online by `indexed_at`.
	db.execute_raw(sql(
		"UPDATE entries SET parent_id = ?, indexed_at = ? WHERE id = ?",
		[parent_id.into(), Timestamp::now().into(), root.into()],
	))
	.await?;
	relink(db, root, parent_id).await
}

/// Joins the tree of a detached location root to the folder that contains it.
pub(crate) async fn attach<C: ConnectionTrait>(
	db: &C,
	root: i32,
	parent_id: i32,
) -> Result<entry::Model, DbErr> {
	set_parent(db, root, Some(parent_id)).await?;
	entry::Entity::find_by_id(root)
		.one(db)
		.await?
		.ok_or_else(|| DbErr::RecordNotFound(format!("Entry {root} not found")))
}

/// Takes the tree of a location root out of the tree above it, whole.
pub(crate) async fn detach<C: ConnectionTrait>(db: &C, root: i32) -> Result<(), DbErr> {
	set_parent(db, root, None).await
}

/// Whether a location that indexes has its root at `entry_id` or above it.
pub(crate) async fn is_indexed<C: ConnectionTrait>(db: &C, entry_id: i32) -> Result<bool, DbErr> {
	Ok(db
		.query_one_raw(sql(
			"SELECT 1 FROM entry_closure c JOIN locations l ON l.entry_id = c.ancestor_id
			 WHERE c.descendant_id = ? AND l.index_mode <> 'none' LIMIT 1",
			[entry_id.into()],
		))
		.await?
		.is_some())
}

/// Whether every location of `device` that contains `path` leaves it unindexed, or `None`
/// when no location contains it. Without a device, the locations of all of them count.
pub(crate) async fn is_unindexed<C: ConnectionTrait>(
	db: &C,
	device: Option<Uuid>,
	path: &Path,
) -> Result<Option<bool>, DbErr> {
	let mut unindexed = None;
	for row in db
		.query_all_raw(sql(
			"SELECT dp.path, l.index_mode FROM locations l
			 JOIN directory_paths dp ON dp.entry_id = l.entry_id
			 JOIN devices d ON d.id = l.device_id
			 WHERE ?1 IS NULL OR d.uuid = ?1",
			[device.into()],
		))
		.await?
	{
		let root: String = row.try_get("", "path")?;
		if path.starts_with(&root) {
			let mode: String = row.try_get("", "index_mode")?;
			unindexed = Some(unindexed.unwrap_or(true) && mode == "none");
		}
	}
	Ok(unindexed)
}

/// Marks a whole subtree as changed, so peers fetch it again.
///
/// A peer that was offline while a nested location was joined and then removed
/// only learns about the removal. It drops the tree it still holds under that
/// location, and needs every entry again, not just the ones that changed.
pub(crate) async fn touch_tree<C: ConnectionTrait>(db: &C, entry_id: i32) -> Result<(), DbErr> {
	db.execute_raw(sql(
		"UPDATE entries SET indexed_at = ? WHERE id IN
		 (SELECT descendant_id FROM entry_closure WHERE ancestor_id = ?)",
		[Timestamp::now().into(), entry_id.into()],
	))
	.await?;
	Ok(())
}

/// Puts the tree of a location on the volume of that location.
///
/// An outer location stamps its own volume on everything below it, also on a
/// disk mounted inside it. Trees of other locations further down keep theirs.
pub(crate) async fn set_volume<C: ConnectionTrait>(
	db: &C,
	entry_id: i32,
	volume_id: i32,
) -> Result<(), DbErr> {
	db.execute_raw(sql(
		"UPDATE entries SET volume_id = ?2, indexed_at = ?3
		 WHERE volume_id IS NOT ?2
		   AND id IN (SELECT descendant_id FROM entry_closure WHERE ancestor_id = ?1)
		   AND id NOT IN (
			SELECT c.descendant_id FROM locations l
			JOIN entry_closure inside ON inside.descendant_id = l.entry_id AND inside.depth > 0
			JOIN entry_closure c ON c.ancestor_id = l.entry_id
			WHERE inside.ancestor_id = ?1 AND l.index_mode <> 'none')",
		[entry_id.into(), volume_id.into(), Timestamp::now().into()],
	))
	.await?;
	Ok(())
}

/// Gives the tree of a location to the disk that took the place of its own.
///
/// Another disk hands out inode numbers of its own. With the old ones a scan could take a new file
/// for a known one that moved, and give it the tags of that one, so they go. The scan finds each
/// entry by its path and stores the new number.
pub(crate) async fn give_to_disk<C: ConnectionTrait>(
	db: &C,
	entry_id: i32,
	volume_id: i32,
) -> Result<(), DbErr> {
	db.execute_raw(sql(
		"UPDATE entries SET volume_id = ?2, inode = NULL, indexed_at = ?3
		 WHERE id IN (SELECT descendant_id FROM entry_closure WHERE ancestor_id = ?1)
		   AND id NOT IN (
			SELECT c.descendant_id FROM locations l
			JOIN entry_closure inside ON inside.descendant_id = l.entry_id AND inside.depth > 0
			JOIN entry_closure c ON c.ancestor_id = l.entry_id
			WHERE inside.ancestor_id = ?1 AND l.index_mode <> 'none')",
		[entry_id.into(), volume_id.into(), Timestamp::now().into()],
	))
	.await?;
	Ok(())
}

/// UUIDs of the entries a location decides about: its tree without the trees of
/// the locations nested in it.
pub async fn own_entries<C: ConnectionTrait>(db: &C, location: Uuid) -> Result<Vec<Uuid>, DbErr> {
	db.query_all_raw(sql(
		"SELECT e.uuid FROM locations l
		 JOIN entry_closure c ON c.ancestor_id = l.entry_id
		 JOIN entries e ON e.id = c.descendant_id
		 WHERE l.uuid = ? AND e.uuid IS NOT NULL AND NOT EXISTS (
			SELECT 1 FROM locations n
			JOIN entry_closure inside ON inside.descendant_id = n.entry_id AND inside.depth > 0
			JOIN entry_closure below ON below.ancestor_id = n.entry_id
			WHERE inside.ancestor_id = l.entry_id AND n.index_mode <> 'none'
			  AND below.descendant_id = e.id)",
		[location.into()],
	))
	.await?
	.iter()
	.map(|row| row.try_get_by_index(0))
	.collect()
}

/// Drops the entries `location` does not decide about, for a media job it started.
pub(crate) async fn keep_own_entries<C: ConnectionTrait>(
	db: &C,
	location: Uuid,
	entries: &mut Vec<entry::Model>,
) -> Result<(), DbErr> {
	let own: HashSet<Uuid> = own_entries(db, location).await?.into_iter().collect();
	entries.retain(|entry| entry.uuid.is_some_and(|uuid| own.contains(&uuid)));
	Ok(())
}

/// Files of a location that no scan hashed yet, with their paths. Empty files
/// have no content to identify.
pub(crate) async fn unidentified_files<C: ConnectionTrait>(
	db: &C,
	location: Uuid,
) -> Result<Vec<(i32, PathBuf)>, DbErr> {
	db.query_all_raw(sql(
		"SELECT e.id, e.name, e.extension, dp.path FROM locations l
		 JOIN entry_closure c ON c.ancestor_id = l.entry_id
		 JOIN entries e ON e.id = c.descendant_id
		 JOIN directory_paths dp ON dp.entry_id = e.parent_id
		 WHERE l.uuid = ? AND e.kind = 0 AND e.content_id IS NULL AND e.size > 0",
		[location.into()],
	))
	.await?
	.iter()
	.map(|row| {
		let name: String = row.try_get("", "name")?;
		let name = match row.try_get::<Option<String>>("", "extension")? {
			Some(extension) => format!("{name}.{extension}"),
			None => name,
		};
		let folder: String = row.try_get("", "path")?;
		Ok((
			row.try_get("", "id")?,
			crate::domain::addressing::join_entry_path(&folder, &name).into(),
		))
	})
	.collect()
}

/// Root entries of the locations that are not nested in another one.
pub(crate) async fn outermost_roots<C: ConnectionTrait>(db: &C) -> Result<Vec<i32>, DbErr> {
	db.query_all_raw(sql(
		"SELECT DISTINCT l.entry_id FROM locations l
		 WHERE l.entry_id IS NOT NULL AND NOT EXISTS (
			SELECT 1 FROM entry_closure c JOIN locations o ON o.entry_id = c.ancestor_id
			WHERE c.descendant_id = l.entry_id AND c.depth > 0)",
		[],
	))
	.await?
	.iter()
	.map(|row| row.try_get_by_index(0))
	.collect()
}

/// Files and bytes below `root`, hard links counted once per name.
pub(crate) async fn totals<C: ConnectionTrait>(db: &C, root: i32) -> Result<(i64, i64), DbErr> {
	let row = db
		.query_one_raw(sql(
			"SELECT COUNT(*), COALESCE(SUM(e.size), 0) FROM entry_closure c
			 JOIN entries e ON e.id = c.descendant_id WHERE c.ancestor_id = ? AND e.kind = 0",
			[root.into()],
		))
		.await?
		.ok_or_else(|| DbErr::RecordNotFound("Missing totals".into()))?;
	Ok((row.try_get_by_index(0)?, row.try_get_by_index(1)?))
}

/// What [`remove_tree`] did, to announce once its transaction is committed.
#[derive(Debug, Default)]
pub struct Removal {
	/// UUIDs of the entries that are gone.
	pub deleted: Vec<Uuid>,
	/// Location roots that now stand on their own.
	pub released: Vec<entry::Model>,
}

impl Removal {
	pub fn released(&self, entry_id: i32) -> bool {
		self.released.iter().any(|root| root.id == entry_id)
	}

	/// Sends the released roots to peers. They go before any deletion: a peer that
	/// has not seen the change yet would delete the inner tree with the outer one.
	pub(crate) async fn sync_released(&self, library: &Library) {
		if let Err(error) = library
			.sync_models_batch(&self.released, ChangeType::Update, library.db().conn())
			.await
		{
			tracing::warn!(%error, "Failed to sync released location roots");
		}
	}

	/// Sends the released roots and a tombstone per deleted entry to peers.
	pub(crate) async fn sync(self, library: &Library) {
		self.sync_released(library).await;
		if let Err(error) = library.sync_deleted_entries(self.deleted).await {
			tracing::warn!(%error, "Failed to sync deleted entries");
		}
	}
}

#[derive(FromQueryResult)]
struct Claim {
	entry_id: i32,
	indexes: bool,
}

/// Detaches the roots of other locations at `entry_id` and below it, so that the
/// caller can delete what is left.
///
/// A released root in mode `none` keeps only its folder: nothing scans the files
/// below it any more, so their entries go like the rest of the outer tree. When
/// `entry_id` itself is a location root nothing is left to delete.
pub(crate) async fn release_roots<C: ConnectionTrait>(
	db: &C,
	entry_id: i32,
) -> Result<Removal, DbErr> {
	const CLAIMS: &str = "SELECT l.entry_id, MAX(l.index_mode <> 'none') AS indexes
		FROM locations l JOIN entry_closure c ON c.descendant_id = l.entry_id";
	let mut deleted = Vec::new();
	let mut released = Vec::new();
	let own = Claim::find_by_statement(sql(
		&format!("{CLAIMS} WHERE c.ancestor_id = ? AND c.depth = 0 GROUP BY l.entry_id"),
		[entry_id.into()],
	))
	.one(db)
	.await?;
	let mut open = Vec::new();
	match own {
		Some(claim) => {
			detach(db, entry_id).await?;
			released.push(entry_id);
			if !claim.indexes {
				open.push((entry_id, true));
			}
		}
		None => open.push((entry_id, false)),
	}
	while let Some((top, clear)) = open.pop() {
		// Closest first: a root further down leaves together with the one above it.
		while let Some(claim) = Claim::find_by_statement(sql(
			&format!(
				"{CLAIMS} WHERE c.ancestor_id = ? AND c.depth > 0
				 GROUP BY l.entry_id, c.depth ORDER BY c.depth LIMIT 1"
			),
			[top.into()],
		))
		.one(db)
		.await?
		{
			detach(db, claim.entry_id).await?;
			released.push(claim.entry_id);
			if !claim.indexes {
				open.push((claim.entry_id, true));
			}
		}
		if clear {
			deleted.extend(delete_tree(db, top, false).await?);
			db.execute_raw(sql(
				"UPDATE entries SET aggregate_size = 0, child_count = 0, file_count = 0 WHERE id = ?",
				[top.into()],
			))
			.await?;
		}
	}
	let released = match released.is_empty() {
		true => Vec::new(),
		false => {
			entry::Entity::find()
				.filter(entry::Column::Id.is_in(released))
				.all(db)
				.await?
		}
	};
	Ok(Removal { deleted, released })
}

/// Deletes the tree at `entry_id`, except what other locations need from it.
///
/// Run it in a write transaction and publish the result after the commit.
pub(crate) async fn remove_tree<C: ConnectionTrait>(
	db: &C,
	entry_id: i32,
) -> Result<Removal, DbErr> {
	let mut removal = release_roots(db, entry_id).await?;
	if !removal.released(entry_id) {
		removal
			.deleted
			.extend(delete_tree(db, entry_id, true).await?);
	}
	Ok(removal)
}

/// Deletes one entry. What is in it stays, without a folder, for its owner to say more about.
///
/// The root of a location is released instead, as in [`remove_tree`].
pub(crate) async fn remove_entry<C: ConnectionTrait>(db: &C, entry_id: i32) -> Result<(), DbErr> {
	let used = location::Entity::find()
		.filter(location::Column::EntryId.eq(entry_id))
		.one(db)
		.await?;
	if used.is_some() {
		return remove_tree(db, entry_id).await.map(drop);
	}
	// The trees below keep the rows between their own entries.
	db.execute_raw(sql(
		"DELETE FROM entry_closure
		 WHERE ancestor_id IN (SELECT ancestor_id FROM entry_closure WHERE descendant_id = ?1)
		   AND descendant_id IN
		       (SELECT descendant_id FROM entry_closure WHERE ancestor_id = ?1 AND depth > 0)",
		[entry_id.into()],
	))
	.await?;
	db.execute_raw(sql(
		"UPDATE entries SET parent_id = NULL WHERE parent_id = ?",
		[entry_id.into()],
	))
	.await?;
	DatabaseStorage::delete_entries_by_id(&[entry_id], db).await
}

#[derive(FromQueryResult)]
struct Doomed {
	id: i32,
	uuid: Option<Uuid>,
}

async fn delete_tree<C: ConnectionTrait>(
	db: &C,
	top: i32,
	with_top: bool,
) -> Result<Vec<Uuid>, DbErr> {
	// Parent links find what an incomplete closure misses, and the closure finds
	// what lost its parent.
	let doomed = Doomed::find_by_statement(sql(
		"WITH RECURSIVE tree(id) AS (
			SELECT ?1 UNION SELECT e.id FROM entries e JOIN tree ON e.parent_id = tree.id
		 )
		 SELECT id, uuid FROM entries
		 WHERE (id IN (SELECT id FROM tree)
		    OR id IN (SELECT descendant_id FROM entry_closure WHERE ancestor_id = ?1))
		   AND (?2 OR id <> ?1)",
		[top.into(), with_top.into()],
	))
	.all(db)
	.await?;
	let ids: Vec<i32> = doomed.iter().map(|row| row.id).collect();
	DatabaseStorage::delete_entries_by_id(&ids, db).await?;
	Ok(doomed.into_iter().filter_map(|row| row.uuid).collect())
}

/// Deletes the entries of a location whose row is already gone.
///
/// Returns `None` when an enclosing location indexes them and keeps them all.
pub(crate) async fn remove_location_tree<C: ConnectionTrait>(
	db: &C,
	entry_id: i32,
) -> Result<Option<Removal>, DbErr> {
	if is_indexed(db, entry_id).await? {
		return Ok(None);
	}
	remove_tree(db, entry_id).await.map(Some)
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::infra::db::Database;
	use sea_orm::DatabaseConnection;

	const NOW: &str = "2026-12-26T00:00:00+00:00";

	/// `/home/docs` (1) holds `a.txt` (2) and `work` (3), which holds `b.txt` (4)
	/// and `deep` (5) with `c.txt` (6). Device 1 owns volume 1.
	async fn library() -> (tempfile::TempDir, Database) {
		let dir = tempfile::tempdir().unwrap();
		let database = Database::create(&dir.path().join("library.db"))
			.await
			.unwrap();
		database.migrate().await.unwrap();
		let db = database.conn();
		db.execute_unprepared(&format!(
			"INSERT INTO devices (id, uuid, name, slug, os, network_addresses, is_online, last_seen_at,
				capabilities, sync_enabled, created_at, updated_at)
			 VALUES (1, X'11111111111111111111111111111111', 'one', 'one', 'linux', '[]', 1, '{NOW}', '{{}}', 1, '{NOW}', '{NOW}'),
				(2, X'22222222222222222222222222222222', 'two', 'two', 'linux', '[]', 1, '{NOW}', '{{}}', 1, '{NOW}', '{NOW}');"
		))
		.await
		.unwrap();
		for (id, parent, name, kind, path) in [
			(1, None, "docs", 1, Some("/home/docs")),
			(2, Some(1), "a", 0, None),
			(3, Some(1), "work", 1, Some("/home/docs/work")),
			(4, Some(3), "b", 0, None),
			(5, Some(3), "deep", 1, Some("/home/docs/work/deep")),
			(6, Some(5), "c", 0, None),
		] {
			add_entry(db, id, parent, name, kind, path).await;
		}
		(dir, database)
	}

	async fn add_entry(
		db: &DatabaseConnection,
		id: i32,
		parent: Option<i32>,
		name: &str,
		kind: i32,
		path: Option<&str>,
	) {
		db.execute_raw(sql(
			"INSERT INTO entries (id, uuid, name, kind, size, aggregate_size, child_count, file_count, created_at, modified_at, parent_id)
			 VALUES (?, ?, ?, ?, 1, 0, 0, 0, ?, ?, ?)",
			[
				id.into(),
				Uuid::from_u128(id as u128).into(),
				name.into(),
				kind.into(),
				NOW.into(),
				NOW.into(),
				parent.into(),
			],
		))
		.await
		.unwrap();
		db.execute_raw(sql(
			"INSERT INTO entry_closure (ancestor_id, descendant_id, depth) VALUES (?1, ?1, 0)",
			[id.into()],
		))
		.await
		.unwrap();
		relink(db, id, parent).await.unwrap();
		if let Some(path) = path {
			db.execute_raw(sql(
				"INSERT INTO directory_paths (entry_id, path) VALUES (?, ?)",
				[id.into(), path.into()],
			))
			.await
			.unwrap();
		}
	}

	async fn add_location(db: &DatabaseConnection, id: i32, device: i32, entry: i32, mode: &str) {
		db.execute_raw(sql(
			"INSERT INTO locations (id, uuid, device_id, entry_id, index_mode, scan_state, total_file_count, total_byte_size, created_at, updated_at)
			 VALUES (?, ?, ?, ?, ?, 'completed', 0, 0, ?, ?)",
			[
				id.into(),
				Uuid::from_u128(1000 + id as u128).into(),
				device.into(),
				entry.into(),
				mode.into(),
				NOW.into(),
				NOW.into(),
			],
		))
		.await
		.unwrap();
	}

	async fn numbers(db: &DatabaseConnection, query: &str) -> Vec<i32> {
		db.query_all_raw(sql(query, []))
			.await
			.unwrap()
			.iter()
			.map(|row| row.try_get_by_index(0).unwrap())
			.collect()
	}

	async fn below(db: &DatabaseConnection, entry: i32) -> Vec<i32> {
		numbers(
			db,
			&format!(
				"SELECT descendant_id FROM entry_closure WHERE ancestor_id = {entry} ORDER BY 1"
			),
		)
		.await
	}

	fn root(id: i32, path: &str, mode: &str) -> Root {
		Root {
			id,
			uuid: Uuid::from_u128(1000 + id as u128),
			entry_id: id,
			path: path.into(),
			index_mode: mode.into(),
			job_policies: None,
			watcher_enabled: true,
		}
	}

	#[test]
	fn the_innermost_indexing_location_decides() {
		let roots = Roots(vec![
			root(1, "/home/docs", "deep"),
			root(2, "/home/docs/work", "shallow"),
			root(3, "/home/docs/work/deep", "none"),
			root(4, "/home/docs-old", "deep"),
		]);
		let owner = |path| roots.owner(Path::new(path)).map(|root| root.id);
		assert_eq!(owner("/home/docs/a.txt"), Some(1));
		assert_eq!(owner("/home/docs/work"), Some(2));
		// Mode `none` leaves its folder to the location around it.
		assert_eq!(owner("/home/docs/work/deep/c.txt"), Some(2));
		assert_eq!(owner("/home/docs-old/a.txt"), Some(4));
		assert_eq!(owner("/home"), None);

		// The folder above handles what happens to a root folder itself.
		let events = |path| roots.event_owner(Path::new(path)).map(|root| root.id);
		assert_eq!(events("/home/docs/work"), Some(1));
		assert_eq!(events("/home/docs/work/b.txt"), Some(2));
		assert_eq!(events("/home/docs"), Some(1));

		let nested: Vec<i32> = roots
			.below(Path::new("/home/docs"))
			.map(|root| root.id)
			.collect();
		assert_eq!(nested, [2]);
	}

	#[test]
	fn boundaries_hide_what_is_inside_and_follow_a_move() {
		let mut boundaries = Boundaries(HashSet::from([PathBuf::from("/docs/work")]));
		assert!(boundaries.contains(Path::new("/docs/work")));
		assert!(!boundaries.hide(Path::new("/docs/work")));
		assert!(boundaries.hide(Path::new("/docs/work/deep/c.txt")));
		assert!(!boundaries.hide(Path::new("/docs/worker/c.txt")));

		boundaries.moved(Path::new("/docs"), Path::new("/papers"));
		assert!(boundaries.hide(Path::new("/papers/work/b.txt")));
		assert!(!boundaries.hide(Path::new("/docs/work/b.txt")));
		boundaries.moved(Path::new("/papers/work"), Path::new("/papers/job"));
		assert!(boundaries.contains(Path::new("/papers/job")));
	}

	#[tokio::test]
	async fn a_detached_tree_joins_and_leaves_whole() {
		let (_dir, database) = library().await;
		let db = database.conn();

		detach(db, 3).await.unwrap();
		assert_eq!(below(db, 1).await, [1, 2]);
		assert_eq!(below(db, 3).await, [3, 4, 5, 6]);

		let joined = attach(db, 3, 1).await.unwrap();
		assert_eq!(joined.parent_id, Some(1));
		assert_eq!(below(db, 1).await, [1, 2, 3, 4, 5, 6]);
		let depths = numbers(
			db,
			"SELECT depth FROM entry_closure WHERE descendant_id = 6 ORDER BY ancestor_id",
		)
		.await;
		assert_eq!(depths, [3, 2, 1, 0]);
	}

	#[tokio::test]
	async fn removing_the_outer_tree_keeps_the_inner_location() {
		let (_dir, database) = library().await;
		let db = database.conn();
		add_location(db, 1, 1, 3, "content").await;

		let removal = remove_tree(db, 1).await.unwrap();

		assert_eq!(
			numbers(db, "SELECT id FROM entries ORDER BY id").await,
			[3, 4, 5, 6]
		);
		assert_eq!(
			numbers(db, "SELECT entry_id FROM locations").await,
			[3],
			"the location went with the outer tree"
		);
		assert_eq!(
			numbers(db, "SELECT entry_id FROM directory_paths ORDER BY 1").await,
			[3, 5]
		);
		assert_eq!(removal.deleted.len(), 2);
		assert_eq!(removal.released.len(), 1);
		assert_eq!(removal.released[0].parent_id, None);
	}

	#[tokio::test]
	async fn a_shortcut_keeps_its_folder_and_not_the_files_of_the_outer_scan() {
		let (_dir, database) = library().await;
		let db = database.conn();
		add_location(db, 1, 1, 3, "none").await;
		add_location(db, 2, 1, 5, "deep").await;

		let removal = remove_tree(db, 1).await.unwrap();

		assert_eq!(
			numbers(db, "SELECT id FROM entries ORDER BY id").await,
			[3, 5, 6]
		);
		assert_eq!(below(db, 3).await, [3]);
		assert_eq!(below(db, 5).await, [5, 6]);
		assert_eq!(removal.deleted.len(), 3);
		assert!(removal.released(3) && removal.released(5));
	}

	#[tokio::test]
	async fn an_inner_location_leaves_its_entries_to_the_outer_one() {
		let (_dir, database) = library().await;
		let db = database.conn();
		add_location(db, 1, 1, 1, "shallow").await;

		assert!(remove_location_tree(db, 3).await.unwrap().is_none());
		assert_eq!(numbers(db, "SELECT COUNT(*) FROM entries").await, [6]);

		// Once nothing indexes the tree, the last location takes it along.
		db.execute_unprepared("DELETE FROM locations")
			.await
			.unwrap();
		remove_location_tree(db, 1).await.unwrap().unwrap();
		assert_eq!(numbers(db, "SELECT COUNT(*) FROM entries").await, [0]);
	}

	#[tokio::test]
	async fn a_folder_of_another_device_is_never_reused() {
		let (_dir, database) = library().await;
		let db = database.conn();
		add_location(db, 1, 2, 1, "deep").await;

		let mine = folder_entry(db, 1, "/home/docs/work").await.unwrap();
		assert!(mine.is_none());
		let theirs = folder_entry(db, 2, "/home/docs/work").await.unwrap();
		assert_eq!(theirs.unwrap().id, 3);
	}

	/// A library from before nesting was supported: `/home/docs/work` is indexed
	/// under the outer location (3) and again as a root of its own (10).
	#[tokio::test]
	async fn duplicate_trees_keep_their_own_scans() {
		let (_dir, database) = library().await;
		let db = database.conn();
		add_entry(db, 10, None, "work", 1, Some("/home/docs/work")).await;
		add_entry(db, 11, Some(10), "b", 0, None).await;
		add_location(db, 1, 1, 1, "deep").await;
		add_location(db, 2, 1, 10, "deep").await;
		let (outer, inner) = (Uuid::from_u128(1001), Uuid::from_u128(1002));
		let docs = Path::new("/home/docs");

		let boundaries = Boundaries::load(db, outer, docs).await.unwrap();
		assert!(boundaries.is_empty(), "the outer copy would go stale");
		let work = Path::new("/home/docs/work");
		assert!(inner_owner(db, outer, work).await.unwrap().is_none());

		// Removing one location takes only its own copy.
		let removal = remove_tree(db, 10).await.unwrap();
		assert!(removal.released(10), "the location still points at it");
		db.execute_raw(sql("DELETE FROM locations WHERE uuid = ?", [inner.into()]))
			.await
			.unwrap();
		remove_location_tree(db, 10).await.unwrap().unwrap();
		assert_eq!(
			numbers(db, "SELECT id FROM entries ORDER BY id").await,
			[1, 2, 3, 4, 5, 6]
		);
	}

	#[tokio::test]
	async fn own_entries_and_volume_stop_at_the_next_location() {
		let (_dir, database) = library().await;
		let db = database.conn();
		add_location(db, 1, 1, 1, "deep").await;
		add_location(db, 2, 1, 5, "shallow").await;

		let mut own = own_entries(db, Uuid::from_u128(1001)).await.unwrap();
		own.sort();
		assert_eq!(own, [1, 2, 3, 4].map(Uuid::from_u128));

		let mut entries = entry::Entity::find().all(db).await.unwrap();
		keep_own_entries(db, Uuid::from_u128(1002), &mut entries)
			.await
			.unwrap();
		let mut ids: Vec<i32> = entries.iter().map(|entry| entry.id).collect();
		ids.sort();
		assert_eq!(ids, [5, 6]);

		db.execute_unprepared("PRAGMA foreign_keys = OFF")
			.await
			.unwrap();
		set_volume(db, 1, 7).await.unwrap();
		assert_eq!(
			numbers(db, "SELECT id FROM entries WHERE volume_id = 7 ORDER BY id").await,
			[1, 2, 3, 4]
		);
	}
}
