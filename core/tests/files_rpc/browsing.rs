use std::io::Write;

use anyhow::Result;
use sea_orm::{ActiveModelTrait, ColumnTrait, EntityTrait, QueryFilter, Set};
use serde_json::json;
use uuid::Uuid;
use wing_core::{
	domain::ContentKind,
	infra::db::entities::{content_identity, entry, sidecar, video_media_data},
	ops::files::query::directory_listing::DirectoryListingQuery,
};

use super::{display_name, rpc, IndexMode, IndexingHarnessBuilder, WingPath};

#[tokio::test]
async fn indexed_directory_reports_more_results_when_truncated() -> Result<()> {
	let harness = IndexingHarnessBuilder::new("rpc_directory_limit")
		.disable_watcher()
		.build()
		.await?;
	let folder = harness.create_test_location("indexed").await?;
	folder.write_file("anchor.txt", "small").await?;
	folder.write_file("zebra.txt", "much larger").await?;
	let folder = folder.index("Indexed", IndexMode::Shallow).await?;
	let path = WingPath::local(&folder.path);

	for (limit, names, has_more) in [
		(1, &["zebra.txt"][..], true),
		(2, &["zebra.txt", "anchor.txt"][..], false),
		(0, &[][..], true),
	] {
		let response = rpc(
			&harness,
			"query:files.directory_listing",
			json!({ "path": path, "limit": limit, "sort_by": "size" }),
		)
		.await?;
		let files: Vec<_> = response["files"]
			.as_array()
			.unwrap()
			.iter()
			.map(display_name)
			.collect();
		assert_eq!(files, names);
		assert_eq!(response["has_more"], has_more);
		assert_eq!(response["total_count"], 2);
	}

	harness.shutdown().await
}

#[cfg(unix)]
#[tokio::test]
async fn indexed_folders_first_keeps_symlinks_with_regular_files() -> Result<()> {
	let harness = IndexingHarnessBuilder::new("rpc_directory_folders_first")
		.disable_watcher()
		.build()
		.await?;
	let folder = harness.create_test_location("folders-first").await?;
	folder.create_dir("last-folder").await?;
	folder.write_file("middle.txt", "document").await?;
	tokio::fs::symlink("middle.txt", folder.path().join("first-link")).await?;
	let folder = folder.index("Folders first", IndexMode::Shallow).await?;

	for (options, expected) in [
		(
			json!({"sort_by": "type"}),
			["last-folder", "first-link", "middle.txt"],
		),
		(
			json!({"sort_by": "name", "folders_first": true, "sort_direction": "Desc"}),
			["last-folder", "middle.txt", "first-link"],
		),
	] {
		let mut payload = options;
		payload["path"] = json!(WingPath::local(&folder.path));
		let response = rpc(&harness, "query:files.directory_listing", payload).await?;
		assert_eq!(
			response["files"]
				.as_array()
				.unwrap()
				.iter()
				.map(display_name)
				.collect::<Vec<_>>(),
			expected
		);
	}
	harness.shutdown().await
}

#[tokio::test]
async fn archive_directory_lists_virtual_children_with_stable_addresses() -> Result<()> {
	let harness = IndexingHarnessBuilder::new("rpc_archive_directory")
		.disable_watcher()
		.build()
		.await?;
	let archive = harness.temp_path().join("photos.zip");
	let mut zip = zip::ZipWriter::new(std::fs::File::create(&archive)?);
	for (path, bytes) in [
		("zebra.txt", &b"long text"[..]),
		("anchor.txt", &b"a"[..]),
		("trip/image.png", &b"image"[..]),
		(".hidden", &b"hidden"[..]),
	] {
		zip.start_file(path, zip::write::SimpleFileOptions::default())?;
		zip.write_all(bytes)?;
	}
	zip.finish()?;

	let root = WingPath::local(&archive);
	let response = rpc(
		&harness,
		"query:files.directory_listing",
		json!({ "path": root, "limit": 2, "sort_by": "size", "folders_first": true }),
	)
	.await?;
	let entries = response["files"].as_array().unwrap();
	assert_eq!(
		entries.iter().map(display_name).collect::<Vec<_>>(),
		["trip", "zebra.txt"]
	);
	assert_eq!(response["total_count"], 3);
	assert_eq!(response["has_more"], true);
	assert_eq!(entries[1]["size"], 9);
	assert_eq!(entries[1]["archive"], json!(archive));
	assert_eq!(entries[1]["wing_path"], json!(root.join("zebra.txt")));

	let response = rpc(
		&harness,
		"query:files.directory_listing",
		json!({ "path": root, "include_hidden": true, "sort_by": "name", "sort_direction": "Desc" }),
	)
	.await?;
	let all = response["files"].as_array().unwrap();
	assert_eq!(
		all.iter().map(display_name).collect::<Vec<_>>(),
		["zebra.txt", "trip", "anchor.txt", ".hidden"]
	);
	assert_eq!(all[0]["id"], entries[1]["id"]);
	assert_eq!(response["total_count"], 4);
	assert_eq!(response["has_more"], false);

	let trip = DirectoryListingQuery::new(root.join("trip"));
	let response = rpc(
		&harness,
		"query:files.directory_listing",
		serde_json::to_value(trip.input)?,
	)
	.await?;
	let files = response["files"].as_array().unwrap();
	assert_eq!(files.len(), 1);
	assert_eq!(display_name(&files[0]), "image.png");
	assert_eq!(files[0]["wing_path"], json!(root.join("trip/image.png")));

	let broken = harness.temp_path().join("unreadable.zip");
	tokio::fs::write(&broken, b"not a zip file").await?;
	let error = rpc(
		&harness,
		"query:files.directory_listing",
		json!({ "path": WingPath::local(&broken), "sort_by": "name" }),
	)
	.await
	.unwrap_err();
	assert!(error.to_string().contains("Cannot read archive"), "{error}");

	harness.shutdown().await
}

#[tokio::test]
async fn directory_and_media_listings_keep_video_metadata_and_favorite_state() -> Result<()> {
	let harness = IndexingHarnessBuilder::new("rpc_video_metadata")
		.disable_watcher()
		.build()
		.await?;
	let folder = harness.create_test_location("videos").await?;
	let clip = folder
		.write_file("clip.mp4", "indexed media fixture")
		.await?;
	let folder = folder.index("Videos", IndexMode::Content).await?;
	let db = harness.library.db().conn();
	let entry = entry::Entity::find()
		.filter(entry::Column::Name.eq("clip"))
		.one(db)
		.await?
		.unwrap();
	let entry_uuid = entry.uuid.unwrap();
	let video_uuid = Uuid::new_v4();
	let now = wing_core::timestamp::Timestamp::now();
	let video = video_media_data::ActiveModel {
		uuid: Set(video_uuid),
		width: Set(1280),
		height: Set(720),
		duration_seconds: Set(Some(12.5)),
		created_at: Set(now),
		updated_at: Set(now),
		..Default::default()
	}
	.insert(db)
	.await?;
	let mut content: content_identity::ActiveModel =
		content_identity::Entity::find_by_id(entry.content_id.unwrap())
			.one(db)
			.await?
			.unwrap()
			.into();
	content.video_media_data_id = Set(Some(video.id));
	content.kind_id = Set(ContentKind::Video as i32);
	content.update(db).await?;
	let favorite = rpc(
		&harness,
		"action:metadata.set_favorite.input",
		json!({"entry_uuid": entry_uuid, "is_favorite": true}),
	)
	.await?;
	assert_eq!(favorite["favorite"], true);
	for method in ["query:files.directory_listing", "query:files.media_listing"] {
		let response = rpc(
			&harness,
			method,
			json!({"path": WingPath::local(&folder.path), "sort_by": "name"}),
		)
		.await?;
		assert_eq!(response["total_count"], 1, "{method}");
		let file = &response["files"][0];
		assert_eq!(file["id"], json!(entry_uuid), "{method}");
		assert_eq!(
			file["wing_path"]["Physical"]["path"],
			json!(clip),
			"{method}"
		);
		assert_eq!(file["favorite"], true, "{method}");
		assert_eq!(
			file["video_media_data"]["uuid"],
			json!(video_uuid),
			"{method}"
		);
		assert_eq!(file["video_media_data"]["width"], 1280, "{method}");
		assert_eq!(file["video_media_data"]["height"], 720, "{method}");
		assert_eq!(
			file["video_media_data"]["duration_seconds"], 12.5,
			"{method}"
		);
	}
	harness.shutdown().await
}

#[tokio::test]
async fn directory_and_alternate_instances_resolve_the_correct_tags_per_entry() -> Result<()> {
	let harness = IndexingHarnessBuilder::new("rpc_list_tags")
		.disable_watcher()
		.build()
		.await?;
	let folder = harness.create_test_location("tagged").await?;
	let original = folder.write_file("original.txt", "shared bytes").await?;
	let copy = folder.write_file("nested/copy.txt", "shared bytes").await?;
	let folder = folder.index("Tagged", IndexMode::Deep).await?;

	let db = harness.library.db().conn();
	let row = entry::Entity::find()
		.filter(entry::Column::Name.eq("original"))
		.one(db)
		.await?
		.unwrap();
	let original_id = row.uuid.unwrap();
	let content_id = content_identity::Entity::find_by_id(row.content_id.unwrap())
		.one(db)
		.await?
		.unwrap()
		.uuid
		.unwrap();
	let timestamp = wing_core::timestamp::Timestamp::now();
	sidecar::ActiveModel {
		uuid: Set(Uuid::new_v4()),
		content_uuid: Set(content_id),
		kind: Set("ocr".into()),
		variant: Set("fixture".into()),
		format: Set("json".into()),
		rel_path: Set("fixture.json".into()),
		size: Set(11),
		status: Set("ready".into()),
		version: Set(1),
		created_at: Set(timestamp),
		updated_at: Set(timestamp),
		..Default::default()
	}
	.insert(db)
	.await?;
	let content_tag = rpc(
		&harness,
		"action:tags.create.input",
		json!({ "canonical_name": "Content tag", "aliases": [] }),
	)
	.await?["tag_id"]
		.clone();
	let entry_tag = rpc(
		&harness,
		"action:tags.create.input",
		json!({ "canonical_name": "Entry tag", "aliases": [] }),
	)
	.await?["tag_id"]
		.clone();
	for (target_type, id, tag) in [
		("Content", content_id, &content_tag),
		("EntryUuid", original_id, &entry_tag),
	] {
		let output = rpc(
			&harness,
			"action:tags.apply.input",
			json!({
				"targets": {"type": target_type, "ids": [id]},
				"tag_ids": [tag]
			}),
		)
		.await?;
		assert_eq!(output["entries_affected"], 1);
	}

	let listing = |path: &std::path::Path| {
		rpc(
			&harness,
			"query:files.directory_listing",
			json!({
				"path": WingPath::local(path), "sort_by": "name"
			}),
		)
	};
	let root = listing(&folder.path).await?;
	let child = listing(&folder.path.join("nested")).await?;
	let find_file = |name| {
		root["files"]
			.as_array()
			.unwrap()
			.iter()
			.chain(child["files"].as_array().unwrap())
			.find(|file| display_name(file) == name)
			.unwrap()
	};
	let path_and_tag =
		|file: &serde_json::Value, path: &std::path::Path, tag: &serde_json::Value| {
			assert_eq!(file["wing_path"]["Physical"]["path"], json!(path));
			assert_eq!(file["tags"].as_array().unwrap().len(), 1);
			assert_eq!(file["tags"][0]["id"], *tag);
			assert!(file["sidecars"].as_array().unwrap().iter().any(|item| {
				item["content_uuid"] == json!(content_id)
					&& item["variant"] == "fixture"
					&& item["size"] == 11
			}));
		};
	path_and_tag(find_file("original.txt"), &original, &entry_tag);
	path_and_tag(find_file("copy.txt"), &copy, &content_tag);

	let query = |entry_id: Uuid| {
		rpc(
			&harness,
			"query:files.alternate_instances",
			json!({ "entry_uuid": entry_id }),
		)
	};
	let alternates = query(original_id).await?;
	assert_eq!(alternates["total_count"], 2);
	let alternates = alternates["instances"].as_array().unwrap();
	let find_alternate = |name| {
		alternates
			.iter()
			.find(|file| display_name(file) == name)
			.unwrap()
	};
	path_and_tag(find_alternate("original.txt"), &original, &entry_tag);
	path_and_tag(find_alternate("copy.txt"), &copy, &content_tag);
	let error = query(Uuid::new_v4()).await.unwrap_err();
	assert!(error.to_string().contains("Entry not found"), "{error}");

	let media = rpc(
		&harness,
		"query:files.media_listing",
		json!({
			"path": WingPath::local(&folder.path),
			"include_descendants": true,
			"media_types": [ContentKind::Text],
			"sort_by": "name"
		}),
	)
	.await?;
	assert_eq!(media["total_count"], 2);
	for (file, path) in media["files"]
		.as_array()
		.unwrap()
		.iter()
		.zip([copy, original])
	{
		assert_eq!(file["wing_path"]["Physical"]["path"], json!(path));
		assert!(file["sidecars"]
			.as_array()
			.unwrap()
			.iter()
			.any(|item| item["variant"] == "fixture"));
	}

	// Media can only be listed below an indexed folder of this device or a cloud volume.
	for (path, error) in [
		(
			WingPath::local(harness.temp_path().join("never-indexed")),
			"has not been indexed yet",
		),
		(
			WingPath::from_uri("s3://fixture/never-indexed")?,
			"Cloud directory",
		),
		(
			WingPath::content(Uuid::nil()),
			"Content-addressed paths not supported for media listing",
		),
		(
			WingPath::from_uri("sidecar://00000000-0000-0000-0000-000000000000/ocr/default.json")?,
			"Sidecar paths not supported for media listing",
		),
	] {
		let actual = rpc(
			&harness,
			"query:files.media_listing",
			json!({ "path": path, "sort_by": "name" }),
		)
		.await
		.unwrap_err()
		.to_string();
		assert!(actual.contains(error), "{actual}");
	}

	let by_id = rpc(
		&harness,
		"query:files.by_id",
		json!({ "file_id": original_id }),
	)
	.await?;
	assert_eq!(by_id["id"], json!(original_id));
	assert_eq!(by_id["alternate_paths"].as_array().unwrap().len(), 1);
	assert_eq!(
		by_id["alternate_paths"][0]["Physical"]["path"],
		find_file("copy.txt")["wing_path"]["Physical"]["path"]
	);

	let stats = rpc(&harness, "query:files.content_kind_stats", json!({})).await?;
	assert!(stats["stats"]
		.as_array()
		.unwrap()
		.iter()
		.any(|stat| { stat["kind"] == json!(ContentKind::Text) && stat["file_count"] == 2 }));

	harness.shutdown().await
}
