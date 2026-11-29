//! Content indexing runs its phases in a fixed order and leaves every file with a
//! content identity.
//!
//! The test indexes a generated tree large enough for each phase to report progress,
//! records the phase named by each `JobProgress` event and checks the order in which
//! phases first appear. After the job, every file entry must link to a content
//! identity and no entry may be duplicated.

use std::time::Duration;

use sea_orm::{ActiveModelTrait, ColumnTrait, EntityTrait, PaginatorTrait, QueryFilter};
use tempfile::TempDir;
use wing_core::{
	infra::{db::entities, event::Event},
	location::{create_location, IndexMode, LocationCreateArgs},
	Core,
};

const FOLDERS: usize = 20;
const FILES_PER_FOLDER: usize = 100;

/// Phases in the order the indexer reports them. Aggregation reports itself as
/// "Finalizing" before content identification, and the job ends with a last
/// "Finalizing" report once every phase is done.
const PHASE_ORDER: [&str; 5] = [
	"Discovery",
	"Processing",
	"Finalizing",
	"Content Identification",
	"Finalizing",
];

/// True when `seen` is `PHASE_ORDER` with some phases left out.
fn follows_phase_order(seen: &[String]) -> bool {
	let mut order = PHASE_ORDER.iter();
	seen.iter()
		.all(|phase| order.by_ref().any(|known| known == phase))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn phases_run_in_order_and_identify_every_file() -> anyhow::Result<()> {
	let temp_dir = TempDir::new()?;
	let core = Core::new(temp_dir.path().join("data"))
		.await
		.map_err(|e| anyhow::anyhow!("{e}"))?;
	let library = core
		.libraries
		.create_library("Phase Snapshot Test", None, core.context.clone())
		.await?;

	let fixture = temp_dir.path().join("fixture");
	for folder in 0..FOLDERS {
		let dir = fixture.join(format!("folder-{folder:02}"));
		tokio::fs::create_dir_all(&dir).await?;
		for file in 0..FILES_PER_FOLDER {
			let body = format!("folder {folder} file {file}\n").repeat(8);
			tokio::fs::write(dir.join(format!("file-{file:03}.txt")), body).await?;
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

	let mut phases_seen: Vec<String> = Vec::new();
	tokio::time::timeout(Duration::from_secs(180), async {
		loop {
			match subscriber.recv().await? {
				Event::JobProgress {
					job_type,
					generic_progress: Some(progress),
					..
				} if job_type == "indexer" => {
					let value = serde_json::to_value(&progress)?;
					if let Some(phase) = value["phase"].as_str() {
						if phases_seen.last().map(String::as_str) != Some(phase) {
							phases_seen.push(phase.to_string());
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
	.map_err(|_| anyhow::anyhow!("indexing did not finish within 180s"))??;

	// Progress is throttled, so a short phase can go unreported; the ones reported
	// must appear in order and never come back after a later phase started.
	assert!(
		follows_phase_order(&phases_seen),
		"phases out of order: {phases_seen:?}"
	);
	for phase in ["Processing", "Content Identification"] {
		assert!(
			phases_seen.iter().any(|seen| seen == phase),
			"{phase} reports no progress for {} files: {phases_seen:?}",
			FOLDERS * FILES_PER_FOLDER
		);
	}

	let files = entities::entry::Entity::find()
		.filter(entities::entry::Column::Kind.eq(0))
		.count(db.conn())
		.await?;
	assert_eq!(files, (FOLDERS * FILES_PER_FOLDER) as u64);
	let unidentified = entities::entry::Entity::find()
		.filter(entities::entry::Column::Kind.eq(0))
		.filter(entities::entry::Column::ContentId.is_null())
		.count(db.conn())
		.await?;
	assert_eq!(unidentified, 0, "files left without a content identity");
	let identities = entities::content_identity::Entity::find()
		.count(db.conn())
		.await?;
	assert_eq!(
		identities,
		(FOLDERS * FILES_PER_FOLDER) as u64,
		"each distinct file content gets one identity"
	);

	core.shutdown().await.map_err(|e| anyhow::anyhow!("{e}"))?;
	Ok(())
}
