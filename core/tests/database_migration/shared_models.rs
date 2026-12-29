//! Sync round trips for wings, tags, user metadata, devices and locations on a
//! disposable library database.

use std::{collections::HashMap, sync::Arc};

use ::time::Duration;
use sea_orm::{ActiveModelTrait, ColumnTrait, DatabaseConnection, EntityTrait, QueryFilter, Set};
use serde_json::{json, Value};
use tempfile::TempDir;
use uuid::Uuid;

use wing_core::infra::{
	db::entities::{
		audit_log, content_identity, device, entry, location, tag, user_metadata,
		user_metadata_tag, wing, wing_group, wing_item,
	},
	sync::{
		apply_shared_change,
		registry::{
			apply_state, batch_lookup_ids_by_uuids, batch_lookup_uuids_by_ids, deletion_state,
			query_device_state,
		},
		ApplyError, ChangeType, Syncable,
	},
};

use super::{create_library, shared_change};

fn at(seconds: i64) -> wing_core::timestamp::Timestamp {
	wing_core::timestamp::Timestamp::from_timestamp(1_750_000_000 + seconds, 0).unwrap()
}

async fn apply<M: Syncable>(
	db: &Arc<DatabaseConnection>,
	uuid: Uuid,
	change: ChangeType,
	data: Value,
) -> Result<(), ApplyError> {
	apply_shared_change(shared_change::<M>(uuid, change, data), db.clone()).await
}

fn assert_rejected(result: Result<(), ApplyError>, needle: &str) {
	match result {
		Err(ApplyError::DatabaseError(message)) => assert!(
			message.contains(needle),
			"expected an error naming {needle:?}, got {message:?}"
		),
		other => panic!("expected a database error naming {needle:?}, got {other:?}"),
	}
}

fn wing_payload(uuid: Uuid, name: &str, order: i32, updated: i64) -> Value {
	json!({
		"uuid": uuid, "name": name, "icon": "Folder", "color": "#3366ff", "order": order,
		"created_at": at(0), "updated_at": at(updated)
	})
}

#[tokio::test]
async fn wing_groups_and_items_sync_through_the_wing_uuid() {
	let dir = TempDir::new().unwrap();
	let db = create_library(&dir).await;
	let conn = Arc::new(db.conn().clone());
	let wing_uuid = Uuid::from_u128(0x100);
	let other_wing_uuid = Uuid::from_u128(0x101);
	let group_uuid = Uuid::from_u128(0x200);
	let item_uuid = Uuid::from_u128(0x300);
	let entry_uuid = Uuid::from_u128(0x400);

	apply::<wing::Model>(
		&conn,
		wing_uuid,
		ChangeType::Insert,
		wing_payload(wing_uuid, "Work", 0, 10),
	)
	.await
	.unwrap();
	apply::<wing::Model>(
		&conn,
		other_wing_uuid,
		ChangeType::Insert,
		wing_payload(other_wing_uuid, "Home", 1, 20),
	)
	.await
	.unwrap();
	// An update keeps the row and its local id and changes the synced columns.
	apply::<wing::Model>(
		&conn,
		wing_uuid,
		ChangeType::Update,
		wing_payload(wing_uuid, "Work 2026", 3, 30),
	)
	.await
	.unwrap();
	let wings = wing::Entity::find().all(conn.as_ref()).await.unwrap();
	assert_eq!(wings.len(), 2);
	let work = wings.iter().find(|w| w.uuid == wing_uuid).unwrap();
	assert_eq!((work.name.as_str(), work.order), ("Work 2026", 3));
	assert_eq!(work.version(), at(30).timestamp());

	// Backfill pages are ordered by update time and resume after the cursor.
	let page = wing::Model::query_for_sync(None, Some(at(15)), None, 10, &conn)
		.await
		.unwrap();
	assert_eq!(
		page.iter().map(|(uuid, _, _)| *uuid).collect::<Vec<_>>(),
		vec![other_wing_uuid, wing_uuid]
	);
	assert!(page[0].1.get("id").is_none());
	let after_cursor =
		wing::Model::query_for_sync(None, None, Some((at(20), other_wing_uuid)), 10, &conn)
			.await
			.unwrap();
	assert_eq!(after_cursor.len(), 1);
	assert_eq!(after_cursor[0].0, wing_uuid);

	// A group arrives with the wing's UUID and is stored against the local wing id.
	let group_payload = json!({
		"uuid": group_uuid, "space_uuid": wing_uuid, "name": "Projects",
		"group_type": "\"Custom\"", "is_collapsed": false, "order": 1,
		"created_at": at(40)
	});
	apply::<wing_group::Model>(&conn, group_uuid, ChangeType::Insert, group_payload)
		.await
		.unwrap();
	let group = wing_group::Entity::find()
		.filter(wing_group::Column::Uuid.eq(group_uuid))
		.one(conn.as_ref())
		.await
		.unwrap()
		.unwrap();
	assert_eq!(group.wing_id, work.id);
	assert_eq!(group.version(), at(40).timestamp());

	// Moving the group to another wing and collapsing it is an update.
	let other_wing_id = wing::Model::lookup_id_by_uuid(other_wing_uuid, &conn)
		.await
		.unwrap()
		.unwrap();
	apply::<wing_group::Model>(
		&conn,
		group_uuid,
		ChangeType::Update,
		json!({
			"uuid": group_uuid, "space_uuid": other_wing_uuid, "name": "Projects",
			"group_type": "\"Custom\"", "is_collapsed": true, "order": 4,
			"created_at": at(40)
		}),
	)
	.await
	.unwrap();
	let group = wing_group::Entity::find_by_id(group.id)
		.one(conn.as_ref())
		.await
		.unwrap()
		.unwrap();
	assert_eq!(
		(group.wing_id, group.is_collapsed, group.order),
		(other_wing_id, true, 4)
	);

	// Items reference both the wing and the group by UUID.
	apply::<wing_item::Model>(
		&conn,
		item_uuid,
		ChangeType::Insert,
		json!({
			"uuid": item_uuid, "space_uuid": other_wing_uuid, "group_uuid": group_uuid,
			"entry_uuid": entry_uuid, "item_type": "{\"Path\":{}}", "order": 0,
			"created_at": at(50)
		}),
	)
	.await
	.unwrap();
	let item = wing_item::Entity::find()
		.filter(wing_item::Column::Uuid.eq(item_uuid))
		.one(conn.as_ref())
		.await
		.unwrap()
		.unwrap();
	assert_eq!(item.wing_id, other_wing_id);
	assert_eq!(item.group_id, Some(group.id));
	assert_eq!(item.entry_uuid, Some(entry_uuid));
	assert_eq!(item.version(), at(50).timestamp());

	// Backfill sends the foreign keys as UUIDs, never as this device's integer ids.
	let groups = wing_group::Model::query_for_sync(None, None, None, 10, &conn)
		.await
		.unwrap();
	assert_eq!(groups.len(), 1);
	assert_eq!(
		groups[0].1["space_uuid"],
		json!(other_wing_uuid.to_string())
	);
	assert!(groups[0].1.get("space_id").is_none());
	let items = wing_item::Model::query_for_sync(None, Some(at(0)), None, 10, &conn)
		.await
		.unwrap();
	assert_eq!(items.len(), 1);
	assert_eq!(items[0].1["space_uuid"], json!(other_wing_uuid.to_string()));
	assert_eq!(items[0].1["group_uuid"], json!(group_uuid.to_string()));
	assert!(
		wing_item::Model::query_for_sync(None, None, Some((at(50), item_uuid)), 10, &conn)
			.await
			.unwrap()
			.is_empty()
	);
	assert!(
		wing_group::Model::query_for_sync(None, None, Some((at(40), group_uuid)), 10, &conn)
			.await
			.unwrap()
			.is_empty()
	);

	// The registry lookups resolve every model in both directions.
	for (model, uuid, id) in [
		("space", wing_uuid, work.id),
		("space_group", group_uuid, group.id),
		("space_item", item_uuid, item.id),
	] {
		assert_eq!(
			batch_lookup_ids_by_uuids(model, [uuid, Uuid::from_u128(1)].into(), conn.clone())
				.await
				.unwrap(),
			HashMap::from([(uuid, id)])
		);
		assert_eq!(
			batch_lookup_uuids_by_ids(model, [id, -1].into(), conn.clone())
				.await
				.unwrap(),
			HashMap::from([(id, uuid)])
		);
		assert!(
			batch_lookup_ids_by_uuids(model, Default::default(), conn.clone())
				.await
				.unwrap()
				.is_empty()
		);
		assert!(
			batch_lookup_uuids_by_ids(model, Default::default(), conn.clone())
				.await
				.unwrap()
				.is_empty()
		);
	}
	assert_eq!(
		wing_group::Model::lookup_uuid_by_id(group.id, &conn)
			.await
			.unwrap(),
		Some(group_uuid)
	);
	assert_eq!(
		wing_item::Model::lookup_id_by_uuid(item_uuid, &conn)
			.await
			.unwrap(),
		Some(item.id)
	);
	assert_eq!(
		wing_item::Model::lookup_uuid_by_id(item.id, &conn)
			.await
			.unwrap(),
		Some(item_uuid)
	);
	assert_eq!(
		wing_group::Model::lookup_id_by_uuid(Uuid::from_u128(9), &conn)
			.await
			.unwrap(),
		None
	);
	assert_eq!(
		wing::Model::lookup_uuid_by_id(work.id, &conn)
			.await
			.unwrap(),
		Some(wing_uuid)
	);

	// A group that names a wing this device does not have yet is refused, not
	// stored against a guessed id.
	assert_rejected(
		apply::<wing_group::Model>(
			&conn,
			Uuid::from_u128(0x201),
			ChangeType::Insert,
			json!({
				"uuid": Uuid::from_u128(0x201), "space_uuid": Uuid::from_u128(0x999),
				"name": "Orphan", "group_type": "\"Custom\"", "is_collapsed": false,
				"order": 0, "created_at": at(60)
			}),
		)
		.await,
		"FK mapping failed",
	);

	// Deletions remove the rows by UUID; a second deletion is harmless.
	for _ in 0..2 {
		apply::<wing_item::Model>(
			&conn,
			item_uuid,
			ChangeType::Delete,
			json!({"uuid": item_uuid}),
		)
		.await
		.unwrap();
	}
	apply::<wing_group::Model>(
		&conn,
		group_uuid,
		ChangeType::Delete,
		json!({"uuid": group_uuid}),
	)
	.await
	.unwrap();
	apply::<wing::Model>(
		&conn,
		wing_uuid,
		ChangeType::Delete,
		json!({"uuid": wing_uuid}),
	)
	.await
	.unwrap();
	assert!(wing_item::Entity::find()
		.all(conn.as_ref())
		.await
		.unwrap()
		.is_empty());
	assert!(wing_group::Entity::find()
		.all(conn.as_ref())
		.await
		.unwrap()
		.is_empty());
	assert_eq!(
		wing::Entity::find()
			.all(conn.as_ref())
			.await
			.unwrap()
			.iter()
			.map(|w| w.uuid)
			.collect::<Vec<_>>(),
		vec![other_wing_uuid]
	);
}

#[tokio::test]
async fn malformed_wing_changes_are_rejected_and_write_nothing() {
	let dir = TempDir::new().unwrap();
	let db = create_library(&dir).await;
	let conn = Arc::new(db.conn().clone());
	let wing_uuid = Uuid::from_u128(0x110);
	apply::<wing::Model>(
		&conn,
		wing_uuid,
		ChangeType::Insert,
		wing_payload(wing_uuid, "Base", 0, 0),
	)
	.await
	.unwrap();

	let id = Uuid::from_u128(0x111);
	let full_wing = wing_payload(id, "Broken", 0, 0);
	for (field, value, needle) in [
		("uuid", None, "Missing uuid"),
		("uuid", Some(json!(7)), "Invalid uuid"),
		("name", None, "Missing name"),
		("name", Some(json!(3)), "Invalid name"),
		("icon", None, "Missing icon"),
		("icon", Some(json!([])), "Invalid icon"),
		("color", None, "Missing color"),
		("color", Some(json!({})), "Invalid color"),
		("order", None, "Missing order"),
		("order", Some(json!("first")), "Invalid order"),
		("created_at", None, "Missing created_at"),
		("created_at", Some(json!("yesterday")), "Invalid created_at"),
		("updated_at", None, "Missing updated_at"),
		("updated_at", Some(json!(false)), "Invalid updated_at"),
	] {
		let mut payload = full_wing.clone();
		match value {
			Some(value) => payload[field] = value,
			None => {
				payload.as_object_mut().unwrap().remove(field);
			}
		}
		assert_rejected(
			apply::<wing::Model>(&conn, id, ChangeType::Insert, payload).await,
			needle,
		);
	}
	for change in [ChangeType::Insert, ChangeType::Delete] {
		assert_rejected(
			apply::<wing::Model>(&conn, id, change, json!(["not", "an", "object"])).await,
			"not an object",
		);
	}
	assert_rejected(
		apply::<wing::Model>(&conn, id, ChangeType::Delete, json!({})).await,
		"Missing uuid",
	);
	assert_rejected(
		apply::<wing::Model>(&conn, id, ChangeType::Delete, json!({"uuid": "x"})).await,
		"Invalid uuid",
	);

	let full_group = json!({
		"uuid": id, "space_uuid": wing_uuid, "name": "G", "group_type": "\"Custom\"",
		"is_collapsed": false, "order": 0, "created_at": at(0)
	});
	for (field, value, needle) in [
		("uuid", None, "Missing uuid"),
		("uuid", Some(json!(1)), "Invalid uuid"),
		("name", None, "Missing name"),
		("name", Some(json!(1)), "Invalid name"),
		("group_type", None, "Missing group_type"),
		("group_type", Some(json!(1)), "Invalid group_type"),
		("is_collapsed", None, "Missing is_collapsed"),
		("is_collapsed", Some(json!("no")), "Invalid is_collapsed"),
		("order", None, "Missing order"),
		("order", Some(json!(1.5)), "Invalid order"),
		("created_at", None, "Missing created_at"),
		("created_at", Some(json!(1)), "Invalid created_at"),
	] {
		let mut payload = full_group.clone();
		match value {
			Some(value) => payload[field] = value,
			None => {
				payload.as_object_mut().unwrap().remove(field);
			}
		}
		assert_rejected(
			apply::<wing_group::Model>(&conn, id, ChangeType::Insert, payload).await,
			needle,
		);
	}
	assert_rejected(
		apply::<wing_group::Model>(&conn, id, ChangeType::Delete, json!("text")).await,
		"not an object",
	);
	assert_rejected(
		apply::<wing_group::Model>(&conn, id, ChangeType::Delete, json!({"uuid": 4})).await,
		"Invalid uuid",
	);

	let full_item = json!({
		"uuid": id, "space_uuid": wing_uuid, "group_uuid": null, "entry_uuid": null,
		"item_type": "\"Overview\"", "order": 0, "created_at": at(0)
	});
	for (field, value, needle) in [
		("uuid", None, "Missing uuid"),
		("uuid", Some(json!(1)), "Invalid uuid"),
		("item_type", None, "Missing item_type"),
		("item_type", Some(json!(1)), "Invalid item_type"),
		("order", None, "Missing order"),
		("order", Some(json!("1")), "Invalid order"),
		("created_at", None, "Missing created_at"),
		("created_at", Some(json!([])), "Invalid created_at"),
	] {
		let mut payload = full_item.clone();
		match value {
			Some(value) => payload[field] = value,
			None => {
				payload.as_object_mut().unwrap().remove(field);
			}
		}
		assert_rejected(
			apply::<wing_item::Model>(&conn, id, ChangeType::Insert, payload).await,
			needle,
		);
	}
	assert_rejected(
		apply::<wing_item::Model>(&conn, id, ChangeType::Delete, json!(1)).await,
		"not an object",
	);
	assert_rejected(
		apply::<wing_item::Model>(&conn, id, ChangeType::Delete, json!({})).await,
		"Missing uuid",
	);

	// A wing-level item (no group) is valid.
	apply::<wing_item::Model>(&conn, id, ChangeType::Insert, full_item)
		.await
		.unwrap();
	let item = wing_item::Entity::find()
		.filter(wing_item::Column::Uuid.eq(id))
		.one(conn.as_ref())
		.await
		.unwrap()
		.unwrap();
	assert_eq!(item.group_id, None);
	assert_eq!(
		wing::Entity::find().all(conn.as_ref()).await.unwrap().len(),
		1
	);
	assert!(wing_group::Entity::find()
		.all(conn.as_ref())
		.await
		.unwrap()
		.is_empty());
}

fn tag_payload(uuid: Uuid, name: &str) -> Value {
	json!({
		"uuid": uuid, "canonical_name": name, "display_name": "Display",
		"formal_name": "Formal", "abbreviation": "AB", "aliases": ["alias"],
		"namespace": "work", "tag_type": "organizational", "color": "#ff0000",
		"icon": "Star", "description": "A tag", "is_organizational_anchor": true,
		"privacy_level": "archive", "search_weight": 50,
		"attributes": {"priority": 1}, "composition_rules": [],
		"created_by_device": Uuid::from_u128(77)
	})
}

#[tokio::test]
async fn tags_sync_their_variants_and_reject_fields_of_the_wrong_type() {
	let dir = TempDir::new().unwrap();
	let db = create_library(&dir).await;
	let conn = Arc::new(db.conn().clone());
	let tag_uuid = Uuid::from_u128(0x500);

	apply::<tag::Model>(
		&conn,
		tag_uuid,
		ChangeType::Insert,
		tag_payload(tag_uuid, "project"),
	)
	.await
	.unwrap();
	let mut renamed = tag_payload(tag_uuid, "projects");
	renamed["aliases"] = json!(["alias", "proj"]);
	apply::<tag::Model>(&conn, tag_uuid, ChangeType::Update, renamed)
		.await
		.unwrap();
	let stored = tag::Entity::find()
		.filter(tag::Column::Uuid.eq(tag_uuid))
		.one(conn.as_ref())
		.await
		.unwrap()
		.unwrap();
	assert_eq!(stored.canonical_name, "projects");
	assert_eq!(stored.get_aliases(), vec!["alias", "proj"]);
	assert_eq!(stored.get_qualified_name(), "work::projects");
	assert!(stored.matches_name("PROJ"));
	assert!(!stored.is_searchable());
	assert_eq!(stored.created_by_device, Some(Uuid::from_u128(77)));

	let synced = tag::Model::query_for_sync(None, Some(at(-1)), None, 10, &conn)
		.await
		.unwrap();
	assert_eq!(synced.len(), 1);
	assert_eq!(synced[0].1["canonical_name"], json!("projects"));
	assert!(synced[0].1.get("created_at").is_none());
	assert_eq!(
		tag::Model::lookup_uuid_by_id(stored.id, &conn)
			.await
			.unwrap(),
		Some(tag_uuid)
	);
	assert_eq!(
		batch_lookup_uuids_by_ids("tag", [stored.id].into(), conn.clone())
			.await
			.unwrap(),
		HashMap::from([(stored.id, tag_uuid)])
	);

	// A peer that sends a field of the wrong type gets an error naming the
	// field, and the stored tag stays as it was.
	for (field, value) in [
		("canonical_name", json!(12)),
		("display_name", json!([])),
		("is_organizational_anchor", json!("yes")),
		("search_weight", json!("heavy")),
		("created_by_device", json!(5)),
	] {
		let mut payload = tag_payload(tag_uuid, "broken");
		payload[field] = value;
		assert_rejected(
			apply::<tag::Model>(&conn, tag_uuid, ChangeType::Update, payload).await,
			field,
		);
	}
	// A tag without its required name or type is refused as well.
	for field in ["canonical_name", "tag_type", "privacy_level"] {
		let mut payload = tag_payload(Uuid::from_u128(0x501), "missing");
		payload.as_object_mut().unwrap().remove(field);
		assert_rejected(
			apply::<tag::Model>(&conn, Uuid::from_u128(0x501), ChangeType::Insert, payload).await,
			field,
		);
	}
	assert_rejected(
		apply::<tag::Model>(&conn, tag_uuid, ChangeType::Insert, json!(null)).await,
		"not an object",
	);
	assert_rejected(
		apply::<tag::Model>(&conn, tag_uuid, ChangeType::Insert, json!({})).await,
		"Missing uuid",
	);
	let unchanged = tag::Entity::find_by_id(stored.id)
		.one(conn.as_ref())
		.await
		.unwrap()
		.unwrap();
	assert_eq!(unchanged.canonical_name, "projects");
	assert_eq!(
		tag::Entity::find().all(conn.as_ref()).await.unwrap().len(),
		1
	);

	apply::<tag::Model>(&conn, tag_uuid, ChangeType::Delete, json!({}))
		.await
		.unwrap();
	assert!(tag::Entity::find()
		.all(conn.as_ref())
		.await
		.unwrap()
		.is_empty());
}

async fn insert_entry(db: &DatabaseConnection, uuid: Uuid, name: &str) -> entry::Model {
	entry::ActiveModel {
		uuid: Set(Some(uuid)),
		name: Set(name.to_owned()),
		kind: Set(0),
		size: Set(10),
		aggregate_size: Set(0),
		child_count: Set(0),
		file_count: Set(0),
		created_at: Set(at(0)),
		modified_at: Set(at(0)),
		..Default::default()
	}
	.insert(db)
	.await
	.unwrap()
}

#[tokio::test]
async fn user_metadata_and_its_tags_sync_and_reject_fields_of_the_wrong_type() {
	let dir = TempDir::new().unwrap();
	let db = create_library(&dir).await;
	let conn = Arc::new(db.conn().clone());
	let metadata_uuid = Uuid::from_u128(0x600);
	let content_uuid = Uuid::from_u128(0x601);
	let tag_uuid = Uuid::from_u128(0x602);
	let link_uuid = Uuid::from_u128(0x603);
	let device_uuid = Uuid::from_u128(0x604);

	apply::<user_metadata::Model>(
		&conn,
		metadata_uuid,
		ChangeType::Insert,
		json!({
			"uuid": metadata_uuid, "content_identity_uuid": content_uuid,
			"notes": "Read later", "favorite": true
		}),
	)
	.await
	.unwrap();
	let metadata = user_metadata::Entity::find()
		.filter(user_metadata::Column::Uuid.eq(metadata_uuid))
		.one(conn.as_ref())
		.await
		.unwrap()
		.unwrap();
	assert_eq!(metadata.notes.as_deref(), Some("Read later"));
	assert!(metadata.favorite);
	// Missing flags and custom data take their defaults.
	assert!(!metadata.hidden);
	assert_eq!(metadata.custom_data, json!({}));
	assert_eq!(
		metadata.scope(),
		Some(user_metadata::MetadataScope::Content)
	);
	assert!(metadata.is_content_scoped());
	assert!(!metadata.is_entry_scoped());
	assert_eq!(metadata.version(), 1);

	for (field, value) in [
		("notes", json!(5)),
		("favorite", json!("yes")),
		("hidden", json!(1)),
		("entry_uuid", json!(3)),
		("content_identity_uuid", json!(true)),
	] {
		let mut payload = json!({"uuid": metadata_uuid, "content_identity_uuid": content_uuid});
		payload[field] = value;
		assert_rejected(
			apply::<user_metadata::Model>(&conn, metadata_uuid, ChangeType::Update, payload).await,
			field,
		);
	}
	assert_rejected(
		apply::<user_metadata::Model>(&conn, metadata_uuid, ChangeType::Update, json!(2)).await,
		"not an object",
	);
	assert_rejected(
		apply::<user_metadata::Model>(&conn, metadata_uuid, ChangeType::Update, json!({})).await,
		"Missing uuid",
	);

	apply::<tag::Model>(
		&conn,
		tag_uuid,
		ChangeType::Insert,
		tag_payload(tag_uuid, "urgent"),
	)
	.await
	.unwrap();
	let tag_id = tag::Model::lookup_id_by_uuid(tag_uuid, &conn)
		.await
		.unwrap()
		.unwrap();
	let link = json!({
		"uuid": link_uuid, "user_metadata_uuid": metadata_uuid, "tag_uuid": tag_uuid,
		"applied_context": "inbox", "applied_variant": "URG", "confidence": 0.5,
		"source": "ai", "instance_attributes": {"weight": 2}, "device_uuid": device_uuid,
		"version": 3, "updated_at": at(5)
	});
	apply::<user_metadata_tag::Model>(&conn, link_uuid, ChangeType::Insert, link.clone())
		.await
		.unwrap();
	let stored = user_metadata_tag::Entity::find()
		.filter(user_metadata_tag::Column::Uuid.eq(link_uuid))
		.one(conn.as_ref())
		.await
		.unwrap()
		.unwrap();
	assert_eq!(
		(stored.user_metadata_id, stored.tag_id),
		(metadata.id, tag_id)
	);
	assert_eq!(stored.applied_context.as_deref(), Some("inbox"));
	assert_eq!(stored.confidence, 0.5);
	assert_eq!(stored.version(), 3);
	assert_eq!(
		user_metadata_tag::TagSource::from_str(&stored.source)
			.unwrap()
			.as_str(),
		"ai"
	);

	// Backfill sends both foreign keys as UUIDs.
	let synced = user_metadata_tag::Model::query_for_sync(None, Some(at(-1)), None, 10, &conn)
		.await
		.unwrap();
	assert_eq!(synced.len(), 1);
	assert_eq!(
		synced[0].1["user_metadata_uuid"],
		json!(metadata_uuid.to_string())
	);
	assert_eq!(synced[0].1["tag_uuid"], json!(tag_uuid.to_string()));
	let metadata_sync = user_metadata::Model::query_for_sync(None, Some(at(-1)), None, 10, &conn)
		.await
		.unwrap();
	assert_eq!(metadata_sync.len(), 1);
	assert_eq!(
		batch_lookup_ids_by_uuids("user_metadata", [metadata_uuid].into(), conn.clone())
			.await
			.unwrap(),
		HashMap::from([(metadata_uuid, metadata.id)])
	);
	assert_eq!(
		batch_lookup_uuids_by_ids("user_metadata", [metadata.id].into(), conn.clone())
			.await
			.unwrap(),
		HashMap::from([(metadata.id, metadata_uuid)])
	);
	assert_eq!(
		user_metadata::Model::lookup_uuid_by_id(metadata.id, &conn)
			.await
			.unwrap(),
		Some(metadata_uuid)
	);

	for (field, value) in [
		("applied_context", json!(1)),
		("applied_variant", json!(false)),
		("confidence", json!("high")),
		("source", json!(7)),
	] {
		let mut payload = link.clone();
		payload[field] = value;
		assert_rejected(
			apply::<user_metadata_tag::Model>(&conn, link_uuid, ChangeType::Update, payload).await,
			field,
		);
	}
	for (field, needle) in [
		("uuid", "Missing uuid"),
		("device_uuid", "Missing device_uuid"),
		("version", "Missing version"),
	] {
		let mut payload = link.clone();
		payload.as_object_mut().unwrap().remove(field);
		assert_rejected(
			apply::<user_metadata_tag::Model>(&conn, link_uuid, ChangeType::Update, payload).await,
			needle,
		);
	}
	// A link to metadata this device does not have is refused.
	let mut orphan = link.clone();
	orphan["user_metadata_uuid"] = json!(Uuid::from_u128(0x6ff));
	assert_rejected(
		apply::<user_metadata_tag::Model>(&conn, link_uuid, ChangeType::Update, orphan).await,
		"FK mapping failed",
	);
	let unchanged = user_metadata_tag::Entity::find_by_id(stored.id)
		.one(conn.as_ref())
		.await
		.unwrap()
		.unwrap();
	assert_eq!(unchanged.applied_context.as_deref(), Some("inbox"));

	apply::<user_metadata_tag::Model>(&conn, link_uuid, ChangeType::Delete, json!({}))
		.await
		.unwrap();
	apply::<user_metadata::Model>(&conn, metadata_uuid, ChangeType::Delete, json!({}))
		.await
		.unwrap();
	assert!(user_metadata_tag::Entity::find()
		.all(conn.as_ref())
		.await
		.unwrap()
		.is_empty());
	assert!(user_metadata::Entity::find()
		.all(conn.as_ref())
		.await
		.unwrap()
		.is_empty());
}

#[tokio::test]
async fn entry_scoped_tags_only_change_from_the_device_that_owns_the_entry() {
	let dir = TempDir::new().unwrap();
	let db = create_library(&dir).await;
	let conn = Arc::new(db.conn().clone());
	let owner = Uuid::from_u128(0x700);
	let stranger = Uuid::from_u128(0x701);
	let entry_uuid = Uuid::from_u128(0x702);
	let metadata_uuid = Uuid::from_u128(0x703);
	let tag_uuid = Uuid::from_u128(0x704);
	let link_uuid = Uuid::from_u128(0x705);

	apply::<device::Model>(
		&conn,
		owner,
		ChangeType::Insert,
		json!({"uuid": owner, "name": "Owner", "slug": "owner", "os": "Linux"}),
	)
	.await
	.unwrap();
	let owner_id = device::Model::lookup_id_by_uuid(owner, &conn)
		.await
		.unwrap()
		.unwrap();
	let root = insert_entry(&conn, entry_uuid, "Photos").await;
	location::ActiveModel {
		uuid: Set(Uuid::from_u128(0x706)),
		device_id: Set(owner_id),
		entry_id: Set(Some(root.id)),
		name: Set(Some("Photos".into())),
		index_mode: Set("content".into()),
		scan_state: Set("completed".into()),
		total_file_count: Set(0),
		total_byte_size: Set(0),
		created_at: Set(at(0)),
		updated_at: Set(at(0)),
		..Default::default()
	}
	.insert(conn.as_ref())
	.await
	.unwrap();
	apply::<user_metadata::Model>(
		&conn,
		metadata_uuid,
		ChangeType::Insert,
		json!({"uuid": metadata_uuid, "entry_uuid": entry_uuid}),
	)
	.await
	.unwrap();
	apply::<tag::Model>(
		&conn,
		tag_uuid,
		ChangeType::Insert,
		tag_payload(tag_uuid, "trip"),
	)
	.await
	.unwrap();
	let link = |device: Uuid| {
		json!({
			"uuid": link_uuid, "user_metadata_uuid": metadata_uuid, "tag_uuid": tag_uuid,
			"device_uuid": device, "version": 1
		})
	};

	// The change from another device is ignored without an error.
	apply::<user_metadata_tag::Model>(&conn, link_uuid, ChangeType::Insert, link(stranger))
		.await
		.unwrap();
	assert!(user_metadata_tag::Entity::find()
		.all(conn.as_ref())
		.await
		.unwrap()
		.is_empty());

	// The owner's change is stored, with the defaults for omitted fields.
	apply::<user_metadata_tag::Model>(&conn, link_uuid, ChangeType::Insert, link(owner))
		.await
		.unwrap();
	let stored = user_metadata_tag::Entity::find()
		.one(conn.as_ref())
		.await
		.unwrap()
		.unwrap();
	assert_eq!(stored.device_uuid, owner);
	assert_eq!(stored.confidence, 1.0);
	assert_eq!(stored.source, "sync");
	assert_eq!(stored.applied_context, None);
}

fn device_payload(uuid: Uuid, slug: &str) -> Value {
	json!({
		"uuid": uuid, "name": "Studio", "slug": slug, "os": "Linux", "os_version": "6.18",
		"hardware_model": "ThinkPad", "cpu_model": "Ryzen", "cpu_architecture": "x86_64",
		"cpu_cores_physical": 8, "cpu_cores_logical": 16, "cpu_frequency_mhz": 3600,
		"memory_total_bytes": 34_359_738_368_i64, "form_factor": "Laptop",
		"manufacturer": "Lenovo", "gpu_models": ["Radeon"], "boot_disk_type": "SSD",
		"boot_disk_capacity_bytes": 1_000_000_000_000_i64, "swap_total_bytes": 0,
		"network_addresses": ["192.0.2.1"], "is_online": true,
		"last_seen_at": at(100), "capabilities": {"indexing": true}, "sync_enabled": false
	})
}

#[tokio::test]
async fn devices_sync_hardware_details_and_keep_slugs_unique() {
	let dir = TempDir::new().unwrap();
	let db = create_library(&dir).await;
	let conn = Arc::new(db.conn().clone());
	let first = Uuid::from_u128(0x800);
	let second = Uuid::from_u128(0x801);

	apply::<device::Model>(
		&conn,
		first,
		ChangeType::Insert,
		device_payload(first, "studio"),
	)
	.await
	.unwrap();
	// A second device with the same slug is renamed instead of failing the apply.
	apply::<device::Model>(
		&conn,
		second,
		ChangeType::Insert,
		device_payload(second, "studio"),
	)
	.await
	.unwrap();
	let devices = device::Entity::find().all(conn.as_ref()).await.unwrap();
	let first_row = devices.iter().find(|d| d.uuid == first).unwrap();
	let second_row = devices.iter().find(|d| d.uuid == second).unwrap();
	assert_eq!(first_row.slug, "studio");
	assert_ne!(second_row.slug, "studio");
	assert_eq!(first_row.cpu_cores_logical, Some(16));
	assert_eq!(first_row.memory_total_bytes, Some(34_359_738_368));
	assert_eq!(first_row.gpu_models, Some(json!(["Radeon"])));
	assert_eq!(first_row.network_addresses, json!(["192.0.2.1"]));
	assert!(first_row.is_online);
	assert!(!first_row.sync_enabled);
	assert_eq!(first_row.last_seen_at, at(100));

	// An update from the owner can change its slug.
	let mut renamed = device_payload(first, "studio-x");
	renamed["name"] = json!("Studio 2");
	apply::<device::Model>(&conn, first, ChangeType::Update, renamed)
		.await
		.unwrap();
	let updated = device::Entity::find_by_id(first_row.id)
		.one(conn.as_ref())
		.await
		.unwrap()
		.unwrap();
	assert_eq!(
		(updated.name.as_str(), updated.slug.as_str()),
		("Studio 2", "studio-x")
	);

	let synced = device::Model::query_for_sync(None, None, None, 10, &conn)
		.await
		.unwrap();
	assert_eq!(synced.len(), 2);
	assert!(synced.iter().all(|(_, json, _)| json.get("id").is_none()));
	assert_eq!(
		batch_lookup_ids_by_uuids("device", [first, second].into(), conn.clone())
			.await
			.unwrap()
			.len(),
		2
	);
	assert_eq!(
		batch_lookup_uuids_by_ids("device", [first_row.id].into(), conn.clone())
			.await
			.unwrap(),
		HashMap::from([(first_row.id, first)])
	);
	assert_eq!(
		device::Model::lookup_uuid_by_id(first_row.id, &conn)
			.await
			.unwrap(),
		Some(first)
	);

	// Every optional hardware field is checked for its type.
	for field in [
		"os_version",
		"hardware_model",
		"cpu_model",
		"cpu_architecture",
		"cpu_cores_physical",
		"cpu_cores_logical",
		"cpu_frequency_mhz",
		"memory_total_bytes",
		"form_factor",
		"manufacturer",
		"boot_disk_type",
		"boot_disk_capacity_bytes",
		"swap_total_bytes",
	] {
		let mut payload = device_payload(first, "studio-x");
		payload[field] = json!({"bad": true});
		assert_rejected(
			apply::<device::Model>(&conn, first, ChangeType::Update, payload).await,
			field,
		);
	}
	assert_rejected(
		apply::<device::Model>(&conn, first, ChangeType::Update, json!([])).await,
		"not an object",
	);
	assert_rejected(
		apply::<device::Model>(&conn, first, ChangeType::Update, json!({"slug": "x"})).await,
		"Missing uuid",
	);

	apply::<device::Model>(&conn, second, ChangeType::Delete, json!({}))
		.await
		.unwrap();
	assert_eq!(
		device::Entity::find()
			.all(conn.as_ref())
			.await
			.unwrap()
			.len(),
		1
	);
}

#[tokio::test]
async fn locations_sync_as_device_owned_state_and_delete_their_tree() {
	let dir = TempDir::new().unwrap();
	let db = create_library(&dir).await;
	let conn = Arc::new(db.conn().clone());
	let owner = Uuid::from_u128(0x900);
	let other = Uuid::from_u128(0x901);
	let location_uuid = Uuid::from_u128(0x902);
	let root_uuid = Uuid::from_u128(0x903);

	for (uuid, slug) in [(owner, "owner"), (other, "other")] {
		apply::<device::Model>(
			&conn,
			uuid,
			ChangeType::Insert,
			json!({"uuid": uuid, "name": slug, "slug": slug, "os": "Linux"}),
		)
		.await
		.unwrap();
	}
	let root = insert_entry(&conn, root_uuid, "Archive").await;

	let state = json!({
		"uuid": location_uuid, "device_uuid": owner, "volume_uuid": null,
		"entry_uuid": root_uuid, "name": "Archive", "index_mode": "deep",
		"total_file_count": 12, "total_byte_size": 4096
	});
	apply_state("location", location_uuid, state.clone(), conn.clone())
		.await
		.unwrap();
	let stored = location::Entity::find()
		.filter(location::Column::Uuid.eq(location_uuid))
		.one(conn.as_ref())
		.await
		.unwrap()
		.unwrap();
	assert_eq!(stored.entry_id, Some(root.id));
	assert_eq!(stored.volume_id, None);
	assert_eq!(stored.index_mode, "deep");
	// Scan state is local and starts over on the receiving device.
	assert_eq!(stored.scan_state, "pending");
	assert_eq!(
		(stored.total_file_count, stored.total_byte_size),
		(12, 4096)
	);

	// Backfill by owner returns the row with UUID foreign keys.
	let owned = query_device_state("location", Some(owner), None, None, 10, conn.clone())
		.await
		.unwrap();
	assert_eq!(owned.len(), 1);
	assert_eq!(owned[0].1["device_uuid"], json!(owner.to_string()));
	assert_eq!(owned[0].1["entry_uuid"], json!(root_uuid.to_string()));
	assert!(owned[0].1["volume_uuid"].is_null());
	assert!(
		query_device_state("location", Some(other), None, None, 10, conn.clone())
			.await
			.unwrap()
			.is_empty()
	);
	let since = stored.updated_at - Duration::seconds(1);
	assert_eq!(
		query_device_state("location", None, Some(since), None, 10, conn.clone())
			.await
			.unwrap()
			.len(),
		1
	);
	assert!(query_device_state(
		"location",
		None,
		None,
		Some((stored.updated_at, location_uuid)),
		10,
		conn.clone()
	)
	.await
	.unwrap()
	.is_empty());
	assert_eq!(
		batch_lookup_ids_by_uuids("location", [location_uuid].into(), conn.clone())
			.await
			.unwrap(),
		HashMap::from([(location_uuid, stored.id)])
	);
	assert_eq!(
		batch_lookup_uuids_by_ids("location", [stored.id].into(), conn.clone())
			.await
			.unwrap(),
		HashMap::from([(stored.id, location_uuid)])
	);
	assert_eq!(
		location::Model::lookup_uuid_by_id(stored.id, &conn)
			.await
			.unwrap(),
		Some(location_uuid)
	);

	// Defaults apply to fields the sender leaves out.
	let minimal_uuid = Uuid::from_u128(0x904);
	apply_state(
		"location",
		minimal_uuid,
		json!({"uuid": minimal_uuid, "device_uuid": other}),
		conn.clone(),
	)
	.await
	.unwrap();
	let minimal = location::Entity::find()
		.filter(location::Column::Uuid.eq(minimal_uuid))
		.one(conn.as_ref())
		.await
		.unwrap()
		.unwrap();
	assert_eq!(minimal.index_mode, "shallow");
	assert_eq!(minimal.name, None);
	assert_eq!((minimal.total_file_count, minimal.entry_id), (0, None));

	for (payload, needle) in [
		(json!({"device_uuid": owner}), "Missing uuid"),
		(json!({"uuid": 5, "device_uuid": owner}), "Invalid uuid"),
		(json!({"uuid": Uuid::from_u128(0x905)}), "device_id"),
		(
			json!({"uuid": Uuid::from_u128(0x905), "device_uuid": Uuid::from_u128(0x9ff)}),
			"FK mapping failed",
		),
	] {
		match apply_state("location", Uuid::from_u128(0x905), payload, conn.clone()).await {
			Err(ApplyError::DatabaseError(message)) => assert!(
				message.contains(needle),
				"expected {needle:?} in {message:?}"
			),
			other => panic!("expected {needle:?}, got {other:?}"),
		}
	}

	// Deleting the location removes it and its entry tree; repeating it is harmless.
	for _ in 0..2 {
		apply_state(
			"location",
			location_uuid,
			deletion_state(location_uuid),
			conn.clone(),
		)
		.await
		.unwrap();
	}
	assert!(location::Entity::find_by_id(stored.id)
		.one(conn.as_ref())
		.await
		.unwrap()
		.is_none());
	assert!(entry::Entity::find_by_id(root.id)
		.one(conn.as_ref())
		.await
		.unwrap()
		.is_none());
}

#[tokio::test]
async fn audit_log_rows_sync_and_reject_fields_of_the_wrong_type() {
	let dir = TempDir::new().unwrap();
	let db = create_library(&dir).await;
	let conn = Arc::new(db.conn().clone());
	let uuid = Uuid::from_u128(0xa00);
	let payload = json!({
		"uuid": uuid.to_string(), "action_type": "files.copy",
		"actor_device_id": Uuid::from_u128(1).to_string(), "targets": "[\"/a\"]",
		"status": "Completed", "completed_at": at(9), "error_message": null,
		"result_payload": "{}", "version": 2
	});
	apply::<audit_log::Model>(&conn, uuid, ChangeType::Insert, payload.clone())
		.await
		.unwrap();
	let rows = audit_log::Entity::find().all(conn.as_ref()).await.unwrap();
	assert_eq!(rows.len(), 1);
	assert_eq!(rows[0].action_type, "files.copy");
	assert_eq!(rows[0].version, 2);
	assert_eq!(rows[0].job_id, None);

	for (field, value) in [
		("action_type", json!(1)),
		("targets", json!([1])),
		("status", json!("Exploded")),
		("completed_at", json!("soon")),
		("version", json!("two")),
	] {
		let mut broken = payload.clone();
		broken[field] = value;
		assert_rejected(
			apply::<audit_log::Model>(&conn, uuid, ChangeType::Update, broken).await,
			field,
		);
	}
	let unchanged = audit_log::Entity::find().all(conn.as_ref()).await.unwrap();
	assert_eq!(unchanged[0].version, 2);

	apply::<audit_log::Model>(&conn, uuid, ChangeType::Delete, json!({}))
		.await
		.unwrap();
	assert!(audit_log::Entity::find()
		.all(conn.as_ref())
		.await
		.unwrap()
		.is_empty());
}

#[tokio::test]
async fn entry_state_with_a_field_of_the_wrong_type_is_rejected() {
	let dir = TempDir::new().unwrap();
	let db = create_library(&dir).await;
	let conn = Arc::new(db.conn().clone());
	let uuid = Uuid::from_u128(0xa00);
	let payload = json!({
		"uuid": uuid, "name": "report", "kind": 0, "extension": "pdf",
		"metadata_uuid": null, "content_uuid": null, "parent_uuid": null, "volume_uuid": null,
		"size": 2048, "aggregate_size": 0, "child_count": 0, "file_count": 0,
		"created_at": at(0), "modified_at": at(5), "accessed_at": null,
		"permissions": null, "inode": 77
	});

	for (field, value) in [
		("name", json!(7)),
		("kind", json!("file")),
		("extension", json!(1)),
		("size", json!("big")),
		("aggregate_size", json!([])),
		("child_count", json!("none")),
		("file_count", json!(1.5)),
		("created_at", json!("yesterday")),
		("modified_at", json!(false)),
		("accessed_at", json!("soon")),
		("permissions", json!(644)),
		("inode", json!("x")),
	] {
		let mut bad = payload.clone();
		bad[field] = value;
		match apply_state("entry", uuid, bad, conn.clone()).await {
			Err(ApplyError::DatabaseError(message)) => assert!(
				message.contains(&format!("Invalid {field}")),
				"expected an error naming {field}, got {message:?}"
			),
			other => panic!("expected an error naming {field}, got {other:?}"),
		}
	}
	assert!(entry::Entity::find()
		.filter(entry::Column::Uuid.eq(uuid))
		.one(conn.as_ref())
		.await
		.unwrap()
		.is_none());

	apply_state("entry", uuid, payload, conn.clone())
		.await
		.unwrap();
	let stored = entry::Entity::find()
		.filter(entry::Column::Uuid.eq(uuid))
		.one(conn.as_ref())
		.await
		.unwrap()
		.unwrap();
	assert_eq!(
		(stored.name.as_str(), stored.size, stored.inode),
		("report", 2048, Some(77))
	);
}

/// A device that was not updated yet still sends the text that its OCR made up.
#[tokio::test]
async fn the_placeholder_of_an_older_peer_does_not_come_back() {
	let dir = TempDir::new().unwrap();
	let db = create_library(&dir).await;
	let conn = Arc::new(db.conn().clone());
	let placeholder = "[OCR placeholder - tesseract integration needed for a.png]";
	for (id, text, kept) in [
		(1, json!(placeholder), None),
		(2, json!("Total: 12.40"), Some("Total: 12.40")),
		(3, Value::Null, None),
	] {
		let uuid = Uuid::from_u128(id);
		let payload = json!({
			"uuid": uuid, "content_hash": format!("hash {id}"), "kind_id": 1, "total_size": 5,
			"text_content": text,
		});
		for _ in 0..2 {
			apply::<content_identity::Model>(&conn, uuid, ChangeType::Insert, payload.clone())
				.await
				.unwrap();
		}
		let row = content_identity::Entity::find()
			.filter(content_identity::Column::Uuid.eq(uuid))
			.one(conn.as_ref())
			.await
			.unwrap()
			.unwrap();
		assert_eq!(row.text_content.as_deref(), kept);
	}
}
