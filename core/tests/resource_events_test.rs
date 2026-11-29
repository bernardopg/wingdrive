//! Content indexing announces every indexed file through `ResourceChangedBatch`
//! events, which feed the explorer's normalized cache.
//!
//! The test indexes a generated folder tree, waits for the indexer to finish and
//! checks that each file was announced, that each announcement carries the entry's
//! UUID and that the job reported its start and completion once.

use std::{
	collections::{BTreeSet, HashMap},
	time::Duration,
};

use sea_orm::{ActiveModelTrait, ColumnTrait, EntityTrait, QueryFilter};
use tempfile::TempDir;
use uuid::Uuid;
use wing_core::{
	infra::{db::entities, event::Event},
	location::{create_location, IndexMode, LocationCreateArgs},
	Core,
};

const FOLDERS: usize = 3;
const FILES_PER_FOLDER: usize = 8;

#[tokio::test]
async fn content_indexing_announces_every_file() -> anyhow::Result<()> {
	let temp_dir = TempDir::new()?;
	// Locations live next to the data dir, not in it: the walk skips the daemon's own data.
	let core = Core::new(temp_dir.path().join("data"))
		.await
		.map_err(|e| anyhow::anyhow!("{e}"))?;
	let library = core
		.libraries
		.create_library("Resource Events", None, core.context.clone())
		.await?;

	let fixture = temp_dir.path().join("fixture");
	let mut expected = BTreeSet::new();
	for folder in 0..FOLDERS {
		let dir = fixture.join(format!("folder-{folder}"));
		tokio::fs::create_dir_all(&dir).await?;
		for file in 0..FILES_PER_FOLDER {
			let name = format!("note-{folder}-{file}");
			tokio::fs::write(dir.join(format!("{name}.txt")), format!("{folder}/{file}")).await?;
			expected.insert(name);
		}
	}

	let db = library.db();
	let device = core.device.to_device()?;
	let device_record = match entities::device::Entity::find()
		.filter(entities::device::Column::Uuid.eq(device.id))
		.one(db.conn())
		.await?
	{
		Some(existing) => existing,
		None => {
			let model: entities::device::ActiveModel = device.into();
			model.insert(db.conn()).await?
		}
	};

	let mut subscriber = core.events.subscribe();
	create_location(
		library.clone(),
		&core.events,
		LocationCreateArgs {
			path: fixture.clone(),
			name: Some("Fixture".to_string()),
			index_mode: IndexMode::Content,
		},
		device_record.id,
	)
	.await?;

	let mut announced: HashMap<String, Uuid> = HashMap::new();
	let mut jobs_started = 0;
	let mut jobs_completed = 0;
	let mut completed_files = None;
	tokio::time::timeout(Duration::from_secs(120), async {
		loop {
			match subscriber.recv().await? {
				Event::ResourceChangedBatch {
					resource_type,
					resources,
					..
				} if resource_type == "file" => {
					for file in resources.as_array().into_iter().flatten() {
						let name = file["name"].as_str().unwrap_or_default().to_string();
						let id: Uuid = serde_json::from_value(file["id"].clone())?;
						if let Some(previous) = announced.insert(name.clone(), id) {
							assert_eq!(previous, id, "{name} was announced with two ids");
						}
					}
				}
				Event::JobStarted { job_type, .. } if job_type == "indexer" => jobs_started += 1,
				// The location task emits IndexingCompleted after the job's own JobCompleted.
				Event::IndexingCompleted { total_files, .. } => {
					completed_files = Some(total_files);
					return anyhow::Ok(());
				}
				Event::JobCompleted { job_type, .. } if job_type == "indexer" => {
					jobs_completed += 1
				}
				Event::JobFailed { error, .. } => anyhow::bail!("indexing failed: {error}"),
				_ => {}
			}
		}
	})
	.await
	.map_err(|_| anyhow::anyhow!("indexing did not finish within 120s"))??;

	assert_eq!(jobs_started, 1);
	assert_eq!(jobs_completed, 1);
	assert_eq!(completed_files, Some((FOLDERS * FILES_PER_FOLDER) as u64));

	let announced_files: BTreeSet<String> = announced
		.keys()
		.filter(|name| name.starts_with("note-"))
		.cloned()
		.collect();
	assert_eq!(announced_files, expected, "every file is announced once");

	// The cache matches events to listings by id, so the id must be the entry's UUID.
	for (name, id) in announced
		.iter()
		.filter(|(name, _)| name.starts_with("note-"))
	{
		let entry = entities::entry::Entity::find()
			.filter(entities::entry::Column::Uuid.eq(*id))
			.one(db.conn())
			.await?
			.unwrap_or_else(|| panic!("announced id of {name} is not an entry"));
		assert_eq!(&entry.name, name);
		assert_eq!(entry.extension.as_deref(), Some("txt"));
	}

	core.shutdown().await.map_err(|e| anyhow::anyhow!("{e}"))?;
	Ok(())
}
