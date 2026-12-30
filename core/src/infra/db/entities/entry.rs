//! Entry entity

use sea_orm::{entity::prelude::*, ConnectionTrait, DbBackend, Statement};
use serde::{Deserialize, Serialize};

use crate::infra::sync::Syncable;

#[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel, Serialize, Deserialize)]
#[sea_orm(table_name = "entries")]
pub struct Model {
	#[sea_orm(primary_key)]
	pub id: i32,
	pub uuid: Option<Uuid>, // Always present (assigned during indexing for UI caching compatibility)
	pub name: String,
	pub kind: i32,                 // Entry type: 0=File, 1=Directory, 2=Symlink
	pub extension: Option<String>, // File extension (without dot), None for directories
	pub metadata_id: Option<i32>,  // Optional - only when user adds metadata
	pub content_id: Option<i32>,   // Optional - for deduplication
	pub size: i64,
	pub aggregate_size: i64, // Total size including all children (for directories)
	pub child_count: i32,    // Total number of direct children
	pub file_count: i32,     // Total number of files in this directory and subdirectories
	pub created_at: crate::timestamp::Timestamp,
	pub modified_at: crate::timestamp::Timestamp,
	pub accessed_at: Option<crate::timestamp::Timestamp>,
	pub indexed_at: Option<crate::timestamp::Timestamp>, // When this entry was indexed/synced (for watermark tracking)
	pub permissions: Option<String>,                     // Unix permissions as string
	pub inode: Option<i64>, // Platform-specific file identifier for change detection
	pub parent_id: Option<i32>, // Reference to parent entry for hierarchical relationships
	pub volume_id: Option<i32>, // Volume this entry is on (ownership inherited from volume's device)
}

#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {
	#[sea_orm(
		belongs_to = "super::user_metadata::Entity",
		from = "Column::MetadataId",
		to = "super::user_metadata::Column::Id"
	)]
	UserMetadata,
	#[sea_orm(
		belongs_to = "super::content_identity::Entity",
		from = "Column::ContentId",
		to = "super::content_identity::Column::Id"
	)]
	ContentIdentity,
	#[sea_orm(belongs_to = "Entity", from = "Column::ParentId", to = "Column::Id")]
	Parent,
	#[sea_orm(
		belongs_to = "super::volume::Entity",
		from = "Column::VolumeId",
		to = "super::volume::Column::Id"
	)]
	Volume,
}

impl Related<super::user_metadata::Entity> for Entity {
	fn to() -> RelationDef {
		Relation::UserMetadata.def()
	}
}

impl Related<super::content_identity::Entity> for Entity {
	fn to() -> RelationDef {
		Relation::ContentIdentity.def()
	}
}

impl Related<super::volume::Entity> for Entity {
	fn to() -> RelationDef {
		Relation::Volume.def()
	}
}

impl ActiveModelBehavior for ActiveModel {}

// Syncable Implementation
impl crate::infra::sync::Syncable for Model {
	const SYNC_MODEL: &'static str = "entry";

	fn sync_id(&self) -> Uuid {
		self.uuid.unwrap_or_else(|| Uuid::from_bytes([0; 16]))
	}

	fn version(&self) -> i64 {
		// Entry sync is state-based, version not needed
		1
	}

	fn exclude_fields() -> Option<&'static [&'static str]> {
		Some(&["id", "indexed_at"]) // Exclude PK and indexed_at (set locally)
	}

	fn sync_depends_on() -> &'static [&'static str] {
		// Entries depend on volume, content_identity, and user_metadata to ensure FK references
		// exist before entries arrive. parent_id is self-reference (handled via closure rebuild).
		// This prevents entries arriving with FK references that don't exist yet.
		&["volume", "content_identity", "user_metadata"]
	}

	fn foreign_key_mappings() -> Vec<crate::infra::sync::FKMapping> {
		// All FKs use dependency tracking - NEVER set to NULL on missing reference
		// Source data with NULL values is handled correctly (null UUID → null FK)
		vec![
			crate::infra::sync::FKMapping::new("volume_id", "volumes"),
			crate::infra::sync::FKMapping::new("parent_id", "entries"),
			crate::infra::sync::FKMapping::new("metadata_id", "user_metadata"),
			crate::infra::sync::FKMapping::new("content_id", "content_identities"),
		]
	}

	// FK Lookup Methods (entry is FK target for parent_id self-reference and locations)
	async fn lookup_id_by_uuid(
		uuid: Uuid,
		db: &DatabaseConnection,
	) -> Result<Option<i32>, sea_orm::DbErr> {
		use sea_orm::{ColumnTrait, EntityTrait, QueryFilter};
		Ok(Entity::find()
			.filter(Column::Uuid.eq(Some(uuid)))
			.one(db)
			.await?
			.map(|e| e.id))
	}

	async fn lookup_uuid_by_id(
		id: i32,
		db: &DatabaseConnection,
	) -> Result<Option<Uuid>, sea_orm::DbErr> {
		Ok(Entity::find_by_id(id).one(db).await?.and_then(|e| e.uuid))
	}

	async fn batch_lookup_ids_by_uuids(
		uuids: std::collections::HashSet<Uuid>,
		db: &DatabaseConnection,
	) -> Result<std::collections::HashMap<Uuid, i32>, sea_orm::DbErr> {
		use sea_orm::{ColumnTrait, EntityTrait, QueryFilter};
		if uuids.is_empty() {
			return Ok(std::collections::HashMap::new());
		}
		let uuid_opts: Vec<Option<Uuid>> = uuids.into_iter().map(Some).collect();
		let records = Entity::find()
			.filter(Column::Uuid.is_in(uuid_opts))
			.all(db)
			.await?;
		Ok(records
			.into_iter()
			.filter_map(|r| r.uuid.map(|u| (u, r.id)))
			.collect())
	}

	async fn batch_lookup_uuids_by_ids(
		ids: std::collections::HashSet<i32>,
		db: &DatabaseConnection,
	) -> Result<std::collections::HashMap<i32, Uuid>, sea_orm::DbErr> {
		use sea_orm::{ColumnTrait, EntityTrait, QueryFilter};
		if ids.is_empty() {
			return Ok(std::collections::HashMap::new());
		}
		let records = Entity::find().filter(Column::Id.is_in(ids)).all(db).await?;
		Ok(records
			.into_iter()
			.filter_map(|r| r.uuid.map(|u| (r.id, u)))
			.collect())
	}

	// Post-backfill hook to rebuild entry_closure table
	async fn post_backfill_rebuild(db: &DatabaseConnection) -> Result<(), sea_orm::DbErr> {
		Self::rebuild_all_entry_closures(db).await
	}

	fn to_sync_json(&self) -> Result<serde_json::Value, serde_json::Error> {
		// Serialize to JSON with field exclusions
		let mut value = serde_json::to_value(self)?;

		// Apply field exclusions
		if let Some(excluded) = Self::exclude_fields() {
			if let Some(obj) = value.as_object_mut() {
				for field in excluded {
					obj.remove(*field);
				}
			}
		}

		// Note: FK mapping to UUIDs will be done by the sync system
		// when broadcasting, not here. This is because we need database
		// access to look up UUIDs, which isn't available in this trait method.
		//
		// Note: directory_path enrichment is now handled automatically by
		// sync_helpers.rs for all directories during broadcast.

		Ok(value)
	}

	/// Query entries for sync backfill
	///
	/// Note: This method handles FK to UUID conversion internally before returning.
	async fn query_for_sync(
		device_id: Option<Uuid>,
		since: Option<crate::timestamp::Timestamp>,
		cursor: Option<(crate::timestamp::Timestamp, Uuid)>,
		batch_size: usize,
		db: &DatabaseConnection,
	) -> Result<Vec<(Uuid, serde_json::Value, crate::timestamp::Timestamp)>, sea_orm::DbErr> {
		use crate::infra::sync::Syncable;
		use sea_orm::{ColumnTrait, Condition, EntityTrait, QueryFilter, QueryOrder, QuerySelect};

		let mut query = Entity::find();

		// Filter by device ownership if specified (critical for device-owned data sync)
		// Entries reference volumes, which reference devices - join through the chain
		if let Some(owner_device_uuid) = device_id {
			tracing::debug!(
				device_uuid = %owner_device_uuid,
				"Filtering entries by volume ownership"
			);

			// Join through volume to filter by device ownership
			// This allows volume ownership changes to automatically transfer all entries
			use sea_orm::JoinType;
			query = query
				.join(JoinType::InnerJoin, super::entry::Relation::Volume.def())
				.filter(super::volume::Column::DeviceId.eq(owner_device_uuid));

			// Check how many entries match for debugging
			let count_with_device = query.clone().count(db).await?;

			tracing::debug!(
				entries_with_device = count_with_device,
				"Entries matching device ownership through volume"
			);

			if count_with_device == 0 {
				// A device without locations owns no entries; that is a normal answer.
				tracing::debug!(
					device_uuid = %owner_device_uuid,
					"No entries found for device, returning empty"
				);
				return Ok(Vec::new());
			}
		}

		// Filter by watermark timestamp if specified
		// Use indexed_at (when we indexed/synced) not modified_at (file modification time)
		if let Some(since_time) = since {
			query = query.filter(Column::IndexedAt.gte(since_time));
		}

		// Cursor-based pagination with tie-breaker
		// WHERE (indexed_at > cursor_ts) OR (indexed_at = cursor_ts AND uuid > cursor_uuid)
		if let Some((cursor_ts, cursor_uuid)) = cursor {
			query = query.filter(
				Condition::any().add(Column::IndexedAt.gt(cursor_ts)).add(
					Condition::all()
						.add(Column::IndexedAt.eq(cursor_ts))
						.add(Column::Uuid.gt(cursor_uuid)),
				),
			);
		}

		// Order by indexed_at + uuid for deterministic pagination
		query = query
			.order_by_asc(Column::IndexedAt)
			.order_by_asc(Column::Uuid);

		// Apply batch limit
		query = query.limit(batch_size as u64);

		let results = query.all(db).await?;

		tracing::debug!(
			result_count = results.len(),
			batch_size = batch_size,
			"Query executed, returning results"
		);

		// Batch lookup directory paths for all directories to avoid N+1 queries
		let directory_ids: Vec<i32> = results
			.iter()
			.filter(|e| e.kind == 1) // Directory
			.map(|e| e.id)
			.collect();

		let directory_paths_map: std::collections::HashMap<i32, String> =
			if !directory_ids.is_empty() {
				super::directory_paths::Entity::find()
					.filter(super::directory_paths::Column::EntryId.is_in(directory_ids))
					.all(db)
					.await?
					.into_iter()
					.map(|dp| (dp.entry_id, dp.path))
					.collect()
			} else {
				std::collections::HashMap::new()
			};

		// Serialize each row to JSON with its UUID and timestamp.
		let mut staged: Vec<(Uuid, serde_json::Value, crate::timestamp::Timestamp)> =
			Vec::with_capacity(results.len());

		for entry in results {
			let uuid = match entry.uuid {
				Some(u) => u,
				None => continue,
			};

			// The sync cursor filters/orders on `indexed_at`, so a row with a
			// NULL `indexed_at` would emit a cursor the next query predicate
			// doesn't represent. Skip them — the indexed_at backfill migration
			// populated every existing row, so this should be unreachable.
			let indexed_at = match entry.indexed_at {
				Some(ts) => ts,
				None => {
					tracing::warn!(
						uuid = %uuid,
						"Entry has NULL indexed_at; skipping sync until it's populated"
					);
					continue;
				}
			};

			let mut json = match entry.to_sync_json() {
				Ok(j) => j,
				Err(e) => {
					tracing::warn!(error = %e, uuid = %uuid, "Failed to serialize entry for sync");
					continue;
				}
			};

			// For directories, include the absolute path from directory_paths
			// so receiving devices get identical paths for universal addressing.
			if entry.kind == 1 {
				if let Some(path) = directory_paths_map.get(&entry.id) {
					if let Some(obj) = json.as_object_mut() {
						obj.insert(
							"directory_path".to_string(),
							serde_json::Value::String(path.clone()),
						);
					}
				}
			}

			staged.push((uuid, json, indexed_at));
		}

		// Batch-convert FK integer IDs to UUIDs one FK type at a time across
		// the whole batch — single DB round trip per FK, not per record × FK.
		// Any record that fails resolution (missing target, bad value) is
		// dropped before we return so peers never see a sender-local int.
		let fk_mappings = <Model as Syncable>::foreign_key_mappings();
		if !fk_mappings.is_empty() && !staged.is_empty() {
			let mut payloads: Vec<serde_json::Value> =
				staged.iter().map(|(_, json, _)| json.clone()).collect();
			let mut failed_indices: std::collections::HashSet<usize> =
				std::collections::HashSet::new();

			for fk in &fk_mappings {
				match crate::infra::sync::fk_mapper::convert_fks_to_uuids_batch(
					&mut payloads,
					fk,
					db,
				)
				.await
				{
					Ok(failed) => failed_indices.extend(failed),
					Err(e) => {
						tracing::warn!(
							error = %e,
							fk_field = fk.local_field,
							"Batch FK conversion failed for entries"
						);
						return Err(sea_orm::DbErr::Custom(format!(
							"Entry FK batch conversion failed: {}",
							e
						)));
					}
				}
			}

			staged = staged
				.into_iter()
				.zip(payloads.into_iter())
				.enumerate()
				.filter_map(|(idx, ((uuid, _, ts), resolved))| {
					if failed_indices.contains(&idx) {
						tracing::warn!(
							uuid = %uuid,
							"Dropping entry with unresolved FK from sync batch"
						);
						None
					} else {
						Some((uuid, resolved, ts))
					}
				})
				.collect();
		}

		Ok(staged)
	}

	/// Apply state change - already implemented in Model impl block below
	async fn apply_state_change(
		data: serde_json::Value,
		db: &DatabaseConnection,
	) -> Result<(), sea_orm::DbErr> {
		Model::apply_state_change(data, db).await
	}

	/// Deletes the entry that its owner deleted, and only that one.
	///
	/// The owner sends a deletion for each entry. One without its own is still there: it was moved
	/// out of the folder before, and the word about that can come later than this one.
	async fn apply_deletion(uuid: Uuid, db: &DatabaseConnection) -> Result<(), sea_orm::DbErr> {
		let entry = match Entity::find().filter(Column::Uuid.eq(uuid)).one(db).await? {
			Some(e) => e,
			None => return Ok(()), // Already deleted, idempotent
		};

		let txn = crate::infra::db::begin_write(db).await?;
		crate::location::nesting::remove_entry(&txn, entry.id).await?;
		txn.commit().await
	}
}

/// Matches the stored extension of a file whose path ends in `extension`.
///
/// Extensions keep their case, so a path rebuilt from an entry is the real one on
/// case-sensitive file systems. Rows indexed before that stored the lowercase
/// form; accepting it finds them until a rescan rewrites them.
pub fn extension_lookup(extension: &str) -> sea_orm::sea_query::SimpleExpr {
	let lowercase = extension.to_lowercase();
	if lowercase == extension {
		Column::Extension.eq(extension)
	} else {
		Column::Extension.is_in([extension.to_string(), lowercase])
	}
}

/// Matches files whose extension equals `extension` in any case, for filters that
/// treat "JPG" and "jpg" as one type.
pub fn extension_eq_ignore_case(extension: &str) -> sea_orm::sea_query::SimpleExpr {
	use sea_orm::{
		sea_query::{Expr, Func},
		ExprTrait,
	};
	Expr::expr(Func::lower(Expr::col((Entity, Column::Extension)))).eq(extension.to_lowercase())
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum EntryKind {
	File = 0,
	Directory = 1,
	Symlink = 2,
}

impl From<i32> for EntryKind {
	fn from(value: i32) -> Self {
		match value {
			0 => EntryKind::File,
			1 => EntryKind::Directory,
			2 => EntryKind::Symlink,
			_ => EntryKind::File, // Default fallback
		}
	}
}

impl From<EntryKind> for i32 {
	fn from(kind: EntryKind) -> Self {
		kind as i32
	}
}

impl Model {
	/// Get the entry kind as enum
	pub fn entry_kind(&self) -> EntryKind {
		EntryKind::from(self.kind)
	}

	/// Apply device-owned state change (idempotent upsert)
	///
	/// Entries are device-owned, so we use state-based replication:
	/// - No HLC ordering needed (only owner modifies)
	/// - Idempotent upsert by UUID
	/// - Last state wins (no conflict resolution needed)
	///
	/// # Foreign Key Mapping
	///
	/// The incoming JSON contains UUIDs for FKs (parent_uuid, metadata_uuid, content_uuid).
	/// These must be mapped to local integer IDs before deserialization.
	///
	/// # Directory Paths
	///
	/// If this is a directory entry, we create or update its entry in the directory_paths table
	/// after upsert using the local filesystem paths.
	///
	/// # Errors
	///
	/// Returns error if:
	/// - JSON deserialization fails
	/// - Database upsert fails
	/// - Foreign key constraints violated (metadata_id, content_id, or parent_id not found)
	pub async fn apply_state_change(
		data: serde_json::Value,
		db: &DatabaseConnection,
	) -> Result<(), sea_orm::DbErr> {
		// Map UUID FKs to local integer IDs
		let data = crate::infra::sync::fk_mapper::map_sync_json_to_local(
			data,
			<Model as crate::infra::sync::Syncable>::foreign_key_mappings(),
			db,
		)
		.await
		.map_err(|e| sea_orm::DbErr::Custom(format!("FK mapping failed: {}", e)))?;

		// Extract fields from JSON (can't deserialize to Model because id is excluded)
		let obj = data
			.as_object()
			.ok_or_else(|| sea_orm::DbErr::Custom("Entry data is not an object".to_string()))?;

		// Helper to extract field from JSON
		let get_field = |name: &str| -> Result<serde_json::Value, sea_orm::DbErr> {
			obj.get(name)
				.cloned()
				.ok_or_else(|| sea_orm::DbErr::Custom(format!("Missing field: {}", name)))
		};
		let invalid_field = |name: &str, e: serde_json::Error| {
			sea_orm::DbErr::Custom(format!("Invalid {name}: {e}"))
		};

		// Extract UUID (all entries should have UUIDs from indexing)
		let entry_uuid: Option<Uuid> = serde_json::from_value(get_field("uuid")?)
			.map_err(|e| sea_orm::DbErr::Custom(format!("Invalid uuid: {}", e)))?;

		let entry_uuid = entry_uuid.ok_or_else(|| {
			sea_orm::DbErr::Custom(
				"Cannot sync entry without UUID (data consistency error)".to_string(),
			)
		})?;

		// Check if entry was deleted (prevents race condition)
		if Self::is_tombstoned(entry_uuid, db).await? {
			tracing::debug!(uuid = %entry_uuid, "Skipping state change for tombstoned entry");
			return Ok(());
		}

		// Check if entry already exists by UUID
		use sea_orm::{ActiveValue::NotSet, ColumnTrait, EntityTrait, QueryFilter, Set};

		let existing = Entity::find()
			.filter(Column::Uuid.eq(Some(entry_uuid)))
			.one(db)
			.await?;

		// Extract all fields needed for upsert
		let name: String =
			serde_json::from_value(get_field("name")?).map_err(|e| invalid_field("name", e))?;
		let kind: i32 =
			serde_json::from_value(get_field("kind")?).map_err(|e| invalid_field("kind", e))?;
		let extension: Option<String> = serde_json::from_value(get_field("extension")?)
			.map_err(|e| invalid_field("extension", e))?;
		let metadata_id: Option<i32> = serde_json::from_value(get_field("metadata_id")?)
			.map_err(|e| invalid_field("metadata_id", e))?;
		let content_id: Option<i32> = serde_json::from_value(get_field("content_id")?)
			.map_err(|e| invalid_field("content_id", e))?;
		let size: i64 =
			serde_json::from_value(get_field("size")?).map_err(|e| invalid_field("size", e))?;
		let aggregate_size: i64 = serde_json::from_value(get_field("aggregate_size")?)
			.map_err(|e| invalid_field("aggregate_size", e))?;
		let child_count: i32 = serde_json::from_value(get_field("child_count")?)
			.map_err(|e| invalid_field("child_count", e))?;
		let file_count: i32 = serde_json::from_value(get_field("file_count")?)
			.map_err(|e| invalid_field("file_count", e))?;
		let created_at: crate::timestamp::Timestamp =
			serde_json::from_value(get_field("created_at")?)
				.map_err(|e| invalid_field("created_at", e))?;
		let modified_at: crate::timestamp::Timestamp =
			serde_json::from_value(get_field("modified_at")?)
				.map_err(|e| invalid_field("modified_at", e))?;
		let accessed_at: Option<crate::timestamp::Timestamp> =
			serde_json::from_value(get_field("accessed_at")?)
				.map_err(|e| invalid_field("accessed_at", e))?;
		let permissions: Option<String> = serde_json::from_value(get_field("permissions")?)
			.map_err(|e| invalid_field("permissions", e))?;
		let inode: Option<i64> =
			serde_json::from_value(get_field("inode")?).map_err(|e| invalid_field("inode", e))?;
		let parent_id: Option<i32> = serde_json::from_value(get_field("parent_id")?)
			.map_err(|e| invalid_field("parent_id", e))?;
		let volume_id: Option<i32> = serde_json::from_value(get_field("volume_id")?)
			.map_err(|e| invalid_field("volume_id", e))?;

		// Check if parent is tombstoned (prevents orphaned children)
		if let Some(parent) = parent_id {
			// Get parent's UUID to check tombstone
			if let Some(parent_entry) = Entity::find_by_id(parent).one(db).await? {
				if let Some(parent_uuid) = parent_entry.uuid {
					if Self::is_tombstoned(parent_uuid, db).await? {
						tracing::debug!(
							uuid = %entry_uuid,
							parent_uuid = %parent_uuid,
							"Skipping entry - parent is tombstoned"
						);
						return Ok(());
					}
				}
			}
		}

		// A row without a UUID is the entry that the owner has under this name. Nothing else could
		// ever name that row, so an entry that is new here takes it over.
		let entry_kind = EntryKind::from(kind);
		let holder = match (&entry_kind, parent_id) {
			(EntryKind::File | EntryKind::Directory, Some(parent_id)) => {
				let extension = extension.as_deref();
				Self::name_holder(entry_uuid, parent_id, &entry_kind, &name, extension)
					.one(db)
					.await?
			}
			_ => None,
		};
		let (existing, holder) = match (existing, holder) {
			(None, Some(holder)) if holder.uuid.is_none() => (Some(holder), None),
			rows => rows,
		};

		let now = crate::timestamp::Timestamp::now();
		let moved = existing
			.as_ref()
			.is_some_and(|entry| entry.parent_id != parent_id);

		// A discovery-phase state can arrive after the content-phase state that linked
		// the entry. Unchanged size and mtime mean the bytes are the same, so keep the link.
		let content_id = content_id.or_else(|| {
			existing
				.as_ref()
				.filter(|entry| entry.size == size && entry.modified_at == modified_at)
				.and_then(|entry| entry.content_id)
		});
		let active = ActiveModel {
			id: existing.map_or(NotSet, |entry| Set(entry.id)),
			uuid: Set(Some(entry_uuid)),
			name: Set(name.clone()),
			kind: Set(kind),
			extension: Set(extension.clone()),
			metadata_id: Set(metadata_id),
			content_id: Set(content_id),
			size: Set(size),
			aggregate_size: Set(aggregate_size),
			child_count: Set(child_count),
			file_count: Set(file_count),
			created_at: Set(created_at),
			modified_at: Set(modified_at),
			accessed_at: Set(accessed_at),
			indexed_at: Set(Some(now)), // Record when we synced this entry
			permissions: Set(permissions.clone()),
			inode: Set(inode),
			parent_id: Set(parent_id),
			volume_id: Set(volume_id),
		};
		let entry_id = match holder {
			None => active.save(db).await?.id.unwrap(),
			Some(holder) => {
				let txn = crate::infra::db::begin_write(db).await?;
				match &active.id {
					Set(entry_id) if holder.uuid.is_none() => {
						Self::absorb(holder.id, *entry_id, &txn).await?
					}
					_ => Self::set_aside(holder.id, &txn).await?,
				}
				let entry_id = active.save(&txn).await?.id.unwrap();
				txn.commit().await?;
				entry_id
			}
		};

		// Rebuild entry_closure for this synced entry, unless we're inside a
		// backfill apply loop — in that case the post_backfill_rebuild hook
		// does a single bulk rebuild at the end, so per-entry work is wasted.
		if !crate::infra::sync::is_in_backfill() {
			if moved {
				// The rows below came with the old parent; they move along, or a location
				// joined to an outer one would still look empty from there.
				let txn = crate::infra::db::begin_write(db).await?;
				crate::location::nesting::relink(&txn, entry_id, parent_id).await?;
				txn.commit().await?;
			} else {
				Self::rebuild_entry_closure(entry_id, parent_id, db).await?;
			}
		}

		// If this is a directory, create or update its entry in the directory_paths table
		if entry_kind == EntryKind::Directory {
			// Check if path was included in sync data (preferred - ensures identical paths)
			let path_applied = if let Some(path_value) = data.get("directory_path") {
				if let Some(path_str) = path_value.as_str() {
					// Use the synced absolute path directly from owning device
					let dir_path = super::directory_paths::ActiveModel {
						entry_id: Set(entry_id),
						path: Set(path_str.to_string()),
					};
					let stored = super::directory_paths::Entity::find_by_id(entry_id)
						.one(db)
						.await?;

					match stored {
						None => dir_path.insert(db).await.is_ok(),
						Some(stored) if stored.path == path_str => true,
						// The owner only sends the folder that moved, not the ones below it.
						Some(stored) => crate::ops::indexing::PathResolver::move_directory_path(
							db,
							entry_id,
							&stored.path,
							path_str,
						)
						.await
						.is_ok(),
					}
				} else {
					false
				}
			} else {
				false
			};

			// Don't rebuild as fallback during sync - this can overwrite correct paths
			// rebuild_directory_path() sets root paths to just the name ("Downloads")
			// which would overwrite the correct absolute path ("/Users/jamespine/Downloads")
			// Path should either:
			// 1. Be included in sync data (location roots, new code)
			// 2. Be created during local indexing (has full filesystem path)
			// If neither, the path will be missing but won't corrupt existing correct paths
		}

		Ok(())
	}

	/// The row other than `uuid` that has this name in a folder. The unique indexes allow one file
	/// and one folder.
	fn name_holder(
		uuid: Uuid,
		parent_id: i32,
		kind: &EntryKind,
		name: &str,
		extension: Option<&str>,
	) -> Select<Entity> {
		let found = Entity::find()
			.filter(Column::ParentId.eq(parent_id))
			.filter(Column::Name.eq(name))
			.filter(Column::Kind.eq(i32::from(kind.clone())))
			// `uuid <> ?` alone leaves out the rows without one.
			.filter(
				sea_orm::Condition::any()
					.add(Column::Uuid.is_null())
					.add(Column::Uuid.ne(uuid)),
			);
		match (kind, extension) {
			// The name of a folder is whole, whatever dots are in it.
			(EntryKind::Directory, _) => found,
			(_, Some(extension)) => found.filter(Column::Extension.eq(extension)),
			(_, None) => found.filter(Column::Extension.is_null()),
		}
	}

	/// Moves what belongs to the row of a file or folder to another row of the same one, and
	/// deletes it. What is in a folder moves too, except a name that the other row has already.
	async fn absorb<C: ConnectionTrait>(from: i32, to: i32, db: &C) -> Result<(), sea_orm::DbErr> {
		use sea_orm::QuerySelect;

		let inside: Vec<i32> = Entity::find()
			.select_only()
			.column(Column::Id)
			.filter(Column::ParentId.eq(from))
			.into_tuple()
			.all(db)
			.await?;
		for statement in [
			"UPDATE OR IGNORE collection_entry SET entry_id = ? WHERE entry_id = ?",
			"UPDATE sidecar SET source_entry_id = ? WHERE source_entry_id = ?",
			"UPDATE OR IGNORE entries SET parent_id = ? WHERE parent_id = ?",
		] {
			db.execute_raw(Statement::from_sql_and_values(
				DbBackend::Sqlite,
				statement,
				[to.into(), from.into()],
			))
			.await?;
		}
		for id in inside {
			let moved = Entity::find_by_id(id)
				.filter(Column::ParentId.eq(to))
				.one(db)
				.await?;
			match moved {
				Some(_) => crate::location::nesting::relink(db, id, Some(to)).await?,
				None => Self::set_aside(id, db).await?,
			}
		}
		crate::ops::indexing::DatabaseStorage::delete_entries_by_id(&[from], db).await
	}

	/// Takes a file or a folder out of the folder it is in, so that another one can have its name.
	///
	/// The owner holds one of each under a name, so this one was renamed, moved or deleted there,
	/// and the word about it comes after the state of the other one. Deleting it here would take
	/// its collections along, and giving its row to the other one would move them there. The row
	/// waits without a folder: its own state puts it in place, its deletion removes it, and the
	/// next full comparison settles what neither of them did. `indexed_at` stays, because that
	/// comparison leaves out what changed while it ran.
	///
	/// A folder keeps what is in it. After a rename the owner sends the folder alone.
	async fn set_aside<C: ConnectionTrait>(id: i32, db: &C) -> Result<(), sea_orm::DbErr> {
		ActiveModel {
			id: sea_orm::Set(id),
			parent_id: sea_orm::Set(None),
			..Default::default()
		}
		.update(db)
		.await?;
		crate::location::nesting::relink(db, id, None).await
	}

	/// Rebuild entry_closure records for a synced entry
	///
	/// This is critical for maintaining the closure table when entries are synced.
	/// Without this, synced entries only have self-references and cannot be queried
	/// for descendants, which breaks subtree operations and location scoping.
	async fn rebuild_entry_closure(
		entry_id: i32,
		parent_id: Option<i32>,
		db: &DatabaseConnection,
	) -> Result<(), sea_orm::DbErr> {
		use sea_orm::{ConnectionTrait, Set};

		// Delete existing closure records for this entry (as descendant)
		// This ensures we don't have stale relationships if parent changed
		super::entry_closure::Entity::delete_many()
			.filter(super::entry_closure::Column::DescendantId.eq(entry_id))
			.exec(db)
			.await?;

		// Insert self-reference (depth 0)
		let self_closure = super::entry_closure::ActiveModel {
			ancestor_id: Set(entry_id),
			descendant_id: Set(entry_id),
			depth: Set(0),
		};
		self_closure.insert(db).await?;

		// If there's a parent, copy all parent's ancestors
		// This creates the transitive closure relationships
		if let Some(parent_id) = parent_id {
			db.execute_raw(Statement::from_sql_and_values(
				DbBackend::Sqlite,
				r#"
				INSERT INTO entry_closure (ancestor_id, descendant_id, depth)
				SELECT ancestor_id, ?, depth + 1
				FROM entry_closure
				WHERE descendant_id = ?
				"#,
				vec![entry_id.into(), parent_id.into()],
			))
			.await?;

			tracing::debug!(
				entry_id = entry_id,
				parent_id = parent_id,
				"Rebuilt entry_closure for synced entry"
			);
		}

		Ok(())
	}

	/// Creates or updates the entry in the directory_paths table for a directory.
	///
	/// Computes the full path by walking up the parent chain and concatenating
	/// directory names. This is called after syncing a directory entry to ensure
	/// the directory_paths table is correct.
	async fn rebuild_directory_path(
		entry_id: i32,
		parent_id: Option<i32>,
		name: &str,
		db: &DatabaseConnection,
	) -> Result<(), sea_orm::DbErr> {
		use sea_orm::Set;

		// Compute path from parent
		let path = if let Some(parent_id) = parent_id {
			// Get parent's directory path
			match super::directory_paths::Entity::find_by_id(parent_id)
				.one(db)
				.await?
			{
				Some(parent_path) => {
					crate::domain::addressing::join_entry_path(&parent_path.path, name)
				}
				None => {
					// Parent path not found yet - might be syncing out of order
					// This will be fixed by bulk rebuild after backfill completes
					tracing::warn!(
						entry_id = entry_id,
						parent_id = parent_id,
						"Parent directory path not found during sync, deferring rebuild"
					);
					return Ok(());
				}
			}
		} else {
			// Root directory - just use the name
			name.to_string()
		};

		// Upsert directory_paths entry
		let dir_path = super::directory_paths::ActiveModel {
			entry_id: Set(entry_id),
			path: Set(path),
		};

		super::directory_paths::Entity::insert(dir_path)
			.on_conflict(
				sea_orm::sea_query::OnConflict::column(super::directory_paths::Column::EntryId)
					.update_column(super::directory_paths::Column::Path)
					.to_owned(),
			)
			.exec(db)
			.await?;

		Ok(())
	}

	/// Bulk rebuild entire entry_closure table from scratch
	///
	/// This is a safety measure to run after backfill or if the closure table
	/// becomes corrupted. Rebuilds all relationships from the parent_id links.
	pub async fn rebuild_all_entry_closures(db: &DatabaseConnection) -> Result<(), sea_orm::DbErr> {
		tracing::debug!("Starting bulk entry_closure rebuild...");

		// Clear existing closure table
		super::entry_closure::Entity::delete_many().exec(db).await?;

		// 1. Insert all self-references (depth 0)
		db.execute_raw(Statement::from_sql_and_values(
			DbBackend::Sqlite,
			r#"
			INSERT INTO entry_closure (ancestor_id, descendant_id, depth)
			SELECT id, id, 0 FROM entries
			"#,
			vec![],
		))
		.await?;

		// 2. Recursively build parent-child relationships
		// Keep inserting until no new relationships found
		let mut iteration = 0;
		loop {
			let result = db
				.execute_raw(Statement::from_sql_and_values(
					DbBackend::Sqlite,
					r#"
					INSERT OR IGNORE INTO entry_closure (ancestor_id, descendant_id, depth)
					SELECT ec.ancestor_id, e.id, ec.depth + 1
					FROM entries e
					INNER JOIN entry_closure ec ON ec.descendant_id = e.parent_id
					WHERE e.parent_id IS NOT NULL
					  AND NOT EXISTS (
						SELECT 1 FROM entry_closure
						WHERE ancestor_id = ec.ancestor_id
						  AND descendant_id = e.id
					  )
					"#,
					vec![],
				))
				.await?;

			iteration += 1;
			let rows_affected = result.rows_affected();

			tracing::debug!(
				iteration = iteration,
				rows_inserted = rows_affected,
				"entry_closure rebuild iteration"
			);

			if rows_affected == 0 {
				break; // No more relationships to add
			}

			if iteration > 100 {
				return Err(sea_orm::DbErr::Custom(
					"entry_closure rebuild exceeded max iterations - possible cycle".to_string(),
				));
			}
		}

		// Count final relationships
		let total = super::entry_closure::Entity::find().count(db).await?;

		tracing::debug!(
			iterations = iteration,
			total_relationships = total,
			"Bulk entry_closure rebuild complete"
		);

		Ok(())
	}
}

// Register with sync system via inventory
crate::register_syncable_device_owned!(Model, "entry", "entries", with_deletion, with_rebuild);

#[cfg(test)]
mod tests {
	use super::*;
	use sea_orm::QueryTrait;

	/// Every entry that arrives from a peer asks for its name, also in a folder of a million files.
	#[tokio::test]
	async fn the_holder_of_a_name_is_found_through_its_index() {
		let dir = tempfile::tempdir().unwrap();
		let database = crate::infra::db::Database::create(&dir.path().join("library.db"))
			.await
			.unwrap();
		database.migrate().await.unwrap();
		for (kind, extension) in [
			(EntryKind::File, Some("txt")),
			(EntryKind::File, None),
			(EntryKind::Directory, None),
		] {
			let mut query =
				Model::name_holder(Uuid::nil(), 1, &kind, "a", extension).build(DbBackend::Sqlite);
			query.sql = format!("EXPLAIN QUERY PLAN {}", query.sql);
			let plan = database.conn().query_all_raw(query).await.unwrap();
			let plan: Vec<String> = plan
				.iter()
				.map(|row| row.try_get("", "detail").unwrap())
				.collect();
			assert!(plan[0].contains("(parent_id=? AND name=?"), "{plan:?}");
		}
	}
}
