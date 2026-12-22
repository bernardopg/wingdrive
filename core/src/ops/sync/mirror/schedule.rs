//! # Local mirror scheduling
//! The clock grants permission to add files. Replacing content or removing
//! extras always requires a fresh preview and a human decision.

use super::*;

use std::collections::BTreeMap;
use std::time::Duration;

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct MirrorConflict {
	pub path: PathBuf,
	pub source: String,
	pub target: String,
	pub slot: Option<u32>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, Type)]
pub struct MirrorPolicy {
	pub minutes: u32,
	pub next_at: i64,
	pub conflicts: Vec<MirrorConflict>,
	pub outcome: String,
	pub operation: Option<Uuid>,
	pub generation: i64,
	pub automatic: bool,
	pub cleanup_approved: bool,
}

#[derive(Clone, Default, Serialize, Deserialize)]
pub(super) struct Record {
	pub view: MirrorPolicy,
	roots: Option<[(PathBuf, (u64, u64)); 2]>,
	#[serde(skip)]
	dirty: Option<i64>,
	#[serde(skip)]
	last_check: i64,
}

impl Record {
	fn changed(&mut self, now: i64) {
		// A continuous burst cannot postpone the interval or force a tight loop.
		self.dirty = Some((now + 5).max(self.last_check + 30).min(self.view.next_at));
	}
	fn due(&self, now: i64) -> bool {
		self.view.minutes > 0
			&& (now >= self.view.next_at || self.dirty.is_some_and(|at| now >= at))
	}
	fn advance(&mut self, now: i64) {
		self.last_check = now;
		self.dirty = None;
		self.view.next_at = now + i64::from(self.view.minutes) * 60;
	}
	pub(super) fn pause(&mut self) {
		self.view.minutes = 0;
		self.view.next_at = 0;
		self.dirty = None;
		self.roots = None;
	}
	pub(super) fn configure(&mut self, minutes: u32, preview: &Preview) -> Result<()> {
		ensure!((1..=1440).contains(&minutes), "Choose 1 to 1440 minutes");
		self.roots = Some(preview.roots());
		self.view.minutes = minutes;
		self.view.conflicts = preview.conflicts();
		self.advance(crate::timestamp::Timestamp::now().timestamp());
		Ok(())
	}
}

pub(super) type Records = BTreeMap<Uuid, Record>;

impl State {
	pub(super) async fn persist(&self, lib: &Library) -> Result<()> {
		let root = lib.path().to_owned();
		let records = self.records.clone();
		tokio::task::spawn_blocking(move || -> Result<()> {
			let mut file = tempfile::NamedTempFile::new_in(&root)?;
			serde_json::to_writer(&mut file, &records)?;
			file.as_file().sync_all()?;
			file.persist(root.join("mirror-policies.json"))?;
			#[cfg(unix)]
			std::fs::File::open(root)?.sync_all()?;
			Ok(())
		})
		.await?
	}
}

pub(crate) async fn start(lib: &Arc<Library>) {
	let mut state = lib.manual_mirrors.state.lock().await;
	let file = lib.path().join("mirror-policies.json");
	let loaded: Result<Records> = async {
		match tokio::fs::read(file).await {
			Ok(bytes) => Ok(serde_json::from_slice(&bytes)?),
			Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Records::new()),
			Err(e) => Err(e.into()),
		}
	}
	.await;
	match loaded {
		Ok(records) => state.records = records,
		Err(error) => {
			tracing::error!(%error, "Unable to read mirror policies");
			state.closed = true;
			return;
		}
	}
	for record in state.records.values_mut() {
		if record.view.outcome == "running" {
			record.pause();
			record.view.outcome = "interrupted".into();
		}
	}
	let mut events = lib.event_bus().subscribe();
	let owner = Arc::downgrade(lib);
	let id = lib.id();
	let stop = lib.manual_mirrors.stop.clone();
	tokio::spawn(async move {
		let mut tick = tokio::time::interval(Duration::from_secs(2));
		tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
		loop {
			tokio::select! {
				_ = stop.cancelled() => break,
				_ = tick.tick() => {
					let Some(lib) = owner.upgrade() else { break };
					if let Err(error) = drive(lib, crate::timestamp::Timestamp::now().timestamp()).await {
						tracing::warn!(%error, "Scheduled mirror deferred");
					}
				}
				event = events.recv() => {
					use tokio::sync::broadcast::error::RecvError;
					let paths = match event {
						Ok(event) => changed_paths(event, id),
						Err(RecvError::Closed) => break,
						Err(RecvError::Lagged(_)) => continue,
					};
					if paths.is_empty() { continue }
					let Some(lib) = owner.upgrade() else { break };
					let Ok(mut state) = lib.manual_mirrors.state.try_lock() else { continue };
					debounce(&mut state, &paths, crate::timestamp::Timestamp::now().timestamp());
				}
			}
		}
	});
}

fn changed_paths(event: Event, id: Uuid) -> Vec<PathBuf> {
	match event {
		Event::FilesModified { library_id, paths } if library_id == id => paths,
		Event::ResourceChanged {
			metadata: Some(meta),
			..
		}
		| Event::ResourceChangedBatch {
			metadata: Some(meta),
			..
		} => meta
			.affected_paths
			.iter()
			.filter_map(|p| p.as_local_path().map(PathBuf::from))
			.collect(),
		_ => Vec::new(),
	}
}

fn debounce(state: &mut State, paths: &[PathBuf], now: i64) {
	for record in state.records.values_mut() {
		let Some([(source, _), _]) = &record.roots else {
			continue;
		};
		if paths.iter().any(|p| p.starts_with(source)) {
			record.changed(now);
		}
	}
}

async fn drive(lib: Arc<Library>, now: i64) -> Result<()> {
	let mut state = lib.manual_mirrors.state.lock().await;
	if state.closed || state.run.is_some() {
		return Ok(());
	}
	let reserved = state.plan.as_ref().map(|p| p.0);
	let Some(id) = state
		.records
		.iter()
		.filter(|(id, r)| Some(**id) != reserved && r.due(now))
		.min_by_key(|(_, r)| r.view.next_at)
		.map(|(id, _)| *id)
	else {
		return Ok(());
	};
	let record = state.records.get_mut(&id).unwrap();
	record.advance(now);
	let service = FileSyncService::new(lib.clone());
	let manager = service.conduit_manager();
	let row = manager.get_conduit_by_uuid(id).await?;
	if !row.enabled || row.schedule != "manual" || row.sync_mode != "mirror" {
		return Ok(());
	}
	for entry in [row.source_entry_id, row.target_entry_id] {
		if !Endpoint::resolve(lib.db().conn(), entry)
			.await
			.is_ok_and(|e| e.location.is_some())
		{
			record.view.outcome = "deferred".into();
			return state.persist(&lib).await;
		}
	}
	let preview = match service.preview_mirror(row.id).await {
		Ok(p) if Some(p.roots()) == record.roots => p,
		_ => {
			record.view.outcome = "deferred".into();
			return state.persist(&lib).await;
		}
	};
	record.view.conflicts = preview.conflicts();
	if !record.view.conflicts.is_empty() {
		record.view.outcome = "review".into();
		state.persist(&lib).await?;
		notify(&lib, id, "review");
		return Ok(());
	}
	use crate::service::file_sync::mirror::Change;
	if !preview
		.summary()
		.operations
		.iter()
		.any(|op| matches!(op.change, Change::Copy | Change::CreateDirectory))
	{
		record.view.outcome = "unchanged".into();
		return state.persist(&lib).await;
	}
	dispatch(&lib, &mut state, id, Uuid::new_v4(), preview, false, true).await
}

#[cfg(test)]
mod tests {
	use super::*;
	#[test]
	fn missed_ticks_coalesce_and_bursts_do_not_starve_the_interval() {
		let mut r = Record::default();
		r.view.minutes = 2;
		r.advance(100);
		for t in 101..110 {
			r.changed(t);
		}
		assert!(!r.due(129));
		assert!(r.due(130));
		r.advance(130);
		let mut r: Record = serde_json::from_slice(&serde_json::to_vec(&r).unwrap()).unwrap();
		assert!(r.due(1000));
		r.advance(1000);
		assert!(!r.due(1000));
		for t in 1001..1120 {
			r.changed(t);
		}
		assert!(r.due(1120));
		r.pause();
		assert!(!r.due(2000));
	}
}
