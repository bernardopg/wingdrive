//! Unified database adapter for both watcher and indexer pipelines.
//!
//! This module provides `DatabaseAdapter`, which implements both `ChangeHandler`
//! (for the watcher pipeline) and `IndexPersistence` (for the indexer job).
//! Both pipelines share the same database write logic through `DatabaseStorage`,
//! eliminating code duplication.

use super::handler::ChangeHandler;
use super::types::{ChangeType, EntryRef};
use crate::context::CoreContext;
use crate::infra::db::entities;
use crate::infra::job::prelude::{JobContext, JobError, JobResult};
use crate::location::nesting;
use crate::ops::indexing::persistence::{ExistingEntry, IndexPersistence};
use crate::ops::indexing::state::{DirEntry, EntryKind};
use anyhow::Result;
use sea_orm::{ColumnTrait, EntityTrait, QueryFilter, TransactionTrait};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use uuid::Uuid;

/// Unified writer for persistent (database-backed) index storage.
///
/// Implements both `ChangeHandler` (for the watcher pipeline) and `IndexPersistence`
/// (for the indexer job pipeline). Both pipelines share:
/// - The same `DBWriter` for CRUD operations
/// - Closure table management
/// - Directory path tracking
/// - Entry ID caching for hierarchy construction
pub struct DatabaseAdapter {
	context: Arc<CoreContext>,
	library_id: Uuid,
	location_id: Uuid,
	location_root_entry_id: i32,
	volume_id: i32,
	db: sea_orm::DatabaseConnection,
	volume_backend: Option<Arc<dyn crate::volume::VolumeBackend>>,
	entry_id_cache: HashMap<PathBuf, i32>,
	/// Folders that got their entry because something moved into them, not scanned yet.
	new_folders: Vec<PathBuf>,
}

impl DatabaseAdapter {
	pub async fn new(
		context: Arc<CoreContext>,
		library_id: Uuid,
		location_id: Uuid,
		_location_root: &Path,
		volume_backend: Option<Arc<dyn crate::volume::VolumeBackend>>,
	) -> Result<Self> {
		let library = context
			.get_library(library_id)
			.await
			.ok_or_else(|| anyhow::anyhow!("Library not found: {}", library_id))?;

		let db = library.db().conn().clone();

		let location_record = entities::location::Entity::find()
			.filter(entities::location::Column::Uuid.eq(location_id))
			.one(&db)
			.await?
			.ok_or_else(|| anyhow::anyhow!("Location not found: {}", location_id))?;

		let location_root_entry_id = location_record
			.entry_id
			.ok_or_else(|| anyhow::anyhow!("Location {} has no root entry", location_id))?;
		// Files move between a nested location and the one around it, so paths are
		// looked up in the whole tree they share.
		let location_root_entry_id = nesting::tree_top(&db, location_root_entry_id).await?;

		let volume_id = location_record.volume_id.ok_or_else(|| {
			anyhow::anyhow!(
				"Location {} has no volume_id - volume must be detected before change detection",
				location_id
			)
		})?;

		Ok(Self {
			context,
			library_id,
			location_id,
			location_root_entry_id,
			volume_id,
			db,
			volume_backend,
			entry_id_cache: HashMap::new(),
			new_folders: Vec::new(),
		})
	}

	/// The entry of the folder that something moves to, with new folders above it.
	///
	/// A batch handles moves before new folders, and the event for the folder can be missing. The
	/// moved entry must not wait for it: without a folder it leaves the location, and the next scan
	/// takes the file for a new one. `None` when no folder above is in the index.
	async fn folder_to_move_to(&mut self, folder: &Path) -> Result<Option<i32>> {
		let mut missing = Vec::new();
		let mut parent = None;
		for path in folder.ancestors() {
			let known = match self.entry_id_cache.get(path) {
				Some(&id) => Some(id),
				None => self.resolve_directory_entry_id(path).await?,
			};
			if let Some(id) = known {
				self.entry_id_cache.insert(path.to_path_buf(), id);
				parent = Some(id);
				break;
			}
			missing.push(path.to_path_buf());
		}
		if parent.is_none() {
			return Ok(None);
		}
		let mut top = None;
		for path in missing.into_iter().rev() {
			let above = path.parent().unwrap_or(Path::new("/"));
			let metadata =
				super::handler::build_dir_entry(&path, self.volume_backend.as_ref()).await?;
			let id = match self.create(&metadata, above).await {
				Ok(entry) => {
					self.emit_change_event(&entry, ChangeType::Created).await?;
					top.get_or_insert(path);
					entry.id
				}
				// A scan was faster.
				Err(error) => match self.resolve_directory_entry_id(&path).await? {
					Some(id) => {
						self.entry_id_cache.insert(path, id);
						id
					}
					None => return Err(error),
				},
			};
			parent = Some(id);
		}
		self.new_folders.extend(top);
		Ok(parent)
	}

	/// Scans the folders that moves brought into the index, which can hold more than what moved.
	pub(crate) async fn scan_new_folders(&mut self) -> Result<()> {
		for folder in std::mem::take(&mut self.new_folders) {
			self.handle_new_directory(&folder).await?;
		}
		Ok(())
	}

	async fn resolve_entry_id(&self, path: &Path) -> Result<Option<i32>> {
		if let Some(id) = self.resolve_directory_entry_id(path).await? {
			return Ok(Some(id));
		}
		self.resolve_file_entry_id(path).await
	}

	async fn resolve_directory_entry_id(&self, path: &Path) -> Result<Option<i32>> {
		use sea_orm::FromQueryResult;

		let path_str = path.to_string_lossy().to_string();

		#[derive(Debug, FromQueryResult)]
		struct DirectoryEntryId {
			entry_id: i32,
		}

		let result = DirectoryEntryId::find_by_statement(sea_orm::Statement::from_sql_and_values(
			sea_orm::DbBackend::Sqlite,
			r#"
			SELECT dp.entry_id
			FROM directory_paths dp
			INNER JOIN entry_closure ec ON ec.descendant_id = dp.entry_id
			WHERE dp.path = ?
			  AND ec.ancestor_id = ?
			"#,
			vec![path_str.into(), self.location_root_entry_id.into()],
		))
		.one(&self.db)
		.await?;

		Ok(result.map(|r| r.entry_id))
	}

	async fn resolve_file_entry_id(&self, path: &Path) -> Result<Option<i32>> {
		let parent = match path.parent() {
			Some(p) => p,
			None => return Ok(None),
		};

		let parent_id = match self.resolve_directory_entry_id(parent).await? {
			Some(id) => id,
			None => return Ok(None),
		};

		let name = path
			.file_stem()
			.and_then(|s| s.to_str())
			.unwrap_or("")
			.to_string();
		let ext = path.extension().and_then(|s| s.to_str());

		let mut q = entities::entry::Entity::find()
			.filter(entities::entry::Column::ParentId.eq(parent_id))
			.filter(entities::entry::Column::Name.eq(name));

		if let Some(e) = ext {
			q = q.filter(entities::entry::extension_lookup(e));
		} else {
			q = q.filter(entities::entry::Column::Extension.is_null());
		}

		let model = q.one(&self.db).await?;
		Ok(model.map(|m| m.id))
	}

	/// Adds a change in one entry's share of the folder totals to every directory
	/// above it, and `children` to its direct parent's child count.
	///
	/// Folder totals are otherwise only computed by the aggregation phase of an
	/// indexing run, so watcher changes left every folder above them stale. Run it
	/// while the closure rows that place the entry are present: before a delete,
	/// and on both sides of a move. Hard links added or removed here are counted
	/// as plain files until the next full scan recomputes the totals.
	async fn adjust_ancestor_totals(
		&self,
		entry_id: i32,
		parent_id: Option<i32>,
		bytes: i64,
		files: i32,
		children: i32,
	) -> Result<()> {
		use sea_orm::sea_query::{Expr, ExprTrait};

		if bytes == 0 && files == 0 && children == 0 {
			return Ok(());
		}

		let ancestor_ids: Vec<i32> = entities::entry_closure::Entity::find()
			.filter(entities::entry_closure::Column::DescendantId.eq(entry_id))
			.filter(entities::entry_closure::Column::Depth.gt(0))
			.all(&self.db)
			.await?
			.into_iter()
			.map(|row| row.ancestor_id)
			.collect();
		if ancestor_ids.is_empty() {
			return Ok(());
		}

		let now = crate::timestamp::Timestamp::now();
		if bytes != 0 || files != 0 {
			// Bump indexed_at so sync picks up the new totals, as aggregation does.
			entities::entry::Entity::update_many()
				.col_expr(
					entities::entry::Column::AggregateSize,
					Expr::col(entities::entry::Column::AggregateSize).add(bytes),
				)
				.col_expr(
					entities::entry::Column::FileCount,
					Expr::col(entities::entry::Column::FileCount).add(files),
				)
				.col_expr(entities::entry::Column::IndexedAt, Expr::value(now))
				.filter(entities::entry::Column::Id.is_in(ancestor_ids.clone()))
				.filter(entities::entry::Column::Kind.eq(1))
				.exec(&self.db)
				.await?;
		}
		if let (true, Some(parent_id)) = (children != 0, parent_id) {
			entities::entry::Entity::update_many()
				.col_expr(
					entities::entry::Column::ChildCount,
					Expr::col(entities::entry::Column::ChildCount).add(children),
				)
				.col_expr(entities::entry::Column::IndexedAt, Expr::value(now))
				.filter(entities::entry::Column::Id.eq(parent_id))
				.exec(&self.db)
				.await?;
		}

		// Listings show these folders' sizes; tell clients they changed.
		let uuids: Vec<Uuid> = entities::entry::Entity::find()
			.filter(entities::entry::Column::Id.is_in(ancestor_ids))
			.all(&self.db)
			.await?
			.into_iter()
			.filter_map(|entry| entry.uuid)
			.collect();
		if !uuids.is_empty() {
			crate::domain::ResourceManager::new(
				Arc::new(self.db.clone()),
				self.context.events.clone(),
			)
			.emit_resource_events("entry", uuids)
			.await?;
		}
		Ok(())
	}

	async fn sync_updated_entry(&self, after: &entities::entry::Model) {
		if let Some(library) = self.context.get_library(self.library_id).await {
			if let Err(e) = library
				.sync_model_with_db(after, crate::infra::sync::ChangeType::Update, &self.db)
				.await
			{
				tracing::warn!(entry_id = after.id, error = %e, "Failed to sync updated entry");
			}
		}
	}

	/// Applies `sign` (1 or -1) times the entry's share of the folder totals above
	/// it, counting it once among its parent's children. Errors are logged, not
	/// returned: stale totals must not fail the change itself.
	async fn shift_entry_totals(&self, entry: &entities::entry::Model, sign: i32) {
		let (bytes, files) = entry_share(entry);
		if let Err(e) = self
			.adjust_ancestor_totals(
				entry.id,
				entry.parent_id,
				bytes * i64::from(sign),
				files * sign,
				sign,
			)
			.await
		{
			tracing::warn!(entry_id = entry.id, error = %e, "Failed to update folder totals");
		}
	}

	/// Takes the folders other locations point at out of a tree that is about to be
	/// deleted. Returns true when `entry` is one of them, which leaves nothing to
	/// delete: only removing a location removes its folder.
	async fn release_locations(&self, entry: &EntryRef) -> Result<bool> {
		let Some(before) = entities::entry::Entity::find_by_id(entry.id)
			.one(&self.db)
			.await?
		else {
			return Ok(false);
		};
		let is_root = entities::location::Entity::find()
			.filter(entities::location::Column::EntryId.eq(entry.id))
			.one(&self.db)
			.await?
			.is_some();
		if is_root {
			self.shift_entry_totals(&before, -1).await;
		}
		let txn = crate::infra::db::begin_write(&self.db).await?;
		let removal = nesting::release_roots(&txn, entry.id).await?;
		txn.commit().await?;
		if let Some(library) = self.context.get_library(self.library_id).await {
			removal.sync(&library).await;
		}
		Ok(is_root)
	}

	/// Sends a content link made by the watcher to peers, in the order the indexing
	/// job uses: the new mime type, then the content identity, then the entry that
	/// points to it. An entry whose content identity a peer lacks waits there for
	/// that dependency, so skipping the first two left the entry stale on peers.
	async fn sync_content_link(
		&self,
		library: &crate::library::Library,
		linked: &crate::ops::indexing::database_storage::ContentLinkResult,
	) {
		use crate::infra::sync::ChangeType as SyncChange;

		if let (Some(mime_type), true) = (&linked.mime_type, linked.is_new_mime_type) {
			if let Err(e) = library
				.sync_model_with_db(mime_type, SyncChange::Insert, &self.db)
				.await
			{
				tracing::warn!(error = %e, "Failed to sync mime type");
			}
		}
		if let Err(e) = library
			.sync_model_with_db(&linked.content_identity, SyncChange::Insert, &self.db)
			.await
		{
			tracing::warn!(error = %e, "Failed to sync content identity");
		}
		if let Err(e) = library
			.sync_model_with_db(&linked.entry, SyncChange::Update, &self.db)
			.await
		{
			tracing::warn!(entry_id = linked.entry.id, error = %e, "Failed to sync linked entry");
		}
	}
}

/// Bytes and files an entry adds to the folders above it: a directory its own
/// totals, a file or symlink its size and one file.
fn entry_share(entry: &entities::entry::Model) -> (i64, i32) {
	match entry.kind {
		1 => (entry.aggregate_size, entry.file_count),
		0 | 2 => (entry.size, 1),
		_ => (0, 0),
	}
}

#[async_trait::async_trait]
impl ChangeHandler for DatabaseAdapter {
	async fn find_by_path(&self, path: &Path) -> Result<Option<EntryRef>> {
		let entry_id = match self.resolve_entry_id(path).await? {
			Some(id) => id,
			None => return Ok(None),
		};

		let entry = entities::entry::Entity::find_by_id(entry_id)
			.one(&self.db)
			.await?
			.ok_or_else(|| anyhow::anyhow!("Entry {} not found after ID lookup", entry_id))?;

		let kind = match entry.kind {
			0 => EntryKind::File,
			1 => EntryKind::Directory,
			2 => EntryKind::Symlink,
			_ => EntryKind::File,
		};

		Ok(Some(EntryRef {
			id: entry.id,
			uuid: entry.uuid,
			path: path.to_path_buf(),
			kind,
		}))
	}

	async fn find_by_inode(&self, inode: u64) -> Result<Option<EntryRef>> {
		let inode_val = inode as i64;

		let entry = entities::entry::Entity::find()
			.filter(entities::entry::Column::Inode.eq(inode_val))
			.one(&self.db)
			.await?;

		match entry {
			Some(e) => {
				let full_path = crate::ops::indexing::PathResolver::get_full_path(&self.db, e.id)
					.await
					.unwrap_or_else(|_| PathBuf::from(&e.name));

				let kind = match e.kind {
					0 => EntryKind::File,
					1 => EntryKind::Directory,
					2 => EntryKind::Symlink,
					_ => EntryKind::File,
				};

				Ok(Some(EntryRef {
					id: e.id,
					uuid: e.uuid,
					path: full_path,
					kind,
				}))
			}
			None => Ok(None),
		}
	}

	async fn create(&mut self, metadata: &DirEntry, parent_path: &Path) -> Result<EntryRef> {
		use crate::domain::addressing::WingPath;
		use crate::ops::indexing::database_storage::DatabaseStorage;
		use crate::ops::indexing::state::IndexerState;

		let mut state = IndexerState::new(&WingPath::local(&metadata.path));
		let library = self.context.get_library(self.library_id).await;

		// Cache Management: Check cache first, then query DB if needed
		if let Some(&parent_id) = self.entry_id_cache.get(parent_path) {
			state
				.entry_id_cache
				.insert(parent_path.to_path_buf(), parent_id);
		} else if let Some(parent_id) = self.resolve_directory_entry_id(parent_path).await? {
			// Cache the parent ID for future lookups
			state
				.entry_id_cache
				.insert(parent_path.to_path_buf(), parent_id);
			self.entry_id_cache
				.insert(parent_path.to_path_buf(), parent_id);
		} else {
			return Err(super::handler::ParentNotIndexed(parent_path.to_path_buf()).into());
		}

		let entry_id = DatabaseStorage::create_entry(
			&mut state,
			&self.db,
			library.as_deref(),
			metadata,
			self.volume_id,
			parent_path,
		)
		.await
		.map_err(|e| anyhow::anyhow!("Failed to create entry: {}", e))?;

		self.entry_id_cache.insert(metadata.path.clone(), entry_id);

		let entry = entities::entry::Entity::find_by_id(entry_id)
			.one(&self.db)
			.await?
			.ok_or_else(|| anyhow::anyhow!("Entry not found after creation"))?;
		self.shift_entry_totals(&entry, 1).await;

		Ok(EntryRef {
			id: entry.id,
			uuid: entry.uuid,
			path: metadata.path.clone(),
			kind: metadata.kind,
		})
	}

	async fn update(&mut self, entry: &EntryRef, metadata: &DirEntry) -> Result<bool> {
		use crate::ops::indexing::database_storage::DatabaseStorage;

		let before = entities::entry::Entity::find_by_id(entry.id)
			.one(&self.db)
			.await?;
		// Other permissions, or an event for a change that is in the index already.
		if before.as_ref().is_some_and(|before| {
			before.size == metadata.size as i64
				&& Some(before.modified_at) == metadata.modified.map(Into::into)
				&& before.inode == metadata.inode.map(|inode| inode as i64)
		}) {
			return Ok(false);
		}
		let changed = DatabaseStorage::update_entry(&self.db, entry.id, metadata)
			.await
			.map_err(|e| anyhow::anyhow!("Failed to update entry: {}", e))?;

		let after = entities::entry::Entity::find_by_id(entry.id)
			.one(&self.db)
			.await?;

		// A resize changes the bytes above the entry, never the counts.
		if let (Some(before), Some(after)) = (&before, &after) {
			let bytes = entry_share(after).0 - entry_share(before).0;
			if let Err(e) = self
				.adjust_ancestor_totals(after.id, after.parent_id, bytes, 0, 0)
				.await
			{
				tracing::warn!(entry_id = after.id, error = %e, "Failed to update folder totals");
			}
		}

		// Peers hold the entry as it was when it was created: a file still being written
		// when the watcher saw it kept its partial size on every other device.
		if let Some(after) = &after {
			self.sync_updated_entry(after).await;
		}

		Ok(changed)
	}

	async fn move_entry(
		&mut self,
		entry: &EntryRef,
		old_path: &Path,
		new_path: &Path,
		new_parent_path: &Path,
	) -> Result<()> {
		use crate::domain::addressing::WingPath;
		use crate::ops::indexing::database_storage::DatabaseStorage;
		use crate::ops::indexing::state::IndexerState;

		let mut state = IndexerState::new(&WingPath::local(old_path));

		let before = entities::entry::Entity::find_by_id(entry.id)
			.one(&self.db)
			.await?;
		match self.folder_to_move_to(new_parent_path).await? {
			Some(parent_id) => {
				state
					.entry_id_cache
					.insert(new_parent_path.to_path_buf(), parent_id);
			}
			// The root of a location has no folder in the index.
			None if before
				.as_ref()
				.is_some_and(|entry| entry.parent_id.is_none()) => {}
			None => {
				return Err(super::handler::ParentNotIndexed(new_parent_path.to_path_buf()).into())
			}
		}

		// Leave the old folders while the closure still places the entry under them.
		if let Some(before) = before {
			self.shift_entry_totals(&before, -1).await;
		}
		DatabaseStorage::move_entry(
			&mut state,
			&self.db,
			entry.id,
			old_path,
			new_path,
			new_parent_path,
		)
		.await
		.map_err(|e| anyhow::anyhow!("Failed to move entry: {}", e))?;

		self.entry_id_cache.remove(old_path);
		self.entry_id_cache.insert(new_path.to_path_buf(), entry.id);

		if let Some(after) = entities::entry::Entity::find_by_id(entry.id)
			.one(&self.db)
			.await?
		{
			self.shift_entry_totals(&after, 1).await;
			self.sync_updated_entry(&after).await;
		}

		Ok(())
	}

	async fn delete(&mut self, entry: &EntryRef) -> Result<()> {
		if entry.is_directory() && self.release_locations(entry).await? {
			return Ok(());
		}
		let mut to_delete_ids: Vec<i32> = vec![entry.id];

		if let Ok(rows) = entities::entry_closure::Entity::find()
			.filter(entities::entry_closure::Column::AncestorId.eq(entry.id))
			.all(&self.db)
			.await
		{
			to_delete_ids.extend(rows.into_iter().map(|r| r.descendant_id));
		}

		let mut queue = vec![entry.id];
		let mut visited = std::collections::HashSet::from([entry.id]);

		while let Some(parent) = queue.pop() {
			if let Ok(children) = entities::entry::Entity::find()
				.filter(entities::entry::Column::ParentId.eq(parent))
				.all(&self.db)
				.await
			{
				for child in children {
					if visited.insert(child.id) {
						to_delete_ids.push(child.id);
						queue.push(child.id);
					}
				}
			}
		}

		to_delete_ids.sort_unstable();
		to_delete_ids.dedup();

		let entries_to_delete = if !to_delete_ids.is_empty() {
			let mut all_entries = Vec::new();
			for chunk in to_delete_ids.chunks(900) {
				// The row of a location goes with its root entry, and only the user removes one.
				let root = entities::location::Entity::find()
					.filter(entities::location::Column::EntryId.is_in(chunk.to_vec()))
					.one(&self.db)
					.await?;
				anyhow::ensure!(
					root.is_none(),
					"{} holds the root of a location, which a change on disk never deletes",
					entry.path.display()
				);
				let batch = entities::entry::Entity::find()
					.filter(entities::entry::Column::Id.is_in(chunk.to_vec()))
					.all(&self.db)
					.await?;
				all_entries.extend(batch);
			}
			all_entries
		} else {
			Vec::new()
		};

		if !entries_to_delete.is_empty() {
			if let Some(library) = self.context.get_library(self.library_id).await {
				let _ = library
					.sync_models_batch(
						&entries_to_delete,
						crate::infra::sync::ChangeType::Delete,
						&self.db,
					)
					.await;
			}
		}

		// Leave the folders above while the closure still places the entry there.
		if let Some(root) = entries_to_delete.iter().find(|e| e.id == entry.id) {
			self.shift_entry_totals(root, -1).await;
		}

		let txn = self.db.begin().await?;
		crate::ops::indexing::DatabaseStorage::delete_entries_by_id(&to_delete_ids, &txn).await?;
		txn.commit().await?;
		self.entry_id_cache.remove(&entry.path);

		Ok(())
	}

	async fn run_processors(&self, entry: &EntryRef, _is_new: bool) -> Result<()> {
		use crate::ops::indexing::processor::{
			load_location_processor_config, ContentHashProcessor, ProcessorEntry,
		};
		#[cfg(feature = "speech-to-text")]
		use crate::ops::media::speech::SpeechToTextProcessor;
		use crate::ops::media::{ocr::OcrProcessor, proxy::ProxyProcessor};
		#[cfg(feature = "ffmpeg")]
		use crate::ops::media::{thumbnail::ThumbnailProcessor, thumbstrip::ThumbstripProcessor};

		if entry.is_directory() {
			return Ok(());
		}

		let Some(library) = self.context.get_library(self.library_id).await else {
			return Ok(());
		};

		let proc_config = load_location_processor_config(self.location_id, &self.db)
			.await
			.unwrap_or_default();

		let build_proc_entry = |db: &sea_orm::DatabaseConnection,
		                        entry: &EntryRef|
		 -> std::pin::Pin<
			Box<dyn std::future::Future<Output = Result<ProcessorEntry>> + Send + '_>,
		> {
			let entry = entry.clone();
			let db = db.clone();
			Box::pin(async move {
				let db_entry = entities::entry::Entity::find_by_id(entry.id)
					.one(&db)
					.await?
					.ok_or_else(|| anyhow::anyhow!("Entry not found"))?;

				let mime_type = if let Some(content_id) = db_entry.content_id {
					if let Ok(Some(ci)) = entities::content_identity::Entity::find_by_id(content_id)
						.one(&db)
						.await
					{
						if let Some(mime_id) = ci.mime_type_id {
							if let Ok(Some(mime)) = entities::mime_type::Entity::find_by_id(mime_id)
								.one(&db)
								.await
							{
								Some(mime.mime_type)
							} else {
								None
							}
						} else {
							None
						}
					} else {
						None
					}
				} else {
					None
				};

				Ok(ProcessorEntry {
					id: entry.id,
					uuid: entry.uuid,
					path: entry.path.clone(),
					kind: entry.kind,
					size: db_entry.size as u64,
					content_id: db_entry.content_id,
					mime_type,
				})
			})
		};

		// Content hash (run first - other processors may need the content_id)
		if proc_config
			.watcher_processors
			.iter()
			.any(|c| c.processor_type == "content_hash" && c.enabled)
		{
			let proc_entry = build_proc_entry(&self.db, entry).await?;
			let content_proc = ContentHashProcessor::new(self.library_id);
			match content_proc
				.link(&self.db, &proc_entry, self.context.file_type_registry())
				.await
			{
				Ok(Some(linked)) => self.sync_content_link(&library, &linked).await,
				Ok(None) => {}
				Err(e) => tracing::warn!("Content hash processing failed: {}", e),
			}
		}

		// Thumbnail
		#[cfg(feature = "ffmpeg")]
		if proc_config
			.watcher_processors
			.iter()
			.any(|c| c.processor_type == "thumbnail" && c.enabled)
		{
			let proc_entry = build_proc_entry(&self.db, entry).await?;
			let thumb_proc = ThumbnailProcessor::new(library.clone());
			if thumb_proc.should_process(&proc_entry) {
				if let Err(e) = thumb_proc.process(&self.db, &proc_entry).await {
					tracing::warn!("Thumbnail processing failed: {}", e);
				}
			}
		}

		// Thumbstrip
		#[cfg(feature = "ffmpeg")]
		if proc_config
			.watcher_processors
			.iter()
			.any(|c| c.processor_type == "thumbstrip" && c.enabled)
		{
			let proc_entry = build_proc_entry(&self.db, entry).await?;
			let settings = proc_config
				.watcher_processors
				.iter()
				.find(|c| c.processor_type == "thumbstrip")
				.map(|c| &c.settings);

			let thumbstrip_proc = if let Some(settings) = settings {
				ThumbstripProcessor::new(library.clone())
					.with_settings(settings)
					.unwrap_or_else(|e| {
						tracing::warn!("Failed to parse thumbstrip settings: {}", e);
						ThumbstripProcessor::new(library.clone())
					})
			} else {
				ThumbstripProcessor::new(library.clone())
			};

			if thumbstrip_proc.should_process(&proc_entry) {
				if let Err(e) = thumbstrip_proc.process(&self.db, &proc_entry).await {
					tracing::warn!("Thumbstrip processing failed: {}", e);
				}
			}
		}

		// Proxy
		if proc_config
			.watcher_processors
			.iter()
			.any(|c| c.processor_type == "proxy" && c.enabled)
		{
			let proc_entry = build_proc_entry(&self.db, entry).await?;
			let settings = proc_config
				.watcher_processors
				.iter()
				.find(|c| c.processor_type == "proxy")
				.map(|c| &c.settings);

			let proxy_proc = if let Some(settings) = settings {
				ProxyProcessor::new(library.clone())
					.with_settings(settings)
					.unwrap_or_else(|e| {
						tracing::warn!("Failed to parse proxy settings: {}", e);
						ProxyProcessor::new(library.clone())
					})
			} else {
				ProxyProcessor::new(library.clone())
			};

			if proxy_proc.should_process(&proc_entry) {
				if let Err(e) = proxy_proc.process(&self.db, &proc_entry).await {
					tracing::warn!("Proxy processing failed: {}", e);
				}
			}
		}

		// OCR
		if proc_config
			.watcher_processors
			.iter()
			.any(|c| c.processor_type == "ocr" && c.enabled)
		{
			let proc_entry = build_proc_entry(&self.db, entry).await?;
			let ocr_proc = OcrProcessor::new(library.clone());
			if ocr_proc.should_process(&proc_entry) {
				if let Err(e) = ocr_proc.process(&self.db, &proc_entry).await {
					tracing::warn!("OCR processing failed: {}", e);
				}
			}
		}

		// Speech-to-text
		#[cfg(feature = "speech-to-text")]
		if proc_config
			.watcher_processors
			.iter()
			.any(|c| c.processor_type == "speech_to_text" && c.enabled)
		{
			let proc_entry = build_proc_entry(&self.db, entry).await?;
			let speech_proc = SpeechToTextProcessor::new(library.clone());
			if speech_proc.should_process(&proc_entry) {
				if let Err(e) = speech_proc.process(&self.db, &proc_entry).await {
					tracing::warn!("Speech-to-text processing failed: {}", e);
				}
			}
		}

		Ok(())
	}

	async fn emit_move_event(&self, entry: &EntryRef, old_path: &Path) -> Result<()> {
		let Some(uuid) = entry.uuid else {
			return self.emit_change_event(entry, ChangeType::Moved).await;
		};
		let resources = crate::domain::ResourceManager::new(
			Arc::new(self.db.clone()),
			self.context.events.clone(),
		);
		if let Err(error) = resources
			.emit_resource_events_with_paths(
				"entry",
				vec![uuid],
				&[crate::domain::WingPath::local(old_path)],
			)
			.await
		{
			tracing::warn!(%error, path = %entry.path.display(), "Failed to emit move event");
		}
		Ok(())
	}

	async fn emit_change_event(&self, entry: &EntryRef, change_type: ChangeType) -> Result<()> {
		use crate::domain::ResourceManager;
		use crate::infra::event::Event;

		tracing::debug!(
			"emit_change_event called: {:?} for {} (uuid: {:?})",
			change_type,
			entry.path.display(),
			entry.uuid
		);

		let Some(uuid) = entry.uuid else {
			tracing::warn!(
				"Entry has no UUID, cannot emit {:?} event for {}",
				change_type,
				entry.path.display()
			);
			return Ok(());
		};

		match change_type {
			ChangeType::Deleted => {
				// Emit ResourceDeleted event so frontend can remove from cache using EventEmitter
				tracing::debug!(
					"Emitting ResourceDeleted for persistent delete: {} (id: {})",
					entry.path.display(),
					uuid
				);
				use crate::domain::{resource::EventEmitter, File};
				File::emit_deleted(uuid, &self.context.events);
			}
			ChangeType::Created | ChangeType::Modified | ChangeType::Moved => {
				// Emit ResourceChanged event for UI updates
				tracing::debug!(
					"Emitting ResourceChanged for persistent {:?}: {} (id: {})",
					change_type,
					entry.path.display(),
					uuid
				);
				let resource_manager =
					ResourceManager::new(Arc::new(self.db.clone()), self.context.events.clone());

				if let Err(e) = resource_manager
					.emit_resource_events("entry", vec![uuid])
					.await
				{
					tracing::warn!(
						"Failed to emit resource event for {:?} entry {}: {}",
						change_type,
						entry.path.display(),
						e
					);
				} else {
					tracing::debug!(
						"Successfully emitted ResourceChanged for {:?}: {}",
						change_type,
						entry.path.display()
					);
				}
			}
		}

		Ok(())
	}

	async fn handle_new_directory(&self, path: &Path) -> Result<()> {
		use crate::domain::addressing::WingPath;
		use crate::ops::indexing::{IndexMode, IndexerJob, IndexerJobConfig};

		let Some(library) = self.context.get_library(self.library_id).await else {
			return Ok(());
		};

		let index_mode = if let Ok(Some(loc)) = entities::location::Entity::find()
			.filter(entities::location::Column::Uuid.eq(self.location_id))
			.one(&self.db)
			.await
		{
			match loc.index_mode.as_str() {
				"shallow" => IndexMode::Shallow,
				"content" => IndexMode::Content,
				"deep" => IndexMode::Deep,
				_ => IndexMode::Content,
			}
		} else {
			IndexMode::Content
		};

		let mut config = IndexerJobConfig::new(self.location_id, WingPath::local(path), index_mode);
		config.run_in_background = true;

		let indexer_job = IndexerJob::new(config);

		if let Err(e) = library.jobs().dispatch(indexer_job).await {
			tracing::warn!(
				"Failed to spawn background indexer job for directory {}: {}",
				path.display(),
				e
			);
		} else {
			tracing::debug!(
				"Spawned background indexer job for directory: {}",
				path.display()
			);
		}

		Ok(())
	}
}

// ============================================================================
// IndexPersistence Implementation (Job Pipeline)
// ============================================================================

/// Adapter for using PersistentWriter in the job pipeline.
///
/// The job system expects an `IndexPersistence` trait, but works with `JobContext`
/// instead of `CoreContext`. This adapter wraps `PersistentWriter` and delegates
/// storage operations to `DBWriter`, ensuring both pipelines use identical logic.
pub struct DatabaseAdapterForJob<'a> {
	ctx: &'a JobContext<'a>,
	library_id: Uuid,
	location_root_entry_id: Option<i32>,
	volume_id: i32,
}

impl<'a> DatabaseAdapterForJob<'a> {
	pub fn new(
		ctx: &'a JobContext<'a>,
		library_id: Uuid,
		location_root_entry_id: Option<i32>,
		volume_id: i32,
	) -> Self {
		Self {
			ctx,
			library_id,
			location_root_entry_id,
			volume_id,
		}
	}
}

#[async_trait::async_trait]
impl<'a> IndexPersistence for DatabaseAdapterForJob<'a> {
	async fn store_entry(
		&self,
		entry: &DirEntry,
		_location_id: Option<i32>,
		location_root_path: &Path,
	) -> JobResult<i32> {
		use crate::domain::addressing::WingPath;
		use crate::ops::indexing::database_storage::DatabaseStorage;
		use crate::ops::indexing::state::IndexerState;

		let mut state = IndexerState::new(&WingPath::local(&entry.path));

		// Cache Management: Resolve parent ID if needed (for job pipeline)
		// The job processes entries in hierarchy order, but we still need to ensure
		// the parent ID is cached before creating this entry
		if let Some(parent_path) = entry.path.parent() {
			if !state.entry_id_cache.contains_key(parent_path) {
				if let Ok(Some(parent_id)) =
					DatabaseStorage::resolve_parent_id(self.ctx.library_db(), parent_path).await
				{
					state
						.entry_id_cache
						.insert(parent_path.to_path_buf(), parent_id);
				}
			}
		}

		let entry_id = DatabaseStorage::create_entry(
			&mut state,
			self.ctx.library_db(),
			Some(self.ctx.library()),
			entry,
			self.volume_id,
			location_root_path,
		)
		.await?;

		Ok(entry_id)
	}

	async fn store_content_identity(
		&self,
		entry_id: i32,
		path: &Path,
		cas_id: String,
	) -> JobResult<()> {
		use crate::ops::indexing::database_storage::DatabaseStorage;

		DatabaseStorage::link_to_content_identity(
			self.ctx.library_db(),
			entry_id,
			path,
			cas_id,
			self.ctx.library().core_context().file_type_registry(),
		)
		.await
		.map(|_| ())
	}

	async fn get_existing_entries(
		&self,
		indexing_path: &Path,
	) -> JobResult<HashMap<PathBuf, ExistingEntry>> {
		use crate::infra::db::entities::{directory_paths, entry_closure};
		use sea_orm::{ColumnTrait, EntityTrait, QueryFilter};

		let location_root_entry_id = match self.location_root_entry_id {
			Some(id) => id,
			None => return Ok(HashMap::new()),
		};

		let indexing_path_str = indexing_path.to_string_lossy().to_string();
		let indexing_path_entry_id = match directory_paths::Entity::find()
			.filter(
				directory_paths::Column::EntryId.in_subquery(
					sea_orm::sea_query::Query::select()
						.column(entry_closure::Column::DescendantId)
						.from(entry_closure::Entity)
						.and_where(entry_closure::Column::AncestorId.eq(location_root_entry_id))
						.to_owned(),
				),
			)
			.filter(directory_paths::Column::Path.eq(&indexing_path_str))
			.one(self.ctx.library_db())
			.await
		{
			Ok(Some(dir_record)) => dir_record.entry_id,
			Ok(None) => {
				// Path not found in database - this is either a new directory or a moved one.
				// Return empty to let inode-based move detection handle it, rather than
				// incorrectly loading entries from the entire location root.
				self.ctx.log(format!(
					"Indexing path not found in database: {}, treating as new (move detection via inode)",
					indexing_path_str
				));
				return Ok(HashMap::new());
			}
			Err(e) => {
				return Err(JobError::execution(format!(
					"Failed to query directory_paths: {}",
					e
				)));
			}
		};

		let descendant_ids = entry_closure::Entity::find()
			.filter(entry_closure::Column::AncestorId.eq(indexing_path_entry_id))
			.all(self.ctx.library_db())
			.await
			.map_err(|e| JobError::execution(format!("Failed to query closure table: {}", e)))?
			.into_iter()
			.map(|ec| ec.descendant_id)
			.collect::<Vec<i32>>();

		let mut all_entry_ids = vec![indexing_path_entry_id];
		all_entry_ids.extend(descendant_ids);

		let mut existing_entries: Vec<entities::entry::Model> = Vec::new();
		let chunk_size: usize = 900;
		for chunk in all_entry_ids.chunks(chunk_size) {
			let mut batch = entities::entry::Entity::find()
				.filter(entities::entry::Column::Id.is_in(chunk.to_vec()))
				.all(self.ctx.library_db())
				.await
				.map_err(|e| {
					JobError::execution(format!("Failed to query existing entries: {}", e))
				})?;
			existing_entries.append(&mut batch);
		}

		// Load each parent once. Resolving every file separately costs two queries per path.
		let mut paths = HashMap::new();
		let ids: Vec<_> = existing_entries
			.iter()
			.filter(|entry| entry.kind == 1)
			.map(|entry| entry.id)
			.collect();
		for chunk in ids.chunks(chunk_size) {
			let rows = directory_paths::Entity::find()
				.filter(directory_paths::Column::EntryId.is_in(chunk.iter().copied()))
				.all(self.ctx.library_db())
				.await
				.map_err(|e| JobError::execution(e.to_string()))?;
			paths.extend(
				rows.into_iter()
					.map(|row| (row.entry_id, PathBuf::from(row.path))),
			);
		}
		let mut result = HashMap::with_capacity(existing_entries.len());
		for entry in existing_entries {
			let full_path = if entry.kind == 1 {
				paths.get(&entry.id).cloned()
			} else {
				entry
					.parent_id
					.and_then(|id| paths.get(&id))
					.map(|parent| match &entry.extension {
						Some(ext) => parent.join(format!("{}.{ext}", entry.name)),
						None => parent.join(&entry.name),
					})
			};
			let Some(full_path) = full_path else {
				// A partial cache cannot establish that the file was deleted.
				continue;
			};

			let existing = ExistingEntry {
				id: entry.id,
				kind: match entry.kind {
					0 => EntryKind::File,
					1 => EntryKind::Directory,
					_ => EntryKind::Symlink,
				},
				inode: entry.inode.map(|i| i as u64),
				modified: Some(entry.modified_at.into()),
				size: entry.size as u64,
				created: entry.created_at,
				indexed: entry.indexed_at,
			};
			result.insert(full_path, existing);
		}

		Ok(result)
	}

	async fn update_entry(&self, entry_id: i32, entry: &DirEntry) -> JobResult<()> {
		use crate::ops::indexing::database_storage::DatabaseStorage;

		DatabaseStorage::update_entry(self.ctx.library_db(), entry_id, entry)
			.await
			.map(|_| ())
	}

	fn is_persistent(&self) -> bool {
		true
	}
}
