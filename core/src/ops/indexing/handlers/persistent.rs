//! Persistent event handler
//!
//! Subscribes to filesystem events and routes them to location workers
//! for batched database persistence. Used for indexed locations.
//!
//! ## Characteristics
//!
//! - **Recursive watching**: Processes events for entire directory trees
//! - **Batching**: Events are collected and processed in batches for efficiency
//! - **Location-scoped**: Events are routed to the worker of the innermost watched
//!   location, once per library. Which location's settings apply is decided when the
//!   batch runs, from the database: the watched set lags behind a location that was
//!   just added, removed, moved or whose watcher is off.

use crate::context::CoreContext;
use crate::location::nesting::{Root, Roots};
use crate::ops::indexing::presence::{Presence, Unavailable};
use crate::ops::indexing::responder;
use crate::ops::indexing::rules::RuleToggles;
use crate::service::watcher::FsWatcherService;
use anyhow::Result;
use futures::future::BoxFuture;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::{broadcast, mpsc, RwLock};
use tracing::{debug, error, info, trace, warn};
use uuid::Uuid;
use wing_fs_watcher::FsEvent;

/// Metadata for a watched location
#[derive(Debug, Clone)]
pub struct LocationMeta {
	/// Location UUID
	pub id: Uuid,
	/// Library UUID this location belongs to
	pub library_id: Uuid,
	/// Root path of the location
	pub root_path: PathBuf,
	/// Indexing rule toggles
	pub rule_toggles: RuleToggles,
}

/// Configuration for the persistent event handler
#[derive(Debug, Clone)]
pub struct PersistentHandlerConfig {
	/// Debounce window for batching events (ms)
	pub debounce_window_ms: u64,
	/// Maximum batch size
	pub max_batch_size: usize,
	/// Worker channel buffer size
	pub worker_buffer_size: usize,
}

impl Default for PersistentHandlerConfig {
	fn default() -> Self {
		Self {
			debounce_window_ms: 150,
			max_batch_size: 10000,
			worker_buffer_size: 100000,
		}
	}
}

/// Handler for persistent (database-backed) filesystem events
///
/// Subscribes to `FsWatcher` events, filters by location scope,
/// and routes to per-location workers for batched processing.
pub struct PersistentEventHandler {
	/// Core context for database access
	context: Arc<CoreContext>,
	/// Reference to the filesystem watcher service (set via connect())
	fs_watcher: RwLock<Option<Arc<FsWatcherService>>>,
	/// Registered locations. Two libraries can hold the same folder.
	locations: Arc<RwLock<HashMap<Uuid, LocationMeta>>>,
	/// Per-location worker channels
	workers: Arc<RwLock<HashMap<Uuid, mpsc::Sender<FsEvent>>>>,
	/// Whether the handler is running
	is_running: Arc<AtomicBool>,
	/// Configuration
	config: PersistentHandlerConfig,
}

impl PersistentEventHandler {
	/// Create a new persistent event handler (unconnected)
	///
	/// Call `connect()` to attach to a FsWatcherService before starting.
	pub fn new_unconnected(context: Arc<CoreContext>) -> Self {
		Self {
			context,
			fs_watcher: RwLock::new(None),
			locations: Arc::new(RwLock::new(HashMap::new())),
			workers: Arc::new(RwLock::new(HashMap::new())),
			is_running: Arc::new(AtomicBool::new(false)),
			config: PersistentHandlerConfig::default(),
		}
	}

	/// Create a new persistent event handler (connected)
	pub fn new(context: Arc<CoreContext>, fs_watcher: Arc<FsWatcherService>) -> Self {
		Self {
			context,
			fs_watcher: RwLock::new(Some(fs_watcher)),
			locations: Arc::new(RwLock::new(HashMap::new())),
			workers: Arc::new(RwLock::new(HashMap::new())),
			is_running: Arc::new(AtomicBool::new(false)),
			config: PersistentHandlerConfig::default(),
		}
	}

	/// Connect to a FsWatcherService
	pub async fn connect(&self, fs_watcher: Arc<FsWatcherService>) {
		*self.fs_watcher.write().await = Some(fs_watcher);
	}

	/// Register a location for persistent indexing
	pub async fn add_location(&self, meta: LocationMeta) -> Result<()> {
		let location_id = meta.id;
		let root_path = meta.root_path.clone();

		info!(
			"Registering location {} at {}",
			location_id,
			root_path.display()
		);

		let known = {
			let mut locations = self.locations.write().await;
			let known = locations
				.insert(location_id, meta.clone())
				.is_some_and(|before| before.root_path == root_path);
			debug!(
				"Added location to map. Total locations: {}",
				locations.len()
			);
			known
		};

		if !self.is_running.load(Ordering::SeqCst) {
			debug!(
				"Handler not running yet, location {} will be watched on start",
				location_id
			);
			return Ok(());
		}
		self.ensure_worker(meta.clone()).await?;
		if known {
			// A second registration would outlive `remove_location`, and with it a watch that an
			// unmount broke.
			debug!("Location {} is already registered", location_id);
			return Ok(());
		}
		self.register_watch(meta).await;
		Ok(())
	}

	/// Registers the OS watches of a location on a background task.
	///
	/// OS-level registration walks the tree and can take minutes on large locations, so it never
	/// blocks the caller: the daemon must answer RPCs while the watches settle.
	async fn register_watch(&self, meta: LocationMeta) {
		let Some(fs_watcher) = self.fs_watcher.read().await.clone() else {
			debug!("FsWatcher not yet connected, not watching {}", meta.id);
			return;
		};
		let context = self.context.clone();
		// Removing the location, or registering it anew, drops the only sender.
		let registration = self
			.workers
			.read()
			.await
			.get(&meta.id)
			.map(mpsc::Sender::downgrade);
		tokio::spawn(async move {
			let library = context.get_library(meta.library_id).await;
			let before = match &library {
				Some(library) => Presence::check(library, meta.id, &meta.root_path)
					.await
					.ok(),
				None => None,
			};
			if let Err(e) = fs_watcher
				.watch_path(&meta.root_path, wing_fs_watcher::WatchConfig::recursive())
				.await
			{
				error!(
					"Watch registration failed for location {} at {}: {}",
					meta.id,
					meta.root_path.display(),
					e
				);
				return;
			}
			if registration.is_none_or(|worker| worker.upgrade().is_none()) {
				debug!("Location {} left while its watch was registered", meta.id);
				if let Err(e) = fs_watcher.unwatch_path(&meta.root_path).await {
					warn!("Failed to unwatch {}: {}", meta.root_path.display(), e);
				}
				return;
			}
			info!(
				"Watch registered for location {} at {}",
				meta.id,
				meta.root_path.display()
			);
			let Some(library) = library else {
				return;
			};
			crate::service::stale::watcher_registration(&library, meta.id, true).await;
			let Some(mut presence) = before else {
				return;
			};
			// The walk watched folders by path. A disk that came or went meanwhile leaves watches
			// on the wrong folders, and no event tells.
			if presence.recheck().await.is_err() {
				crate::service::stale::disk_left(&library, meta.id).await;
			} else if let Err(e) = presence.remember_unread(library.db().conn()).await {
				debug!("Could not save the disks of location {}: {}", meta.id, e);
			}
		});
	}

	/// Unregister a location
	pub async fn remove_location(&self, location_id: Uuid) -> Result<()> {
		info!("Unregistering location {}", location_id);

		// Find and remove the location
		let root_path = {
			let removed = self.locations.write().await.remove(&location_id);
			if let Some(meta) = &removed {
				if let Some(lib) = self.context.get_library(meta.library_id).await {
					crate::service::stale::watcher_registration(&lib, location_id, false).await;
				}
			}
			removed.map(|meta| meta.root_path)
		};

		// Remove worker
		{
			let mut workers = self.workers.write().await;
			workers.remove(&location_id);
		}

		// Unwatch path if connected
		if let Some(path) = root_path {
			if let Some(fs_watcher) = self.fs_watcher.read().await.as_ref() {
				if let Err(e) = fs_watcher.unwatch_path(&path).await {
					warn!("Failed to unwatch path {}: {}", path.display(), e);
				}
			}
		}

		Ok(())
	}

	/// Get all registered locations
	pub async fn locations(&self) -> Vec<LocationMeta> {
		self.locations.read().await.values().cloned().collect()
	}

	/// Start the event handler
	pub async fn start(&self) -> Result<()> {
		if self.is_running.swap(true, Ordering::SeqCst) {
			warn!("PersistentEventHandler is already running");
			return Ok(());
		}

		let fs_watcher = self.fs_watcher.read().await.clone();
		let Some(fs_watcher) = fs_watcher else {
			return Err(anyhow::anyhow!(
				"PersistentEventHandler not connected to FsWatcherService"
			));
		};

		debug!("Starting PersistentEventHandler");

		// Locations may have been added before start() was called, when the FsWatcher wasn't
		// connected yet.
		let locations: Vec<LocationMeta> = self.locations.read().await.values().cloned().collect();
		for meta in locations {
			self.ensure_worker(meta.clone()).await?;
			self.register_watch(meta).await;
		}

		// Start the event routing task
		let mut rx = fs_watcher.subscribe();
		let locations = self.locations.clone();
		let workers = self.workers.clone();
		let is_running = self.is_running.clone();
		let context = self.context.clone();

		tokio::spawn(async move {
			debug!("PersistentEventHandler routing task started");

			while is_running.load(Ordering::SeqCst) {
				match rx.recv().await {
					Ok(event) => {
						if let Err(e) = Self::route_event(&event, &locations, &workers).await {
							error!("Error routing persistent event: {}", e);
						}
					}
					Err(broadcast::error::RecvError::Lagged(n)) => {
						warn!("PersistentEventHandler lagged by {} events", n);
						let affected: Vec<_> = locations.read().await.values().cloned().collect();
						for meta in affected {
							if let Some(lib) = context.get_library(meta.library_id).await {
								crate::service::stale::watcher_event(
									lib.db().conn(),
									meta.id,
									true,
								)
								.await;
							}
						}
					}
					Err(broadcast::error::RecvError::Closed) => {
						debug!("FsWatcher channel closed, stopping PersistentEventHandler");
						break;
					}
				}
			}

			debug!("PersistentEventHandler routing task stopped");
		});

		Ok(())
	}

	/// Stop the event handler
	pub async fn stop(&self) {
		debug!("Stopping PersistentEventHandler");
		self.is_running.store(false, Ordering::SeqCst);

		// Clear workers (dropping senders will stop worker tasks)
		let mut workers = self.workers.write().await;
		workers.clear();
	}

	/// Check if the handler is running
	pub fn is_running(&self) -> bool {
		self.is_running.load(Ordering::SeqCst)
	}

	/// Ensure a worker exists for a location
	async fn ensure_worker(&self, meta: LocationMeta) -> Result<()> {
		let mut workers = self.workers.write().await;
		if workers.contains_key(&meta.id) {
			return Ok(());
		}

		debug!("Creating worker for location {}", meta.id);

		let (tx, rx) = mpsc::channel(self.config.worker_buffer_size);
		workers.insert(meta.id, tx);

		// Spawn worker task
		let context = self.context.clone();
		let config = self.config.clone();

		tokio::spawn(async move {
			if let Err(e) = Self::run_worker(rx, meta, context, config).await {
				error!("Location worker failed: {}", e);
			}
		});

		Ok(())
	}

	/// Route an event to the innermost watched location of each library
	async fn route_event(
		event: &FsEvent,
		locations: &Arc<RwLock<HashMap<Uuid, LocationMeta>>>,
		workers: &Arc<RwLock<HashMap<Uuid, mpsc::Sender<FsEvent>>>>,
	) -> Result<()> {
		let locs = locations.read().await;

		trace!(
			"Routing event {:?} for path: {} (checking {} locations)",
			event.kind,
			event.path.display(),
			locs.len()
		);

		let targets = innermost_per_library(locs.values(), &event.path);
		if targets.is_empty() {
			debug!(
				"Event not under any location: {} (registered locations: {:?})",
				event.path.display(),
				locs.keys().collect::<Vec<_>>()
			);
			return Ok(());
		}

		let workers_map = workers.read().await;
		for location in targets {
			debug!(
				"Routing {:?} event for {} to location {}",
				event.kind,
				event.path.display(),
				location.id
			);
			if let Some(tx) = workers_map.get(&location.id) {
				if let Err(e) = tx.send(event.clone()).await {
					warn!(
						"Failed to send event to worker for location {}: {}",
						location.id, e
					);
				}
			} else {
				warn!(
					"No worker found for location {} (workers: {:?})",
					location.id,
					workers_map.keys().collect::<Vec<_>>()
				);
			}
		}

		Ok(())
	}

	/// Run the location worker (batching + responder calls)
	async fn run_worker(
		mut rx: mpsc::Receiver<FsEvent>,
		meta: LocationMeta,
		context: Arc<CoreContext>,
		config: PersistentHandlerConfig,
	) -> Result<()> {
		use std::collections::HashMap;
		use wing_fs_watcher::FsEventKind;

		let mut config = config;
		if let Some(lib) = context.get_library(meta.library_id).await {
			if let Ok(cfg) = crate::service::stale::settings(lib.db().conn(), meta.id).await {
				config.debounce_window_ms = cfg.debounce_ms.clamp(10, 5000) as u64;
			}
		}
		info!("Location worker started for {}", meta.id);

		// Buffer for pending removes - maps inode to (path, timestamp, is_directory)
		// These are Remove events that might be part of a rename operation.
		let mut pending_removes: HashMap<u64, (PathBuf, Instant, Option<bool>)> = HashMap::new();
		const RENAME_TIMEOUT: Duration = Duration::from_millis(1000);

		// Create a periodic tick for evicting expired pending removes
		// This ensures removes are processed even if no new events arrive
		let mut eviction_tick = tokio::time::interval(Duration::from_millis(500));
		eviction_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

		loop {
			// Wait for either an event or an eviction tick
			let batch = tokio::select! {
				// Process incoming events
				Some(first_event) = rx.recv() => {
					let mut batch = vec![first_event];
					let deadline = Instant::now() + Duration::from_millis(config.debounce_window_ms);

					// Collect events within the debounce window
					while Instant::now() < deadline && batch.len() < config.max_batch_size {
						match rx.try_recv() {
							Ok(event) => batch.push(event),
							Err(mpsc::error::TryRecvError::Empty) => {
								// Brief sleep to avoid busy waiting
								tokio::time::sleep(Duration::from_millis(10)).await;
							}
							Err(mpsc::error::TryRecvError::Disconnected) => break,
						}
					}

					debug!(
						"Processing batch of {} events for location {}",
						batch.len(),
						meta.id
					);

					batch
				}
				// Periodic eviction tick
				_ = eviction_tick.tick() => {
					Vec::new() // Empty batch - just check for evictions
				}
			};

			let (unmounted, batch): (Vec<_>, Vec<_>) =
				batch.into_iter().partition(|event| event.kind.is_unmount());
			if !unmounted.is_empty() {
				info!(
					"A disk under location {} was unmounted, its index is kept",
					meta.id
				);
				Self::report_disk_left(&context, &meta).await;
			}

			// Check if worker should stop (channel disconnected and no pending removes)
			if batch.is_empty() && pending_removes.is_empty() {
				if rx.is_closed() {
					break;
				}
				continue;
			}

			// Evict expired pending removes
			let now = Instant::now();
			let expired: Vec<u64> = pending_removes
				.iter()
				.filter(|(_, (_, ts, _))| now.duration_since(*ts) > RENAME_TIMEOUT)
				.map(|(inode, _)| *inode)
				.collect();

			// Process expired removes as actual deletions
			let mut expired_events = Vec::new();
			for inode in expired {
				if let Some((path, _, is_dir)) = pending_removes.remove(&inode) {
					debug!(
						"Evicting expired pending remove: {} (inode {})",
						path.display(),
						inode
					);
					expired_events.push(FsEvent::remove(path));
				}
			}

			// Detect renames by matching Remove+Create pairs using database inodes.
			// On macOS, renames arrive as separate Remove and Create events across batches.
			let batch = Self::detect_renames_from_db(
				&context,
				meta.library_id,
				batch,
				&mut pending_removes,
			)
			.await;

			// Combine expired removes with processed batch
			let mut final_batch = expired_events;
			final_batch.extend(batch);

			if final_batch.is_empty() {
				continue;
			}

			Self::apply_events(&context, &meta, final_batch).await;
		}

		info!("Location worker stopped for {}", meta.id);
		Ok(())
	}

	/// Hands each event to the responder with the settings of the location that
	/// owns its path, then follows locations whose folder moved.
	async fn apply_events(context: &Arc<CoreContext>, meta: &LocationMeta, events: Vec<FsEvent>) {
		let Some(library) = context.get_library(meta.library_id).await else {
			return;
		};
		let db = library.db().conn();
		let roots = match Roots::beside(db, meta.id).await {
			Ok(roots) => roots,
			Err(e) => {
				error!("Failed to load locations around {}: {}", meta.id, e);
				crate::service::stale::watcher_event(db, meta.id, true).await;
				return;
			}
		};
		let may_move = events
			.iter()
			.any(|event| event.kind.is_rename() || event.kind.is_create());

		for (owner, events) in group_by_owner(&roots, events) {
			// Nobody watches a location whose watcher is off, not even the one around it.
			if !owner.watcher_enabled {
				continue;
			}
			let rules = match owner.uuid == meta.id {
				true => meta.rule_toggles.clone(),
				false => owner.rules(&library).await,
			};
			let applied = responder::apply_batch(
				context,
				meta.library_id,
				owner.uuid,
				events,
				rules,
				owner.path(),
				None, // volume_backend - TODO: resolve from context
			)
			.await;
			crate::service::stale::watcher_event(db, owner.uuid, applied.is_err()).await;
			if let Err(e) = applied {
				// The disk of the location that owns the paths is the one that matters.
				if e.is::<Unavailable>() {
					info!("Set aside changes of location {}: {}", owner.uuid, e);
					crate::service::stale::disk_left(&library, owner.uuid).await;
				} else {
					error!("Failed to apply batch for location {}: {}", owner.uuid, e);
				}
			}
		}

		if may_move {
			if let Err(e) = Self::follow_moved_roots(context, &library).await {
				warn!("Failed to follow moved locations: {}", e);
			}
		}
	}

	/// Watches locations at their current folder after it moved.
	///
	/// A location has no path of its own: moving the entry of its root moves it. The
	/// watcher still holds the path from when the location was registered.
	///
	/// Boxed because registering a location spawns a worker, which calls this.
	fn follow_moved_roots<'a>(
		context: &'a Arc<CoreContext>,
		library: &'a crate::library::Library,
	) -> BoxFuture<'a, Result<()>> {
		Box::pin(Self::rewatch_moved_roots(context, library))
	}

	async fn rewatch_moved_roots(
		context: &Arc<CoreContext>,
		library: &crate::library::Library,
	) -> Result<()> {
		let Some(watcher) = context.get_fs_watcher().await else {
			return Ok(());
		};
		for meta in watcher.watched_locations().await {
			if meta.library_id != library.id() {
				continue;
			}
			let roots = Roots::beside(library.db().conn(), meta.id).await?;
			let Some(root) = roots.get(meta.id) else {
				continue;
			};
			if root.path() != meta.root_path {
				info!(
					"Location {} moved from {} to {}",
					meta.id,
					meta.root_path.display(),
					root.path
				);
				let root_path = root.path().to_path_buf();
				watcher.unwatch_location(meta.id).await?;
				watcher
					.watch_location(LocationMeta { root_path, ..meta })
					.await?;
			}
		}
		Ok(())
	}

	/// Hands the location over to the recovery service, which watches it again and looks for
	/// missed changes once its disk is back.
	async fn report_disk_left(context: &Arc<CoreContext>, meta: &LocationMeta) {
		if let Some(library) = context.get_library(meta.library_id).await {
			crate::service::stale::disk_left(&library, meta.id).await;
		}
	}

	/// Detect renames by matching Remove+Create pairs using database inodes.
	///
	/// Remove events with inodes are buffered in `pending_removes`. Create events
	/// check against this buffer to detect renames. This handles the case where
	/// Remove and Create arrive in separate batches (common on macOS FSEvents).
	async fn detect_renames_from_db(
		context: &Arc<CoreContext>,
		library_id: Uuid,
		events: Vec<FsEvent>,
		pending_removes: &mut std::collections::HashMap<u64, (PathBuf, Instant, Option<bool>)>,
	) -> Vec<FsEvent> {
		use wing_fs_watcher::FsEventKind;

		let Some(library) = context.get_library(library_id).await else {
			return events;
		};
		let db = library.db().conn();

		let mut result: Vec<FsEvent> = Vec::new();

		for event in events {
			match &event.kind {
				FsEventKind::Remove => {
					// Query database for inode
					let inode = Self::get_entry_from_db(db, &event.path)
						.await
						.and_then(|entry| entry.inode)
						.map(|inode| inode as u64);
					if let Some(inode) = inode {
						debug!(
							"Buffering Remove event: {} with inode {} for potential rename",
							event.path.display(),
							inode
						);
						// Buffer for potential rename detection
						pending_removes
							.insert(inode, (event.path, Instant::now(), event.is_directory));
					} else {
						// No inode in DB, emit as regular Remove
						result.push(event);
					}
				}
				FsEventKind::Create => {
					// Get inode from filesystem
					let inode = Self::get_inode_from_fs(&event.path).await;

					if let Some(inode) = inode {
						// Check if this matches a pending remove
						if let Some((old_path, _, is_dir)) = pending_removes.remove(&inode) {
							// ext4 hands a freed inode to the next new file, so an inode
							// match alone is not a rename: the file must also keep the
							// recorded size and modification time.
							if !Self::matches_recorded_entry(db, &old_path, &event.path).await {
								debug!(
									"Inode {} reused: {} removed, {} created",
									inode,
									old_path.display(),
									event.path.display()
								);
								result.push(FsEvent::remove(old_path));
								result.push(event);
								continue;
							}
							// Found a match - emit Rename
							info!(
								"Detected rename via database inode {}: {} -> {}",
								inode,
								old_path.display(),
								event.path.display()
							);
							let rename_event = if let Some(is_dir) = is_dir.or(event.is_directory) {
								FsEvent::rename_with_dir_flag(old_path, event.path, is_dir)
							} else {
								FsEvent::rename(old_path, event.path)
							};
							result.push(rename_event);
							continue;
						}
					}
					// No matching pending remove, emit as regular Create
					result.push(event);
				}
				_ => {
					result.push(event);
				}
			}
		}

		result
	}

	/// Whether the file now at `new_path` is the one recorded at `old_path`.
	///
	/// A rename preserves the entry kind. An inode can also be reused: files are compared by size
	/// and modification time, folders as in [`identity`](crate::ops::indexing::change_detection::identity).
	async fn matches_recorded_entry(
		db: &sea_orm::DatabaseConnection,
		old_path: &std::path::Path,
		new_path: &std::path::Path,
	) -> bool {
		let Ok(metadata) = tokio::fs::symlink_metadata(new_path).await else {
			return false;
		};
		let Some(entry) = Self::get_entry_from_db(db, old_path).await else {
			return false;
		};
		let kind = if metadata.is_dir() {
			1
		} else if metadata.is_symlink() {
			2
		} else {
			0
		};
		if entry.kind != kind {
			return false;
		}
		if metadata.is_dir() {
			return Self::is_recorded_folder(db, &entry, new_path, &metadata).await;
		}
		let same_size = entry.size == metadata.len() as i64;
		let same_mtime = metadata
			.modified()
			.ok()
			.map(crate::timestamp::Timestamp::from)
			.map(|mtime| mtime.timestamp() == entry.modified_at.timestamp())
			.unwrap_or(true);
		same_size && same_mtime
	}

	/// Whether the folder at `path`, which has the inode of `entry`, is the recorded one.
	async fn is_recorded_folder(
		db: &sea_orm::DatabaseConnection,
		entry: &crate::infra::db::entities::entry::Model,
		path: &std::path::Path,
		metadata: &std::fs::Metadata,
	) -> bool {
		use crate::infra::db::entities::entry;
		use crate::ops::indexing::change_detection::identity::{holds_file, is_same_folder};
		use sea_orm::{ColumnTrait, EntityTrait, QueryFilter};

		let born = metadata.created().ok();
		if is_same_folder(entry.created_at, entry.indexed_at, born, false) {
			return true;
		}
		let files: std::collections::HashMap<u64, (i64, i64)> = entry::Entity::find()
			.filter(entry::Column::ParentId.eq(entry.id))
			.filter(entry::Column::Kind.eq(0))
			.all(db)
			.await
			.unwrap_or_default()
			.into_iter()
			.filter_map(|file| {
				Some((
					file.inode? as u64,
					(file.size, file.modified_at.timestamp()),
				))
			})
			.collect();
		let path = path.to_path_buf();
		let holds_known_file = tokio::task::spawn_blocking(move || {
			holds_file(&path, |inode, metadata| {
				let time = metadata
					.modified()
					.ok()
					.map(crate::timestamp::Timestamp::from);
				files.get(&inode).is_some_and(|&(size, indexed)| {
					size == metadata.len() as i64
						&& time.is_some_and(|time| time.timestamp() == indexed)
				})
			})
		})
		.await
		.unwrap_or(false);
		is_same_folder(entry.created_at, entry.indexed_at, born, holds_known_file)
	}

	/// The indexed file entry at `path`, looked up by parent directory and name.
	async fn get_file_entry_from_db(
		db: &sea_orm::DatabaseConnection,
		path: &std::path::Path,
	) -> Option<crate::infra::db::entities::entry::Model> {
		use crate::infra::db::entities::{directory_paths, entry};
		use sea_orm::{ColumnTrait, EntityTrait, QueryFilter};

		let parent = path.parent()?;
		let name = path.file_stem()?.to_str()?;
		let ext = path.extension().and_then(|e| e.to_str());

		let parent_dir = directory_paths::Entity::find()
			.filter(directory_paths::Column::Path.eq(parent.to_string_lossy().to_string()))
			.one(db)
			.await
			.ok()??;

		let mut query = entry::Entity::find()
			.filter(entry::Column::ParentId.eq(parent_dir.entry_id))
			.filter(entry::Column::Name.eq(name));
		query = match ext {
			Some(e) => query.filter(entry::extension_lookup(e)),
			None => query.filter(entry::Column::Extension.is_null()),
		};
		query.one(db).await.ok()?
	}

	/// Find the indexed entry of either kind without stripping dots from directory names.
	async fn get_entry_from_db(
		db: &sea_orm::DatabaseConnection,
		path: &std::path::Path,
	) -> Option<crate::infra::db::entities::entry::Model> {
		use crate::infra::db::entities::{directory_paths, entry};
		use sea_orm::{ColumnTrait, EntityTrait, QueryFilter};

		if let Some(directory) = directory_paths::Entity::find()
			.filter(directory_paths::Column::Path.eq(path.to_string_lossy().as_ref()))
			.one(db)
			.await
			.ok()?
		{
			return entry::Entity::find_by_id(directory.entry_id)
				.one(db)
				.await
				.ok()?;
		}
		Self::get_file_entry_from_db(db, path).await
	}

	/// Get the inode for a path from the filesystem.
	async fn get_inode_from_fs(path: &std::path::Path) -> Option<u64> {
		#[cfg(unix)]
		{
			use std::os::unix::fs::MetadataExt;
			tokio::fs::symlink_metadata(path)
				.await
				.ok()
				.map(|m| m.ino())
		}
		#[cfg(not(unix))]
		{
			None
		}
	}
}

/// The innermost of `locations` that holds `path`, for every library.
fn innermost_per_library<'a>(
	locations: impl Iterator<Item = &'a LocationMeta>,
	path: &std::path::Path,
) -> Vec<&'a LocationMeta> {
	let depth = |meta: &LocationMeta| meta.root_path.components().count();
	let mut innermost: HashMap<Uuid, &LocationMeta> = HashMap::new();
	for meta in locations.filter(|meta| path.starts_with(&meta.root_path)) {
		innermost
			.entry(meta.library_id)
			.and_modify(|best| {
				if depth(meta) > depth(best) {
					*best = meta;
				}
			})
			.or_insert(meta);
	}
	innermost.into_values().collect()
}

/// Splits a batch by the location that decides about each event, in order.
/// Events in folders no location indexes are dropped.
fn group_by_owner(roots: &Roots, events: Vec<FsEvent>) -> Vec<(&Root, Vec<FsEvent>)> {
	let mut groups: Vec<(&Root, Vec<FsEvent>)> = Vec::new();
	for event in events {
		let Some(owner) = roots.event_owner(&event.path) else {
			continue;
		};
		match groups.iter_mut().find(|(root, _)| root.id == owner.id) {
			Some((_, group)) => group.push(event),
			None => groups.push((owner, vec![event])),
		}
	}
	groups
}

#[cfg(test)]
mod tests {
	use super::*;

	fn meta(library: u128, path: &str) -> LocationMeta {
		LocationMeta {
			id: Uuid::new_v4(),
			library_id: Uuid::from_u128(library),
			root_path: path.into(),
			rule_toggles: RuleToggles::default(),
		}
	}

	#[test]
	fn an_event_reaches_one_location_of_each_library() {
		let watched = [
			meta(1, "/docs"),
			meta(1, "/docs/work"),
			meta(2, "/docs"),
			meta(1, "/docs/worker"),
		];
		let targets = |path: &str| {
			let mut roots: Vec<_> =
				innermost_per_library(watched.iter(), std::path::Path::new(path))
					.iter()
					.map(|meta| {
						(
							meta.library_id.as_u128(),
							meta.root_path.display().to_string(),
						)
					})
					.collect();
			roots.sort();
			roots
		};
		assert_eq!(
			targets("/docs/work/a.txt"),
			[(1, "/docs/work".to_string()), (2, "/docs".to_string())]
		);
		assert_eq!(
			targets("/docs/a.txt"),
			[(1, "/docs".to_string()), (2, "/docs".to_string())]
		);
		assert!(targets("/music/a.mp3").is_empty());
	}

	#[test]
	fn test_config_default() {
		let config = PersistentHandlerConfig::default();
		assert_eq!(config.debounce_window_ms, 150);
		assert_eq!(config.max_batch_size, 10000);
	}
}
