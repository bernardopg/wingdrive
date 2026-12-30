//! Device entity

use sea_orm::entity::prelude::*;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel, Serialize, Deserialize)]
#[sea_orm(table_name = "devices")]
pub struct Model {
	#[sea_orm(primary_key)]
	#[serde(default)]
	pub id: i32,
	pub uuid: Uuid,
	pub name: String,
	pub slug: String,
	pub os: String,
	pub os_version: Option<String>,
	pub hardware_model: Option<String>,

	// Hardware specifications
	pub cpu_model: Option<String>,
	pub cpu_architecture: Option<String>,
	pub cpu_cores_physical: Option<u32>,
	pub cpu_cores_logical: Option<u32>,
	pub cpu_frequency_mhz: Option<i64>,
	pub memory_total_bytes: Option<i64>,
	pub form_factor: Option<String>,
	pub manufacturer: Option<String>,
	pub gpu_models: Option<Json>,
	pub boot_disk_type: Option<String>,
	pub boot_disk_capacity_bytes: Option<i64>,
	pub swap_total_bytes: Option<i64>,

	pub network_addresses: Json, // Vec<String> as JSON
	pub is_online: bool,
	pub last_seen_at: crate::timestamp::Timestamp,
	pub capabilities: Json, // DeviceCapabilities as JSON
	#[serde(default)]
	pub created_at: crate::timestamp::Timestamp,
	#[serde(default)]
	pub updated_at: crate::timestamp::Timestamp,

	pub sync_enabled: bool,
}

#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {
	#[sea_orm(has_many = "super::location::Entity")]
	Locations,
}

impl Related<super::location::Entity> for Entity {
	fn to() -> RelationDef {
		Relation::Locations.def()
	}
}

impl ActiveModelBehavior for ActiveModel {}

impl Model {
	/// What paths call this device.
	pub fn path_name(&self) -> String {
		crate::domain::WingPath::device_name(self.uuid, &self.slug)
	}
}

// Syncable Implementation
impl crate::infra::sync::Syncable for Model {
	const SYNC_MODEL: &'static str = "device";

	fn sync_id(&self) -> Uuid {
		self.uuid
	}

	fn version(&self) -> i64 {
		// Use updated_at timestamp as version for conflict resolution
		self.updated_at.timestamp()
	}

	fn exclude_fields() -> Option<&'static [&'static str]> {
		Some(&["id", "created_at", "updated_at"])
	}

	fn sync_depends_on() -> &'static [&'static str] {
		&[] // Device has no dependencies (root of dependency graph)
	}

	// FK Lookup Methods (device is FK target for locations, volumes)
	async fn lookup_id_by_uuid(
		uuid: Uuid,
		db: &DatabaseConnection,
	) -> Result<Option<i32>, sea_orm::DbErr> {
		use sea_orm::{ColumnTrait, EntityTrait, QueryFilter};
		Ok(Entity::find()
			.filter(Column::Uuid.eq(uuid))
			.one(db)
			.await?
			.map(|d| d.id))
	}

	async fn lookup_uuid_by_id(
		id: i32,
		db: &DatabaseConnection,
	) -> Result<Option<Uuid>, sea_orm::DbErr> {
		Ok(Entity::find_by_id(id).one(db).await?.map(|d| d.uuid))
	}

	async fn batch_lookup_ids_by_uuids(
		uuids: std::collections::HashSet<Uuid>,
		db: &DatabaseConnection,
	) -> Result<std::collections::HashMap<Uuid, i32>, sea_orm::DbErr> {
		use sea_orm::{ColumnTrait, EntityTrait, QueryFilter};
		if uuids.is_empty() {
			return Ok(std::collections::HashMap::new());
		}
		let records = Entity::find()
			.filter(Column::Uuid.is_in(uuids))
			.all(db)
			.await?;
		Ok(records.into_iter().map(|r| (r.uuid, r.id)).collect())
	}

	async fn batch_lookup_uuids_by_ids(
		ids: std::collections::HashSet<i32>,
		db: &DatabaseConnection,
	) -> Result<std::collections::HashMap<i32, Uuid>, sea_orm::DbErr> {
		use sea_orm::{ColumnTrait, EntityTrait, QueryFilter};
		if ids.is_empty() {
			return Ok(std::collections::HashMap::new());
		}
		let records = Entity::find().filter(Column::Id.is_in(ids)).all(db).await?;
		Ok(records.into_iter().map(|r| (r.id, r.uuid)).collect())
	}

	/// Apply shared change with HLC-based conflict resolution
	///
	/// Slug changes propagate between devices, but the slug column is UNIQUE, so an
	/// incoming slug already held by a different device is renamed instead of
	/// aborting the apply. Devices named after the same hostname collide otherwise.
	async fn apply_shared_change(
		entry: crate::infra::sync::SharedChangeEntry,
		db: &DatabaseConnection,
	) -> Result<(), sea_orm::DbErr> {
		use crate::infra::sync::ChangeType;
		use sea_orm::{ActiveValue::NotSet, ColumnTrait, EntityTrait, QueryFilter, Set};

		match entry.change_type {
			ChangeType::Insert | ChangeType::Update => {
				tracing::debug!(
					"[DEVICE_SYNC] Applying shared change: type={:?}, uuid={}",
					entry.change_type,
					entry.record_uuid
				);

				// Extract fields from JSON
				let data = entry.data.as_object().ok_or_else(|| {
					sea_orm::DbErr::Custom("Device data is not an object".to_string())
				})?;

				let uuid: Uuid = serde_json::from_value(
					data.get("uuid")
						.ok_or_else(|| sea_orm::DbErr::Custom("Missing uuid".to_string()))?
						.clone(),
				)
				.map_err(|e| sea_orm::DbErr::Custom(format!("Invalid uuid: {}", e)))?;

				// Check if device already exists
				let existing_device = Entity::find().filter(Column::Uuid.eq(uuid)).one(db).await?;

				// Determine slug to use: collision avoidance runs for both INSERT and UPDATE
				let slug_from_data: String = serde_json::from_value(
					data.get("slug")
						.cloned()
						.unwrap_or(serde_json::Value::String("unknown".to_string())),
				)
				.unwrap_or_else(|_| "unknown".to_string());

				// Slugs carry a UNIQUE index, so a slug already held by a different
				// device has to be renamed on both paths. Two devices derived from the
				// same hostname would otherwise collide on that constraint and fail the
				// shared-change apply.
				let conflicting_slugs: Vec<String> = Entity::find()
					.filter(Column::Uuid.ne(uuid))
					.all(db)
					.await?
					.iter()
					.map(|d| d.slug.clone())
					.collect();

				// A snapshot can echo the suffix a peer assigned to this device.
				// Keep its address here if that alias is taken, or each round adds a suffix.
				let slug_to_use = match &existing_device {
					Some(device)
						if entry.change_type == ChangeType::Insert
							&& slug_from_data
								.strip_prefix(device.slug.as_str())
								.and_then(|suffix| suffix.strip_prefix('-'))
								.and_then(|n| n.parse::<u32>().ok())
								.is_some_and(|n| n >= 2)
							&& conflicting_slugs.contains(&slug_from_data) =>
					{
						device.slug.clone()
					}
					_ => crate::library::Library::ensure_unique_slug(
						&slug_from_data,
						&conflicting_slugs,
					),
				};

				if slug_to_use != slug_from_data {
					tracing::debug!(
						"[DEVICE_SYNC] Slug '{}' is taken by another device, using '{}'",
						slug_from_data,
						slug_to_use
					);
				} else if let Some(existing) = &existing_device {
					if existing.slug != slug_to_use {
						tracing::debug!(
							"[DEVICE_SYNC] Updating existing device, accepting slug change: {} -> {}",
							existing.slug,
							slug_to_use
						);
					}
				}

				// Build ActiveModel for upsert
				let active = ActiveModel {
					id: NotSet,
					uuid: Set(uuid),
					name: Set(serde_json::from_value(
						data.get("name")
							.cloned()
							.unwrap_or(serde_json::Value::String("Unknown".to_string())),
					)
					.unwrap_or_else(|_| "Unknown".to_string())),
					slug: Set(slug_to_use),
					os: Set(serde_json::from_value(
						data.get("os")
							.cloned()
							.unwrap_or(serde_json::Value::String("Unknown".to_string())),
					)
					.unwrap_or_else(|_| "Unknown".to_string())),
					os_version: Set(data
						.get("os_version")
						.filter(|v| !v.is_null())
						.map(|v| {
							serde_json::from_value::<String>(v.clone()).map_err(|e| {
								sea_orm::DbErr::Custom(format!("Invalid os_version: {}", e))
							})
						})
						.transpose()?),
					hardware_model: Set(data
						.get("hardware_model")
						.filter(|v| !v.is_null())
						.map(|v| {
							serde_json::from_value::<String>(v.clone()).map_err(|e| {
								sea_orm::DbErr::Custom(format!("Invalid hardware_model: {}", e))
							})
						})
						.transpose()?),
					cpu_model: Set(data
						.get("cpu_model")
						.filter(|v| !v.is_null())
						.map(|v| {
							serde_json::from_value::<String>(v.clone()).map_err(|e| {
								sea_orm::DbErr::Custom(format!("Invalid cpu_model: {}", e))
							})
						})
						.transpose()?),
					cpu_architecture: Set(data
						.get("cpu_architecture")
						.filter(|v| !v.is_null())
						.map(|v| {
							serde_json::from_value::<String>(v.clone()).map_err(|e| {
								sea_orm::DbErr::Custom(format!("Invalid cpu_architecture: {}", e))
							})
						})
						.transpose()?),
					cpu_cores_physical: Set(data
						.get("cpu_cores_physical")
						.filter(|v| !v.is_null())
						.map(|v| {
							serde_json::from_value::<u32>(v.clone()).map_err(|e| {
								sea_orm::DbErr::Custom(format!("Invalid cpu_cores_physical: {}", e))
							})
						})
						.transpose()?),
					cpu_cores_logical: Set(data
						.get("cpu_cores_logical")
						.filter(|v| !v.is_null())
						.map(|v| {
							serde_json::from_value::<u32>(v.clone()).map_err(|e| {
								sea_orm::DbErr::Custom(format!("Invalid cpu_cores_logical: {}", e))
							})
						})
						.transpose()?),
					cpu_frequency_mhz: Set(data
						.get("cpu_frequency_mhz")
						.filter(|v| !v.is_null())
						.map(|v| {
							serde_json::from_value::<i64>(v.clone()).map_err(|e| {
								sea_orm::DbErr::Custom(format!("Invalid cpu_frequency_mhz: {}", e))
							})
						})
						.transpose()?),
					memory_total_bytes: Set(data
						.get("memory_total_bytes")
						.filter(|v| !v.is_null())
						.map(|v| {
							serde_json::from_value::<i64>(v.clone()).map_err(|e| {
								sea_orm::DbErr::Custom(format!("Invalid memory_total_bytes: {}", e))
							})
						})
						.transpose()?),
					form_factor: Set(data
						.get("form_factor")
						.filter(|v| !v.is_null())
						.map(|v| {
							serde_json::from_value::<String>(v.clone()).map_err(|e| {
								sea_orm::DbErr::Custom(format!("Invalid form_factor: {}", e))
							})
						})
						.transpose()?),
					manufacturer: Set(data
						.get("manufacturer")
						.filter(|v| !v.is_null())
						.map(|v| {
							serde_json::from_value::<String>(v.clone()).map_err(|e| {
								sea_orm::DbErr::Custom(format!("Invalid manufacturer: {}", e))
							})
						})
						.transpose()?),
					gpu_models: Set(data
						.get("gpu_models")
						.filter(|v| !v.is_null())
						.map(|v| {
							serde_json::from_value::<Json>(v.clone()).map_err(|e| {
								sea_orm::DbErr::Custom(format!("Invalid gpu_models: {}", e))
							})
						})
						.transpose()?),
					boot_disk_type: Set(data
						.get("boot_disk_type")
						.filter(|v| !v.is_null())
						.map(|v| {
							serde_json::from_value::<String>(v.clone()).map_err(|e| {
								sea_orm::DbErr::Custom(format!("Invalid boot_disk_type: {}", e))
							})
						})
						.transpose()?),
					boot_disk_capacity_bytes: Set(data
						.get("boot_disk_capacity_bytes")
						.filter(|v| !v.is_null())
						.map(|v| {
							serde_json::from_value::<i64>(v.clone()).map_err(|e| {
								sea_orm::DbErr::Custom(format!(
									"Invalid boot_disk_capacity_bytes: {}",
									e
								))
							})
						})
						.transpose()?),
					swap_total_bytes: Set(data
						.get("swap_total_bytes")
						.filter(|v| !v.is_null())
						.map(|v| {
							serde_json::from_value::<i64>(v.clone()).map_err(|e| {
								sea_orm::DbErr::Custom(format!("Invalid swap_total_bytes: {}", e))
							})
						})
						.transpose()?),
					network_addresses: Set(serde_json::from_value(
						data.get("network_addresses")
							.cloned()
							.unwrap_or(serde_json::json!([])),
					)
					.map_err(|e| {
						sea_orm::DbErr::Custom(format!("Invalid network_addresses: {}", e))
					})?),
					is_online: Set(serde_json::from_value(
						data.get("is_online")
							.cloned()
							.unwrap_or(serde_json::Value::Bool(false)),
					)
					.unwrap_or(false)),
					last_seen_at: Set(serde_json::from_value(
						data.get("last_seen_at").cloned().unwrap_or_else(|| {
							serde_json::json!(crate::timestamp::Timestamp::now())
						}),
					)
					.unwrap_or_else(|_| crate::timestamp::Timestamp::now().into())),
					capabilities: Set(serde_json::from_value(
						data.get("capabilities")
							.cloned()
							.unwrap_or(serde_json::json!({})),
					)
					.map_err(|e| sea_orm::DbErr::Custom(format!("Invalid capabilities: {}", e)))?),
					created_at: Set(crate::timestamp::Timestamp::now().into()),
					updated_at: Set(crate::timestamp::Timestamp::now().into()),
					sync_enabled: Set(serde_json::from_value(
						data.get("sync_enabled")
							.cloned()
							.unwrap_or(serde_json::Value::Bool(true)),
					)
					.unwrap_or(true)),
				};

				// Idempotent upsert: insert or update based on UUID
				Entity::insert(active)
					.on_conflict(
						sea_orm::sea_query::OnConflict::column(Column::Uuid)
							.update_columns([
								Column::Name,
								Column::Slug, // Now updated on conflict to allow slug changes
								Column::Os,
								Column::OsVersion,
								Column::HardwareModel,
								Column::CpuModel,
								Column::CpuArchitecture,
								Column::CpuCoresPhysical,
								Column::CpuCoresLogical,
								Column::CpuFrequencyMhz,
								Column::MemoryTotalBytes,
								Column::FormFactor,
								Column::Manufacturer,
								Column::GpuModels,
								Column::BootDiskType,
								Column::BootDiskCapacityBytes,
								Column::SwapTotalBytes,
								Column::NetworkAddresses,
								Column::IsOnline,
								Column::LastSeenAt,
								Column::Capabilities,
								Column::UpdatedAt,
								Column::SyncEnabled,
							])
							.to_owned(),
					)
					.exec(db)
					.await?;
			}

			ChangeType::Delete => {
				// A device removed from the library takes its locations, entries and volumes
				// along; deleting only the row fails on `locations.device_id`. The device that
				// was removed keeps its own data: another device removing it says nothing about
				// what it holds.
				if entry.record_uuid == crate::device::get_current_device_id() {
					tracing::info!(
						"[DEVICE_SYNC] Another device removed this device from the library; keeping local data"
					);
					return Ok(());
				}
				tracing::debug!("[DEVICE_SYNC] Deleting device: uuid={}", entry.record_uuid);
				let txn = crate::infra::db::begin_write(db).await?;
				let removed =
					crate::library::device_removal::remove_device_records(&txn, entry.record_uuid)
						.await?;
				txn.commit().await?;
				tracing::info!(
					device = %entry.record_uuid,
					locations = removed.locations,
					volumes = removed.volumes,
					"[DEVICE_SYNC] Removed a device another device removed from the library"
				);
			}
		}

		Ok(())
	}
}

// Register with sync system via inventory as shared resource
crate::register_syncable_shared!(Model, "device", "devices");

#[cfg(test)]
mod tests {
	use super::*;
	use crate::infra::sync::{ChangeType, SharedChangeEntry, Syncable, HLC};
	use sea_orm::{ConnectionTrait, Database};

	async fn memory_db() -> DatabaseConnection {
		let db = Database::connect("sqlite::memory:").await.unwrap();
		db.execute_unprepared(
			r#"
			CREATE TABLE devices (
				id INTEGER PRIMARY KEY AUTOINCREMENT,
				uuid BLOB NOT NULL UNIQUE,
				name TEXT NOT NULL,
				slug TEXT NOT NULL UNIQUE,
				os TEXT NOT NULL,
				os_version TEXT,
				hardware_model TEXT,
				cpu_model TEXT,
				cpu_architecture TEXT,
				cpu_cores_physical INTEGER,
				cpu_cores_logical INTEGER,
				cpu_frequency_mhz INTEGER,
				memory_total_bytes INTEGER,
				form_factor TEXT,
				manufacturer TEXT,
				gpu_models TEXT,
				boot_disk_type TEXT,
				boot_disk_capacity_bytes INTEGER,
				swap_total_bytes INTEGER,
				network_addresses TEXT NOT NULL DEFAULT '[]',
				is_online BOOLEAN NOT NULL DEFAULT 0,
				last_seen_at TEXT NOT NULL,
				capabilities TEXT NOT NULL DEFAULT '{}',
				created_at TEXT NOT NULL,
				updated_at TEXT NOT NULL,
				sync_enabled BOOLEAN NOT NULL DEFAULT 1
			);
			"#,
		)
		.await
		.unwrap();
		db
	}

	async fn insert_device(db: &DatabaseConnection, uuid: Uuid, name: &str, slug: &str) {
		db.execute_unprepared(&format!(
			"INSERT INTO devices (uuid, name, slug, os, network_addresses, is_online, \
			 last_seen_at, capabilities, created_at, updated_at, sync_enabled) VALUES \
			 (x'{uuid}', '{name}', '{slug}', 'Linux', '[]', 0, '2026-01-01 00:00:00', '{{}}', \
			 '2026-01-01 00:00:00', '2026-01-01 00:00:00', 1)",
			uuid = uuid.simple()
		))
		.await
		.unwrap();
	}

	fn shared_change(uuid: Uuid, name: &str, slug: &str) -> SharedChangeEntry {
		SharedChangeEntry {
			hlc: HLC {
				timestamp: 1,
				counter: 0,
				device_id: uuid,
			},
			model_type: Model::SYNC_MODEL.to_string(),
			record_uuid: uuid,
			change_type: ChangeType::Insert,
			data: serde_json::json!({
				"uuid": uuid,
				"name": name,
				"slug": slug,
				"os": "Linux",
				"network_addresses": [],
				"is_online": false,
				"last_seen_at": "2026-01-01T00:00:00Z",
				"capabilities": {},
				"sync_enabled": true,
			}),
		}
	}

	async fn slug_of(db: &DatabaseConnection, uuid: Uuid) -> String {
		Entity::find()
			.filter(Column::Uuid.eq(uuid))
			.one(db)
			.await
			.unwrap()
			.unwrap()
			.slug
	}

	/// Two devices installed on machines with the same hostname share a slug base.
	/// Accepting the incoming slug verbatim used to violate the UNIQUE index and
	/// abort the whole shared-change apply, leaving the peer with no data.
	#[tokio::test]
	async fn incoming_slug_taken_by_another_device_is_renamed() {
		let db = memory_db().await;
		let local = Uuid::new_v4();
		let remote = Uuid::new_v4();

		insert_device(&db, local, "alice", "archlinux").await;
		insert_device(&db, remote, "bob", "bob").await;

		Model::apply_shared_change(shared_change(remote, "bob", "archlinux"), &db)
			.await
			.expect("apply must not fail on a slug already held by another device");

		assert_eq!(slug_of(&db, local).await, "archlinux");
		assert_eq!(slug_of(&db, remote).await, "archlinux-2");
	}

	#[tokio::test]
	async fn a_snapshot_cannot_append_a_second_suffix_to_a_colliding_slug() {
		let db = memory_db().await;
		let local = Uuid::new_v4();
		let remote = Uuid::new_v4();
		insert_device(&db, local, "Local", "studio").await;
		insert_device(&db, remote, "Remote", "studio-2").await;

		for (id, slug) in [(local, "studio-2"), (remote, "studio"), (local, "studio-2")] {
			Model::apply_shared_change(shared_change(id, "Updated", slug), &db)
				.await
				.unwrap();
		}
		assert_eq!(slug_of(&db, local).await, "studio");
		assert_eq!(slug_of(&db, remote).await, "studio-2");
		Model::apply_shared_change(shared_change(remote, "Updated", "desk"), &db)
			.await
			.unwrap();
		assert_eq!(slug_of(&db, remote).await, "desk");
	}

	/// Re-applying the same record must not keep renaming it.
	#[tokio::test]
	async fn reapplying_own_slug_is_idempotent() {
		let db = memory_db().await;
		let device = Uuid::new_v4();
		insert_device(&db, device, "alice", "archlinux").await;

		for _ in 0..3 {
			Model::apply_shared_change(shared_change(device, "alice", "archlinux"), &db)
				.await
				.unwrap();
			assert_eq!(slug_of(&db, device).await, "archlinux");
		}
	}
}
