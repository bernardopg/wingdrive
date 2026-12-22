use std::{collections::HashMap, sync::Arc};

use ::time::Duration;
use sea_orm::{
	ActiveModelTrait, ColumnTrait, DatabaseConnection, EntityTrait, ModelTrait, QueryFilter, Set,
};
use serde_json::{json, Value};
use tempfile::TempDir;
use uuid::Uuid;

use wing_core::infra::{
	db::entities::{collection, collection_entry, entry, tag, tag_closure, tag_relationship},
	sync::{
		apply_shared_change,
		registry::{batch_lookup_ids_by_uuids, batch_lookup_uuids_by_ids, query_all_shared_models},
		ChangeType, Syncable,
	},
};

use super::{create_library, shared_change};

async fn insert_entry(db: &DatabaseConnection, uuid: Option<Uuid>, name: &str) -> entry::Model {
	let at = wing_core::timestamp::Timestamp::from_timestamp(1_750_000_000, 0).unwrap();
	entry::ActiveModel {
		uuid: Set(uuid),
		name: Set(name.to_owned()),
		kind: Set(0),
		size: Set(10),
		aggregate_size: Set(0),
		child_count: Set(0),
		file_count: Set(0),
		created_at: Set(at),
		modified_at: Set(at),
		..Default::default()
	}
	.insert(db)
	.await
	.unwrap()
}

async fn insert_collection(db: &Arc<DatabaseConnection>, uuid: Uuid) -> collection::Model {
	apply_shared_change(
		shared_change::<collection::Model>(
			uuid,
			ChangeType::Insert,
			json!({"uuid": uuid, "name": "Field notes", "description": "First draft"}),
		),
		db.clone(),
	)
	.await
	.unwrap();
	let id = collection::Model::lookup_id_by_uuid(uuid, db)
		.await
		.unwrap()
		.unwrap();
	collection::Entity::find_by_id(id)
		.one(db.as_ref())
		.await
		.unwrap()
		.unwrap()
}

#[tokio::test]
async fn collection_membership_backfill_maps_foreign_keys_and_apply_preserves_local_rows() {
	let dir = TempDir::new().unwrap();
	let db = create_library(&dir).await;
	let conn = Arc::new(db.conn().clone());
	let collection_uuid = Uuid::from_u128(10);
	let entry_uuid = Uuid::from_u128(11);
	let link_uuid = Uuid::from_u128(12);
	let missing = Uuid::from_u128(13);
	let collection = insert_collection(&conn, collection_uuid).await;
	let entry = insert_entry(&conn, Some(entry_uuid), "notes.txt").await;
	assert_eq!(collection.name, "Field notes");
	assert_eq!(collection.description.as_deref(), Some("First draft"));
	assert_eq!(
		batch_lookup_ids_by_uuids(
			"collection",
			[collection_uuid, missing].into(),
			conn.clone()
		)
		.await
		.unwrap(),
		HashMap::from([(collection_uuid, collection.id)])
	);
	assert_eq!(
		batch_lookup_uuids_by_ids("collection", [collection.id, -1].into(), conn.clone())
			.await
			.unwrap(),
		HashMap::from([(collection.id, collection_uuid)])
	);
	assert!(
		batch_lookup_ids_by_uuids("collection", Default::default(), conn.clone())
			.await
			.unwrap()
			.is_empty()
	);
	assert!(
		batch_lookup_uuids_by_ids("collection", Default::default(), conn.clone())
			.await
			.unwrap()
			.is_empty()
	);
	assert_eq!(
		collection::Model::lookup_uuid_by_id(collection.id, &conn)
			.await
			.unwrap(),
		Some(collection_uuid)
	);

	let mut payload = json!({
		"uuid": link_uuid, "collection_uuid": collection_uuid, "entry_uuid": entry_uuid,
		"added_at": "2025-06-01T12:30:00Z", "version": 1
	});
	apply_shared_change(
		shared_change::<collection_entry::Model>(link_uuid, ChangeType::Insert, payload.clone()),
		conn.clone(),
	)
	.await
	.unwrap();
	let members = collection
		.find_related(entry::Entity)
		.all(conn.as_ref())
		.await
		.unwrap();
	assert_eq!(members.as_slice(), std::slice::from_ref(&entry));
	payload["version"] = json!(2);
	apply_shared_change(
		shared_change::<collection_entry::Model>(link_uuid, ChangeType::Update, payload.clone()),
		conn.clone(),
	)
	.await
	.unwrap();

	let link = collection_entry::Entity::find_by_id((collection.id, entry.id))
		.one(conn.as_ref())
		.await
		.unwrap()
		.unwrap();
	assert_eq!(link.uuid, link_uuid);
	assert_eq!(link.version, 2);
	let cutoff = link.updated_at.min(collection.updated_at);
	let rows = query_all_shared_models(Some(cutoff), 10, conn.clone())
		.await
		.unwrap();
	assert_eq!(
		rows["collection"][0].1,
		json!({
			"uuid": collection_uuid, "name": "Field notes", "description": "First draft"
		})
	);
	payload["updated_at"] = json!(link.updated_at);
	assert_eq!(
		rows["collection_entry"],
		[(link_uuid, payload, link.updated_at)]
	);
	assert!(query_all_shared_models(
		Some(wing_core::timestamp::Timestamp::now() + Duration::days(1)),
		10,
		conn.clone()
	)
	.await
	.unwrap()
	.is_empty());

	apply_shared_change(
		shared_change::<collection_entry::Model>(link_uuid, ChangeType::Delete, Value::Null),
		conn.clone(),
	)
	.await
	.unwrap();
	assert!(collection
		.find_related(entry::Entity)
		.all(conn.as_ref())
		.await
		.unwrap()
		.is_empty());
	assert!(entry::Entity::find_by_id(entry.id)
		.one(conn.as_ref())
		.await
		.unwrap()
		.is_some());
	apply_shared_change(
		shared_change::<collection::Model>(collection_uuid, ChangeType::Delete, Value::Null),
		conn.clone(),
	)
	.await
	.unwrap();
	assert_eq!(
		collection::Model::lookup_id_by_uuid(collection_uuid, &conn)
			.await
			.unwrap(),
		None
	);
}

#[tokio::test]
async fn collection_backfill_skips_membership_without_a_portable_entry_id() {
	let dir = TempDir::new().unwrap();
	let db = create_library(&dir).await;
	let conn = Arc::new(db.conn().clone());
	let collection = insert_collection(&conn, Uuid::from_u128(10)).await;
	let entry = insert_entry(&conn, None, "legacy.txt").await;
	let stable_entry_uuid = Uuid::from_u128(11);
	let stable_entry = insert_entry(&conn, Some(stable_entry_uuid), "portable.txt").await;
	let at = wing_core::timestamp::Timestamp::from_timestamp(1_750_000_000, 0).unwrap();
	let unportable_link = Uuid::from_u128(12);
	let portable_link = Uuid::from_u128(13);
	for (uuid, entry_id) in [
		(unportable_link, entry.id),
		(portable_link, stable_entry.id),
	] {
		collection_entry::ActiveModel {
			collection_id: Set(collection.id),
			entry_id: Set(entry_id),
			uuid: Set(uuid),
			version: Set(1),
			added_at: Set(at),
			updated_at: Set(at),
		}
		.insert(conn.as_ref())
		.await
		.unwrap();
	}

	let rows = query_all_shared_models(Some(at), 10, conn.clone())
		.await
		.unwrap();
	let links = &rows["collection_entry"];
	assert_eq!(links.len(), 1, "{links:?}");
	assert_eq!(links[0].0, portable_link);
	assert_eq!(links[0].1["entry_uuid"], json!(stable_entry_uuid));
	assert!(links[0].1.get("entry_id").is_none());
	assert!(
		collection_entry::Entity::find_by_id((collection.id, entry.id))
			.one(conn.as_ref())
			.await
			.unwrap()
			.is_some()
	);
}

#[tokio::test]
async fn tag_relationship_backfill_and_rebuild_preserve_hierarchy() {
	let dir = TempDir::new().unwrap();
	let db = create_library(&dir).await;
	let conn = Arc::new(db.conn().clone());
	let at = wing_core::timestamp::Timestamp::from_timestamp(1_750_000_000, 0).unwrap();
	let mut tags = Vec::new();
	for (id, name) in [(20, "project"), (21, "proposal"), (22, "figures")] {
		tags.push(
			tag::ActiveModel {
				uuid: Set(Uuid::from_u128(id)),
				canonical_name: Set(name.to_owned()),
				created_at: Set(at),
				updated_at: Set(at),
				..Default::default()
			}
			.insert(conn.as_ref())
			.await
			.unwrap(),
		);
	}
	let parent = &tags[0];
	let child = &tags[1];
	let grandchild = &tags[2];
	let first_link = Uuid::from_u128(23);
	let second_link = Uuid::from_u128(24);
	let third_link = Uuid::from_u128(25);
	for (uuid, parent, child, relationship_type) in [
		(first_link, parent, child, "parent_child"),
		(second_link, child, grandchild, "parent_child"),
		(third_link, grandchild, parent, "related"),
	] {
		apply_shared_change(
			shared_change::<tag_relationship::Model>(
				uuid,
				ChangeType::Insert,
				json!({
					"uuid": uuid, "parent_tag_uuid": parent.uuid, "child_tag_uuid": child.uuid,
					"relationship_type": relationship_type, "strength": 0.5, "version": 1
				}),
			),
			conn.clone(),
		)
		.await
		.unwrap();
	}

	tag_relationship::Model::post_backfill_rebuild(&conn)
		.await
		.unwrap();
	let path = tag_closure::Entity::find_by_id((parent.id, grandchild.id))
		.one(conn.as_ref())
		.await
		.unwrap()
		.unwrap();
	assert_eq!(path.depth, 2);
	assert_eq!(path.path_strength, 0.25);
	assert!(tag_closure::Entity::find_by_id((grandchild.id, parent.id))
		.one(conn.as_ref())
		.await
		.unwrap()
		.is_none());
	let row = tag_relationship::Entity::find()
		.filter(tag_relationship::Column::Uuid.eq(first_link))
		.one(conn.as_ref())
		.await
		.unwrap()
		.unwrap();
	assert_eq!(
		row.find_related(tag::Entity)
			.one(conn.as_ref())
			.await
			.unwrap(),
		Some(parent.clone())
	);
	assert_eq!(row.normalized_strength(), 0.5);
	assert!(!row.would_create_cycle());

	let rows = query_all_shared_models(Some(parent.created_at), 10, conn.clone())
		.await
		.unwrap();
	let links = &rows["tag_relationship"];
	assert_eq!(links.len(), 3);
	let first = &links.iter().find(|link| link.0 == first_link).unwrap().1;
	assert_eq!(first["parent_tag_uuid"], json!(parent.uuid));
	assert_eq!(first["child_tag_uuid"], json!(child.uuid));
	assert_eq!(first["relationship_type"], "parent_child");
	assert!(first.get("parent_tag_id").is_none());

	apply_shared_change(
		shared_change::<tag_relationship::Model>(first_link, ChangeType::Delete, Value::Null),
		conn.clone(),
	)
	.await
	.unwrap();
	tag_relationship::Model::post_backfill_rebuild(&conn)
		.await
		.unwrap();
	assert!(tag_closure::Entity::find_by_id((parent.id, grandchild.id))
		.one(conn.as_ref())
		.await
		.unwrap()
		.is_none());
	assert!(tag_closure::Entity::find_by_id((child.id, grandchild.id))
		.one(conn.as_ref())
		.await
		.unwrap()
		.unwrap()
		.is_direct_relationship());
}
