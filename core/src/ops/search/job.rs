//! # Background file searches
//!
//! Each open library owns a bounded set of snapshots. A watch receiver can
//! catch up even if the search finished before the client got its receipt.

use std::{
	collections::VecDeque,
	sync::Arc,
	time::{Duration, Instant},
};

use serde::{Deserialize, Serialize};
use specta::Type;
use tokio::sync::{watch, Mutex};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use super::{FileSearchInput, FileSearchOutput, FileSearchQuery};
use crate::{
	context::CoreContext,
	infra::{
		action::{error::ActionError, LibraryAction},
		api::SessionContext,
		event::Event,
		job::{prelude::*, traits::DynJob},
		query::{LibraryQuery, QueryError, QueryResult},
	},
	library::Library,
};

const MAX_SEARCHES: usize = 16;
const RETENTION: Duration = Duration::from_secs(120);

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct SearchStartInput {
	pub search: FileSearchInput,
}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct SearchReceipt {
	pub query_id: Uuid,
	pub job_id: Uuid,
}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct SearchResultsInput {
	pub query_id: Uuid,
	/// Wait briefly for a newer snapshot when the client already has this revision.
	pub after: Option<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct SearchCancelOutput {
	pub cancelled: bool,
}
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct SearchCancelInput {
	pub query_id: Uuid,
}

#[derive(Debug, Clone, Serialize, Deserialize, Type, PartialEq, Eq)]
pub enum SearchPhase {
	Queued,
	Running,
	Preview,
	Complete,
	Cancelled,
	Failed,
}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct SearchSnapshot {
	pub phase: SearchPhase,
	pub revision: u32,
	pub output: Option<FileSearchOutput>,
	pub error: Option<String>,
}

impl SearchSnapshot {
	fn terminal(&self) -> bool {
		matches!(
			self.phase,
			SearchPhase::Complete | SearchPhase::Cancelled | SearchPhase::Failed
		)
	}
}

#[derive(Debug)]
struct Slot {
	id: Uuid,
	state: watch::Sender<SearchSnapshot>,
	cancel: CancellationToken,
}

impl Slot {
	fn publish(
		&self,
		phase: SearchPhase,
		output: Option<FileSearchOutput>,
		error: Option<String>,
	) -> bool {
		self.state.send_if_modified(|s| {
			if s.terminal() {
				return false;
			}
			*s = SearchSnapshot {
				phase,
				revision: s.revision + 1,
				output,
				error,
			};
			true
		})
	}
	fn cancel(&self) -> bool {
		let changed = self.publish(SearchPhase::Cancelled, None, None);
		if changed {
			self.cancel.cancel();
		}
		changed
	}
}

#[derive(Default)]
pub(crate) struct SearchCache(Mutex<VecDeque<Arc<Slot>>>);
impl SearchCache {
	async fn reserve(&self) -> Result<Arc<Slot>, ActionError> {
		let mut slots = self.0.lock().await;
		if slots.len() >= MAX_SEARCHES {
			let index = slots
				.iter()
				.position(|s| s.state.borrow().terminal())
				.ok_or_else(|| ActionError::Internal("Too many active searches".into()))?;
			slots.remove(index);
		}
		let slot = Arc::new(Slot {
			id: Uuid::new_v4(),
			state: watch::Sender::new(SearchSnapshot {
				phase: SearchPhase::Queued,
				revision: 0,
				output: None,
				error: None,
			}),
			cancel: CancellationToken::new(),
		});
		slots.push_back(slot.clone());
		Ok(slot)
	}
	async fn get(&self, id: Uuid) -> Option<Arc<Slot>> {
		self.0.lock().await.iter().find(|s| s.id == id).cloned()
	}
	async fn remove(&self, id: Uuid) {
		self.0.lock().await.retain(|s| s.id != id);
	}
}

#[derive(Debug, Serialize, Deserialize, Job)]
pub struct SearchJob {
	query_id: Uuid,
	#[serde(skip)]
	input: Option<FileSearchInput>,
}

impl Job for SearchJob {
	const NAME: &'static str = "search";
	const RESUMABLE: bool = false;
	const DESCRIPTION: Option<&'static str> = Some("Search library files");
}
impl DynJob for SearchJob {
	fn job_name(&self) -> &'static str {
		Self::NAME
	}
	// Interactive queries should not fill job history with every keystroke.
	fn should_persist(&self) -> bool {
		false
	}
}

#[async_trait::async_trait]
impl JobHandler for SearchJob {
	type Output = JobOutput;
	async fn run(&mut self, ctx: JobContext<'_>) -> JobResult<Self::Output> {
		let library = ctx.library_arc();
		let input = self
			.input
			.take()
			.ok_or_else(|| JobError::invalid_state("Missing search input"))?;
		let slot = library
			.searches
			.get(self.query_id)
			.await
			.ok_or_else(|| JobError::invalid_state("Expired search"))?;
		if !slot.publish(SearchPhase::Running, None, None) {
			return Err(JobError::Interrupted);
		}
		ctx.progress(Progress::Percentage(0.0));
		let started = Instant::now();
		let preview = |page| {
			slot.publish(
				SearchPhase::Preview,
				Some(FileSearchOutput::new_persistent(
					page,
					slot.id,
					started.elapsed().as_millis() as u64,
				)),
				None,
			);
			ctx.progress(Progress::Percentage(0.5));
		};
		let query = FileSearchQuery::new(input);
		let context = library.core_context().clone();
		let result = tokio::select! {
			biased;
			_ = slot.cancel.cancelled() => return Err(JobError::Interrupted),
			result = query.run_search(context.clone(), library.clone(), slot.id, Some(&preview)) => result,
		};
		match result {
			Ok(output) => {
				if !slot.publish(SearchPhase::Complete, Some(output), None) {
					return Err(JobError::Interrupted);
				}
				ctx.progress(Progress::Percentage(1.0));
				context.events.emit(Event::SearchResultsReady {
					library_id: library.id(),
					query_id: slot.id,
				});
				Ok(JobOutput::Success)
			}
			Err(e) => {
				slot.publish(SearchPhase::Failed, None, Some(e.to_string()));
				Err(JobError::execution(e))
			}
		}
	}
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SearchAction(SearchStartInput);
impl LibraryAction for SearchAction {
	const TRANSIENT: bool = true;
	type Input = SearchStartInput;
	type Output = SearchReceipt;
	fn from_input(input: Self::Input) -> Result<Self, String> {
		input.search.validate()?;
		Ok(Self(input))
	}
	fn action_kind(&self) -> &'static str {
		"search.start"
	}
	async fn execute(
		self,
		library: Arc<Library>,
		_: Arc<CoreContext>,
	) -> Result<Self::Output, ActionError> {
		let slot = library.searches.reserve().await?;
		let query_id = slot.id;
		let job = SearchJob {
			query_id,
			input: Some(self.0.search),
		};
		let handle = match library.jobs().dispatch(job).await {
			Ok(handle) => handle,
			Err(e) => {
				library.searches.remove(query_id).await;
				return Err(ActionError::Job(e));
			}
		};
		let job_id = handle.id().0;
		let owner = Arc::downgrade(&library);
		tokio::spawn(async move {
			match tokio::time::timeout(RETENTION, handle.wait()).await {
				Ok(Ok(_)) => {}
				Ok(Err(e)) => {
					slot.publish(SearchPhase::Failed, None, Some(e.to_string()));
				}
				Err(_) => {
					slot.cancel();
				}
			}
			drop(slot);
			tokio::time::sleep(RETENTION).await;
			if let Some(library) = owner.upgrade() {
				library.searches.remove(query_id).await;
			}
		});
		Ok(SearchReceipt { query_id, job_id })
	}
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SearchCancelAction(SearchCancelInput);
impl LibraryAction for SearchCancelAction {
	const TRANSIENT: bool = true;
	type Input = SearchCancelInput;
	type Output = SearchCancelOutput;
	fn from_input(input: Self::Input) -> Result<Self, String> {
		Ok(Self(input))
	}
	fn action_kind(&self) -> &'static str {
		"search.cancel"
	}
	async fn execute(
		self,
		library: Arc<Library>,
		_: Arc<CoreContext>,
	) -> Result<Self::Output, ActionError> {
		Ok(SearchCancelOutput {
			cancelled: library
				.searches
				.get(self.0.query_id)
				.await
				.is_some_and(|slot| slot.cancel()),
		})
	}
}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct SearchResultsQuery(SearchResultsInput);
impl LibraryQuery for SearchResultsQuery {
	type Input = SearchResultsInput;
	type Output = SearchSnapshot;
	fn from_input(input: Self::Input) -> QueryResult<Self> {
		Ok(Self(input))
	}
	async fn execute(
		self,
		context: Arc<CoreContext>,
		session: SessionContext,
	) -> QueryResult<SearchSnapshot> {
		let id = session
			.current_library_id
			.ok_or_else(|| QueryError::Internal("No library in session".into()))?;
		let library = context
			.libraries()
			.await
			.get_library(id)
			.await
			.ok_or_else(|| QueryError::Internal("Library not found".into()))?;
		let slot = library
			.searches
			.get(self.0.query_id)
			.await
			.ok_or_else(|| QueryError::Internal("Unknown or expired search".into()))?;
		let mut rx = slot.state.subscribe();
		let wait = {
			let current = rx.borrow_and_update();
			!current.terminal() && self.0.after == Some(current.revision)
		};
		if wait {
			let _ = tokio::time::timeout(Duration::from_secs(1), rx.changed()).await;
		}
		let snapshot = rx.borrow().clone();
		Ok(snapshot)
	}
}

crate::register_library_action!(SearchAction, "search.start");
crate::register_library_action!(SearchCancelAction, "search.cancel");
crate::register_library_query!(SearchResultsQuery, "search.results");
