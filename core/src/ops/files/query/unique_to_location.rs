//! Query to find files that exist only in a specific location
//!
//! This query uses content identity to identify files that are unique to a given location,
//! meaning their content hash doesn't appear in any other location. It compares locations and not
//! disks: a copy in another folder of the same disk is enough to leave this list, so use
//! `redundancy.summary` to know which files a disk failure would take.

use crate::infra::query::{QueryError, QueryResult};
use crate::{
	context::CoreContext,
	domain::{addressing::WingPath, File},
	infra::db::entities::{device, entry, location},
	infra::query::LibraryQuery,
};
use sea_orm::{
	ColumnTrait, ConnectionTrait, DatabaseConnection, EntityTrait, QueryFilter, Statement,
};
use serde::{Deserialize, Serialize};
use specta::Type;
use std::{collections::HashMap, path::PathBuf, sync::Arc};
use uuid::Uuid;

/// Input for finding files unique to a location
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct UniqueToLocationInput {
	/// The location ID to find unique files for
	pub location_id: Uuid,
	/// Optional limit on number of results
	pub limit: Option<u32>,
}

/// Output containing files that are unique to the specified location
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct UniqueToLocationOutput {
	/// Files that exist only in the specified location
	pub unique_files: Vec<File>,
	/// Total count of unique files, before `limit` shortens the list
	pub total_count: u32,
	/// Total size of every unique file in bytes, before `limit`
	pub total_size: u64,
	/// Files of the location without a content hash. They are not in `unique_files`, because
	/// nothing can tell whether a copy exists elsewhere.
	pub unhashed_count: u32,
	/// Size of the files without a content hash in bytes
	pub unhashed_size: u64,
}

/// Query to find files unique to a location
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct UniqueToLocationQuery {
	pub input: UniqueToLocationInput,
}

impl UniqueToLocationQuery {
	pub fn new(location_id: Uuid) -> Self {
		Self {
			input: UniqueToLocationInput {
				location_id,
				limit: None,
			},
		}
	}

	pub fn with_limit(location_id: Uuid, limit: u32) -> Self {
		Self {
			input: UniqueToLocationInput {
				location_id,
				limit: Some(limit),
			},
		}
	}
}

impl LibraryQuery for UniqueToLocationQuery {
	type Input = UniqueToLocationInput;
	type Output = UniqueToLocationOutput;

	fn from_input(input: Self::Input) -> QueryResult<Self> {
		Ok(Self { input })
	}

	async fn execute(
		self,
		context: Arc<CoreContext>,
		session: crate::infra::api::SessionContext,
	) -> QueryResult<Self::Output> {
		let library_id = session
			.current_library_id
			.ok_or_else(|| QueryError::Internal("No library in session".to_string()))?;
		let library = context
			.libraries()
			.await
			.get_library(library_id)
			.await
			.ok_or_else(|| QueryError::Internal("Library not found".to_string()))?;

		let db = library.db().conn();

		// Execute the query to find unique files
		self.find_unique_files_in_location(db).await
	}
}

impl UniqueToLocationQuery {
	/// Lists the files under the location whose content has no copy outside it.
	///
	/// The location's subtree is the set of closure descendants of its root entry.
	/// Every file outside that set counts as a copy elsewhere, including files of
	/// indexed volumes. Files left behind by a volume that was removed from the
	/// library do not count.
	/// Totals cover every unique file; `limit` only shortens the returned list.
	async fn find_unique_files_in_location(
		&self,
		db: &DatabaseConnection,
	) -> QueryResult<UniqueToLocationOutput> {
		let location_model = location::Entity::find()
			.filter(location::Column::Uuid.eq(self.input.location_id))
			.one(db)
			.await?
			.ok_or_else(|| QueryError::Internal("Location not found".to_string()))?;
		let Some(root_entry_id) = location_model.entry_id else {
			return Ok(UniqueToLocationOutput {
				unique_files: Vec::new(),
				total_count: 0,
				total_size: 0,
				unhashed_count: 0,
				unhashed_size: 0,
			});
		};
		let device_slug = device::Entity::find_by_id(location_model.device_id)
			.one(db)
			.await?
			.map(|device| device.slug)
			.ok_or_else(|| QueryError::Internal("Location device not found".to_string()))?;

		let unique_files_query = r#"
			WITH in_location AS (
				SELECT descendant_id AS id FROM entry_closure WHERE ancestor_id = ?1
			),
			elsewhere AS (
				SELECT DISTINCT ci.content_hash
				FROM entries e
				JOIN content_identities ci ON ci.id = e.content_id
				WHERE e.kind = 0
				  AND e.volume_id IN (SELECT id FROM volumes)
				  AND e.id NOT IN (SELECT id FROM in_location)
			)
			SELECT e.id AS entry_id, e.size AS size, dp.path AS parent_path
			FROM entries e
			JOIN in_location il ON il.id = e.id
			JOIN content_identities ci ON ci.id = e.content_id
			JOIN directory_paths dp ON dp.entry_id = e.parent_id
			WHERE e.kind = 0
			  AND ci.content_hash NOT IN (SELECT content_hash FROM elsewhere)
			ORDER BY e.name, e.id
		"#;

		let rows = db
			.query_all_raw(Statement::from_sql_and_values(
				sea_orm::DatabaseBackend::Sqlite,
				unique_files_query,
				[root_entry_id.into()],
			))
			.await?;

		let mut total_size = 0u64;
		let mut listed = Vec::new();
		for row in &rows {
			let entry_id: i32 = row.try_get("", "entry_id")?;
			let size: i64 = row.try_get("", "size")?;
			let parent_path: String = row.try_get("", "parent_path")?;
			total_size += size.max(0) as u64;
			if self
				.input
				.limit
				.map_or(true, |limit| listed.len() < limit as usize)
			{
				listed.push((entry_id, PathBuf::from(parent_path)));
			}
		}

		let mut models: HashMap<i32, entry::Model> = HashMap::new();
		for chunk in listed.chunks(500) {
			let ids = chunk.iter().map(|(id, _)| *id).collect::<Vec<_>>();
			for model in entry::Entity::find()
				.filter(entry::Column::Id.is_in(ids))
				.all(db)
				.await?
			{
				models.insert(model.id, model);
			}
		}

		let files = listed
			.into_iter()
			.filter_map(|(entry_id, parent_path)| {
				let model = models.remove(&entry_id)?;
				let file_name = match model.extension.as_deref() {
					Some(ext) if !ext.is_empty() => format!("{}.{}", model.name, ext),
					_ => model.name.clone(),
				};
				let wing_path = WingPath::Physical {
					device_slug: device_slug.clone(),
					path: parent_path.join(file_name),
				};
				Some(File::from_entity_model(model, wing_path))
			})
			.collect();

		let unhashed = db
			.query_one_raw(Statement::from_sql_and_values(
				sea_orm::DatabaseBackend::Sqlite,
				r#"
				SELECT COUNT(*) AS files, COALESCE(SUM(e.size), 0) AS bytes
				FROM entry_closure ec
				JOIN entries e ON e.id = ec.descendant_id
				WHERE ec.ancestor_id = ?1 AND e.kind = 0 AND e.content_id IS NULL
				"#,
				[root_entry_id.into()],
			))
			.await?
			.ok_or_else(|| QueryError::Internal("COUNT returned no row".to_string()))?;

		Ok(UniqueToLocationOutput {
			unique_files: files,
			total_count: rows.len() as u32,
			total_size,
			unhashed_count: unhashed.try_get::<i64>("", "files")?.max(0) as u32,
			unhashed_size: unhashed.try_get::<i64>("", "bytes")?.max(0) as u64,
		})
	}
}

// Register the query
crate::register_library_query!(UniqueToLocationQuery, "files.unique_to_location");
