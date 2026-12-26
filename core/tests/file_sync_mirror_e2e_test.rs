//! Mirror sync between two indexed locations, on real files.
//!
//! ```bash
//! cargo test -p wing-core --test file_sync_mirror_e2e_test
//! ```

mod helpers;

use wing_core::service::file_sync::{
	conduit::ConduitUpdate,
	mirror::{Change, Cleanup},
};

use anyhow::Result;
use helpers::IndexingHarnessBuilder;
use sea_orm::{ColumnTrait, EntityTrait, QueryFilter, QueryOrder};
use wing_core::{
	infra::db::entities::{sync_conduit::SyncMode, sync_generation},
	location::IndexMode,
};

// Each harness changes the process-wide device UUID used to validate local roots.
static MIRROR_DEVICE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

async fn last_generation(
	library: &wing_core::library::Library,
	conduit_id: i32,
) -> Result<sync_generation::Model> {
	sync_generation::Entity::find()
		.filter(sync_generation::Column::ConduitId.eq(conduit_id))
		.order_by_desc(sync_generation::Column::Generation)
		.one(library.db().conn())
		.await?
		.ok_or_else(|| anyhow::anyhow!("no generation recorded"))
}

#[tokio::test]
async fn mirror_sync_makes_the_target_match_the_source() -> Result<()> {
	let _device = MIRROR_DEVICE.lock().await;
	let harness = IndexingHarnessBuilder::new("mirror_sync_e2e")
		.disable_watcher()
		.build()
		.await?;
	harness.library.init_file_sync_service()?;

	let source = harness.create_test_location("source").await?;
	source.write_file("a.txt", "new content of a").await?;
	source.write_file("docs/b.md", "# b").await?;
	source.write_file("docs/deep/c.txt", "c").await?;
	source.write_file("shared/kept.txt", "same").await?;

	let target = harness.create_test_location("target").await?;
	target.write_file("a.txt", "old").await?;
	target.write_file("stale.txt", "remove me").await?;
	target.write_file("old/x.txt", "remove me too").await?;
	target.write_file("shared/kept.txt", "same").await?;
	target.write_file("shared/extra.txt", "remove").await?;

	let source_handle = source.index("Source", IndexMode::Deep).await?;
	let target_handle = target.index("Target", IndexMode::Deep).await?;

	let service = harness.library.file_sync_service().unwrap();
	let conduit = service
		.conduit_manager()
		.create_conduit(
			source_handle.entry_id.expect("source root entry"),
			target_handle.entry_id.expect("target root entry"),
			SyncMode::Mirror,
			"manual".into(),
		)
		.await?;

	let preview = service.preview_mirror(conduit.id).await?;
	assert_eq!(preview.summary().replacements, 1);
	assert_eq!(preview.summary().removals, 4);
	let receipt = service
		.commit_mirror(preview, Cleanup::RetainAndRemove)
		.await?;
	assert_eq!(receipt.stats.files_deleted, 3);
	let root = target.path();
	assert_eq!(
		tokio::fs::read_to_string(root.join("a.txt")).await?,
		"new content of a"
	);
	assert_eq!(
		tokio::fs::read_to_string(root.join("docs/b.md")).await?,
		"# b"
	);
	assert_eq!(
		tokio::fs::read_to_string(root.join("docs/deep/c.txt")).await?,
		"c"
	);
	assert_eq!(
		tokio::fs::read_to_string(root.join("shared/kept.txt")).await?,
		"same"
	);
	for gone in ["stale.txt", "old", "shared/extra.txt"] {
		assert!(!root.join(gone).exists(), "{gone} should be deleted");
	}
	assert_eq!(
		tokio::fs::read_to_string(source.path().join("a.txt")).await?,
		"new content of a",
		"mirror never writes to the source"
	);

	let conduit = service.conduit_manager().get_conduit(conduit.id).await?;
	assert_eq!(conduit.last_sync_error, None);
	assert_eq!(conduit.total_syncs, 1);
	assert_eq!(conduit.sync_generation, 1);
	assert!(
		conduit.files_synced >= 3,
		"files_synced = {}",
		conduit.files_synced
	);

	let generation = last_generation(&harness.library, conduit.id).await?;
	assert_eq!(generation.verification_status, "verified");
	assert!(generation.completed_at.is_some());
	assert!(
		generation.files_deleted >= 3,
		"files_deleted = {}",
		generation.files_deleted
	);

	// The service indexed the target again while verifying, so a new plan is empty.
	let repeat = service.preview_mirror(conduit.id).await?;
	assert_eq!(repeat.summary().bytes_to_copy, 0);
	assert_eq!(repeat.summary().removals, 0);
	let plan = service.preview_sync(conduit.id).await?;
	assert!(
		plan.source_to_target.to_copy.is_empty() && plan.source_to_target.to_delete.is_empty(),
		"second plan: copy {:?}, delete {:?}",
		plan.source_to_target
			.to_copy
			.iter()
			.map(|e| &e.relative_path)
			.collect::<Vec<_>>(),
		plan.source_to_target
			.to_delete
			.iter()
			.map(|e| &e.relative_path)
			.collect::<Vec<_>>()
	);

	assert!(
		service
			.recover_mirror(conduit.id, Some(receipt.restore_id))
			.await?
	);
	let restored = last_generation(&harness.library, conduit.id).await?;
	assert_eq!(restored.files_copied, generation.files_copied);
	assert_eq!(restored.bytes_transferred, generation.bytes_transferred);
	assert_eq!(tokio::fs::read(root.join("a.txt")).await?, b"old");
	assert_eq!(
		tokio::fs::read(root.join("old/x.txt")).await?,
		b"remove me too"
	);
	assert!(!root.join("docs").exists());
	assert!(!service.recover_mirror(conduit.id, None).await?);
	harness.shutdown().await
}

#[tokio::test]
async fn a_missing_indexed_source_stops_preview_before_any_deletion() -> Result<()> {
	let _device = MIRROR_DEVICE.lock().await;
	let harness = IndexingHarnessBuilder::new("mirror_sync_failed_copy")
		.disable_watcher()
		.build()
		.await?;
	harness.library.init_file_sync_service()?;

	let source = harness.create_test_location("source").await?;
	source
		.write_file("vanishes.txt", "indexed, then removed")
		.await?;
	let target = harness.create_test_location("target").await?;
	target.write_file("extra.txt", "only in the target").await?;

	let source_handle = source.index("Source", IndexMode::Deep).await?;
	let target_handle = target.index("Target", IndexMode::Deep).await?;
	// The index still lists the file. A stale source cannot authorize cleanup.
	tokio::fs::remove_file(source.path().join("vanishes.txt")).await?;

	let service = harness.library.file_sync_service().unwrap();
	let conduit = service
		.conduit_manager()
		.create_conduit(
			source_handle.entry_id.expect("source root entry"),
			target_handle.entry_id.expect("target root entry"),
			SyncMode::Mirror,
			"manual".into(),
		)
		.await?;

	let error = service.preview_mirror(conduit.id).await.unwrap_err();
	assert!(error.to_string().contains("Rescan"), "{error}");
	assert!(target.path().join("extra.txt").exists());
	assert_eq!(
		service
			.conduit_manager()
			.get_conduit(conduit.id)
			.await?
			.total_syncs,
		0
	);
	assert!(last_generation(&harness.library, conduit.id).await.is_err());

	// The conduit is free again.
	assert!(!service.is_syncing(conduit.id).await);

	harness.shutdown().await
}

/// Sets a column of the location row behind `handle`.
async fn set_location(
	library: &wing_core::library::Library,
	location_id: i32,
	change: impl FnOnce(&mut wing_core::infra::db::entities::location::ActiveModel),
) -> Result<()> {
	use sea_orm::{ActiveModelTrait, IntoActiveModel};
	use wing_core::infra::db::entities::location;
	let row = location::Entity::find_by_id(location_id)
		.one(library.db().conn())
		.await?
		.expect("location row");
	let mut active = row.into_active_model();
	change(&mut active);
	active.update(library.db().conn()).await?;
	Ok(())
}

#[tokio::test]
async fn sync_waits_for_the_index_and_refuses_other_devices() -> Result<()> {
	let _device = MIRROR_DEVICE.lock().await;
	use sea_orm::Set;
	let harness = IndexingHarnessBuilder::new("mirror_sync_endpoint_checks")
		.disable_watcher()
		.build()
		.await?;
	harness.library.init_file_sync_service()?;

	let source = harness.create_test_location("source").await?;
	source.write_file("a.txt", "a").await?;
	let target = harness.create_test_location("target").await?;
	let source_handle = source.index("Source", IndexMode::Deep).await?;
	let target_handle = target.index("Target", IndexMode::Deep).await?;

	let service = harness.library.file_sync_service().unwrap();
	let conduit = service
		.conduit_manager()
		.create_conduit(
			source_handle.entry_id.expect("source root entry"),
			target_handle.entry_id.expect("target root entry"),
			SyncMode::Mirror,
			"manual".into(),
		)
		.await?;

	// A scan still running: the index may be behind the disk.
	set_location(&harness.library, target_handle.db_id, |row| {
		row.scan_state = Set("scanning".into())
	})
	.await?;
	let error = service.sync_now(conduit.id).await.unwrap_err().to_string();
	assert!(error.contains("not up to date"), "{error}");
	assert!(service.preview_sync(conduit.id).await.is_err());
	assert!(!service.is_syncing(conduit.id).await);
	let recorded = service.conduit_manager().get_conduit(conduit.id).await?;
	assert_eq!(recorded.last_sync_error.as_deref(), Some(error.as_str()));
	assert!(!target.path().join("a.txt").exists(), "nothing was copied");

	// A failed scan.
	set_location(&harness.library, target_handle.db_id, |row| {
		row.scan_state = Set("error".into());
		row.error_message = Set(Some("disk unplugged".into()));
	})
	.await?;
	let error = service.sync_now(conduit.id).await.unwrap_err().to_string();
	assert!(
		error.contains("failed") && error.contains("disk unplugged"),
		"{error}"
	);

	// A location of another device.
	let peer = uuid::Uuid::new_v4();
	helpers::register_device(&harness.library, peer, "Peer").await?;
	let peer_db_id = wing_core::infra::db::entities::device::Entity::find()
		.filter(wing_core::infra::db::entities::device::Column::Uuid.eq(peer))
		.one(harness.library.db().conn())
		.await?
		.expect("peer device row")
		.id;
	set_location(&harness.library, target_handle.db_id, |row| {
		row.scan_state = Set("completed".into());
		row.device_id = Set(peer_db_id);
	})
	.await?;
	let error = service.sync_now(conduit.id).await.unwrap_err().to_string();
	assert!(error.contains("another device"), "{error}");

	// Back to this device with a finished scan: the sync runs.
	set_location(&harness.library, target_handle.db_id, |row| {
		row.device_id = Set(harness.device_db_id);
	})
	.await?;
	let preview = service.preview_mirror(conduit.id).await?;
	service.commit_mirror(preview, Cleanup::Keep).await?;
	assert_eq!(
		tokio::fs::read_to_string(target.path().join("a.txt")).await?,
		"a"
	);
	assert_eq!(
		last_generation(&harness.library, conduit.id)
			.await?
			.verification_status,
		"verified"
	);

	harness.shutdown().await
}

#[tokio::test]
async fn reviewed_mirror_rejects_stale_trees_roots_and_rules() -> Result<()> {
	let _device = MIRROR_DEVICE.lock().await;
	let harness = IndexingHarnessBuilder::new("reviewed_mirror")
		.disable_watcher()
		.build()
		.await?;
	harness.library.init_file_sync_service()?;
	let source = harness.create_test_location("source").await?;
	let target = harness.create_test_location("target").await?;
	source.write_file("a", "new").await?;
	target.write_file("a", "old").await?;
	source.write_file("conflict", "file").await?;
	target.write_file("conflict/child", "protected").await?;
	target.write_file("only", "preserve").await?;
	let a = source.index("Source", IndexMode::Deep).await?;
	let b = target.index("Target", IndexMode::Deep).await?;
	let service = harness.library.file_sync_service().unwrap();
	let id = service
		.conduit_manager()
		.create_conduit(
			a.entry_id.unwrap(),
			b.entry_id.unwrap(),
			SyncMode::Mirror,
			"manual".into(),
		)
		.await?
		.id;
	let root = target.path();
	let digest = |base: &std::path::Path| {
		let mut files = std::collections::BTreeMap::new();
		let mut dirs = vec![base.to_owned()];
		while let Some(dir) = dirs.pop() {
			for f in std::fs::read_dir(dir).unwrap() {
				let path = f.unwrap().path();
				if path.is_dir() {
					dirs.push(path.clone());
				}
				files.insert(
					path.strip_prefix(base).unwrap().to_owned(),
					path.is_file()
						.then(|| blake3::hash(&std::fs::read(&path).unwrap())),
				);
			}
		}
		files
	};
	tokio::fs::create_dir(root.join("outside")).await?;
	tokio::fs::write(root.join("outside/private"), b"local").await?;
	let before = (digest(source.path()), digest(root));
	let preview = service.preview_mirror(id).await?;
	assert_eq!(before, (digest(source.path()), digest(root)));
	assert_eq!(preview.summary().conflicts, 1);
	assert_eq!(preview.summary().removals, 1);
	assert!(preview
		.summary()
		.operations
		.iter()
		.any(|o| o.path.ends_with("outside") && matches!(o.change, Change::Excluded(_))));
	assert_eq!(preview.summary().bytes_to_copy, 3);
	assert!(preview
		.summary()
		.operations
		.iter()
		.any(|o| o.path.ends_with("child") && matches!(o.change, Change::Excluded(_))));
	tokio::fs::rename(root.join("only"), root.join("renamed")).await?;
	assert!(service
		.commit_mirror(preview, Cleanup::RetainAndRemove)
		.await
		.is_err());
	tokio::fs::rename(root.join("renamed"), root.join("only")).await?;
	let preview = service.preview_mirror(id).await?;
	let moved = root.with_file_name("detached");
	tokio::fs::rename(root, &moved).await?;
	tokio::fs::create_dir_all(root.join("conflict")).await?;
	tokio::fs::create_dir(root.join("outside")).await?;
	for path in ["a", "conflict/child", "only", "outside/private"] {
		tokio::fs::copy(moved.join(path), root.join(path)).await?;
	}
	assert!(service
		.commit_mirror(preview, Cleanup::RetainAndRemove)
		.await
		.is_err());
	assert_eq!(before.1, digest(root));
	let preview = service.preview_mirror(id).await?;
	service
		.conduit_manager()
		.update_conduit(
			id,
			ConduitUpdate {
				use_index_rules: Some(false),
				..Default::default()
			},
		)
		.await?;
	assert!(service
		.commit_mirror(preview, Cleanup::RetainAndRemove)
		.await
		.is_err());
	let preview = service.preview_mirror(id).await?;
	tokio::fs::write(source.path().join("a"), "NEW").await?;
	assert!(service
		.commit_mirror(preview, Cleanup::RetainAndRemove)
		.await
		.is_err());
	assert_eq!(before.1, digest(root));
	assert!(service.sync_now(id).await.is_err());
	let preview = service.preview_mirror(id).await?;
	let duplicate = service.preview_mirror(id).await?;
	service.commit_mirror(preview, Cleanup::Keep).await?;
	assert!(service
		.commit_mirror(duplicate, Cleanup::RetainAndRemove)
		.await
		.is_err());
	assert_eq!(
		tokio::fs::read(root.join("outside/private")).await?,
		b"local"
	);
	assert_eq!(tokio::fs::read(root.join("only")).await?, b"preserve");
	assert_eq!(tokio::fs::read(root.join("a")).await?, b"NEW");
	assert_eq!(
		tokio::fs::read(root.join("conflict/child")).await?,
		b"protected"
	);
	harness.shutdown().await
}

#[tokio::test]
async fn manual_rpc_approvals_are_single_use_and_shared() -> Result<()> {
	let _device = MIRROR_DEVICE.lock().await;
	use serde_json::json;
	use wing_core::infra::{daemon::rpc::RpcServer, event::Event};
	let h = IndexingHarnessBuilder::new("manual_rpc")
		.disable_watcher()
		.build()
		.await?;
	let a = h.create_test_location("source").await?;
	let b = h.create_test_location("target").await?;
	a.write_file("sent.txt", "contents").await?;
	b.write_file("keep.txt", "keep").await?;
	a.index("Source", IndexMode::Deep).await?;
	b.index("Target", IndexMode::Deep).await?;
	let library = h.library.id();
	let mut events = h.library.event_bus().subscribe();
	let send = |command| {
		RpcServer::execute_json_operation(
			"action:sync.mirror.input",
			Some(library),
			json!({"library_id":library,"command":command}),
			&h.core,
		)
	};
	let read = || {
		RpcServer::execute_json_operation("query:sync.mirrors", Some(library), json!(null), &h.core)
	};
	assert!(
		send(json!({"Create":{"source":a.path(),"target":a.path()}}))
			.await
			.is_err()
	);
	let state = send(json!({"Create":{"source":a.path(),"target":b.path()}}))
		.await
		.map_err(anyhow::Error::msg)?;
	let id = &state["mirrors"][0]["id"];
	let request = json!({"Plan":{"id":id}});
	let state = send(request.clone()).await.map_err(anyhow::Error::msg)?;
	let plan = &state["mirrors"][0]["plan"];
	assert!(plan.is_string());
	assert_eq!(
		read().await.map_err(anyhow::Error::msg)?["mirrors"][0]["plan"],
		*plan
	);
	send(json!({"Cancel":{"id":id,"plan":plan}}))
		.await
		.map_err(anyhow::Error::msg)?;
	assert!(send(json!({"Confirm":{"id":id,"plan":plan,"remove":true}}))
		.await
		.is_err());
	let state = send(request.clone()).await.map_err(anyhow::Error::msg)?;
	let confirm = json!({"Confirm":{"id":id,"plan":state["mirrors"][0]["plan"],"remove":true}});
	send(confirm.clone()).await.map_err(anyhow::Error::msg)?;
	tokio::time::timeout(std::time::Duration::from_secs(60), async {
		loop {
			let s = read().await.unwrap();
			let row = &s["mirrors"][0];
			if row["running"] == false {
				assert_eq!(row["generation"], 1, "{row}");
				assert_eq!(row["history"][0]["status"], "verified");
				assert!(row["history"][0]["receipt"].is_string());
				break;
			}
			tokio::time::sleep(std::time::Duration::from_millis(100)).await;
		}
	})
	.await?;
	assert!(send(confirm).await.is_err());
	let repeat = send(request).await.map_err(anyhow::Error::msg)?;
	assert_eq!(repeat["mirrors"][0]["summary"]["bytes_to_copy"], 0);
	assert_eq!(repeat["mirrors"][0]["summary"]["removals"], 0);
	let mut phases = Vec::new();
	while let Ok(event) = events.try_recv() {
		if let Event::Custom { event_type, data } = event {
			if event_type == "mirror.changed" {
				phases.push(data["phase"].clone());
			}
		}
	}
	assert!(phases.contains(&json!("verified")));
	send(json!({"Remove":{"id":id}}))
		.await
		.map_err(anyhow::Error::msg)?;
	assert!(a.path().join("sent.txt").exists() && b.path().join("sent.txt").exists());
	h.shutdown().await
}

/// The target folder holds a location of its own. The sync writes into it, and both
/// the outer and the inner index have to know the new files before the result counts
/// as verified.
#[tokio::test]
async fn mirror_sync_indexes_locations_nested_in_the_target() -> Result<()> {
	let _device = MIRROR_DEVICE.lock().await;
	let harness = IndexingHarnessBuilder::new("mirror_sync_nested")
		.disable_watcher()
		.build()
		.await?;
	harness.library.init_file_sync_service()?;

	let source = harness.create_test_location("source").await?;
	source.write_file("a.txt", "a").await?;
	source.write_file("docs/new.txt", "new").await?;
	let target = harness.create_test_location("target").await?;
	target.write_file("docs/stale.txt", "remove me").await?;
	let source_handle = source.index("Source", IndexMode::Shallow).await?;
	let target_handle = target.index("Target", IndexMode::Shallow).await?;
	let nested = harness
		.add_and_index_location(target.path().join("docs"), "Docs", IndexMode::Shallow)
		.await?;

	let service = harness.library.file_sync_service().unwrap();
	let conduit = service
		.conduit_manager()
		.create_conduit(
			source_handle.entry_id.expect("source root entry"),
			target_handle.entry_id.expect("target root entry"),
			SyncMode::Mirror,
			"manual".into(),
		)
		.await?;
	let preview = service.preview_mirror(conduit.id).await?;
	service
		.commit_mirror(preview, Cleanup::RetainAndRemove)
		.await?;

	assert!(target.path().join("docs/new.txt").exists());
	let generation = last_generation(&harness.library, conduit.id).await?;
	assert_eq!(generation.verification_status, "verified");
	let names: Vec<String> = nested
		.get_all_entries()
		.await?
		.into_iter()
		.filter(|entry| entry.kind == 0)
		.map(|entry| entry.name)
		.collect();
	assert_eq!(names, ["new"]);
	harness.shutdown().await
}
