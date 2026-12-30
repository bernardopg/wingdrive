use super::output::LocationsListOutput;
use crate::domain::{addressing::WingPath, Location};
use crate::infra::query::{QueryError, QueryResult};
use crate::{context::CoreContext, infra::query::LibraryQuery};
use sea_orm::{ConnectionTrait, DbBackend, FromQueryResult, Statement};
use serde::{Deserialize, Serialize};
use specta::Type;
use std::sync::Arc;
use uuid::Uuid;

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct LocationsListQueryInput;

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct LocationsListQuery;

impl LibraryQuery for LocationsListQuery {
	type Input = LocationsListQueryInput;
	type Output = LocationsListOutput;

	fn from_input(_input: Self::Input) -> QueryResult<Self> {
		Ok(Self {})
	}

	async fn execute(
		self,
		context: Arc<CoreContext>,
		session: crate::infra::api::SessionContext,
	) -> QueryResult<Self::Output> {
		crate::infra::job::budget::record_foreground();
		let library_id = session
			.current_library_id
			.ok_or_else(|| QueryError::Internal("No library selected".to_string()))?;

		let library = context
			.libraries()
			.await
			.get_library(library_id)
			.await
			.ok_or_else(|| QueryError::Internal("Library not found".to_string()))?;

		let db = library.db().conn();

		// Foreground polling must not hydrate every root and issue two extra
		// queries per location while an indexer is writing.
		let rows = db
			.query_all_raw(Statement::from_string(
				DbBackend::Sqlite,
				"SELECT l.*, e.id AS root_key, p.path AS root_path, d.slug AS device_slug, d.uuid AS device_uuid,
             w.available AS disk_available
             FROM locations l
             LEFT JOIN location_watcher_state w ON w.location_id = l.id
             LEFT JOIN entries e ON e.id = l.entry_id
             LEFT JOIN directory_paths p ON p.entry_id = e.id
             LEFT JOIN devices d ON d.id = l.device_id",
			))
			.await?;
		let mut out = Vec::with_capacity(rows.len());
		for row in rows {
			let location_model =
				crate::infra::db::entities::location::Model::from_query_result(&row, "")?;
			let Some(root) = row.try_get::<Option<i32>>("", "root_key")? else {
				tracing::warn!(location_id = %location_model.uuid, "Location has no root entry, skipping");
				continue;
			};
			let path = row
				.try_get::<Option<String>>("", "root_path")?
				.ok_or_else(|| {
					QueryError::Internal(format!(
						"No directory path found for location {} entry {}",
						location_model.uuid, root
					))
				})?;
			let slug = row
				.try_get::<Option<String>>("", "device_slug")?
				.zip(row.try_get::<Option<Uuid>>("", "device_uuid")?)
				.map(|(slug, id)| WingPath::device_name(id, &slug))
				.ok_or_else(|| {
					QueryError::Internal(format!(
						"Device not found for location {}",
						location_model.uuid
					))
				})?;
			let wing_path = WingPath::from_stored_location(&slug, &path);

			out.push(Location {
				is_available: row
					.try_get::<Option<bool>>("", "disk_available")?
					.unwrap_or(true),
				..Location::from_db_model(&location_model, library_id, wing_path)
			});
		}

		Ok(LocationsListOutput { locations: out })
	}
}

crate::register_library_query!(LocationsListQuery, "locations.list");
