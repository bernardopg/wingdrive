//! Location Manager - Orchestrates location lifecycle and indexing

use super::{
	claim_root_entry, display_name, given_name, nesting, IndexMode, LocationError, LocationResult,
	ManagedLocation,
};
use crate::{
	domain::addressing::WingPath,
	infra::{
		db::{begin_write, entities},
		event::{Event, EventBus},
		job::{manager::JobManager, traits::Job},
	},
	library::Library,
	ops::indexing::{
		job::{IndexerJob, IndexerJobConfig},
		presence::Presence,
		PathResolver,
	},
};
use sea_orm::{
	ActiveModelTrait, ActiveValue::Set, ColumnTrait, EntityTrait, PaginatorTrait, QueryFilter,
	TransactionTrait,
};
use std::{path::PathBuf, sync::Arc};
use tokio::fs;
use tracing::{debug, error, info, warn};
use uuid::Uuid;

/// Manages locations and their lifecycle
#[derive(Clone)]
pub struct LocationManager {
	events: EventBus,
}

impl LocationManager {
	pub fn new(events: EventBus) -> Self {
		Self { events }
	}

	/// Add a new location to the library
	pub async fn add_location(
		&self,
		library: Arc<Library>,
		wing_path: crate::domain::addressing::WingPath,
		name: Option<String>,
		device_id: i32,
		index_mode: IndexMode,
		action_context: Option<crate::infra::action::context::ActionContext>,
		job_policies: Option<String>,
		volume_manager: &crate::volume::VolumeManager,
	) -> LocationResult<(Uuid, String)> {
		// Canonicalize local physical paths to absolute form before storing.
		// Relative paths break the watcher, volume resolution, and indexer.
		// Only for local device — remote paths can't be resolved locally.
		let wing_path = if wing_path.is_local() {
			if let crate::domain::addressing::WingPath::Physical { device_slug, path } = wing_path {
				let canonical = tokio::fs::canonicalize(&path).await.map_err(|e| {
					LocationError::InvalidPath(format!(
						"Failed to resolve path {}: {}",
						path.display(),
						e
					))
				})?;
				let canonical = crate::common::utils::strip_windows_extended_prefix(canonical);
				crate::domain::addressing::WingPath::Physical {
					device_slug,
					path: canonical,
				}
			} else {
				wing_path
			}
		} else {
			wing_path
		};

		info!("Adding location: {}", wing_path);

		// Validate the path based on type
		match &wing_path {
			crate::domain::addressing::WingPath::Physical { path, .. } => {
				self.validate_physical_path(path).await?;
			}
			crate::domain::addressing::WingPath::Cloud {
				service,
				identifier,
				..
			} => {
				self.validate_cloud_path(&library, *service, identifier)
					.await?;
			}
			crate::domain::addressing::WingPath::Content { .. } => {
				return Err(LocationError::InvalidPath(
					"Content paths cannot be used as locations".to_string(),
				));
			}
			crate::domain::addressing::WingPath::Sidecar { .. } => {
				return Err(LocationError::InvalidPath(
					"Sidecar paths cannot be used as locations".to_string(),
				));
			}
		}

		// Get directory name, path string, and inode from WingPath
		let (directory_name, path_str, inode) = match &wing_path {
			crate::domain::addressing::WingPath::Physical { path, .. } => {
				let name = path
					.file_name()
					.and_then(|n| n.to_str())
					.unwrap_or("Unknown")
					.to_string();
				let path_str = path.to_string_lossy().to_string();

				// Get inode for the directory
				let inode = if path.exists() {
					match std::fs::metadata(path) {
						Ok(metadata) => {
							#[cfg(unix)]
							{
								use std::os::unix::fs::MetadataExt;
								Some(metadata.ino())
							}
							#[cfg(windows)]
							{
								// Windows has file IDs but they're more complex to extract
								// For now, leave as None for Windows
								None::<u64>
							}
						}
						Err(e) => {
							warn!(
								"Failed to get metadata for location root {}: {}",
								path.display(),
								e
							);
							None
						}
					}
				} else {
					None
				};

				(name, path_str, inode)
			}
			crate::domain::addressing::WingPath::Cloud {
				service,
				identifier,
				path,
			} => {
				let name = path
					.split('/')
					.last()
					.filter(|s| !s.is_empty())
					.unwrap_or("Cloud Root")
					.to_string();
				let path_str = format!("{}://{}/{}", service.scheme(), identifier, path);
				(name, path_str, None) // Cloud paths don't have inodes
			}
			_ => unreachable!("Content paths already rejected"),
		};

		// Resolve volume for this location path BEFORE creating the entry
		// Volume detection is required - all locations must have a volume
		if let Some(path) = wing_path.as_local_path() {
			if let Err(error) = volume_manager.detect_volume_of(path).await {
				warn!("Could not detect volumes before adding a location: {error}");
			}
		}
		let volume_id = match volume_manager
			.resolve_volume_for_wdpath(&wing_path, &library)
			.await
		{
			Ok(Some(volume)) => {
				info!("Resolved volume '{}' for location path", volume.name);
				// Ensure volume is in database and get its ID
				volume_manager
					.ensure_volume_in_db(&volume, &library)
					.await
					.map_err(|e| {
						LocationError::Other(format!("Failed to register volume: {}", e))
					})?
			}
			Ok(None) => {
				return Err(LocationError::Other(format!(
					"No volume found for location path: {}. Volume detection is required for all locations.",
					wing_path
				)));
			}
			Err(e) => {
				return Err(LocationError::Other(format!(
					"Failed to resolve volume for location: {}",
					e
				)));
			}
		};

		// One write transaction from the lookup to the insert: a scan of an outer
		// location could otherwise create this folder's entry in between.
		let txn = begin_write(library.db().conn()).await?;
		let root = claim_root_entry(
			&txn,
			device_id,
			&directory_name,
			&path_str,
			index_mode,
			inode,
			Some(volume_id),
		)
		.await?;
		let entry_id = root.entry.id;

		// Create the location record
		let location_id = Uuid::new_v4();
		let display_name = match &wing_path {
			WingPath::Physical { path, .. } => display_name(name, path),
			_ => given_name(name).unwrap_or_else(|| directory_name.clone()),
		};

		let location_model = entities::location::ActiveModel {
			id: sea_orm::ActiveValue::NotSet,
			uuid: Set(location_id),
			device_id: Set(device_id),
			volume_id: Set(Some(volume_id)),
			entry_id: Set(Some(entry_id)),
			name: Set(Some(display_name.clone())),
			index_mode: Set(index_mode.to_string()),
			scan_state: Set("pending".to_string()),
			last_scan_at: Set(None),
			error_message: Set(None),
			total_file_count: Set(0),
			total_byte_size: Set(0),
			job_policies: Set(job_policies), // Save configured policies
			logical_class: Set(None),
			created_at: Set(crate::timestamp::Timestamp::now()),
			updated_at: Set(crate::timestamp::Timestamp::now()),
		};

		let location_record = location_model.insert(&txn).await?;

		// Commit transaction
		txn.commit().await?;
		info!("Created location record with ID: {}", location_record.id);

		// Sync location root entry FIRST (before location) to ensure FK dependency exists
		// Location references entry_id, so entry must exist in sync system before location is synced
		use crate::infra::sync::ChangeType;
		library
			.sync_model_with_db(&root.entry, root.change_type(), library.db().conn())
			.await
			.map_err(|e| {
				warn!("Failed to sync location root entry: {}", e);
				e
			})
			.ok();

		// Now sync location to other devices (has FK relationships: device_id, entry_id)
		library
			.sync_model_with_db(&location_record, ChangeType::Insert, library.db().conn())
			.await
			.map_err(|e| {
				warn!("Failed to sync location: {}", e);
				// Don't fail the operation if sync fails - location was created successfully
				e
			})
			.ok(); // Convert to Option and discard (we already logged the error)

		// Create managed location with path
		// For cloud locations, use the actual cloud path string for proper watcher filtering
		let location_path = match &wing_path {
			crate::domain::addressing::WingPath::Physical { path, .. } => path.clone(),
			crate::domain::addressing::WingPath::Cloud { .. } => PathBuf::from(&path_str),
			_ => unreachable!(),
		};

		let managed_location = ManagedLocation {
			id: location_id,
			name: display_name.clone(),
			path: location_path.clone(),
			device_id,
			library_id: library.id(),
			indexing_enabled: true,
			index_mode,
			watch_enabled: true,
		};

		// Emit legacy event for backwards compatibility
		self.events.emit(Event::LocationAdded {
			library_id: library.id(),
			location_id,
			path: location_path.clone(),
		});

		// Emit resource events via ResourceManager (builds proper domain model)
		let resource_manager = crate::domain::ResourceManager::new(
			std::sync::Arc::new(library.db().conn().clone()),
			std::sync::Arc::new(self.events.clone()),
		);
		if let Err(e) = resource_manager
			.emit_resource_events("location", vec![location_id])
			.await
		{
			warn!("Failed to emit location resource events: {}", e);
		}

		// Start indexing job with action context if index mode is not None
		let job_id = if index_mode != IndexMode::None {
			// Emit indexing started event
			self.events.emit(Event::IndexingStarted { location_id });

			// Get device_id before moving library
			let device_id = library
				.core_context()
				.device_manager
				.device_id()
				.unwrap_or_else(|_| uuid::Uuid::nil());

			match self
				.start_indexing_with_context_and_path(
					library,
					&managed_location,
					wing_path.clone(),
					action_context,
				)
				.await
			{
				Ok(job_id) => {
					info!(
						"Started indexing job {} for location '{}'",
						job_id, display_name
					);

					// Emit job started event
					self.events.emit(Event::JobStarted {
						job_id: job_id.clone(),
						job_type: "Indexing".to_string(),
						device_id,
					});

					job_id
				}
				Err(e) => {
					error!(
						"Failed to start indexing for location '{}': {}",
						display_name, e
					);
					// Return empty job ID if indexing fails
					String::new()
				}
			}
		} else {
			info!(
				"Location '{}' created with IndexMode::None, skipping indexing",
				display_name
			);
			String::new()
		};

		info!("Successfully added location '{}'", display_name);
		Ok((location_id, job_id))
	}

	/// Start indexing for a location
	pub async fn start_indexing(
		&self,
		library: Arc<Library>,
		location: &ManagedLocation,
	) -> LocationResult<String> {
		self.start_indexing_with_context(library, location, None)
			.await
	}

	/// Start indexing for a location with action context
	pub async fn start_indexing_with_context(
		&self,
		library: Arc<Library>,
		location: &ManagedLocation,
		action_context: Option<crate::infra::action::context::ActionContext>,
	) -> LocationResult<String> {
		// Construct WingPath from location
		let device_slug = self.get_device_slug(&library, location.device_id).await?;
		let location_wing_path = WingPath::new(device_slug, location.path.clone());

		self.start_indexing_with_context_and_path(
			library,
			location,
			location_wing_path,
			action_context,
		)
		.await
	}

	/// Start indexing for a location with action context and explicit WingPath
	pub async fn start_indexing_with_context_and_path(
		&self,
		library: Arc<Library>,
		location: &ManagedLocation,
		location_wing_path: WingPath,
		action_context: Option<crate::infra::action::context::ActionContext>,
	) -> LocationResult<String> {
		info!(
			"Starting indexing for location '{}' at {} in mode {:?}",
			location.name, location_wing_path, location.index_mode
		);

		// Update scan state to "scanning"
		self.update_scan_state(&library, location.id, "scanning", None)
			.await?;

		// Create indexer job using new configuration pattern
		let config = IndexerJobConfig::new(
			location.id,
			location_wing_path.clone(),
			location.index_mode.into(),
		);
		let indexer_job = IndexerJob::new(config);

		// Submit to job manager with action context
		let job_manager = library.jobs();
		let job_handle = job_manager
			.dispatch_with_priority(
				indexer_job,
				crate::infra::job::types::JobPriority::NORMAL,
				action_context,
			)
			.await?;
		let job_id = job_handle.id();

		info!(
			"Started indexing job {} for location '{}' at {}",
			job_id, location.name, location_wing_path
		);

		// Nothing else records the outcome: without this monitor the location
		// stays "scanning" with zero files after the job finishes.
		let location_db_id = entities::location::Entity::find()
			.filter(entities::location::Column::Uuid.eq(location.id))
			.one(library.db().conn())
			.await?
			.map(|model| model.id)
			.ok_or(LocationError::LocationNotFound { id: location.id })?;
		let display_path = location_wing_path
			.as_local_path()
			.map(std::path::Path::to_path_buf)
			.unwrap_or_default();
		tokio::spawn(super::monitor_indexing_job(
			job_handle,
			self.events.clone(),
			library,
			location_db_id,
			location.id,
			display_path,
		));

		Ok(job_id.to_string())
	}

	/// Update scan state for a location
	async fn update_scan_state(
		&self,
		library: &Library,
		location_id: Uuid,
		scan_state: &str,
		error_message: Option<String>,
	) -> LocationResult<()> {
		use sea_orm::ActiveValue::Set;

		let location = entities::location::Entity::find()
			.filter(entities::location::Column::Uuid.eq(location_id))
			.one(library.db().conn())
			.await?
			.ok_or_else(|| LocationError::LocationNotFound { id: location_id })?;

		let mut active_location: entities::location::ActiveModel = location.into();
		active_location.scan_state = Set(scan_state.to_string());
		active_location.error_message = Set(error_message);
		if scan_state == "completed" {
			active_location.last_scan_at = Set(Some(crate::timestamp::Timestamp::now()));
		}
		active_location.updated_at = Set(crate::timestamp::Timestamp::now());

		active_location.update(library.db().conn()).await?;
		super::emit_location_changed(library, location_id).await;
		Ok(())
	}

	/// Update location statistics
	pub async fn update_location_stats(
		&self,
		library: &Library,
		location_id: Uuid,
		file_count: i32,
		total_size: i64,
	) -> LocationResult<()> {
		use sea_orm::ActiveValue::Set;

		let location = entities::location::Entity::find()
			.filter(entities::location::Column::Uuid.eq(location_id))
			.one(library.db().conn())
			.await?
			.ok_or_else(|| LocationError::LocationNotFound { id: location_id })?;

		let mut active_location: entities::location::ActiveModel = location.into();
		active_location.total_file_count = Set(file_count as i64);
		active_location.total_byte_size = Set(total_size);
		active_location.updated_at = Set(crate::timestamp::Timestamp::now());

		active_location.update(library.db().conn()).await?;
		super::emit_location_changed(library, location_id).await;
		Ok(())
	}

	/// What paths call the device with this ID
	async fn get_device_slug(&self, library: &Library, device_id: i32) -> LocationResult<String> {
		let device = entities::device::Entity::find_by_id(device_id)
			.one(library.db().conn())
			.await?
			.ok_or_else(|| LocationError::Other(format!("Device {} not found", device_id)))?;

		Ok(device.path_name())
	}

	/// Validate a physical filesystem path before creating a location
	async fn validate_physical_path(&self, path: &PathBuf) -> LocationResult<()> {
		// Check if path exists
		if !path.exists() {
			return Err(LocationError::PathNotFound { path: path.clone() });
		}

		// Check if it's a directory
		let metadata = fs::metadata(path).await?;
		if !metadata.is_dir() {
			return Err(LocationError::InvalidPath(
				"Path must be a directory".to_string(),
			));
		}

		// Check if we have read permissions
		match fs::read_dir(path).await {
			Ok(_) => Ok(()),
			Err(e) => match e.kind() {
				std::io::ErrorKind::PermissionDenied => {
					Err(LocationError::PathNotAccessible { path: path.clone() })
				}
				_ => Err(LocationError::Io(e)),
			},
		}
	}

	/// Validate a cloud volume before creating a location
	async fn validate_cloud_path(
		&self,
		library: &Library,
		service: crate::volume::backend::CloudServiceType,
		identifier: &str,
	) -> LocationResult<()> {
		// Check if volume exists in database by matching service and identifier
		// The mount_point field contains the identity info like "s3://bucket-name"
		let expected_mount_point = format!("{}://{}", service.scheme(), identifier);

		let db = library.db().conn();
		let volume = entities::volume::Entity::find()
			.filter(entities::volume::Column::MountPoint.eq(expected_mount_point.clone()))
			.one(db)
			.await
			.map_err(|e| LocationError::Other(format!("Database error: {}", e)))?
			.ok_or_else(|| {
				LocationError::Other(format!("Cloud volume {} not found", expected_mount_point))
			})?;

		// TODO: Validate that we can connect to the volume
		// This would require accessing the VolumeManager and VolumeBackend

		Ok(())
	}

	/// Tells the enclosing location which disks a nested one was indexed from.
	///
	/// That record goes with the row of the nested location. While such a disk is away
	/// its folder looks emptied, and the outer location is about to scan it.
	async fn hand_over_disks(&self, library: &Library, location_id: Uuid) -> LocationResult<()> {
		let db = library.db().conn();
		let roots = nesting::Roots::beside(db, location_id).await?;
		let Some(outer) = roots
			.get(location_id)
			.and_then(|root| roots.enclosing(root.path()))
		else {
			return Ok(());
		};
		// An outer location whose own disk is away does not scan at all.
		if let Ok(presence) = Presence::check(library, outer.uuid, outer.path()).await {
			if let Err(e) = presence.remember(db).await {
				warn!("Failed to save the disks of location {}: {}", outer.uuid, e);
			}
		}
		Ok(())
	}

	/// Removes a location and the entries no other location needs.
	///
	/// Entries an enclosing location indexes stay as they are, and the trees of
	/// locations nested in this one stand on their own afterwards. Returns whether
	/// an enclosing location kept the entries, because its rules now apply to them.
	pub async fn remove_location(
		&self,
		library: &Library,
		location_id: Uuid,
	) -> LocationResult<bool> {
		use sea_orm::{ActiveValue::NotSet, Set};

		info!("Removing location {}", location_id);
		self.hand_over_disks(library, location_id).await?;

		// Take the write lock up front: the transaction reads before it writes,
		// and a deferred one fails with "database is locked" as soon as an
		// indexer commits in between.
		let txn = begin_write(library.db().conn()).await?;

		// Find the location
		let location = entities::location::Entity::find()
			.filter(entities::location::Column::Uuid.eq(location_id))
			.one(&txn)
			.await?
			.ok_or_else(|| LocationError::LocationNotFound { id: location_id })?;

		// The row goes first, so that it no longer counts as a user of its entries.
		entities::location::Entity::delete_by_id(location.id)
			.exec(&txn)
			.await?;

		let removal = match location.entry_id {
			Some(entry_id) => {
				let removal = nesting::remove_location_tree(&txn, entry_id).await?;
				if removal.is_none() && location.index_mode != "none" {
					nesting::touch_tree(&txn, entry_id).await?;
				}
				removal
			}
			None => Some(Default::default()),
		};

		// Create tombstone for the location
		let tombstone = entities::device_state_tombstone::ActiveModel {
			id: NotSet,
			model_type: Set("location".to_string()),
			record_uuid: Set(location_id),
			device_id: Set(location.device_id),
			deleted_at: Set(crate::timestamp::Timestamp::now().into()),
		};

		use sea_orm::sea_query::OnConflict;
		entities::device_state_tombstone::Entity::insert(tombstone)
			.on_conflict(
				OnConflict::columns(vec![
					entities::device_state_tombstone::Column::ModelType,
					entities::device_state_tombstone::Column::RecordUuid,
					entities::device_state_tombstone::Column::DeviceId,
				])
				.do_nothing()
				.to_owned(),
			)
			.exec(&txn)
			.await?;

		// Commit transaction
		txn.commit().await?;

		// Peers delete the rest of the tree themselves when they get the tombstone.
		let kept = removal.is_none();
		if let Some(removal) = removal {
			removal.sync_released(library).await;
		}

		// Emit legacy event
		self.events.emit(Event::LocationRemoved {
			library_id: library.id(),
			location_id,
		});

		// Emit generic resource deleted event (normalized cache) using EventEmitter
		use crate::domain::{resource::EventEmitter, Location};
		Location::emit_deleted(location_id, &self.events);

		info!("Successfully removed location {}", location_id);
		Ok(kept)
	}

	/// List all locations for a library
	pub async fn list_locations(&self, library: &Library) -> LocationResult<Vec<ManagedLocation>> {
		let locations = entities::location::Entity::find()
			.all(library.db().conn())
			.await?;

		let mut managed_locations = Vec::new();
		for loc in locations {
			// Skip locations without entry_id (not yet synced)
			let Some(entry_id) = loc.entry_id else {
				continue;
			};
			let path = PathResolver::get_full_path(library.db().conn(), entry_id).await?;
			managed_locations.push(ManagedLocation {
				id: loc.uuid,
				name: loc.name.unwrap_or_else(|| "Unknown".to_string()),
				path,
				device_id: loc.device_id,
				library_id: library.id(),
				indexing_enabled: true,
				index_mode: loc.index_mode.parse().unwrap_or(IndexMode::Deep),
				watch_enabled: true,
			});
		}

		Ok(managed_locations)
	}

	/// Rescan a location
	pub async fn rescan_location(
		&self,
		library: Arc<Library>,
		location_id: Uuid,
		force: bool,
	) -> LocationResult<String> {
		info!("Rescanning location {} (force: {})", location_id, force);

		// Get the location
		let location = entities::location::Entity::find()
			.filter(entities::location::Column::Uuid.eq(location_id))
			.one(library.db().conn())
			.await?
			.ok_or_else(|| LocationError::LocationNotFound { id: location_id })?;

		// Skip if location doesn't have entry_id yet (not synced)
		let entry_id = location
			.entry_id
			.ok_or_else(|| LocationError::Other("Location entry not yet synced".to_string()))?;

		let path = PathResolver::get_full_path(library.db().conn(), entry_id).await?;

		let managed_location = ManagedLocation {
			id: location.uuid,
			name: location.name.unwrap_or_else(|| "Unknown".to_string()),
			path,
			device_id: location.device_id,
			library_id: library.id(),
			indexing_enabled: true,
			index_mode: location.index_mode.parse().unwrap_or(IndexMode::Deep),
			watch_enabled: true,
		};

		// Start indexing (the indexer will handle incremental updates unless force is true)
		self.start_indexing(library, &managed_location).await
	}
}

impl std::str::FromStr for IndexMode {
	type Err = String;

	fn from_str(s: &str) -> Result<Self, Self::Err> {
		match s {
			"none" => Ok(IndexMode::None),
			"shallow" => Ok(IndexMode::Shallow),
			"quick" => Ok(IndexMode::Quick),
			"content" => Ok(IndexMode::Content),
			"deep" => Ok(IndexMode::Deep),
			"full" => Ok(IndexMode::Full),
			_ => Err(format!("Unknown index mode: {}", s)),
		}
	}
}

/// Update location and its root entry to reference a volume.
///
/// This is the "lazy resolution" promised in migration comments.
/// Called when a volume is first detected for a location during indexing.
pub async fn update_location_volume_id(
	db: &sea_orm::DatabaseConnection,
	location_id: i32,
	entry_id: Option<i32>,
	volume_id: i32,
) -> Result<(), sea_orm::DbErr> {
	use sea_orm::{ColumnTrait, EntityTrait, QueryFilter};

	// Update location
	entities::location::Entity::update_many()
		.filter(entities::location::Column::Id.eq(location_id))
		.col_expr(
			entities::location::Column::VolumeId,
			sea_orm::sea_query::Expr::value(volume_id),
		)
		.exec(db)
		.await?;

	// CRITICAL: Also update location's root entry
	// Without this, root entry has volume_id=NULL and won't sync
	if let Some(entry_id) = entry_id {
		entities::entry::Entity::update_many()
			.filter(entities::entry::Column::Id.eq(entry_id))
			.col_expr(
				entities::entry::Column::VolumeId,
				sea_orm::sea_query::Expr::value(volume_id),
			)
			.exec(db)
			.await?;
	}

	Ok(())
}

/// Check for locations with NULL volume_id and return health report
pub async fn validate_locations_health(
	library: &crate::library::Library,
) -> Result<LocationHealthReport, sea_orm::DbErr> {
	use sea_orm::{ColumnTrait, EntityTrait, PaginatorTrait, QueryFilter};

	let total = entities::location::Entity::find()
		.count(library.db().conn())
		.await?;

	let null_volume_id = entities::location::Entity::find()
		.filter(entities::location::Column::VolumeId.is_null())
		.all(library.db().conn())
		.await?;

	if !null_volume_id.is_empty() {
		tracing::warn!(
			count = null_volume_id.len(),
			total = total,
			"Found locations with NULL volume_id - these locations may have indexing/sync issues until their volumes are mounted and re-indexed"
		);

		for loc in &null_volume_id {
			tracing::debug!(
				location_id = loc.id,
				location_name = ?loc.name,
				"Location missing volume_id - mount the volume and trigger a re-index to resolve"
			);
		}
	}

	Ok(LocationHealthReport {
		total: total as usize,
		healthy: total as usize - null_volume_id.len(),
		missing_volume_id: null_volume_id,
	})
}

/// Health report for locations in a library
#[derive(Debug)]
pub struct LocationHealthReport {
	pub total: usize,
	pub healthy: usize,
	pub missing_volume_id: Vec<entities::location::Model>,
}
