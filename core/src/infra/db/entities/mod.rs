//! Sea-ORM entity definitions
//!
//! These map our domain models to database tables.

pub mod audio_media_data;
pub mod cloud_credential;
pub mod cloud_sync_pair;
pub mod content_identity;
pub mod content_kind;
pub mod device;
pub mod device_state_tombstone;
pub mod directory_paths;
pub mod entry;
pub mod entry_closure;
pub mod image_media_data;
pub mod location;
pub mod mime_type;
pub mod user_metadata;

// Tagging system
pub mod tag;
pub mod tag_closure;
pub mod tag_relationship;
pub mod tag_usage_pattern;
pub mod user_metadata_tag;

pub mod audit_log;
pub mod collection;
pub mod collection_entry;
pub mod indexer_rule;
pub mod sidecar;
pub mod sidecar_availability;
pub mod sync_conduit;
pub mod sync_generation;
pub mod video_media_data;
pub mod volume;
pub mod wing;
pub mod wing_group;
pub mod wing_item;

// Re-export all entities
pub use audio_media_data::Entity as AudioMediaData;
pub use audit_log::Entity as AuditLog;
pub use cloud_credential::Entity as CloudCredential;
pub use collection::Entity as Collection;
pub use collection_entry::Entity as CollectionEntry;
pub use content_identity::Entity as ContentIdentity;
pub use device::Entity as Device;
pub use device_state_tombstone::Entity as DeviceStateTombstone;
pub use directory_paths::Entity as DirectoryPaths;
pub use entry::Entity as Entry;
pub use entry_closure::Entity as EntryClosure;
pub use image_media_data::Entity as ImageMediaData;
pub use indexer_rule::Entity as IndexerRule;
pub use location::Entity as Location;
pub use sidecar::Entity as Sidecar;
pub use sidecar_availability::Entity as SidecarAvailability;
pub use sync_conduit::Entity as SyncConduit;
pub use sync_generation::Entity as SyncGeneration;
pub use user_metadata::Entity as UserMetadata;
pub use video_media_data::Entity as VideoMediaData;
pub use volume::Entity as Volume;
pub use wing::Entity as Wing;
pub use wing_group::Entity as WingGroup;
pub use wing_item::Entity as WingItem;

// Tagging entities
pub use tag::Entity as Tag;
pub use tag_closure::Entity as TagClosure;
pub use tag_relationship::Entity as TagRelationship;
pub use tag_usage_pattern::Entity as TagUsagePattern;
pub use user_metadata_tag::Entity as UserMetadataTag;

// Re-export active models for easy access
pub use audio_media_data::ActiveModel as AudioMediaDataActive;
pub use audit_log::ActiveModel as AuditLogActive;
pub use cloud_credential::ActiveModel as CloudCredentialActive;
pub use collection::ActiveModel as CollectionActive;
pub use collection_entry::ActiveModel as CollectionEntryActive;
pub use content_identity::ActiveModel as ContentIdentityActive;
pub use device::ActiveModel as DeviceActive;
pub use device_state_tombstone::ActiveModel as DeviceStateTombstoneActive;
pub use directory_paths::ActiveModel as DirectoryPathsActive;
pub use entry::ActiveModel as EntryActive;
pub use entry_closure::ActiveModel as EntryClosureActive;
pub use image_media_data::ActiveModel as ImageMediaDataActive;
pub use indexer_rule::ActiveModel as IndexerRuleActive;
pub use location::ActiveModel as LocationActive;
pub use sidecar::ActiveModel as SidecarActive;
pub use sidecar_availability::ActiveModel as SidecarAvailabilityActive;
pub use sync_conduit::ActiveModel as SyncConduitActive;
pub use sync_generation::ActiveModel as SyncGenerationActive;
pub use user_metadata::ActiveModel as UserMetadataActive;
pub use video_media_data::ActiveModel as VideoMediaDataActive;
pub use volume::ActiveModel as VolumeActive;
pub use wing::ActiveModel as WingActive;
pub use wing_group::ActiveModel as WingGroupActive;
pub use wing_item::ActiveModel as WingItemActive;

// Tagging active models
pub use tag::ActiveModel as TagActive;
pub use tag_closure::ActiveModel as TagClosureActive;
pub use tag_relationship::ActiveModel as TagRelationshipActive;
pub use tag_usage_pattern::ActiveModel as TagUsagePatternActive;
pub use user_metadata_tag::ActiveModel as UserMetadataTagActive;

/// Reads one optional field of a synced row, treating a missing field as `null`.
///
/// A peer can send a value of the wrong type; this returns an error that names
/// the field instead of panicking while the change is applied.
pub(crate) fn sync_field<T: serde::de::DeserializeOwned>(
	data: &serde_json::Map<String, serde_json::Value>,
	name: &str,
) -> Result<T, sea_orm::DbErr> {
	serde_json::from_value(data.get(name).cloned().unwrap_or(serde_json::Value::Null))
		.map_err(|e| sea_orm::DbErr::Custom(format!("Invalid {name}: {e}")))
}

/// Reads one field of a synced row, using `default` when the field is missing.
///
/// Like [`sync_field`], a value of the wrong type is an error that names the field.
pub(crate) fn sync_field_or<T: serde::de::DeserializeOwned>(
	data: &serde_json::Map<String, serde_json::Value>,
	name: &str,
	default: serde_json::Value,
) -> Result<T, sea_orm::DbErr> {
	serde_json::from_value(data.get(name).cloned().unwrap_or(default))
		.map_err(|e| sea_orm::DbErr::Custom(format!("Invalid {name}: {e}")))
}
