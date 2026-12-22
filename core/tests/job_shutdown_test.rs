//! Test for job pausing during shutdown

use sea_orm::{ColumnTrait, EntityTrait, QueryFilter};
use std::time::Duration;
use tempfile::TempDir;
use tokio::time::sleep;
use wing_core::{
	infra::db::entities,
	infra::job::{
		database::{init_database, JobDb},
		types::{JobId, JobStatus},
	},
	location::{create_location, IndexMode, LocationCreateArgs},
	Core,
};

#[tokio::test]
async fn test_jobs_paused_on_shutdown() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
	// Setup test environment
	let temp_dir = TempDir::new()?;
	let core_dir = temp_dir.path().join("core");
	tokio::fs::create_dir_all(&core_dir).await?;

	let core = Core::new(core_dir).await?;

	// Create library
	let library = core
		.libraries
		.create_library("Test Shutdown Library", None, core.context.clone())
		.await?;

	// Create test location with many files to ensure job runs long enough
	let test_location_dir = temp_dir.path().join("test_location");
	tokio::fs::create_dir_all(&test_location_dir).await?;

	// Content identification hashes ~400 files/s in a debug build. 310 entries finished
	// within about a second, so the job could complete before shutdown and leave nothing
	// to pause; ~3000 keeps it running for several seconds.
	for i in 0..2000 {
		let file_path = test_location_dir.join(format!("test_file_{}.txt", i));
		tokio::fs::write(&file_path, format!("Test content {}", i)).await?;

		// Create some subdirectories with files
		if i % 200 == 0 {
			let subdir = test_location_dir.join(format!("subdir_{}", i));
			tokio::fs::create_dir_all(&subdir).await?;
			for j in 0..100 {
				let subfile = subdir.join(format!("subfile_{}.txt", j));
				tokio::fs::write(&subfile, format!("Subcontent {} {}", i, j)).await?;
			}
		}
	}

	// create_library already registers this device, so reuse that row; inserting it
	// again would violate the unique slug constraint.
	let device = core.device.to_device()?;
	let device_record = entities::device::Entity::find()
		.filter(entities::device::Column::Uuid.eq(device.id))
		.one(library.db().conn())
		.await?
		.ok_or("create_library should register the current device")?;

	// Create location to trigger indexing
	let location_args = LocationCreateArgs {
		path: test_location_dir.clone(),
		name: Some("Test Location".to_string()),
		index_mode: IndexMode::Deep,
	};

	create_location(
		library.clone(),
		&core.events,
		location_args,
		device_record.id,
	)
	.await?;

	// Wait for indexing to start
	sleep(Duration::from_millis(500)).await;

	// Verify we have running jobs
	let job_manager = library.jobs();
	let running_jobs = job_manager.list_jobs(Some(JobStatus::Running)).await?;
	assert!(
		!running_jobs.is_empty(),
		"Should have at least one running job"
	);

	let job_ids: Vec<JobId> = running_jobs.iter().map(|j| JobId(j.id)).collect();
	println!("Found {} running jobs before shutdown", job_ids.len());

	// Shutdown the core, which should pause all jobs
	println!("Shutting down core...");
	core.shutdown().await?;

	// Shutdown closes the library and its job database pool, so the live job manager
	// can no longer answer. Paused state only matters if it was persisted for resume,
	// so read it back from the library's jobs.db.
	let jobs_db = JobDb::new(init_database(&library.path().join("jobs.db")).await?);
	for job_id in &job_ids {
		let job = jobs_db
			.get_job(*job_id)
			.await?
			.ok_or_else(|| format!("Job {} missing from jobs.db", job_id.0))?;
		assert_eq!(
			job.status,
			JobStatus::Paused.to_string(),
			"Job {} should be persisted as paused after shutdown",
			job_id.0
		);
	}

	Ok(())
}

#[tokio::test]
async fn test_shutdown_with_no_running_jobs() -> Result<(), Box<dyn std::error::Error + Send + Sync>>
{
	// This test ensures shutdown works correctly when no jobs are running
	let temp_dir = TempDir::new()?;
	let core = Core::new(temp_dir.path().to_path_buf()).await?;

	let library = core
		.libraries
		.create_library("Empty Library", None, core.context.clone())
		.await?;

	// Verify no running jobs
	let job_manager = library.jobs();
	let running_jobs = job_manager.list_jobs(Some(JobStatus::Running)).await?;
	assert!(running_jobs.is_empty());

	// Shutdown should complete without errors
	core.shutdown().await?;
	println!("✓ Shutdown completed successfully with no running jobs");

	Ok(())
}

#[tokio::test]
async fn a_persisted_copy_can_be_resumed_by_id_and_records_completion(
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
	use sea_orm::{ActiveModelTrait, Set};
	use wing_core::{
		config::AppConfig,
		domain::WingPath,
		infra::job::{database::jobs, traits::SerializableJob},
		ops::files::copy::job::FileCopyJob,
	};

	let root = TempDir::new()?;
	let data_dir = root.path().join("data");
	let mut config = AppConfig::default_with_dir(data_dir.clone());
	config.services.networking_enabled = false;
	let core = Core::new_with_config(data_dir, Some(config), None).await?;
	let library = core.libraries.list().await[0].clone();
	let manager = library.jobs();
	let missing = JobId::new();
	assert!(manager.pause_job(missing).await.is_err());
	assert!(manager.resume_job(missing).await.is_err());
	assert!(manager.cancel_job(missing).await.is_err());
	assert!(manager.get_job_info(missing.0).await?.is_none());
	assert!(manager
		.dispatch_by_name("unknown-test-job", serde_json::json!({}))
		.await
		.is_err());

	let source = root.path().join("payload.txt");
	let destination = root.path().join("destination");
	tokio::fs::write(&source, b"resumed bytes").await?;
	tokio::fs::create_dir(&destination).await?;
	let job = FileCopyJob::from_paths(
		vec![WingPath::local(source)],
		WingPath::local(destination.clone()),
	);

	let id = JobId::new();
	let db = manager.database();
	jobs::ActiveModel {
		id: Set(id.to_string()),
		name: Set("file_copy".to_string()),
		state: Set(job.serialize_state()?),
		status: Set(JobStatus::Paused.to_string()),
		priority: Set(0),
		created_at: Set(wing_core::timestamp::Timestamp::now()),
		paused_at: Set(Some(wing_core::timestamp::Timestamp::now())),
		..Default::default()
	}
	.insert(db.conn())
	.await?;
	assert_eq!(
		manager.get_job_info(id.0).await?.unwrap().status,
		JobStatus::Paused
	);

	manager.resume_job(id).await?;
	let completed = tokio::time::timeout(Duration::from_secs(10), async {
		loop {
			let row = db.get_job(id).await?.expect("resumed copy history");
			if row.status == JobStatus::Completed.to_string()
				|| row.status == JobStatus::Failed.to_string()
			{
				return Ok::<_, wing_core::infra::job::error::JobError>(row);
			}
			sleep(Duration::from_millis(25)).await;
		}
	})
	.await??;
	assert_eq!(
		completed.status,
		JobStatus::Completed.to_string(),
		"{:?}",
		completed.error_message
	);
	assert_eq!(
		tokio::fs::read(destination.join("payload.txt")).await?,
		b"resumed bytes"
	);
	assert!(manager.resume_job(id).await.is_err());
	core.shutdown().await?;
	Ok(())
}

/// A copy resumed after an interruption skips the sources it finished before.
///
/// With overwrite on, copying a finished source again would replace the file the first
/// run wrote and leave an undo backup beside it; neither may happen.
#[tokio::test]
async fn a_resumed_copy_does_not_copy_finished_sources_again(
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
	use sea_orm::{ActiveModelTrait, Set};
	use wing_core::{
		config::AppConfig,
		domain::WingPath,
		infra::job::{database::jobs, traits::SerializableJob},
		ops::files::copy::job::{CopyOptions, FileCopyJob},
	};

	let root = TempDir::new()?;
	let data_dir = root.path().join("data");
	let mut config = AppConfig::default_with_dir(data_dir.clone());
	config.services.networking_enabled = false;
	let core = Core::new_with_config(data_dir, Some(config), None).await?;
	let library = core.libraries.list().await[0].clone();
	let manager = library.jobs();

	let destination = root.path().join("destination");
	tokio::fs::create_dir(&destination).await?;
	let first = root.path().join("first.txt");
	let second = root.path().join("second.txt");
	tokio::fs::write(&first, b"first source").await?;
	tokio::fs::write(&second, b"second source").await?;
	// The interrupted run copied the first source; the file has changed since.
	tokio::fs::write(destination.join("first.txt"), b"copied, then edited").await?;

	let mut job = FileCopyJob::from_paths(
		vec![WingPath::local(first), WingPath::local(second)],
		WingPath::local(destination.clone()),
	)
	.with_options(CopyOptions {
		overwrite: true,
		..Default::default()
	});
	job.completed_indices = vec![0];

	let id = JobId::new();
	let db = manager.database();
	jobs::ActiveModel {
		id: Set(id.to_string()),
		name: Set("file_copy".to_string()),
		state: Set(job.serialize_state()?),
		status: Set(JobStatus::Paused.to_string()),
		priority: Set(0),
		created_at: Set(wing_core::timestamp::Timestamp::now()),
		paused_at: Set(Some(wing_core::timestamp::Timestamp::now())),
		..Default::default()
	}
	.insert(db.conn())
	.await?;

	manager.resume_job(id).await?;
	let finished = tokio::time::timeout(Duration::from_secs(10), async {
		loop {
			let row = db.get_job(id).await?.expect("resumed copy history");
			if row.status == JobStatus::Completed.to_string()
				|| row.status == JobStatus::Failed.to_string()
			{
				return Ok::<_, wing_core::infra::job::error::JobError>(row);
			}
			sleep(Duration::from_millis(25)).await;
		}
	})
	.await??;
	assert_eq!(
		finished.status,
		JobStatus::Completed.to_string(),
		"{:?}",
		finished.error_message
	);

	assert_eq!(
		tokio::fs::read(destination.join("first.txt")).await?,
		b"copied, then edited",
		"the finished source was copied again"
	);
	assert_eq!(
		tokio::fs::read(destination.join("second.txt")).await?,
		b"second source"
	);
	let mut names = Vec::new();
	let mut entries = tokio::fs::read_dir(&destination).await?;
	while let Some(entry) = entries.next_entry().await? {
		names.push(entry.file_name().to_string_lossy().into_owned());
	}
	names.sort();
	assert_eq!(
		names,
		["first.txt", "second.txt"],
		"unexpected files: {names:?}"
	);
	core.shutdown().await?;
	Ok(())
}
