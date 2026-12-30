//! State of the protect runs, in the job database of this device.
//!
//! One row for each file, because a run can have many files and the state of one must be on the
//! disk before the next step starts. The job itself only knows the ID of its run.

use std::{collections::HashSet, path::Path};

use sea_orm::{
	sea_query::Expr, ActiveModelTrait, ColumnTrait, ConnectionTrait, DatabaseConnection, DbBackend,
	DbErr, EntityTrait, FromQueryResult, QueryFilter, QueryOrder, QuerySelect, Set, Statement,
	TransactionTrait,
};
use uuid::Uuid;

use super::{
	output::{ProtectFailure, ProtectProblem, ProtectRun},
	plan::PlannedFile,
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

/// The database that holds the runs of a library.
pub(super) fn db(library: &Library) -> &DatabaseConnection {
	library.jobs().database().conn()
}

/// Held from the first row of a run until its job is on record, and while a run takes files over.
/// In between, the run looks like one whose job never came to be.
pub(super) static STARTING: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// Statuses of a job that can still make copies. A cancelled job leaves no row, or one that says
/// so.
const LIVE: [JobStatus; 3] = [JobStatus::Queued, JobStatus::Running, JobStatus::Paused];

/// Condition on `protect_file` for the runs whose job cannot make copies anymore.
fn cannot_go_on() -> String {
	let live = LIVE.map(|status| format!("'{status}'")).join(",");
	format!(
		"run_id NOT IN (SELECT r.id FROM protect_run r JOIN jobs j ON j.id = r.job_id \
		 WHERE j.status IN ({live}))"
	)
}

async fn live_jobs(db: &impl ConnectionTrait) -> Result<HashSet<String>, DbErr> {
	let ids = jobs::Entity::find()
		.select_only()
		.column(jobs::Column::Id)
		.filter(jobs::Column::Status.is_in(LIVE.map(|status| status.to_string())))
		.into_tuple::<String>()
		.all(db)
		.await?;
	Ok(ids.into_iter().collect())
}

/// Deletes the record of old runs, except where it is still needed: by a job that can continue,
/// or to find an unfinished copy on a disk that is away.
async fn prune(db: &impl ConnectionTrait) -> Result<(), DbErr> {
	let live = live_jobs(db).await?;
	let with_partial: HashSet<String> = protect_file::Entity::find()
		.select_only()
		.column(protect_file::Column::RunId)
		.distinct()
		.filter(protect_file::Column::Partial.is_not_null())
		.into_tuple::<String>()
		.all(db)
		.await?
		.into_iter()
		.collect();
	let old = protect_run::Entity::find()
		.filter(protect_run::Column::CreatedAt.lt(Timestamp::now() - RETENTION))
		.all(db)
		.await?;
	for run in old {
		let is_live = run.job_id.is_some_and(|job| live.contains(&job));
		if is_live || with_partial.contains(&run.id) {
			continue;
		}
		protect_file::Entity::delete_many()
			.filter(protect_file::Column::RunId.eq(&run.id))
			.exec(db)
			.await?;
		protect_run::Entity::delete_by_id(run.id).exec(db).await?;
	}
	Ok(())
}

/// Writes the files of an approved plan. Earlier runs keep theirs until [`take_over`].
pub(super) async fn create(
	db: &DatabaseConnection,
	folder: &Path,
	disk: &str,
	files: &[PlannedFile],
) -> Result<Uuid, DbErr> {
	let run = Uuid::new_v4();
	let txn = db.begin().await?;
	prune(&txn).await?;
	protect_run::ActiveModel {
		id: Set(run.to_string()),
		job_id: Set(None),
		target: Set(folder.to_string_lossy().into_owned()),
		disk: Set(disk.to_owned()),
		created_at: Set(Timestamp::now()),
		finished_at: Set(None),
	}
	.insert(&txn)
	.await?;
	for files in files.chunks(500) {
		protect_file::Entity::insert_many(files.iter().map(|file| row(run, file)))
			.exec(&txn)
			.await?;
	}
	txn.commit().await?;
	Ok(run)
}

/// Makes the files of a run its own: earlier runs that left them at risk give them up.
///
/// The job does this when it starts. A run whose job never started must not take the files away
/// from the run that can still retry them. Repeating it changes nothing.
///
/// A run that is still working, or paused, keeps its files, because the new one can be cancelled or
/// lose its disk. When both get to a file, the second one finds the copy of the first.
pub(super) async fn take_over(db: &DatabaseConnection, run: Uuid) -> Result<(), DbErr> {
	let _started = STARTING.lock().await;
	let run = run.to_string();
	db.execute_raw(Statement::from_sql_and_values(
		DbBackend::Sqlite,
		format!(
			"UPDATE protect_file SET state = ? \
			 WHERE state IN (?, ?, ?) AND run_id <> ? AND EXISTS ( \
			   SELECT 1 FROM protect_file mine \
			   WHERE mine.entry = protect_file.entry AND mine.run_id = ? \
			     AND mine.id > protect_file.id) \
			 AND {}",
			cannot_go_on()
		),
		[
			RETRIED.into(),
			WAITING.into(),
			COPYING.into(),
			FAILED.into(),
			run.clone().into(),
			run.into(),
		],
	))
	.await?;
	Ok(())
}

fn row(run: Uuid, file: &PlannedFile) -> protect_file::ActiveModel {
	protect_file::ActiveModel {
		run_id: Set(run.to_string()),
		entry: Set(file.file.to_string()),
		source: Set(file.source.to_string_lossy().into_owned()),
		place: Set(file.place.to_string_lossy().into_owned()),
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

pub(super) async fn run(
	db: &DatabaseConnection,
	run: Uuid,
) -> Result<Option<protect_run::Model>, DbErr> {
	protect_run::Entity::find_by_id(run.to_string())
		.one(db)
		.await
}

/// Connects a run with the job that works on it.
pub(super) async fn set_job(db: &DatabaseConnection, run: Uuid, job: JobId) -> Result<(), DbErr> {
	protect_run::Entity::update_many()
		.filter(protect_run::Column::Id.eq(run.to_string()))
		.col_expr(protect_run::Column::JobId, Expr::value(job.to_string()))
		.exec(db)
		.await?;
	Ok(())
}

/// Forgets a run whose job could not be started. It took no file over yet, so an earlier run can
/// still retry them.
pub(super) async fn discard(db: &DatabaseConnection, run: Uuid) -> Result<(), DbErr> {
	protect_file::Entity::delete_many()
		.filter(protect_file::Column::RunId.eq(run.to_string()))
		.exec(db)
		.await?;
	protect_run::Entity::delete_by_id(run.to_string())
		.exec(db)
		.await?;
	Ok(())
}

pub(super) async fn finish(db: &DatabaseConnection, run: Uuid) -> Result<(), DbErr> {
	protect_run::Entity::update_many()
		.filter(protect_run::Column::Id.eq(run.to_string()))
		.col_expr(
			protect_run::Column::FinishedAt,
			Expr::value(Timestamp::now()),
		)
		.exec(db)
		.await?;
	Ok(())
}

/// The next file of a run without a result, after the one with this ID.
///
/// Read one at a time, because a run can have many and only the last state of a row counts.
pub(super) async fn next(
	db: &DatabaseConnection,
	run: Uuid,
	after: i64,
) -> Result<Option<protect_file::Model>, DbErr> {
	protect_file::Entity::find()
		.filter(protect_file::Column::RunId.eq(run.to_string()))
		.filter(protect_file::Column::State.is_in([WAITING, COPYING]))
		.filter(protect_file::Column::Id.gt(after))
		.order_by_asc(protect_file::Column::Id)
		.one(db)
		.await
}

/// Closes every file of a run without a result for the same reason. The temporary files stay on
/// record.
pub(super) async fn fail_rest(
	db: &DatabaseConnection,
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
		.exec(db)
		.await?;
	Ok(())
}

/// Files that a run left without a verified copy and that no other run took over or protected.
pub(super) async fn unprotected(db: &DatabaseConnection, run: Uuid) -> Result<Vec<Uuid>, DbErr> {
	Ok(protect_file::Entity::find()
		.filter(protect_file::Column::RunId.eq(run.to_string()))
		.filter(protect_file::Column::State.is_in([WAITING, COPYING, FAILED]))
		.order_by_asc(protect_file::Column::Id)
		.all(db)
		.await?
		.iter()
		.filter_map(|row| row.entry.parse().ok())
		.collect())
}

/// Saves the name of a temporary file. It has to be on record before the file exists, or a crash
/// would leave a file that nobody deletes.
pub(super) async fn copying(
	db: &DatabaseConnection,
	file: i64,
	partial: &Path,
) -> Result<(), DbErr> {
	protect_file::ActiveModel {
		id: Set(file),
		state: Set(COPYING.into()),
		partial: Set(Some(partial.to_string_lossy().into_owned())),
		..Default::default()
	}
	.update(db)
	.await?;
	Ok(())
}

/// Closes a file whose content is on two disks. `copy` is None when somebody else made the copy.
///
/// Other runs that gave up on the file stop offering it for a retry. One that still has to look at
/// it finds out by itself.
pub(super) async fn protected(
	db: &DatabaseConnection,
	file: i64,
	copy: Option<&Path>,
) -> Result<(), DbErr> {
	let row = protect_file::ActiveModel {
		id: Set(file),
		state: Set(PROTECTED.into()),
		partial: Set(None),
		copy: Set(copy.map(|copy| copy.to_string_lossy().into_owned())),
		..Default::default()
	}
	.update(db)
	.await?;
	db.execute_raw(Statement::from_sql_and_values(
		DbBackend::Sqlite,
		format!(
			"UPDATE protect_file SET state = ? WHERE entry = ? AND run_id <> ? \
			 AND (state = ? OR (state IN (?, ?) AND {}))",
			cannot_go_on()
		),
		[
			RETRIED.into(),
			row.entry.into(),
			row.run_id.into(),
			FAILED.into(),
			WAITING.into(),
			COPYING.into(),
		],
	))
	.await?;
	Ok(())
}

/// Closes a file that stays at risk, unless another run protected it meanwhile. A temporary file
/// that could not be deleted stays on record.
pub(super) async fn failed(
	db: &DatabaseConnection,
	file: i64,
	problem: ProtectProblem,
	detail: Option<String>,
) -> Result<(), DbErr> {
	protect_file::Entity::update_many()
		.filter(protect_file::Column::Id.eq(file))
		.filter(protect_file::Column::State.is_in([WAITING, COPYING]))
		.col_expr(protect_file::Column::State, Expr::value(FAILED))
		.col_expr(
			protect_file::Column::Problem,
			Expr::value(serde_json::to_string(&problem).ok()),
		)
		.col_expr(protect_file::Column::Detail, Expr::value(detail))
		.exec(db)
		.await?;
	Ok(())
}

/// Temporary files that no run deletes by itself anymore: their file was closed while the disk was
/// away, or the job was cancelled before it could clean up after a crash.
///
/// The files of a job that can continue are its own business. A job that is cancelled right now can
/// still write to one, so ask only while no copy is made.
pub(super) async fn leftovers(db: &DatabaseConnection) -> Result<Vec<(i64, String)>, DbErr> {
	let live = live_jobs(db).await?;
	let live_runs: HashSet<String> = protect_run::Entity::find()
		.filter(protect_run::Column::JobId.is_not_null())
		.all(db)
		.await?
		.into_iter()
		.filter(|run| run.job_id.as_ref().is_some_and(|job| live.contains(job)))
		.map(|run| run.id)
		.collect();
	let rows = protect_file::Entity::find()
		.filter(protect_file::Column::Partial.is_not_null())
		.all(db)
		.await?;
	Ok(rows
		.into_iter()
		.filter(|row| {
			let is_open = row.state == WAITING || row.state == COPYING;
			!(is_open && live_runs.contains(&row.run_id))
		})
		.filter_map(|row| Some((row.id, row.partial?)))
		.collect())
}

pub(super) async fn forget_partial(db: &DatabaseConnection, file: i64) -> Result<(), DbErr> {
	protect_file::Entity::update_many()
		.filter(protect_file::Column::Id.eq(file))
		.col_expr(protect_file::Column::Partial, Expr::value(None::<String>))
		.exec(db)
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

pub(super) async fn counts(db: &DatabaseConnection, run: &str) -> Result<Counts, DbErr> {
	#[derive(FromQueryResult)]
	struct Row {
		state: String,
		files: i64,
		bytes: i64,
	}
	let rows = Row::find_by_statement(Statement::from_sql_and_values(
		DbBackend::Sqlite,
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
	db: &DatabaseConnection,
	run: &str,
	limit: u64,
) -> Result<Vec<ProtectFailure>, DbErr> {
	Ok(protect_file::Entity::find()
		.filter(protect_file::Column::RunId.eq(run))
		.filter(protect_file::Column::State.eq(FAILED))
		.order_by_asc(protect_file::Column::Id)
		.limit(limit)
		.all(db)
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
	db: &DatabaseConnection,
	only: Option<Uuid>,
	limit: u64,
) -> Result<Vec<ProtectRun>, DbErr> {
	const FAILURES: u64 = 100;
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
		let counts = counts(db, &row.id).await?;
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
			failures: failures(db, &row.id, FAILURES).await?,
		});
	}
	Ok(runs)
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::infra::job::database::init_database;

	/// Runs and jobs in a job database of their own.
	struct Records {
		db: DatabaseConnection,
		_dir: tempfile::TempDir,
	}

	impl Records {
		async fn new() -> Self {
			let dir = tempfile::tempdir().unwrap();
			let db = init_database(&dir.path().join("jobs.db")).await.unwrap();
			Self { db, _dir: dir }
		}

		/// A run with a file for each entry, and a job with this status.
		async fn run(&self, entries: &[u128], status: Option<JobStatus>) -> Uuid {
			let files: Vec<PlannedFile> = entries
				.iter()
				.map(|entry| PlannedFile {
					file: Uuid::from_u128(*entry),
					source: "/photos/a.jpg".into(),
					place: "Photos/a.jpg".into(),
					content_hash: "hash".into(),
					size: 1,
					modified_ms: 0,
				})
				.collect();
			let run = create(&self.db, Path::new("/backup"), "disk-b", &files)
				.await
				.unwrap();
			if let Some(status) = status {
				let job = JobId::new();
				self.db
					.execute_raw(Statement::from_sql_and_values(
						DbBackend::Sqlite,
						"INSERT INTO jobs (id, name, state, status, priority, created_at) \
						 VALUES (?, 'redundancy_protect', x'', ?, 0, '2026-12-28T00:00:00Z')",
						[job.to_string().into(), status.to_string().into()],
					))
					.await
					.unwrap();
				set_job(&self.db, run, job).await.unwrap();
			}
			run
		}

		async fn first(&self, run: Uuid) -> protect_file::Model {
			protect_file::Entity::find()
				.filter(protect_file::Column::RunId.eq(run.to_string()))
				.one(&self.db)
				.await
				.unwrap()
				.unwrap()
		}

		/// Starts the copy of the first file of a run and returns the row.
		async fn copy(&self, run: Uuid, partial: &str) -> i64 {
			let row = self.first(run).await.id;
			copying(&self.db, row, Path::new(partial)).await.unwrap();
			row
		}

		async fn leftovers(&self) -> Vec<String> {
			let found = leftovers(&self.db).await.unwrap();
			found.into_iter().map(|(_, partial)| partial).collect()
		}

		async fn age(&self, run: Uuid, days: i64) {
			protect_run::Entity::update_many()
				.filter(protect_run::Column::Id.eq(run.to_string()))
				.col_expr(
					protect_run::Column::CreatedAt,
					Expr::value(Timestamp::now() - time::Duration::days(days)),
				)
				.exec(&self.db)
				.await
				.unwrap();
		}

		async fn is_on_record(&self, run: Uuid) -> bool {
			super::run(&self.db, run).await.unwrap().is_some()
		}
	}

	#[tokio::test]
	async fn a_cancelled_run_leaves_its_unfinished_copy_to_the_next_one() {
		let records = Records::new().await;
		// Paused after a crash: the job continues with this file and deletes it itself.
		let paused = records.run(&[1], Some(JobStatus::Paused)).await;
		records.copy(paused, "paused").await;
		let queued = records.run(&[2], Some(JobStatus::Queued)).await;
		records.copy(queued, "queued").await;
		assert_eq!(records.leftovers().await, [] as [String; 0]);

		// A cancel deletes the row of the job, or marks it.
		let marked = records.run(&[3], Some(JobStatus::Cancelled)).await;
		records.copy(marked, "marked").await;
		records
			.db
			.execute_unprepared("DELETE FROM jobs WHERE status = 'paused'")
			.await
			.unwrap();
		assert_eq!(records.leftovers().await, ["paused", "marked"]);
	}

	#[tokio::test]
	async fn a_closed_file_gives_its_unfinished_copy_away() {
		let records = Records::new().await;
		let run = records.run(&[1], Some(JobStatus::Running)).await;
		let row = records.copy(run, "left with the disk").await;
		failed(&records.db, row, ProtectProblem::TargetUnavailable, None)
			.await
			.unwrap();
		assert_eq!(records.leftovers().await, ["left with the disk"]);
		forget_partial(&records.db, row).await.unwrap();
		assert_eq!(records.leftovers().await, [] as [String; 0]);
	}

	#[tokio::test]
	async fn an_old_run_stays_on_record_while_something_needs_it() {
		let records = Records::new().await;
		let done = records.run(&[1], Some(JobStatus::Completed)).await;
		let paused = records.run(&[2], Some(JobStatus::Paused)).await;
		let away = records.run(&[3], Some(JobStatus::Failed)).await;
		let row = records.copy(away, "on a disk in a drawer").await;
		let recent = records.run(&[4], Some(JobStatus::Completed)).await;
		for run in [done, paused, away] {
			records.age(run, 31).await;
		}
		records.age(recent, 29).await;

		records.run(&[5], None).await;
		assert!(!records.is_on_record(done).await);
		assert!(records.is_on_record(paused).await, "its job can continue");
		assert!(records.is_on_record(away).await, "its disk can come back");
		assert!(records.is_on_record(recent).await);
		assert_eq!(records.leftovers().await, ["on a disk in a drawer"]);

		forget_partial(&records.db, row).await.unwrap();
		records.run(&[6], None).await;
		assert!(!records.is_on_record(away).await, "the file is deleted now");
	}

	#[tokio::test]
	async fn a_run_takes_files_over_only_when_its_job_starts() {
		let records = Records::new().await;
		let files = [Uuid::from_u128(1), Uuid::from_u128(2)];
		let first = records.run(&[1, 2], Some(JobStatus::Failed)).await;
		let left = async |run| unprotected(&records.db, run).await.unwrap();

		// The dispatch of the retry fails.
		let retry = records.run(&[1], None).await;
		discard(&records.db, retry).await.unwrap();
		assert!(!records.is_on_record(retry).await);
		assert_eq!(left(first).await, files, "the first run can be retried");

		let retry = records.run(&[1], Some(JobStatus::Running)).await;
		let later = records.run(&[1], Some(JobStatus::Queued)).await;
		take_over(&records.db, retry).await.unwrap();
		take_over(&records.db, retry).await.unwrap();
		assert_eq!(left(first).await, files[1..]);
		assert_eq!(left(retry).await, files[..1]);
		assert_eq!(left(later).await, files[..1], "a later run keeps its files");
	}

	/// The defect: a run that started took the files of one that was still working, and then it
	/// could be cancelled. The first run ended as completed without them.
	#[tokio::test]
	async fn only_a_run_that_cannot_go_on_gives_its_files_up() {
		let records = Records::new().await;
		let files = [Uuid::from_u128(1), Uuid::from_u128(2)];
		let left = async |run| unprotected(&records.db, run).await.unwrap();
		for status in LIVE {
			let first = records.run(&[1, 2], Some(status)).await;
			records.copy(first, "partial").await;
			let second = records.run(&[1, 2], Some(JobStatus::Running)).await;
			take_over(&records.db, second).await.unwrap();
			assert_eq!(left(first).await, files, "{status}");
			let counts = counts(&records.db, &first.to_string()).await.unwrap();
			assert_eq!((counts.waiting, counts.retried), (2, 0), "{status}");
			assert_eq!(records.leftovers().await, [] as [String; 0], "{status}");
			forget_partial(&records.db, records.first(first).await.id)
				.await
				.unwrap();
		}
		for status in [
			None,
			Some(JobStatus::Completed),
			Some(JobStatus::Failed),
			Some(JobStatus::Cancelled),
		] {
			let first = records.run(&[1, 2], status).await;
			let second = records.run(&[1], Some(JobStatus::Queued)).await;
			take_over(&records.db, second).await.unwrap();
			assert_eq!(left(first).await, files[1..], "{status:?}");
		}
	}

	/// A run has no job for a moment, and must not look like one that a crash left behind.
	#[tokio::test]
	async fn a_run_that_is_starting_keeps_its_files() {
		let records = Records::new().await;
		let starting = STARTING.lock().await;
		let first = records.run(&[1], None).await;
		let second = records.run(&[1], Some(JobStatus::Running)).await;
		let mut taking = std::pin::pin!(take_over(&records.db, second));
		let early = tokio::time::timeout(std::time::Duration::from_millis(300), &mut taking).await;
		assert!(early.is_err(), "it did not wait");
		assert_eq!(records.first(first).await.state, WAITING);
		drop(starting);
		taking.await.unwrap();
	}

	/// Runs that gave up on a file must not offer it for a retry when another one protected it.
	#[tokio::test]
	async fn a_protected_file_is_at_risk_in_no_other_run() {
		let records = Records::new().await;
		let left = async |run| unprotected(&records.db, run).await.unwrap();
		let files = [Uuid::from_u128(1), Uuid::from_u128(2)];
		let paused = records.run(&[1], Some(JobStatus::Paused)).await;
		let gave_up = records.run(&[1, 2], Some(JobStatus::Running)).await;
		let row = records.first(gave_up).await.id;
		failed(&records.db, row, ProtectProblem::WriteFailed, None)
			.await
			.unwrap();
		let run = records.run(&[1], Some(JobStatus::Running)).await;
		// It ended after the other run started, and before that one got to the file.
		let ended = records.run(&[1, 2], Some(JobStatus::Cancelled)).await;

		let row = records.first(run).await.id;
		protected(&records.db, row, None).await.unwrap();
		assert_eq!(left(run).await, [] as [Uuid; 0]);
		assert_eq!(left(gave_up).await, files[1..]);
		assert_eq!(left(ended).await, files[1..]);
		assert_eq!(
			left(paused).await,
			files[..1],
			"it finds the copy by itself"
		);
		assert_eq!(records.first(run).await.state, PROTECTED);

		// The paused run comes to the file later. A result does not change anymore.
		let row = records.first(paused).await.id;
		protected(&records.db, row, None).await.unwrap();
		assert_eq!(records.first(run).await.state, PROTECTED);
		assert_eq!(records.first(gave_up).await.state, RETRIED);
	}
}
