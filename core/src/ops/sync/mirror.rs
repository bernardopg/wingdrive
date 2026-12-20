//! # Manual local mirrors
//! Approvals live only in the open library. Both clients observe the same
//! one-shot plan and can reconstruct completed attempts from the database.

use anyhow::{ensure, Context, Result};
use sea_orm::{ColumnTrait, EntityTrait, QueryFilter, QueryOrder, QuerySelect};
use serde::{Deserialize, Serialize};
use specta::Type;
use std::{
	path::PathBuf,
	sync::{
		atomic::{AtomicU64, AtomicU8, Ordering},
		Arc,
	},
};
use tokio::sync::Mutex;
use uuid::Uuid;

use crate::{
	context::CoreContext,
	infra::{
		action::{error::ActionError, LibraryAction},
		api::SessionContext,
		db::entities::{directory_paths, sync_conduit, sync_generation},
		event::Event,
		query::{LibraryQuery, QueryError, QueryResult},
	},
	library::Library,
	service::file_sync::{
		conduit::ConduitUpdate,
		endpoint::Endpoint,
		mirror::{Cleanup, Preview},
		FileSyncService,
	},
};

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub enum MirrorCommand {
	Create { source: PathBuf, target: PathBuf },
	Edit { id: Uuid, use_index_rules: bool },
	Enable { id: Uuid, enabled: bool },
	Remove { id: Uuid },
	Plan { id: Uuid },
	Confirm { id: Uuid, plan: Uuid, remove: bool },
	Cancel { id: Uuid, plan: Uuid },
	Recover { id: Uuid, receipt: Option<Uuid> },
}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct MirrorRequest {
	pub library_id: Uuid,
	pub command: MirrorCommand,
}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct MirrorStatusQuery;

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct MirrorAttempt {
	pub generation: i64,
	pub status: String,
	pub copied: i32,
	pub removed: i32,
	pub bytes: i64,
	pub started: String,
	pub receipt: Option<Uuid>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct MirrorView {
	pub id: Uuid,
	pub source: String,
	pub target: String,
	pub enabled: bool,
	pub use_index_rules: bool,
	pub generation: i64,
	pub plan: Option<Uuid>,
	pub summary: Option<crate::service::file_sync::mirror::Summary>,
	pub running: bool,
	pub completed: u64,
	pub total: u64,
	pub error: Option<String>,
	pub recovery_required: bool,
	pub history: Vec<MirrorAttempt>,
}
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct MirrorStatus {
	pub library_id: Uuid,
	pub mirrors: Vec<MirrorView>,
}

#[derive(Default)]
pub(crate) struct Progress {
	phase: AtomicU8,
	pub completed: AtomicU64,
}

impl Progress {
	const COPYING: u8 = 0;
	const CANCELLING: u8 = 1;
	const COMMITTING: u8 = 2;
	fn cancel(&self) -> bool {
		self.phase
			.compare_exchange(
				Self::COPYING,
				Self::CANCELLING,
				Ordering::AcqRel,
				Ordering::Acquire,
			)
			.is_ok()
	}
	pub(crate) fn check(&self) -> Result<()> {
		ensure!(
			self.phase.load(Ordering::Acquire) != Self::CANCELLING,
			"Mirror cancelled"
		);
		Ok(())
	}
	pub(crate) fn seal(&self) -> Result<()> {
		ensure!(
			self.phase
				.compare_exchange(
					Self::COPYING,
					Self::COMMITTING,
					Ordering::AcqRel,
					Ordering::Acquire
				)
				.is_ok(),
			"Mirror cancelled"
		);
		Ok(())
	}
}

struct Run {
	id: Uuid,
	plan: Uuid,
	total: u64,
	progress: Arc<Progress>,
}
#[derive(Default)]
pub(crate) struct ManualMirrors {
	state: Mutex<State>,
}
#[derive(Default)]
struct State {
	plan: Option<(Uuid, Uuid, Preview)>,
	run: Option<Run>,
	error: Option<(Uuid, String)>,
	closed: bool,
	receipts: std::collections::HashMap<Uuid, (Uuid, i32)>,
}

impl ManualMirrors {
	pub(crate) async fn shutdown(&self) {
		loop {
			{
				let mut state = self.state.lock().await;
				state.closed = true;
				state.plan = None;
				let Some(run) = &state.run else { return };
				run.progress.cancel();
			}
			tokio::time::sleep(std::time::Duration::from_millis(40)).await;
		}
	}
}

fn notify(lib: &Library, id: Uuid, phase: &str) {
	lib.event_bus().emit(Event::Custom {
		event_type: "mirror.changed".into(),
		data: serde_json::json!({"library_id":lib.id(),"id":id,"phase":phase}),
	});
}

async fn root(lib: &Library, path: PathBuf) -> Result<(i32, PathBuf)> {
	ensure!(path.is_absolute(), "Use an absolute indexed folder");
	let db = lib.db().conn();
	let rows = directory_paths::Entity::find()
		.filter(directory_paths::Column::Path.eq(path.to_str().context("Invalid path")?))
		.all(db)
		.await?;
	let mut local = None;
	for row in rows {
		let endpoint = Endpoint::resolve(db, row.entry_id).await?;
		if endpoint.location.is_some() && endpoint.ensure_ready(db).await.is_ok() {
			ensure!(local.is_none(), "Ambiguous folder");
			local = Some(row.entry_id);
		}
	}
	let id = local.context("Folder needs a completed local index")?;
	let path = tokio::fs::canonicalize(path).await?;
	ensure!(tokio::fs::metadata(&path).await?.is_dir(), "Folder offline");
	Ok((id, path))
}

async fn operate(lib: Arc<Library>, command: MirrorCommand) -> Result<()> {
	let service = FileSyncService::new(lib.clone());
	let manager = service.conduit_manager();
	let mut state = lib.manual_mirrors.state.lock().await;
	ensure!(!state.closed, "Library closing");
	use MirrorCommand::*;
	if let Cancel { id, plan } = command {
		if let Some(run) = &state.run {
			ensure!((run.id, run.plan) == (id, plan), "Run changed");
			ensure!(run.progress.cancel(), "Already cancelling or committed");
		} else {
			ensure!(
				state
					.plan
					.as_ref()
					.is_some_and(|(c, p, _)| (*c, *p) == (id, plan)),
				"Approval expired"
			);
			state.plan = None;
		}
		notify(&lib, id, "cancel");
		return Ok(());
	}
	ensure!(state.run.is_none(), "Mirror in progress");
	let id = match command {
		Create { source, target } => {
			let (a, x) = root(&lib, source).await?;
			let (b, y) = root(&lib, target).await?;
			ensure!(
				!x.starts_with(&y) && !y.starts_with(&x),
				"Overlapping roots"
			);
			let library = tokio::fs::canonicalize(lib.path()).await?;
			ensure!(
				[&x, &y]
					.iter()
					.all(|p| !library.starts_with(p) && !p.starts_with(&library)),
				"Library storage overlaps the mirror"
			);
			let row = manager
				.create_conduit(a, b, sync_conduit::SyncMode::Mirror, "manual".into())
				.await?;
			notify(&lib, row.uuid, "created");
			return Ok(());
		}
		Edit { id, .. }
		| Enable { id, .. }
		| Remove { id }
		| Plan { id }
		| Confirm { id, .. }
		| Recover { id, .. } => id,
		Cancel { .. } => unreachable!(),
	};
	let row = manager.get_conduit_by_uuid(id).await?;
	ensure!(
		row.sync_mode == "mirror" && row.schedule == "manual",
		"Not a manual mirror"
	);
	let key = row.id;
	if !matches!(command, Recover { .. }) {
		ensure!(
			!tokio::fs::try_exists(lib.path().join("mirror-journal/pending.json")).await?,
			"Recover interrupted mirror first"
		);
	}
	match command {
		Confirm { plan, remove, .. } => {
			ensure!(
				state
					.plan
					.as_ref()
					.is_some_and(|(c, p, _)| (*c, *p) == (id, plan)),
				"Approval expired"
			);
			let (_, _, preview) = state.plan.take().context("Plan expired")?;
			let total = preview
				.summary()
				.operations
				.iter()
				.filter(|op| {
					matches!(
						op.change,
						crate::service::file_sync::mirror::Change::Copy
							| crate::service::file_sync::mirror::Change::Replace
							| crate::service::file_sync::mirror::Change::CreateDirectory
					) || remove && op.change == crate::service::file_sync::mirror::Change::Remove
				})
				.count() as u64;
			let progress = Arc::new(Progress::default());
			state.run = Some(Run {
				id,
				plan,
				total,
				progress: progress.clone(),
			});
			state.error = None;
			let owner = lib.clone();
			notify(&lib, id, "started");
			tokio::spawn(async move {
				let cleanup = if remove {
					Cleanup::RetainAndRemove
				} else {
					Cleanup::Keep
				};
				let result = service
					.commit_controlled(preview, cleanup, Some(progress))
					.await;
				let mut state = owner.manual_mirrors.state.lock().await;
				state.run = None;
				let phase = match result {
					Ok(_) => "verified",
					Err(e) => {
						state.error = Some((id, format!("{e:#}")));
						"failed"
					}
				};
				notify(&owner, id, phase);
			});
			return Ok(());
		}
		Plan { .. } => {
			for entry in [row.source_entry_id, row.target_entry_id] {
				ensure!(
					Endpoint::resolve(lib.db().conn(), entry)
						.await?
						.location
						.is_some(),
					"Missing location"
				);
			}
			let preview = service.preview_mirror(key).await?;
			state.plan = Some((id, Uuid::new_v4(), preview));
			state.error = None;
			notify(&lib, id, "planned");
			return Ok(());
		}
		Edit {
			use_index_rules, ..
		} => {
			manager
				.update_conduit(
					key,
					ConduitUpdate {
						use_index_rules: Some(use_index_rules),
						..Default::default()
					},
				)
				.await?;
		}
		Enable { enabled, .. } => manager.set_enabled(key, enabled).await?,
		Remove { .. } => manager.delete_conduit(key).await?,
		Recover { receipt, .. } => {
			ensure!(
				service.recover_mirror(key, receipt).await?,
				"No interrupted mirror"
			);
			state.error = None;
		}
		_ => unreachable!(),
	}
	if state.plan.as_ref().is_some_and(|(c, _, _)| *c == id) {
		state.plan = None;
	}
	notify(&lib, id, "changed");
	Ok(())
}

async fn status(lib: &Arc<Library>) -> Result<MirrorStatus> {
	let service = FileSyncService::new(lib.clone());
	let db = lib.db().conn();
	let mut state = lib.manual_mirrors.state.lock().await;
	let mut mirrors = Vec::new();
	let (pending, receipts) = service.mirror_receipts(&mut state.receipts).await?;
	for row in service.conduit_manager().list_all().await? {
		if row.sync_mode != "mirror" || row.schedule != "manual" {
			continue;
		}
		let id = row.uuid;
		let path = |entry| async move {
			Ok::<_, anyhow::Error>(
				directory_paths::Entity::find_by_id(entry)
					.one(db)
					.await?
					.map(|d| d.path)
					.unwrap_or_default(),
			)
		};
		let source = path(row.source_entry_id).await?;
		let target = path(row.target_entry_id).await?;
		let plan = state.plan.as_ref().filter(|(c, _, _)| *c == id);
		let run = state.run.as_ref().filter(|r| r.id == id);
		let history = sync_generation::Entity::find()
			.filter(sync_generation::Column::ConduitId.eq(row.id))
			.order_by_desc(sync_generation::Column::Id)
			.limit(30)
			.all(db)
			.await?
			.into_iter()
			.map(|g| MirrorAttempt {
				generation: g.generation,
				status: g.verification_status,
				copied: g.files_copied,
				removed: g.files_deleted,
				bytes: g.bytes_transferred,
				started: g.started_at.to_rfc3339(),
				receipt: receipts.get(&(id, g.id)).copied(),
			})
			.collect();
		mirrors.push(MirrorView {
			id,
			source,
			target,
			enabled: row.enabled,
			use_index_rules: row.use_index_rules,
			generation: row.sync_generation,
			plan: plan.map(|p| p.1).or_else(|| run.map(|r| r.plan)),
			summary: plan.map(|p| p.2.summary().clone()),
			running: run.is_some(),
			completed: run.map_or(0, |r| r.progress.completed.load(Ordering::Relaxed)),
			total: run.map_or(0, |r| r.total),
			error: state
				.error
				.as_ref()
				.filter(|(c, _)| *c == id)
				.map(|e| e.1.clone())
				.or(row.last_sync_error),
			recovery_required: pending == Some(id) && run.is_none(),
			history,
		});
	}
	Ok(MirrorStatus {
		library_id: lib.id(),
		mirrors,
	})
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MirrorAction(MirrorRequest);
impl LibraryAction for MirrorAction {
	type Input = MirrorRequest;
	type Output = MirrorStatus;
	fn action_kind(&self) -> &'static str {
		"sync.mirror"
	}
	fn from_input(input: Self::Input) -> Result<Self, String> {
		Ok(Self(input))
	}
	async fn execute(
		self,
		library: Arc<Library>,
		_: Arc<CoreContext>,
	) -> Result<MirrorStatus, ActionError> {
		if self.0.library_id != library.id() {
			return Err(ActionError::Internal("Library changed".into()));
		}
		operate(library.clone(), self.0.command)
			.await
			.map_err(|e| ActionError::Internal(format!("{e:#}")))?;
		status(&library)
			.await
			.map_err(|e| ActionError::Internal(e.to_string()))
	}
}
crate::register_library_action!(MirrorAction, "sync.mirror");

impl LibraryQuery for MirrorStatusQuery {
	type Input = Self;
	type Output = MirrorStatus;
	fn from_input(input: Self) -> QueryResult<Self> {
		Ok(input)
	}
	async fn execute(
		self,
		context: Arc<CoreContext>,
		session: SessionContext,
	) -> QueryResult<MirrorStatus> {
		let id = session
			.current_library_id
			.ok_or_else(|| QueryError::Internal("Select a library".into()))?;
		let lib = context
			.libraries()
			.await
			.get_library(id)
			.await
			.ok_or_else(|| QueryError::Internal("Library unavailable".into()))?;
		status(&lib)
			.await
			.map_err(|e| QueryError::Internal(e.to_string()))
	}
}
crate::register_library_query!(MirrorStatusQuery, "sync.mirrors");
