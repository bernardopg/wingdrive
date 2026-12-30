//! Targeted job lifecycle coverage: cancel, terminal persistence, and the end of old rows.

use ::time::Duration as SignedDuration;
use sea_orm::{ActiveModelTrait, ColumnTrait, EntityTrait, QueryFilter, Set};
use std::time::Duration;
use tempfile::TempDir;
use tokio::time::sleep;
use wing_core::{
	infra::db::entities,
	infra::job::{
		database::{init_database, jobs, JobDb},
		types::{JobId, JobStatus},
	},
	location::{create_location, IndexMode, LocationCreateArgs},
	Core,
};

async fn create_core_with_indexing_job() -> Result<
	(
		TempDir,
		Core,
		std::sync::Arc<wing_core::library::Library>,
		JobId,
	),
	Box<dyn std::error::Error + Send + Sync>,
> {
	let temp_dir = TempDir::new()?;
	let core_dir = temp_dir.path().join("core");
	tokio::fs::create_dir_all(&core_dir).await?;
	let core = Core::new(core_dir).await?;

	let library = core
		.libraries
		.create_library("Job Lifecycle Library", None, core.context.clone())
		.await?;

	let test_location_dir = temp_dir.path().join("location");
	tokio::fs::create_dir_all(&test_location_dir).await?;
	for i in 0..1200 {
		let file_path = test_location_dir.join(format!("file_{i}.txt"));
		tokio::fs::write(&file_path, format!("content {i}")).await?;
		if i % 200 == 0 {
			let subdir = test_location_dir.join(format!("subdir_{i}"));
			tokio::fs::create_dir_all(&subdir).await?;
			for j in 0..60 {
				tokio::fs::write(subdir.join(format!("sub_{j}.txt")), format!("{i}-{j}")).await?;
			}
		}
	}

	let device = core.device.to_device()?;
	let device_record = entities::device::Entity::find()
		.filter(entities::device::Column::Uuid.eq(device.id))
		.one(library.db().conn())
		.await?
		.ok_or("device record missing")?;

	create_location(
		library.clone(),
		&core.events,
		LocationCreateArgs {
			path: test_location_dir,
			name: Some("Lifecycle Location".to_string()),
			index_mode: IndexMode::Deep,
		},
		device_record.id,
	)
	.await?;

	let job_manager = library.jobs();
	let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
	let job_id = loop {
		let running = job_manager.list_jobs(Some(JobStatus::Running)).await?;
		if let Some(job) = running.first() {
			break JobId(job.id);
		}
		if tokio::time::Instant::now() > deadline {
			return Err("indexing job did not start".into());
		}
		sleep(Duration::from_millis(50)).await;
	};

	Ok((temp_dir, core, library, job_id))
}

// `cancel_job` deletes the job row on purpose: a cancelled job cannot resume, so
// nothing is kept to restart it. The handle still reports the terminal state.
#[tokio::test]
async fn cancel_running_job_reports_cancelled_and_removes_its_row(
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
	let (_temp_dir, core, library, job_id) = create_core_with_indexing_job().await?;
	let manager = library.jobs();
	let handle = manager
		.get_job(job_id)
		.await
		.ok_or("running job has no handle")?;
	let jobs_db = JobDb::new(init_database(&library.path().join("jobs.db")).await?);
	assert!(
		jobs_db.get_job(job_id).await?.is_some(),
		"running job has no row"
	);

	manager.cancel_job(job_id).await?;

	assert_eq!(handle.status(), JobStatus::Cancelled);
	assert!(
		jobs_db.get_job(job_id).await?.is_none(),
		"cancelled job row survived"
	);
	let running = manager.list_jobs(Some(JobStatus::Running)).await?;
	assert!(running.iter().all(|job| job.id != job_id.0));
	assert!(manager.get_job_info(job_id.0).await?.is_none());

	let err = manager
		.cancel_job(job_id)
		.await
		.expect_err("a second cancel has nothing to cancel");
	assert!(err.to_string().contains("not found"), "{err}");

	core.shutdown().await?;
	Ok(())
}

/// The list of jobs keeps what a person may still look for, and no state that nobody can use.
#[tokio::test]
async fn finished_jobs_are_forgotten_after_a_month_except_the_newest(
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
	let temp_dir = TempDir::new()?;
	let db = JobDb::new(init_database(&temp_dir.path().join("jobs.db")).await?);
	let now = wing_core::timestamp::Timestamp::now();
	let insert = async |name: &str, status: JobStatus, age: SignedDuration| {
		let ended = status.is_terminal().then_some(now - age);
		jobs::ActiveModel {
			id: Set(JobId::new().to_string()),
			name: Set(name.to_string()),
			state: Set(vec![7; 1000]),
			status: Set(status.to_string()),
			priority: Set(0),
			created_at: Set(now - age),
			completed_at: Set(ended),
			..Default::default()
		}
		.insert(db.conn())
		.await
	};
	let rows = async || -> Result<Vec<(String, usize)>, sea_orm::DbErr> {
		let mut rows: Vec<_> = jobs::Entity::find()
			.all(db.conn())
			.await?
			.into_iter()
			.map(|row| (row.name, row.state.len()))
			.collect();
		rows.sort();
		Ok(rows)
	};

	// So few that all of them stay, however old they are. The files of a copy can be looked at
	// as long as the copy is in the list.
	insert("file_copy", JobStatus::Completed, SignedDuration::days(900)).await?;
	insert("old failure", JobStatus::Failed, SignedDuration::days(31)).await?;
	insert(
		"waits since May",
		JobStatus::Paused,
		SignedDuration::days(200),
	)
	.await?;
	assert_eq!(db.prune_finished(now).await?, 0);
	let kept = [
		("file_copy", 1000),
		("old failure", 0),
		("waits since May", 1000),
	];
	let kept = kept.map(|(name, state)| (name.to_string(), state));
	assert_eq!(rows().await?, kept);

	// 100 newer ones take their places. A job that can go on is never forgotten.
	for _ in 0..99 {
		insert("this month", JobStatus::Completed, SignedDuration::days(29)).await?;
	}
	assert_eq!(db.prune_finished(now).await?, 1);
	let names = |rows: Vec<(String, usize)>| {
		let mut names: Vec<_> = rows.into_iter().map(|(name, _)| name).collect();
		names.dedup();
		names
	};
	assert_eq!(
		names(rows().await?),
		["old failure", "this month", "waits since May"]
	);
	insert("this month", JobStatus::Completed, SignedDuration::days(1)).await?;
	assert_eq!(db.prune_finished(now).await?, 1);
	assert_eq!(names(rows().await?), ["this month", "waits since May"]);
	assert_eq!(rows().await?.len(), 101);
	Ok(())
}

#[tokio::test]
async fn terminal_job_rejects_resume_and_reports_info(
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
	let temp_dir = TempDir::new()?;
	let core_dir = temp_dir.path().join("core");
	tokio::fs::create_dir_all(&core_dir).await?;
	let core = Core::new(core_dir).await?;
	let library = core.libraries.list().await[0].clone();
	let manager = library.jobs();

	let id = JobId::new();
	let db = manager.database();
	wing_core::infra::job::database::jobs::ActiveModel {
		id: Set(id.to_string()),
		name: Set("file_copy".to_string()),
		state: Set(Vec::new()),
		status: Set(JobStatus::Completed.to_string()),
		priority: Set(0),
		created_at: Set(wing_core::timestamp::Timestamp::now()),
		completed_at: Set(Some(wing_core::timestamp::Timestamp::now())),
		..Default::default()
	}
	.insert(db.conn())
	.await?;

	let info = manager.get_job_info(id.0).await?.expect("job info");
	assert_eq!(info.status, JobStatus::Completed);
	let err = manager
		.resume_job(id)
		.await
		.expect_err("terminal resume should fail");
	assert!(
		err.to_string().to_lowercase().contains("completed"),
		"{err}"
	);

	core.shutdown().await?;
	Ok(())
}
