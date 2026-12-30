//! # Path Resolution via directory_paths Cache
//!
//! Resolves full filesystem paths for entries without walking parent_id chains. The directory_paths
//! table caches absolute paths for all directories, making lookups O(1) instead of O(depth). Files
//! are resolved by joining their parent's cached path with the filename. This table is updated during
//! indexing and move operations to keep paths in sync with the entry hierarchy.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use sea_orm::{
	prelude::*, Condition, ConnectionTrait, JoinType, QueryOrder, QuerySelect, Statement,
};

use crate::{
	domain::addressing::{join_entry_path, WingPath},
	infra::db::entities::{
		device, directory_paths,
		entry::{self, EntryKind},
		location, DirectoryPaths, Entry,
	},
};

/// How many ids go into one `IN` list; SQLite limits the variables of a statement.
const ID_CHUNK: usize = 900;

pub struct PathResolver;

/// SQL for "a location of another device is on the volume `v`".
///
/// Two devices that mount the same network share can give its volume the same UUID. Sync then
/// passes one row from one device to the other, and it no longer tells whose entries are on it.
const SHARED_VOLUME: &str = "EXISTS (
	SELECT 1 FROM locations o JOIN devices od ON od.id = o.device_id
	WHERE o.volume_id = v.id AND od.uuid <> v.device_id)";

/// SQL for the device that holds the entry with this table alias, by the same rule as
/// [`PathResolver::wing_paths`]: the device of the volume, else the one of the location. NULL
/// when neither tells, as for the entries that a removed volume leaves behind.
///
/// A lookup by path text needs it, because another device can have a folder at the same path.
pub(crate) fn owner_sql(entry: &str) -> String {
	format!(
		"COALESCE(
			(SELECT v.device_id FROM volumes v JOIN devices vd ON vd.uuid = v.device_id
			 WHERE v.id = {entry}.volume_id AND NOT {SHARED_VOLUME}),
			(SELECT d.uuid FROM entry_closure c
			 JOIN locations l ON l.entry_id = c.ancestor_id
			 JOIN devices d ON d.id = l.device_id
			 WHERE c.descendant_id = {entry}.id LIMIT 1))"
	)
}

/// A folder of the index, with the device that holds it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IndexedFolder {
	pub entry_id: i32,
	/// The path as `directory_paths` stores it, a service URI for a cloud folder.
	pub path: String,
	device: String,
}

impl IndexedFolder {
	/// The path of the item `name` in this folder.
	pub fn join(&self, name: &str) -> WingPath {
		WingPath::from_stored_location(&self.device, &join_entry_path(&self.path, name))
	}
}

/// The columns of an entry that say where it is.
struct Place {
	id: i32,
	folder: bool,
	/// The name on disk. The index stores the extension of a file apart.
	name: String,
	parent: Option<i32>,
	volume: Option<i32>,
}

impl Place {
	fn new(id: i32, kind: i32, name: &str, extension: Option<&str>) -> Self {
		Self {
			id,
			folder: EntryKind::from(kind) == EntryKind::Directory,
			name: match extension {
				Some(extension) if !extension.is_empty() => format!("{name}.{extension}"),
				_ => name.to_string(),
			},
			parent: None,
			volume: None,
		}
	}
}

/// The devices of a library, by their slugs and by the volumes that are theirs.
struct Devices {
	current: Uuid,
	slugs: HashMap<Uuid, String>,
	volumes: HashMap<i32, Uuid>,
}

impl Devices {
	/// `current` is the device that asks, see `Library::this_device`.
	async fn load<C: ConnectionTrait>(db: &C, current: Uuid) -> Result<Self, DbErr> {
		let rows = db
			.query_all_raw(Statement::from_string(
				db.get_database_backend(),
				format!(
					"SELECT d.uuid, d.slug, v.id AS volume_id FROM devices d
					 LEFT JOIN volumes v ON v.device_id = d.uuid AND NOT {SHARED_VOLUME}"
				),
			))
			.await?;
		let mut devices = Self {
			current,
			slugs: HashMap::new(),
			volumes: HashMap::new(),
		};
		for row in rows {
			let device: Uuid = row.try_get("", "uuid")?;
			if let Some(volume) = row.try_get::<Option<i32>>("", "volume_id")? {
				devices.volumes.insert(volume, device);
			}
			if !devices.slugs.contains_key(&device) {
				let slug: String = row.try_get("", "slug")?;
				crate::device::remember_device_slug(&slug, device);
				devices.slugs.insert(device, slug);
			}
		}
		Ok(devices)
	}

	/// The device that holds each entry: the one of its volume.
	///
	/// A location that was never scanned has no volume yet, so its device counts instead.
	async fn owners<C: ConnectionTrait>(
		&self,
		db: &C,
		entries: impl Iterator<Item = (i32, Option<i32>)>,
	) -> Result<HashMap<i32, Uuid>, DbErr> {
		let mut owners = HashMap::new();
		let mut unknown = Vec::new();
		for (id, volume) in entries {
			match volume.and_then(|volume| self.volumes.get(&volume)) {
				Some(device) => {
					owners.insert(id, *device);
				}
				None => unknown.push(id),
			}
		}
		for chunk in unknown.chunks(ID_CHUNK) {
			let ids = chunk.iter().map(i32::to_string).collect::<Vec<_>>();
			let rows = db
				.query_all_raw(Statement::from_string(
					db.get_database_backend(),
					format!(
						"SELECT c.descendant_id AS entry_id, d.uuid
						 FROM entry_closure c
						 JOIN locations l ON l.entry_id = c.ancestor_id
						 JOIN devices d ON d.id = l.device_id
						 WHERE c.descendant_id IN ({})",
						ids.join(",")
					),
				))
				.await?;
			for row in rows {
				owners.insert(row.try_get("", "entry_id")?, row.try_get("", "uuid")?);
			}
		}
		Ok(owners)
	}

	/// The name paths use for a device. An entry that nothing ties to a device was indexed here.
	fn name(&self, device: Option<Uuid>) -> String {
		let device = device.unwrap_or(self.current);
		let slug = self.slugs.get(&device).map_or("local", String::as_str);
		// The names of "this device" are those of the process, whichever core asks.
		let device = match device == self.current {
			true => crate::device::get_current_device_id(),
			false => device,
		};
		WingPath::device_name(device, slug)
	}

	/// The device a slug names; loading the devices has recorded all their slugs.
	fn find(&self, slug: &str) -> Option<Uuid> {
		WingPath::device_named(slug).map(|device| {
			match device == crate::device::get_current_device_id() {
				true => self.current,
				false => device,
			}
		})
	}
}

impl PathResolver {
	/// Resolves the absolute path by looking up directories in the cache or reconstructing file paths.
	pub async fn get_full_path<C: ConnectionTrait>(
		db: &C,
		entry_id: i32,
	) -> Result<PathBuf, DbErr> {
		let entry = Entry::find_by_id(entry_id)
			.one(db)
			.await?
			.ok_or_else(|| DbErr::RecordNotFound(format!("Entry {} not found", entry_id)))?;

		match entry.entry_kind() {
			crate::infra::db::entities::entry::EntryKind::Directory => {
				let dir_path = DirectoryPaths::find_by_id(entry_id)
					.one(db)
					.await?
					.ok_or_else(|| {
						DbErr::RecordNotFound(format!(
							"Directory path not found for entry {}",
							entry_id
						))
					})?;
				Ok(PathBuf::from(dir_path.path))
			}
			_ => {
				if let Some(parent_id) = entry.parent_id {
					let parent_path = DirectoryPaths::find_by_id(parent_id)
						.one(db)
						.await?
						.ok_or_else(|| {
							DbErr::RecordNotFound(format!(
								"Parent directory path not found for entry {}",
								parent_id
							))
						})?;

					let full_filename = if let Some(ext) = &entry.extension {
						format!("{}.{}", entry.name, ext)
					} else {
						entry.name.clone()
					};

					Ok(PathBuf::from(parent_path.path).join(full_filename))
				} else {
					let full_filename = if let Some(ext) = &entry.extension {
						format!("{}.{}", entry.name, ext)
					} else {
						entry.name.clone()
					};
					Ok(PathBuf::from(full_filename))
				}
			}
		}
	}

	/// Fetches the cached path string directly from directory_paths without entry lookup.
	pub async fn get_directory_path<C: ConnectionTrait>(
		db: &C,
		directory_id: i32,
	) -> Result<String, DbErr> {
		DirectoryPaths::find_by_id(directory_id)
			.one(db)
			.await?
			.map(|dp| dp.path)
			.ok_or_else(|| {
				DbErr::RecordNotFound(format!(
					"Directory path not found for entry {}",
					directory_id
				))
			})
	}

	/// Constructs the path string for a new directory by joining its parent's path with its name.
	///
	/// Used during indexing to populate the directory_paths table for newly discovered directories.
	pub async fn build_directory_path<C: ConnectionTrait>(
		db: &C,
		parent_id: Option<i32>,
		name: &str,
	) -> Result<String, DbErr> {
		if let Some(parent_id) = parent_id {
			let parent_path = Self::get_directory_path(db, parent_id).await?;
			Ok(crate::domain::addressing::join_entry_path(
				&parent_path,
				name,
			))
		} else {
			Ok(name.to_string())
		}
	}

	/// Where each entry is, for every query and event that names one.
	///
	/// The device comes from the volume that holds the entry, and an entry of a cloud volume
	/// gets its cloud address. A file of another computer, or of a drive, is then never taken
	/// for the local file at the same path. An entry whose folder has no stored path is missing
	/// from the result. `this_device` is the one that asks, see `Library::this_device`.
	///
	/// Events call this for a thousand entries at a time, so the folders and the devices are
	/// read in batches: the number of queries grows by one or two per 900 folders, and not
	/// with the entries.
	pub async fn wing_paths<'a, C: ConnectionTrait>(
		db: &C,
		this_device: Uuid,
		entries: impl IntoIterator<Item = &'a entry::Model>,
	) -> Result<HashMap<i32, WingPath>, DbErr> {
		let places = entries.into_iter().map(|entry| Place {
			parent: entry.parent_id,
			volume: entry.volume_id,
			..Place::new(
				entry.id,
				entry.kind,
				&entry.name,
				entry.extension.as_deref(),
			)
		});
		Self::locate(db, this_device, places.collect()).await
	}

	/// [`wing_paths`](Self::wing_paths) for the rows of a query that selects the columns
	/// `entry_id`, `entry_kind`, `entry_name`, `entry_extension`, `entry_parent_id` and
	/// `entry_volume_id`.
	pub async fn wing_paths_of_rows<C: ConnectionTrait>(
		db: &C,
		this_device: Uuid,
		rows: &[sea_orm::QueryResult],
	) -> Result<HashMap<i32, WingPath>, DbErr> {
		let places = rows.iter().map(|row| {
			let name: String = row.try_get("", "entry_name")?;
			let extension: Option<String> = row.try_get("", "entry_extension")?;
			Ok(Place {
				parent: row.try_get("", "entry_parent_id")?,
				volume: row.try_get("", "entry_volume_id")?,
				..Place::new(
					row.try_get("", "entry_id")?,
					row.try_get("", "entry_kind")?,
					&name,
					extension.as_deref(),
				)
			})
		});
		Self::locate(db, this_device, places.collect::<Result<_, DbErr>>()?).await
	}

	async fn locate<C: ConnectionTrait>(
		db: &C,
		this_device: Uuid,
		places: Vec<Place>,
	) -> Result<HashMap<i32, WingPath>, DbErr> {
		if places.is_empty() {
			return Ok(HashMap::new());
		}

		let mut folders: Vec<i32> = places
			.iter()
			.flat_map(|place| [place.folder.then_some(place.id), place.parent])
			.flatten()
			.collect();
		folders.sort_unstable();
		folders.dedup();
		let mut stored: HashMap<i32, String> = HashMap::with_capacity(folders.len());
		for chunk in folders.chunks(ID_CHUNK) {
			let rows = DirectoryPaths::find()
				.filter(directory_paths::Column::EntryId.is_in(chunk.iter().copied()))
				.all(db)
				.await?;
			stored.extend(rows.into_iter().map(|row| (row.entry_id, row.path)));
		}

		let devices = Devices::load(db, this_device).await?;
		let owners = devices
			.owners(db, places.iter().map(|place| (place.id, place.volume)))
			.await?;

		let mut paths = HashMap::with_capacity(places.len());
		for place in places {
			let own = place.folder.then(|| stored.get(&place.id).cloned());
			let Some(path) = own.flatten().or_else(|| {
				let folder = stored.get(&place.parent?)?;
				Some(join_entry_path(folder, &place.name))
			}) else {
				continue;
			};
			let device = devices.name(owners.get(&place.id).copied());
			paths.insert(place.id, WingPath::from_stored_location(&device, &path));
		}
		Ok(paths)
	}

	/// Finds the indexed folder at `path` on the device, or the cloud volume, that it names.
	/// `this_device` is the one that asks, see `Library::this_device`.
	///
	/// Two devices can have a folder at the same path, so the text alone does not say which
	/// one is meant. It is all there is when no device has the name, as in a tab from before a
	/// rename; the folder of this device is then the first guess.
	///
	/// A folder that nothing ties to a device, as after its volume was removed, answers to each
	/// of them. It would otherwise be in the index and in no listing.
	pub async fn find_folder<C: ConnectionTrait>(
		db: &C,
		this_device: Uuid,
		path: &WingPath,
	) -> Result<Option<IndexedFolder>, DbErr> {
		let forms = path.stored_forms();
		if forms.is_empty() {
			return Ok(None);
		}
		let rows: Vec<(i32, String, Option<i32>)> = DirectoryPaths::find()
			.select_only()
			.column(directory_paths::Column::EntryId)
			.column(directory_paths::Column::Path)
			.column(entry::Column::VolumeId)
			.join(JoinType::InnerJoin, directory_paths::Relation::Entry.def())
			.filter(directory_paths::Column::Path.is_in(forms))
			.order_by_asc(directory_paths::Column::EntryId)
			.into_tuple()
			.all(db)
			.await?;
		if rows.is_empty() {
			return Ok(None);
		}

		let devices = Devices::load(db, this_device).await?;
		let owners = devices
			.owners(db, rows.iter().map(|(id, _, volume)| (*id, *volume)))
			.await?;
		let owner = |id: &i32| owners.get(id).copied();
		let wanted = path.device_slug().and_then(|slug| devices.find(slug));
		let row = match wanted {
			Some(_) => rows
				.iter()
				.find(|(id, ..)| owner(id) == wanted)
				.or_else(|| rows.iter().find(|(id, ..)| owner(id).is_none())),
			// A cloud address names no device, and each device that connects the account
			// indexes it for itself.
			None => rows
				.iter()
				.find(|(id, ..)| owner(id) == Some(devices.current))
				.or(rows.first()),
		};
		Ok(row.map(|(entry_id, path, _)| IndexedFolder {
			entry_id: *entry_id,
			device: devices.name(owner(entry_id).or(wanted)),
			path: path.clone(),
		}))
	}

	/// The device of this library that a slug in a path names, by any of its names.
	pub(crate) async fn find_device<C: ConnectionTrait>(
		db: &C,
		this_device: Uuid,
		slug: &str,
	) -> Result<Option<Uuid>, DbErr> {
		Ok(Devices::load(db, this_device).await?.find(slug))
	}

	/// Rewrites the stored path of a moved directory and of every directory below it.
	///
	/// Only this tree changes. Other devices, and other libraries' copies of the same
	/// folder, can hold equal paths, so matching by path text alone would move them too.
	/// Call it once the closure rows inside the moved tree are in place.
	pub async fn move_directory_path<C: ConnectionTrait>(
		db: &C,
		moved_directory_id: i32,
		old_path: &str,
		new_path: &str,
	) -> Result<u64, DbErr> {
		let result = db
			.execute_raw(Statement::from_sql_and_values(
				db.get_database_backend(),
				r#"
				UPDATE directory_paths
				SET path = ?1 || substr(path, length(?2) + 1)
				WHERE (entry_id = ?3
				    OR entry_id IN (SELECT descendant_id FROM entry_closure WHERE ancestor_id = ?3))
				  AND substr(path, 1, length(?2)) = ?2
				"#,
				vec![new_path.into(), old_path.into(), moved_directory_id.into()],
			))
			.await?;

		Ok(result.rows_affected())
	}

	/// Reads `path` as an address when it is one, and as a path of this device otherwise.
	///
	/// For operations that take a path. Lists show a location as `local://<device>/<path>`, and
	/// people hand that back.
	pub async fn address<C: ConnectionTrait>(db: &C, path: &Path) -> Result<WingPath, DbErr> {
		let parsed = path
			.to_str()
			.filter(|path| path.contains("://"))
			.and_then(|path| WingPath::from_uri(path).ok());
		Ok(match parsed {
			Some(WingPath::Physical { device_slug, path })
				if Self::is_slug_of_this_device(db, &device_slug).await? =>
			{
				WingPath::local(path)
			}
			Some(address) => address,
			None => WingPath::local(path),
		})
	}

	/// The path on this device that `path` names, or the reason why there is none.
	pub async fn local_path<C: ConnectionTrait>(db: &C, path: &Path) -> Result<PathBuf, String> {
		let address = Self::address(db, path).await.map_err(|e| e.to_string())?;
		let local = address.as_local_path().map(Path::to_path_buf);
		local.ok_or_else(|| format!("{address} is not on this device"))
	}

	/// Whether `slug` means this device in the library of `db`.
	///
	/// A library can know this device by a slug of its own, when another member already had the
	/// same one. `WingPath::is_local` has no library to ask, so it does not know that slug.
	pub async fn is_slug_of_this_device<C: ConnectionTrait>(
		db: &C,
		slug: &str,
	) -> Result<bool, DbErr> {
		if WingPath::physical(slug.to_string(), "").is_local() {
			return Ok(true);
		}
		let named_so = device::Entity::find()
			.filter(device::Column::Uuid.eq(crate::device::get_current_device_id()))
			.filter(device::Column::Slug.eq(slug))
			.count(db)
			.await?;
		Ok(named_so > 0)
	}

	/// Resolve an WingPath to its entry in the database (reverse lookup)
	/// Returns the entry with full metadata (size, file_count, aggregate_size, etc.)
	/// `this_device` is the one that asks, see `Library::this_device`.
	pub async fn resolve_to_entry<C: ConnectionTrait>(
		db: &C,
		this_device: Uuid,
		path: &WingPath,
	) -> Result<Option<entry::Model>, DbErr> {
		match path {
			WingPath::Physical {
				device_slug,
				path: local_path,
			} => {
				// The `local` placeholder and the device UUID name this device too
				let named = if path.is_local() {
					Condition::all().add(device::Column::Uuid.eq(this_device))
				} else {
					Condition::any()
						.add(device::Column::Slug.eq(device_slug.as_str()))
						.add_option(
							Uuid::parse_str(device_slug)
								.ok()
								.map(|id| device::Column::Uuid.eq(id)),
						)
				};
				let device = device::Entity::find().filter(named).one(db).await?;
				match device {
					Some(device) => Self::resolve_physical_to_entry(db, &device, local_path).await,
					None => Ok(None),
				}
			}
			WingPath::Cloud { .. } => {
				// TODO: Implement cloud path resolution
				Ok(None)
			}
			WingPath::Content { content_id } => {
				// Query by content_id
				entry::Entity::find()
					.filter(entry::Column::ContentId.eq(*content_id))
					.one(db)
					.await
			}
			WingPath::Sidecar { .. } => {
				// Sidecars don't have entries
				Ok(None)
			}
		}
	}

	/// Resolve a Physical path on `device` to its entry
	async fn resolve_physical_to_entry<C: ConnectionTrait>(
		db: &C,
		device: &device::Model,
		path: &PathBuf,
	) -> Result<Option<entry::Model>, DbErr> {
		// Every location of the device, including those whose volume is not
		// resolved yet (`volume_id` is NULL until the first index)
		let locations = location::Entity::find()
			.filter(location::Column::DeviceId.eq(device.id))
			.all(db)
			.await?;

		// Comparing components keeps a location `/loc` from claiming paths under
		// `/loc2`. The innermost location goes first: an outer one that excludes its
		// folder does not reach the entries below it.
		let mut roots = Vec::new();
		for location in locations {
			let Some(entry_id) = location.entry_id else {
				continue;
			};
			let root = Self::get_full_path(db, entry_id).await?;
			if path.starts_with(&root) {
				roots.push((root.components().count(), entry_id, root));
			}
		}
		roots.sort_by_key(|(depth, ..)| std::cmp::Reverse(*depth));

		for (_, entry_id, root) in roots {
			if path == &root {
				return entry::Entity::find_by_id(entry_id).one(db).await;
			}
			if let Some(entry) = Self::find_entry_by_path(db, entry_id, path, &root).await? {
				return Ok(Some(entry));
			}
		}

		Ok(None)
	}

	/// Find an entry by traversing from a parent directory
	async fn find_entry_by_path<C: ConnectionTrait>(
		db: &C,
		parent_entry_id: i32,
		target_path: &Path,
		parent_path: &Path,
	) -> Result<Option<entry::Model>, DbErr> {
		// Get relative path
		let relative_path = match target_path.strip_prefix(parent_path) {
			Ok(rel) => rel,
			Err(_) => return Ok(None),
		};

		let components: Vec<&str> = relative_path
			.components()
			.filter_map(|c| c.as_os_str().to_str())
			.collect();

		if components.is_empty() {
			return Ok(None);
		}

		// Traverse hierarchy
		let mut current_parent_id = Some(parent_entry_id);
		let component_count = components.len();

		for (index, component) in components.iter().enumerate() {
			let Some(parent_id) = current_parent_id else {
				return Ok(None);
			};

			// Directories keep their full name; files store the stem and the
			// lowercase extension. Either form can match, so a folder `v1.2` is
			// found and a folder `notes` is not confused with `notes.txt`.
			let mut child = None;
			for spaces in [None, Some('\u{202f}'), Some('\u{00a0}')] {
				// The database may hold names with Unicode spaces
				let candidate = match spaces {
					Some(space) if component.contains(' ') => {
						component.replace(' ', space.encode_utf8(&mut [0; 4]))
					}
					Some(_) => continue,
					None => String::from(*component),
				};
				child = entry::Entity::find()
					.filter(entry::Column::ParentId.eq(parent_id))
					.filter(component_condition(&candidate))
					.one(db)
					.await?;
				if child.is_some() {
					break;
				}
			}

			match child {
				Some(c) => {
					current_parent_id = Some(c.id);
					// If this is the last component, return the entry
					if index == component_count - 1 {
						return Ok(Some(c));
					}
				}
				None => return Ok(None),
			}
		}

		Ok(None)
	}
}

/// Matches an entry named `component`: a directory or extensionless entry with
/// that full name, or a file whose stem and extension make it up.
fn component_condition(component: &str) -> Condition {
	let whole = Condition::all()
		.add(entry::Column::Name.eq(component))
		.add(entry::Column::Extension.is_null());
	let path = Path::new(component);
	match (
		path.file_stem().and_then(|stem| stem.to_str()),
		path.extension().and_then(|ext| ext.to_str()),
	) {
		(Some(stem), Some(extension)) => Condition::any().add(whole).add(
			Condition::all()
				.add(entry::Column::Name.eq(stem))
				.add(entry::extension_lookup(extension)),
		),
		_ => whole,
	}
}
