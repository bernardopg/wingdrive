//! Memory-efficient index for browsing paths outside managed locations.
//!
//! Ephemeral indexing lets users navigate unmanaged directories (network shares,
//! external drives) without adding them as permanent locations. Instead of writing
//! to the database, entries live in this memory-only structure until the session
//! ends or the path is promoted to a managed location.
//!
//! Memory usage is ~50 bytes per entry vs ~200 bytes with a naive `HashMap<PathBuf, Entry>`
//! approach. The optimization comes from:
//! - **NodeArena:** Contiguous slab allocation with pointer-sized entry IDs
//! - **NameCache:** String interning (one copy of "index.js" for thousands of node_modules files)
//! - **NameRegistry:** Trie-based prefix search without full-text indexing overhead
//!
//! Multiple directory trees can coexist in the same index (e.g., browsing both
//! `/mnt/nas` and `/media/usb` simultaneously), sharing the string interning pool
//! for maximum deduplication.

use crate::domain::ContentKind;
use crate::filetype::FileTypeRegistry;
use crate::ops::indexing::database_storage::{is_hidden_path, EntryMetadata};
use crate::ops::indexing::state::{EntryKind, IndexerStats};

use super::types::{FileNode, FileType, MaybeEntryId, NameRef, NodeState, PackedMetadata};
use super::{EntryId, NameCache, NameRegistry, NodeArena};

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};
use uuid::Uuid;

/// Memory-efficient index for browsing unmanaged paths.
pub struct EphemeralIndex {
	arena: NodeArena,
	cache: Arc<NameCache>,
	registry: NameRegistry,
	path_index: HashMap<PathBuf, EntryId>,
	id_to_path: HashMap<EntryId, PathBuf>,
	entry_uuids: HashMap<EntryId, Uuid>,
	// Scan-time UUIDs remain shared for snapshots and legacy promotion. Reads
	// use library-scoped identities so overlapping libraries never overwrite
	// each other's UUIDs for the same physical entry.
	entry_uuids_by_library: HashMap<Uuid, HashMap<EntryId, Uuid>>,
	persistent_uuids_by_library: HashMap<Uuid, std::collections::HashSet<EntryId>>,
	unscoped_owners: HashMap<EntryId, Uuid>,
	content_kinds: HashMap<EntryId, ContentKind>,
	created_at: Instant,
	last_accessed: Instant,
	pub stats: IndexerStats,
}

/// Detailed memory breakdown by component
#[derive(Debug, Clone)]
pub struct MemoryBreakdown {
	pub arena: usize,
	pub cache: usize,
	pub registry: usize,
	pub path_index_overhead: usize,
	pub path_index_entries: usize,
	pub id_to_path_overhead: usize,
	pub id_to_path_entries: usize,
	pub entry_uuids_overhead: usize,
	pub entry_uuids_entries: usize,
	pub content_kinds_overhead: usize,
	pub content_kinds_entries: usize,
}

impl MemoryBreakdown {
	pub fn total(&self) -> usize {
		self.arena
			+ self.cache
			+ self.registry
			+ self.path_index_overhead
			+ self.path_index_entries
			+ self.id_to_path_overhead
			+ self.id_to_path_entries
			+ self.entry_uuids_overhead
			+ self.entry_uuids_entries
			+ self.content_kinds_overhead
			+ self.content_kinds_entries
	}

	pub fn path_index_total(&self) -> usize {
		self.path_index_overhead + self.path_index_entries
	}

	pub fn id_to_path_total(&self) -> usize {
		self.id_to_path_overhead + self.id_to_path_entries
	}

	pub fn entry_uuids_total(&self) -> usize {
		self.entry_uuids_overhead + self.entry_uuids_entries
	}

	pub fn content_kinds_total(&self) -> usize {
		self.content_kinds_overhead + self.content_kinds_entries
	}
}

impl std::fmt::Debug for EphemeralIndex {
	fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		f.debug_struct("EphemeralIndex")
			.field("entry_count", &self.arena.len())
			.field("interned_names", &self.cache.len())
			.field("path_count", &self.path_index.len())
			.finish()
	}
}

impl EphemeralIndex {
	pub fn new() -> std::io::Result<Self> {
		let cache = Arc::new(NameCache::new());
		let arena = NodeArena::new()?;
		let registry = NameRegistry::new();

		let now = Instant::now();

		Ok(Self {
			arena,
			cache,
			registry,
			path_index: HashMap::new(),
			id_to_path: HashMap::new(),
			entry_uuids: HashMap::new(),
			entry_uuids_by_library: HashMap::new(),
			persistent_uuids_by_library: HashMap::new(),
			unscoped_owners: HashMap::new(),
			content_kinds: HashMap::new(),
			created_at: now,
			last_accessed: now,
			stats: IndexerStats::default(),
		})
	}

	/// Ensures a directory exists, creating all missing ancestors recursively.
	///
	/// This method guarantees that `list_directory()` works immediately after
	/// `add_entry()` without a separate tree-building pass. Parent directories
	/// are created from root to leaf, so the full ancestor chain exists before
	/// any child is added.
	pub fn ensure_directory(&mut self, path: &Path) -> std::io::Result<EntryId> {
		if let Some(&id) = self.path_index.get(path) {
			return Ok(id);
		}

		let parent_id = if let Some(parent_path) = path.parent() {
			if parent_path.as_os_str().is_empty() {
				None
			} else {
				Some(self.ensure_directory(parent_path)?)
			}
		} else {
			None
		};

		let name = self.cache.intern(
			path.file_name()
				.map(|s| s.to_string_lossy())
				.as_deref()
				.unwrap_or(&path.to_string_lossy()),
		);

		let parent_ref = parent_id
			.map(MaybeEntryId::some)
			.unwrap_or(MaybeEntryId::NONE);
		let meta = PackedMetadata::new(NodeState::Accessible, FileType::Directory, 0);
		let node = FileNode::new(NameRef::new(name, parent_ref), meta);

		let id = self.arena.insert(node)?;

		// Add to parent's children
		if let Some(parent_id) = parent_id {
			if let Some(parent) = self.arena.get_mut(parent_id) {
				parent.add_child(id);
			}
		}

		self.path_index.insert(path.to_path_buf(), id);
		self.id_to_path.insert(id, path.to_path_buf());
		self.registry.insert(name, id);

		Ok(id)
	}

	/// Adds an entry to the index, returning its content kind if successful.
	///
	/// Content kind is identified by file extension (no I/O needed), which is
	/// sufficient for ephemeral browsing where speed is critical. Returns Ok(None)
	/// if the entry already exists (prevents duplicate entries when re-indexing
	/// a directory).
	pub fn add_entry(
		&mut self,
		path: PathBuf,
		uuid: Uuid,
		metadata: EntryMetadata,
	) -> std::io::Result<Option<ContentKind>> {
		self.add_entry_with_registry(path, Some(uuid), metadata, FileTypeRegistry::builtin())
	}

	fn add_entry_with_registry(
		&mut self,
		path: PathBuf,
		uuid: Option<Uuid>,
		metadata: EntryMetadata,
		registry: &FileTypeRegistry,
	) -> std::io::Result<Option<ContentKind>> {
		if self.path_index.contains_key(&path) {
			tracing::trace!("Skipping duplicate entry: {}", path.display());
			return Ok(None);
		}

		// Ensure parent directories exist before adding this entry, building the ancestor
		// chain from root to leaf. The &mut borrow happens before name interning to avoid
		// holding the cache lock while recursing.
		let parent_id = if let Some(parent_path) = path.parent() {
			if parent_path.as_os_str().is_empty() {
				None
			} else if let Some(&existing_id) = self.path_index.get(parent_path) {
				Some(existing_id)
			} else {
				Some(self.ensure_directory(parent_path)?)
			}
		} else {
			None
		};

		let name = self.cache.intern(
			path.file_name()
				.map(|s| s.to_string_lossy())
				.as_deref()
				.unwrap_or("unknown"),
		);

		let file_type = FileType::from(metadata.kind);

		let meta = PackedMetadata::new(NodeState::Accessible, file_type, metadata.size)
			.with_times(metadata.modified, metadata.created);

		let parent_ref = parent_id
			.map(MaybeEntryId::some)
			.unwrap_or(MaybeEntryId::NONE);
		let node = FileNode::new(NameRef::new(name, parent_ref), meta);

		let id = self.arena.insert(node)?;

		// Add to parent's children
		if let Some(parent_id) = parent_id {
			if let Some(parent) = self.arena.get_mut(parent_id) {
				parent.add_child(id);
			}
		}

		let content_kind = if metadata.kind == EntryKind::File {
			registry.identify_by_extension(&path)
		} else if metadata.kind == EntryKind::Directory {
			ContentKind::Unknown
		} else {
			ContentKind::Unknown
		};

		self.path_index.insert(path.clone(), id);
		self.id_to_path.insert(id, path.clone());
		self.registry.insert(name, id);

		// Only store UUID if provided (volume indexing passes None to skip UUID generation)
		if let Some(uuid) = uuid {
			self.entry_uuids.insert(id, uuid);
		}

		self.content_kinds.insert(id, content_kind);

		self.last_accessed = Instant::now();
		Ok(Some(content_kind))
	}

	/// Add multiple entries in a batch (faster than individual add_entry calls)
	///
	/// Acquires write lock once for the entire batch instead of per-entry.
	pub fn add_entries_batch(
		&mut self,
		entries: Vec<(PathBuf, Option<Uuid>, EntryMetadata)>,
	) -> std::io::Result<Vec<Option<ContentKind>>> {
		let mut results = Vec::with_capacity(entries.len());

		for (path, uuid, metadata) in entries {
			let result =
				self.add_entry_with_registry(path, uuid, metadata, FileTypeRegistry::builtin())?;
			results.push(result);
		}

		Ok(results)
	}

	/// Resolve a path to its arena id, retrying with the canonical path.
	///
	/// A volume walk stores real paths (macOS `/System/Volumes/Data/Users/...`)
	/// while the Explorer may ask through a symlink (`/Users/...`). The raw
	/// lookup stays first so stored paths never pay for a `canonicalize` syscall.
	fn resolve_entry_id(&self, path: &Path) -> Option<EntryId> {
		if let Some(&id) = self.path_index.get(path) {
			return Some(id);
		}
		let canonical = path.canonicalize().ok()?;
		self.path_index.get(&canonical).copied()
	}

	pub fn get_entry(&mut self, path: &PathBuf) -> Option<EntryMetadata> {
		let id = self.resolve_entry_id(path)?;
		let node = self.arena.get(id)?;

		self.last_accessed = Instant::now();

		Some(EntryMetadata {
			path: path.clone(),
			kind: EntryKind::from(node.meta.file_type()),
			size: node.meta.size(),
			modified: node.meta.mtime_as_system_time(),
			accessed: None,
			created: node.meta.ctime_as_system_time(),
			inode: None,
			permissions: None,
			is_hidden: is_hidden_path(path),
		})
	}

	/// Get entry reference for read-only access (doesn't update last_accessed)
	pub fn get_entry_ref(&self, path: &PathBuf) -> Option<EntryMetadata> {
		let id = self.resolve_entry_id(path)?;
		let node = self.arena.get(id)?;

		Some(EntryMetadata {
			path: path.clone(),
			kind: EntryKind::from(node.meta.file_type()),
			size: node.meta.size(),
			modified: node.meta.mtime_as_system_time(),
			accessed: None,
			created: node.meta.ctime_as_system_time(),
			inode: None,
			permissions: None,
			is_hidden: is_hidden_path(path),
		})
	}

	pub fn get_entry_uuid(&self, path: &PathBuf) -> Option<Uuid> {
		let entry_id = self.resolve_entry_id(path)?;
		self.entry_uuids.get(&entry_id).copied()
	}

	fn forget_uuid(&mut self, id: EntryId) {
		self.entry_uuids.remove(&id);
		self.unscoped_owners.remove(&id);
		for uuids in self.entry_uuids_by_library.values_mut() {
			uuids.remove(&id);
		}
		for ids in self.persistent_uuids_by_library.values_mut() {
			ids.remove(&id);
		}
	}

	/// Get or assign a UUID for the given path (lazy generation).
	///
	/// Returns cached UUID if exists, otherwise generates a new random UUID
	/// and caches it. UUIDs are random (v4) for global uniqueness across devices,
	/// avoiding collisions when syncing ephemeral indexes that are later upgraded
	/// to persistent indexes.
	pub fn get_or_assign_uuid(&mut self, path: &PathBuf) -> Uuid {
		// Look up EntryId for this path
		let entry_id = match self.resolve_entry_id(path) {
			Some(id) => id,
			None => return Uuid::new_v4(), // Path not found, return random UUID
		};

		// Check if UUID already exists for this EntryId
		if let Some(&uuid) = self.entry_uuids.get(&entry_id) {
			return uuid;
		}

		// Generate and cache new UUID
		let uuid = Uuid::new_v4();
		self.entry_uuids.insert(entry_id, uuid);
		uuid
	}

	/// Return the UUID for this library without falling back to another library's identity.
	pub fn get_entry_uuid_scoped(&self, library_id: Uuid, path: &Path) -> Option<Uuid> {
		let id = *self.path_index.get(path)?;
		self.entry_uuids_by_library
			.get(&library_id)
			.and_then(|uuids| uuids.get(&id).copied())
			.or_else(|| {
				if self.unscoped_owners.get(&id) == Some(&library_id) {
					self.entry_uuids.get(&id).copied()
				} else {
					None
				}
			})
	}

	/// Assign a temporary identity only to the requesting library.
	pub fn get_or_assign_uuid_scoped(&mut self, library_id: Uuid, path: &PathBuf) -> Uuid {
		let Some(&id) = self.path_index.get(path) else {
			return Uuid::new_v4();
		};
		if let Some(&uuid) = self
			.entry_uuids_by_library
			.get(&library_id)
			.and_then(|m| m.get(&id))
		{
			return uuid;
		}
		// The first library inherits the scan UUID so promotion remains stable.
		// Other libraries get their own temporary identity for the same path.
		let uuid = if self
			.unscoped_owners
			.get(&id)
			.is_none_or(|owner| *owner == library_id)
		{
			self.unscoped_owners.insert(id, library_id);
			*self.entry_uuids.entry(id).or_insert_with(Uuid::new_v4)
		} else {
			Uuid::new_v4()
		};
		self.entry_uuids_by_library
			.entry(library_id)
			.or_default()
			.insert(id, uuid);
		uuid
	}

	/// Store a resolved persistent identity for this library only.
	pub fn set_entry_uuid_scoped(&mut self, library_id: Uuid, path: &Path, uuid: Uuid) {
		if let Some(&id) = self.path_index.get(path) {
			self.entry_uuids_by_library
				.entry(library_id)
				.or_default()
				.insert(id, uuid);
			self.persistent_uuids_by_library
				.entry(library_id)
				.or_default()
				.insert(id);
		}
	}

	/// Resolve a library's persisted identity for one path, if already cached.
	pub fn overlay_uuid(&self, library_id: Uuid, path: &Path) -> Option<Uuid> {
		let id = self.path_index.get(path)?;
		if !self
			.persistent_uuids_by_library
			.get(&library_id)?
			.contains(id)
		{
			return None;
		}
		self.entry_uuids_by_library
			.get(&library_id)?
			.get(id)
			.copied()
	}

	/// Add persistent identities without discarding those for other scanned roots.
	pub fn set_uuid_overlay(&mut self, library_id: Uuid, uuids: HashMap<PathBuf, Uuid>) {
		for (path, uuid) in uuids {
			self.set_entry_uuid_scoped(library_id, &path, uuid);
		}
	}

	pub fn overlay_uuid_count(&self, library_id: Uuid) -> usize {
		self.persistent_uuids_by_library
			.get(&library_id)
			.map_or(0, std::collections::HashSet::len)
	}

	/// Reconcile a scanned root without changing any other library's UUIDs.
	pub fn reconcile_with_persistent(
		&mut self,
		library_id: Uuid,
		root: &Path,
		overlay: &HashMap<PathBuf, Uuid>,
	) -> super::reconcile::ReconcileResult {
		use super::reconcile::ReconcileResult;
		let mut result = ReconcileResult::default();
		for (path, &persistent_uuid) in overlay {
			let Some(&id) = self.path_index.get(path) else {
				continue;
			};
			result.stats.matched += 1;
			let existing = Some(self.get_or_assign_uuid_scoped(library_id, path));
			if existing == Some(persistent_uuid) {
				result.stats.already_consistent += 1;
			} else {
				self.entry_uuids_by_library
					.entry(library_id)
					.or_default()
					.insert(id, persistent_uuid);
				result.stats.uuid_changed += 1;
				result
					.changes
					.push((path.clone(), existing, persistent_uuid));
			}
			self.persistent_uuids_by_library
				.entry(library_id)
				.or_default()
				.insert(id);
		}
		// A previously persistent entry can become unmanaged without disappearing
		// from disk. Give it a fresh scoped v4 instead of leaking the stale UUID.
		let stale: Vec<_> = self
			.persistent_uuids_by_library
			.get(&library_id)
			.into_iter()
			.flat_map(|ids| ids.iter())
			.filter_map(|id| self.id_to_path.get(id).map(|path| (*id, path.clone())))
			.filter(|(_, path)| path.starts_with(root) && !overlay.contains_key(path))
			.collect();
		for (id, path) in stale {
			let old = self
				.entry_uuids_by_library
				.get(&library_id)
				.and_then(|m| m.get(&id))
				.copied();
			let uuid = Uuid::new_v4();
			self.entry_uuids_by_library
				.entry(library_id)
				.or_default()
				.insert(id, uuid);
			self.persistent_uuids_by_library
				.get_mut(&library_id)
				.unwrap()
				.remove(&id);
			result.stats.uuid_changed += 1;
			result.changes.push((path, old, uuid));
		}
		result.stats.orphans_detected = self
			.path_index
			.iter()
			.filter(|(path, id)| {
				path.starts_with(root)
					&& !overlay.contains_key(*path)
					&& (self.entry_uuids.contains_key(id)
						|| self
							.entry_uuids_by_library
							.get(&library_id)
							.is_some_and(|m| m.contains_key(id)))
			})
			.count();
		result
	}

	/// Look up a UUID within one library, including the shared scan UUID only
	/// while it has not been claimed by another library.
	pub fn get_path_by_uuid_scoped(&self, library_id: Uuid, uuid: Uuid) -> Option<PathBuf> {
		self.path_index.iter().find_map(|(path, &id)| {
			(self.get_entry_uuid_scoped(library_id, path) == Some(uuid))
				.then(|| self.id_to_path.get(&id).cloned())
				.flatten()
		})
	}

	/// Get the path for an entry by its UUID
	pub fn get_path_by_uuid(&self, uuid: Uuid) -> Option<PathBuf> {
		// Find the EntryId that has this UUID
		let entry_id = self
			.entry_uuids
			.iter()
			.find(|(_, &entry_uuid)| entry_uuid == uuid)
			.map(|(&id, _)| id)?;

		// Look up the path for this EntryId
		self.path_index
			.iter()
			.find(|(_, &id)| id == entry_id)
			.map(|(path, _)| path.clone())
	}

	pub fn get_content_kind(&self, path: &PathBuf) -> ContentKind {
		let entry_id = match self.path_index.get(path) {
			Some(&id) => id,
			None => return ContentKind::Unknown,
		};

		self.content_kinds
			.get(&entry_id)
			.copied()
			.unwrap_or(ContentKind::Unknown)
	}

	/// List a directory's children. Children carry the stored (real) paths
	/// even when `path` was given through a symlink.
	pub fn list_directory(&self, path: &Path) -> Option<Vec<PathBuf>> {
		let id = self.resolve_entry_id(path)?;
		let node = self.arena.get(id)?;

		Some(
			node.children
				.iter()
				.filter_map(|&child_id| self.reconstruct_path(child_id))
				.collect(),
		)
	}

	/// Clears entries before re-indexing, preserving explicitly browsed subdirectories.
	///
	/// Since ephemeral indexing is shallow, subdirectories that were explicitly
	/// navigated to (in `indexed_paths`) should be preserved as separate index
	/// branches. Unbrowsed subdirectories are refreshed with the parent.
	///
	/// Returns (cleared_count, deleted_browsed_dirs) where deleted_browsed_dirs
	/// contains paths that were in indexed_paths but no longer exist on disk.
	pub fn clear_directory_children(
		&mut self,
		dir_path: &Path,
		indexed_paths: &std::collections::HashSet<PathBuf>,
	) -> (usize, Vec<PathBuf>) {
		let dir_id = match self.path_index.get(dir_path) {
			Some(&id) => id,
			None => return (0, Vec::new()),
		};

		let dir_node = match self.arena.get(dir_id) {
			Some(node) => node,
			None => return (0, Vec::new()),
		};

		let mut deleted_browsed_dirs = Vec::new();

		// Collect children to remove
		let children_to_remove: Vec<(PathBuf, EntryId)> = dir_node
			.children
			.iter()
			.filter_map(|&child_id| {
				let child_node = self.arena.get(child_id)?;
				let child_path = self.reconstruct_path(child_id)?;

				// Preserve subdirectories that were browsed, or that lead to a browsed
				// path (`win10tg` above a browsed `win10tg/iso`), while they still exist
				let browsed: Vec<&PathBuf> = if child_node.is_directory() {
					indexed_paths
						.iter()
						.filter(|path| path.starts_with(&child_path))
						.collect()
				} else {
					Vec::new()
				};
				if !browsed.is_empty() {
					// Verify the directory still exists on the filesystem
					if std::fs::metadata(&child_path).is_ok() {
						return None; // Preserve - still exists and was browsed
					}
					// Directory was deleted - track for removal from indexed_paths
					tracing::debug!(
						"Removing deleted browsed directory: {}",
						child_path.display()
					);
					deleted_browsed_dirs.extend(browsed.into_iter().cloned());
				}

				// Remove everything else (files, unbrowsed directories, deleted directories)
				Some((child_path, child_id))
			})
			.collect();

		// Remove the children's descendants as well. A descendant left in
		// `path_index` after its parent is gone is skipped as a duplicate when
		// the parent is scanned again, so it never reappears in its listing.
		let mut cleared = 0;
		let mut pending: Vec<EntryId> = children_to_remove.iter().map(|(_, id)| *id).collect();
		while let Some(id) = pending.pop() {
			if let Some(node) = self.arena.get(id) {
				pending.extend(node.children.iter().copied());
			}
			if let Some(path) = self.id_to_path.remove(&id) {
				if self.path_index.get(&path) == Some(&id) {
					self.path_index.remove(&path);
				}
			}
			self.forget_uuid(id);
			self.content_kinds.remove(&id);
			cleared += 1;
		}

		// Update parent's children list
		if let Some(dir_node) = self.arena.get_mut(dir_id) {
			let removed_ids: std::collections::HashSet<_> =
				children_to_remove.iter().map(|(_, id)| id).collect();

			dir_node
				.children
				.retain(|child_id| !removed_ids.contains(child_id));
		}

		if cleared > 0 {
			tracing::debug!(
				"Cleared {} entries from {} (preserved browsed subdirs)",
				cleared,
				dir_path.display()
			);
		}

		(cleared, deleted_browsed_dirs)
	}

	/// Number of nodes the arena still holds for entries that were removed.
	pub fn dead_entries(&self) -> usize {
		self.arena.len().saturating_sub(self.path_index.len())
	}

	/// Compact the arena once removed entries outnumber the live ones.
	///
	/// The arena only appends. Removing an entry drops its path and UUID but
	/// keeps its node, its child list and its place in the name registry, so
	/// each rescan of a folder (a refresh, a path diff) left a full copy of
	/// the old tree behind and the daemon grew with every scan. Returns
	/// whether it compacted.
	pub fn compact_if_sparse(&mut self) -> std::io::Result<bool> {
		let dead = self.dead_entries();
		if dead < COMPACT_MIN_DEAD || dead <= self.path_index.len() {
			return Ok(false);
		}
		self.compact()?;
		Ok(true)
	}

	/// Copy the live nodes into a new arena and renumber every map.
	///
	/// The live nodes are the ones `path_index` points to. They keep their
	/// relative order, so parents still come before their children. Dropping
	/// the old arena frees the dead nodes' child lists.
	fn compact(&mut self) -> std::io::Result<()> {
		let mut live: Vec<EntryId> = self
			.path_index
			.values()
			.copied()
			.filter(|id| self.arena.get(*id).is_some())
			.collect();
		live.sort_unstable_by_key(|id| id.as_usize());
		live.dedup();
		let renumber: HashMap<EntryId, EntryId> = live
			.iter()
			.enumerate()
			.map(|(new, old)| (*old, EntryId::from_usize(new)))
			.collect();
		let renumbered = |id: &EntryId| renumber.get(id).copied();

		let mut arena = NodeArena::with_capacity(live.len())?;
		let mut registry = NameRegistry::new();
		for old in &live {
			let Some(node) = self.arena.get(*old) else {
				continue;
			};
			let name = node.name();
			let parent = node.name_ref.parent().and_then(|id| renumbered(&id));
			let mut copy = FileNode::new(NameRef::new(name, parent.into()), node.meta);
			copy.children = node.children.iter().filter_map(renumbered).collect();
			let id = arena.insert(copy)?;
			registry.insert(name, id);
		}

		self.path_index.retain(|_, id| match renumbered(id) {
			Some(new) => {
				*id = new;
				true
			}
			None => false,
		});
		self.id_to_path = renumber_keys(std::mem::take(&mut self.id_to_path), &renumber);
		self.entry_uuids = renumber_keys(std::mem::take(&mut self.entry_uuids), &renumber);
		self.unscoped_owners = renumber_keys(std::mem::take(&mut self.unscoped_owners), &renumber);
		self.content_kinds = renumber_keys(std::mem::take(&mut self.content_kinds), &renumber);
		for uuids in self.entry_uuids_by_library.values_mut() {
			*uuids = renumber_keys(std::mem::take(uuids), &renumber);
		}
		for ids in self.persistent_uuids_by_library.values_mut() {
			*ids = ids.iter().filter_map(renumbered).collect();
		}

		tracing::debug!(
			"Compacted ephemeral index from {} to {} nodes",
			self.arena.len(),
			arena.len()
		);
		self.arena = arena;
		self.registry = registry;
		Ok(())
	}

	fn reconstruct_path(&self, id: EntryId) -> Option<PathBuf> {
		self.id_to_path.get(&id).cloned()
	}

	pub fn find_by_name(&self, name: &str) -> Vec<PathBuf> {
		self.registry
			.get(name)
			.map(|ids| {
				ids.iter()
					.filter_map(|&id| self.reconstruct_path(id))
					.collect()
			})
			.unwrap_or_default()
	}

	pub fn find_by_prefix(&self, prefix: &str) -> Vec<PathBuf> {
		self.registry
			.find_prefix(prefix)
			.iter()
			.filter_map(|&id| self.reconstruct_path(id))
			.collect()
	}

	pub fn find_containing(&self, substring: &str) -> Vec<PathBuf> {
		self.registry
			.find_containing(substring)
			.iter()
			.filter_map(|&id| self.reconstruct_path(id))
			.collect()
	}

	pub fn age(&self) -> Duration {
		self.created_at.elapsed()
	}

	pub fn idle_time(&self) -> Duration {
		self.last_accessed.elapsed()
	}

	pub fn len(&self) -> usize {
		self.arena.len()
	}

	/// Files per content kind id, for kinds recognised from the extension.
	pub fn content_kind_counts(&self) -> HashMap<i32, u64> {
		let mut counts = HashMap::new();
		for kind in self.content_kinds.values() {
			if *kind != ContentKind::Unknown {
				*counts.entry(*kind as i32).or_default() += 1;
			}
		}
		counts
	}

	pub fn is_empty(&self) -> bool {
		self.arena.is_empty()
	}

	pub fn memory_usage(&self) -> usize {
		self.detailed_memory_breakdown().total()
	}

	/// Get a detailed breakdown of memory usage by component
	pub fn detailed_memory_breakdown(&self) -> MemoryBreakdown {
		// Estimate average path length from a sample
		let avg_path_len = self.estimate_avg_path_length();

		MemoryBreakdown {
			arena: self.arena.memory_usage(),
			cache: self.cache.memory_usage(),
			registry: self.registry.memory_usage(),
			// path_index: HashMap<PathBuf, EntryId>
			path_index_overhead: self.path_index.capacity(),
			path_index_entries: self.path_index.len()
				* (std::mem::size_of::<PathBuf>() + std::mem::size_of::<EntryId>() + avg_path_len),
			// id_to_path: HashMap<EntryId, PathBuf> (reverse index)
			id_to_path_overhead: self.id_to_path.capacity(),
			id_to_path_entries: self.id_to_path.len()
				* (std::mem::size_of::<EntryId>() + std::mem::size_of::<PathBuf>() + avg_path_len),
			// entry_uuids: HashMap<EntryId, Uuid> - now using EntryId keys!
			entry_uuids_overhead: self.entry_uuids.capacity(),
			entry_uuids_entries: self.entry_uuids.len()
				* (std::mem::size_of::<EntryId>() + std::mem::size_of::<Uuid>()),
			// content_kinds: HashMap<EntryId, ContentKind> - now using EntryId keys!
			content_kinds_overhead: self.content_kinds.capacity(),
			content_kinds_entries: self.content_kinds.len()
				* (std::mem::size_of::<EntryId>() + std::mem::size_of::<ContentKind>()),
		}
	}

	/// Estimate average path length by sampling entries
	fn estimate_avg_path_length(&self) -> usize {
		if self.path_index.is_empty() {
			return 80; // default estimate
		}

		// Sample up to 1000 paths to estimate average length
		let sample_size = self.path_index.len().min(1000);
		let total_len: usize = self
			.path_index
			.keys()
			.take(sample_size)
			.map(|p| p.as_os_str().len())
			.sum();

		total_len / sample_size
	}

	pub fn get_stats(&self) -> EphemeralIndexStats {
		EphemeralIndexStats {
			total_entries: self.arena.len(),
			unique_names: self.registry.unique_names(),
			interned_strings: self.cache.len(),
			memory_bytes: self.memory_usage(),
			total_file_bytes: self.stats.bytes,
			uuid_count: self.entry_uuids.len(),
		}
	}

	pub fn content_kinds_count(&self) -> usize {
		self.content_kinds.len()
	}

	pub fn path_index_count(&self) -> usize {
		self.path_index.len()
	}

	/// Count entries under a specific path prefix (including the prefix itself if it exists)
	pub fn count_entries_under_path(&self, prefix: &Path) -> usize {
		let prefix_str = prefix.to_string_lossy();
		self.path_index
			.keys()
			.filter(|path| {
				let path_str = path.to_string_lossy();
				// Match paths that are under the prefix (including the prefix itself)
				path_str.starts_with(prefix_str.as_ref())
					&& (path_str.len() == prefix_str.len()
						|| path_str.as_bytes().get(prefix_str.len()) == Some(&b'/')
						|| path_str.as_bytes().get(prefix_str.len()) == Some(&b'\\'))
			})
			.count()
	}

	/// Check if an entry exists at the given path.
	pub fn has_entry(&self, path: &Path) -> bool {
		self.path_index.contains_key(path)
	}

	/// Remove an entry at the given path.
	///
	/// Returns true if the entry was removed, false if it didn't exist.
	/// For directories, this only removes the directory entry itself, not its children.
	/// Use `remove_directory_tree` to remove a directory and all its descendants.
	pub fn remove_entry(&mut self, path: &Path) -> bool {
		// Get the entry ID before removing from path_index
		let entry_id = self.path_index.remove(path);

		// Remove from other HashMaps using EntryId
		if let Some(id) = entry_id {
			self.id_to_path.remove(&id);
			self.forget_uuid(id);
			self.content_kinds.remove(&id);

			// Also remove from parent's children list in arena
			// Get the parent's entry ID
			if let Some(parent_path) = path.parent() {
				if let Some(&parent_id) = self.path_index.get(parent_path) {
					if let Some(parent_node) = self.arena.get_mut(parent_id) {
						parent_node.children.retain(|child_id| *child_id != id);
					}
				}
			}
		}

		entry_id.is_some()
	}

	/// Remove a directory and all its descendants.
	///
	/// Returns the number of entries removed.
	pub fn remove_directory_tree(&mut self, path: &Path) -> usize {
		// First, get the entry ID for the root directory to remove from parent
		let root_id = self.path_index.get(path).copied();

		let prefix = path.to_string_lossy().to_string();
		let keys_to_remove: Vec<_> = self
			.path_index
			.keys()
			.filter(|k| {
				let k_str = k.to_string_lossy();
				k_str == prefix
					|| k_str.starts_with(&format!("{}/", prefix))
					|| k_str.starts_with(&format!("{}\\", prefix))
			})
			.cloned()
			.collect();

		let count = keys_to_remove.len();
		for key in keys_to_remove {
			// Get EntryId before removing from path_index
			if let Some(entry_id) = self.path_index.remove(&key) {
				self.id_to_path.remove(&entry_id);
				self.forget_uuid(entry_id);
				self.content_kinds.remove(&entry_id);
			}
		}

		// Remove root directory from parent's children list
		if let Some(id) = root_id {
			if let Some(parent_path) = path.parent() {
				if let Some(&parent_id) = self.path_index.get(parent_path) {
					if let Some(parent_node) = self.arena.get_mut(parent_id) {
						parent_node.children.retain(|child_id| *child_id != id);
					}
				}
			}
		}

		count
	}

	/// Reconstructs paths for all entries and returns them as a HashMap.
	///
	/// For large indexes, this can be expensive since it walks the tree to rebuild
	/// every path. Prefer using `list_directory()` or `find_by_name()` for targeted
	/// queries when possible.
	pub fn entries(&self) -> HashMap<PathBuf, EntryMetadata> {
		let mut result = HashMap::with_capacity(self.path_index.len());

		for (path, &id) in &self.path_index {
			if let Some(node) = self.arena.get(id) {
				let metadata = EntryMetadata {
					path: path.clone(),
					kind: EntryKind::from(node.meta.file_type()),
					size: node.meta.size(),
					modified: node.meta.mtime_as_system_time(),
					accessed: None,
					created: node.meta.ctime_as_system_time(),
					inode: None,
					permissions: None,
					is_hidden: is_hidden_path(path),
				};
				result.insert(path.clone(), metadata);
			}
		}

		result
	}

	/// Save this index to a snapshot file for fast restoration
	///
	/// Snapshots are compressed with zstd and written atomically.
	#[deprecated(note = "Use save_snapshot_with_root to include root path in snapshot")]
	pub fn save_snapshot(&self, snapshot_path: &Path) -> anyhow::Result<()> {
		super::snapshot::save_snapshot_impl(self, snapshot_path)
	}

	/// Save this index to a snapshot file with the root path
	///
	/// The root path is stored in the snapshot so it can be restored to
	/// indexed_paths when loaded, making the cached data queryable.
	pub fn save_snapshot_with_root(
		&self,
		snapshot_path: &Path,
		_root_path: &Path,
	) -> anyhow::Result<()> {
		super::snapshot::save_snapshot_impl(self, snapshot_path)
	}

	/// Load an index from a snapshot file
	///
	/// Returns None if the snapshot doesn't exist or is incompatible.
	pub fn load_snapshot(snapshot_path: &Path) -> anyhow::Result<Option<Self>> {
		super::snapshot::load_snapshot_impl(snapshot_path)
	}

	/// Internal accessor for snapshot serialization
	pub(super) fn snapshot_data(
		&self,
	) -> (
		&NodeArena,
		&Arc<NameCache>,
		&NameRegistry,
		&HashMap<PathBuf, EntryId>,
		&HashMap<EntryId, Uuid>,
		&HashMap<EntryId, ContentKind>,
		&IndexerStats,
	) {
		(
			&self.arena,
			&self.cache,
			&self.registry,
			&self.path_index,
			&self.entry_uuids,
			&self.content_kinds,
			&self.stats,
		)
	}

	/// Internal constructor for snapshot deserialization
	pub(super) fn from_snapshot_parts(
		arena: NodeArena,
		cache: Arc<NameCache>,
		registry: NameRegistry,
		path_index: HashMap<PathBuf, EntryId>,
		entry_uuids: HashMap<EntryId, Uuid>,
		content_kinds: HashMap<EntryId, ContentKind>,
		stats: IndexerStats,
	) -> Self {
		let now = Instant::now();
		// Rebuild reverse index from path_index
		let id_to_path: HashMap<EntryId, PathBuf> = path_index
			.iter()
			.map(|(path, &id)| (id, path.clone()))
			.collect();
		Self {
			arena,
			cache,
			registry,
			path_index,
			id_to_path,
			entry_uuids,
			entry_uuids_by_library: HashMap::new(),
			persistent_uuids_by_library: HashMap::new(),
			unscoped_owners: HashMap::new(),
			content_kinds,
			created_at: now,
			last_accessed: now,
			stats,
		}
	}
}

/// Fewest dead nodes worth a compaction; below this the copy costs more than it frees.
const COMPACT_MIN_DEAD: usize = 4096;

fn renumber_keys<V>(
	map: HashMap<EntryId, V>,
	renumber: &HashMap<EntryId, EntryId>,
) -> HashMap<EntryId, V> {
	map.into_iter()
		.filter_map(|(id, value)| renumber.get(&id).map(|new| (*new, value)))
		.collect()
}

impl Default for EphemeralIndex {
	fn default() -> Self {
		Self::new().expect("Failed to create default EphemeralIndex")
	}
}

/// Statistics about an ephemeral index
#[derive(Debug, Clone)]
pub struct EphemeralIndexStats {
	pub total_entries: usize,
	pub unique_names: usize,
	pub interned_strings: usize,
	pub memory_bytes: usize,
	pub total_file_bytes: u64,
	pub uuid_count: usize,
}

#[cfg(test)]
mod tests {
	use super::*;

	fn file(path: PathBuf) -> EntryMetadata {
		EntryMetadata {
			path,
			kind: EntryKind::File,
			size: 1,
			modified: None,
			accessed: None,
			created: None,
			inode: None,
			permissions: None,
			is_hidden: false,
		}
	}

	/// Browsing a folder adds its entries one at a time, and building a
	/// `FileTypeRegistry` parses every built-in definition (a few ms). At that
	/// cost per insert, 20,000 inserts would blow this budget many times over.
	#[test]
	fn inserts_do_not_rebuild_the_file_type_registry() {
		const INSERTS: usize = 20_000;
		const BUDGET: Duration = Duration::from_secs(5);

		let mut index = EphemeralIndex::new().expect("index");
		let started = Instant::now();
		for i in 0..INSERTS {
			let path = PathBuf::from(format!("/root/dir{}/file-{i}.txt", i / 100));
			index
				.add_entry(path.clone(), Uuid::now_v7(), file(path))
				.expect("add entry");
		}
		let elapsed = started.elapsed();

		assert!(
			elapsed < BUDGET,
			"{INSERTS} inserts took {elapsed:?}, over the {BUDGET:?} budget: {:?} each",
			elapsed / INSERTS as u32
		);
	}

	#[test]
	fn lookups_resolve_symlinked_paths_to_stored_real_paths() {
		let temp = tempfile::tempdir().expect("tempdir");
		let real = temp.path().canonicalize().expect("canonical").join("real");
		std::fs::create_dir_all(real.join("me")).expect("create dirs");
		let link = temp.path().join("link");
		#[cfg(unix)]
		std::os::unix::fs::symlink(&real, &link).expect("symlink");
		#[cfg(windows)]
		std::os::windows::fs::symlink_dir(&real, &link).expect("symlink");

		let mut index = EphemeralIndex::new().expect("index");
		let stored = real.join("me/a.txt");
		std::fs::write(&stored, "a").expect("write file");
		let uuid = Uuid::new_v4();
		index
			.add_entry(stored.clone(), uuid, file(stored.clone()))
			.expect("add entry");

		let via_link = link.join("me");
		assert_eq!(index.list_directory(&via_link), Some(vec![stored]));
		let file_via_link = via_link.join("a.txt");
		assert!(index.get_entry_ref(&file_via_link).is_some());
		assert_eq!(index.get_entry_uuid(&file_via_link), Some(uuid));
		assert_eq!(index.get_or_assign_uuid(&file_via_link), uuid);
		assert!(index.list_directory(&link.join("missing")).is_none());
	}

	#[test]
	fn add_entry_keeps_existing_uuid_on_repeat_scan() {
		let mut index = EphemeralIndex::new().expect("index");
		let path = PathBuf::from("/project/src/main.rs");
		let original = Uuid::new_v4();
		index
			.add_entry(path.clone(), original, file(path.clone()))
			.expect("add entry");
		let before = index.len();

		let added = index
			.add_entry(path.clone(), Uuid::new_v4(), file(path.clone()))
			.expect("add entry");

		assert!(added.is_none());
		assert_eq!(index.len(), before);
		assert_eq!(index.get_entry_uuid(&path), Some(original));
	}

	fn directory(path: PathBuf) -> EntryMetadata {
		EntryMetadata {
			kind: EntryKind::Directory,
			..file(path)
		}
	}

	/// `/home` listed empty after `/` was scanned again: `/home` itself was
	/// cleared while the browsed `/home/bitter` stayed in the index, so the
	/// next scan of `/home` skipped `bitter` as a duplicate of an orphan.
	#[test]
	fn rescanning_a_parent_keeps_the_path_to_a_browsed_folder() {
		let temp = tempfile::tempdir().expect("tempdir");
		let root = temp.path().to_path_buf();
		let home = root.join("home");
		let user = home.join("bitter");
		std::fs::create_dir_all(&user).expect("create dirs");

		let mut index = EphemeralIndex::new().expect("index");
		let note = user.join("note.txt");
		index
			.add_entry(note.clone(), Uuid::new_v4(), file(note))
			.expect("add entry");
		let browsed = std::collections::HashSet::from([root.clone(), user.clone()]);

		index.clear_directory_children(&root, &browsed);
		index
			.add_entry(home.clone(), Uuid::new_v4(), directory(home.clone()))
			.expect("add entry");
		index.clear_directory_children(&home, &browsed);
		index
			.add_entry(user.clone(), Uuid::new_v4(), directory(user.clone()))
			.expect("add entry");

		assert_eq!(index.list_directory(&home), Some(vec![user]));
	}

	#[test]
	fn rescanning_a_parent_drops_unbrowsed_subtrees() {
		let mut index = EphemeralIndex::new().expect("index");
		let root = PathBuf::from("/data");
		let nested = root.join("a/b.txt");
		index
			.add_entry(nested.clone(), Uuid::new_v4(), file(nested.clone()))
			.expect("add entry");

		index.clear_directory_children(&root, &Default::default());

		assert!(index.get_entry_ref(&nested).is_none());
		let added = index
			.add_entry(nested.clone(), Uuid::new_v4(), file(nested.clone()))
			.expect("add entry");
		assert!(added.is_some());
		assert_eq!(index.list_directory(&root.join("a")), Some(vec![nested]));
	}

	/// Rescanning a folder removes its entries and adds them again. Without
	/// compaction the arena kept every removed copy, so repeated scans grew
	/// the index without bound.
	#[test]
	fn rescans_compact_the_arena_and_keep_entries_reachable() {
		const FILES: usize = 6_000;
		let library = Uuid::now_v7();
		let root = PathBuf::from("/root");
		let folder = root.join("photos");
		let mut index = EphemeralIndex::new().expect("index");
		let scan = |index: &mut EphemeralIndex| {
			for i in 0..FILES {
				let path = folder.join(format!("img-{i}.jpg"));
				index
					.add_entry(path.clone(), Uuid::now_v7(), file(path))
					.expect("add entry");
			}
		};
		scan(&mut index);
		// An entry outside the rescanned folder keeps its identities across compactions.
		let note = root.join("docs").join("note.txt");
		index
			.add_entry(note.clone(), Uuid::now_v7(), file(note.clone()))
			.expect("add entry");
		let note_uuid = index.get_entry_uuid(&note);
		let note_scoped = index.get_or_assign_uuid_scoped(library, &note);
		let live = index.path_index.len();

		let mut compactions = 0;
		for _ in 0..5 {
			let unrelated = std::collections::HashSet::new();
			index.clear_directory_children(&folder, &unrelated);
			compactions += usize::from(index.compact_if_sparse().expect("compact"));
			scan(&mut index);
		}

		assert!(compactions > 0, "no rescan compacted the arena");
		assert!(
			index.len() <= 2 * live,
			"arena holds {} nodes for {live} live entries",
			index.len()
		);
		let kept = folder.join("img-7.jpg");
		assert_eq!(index.list_directory(&folder).map(|l| l.len()), Some(FILES));
		let mut top = index.list_directory(&root).expect("root listing");
		top.sort();
		assert_eq!(top, vec![root.join("docs"), folder.clone()]);
		assert_eq!(index.find_by_name("img-7.jpg"), vec![kept.clone()]);
		assert!(index.get_entry(&kept).is_some());
		assert_eq!(index.get_entry_uuid(&note), note_uuid);
		assert_eq!(
			index.get_entry_uuid_scoped(library, &note),
			Some(note_scoped)
		);
	}
}
