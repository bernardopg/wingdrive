//! # Verified copy receipts
//!
//! The local jobs database holds the destination until verification. Only a
//! redacted terminal receipt enters the shared action history. Recovery reads
//! the destination once and never replays an approved overwrite.

use std::path::Path;

use sea_orm::{
	sea_query::Expr, ActiveModelTrait, ColumnTrait, DatabaseConnection, EntityTrait, QueryFilter,
	Set,
};
use uuid::Uuid;

use crate::{
	domain::addressing::WingPath,
	infra::{
		db::entities::audit_log,
		job::{
			context::JobContext,
			database::verified_copy as receipt,
			error::{JobError, JobResult},
			types::{JobId, JobStatus},
		},
		sync::ChangeType,
	},
	library::Library,
	ops::files::query::file_checksum::{checksum_local_file, remote_checksum},
};

const VERIFIED: &str = "verified";
const RECOVERED: &str = "recovered";

pub(super) async fn begin(
	ctx: &JobContext<'_>,
	index: usize,
	count: usize,
	source: &WingPath,
	target: &Path,
	replace: bool,
) -> JobResult<Option<receipt::Model>> {
	let library = ctx.library();
	let expected = if let Some(path) = source.as_local_path() {
		if !tokio::fs::symlink_metadata(path).await?.is_file() {
			return Ok(None);
		}
		checksum_local_file(path)
			.await
			.map_err(|_| JobError::execution("Cannot verify source"))?
	} else if let Some((slug, path)) = source.as_physical() {
		let peer = library
			.resolve_device_slug(slug)
			.ok_or_else(|| JobError::execution("Unknown source device"))?;
		match remote_checksum(library.core_context(), peer, path).await {
			Ok(checksum) => checksum,
			// A receipt is for one file. Those of a folder are checked as they arrive.
			Err(_) if super::peer::is_folder(library, peer, path).await => return Ok(None),
			Err(_) => return Err(JobError::execution("Cannot verify source device")),
		}
	} else {
		return Ok(None);
	};
	if expected.len() != 64 || !expected.bytes().all(|b| b.is_ascii_hexdigit()) {
		return Err(JobError::execution("Invalid source checksum"));
	}
	let path = target
		.to_str()
		.filter(|_| target.is_absolute())
		.ok_or_else(|| JobError::execution("Cannot journal this destination"))?;
	let revision = serde_json::to_vec(&(source, path, &expected, replace))
		.map_err(|_| JobError::execution("Cannot encode copy plan"))?;
	let record = receipt::ActiveModel {
		job_id: Set(ctx.id().to_string()),
		position: Set(index as i64),
		total: Set(count as i64),
		operation: Set(Uuid::new_v4().to_string()),
		actor: Set(library
			.core_context()
			.device_manager
			.device_id()
			.map_err(|_| JobError::execution("Missing device identity"))?
			.to_string()),
		revision: Set(blake3::hash(&revision).to_hex().to_string()),
		replace: Set(replace),
		approved_at: Set(crate::timestamp::Timestamp::now()),
		destination: Set(Some(path.to_owned())),
		expected: Set(expected),
		outcome: Set(None),
		finished_at: Set(None),
		published: Set(false),
	};
	Ok(Some(record.insert(library.jobs().database().conn()).await?))
}

async fn inspect(row: &receipt::Model, recovery: bool) -> &'static str {
	let Some(name) = &row.destination else {
		return "ambiguous";
	};
	let target = Path::new(name);
	if !target.is_absolute() {
		return "ambiguous";
	}
	match tokio::fs::symlink_metadata(target).await {
		Err(e) if e.kind() == std::io::ErrorKind::NotFound => return "missing",
		Ok(meta) if meta.is_file() => {}
		_ => return "ambiguous",
	}
	match checksum_local_file(target).await {
		Ok(hash) if hash == row.expected => {
			if recovery {
				RECOVERED
			} else {
				VERIFIED
			}
		}
		_ => "ambiguous",
	}
}

fn success(outcome: &str) -> bool {
	matches!(outcome, VERIFIED | RECOVERED)
}

async fn publish(library: &Library, row: &receipt::Model) -> JobResult {
	let outcome = row
		.outcome
		.as_deref()
		.ok_or_else(|| JobError::execution("Missing outcome"))?;
	let db = library.db().conn();
	let model = match audit_log::Entity::find().filter(audit_log::Column::Uuid.eq(&row.operation)).one(db).await? {
		Some(model) => model,
		None => audit_log::ActiveModel {
			uuid: Set(row.operation.clone()),
			action_type: Set("files.copy.verified".into()),
			actor_device_id: Set(row.actor.clone()),
			job_id: Set(Some(row.job_id.clone())),
			targets: Set(serde_json::json!({"revision":row.revision,"approval":if row.replace {"replace"} else {"create"}}).to_string()),
			created_at: Set(row.approved_at),
			completed_at: Set(row.finished_at),
			status: Set(if success(outcome) {audit_log::ActionStatus::Completed} else {audit_log::ActionStatus::Failed}),
			error_message: Set((!success(outcome)).then(|| outcome.to_owned())),
			result_payload: Set(Some(serde_json::json!({"outcome":outcome}).to_string())),
			version: Set(1),
			..Default::default()
		}.insert(db).await?,
	};
	library
		.sync_model(&model, ChangeType::Insert)
		.await
		.map_err(|_| JobError::execution("Cannot share copy receipt"))?;
	receipt::Entity::update_many()
		.filter(receipt::Column::Operation.eq(&row.operation))
		.col_expr(receipt::Column::Published, Expr::value(true))
		.exec(library.jobs().database().conn())
		.await?;
	Ok(())
}

pub(super) async fn settle(
	library: &Library,
	row: &receipt::Model,
	copied: bool,
	recovery: bool,
) -> JobResult<bool> {
	let db = library.jobs().database().conn();
	let outcome = if copied {
		inspect(row, recovery).await
	} else {
		"copy_failed"
	};
	let changed = receipt::Entity::update_many()
		.filter(receipt::Column::Operation.eq(&row.operation))
		.filter(receipt::Column::Outcome.is_null())
		.col_expr(receipt::Column::Outcome, Expr::value(outcome))
		.col_expr(
			receipt::Column::FinishedAt,
			Expr::value(crate::timestamp::Timestamp::now()),
		)
		.col_expr(receipt::Column::Destination, Expr::value(None::<String>))
		.exec(db)
		.await?;
	if changed.rows_affected != 1 {
		return Err(JobError::execution("Copy receipt already settled"));
	}
	let saved = receipt::Entity::find_by_id((row.job_id.clone(), row.position))
		.one(db)
		.await?
		.ok_or_else(|| JobError::execution("Missing copy receipt"))?;
	if let Err(e) = publish(library, &saved).await {
		tracing::warn!(operation = %row.operation, error = %e, "Copy receipt publication deferred");
	}
	Ok(success(outcome))
}

pub(crate) async fn recover(library: &Library) -> JobResult {
	let db = library.jobs().database().conn();
	for row in receipt::Entity::find()
		.filter(receipt::Column::Published.eq(false))
		.all(db)
		.await?
	{
		if row.outcome.is_none() {
			settle(library, &row, true, true).await?;
		} else if let Err(e) = publish(library, &row).await {
			tracing::warn!(operation = %row.operation, error = %e, "Copy receipt publication deferred");
		}
	}
	// Never expire unconfirmed work or receipts that still need publication.
	receipt::Entity::delete_many()
		.filter(receipt::Column::Published.eq(true))
		.filter(
			receipt::Column::FinishedAt
				.lt(crate::timestamp::Timestamp::now() - ::time::Duration::days(30)),
		)
		.exec(db)
		.await?;
	Ok(())
}

pub(crate) async fn interrupted(
	db: &DatabaseConnection,
	id: JobId,
) -> JobResult<Option<JobStatus>> {
	let rows = receipt::Entity::find()
		.filter(receipt::Column::JobId.eq(id.to_string()))
		.all(db)
		.await?;
	let Some(first) = rows.first() else {
		return Ok(None);
	};
	let complete = first.total == rows.len() as i64
		&& rows
			.iter()
			.all(|row| row.outcome.as_deref().is_some_and(success));
	Ok(Some(if complete {
		JobStatus::Completed
	} else {
		JobStatus::Failed
	}))
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::infra::job::database::init_database;

	#[tokio::test]
	async fn an_incomplete_batch_cannot_resume_an_approved_overwrite() -> JobResult {
		let root = tempfile::tempdir()?;
		let db = init_database(&root.path().join("jobs.db")).await?;
		let job = JobId::new();
		assert_eq!(interrupted(&db, job).await?, None);
		for position in 0..2 {
			receipt::ActiveModel {
				job_id: Set(job.to_string()),
				position: Set(position),
				total: Set(2),
				operation: Set(Uuid::new_v4().to_string()),
				actor: Set(Uuid::nil().to_string()),
				revision: Set("test".into()),
				replace: Set(true),
				approved_at: Set(crate::timestamp::Timestamp::now()),
				destination: Set(None),
				expected: Set("test".into()),
				outcome: Set(Some(RECOVERED.into())),
				finished_at: Set(Some(crate::timestamp::Timestamp::now())),
				published: Set(true),
			}
			.insert(&db)
			.await?;
			let expected = if position == 0 {
				JobStatus::Failed
			} else {
				JobStatus::Completed
			};
			assert_eq!(interrupted(&db, job).await?, Some(expected));
		}
		receipt::Entity::update_many()
			.filter(receipt::Column::Position.eq(1))
			.col_expr(receipt::Column::Outcome, Expr::value("ambiguous"))
			.exec(&db)
			.await?;
		assert_eq!(interrupted(&db, job).await?, Some(JobStatus::Failed));
		Ok(())
	}
}
