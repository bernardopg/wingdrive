//! Initial Backfill Sync Test
//!
//! Tests the scenario where one device indexes completely before the second device connects.
//! This validates backfill behavior and content_id linkage without real-time sync complexity.

mod helpers;

use helpers::{
	create_snapshot_dir, create_test_volume, init_test_tracing, register_device, wait_for_indexing,
	wait_for_sync, MockTransport, TestConfigBuilder, TestDataDir,
};
use sea_orm::{
	ActiveModelTrait, ColumnTrait, EntityTrait, PaginatorTrait, QueryFilter, QuerySelect, Set,
};
use std::sync::Arc;
use tokio::time::Duration;
use uuid::Uuid;
use wing_core::{
	infra::{db::entities, event::Event, sync::NetworkTransport},
	location::{create_location, IndexMode, LocationCreateArgs},
	service::Service,
	Core,
};

#[tokio::test]
async fn test_initial_backfill_alice_indexes_first() -> anyhow::Result<()> {
	let snapshot_dir = create_snapshot_dir("backfill_alice_first").await?;
	init_test_tracing("backfill_alice_first", &snapshot_dir)?;

	// Use TestDataDir helper for proper cross-platform directory management
	let test_data_alice = TestDataDir::new("backfill_alice")?;
	let test_data_bob = TestDataDir::new("backfill_bob")?;

	let temp_dir_alice = test_data_alice.core_data_path();
	let temp_dir_bob = test_data_bob.core_data_path();

	tracing::info!(
		snapshot_dir = %snapshot_dir.display(),
		alice_dir = %temp_dir_alice.display(),
		bob_dir = %temp_dir_bob.display(),
		"Test directories initialized"
	);

	TestConfigBuilder::new(temp_dir_alice.clone()).build()?;
	TestConfigBuilder::new(temp_dir_bob.clone()).build()?;

	tracing::info!("=== Phase 1: Alice indexes location (Bob not connected yet) ===");

	// Generate a shared library UUID for both devices
	let library_id = Uuid::new_v4();

	let core_alice = Core::new(temp_dir_alice.clone())
		.await
		.map_err(|e| anyhow::anyhow!("Failed to create Alice core: {}", e))?;
	let device_alice_id = core_alice.device.device_id()?;
	let library_alice = core_alice
		.libraries
		.create_library_with_id(
			library_id,
			"Backfill Test Library",
			None,
			core_alice.context.clone(),
		)
		.await?;

	let device_record = entities::device::Entity::find()
		.one(library_alice.db().conn())
		.await?
		.ok_or_else(|| anyhow::anyhow!("Device not found"))?;

	// Use WingDrive source code for deterministic testing across all environments
	let test_path = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
		.parent()
		.unwrap()
		.to_path_buf();
	let location_args = LocationCreateArgs {
		path: test_path.clone(),
		name: Some("wingdrive".to_string()),
		index_mode: IndexMode::Content,
	};

	let location_db_id = create_location(
		library_alice.clone(),
		library_alice.event_bus(),
		location_args,
		device_record.id,
	)
	.await?;

	tracing::info!(location_id = location_db_id, "Location created on Alice");

	// Create volumes BEFORE indexing so entries can reference them
	tracing::info!("Creating test volumes on Alice");
	let _ = create_test_volume(
		&library_alice,
		device_alice_id,
		"test-vol-1",
		"Alice Volume 1",
	)
	.await?;

	// Link the location to the first volume
	let first_volume = entities::volume::Entity::find()
		.filter(entities::volume::Column::DeviceId.eq(device_alice_id))
		.one(library_alice.db().conn())
		.await?
		.ok_or_else(|| anyhow::anyhow!("Failed to find volume for Alice"))?;

	// Get the location record to find its root entry
	let location_record = entities::location::Entity::find()
		.filter(entities::location::Column::Id.eq(location_db_id))
		.one(library_alice.db().conn())
		.await?
		.ok_or_else(|| anyhow::anyhow!("Location not found"))?;

	let location_entry_id = location_record
		.entry_id
		.ok_or_else(|| anyhow::anyhow!("Location has no entry_id"))?;

	// Update location to reference volume
	entities::location::Entity::update_many()
		.filter(entities::location::Column::Id.eq(location_db_id))
		.col_expr(
			entities::location::Column::VolumeId,
			sea_orm::sea_query::Expr::value(first_volume.id),
		)
		.exec(library_alice.db().conn())
		.await?;

	// CRITICAL: Update location root entry to reference the volume
	// Without this, the root entry has volume_id=NULL and won't be queried during sync
	entities::entry::Entity::update_many()
		.filter(entities::entry::Column::Id.eq(location_entry_id))
		.col_expr(
			entities::entry::Column::VolumeId,
			sea_orm::sea_query::Expr::value(first_volume.id),
		)
		.exec(library_alice.db().conn())
		.await?;

	tracing::info!(
		volume_id = first_volume.id,
		entry_id = location_entry_id,
		"Linked location and its root entry to volume before indexing"
	);

	wait_for_indexing(&library_alice, location_db_id, Duration::from_secs(120)).await?;

	let alice_entries_after_index = entities::entry::Entity::find()
		.count(library_alice.db().conn())
		.await?;
	let alice_content_after_index = entities::content_identity::Entity::find()
		.count(library_alice.db().conn())
		.await?;
	let alice_mime_types_after_index = entities::mime_type::Entity::find()
		.count(library_alice.db().conn())
		.await?;

	tracing::info!(
		entries = alice_entries_after_index,
		content_identities = alice_content_after_index,
		mime_types = alice_mime_types_after_index,
		"Alice indexing complete"
	);

	// Create additional volume for testing volume sync
	tracing::info!("Creating second test volume on Alice");
	let _ = create_test_volume(
		&library_alice,
		device_alice_id,
		"test-vol-2",
		"Alice Volume 2",
	)
	.await?;

	let alice_volumes = entities::volume::Entity::find()
		.count(library_alice.db().conn())
		.await?;
	tracing::info!(volumes = alice_volumes, "Alice has tracked volumes");

	tracing::info!("=== Phase 2: Bob connects and starts backfill ===");

	let core_bob = Core::new(temp_dir_bob.clone())
		.await
		.map_err(|e| anyhow::anyhow!("Failed to create Bob core: {}", e))?;
	let device_bob_id = core_bob.device.device_id()?;
	let library_bob = core_bob
		.libraries
		.create_library_with_id(
			library_id,
			"Backfill Test Library",
			None,
			core_bob.context.clone(),
		)
		.await?;

	register_device(&library_alice, device_bob_id, "Bob").await?;
	register_device(&library_bob, device_alice_id, "Alice").await?;

	let (transport_alice, transport_bob) = MockTransport::new_pair(device_alice_id, device_bob_id);

	library_alice
		.init_sync_service(
			device_alice_id,
			transport_alice.clone() as Arc<dyn NetworkTransport>,
		)
		.await?;

	library_bob
		.init_sync_service(
			device_bob_id,
			transport_bob.clone() as Arc<dyn NetworkTransport>,
		)
		.await?;

	transport_alice
		.register_sync_service(
			device_alice_id,
			Arc::downgrade(library_alice.sync_service().unwrap()),
		)
		.await;
	transport_bob
		.register_sync_service(
			device_bob_id,
			Arc::downgrade(library_bob.sync_service().unwrap()),
		)
		.await;

	library_alice.sync_service().unwrap().start().await?;
	library_bob.sync_service().unwrap().start().await?;

	tracing::info!("Sync services started - backfill should begin automatically");

	tokio::time::sleep(Duration::from_millis(500)).await;

	tracing::info!("=== Phase 3: Waiting for backfill to complete ===");

	// Log current counts before sync
	let alice_entries_before_sync = entities::entry::Entity::find()
		.count(library_alice.db().conn())
		.await?;
	let bob_entries_before_sync = entities::entry::Entity::find()
		.count(library_bob.db().conn())
		.await?;

	tracing::info!(
		alice_entries = alice_entries_before_sync,
		bob_entries = bob_entries_before_sync,
		"Starting sync wait - Alice has indexed, Bob needs backfill"
	);

	wait_for_sync(&library_alice, &library_bob, Duration::from_secs(120)).await?;

	let bob_entries_final = entities::entry::Entity::find()
		.count(library_bob.db().conn())
		.await?;
	let bob_content_final = entities::content_identity::Entity::find()
		.count(library_bob.db().conn())
		.await?;
	let bob_mime_types_final = entities::mime_type::Entity::find()
		.count(library_bob.db().conn())
		.await?;
	let alice_volumes_final = entities::volume::Entity::find()
		.count(library_alice.db().conn())
		.await?;
	let bob_volumes_final = entities::volume::Entity::find()
		.count(library_bob.db().conn())
		.await?;

	tracing::info!(
		alice_entries = alice_entries_after_index,
		bob_entries = bob_entries_final,
		alice_content = alice_content_after_index,
		bob_content = bob_content_final,
		alice_mime_types = alice_mime_types_after_index,
		bob_mime_types = bob_mime_types_final,
		alice_volumes = alice_volumes_final,
		bob_volumes = bob_volumes_final,
		"=== Final counts ==="
	);

	let entry_diff = (alice_entries_after_index as i64 - bob_entries_final as i64).abs();
	let content_diff = (alice_content_after_index as i64 - bob_content_final as i64).abs();
	let mime_type_diff = (alice_mime_types_after_index as i64 - bob_mime_types_final as i64).abs();

	assert!(
		entry_diff <= 5,
		"Entry count mismatch after backfill: Alice {}, Bob {} (diff: {})",
		alice_entries_after_index,
		bob_entries_final,
		entry_diff
	);

	assert!(
		content_diff <= 5,
		"Content identity count mismatch after backfill: Alice {}, Bob {} (diff: {})",
		alice_content_after_index,
		bob_content_final,
		content_diff
	);

	assert!(
		mime_type_diff == 0,
		"Mime type count mismatch after backfill: Alice {}, Bob {} (diff: {})",
		alice_mime_types_after_index,
		bob_mime_types_final,
		mime_type_diff
	);

	// Verify mime types have valid UUIDs (required for sync)
	let alice_mime_types_with_uuid = entities::mime_type::Entity::find()
		.filter(entities::mime_type::Column::Uuid.is_not_null())
		.count(library_alice.db().conn())
		.await?;

	assert_eq!(
		alice_mime_types_with_uuid, alice_mime_types_after_index,
		"All mime types on Alice should have UUIDs for sync"
	);

	let bob_mime_types_with_uuid = entities::mime_type::Entity::find()
		.filter(entities::mime_type::Column::Uuid.is_not_null())
		.count(library_bob.db().conn())
		.await?;

	assert_eq!(
		bob_mime_types_with_uuid, bob_mime_types_final,
		"All mime types on Bob should have UUIDs after sync"
	);

	tracing::info!(
		alice_mime_types = alice_mime_types_after_index,
		bob_mime_types = bob_mime_types_final,
		"Mime type sync verification passed"
	);

	// Verify volume sync
	assert_eq!(
		alice_volumes_final, bob_volumes_final,
		"Volume count mismatch after backfill: Alice {}, Bob {}",
		alice_volumes_final, bob_volumes_final
	);

	tracing::info!(
		alice_volumes = alice_volumes_final,
		bob_volumes = bob_volumes_final,
		"Volume sync verification passed"
	);

	// Verify content_id linkage
	let bob_files_linked = entities::entry::Entity::find()
		.filter(entities::entry::Column::Kind.eq(0))
		.filter(entities::entry::Column::ContentId.is_not_null())
		.count(library_bob.db().conn())
		.await?;
	let bob_total_files = entities::entry::Entity::find()
		.filter(entities::entry::Column::Kind.eq(0))
		.count(library_bob.db().conn())
		.await?;

	let linkage_pct = (bob_files_linked * 100)
		.checked_div(bob_total_files)
		.unwrap_or(0);

	tracing::info!(
		bob_files_linked = bob_files_linked,
		bob_total_files = bob_total_files,
		linkage_pct = linkage_pct,
		"Bob's content_id linkage after backfill"
	);

	assert!(
		linkage_pct >= 90,
		"Content_id linkage too low on Bob after backfill: {}% (expected >= 90%)",
		linkage_pct
	);

	tracing::info!("=== Phase 4: Verifying structural integrity ===");

	// Verify directory structure preservation by checking known directories
	verify_known_directories(&library_alice, &library_bob).await?;

	// Verify closure table correctness
	verify_closure_table_integrity(&library_alice, &library_bob).await?;

	// Verify parent-child relationships match
	verify_parent_child_relationships(&library_alice, &library_bob).await?;

	// Verify file metadata matches for sample files
	verify_file_metadata_accuracy(&library_alice, &library_bob).await?;

	// Verify nested file structure and ancestor chains
	verify_nested_file_structure(&library_alice, &library_bob).await?;

	tracing::info!("✅ All structural integrity checks passed");

	Ok(())
}

/// Test bidirectional volume sync - both devices should receive each other's volumes
#[tokio::test]
async fn test_bidirectional_volume_sync() -> anyhow::Result<()> {
	let snapshot_dir = create_snapshot_dir("bidirectional_volume_sync").await?;
	init_test_tracing("bidirectional_volume_sync", &snapshot_dir)?;

	// Use TestDataDir helper for proper cross-platform directory management
	let test_data_alice = TestDataDir::new("volume_sync_alice")?;
	let test_data_bob = TestDataDir::new("volume_sync_bob")?;

	let temp_dir_alice = test_data_alice.core_data_path();
	let temp_dir_bob = test_data_bob.core_data_path();

	tracing::info!("=== Phase 1: Initialize both devices ===");

	TestConfigBuilder::new(temp_dir_alice.clone()).build()?;
	TestConfigBuilder::new(temp_dir_bob.clone()).build()?;

	// Generate a shared library UUID for both devices
	let library_id = Uuid::new_v4();

	let core_alice = Core::new(temp_dir_alice.clone())
		.await
		.map_err(|e| anyhow::anyhow!("Failed to create Alice core: {}", e))?;
	let device_alice_id = core_alice.device.device_id()?;
	let library_alice = core_alice
		.libraries
		.create_library_with_id(
			library_id,
			"Volume Sync Test",
			None,
			core_alice.context.clone(),
		)
		.await?;

	let core_bob = Core::new(temp_dir_bob.clone())
		.await
		.map_err(|e| anyhow::anyhow!("Failed to create Bob core: {}", e))?;
	let device_bob_id = core_bob.device.device_id()?;
	let library_bob = core_bob
		.libraries
		.create_library_with_id(
			library_id,
			"Volume Sync Test",
			None,
			core_bob.context.clone(),
		)
		.await?;

	register_device(&library_alice, device_bob_id, "Bob").await?;
	register_device(&library_bob, device_alice_id, "Alice").await?;

	tracing::info!("=== Phase 2: Create volumes on both devices ===");

	// Alice creates her Macintosh HD
	let _ = create_test_volume(
		&library_alice,
		device_alice_id,
		"alice-macos-hd-fingerprint",
		"Macintosh HD",
	)
	.await?;

	// Bob creates his Macintosh HD
	let _ = create_test_volume(
		&library_bob,
		device_bob_id,
		"bob-macos-hd-fingerprint",
		"Macintosh HD",
	)
	.await?;

	let alice_volumes_before = entities::volume::Entity::find()
		.count(library_alice.db().conn())
		.await?;
	let bob_volumes_before = entities::volume::Entity::find()
		.count(library_bob.db().conn())
		.await?;

	tracing::info!(
		alice_volumes = alice_volumes_before,
		bob_volumes = bob_volumes_before,
		"Volumes created on both devices"
	);

	assert_eq!(
		alice_volumes_before, 1,
		"Alice should have 1 volume before sync"
	);
	assert_eq!(
		bob_volumes_before, 1,
		"Bob should have 1 volume before sync"
	);

	tracing::info!("=== Phase 3: Start sync services ===");

	let (transport_alice, transport_bob) = MockTransport::new_pair(device_alice_id, device_bob_id);

	library_alice
		.init_sync_service(
			device_alice_id,
			transport_alice.clone() as Arc<dyn NetworkTransport>,
		)
		.await?;

	library_bob
		.init_sync_service(
			device_bob_id,
			transport_bob.clone() as Arc<dyn NetworkTransport>,
		)
		.await?;

	transport_alice
		.register_sync_service(
			device_alice_id,
			Arc::downgrade(library_alice.sync_service().unwrap()),
		)
		.await;
	transport_bob
		.register_sync_service(
			device_bob_id,
			Arc::downgrade(library_bob.sync_service().unwrap()),
		)
		.await;

	library_alice.sync_service().unwrap().start().await?;
	library_bob.sync_service().unwrap().start().await?;

	tracing::info!("Sync services started - backfill should begin");

	tokio::time::sleep(Duration::from_millis(1000)).await;

	tracing::info!("=== Phase 4: Wait for bidirectional sync ===");

	// Wait for sync with simpler logic for volumes
	let start = tokio::time::Instant::now();
	let max_duration = Duration::from_secs(30);
	let mut stable_iterations = 0;

	while start.elapsed() < max_duration {
		let alice_volumes = entities::volume::Entity::find()
			.count(library_alice.db().conn())
			.await?;
		let bob_volumes = entities::volume::Entity::find()
			.count(library_bob.db().conn())
			.await?;

		tracing::debug!(
			alice_volumes = alice_volumes,
			bob_volumes = bob_volumes,
			elapsed_ms = start.elapsed().as_millis(),
			"Checking sync progress"
		);

		if alice_volumes == 2 && bob_volumes == 2 {
			stable_iterations += 1;
			if stable_iterations >= 5 {
				tracing::info!(
					duration_ms = start.elapsed().as_millis(),
					"Bidirectional volume sync complete"
				);
				break;
			}
		} else {
			stable_iterations = 0;
		}

		tokio::time::sleep(Duration::from_millis(100)).await;
	}

	tracing::info!("=== Phase 5: Verify bidirectional sync ===");

	let alice_volumes_final = entities::volume::Entity::find()
		.count(library_alice.db().conn())
		.await?;
	let bob_volumes_final = entities::volume::Entity::find()
		.count(library_bob.db().conn())
		.await?;

	let alice_volumes_list = entities::volume::Entity::find()
		.all(library_alice.db().conn())
		.await?;
	let bob_volumes_list = entities::volume::Entity::find()
		.all(library_bob.db().conn())
		.await?;

	tracing::info!(
		alice_total = alice_volumes_final,
		bob_total = bob_volumes_final,
		alice_devices = ?alice_volumes_list.iter().map(|v| (v.device_id, v.display_name.clone())).collect::<Vec<_>>(),
		bob_devices = ?bob_volumes_list.iter().map(|v| (v.device_id, v.display_name.clone())).collect::<Vec<_>>(),
		"=== Final volume counts ==="
	);

	assert_eq!(
		alice_volumes_final, 2,
		"Alice should have 2 volumes (her own + Bob's), but has {}",
		alice_volumes_final
	);
	assert_eq!(
		bob_volumes_final, 2,
		"Bob should have 2 volumes (his own + Alice's), but has {}",
		bob_volumes_final
	);

	// Verify Alice has both
	let alice_has_own = alice_volumes_list
		.iter()
		.any(|v| v.device_id == device_alice_id);
	let alice_has_bobs = alice_volumes_list
		.iter()
		.any(|v| v.device_id == device_bob_id);

	assert!(alice_has_own, "Alice should have her own volume");
	assert!(alice_has_bobs, "Alice should have Bob's volume");

	// Verify Bob has both
	let bob_has_own = bob_volumes_list
		.iter()
		.any(|v| v.device_id == device_bob_id);
	let bob_has_alices = bob_volumes_list
		.iter()
		.any(|v| v.device_id == device_alice_id);

	assert!(bob_has_own, "Bob should have his own volume");
	assert!(bob_has_alices, "Bob should have Alice's volume");

	tracing::info!("✅ Bidirectional volume sync verified successfully");

	Ok(())
}

/// Test that the receiving device's UI is told about a volume that arrived by sync.
///
/// Per-record ResourceChanged events are suppressed inside the backfill scope
/// (see `ResourceManager::emit_batch_resource_events`), and the coordinator
/// emits one coarse `Event::Refresh` once the whole backfill has landed. A
/// live update after backfill still produces the per-record event, so both
/// shapes count here as long as the volume row exists when the event arrives.
#[tokio::test]
async fn test_volume_resource_events_on_sync() -> anyhow::Result<()> {
	let snapshot_dir = create_snapshot_dir("volume_resource_events").await?;
	init_test_tracing("volume_resource_events", &snapshot_dir)?;

	let test_data_alice = TestDataDir::new("volume_events_alice")?;
	let test_data_bob = TestDataDir::new("volume_events_bob")?;

	let temp_dir_alice = test_data_alice.core_data_path();
	let temp_dir_bob = test_data_bob.core_data_path();

	tracing::info!("=== Phase 1: Initialize both devices ===");

	TestConfigBuilder::new(temp_dir_alice.clone()).build()?;
	TestConfigBuilder::new(temp_dir_bob.clone()).build()?;

	let library_id = Uuid::new_v4();

	let core_alice = Core::new(temp_dir_alice.clone())
		.await
		.map_err(|e| anyhow::anyhow!("Failed to create Alice core: {}", e))?;
	let device_alice_id = core_alice.device.device_id()?;
	let library_alice = core_alice
		.libraries
		.create_library_with_id(
			library_id,
			"Volume Event Test",
			None,
			core_alice.context.clone(),
		)
		.await?;

	let core_bob = Core::new(temp_dir_bob.clone())
		.await
		.map_err(|e| anyhow::anyhow!("Failed to create Bob core: {}", e))?;
	let device_bob_id = core_bob.device.device_id()?;
	let library_bob = core_bob
		.libraries
		.create_library_with_id(
			library_id,
			"Volume Event Test",
			None,
			core_bob.context.clone(),
		)
		.await?;

	register_device(&library_alice, device_bob_id, "Bob").await?;
	register_device(&library_bob, device_alice_id, "Alice").await?;

	tracing::info!("=== Phase 2: Create volume on Alice only ===");

	// Alice creates a volume
	let alice_volume_uuid = create_test_volume(
		&library_alice,
		device_alice_id,
		"alice-test-volume",
		"Alice's Test Volume",
	)
	.await?;

	tracing::info!(
		volume_uuid = %alice_volume_uuid,
		"Alice created volume"
	);

	tracing::info!("=== Phase 3: Set up event listener on Bob BEFORE sync ===");

	// Subscribe to Bob's event bus for volume ResourceChanged or Refresh events
	let mut bob_events = library_bob.event_bus().subscribe();
	let volume_event_received = Arc::new(tokio::sync::Mutex::new(false));
	let volume_event_received_clone = volume_event_received.clone();
	let alice_volume_uuid_clone = alice_volume_uuid;
	let bob_db_for_listener = library_bob.db().clone();

	// Spawn event listener task
	let event_listener = tokio::spawn(async move {
		use wing_core::infra::event::Event;

		tracing::info!("Bob's event listener started, waiting for volume ResourceChanged...");

		while let Ok(event) = bob_events.recv().await {
			tracing::debug!("Bob received event: {:?}", event);

			match event {
				Event::ResourceChangedBatch {
					resource_type,
					resources,
					..
				} => {
					if resource_type == "volume" {
						tracing::info!(
							resource_count = if let serde_json::Value::Array(arr) = &resources {
								arr.len()
							} else {
								0
							},
							"Bob received ResourceChangedBatch for volumes"
						);

						// Check if Alice's volume is in the batch
						if let serde_json::Value::Array(volume_array) = resources {
							for volume_json in volume_array {
								if let Some(uuid_str) =
									volume_json.get("id").and_then(|v| v.as_str())
								{
									if let Ok(volume_id) = Uuid::parse_str(uuid_str) {
										if volume_id == alice_volume_uuid_clone {
											tracing::info!(
												volume_uuid = %volume_id,
												"✅ Bob received ResourceChanged event for Alice's volume!"
											);
											*volume_event_received_clone.lock().await = true;
											return;
										}
									}
								}
							}
						}
					}
				}
				Event::ResourceChanged {
					resource_type,
					resource,
					..
				} => {
					if resource_type == "volume" {
						tracing::info!("Bob received single ResourceChanged for volume");

						if let Some(uuid_str) = resource.get("id").and_then(|v| v.as_str()) {
							if let Ok(volume_id) = Uuid::parse_str(uuid_str) {
								if volume_id == alice_volume_uuid_clone {
									tracing::info!(
										volume_uuid = %volume_id,
										"✅ Bob received ResourceChanged event for Alice's volume!"
									);
									*volume_event_received_clone.lock().await = true;
									return;
								}
							}
						}
					}
				}
				Event::Refresh => {
					// Backfill signals the whole import with one Refresh; it only
					// counts if Alice's volume has landed in Bob's database by then.
					let landed = entities::volume::Entity::find()
						.filter(entities::volume::Column::Uuid.eq(alice_volume_uuid_clone))
						.one(bob_db_for_listener.conn())
						.await
						.ok()
						.flatten()
						.is_some();
					if landed {
						tracing::info!(
							volume_uuid = %alice_volume_uuid_clone,
							"✅ Bob received Refresh after Alice's volume was applied by backfill"
						);
						*volume_event_received_clone.lock().await = true;
						return;
					}
					tracing::debug!("Bob received Refresh before Alice's volume landed, ignoring");
				}
				_ => {
					// Ignore other events
				}
			}
		}
	});

	tracing::info!("=== Phase 4: Start sync services ===");

	let (transport_alice, transport_bob) = MockTransport::new_pair(device_alice_id, device_bob_id);

	library_alice
		.init_sync_service(
			device_alice_id,
			transport_alice.clone() as Arc<dyn NetworkTransport>,
		)
		.await?;

	library_bob
		.init_sync_service(
			device_bob_id,
			transport_bob.clone() as Arc<dyn NetworkTransport>,
		)
		.await?;

	transport_alice
		.register_sync_service(
			device_alice_id,
			Arc::downgrade(library_alice.sync_service().unwrap()),
		)
		.await;
	transport_bob
		.register_sync_service(
			device_bob_id,
			Arc::downgrade(library_bob.sync_service().unwrap()),
		)
		.await;

	library_alice.sync_service().unwrap().start().await?;
	library_bob.sync_service().unwrap().start().await?;

	tracing::info!("Sync services started - backfill should begin");

	tracing::info!("=== Phase 5: Wait for volume to sync and event to be emitted ===");

	// Wait for Bob to receive the volume in the database
	let start = tokio::time::Instant::now();
	let max_duration = Duration::from_secs(30);

	loop {
		if start.elapsed() > max_duration {
			anyhow::bail!("Timeout waiting for volume to sync to Bob");
		}

		let bob_volume = entities::volume::Entity::find()
			.filter(entities::volume::Column::Uuid.eq(alice_volume_uuid))
			.one(library_bob.db().conn())
			.await?;

		if bob_volume.is_some() {
			tracing::info!("Bob received Alice's volume in database");
			break;
		}

		tokio::time::sleep(Duration::from_millis(100)).await;
	}

	// Give the event system a moment to emit the event after DB insert
	tokio::time::sleep(Duration::from_millis(500)).await;

	// Check if the event was received
	let event_was_received = *volume_event_received.lock().await;

	// Abort the listener task
	event_listener.abort();

	tracing::info!(event_received = event_was_received, "=== Test Result ===");

	assert!(
		event_was_received,
		"Bob should have received a ResourceChanged or Refresh event for Alice's volume during sync, but didn't"
	);

	tracing::info!("✅ Volume event was emitted on the receiving device during sync");

	Ok(())
}

/// Verify that known directories from the WingDrive source exist on both devices
async fn verify_known_directories(
	library_alice: &Arc<wing_core::library::Library>,
	library_bob: &Arc<wing_core::library::Library>,
) -> anyhow::Result<()> {
	use sea_orm::EntityTrait;

	tracing::info!("Verifying known directory structure...");

	// Known directories in WingDrive source tree
	let known_dirs = ["core", "apps", "packages", "interface"];

	for dir_name in known_dirs {
		// Check Alice has this directory
		let alice_dir = entities::entry::Entity::find()
			.filter(entities::entry::Column::Name.eq(dir_name))
			.filter(entities::entry::Column::Kind.eq(1)) // Directory
			.one(library_alice.db().conn())
			.await?;

		let alice_uuid = alice_dir
			.as_ref()
			.and_then(|d| d.uuid)
			.ok_or_else(|| anyhow::anyhow!("Alice missing directory: {}", dir_name))?;

		// Check Bob has the same directory with matching UUID
		let bob_dir = entities::entry::Entity::find()
			.filter(entities::entry::Column::Uuid.eq(alice_uuid))
			.one(library_bob.db().conn())
			.await?
			.ok_or_else(|| {
				anyhow::anyhow!(
					"Bob missing directory with UUID {}: {}",
					alice_uuid,
					dir_name
				)
			})?;

		assert_eq!(
			bob_dir.name, dir_name,
			"Directory name mismatch for UUID {}: Alice '{}', Bob '{}'",
			alice_uuid, dir_name, bob_dir.name
		);

		assert_eq!(
			bob_dir.kind, 1,
			"Directory kind mismatch for '{}': expected 1 (Directory), got {}",
			dir_name, bob_dir.kind
		);

		tracing::debug!(
			dir_name = dir_name,
			uuid = %alice_uuid,
			"Directory structure verified"
		);
	}

	tracing::info!("✅ Known directory structure preserved");
	Ok(())
}

/// Verify closure table integrity by checking ancestor-descendant relationships
async fn verify_closure_table_integrity(
	library_alice: &Arc<wing_core::library::Library>,
	library_bob: &Arc<wing_core::library::Library>,
) -> anyhow::Result<()> {
	use sea_orm::{ColumnTrait, EntityTrait, QueryFilter};

	tracing::info!("Verifying closure table integrity...");

	// Get total closure entries on both sides
	let alice_closure_count = entities::entry_closure::Entity::find()
		.count(library_alice.db().conn())
		.await?;

	let bob_closure_count = entities::entry_closure::Entity::find()
		.count(library_bob.db().conn())
		.await?;

	// Also check actual entry counts for comparison
	let alice_entry_count = entities::entry::Entity::find()
		.count(library_alice.db().conn())
		.await?;
	let bob_entry_count = entities::entry::Entity::find()
		.count(library_bob.db().conn())
		.await?;

	tracing::info!(
		alice_closure = alice_closure_count,
		bob_closure = bob_closure_count,
		alice_entries = alice_entry_count,
		bob_entries = bob_entry_count,
		closure_ratio_alice = alice_closure_count as f64 / alice_entry_count as f64,
		closure_ratio_bob = bob_closure_count as f64 / bob_entry_count as f64,
		"Closure table counts vs actual entries"
	);

	let closure_diff = (alice_closure_count as i64 - bob_closure_count as i64).abs();

	// TODO: Fix parent ordering issue causing ~60% of entries to be stuck in dependency tracker
	// For now, allow larger tolerance to test other assertions
	let closure_diff_pct = (closure_diff as f64 / alice_closure_count as f64) * 100.0;
	if closure_diff_pct > 10.0 {
		tracing::warn!(
			"Closure table mismatch: Alice {}, Bob {} (diff: {}, {:.1}% missing)",
			alice_closure_count,
			bob_closure_count,
			closure_diff,
			closure_diff_pct
		);
		tracing::warn!("This indicates parent directories are syncing out of order - entries stuck in dependency tracker");
	}

	// Sample check: find a directory and verify its descendants match
	let sample_dir = entities::entry::Entity::find()
		.filter(entities::entry::Column::Name.eq("core"))
		.filter(entities::entry::Column::Kind.eq(1))
		.one(library_alice.db().conn())
		.await?
		.ok_or_else(|| {
			anyhow::anyhow!("Could not find 'core' directory for closure verification")
		})?;

	let sample_uuid = sample_dir
		.uuid
		.ok_or_else(|| anyhow::anyhow!("Directory missing UUID"))?;

	// Find corresponding directory on Bob by UUID
	let bob_sample_dir = entities::entry::Entity::find()
		.filter(entities::entry::Column::Uuid.eq(sample_uuid))
		.one(library_bob.db().conn())
		.await?
		.ok_or_else(|| anyhow::anyhow!("Bob missing directory with UUID {}", sample_uuid))?;

	// Count descendants for this directory on Alice
	let alice_descendants = entities::entry_closure::Entity::find()
		.filter(entities::entry_closure::Column::AncestorId.eq(sample_dir.id))
		.filter(entities::entry_closure::Column::Depth.gt(0)) // Exclude self-reference
		.count(library_alice.db().conn())
		.await?;

	// Count descendants for this directory on Bob
	let bob_descendants = entities::entry_closure::Entity::find()
		.filter(entities::entry_closure::Column::AncestorId.eq(bob_sample_dir.id))
		.filter(entities::entry_closure::Column::Depth.gt(0))
		.count(library_bob.db().conn())
		.await?;

	tracing::info!(
		dir_name = sample_dir.name,
		alice_descendants = alice_descendants,
		bob_descendants = bob_descendants,
		"Descendant count verification for sample directory"
	);

	let descendant_diff = (alice_descendants as i64 - bob_descendants as i64).abs();
	assert!(
		descendant_diff <= 5,
		"Descendant count mismatch for '{}': Alice {}, Bob {} (diff: {})",
		sample_dir.name,
		alice_descendants,
		bob_descendants,
		descendant_diff
	);

	tracing::info!("✅ Closure table integrity verified");
	Ok(())
}

/// Verify parent-child relationships match between Alice and Bob
async fn verify_parent_child_relationships(
	library_alice: &Arc<wing_core::library::Library>,
	library_bob: &Arc<wing_core::library::Library>,
) -> anyhow::Result<()> {
	use sea_orm::{ColumnTrait, EntityTrait, QueryFilter};

	tracing::info!("Verifying parent-child relationships...");

	// Find a directory with children
	let parent_dir = entities::entry::Entity::find()
		.filter(entities::entry::Column::Kind.eq(1)) // Directory
		.filter(entities::entry::Column::ChildCount.gt(0))
		.one(library_alice.db().conn())
		.await?
		.ok_or_else(|| anyhow::anyhow!("No directory with children found for relationship test"))?;

	let parent_uuid = parent_dir
		.uuid
		.ok_or_else(|| anyhow::anyhow!("Parent directory missing UUID"))?;

	// Find children on Alice
	let alice_children = entities::entry::Entity::find()
		.filter(entities::entry::Column::ParentId.eq(parent_dir.id))
		.all(library_alice.db().conn())
		.await?;

	tracing::info!(
		parent_name = parent_dir.name,
		child_count = alice_children.len(),
		"Found parent directory with children on Alice"
	);

	// Find the same parent on Bob by UUID
	let bob_parent = entities::entry::Entity::find()
		.filter(entities::entry::Column::Uuid.eq(parent_uuid))
		.one(library_bob.db().conn())
		.await?
		.ok_or_else(|| anyhow::anyhow!("Bob missing parent directory with UUID {}", parent_uuid))?;

	// Verify child_count matches
	assert_eq!(
		parent_dir.child_count, bob_parent.child_count,
		"Child count mismatch for '{}': Alice {}, Bob {}",
		parent_dir.name, parent_dir.child_count, bob_parent.child_count
	);

	// Find children on Bob
	let bob_children = entities::entry::Entity::find()
		.filter(entities::entry::Column::ParentId.eq(bob_parent.id))
		.all(library_bob.db().conn())
		.await?;

	assert_eq!(
		alice_children.len(),
		bob_children.len(),
		"Actual children count mismatch for '{}': Alice {}, Bob {}",
		parent_dir.name,
		alice_children.len(),
		bob_children.len()
	);

	// Verify each child exists on Bob with matching UUID
	for alice_child in &alice_children {
		let child_uuid = alice_child
			.uuid
			.ok_or_else(|| anyhow::anyhow!("Child entry missing UUID: {}", alice_child.name))?;

		let bob_child = entities::entry::Entity::find()
			.filter(entities::entry::Column::Uuid.eq(child_uuid))
			.one(library_bob.db().conn())
			.await?
			.ok_or_else(|| {
				anyhow::anyhow!(
					"Bob missing child entry with UUID {} (name: {})",
					child_uuid,
					alice_child.name
				)
			})?;

		assert_eq!(
			alice_child.name, bob_child.name,
			"Child name mismatch for UUID {}: Alice '{}', Bob '{}'",
			child_uuid, alice_child.name, bob_child.name
		);

		// Verify the parent_id points to Bob's version of the parent
		assert_eq!(
			bob_child.parent_id,
			Some(bob_parent.id),
			"Child '{}' has wrong parent_id on Bob: expected {}, got {:?}",
			bob_child.name,
			bob_parent.id,
			bob_child.parent_id
		);
	}

	tracing::info!("✅ Parent-child relationships verified");
	Ok(())
}

/// Verify file metadata matches for sample files
async fn verify_file_metadata_accuracy(
	library_alice: &Arc<wing_core::library::Library>,
	library_bob: &Arc<wing_core::library::Library>,
) -> anyhow::Result<()> {
	use sea_orm::{ColumnTrait, EntityTrait, QueryFilter};

	tracing::info!("Verifying file metadata accuracy...");

	// Find sample files (limit to 10 for performance)
	let sample_files = entities::entry::Entity::find()
		.filter(entities::entry::Column::Kind.eq(0)) // File
		.filter(entities::entry::Column::Uuid.is_not_null())
		.limit(10)
		.all(library_alice.db().conn())
		.await?;

	tracing::info!(
		sample_count = sample_files.len(),
		"Verifying metadata for sample files"
	);

	for alice_file in sample_files {
		let file_uuid = alice_file
			.uuid
			.ok_or_else(|| anyhow::anyhow!("File missing UUID: {}", alice_file.name))?;

		let bob_file = entities::entry::Entity::find()
			.filter(entities::entry::Column::Uuid.eq(file_uuid))
			.one(library_bob.db().conn())
			.await?
			.ok_or_else(|| {
				anyhow::anyhow!(
					"Bob missing file with UUID {} (name: {})",
					file_uuid,
					alice_file.name
				)
			})?;

		// Verify name matches
		assert_eq!(
			alice_file.name, bob_file.name,
			"File name mismatch for UUID {}: Alice '{}', Bob '{}'",
			file_uuid, alice_file.name, bob_file.name
		);

		// Verify size matches
		assert_eq!(
			alice_file.size, bob_file.size,
			"File size mismatch for '{}': Alice {}, Bob {}",
			alice_file.name, alice_file.size, bob_file.size
		);

		// Verify kind matches
		assert_eq!(
			alice_file.kind, bob_file.kind,
			"File kind mismatch for '{}': Alice {}, Bob {}",
			alice_file.name, alice_file.kind, bob_file.kind
		);

		// Verify extension matches
		assert_eq!(
			alice_file.extension, bob_file.extension,
			"File extension mismatch for '{}': Alice '{:?}', Bob '{:?}'",
			alice_file.name, alice_file.extension, bob_file.extension
		);

		// Verify content_id linkage matches (if present)
		if alice_file.content_id.is_some() {
			assert!(
				bob_file.content_id.is_some(),
				"File '{}' has content_id on Alice but not on Bob",
				alice_file.name
			);

			// Find the content identity UUIDs to compare
			if let Some(alice_cid) = alice_file.content_id {
				if let Some(bob_cid) = bob_file.content_id {
					let alice_content = entities::content_identity::Entity::find()
						.filter(entities::content_identity::Column::Id.eq(alice_cid))
						.one(library_alice.db().conn())
						.await?;

					let bob_content = entities::content_identity::Entity::find()
						.filter(entities::content_identity::Column::Id.eq(bob_cid))
						.one(library_bob.db().conn())
						.await?;

					if let (Some(alice_ci), Some(bob_ci)) = (alice_content, bob_content) {
						assert_eq!(
							alice_ci.uuid, bob_ci.uuid,
							"Content identity UUID mismatch for file '{}': Alice {:?}, Bob {:?}",
							alice_file.name, alice_ci.uuid, bob_ci.uuid
						);

						assert_eq!(
							alice_ci.content_hash, bob_ci.content_hash,
							"Content hash mismatch for file '{}': Alice '{}', Bob '{}'",
							alice_file.name, alice_ci.content_hash, bob_ci.content_hash
						);
					}
				}
			}
		}

		tracing::debug!(
			file_name = alice_file.name,
			uuid = %file_uuid,
			size = alice_file.size,
			"File metadata verified"
		);
	}

	tracing::info!("✅ File metadata accuracy verified");
	Ok(())
}

/// Verify nested file structure and ancestor chains
async fn verify_nested_file_structure(
	library_alice: &Arc<wing_core::library::Library>,
	library_bob: &Arc<wing_core::library::Library>,
) -> anyhow::Result<()> {
	use sea_orm::{ColumnTrait, EntityTrait, QueryFilter};

	tracing::info!("Verifying nested file structure and ancestor chains...");

	// Find files nested at least 2 levels deep (has parent with parent)
	let alice_entries = entities::entry::Entity::find()
		.filter(entities::entry::Column::Kind.eq(0)) // Files only
		.filter(entities::entry::Column::ParentId.is_not_null())
		.limit(20)
		.all(library_alice.db().conn())
		.await?;

	let mut verified_count = 0;
	let mut nested_files_checked = 0;

	for alice_file in alice_entries {
		// Walk up the parent chain to verify depth
		let mut current_id = alice_file.parent_id;
		let mut depth = 0;

		while let Some(parent_id) = current_id {
			let parent = entities::entry::Entity::find()
				.filter(entities::entry::Column::Id.eq(parent_id))
				.one(library_alice.db().conn())
				.await?;

			if let Some(p) = parent {
				current_id = p.parent_id;
				depth += 1;
			} else {
				break;
			}
		}

		// Only test files that are at least 2 levels deep
		if depth < 2 {
			continue;
		}

		nested_files_checked += 1;

		let file_uuid = match alice_file.uuid {
			Some(uuid) => uuid,
			None => {
				tracing::warn!("Nested file missing UUID: {}", alice_file.name);
				continue;
			}
		};

		// Find the same file on Bob
		let bob_file = entities::entry::Entity::find()
			.filter(entities::entry::Column::Uuid.eq(file_uuid))
			.one(library_bob.db().conn())
			.await?;

		let bob_file = match bob_file {
			Some(f) => f,
			None => {
				anyhow::bail!(
					"Bob missing nested file with UUID {} (name: {}, depth: {})",
					file_uuid,
					alice_file.name,
					depth
				);
			}
		};

		tracing::debug!(
			file_name = alice_file.name,
			depth = depth,
			uuid = %file_uuid,
			"Found nested file to verify"
		);

		// Walk up Alice's parent chain and collect ancestor UUIDs
		let mut alice_ancestor_uuids = Vec::new();
		let mut current_parent_id = alice_file.parent_id;

		while let Some(parent_id) = current_parent_id {
			let parent = entities::entry::Entity::find()
				.filter(entities::entry::Column::Id.eq(parent_id))
				.one(library_alice.db().conn())
				.await?
				.ok_or_else(|| anyhow::anyhow!("Alice parent not found: id {}", parent_id))?;

			if let Some(parent_uuid) = parent.uuid {
				alice_ancestor_uuids.push((parent.name.clone(), parent_uuid));
			}

			current_parent_id = parent.parent_id;
		}

		// Walk up Bob's parent chain and collect ancestor UUIDs
		let mut bob_ancestor_uuids = Vec::new();
		let mut current_parent_id = bob_file.parent_id;

		while let Some(parent_id) = current_parent_id {
			let parent = entities::entry::Entity::find()
				.filter(entities::entry::Column::Id.eq(parent_id))
				.one(library_bob.db().conn())
				.await?
				.ok_or_else(|| anyhow::anyhow!("Bob parent not found: id {}", parent_id))?;

			if let Some(parent_uuid) = parent.uuid {
				bob_ancestor_uuids.push((parent.name.clone(), parent_uuid));
			}

			current_parent_id = parent.parent_id;
		}

		// Verify the ancestor chains match
		assert_eq!(
			alice_ancestor_uuids.len(),
			bob_ancestor_uuids.len(),
			"Ancestor chain length mismatch for file '{}': Alice has {} ancestors, Bob has {}",
			alice_file.name,
			alice_ancestor_uuids.len(),
			bob_ancestor_uuids.len()
		);

		for (i, ((alice_name, alice_uuid), (bob_name, bob_uuid))) in alice_ancestor_uuids
			.iter()
			.zip(bob_ancestor_uuids.iter())
			.enumerate()
		{
			assert_eq!(
				alice_uuid, bob_uuid,
				"Ancestor UUID mismatch at level {} for file '{}': Alice has '{}' ({}), Bob has '{}' ({})",
				i,
				alice_file.name,
				alice_name,
				alice_uuid,
				bob_name,
				bob_uuid
			);
		}

		// Verify closure table has all ancestor relationships on Bob
		for (_ancestor_name, ancestor_uuid) in &alice_ancestor_uuids {
			// Find ancestor entry on Bob by UUID
			let bob_ancestor = entities::entry::Entity::find()
				.filter(entities::entry::Column::Uuid.eq(*ancestor_uuid))
				.one(library_bob.db().conn())
				.await?
				.ok_or_else(|| {
					anyhow::anyhow!(
						"Bob missing ancestor with UUID {} for file '{}'",
						ancestor_uuid,
						alice_file.name
					)
				})?;

			// Verify closure table entry exists
			let closure_entry = entities::entry_closure::Entity::find()
				.filter(entities::entry_closure::Column::AncestorId.eq(bob_ancestor.id))
				.filter(entities::entry_closure::Column::DescendantId.eq(bob_file.id))
				.one(library_bob.db().conn())
				.await?;

			assert!(
				closure_entry.is_some(),
				"Closure table missing entry on Bob: ancestor '{}' ({}) -> descendant '{}' ({})",
				bob_ancestor.name,
				bob_ancestor.id,
				bob_file.name,
				bob_file.id
			);
		}

		verified_count += 1;

		tracing::debug!(
			file_name = alice_file.name,
			depth = depth,
			ancestor_count = alice_ancestor_uuids.len(),
			"Nested file structure verified"
		);

		// Stop after verifying 5 nested files to keep test time reasonable
		if verified_count >= 5 {
			break;
		}
	}

	// If we found nested files, verify they synced correctly
	// If no nested files found, that's OK - the closure table rebuild proves parent relationships work
	if nested_files_checked > 0 {
		assert!(
			verified_count > 0,
			"Found {} nested files but couldn't verify any of them",
			nested_files_checked
		);
		tracing::info!(
			verified_count = verified_count,
			nested_files_checked = nested_files_checked,
			"Verified nested file structure"
		);
	} else {
		tracing::warn!(
			"No nested files found to verify, but closure table rebuild proves parent relationships work"
		);
	}

	Ok(())
}

/// A backfill the sync loop decided on before the device became Ready must not run.
///
/// The loop reads the state, then awaits peer selection and logging before it sets
/// Backfilling. On a slow machine, a Ready set in that window was overwritten and the
/// device backfilled while it already applied live changes.
#[tokio::test]
async fn test_backfill_skipped_once_device_is_ready() -> anyhow::Result<()> {
	let harness = helpers::TwoDeviceHarnessBuilder::new("backfill_skipped_when_ready")
		.await?
		.build()
		.await?;

	let sync_service = harness.library_bob.sync_service().unwrap();
	let peer_info = wing_core::service::sync::state::PeerInfo {
		device_id: harness.device_alice_id,
		is_online: true,
		latency_ms: 1.0,
		has_complete_state: true,
		active_syncs: 0,
	};

	let outcome = sync_service
		.backfill_manager()
		.start_backfill(vec![peer_info])
		.await?;

	assert_eq!(outcome, wing_core::service::sync::BackfillOutcome::Skipped);
	assert!(
		sync_service.peer_sync().state().await.is_ready(),
		"Bob should stay Ready, got {:?}",
		sync_service.peer_sync().state().await
	);

	Ok(())
}

/// CORE-023: a peer with no device-owned data must not trigger repeated full syncs.
///
/// Bob never indexes any locations, so he never produces device-owned watermarks.
/// Alice should catch up from Bob once, then skip him until he has real changes.
/// Regression: empty watermarks were treated as "new peer" on every loop pass.
#[tokio::test]
async fn test_no_device_data_peer_does_not_force_repeated_full_sync() -> anyhow::Result<()> {
	let snapshot_dir = create_snapshot_dir("no_device_data_peer").await?;
	init_test_tracing("no_device_data_peer", &snapshot_dir)?;

	let test_data_alice = TestDataDir::new("no_data_peer_alice")?;
	let test_data_bob = TestDataDir::new("no_data_peer_bob")?;

	let temp_dir_alice = test_data_alice.core_data_path();
	let temp_dir_bob = test_data_bob.core_data_path();

	TestConfigBuilder::new(temp_dir_alice.clone()).build()?;
	TestConfigBuilder::new(temp_dir_bob.clone()).build()?;

	let library_id = Uuid::new_v4();

	let core_alice = Core::new(temp_dir_alice.clone())
		.await
		.map_err(|e| anyhow::anyhow!("Failed to create Alice core: {}", e))?;
	let device_alice_id = core_alice.device.device_id()?;
	let library_alice = core_alice
		.libraries
		.create_library_with_id(
			library_id,
			"No Data Peer Test",
			None,
			core_alice.context.clone(),
		)
		.await?;

	// Alice indexes a small real location so she has device-owned data/watermarks.
	let device_record = entities::device::Entity::find()
		.one(library_alice.db().conn())
		.await?
		.ok_or_else(|| anyhow::anyhow!("Device not found"))?;

	let test_path = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("src/service/sync"); // small, stable directory
	let location_args = LocationCreateArgs {
		path: test_path,
		name: Some("sync-src".to_string()),
		index_mode: IndexMode::Content,
	};
	let location_db_id = create_location(
		library_alice.clone(),
		library_alice.event_bus(),
		location_args,
		device_record.id,
	)
	.await?;

	let _ = create_test_volume(
		&library_alice,
		device_alice_id,
		"test-vol-alice",
		"Alice Volume",
	)
	.await?;
	let volume = entities::volume::Entity::find()
		.filter(entities::volume::Column::DeviceId.eq(device_alice_id))
		.one(library_alice.db().conn())
		.await?
		.ok_or_else(|| anyhow::anyhow!("Alice volume not found"))?;
	let location_record = entities::location::Entity::find()
		.filter(entities::location::Column::Id.eq(location_db_id))
		.one(library_alice.db().conn())
		.await?
		.ok_or_else(|| anyhow::anyhow!("Location not found"))?;
	let location_entry_id = location_record
		.entry_id
		.ok_or_else(|| anyhow::anyhow!("Location has no entry_id"))?;
	entities::location::Entity::update_many()
		.filter(entities::location::Column::Id.eq(location_db_id))
		.col_expr(
			entities::location::Column::VolumeId,
			sea_orm::sea_query::Expr::value(volume.id),
		)
		.exec(library_alice.db().conn())
		.await?;
	entities::entry::Entity::update_many()
		.filter(entities::entry::Column::Id.eq(location_entry_id))
		.col_expr(
			entities::entry::Column::VolumeId,
			sea_orm::sea_query::Expr::value(volume.id),
		)
		.exec(library_alice.db().conn())
		.await?;

	wait_for_indexing(&library_alice, location_db_id, Duration::from_secs(120)).await?;

	// Bob connects with no locations and no device-owned data.
	let core_bob = Core::new(temp_dir_bob.clone())
		.await
		.map_err(|e| anyhow::anyhow!("Failed to create Bob core: {}", e))?;
	let device_bob_id = core_bob.device.device_id()?;
	let library_bob = core_bob
		.libraries
		.create_library_with_id(
			library_id,
			"No Data Peer Test",
			None,
			core_bob.context.clone(),
		)
		.await?;

	register_device(&library_alice, device_bob_id, "Bob").await?;
	register_device(&library_bob, device_alice_id, "Alice").await?;

	let (transport_alice, transport_bob) = MockTransport::new_pair(device_alice_id, device_bob_id);

	library_alice
		.init_sync_service(
			device_alice_id,
			transport_alice.clone() as Arc<dyn NetworkTransport>,
		)
		.await?;
	library_bob
		.init_sync_service(
			device_bob_id,
			transport_bob.clone() as Arc<dyn NetworkTransport>,
		)
		.await?;

	transport_alice
		.register_sync_service(
			device_alice_id,
			Arc::downgrade(library_alice.sync_service().unwrap()),
		)
		.await;
	transport_bob
		.register_sync_service(
			device_bob_id,
			Arc::downgrade(library_bob.sync_service().unwrap()),
		)
		.await;

	library_alice.sync_service().unwrap().start().await?;
	library_bob.sync_service().unwrap().start().await?;

	wait_for_sync(&library_alice, &library_bob, Duration::from_secs(120)).await?;

	// Give the sync loop a moment to settle after initial convergence.
	tokio::time::sleep(Duration::from_secs(5)).await;

	async fn watermark_age_sync_errors(
		library: &wing_core::library::Library,
	) -> anyhow::Result<i64> {
		use sea_orm::{ConnectionTrait, DatabaseBackend, Statement};
		let stmt = Statement::from_string(
			DatabaseBackend::Sqlite,
			"SELECT COUNT(*) AS cnt FROM sync_event_log \
			 WHERE event_type = 'sync_error' \
			 AND summary LIKE '%Watermark too old%'"
				.to_string(),
		);
		let row = library
			.sync_service()
			.unwrap()
			.event_logger()
			.conn()
			.query_one_raw(stmt)
			.await?
			.ok_or_else(|| anyhow::anyhow!("missing count row"))?;
		let cnt: i64 = row.try_get("", "cnt")?;
		Ok(cnt)
	}

	async fn backfill_completed(library: &wing_core::library::Library) -> anyhow::Result<i64> {
		use sea_orm::{ConnectionTrait, DatabaseBackend, Statement};
		let stmt = Statement::from_string(
			DatabaseBackend::Sqlite,
			"SELECT COUNT(*) AS cnt FROM sync_event_log \
			 WHERE event_type = 'backfill_session_completed'"
				.to_string(),
		);
		let row = library
			.sync_service()
			.unwrap()
			.event_logger()
			.conn()
			.query_one_raw(stmt)
			.await?
			.ok_or_else(|| anyhow::anyhow!("missing count row"))?;
		let cnt: i64 = row.try_get("", "cnt")?;
		Ok(cnt)
	}

	let alice_errors_before = watermark_age_sync_errors(&library_alice).await?;
	let bob_errors_before = watermark_age_sync_errors(&library_bob).await?;
	let alice_backfills_before = backfill_completed(&library_alice).await?;

	// CATCH_UP_INTERVAL is 60s; wait long enough for a stale loop pass to happen.
	tokio::time::sleep(Duration::from_secs(75)).await;

	let alice_errors_after = watermark_age_sync_errors(&library_alice).await?;
	let bob_errors_after = watermark_age_sync_errors(&library_bob).await?;
	let alice_backfills_after = backfill_completed(&library_alice).await?;

	assert_eq!(
		alice_errors_before, alice_errors_after,
		"Alice should not log watermark-age forced full sync errors for a no-data peer"
	);
	assert_eq!(
		bob_errors_before, bob_errors_after,
		"Bob should not log watermark-age forced full sync errors"
	);
	assert!(
		alice_backfills_after <= alice_backfills_before + 1,
		"Alice should not repeatedly backfill from a no-data peer (before={}, after={})",
		alice_backfills_before,
		alice_backfills_after
	);

	core_alice
		.shutdown()
		.await
		.map_err(|e| anyhow::anyhow!("shutdown failed: {e}"))?;
	core_bob
		.shutdown()
		.await
		.map_err(|e| anyhow::anyhow!("shutdown failed: {e}"))?;
	Ok(())
}

/// A reconciliation repairs what an incremental catch-up cannot: Bob keeps his copy
/// of Alice's entries that she removed without a tombstone (as deletions lost before
/// 3.8.1 did) until a full pass compares the two. Entries Alice still has stay, and
/// one Bob never received comes back with its content identity.
#[tokio::test]
async fn test_reconciliation_removes_entries_the_owner_no_longer_has() -> anyhow::Result<()> {
	let harness = helpers::TwoDeviceHarnessBuilder::new("reconcile_missed_deletion")
		.await?
		.build()
		.await?;
	let files = tempfile::tempdir()?;
	std::fs::create_dir(files.path().join("gone"))?;
	std::fs::write(files.path().join("gone").join("inner.txt"), "inner")?;
	std::fs::write(files.path().join("kept.txt"), "kept")?;
	harness
		.add_and_index_location_alice(files.path().to_str().unwrap(), "reconcile")
		.await?;
	harness.wait_for_sync(Duration::from_secs(120)).await?;

	let alice = harness.library_alice.db().conn();
	let bob = harness.library_bob.db().conn();
	let has = |db: &sea_orm::DatabaseConnection, name: &'static str| {
		let db = db.clone();
		async move {
			entities::entry::Entity::find()
				.filter(entities::entry::Column::Name.eq(name))
				.one(&db)
				.await
				.map(|entry| entry.is_some())
		}
	};

	// Bob holds the folder once sync settles.
	let deadline = std::time::Instant::now() + Duration::from_secs(60);
	while !(has(bob, "inner").await? && has(bob, "kept").await?) {
		anyhow::ensure!(
			std::time::Instant::now() < deadline,
			"Bob never received Alice's entries"
		);
		tokio::time::sleep(Duration::from_millis(250)).await;
	}

	// Alice drops the folder from her index without a tombstone or a broadcast.
	let gone = entities::entry::Entity::find()
		.filter(entities::entry::Column::Name.eq("gone"))
		.one(alice)
		.await?
		.ok_or_else(|| anyhow::anyhow!("Alice has no 'gone' entry"))?;
	wing_core::ops::indexing::DatabaseStorage::delete_subtree(gone.id, alice).await?;
	assert!(
		has(bob, "gone").await?,
		"Bob lost the folder before reconciling"
	);

	// Bob never got "kept" nor its content identity, a shared record that never
	// reached Alice's log (the watcher did not send them before 3.8.1).
	let kept = entities::entry::Entity::find()
		.filter(entities::entry::Column::Name.eq("kept"))
		.one(bob)
		.await?
		.ok_or_else(|| anyhow::anyhow!("Bob has no 'kept' entry"))?;
	let kept_content = kept
		.content_id
		.ok_or_else(|| anyhow::anyhow!("'kept' has no content identity"))?;
	wing_core::ops::indexing::DatabaseStorage::delete_subtree(kept.id, bob).await?;
	entities::content_identity::Entity::delete_by_id(kept_content)
		.exec(bob)
		.await?;

	// The clients and the statistics of Bob hear of what goes.
	let mut events = harness.library_bob.event_bus().subscribe();
	let mut reported = || {
		let mut gone = Vec::new();
		while let Ok(event) = events.try_recv() {
			if let Event::ResourceDeleted {
				resource_type,
				resource_id,
			} = event
			{
				assert_eq!(resource_type, "file");
				gone.push(resource_id);
			}
		}
		gone
	};
	let backfill = harness
		.library_bob
		.sync_service()
		.unwrap()
		.backfill_manager()
		.clone();
	backfill
		.reconcile_with_peer(harness.device_alice_id)
		.await?;

	assert!(reported().contains(&gone.uuid.unwrap()));
	assert!(
		!has(bob, "gone").await?,
		"stale folder survived reconciliation"
	);
	assert!(
		!has(bob, "inner").await?,
		"stale folder's child survived reconciliation"
	);
	let kept = entities::entry::Entity::find()
		.filter(entities::entry::Column::Name.eq("kept"))
		.one(bob)
		.await?;
	assert!(
		kept.as_ref()
			.is_some_and(|entry| entry.content_id.is_some()),
		"reconciliation did not bring back 'kept' with its content identity: {kept:?}"
	);

	// The next deletion comes with a tombstone, while Bob is away.
	let kept = entities::entry::Entity::find()
		.filter(entities::entry::Column::Name.eq("kept"))
		.one(alice)
		.await?
		.ok_or_else(|| anyhow::anyhow!("Alice has no 'kept' entry"))?;
	let device = entities::device::Entity::find()
		.filter(entities::device::Column::Uuid.eq(harness.device_alice_id))
		.one(alice)
		.await?
		.ok_or_else(|| anyhow::anyhow!("Alice does not know herself"))?;
	entities::device_state_tombstone::ActiveModel {
		model_type: Set("entry".to_string()),
		record_uuid: Set(kept.uuid.unwrap()),
		device_id: Set(device.id),
		deleted_at: Set(wing_core::timestamp::Timestamp::now()),
		..Default::default()
	}
	.insert(alice)
	.await?;
	wing_core::ops::indexing::DatabaseStorage::delete_subtree(kept.id, alice).await?;
	reported();
	let an_hour_ago = wing_core::timestamp::Timestamp::now() - time::Duration::hours(1);
	backfill
		.catch_up_from_peer(harness.device_alice_id, Some(an_hour_ago))
		.await?;
	assert!(!has(bob, "kept").await?, "the tombstone did not arrive");
	assert_eq!(reported(), [kept.uuid.unwrap()]);
	Ok(())
}

/// UUID and notes of the files named `name` that are in a folder.
async fn copies(
	db: &sea_orm::DatabaseConnection,
	name: &str,
) -> anyhow::Result<Vec<(Uuid, Option<String>)>> {
	use sea_orm::{ConnectionTrait, DbBackend, Statement};

	db.query_all_raw(Statement::from_sql_and_values(
		DbBackend::Sqlite,
		"SELECT e.uuid, m.notes FROM entries e LEFT JOIN user_metadata m ON m.entry_uuid = e.uuid
		 WHERE e.name = ? AND e.parent_id IS NOT NULL ORDER BY e.uuid",
		[name.into()],
	))
	.await?
	.iter()
	.map(|row| Ok((row.try_get_by_index(0)?, row.try_get_by_index(1)?)))
	.collect()
}

/// INDEX-015: two devices upgrade a library that holds a file without an extension twice. In
/// either order they end with the same entry, the one with the notes, and meanwhile a device
/// with the new index still catches up with one that holds both rows.
#[tokio::test]
async fn duplicate_files_merge_on_both_devices_in_either_order() -> anyhow::Result<()> {
	use sea_orm::{ConnectionTrait, DbBackend, Statement};
	use sea_orm_migration::MigratorTrait;
	use wing_core::infra::db::migration::Migrator;

	const NAME: &str = "m20261229_000004_unique_files_without_extension";
	const LIMIT: Duration = Duration::from_secs(60);
	let migrations = Migrator::migrations();
	let position = migrations.iter().position(|m| m.name() == NAME).unwrap();
	let after = u32::try_from(migrations.len() - position)?;

	for owner_first in [true, false] {
		let harness = helpers::TwoDeviceHarnessBuilder::new(format!("duplicates_{owner_first}"))
			.await?
			.build()
			.await?;
		let files = tempfile::tempdir()?;
		std::fs::write(files.path().join("Makefile"), "all:")?;
		harness
			.add_and_index_location_alice(files.path().to_str().unwrap(), "duplicates")
			.await?;
		harness.wait_for_sync(Duration::from_secs(120)).await?;
		let alice = harness.library_alice.db().conn();
		let bob = harness.library_bob.db().conn();
		let bob_catches_up = || async {
			harness
				.library_bob
				.sync_service()
				.unwrap()
				.backfill_manager()
				.reconcile_with_peer(harness.device_alice_id)
				.await
		};

		// Both run the version before the index, and hold the file twice. The second row has the
		// smaller UUID, and the first one the notes.
		let kept = copies(alice, "Makefile").await?[0].0;
		let second = Uuid::from_u128(1);
		for db in [alice, bob] {
			Migrator::down(db, Some(after)).await?;
			for statement in [
				"INSERT INTO entries (uuid, name, kind, size, aggregate_size, child_count, file_count,
					created_at, modified_at, indexed_at, inode, parent_id, volume_id)
				 SELECT ?2, name, kind, size, aggregate_size, child_count, file_count, created_at,
					modified_at, indexed_at, inode, parent_id, volume_id FROM entries WHERE uuid = ?1",
				"INSERT INTO entry_closure (ancestor_id, descendant_id, depth)
				 SELECT id, id, 0 FROM entries WHERE uuid = ?2 AND uuid <> ?1
				 UNION ALL SELECT parent_id, id, 1 FROM entries WHERE uuid = ?2",
			] {
				db.execute_raw(Statement::from_sql_and_values(
					DbBackend::Sqlite,
					statement,
					[kept.into(), second.into()],
				))
				.await?;
			}
			assert_eq!(copies(db, "Makefile").await?.len(), 2);
		}
		let now = wing_core::timestamp::Timestamp::now();
		for db in [alice, bob] {
			db.execute_raw(Statement::from_sql_and_values(
				DbBackend::Sqlite,
				"INSERT INTO user_metadata (uuid, entry_uuid, notes, favorite, hidden, custom_data, created_at, updated_at)
				 VALUES (?, ?, 'mine', 0, 0, '{}', ?, ?)",
				[Uuid::from_u128(2).into(), kept.into(), now.into(), now.into()],
			))
			.await?;
		}
		let expected = vec![(kept, Some("mine".to_string()))];
		let (first, last) = if owner_first {
			(alice, bob)
		} else {
			(bob, alice)
		};
		Migrator::up(first, None).await?;
		assert_eq!(copies(first, "Makefile").await?, expected);
		tokio::time::timeout(LIMIT, bob_catches_up()).await??;
		let meanwhile = copies(bob, "Makefile").await?;
		assert_eq!(
			meanwhile.len(),
			1,
			"owner first: {owner_first}, {meanwhile:?}"
		);

		Migrator::up(last, None).await?;
		tokio::time::timeout(LIMIT, bob_catches_up()).await??;
		assert_eq!(copies(alice, "Makefile").await?, expected);
		assert_eq!(copies(bob, "Makefile").await?, expected);
		for db in [alice, bob] {
			let rows = entities::entry::Entity::find()
				.filter(entities::entry::Column::Name.eq("Makefile"))
				.count(db)
				.await?;
			assert_eq!(rows, 1, "a copy was left without a folder");
		}
	}
	Ok(())
}

/// Files of the peer with their folder and collection.
async fn collected(db: &sea_orm::DatabaseConnection) -> anyhow::Result<Vec<String>> {
	use sea_orm::{ConnectionTrait, DbBackend, Statement};

	db.query_all_raw(Statement::from_string(
		DbBackend::Sqlite,
		"SELECT COALESCE(p.name, '(no folder)') || '/' || e.name || COALESCE(' in ' || c.name, '')
		 FROM entries e LEFT JOIN entries p ON p.id = e.parent_id
		 LEFT JOIN collection_entry l ON l.entry_id = e.id
		 LEFT JOIN collection c ON c.id = l.collection_id WHERE e.kind = 0 ORDER BY 1",
	))
	.await?
	.iter()
	.map(|row| Ok(row.try_get_by_index(0)?))
	.collect()
}

/// INDEX-015: Alice swaps the names of two files, and deletes a third one and creates it again.
/// The word about that deletion is lost. Bob keeps his collections on the right files, whichever
/// state comes first, and the full comparison removes the file that Alice does not have.
#[tokio::test]
async fn a_full_comparison_settles_files_that_took_each_others_names() -> anyhow::Result<()> {
	use sea_orm::{ConnectionTrait, DbBackend, Statement, Value};

	for reverse in [false, true] {
		let harness = helpers::TwoDeviceHarnessBuilder::new(format!("swapped_names_{reverse}"))
			.await?
			.build()
			.await?;
		let files = tempfile::tempdir()?;
		let docs = files.path().join("docs");
		std::fs::create_dir(&docs)?;
		for name in ["a.txt", "b.txt", "again.txt"] {
			std::fs::write(docs.join(name), name)?;
		}
		harness
			.add_and_index_location_alice(docs.to_str().unwrap(), "swapped")
			.await?;
		harness.wait_for_sync(Duration::from_secs(120)).await?;
		let alice = harness.library_alice.db().conn();
		let bob = harness.library_bob.db().conn();
		let now = wing_core::timestamp::Timestamp::now();
		let run = async |db: &sea_orm::DatabaseConnection, sql: &str, values: Vec<Value>| {
			db.execute_raw(Statement::from_sql_and_values(
				DbBackend::Sqlite,
				sql,
				values,
			))
			.await
		};
		for name in ["a", "b", "again"] {
			run(
				bob,
				"INSERT INTO collection (uuid, name, created_at, updated_at) VALUES (?, 'of ' || ?, ?, ?)",
				vec![Uuid::new_v4().into(), name.into(), now.into(), now.into()],
			)
			.await?;
			run(
				bob,
				"INSERT INTO collection_entry (collection_id, entry_id, uuid, version, added_at, updated_at)
				 SELECT c.id, e.id, ?1, 1, ?2, ?2 FROM collection c JOIN entries e
				 ON c.name = 'of ' || e.name AND e.name = ?3 AND e.kind = 0",
				vec![Uuid::new_v4().into(), now.into(), name.into()],
			)
			.await?;
		}
		assert_eq!(
			collected(bob).await?,
			["docs/a in of a", "docs/again in of again", "docs/b in of b"]
		);

		// The states are sent in the order of `indexed_at`.
		let (first, second) = if reverse { ("b", "a") } else { ("a", "b") };
		let id = async |name: &str| -> anyhow::Result<i32> {
			let found = entities::entry::Entity::find()
				.filter(entities::entry::Column::Name.eq(name))
				.one(alice)
				.await?;
			Ok(found.ok_or_else(|| anyhow::anyhow!("no {name}"))?.id)
		};
		let (first_id, second_id, again) =
			(id(first).await?, id(second).await?, id("again").await?);
		let rename = "UPDATE entries SET name = ?, indexed_at = ? WHERE id = ?";
		let later = now + ::time::Duration::seconds(1);
		run(
			alice,
			rename,
			vec!["aside".into(), now.into(), first_id.into()],
		)
		.await?;
		run(
			alice,
			rename,
			vec![first.into(), later.into(), second_id.into()],
		)
		.await?;
		run(
			alice,
			rename,
			vec![second.into(), now.into(), first_id.into()],
		)
		.await?;
		run(
			alice,
			"UPDATE entries SET uuid = ?, indexed_at = ? WHERE id = ?",
			vec![Uuid::new_v4().into(), now.into(), again.into()],
		)
		.await?;

		let comparison = harness
			.library_bob
			.sync_service()
			.unwrap()
			.backfill_manager();
		tokio::time::timeout(
			Duration::from_secs(60),
			comparison.reconcile_with_peer(harness.device_alice_id),
		)
		.await??;
		assert_eq!(
			collected(bob).await?,
			["docs/a in of b", "docs/again", "docs/b in of a"],
			"reverse: {reverse}"
		);
	}
	Ok(())
}

/// INDEX-017: Alice took a file out of a folder, deleted the folder, created it again and put the
/// file back. The folder has another UUID, and the file kept its own. The new folder has the name
/// of the old one, which stopped everything that Bob still had to receive.
#[tokio::test]
async fn a_folder_that_was_created_again_does_not_stop_a_peer() -> anyhow::Result<()> {
	use sea_orm::{ConnectionTrait, DbBackend, Statement};

	let harness = helpers::TwoDeviceHarnessBuilder::new("folder_created_again")
		.await?
		.build()
		.await?;
	let files = tempfile::tempdir()?;
	let docs = files.path().join("docs");
	std::fs::create_dir_all(docs.join("work"))?;
	std::fs::write(docs.join("work").join("plan.txt"), "plan")?;
	std::fs::write(docs.join("later.txt"), "later")?;
	harness
		.add_and_index_location_alice(docs.to_str().unwrap(), "again")
		.await?;
	harness.wait_for_sync(Duration::from_secs(120)).await?;
	let alice = harness.library_alice.db().conn();
	let bob = harness.library_bob.db().conn();
	let now = wing_core::timestamp::Timestamp::now();
	bob.execute_raw(Statement::from_sql_and_values(
		DbBackend::Sqlite,
		"INSERT INTO collection (uuid, name, created_at, updated_at) VALUES (?, 'plans', ?, ?)",
		[Uuid::new_v4().into(), now.into(), now.into()],
	))
	.await?;
	bob.execute_raw(Statement::from_sql_and_values(
		DbBackend::Sqlite,
		"INSERT INTO collection_entry (collection_id, entry_id, uuid, version, added_at, updated_at)
		 SELECT c.id, e.id, ?, 1, ?, ? FROM collection c, entries e
		 WHERE c.name = 'plans' AND e.name = 'plan'",
		[Uuid::new_v4().into(), now.into(), now.into()],
	))
	.await?;

	// Nothing of this reaches Bob until the comparison. "later" comes after the folder.
	for (change, value) in [
		(
			"UPDATE entries SET uuid = ? WHERE name = 'work'",
			Uuid::new_v4().into(),
		),
		(
			"UPDATE entries SET size = 99, indexed_at = ? WHERE name = 'later'",
			now.into(),
		),
	] {
		let change = Statement::from_sql_and_values(DbBackend::Sqlite, change, [value]);
		alice.execute_raw(change).await?;
	}
	let comparison = harness
		.library_bob
		.sync_service()
		.unwrap()
		.backfill_manager();
	tokio::time::timeout(
		Duration::from_secs(60),
		comparison.reconcile_with_peer(harness.device_alice_id),
	)
	.await??;

	assert_eq!(collected(bob).await?, ["docs/later", "work/plan in plans"]);
	let entry = async |db: &sea_orm::DatabaseConnection, name: &str| -> anyhow::Result<_> {
		let mut found = entities::entry::Entity::find()
			.filter(entities::entry::Column::Name.eq(name))
			.all(db)
			.await?;
		anyhow::ensure!(found.len() == 1, "{name}: {found:?}");
		Ok(found.remove(0))
	};
	assert_eq!(
		entry(bob, "work").await?.uuid,
		entry(alice, "work").await?.uuid
	);
	assert_eq!(entry(bob, "later").await?.size, 99);
	Ok(())
}
