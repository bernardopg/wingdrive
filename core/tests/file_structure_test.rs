//! The file resources that content indexing emits must match what a directory
//! listing returns for the same files, or the explorer's normalized cache keeps two
//! copies of a file.
//!
//! The test indexes three files in Content mode, keeps the last announcement of each
//! one and compares it with the entry row and with the listing of the folder.

use std::{collections::HashMap, time::Duration};

use sea_orm::{ActiveModelTrait, ColumnTrait, EntityTrait, QueryFilter};
use serde_json::Value;
use tempfile::TempDir;
use uuid::Uuid;
use wing_core::{
	domain::WingPath,
	infra::{api::SessionContext, db::entities, event::Event, query::LibraryQuery},
	location::{create_location, IndexMode, LocationCreateArgs},
	ops::files::query::directory_listing::{
		DirectoryListingInput, DirectoryListingQuery, DirectorySortBy,
	},
	Core,
};

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn announced_files_match_entries_and_listing() -> anyhow::Result<()> {
	let temp_dir = TempDir::new()?;
	// Locations live next to the data dir, not in it: the walk skips the daemon's own data.
	let core = Core::new(temp_dir.path().join("data"))
		.await
		.map_err(|e| anyhow::anyhow!("{e}"))?;
	let library = core
		.libraries
		.create_library("Phase Test", None, core.context.clone())
		.await?;

	let test_dir = temp_dir.path().join("test");
	tokio::fs::create_dir_all(&test_dir).await?;
	for i in 1..=3 {
		tokio::fs::write(
			test_dir.join(format!("file{i}.txt")),
			format!("Content {i}"),
		)
		.await?;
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
			let model: entities::device::ActiveModel = device.clone().into();
			model.insert(db.conn()).await?
		}
	};

	let mut subscriber = core.events.subscribe();
	create_location(
		library.clone(),
		&core.events,
		LocationCreateArgs {
			path: test_dir.clone(),
			name: Some("Test".to_string()),
			index_mode: IndexMode::Content,
		},
		device_record.id,
	)
	.await?;

	// Later batches carry more of the file (content identity after hashing), so keep the last.
	let mut last_seen: HashMap<String, Value> = HashMap::new();
	tokio::time::timeout(Duration::from_secs(60), async {
		loop {
			match subscriber.recv().await? {
				Event::ResourceChangedBatch {
					resource_type,
					resources,
					..
				} if resource_type == "file" => {
					for file in resources.as_array().into_iter().flatten() {
						if let Some(name) = file["name"].as_str() {
							last_seen.insert(name.to_string(), file.clone());
						}
					}
				}
				Event::JobCompleted { job_type, .. } if job_type == "indexer" => {
					return anyhow::Ok(());
				}
				Event::JobFailed { error, .. } => anyhow::bail!("indexing failed: {error}"),
				_ => {}
			}
		}
	})
	.await
	.map_err(|_| anyhow::anyhow!("indexing did not finish within 60s"))??;

	let session =
		SessionContext::device_session(device.id, device.name.clone()).with_library(library.id());
	let listing = DirectoryListingQuery::from_input(DirectoryListingInput {
		path: WingPath::Physical {
			device_slug: device.slug.clone(),
			path: test_dir.clone(),
		},
		folders_first: Some(false),
		limit: None,
		include_hidden: Some(false),
		sort_by: DirectorySortBy::Name,
		sort_direction: None,
	})
	.map_err(anyhow::Error::msg)?
	.execute(core.context.clone(), session)
	.await?;
	let listed: Vec<&str> = listing.files.iter().map(|f| f.name.as_str()).collect();
	assert_eq!(listed, ["file1", "file2", "file3"]);

	for listed in &listing.files {
		let announced = last_seen
			.get(&listed.name)
			.unwrap_or_else(|| panic!("{} was never announced", listed.name));
		let id: Uuid = serde_json::from_value(announced["id"].clone())?;
		assert_eq!(
			id, listed.id,
			"{}: event and listing ids differ",
			listed.name
		);

		let entry = entities::entry::Entity::find()
			.filter(entities::entry::Column::Uuid.eq(id))
			.one(db.conn())
			.await?
			.unwrap_or_else(|| panic!("{} has no entry", listed.name));
		let content_id = entry
			.content_id
			.unwrap_or_else(|| panic!("{} has no content identity after Content mode", entry.name));
		let content = entities::content_identity::Entity::find_by_id(content_id)
			.one(db.conn())
			.await?
			.expect("content identity row");

		let identity = &announced["content_identity"];
		assert!(
			identity.is_object(),
			"{}: last announcement has no content identity: {announced}",
			listed.name
		);
		assert_eq!(
			identity["content_hash"],
			Value::from(content.content_hash.clone())
		);
		let listed_identity = listed
			.content_identity
			.as_ref()
			.expect("listing carries the content identity");
		assert_eq!(listed_identity.content_hash, content.content_hash);
		assert_eq!(announced["size"], Value::from(listed.size));
	}

	core.shutdown().await.map_err(|e| anyhow::anyhow!("{e}"))?;
	Ok(())
}
