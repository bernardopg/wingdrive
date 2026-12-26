//! SourceDb: handle for reading/writing records in a source database.

use std::collections::{HashMap, HashSet};
use std::fmt::Write;

use crate::error::{Error, Result};
use crate::schema::codegen::{search_ddl, PREFIX_INDEX, STEM_INDEX, VERDICT_INDEX};
use crate::schema::DataTypeSchema;
use crate::search::rank::{fts5_rarity, SourceMatches};

fn pluralize(name: &str) -> String {
	format!("{name}s")
}

/// Handle to a single source's SQLite database.
pub struct SourceDb {
	pool: sqlx::SqlitePool,
	schema: DataTypeSchema,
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

/// An item row from the primary model table.
#[derive(Debug, Clone)]
pub struct ItemRow {
	pub id: String,
	pub external_id: String,
	pub title: String,
	pub preview: Option<String>,
	pub subtitle: Option<String>,
	/// The value of the manifest's `[search] date_field`, as stored; `None` when the adapter names none.
	pub date: Option<String>,
}

type ItemRowTuple = (
	String,
	String,
	String,
	Option<String>,
	Option<String>,
	Option<String>,
);

impl From<ItemRowTuple> for ItemRow {
	fn from((id, external_id, title, preview, subtitle, date): ItemRowTuple) -> Self {
		Self {
			id,
			external_id,
			title,
			preview,
			subtitle,
			date,
		}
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

/// Temporal filter for date range queries.
pub struct TemporalFilter<'a> {
	pub date_after: Option<&'a str>,
	pub date_before: Option<&'a str>,
}

impl SourceDb {
	/// Create a new SourceDb handle.
	pub(crate) fn new(pool: sqlx::SqlitePool, schema: DataTypeSchema) -> Self {
		Self { pool, schema }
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
	async fn resolve_external_id(&self, table: &str, external_id: &str) -> Result<String> {
		let row: Option<(String,)> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
			"SELECT id FROM \"{table}\" WHERE external_id = ?"
		)))
		.bind(external_id)
		.fetch_optional(&self.pool)
		.await?;

		row.map(|r| r.0).ok_or_else(|| {
			Error::Other(format!(
				"foreign key resolution failed: {table} with external_id {external_id}"
			))
		})
	}

	/// Insert or update a record by external ID.
	pub async fn upsert(
		&self,
		model: &str,
		external_id: &str,
		fields: &serde_json::Value,
	) -> Result<String> {
		let model_def = self
			.schema
			.models
			.get(model)
			.ok_or_else(|| Error::Other(format!("unknown model: {model}")))?;

		let table = pluralize(model);
		let id = uuid::Uuid::new_v4().to_string();

		let mut columns = vec!["\"id\"".to_string(), "\"external_id\"".to_string()];
		let mut placeholders = vec!["?".to_string(), "?".to_string()];
		let mut values: Vec<String> = vec![id.clone(), external_id.to_string()];

		let fields_map = fields
			.as_object()
			.ok_or_else(|| Error::Other("fields must be a JSON object".to_string()))?;

		for (field_name, _field_type) in &model_def.fields {
			if let Some(value) = fields_map.get(field_name) {
				columns.push(format!("\"{field_name}\""));
				placeholders.push("?".to_string());
				values.push(json_to_sql_string(value));
			}
		}

		for target in &model_def.relations.belongs_to {
			let fk_col = format!("{target}_id");
			if let Some(ext_id_value) = fields_map.get(&fk_col) {
				let ext_id = ext_id_value
					.as_str()
					.ok_or_else(|| Error::Other(format!("{fk_col} must be a string")))?;
				let target_table = pluralize(target);
				let internal_id = self.resolve_external_id(&target_table, ext_id).await?;
				columns.push(format!("\"{fk_col}\""));
				placeholders.push("?".to_string());
				values.push(internal_id);
			}
		}

		if let Some(ref col) = model_def.relations.self_referential {
			if let Some(ext_id_value) = fields_map.get(col) {
				if !ext_id_value.is_null() {
					let ext_id = ext_id_value
						.as_str()
						.ok_or_else(|| Error::Other(format!("{col} must be a string or null")))?;
					let internal_id = self.resolve_external_id(&table, ext_id).await?;
					columns.push(format!("\"{col}\""));
					placeholders.push("?".to_string());
					values.push(internal_id);
				}
			}
		}

		let columns_str = columns.join(", ");
		let placeholders_str = placeholders.join(", ");
		let update_cols: Vec<String> = columns[2..]
			.iter()
			.map(|c| format!("{c} = excluded.{c}"))
			.collect();

		let sql = if update_cols.is_empty() {
			format!(
				"INSERT INTO \"{table}\" ({columns_str}) VALUES ({placeholders_str}) \
				 ON CONFLICT (external_id) DO NOTHING"
			)
		} else {
			let mut all_updates = update_cols;
			all_updates.push("indexed_at = datetime('now')".to_string());
			let update_str = all_updates.join(", ");
			format!(
				"INSERT INTO \"{table}\" ({columns_str}) VALUES ({placeholders_str}) \
				 ON CONFLICT (external_id) DO UPDATE SET {update_str}"
			)
		};

		let mut query = sqlx::query(sqlx::AssertSqlSafe(sql));
		for v in &values {
			query = query.bind(v);
		}
		query.execute(&self.pool).await?;

		let row: (String,) = sqlx::query_as(sqlx::AssertSqlSafe(format!(
			"SELECT id FROM \"{table}\" WHERE external_id = ?"
		)))
		.bind(external_id)
		.fetch_one(&self.pool)
		.await?;

		Ok(row.0)
	}

	/// Delete a record by external ID, with the many_to_many links that point at it.
	///
	/// Junction rows reference the record by foreign key, so they go first; otherwise SQLite
	/// refuses to delete a record that is still linked.
	pub async fn delete(&self, model: &str, external_id: &str) -> Result<()> {
		let table = pluralize(model);
		let mut tx = self.pool.begin().await?;
		for (junction, column) in self.junction_columns(model) {
			sqlx::query(sqlx::AssertSqlSafe(format!(
				"DELETE FROM \"{junction}\" WHERE \"{column}\" IN \
				 (SELECT id FROM \"{table}\" WHERE external_id = ?)"
			)))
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
				let (a, b) = if owner <= target {
					(owner.as_str(), target.as_str())
				} else {
					(target.as_str(), owner.as_str())
				};
				let junction = format!("{a}_{b}");
				let pairs = if a == b {
					vec![format!("{a}_id"), format!("related_{a}_id")]
				} else {
					vec![format!("{model}_id")]
				};
				for column in pairs {
					if !columns.contains(&(junction.clone(), column.clone())) {
						columns.push((junction.clone(), column));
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
		let table_a = pluralize(model_a);
		let table_b = pluralize(model_b);
		let id_a = self.resolve_external_id(&table_a, ext_id_a).await?;
		let id_b = self.resolve_external_id(&table_b, ext_id_b).await?;

		let (a, b) = if model_a <= model_b {
			(model_a, model_b)
		} else {
			(model_b, model_a)
		};
		let junction = format!("{a}_{b}");

		let (col_a, col_b, val_a, val_b) = if model_a == model_b {
			(format!("{a}_id"), format!("related_{a}_id"), &id_a, &id_b)
		} else if model_a <= model_b {
			(format!("{a}_id"), format!("{b}_id"), &id_a, &id_b)
		} else {
			(format!("{a}_id"), format!("{b}_id"), &id_b, &id_a)
		};

		sqlx::query(sqlx::AssertSqlSafe(format!(
			"INSERT OR IGNORE INTO \"{junction}\" (\"{col_a}\", \"{col_b}\") VALUES (?, ?)"
		)))
		.bind(val_a)
		.bind(val_b)
		.execute(&self.pool)
		.await?;

		Ok(())
	}

	/// Remove a many_to_many junction record.
	pub async fn unlink(
		&self,
		model_a: &str,
		ext_id_a: &str,
		model_b: &str,
		ext_id_b: &str,
	) -> Result<()> {
		let table_a = pluralize(model_a);
		let table_b = pluralize(model_b);
		let id_a = self.resolve_external_id(&table_a, ext_id_a).await?;
		let id_b = self.resolve_external_id(&table_b, ext_id_b).await?;

		let (a, b) = if model_a <= model_b {
			(model_a, model_b)
		} else {
			(model_b, model_a)
		};
		let junction = format!("{a}_{b}");

		let (col_a, col_b, val_a, val_b) = if model_a == model_b {
			(format!("{a}_id"), format!("related_{a}_id"), &id_a, &id_b)
		} else if model_a <= model_b {
			(format!("{a}_id"), format!("{b}_id"), &id_a, &id_b)
		} else {
			(format!("{a}_id"), format!("{b}_id"), &id_b, &id_a)
		};

		sqlx::query(sqlx::AssertSqlSafe(format!(
			"DELETE FROM \"{junction}\" WHERE \"{col_a}\" = ? AND \"{col_b}\" = ?"
		)))
		.bind(val_a)
		.bind(val_b)
		.execute(&self.pool)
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
		sqlx::query(
			"INSERT INTO _sync_state (key, value, updated_at) VALUES (?, ?, datetime('now'))
			 ON CONFLICT (key) DO UPDATE SET value = excluded.value, updated_at = excluded.updated_at",
		)
		.bind(key)
		.bind(value)
		.execute(&self.pool)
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

	/// Fetch records needing safety screening.
	pub async fn records_needing_screening(
		&self,
		batch_size: usize,
	) -> Result<Vec<ScreeningRecord>> {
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
			 WHERE _safety_verdict = 'unscreened' OR _safety_verdict IS NULL \
			 LIMIT ?"
		);

		let rows = sqlx::query_as::<_, (String, String)>(sqlx::AssertSqlSafe(sql))
			.bind(batch_size as i64)
			.fetch_all(&self.pool)
			.await?;

		Ok(rows
			.into_iter()
			.map(|(id, content)| ScreeningRecord { id, content })
			.collect())
	}

	/// Mark records as screened.
	pub async fn mark_screened(
		&self,
		id: &str,
		score: u8,
		verdict: &str,
		version: &str,
	) -> Result<()> {
		let primary_table = pluralize(&self.schema.search.primary_model);
		let sql = format!(
			"UPDATE \"{primary_table}\" \
			 SET _safety_score = ?, _safety_verdict = ?, _safety_version = ? \
			 WHERE id = ?"
		);

		sqlx::query(sqlx::AssertSqlSafe(sql))
			.bind(score as i32)
			.bind(verdict)
			.bind(version)
			.bind(id)
			.execute(&self.pool)
			.await?;

		Ok(())
	}

	/// The `SELECT` that reads items of the primary model as [`ItemRow`] columns, up to `FROM`.
	fn item_select(&self) -> String {
		let primary_table = pluralize(&self.schema.search.primary_model);
		let title_col = &self.schema.search.title;
		let preview_col = &self.schema.search.preview;

		let mut sql = String::from("SELECT t.\"id\" AS id, t.\"external_id\" AS external_id, ");
		let _ = write!(sql, "t.\"{title_col}\" AS title, ");

		if preview_col.starts_with("_derived.") {
			sql.push_str("NULL AS preview, ");
		} else {
			let _ = write!(sql, "t.\"{preview_col}\" AS preview, ");
		}

		if let Some(ref subtitle_col) = self.schema.search.subtitle {
			let _ = write!(sql, "t.\"{subtitle_col}\" AS subtitle, ");
		} else {
			sql.push_str("NULL AS subtitle, ");
		}

		if let Some(ref date_col) = self.schema.search.date_field {
			let _ = write!(sql, "CAST(t.\"{date_col}\" AS TEXT) AS date ");
		} else {
			sql.push_str("NULL AS date ");
		}

		let _ = write!(sql, "FROM \"{primary_table}\" t ");
		sql
	}

	/// List items from the primary model table, newest first.
	pub async fn list_items(&self, limit: usize, offset: usize) -> Result<Vec<ItemRow>> {
		let sql = format!(
			"{}ORDER BY t.rowid DESC LIMIT ? OFFSET ?",
			self.item_select()
		);
		let rows = sqlx::query_as::<_, ItemRowTuple>(sqlx::AssertSqlSafe(sql))
			.bind(limit as i64)
			.bind(offset as i64)
			.fetch_all(&self.pool)
			.await?;
		Ok(rows.into_iter().map(ItemRow::from).collect())
	}

	/// One item of the primary model by its id, or `None` when the source has no such item.
	pub async fn get_item(&self, id: &str) -> Result<Option<ItemRow>> {
		let sql = format!("{}WHERE t.\"id\" = ?", self.item_select());
		let row = sqlx::query_as::<_, ItemRowTuple>(sqlx::AssertSqlSafe(sql))
			.bind(id)
			.fetch_optional(&self.pool)
			.await?;
		Ok(row.map(ItemRow::from))
	}

	/// Records stored but not searchable yet, because the safety screening has not read them.
	/// A sync that fails leaves the records it had already stored in this state.
	pub async fn pending_count(&self) -> Result<i64> {
		if self.schema.search.indexed_fields().is_empty() {
			return Ok(0);
		}
		let table = pluralize(&self.schema.search.primary_model);
		let (count,): (i64,) = sqlx::query_as(sqlx::AssertSqlSafe(format!(
			"SELECT COUNT(*) FROM \"{table}\" \
			 WHERE _safety_verdict = 'unscreened' OR _safety_verdict IS NULL"
		)))
		.fetch_one(&self.pool)
		.await?;
		Ok(count)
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
