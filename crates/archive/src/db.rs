//! SourceDb: handle for reading/writing records in a source database.

use std::collections::{HashMap, HashSet};
use std::fmt::Write;
use std::sync::{Mutex, PoisonError};

use sqlx::{Connection, SqliteConnection};

use crate::error::{Error, Result};
use crate::schema::codegen::{
	relation_ddl, screening_ddl, search_ddl, unbounded_update_trigger, DELETED_PARENTS,
	PREFIX_INDEX, STEM_INDEX, VERDICT_INDEX,
};
use crate::schema::{DataTypeSchema, Junction};
use crate::search::rank::{fts5_rarity, SourceMatches};
use crate::writer::SourceWriter;

pub(crate) fn pluralize(name: &str) -> String {
	format!("{name}s")
}

/// Handle to a single source's SQLite database.
pub struct SourceDb {
	pool: sqlx::SqlitePool,
	schema: DataTypeSchema,
	/// The connections of the writers that this handle opened, for [`Self::close`].
	writers: Mutex<Vec<sqlx::SqlitePool>>,
}

/// A record as a source database stores it, from [`SourceDb::records`].
#[derive(Debug, Clone, PartialEq)]
pub struct StoredRecord {
	pub external_id: String,
	/// Declared fields, each as text or `null`.
	pub fields: serde_json::Map<String, serde_json::Value>,
}

/// A record that needs embedding.
#[derive(Debug, Clone)]
pub struct EmbeddingRecord {
	pub id: String,
	pub content: String,
}

/// A record that needs safety screening.
#[derive(Debug, Clone)]
pub struct ScreeningRecord {
	pub id: String,
	pub content: String,
}

/// A record as a list or a panel shows it.
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct ItemRow {
	pub id: String,
	/// Where the record stands in its model: larger for one that arrived later, and the same for
	/// as long as the record exists.
	#[sqlx(rename = "item_position")]
	pub position: i64,
	pub external_id: String,
	pub title: String,
	pub preview: Option<String>,
	pub subtitle: Option<String>,
	/// The value of the model's date field, as stored; `None` when it has none.
	pub date: Option<String>,
	/// What the safety screening decided about the record's text: `unscreened`, `safe`,
	/// `flagged` or `quarantined`.
	pub safety_verdict: Option<String>,
}

impl ItemRow {
	/// Whether the screening found the text dangerous. Such a record is never searchable, and
	/// whoever shows it says so.
	pub fn is_quarantined(&self) -> bool {
		self.safety_verdict.as_deref() == Some("quarantined")
	}

	/// A record without a title takes the start of its text, or its id in the service, so that
	/// no row is blank.
	pub(crate) fn titled(mut self) -> Self {
		if self.title.trim().is_empty() {
			let line = self
				.preview
				.as_deref()
				.and_then(|text| text.lines().map(str::trim).find(|line| !line.is_empty()));
			self.title = match line {
				Some(line) => line.chars().take(80).collect(),
				None => self.external_id.clone(),
			};
		}
		self
	}
}

/// An FTS search hit.
#[derive(Debug, Clone)]
pub struct FtsHit {
	pub id: String,
	pub external_id: String,
	pub title: String,
	pub preview: Option<String>,
	pub subtitle: Option<String>,
	pub date: Option<String>,
	/// Text around the match, with each matched term between [`SNIPPET_MATCH_START`] and
	/// [`SNIPPET_MATCH_END`], and `…` where text was cut.
	pub snippet: Option<String>,
	pub safety_verdict: Option<String>,
	pub safety_score: Option<u8>,
}

/// Marks where a matched term starts in [`FtsHit::snippet`].
pub const SNIPPET_MATCH_START: char = '\u{2}';
/// Marks where a matched term ends in [`FtsHit::snippet`].
pub const SNIPPET_MATCH_END: char = '\u{3}';

/// The condition of a record that waits for the safety screening.
const UNSCREENED: &str = "(_safety_verdict = 'unscreened' OR _safety_verdict IS NULL)";

/// Temporal filter for date range queries.
pub struct TemporalFilter<'a> {
	pub date_after: Option<&'a str>,
	pub date_before: Option<&'a str>,
}

impl SourceDb {
	/// Create a new SourceDb handle.
	pub(crate) fn new(pool: sqlx::SqlitePool, schema: DataTypeSchema) -> Self {
		Self {
			pool,
			schema,
			writers: Mutex::default(),
		}
	}

	/// Remembers the connection of a writer, which a caller may drop without closing it.
	pub(crate) fn opened_writer(&self, pool: sqlx::SqlitePool) {
		let mut writers = self.writers.lock().unwrap_or_else(PoisonError::into_inner);
		writers.retain(|writer| !writer.is_closed());
		writers.push(pool);
	}

	/// Closes every connection of this handle and waits until the files are closed. A handle that
	/// is only dropped closes them some time later, and Windows deletes no open file.
	pub async fn close(&self) {
		let writers =
			std::mem::take(&mut *self.writers.lock().unwrap_or_else(PoisonError::into_inner));
		for writer in writers {
			writer.close().await;
		}
		self.pool.close().await;
	}

	/// Get the underlying connection pool.
	pub fn pool(&self) -> &sqlx::SqlitePool {
		&self.pool
	}

	/// Get the schema.
	pub fn schema(&self) -> &DataTypeSchema {
		&self.schema
	}

	/// Ensure system columns exist on all model tables.
	pub async fn ensure_system_columns(&self) -> Result<()> {
		let system_columns = [
			("_embedded_at", "TEXT"),
			("_safety_score", "INTEGER"),
			("_safety_verdict", "TEXT DEFAULT 'unscreened'"),
			("_safety_version", "TEXT"),
		];

		for model_name in self.schema.models.keys() {
			let table = pluralize(model_name);
			for (col_name, col_type) in &system_columns {
				let rows = sqlx::query_as::<_, (String,)>(sqlx::AssertSqlSafe(format!(
					"SELECT name FROM pragma_table_info(\"{table}\") WHERE name = ?"
				)))
				.bind(col_name)
				.fetch_optional(&self.pool)
				.await?;

				if rows.is_none() {
					let sql =
						format!("ALTER TABLE \"{table}\" ADD COLUMN \"{col_name}\" {col_type}");
					sqlx::query(sqlx::AssertSqlSafe(sql))
						.execute(&self.pool)
						.await?;
					tracing::info!(table, column = col_name, "added system column");
				}
			}
		}

		Ok(())
	}

	/// Add the relation columns, junction tables and indexes that `schema` declares and the
	/// database lacks: an adapter update may add a relation to a model that exists, and sources
	/// of earlier versions have no index on theirs, nor one that finds the records of the other
	/// models that wait for screening.
	pub(crate) async fn ensure_relations(&self, schema: &DataTypeSchema) -> Result<()> {
		let known: HashSet<(String, Option<String>)> =
			sqlx::query_as::<_, (String, Option<String>)>(
				"SELECT m.name, c.name FROM sqlite_master m \
			 LEFT JOIN pragma_table_info(m.name) c ON m.type = 'table' \
			 WHERE m.type IN ('table', 'index')",
			)
			.fetch_all(&self.pool)
			.await?
			.into_iter()
			.collect();
		for (model, def) in &schema.models {
			let table = pluralize(model);
			for (column, parent) in def.parent_columns(model) {
				if known.contains(&(table.clone(), Some(column.clone()))) {
					continue;
				}
				sqlx::query(sqlx::AssertSqlSafe(format!(
					"ALTER TABLE \"{table}\" ADD COLUMN \"{column}\" TEXT REFERENCES \"{}\"(id)",
					pluralize(&parent)
				)))
				.execute(&self.pool)
				.await?;
			}
		}
		for object in relation_ddl(schema)
			.into_iter()
			.chain(screening_ddl(schema))
		{
			if !known.iter().any(|(name, _)| *name == object.name) {
				sqlx::query(sqlx::AssertSqlSafe(object.sql))
					.execute(&self.pool)
					.await?;
			}
		}
		Ok(())
	}

	/// Bring the full-text indexes to what `schema` asks for; returns the records indexed, or
	/// `None` when they already match.
	///
	/// The indexes are rebuilt when the stored statements differ: a source created before the
	/// prefix index existed, an adapter update that added a search field, or a trigger an older
	/// version wrote. Reading the state from the database, not from a version number, means a
	/// rebuild that was interrupted runs again the next time the source opens. FTS5's own
	/// `'rebuild'` would also index records held back by screening.
	pub(crate) async fn refresh_search_indexes(
		&self,
		schema: &DataTypeSchema,
	) -> Result<Option<u64>> {
		let ddl = search_ddl(schema);
		if ddl.is_empty() || self.has_statements(&ddl).await? {
			return Ok(None);
		}
		if self.narrow_update_triggers(&ddl).await? {
			return Ok(None);
		}
		let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
		sqlx::query(sqlx::AssertSqlSafe(format!(
			"DROP INDEX IF EXISTS {VERDICT_INDEX}"
		)))
		.execute(&mut *tx)
		.await?;
		for index in [STEM_INDEX, PREFIX_INDEX] {
			for sql in [
				format!("DROP TRIGGER IF EXISTS {index}_ai"),
				format!("DROP TRIGGER IF EXISTS {index}_au"),
				format!("DROP TRIGGER IF EXISTS {index}_ad"),
				format!("DROP TABLE IF EXISTS {index}"),
			] {
				sqlx::query(sqlx::AssertSqlSafe(sql))
					.execute(&mut *tx)
					.await?;
			}
		}
		for sql in ddl {
			sqlx::query(sqlx::AssertSqlSafe(sql))
				.execute(&mut *tx)
				.await?;
		}
		let table = pluralize(&schema.search.primary_model);
		let fields: Vec<String> = schema
			.search
			.indexed_fields()
			.iter()
			.map(|f| format!("\"{f}\""))
			.collect();
		let fields = fields.join(", ");
		let mut indexed = 0;
		for index in [STEM_INDEX, PREFIX_INDEX] {
			indexed = sqlx::query(sqlx::AssertSqlSafe(format!(
				"INSERT INTO {index}(rowid, {fields}) SELECT rowid, {fields} FROM \"{table}\" \
				 WHERE _safety_verdict IN ('safe', 'flagged')"
			)))
			.execute(&mut *tx)
			.await?
			.rows_affected();
		}
		tx.commit().await?;
		Ok(Some(indexed))
	}

	/// Replaces the update triggers of 3.20 and earlier, which ran for every column, when nothing
	/// else differs from `ddl`. The indexes they kept are right, so the source does not wait for
	/// a rebuild. Returns whether the database now holds `ddl`.
	async fn narrow_update_triggers(&self, ddl: &[String]) -> Result<bool> {
		let earlier: Vec<String> = ddl
			.iter()
			.map(|sql| unbounded_update_trigger(sql).unwrap_or_else(|| sql.clone()))
			.collect();
		if !self.has_statements(&earlier).await? {
			return Ok(false);
		}
		let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
		for index in [STEM_INDEX, PREFIX_INDEX] {
			let name = format!("{index}_au");
			sqlx::query(sqlx::AssertSqlSafe(format!(
				"DROP TRIGGER IF EXISTS {name}"
			)))
			.execute(&mut *tx)
			.await?;
			for sql in ddl {
				if sql.contains(&format!(" {name} ")) {
					sqlx::query(sqlx::AssertSqlSafe(sql.as_str()))
						.execute(&mut *tx)
						.await?;
				}
			}
		}
		tx.commit().await?;
		Ok(true)
	}

	/// Whether the database holds exactly these `CREATE` statements.
	async fn has_statements(&self, ddl: &[String]) -> Result<bool> {
		let stored: Vec<(String,)> =
			sqlx::query_as("SELECT sql FROM sqlite_master WHERE sql IS NOT NULL")
				.fetch_all(&self.pool)
				.await?;
		// SQLite stores the statement as written, without this clause.
		Ok(ddl.iter().all(|sql| {
			let sql = sql.replacen("IF NOT EXISTS ", "", 1);
			stored.iter().any(|(stored,)| *stored == sql)
		}))
	}

	/// Resolve an external_id to an internal UUID.
	async fn resolve_external_id(
		&self,
		conn: &mut SqliteConnection,
		table: &str,
		external_id: &str,
	) -> Result<String> {
		let row: Option<(String,)> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
			"SELECT id FROM \"{table}\" WHERE external_id = ?"
		)))
		.bind(external_id)
		.fetch_optional(conn)
		.await?;

		row.map(|r| r.0).ok_or_else(|| {
			Error::Other(format!(
				"foreign key resolution failed: {table} with external_id {external_id}"
			))
		})
	}

	/// Resolve the `external_id` a record names as its parent.
	///
	/// A deleted parent resolves too. Its children keep its id, so the app can say that the
	/// parent was deleted, and a child that changes afterwards is still stored.
	async fn resolve_parent(
		&self,
		conn: &mut SqliteConnection,
		model: &str,
		external_id: &str,
	) -> Result<String> {
		let table = pluralize(model);
		let row: Option<(String,)> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
			"SELECT id FROM \"{table}\" WHERE external_id = ?1 \
			 UNION ALL SELECT id FROM {DELETED_PARENTS} WHERE model = ?2 AND external_id = ?1 \
			 LIMIT 1"
		)))
		.bind(external_id)
		.bind(model)
		.fetch_optional(conn)
		.await?;
		row.map(|(id,)| id).ok_or_else(|| {
			Error::Other(format!(
				"parent not found: {model} with external_id {external_id}"
			))
		})
	}

	/// Whether records of any model may name one of `model` as their parent.
	fn is_parent(&self, model: &str) -> bool {
		self.schema.models.iter().any(|(child, def)| {
			def.parent_columns(child)
				.iter()
				.any(|(_, parent)| parent == model)
		})
	}

	/// A writer that stores many records in one transaction, for an import.
	pub async fn writer(&self) -> Result<SourceWriter<'_>> {
		SourceWriter::open(self).await
	}

	/// Insert or update a record by external ID, and return its id in this source.
	///
	/// A field that `fields` leaves out keeps its value. A parent named as `null` is no parent:
	/// the record is stored without one, and an update takes it away from the one it had.
	///
	/// A record that is the same as the stored one is not written again. One whose text changed
	/// waits for the safety screening like a new one, so that nobody can have a harmless text
	/// approved and put another in its place.
	pub async fn upsert(
		&self,
		model: &str,
		external_id: &str,
		fields: &serde_json::Value,
	) -> Result<String> {
		let mut conn = self.pool.acquire().await?;
		self.write_record(&mut conn, model, external_id, fields)
			.await?;
		self.resolve_external_id(&mut conn, &pluralize(model), external_id)
			.await
	}

	pub(crate) async fn write_record(
		&self,
		conn: &mut SqliteConnection,
		model: &str,
		external_id: &str,
		fields: &serde_json::Value,
	) -> Result<()> {
		let model_def = self
			.schema
			.models
			.get(model)
			.ok_or_else(|| Error::Other(format!("unknown model: {model}")))?;
		let fields_map = fields
			.as_object()
			.ok_or_else(|| Error::Other("fields must be a JSON object".to_string()))?;

		let mut written: Vec<(&str, Option<String>)> = Vec::new();
		for field_name in model_def.fields.keys() {
			if let Some(value) = fields_map.get(field_name) {
				written.push((field_name, Some(json_to_sql_string(value))));
			}
		}
		let parents = model_def.parent_columns(model);
		for (column, parent) in &parents {
			let id = match fields_map.get(column) {
				None => continue,
				Some(serde_json::Value::Null) => None,
				Some(serde_json::Value::String(external_id)) => {
					Some(self.resolve_parent(conn, parent, external_id).await?)
				}
				Some(_) => return Err(Error::Other(format!("{column} must be a string or null"))),
			};
			written.push((column, id));
		}

		let table = pluralize(model);
		let mut columns = String::from("\"id\", \"external_id\"");
		let mut placeholders = String::from("?, ?");
		let new_id = uuid::Uuid::new_v4().to_string();
		let mut values = vec![Some(new_id), Some(external_id.to_string())];
		if self.is_parent(model) {
			// A parent that comes back takes its old id, which its children still hold.
			placeholders = format!(
				"COALESCE((SELECT id FROM {DELETED_PARENTS} \
				 WHERE model = ? AND external_id = ?), ?), ?"
			);
			values.splice(
				0..0,
				[Some(model.to_string()), Some(external_id.to_string())],
			);
		}
		for (column, value) in &written {
			let _ = write!(columns, ", \"{column}\"");
			placeholders.push_str(", ?");
			values.push(value.clone());
		}

		let on_conflict = if written.is_empty() {
			"DO NOTHING".to_string()
		} else {
			let differs = |column: &str| format!("\"{column}\" IS NOT excluded.\"{column}\"");
			let changed: Vec<String> = written.iter().map(|(column, _)| differs(column)).collect();
			let mut updates: Vec<String> = written
				.iter()
				.map(|(column, _)| format!("\"{column}\" = excluded.\"{column}\""))
				.collect();
			updates.push("indexed_at = datetime('now')".to_string());
			let screened = self.schema.screened_fields(model);
			let new_text: Vec<String> = written
				.iter()
				.filter(|(column, _)| screened.contains(column))
				.map(|(column, _)| differs(column))
				.collect();
			if !new_text.is_empty() {
				updates.push(format!(
					"_safety_verdict = CASE WHEN {} THEN 'unscreened' ELSE _safety_verdict END",
					new_text.join(" OR ")
				));
			}
			format!(
				"DO UPDATE SET {} WHERE {}",
				updates.join(", "),
				changed.join(" OR ")
			)
		};
		let sql = format!(
			"INSERT INTO \"{table}\" ({columns}) VALUES ({placeholders}) \
			 ON CONFLICT (external_id) {on_conflict}"
		);
		let mut query = sqlx::query(sqlx::AssertSqlSafe(sql));
		for value in values {
			query = query.bind(value);
		}
		query.execute(conn).await?;
		Ok(())
	}

	/// Delete a record by external ID, with the many_to_many links that point at it.
	///
	/// Records that belong to it stay and keep its id, however many they are; the adapter deletes
	/// those that are gone too.
	pub async fn delete(&self, model: &str, external_id: &str) -> Result<()> {
		let mut conn = self.pool.acquire().await?;
		self.delete_record(&mut conn, model, external_id).await
	}

	pub(crate) async fn delete_record(
		&self,
		conn: &mut SqliteConnection,
		model: &str,
		external_id: &str,
	) -> Result<()> {
		if !self.schema.models.contains_key(model) {
			return Err(Error::Other(format!("unknown model: {model}")));
		}
		let table = pluralize(model);
		let mut tx = conn.begin().await?;
		for (junction, column) in self.junction_columns(model) {
			sqlx::query(sqlx::AssertSqlSafe(format!(
				"DELETE FROM \"{junction}\" WHERE \"{column}\" IN \
				 (SELECT id FROM \"{table}\" WHERE external_id = ?)"
			)))
			.bind(external_id)
			.execute(&mut *tx)
			.await?;
		}
		if self.is_parent(model) {
			sqlx::query(sqlx::AssertSqlSafe(format!(
				"INSERT OR REPLACE INTO {DELETED_PARENTS} (model, external_id, id) \
				 SELECT ?, external_id, id FROM \"{table}\" WHERE external_id = ?"
			)))
			.bind(model)
			.bind(external_id)
			.execute(&mut *tx)
			.await?;
		}
		let result = sqlx::query(sqlx::AssertSqlSafe(format!(
			"DELETE FROM \"{table}\" WHERE external_id = ?"
		)))
		.bind(external_id)
		.execute(&mut *tx)
		.await?;
		tx.commit().await?;

		if result.rows_affected() == 0 {
			return Err(Error::Other(format!(
				"record not found: {model} with external_id {external_id}"
			)));
		}
		Ok(())
	}

	/// Junction tables and columns that hold ids of `model`, in the naming `link` uses.
	fn junction_columns(&self, model: &str) -> Vec<(String, String)> {
		let mut columns = Vec::new();
		for (owner, def) in &self.schema.models {
			for target in &def.relations.many_to_many {
				if owner != model && target != model {
					continue;
				}
				let junction = Junction::between(owner, target);
				let mut columns_of_model = Vec::new();
				if junction.model_a == model {
					columns_of_model.push(junction.column_a);
				}
				if junction.model_b == model {
					columns_of_model.push(junction.column_b);
				}
				for column in columns_of_model {
					let entry = (junction.table.clone(), column);
					if !columns.contains(&entry) {
						columns.push(entry);
					}
				}
			}
		}
		columns
	}

	/// Insert a many_to_many junction record.
	pub async fn link(
		&self,
		model_a: &str,
		ext_id_a: &str,
		model_b: &str,
		ext_id_b: &str,
	) -> Result<()> {
		let mut conn = self.pool.acquire().await?;
		self.write_link(&mut conn, true, (model_a, ext_id_a), (model_b, ext_id_b))
			.await
	}

	/// Remove a many_to_many junction record.
	pub async fn unlink(
		&self,
		model_a: &str,
		ext_id_a: &str,
		model_b: &str,
		ext_id_b: &str,
	) -> Result<()> {
		let mut conn = self.pool.acquire().await?;
		self.write_link(&mut conn, false, (model_a, ext_id_a), (model_b, ext_id_b))
			.await
	}

	/// Adds or removes the link from the record `from` to the record `to`, each a model and an
	/// external ID.
	pub(crate) async fn write_link(
		&self,
		conn: &mut SqliteConnection,
		linked: bool,
		from: (&str, &str),
		to: (&str, &str),
	) -> Result<()> {
		let linkable = |one: &str, other: &str| {
			self.schema
				.models
				.get(one)
				.is_some_and(|def| def.relations.many_to_many.iter().any(|to| to == other))
		};
		if !linkable(from.0, to.0) && !linkable(to.0, from.0) {
			return Err(Error::Other(format!(
				"{} and {} have no many_to_many relation",
				from.0, to.0
			)));
		}
		let from_id = self
			.resolve_external_id(conn, &pluralize(from.0), from.1)
			.await?;
		let to_id = self
			.resolve_external_id(conn, &pluralize(to.0), to.1)
			.await?;
		let Junction {
			table,
			model_a,
			column_a,
			column_b,
			..
		} = Junction::between(from.0, to.0);
		let (id_a, id_b) = if model_a == from.0 {
			(from_id, to_id)
		} else {
			(to_id, from_id)
		};
		let sql =
			if linked {
				format!("INSERT OR IGNORE INTO \"{table}\" (\"{column_a}\", \"{column_b}\") VALUES (?, ?)")
			} else {
				format!("DELETE FROM \"{table}\" WHERE \"{column_a}\" = ? AND \"{column_b}\" = ?")
			};
		sqlx::query(sqlx::AssertSqlSafe(sql))
			.bind(id_a)
			.bind(id_b)
			.execute(conn)
			.await?;
		Ok(())
	}

	/// Get a sync cursor value.
	pub async fn get_cursor(&self, key: &str) -> Result<Option<String>> {
		let row: Option<(String,)> = sqlx::query_as("SELECT value FROM _sync_state WHERE key = ?")
			.bind(key)
			.fetch_optional(&self.pool)
			.await?;
		Ok(row.map(|r| r.0))
	}

	/// Set a sync cursor value.
	pub async fn set_cursor(&self, key: &str, value: &str) -> Result<()> {
		let mut conn = self.pool.acquire().await?;
		self.write_cursor(&mut conn, key, value).await
	}

	pub(crate) async fn write_cursor(
		&self,
		conn: &mut SqliteConnection,
		key: &str,
		value: &str,
	) -> Result<()> {
		sqlx::query(
			"INSERT INTO _sync_state (key, value, updated_at) VALUES (?, ?, datetime('now'))
			 ON CONFLICT (key) DO UPDATE SET value = excluded.value, updated_at = excluded.updated_at",
		)
		.bind(key)
		.bind(value)
		.execute(conn)
		.await?;
		Ok(())
	}

	/// Count records in a model's table.
	pub async fn count(&self, model: &str) -> Result<i64> {
		let table = pluralize(model);
		let row: (i64,) = sqlx::query_as(sqlx::AssertSqlSafe(format!(
			"SELECT COUNT(*) FROM \"{table}\""
		)))
		.fetch_one(&self.pool)
		.await?;
		Ok(row.0)
	}

	/// Records of the primary model, the ones [`Self::list_items`] lists. Records of the other
	/// models, such as comments, are not items of their own and are not counted.
	pub async fn item_count(&self) -> Result<i64> {
		self.count(&self.schema.search.primary_model).await
	}

	/// Every record of a model, with its declared fields as text, ordered by external ID.
	///
	/// Values come back as stored: the database keeps each field as the text an adapter's
	/// JSON value turns into, so `1`, `"1"` and `true` read as `"1"`, `"1"` and `"true"`.
	/// An absent field reads as `null`.
	pub async fn records(&self, model: &str) -> Result<Vec<StoredRecord>> {
		let model_def = self
			.schema
			.models
			.get(model)
			.ok_or_else(|| Error::Other(format!("unknown model: {model}")))?;
		let table = pluralize(model);
		let mut object = String::from("json_object(");
		for (index, field) in model_def.fields.keys().enumerate() {
			if index > 0 {
				object.push_str(", ");
			}
			let quoted = field.replace('\'', "''");
			let _ = write!(object, "'{quoted}', CAST(\"{field}\" AS TEXT)");
		}
		object.push(')');
		let rows: Vec<(String, String)> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
			"SELECT \"external_id\", {object} FROM \"{table}\" ORDER BY \"external_id\""
		)))
		.fetch_all(&self.pool)
		.await?;
		rows.into_iter()
			.map(|(external_id, fields)| {
				let fields = match serde_json::from_str(&fields)? {
					serde_json::Value::Object(fields) => fields,
					_ => serde_json::Map::new(),
				};
				Ok(StoredRecord {
					external_id,
					fields,
				})
			})
			.collect()
	}

	/// Fetch records needing embedding.
	pub async fn records_needing_embedding(
		&self,
		batch_size: usize,
	) -> Result<Vec<EmbeddingRecord>> {
		let primary_table = pluralize(&self.schema.search.primary_model);

		let search_fields = self.schema.search.indexed_fields();

		if search_fields.is_empty() {
			return Ok(Vec::new());
		}

		let field_exprs: Vec<String> = search_fields
			.iter()
			.map(|f| format!("COALESCE(\"{f}\", '')"))
			.collect();
		let concat_expr = field_exprs.join(" || ' ' || ");

		let sql = format!(
			"SELECT id, ({concat_expr}) AS content \
			 FROM \"{primary_table}\" \
			 WHERE (_embedded_at IS NULL OR _embedded_at < indexed_at) \
			 AND _safety_verdict IN ('safe', 'flagged') \
			 LIMIT ?"
		);

		let rows = sqlx::query_as::<_, (String, String)>(sqlx::AssertSqlSafe(sql))
			.bind(batch_size as i64)
			.fetch_all(&self.pool)
			.await?;

		Ok(rows
			.into_iter()
			.map(|(id, content)| EmbeddingRecord { id, content })
			.collect())
	}

	/// Mark records as embedded.
	pub async fn mark_embedded(&self, ids: &[String]) -> Result<()> {
		if ids.is_empty() {
			return Ok(());
		}

		let primary_table = pluralize(&self.schema.search.primary_model);
		let placeholders: Vec<&str> = ids.iter().map(|_| "?").collect();
		let sql = format!(
			"UPDATE \"{primary_table}\" SET _embedded_at = datetime('now') WHERE id IN ({})",
			placeholders.join(", ")
		);

		let mut query = sqlx::query(sqlx::AssertSqlSafe(sql));
		for id in ids {
			query = query.bind(id);
		}
		query.execute(&self.pool).await?;

		Ok(())
	}

	/// Up to `limit` records of `model` that the safety screening has not read, each with all the
	/// text of it that a list, a panel or a search can show (see
	/// [`DataTypeSchema::screened_fields`]).
	pub async fn records_needing_screening(
		&self,
		model: &str,
		limit: usize,
	) -> Result<Vec<ScreeningRecord>> {
		let mut conn = self.pool.acquire().await?;
		self.unscreened(&mut conn, model, limit).await
	}

	pub(crate) async fn unscreened(
		&self,
		conn: &mut SqliteConnection,
		model: &str,
		limit: usize,
	) -> Result<Vec<ScreeningRecord>> {
		let fields: Vec<String> = self
			.schema
			.screened_fields(model)
			.iter()
			.map(|field| format!("COALESCE(\"{field}\", '') || ' ' || "))
			.collect();
		let rows: Vec<(String, String)> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
			"SELECT id, {}COALESCE(external_id, '') FROM \"{}\" WHERE {UNSCREENED} LIMIT ?",
			fields.concat(),
			pluralize(model)
		)))
		.bind(limit as i64)
		.fetch_all(conn)
		.await?;
		Ok(rows
			.into_iter()
			.map(|(id, content)| ScreeningRecord { id, content })
			.collect())
	}

	/// Records of every model that the safety screening has not read.
	pub async fn unscreened_count(&self) -> Result<u64> {
		let mut total = 0;
		for model in self.schema.models.keys() {
			total += self.unscreened_of(model).await?;
		}
		Ok(total as u64)
	}

	async fn unscreened_of(&self, model: &str) -> Result<i64> {
		let (count,): (i64,) = sqlx::query_as(sqlx::AssertSqlSafe(format!(
			"SELECT COUNT(*) FROM \"{}\" WHERE {UNSCREENED}",
			pluralize(model)
		)))
		.fetch_one(&self.pool)
		.await?;
		Ok(count)
	}

	/// Store the verdict of the safety screening for the record `id`, of any model.
	pub async fn mark_screened(
		&self,
		id: &str,
		score: u8,
		verdict: &str,
		version: &str,
	) -> Result<()> {
		let model = self
			.model_of(id)
			.await?
			.ok_or_else(|| Error::Other(format!("record not found: {id}")))?;
		let mut conn = self.pool.acquire().await?;
		self.write_verdict(&mut conn, &model, id, score, verdict, version)
			.await
	}

	pub(crate) async fn write_verdict(
		&self,
		conn: &mut SqliteConnection,
		model: &str,
		id: &str,
		score: u8,
		verdict: &str,
		version: &str,
	) -> Result<()> {
		sqlx::query(sqlx::AssertSqlSafe(format!(
			"UPDATE \"{}\" SET _safety_score = ?, _safety_verdict = ?, _safety_version = ? \
			 WHERE id = ?",
			pluralize(model)
		)))
		.bind(i32::from(score))
		.bind(verdict)
		.bind(version)
		.bind(id)
		.execute(conn)
		.await?;
		Ok(())
	}

	/// Marks up to `limit` records of `model` as safe without reading them, and returns how many.
	pub(crate) async fn write_unread_as_safe(
		&self,
		conn: &mut SqliteConnection,
		model: &str,
		version: &str,
		limit: usize,
	) -> Result<u64> {
		let table = pluralize(model);
		let marked = sqlx::query(sqlx::AssertSqlSafe(format!(
			"UPDATE \"{table}\" SET _safety_score = 0, _safety_verdict = 'safe', \
			 _safety_version = ? \
			 WHERE rowid IN (SELECT rowid FROM \"{table}\" WHERE {UNSCREENED} LIMIT ?)"
		)))
		.bind(version)
		.bind(limit as i64)
		.execute(conn)
		.await?;
		Ok(marked.rows_affected())
	}

	/// The columns of an [`ItemRow`] for a record `t` of `model`. `cut` keeps only the first
	/// characters of the title and the preview.
	pub(crate) fn shown_columns(&self, model: &str, cut: Option<(usize, usize)>) -> String {
		let shown = self.schema.shown_fields(model);
		let text = |field: Option<&str>, cut: Option<usize>| match (field, cut) {
			(None, _) => "NULL".to_string(),
			(Some(field), None) => format!("CAST(t.\"{field}\" AS TEXT)"),
			(Some(field), Some(length)) => {
				format!("substr(CAST(t.\"{field}\" AS TEXT), 1, {length})")
			}
		};
		format!(
			"t.\"id\" AS id, t.rowid AS item_position, t.\"external_id\" AS external_id, COALESCE({}, '') AS title, \
			 {} AS preview, {} AS subtitle, {} AS date, t._safety_verdict AS safety_verdict",
			text(shown.title, cut.map(|(title, _)| title)),
			text(shown.preview, cut.map(|(_, preview)| preview)),
			text(shown.subtitle, None),
			text(shown.date, None),
		)
	}

	/// List items from the primary model table, newest first.
	pub async fn list_items(&self, limit: usize, offset: usize) -> Result<Vec<ItemRow>> {
		self.list_items_after(None, limit, offset).await
	}

	/// The items of [`Self::list_items`] below the one at the position `after`.
	///
	/// A list that is read page by page gives the [`ItemRow::position`] of its last item. Counting
	/// from the top instead repeats items when others arrived meanwhile, and skips some when
	/// others were deleted. The item at `after` may be gone too.
	pub async fn list_items_after(
		&self,
		after: Option<i64>,
		limit: usize,
		offset: usize,
	) -> Result<Vec<ItemRow>> {
		let model = &self.schema.search.primary_model;
		let rows: Vec<ItemRow> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
			"SELECT {} FROM \"{}\" t WHERE t.rowid < ? ORDER BY t.rowid DESC LIMIT ? OFFSET ?",
			self.shown_columns(model, None),
			pluralize(model)
		)))
		.bind(after.unwrap_or(i64::MAX))
		.bind(limit as i64)
		.bind(offset as i64)
		.fetch_all(&self.pool)
		.await?;
		Ok(rows.into_iter().map(ItemRow::titled).collect())
	}

	/// One record of any model by its id, or `None` when the source has no such record.
	pub async fn get_item(&self, id: &str) -> Result<Option<ItemRow>> {
		let Some(model) = self.model_of(id).await? else {
			return Ok(None);
		};
		let row: Option<ItemRow> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
			"SELECT {} FROM \"{}\" t WHERE t.\"id\" = ?",
			self.shown_columns(&model, None),
			pluralize(&model)
		)))
		.bind(id)
		.fetch_optional(&self.pool)
		.await?;
		Ok(row.map(ItemRow::titled))
	}

	/// The model of the record `id`. Ids are unique across the models of a source, so a link to
	/// a record does not need to name its model. Most records asked for are of the primary one.
	pub(crate) async fn model_of(&self, id: &str) -> Result<Option<String>> {
		let primary = &self.schema.search.primary_model;
		let others = self.schema.models.keys().filter(|model| *model != primary);
		for model in std::iter::once(primary).chain(others) {
			let found: Option<(i64,)> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
				"SELECT 1 FROM \"{}\" WHERE id = ?",
				pluralize(model)
			)))
			.bind(id)
			.fetch_optional(&self.pool)
			.await?;
			if found.is_some() {
				return Ok(Some(model.clone()));
			}
		}
		Ok(None)
	}

	/// Items stored but not searchable yet, because the safety screening has not read them.
	/// A sync that fails leaves the items it had already stored in this state, until the next
	/// sync or [`crate::Engine::screen_pending`].
	pub async fn pending_count(&self) -> Result<i64> {
		if self.schema.search.indexed_fields().is_empty() {
			return Ok(0);
		}
		self.unscreened_of(&self.schema.search.primary_model).await
	}

	/// The records that match each of `terms` (see [`crate::search::fts::terms`]), stemmed or as a
	/// prefix, with the statistics that rank them against other sources.
	pub async fn term_matches(&self, terms: &[String]) -> Result<SourceMatches> {
		let mut matches = SourceMatches::default();
		if self.schema.search.indexed_fields().is_empty() {
			return Ok(matches);
		}
		// One transaction, so a sync writing at the same time cannot change the totals between
		// two terms.
		let mut tx = self.pool.begin().await?;
		let (indexed,): (i64,) = sqlx::query_as(sqlx::AssertSqlSafe(format!(
			"SELECT COUNT(*) FROM {STEM_INDEX}_docsize"
		)))
		.fetch_one(&mut *tx)
		.await?;
		matches.indexed = indexed as usize;
		for term in terms {
			let mut records = HashMap::new();
			for index in [STEM_INDEX, PREFIX_INDEX] {
				let rows: Vec<(i64, f64)> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
					"SELECT rowid, rank FROM {index} WHERE {index} MATCH ?"
				)))
				.bind(term)
				.fetch_all(&mut *tx)
				.await?;
				let rarity = fts5_rarity(matches.indexed, rows.len());
				for (rowid, rank) in rows {
					let frequency = records.entry(rowid).or_insert(0.0_f64);
					*frequency = frequency.max(-rank / rarity);
				}
			}
			matches.terms.push(records);
		}
		Ok(matches)
	}

	/// The rowids of the primary model dated inside `range`; every record when the schema names
	/// no date field.
	pub async fn dated_within(&self, range: &TemporalFilter<'_>) -> Result<Option<HashSet<i64>>> {
		let Some(date_field) = &self.schema.search.date_field else {
			return Ok(None);
		};
		let table = pluralize(&self.schema.search.primary_model);
		let rows: Vec<(i64,)> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
			"SELECT rowid FROM \"{table}\" \
			 WHERE (?1 IS NULL OR \"{date_field}\" >= ?1) AND (?2 IS NULL OR \"{date_field}\" <= ?2)"
		)))
		.bind(range.date_after)
		.bind(range.date_before)
		.fetch_all(&self.pool)
		.await?;
		Ok(Some(rows.into_iter().map(|(rowid,)| rowid).collect()))
	}

	/// What a search shows of the records `rowids`, with the text around `terms`.
	pub async fn hits(&self, rowids: &[i64], terms: &[String]) -> Result<HashMap<i64, FtsHit>> {
		if rowids.is_empty() {
			return Ok(HashMap::new());
		}
		let rowids = serde_json::to_string(rowids)?;
		let any_term = terms.join(" OR ");
		let mut snippets: HashMap<i64, String> = HashMap::new();
		// The words as written win: they mark what the person typed.
		for index in [STEM_INDEX, PREFIX_INDEX] {
			// The `+` keeps FTS5 from running the whole match again for each rowid.
			let rows: Vec<(i64, String)> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
				"SELECT rowid, snippet({index}, -1, char(2), char(3), '…', 24) FROM {index} \
				 WHERE {index} MATCH ? AND +rowid IN (SELECT value FROM json_each(?))"
			)))
			.bind(&any_term)
			.bind(&rowids)
			.fetch_all(&self.pool)
			.await?;
			snippets.extend(rows);
		}

		let search = &self.schema.search;
		let table = pluralize(&search.primary_model);
		let preview = if search.preview.starts_with("_derived.") {
			"NULL".to_string()
		} else {
			format!("t.\"{}\"", search.preview)
		};
		let subtitle = match &search.subtitle {
			Some(field) => format!("t.\"{field}\""),
			None => "NULL".to_string(),
		};
		let date = match &search.date_field {
			Some(field) => format!("CAST(t.\"{field}\" AS TEXT)"),
			None => "NULL".to_string(),
		};
		let rows: Vec<FtsHitRow> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
			"SELECT t.rowid AS row, t.id, t.external_id, \
			 COALESCE(CAST(t.\"{}\" AS TEXT), '') AS title, {preview} AS preview, \
			 {subtitle} AS subtitle, {date} AS date, t._safety_verdict, t._safety_score \
			 FROM \"{table}\" t \
			 WHERE t.rowid IN (SELECT value FROM json_each(?)) \
			 AND t._safety_verdict IN ('safe', 'flagged')",
			search.title
		)))
		.bind(&rowids)
		.fetch_all(&self.pool)
		.await?;
		Ok(rows
			.into_iter()
			.map(|row| {
				let hit = FtsHit {
					id: row.id,
					external_id: row.external_id,
					title: row.title,
					preview: row.preview,
					subtitle: row.subtitle,
					date: row.date,
					snippet: snippets.remove(&row.row),
					safety_verdict: row._safety_verdict,
					safety_score: row._safety_score.map(|s| s as u8),
				};
				(row.row, hit)
			})
			.collect())
	}
}

/// Convert JSON value to SQL string.
fn json_to_sql_string(value: &serde_json::Value) -> String {
	match value {
		serde_json::Value::String(s) => s.clone(),
		serde_json::Value::Number(n) => n.to_string(),
		serde_json::Value::Bool(b) => b.to_string(),
		serde_json::Value::Null => String::new(),
		other => other.to_string(),
	}
}

#[derive(sqlx::FromRow)]
struct FtsHitRow {
	row: i64,
	id: String,
	external_id: String,
	title: String,
	preview: Option<String>,
	subtitle: Option<String>,
	date: Option<String>,
	_safety_verdict: Option<String>,
	_safety_score: Option<i32>,
}
