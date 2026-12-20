//! # Private Explorer searches and collections
//! A revision check prevents stale windows from restoring cleared history.
//! Entry UUIDs survive renames and remain explicit when a member goes offline.

use std::sync::Arc;

use sea_orm::{ConnectionTrait, Statement};
use serde::{Deserialize, Serialize};
use specta::Type;
use uuid::Uuid;

use crate::{
	context::CoreContext,
	domain::WingPath,
	infra::{
		action::{error::ActionError, LibraryAction},
		api::SessionContext,
		query::{LibraryQuery, QueryError, QueryResult},
	},
	library::Library,
};

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct ExplorerSearchDefinition {
	pub name: String,
	pub text: String,
	pub root: Option<WingPath>,
	pub location_id: Option<Uuid>,
	pub folder: bool,
	pub sort_by: String,
	pub direction: super::SortDirection,
	pub filters: super::SearchFilters,
	pub semantic: bool,
	pub by_topic: bool,
	pub size_preset: Option<String>,
	pub date_preset: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct ManualCollection {
	pub name: String,
	pub members: Vec<Uuid>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct SearchWorkspace {
	pub library_id: Uuid,
	pub version: u32,
	pub revision: u32,
	pub saved: Vec<ExplorerSearchDefinition>,
	pub collections: Vec<ManualCollection>,
	pub history_limit: u32,
	pub recent: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct SearchWorkspaceQuery;

impl LibraryQuery for SearchWorkspaceQuery {
	type Input = SearchWorkspaceQuery;
	type Output = SearchWorkspace;

	fn from_input(input: Self::Input) -> QueryResult<Self> {
		Ok(input)
	}

	async fn execute(
		self,
		context: Arc<CoreContext>,
		session: SessionContext,
	) -> QueryResult<Self::Output> {
		let id = session
			.current_library_id
			.ok_or_else(|| QueryError::Internal("No library selected".into()))?;
		let library = context
			.libraries()
			.await
			.get_library(id)
			.await
			.ok_or_else(|| QueryError::Internal("Library unavailable".into()))?;
		let db = library.db().conn();
		let row = db
			.query_one_raw(Statement::from_string(
				db.get_database_backend(),
				"SELECT revision, payload FROM search_workspace WHERE id=1".to_owned(),
			))
			.await?
			.ok_or_else(|| QueryError::Internal("Missing search settings".into()))?;
		let revision: i64 = row.try_get("", "revision")?;
		if revision == 0 {
			return Ok(SearchWorkspace {
				library_id: id,
				version: 1,
				revision: 0,
				saved: vec![],
				collections: vec![],
				history_limit: 0,
				recent: vec![],
			});
		}
		let mut state: SearchWorkspace =
			serde_json::from_str(&row.try_get::<String>("", "payload")?)
				.map_err(|_| QueryError::Internal("Invalid search settings".into()))?;
		if state.version != 1 || i64::from(state.revision) != revision {
			return Err(QueryError::Internal("Unsupported search settings".into()));
		}
		state.library_id = id;
		Ok(state)
	}
}

crate::register_library_query!(SearchWorkspaceQuery, "search.workspace");

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SaveSearchWorkspace(SearchWorkspace);

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct SearchWorkspaceRevision {
	pub revision: u32,
}

impl LibraryAction for SaveSearchWorkspace {
	type Input = SearchWorkspace;
	type Output = SearchWorkspaceRevision;

	fn action_kind(&self) -> &'static str {
		"search.save_workspace"
	}

	fn from_input(mut input: Self::Input) -> Result<Self, String> {
		if input.version != 1 || input.history_limit > 50 || input.revision == u32::MAX {
			return Err("Invalid workspace version or limit".into());
		}
		input.recent.truncate(input.history_limit as usize);
		if input.recent.iter().any(|q| q.len() > 1000)
			|| input.saved.iter().any(|s| {
				s.name.trim().is_empty()
					|| s.text.len() > 1000
					|| (s.root.is_none() && (s.folder || s.location_id.is_some()))
			}) {
			return Err("Invalid saved search".into());
		}
		Ok(Self(input))
	}

	async fn execute(
		mut self,
		library: Arc<Library>,
		_context: Arc<CoreContext>,
	) -> Result<Self::Output, ActionError> {
		if self.0.library_id != library.id() {
			return Err(ActionError::Internal("Library changed".into()));
		}
		let db = library.db().conn();
		let revision = self.0.revision;
		self.0.revision += 1;
		let payload =
			serde_json::to_string(&self.0).map_err(|e| ActionError::Internal(e.to_string()))?;
		if payload.len() > 2_000_000 {
			return Err(ActionError::Internal("Search settings too large".into()));
		}
		let statement = Statement::from_sql_and_values(
			db.get_database_backend(),
			"UPDATE search_workspace SET revision=revision+1, payload=? WHERE id=1 AND revision=?",
			[
				sea_orm::Value::from(payload),
				sea_orm::Value::from(i64::from(revision)),
			],
		);
		let result = db
			.execute_raw(statement)
			.await
			.map_err(ActionError::SeaOrm)?;
		if result.rows_affected() != 1 {
			return Err(ActionError::Internal(
				"Search settings changed in another window".into(),
			));
		}
		Ok(SearchWorkspaceRevision {
			revision: self.0.revision,
		})
	}
}
crate::register_library_action!(SaveSearchWorkspace, "search.save_workspace");
