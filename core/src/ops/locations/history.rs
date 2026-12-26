//! # Local scan attempts and exclusion review
//! Resolve the root from the active library so remote metadata cannot grant local access.

use super::{
	rescan::{
		action::{LocationRescanAction, LocationRescanInput},
		output::LocationRescanOutput,
	},
	update::{LocationUpdateAction, LocationUpdateInput},
};
use crate::{
	context::CoreContext,
	domain::location::JobPolicies,
	infra::{
		action::{error::ActionError, LibraryAction},
		api::SessionContext,
		query::{LibraryQuery, QueryError, QueryResult},
	},
	library::Library,
	location::nesting::Boundaries,
	ops::indexing::rules::exclusions,
	service::stale,
};
use anyhow::{ensure, Context, Result};
use sea_orm::{ConnectionTrait, DatabaseConnection, DbBackend, FromQueryResult, Statement, Value};
use serde::{Deserialize, Serialize};
use specta::Type;
use std::sync::Arc;
use uuid::Uuid;

fn sql(query: &str, args: impl IntoIterator<Item = Value>) -> Statement {
	Statement::from_sql_and_values(DbBackend::Sqlite, query, args)
}

pub(crate) async fn begin(db: &DatabaseConnection, id: Uuid, job: String) -> Option<i64> {
	match db
		.execute_raw(sql(
			"INSERT INTO location_scans(location_id,job) SELECT id,? FROM locations WHERE uuid=?",
			[job.into(), id.into()],
		))
		.await
	{
		Ok(row) if row.rows_affected() == 1 => Some(row.last_insert_id() as i64),
		Err(error) => {
			tracing::warn!(%error,"Failed to start scan history");
			None
		}
		_ => None,
	}
}
pub(crate) async fn finish(db: &DatabaseConnection, row: i64, status: &str, files: Option<i64>) {
	if let Err(error) = db
		.execute_raw(sql(
			"UPDATE location_scans SET finished=unixepoch(), status=?, files=? WHERE id=?",
			[status.into(), files.into(), row.into()],
		))
		.await
	{
		tracing::warn!(%error,"Failed to finish scan history");
	}
}

#[derive(Debug, Clone, Serialize, Deserialize, Type, FromQueryResult)]
pub struct ScanAttempt {
	pub id: i64,
	pub job: String,
	pub started: i64,
	pub finished: Option<i64>,
	pub status: String,
	pub files: Option<i64>,
}
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct ScanHistoryInput {
	pub location_id: Uuid,
	pub before: Option<i64>,
	pub patterns: Option<Vec<String>>,
}
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct ScanHistoryPage {
	pub scans: Vec<ScanAttempt>,
	pub next: Option<i64>,
	pub local: bool,
	pub readable: bool,
	pub review: Option<ExclusionReview>,
}
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct ExclusionReview {
	pub matches: u32,
	pub examples: Vec<String>,
	pub token: String,
}
#[derive(FromQueryResult)]
struct Candidate {
	id: i32,
	path: String,
	name: String,
	extension: Option<String>,
}

async fn review(
	library: &Library,
	loc: &crate::infra::db::entities::location::Model,
	patterns: &[String],
) -> Result<ExclusionReview> {
	let root = stale::root(library, loc).await?;
	stale::check_root(library, loc.uuid, &root).await?;
	tokio::fs::read_dir(&root).await?;
	ensure!(
		!library.jobs().has_active_indexer(loc.uuid).await,
		"Scan in progress"
	);
	let set = exclusions(patterns)?;
	// Nested locations have exclusions of their own; these do not remove their files.
	let nested = Boundaries::load(library.db().conn(), loc.uuid, &root).await?;
	let mut digest = blake3::Hasher::new();
	digest.update(&serde_json::to_vec(&(
		loc.uuid,
		&root,
		&loc.job_policies,
		patterns,
	))?);
	let mut matches = 0;
	let mut examples = Vec::new();
	let mut after = 0;
	let parent = loc.entry_id.context("Missing location root")?;
	while !patterns.is_empty() {
		let rows = Candidate::find_by_statement(sql(
			"SELECT e.id, d.path, e.name, e.extension
			 FROM entry_closure c
			 JOIN directory_paths d ON d.entry_id = c.descendant_id
			 JOIN entries e ON e.parent_id = d.entry_id
			 WHERE c.ancestor_id = ? AND e.id > ?
			 ORDER BY e.id LIMIT 1024",
			[parent.into(), after.into()],
		))
		.all(library.db().conn())
		.await?;
		if rows.is_empty() {
			break;
		}
		for row in rows {
			after = row.id;
			let mut path = std::path::PathBuf::from(row.path);
			path.push(match row.extension.filter(|v| !v.is_empty()) {
				Some(ext) => format!("{}.{ext}", row.name),
				None => row.name,
			});
			if nested.hide(&path) {
				continue;
			}
			let relative = path.strip_prefix(&root)?;
			if relative
				.ancestors()
				.take_while(|p| !p.as_os_str().is_empty())
				.any(|p| set.is_match(p))
			{
				digest.update(&serde_json::to_vec(&(after, relative))?);
				matches += 1;
				if examples.len() < 5 {
					examples.push(relative.to_string_lossy().into_owned());
				}
			}
		}
	}
	Ok(ExclusionReview {
		matches,
		examples,
		token: digest.finalize().to_string(),
	})
}

pub struct History(ScanHistoryInput);
impl LibraryQuery for History {
	type Input = ScanHistoryInput;
	type Output = ScanHistoryPage;
	fn from_input(input: Self::Input) -> QueryResult<Self> {
		Ok(Self(input))
	}
	async fn execute(
		self,
		context: Arc<CoreContext>,
		session: SessionContext,
	) -> QueryResult<Self::Output> {
		let id = session
			.current_library_id
			.ok_or_else(|| QueryError::Internal("Missing library".into()))?;
		let library = context
			.libraries()
			.await
			.get_library(id)
			.await
			.ok_or(QueryError::LibraryNotFound(id))?;
		let input = self.0;
		let mut page = ScanHistoryPage {
			scans: vec![],
			next: None,
			local: false,
			readable: false,
			review: None,
		};
		let Ok(loc) = stale::local(&library, input.location_id).await else {
			return Ok(page);
		};
		page.local = true;
		if let Ok(root) = stale::root(&library, &loc).await {
			page.readable = stale::check_root(&library, loc.uuid, &root).await.is_ok()
				&& tokio::fs::read_dir(root).await.is_ok();
		}
		if let Some(patterns) = input.patterns {
			page.review = Some(
				review(&library, &loc, &patterns)
					.await
					.map_err(|e| QueryError::Internal(e.to_string()))?,
			);
		}
		page.scans = ScanAttempt::find_by_statement(sql(
			"SELECT * FROM location_scans WHERE location_id=? AND id<? ORDER BY id DESC LIMIT 11",
			[loc.id.into(), input.before.unwrap_or(i64::MAX).into()],
		))
		.all(library.db().conn())
		.await
		.map_err(|e| QueryError::Internal(e.to_string()))?;
		if page.scans.len() > 10 {
			page.scans.truncate(10);
			page.next = page.scans.last().map(|s| s.id);
		}
		Ok(page)
	}
}
crate::register_library_query!(History, "locations.scanHistory");

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct ApplyExclusionsInput {
	pub location_id: Uuid,
	pub patterns: Vec<String>,
	pub token: String,
}
pub struct ApplyExclusions(ApplyExclusionsInput);
impl LibraryAction for ApplyExclusions {
	type Input = ApplyExclusionsInput;
	type Output = LocationRescanOutput;
	fn from_input(input: Self::Input) -> Result<Self, String> {
		Ok(Self(input))
	}
	async fn execute(
		self,
		library: Arc<Library>,
		context: Arc<CoreContext>,
	) -> Result<Self::Output, ActionError> {
		let ApplyExclusionsInput {
			location_id,
			patterns,
			token,
		} = self.0;
		let invalid = |e: anyhow::Error| ActionError::InvalidInput(e.to_string());
		let loc = stale::local(&library, location_id).await.map_err(invalid)?;
		if review(&library, &loc, &patterns)
			.await
			.map_err(invalid)?
			.token
			!= token
		{
			return Err(ActionError::InvalidInput("Review expired".into()));
		}
		let mut policies: JobPolicies = loc
			.job_policies
			.as_deref()
			.map(serde_json::from_str)
			.transpose()
			.map_err(|e| ActionError::InvalidInput(e.to_string()))?
			.unwrap_or_default();
		let defaults = library.config().await.settings.indexer;
		policies
			.indexing
			.get_or_insert_with(|| defaults.into())
			.exclude_globs = patterns;
		LocationUpdateAction::new(LocationUpdateInput {
			id: location_id,
			index_mode: None,
			name: None,
			job_policies: Some(policies),
		})
		.execute(library.clone(), context.clone())
		.await?;
		LocationRescanAction::new(LocationRescanInput {
			location_id,
			full_rescan: false,
		})
		.execute(library, context)
		.await
	}
	fn action_kind(&self) -> &'static str {
		"locations.applyExclusions"
	}
}
crate::register_library_action!(ApplyExclusions, "locations.applyExclusions");
