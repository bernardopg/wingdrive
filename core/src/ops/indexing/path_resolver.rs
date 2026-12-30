//! # Path Resolution via directory_paths Cache
//!
//! Resolves full filesystem paths for entries without walking parent_id chains. The directory_paths
//! table caches absolute paths for all directories, making lookups O(1) instead of O(depth). Files
//! are resolved by joining their parent's cached path with the filename. This table is updated during
//! indexing and move operations to keep paths in sync with the entry hierarchy.

use std::path::{Path, PathBuf};

use sea_orm::{prelude::*, Condition, ConnectionTrait, QuerySelect, Statement};

use crate::{
	domain::addressing::WingPath,
	infra::db::entities::{
		device, directory_paths, entry, location, volume, DirectoryPaths, Entry,
	},
	location::nesting,
};

pub struct PathResolver;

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

	/// Resolves paths for multiple entries in batched queries to minimize database round-trips.
	pub async fn get_paths_batch<C: ConnectionTrait>(
		db: &C,
		entry_ids: Vec<i32>,
	) -> Result<Vec<(i32, PathBuf)>, DbErr> {
		let mut entries: Vec<entry::Model> = Vec::new();
		let chunk_size: usize = 900;
		for chunk in entry_ids.chunks(chunk_size) {
			let mut batch = Entry::find()
				.filter(entry::Column::Id.is_in(chunk.to_vec()))
				.all(db)
				.await?;
			entries.append(&mut batch);
		}

		let mut results = Vec::with_capacity(entries.len());

		let mut directory_ids = Vec::new();
		let mut file_entries = Vec::new();

		for entry in entries {
			match entry.entry_kind() {
				crate::infra::db::entities::entry::EntryKind::Directory => {
					directory_ids.push(entry.id);
				}
				_ => {
					file_entries.push(entry);
				}
			}
		}

		if !directory_ids.is_empty() {
			let mut dir_paths: Vec<directory_paths::Model> = Vec::new();
			for chunk in directory_ids.chunks(chunk_size) {
				let mut batch = DirectoryPaths::find()
					.filter(directory_paths::Column::EntryId.is_in(chunk.to_vec()))
					.all(db)
					.await?;
				dir_paths.append(&mut batch);
			}

			for dir_path in dir_paths {
				results.push((dir_path.entry_id, PathBuf::from(dir_path.path)));
			}
		}

		if !file_entries.is_empty() {
			let parent_ids: Vec<i32> = file_entries.iter().filter_map(|e| e.parent_id).collect();

			let mut parent_paths: Vec<directory_paths::Model> = Vec::new();
			for chunk in parent_ids.chunks(chunk_size) {
				let mut batch = DirectoryPaths::find()
					.filter(directory_paths::Column::EntryId.is_in(chunk.to_vec()))
					.all(db)
					.await?;
				parent_paths.append(&mut batch);
			}

			let parent_map: std::collections::HashMap<i32, String> = parent_paths
				.into_iter()
				.map(|dp| (dp.entry_id, dp.path))
				.collect();

			for file_entry in file_entries {
				let path = if let Some(parent_id) = file_entry.parent_id {
					if let Some(parent_path) = parent_map.get(&parent_id) {
						PathBuf::from(parent_path).join(&file_entry.name)
					} else {
						PathBuf::from(&file_entry.name)
					}
				} else {
					PathBuf::from(&file_entry.name)
				};
				results.push((file_entry.id, path));
			}
		}

		Ok(results)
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

	/// The device of this library that the slug in a path names.
	pub(crate) async fn find_device<C: ConnectionTrait>(
		db: &C,
		slug: &str,
	) -> Result<Option<device::Model>, DbErr> {
		// The `local` placeholder and the device UUID name this device too
		let named = match WingPath::physical(slug.to_string(), "").is_local() {
			true => device::Column::Uuid.eq(crate::device::get_current_device_id()),
			false => device::Column::Slug.eq(slug),
		};
		device::Entity::find().filter(named).one(db).await
	}

	/// The indexed folder at `path`, on the device that it names.
	///
	/// Two devices can have the same path, so that device has the folder or nobody has. The path
	/// of a cloud volume names no device, and a tab from before a rename names one that the library
	/// no longer knows. Then the path is all there is to go by.
	pub(crate) async fn find_folder<C: ConnectionTrait>(
		db: &C,
		path: &WingPath,
	) -> Result<Option<directory_paths::Model>, DbErr> {
		let (text, device) = match path {
			WingPath::Physical { device_slug, path } => (
				path.to_string_lossy().into_owned(),
				Self::find_device(db, device_slug).await?,
			),
			WingPath::Cloud { path, .. } => (path.clone(), None),
			WingPath::Content { .. } | WingPath::Sidecar { .. } => return Ok(None),
		};
		let folders = DirectoryPaths::at(&text);
		let Some(device) = device else {
			return folders.one(db).await;
		};
		if let Some(folder) = nesting::folder_entry(db, device.id, &text).await? {
			return DirectoryPaths::find_by_id(folder.id).one(db).await;
		}
		// No location has a folder that waits for more word from its owner, but it has a volume.
		folders
			.filter(entry::Column::VolumeId.in_subquery(volume::Entity::ids_of(device.uuid)))
			.one(db)
			.await
	}

	/// Resolve an WingPath to its entry in the database (reverse lookup)
	/// Returns the entry with full metadata (size, file_count, aggregate_size, etc.)
	pub async fn resolve_to_entry<C: ConnectionTrait>(
		db: &C,
		path: &WingPath,
	) -> Result<Option<entry::Model>, DbErr> {
		match path {
			WingPath::Physical {
				device_slug,
				path: local_path,
			} => match Self::find_device(db, device_slug).await? {
				Some(device) => Self::resolve_physical_to_entry(db, &device, local_path).await,
				None => Ok(None),
			},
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
