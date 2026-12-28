//! State of the protect runs, in the job database of this device.
//!
//! One row for each file, because a run can have many files and the state of one must be on the
//! disk before the next step starts. The job itself only knows the ID of its run.

use std::path::Path;

use sea_orm::{
	sea_query::Expr, ActiveModelTrait, ColumnTrait, DatabaseConnection, DbErr, EntityTrait,
	FromQueryResult, QueryFilter, QueryOrder, QuerySelect, Set, Statement, TransactionTrait,
};
use uuid::Uuid;

use super::{
	output::{ProtectFailure, ProtectProblem, ProtectRun},
	plan::{Plan, PlannedFile},
	target::Target,
};
use crate::{
	infra::job::{
		database::{jobs, protect_file, protect_run},
		types::{JobId, JobStatus},
	},
	library::Library,
	timestamp::Timestamp,
};

const WAITING: &str = "waiting";
const COPYING: &str = "copying";
const PROTECTED: &str = "protected";
const FAILED: &str = "failed";
const RETRIED: &str = "retried";

/// How long a run stays on record, unless its job can still continue.
const RETENTION: time::Duration = time::Duration::days(30);

fn db(library: &Library) -> &DatabaseConnection {
	library.jobs().database().conn()
}

/// Writes the files of an approved plan. They belong to this run from now on, also when an
/// earlier run left them at risk.
pub(super) async fn create(library: &Library, target: &Target, plan: &Plan) -> Result<Uuid, DbErr> {
	let run = Uuid::new_v4();
	let db = db(library);
	let live = jobs::Entity::find()
		.select_only()
		.column(jobs::Column::Id)
		.filter(jobs::Column::Status.is_in([
			JobStatus::Queued.to_string(),
			JobStatus::Running.to_string(),
			JobStatus::Paused.to_string(),
		]))
		.into_tuple::<String>()
		.all(db)
		.await?;
	let old = protect_run::Entity::find()
		.filter(protect_run::Column::CreatedAt.lt(Timestamp::now() - RETENTION))
		.all(db)
		.await?
		.into_iter()
		.filter(|run| !run.job_id.as_ref().is_some_and(|job| live.contains(job)));
	let txn = db.begin().await?;
	for old in old {
		protect_file::Entity::delete_many()
			.filter(protect_file::Column::RunId.eq(&old.id))
			.exec(&txn)
			.await?;
		protect_run::Entity::delete_by_id(old.id).exec(&txn).await?;
	}
	protect_run::ActiveModel {
		id: Set(run.to_string()),
		job_id: Set(None),
		target: Set(target.folder.to_string_lossy().into_owned()),
		disk: Set(target.disk.clone()),
		created_at: Set(Timestamp::now()),
		finished_at: Set(None),
	}
	.insert(&txn)
	.await?;
	for files in plan.files.chunks(500) {
		protect_file::Entity::update_many()
			.filter(protect_file::Column::Entry.is_in(files.iter().map(|f| f.file.to_string())))
			.filter(protect_file::Column::State.is_in([WAITING, COPYING, FAILED]))
			.col_expr(protect_file::Column::State, Expr::value(RETRIED))
			.exec(&txn)
			.await?;
		protect_file::Entity::insert_many(files.iter().map(|file| row(run, file)))
			.exec(&txn)
			.await?;
	}
	txn.commit().await?;
	Ok(run)
}

fn row(run: Uuid, file: &PlannedFile) -> protect_file::ActiveModel {
	protect_file::ActiveModel {
		run_id: Set(run.to_string()),
		entry: Set(file.file.to_string()),
		source: Set(file.source.to_string_lossy().into_owned()),
		place: Set(file.place.to_string_lossy().into_owned()),
		content_hash: Set(file.content_hash.clone()),
		size: Set(file.size as i64),
		modified_ms: Set(file.modified_ms),
		state: Set(WAITING.into()),
		partial: Set(None),
		copy: Set(None),
		problem: Set(None),
		detail: Set(None),
		..Default::default()
	}
}

pub(super) async fn run(library: &Library, run: Uuid) -> Result<Option<protect_run::Model>, DbErr> {
	protect_run::Entity::find_by_id(run.to_string())
		.one(db(library))
		.await
}

/// Connects a run with the job that works on it.
pub(super) async fn set_job(library: &Library, run: Uuid, job: JobId) -> Result<(), DbErr> {
	protect_run::Entity::update_many()
		.filter(protect_run::Column::Id.eq(run.to_string()))
		.col_expr(protect_run::Column::JobId, Expr::value(job.to_string()))
		.exec(db(library))
		.await?;
	Ok(())
}

/// Forgets a run whose job could not be started. Its files are free for the next one.
pub(super) async fn discard(library: &Library, run: Uuid) -> Result<(), DbErr> {
	protect_file::Entity::delete_many()
		.filter(protect_file::Column::RunId.eq(run.to_string()))
		.exec(db(library))
		.await?;
	protect_run::Entity::delete_by_id(run.to_string())
		.exec(db(library))
		.await?;
	Ok(())
}

pub(super) async fn finish(library: &Library, run: Uuid) -> Result<(), DbErr> {
	protect_run::Entity::update_many()
		.filter(protect_run::Column::Id.eq(run.to_string()))
		.col_expr(
			protect_run::Column::FinishedAt,
			Expr::value(Timestamp::now()),
		)
		.exec(db(library))
		.await?;
	Ok(())
}

/// The next file of a run without a result, after the one with this ID.
///
/// Read one at a time, because a run that starts meanwhile can take files over.
pub(super) async fn next(
	library: &Library,
	run: Uuid,
	after: i64,
) -> Result<Option<protect_file::Model>, DbErr> {
	protect_file::Entity::find()
		.filter(protect_file::Column::RunId.eq(run.to_string()))
		.filter(protect_file::Column::State.is_in([WAITING, COPYING]))
		.filter(protect_file::Column::Id.gt(after))
		.order_by_asc(protect_file::Column::Id)
		.one(db(library))
		.await
}

/// Closes every file of a run without a result for the same reason. The temporary files stay on
/// record.
pub(super) async fn fail_rest(
	library: &Library,
	run: Uuid,
	problem: ProtectProblem,
	detail: &str,
) -> Result<(), DbErr> {
	protect_file::Entity::update_many()
		.filter(protect_file::Column::RunId.eq(run.to_string()))
		.filter(protect_file::Column::State.is_in([WAITING, COPYING]))
		.col_expr(protect_file::Column::State, Expr::value(FAILED))
		.col_expr(
			protect_file::Column::Problem,
			Expr::value(serde_json::to_string(&problem).ok()),
		)
		.col_expr(protect_file::Column::Detail, Expr::value(detail))
		.exec(db(library))
		.await?;
	Ok(())
}

/// Files that a run left without a verified copy and that no later run took over.
pub(super) async fn unprotected(library: &Library, run: Uuid) -> Result<Vec<Uuid>, DbErr> {
	Ok(protect_file::Entity::find()
		.filter(protect_file::Column::RunId.eq(run.to_string()))
		.filter(protect_file::Column::State.is_in([WAITING, COPYING, FAILED]))
		.order_by_asc(protect_file::Column::Id)
		.all(db(library))
		.await?
		.iter()
		.filter_map(|row| row.entry.parse().ok())
		.collect())
}

/// Saves the name of a temporary file. It has to be on record before the file exists, or a crash
/// would leave a file that nobody deletes.
pub(super) async fn copying(library: &Library, file: i64, partial: &Path) -> Result<(), DbErr> {
	protect_file::ActiveModel {
		id: Set(file),
		state: Set(COPYING.into()),
		partial: Set(Some(partial.to_string_lossy().into_owned())),
		..Default::default()
	}
	.update(db(library))
	.await?;
	Ok(())
}

/// Closes a file whose content is on two disks. `copy` is None when somebody else made the copy.
pub(super) async fn protected(
	library: &Library,
	file: i64,
	copy: Option<&Path>,
) -> Result<(), DbErr> {
	protect_file::ActiveModel {
		id: Set(file),
		state: Set(PROTECTED.into()),
		partial: Set(None),
		copy: Set(copy.map(|copy| copy.to_string_lossy().into_owned())),
		..Default::default()
	}
	.update(db(library))
	.await?;
	Ok(())
}

/// Closes a file that stays at risk. A temporary file that could not be deleted stays on record.
pub(super) async fn failed(
	library: &Library,
	file: i64,
	problem: ProtectProblem,
	detail: Option<String>,
) -> Result<(), DbErr> {
	protect_file::ActiveModel {
		id: Set(file),
		state: Set(FAILED.into()),
		problem: Set(serde_json::to_string(&problem).ok()),
		detail: Set(detail),
		..Default::default()
	}
	.update(db(library))
	.await?;
	Ok(())
}

/// Temporary files that a run could not delete, for example because their disk had left.
pub(super) async fn leftovers(library: &Library) -> Result<Vec<(i64, String)>, DbErr> {
	protect_file::Entity::find()
		.select_only()
		.column(protect_file::Column::Id)
		.column(protect_file::Column::Partial)
		.filter(protect_file::Column::Partial.is_not_null())
		.filter(protect_file::Column::State.is_in([FAILED, RETRIED]))
		.into_tuple()
		.all(db(library))
		.await
}

pub(super) async fn forget_partial(library: &Library, file: i64) -> Result<(), DbErr> {
	protect_file::Entity::update_many()
		.filter(protect_file::Column::Id.eq(file))
		.col_expr(protect_file::Column::Partial, Expr::value(None::<String>))
		.exec(db(library))
		.await?;
	Ok(())
}

/// Files and bytes of a run by state.
#[derive(Default)]
pub(super) struct Counts {
	pub files: u32,
	pub bytes: u64,
	pub protected: u32,
	pub protected_bytes: u64,
	pub waiting: u32,
	pub failed: u32,
	pub failed_bytes: u64,
	pub retried: u32,
	pub retried_bytes: u64,
}

pub(super) async fn counts(library: &Library, run: &str) -> Result<Counts, DbErr> {
	#[derive(FromQueryResult)]
	struct Row {
		state: String,
		files: i64,
		bytes: i64,
	}
	let db = db(library);
	let rows = Row::find_by_statement(Statement::from_sql_and_values(
		sea_orm::DbBackend::Sqlite,
		"SELECT state, COUNT(*) AS files, SUM(size) AS bytes FROM protect_file \
		 WHERE run_id = ? GROUP BY state",
		[run.into()],
	))
	.all(db)
	.await?;
	let mut counts = Counts::default();
	for row in rows {
		let files = u32::try_from(row.files).unwrap_or(u32::MAX);
		let bytes = u64::try_from(row.bytes).unwrap_or_default();
		counts.files += files;
		counts.bytes += bytes;
		match row.state.as_str() {
			PROTECTED => {
				counts.protected = files;
				counts.protected_bytes = bytes;
			}
			FAILED => {
				counts.failed = files;
				counts.failed_bytes = bytes;
			}
			RETRIED => {
				counts.retried = files;
				counts.retried_bytes = bytes;
			}
			_ => counts.waiting += files,
		}
	}
	Ok(counts)
}

/// The first files of a run that are still at risk, with the reason.
pub(super) async fn failures(
	library: &Library,
	run: &str,
	limit: u64,
) -> Result<Vec<ProtectFailure>, DbErr> {
	Ok(protect_file::Entity::find()
		.filter(protect_file::Column::RunId.eq(run))
		.filter(protect_file::Column::State.eq(FAILED))
		.order_by_asc(protect_file::Column::Id)
		.limit(limit)
		.all(db(library))
		.await?
		.into_iter()
		.filter_map(|row| {
			Some(ProtectFailure {
				file_id: row.entry.parse().ok()?,
				path: row.source.into(),
				size: row.size as u64,
				problem: serde_json::from_str(row.problem.as_deref()?).ok()?,
				detail: row.detail,
			})
		})
		.collect())
}

/// Runs for a report, newest first.
pub(super) async fn runs(
	library: &Library,
	only: Option<Uuid>,
	limit: u64,
) -> Result<Vec<ProtectRun>, DbErr> {
	const FAILURES: u64 = 100;
	let db = db(library);
	let mut query = protect_run::Entity::find()
		.order_by_desc(protect_run::Column::CreatedAt)
		.limit(limit);
	if let Some(run) = only {
		query = query.filter(protect_run::Column::Id.eq(run.to_string()));
	}
	let mut runs = Vec::new();
	for row in query.all(db).await? {
		let Ok(run_id) = row.id.parse() else {
			continue;
		};
		let job_status = match &row.job_id {
			Some(job) => jobs::Entity::find_by_id(job)
				.select_only()
				.column(jobs::Column::Status)
				.into_tuple::<String>()
				.one(db)
				.await?
				.and_then(|status| status.parse().ok()),
			None => None,
		};
		let counts = counts(library, &row.id).await?;
		runs.push(ProtectRun {
			run_id,
			job_id: row.job_id.as_deref().and_then(|id| id.parse().ok()),
			job_status,
			target: row.target.into(),
			created_at: row.created_at,
			finished_at: row.finished_at,
			file_count: counts.files,
			total_bytes: counts.bytes,
			protected_count: counts.protected,
			protected_bytes: counts.protected_bytes,
			waiting_count: counts.waiting,
			failed_count: counts.failed,
			retried_count: counts.retried,
			failures: failures(library, &row.id, FAILURES).await?,
		});
	}
	Ok(runs)
}
