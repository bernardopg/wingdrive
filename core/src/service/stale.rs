//! # Offline index recovery
//!
//! Each location has an independent timer. Automatic scans share a library permit
//! so a reconnect cannot start several walks at once. Only the owner scans a path.

use std::{
	collections::{HashMap, HashSet},
	path::{Path, PathBuf},
	sync::{Arc, Weak},
	time::Duration,
};

use anyhow::{ensure, Context, Result};

use sea_orm::{
	ColumnTrait, ConnectionTrait, DatabaseConnection, DbBackend, EntityTrait, FromQueryResult,
	QueryFilter, Statement, Value,
};
use serde::{Deserialize, Serialize};
use specta::Type;
use tokio::{
	sync::{Mutex, Notify},
	task::JoinHandle,
};
use uuid::Uuid;

use super::Service;
use crate::{
	config::AppConfig,
	domain::addressing::WingPath,
	infra::db::entities::{device, location, volume},
	infra::event::{Event, EventSubscriber},
	library::Library,
	ops::indexing::{
		handlers::LocationMeta,
		presence::{Presence, Unavailable},
		IndexMode, IndexerJob, PathResolver,
	},
};

#[derive(Debug, Clone, Serialize, Deserialize, Type, FromQueryResult)]
pub struct RecoverySettings {
	pub watcher_enabled: bool,
	pub debounce_ms: i32,
	pub recovery_enabled: bool,
	pub interval_secs: i32,
	pub offline_secs: i32,
}

#[derive(Debug, Clone, Serialize, Deserialize, Type, FromQueryResult)]
pub struct RecoveryStatus {
	#[sea_orm(skip)]
	pub service_enabled: bool,
	#[sea_orm(nested)]
	pub settings: RecoverySettings,
	pub started: Option<i64>,
	pub watch_started: Option<i64>,
	pub watch_stopped: Option<i64>,
	pub stopped: Option<i64>,
	pub last_event: Option<i64>,
	pub watch_interrupted: bool,
	pub pending: bool,
	pub status: Option<String>,
	pub scanned: Option<i64>,
	pub pruned: Option<i64>,
	pub last_run: Option<i64>,
	#[sea_orm(skip)]
	pub watching: bool,
	#[sea_orm(skip)]
	pub needs_confirmation: bool,
}

fn sql(text: &str, args: impl IntoIterator<Item = Value>) -> Statement {
	Statement::from_sql_and_values(DbBackend::Sqlite, text, args)
}

pub(crate) async fn local(library: &Library, id: Uuid) -> Result<location::Model> {
	let db = library.db().conn();
	let device = device::Entity::find()
		.filter(device::Column::Uuid.eq(library.core_context().device_manager.device_id()?))
		.one(db)
		.await?
		.context("Device not registered")?;
	location::Entity::find()
		.filter(location::Column::Uuid.eq(id))
		.filter(location::Column::DeviceId.eq(device.id))
		.one(db)
		.await?
		.context("Location is not on this device")
}

pub(crate) async fn root(library: &Library, loc: &location::Model) -> Result<PathBuf> {
	let path =
		PathResolver::get_full_path(library.db().conn(), loc.entry_id.context("No root entry")?)
			.await?;
	ensure!(
		path.is_absolute() && !path.to_string_lossy().contains("://"),
		"Expected a local path"
	);
	Ok(path)
}

pub(crate) async fn check_root(library: &Library, id: Uuid, path: &Path) -> Result<()> {
	ensure!(
		!synchronizing(library).await,
		"Recovery deferred while synchronizing library state"
	);
	check_volume(library, id, path).await.map(|_| ())
}

async fn synchronizing(library: &Library) -> bool {
	match library.sync_service() {
		Some(sync) => sync.peer_sync().state().await.should_buffer(),
		None => false,
	}
}

async fn check_volume(library: &Library, id: Uuid, path: &Path) -> Result<Presence> {
	let loc = local(library, id).await?;
	let presence = Presence::check(library, id, path).await?;
	ensure!(
		loc.index_mode != "none" && root(library, &loc).await? == path,
		"Location changed"
	);
	ensure!(
		tokio::fs::symlink_metadata(path).await?.is_dir(),
		"Location unavailable"
	);
	let expected = volume::Entity::find_by_id(loc.volume_id.context("Unknown volume")?)
		.one(library.db().conn())
		.await?
		.context("Unregistered volume")?;
	let actual = library
		.core_context()
		.volume_manager
		.volume_for_path(path)
		.await
		.context("Volume absent")?;
	ensure!(
		actual.is_mounted && actual.fingerprint.0 == expected.fingerprint,
		"Volume unavailable or replaced"
	);
	Ok(presence)
}

pub(crate) async fn settings(db: &DatabaseConnection, id: Uuid) -> Result<RecoverySettings> {
	RecoverySettings::find_by_statement(sql("SELECT s.* FROM location_watcher_state s JOIN locations l ON l.id=s.location_id WHERE l.uuid=?", [id.into()]))
		.one(db).await?.context("Missing watcher settings")
}

async fn load_status(db: &DatabaseConnection, loc: &location::Model) -> Result<RecoveryStatus> {
	let mut state = RecoveryStatus::find_by_statement(sql(
		"SELECT s.*, r.status, r.scanned, r.pruned, r.started AS last_run FROM location_watcher_state s
		 LEFT JOIN stale_detection_runs r ON r.id=(SELECT id FROM stale_detection_runs WHERE location_id=s.location_id ORDER BY id DESC LIMIT 1)
		 WHERE s.location_id=?", [loc.id.into()])).one(db).await?.context("Missing watcher state")?;
	let last = state
		.last_run
		.into_iter()
		.chain(state.stopped)
		.chain(loc.last_scan_at.map(|v| v.timestamp()))
		.max()
		.unwrap_or(loc.created_at.timestamp());
	state.needs_confirmation = loc.total_file_count >= 1_000_000
		|| crate::timestamp::Timestamp::now().timestamp() - last > 30 * 86400;
	Ok(state)
}

pub async fn status(library: &Library, id: Uuid) -> Result<RecoveryStatus> {
	let loc = local(library, id).await?;
	let mut state = load_status(library.db().conn(), &loc).await?;
	let dir = library.core_context().data_dir.clone();
	state.service_enabled = tokio::task::spawn_blocking(move || AppConfig::load_from(&dir))
		.await??
		.services
		.recovery_enabled
		&& library.recovery.is_running();
	if let Some(watcher) = library.core_context().get_fs_watcher().await {
		if let Ok(path) = root(library, &loc).await {
			state.watching = watcher.is_running() && watcher.watched_paths().await.contains(&path);
		}
	}
	Ok(state)
}

pub(crate) async fn refresh_rules(library: &Library, loc: &location::Model) -> Result<()> {
	let _guard = library.recovery.dispatch.lock().await;
	let cfg = settings(library.db().conn(), loc.uuid).await?;
	library
		.recovery
		.coordinator
		.apply(library, loc, &cfg, true)
		.await
}

pub async fn update(library: &Library, id: Uuid, cfg: RecoverySettings) -> Result<RecoveryStatus> {
	ensure!(
		(10..=5000).contains(&cfg.debounce_ms)
			&& (60..=2592000).contains(&cfg.interval_secs)
			&& (0..=2592000).contains(&cfg.offline_secs),
		"Invalid service interval"
	);
	let _guard = library.recovery.dispatch.lock().await;
	let loc = local(library, id).await?;
	let db = library.db().conn();
	let old = settings(db, id).await?;
	db.execute_raw(sql("UPDATE location_watcher_state SET watcher_enabled=?, debounce_ms=?, recovery_enabled=?, interval_secs=?, offline_secs=? WHERE location_id=?",
		[cfg.watcher_enabled.into(), cfg.debounce_ms.into(), cfg.recovery_enabled.into(), cfg.interval_secs.into(), cfg.offline_secs.into(), loc.id.into()])).await?;
	library
		.recovery
		.coordinator
		.apply(library, &loc, &cfg, old.debounce_ms != cfg.debounce_ms)
		.await?;
	library.recovery.wake.notify_one();
	status(library, id).await
}

pub(crate) async fn record_counts(db: &DatabaseConnection, id: Uuid, scanned: i64, pruned: i64) {
	if let Err(error) = db.execute_raw(sql("UPDATE stale_detection_runs SET scanned=?, pruned=? WHERE location_id=(SELECT id FROM locations WHERE uuid=?) AND finished IS NULL", [scanned.into(), pruned.into(), id.into()])).await {
		tracing::warn!(%error, "Could not save recovery statistics");
	}
}

pub(crate) async fn watcher_registration(library: &Library, id: Uuid, active: bool) {
	let query = if active {
		"UPDATE location_watcher_state SET watch_started=unixepoch(),watch_stopped=NULL WHERE location_id=(SELECT id FROM locations WHERE uuid=?)"
	} else {
		"UPDATE location_watcher_state SET watch_stopped=unixepoch() WHERE location_id=(SELECT id FROM locations WHERE uuid=?)"
	};
	if let Err(error) = library
		.db()
		.conn()
		.execute_raw(sql(query, [id.into()]))
		.await
	{
		tracing::warn!(%error,"Could not record watcher state");
	}
}

pub(crate) async fn watcher_event(db: &DatabaseConnection, id: Uuid, failed: bool) {
	if let Err(error) = db.execute_raw(sql("UPDATE location_watcher_state SET last_event=unixepoch(), pending=MAX(pending,?) WHERE location_id=(SELECT id FROM locations WHERE uuid=?)", [failed.into(),id.into()])).await {
		tracing::warn!(%error, "Could not save watcher timestamp");
	}
}

/// Reports that the watches of a location stopped, because a filesystem under it was unmounted or
/// its root folder cannot be read.
///
/// Nothing tells what happens to the files until the disk is back, so the location waits for a
/// check, and the watch is registered again even when the disk returns before anyone looked.
pub(crate) async fn disk_left(library: &Library, id: Uuid) {
	require_check(library.db().conn(), id).await;
	library.recovery.coordinator.rewatch.lock().await.insert(id);
	library.recovery.wake.notify_one();
}

async fn require_check(db: &DatabaseConnection, id: Uuid) {
	if let Err(error) = db.execute_raw(sql("UPDATE location_watcher_state SET pending=1 WHERE pending=0 AND location_id=(SELECT id FROM locations WHERE uuid=?)", [id.into()])).await {
		tracing::warn!(%error, "Could not request a check for missed changes");
	}
}

/// Saves whether the disk of a location is there, and tells clients when that changed.
pub(crate) async fn set_available(library: &Library, id: Uuid, available: bool) {
	match library
		.db()
		.conn()
		.execute_raw(sql(
			"UPDATE location_watcher_state SET available=? WHERE available<>? AND location_id=(SELECT id FROM locations WHERE uuid=?)",
			[available.into(), available.into(), id.into()],
		))
		.await
	{
		Ok(changed) if changed.rows_affected() > 0 => {
			tracing::info!(%id, available, "Availability of a location changed");
			crate::location::emit_location_changed(library, id).await;
		}
		Ok(_) => {}
		Err(error) => tracing::warn!(%error, "Could not save the availability of a location"),
	}
}

/// Whether the disk of a location was there at the last look.
pub(crate) async fn is_available(
	db: &DatabaseConnection,
	id: Uuid,
) -> Result<bool, sea_orm::DbErr> {
	let row = db
		.query_one_raw(sql(
			"SELECT available FROM location_watcher_state WHERE location_id=(SELECT id FROM locations WHERE uuid=?)",
			[id.into()],
		))
		.await?;
	Ok(match row {
		Some(row) => row.try_get_by_index(0)?,
		None => true,
	})
}

pub async fn trigger(library: &Arc<Library>, id: Uuid) -> Result<Uuid> {
	detect_stale(library, id, "manual", None).await
}

async fn detect_stale(
	library: &Arc<Library>,
	id: Uuid,
	trigger: &'static str,
	permit: Option<tokio::sync::OwnedMutexGuard<()>>,
) -> Result<Uuid> {
	let _guard = library.recovery.dispatch.lock().await;
	ensure!(library.recovery.is_running(), "Recovery service stopped");
	ensure!(
		!library.jobs().has_active_indexer(id).await,
		"Location is already being indexed"
	);
	let loc = local(library, id).await?;
	if trigger != "manual" {
		let state = load_status(library.db().conn(), &loc).await?;
		ensure!(
			state
				.due(
					crate::timestamp::Timestamp::now().timestamp(),
					loc.last_scan_at.unwrap_or(loc.created_at).timestamp()
				)
				.is_some()
				&& automatic_enabled(library).await?,
			"Automatic recovery disabled"
		);
	}
	let path = root(library, &loc).await?;
	check_root(library, id, &path).await?;
	let depth = match loc.index_mode.as_str() {
		"shallow" => IndexMode::Shallow,
		"quick" | "content" => IndexMode::Content,
		"deep" | "full" => IndexMode::Deep,
		_ => anyhow::bail!("Indexing disabled"),
	};
	let db = library.db().conn();
	let run = db
		.execute_raw(sql(
			"INSERT INTO stale_detection_runs(location_id,trigger_kind) VALUES(?,?)",
			[loc.id.into(), trigger.into()],
		))
		.await?
		.last_insert_id() as i64;
	let mut job = IndexerJob::from_location(
		id,
		WingPath::local(path.clone()),
		IndexMode::Stale(Box::new(depth)),
	);
	job.config.rule_toggles = library.config().await.settings.indexer.into();
	let handle = match library.jobs().dispatch(job).await {
		Ok(handle) => handle,
		Err(error) => {
			finish(db, run, "failed").await?;
			return Err(error.into());
		}
	};
	let job_id = handle.id().0;
	let mut monitors = library.recovery.monitors.lock().await;
	while monitors.try_join_next().is_some() {}
	let library = library.clone();
	monitors.spawn(async move {
		let _permit = permit;
		let outcome = match handle.wait().await {
			Ok(_) => "completed",
			// Not a defect of the scan, so it does not wait out the pause after a failure.
			Err(_) if Presence::check(&library, id, &path).await.is_err() => "interrupted",
			Err(_) => "failed",
		};
		crate::location::monitor_indexing_job(
			handle,
			library.event_bus().as_ref().clone(),
			library.clone(),
			loc.id,
			id,
			path,
		)
		.await;
		if let Err(error) = finish(library.db().conn(), run, outcome).await {
			tracing::warn!(%error, "Failed to record recovery result");
		}
		library.recovery.wake.notify_one();
	});
	Ok(job_id)
}

async fn finish(db: &DatabaseConnection, run: i64, outcome: &str) -> Result<()> {
	db.execute_raw(sql("UPDATE stale_detection_runs SET finished=unixepoch(),status=? WHERE id=? AND finished IS NULL", [outcome.into(),run.into()])).await?;
	// The insert claims previous gaps. Events missed during this run must survive completion.
	let query = if outcome == "completed" {
		"UPDATE location_watcher_state SET watch_interrupted=0 WHERE location_id=(SELECT location_id FROM stale_detection_runs WHERE id=?)"
	} else {
		"UPDATE location_watcher_state SET pending=1 WHERE location_id=(SELECT location_id FROM stale_detection_runs WHERE id=?)"
	};
	db.execute_raw(sql(query, [run.into()])).await?;
	Ok(())
}

#[derive(Default)]
pub struct StaleDetectionService {
	pub(crate) library: std::sync::OnceLock<Weak<Library>>,
	task: Mutex<Option<JoinHandle<()>>>,
	monitors: Mutex<tokio::task::JoinSet<()>>,
	pub(crate) dispatch: Mutex<()>,
	wake: Arc<Notify>,
	coordinator: ServiceCoordinator,
}

async fn automatic_enabled(library: &Library) -> Result<bool> {
	let dir = library.core_context().data_dir.clone();
	Ok(
		tokio::task::spawn_blocking(move || AppConfig::load_from(&dir))
			.await??
			.services
			.recovery_enabled,
	)
}

#[derive(Default)]
struct ServiceCoordinator {
	workers: Mutex<HashMap<Uuid, LocationWorker>>,
	automatic: Arc<Mutex<()>>,
	/// Locations whose watches the operating system dropped.
	rewatch: Mutex<HashSet<Uuid>>,
	/// Mount points inside each location whose disk was away at the last look.
	away: Mutex<HashMap<Uuid, Vec<PathBuf>>>,
}

struct LocationWorker {
	task: JoinHandle<()>,
	wake: Arc<Notify>,
}

impl Drop for LocationWorker {
	fn drop(&mut self) {
		self.task.abort();
	}
}

impl ServiceCoordinator {
	async fn apply(
		&self,
		library: &Library,
		loc: &location::Model,
		cfg: &RecoverySettings,
		restart: bool,
	) -> Result<()> {
		let id = loc.uuid;
		let enabled = loc.index_mode != "none";
		let path = root(library, loc).await.ok();
		let mut there = false;
		let mut restart = restart;
		if let Some(path) = &path {
			let checked = check_volume(library, id, path).await;
			let missing = checked
				.as_ref()
				.err()
				.and_then(|error| error.downcast_ref::<Unavailable>());
			if let Some(reason) = missing {
				tracing::debug!(%id, %reason, "Location unavailable");
				require_check(library.db().conn(), id).await;
			}
			set_available(library, id, missing.is_none()).await;
			restart |= self.rewatch.lock().await.remove(&id);
			if let Ok(presence) = &checked {
				let before = self
					.away
					.lock()
					.await
					.insert(id, presence.away().to_vec())
					.unwrap_or_default();
				if before.iter().any(|point| !presence.away().contains(point)) {
					require_check(library.db().conn(), id).await;
					restart = true;
				}
			}
			there = checked.is_ok();
		}
		if let Some(watcher) = library
			.core_context()
			.get_fs_watcher()
			.await
			.filter(|w| w.is_running())
		{
			let watched = watcher.watched_locations().await;
			let watched = watched.iter().find(|m| m.id == id);
			let registered = watched.is_some();
			// A scan can find the folder of a location at a new path.
			let restart = restart || watched.map(|m| &m.root_path) != path.as_ref();
			let available = there && enabled && cfg.watcher_enabled;
			if registered && (!available || restart) {
				watcher.unwatch_location(id).await?;
			}
			if available && (!registered || restart) {
				watcher
					.watch_location(LocationMeta {
						id,
						library_id: library.id(),
						root_path: path.context("Missing location root")?,
						rule_toggles: crate::domain::location::JobPolicies::indexing_rules(
							loc.job_policies.as_deref(),
						)
						.unwrap_or(library.config().await.settings.indexer.into()),
					})
					.await?;
			}
		}
		let mut workers = self.workers.lock().await;
		if !enabled || !cfg.recovery_enabled {
			workers.remove(&id);
		} else if let Some(worker) = workers.get(&id) {
			worker.wake.notify_one();
		} else {
			let weak = library
				.recovery
				.library
				.get()
				.context("Missing library")?
				.clone();
			let wake = Arc::new(Notify::new());
			let signal = wake.clone();
			let slot = self.automatic.clone();
			let task = tokio::spawn(async move {
				loop {
					let Some(lib) = weak.upgrade() else { break };
					let delay = match Self::check(&lib, id, &slot).await {
						Ok(delay) => delay,
						Err(error) => {
							tracing::debug!(%id,%error,"Recovery deferred");
							30
						}
					};
					drop(lib);
					tokio::select! { _ = signal.notified() => (), _ = tokio::time::sleep(Duration::from_secs(delay)) => () }
				}
			});
			workers.insert(id, LocationWorker { task, wake });
		}
		Ok(())
	}

	async fn check(library: &Arc<Library>, id: Uuid, slot: &Arc<Mutex<()>>) -> Result<u64> {
		let loc = local(library, id).await?;
		let db = library.db().conn();
		let state = load_status(db, &loc).await?;
		if state.status.as_deref() == Some("running")
			|| !state.settings.recovery_enabled
			|| state.needs_confirmation
		{
			return Ok(30);
		}
		let path = root(library, &loc).await?;
		// Catch-ups run about every minute. They say nothing about the location, so
		// marking it pending here would rescan unchanged files again and again.
		if synchronizing(library).await {
			return Ok(30);
		}
		if check_volume(library, id, &path).await.is_err() {
			if !state.pending {
				db.execute_raw(sql(
					"UPDATE location_watcher_state SET pending=1 WHERE location_id=?",
					[loc.id.into()],
				))
				.await?;
			}
			return Ok(30);
		}
		let now = crate::timestamp::Timestamp::now().timestamp();
		let baseline = loc.last_scan_at.unwrap_or(loc.created_at).timestamp();
		if let Some(trigger) = state.due(now, baseline) {
			if automatic_enabled(library).await? {
				let permit = slot.clone().lock_owned().await;
				detect_stale(library, id, trigger, Some(permit)).await?;
			}
			return Ok(30);
		}
		let deadline = state.last_run.unwrap_or(baseline) + i64::from(state.settings.interval_secs);
		Ok(if deadline > now {
			(deadline - now) as u64
		} else {
			30
		})
	}

	async fn reconcile(&self, library: &Arc<Library>) -> Result<()> {
		let db = library.db().conn();
		let Some(device) = device::Entity::find()
			.filter(device::Column::Uuid.eq(library.core_context().device_manager.device_id()?))
			.one(db)
			.await?
		else {
			return Ok(());
		};
		let locations = location::Entity::find()
			.filter(location::Column::DeviceId.eq(device.id))
			.all(db)
			.await?;
		self.workers.lock().await.retain(|id, worker| {
			!worker.task.is_finished() && locations.iter().any(|loc| loc.uuid == *id)
		});
		for loc in locations {
			let _guard = library.recovery.dispatch.lock().await;
			let Ok(cfg) = settings(db, loc.uuid).await else {
				continue;
			};
			if let Err(error) = self.apply(library, &loc, &cfg, false).await {
				tracing::warn!(%error,id=%loc.uuid,"Could not apply location services");
			}
		}
		Ok(())
	}
}

/// Waits until a volume was mounted or went away. An unmount of a disk that something still uses
/// reaches no watch, so this is the first sign of it.
async fn disk_change(events: &mut EventSubscriber) {
	use tokio::sync::broadcast::error::RecvError;
	loop {
		match events.recv().await {
			Ok(
				Event::VolumeAdded(_)
				| Event::VolumeRemoved { .. }
				| Event::VolumeMountChanged { .. },
			) => return,
			Err(RecvError::Closed) => std::future::pending().await,
			// The timer covers what a full channel dropped.
			Ok(_) | Err(RecvError::Lagged(_)) => {}
		}
	}
}

impl StaleDetectionService {
	pub(crate) async fn remove_worker(&self, id: Uuid) {
		self.coordinator.workers.lock().await.remove(&id);
		self.coordinator.rewatch.lock().await.remove(&id);
		self.coordinator.away.lock().await.remove(&id);
	}
}

impl RecoveryStatus {
	fn due(&self, now: i64, baseline: i64) -> Option<&'static str> {
		if !self.settings.recovery_enabled || self.needs_confirmation {
			return None;
		}
		if self.status.as_deref() == Some("failed") && now - self.last_run.unwrap_or(0) < 300 {
			return None;
		}
		if self.watch_interrupted || self.pending || self.status.as_deref() == Some("interrupted") {
			return Some("startup");
		}
		(now - self.last_run.unwrap_or(baseline) >= i64::from(self.settings.interval_secs))
			.then_some("periodic")
	}
}

#[async_trait::async_trait]
impl Service for StaleDetectionService {
	async fn start(&self) -> Result<()> {
		let mut task = self.task.lock().await;
		if task.is_some() {
			return Ok(());
		}
		let weak = self.library.get().context("Library unavailable")?.clone();
		let library = weak.upgrade().context("Library closed")?;
		let db = library.db().conn();
		db.execute_unprepared("UPDATE location_scans SET finished=unixepoch(),status='interrupted' WHERE finished IS NULL").await?;
		// Persist the session boundary before manual jobs can be submitted.
		db.execute_unprepared("UPDATE stale_detection_runs SET finished=unixepoch(),status='interrupted' WHERE finished IS NULL").await?;
		db.execute_raw(sql("UPDATE location_watcher_state SET
			watch_interrupted=MAX(watch_interrupted,started IS NOT NULL,watch_started IS NOT NULL AND watch_stopped IS NULL),
			pending=MAX(pending, stopped IS NOT NULL AND unixepoch()-stopped>=offline_secs),
			started=unixepoch()
			WHERE location_id IN (SELECT l.id FROM locations l JOIN devices d ON d.id=l.device_id WHERE d.uuid=?)",
			[library.core_context().device_manager.device_id()?.into()])).await?;
		let wake = self.wake.clone();
		let mut events = library.event_bus().subscribe();
		*task = Some(tokio::spawn(async move {
			loop {
				let Some(lib) = weak.upgrade() else { break };
				if let Err(error) = lib.recovery.coordinator.reconcile(&lib).await {
					tracing::warn!(%error, "Recovery check failed");
				}
				drop(lib);
				tokio::select! {
					_ = wake.notified() => (),
					_ = disk_change(&mut events) => (),
					_ = tokio::time::sleep(Duration::from_secs(30)) => (),
				}
			}
		}));
		Ok(())
	}

	async fn stop(&self) -> Result<()> {
		let task = self.task.lock().await.take();
		if let Some(task) = task {
			task.abort();
			let _ = task.await;
			let _guard = self.dispatch.lock().await;
			self.coordinator.workers.lock().await.clear();
			self.monitors.lock().await.shutdown().await;
			if let Some(lib) = self.library.get().and_then(Weak::upgrade) {
				if let Some(watcher) = lib.core_context().get_fs_watcher().await {
					for meta in watcher.watched_locations().await {
						if meta.library_id == lib.id() {
							watcher.unwatch_location(meta.id).await?;
						}
					}
				}
				lib.db().conn().execute_unprepared("UPDATE location_watcher_state SET stopped=unixepoch(),started=NULL, watch_stopped=COALESCE(watch_stopped,unixepoch()) WHERE started IS NOT NULL").await?;
			}
		}
		Ok(())
	}
	fn is_running(&self) -> bool {
		self.task
			.try_lock()
			.is_ok_and(|t| t.as_ref().is_some_and(|h| !h.is_finished()))
	}
	fn name(&self) -> &'static str {
		"StaleDetectionService"
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn recovery_respects_deadlines_interruptions_backoff_and_consent() {
		let mut state = RecoveryStatus {
			settings: RecoverySettings {
				watcher_enabled: true,
				debounce_ms: 150,
				recovery_enabled: true,
				interval_secs: 3600,
				offline_secs: 60,
			},
			started: Some(100),
			watch_started: None,
			watch_stopped: None,
			stopped: None,
			last_event: None,
			watch_interrupted: false,
			pending: false,
			status: None,
			scanned: None,
			pruned: None,
			last_run: None,
			watching: false,
			needs_confirmation: false,
			service_enabled: true,
		};
		assert_eq!(state.due(3699, 100), None);
		assert_eq!(state.due(3700, 100), Some("periodic"));
		state.watch_interrupted = true;
		assert_eq!(state.due(101, 100), Some("startup"));
		state.needs_confirmation = true;
		assert_eq!(state.due(5000, 100), None);
		state.needs_confirmation = false;
		state.settings.recovery_enabled = false;
		assert_eq!(state.due(5000, 100), None);
		state.settings.recovery_enabled = true;
		state.status = Some("failed".into());
		state.last_run = Some(4800);
		assert_eq!(state.due(5000, 100), None);
		assert_eq!(state.due(5100, 100), Some("startup"));
	}
}
