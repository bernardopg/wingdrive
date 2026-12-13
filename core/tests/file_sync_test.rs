//! File Sync Integration Test
//!
//! This test validates the file sync feature end-to-end:
//! 1. Create a library with test data
//! 2. Set up source and target directories with files
//! 3. Index both directories as entries
//! 4. Create a sync conduit between them
//! 5. Trigger a sync operation
//! 6. Verify files were synchronized correctly
//!
//! ## Running Tests
//!
//! ```bash
//! cargo test -p wing-core --test file_sync_test -- --test-threads=1
//! ```

use sea_orm::{ActiveModelTrait, Set};
use std::sync::Arc;
use tempfile::TempDir;
use tokio::fs;
use uuid::Uuid;
use wing_core::{
	infra::db::entities::{entry, sync_conduit},
	Core,
};

/// Helper to create test files with content
#[allow(dead_code)]
async fn create_test_file(path: &std::path::Path, content: &str) -> anyhow::Result<()> {
	if let Some(parent) = path.parent() {
		fs::create_dir_all(parent).await?;
	}
	fs::write(path, content).await?;
	Ok(())
}

/// Test setup with a core and library
struct FileSyncTestSetup {
	_temp_dir: TempDir,
	// Held so the core and its services stay alive for the test.
	_core: Core,
	library: Arc<wing_core::library::Library>,
}

impl FileSyncTestSetup {
	/// Create a new test setup
	async fn new() -> anyhow::Result<Self> {
		let _ = tracing_subscriber::fmt()
			.with_env_filter("wing_core=debug,file_sync_test=debug")
			.with_test_writer()
			.try_init();

		let temp_dir = TempDir::new()?;

		let config = wing_core::config::AppConfig {
			version: 3,
			data_dir: temp_dir.path().to_path_buf(),
			log_level: "info".to_string(),
			telemetry_enabled: false,
			preferences: wing_core::config::Preferences::default(),
			job_logging: wing_core::config::JobLoggingConfig::default(),
			services: wing_core::config::ServiceConfig {
				networking_enabled: false,
				volume_monitoring_enabled: false,
				fs_watcher_enabled: false,
				recovery_enabled: false,
				statistics_listener_enabled: false,
				auto_mount_removable: false,
			},
			logging: wing_core::config::LoggingConfig::default(),
			proxy_pairing: wing_core::config::ProxyPairingConfig::default(),
			wingbot: wing_core::config::WingbotConfig::default(),
			wingdrop: Default::default(),
			adapter_updates: Default::default(),
		};
		config.save()?;

		let core = Core::new(temp_dir.path().to_path_buf())
			.await
			.map_err(|e| anyhow::anyhow!("{}", e))?;

		let library = core
			.libraries
			.create_library("File Sync Test Library", None, core.context.clone())
			.await?;

		// Initialize file sync service
		library.init_file_sync_service()?;

		Ok(Self {
			_temp_dir: temp_dir,
			_core: core,
			library,
		})
	}

	/// Create a test entry in the database
	async fn create_entry(
		&self,
		name: &str,
		kind: i32,
		parent_id: Option<i32>,
		size: i64,
	) -> anyhow::Result<entry::Model> {
		let now = chrono::Utc::now();

		let entry = entry::ActiveModel {
			uuid: Set(Some(Uuid::new_v4())),
			name: Set(name.to_string()),
			kind: Set(kind),
			extension: Set(None),
			metadata_id: Set(None),
			content_id: Set(None),
			size: Set(size),
			aggregate_size: Set(size),
			child_count: Set(0),
			file_count: Set(if kind == 0 { 1 } else { 0 }),
			created_at: Set(now),
			modified_at: Set(now),
			accessed_at: Set(None),
			indexed_at: Set(Some(now)),
			permissions: Set(None),
			inode: Set(None),
			parent_id: Set(parent_id),
			..Default::default()
		};

		let db = self.library.db().conn();
		let entry = entry.insert(db).await?;
		if kind == 0 {
			use wing_core::ops::indexing::path_resolver::PathResolver;
			let parent = match parent_id {
				Some(id) => PathResolver::get_full_path(db, id).await?,
				None => self._temp_dir.path().to_path_buf(),
			};
			fs::write(parent.join(name), vec![b'x'; size as usize]).await?;
		}
		if kind == 1 {
			use wing_core::infra::db::entities::directory_paths;
			use wing_core::ops::indexing::path_resolver::PathResolver;
			let parent = match parent_id {
				Some(id) => PathResolver::get_full_path(db, id).await?,
				None => self._temp_dir.path().to_path_buf(),
			};
			let path = parent.join(name);
			fs::create_dir_all(&path).await?;
			directory_paths::ActiveModel {
				entry_id: Set(entry.id),
				path: Set(path.to_string_lossy().into_owned()),
			}
			.insert(db)
			.await?;
		}
		Ok(entry)
	}
}

#[tokio::test]
async fn test_file_sync_service_initialization() {
	let setup = FileSyncTestSetup::new().await.unwrap();

	// Verify file sync service was initialized
	assert!(setup.library.file_sync_service().is_some());

	println!("✓ File sync service initialized successfully");
}

#[tokio::test]
async fn test_conduit_creation() {
	let setup = FileSyncTestSetup::new().await.unwrap();

	// Create source and target directory entries
	let source_dir = setup.create_entry("source", 1, None, 0).await.unwrap();
	let target_dir = setup.create_entry("target", 1, None, 0).await.unwrap();

	// Get file sync service
	let file_sync = setup.library.file_sync_service().unwrap();
	let conduit_manager = file_sync.conduit_manager();

	// Create a sync conduit
	let conduit = conduit_manager
		.create_conduit(
			source_dir.id,
			target_dir.id,
			sync_conduit::SyncMode::Mirror,
			"manual".to_string(),
		)
		.await
		.unwrap();

	// Verify conduit was created
	assert_eq!(conduit.source_entry_id, source_dir.id);
	assert_eq!(conduit.target_entry_id, target_dir.id);
	assert_eq!(conduit.sync_mode, "mirror");
	assert!(conduit.enabled);
	assert_eq!(conduit.sync_generation, 0);
	assert_eq!(conduit.total_syncs, 0);

	println!("✓ Sync conduit created successfully");
	println!(
		"  Source: {} (ID: {})",
		source_dir.name, conduit.source_entry_id
	);
	println!(
		"  Target: {} (ID: {})",
		target_dir.name, conduit.target_entry_id
	);
	println!("  Mode: {}", conduit.sync_mode);
}

#[tokio::test]
async fn test_conduit_list() {
	let setup = FileSyncTestSetup::new().await.unwrap();

	// Create multiple directory entries
	let dir1 = setup.create_entry("dir1", 1, None, 0).await.unwrap();
	let dir2 = setup.create_entry("dir2", 1, None, 0).await.unwrap();
	let dir3 = setup.create_entry("dir3", 1, None, 0).await.unwrap();

	let file_sync = setup.library.file_sync_service().unwrap();
	let conduit_manager = file_sync.conduit_manager();

	// Create multiple conduits
	conduit_manager
		.create_conduit(
			dir1.id,
			dir2.id,
			sync_conduit::SyncMode::Mirror,
			"manual".to_string(),
		)
		.await
		.unwrap();

	conduit_manager
		.create_conduit(
			dir2.id,
			dir3.id,
			sync_conduit::SyncMode::Bidirectional,
			"interval:5m".to_string(),
		)
		.await
		.unwrap();

	// List all conduits
	let all_conduits = conduit_manager.list_all().await.unwrap();
	assert_eq!(all_conduits.len(), 2);

	// List enabled conduits
	let enabled_conduits = conduit_manager.list_enabled().await.unwrap();
	assert_eq!(enabled_conduits.len(), 2);

	println!("✓ Created and listed {} conduits", all_conduits.len());
	for conduit in &all_conduits {
		println!(
			"  Conduit {}: {} -> {} ({})",
			conduit.id, conduit.source_entry_id, conduit.target_entry_id, conduit.sync_mode
		);
	}
}

#[tokio::test]
async fn test_conduit_enable_disable() {
	let setup = FileSyncTestSetup::new().await.unwrap();

	let source = setup.create_entry("source", 1, None, 0).await.unwrap();
	let target = setup.create_entry("target", 1, None, 0).await.unwrap();

	let file_sync = setup.library.file_sync_service().unwrap();
	let conduit_manager = file_sync.conduit_manager();

	let conduit = conduit_manager
		.create_conduit(
			source.id,
			target.id,
			sync_conduit::SyncMode::Mirror,
			"manual".to_string(),
		)
		.await
		.unwrap();

	assert!(conduit.enabled);

	// Disable the conduit
	conduit_manager
		.set_enabled(conduit.id, false)
		.await
		.unwrap();

	let updated = conduit_manager.get_conduit(conduit.id).await.unwrap();
	assert!(!updated.enabled);

	// Re-enable
	conduit_manager.set_enabled(conduit.id, true).await.unwrap();

	let updated = conduit_manager.get_conduit(conduit.id).await.unwrap();
	assert!(updated.enabled);

	println!("✓ Conduit enable/disable working correctly");
}

#[tokio::test]
async fn test_mirror_sync_empty_to_empty() {
	let setup = FileSyncTestSetup::new().await.unwrap();

	// Create empty source and target directories
	let source = setup
		.create_entry("source_empty", 1, None, 0)
		.await
		.unwrap();
	let target = setup
		.create_entry("target_empty", 1, None, 0)
		.await
		.unwrap();

	let file_sync = setup.library.file_sync_service().unwrap();
	let conduit_manager = file_sync.conduit_manager();

	// Create sync conduit
	let conduit = conduit_manager
		.create_conduit(
			source.id,
			target.id,
			sync_conduit::SyncMode::Mirror,
			"manual".to_string(),
		)
		.await
		.unwrap();

	// Trigger sync
	let handle = file_sync.sync_now(conduit.id).await.unwrap();

	println!("✓ Mirror sync completed for empty directories");
	println!("  Generation: {}", handle.generation);
	println!(
		"  Copy jobs: {}",
		handle.source_to_target.copy_job_ids.len()
	);
	println!(
		"  Delete job: {:?}",
		handle.source_to_target.delete_job_id.is_some()
	);

	// Verify no jobs were created (nothing to sync)
	assert!(handle.source_to_target.copy_job_ids.is_empty());
	assert!(handle.source_to_target.delete_job_id.is_none());
}

#[tokio::test]
async fn test_mirror_sync_with_files() {
	let setup = FileSyncTestSetup::new().await.unwrap();

	// Create source directory with files
	let source = setup.create_entry("source_dir", 1, None, 0).await.unwrap();
	let _file1 = setup
		.create_entry("file1.txt", 0, Some(source.id), 100)
		.await
		.unwrap();
	let _file2 = setup
		.create_entry("file2.txt", 0, Some(source.id), 200)
		.await
		.unwrap();

	// Create empty target directory
	let target = setup.create_entry("target_dir", 1, None, 0).await.unwrap();

	let file_sync = setup.library.file_sync_service().unwrap();
	let conduit_manager = file_sync.conduit_manager();

	// Create sync conduit
	let conduit = conduit_manager
		.create_conduit(
			source.id,
			target.id,
			sync_conduit::SyncMode::Mirror,
			"manual".to_string(),
		)
		.await
		.unwrap();

	// Trigger sync
	let handle = file_sync.sync_now(conduit.id).await.unwrap();

	println!("✓ Mirror sync started with files");
	println!("  Source files: 2 (file1.txt, file2.txt)");
	println!("  Target files: 0");
	println!("  Generation: {}", handle.generation);
	println!(
		"  Copy jobs created: {}",
		handle.source_to_target.copy_job_ids.len()
	);

	// Verify copy job was created
	assert!(!handle.source_to_target.copy_job_ids.is_empty());

	// The monitor marks the generation complete once it stops tracking the sync
	let deadline = tokio::time::Instant::now() + tokio::time::Duration::from_secs(30);
	while file_sync.is_syncing(conduit.id).await {
		assert!(
			tokio::time::Instant::now() < deadline,
			"sync never finished"
		);
		tokio::time::sleep(tokio::time::Duration::from_millis(100)).await;
	}

	// The files landed in the target
	let target_dir = setup._temp_dir.path().join("target_dir");
	assert_eq!(
		fs::metadata(target_dir.join("file1.txt"))
			.await
			.unwrap()
			.len(),
		100
	);
	assert_eq!(
		fs::metadata(target_dir.join("file2.txt"))
			.await
			.unwrap()
			.len(),
		200
	);

	// Verify conduit state was updated
	let updated_conduit = conduit_manager.get_conduit(conduit.id).await.unwrap();
	assert_eq!(updated_conduit.last_sync_error, None);
	assert_eq!(updated_conduit.sync_generation, 1);
	assert_eq!(updated_conduit.total_syncs, 1);
	assert_eq!(updated_conduit.files_synced, 2);
	assert_eq!(updated_conduit.bytes_transferred, 300);

	println!("  Updated generation: {}", updated_conduit.sync_generation);
	println!("  Total syncs: {}", updated_conduit.total_syncs);
}

#[tokio::test]
async fn test_sync_resolver_calculates_operations() {
	let setup = FileSyncTestSetup::new().await.unwrap();

	// Create source with files
	let source = setup.create_entry("source", 1, None, 0).await.unwrap();
	let _file1 = setup
		.create_entry("common.txt", 0, Some(source.id), 100)
		.await
		.unwrap();
	let _file2 = setup
		.create_entry("source_only.txt", 0, Some(source.id), 200)
		.await
		.unwrap();

	// Create target with one file
	let target = setup.create_entry("target", 1, None, 0).await.unwrap();
	let _file3 = setup
		.create_entry("target_only.txt", 0, Some(target.id), 150)
		.await
		.unwrap();

	let file_sync = setup.library.file_sync_service().unwrap();
	let conduit_manager = file_sync.conduit_manager();

	let conduit = conduit_manager
		.create_conduit(
			source.id,
			target.id,
			sync_conduit::SyncMode::Mirror,
			"manual".to_string(),
		)
		.await
		.unwrap();

	// Calculate operations
	let handle = file_sync.sync_now(conduit.id).await.unwrap();

	println!("✓ Sync resolver calculated operations");
	println!("  Files in source: 2");
	println!("  Files in target: 1");
	println!("  Expected: Copy 2 files, Delete 1 file");
	println!(
		"  Copy jobs created: {}",
		handle.source_to_target.copy_job_ids.len()
	);

	// Copies start at once; the deletion waits for them
	assert!(!handle.source_to_target.copy_job_ids.is_empty());
	assert!(handle.source_to_target.delete_job_id.is_none());
	assert!(
		file_sync
			.wait_for_sync(conduit.id, std::time::Duration::from_secs(30))
			.await
	);

	let root = setup._temp_dir.path();
	assert!(root.join("target/common.txt").exists());
	assert!(root.join("target/source_only.txt").exists());
	assert!(!root.join("target/target_only.txt").exists());
	assert!(root.join("source/common.txt").exists());
}

#[tokio::test]
async fn test_cannot_sync_disabled_conduit() {
	let setup = FileSyncTestSetup::new().await.unwrap();

	let source = setup.create_entry("source", 1, None, 0).await.unwrap();
	let target = setup.create_entry("target", 1, None, 0).await.unwrap();

	let file_sync = setup.library.file_sync_service().unwrap();
	let conduit_manager = file_sync.conduit_manager();

	let conduit = conduit_manager
		.create_conduit(
			source.id,
			target.id,
			sync_conduit::SyncMode::Mirror,
			"manual".to_string(),
		)
		.await
		.unwrap();

	// Disable the conduit
	conduit_manager
		.set_enabled(conduit.id, false)
		.await
		.unwrap();

	// Try to sync - should fail
	let result = file_sync.sync_now(conduit.id).await;
	assert!(result.is_err());
	assert!(result.unwrap_err().to_string().contains("disabled"));

	println!("✓ Cannot sync disabled conduit (as expected)");
}

#[tokio::test]
async fn test_cannot_sync_same_conduit_twice() {
	let setup = FileSyncTestSetup::new().await.unwrap();

	let source = setup.create_entry("source", 1, None, 0).await.unwrap();
	let _file = setup
		.create_entry("file.txt", 0, Some(source.id), 100)
		.await
		.unwrap();
	let target = setup.create_entry("target", 1, None, 0).await.unwrap();

	let file_sync = setup.library.file_sync_service().unwrap();
	let conduit_manager = file_sync.conduit_manager();

	let conduit = conduit_manager
		.create_conduit(
			source.id,
			target.id,
			sync_conduit::SyncMode::Mirror,
			"manual".to_string(),
		)
		.await
		.unwrap();

	// Start two syncs at once: only one may run
	let (first, second) = tokio::join!(
		file_sync.sync_now(conduit.id),
		file_sync.sync_now(conduit.id)
	);
	let errors: Vec<String> = [first, second]
		.into_iter()
		.filter_map(|result| result.err().map(|e| e.to_string()))
		.collect();
	assert_eq!(errors.len(), 1, "exactly one sync starts: {errors:?}");
	assert!(errors[0].contains("in progress"));
	assert!(
		file_sync
			.wait_for_sync(conduit.id, std::time::Duration::from_secs(30))
			.await
	);

	println!("✓ Cannot start concurrent syncs for same conduit (as expected)");
}

#[tokio::test]
async fn test_generation_tracking() {
	let setup = FileSyncTestSetup::new().await.unwrap();

	let source = setup.create_entry("source", 1, None, 0).await.unwrap();
	let target = setup.create_entry("target", 1, None, 0).await.unwrap();

	let file_sync = setup.library.file_sync_service().unwrap();
	let conduit_manager = file_sync.conduit_manager();

	let conduit = conduit_manager
		.create_conduit(
			source.id,
			target.id,
			sync_conduit::SyncMode::Mirror,
			"manual".to_string(),
		)
		.await
		.unwrap();

	assert_eq!(conduit.sync_generation, 0);

	// First sync
	let _handle1 = file_sync.sync_now(conduit.id).await.unwrap();
	tokio::time::sleep(tokio::time::Duration::from_millis(150)).await;

	let conduit = conduit_manager.get_conduit(conduit.id).await.unwrap();
	assert_eq!(conduit.sync_generation, 1);

	// Second sync
	let _handle2 = file_sync.sync_now(conduit.id).await.unwrap();
	tokio::time::sleep(tokio::time::Duration::from_millis(150)).await;

	let conduit = conduit_manager.get_conduit(conduit.id).await.unwrap();
	assert_eq!(conduit.sync_generation, 2);

	println!("✓ Generation tracking working correctly");
	println!("  Generation increments on each sync: 0 -> 1 -> 2");
}

#[tokio::test]
async fn conduit_preview_keeps_identically_named_files_in_different_directories(
) -> anyhow::Result<()> {
	use wing_core::service::file_sync::resolver::SyncResolver;
	let setup = FileSyncTestSetup::new().await?;
	let source = setup.create_entry("source", 1, None, 0).await?;
	let target = setup.create_entry("target", 1, None, 0).await?;
	for directory in ["north", "south"] {
		// The folders exist on both sides, so the files are listed one by one.
		setup.create_entry(directory, 1, Some(target.id), 0).await?;
		let folder = setup.create_entry(directory, 1, Some(source.id), 0).await?;
		setup
			.create_entry("notes.txt", 0, Some(folder.id), 10)
			.await?;
	}
	let service = setup.library.file_sync_service().unwrap();
	let conduit = service
		.conduit_manager()
		.create_conduit(
			source.id,
			target.id,
			sync_conduit::SyncMode::Mirror,
			"manual".into(),
		)
		.await?;
	let resolver = SyncResolver::new(Arc::new(setup.library.db().conn().clone()));
	let plan = resolver.calculate_operations(&conduit).await?;
	for directory in ["north", "south"] {
		let relative = std::path::Path::new(directory).join("notes.txt");
		assert!(plan
			.source_to_target
			.to_copy
			.iter()
			.any(|file| file.relative_path == relative
				&& file.full_path == setup._temp_dir.path().join("source").join(&relative)));
	}
	Ok(())
}

#[tokio::test]
async fn conduit_settings_can_change_after_creation() -> anyhow::Result<()> {
	use wing_core::service::file_sync::conduit::ConduitUpdate;
	let setup = FileSyncTestSetup::new().await?;
	let source = setup.create_entry("source", 1, None, 0).await?;
	let target = setup.create_entry("target", 1, None, 0).await?;
	let manager = setup
		.library
		.file_sync_service()
		.unwrap()
		.conduit_manager()
		.clone();
	let conduit = manager
		.create_conduit(
			source.id,
			target.id,
			sync_conduit::SyncMode::Mirror,
			"manual".into(),
		)
		.await?;

	let updated = manager
		.update_conduit(
			conduit.id,
			ConduitUpdate {
				sync_mode: Some(sync_conduit::SyncMode::Bidirectional),
				schedule: Some("interval:15m".into()),
				use_index_rules: Some(false),
				parallel_transfers: Some(5),
				bandwidth_limit_mbps: Some(Some(20)),
			},
		)
		.await?;
	assert_eq!(updated.sync_mode, "bidirectional");
	assert_eq!(updated.schedule, "interval:15m");
	assert!(!updated.use_index_rules);
	assert_eq!(updated.parallel_transfers, 5);
	assert_eq!(updated.bandwidth_limit_mbps, Some(20));

	// Only what is named changes; Some(None) clears the limit.
	let cleared = manager
		.update_conduit(
			conduit.id,
			ConduitUpdate {
				bandwidth_limit_mbps: Some(None),
				..Default::default()
			},
		)
		.await?;
	assert_eq!(cleared.bandwidth_limit_mbps, None);
	assert_eq!(cleared.schedule, "interval:15m");

	for bad in [
		ConduitUpdate {
			schedule: Some("hourly".into()),
			..Default::default()
		},
		ConduitUpdate {
			parallel_transfers: Some(0),
			..Default::default()
		},
		ConduitUpdate {
			bandwidth_limit_mbps: Some(Some(0)),
			..Default::default()
		},
	] {
		assert!(manager.update_conduit(conduit.id, bad).await.is_err());
	}
	assert_eq!(manager.get_conduit(conduit.id).await?.parallel_transfers, 5);

	manager.delete_conduit(conduit.id).await?;
	assert!(manager.get_conduit(conduit.id).await.is_err());
	Ok(())
}
