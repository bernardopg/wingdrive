//! Location management - simplified implementation matching core patterns

pub mod backfill;
pub mod manager;
pub mod nesting;
pub(crate) mod relocate;
pub mod replace;

use crate::{
	domain::addressing::WingPath,
	infra::{
		db::{
			begin_write,
			entities::{self, entry::EntryKind},
		},
		event::{Event, EventBus},
		job::{handle::JobHandle, output::IndexedOutput, types::JobStatus},
		sync::ChangeType,
	},
	library::Library,
	ops::indexing::{IndexMode as JobIndexMode, IndexerJob, IndexerJobConfig, PathResolver},
};

use sea_orm::{
	ActiveModelTrait,
	ActiveValue::{NotSet, Set},
	ColumnTrait, ConnectionTrait, EntityTrait, QueryFilter,
};
use serde::{Deserialize, Serialize};
use std::{
	path::{Path, PathBuf},
	sync::Arc,
};
use tokio::fs;
use tracing::{error, info, warn};
use uuid::Uuid;

pub use manager::LocationManager;

/// Location creation arguments (simplified from production version)
#[derive(Debug, Serialize, Deserialize)]
pub struct LocationCreateArgs {
	pub path: PathBuf,
	pub name: Option<String>,
	pub index_mode: IndexMode,
}

/// Location indexing mode
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum IndexMode {
	/// Location exists but is not indexed
	None,
	/// Only scan file/directory structure
	Shallow,
	/// Quick scan (metadata only)
	Quick,
	/// Include content hashing for deduplication
	Content,
	/// Full indexing with content analysis and metadata
	Deep,
	/// Full indexing with all features
	Full,
}

impl From<IndexMode> for JobIndexMode {
	fn from(mode: IndexMode) -> Self {
		match mode {
			IndexMode::None => JobIndexMode::None,
			IndexMode::Shallow => JobIndexMode::Shallow,
			IndexMode::Quick => JobIndexMode::Content,
			IndexMode::Content => JobIndexMode::Content,
			IndexMode::Deep => JobIndexMode::Deep,
			IndexMode::Full => JobIndexMode::Deep,
		}
	}
}

impl From<&str> for IndexMode {
	fn from(s: &str) -> Self {
		match s.to_lowercase().as_str() {
			"none" => IndexMode::None,
			"shallow" => IndexMode::Shallow,
			"quick" => IndexMode::Quick,
			"content" => IndexMode::Content,
			"deep" => IndexMode::Deep,
			"full" => IndexMode::Full,
			_ => IndexMode::Full,
		}
	}
}

impl std::fmt::Display for IndexMode {
	fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		match self {
			IndexMode::None => write!(f, "none"),
			IndexMode::Shallow => write!(f, "shallow"),
			IndexMode::Quick => write!(f, "quick"),
			IndexMode::Content => write!(f, "content"),
			IndexMode::Deep => write!(f, "deep"),
			IndexMode::Full => write!(f, "full"),
		}
	}
}

/// Managed location representation
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ManagedLocation {
	pub id: Uuid,
	pub name: String,
	pub path: PathBuf,
	pub device_id: i32,
	pub library_id: Uuid,
	pub indexing_enabled: bool,
	pub index_mode: IndexMode,
	pub watch_enabled: bool,
}

/// Location management errors
#[derive(Debug, thiserror::Error)]
pub enum LocationError {
	#[error("Database error: {0}")]
	Database(#[from] sea_orm::DbErr),
	#[error("Database error: {0}")]
	DatabaseError(String),
	#[error("Path does not exist: {path}")]
	PathNotFound { path: PathBuf },
	#[error("Path not accessible: {path}")]
	PathNotAccessible { path: PathBuf },
	#[error("Location already exists: {path}")]
	LocationExists { path: PathBuf },
	#[error("Location not found: {id}")]
	LocationNotFound { id: Uuid },
	#[error("IO error: {0}")]
	Io(#[from] std::io::Error),
	#[error("Invalid path: {0}")]
	InvalidPath(String),
	#[error("Job error: {0}")]
	Job(#[from] crate::infra::job::error::JobError),
	#[error("Other error: {0}")]
	Other(String),
}

pub type LocationResult<T> = Result<T, LocationError>;

/// The entry a new location points at.
pub(crate) struct ClaimedRoot {
	pub entry: entities::entry::Model,
	pub created: bool,
}

impl ClaimedRoot {
	fn change_type(&self) -> ChangeType {
		match self.created {
			true => ChangeType::Insert,
			false => ChangeType::Update,
		}
	}
}

/// Finds the entry a new location points at, or creates it.
///
/// A folder has one entry per device. When an outer location already indexed it,
/// the new location shares that entry with everything below it, tags included.
/// Otherwise the entry starts without a parent, and the scan of an outer location
/// joins it to its own tree when it reaches the folder.
///
/// Two locations may point at one folder only while at most one of them indexes
/// it: a new library starts with shortcuts to the usual home folders in mode
/// `none`, and adding one of those for real must work.
pub(crate) async fn claim_root_entry<C: ConnectionTrait>(
	db: &C,
	device_id: i32,
	name: &str,
	path: &str,
	index_mode: IndexMode,
	inode: Option<u64>,
	volume_id: Option<i32>,
) -> LocationResult<ClaimedRoot> {
	let taken = nesting::Roots::load(db, device_id)
		.await?
		.iter()
		.any(|root| {
			root.path() == Path::new(path) && (index_mode == IndexMode::None || root.indexes())
		});
	if taken {
		return Err(LocationError::LocationExists { path: path.into() });
	}

	if let Some(entry) = nesting::folder_entry(db, device_id, path).await? {
		info!("Location at {path} shares entry {} with another", entry.id);
		if let (Some(volume_id), true) = (volume_id, index_mode != IndexMode::None) {
			nesting::set_volume(db, entry.id, volume_id).await?;
		}
		let entry = entities::entry::Entity::find_by_id(entry.id)
			.one(db)
			.await?
			.unwrap_or(entry);
		return Ok(ClaimedRoot {
			entry,
			created: false,
		});
	}

	let now = crate::timestamp::Timestamp::now();
	let entry = entities::entry::ActiveModel {
		uuid: Set(Some(Uuid::new_v4())),
		name: Set(name.to_string()),
		kind: Set(EntryKind::Directory as i32),
		size: Set(0),
		aggregate_size: Set(0),
		child_count: Set(0),
		file_count: Set(0),
		created_at: Set(now),
		modified_at: Set(now),
		indexed_at: Set(Some(now)), // CRITICAL: Must be set for sync to work (enables StateChange emission)
		inode: Set(inode.map(|i| i as i64)),
		parent_id: Set(None),
		volume_id: Set(volume_id),
		..Default::default()
	}
	.insert(db)
	.await?;
	entities::entry_closure::ActiveModel {
		ancestor_id: Set(entry.id),
		descendant_id: Set(entry.id),
		depth: Set(0),
	}
	.insert(db)
	.await?;
	entities::directory_paths::ActiveModel {
		entry_id: Set(entry.id),
		path: Set(path.to_string()),
	}
	.insert(db)
	.await?;
	Ok(ClaimedRoot {
		entry,
		created: true,
	})
}

/// A name that somebody chose. A form that was left empty sends an empty one.
fn given_name(name: Option<String>) -> Option<String> {
	name.filter(|name| !name.trim().is_empty())
}

/// What a location is called: the name it was given, else the name of its folder.
///
/// The root of a drive, such as `D:\`, has no folder name and goes by its path.
fn display_name(name: Option<String>, path: &Path) -> String {
	given_name(name).unwrap_or_else(|| match path.file_name() {
		Some(folder) => folder.to_string_lossy().into_owned(),
		None => match path.to_string_lossy().trim_end_matches(['/', '\\']) {
			"" => path.to_string_lossy().into_owned(),
			drive => drive.to_string(),
		},
	})
}

/// Create a new location and start indexing (simplified for tests - use LocationManager in production)
pub async fn create_location(
	library: Arc<Library>,
	events: &EventBus,
	args: LocationCreateArgs,
	device_id: i32,
) -> LocationResult<i32> {
	let path_str = args
		.path
		.to_str()
		.ok_or_else(|| LocationError::InvalidPath("Non-UTF8 path".to_string()))?;

	// Validate path exists
	if !args.path.exists() {
		return Err(LocationError::PathNotFound { path: args.path });
	}

	if !args.path.is_dir() {
		return Err(LocationError::InvalidPath(
			"Path must be a directory".to_string(),
		));
	}

	let directory_name = args
		.path
		.file_name()
		.and_then(|n| n.to_str())
		.unwrap_or("Unknown")
		.to_string();

	let txn = begin_write(library.db().conn())
		.await
		.map_err(|e| LocationError::DatabaseError(e.to_string()))?;
	let root = claim_root_entry(
		&txn,
		device_id,
		&directory_name,
		path_str,
		args.index_mode,
		None,
		None, // Use LocationManager::add_location for volume detection
	)
	.await?;
	let entry_id = root.entry.id;

	// Create location record
	let location_id = Uuid::new_v4();
	let name = display_name(args.name, &args.path);

	let location_model = entities::location::ActiveModel {
		id: NotSet, // Auto-increment handled by database
		uuid: Set(location_id),
		device_id: Set(device_id),
		volume_id: Set(None), // Resolved lazily on first index
		entry_id: Set(Some(entry_id)),
		name: Set(Some(name.clone())),
		index_mode: Set(args.index_mode.to_string()),
		scan_state: Set("pending".to_string()),
		last_scan_at: Set(None),
		error_message: Set(None),
		total_file_count: Set(0),
		total_byte_size: Set(0),
		job_policies: Set(None), // Use defaults
		logical_class: Set(None),
		created_at: Set(crate::timestamp::Timestamp::now()),
		updated_at: Set(crate::timestamp::Timestamp::now()),
	};

	let location_record = location_model
		.insert(&txn)
		.await
		.map_err(|e| LocationError::DatabaseError(e.to_string()))?;
	let location_db_id = location_record.id;

	// Commit transaction
	txn.commit()
		.await
		.map_err(|e| LocationError::DatabaseError(e.to_string()))?;

	info!("Created location '{}' with ID: {}", name, location_db_id);

	// Emit StateChange events for the root entry, then the location.
	// The raw transaction above doesn't use TransactionManager, so we must emit
	// them ourselves. sync_model_with_db converts local integer FKs (device_id,
	// entry_id, parent_id) to UUIDs; shipping the raw ids let the receiver write
	// this device's integers into its own tables, attributing the location to
	// the wrong device and failing with a FOREIGN KEY error when the location
	// arrived before its root entry. The root goes first so it syncs before
	// its children and the location that points at it.
	library
		.sync_model_with_db(&root.entry, root.change_type(), library.db().conn())
		.await
		.map_err(|e| {
			LocationError::DatabaseError(format!(
				"Failed to emit StateChange for root entry: {}",
				e
			))
		})?;

	library
		.sync_model_with_db(&location_record, ChangeType::Insert, library.db().conn())
		.await
		.map_err(|e| {
			LocationError::DatabaseError(format!("Failed to emit StateChange for location: {}", e))
		})?;

	// Emit location added event (for UI)
	events.emit(Event::LocationAdded {
		library_id: library.id(),
		location_id,
		path: args.path.clone(),
	});

	// Start indexing (simplified - in production this goes through proper job manager)
	start_location_indexing(
		library.clone(),
		events,
		location_db_id,
		location_id,
		args.path,
		args.index_mode,
	)
	.await?;

	Ok(location_db_id)
}

/// Start indexing for a location (production implementation)
async fn start_location_indexing(
	library: Arc<Library>,
	events: &EventBus,
	location_db_id: i32,
	location_uuid: Uuid,
	path: PathBuf,
	index_mode: IndexMode,
) -> LocationResult<()> {
	info!("Starting indexing for location: {}", path.display());

	// Update scan state to "scanning"
	update_location_scan_state(library.clone(), location_db_id, "scanning", None).await?;

	// Emit indexing started event
	events.emit(Event::IndexingStarted {
		location_id: location_uuid,
	});

	// Get device slug for WingPath
	let device_slug = get_device_slug(library.clone()).await?;
	let location_wing_path = WingPath::new(device_slug, path.clone());

	// Create and dispatch indexer job through the proper job manager
	let lib_cfg = library.config().await;
	let idx_cfg = lib_cfg.settings.indexer;
	let mut config = IndexerJobConfig::new(location_uuid, location_wing_path, index_mode.into());
	config.rule_toggles = idx_cfg.into();
	let indexer_job = IndexerJob::new(config);

	match library.jobs().dispatch(indexer_job).await {
		Ok(job_handle) => {
			info!(
				"Successfully dispatched indexer job {} for location: {}",
				job_handle.id(),
				path.display()
			);

			// Monitor job progress asynchronously
			let events_clone = events.clone();
			let library_clone = library.clone();
			let handle_clone = job_handle.clone();

			tokio::spawn(async move {
				monitor_indexing_job(
					handle_clone,
					events_clone,
					library_clone,
					location_db_id,
					location_uuid,
					path,
				)
				.await;
			});
		}
		Err(e) => {
			error!(
				"Failed to dispatch indexer job for {}: {}",
				path.display(),
				e
			);

			// Update scan state to failed
			if let Err(update_err) = update_location_scan_state(
				library.clone(),
				location_db_id,
				"failed",
				Some(e.to_string()),
			)
			.await
			{
				error!("Failed to update scan state: {}", update_err);
			}

			events.emit(Event::IndexingFailed {
				location_id: location_uuid,
				error: e.to_string(),
			});

			return Err(LocationError::Other(format!(
				"Failed to start indexing: {}",
				e
			)));
		}
	}

	Ok(())
}

/// Monitor indexing job progress and update location state accordingly
pub(crate) async fn monitor_indexing_job(
	job_handle: JobHandle,
	events: EventBus,
	library: Arc<Library>,
	location_db_id: i32,
	location_uuid: Uuid,
	path: PathBuf,
) {
	info!(
		"Monitoring indexer job {} for location: {}",
		job_handle.id(),
		path.display()
	);

	// Wait for job completion
	let job_result = job_handle.wait().await;

	match job_result {
		Ok(output) => {
			info!(
				"Indexing completed successfully for location: {}",
				path.display()
			);

			// Parse output to get statistics
			if let Some(indexer_output) = output.as_indexed() {
				if let Err(e) = refresh_location_totals(&library, location_uuid).await {
					error!("Failed to update location stats: {}", e);
				}

				// Update scan state to completed
				if let Err(e) =
					update_location_scan_state(library.clone(), location_db_id, "completed", None)
						.await
				{
					error!("Failed to update scan state: {}", e);
				}

				// Emit completion events
				events.emit(Event::IndexingCompleted {
					location_id: location_uuid,
					total_files: indexer_output.total_files,
					total_dirs: indexer_output.total_dirs,
				});

				events.emit(Event::FilesIndexed {
					library_id: library.id(),
					location_id: location_uuid,
					count: indexer_output.total_files as usize,
				});

				info!(
					"Location indexing completed: {} ({} files, {} dirs, {} bytes)",
					path.display(),
					indexer_output.total_files,
					indexer_output.total_dirs,
					indexer_output.total_bytes
				);
			} else {
				warn!("Job completed but output format was unexpected");

				// Update scan state to completed anyway
				if let Err(e) =
					update_location_scan_state(library.clone(), location_db_id, "completed", None)
						.await
				{
					error!("Failed to update scan state: {}", e);
				}
			}
		}
		// The library closed while the job was paused, which is not a failure.
		Err(_) if !job_handle.status().is_terminal() => {}
		Err(e) => {
			error!("Indexing failed for {}: {}", path.display(), e);

			// Update scan state to failed
			if let Err(update_err) = update_location_scan_state(
				library.clone(),
				location_db_id,
				"failed",
				Some(e.to_string()),
			)
			.await
			{
				error!("Failed to update scan state: {}", update_err);
			}

			events.emit(Event::IndexingFailed {
				location_id: location_uuid,
				error: e.to_string(),
			});
		}
	}
}

/// Scan directory to get basic stats
async fn scan_directory_stats(path: &PathBuf) -> Result<(u64, u64), std::io::Error> {
	let mut file_count = 0u64;
	let mut total_size = 0u64;

	let mut stack = vec![path.clone()];

	while let Some(current_path) = stack.pop() {
		if let Ok(mut entries) = fs::read_dir(&current_path).await {
			while let Ok(Some(entry)) = entries.next_entry().await {
				if let Ok(metadata) = entry.metadata().await {
					if metadata.is_file() {
						file_count += 1;
						total_size += metadata.len();
					} else if metadata.is_dir() {
						stack.push(entry.path());
					}
				}
			}
		}
	}

	Ok((file_count, total_size))
}

/// Update location scan state
async fn update_location_scan_state(
	library: Arc<Library>,
	location_id: i32,
	state: &str,
	error_message: Option<String>,
) -> LocationResult<()> {
	let location = entities::location::Entity::find_by_id(location_id)
		.one(library.db().conn())
		.await?
		.ok_or_else(|| LocationError::LocationNotFound { id: Uuid::nil() })?;

	let uuid = location.uuid;
	let mut active_location: entities::location::ActiveModel = location.into();
	active_location.scan_state = Set(state.to_string());
	active_location.error_message = Set(error_message);
	active_location.updated_at = Set(crate::timestamp::Timestamp::now());

	if state == "completed" {
		active_location.last_scan_at = Set(Some(crate::timestamp::Timestamp::now()));
	}

	active_location.update(library.db().conn()).await?;
	emit_location_changed(&library, uuid).await;
	Ok(())
}

/// Recounts a location after its scan, and the locations around it.
///
/// A scan does not enter the folders of nested locations, so its own counters
/// miss their files. The entries hold all of them.
async fn refresh_location_totals(library: &Library, location: Uuid) -> LocationResult<()> {
	let db = library.db().conn();
	let roots = nesting::Roots::beside(db, location).await?;
	let Some(scanned) = roots.get(location) else {
		return Err(LocationError::LocationNotFound { id: location });
	};
	for root in roots
		.iter()
		.filter(|root| scanned.path().starts_with(root.path()))
	{
		let (files, bytes) = nesting::totals(db, root.entry_id).await?;
		entities::location::ActiveModel {
			id: Set(root.id),
			total_file_count: Set(files),
			total_byte_size: Set(bytes),
			updated_at: Set(crate::timestamp::Timestamp::now()),
			..Default::default()
		}
		.update(db)
		.await?;
		emit_location_changed(library, root.uuid).await;
	}
	Ok(())
}

/// Tells clients a location row changed, so its scan state and counts in the
/// UI follow the database instead of the values seen when it was added.
pub(crate) async fn emit_location_changed(library: &Library, uuid: Uuid) {
	let resource_manager = crate::domain::ResourceManager::new(
		Arc::new(library.db().conn().clone()),
		library.event_bus().clone(),
	);
	if let Err(error) = resource_manager
		.emit_resource_events("location", vec![uuid])
		.await
	{
		warn!(%error, "Failed to emit location resource events");
	}
}

/// Get device slug for current device
async fn get_device_slug(_library: Arc<Library>) -> LocationResult<String> {
	// Get the current device slug from the global state
	let device_slug = crate::device::get_current_device_slug();

	if device_slug.is_empty() {
		return Err(LocationError::InvalidPath(
			"Current device slug not initialized".to_string(),
		));
	}

	Ok(device_slug)
}

/// List all locations for a library
pub async fn list_locations(
	library: Arc<Library>,
) -> LocationResult<Vec<entities::location::Model>> {
	Ok(entities::location::Entity::find()
		.all(library.db().conn())
		.await?)
}

#[cfg(test)]
mod name_tests {
	use super::*;

	#[test]
	fn a_location_goes_by_its_folder_unless_it_was_given_a_name() {
		let folder = Path::new("mnt").join("wb fat").join("wt");
		assert_eq!(display_name(None, &folder), "wt");
		assert_eq!(display_name(None, &folder.join("")), "wt");
		assert_eq!(display_name(Some("Photos".into()), &folder), "Photos");
		for left_empty in ["", " "] {
			assert_eq!(display_name(Some(left_empty.into()), &folder), "wt");
		}
		#[cfg(windows)]
		assert_eq!(display_name(None, Path::new(r"D:\")), "D:");
	}
}
