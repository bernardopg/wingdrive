//! Job database schema and operations
//! This is the database for the job manager, not the global library database.
//! It is used to store the job history and checkpoints with serializable data for resuming jobs.
//! The job database is not synced between devices.
//! Jobs must be dispatched by the action system if initiated by the user.

use super::{
	error::{JobError, JobResult},
	progress::Progress,
	traits::Job,
	types::{JobId, JobMetrics, JobStatus},
};

use crate::ops::files::copy::FileCopyJob;
use sea_orm::{
	entity::prelude::*,
	sea_query::{Expr, Query},
	ActiveModelTrait,
	ActiveValue::Set,
	ConnectionTrait, DatabaseConnection, DbBackend, DbErr, EntityTrait, QueryFilter, QueryOrder,
	QuerySelect, Schema, TransactionTrait,
};
use serde::{Deserialize, Serialize};
use serde_json::Value as JsonValue;
use std::path::Path;

pub mod jobs {
	use super::*;

	/// Job record in the database
	#[derive(Clone, Debug, PartialEq, DeriveEntityModel, Serialize, Deserialize)]
	#[sea_orm(table_name = "jobs")]
	pub struct Model {
		#[sea_orm(primary_key, auto_increment = false)]
		pub id: String,
		pub name: String,
		pub state: Vec<u8>,
		pub status: String,
		pub priority: i32,

		// Progress tracking
		pub progress_type: Option<String>,
		pub progress_data: Option<Vec<u8>>,

		// Relationships
		pub parent_job_id: Option<String>,

		// Timestamps
		pub created_at: crate::timestamp::Timestamp,
		pub started_at: Option<crate::timestamp::Timestamp>,
		pub completed_at: Option<crate::timestamp::Timestamp>,
		pub paused_at: Option<crate::timestamp::Timestamp>,

		// Error tracking
		pub error_message: Option<String>,
		pub warnings: Option<JsonValue>,
		pub non_critical_errors: Option<JsonValue>,

		// Metrics
		pub metrics: Option<Vec<u8>>,

		// Action context
		/// Serialized ActionContext that spawned this job
		pub action_context: Option<Vec<u8>>,

		/// Action type for efficient querying
		pub action_type: Option<String>,
	}

	#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
	pub enum Relation {}

	impl ActiveModelBehavior for ActiveModel {}

	/// The columns a job listing needs. `state` is left out on purpose: an
	/// indexer over millions of files persists its seen-path set there, so
	/// listing a hundred jobs through the full row reads gigabytes.
	#[derive(Clone, Debug, DerivePartialModel)]
	#[sea_orm(entity = "Entity")]
	pub struct ListRow {
		pub id: String,
		pub name: String,
		pub status: String,
		pub progress_data: Option<Vec<u8>>,
		pub parent_job_id: Option<String>,
		pub created_at: crate::timestamp::Timestamp,
		pub started_at: Option<crate::timestamp::Timestamp>,
		pub completed_at: Option<crate::timestamp::Timestamp>,
		pub error_message: Option<String>,
		pub action_context: Option<Vec<u8>>,
		pub action_type: Option<String>,
	}
}

pub mod checkpoint {
	use super::*;

	/// Job checkpoint record
	#[derive(Clone, Debug, PartialEq, DeriveEntityModel, Serialize, Deserialize)]
	#[sea_orm(table_name = "job_checkpoints")]
	pub struct Model {
		#[sea_orm(primary_key, auto_increment = false)]
		pub job_id: String,
		pub checkpoint_data: Vec<u8>,
		pub created_at: crate::timestamp::Timestamp,
	}

	#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
	pub enum Relation {}

	impl ActiveModelBehavior for ActiveModel {}
}

pub mod verified_copy {
	use super::*;

	/// Only the local daemon needs the path to check an interrupted publication.
	#[derive(Clone, Debug, PartialEq, DeriveEntityModel)]
	#[sea_orm(table_name = "verified_copy")]
	pub struct Model {
		#[sea_orm(primary_key, auto_increment = false)]
		pub job_id: String,
		#[sea_orm(primary_key, auto_increment = false)]
		pub position: i64,
		pub total: i64,
		#[sea_orm(unique)]
		pub operation: String,
		pub actor: String,
		pub revision: String,
		pub replace: bool,
		pub approved_at: crate::timestamp::Timestamp,
		pub destination: Option<String>,
		pub expected: String,
		pub outcome: Option<String>,
		pub finished_at: Option<crate::timestamp::Timestamp>,
		pub published: bool,
	}

	#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
	pub enum Relation {}

	impl ActiveModelBehavior for ActiveModel {}
}

pub mod protect_run {
	use super::*;

	/// One start of `redundancy.protect`: the files it was allowed to copy and where to.
	///
	/// It names folders and disks of this device, so it belongs to the local database.
	#[derive(Clone, Debug, PartialEq, DeriveEntityModel)]
	#[sea_orm(table_name = "protect_run")]
	pub struct Model {
		#[sea_orm(primary_key, auto_increment = false)]
		pub id: String,
		pub job_id: Option<String>,
		/// Folder that receives the copies.
		pub target: String,
		/// Physical disk of the target when the run was approved.
		pub disk: String,
		pub created_at: crate::timestamp::Timestamp,
		pub finished_at: Option<crate::timestamp::Timestamp>,
	}

	#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
	pub enum Relation {}

	impl ActiveModelBehavior for ActiveModel {}
}

pub mod protect_file {
	use super::*;

	/// A file of a [`protect_run`](super::protect_run) and how far its copy got.
	#[derive(Clone, Debug, PartialEq, DeriveEntityModel)]
	#[sea_orm(table_name = "protect_file")]
	pub struct Model {
		#[sea_orm(primary_key)]
		pub id: i64,
		pub run_id: String,
		/// UUID of the entry in the library.
		pub entry: String,
		/// Path of the source when the run was approved, for the report.
		pub source: String,
		/// Where the copy goes below the target folder, if the name is free.
		pub place: String,
		/// Size and time of the source in the preview.
		pub size: i64,
		pub modified_ms: i64,
		/// `waiting`, `copying`, `protected`, `failed`, or `retried` when a later run took the
		/// file over.
		pub state: String,
		/// Temporary file of a copy that was started. It may still be on the disk.
		pub partial: Option<String>,
		/// Path of the verified copy.
		pub copy: Option<String>,
		/// JSON form of `ProtectProblem`.
		pub problem: Option<String>,
		/// What the system said about the problem.
		pub detail: Option<String>,
	}

	#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
	pub enum Relation {}

	impl ActiveModelBehavior for ActiveModel {}
}

pub mod journal {
	use super::*;

	/// One change a file job made to the disk, kept so it can be undone.
	///
	/// `effect` is the JSON form of `ops::files::journal::Effect`.
	#[derive(Clone, Debug, PartialEq, DeriveEntityModel, Serialize, Deserialize)]
	#[sea_orm(table_name = "file_journal")]
	pub struct Model {
		#[sea_orm(primary_key)]
		pub id: i32,
		#[sea_orm(indexed)]
		pub job_id: String,
		/// Order within the job; undo runs from the highest down.
		pub seq: i32,
		pub operation: String,
		pub effect: String,
		pub created_at: crate::timestamp::Timestamp,
		pub undone_at: Option<crate::timestamp::Timestamp>,
	}

	#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
	pub enum Relation {}

	impl ActiveModelBehavior for ActiveModel {}
}

/// Initialize job database
pub async fn init_database(db_file_path: &Path) -> JobResult<DatabaseConnection> {
	init_database_with_password(db_file_path, None).await
}

pub(crate) async fn init_database_with_password(
	db_file_path: &Path,
	password: Option<&crate::infra::db::cipher::LibraryPassword>,
) -> JobResult<DatabaseConnection> {
	// Ensure the parent directory exists
	if let Some(parent) = db_file_path.parent() {
		tokio::fs::create_dir_all(parent).await?;
	}

	let db_url = format!("sqlite://{}?mode=rwc", db_file_path.display());

	let db = crate::infra::db::cipher::connect(&db_url, 10, password).await?;

	// Create tables
	create_tables(&db).await?;

	Ok(db)
}

/// Create job tables
async fn create_tables(db: &DatabaseConnection) -> JobResult<()> {
	let schema = Schema::new(DbBackend::Sqlite);

	// Create jobs table if not exists
	let mut jobs_statement = schema.create_table_from_entity(jobs::Entity);
	jobs_statement.if_not_exists();
	db.execute_raw(db.get_database_backend().build(&jobs_statement))
		.await?;

	// Versions up to 3.20 made this table and never wrote to it.
	db.execute_unprepared("DROP TABLE IF EXISTS job_history")
		.await?;

	// Create checkpoint table if not exists
	let mut checkpoint_statement = schema.create_table_from_entity(checkpoint::Entity);
	checkpoint_statement.if_not_exists();
	db.execute_raw(db.get_database_backend().build(&checkpoint_statement))
		.await?;

	let mut receipts = schema.create_table_from_entity(verified_copy::Entity);
	receipts.if_not_exists();
	db.execute_raw(db.get_database_backend().build(&receipts))
		.await?;

	let mut runs = schema.create_table_from_entity(protect_run::Entity);
	runs.if_not_exists();
	db.execute_raw(db.get_database_backend().build(&runs))
		.await?;
	let mut files = schema.create_table_from_entity(protect_file::Entity);
	files.if_not_exists();
	db.execute_raw(db.get_database_backend().build(&files))
		.await?;
	db.execute_unprepared(
		"CREATE INDEX IF NOT EXISTS idx_protect_file_run ON protect_file(run_id, state); \
		 CREATE INDEX IF NOT EXISTS idx_protect_file_entry ON protect_file(entry);",
	)
	.await?;

	// Create the file journal table if not exists
	let mut journal_statement = schema.create_table_from_entity(journal::Entity);
	journal_statement.if_not_exists();
	db.execute_raw(db.get_database_backend().build(&journal_statement))
		.await?;

	Ok(())
}

/// What a job keeps of its state when it ends. `jobs.get_copy_metadata` reads the files of a copy
/// from there, also when a person looks at a finished one. No other state is shown to anybody.
fn state_after_the_end() -> Expr {
	Expr::cust_with_values(
		"CASE WHEN name = ? THEN state ELSE x'' END",
		[FileCopyJob::NAME],
	)
}

/// How long a finished job stays in the list.
const FINISHED_FOR: ::time::Duration = ::time::Duration::days(30);
/// How many finished jobs stay whatever their age.
const FINISHED_KEPT: u64 = 100;

/// Job database operations
pub struct JobDb {
	conn: DatabaseConnection,
}

impl JobDb {
	pub fn new(conn: DatabaseConnection) -> Self {
		Self { conn }
	}

	pub fn conn(&self) -> &DatabaseConnection {
		&self.conn
	}

	/// Get all queued jobs
	pub async fn get_queued_jobs(&self) -> JobResult<Vec<jobs::Model>> {
		jobs::Entity::find()
			.filter(jobs::Column::Status.eq(JobStatus::Queued.to_string()))
			.all(&self.conn)
			.await
			.map_err(Into::into)
	}

	/// Get a job by ID
	pub async fn get_job(&self, id: JobId) -> JobResult<Option<jobs::Model>> {
		jobs::Entity::find_by_id(id.to_string())
			.one(&self.conn)
			.await
			.map_err(Into::into)
	}

	/// Update job status
	pub async fn update_status(&self, id: JobId, status: JobStatus) -> JobResult<()> {
		let mut job = jobs::ActiveModel {
			id: Set(id.to_string()),
			status: Set(status.to_string()),
			..Default::default()
		};

		// Update timestamps based on status
		match status {
			JobStatus::Running => {
				job.started_at = Set(Some(crate::timestamp::Timestamp::now()));
			}
			JobStatus::Paused => {
				job.paused_at = Set(Some(crate::timestamp::Timestamp::now()));
			}
			JobStatus::Completed | JobStatus::Failed | JobStatus::Cancelled => {
				job.completed_at = Set(Some(crate::timestamp::Timestamp::now()));
			}
			_ => {}
		}

		job.update(&self.conn).await?;
		Ok(())
	}

	/// Records a pause: the state that the job continues from, and the progress it had.
	/// Without a state the row keeps the one it has.
	pub(super) async fn record_pause(
		&self,
		id: JobId,
		state: Option<Vec<u8>>,
		progress: Option<&Progress>,
	) -> JobResult<()> {
		let mut job = jobs::ActiveModel {
			id: Set(id.to_string()),
			status: Set(JobStatus::Paused.to_string()),
			paused_at: Set(Some(crate::timestamp::Timestamp::now())),
			..Default::default()
		};
		if let Some(state) = state {
			job.state = Set(state);
		}
		if let Some(progress) = progress {
			let progress = rmp_serde::to_vec(progress).map_err(JobError::serialization)?;
			job.progress_data = Set(Some(progress));
		}
		job.update(&self.conn).await?;
		Ok(())
	}

	/// Records that a paused job waits for a worker again.
	pub(super) async fn record_resume(&self, id: JobId) -> JobResult<()> {
		let job = jobs::ActiveModel {
			id: Set(id.to_string()),
			status: Set(JobStatus::Queued.to_string()),
			paused_at: Set(None),
			..Default::default()
		};
		job.update(&self.conn).await?;
		Ok(())
	}

	/// Deletes the row and the checkpoint of a job that will never continue.
	pub(super) async fn delete_job(&self, id: JobId) -> JobResult<()> {
		self.delete_checkpoint(id).await?;
		jobs::Entity::delete_by_id(id.to_string())
			.exec(&self.conn)
			.await?;
		Ok(())
	}

	pub(super) async fn delete_checkpoint(&self, id: JobId) -> JobResult<()> {
		checkpoint::Entity::delete_by_id(id.to_string())
			.exec(&self.conn)
			.await?;
		Ok(())
	}

	/// Close a row the process cannot continue: failed, with the reason.
	pub async fn mark_failed(&self, id: JobId, reason: &str) -> JobResult<()> {
		let job = jobs::ActiveModel {
			id: Set(id.to_string()),
			status: Set(JobStatus::Failed.to_string()),
			error_message: Set(Some(reason.to_string())),
			completed_at: Set(Some(crate::timestamp::Timestamp::now())),
			..Default::default()
		};
		job.update(&self.conn).await?;
		Ok(())
	}

	/// Update job progress in database
	pub async fn update_progress(&self, job_id: JobId, progress: &Progress) -> JobResult<()> {
		let progress_data = rmp_serde::to_vec(progress).map_err(|e| JobError::serialization(e))?;

		let mut job = jobs::ActiveModel {
			id: Set(job_id.to_string()),
			progress_data: Set(Some(progress_data)),
			..Default::default()
		};

		job.update(&self.conn).await?;
		Ok(())
	}

	/// Update job status and optionally progress atomically
	///
	/// A job that ends loses its state: nothing continues it, and the state of a large job is
	/// thousands of times larger than what the list of jobs shows of it. Only a copy keeps it.
	pub async fn update_status_and_progress(
		&self,
		job_id: JobId,
		status: JobStatus,
		progress: Option<&Progress>,
		error_message: Option<String>,
	) -> JobResult<()> {
		// Use update query builder for partial updates
		let mut update = jobs::Entity::update_many()
			.filter(jobs::Column::Id.eq(job_id.to_string()))
			.col_expr(jobs::Column::Status, Expr::value(status.to_string()));

		// Update progress if provided
		if let Some(prog) = progress {
			let progress_data = rmp_serde::to_vec(prog).map_err(|e| JobError::serialization(e))?;
			update = update.col_expr(jobs::Column::ProgressData, Expr::value(progress_data));
		}

		// Update error message if provided
		if let Some(err_msg) = error_message {
			update = update.col_expr(jobs::Column::ErrorMessage, Expr::value(err_msg));
		}

		// Update timestamps based on status
		let now = crate::timestamp::Timestamp::now();
		match status {
			JobStatus::Running => {
				update = update.col_expr(jobs::Column::StartedAt, Expr::value(now));
			}
			JobStatus::Paused => {
				update = update.col_expr(jobs::Column::PausedAt, Expr::value(now));
			}
			JobStatus::Completed | JobStatus::Failed | JobStatus::Cancelled => {
				update = update
					.col_expr(jobs::Column::CompletedAt, Expr::value(now))
					.col_expr(jobs::Column::State, state_after_the_end());
			}
			_ => {}
		}

		let result = update.exec(&self.conn).await?;

		if result.rows_affected == 0 {
			return Err(JobError::NotFound(format!(
				"Job {} not found or update failed",
				job_id
			)));
		}

		Ok(())
	}

	/// Forgets finished jobs that nobody will look for, and returns how many.
	///
	/// A finished job stays in the list for [`FINISHED_FOR`], and the newest [`FINISHED_KEPT`] stay
	/// whatever their age, so that someone who opens the library twice a year still sees what
	/// happened last. Rows of versions up to 3.20 lose the state that a finished job kept.
	pub async fn prune_finished(&self, now: crate::timestamp::Timestamp) -> JobResult<u64> {
		let finished = [
			JobStatus::Completed,
			JobStatus::Failed,
			JobStatus::Cancelled,
		];
		let is_finished = || jobs::Column::Status.is_in(finished.map(|status| status.to_string()));
		jobs::Entity::update_many()
			.col_expr(jobs::Column::State, state_after_the_end())
			.filter(is_finished())
			.filter(jobs::Column::Name.ne(FileCopyJob::NAME))
			.filter(Expr::cust("length(state) > 0"))
			.exec(&self.conn)
			.await?;

		let newest = jobs::Entity::find()
			.select_only()
			.column(jobs::Column::Id)
			.filter(is_finished())
			.order_by_desc(jobs::Column::CreatedAt)
			.limit(FINISHED_KEPT)
			.into_tuple::<String>()
			.all(&self.conn)
			.await?;
		let removed = jobs::Entity::delete_many()
			.filter(is_finished())
			.filter(jobs::Column::CreatedAt.lt(now - FINISHED_FOR))
			.filter(jobs::Column::CompletedAt.lt(now - FINISHED_FOR))
			.filter(jobs::Column::Id.is_not_in(newest))
			.exec(&self.conn)
			.await?;
		Ok(removed.rows_affected)
	}
}
