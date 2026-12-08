mod helpers;

use std::sync::Arc;

use helpers::IndexingHarnessBuilder;
use wing_core::{
	domain::tag::{PrivacyLevel, RelationshipType, TagType},
	ops::tags::TagManager,
};

#[tokio::test]
async fn searches_aliases_and_respects_namespace_and_type_filters() -> anyhow::Result<()> {
	let harness = IndexingHarnessBuilder::new("tag-manager-search")
		.disable_watcher()
		.build()
		.await?;
	let manager = TagManager::new(Arc::new(harness.library.db().conn().clone()));
	let tag = manager
		.create_tag_entity_full(
			"Project".into(),
			Some("office".into()),
			None,
			None,
			None,
			vec!["uniquealias".into()],
			Some(TagType::Standard),
			None,
			None,
			None,
			false,
			None,
			None,
			None,
			harness.device_id,
		)
		.await?;

	let found = manager
		.search_tags(
			"uniquealias",
			Some("office"),
			Some(TagType::Standard),
			false,
		)
		.await?;
	assert_eq!(found.len(), 1);
	assert_eq!(found[0].id, tag.uuid);
	assert!(manager
		.search_tags("uniquealias", Some("elsewhere"), None, false)
		.await?
		.is_empty());
	assert!(manager
		.search_tags("uniquealias", Some("office"), Some(TagType::Privacy), false)
		.await?
		.is_empty());
	assert!(manager
		.search_tags("absent", None, None, false)
		.await?
		.is_empty());
	let mut archived = manager
		.create_tag("Archived".into(), Some("office".into()), harness.device_id)
		.await?;
	archived.privacy_level = PrivacyLevel::Archive;
	archived.display_name = Some("Old project".into());
	let updated = manager.update_tag(&archived).await?;
	assert_eq!(updated.display_name.as_deref(), Some("Old project"));
	assert_eq!(updated.privacy_level, PrivacyLevel::Archive);
	let visible = manager.search_tags("", Some("office"), None, false).await?;
	assert!(visible.iter().any(|item| item.id == tag.uuid));
	assert!(!visible.iter().any(|item| item.id == archived.id));
	let including_archived = manager.search_tags("", Some("office"), None, true).await?;
	assert!(including_archived.iter().any(|item| item.id == archived.id));
	harness.shutdown().await?;
	Ok(())
}

#[tokio::test]
async fn hierarchy_tracks_children_and_rejects_cycles() -> anyhow::Result<()> {
	let harness = IndexingHarnessBuilder::new("tag-manager-hierarchy")
		.disable_watcher()
		.build()
		.await?;
	let manager = TagManager::new(Arc::new(harness.library.db().conn().clone()));
	let parent = manager
		.create_tag("Parent".into(), None, harness.device_id)
		.await?;
	let child = manager
		.create_tag("Child".into(), None, harness.device_id)
		.await?;
	manager
		.create_relationship(parent.id, child.id, RelationshipType::ParentChild, None)
		.await?;
	assert!(manager
		.get_direct_children(parent.id)
		.await?
		.contains(&child.id));
	assert!(manager
		.get_ancestors(child.id)
		.await?
		.iter()
		.any(|tag| tag.id == parent.id));
	assert!(manager
		.create_relationship(child.id, parent.id, RelationshipType::ParentChild, None)
		.await
		.is_err());
	manager.delete_tag(child.id).await?;
	assert!(manager.get_direct_children(parent.id).await?.is_empty());
	assert!(manager.get_tags_by_ids(&[child.id]).await?.is_empty());
	assert!(manager.delete_tag(child.id).await.is_err());
	harness.shutdown().await?;
	Ok(())
}

mod usage {
	use std::sync::Arc;

	use serde_json::json;
	use uuid::Uuid;
	use wing_core::{
		domain::tag::{PatternType, RelationshipType, TagApplication, TagError},
		infra::daemon::rpc::RpcServer,
		ops::tags::{
			manager::{TagClosureService, TagConflictResolver, TagUsageAnalyzer},
			TagManager,
		},
	};

	use super::helpers::IndexingHarnessBuilder;

	#[tokio::test]
	async fn ambiguous_names_rank_by_namespace_usage_and_hierarchy() -> anyhow::Result<()> {
		let harness = IndexingHarnessBuilder::new("tag-manager-ambiguous")
			.disable_watcher()
			.build()
			.await?;
		let db = Arc::new(harness.library.db().conn().clone());
		let manager = TagManager::new(db.clone());
		let device = harness.device_id;

		let island = manager
			.create_tag("Java".into(), Some("places".into()), device)
			.await?;
		let language = manager
			.create_tag("Java".into(), Some("languages".into()), device)
			.await?;
		let rust = manager
			.create_tag("Rust".into(), Some("languages".into()), device)
			.await?;
		let programming = manager
			.create_tag("Programming".into(), None, device)
			.await?;
		manager
			.create_relationship(
				programming.id,
				language.id,
				RelationshipType::ParentChild,
				None,
			)
			.await?;

		// A name with one match needs no ranking.
		assert_eq!(
			manager
				.resolve_ambiguous_tag("Rust", std::slice::from_ref(&island))
				.await?
				.len(),
			1
		);
		// The language shares a namespace with Rust and sits below Programming.
		let ranked = manager
			.resolve_ambiguous_tag("Java", &[rust.clone(), programming.clone()])
			.await?;
		assert_eq!(
			ranked.iter().map(|tag| tag.id).collect::<Vec<_>>(),
			[language.id, island.id]
		);

		// Tags applied together are counted in both directions.
		let analyzer = TagUsageAnalyzer::new(db.clone());
		for _ in 0..3 {
			manager
				.record_tag_usage(&[
					TagApplication::user_applied(island.id, device),
					TagApplication::user_applied(rust.id, device),
				])
				.await?;
		}
		let mut pairs = analyzer.get_frequent_co_occurrences(3).await?;
		pairs.sort();
		let mut expected = vec![(island.id, rust.id, 3), (rust.id, island.id, 3)];
		expected.sort();
		assert_eq!(pairs, expected);
		assert!(analyzer.get_frequent_co_occurrences(4).await?.is_empty());
		let score = analyzer
			.calculate_co_occurrence_score(&island, &[rust.clone(), programming.clone()])
			.await?;
		assert!((score - 0.03).abs() < f32::EPSILON, "{score}");
		assert_eq!(
			analyzer
				.calculate_co_occurrence_score(&language, std::slice::from_ref(&programming))
				.await?,
			0.0
		);

		// Through the daemon, with context tags, the ranked list is cut to the limit.
		let output = RpcServer::execute_json_operation(
			"query:tags.search",
			Some(harness.library.id()),
			json!({
				"query": "Java",
				"resolve_ambiguous": true,
				"context_tag_ids": [rust.id],
				"limit": 1,
			}),
			&harness.core,
		)
		.await
		.map_err(anyhow::Error::msg)?;
		assert_eq!(output["disambiguated"], true);
		assert_eq!(output["tags"].as_array().unwrap().len(), 1);

		// Pairs used together often enough are suggested once, until they are related.
		for _ in 0..7 {
			manager
				.record_tag_usage(&[
					TagApplication::user_applied(island.id, device),
					TagApplication::user_applied(rust.id, device),
				])
				.await?;
		}
		let patterns = manager.discover_organizational_patterns().await?;
		assert_eq!(patterns.len(), 1, "one suggestion per pair: {patterns:?}");
		assert!(matches!(
			patterns[0].pattern_type,
			PatternType::FrequentCoOccurrence
		));
		let mut involved = patterns[0].tags_involved.clone();
		involved.sort();
		let mut pair = vec![island.id, rust.id];
		pair.sort();
		assert_eq!(involved, pair);
		assert!((patterns[0].confidence - 0.1).abs() < f32::EPSILON);
		manager
			.create_relationship(island.id, rust.id, RelationshipType::Related, None)
			.await?;
		assert!(manager.discover_organizational_patterns().await?.is_empty());

		// Paths only run from ancestor to descendant.
		let closure = TagClosureService::new(db.clone());
		assert_eq!(
			closure
				.get_path_between(programming.id, language.id)
				.await?,
			Some(vec![programming.id, language.id])
		);
		assert_eq!(
			closure
				.get_path_between(language.id, programming.id)
				.await?,
			None
		);
		assert!(matches!(
			closure.get_path_between(Uuid::new_v4(), language.id).await,
			Err(TagError::TagNotFound)
		));
		assert!(matches!(
			closure.get_path_between(language.id, Uuid::new_v4()).await,
			Err(TagError::TagNotFound)
		));

		harness.shutdown().await?;
		Ok(())
	}

	#[tokio::test]
	async fn merging_applications_keeps_the_union_and_the_highest_confidence() -> anyhow::Result<()>
	{
		let device = Uuid::new_v4();
		let shared = Uuid::new_v4();
		let local_only = Uuid::new_v4();
		let remote_only = Uuid::new_v4();
		let mut local = TagApplication::ai_applied(shared, 0.4, device);
		local.set_instance_attribute("page".into(), 3)?;
		let mut remote = TagApplication::ai_applied(shared, 0.9, device);
		remote.set_instance_attribute("page".into(), 7)?;
		remote.set_instance_attribute("line".into(), 12)?;
		remote.applied_context = Some("invoice".into());
		let lower = TagApplication::ai_applied(local_only, 0.8, device);
		let mut weaker_remote = TagApplication::ai_applied(local_only, 0.2, device);
		weaker_remote.applied_context = None;

		let result = TagConflictResolver::new()
			.merge_tag_applications(
				vec![local, lower],
				vec![
					remote,
					weaker_remote,
					TagApplication::user_applied(remote_only, device),
				],
			)
			.await?;
		assert_eq!(result.merged_applications.len(), 3);
		assert!(result.conflicts.is_empty());
		assert_eq!(
			result.merge_summary,
			"Merged 3 tag applications with 0 conflicts"
		);
		let merged = |id: Uuid| {
			result
				.merged_applications
				.iter()
				.find(|app| app.tag_id == id)
				.unwrap()
				.clone()
		};
		let shared = merged(shared);
		assert_eq!(shared.confidence, 0.9);
		assert_eq!(shared.instance_attributes["page"], json!(3), "local wins");
		assert_eq!(shared.instance_attributes["line"], json!(12));
		assert_eq!(shared.applied_context.as_deref(), Some("invoice"));
		assert_eq!(merged(local_only).confidence, 0.8);
		assert!(result
			.merged_applications
			.iter()
			.any(|app| app.tag_id == remote_only));
		Ok(())
	}
}

mod facade {
	use std::sync::Arc;

	use sea_orm::{ColumnTrait, EntityTrait, QueryFilter};
	use wing_core::{
		domain::tag::TagType, infra::db::entities, location::IndexMode, ops::tags::TagManager,
		ops::tags::TaggingFacade,
	};

	use super::helpers::IndexingHarnessBuilder;

	#[tokio::test]
	async fn facade_creates_applies_and_finds_tags() -> anyhow::Result<()> {
		let harness = IndexingHarnessBuilder::new("tag-facade")
			.disable_watcher()
			.build()
			.await?;
		let location = harness.create_test_location("facade").await?;
		location.write_file("invoice.txt", "total").await?;
		location.write_file("receipt.txt", "paid").await?;
		location.index("Facade", IndexMode::Content).await?;
		let entry_id = |name: &'static str| {
			let db = harness.library.db().conn().clone();
			async move {
				anyhow::Ok(
					entities::entry::Entity::find()
						.filter(entities::entry::Column::Name.eq(name))
						.one(&db)
						.await?
						.ok_or_else(|| anyhow::anyhow!("{name} is not indexed"))?
						.id,
				)
			}
		};
		let invoice = entry_id("invoice").await?;
		let receipt = entry_id("receipt").await?;

		let facade = TaggingFacade::new(harness.library.db().clone());
		let device = harness.device_id;
		let simple = facade
			.create_simple_tag("Bills".into(), Some("#ff0000".into()), device)
			.await?;
		assert_eq!(simple.canonical_name, "Bills");
		let namespaced = facade
			.create_namespaced_tag(
				"Paid".into(),
				"finance".into(),
				Some("#00ff00".into()),
				device,
			)
			.await?;
		assert_eq!(namespaced.namespace.as_deref(), Some("finance"));
		assert_eq!(namespaced.color.as_deref(), Some("#00ff00"));
		let anchor = facade
			.create_organizational_tag("Archive".into(), Some("#0000ff".into()), device)
			.await?;
		assert_eq!(anchor.tag_type, TagType::Organizational);
		assert!(anchor.is_organizational_anchor);
		let variants = facade
			.create_tag_with_variants(
				"JavaScript".into(),
				Some("JS".into()),
				vec!["ECMAScript".into()],
				Some("languages".into()),
				device,
			)
			.await?;
		assert_eq!(variants.abbreviation.as_deref(), Some("JS"));
		assert!(variants.aliases.contains(&"ECMAScript".to_string()));
		let chain = facade
			.create_tag_hierarchy(
				vec![
					("Documents".into(), None),
					("Finance".into(), None),
					("Taxes".into(), Some("finance".into())),
				],
				device,
			)
			.await?;
		assert_eq!(chain.len(), 3);
		let manager = TagManager::new(Arc::new(harness.library.db().conn().clone()));
		let below_documents: Vec<_> = manager
			.get_descendants(chain[0].id)
			.await?
			.into_iter()
			.map(|tag| tag.id)
			.collect();
		assert!(below_documents.contains(&chain[1].id));
		assert!(below_documents.contains(&chain[2].id));

		// Untagged entries get no suggestions.
		assert!(facade.suggest_tags_for_entry(invoice, 5).await?.is_empty());

		// Existing names are reused, unknown ones are created.
		let applied = facade
			.tag_entry(invoice, vec!["Bills".into(), "Unpaid".into()], device)
			.await?;
		assert_eq!(applied[0], simple.id);
		assert_eq!(manager.find_tags_by_name("Unpaid").await?.len(), 1);
		let ai = facade
			.apply_ai_tags(
				receipt,
				vec![
					("Bills".into(), 0.9, "ocr".into()),
					("Groceries".into(), 0.7, "ocr".into()),
				],
				device,
			)
			.await?;
		assert_eq!(ai[0], simple.id);
		assert_eq!(manager.find_tags_by_name("Groceries").await?.len(), 1);

		let mut bills = facade
			.find_files_by_tags(vec!["Bills".into()], false)
			.await?;
		bills.sort();
		let mut expected = vec![invoice, receipt];
		expected.sort();
		assert_eq!(bills, expected);
		assert!(facade
			.find_files_by_tags(vec!["Nothing".into()], true)
			.await?
			.is_empty());
		assert!(facade.suggest_tags_for_entry(invoice, 5).await?.len() <= 5);

		// Persisted anchors are hierarchy roots with their descendants below.
		let root = manager
			.create_tag_entity_full(
				"Projects".into(),
				None,
				None,
				None,
				None,
				vec![],
				Some(TagType::Organizational),
				None,
				None,
				None,
				true,
				None,
				None,
				None,
				device,
			)
			.await?;
		manager
			.create_relationship(
				root.uuid,
				chain[0].id,
				wing_core::domain::tag::RelationshipType::ParentChild,
				None,
			)
			.await?;
		let hierarchy = facade.get_tag_hierarchy().await?;
		let node = hierarchy
			.iter()
			.find(|node| node.tag.id == root.uuid)
			.expect("the anchor is a root");
		assert!(node
			.children
			.iter()
			.any(|child| child.tag.id == chain[0].id));
		assert_eq!(node.depth(), 1);

		harness.shutdown().await?;
		Ok(())
	}
}
