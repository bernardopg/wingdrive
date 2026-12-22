//! User metadata and semantic tags applied to indexed files.
//!
//! The cases index a small location, then tag, untag, annotate and favorite its entries
//! through `UserMetadataManager` and `TaggingFacade`, and check what the library stores
//! and what the lookups return. The entry-id based methods once resolved every entry to
//! a random UUID, so the tags they applied belonged to no file.
//!
//! ```bash
//! cargo test -p wing-core --test metadata_manager_test
//! ```

mod helpers;

use std::{collections::HashMap, sync::Arc};

use anyhow::Result;

use helpers::{IndexingHarness, IndexingHarnessBuilder};
use sea_orm::{ColumnTrait, EntityTrait, QueryFilter};
use serde_json::json;
use uuid::Uuid;
use wing_core::{
	domain::tag::{TagApplication, TagSource},
	infra::{
		daemon::rpc::RpcServer,
		db::entities::{entry, user_metadata, user_metadata_tag},
	},
	location::IndexMode,
	ops::{
		metadata::UserMetadataManager,
		tags::{TagManager, TaggingFacade},
	},
};

struct Fixture {
	harness: IndexingHarness,
	location: Uuid,
	files: HashMap<String, entry::Model>,
}

async fn fixture(name: &str) -> Result<Fixture> {
	let harness = IndexingHarnessBuilder::new(name)
		.disable_watcher()
		.build()
		.await?;
	let location = harness.create_test_location("docs").await?;
	location
		.write_file("report.txt", "quarterly numbers")
		.await?;
	location.write_file("notes.md", "meeting notes").await?;
	location
		.write_file("copy/report.txt", "quarterly numbers")
		.await?;
	let handle = location.index("Docs", IndexMode::Content).await?;
	let files = handle
		.get_all_entries()
		.await?
		.into_iter()
		.filter(|e| e.kind == 0)
		.map(|e| {
			// Entries store the extension apart from the name.
			let file_name = match &e.extension {
				Some(extension) => format!("{}.{extension}", e.name),
				None => e.name.clone(),
			};
			let key = if e.parent_id == handle.entry_id {
				file_name
			} else {
				format!("copy/{file_name}")
			};
			(key, e)
		})
		.collect::<HashMap<_, _>>();
	let location = handle.uuid;
	drop(handle);
	assert_eq!(files.len(), 3, "{:?}", files.keys());
	Ok(Fixture {
		harness,
		location,
		files,
	})
}

impl Fixture {
	fn manager(&self) -> UserMetadataManager {
		UserMetadataManager::new(Arc::new(self.harness.library.db().conn().clone()))
	}

	fn tags(&self) -> TagManager {
		TagManager::new(Arc::new(self.harness.library.db().conn().clone()))
	}

	fn file(&self, key: &str) -> &entry::Model {
		&self.files[key]
	}
}

#[tokio::test]
async fn entry_id_methods_tag_the_entry_they_are_given() -> Result<()> {
	let fx = fixture("metadata_entry_ids").await?;
	let manager = fx.manager();
	let device = fx.harness.device_id;
	let report = fx.file("report.txt");
	let notes = fx.file("notes.md");

	let work = fx.tags().create_tag("work".into(), None, device).await?;
	let urgent = fx.tags().create_tag("urgent".into(), None, device).await?;
	let ai = fx.tags().create_tag("invoice".into(), None, device).await?;

	manager
		.apply_user_semantic_tags(report.id, &[work.id, urgent.id], device)
		.await?;
	manager
		.apply_ai_semantic_tags(report.id, vec![(ai.id, 0.7, "ocr".into())], device)
		.await?;
	manager
		.apply_semantic_tag(
			notes.id,
			work.id,
			TagSource::Import,
			device,
			None,
			Some("import".into()),
		)
		.await?;

	// Regression: the tags landed on metadata for a random UUID, not on the entry.
	let report_tags = manager.get_semantic_tags_for_entry(report.id).await?;
	let mut ids: Vec<Uuid> = report_tags.iter().map(|t| t.tag_id).collect();
	ids.sort();
	let mut expected = vec![work.id, urgent.id, ai.id];
	expected.sort();
	assert_eq!(ids, expected);
	let ai_app = report_tags.iter().find(|t| t.tag_id == ai.id).unwrap();
	assert_eq!(ai_app.source, TagSource::AI);
	assert!((ai_app.confidence - 0.7).abs() < f32::EPSILON);
	assert_eq!(ai_app.applied_context.as_deref(), Some("ocr"));

	let notes_tags = manager.get_semantic_tags_for_entry(notes.id).await?;
	assert_eq!(notes_tags.len(), 1);
	assert_eq!(notes_tags[0].source, TagSource::Import);
	assert_eq!(notes_tags[0].applied_context.as_deref(), Some("import"));
	assert!((notes_tags[0].confidence - 1.0).abs() < f32::EPSILON);

	let db = fx.harness.library.db().conn();
	let orphans = user_metadata::Entity::find()
		.filter(user_metadata::Column::EntryUuid.is_not_null())
		.all(db)
		.await?
		.into_iter()
		.filter(|m| m.entry_uuid != report.uuid && m.entry_uuid != notes.uuid)
		.count();
	assert_eq!(
		orphans, 0,
		"metadata was created for entries that do not exist"
	);

	// Regression: lookups matched only entries with `metadata_id`, which tagging never set.
	let mut tagged = manager
		.find_entries_by_semantic_tags(&[work.id], false)
		.await?;
	tagged.sort();
	let mut want = vec![report.id, notes.id];
	want.sort();
	assert_eq!(tagged, want);
	assert_eq!(
		manager
			.find_entries_by_semantic_tags(&[urgent.id], false)
			.await?,
		vec![report.id]
	);
	assert!(manager
		.find_entries_by_semantic_tags(&[Uuid::new_v4()], false)
		.await?
		.is_empty());

	manager
		.remove_semantic_tags(report.id, &[urgent.id, ai.id])
		.await?;
	let left = manager.get_semantic_tags_for_entry(report.id).await?;
	assert_eq!(left.len(), 1);
	assert_eq!(left[0].tag_id, work.id);

	// An entry without metadata has nothing to remove or list.
	let untouched = fx.file("copy/report.txt");
	manager
		.remove_semantic_tags(untouched.id, &[work.id])
		.await?;
	assert!(manager
		.get_semantic_tags_for_entry(untouched.id)
		.await?
		.is_empty());

	assert!(manager.get_semantic_tags_for_entry(-1).await.is_err());
	assert!(manager
		.apply_user_semantic_tags(-1, &[work.id], device)
		.await
		.is_err());

	fx.harness.shutdown().await
}

#[tokio::test]
async fn reapplying_a_tag_updates_it_in_place() -> Result<()> {
	let fx = fixture("metadata_upsert").await?;
	let manager = fx.manager();
	let device = fx.harness.device_id;
	let report = fx.file("report.txt");
	let entry_uuid = report.uuid.unwrap();
	let tag = fx.tags().create_tag("draft".into(), None, device).await?;

	let mut first = TagApplication::user_applied(tag.id, device);
	first.applied_variant = Some("v1".into());
	let created = manager
		.apply_semantic_tags(entry_uuid, vec![first], device)
		.await?;
	assert_eq!(created.len(), 1);
	assert_eq!(created[0].version, 1);
	assert_eq!(created[0].instance_attributes, None);

	let mut second = TagApplication::ai_applied(tag.id, 0.4, device);
	second
		.set_instance_attribute("page".into(), 3)
		.expect("serializable attribute");
	let unknown = TagApplication::user_applied(Uuid::new_v4(), device);
	let updated = manager
		.apply_semantic_tags_to_entry(entry_uuid, vec![second, unknown], device)
		.await?;
	assert_eq!(updated.len(), 1, "unknown tags are skipped");
	assert_eq!(updated[0].id, created[0].id);
	assert_eq!(updated[0].version, 2);
	assert_eq!(updated[0].source, "ai");

	let apps = manager.get_semantic_tags_for_entry(report.id).await?;
	assert_eq!(apps.len(), 1);
	assert_eq!(apps[0].instance_attributes["page"], 3);
	assert_eq!(apps[0].applied_variant, None);

	let rows = user_metadata_tag::Entity::find()
		.filter(user_metadata_tag::Column::TagId.eq(created[0].tag_id))
		.all(fx.harness.library.db().conn())
		.await?;
	assert_eq!(rows.len(), 1);

	fx.harness.shutdown().await
}

#[tokio::test]
async fn content_tags_reach_every_copy_of_the_file() -> Result<()> {
	let fx = fixture("metadata_content").await?;
	let manager = fx.manager();
	let device = fx.harness.device_id;
	let report = fx.file("report.txt");
	let copy = fx.file("copy/report.txt");
	assert_eq!(
		report.content_id, copy.content_id,
		"identical files share content"
	);

	let content = wing_core::infra::db::entities::content_identity::Entity::find_by_id(
		report.content_id.expect("content mode identifies files"),
	)
	.one(fx.harness.library.db().conn())
	.await?
	.unwrap();
	let content_uuid = content.uuid.unwrap();
	let tag = fx.tags().create_tag("finance".into(), None, device).await?;

	let created = manager
		.apply_semantic_tags_to_content(
			content_uuid,
			vec![TagApplication::user_applied(tag.id, device)],
			device,
		)
		.await?;
	assert_eq!(created.len(), 1);

	let mut found = manager
		.find_entries_by_semantic_tags(&[tag.id], false)
		.await?;
	found.sort();
	let mut expected = vec![report.id, copy.id];
	expected.sort();
	assert_eq!(found, expected);

	let first = manager.get_or_create_content_metadata(content_uuid).await?;
	let again = manager.get_or_create_content_metadata(content_uuid).await?;
	assert_eq!(first.id, again.id);
	assert!(manager
		.get_metadata_by_content_uuid(Uuid::new_v4())
		.await?
		.is_none());

	fx.harness.shutdown().await
}

#[tokio::test]
async fn hierarchy_lookups_include_descendant_tags() -> Result<()> {
	let fx = fixture("metadata_hierarchy").await?;
	let device = fx.harness.device_id;
	let facade = TaggingFacade::new(fx.harness.library.db().clone());
	let report = fx.file("report.txt");
	let notes = fx.file("notes.md");

	let chain = facade
		.create_tag_hierarchy(
			vec![("Projects".into(), None), ("Website".into(), None)],
			device,
		)
		.await?;
	assert_eq!(chain.len(), 2);

	let applied = facade
		.tag_entry(
			report.id,
			vec!["Website".into(), "Brand new".into()],
			device,
		)
		.await?;
	assert_eq!(applied.len(), 2);
	assert_eq!(applied[0], chain[1].id);
	facade
		.apply_ai_tags(
			notes.id,
			vec![("Projects".into(), 0.9, "title".into())],
			device,
		)
		.await?;

	let direct = facade
		.find_files_by_tags(vec!["Projects".into()], false)
		.await?;
	assert_eq!(direct, vec![notes.id]);
	let mut with_children = facade
		.find_files_by_tags(vec!["Projects".into()], true)
		.await?;
	with_children.sort();
	let mut expected = vec![report.id, notes.id];
	expected.sort();
	assert_eq!(with_children, expected);
	assert!(facade
		.find_files_by_tags(vec!["missing".into()], true)
		.await?
		.is_empty());

	assert!(facade
		.suggest_tags_for_entry(report.id, 5)
		.await?
		.is_empty());
	assert!(facade
		.suggest_tags_for_entry(fx.file("copy/report.txt").id, 5)
		.await?
		.is_empty());

	fx.harness.shutdown().await
}

#[tokio::test]
async fn notes_and_favorites_create_metadata_once() -> Result<()> {
	let fx = fixture("metadata_notes").await?;
	let manager = fx.manager();
	let entry_uuid = fx.file("notes.md").uuid.unwrap();

	assert!(manager
		.get_metadata_by_entry_uuid(entry_uuid)
		.await?
		.is_none());
	let (row, created) = manager.set_favorite(entry_uuid, true).await?;
	assert!(created);
	assert!(row.favorite);
	let (row, created) = manager.set_favorite(entry_uuid, false).await?;
	assert!(!created);
	assert!(!row.favorite);

	manager
		.update_notes(entry_uuid, Some("follow up".into()))
		.await?;
	let metadata = manager.get_or_create_metadata(entry_uuid).await?;
	assert_eq!(metadata.notes.as_deref(), Some("follow up"));
	assert!(!metadata.favorite);
	assert!(metadata.updated_at <= wing_core::timestamp::Timestamp::now());

	manager.update_notes(entry_uuid, None).await?;
	let metadata = manager
		.get_metadata_by_entry_uuid(entry_uuid)
		.await?
		.unwrap();
	assert_eq!(metadata.notes, None);

	let rows = user_metadata::Entity::find()
		.filter(user_metadata::Column::EntryUuid.eq(entry_uuid))
		.all(fx.harness.library.db().conn())
		.await?;
	assert_eq!(rows.len(), 1);

	let other = fx.file("report.txt").uuid.unwrap();
	let output = RpcServer::execute_json_operation(
		"action:metadata.set_favorite.input",
		Some(fx.harness.library.id()),
		json!({ "entry_uuid": other, "is_favorite": true }),
		&fx.harness.core,
	)
	.await
	.map_err(anyhow::Error::msg)?;
	assert_eq!(output["favorite"], true);
	assert_eq!(output["entry_uuid"], json!(other));
	let favorite = manager.get_metadata_by_entry_uuid(other).await?.unwrap();
	assert!(favorite.favorite);
	let error = RpcServer::execute_json_operation(
		"action:metadata.set_favorite.input",
		Some(fx.harness.library.id()),
		json!({ "entry_uuid": Uuid::new_v4(), "is_favorite": true }),
		&fx.harness.core,
	)
	.await
	.unwrap_err();
	assert!(error.contains("does not exist"), "{error}");

	assert_eq!(TagSource::from_str("sync"), Some(TagSource::Sync));
	assert_eq!(TagSource::from_str("robot"), None);
	assert_eq!(TagSource::Import.as_str(), "import");

	fx.harness.shutdown().await
}

#[tokio::test]
async fn location_export_carries_entry_and_content_tags() -> Result<()> {
	let fx = fixture("metadata_export").await?;
	let manager = fx.manager();
	let device = fx.harness.device_id;
	let report = fx.file("report.txt");
	let notes = fx.file("notes.md");

	let work = fx
		.tags()
		.create_tag("work-export".into(), None, device)
		.await?;
	let finance = fx
		.tags()
		.create_tag("finance-export".into(), None, device)
		.await?;
	manager
		.apply_user_semantic_tags(report.id, &[work.id], device)
		.await?;
	manager.set_favorite(notes.uuid.unwrap(), true).await?;
	let content = wing_core::infra::db::entities::content_identity::Entity::find_by_id(
		report.content_id.unwrap(),
	)
	.one(fx.harness.library.db().conn())
	.await?
	.unwrap();
	manager
		.apply_semantic_tags_to_content(
			content.uuid.unwrap(),
			vec![TagApplication::user_applied(finance.id, device)],
			device,
		)
		.await?;

	let export = |path: std::path::PathBuf, include: bool| {
		RpcServer::execute_json_operation(
			"action:locations.export.input",
			Some(fx.harness.library.id()),
			json!({
				"location_uuid": fx.location,
				"export_path": path,
				"include_user_metadata": include,
				"include_tags": include,
			}),
			&fx.harness.core,
		)
	};

	let path = fx.harness.temp_path().join("exports/docs.sql");
	let output = export(path.clone(), true)
		.await
		.map_err(anyhow::Error::msg)?;
	let sql = std::fs::read_to_string(&path)?;
	assert_eq!(output["file_size_bytes"], sql.len() as u64);
	assert_eq!(output["location_name"], "Docs");
	// Report tags, notes favorite, and the content-scoped finance tag.
	assert_eq!(output["stats"]["user_metadata"], 3, "{output}");
	assert_eq!(output["stats"]["tags"], 2, "{output}");
	assert!(sql.contains("'work-export'"));
	// Regression: tags on the content identity were left out of the export.
	assert!(sql.contains("'finance-export'"));
	assert_eq!(
		sql.matches("INSERT OR REPLACE INTO user_metadata_tag")
			.count(),
		2
	);
	assert!(sql.trim_end().ends_with("PRAGMA foreign_keys = ON;"));

	let bare = fx.harness.temp_path().join("exports/bare.sql");
	let output = export(bare.clone(), false)
		.await
		.map_err(anyhow::Error::msg)?;
	assert_eq!(output["stats"]["user_metadata"], 0);
	assert!(!std::fs::read_to_string(&bare)?.contains("INTO user_metadata "));

	let error = RpcServer::execute_json_operation(
		"action:locations.export.input",
		Some(fx.harness.library.id()),
		json!({ "location_uuid": Uuid::new_v4(), "export_path": bare }),
		&fx.harness.core,
	)
	.await
	.unwrap_err();
	assert!(!error.is_empty());

	fx.harness.shutdown().await
}
