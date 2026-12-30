//! SourceManager: manages source folders and their databases.

use std::path::{Path, PathBuf};
use std::str::FromStr;

use sqlx::sqlite::SqliteConnectOptions;

use crate::db::SourceDb;
use crate::error::{Error, Result};
use crate::network_folder::is_network_folder;
use crate::schema::codegen::{generate_ddl, screening_ddl, search_ddl};
use crate::schema::migration::{diff_schemas, MigrationResult};
use crate::schema::DataTypeSchema;
use crate::writer::set_journal;

/// How long a deletion waits for programs that still hold a file of the source.
const IN_USE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);

/// Whether a folder was not deleted only because somebody uses it.
fn is_in_use(error: &std::io::Error) -> bool {
	if cfg!(windows) {
		// Access denied, sharing violation, lock violation and a folder that is not empty.
		matches!(error.raw_os_error(), Some(5 | 32 | 33 | 145))
	} else {
		// Files can be deleted while they are open, but a new one keeps its folder.
		error.kind() == std::io::ErrorKind::DirectoryNotEmpty
	}
}

/// Manages source folders on disk.
pub struct SourceManager {
	sources_dir: PathBuf,
	pool_options: sqlx::sqlite::SqlitePoolOptions,
	/// Held while a source's relations and search indexes are checked and rebuilt, so queries that
	/// open the same source at once wait for one rebuild instead of failing on a locked database.
	index_refresh: tokio::sync::Mutex<()>,
}

impl SourceManager {
	/// Create a new SourceManager.
	pub fn new(sources_dir: PathBuf) -> Self {
		Self::with_pool_options(sources_dir, sqlx::sqlite::SqlitePoolOptions::new())
	}
	pub(crate) fn with_pool_options(
		sources_dir: PathBuf,
		pool_options: sqlx::sqlite::SqlitePoolOptions,
	) -> Self {
		Self {
			sources_dir,
			pool_options,
			index_refresh: tokio::sync::Mutex::new(()),
		}
	}

	/// Connect to a source's database without enforcing foreign keys.
	///
	/// A record keeps the id of a parent that was deleted (see [`SourceDb::delete`]), which
	/// SQLite would refuse. `SourceDb` resolves every id it writes, so no other can dangle.
	async fn connect(&self, source_dir: &Path, mode: &str) -> Result<sqlx::SqlitePool> {
		let url = format!(
			"sqlite:{}?mode={mode}",
			source_dir.join("data.db").display()
		);
		let options = SqliteConnectOptions::from_str(&url)?.foreign_keys(false);
		Ok(self.pool_options.clone().connect_with(options).await?)
	}

	/// Create a new source folder with database.
	pub async fn create(&self, source_id: &str, schema: &DataTypeSchema) -> Result<()> {
		let source_dir = self.source_dir(source_id)?;
		std::fs::create_dir_all(&source_dir)?;

		let pool = self.connect(&source_dir, "rwc").await?;
		// Now, while nobody else reads it: later the change may have to wait.
		set_journal(&pool, !is_network_folder(&source_dir)).await?;

		// Apply DDL
		let ddl = generate_ddl(schema);
		for sql in &ddl {
			sqlx::query(sqlx::AssertSqlSafe(sql.as_str()))
				.execute(&pool)
				.await?;
		}

		// Store schema version
		let schema_toml =
			toml::to_string_pretty(schema).map_err(|e| Error::SchemaParse(e.to_string()))?;
		let schema_hash = blake3::hash(schema_toml.as_bytes()).to_hex().to_string();
		sqlx::query(
			"INSERT INTO _schema (id, data_type_id, schema_hash, schema_toml) VALUES (1, ?, ?, ?)",
		)
		.bind(&schema.data_type.id)
		.bind(&schema_hash[..16])
		.bind(&schema_toml)
		.execute(&pool)
		.await?;

		pool.close().await;

		Ok(())
	}

	/// Open a source database, after bringing it to what this version needs.
	pub async fn open(&self, source_id: &str) -> Result<SourceDb> {
		let db = self.open_as_stored(source_id).await?;
		db.ensure_system_columns().await?;
		self.refresh_indexes(source_id, &db, db.schema()).await?;

		Ok(db)
	}

	/// Open a source database without upgrading it, for a question that every version answers.
	async fn open_as_stored(&self, source_id: &str) -> Result<SourceDb> {
		let source_dir = self.source_dir(source_id)?;
		if !source_dir.exists() {
			return Err(Error::SourceNotFound(source_id.to_string()));
		}

		let pool = self.connect(&source_dir, "rw").await?;

		// Load current schema from _schema table
		let row: Option<(String,)> = sqlx::query_as("SELECT schema_toml FROM _schema WHERE id = 1")
			.fetch_optional(&pool)
			.await?;

		let schema = match row {
			Some((toml_str,)) => crate::schema::parser::parse(&toml_str)?,
			None => return Err(Error::Other("source missing schema metadata".to_string())),
		};
		Ok(SourceDb::new(pool, schema))
	}

	/// The items a source holds, see [`SourceDb::item_count`]. Does not upgrade the source, which
	/// could keep a library with large sources from opening.
	pub(crate) async fn item_count(&self, source_id: &str) -> Result<i64> {
		let db = self.open_as_stored(source_id).await?;
		let count = db.item_count().await;
		db.close().await;
		count
	}

	/// Open a source database with migration check.
	pub async fn open_with_migration(
		&self,
		source_id: &str,
		current_schema: &DataTypeSchema,
	) -> Result<(SourceDb, MigrationResult)> {
		let source_dir = self.source_dir(source_id)?;
		let pool = self.connect(&source_dir, "rw").await?;

		// Load stored schema
		let row: Option<(String,)> = sqlx::query_as("SELECT schema_toml FROM _schema WHERE id = 1")
			.fetch_optional(&pool)
			.await?;

		let stored_schema = match row {
			Some((toml_str,)) => crate::schema::parser::parse(&toml_str)?,
			None => return Err(Error::Other("source missing schema metadata".to_string())),
		};

		// Diff and apply migrations
		let migration_result = diff_schemas(&stored_schema, current_schema);

		// Apply safe migrations
		for action in &migration_result.applied {
			match action {
				crate::schema::migration::MigrationAction::AddTable { name: _ } => {
					// Regenerate full DDL — SQLite doesn't support CREATE TABLE IF NOT EXISTS
					// for adding new tables, so we run the full DDL and let it no-op for existing tables
					// The search indexes are left out: created here they would be empty, and
					// look complete to the check below. The screening ones need a column that is
					// added below to sources that lack it.
					let mut later = search_ddl(current_schema);
					later.extend(screening_ddl(current_schema).into_iter().map(|o| o.sql));
					let ddl = generate_ddl(current_schema);
					for sql in ddl.iter().filter(|sql| !later.contains(sql)) {
						sqlx::query(sqlx::AssertSqlSafe(sql.as_str()))
							.execute(&pool)
							.await?;
					}
				}
				crate::schema::migration::MigrationAction::AddColumn { table, column } => {
					let sql = format!("ALTER TABLE \"{table}\" ADD COLUMN \"{column}\" TEXT");
					sqlx::query(sqlx::AssertSqlSafe(sql)).execute(&pool).await?;
				}
				crate::schema::migration::MigrationAction::AddRelation { .. } => {
					// Added below by `ensure_relations`, which also mends sources that stored a
					// schema with a relation their database lacks.
				}
				crate::schema::migration::MigrationAction::AddFtsColumn { column: _ } => {
					// The search indexes keep the columns they were created with; they are
					// rebuilt once below, after the system columns they filter on exist.
				}
			}
		}

		// Update stored schema if any migrations were applied
		if !migration_result.applied.is_empty() {
			let schema_toml = toml::to_string_pretty(current_schema)
				.map_err(|e| Error::SchemaParse(e.to_string()))?;
			let schema_hash = blake3::hash(schema_toml.as_bytes()).to_hex().to_string();
			sqlx::query(
				"UPDATE _schema SET data_type_id = ?, schema_hash = ?, schema_toml = ? WHERE id = 1"
			)
			.bind(&current_schema.data_type.id)
			.bind(&schema_hash[..16])
			.bind(&schema_toml)
			.execute(&pool)
			.await?;
		}

		let db = SourceDb::new(pool, current_schema.clone());
		db.ensure_system_columns().await?;
		// The indexes follow the stored schema, which `open` reads; comparing them with a schema
		// that was not stored would rebuild them at every open.
		let indexed_schema = if migration_result.applied.is_empty() {
			&stored_schema
		} else {
			current_schema
		};
		self.refresh_indexes(source_id, &db, indexed_schema).await?;

		Ok((db, migration_result))
	}

	async fn refresh_indexes(
		&self,
		source_id: &str,
		db: &SourceDb,
		schema: &DataTypeSchema,
	) -> Result<()> {
		let _guard = self.index_refresh.lock().await;
		db.ensure_relations(schema).await?;
		if let Some(indexed) = db.refresh_search_indexes(schema).await? {
			tracing::info!(source_id, indexed, "rebuilt the search indexes");
		}
		Ok(())
	}

	/// Delete a source folder. One that is already gone counts as deleted.
	///
	/// A query that just read the source, or an adapter that was just killed, may still hold a
	/// file of it for a moment, so a folder that is in use is tried again for a few seconds.
	pub async fn delete(&self, source_id: &str) -> Result<()> {
		let folder = self.source_dir(source_id)?;
		let give_up = tokio::time::Instant::now() + IN_USE_TIMEOUT;
		loop {
			let error = match tokio::fs::remove_dir_all(&folder).await {
				Ok(()) => return Ok(()),
				Err(e) => e,
			};
			let gone = error.kind() == std::io::ErrorKind::NotFound;
			if gone && !tokio::fs::try_exists(&folder).await? {
				return Ok(());
			}
			if !(gone || is_in_use(&error)) || tokio::time::Instant::now() >= give_up {
				return Err(error.into());
			}
			tokio::time::sleep(std::time::Duration::from_millis(50)).await;
		}
	}

	/// The folder of a source. Every path of a source starts here.
	///
	/// Ids come from clients, and joining one as it is would leave the sources folder: `..` goes
	/// up, an absolute path replaces the folder, and an empty id is the folder of all sources. So
	/// an id is letters, digits, `-` and `_`, which holds the UUIDs of the registry and nothing
	/// that Windows or a connection URL reads as more than a name.
	pub fn source_dir(&self, source_id: &str) -> Result<PathBuf> {
		let plain = |c: char| c.is_ascii_alphanumeric() || c == '-' || c == '_';
		if source_id.is_empty() || !source_id.chars().all(plain) {
			return Err(Error::InvalidSourceId(source_id.to_string()));
		}
		Ok(self.sources_dir.join(source_id))
	}
}
