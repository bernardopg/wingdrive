//! SQLite schema and repository contracts on disposable library databases.

use sea_orm::{
	ConnectionTrait, DatabaseConnection, DbBackend, EntityTrait, ModelTrait, Statement,
	TransactionTrait,
};
use sea_orm_migration::{MigratorTrait, SchemaManager};
use serde_json::Value;
use tempfile::TempDir;
use uuid::Uuid;

use wing_core::infra::{
	db::{
		entities::{
			content_identity, entry, entry_closure, image_media_data, location,
			sidecar_availability, video_media_data, volume,
		},
		migration::Migrator,
		Database,
	},
	sync::{ChangeType, SharedChangeEntry, Syncable, HLC},
};

#[path = "database_migration/duplicate_files.rs"]
mod duplicate_files;
#[path = "database_migration/entry_names.rs"]
mod entry_names;
#[path = "database_migration/hierarchy.rs"]
mod hierarchy;
#[path = "database_migration/media_sync.rs"]
mod media_sync;
#[path = "database_migration/relationships.rs"]
mod relationships;
#[path = "database_migration/shared_models.rs"]
mod shared_models;

async fn create_library(dir: &TempDir) -> Database {
	let db = Database::create(&dir.path().join("library.db"))
		.await
		.unwrap();
	db.migrate().await.unwrap();
	db
}

/// Takes back `migration` and every one after it.
async fn revert(db: &Database, migration: &str) {
	let migrations = Migrator::migrations();
	let position = migrations
		.iter()
		.position(|candidate| candidate.name() == migration)
		.unwrap_or_else(|| panic!("Migration {migration} must exist"));
	let steps = u32::try_from(migrations.len() - position).unwrap();
	Migrator::down(db.conn(), Some(steps)).await.unwrap();
}

async fn migrate_until(db: &Database, next_migration: &str) {
	let steps = Migrator::migrations()
		.iter()
		.position(|migration| migration.name() == next_migration)
		.unwrap_or_else(|| panic!("Migration {next_migration} must exist"));
	let tx = db.conn().begin().await.unwrap();
	Migrator::up(&tx, Some(u32::try_from(steps).unwrap()))
		.await
		.unwrap();
	tx.commit().await.unwrap();
}

#[tokio::test]
async fn fresh_database_has_current_schema_and_seed_data() {
	let dir = TempDir::new().unwrap();
	let db = create_library(&dir).await;
	assert!(dir.path().join("library.db").is_file());

	let schema = SchemaManager::new(db.conn());
	assert!(schema
		.has_column("cloud_sync_pairs", "paused_by_reconnect")
		.await
		.unwrap());
	assert!(schema.has_column("wing_items", "wing_id").await.unwrap());

	let image_kind = db
		.conn()
		.query_one_raw(Statement::from_string(
			DbBackend::Sqlite,
			"SELECT name FROM content_kinds WHERE id = 1",
		))
		.await
		.unwrap()
		.unwrap();
	assert_eq!(image_kind.try_get_by_index::<String>(0).unwrap(), "image");
	assert!(Migrator::get_pending_migrations(db.conn())
		.await
		.unwrap()
		.is_empty());
	assert_foreign_keys_clean(db.conn()).await;
}

async fn assert_foreign_keys_clean(db: &DatabaseConnection) {
	let violations = db
		.query_all_raw(Statement::from_string(
			DbBackend::Sqlite,
			"PRAGMA foreign_key_check",
		))
		.await
		.unwrap();
	assert!(violations.is_empty(), "{violations:?}");
}

#[tokio::test]
async fn upgrades_existing_media_rows_and_keeps_content_links() {
	let dir = TempDir::new().unwrap();
	let path = dir.path().join("legacy.db");
	let db = Database::create(&path).await.unwrap();
	migrate_until(&db, "m20251117_000001_add_blurhash_to_media_data").await;

	let schema = SchemaManager::new(db.conn());
	assert!(!schema
		.has_column("image_media_data", "blurhash")
		.await
		.unwrap());
	assert!(!schema
		.has_column("video_media_data", "blurhash")
		.await
		.unwrap());
	db.conn()
		.execute_unprepared(
			"INSERT INTO image_media_data (id, uuid, width, height, camera_make)
		 VALUES (7, x'00000000000000000000000000000007', 1200, 900, 'Camera');
		 INSERT INTO video_media_data (id, uuid, width, height, duration_seconds)
		 VALUES (8, x'00000000000000000000000000000008', 1920, 1080, 6.5);
		 INSERT INTO content_identities
		 (uuid, content_hash, kind_id, total_size, first_seen_at, last_verified_at,
		  image_media_data_id, video_media_data_id)
		 VALUES (x'0000000000000000000000000000000a', 'image-fixture', 1, 71,
		  '2025-11-16T00:00:00Z', '2025-11-16T00:00:00Z', 7, NULL),
		  (x'0000000000000000000000000000000b', 'video-fixture', 2, 82,
		  '2025-11-16T00:00:00Z', '2025-11-16T00:00:00Z', NULL, 8);",
		)
		.await
		.unwrap();
	drop(db);

	let db = Database::open(&path).await.unwrap();
	db.migrate().await.unwrap();

	let image = image_media_data::Entity::find_by_id(7)
		.one(db.conn())
		.await
		.unwrap()
		.unwrap();
	assert_eq!(image.uuid, Uuid::from_u128(7));
	assert_eq!((image.width, image.height), (1200, 900));
	assert_eq!(image.camera_make.as_deref(), Some("Camera"));
	assert_eq!(image.blurhash, None);
	let image_contents = image
		.find_related(content_identity::Entity)
		.all(db.conn())
		.await
		.unwrap();
	assert_eq!(image_contents.len(), 1);
	assert_eq!(image_contents[0].content_hash, "image-fixture");

	let video = video_media_data::Entity::find_by_id(8)
		.one(db.conn())
		.await
		.unwrap()
		.unwrap();
	assert_eq!(video.uuid, Uuid::from_u128(8));
	assert_eq!((video.width, video.height), (1920, 1080));
	assert_eq!(video.duration_seconds, Some(6.5));
	assert_eq!(video.blurhash, None);
	let video_contents = video
		.find_related(content_identity::Entity)
		.all(db.conn())
		.await
		.unwrap();
	assert_eq!(video_contents.len(), 1);
	assert_eq!(video_contents[0].content_hash, "video-fixture");
	assert_foreign_keys_clean(db.conn()).await;
}

#[tokio::test]
async fn existing_sidecar_copies_start_without_a_recipe() {
	let dir = TempDir::new().unwrap();
	let path = dir.path().join("legacy-sidecars.db");
	let db = Database::create(&path).await.unwrap();
	migrate_until(&db, "m20261226_000002_add_sidecar_recipe").await;
	let schema = SchemaManager::new(db.conn());
	assert!(!schema
		.has_column("sidecar_availability", "recipe")
		.await
		.unwrap());
	db.conn()
		.execute_unprepared(
			"INSERT INTO devices (id, uuid, name, slug, os, network_addresses, capabilities,
			  is_online, last_seen_at, sync_enabled, created_at, updated_at)
			 VALUES (1, x'000000000000000000000000000000d1', 'Studio', 'studio', 'Linux', '[]', '{}',
			  1, '2026-12-01T00:00:00Z', 1, '2026-12-01T00:00:00Z', '2026-12-01T00:00:00Z');
			 INSERT INTO content_identities
			 (uuid, content_hash, kind_id, total_size, first_seen_at, last_verified_at)
			 VALUES (x'0000000000000000000000000000000a', 'image-fixture', 1, 71,
			  '2026-12-01T00:00:00Z', '2026-12-01T00:00:00Z');
			 INSERT INTO sidecar_availability
			 (id, content_uuid, kind, variant, device_uuid, has, size, last_seen_at)
			 VALUES (4, x'0000000000000000000000000000000a', 'thumb', 'grid@1x',
			  x'000000000000000000000000000000d1', 1, 2048, '2026-12-01T00:00:00Z');",
		)
		.await
		.unwrap();
	drop(db);

	let db = Database::open(&path).await.unwrap();
	db.migrate().await.unwrap();
	let row = sidecar_availability::Entity::find_by_id(4)
		.one(db.conn())
		.await
		.unwrap()
		.unwrap();
	assert_eq!(
		(row.content_uuid, row.device_uuid, row.variant.as_str()),
		(Uuid::from_u128(0xa), Uuid::from_u128(0xd1), "grid@1x")
	);
	assert_eq!((row.has, row.size, row.recipe), (true, Some(2048), None));
	assert_foreign_keys_clean(db.conn()).await;

	revert(&db, "m20261226_000002_add_sidecar_recipe").await;
	let schema = SchemaManager::new(db.conn());
	assert!(!schema
		.has_column("sidecar_availability", "recipe")
		.await
		.unwrap());
}

#[tokio::test]
async fn storage_classes_start_unset_and_keep_every_identity() {
	let dir = TempDir::new().unwrap();
	let path = dir.path().join("legacy-volumes.db");
	let db = Database::create(&path).await.unwrap();
	migrate_until(&db, "m20261226_000001_add_storage_classes").await;
	let schema = SchemaManager::new(db.conn());
	assert!(!schema.has_column("volumes", "disk_type").await.unwrap());
	assert!(!schema
		.has_column("locations", "logical_class")
		.await
		.unwrap());
	db.conn()
		.execute_unprepared(
			"INSERT INTO devices (id, uuid, name, slug, os, network_addresses, capabilities,
			  is_online, last_seen_at, sync_enabled, created_at, updated_at)
			 VALUES (1, x'000000000000000000000000000000d1', 'Studio', 'studio', 'Linux', '[]', '{}',
			  1, '2026-12-01T00:00:00Z', 1, '2026-12-01T00:00:00Z', '2026-12-01T00:00:00Z');
			 INSERT INTO volumes (id, uuid, device_id, fingerprint, display_name, tracked_at,
			  last_seen_at, is_online, volume_type, is_removable)
			 VALUES
			  (1, x'000000000000000000000000000000a1', x'000000000000000000000000000000d1',
			   'fingerprint-root', 'Root', '2026-12-01T00:00:00Z', '2026-12-01T00:00:00Z', 1,
			   'Primary', 0),
			  (2, x'000000000000000000000000000000a2', x'000000000000000000000000000000d1',
			   'fingerprint-usb', 'USB', '2026-12-01T00:00:00Z', '2026-12-01T00:00:00Z', 0,
			   'External', 1);
			 INSERT INTO locations (id, uuid, device_id, volume_id, name, index_mode, scan_state,
			  total_file_count, total_byte_size, job_policies, created_at, updated_at)
			 VALUES
			  (1, x'000000000000000000000000000000b1', 1, 1, 'Documents', 'deep', 'completed',
			   12, 4096, '{}', '2026-12-01T00:00:00Z', '2026-12-01T00:00:00Z'),
			  (2, x'000000000000000000000000000000b2', 1, 2, 'Backup', 'shallow', 'completed',
			   3, 512, NULL, '2026-12-01T00:00:00Z', '2026-12-01T00:00:00Z');",
		)
		.await
		.unwrap();
	let before = rows_as_text(&db).await;
	assert_eq!(before.len(), 4);
	drop(db);

	let db = Database::open(&path).await.unwrap();
	db.migrate().await.unwrap();
	assert_eq!(rows_as_text(&db).await, before);
	let volumes = volume::Entity::find().all(db.conn()).await.unwrap();
	assert_eq!(
		volumes
			.iter()
			.map(|row| (row.uuid, row.fingerprint.as_str()))
			.collect::<Vec<_>>(),
		[
			(Uuid::from_u128(0xa1), "fingerprint-root"),
			(Uuid::from_u128(0xa2), "fingerprint-usb")
		]
	);
	assert!(volumes.iter().all(|row| row.disk_type.is_none()));
	assert!(
		volumes.iter().all(|row| row.physical_disk.is_none()),
		"an existing library has no evidence of which disk holds a volume"
	);
	assert!(
		volumes
			.iter()
			.all(|row| row.class_evidence.is_none() && row.user_class.is_none()),
		"nobody chose a class yet, and nothing supports one"
	);
	let locations = location::Entity::find().all(db.conn()).await.unwrap();
	assert_eq!(
		locations
			.iter()
			.map(|row| (row.uuid, row.volume_id))
			.collect::<Vec<_>>(),
		[
			(Uuid::from_u128(0xb1), Some(1)),
			(Uuid::from_u128(0xb2), Some(2))
		]
	);
	assert!(locations.iter().all(|row| row.logical_class.is_none()));
	assert_foreign_keys_clean(db.conn()).await;

	revert(&db, "m20261226_000001_add_storage_classes").await;
	let schema = SchemaManager::new(db.conn());
	for column in ["disk_type", "class_evidence", "user_class"] {
		assert!(!schema.has_column("volumes", column).await.unwrap());
	}
	assert_eq!(rows_as_text(&db).await, before);
}

/// An upgrade knows nothing about the disks of a location yet, and must not hide it.
#[tokio::test]
async fn the_disks_of_a_location_start_unknown_and_there() {
	const NAME: &str = "m20261227_000001_location_disk_presence";
	let dir = TempDir::new().unwrap();
	let db = Database::create(&dir.path().join("library.db"))
		.await
		.unwrap();
	migrate_until(&db, NAME).await;
	let schema = SchemaManager::new(db.conn());
	let columns = ["mounts", "available"];
	for column in columns {
		assert!(!schema
			.has_column("location_watcher_state", column)
			.await
			.unwrap());
	}
	db.conn()
		.execute_unprepared(
			"INSERT INTO devices (id, uuid, name, slug, os, network_addresses, capabilities,
			  is_online, last_seen_at, sync_enabled, created_at, updated_at)
			 VALUES (1, x'000000000000000000000000000000d1', 'Studio', 'studio', 'Linux', '[]', '{}',
			  1, '2026-12-01T00:00:00Z', 1, '2026-12-01T00:00:00Z', '2026-12-01T00:00:00Z');
			 INSERT INTO locations (id, uuid, device_id, name, index_mode, scan_state,
			  total_file_count, total_byte_size, created_at, updated_at)
			 VALUES (1, x'000000000000000000000000000000b1', 1, 'USB', 'deep', 'completed',
			  12, 4096, '2026-12-01T00:00:00Z', '2026-12-01T00:00:00Z');",
		)
		.await
		.unwrap();

	db.migrate().await.unwrap();
	let row = db
		.conn()
		.query_one_raw(Statement::from_string(
			DbBackend::Sqlite,
			"SELECT mounts, available FROM location_watcher_state WHERE location_id=1",
		))
		.await
		.unwrap()
		.unwrap();
	assert_eq!(row.try_get_by_index::<Option<String>>(0).unwrap(), None);
	assert!(row.try_get_by_index::<bool>(1).unwrap());

	revert(&db, NAME).await;
	let schema = SchemaManager::new(db.conn());
	for column in columns {
		assert!(!schema
			.has_column("location_watcher_state", column)
			.await
			.unwrap());
	}
	assert!(schema.has_table("location_watcher_state").await.unwrap());
}

/// An existing library gets an empty table, and one token can name only one grant.
#[tokio::test]
async fn public_shares_are_added_to_an_existing_library_and_can_be_taken_back() {
	const NAME: &str = "m20261228_000003_create_public_shares";
	let insert = |uuid: &str, hash: &str| {
		format!(
			"INSERT INTO public_shares (uuid, token_hash, owner_device, target, password_required,
			  created_at, updated_at, announced)
			 VALUES (x'{uuid}', '{hash}', x'000000000000000000000000000000d1', '{{}}', 0,
			  '2026-12-01T00:00:00Z', '2026-12-01T00:00:00Z', 1)"
		)
	};
	let (first, second) = (
		"000000000000000000000000000000a1",
		"000000000000000000000000000000a2",
	);
	let dir = TempDir::new().unwrap();
	let db = Database::create(&dir.path().join("library.db"))
		.await
		.unwrap();
	migrate_until(&db, NAME).await;
	db.conn()
		.execute_unprepared(
			"INSERT INTO devices (id, uuid, name, slug, os, network_addresses, capabilities,
			  is_online, last_seen_at, sync_enabled, created_at, updated_at)
			 VALUES (1, x'000000000000000000000000000000d1', 'Studio', 'studio', 'Linux', '[]', '{}',
			  1, '2026-12-01T00:00:00Z', 1, '2026-12-01T00:00:00Z', '2026-12-01T00:00:00Z');
			 INSERT INTO locations (id, uuid, device_id, name, index_mode, scan_state,
			  total_file_count, total_byte_size, created_at, updated_at)
			 VALUES (1, x'000000000000000000000000000000b1', 1, 'USB', 'deep', 'completed',
			  12, 4096, '2026-12-01T00:00:00Z', '2026-12-01T00:00:00Z');",
		)
		.await
		.unwrap();
	let before = rows_as_text(&db).await;
	assert_eq!(before.len(), 1);

	for _ in 0..2 {
		db.migrate().await.unwrap();
		assert_eq!(rows_as_text(&db).await, before);
		// Empty also the second time, so a grant cannot survive the way back.
		let conn = db.conn();
		conn.execute_unprepared(&insert(first, "one"))
			.await
			.unwrap();
		for (uuid, hash) in [(second, "one"), (first, "two")] {
			let refused = conn.execute_unprepared(&insert(uuid, hash)).await;
			assert!(refused.unwrap_err().to_string().contains("UNIQUE"));
		}
		conn.execute_unprepared(&insert(second, "two"))
			.await
			.unwrap();
		assert_foreign_keys_clean(conn).await;

		revert(&db, NAME).await;
		let schema = SchemaManager::new(db.conn());
		assert!(!schema.has_table("public_shares").await.unwrap());
		assert_eq!(rows_as_text(&db).await, before);
	}
}

#[tokio::test]
async fn access_records_start_empty_also_with_devices_in_the_library() {
	const NAME: &str = "m20261229_000005_create_library_access_records";
	let dir = TempDir::new().unwrap();
	let db = Database::create(&dir.path().join("library.db"))
		.await
		.unwrap();
	migrate_until(&db, NAME).await;
	// A paired device could register itself, so the update makes no grant of it.
	db.conn()
		.execute_unprepared(
			"INSERT INTO devices (id, uuid, name, slug, os, network_addresses, capabilities,
			  is_online, last_seen_at, sync_enabled, created_at, updated_at)
			 VALUES (1, x'000000000000000000000000000000d1', 'Studio', 'studio', 'Linux', '[]', '{}',
			  1, '2026-12-01T00:00:00Z', 1, '2026-12-01T00:00:00Z', '2026-12-01T00:00:00Z'),
			 (2, x'000000000000000000000000000000d2', 'Visitor', 'visitor', 'Linux', '[]', '{}',
			  1, '2026-12-01T00:00:00Z', 1, '2026-12-01T00:00:00Z', '2026-12-01T00:00:00Z');",
		)
		.await
		.unwrap();
	for _ in 0..2 {
		db.migrate().await.unwrap();
		let count = |table: &str| {
			let sql = format!("SELECT COUNT(*) AS count FROM {table}");
			let conn = db.conn();
			async move {
				let row = conn
					.query_one_raw(Statement::from_string(DbBackend::Sqlite, sql))
					.await
					.unwrap()
					.unwrap();
				row.try_get::<i64>("", "count").unwrap()
			}
		};
		assert_eq!(count("devices").await, 2);
		assert_eq!(count("library_access_records").await, 0);
		let conn = db.conn();
		conn.execute_unprepared(
			"INSERT INTO library_access_records (id, record, is_root) VALUES ('a', '{}', 1)",
		)
		.await
		.unwrap();
		let twice = conn
			.execute_unprepared(
				"INSERT INTO library_access_records (id, record, is_root) VALUES ('a', '{}', 0)",
			)
			.await;
		assert!(twice.unwrap_err().to_string().contains("UNIQUE"));
		revert(&db, NAME).await;
		let schema = SchemaManager::new(db.conn());
		assert!(!schema.has_table("library_access_records").await.unwrap());
	}
}

/// The columns that volumes and locations had before the storage classes.
async fn rows_as_text(db: &Database) -> Vec<String> {
	db.conn()
		.query_all_raw(Statement::from_string(
			DbBackend::Sqlite,
			"SELECT json_array(id, hex(uuid), hex(device_id), fingerprint, display_name, tracked_at,
			  last_seen_at, is_online, volume_type, is_removable) FROM volumes
			 UNION ALL
			 SELECT json_array(id, hex(uuid), device_id, volume_id, entry_id, name, index_mode,
			  scan_state, total_file_count, total_byte_size, job_policies, created_at, updated_at)
			 FROM locations",
		))
		.await
		.unwrap()
		.iter()
		.map(|row| row.try_get_by_index(0).unwrap())
		.collect()
}

#[tokio::test]
async fn upgrades_an_incomplete_index_closure_without_changing_entry_identity() {
	let dir = TempDir::new().unwrap();
	let path = dir.path().join("legacy-index.db");
	let db = Database::create(&path).await.unwrap();
	migrate_until(&db, "m20261015_000001_repair_entry_closure").await;
	db.conn()
		.execute_unprepared(
			"INSERT INTO entries (id, uuid, name, kind, size, aggregate_size,
			  child_count, file_count, created_at, modified_at, parent_id)
			 VALUES
			  (1, x'00000000000000000000000000000001', 'root', 1, 0, 10, 1, 1,
			   '2026-10-01T00:00:00Z', '2026-10-01T00:00:00Z', NULL),
			  (2, x'00000000000000000000000000000002', 'child', 1, 0, 10, 1, 1,
			   '2026-10-01T00:00:00Z', '2026-10-01T00:00:00Z', 1),
			  (3, x'00000000000000000000000000000003', 'file.txt', 0, 10, 0, 0, 0,
			   '2026-10-01T00:00:00Z', '2026-10-01T00:00:00Z', 2);
			 INSERT INTO entry_closure (ancestor_id, descendant_id, depth)
			 VALUES (1, 1, 0), (2, 2, 0), (3, 3, 0), (1, 2, 1), (1, 3, 2);",
		)
		.await
		.unwrap();
	assert!(entry_closure::Entity::find_by_id((2, 3))
		.one(db.conn())
		.await
		.unwrap()
		.is_none());
	drop(db);

	let db = Database::open(&path).await.unwrap();
	db.migrate().await.unwrap();
	let entry = entry::Entity::find_by_id(3)
		.one(db.conn())
		.await
		.unwrap()
		.unwrap();
	assert_eq!(entry.uuid, Some(Uuid::from_u128(3)));
	assert_eq!(entry.parent_id, Some(2));
	assert_eq!(entry.name, "file.txt");
	let rows = entry_closure::Entity::find().all(db.conn()).await.unwrap();
	assert_eq!(rows.iter().filter(|row| row.is_self_reference()).count(), 3);
	let direct = rows
		.iter()
		.find(|row| row.descendant_id == entry.id && row.is_direct_relationship())
		.unwrap();
	let ancestor = direct
		.find_related(entry::Entity)
		.one(db.conn())
		.await
		.unwrap()
		.unwrap();
	assert_eq!(ancestor.name, "child");
	let mut closure: Vec<_> = rows
		.into_iter()
		.map(|row| (row.ancestor_id, row.descendant_id, row.depth))
		.collect();
	closure.sort_unstable();
	assert_eq!(
		closure,
		[
			(1, 1, 0),
			(1, 2, 1),
			(1, 3, 2),
			(2, 2, 0),
			(2, 3, 1),
			(3, 3, 0)
		]
	);
	assert_foreign_keys_clean(db.conn()).await;
}

fn shared_change<M: Syncable>(
	uuid: Uuid,
	change_type: ChangeType,
	data: Value,
) -> SharedChangeEntry {
	SharedChangeEntry {
		hlc: HLC {
			timestamp: 1_750_000_000_000,
			counter: 0,
			device_id: Uuid::from_u128(1000),
		},
		model_type: M::SYNC_MODEL.to_owned(),
		record_uuid: uuid,
		change_type,
		data,
	}
}
