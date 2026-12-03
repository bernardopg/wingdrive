//! Tags driven through the daemon's RPC entry point.
//!
//! Each case indexes real files in an isolated core, then calls the tag actions and
//! queries through `RpcServer::execute_json_operation`, the path the desktop app, `wing`
//! and the web UI take. It checks the outputs, the rows in the library database and the
//! files each tag lists.
//!
//! ```bash
//! cargo test -p wing-core --test tags_rpc_e2e_test -- --test-threads=1
//! ```

mod helpers;

use std::{collections::BTreeSet, sync::Arc};

use anyhow::Result;
use helpers::{IndexingHarness, IndexingHarnessBuilder};
use sea_orm::{ColumnTrait, EntityTrait, PaginatorTrait, QueryFilter};
use serde_json::{json, Value};
use uuid::Uuid;
use wing_core::{
	domain::tag::{RelationshipType, TagError},
	infra::{daemon::rpc::RpcServer, db::entities},
	location::IndexMode,
	ops::tags::{manager::TagClosureService, TagManager},
};

async fn rpc(harness: &IndexingHarness, method: &str, payload: Value) -> Result<Value> {
	RpcServer::execute_json_operation(method, Some(harness.library.id()), payload, &harness.core)
		.await
		.map_err(anyhow::Error::msg)
}

async fn create_tag(harness: &IndexingHarness, name: &str) -> Result<Uuid> {
	let output = rpc(
		harness,
		"action:tags.create.input",
		json!({ "canonical_name": name, "aliases": [] }),
	)
	.await?;
	Ok(serde_json::from_value(output["tag_id"].clone())?)
}

/// Returns the entry UUID and content identity UUID of `stem.txt`.
async fn entry_of(harness: &IndexingHarness, stem: &str) -> Result<(Uuid, Uuid)> {
	let db = harness.library.db().conn();
	let entry = entities::entry::Entity::find()
		.filter(entities::entry::Column::Name.eq(stem))
		.filter(entities::entry::Column::Extension.eq("txt"))
		.one(db)
		.await?
		.ok_or_else(|| anyhow::anyhow!("{stem}.txt is not indexed"))?;
	let content = entities::content_identity::Entity::find_by_id(
		entry
			.content_id
			.ok_or_else(|| anyhow::anyhow!("{stem}.txt has no content identity"))?,
	)
	.one(db)
	.await?
	.ok_or_else(|| anyhow::anyhow!("content identity row missing"))?;
	Ok((
		entry.uuid.expect("indexed entries have a UUID"),
		content.uuid.expect("identified content has a UUID"),
	))
}

async fn files_by_tag(
	harness: &IndexingHarness,
	tag: Uuid,
	children: bool,
) -> Result<BTreeSet<String>> {
	let output = rpc(
		harness,
		"query:files.by_tag",
		json!({ "tag_id": tag, "include_children": children, "min_confidence": 0.0 }),
	)
	.await?;
	Ok(output["files"]
		.as_array()
		.unwrap()
		.iter()
		.map(|file| file["name"].as_str().unwrap().to_string())
		.collect())
}

async fn applications_of(harness: &IndexingHarness, tag: Uuid) -> Result<u64> {
	let db = harness.library.db().conn();
	let Some(row) = entities::tag::Entity::find()
		.filter(entities::tag::Column::Uuid.eq(tag))
		.one(db)
		.await?
	else {
		return Ok(0);
	};
	Ok(entities::user_metadata_tag::Entity::find()
		.filter(entities::user_metadata_tag::Column::TagId.eq(row.id))
		.count(db)
		.await?)
}

fn names(list: &[&str]) -> BTreeSet<String> {
	list.iter().map(|name| name.to_string()).collect()
}

async fn indexed_notes() -> Result<IndexingHarness> {
	let harness = IndexingHarnessBuilder::new("tags_rpc")
		.disable_watcher()
		.build()
		.await?;
	{
		let location = harness.create_test_location("notes").await?;
		location.write_file("alpha.txt", "same bytes").await?;
		location.write_file("alpha-copy.txt", "same bytes").await?;
		location.write_file("beta.txt", "other bytes").await?;
		location.index("Notes", IndexMode::Content).await?;
	}
	Ok(harness)
}

#[tokio::test]
async fn tags_are_created_found_applied_and_deleted_through_rpc() -> Result<()> {
	let harness = indexed_notes().await?;

	for (payload, message) in [
		(
			json!({ "canonical_name": "   ", "aliases": [] }),
			"canonical_name cannot be empty",
		),
		(
			json!({ "canonical_name": "Red", "aliases": [], "color": "red" }),
			"hex format",
		),
		(
			json!({ "canonical_name": "Heavy", "aliases": [], "search_weight": 5000 }),
			"search_weight",
		),
	] {
		let error = rpc(&harness, "action:tags.create.input", payload)
			.await
			.unwrap_err();
		assert!(error.to_string().contains(message), "{error}");
	}

	let output = rpc(
		&harness,
		"action:tags.create.input",
		json!({
			"canonical_name": "Project",
			"namespace": "work",
			"color": "#AABBCC",
			"aliases": ["proj"],
		}),
	)
	.await?;
	assert_eq!(output["namespace"], "work");
	assert!(output["message"].as_str().unwrap().contains("work"));
	let project: Uuid = serde_json::from_value(output["tag_id"].clone())?;

	let found = rpc(&harness, "query:tags.by_id", json!({ "tag_id": project })).await?;
	assert_eq!(found["tag"]["canonical_name"], "Project");
	assert_eq!(found["tag"]["color"], "#AABBCC");
	let missing = rpc(
		&harness,
		"query:tags.by_id",
		json!({ "tag_id": Uuid::new_v4() }),
	)
	.await?;
	assert!(missing["tag"].is_null());

	let search = |query: &str, namespace: Option<&str>| {
		rpc(
			&harness,
			"query:tags.search",
			json!({ "query": query, "namespace": namespace }),
		)
	};
	let hits = search("Proj", None).await?;
	assert!(hits["tags"]
		.as_array()
		.unwrap()
		.iter()
		.any(|hit| hit["tag"]["id"] == json!(project)));
	let elsewhere = search("Proj", Some("home")).await?;
	assert!(
		elsewhere["tags"].as_array().unwrap().is_empty(),
		"{elsewhere}"
	);

	let (alpha, alpha_content) = entry_of(&harness, "alpha").await?;
	let (beta, _) = entry_of(&harness, "beta").await?;

	// Tagging a file that was never indexed explains why instead of failing silently.
	let error = rpc(
		&harness,
		"action:tags.apply.input",
		json!({ "targets": { "type": "EntryUuid", "ids": [Uuid::new_v4()] }, "tag_ids": [project] }),
	)
	.await
	.unwrap_err();
	assert!(error.to_string().contains("indexed"), "{error}");
	let error = rpc(
		&harness,
		"action:tags.apply.input",
		json!({ "targets": { "type": "EntryUuid", "ids": [] }, "tag_ids": [project] }),
	)
	.await
	.unwrap_err();
	assert!(error.to_string().contains("cannot be empty"), "{error}");

	let applied = rpc(
		&harness,
		"action:tags.apply.input",
		json!({ "targets": { "type": "EntryUuid", "ids": [beta, Uuid::new_v4()] }, "tag_ids": [project] }),
	)
	.await?;
	assert_eq!(applied["entries_affected"], 1);
	assert_eq!(
		applied["warnings"].as_array().unwrap().len(),
		1,
		"{applied}"
	);
	assert_eq!(
		files_by_tag(&harness, project, false).await?,
		names(&["beta"])
	);

	// A content-scoped tag follows every copy of the bytes.
	rpc(
		&harness,
		"action:tags.apply.input",
		json!({ "targets": { "type": "Content", "ids": [alpha_content] }, "tag_ids": [project] }),
	)
	.await?;
	assert_eq!(
		files_by_tag(&harness, project, false).await?,
		names(&["alpha", "alpha-copy", "beta"])
	);

	let removed = rpc(
		&harness,
		"action:tags.unapply.input",
		json!({ "entry_ids": [alpha], "tag_ids": [project] }),
	)
	.await?;
	assert_eq!(removed["tags_removed"], 1, "{removed}");
	assert_eq!(
		files_by_tag(&harness, project, false).await?,
		names(&["beta"])
	);
	let nothing = rpc(
		&harness,
		"action:tags.unapply.input",
		json!({ "entry_ids": [alpha], "tag_ids": [Uuid::new_v4()] }),
	)
	.await?;
	assert_eq!(nothing["tags_removed"], 0);

	let deleted = rpc(
		&harness,
		"action:tags.delete.input",
		json!({ "tag_id": project }),
	)
	.await?;
	assert_eq!(deleted["deleted"], true);
	let gone = rpc(&harness, "query:tags.by_id", json!({ "tag_id": project })).await?;
	assert!(gone["tag"].is_null());
	assert_eq!(applications_of(&harness, project).await?, 0);
	assert!(files_by_tag(&harness, project, false).await?.is_empty());
	let error = rpc(
		&harness,
		"action:tags.delete.input",
		json!({ "tag_id": project }),
	)
	.await
	.unwrap_err();
	assert!(
		error.to_string().to_lowercase().contains("not found"),
		"{error}"
	);

	harness.shutdown().await?;
	Ok(())
}

#[tokio::test]
async fn tag_hierarchy_queries_follow_parent_links() -> Result<()> {
	let harness = indexed_notes().await?;
	let manager = TagManager::new(Arc::new(harness.library.db().conn().clone()));

	let media = create_tag(&harness, "Media").await?;
	let photos = create_tag(&harness, "Photos").await?;
	let travel = create_tag(&harness, "Travel").await?;
	manager
		.create_relationship(media, photos, RelationshipType::ParentChild, None)
		.await?;
	manager
		.create_relationship(photos, travel, RelationshipType::ParentChild, None)
		.await?;

	let ids = |value: &Value, key: &str| -> BTreeSet<Uuid> {
		value[key]
			.as_array()
			.unwrap()
			.iter()
			.map(|tag| serde_json::from_value(tag["id"].clone()).unwrap())
			.collect()
	};
	let children = rpc(&harness, "query:tags.children", json!({ "tag_id": media })).await?;
	assert_eq!(ids(&children, "children"), BTreeSet::from([photos]));
	let ancestors = rpc(
		&harness,
		"query:tags.ancestors",
		json!({ "tag_id": travel }),
	)
	.await?;
	assert_eq!(
		ids(&ancestors, "ancestors"),
		BTreeSet::from([media, photos])
	);

	assert!(matches!(
		manager
			.create_relationship(travel, media, RelationshipType::ParentChild, None)
			.await,
		Err(TagError::CircularReference)
	));
	assert!(matches!(
		manager
			.create_relationship(media, photos, RelationshipType::ParentChild, None)
			.await,
		Err(TagError::InvalidRelationship(_))
	));
	assert_eq!(
		entities::tag_relationship::Entity::find()
			.count(harness.library.db().conn())
			.await?,
		2,
		"a rejected link left a row"
	);

	// A related tag is not a child, even after something rebuilds the closure.
	let trips = create_tag(&harness, "Trips").await?;
	manager
		.create_relationship(travel, trips, RelationshipType::Related, None)
		.await?;

	let (beta, _) = entry_of(&harness, "beta").await?;
	rpc(
		&harness,
		"action:tags.apply.input",
		json!({ "targets": { "type": "EntryUuid", "ids": [beta] }, "tag_ids": [travel] }),
	)
	.await?;
	assert!(files_by_tag(&harness, media, false).await?.is_empty());
	assert_eq!(files_by_tag(&harness, media, true).await?, names(&["beta"]));

	// Deleting the middle tag cuts the chain: Travel no longer descends from Media.
	rpc(
		&harness,
		"action:tags.delete.input",
		json!({ "tag_id": photos }),
	)
	.await?;
	let ancestors = rpc(
		&harness,
		"query:tags.ancestors",
		json!({ "tag_id": travel }),
	)
	.await?;
	assert!(ids(&ancestors, "ancestors").is_empty(), "{ancestors}");
	let children = rpc(&harness, "query:tags.children", json!({ "tag_id": media })).await?;
	assert!(ids(&children, "children").is_empty(), "{children}");
	assert!(
		files_by_tag(&harness, media, true).await?.is_empty(),
		"Media still lists files tagged with a former grandchild"
	);
	let children = rpc(&harness, "query:tags.children", json!({ "tag_id": travel })).await?;
	assert!(ids(&children, "children").is_empty(), "{children}");
	// Applying a synced backfill rebuilds the closure the same way.
	wing_core::infra::sync::registry::run_post_backfill_rebuilds(Arc::new(
		harness.library.db().conn().clone(),
	))
	.await?;
	let children = rpc(&harness, "query:tags.children", json!({ "tag_id": travel })).await?;
	assert!(
		ids(&children, "children").is_empty(),
		"after backfill: {children}"
	);
	let ancestors = rpc(
		&harness,
		"query:tags.ancestors",
		json!({ "tag_id": travel }),
	)
	.await?;
	assert!(
		ids(&ancestors, "ancestors").is_empty(),
		"after backfill: {ancestors}"
	);

	// Removing a link rebuilds the closure inside its own transaction.
	manager
		.create_relationship(media, travel, RelationshipType::ParentChild, None)
		.await?;
	let closure = TagClosureService::new(Arc::new(harness.library.db().conn().clone()));
	tokio::time::timeout(
		std::time::Duration::from_secs(20),
		closure.remove_relationship(media, travel),
	)
	.await
	.map_err(|_| anyhow::anyhow!("remove_relationship did not finish in 20s"))??;
	let ancestors = rpc(
		&harness,
		"query:tags.ancestors",
		json!({ "tag_id": travel }),
	)
	.await?;
	assert!(ids(&ancestors, "ancestors").is_empty(), "{ancestors}");

	harness.shutdown().await?;
	Ok(())
}

#[tokio::test]
async fn a_tag_cannot_be_its_own_parent() -> Result<()> {
	let harness = IndexingHarnessBuilder::new("tags_self_parent")
		.disable_watcher()
		.build()
		.await?;
	let manager = TagManager::new(Arc::new(harness.library.db().conn().clone()));
	let tag = create_tag(&harness, "Loop").await?;

	let result = manager
		.create_relationship(tag, tag, RelationshipType::ParentChild, None)
		.await;
	assert!(
		matches!(result, Err(TagError::CircularReference)),
		"{result:?}"
	);
	let relationships = entities::tag_relationship::Entity::find()
		.count(harness.library.db().conn())
		.await?;
	assert_eq!(relationships, 0, "a rejected relationship left a row");

	harness.shutdown().await?;
	Ok(())
}

async fn tag_named(harness: &IndexingHarness, name: &str) -> Result<Option<Uuid>> {
	Ok(entities::tag::Entity::find()
		.filter(entities::tag::Column::CanonicalName.eq(name))
		.one(harness.library.db().conn())
		.await?
		.map(|tag| tag.uuid))
}

#[tokio::test]
async fn tags_created_with_targets_are_applied_or_not_created_at_all() -> Result<()> {
	let harness = indexed_notes().await?;
	let (alpha, alpha_content) = entry_of(&harness, "alpha").await?;
	let (beta, _) = entry_of(&harness, "beta").await?;
	let beta_id = entities::entry::Entity::find()
		.filter(entities::entry::Column::Uuid.eq(beta))
		.one(harness.library.db().conn())
		.await?
		.expect("beta is indexed")
		.id;

	// Content targets tag every copy of the content.
	let shared = rpc(
		&harness,
		"action:tags.create.input",
		json!({
			"canonical_name": "Shared",
			"namespace": "work",
			"aliases": [],
			"apply_to": { "type": "Content", "ids": [alpha_content] },
		}),
	)
	.await?;
	assert_eq!(shared["namespace"], "work");
	assert_eq!(
		shared["message"],
		"Created tag 'Shared' in namespace 'work'"
	);
	let shared: Uuid = serde_json::from_value(shared["tag_id"].clone())?;
	assert_eq!(
		files_by_tag(&harness, shared, false).await?,
		names(&["alpha", "alpha-copy"])
	);

	// Entry targets, by database ID and by UUID, tag only that file.
	let by_id = rpc(
		&harness,
		"action:tags.create.input",
		json!({
			"canonical_name": "ById",
			"aliases": [],
			"apply_to": { "type": "Entry", "ids": [beta_id] },
		}),
	)
	.await?;
	assert_eq!(by_id["message"], "Created tag 'ById'");
	let by_id: Uuid = serde_json::from_value(by_id["tag_id"].clone())?;
	assert_eq!(
		files_by_tag(&harness, by_id, false).await?,
		names(&["beta"])
	);
	let by_uuid = rpc(
		&harness,
		"action:tags.create.input",
		json!({
			"canonical_name": "ByUuid",
			"aliases": [],
			"apply_to": { "type": "EntryUuid", "ids": [alpha] },
		}),
	)
	.await?;
	let by_uuid: Uuid = serde_json::from_value(by_uuid["tag_id"].clone())?;
	assert_eq!(
		files_by_tag(&harness, by_uuid, false).await?,
		names(&["alpha"])
	);
	assert_eq!(applications_of(&harness, by_uuid).await?, 1);

	// Targets that do not exist refuse the whole request: no tag is left behind.
	let missing = Uuid::new_v4();
	let error = rpc(
		&harness,
		"action:tags.create.input",
		json!({
			"canonical_name": "Ghost",
			"aliases": [],
			"apply_to": { "type": "EntryUuid", "ids": [alpha, missing] },
		}),
	)
	.await
	.unwrap_err()
	.to_string();
	assert!(error.contains(&missing.to_string()), "{error}");
	assert_eq!(tag_named(&harness, "Ghost").await?, None);
	let error = rpc(
		&harness,
		"action:tags.create.input",
		json!({
			"canonical_name": "Lost",
			"aliases": [],
			"apply_to": { "type": "Entry", "ids": [i32::MAX] },
		}),
	)
	.await
	.unwrap_err()
	.to_string();
	assert!(error.contains("not found"), "{error}");
	assert_eq!(tag_named(&harness, "Lost").await?, None);
	assert_eq!(applications_of(&harness, by_uuid).await?, 1);

	// Empty target lists are refused before anything runs.
	for kind in ["Content", "Entry", "EntryUuid"] {
		let error = rpc(
			&harness,
			"action:tags.create.input",
			json!({
				"canonical_name": "Empty",
				"aliases": [],
				"apply_to": { "type": kind, "ids": [] },
			}),
		)
		.await
		.unwrap_err()
		.to_string();
		assert!(error.contains("cannot be empty"), "{kind}: {error}");
	}
	assert_eq!(tag_named(&harness, "Empty").await?, None);

	harness.shutdown().await?;
	Ok(())
}
