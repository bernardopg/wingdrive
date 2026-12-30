//! Two devices with the same slug in `device.json`, in one library.
//!
//! The first member keeps the slug and the library gives this device another one. Both have a
//! file at the same path. The paths of the daemon name both devices by their IDs, and an address
//! with the shared slug is refused, because nobody can tell which file is meant.
//!
//! ```bash
//! cargo test -p wing-core --test shared_device_slug_test
//! ```

mod helpers;

use std::{
	collections::{BTreeMap, BTreeSet},
	path::{Path, PathBuf},
	time::Duration,
};

use anyhow::Result;
use helpers::{IndexingHarness, IndexingHarnessBuilder};
use sea_orm::{ActiveModelTrait, ActiveValue::NotSet, EntityTrait, IntoActiveModel, Set};
use serde_json::{json, Value};
use uuid::Uuid;
use wing_core::{
	domain::addressing::{WingPath, WingPathBatch},
	infra::{
		daemon::rpc::RpcServer,
		db::entities::{device, directory_paths, entry, entry_closure, location, wing_item},
		event::Event,
		job::{
			database,
			types::{JobId, JobStatus},
		},
	},
	location::IndexMode,
	ops::{
		files::delete::job::{DeleteJob, DeleteMode},
		search::{FileSearchInput, SearchScope},
	},
};

struct Shared {
	harness: IndexingHarness,
	/// The slug in the `device.json` of both devices. In the library it is the first device's.
	slug: String,
	/// What the library calls this device in its table of devices.
	own_slug: String,
	first_device: Uuid,
	/// An indexed folder that both devices have at this path.
	folder: PathBuf,
}

impl Shared {
	async fn new(name: &str) -> Result<Self> {
		Self::with_first_device(name, None).await
	}

	/// `first_slug` is the slug of the first device, when it has another one than this device.
	async fn with_first_device(name: &str, first_slug: Option<&str>) -> Result<Self> {
		let harness = IndexingHarnessBuilder::new(name)
			.disable_watcher()
			.build()
			.await?;
		let folder = harness.temp_path().join("shared");
		for (file, text) in [("doc.txt", "mine"), ("sub/note.txt", "my note")] {
			let file = folder.join(file);
			std::fs::create_dir_all(file.parent().unwrap())?;
			std::fs::write(file, text)?;
		}
		std::fs::create_dir(harness.temp_path().join("elsewhere"))?;
		harness
			.add_and_index_location(&folder, "Shared", IndexMode::Deep)
			.await?;

		let slug = wing_core::device::own_slug();
		let own_slug = format!("{slug}-2");
		let first_slug = first_slug.unwrap_or(&slug);
		let first_device = add_first_device(&harness, first_slug, &own_slug).await?;
		harness.library.reload_device_cache().await?;
		Ok(Self {
			harness,
			slug,
			own_slug,
			first_device,
			folder,
		})
	}

	fn elsewhere(&self) -> PathBuf {
		self.harness.temp_path().join("elsewhere")
	}

	async fn call(&self, method: &str, input: Value) -> Result<Value, String> {
		let library = Some(self.harness.library.id());
		RpcServer::execute_json_operation(method, library, input, &self.harness.core).await
	}

	/// Every file here with its text and mode.
	fn files(&self) -> BTreeMap<PathBuf, String> {
		let mut files = BTreeMap::new();
		let mut folders = vec![self.folder.clone(), self.elsewhere()];
		while let Some(folder) = folders.pop() {
			for entry in std::fs::read_dir(folder).unwrap() {
				let path = entry.unwrap().path();
				if path.is_dir() {
					folders.push(path.clone());
					files.insert(path, String::new());
				} else {
					let bytes = std::fs::read(&path).unwrap();
					let text = String::from_utf8_lossy(&bytes).into_owned();
					#[cfg(unix)]
					let text = {
						use std::os::unix::fs::PermissionsExt;
						let mode = path.metadata().unwrap().permissions().mode();
						format!("{text} {mode:o}")
					};
					files.insert(path, text);
				}
			}
		}
		files
	}

	/// Waits until the job of a receipt has ended, and says whether it did its work.
	async fn job_succeeds(&self, answer: &Value) -> bool {
		let receipt = answer.get("job_receipt").unwrap_or(answer);
		let Some(id) = receipt.get("id").and_then(Value::as_str) else {
			return true;
		};
		let id: Uuid = id.parse().unwrap();
		let jobs = self.harness.library.jobs();
		if let Some(handle) = jobs.get_job(JobId(id)).await {
			let ended = tokio::time::timeout(Duration::from_secs(60), handle.wait()).await;
			return ended.expect("the job did not end").is_ok();
		}
		let info = jobs.get_job_info(id).await.unwrap().unwrap();
		info.status == JobStatus::Completed
	}
}

/// Gives the slug of this device to another member, which joined before it and has its folder at
/// the same path.
async fn add_first_device(harness: &IndexingHarness, slug: &str, own_slug: &str) -> Result<Uuid> {
	let db = harness.library.db().conn();
	let own = device::Entity::find().one(db).await?.unwrap();
	let mut renamed = own.into_active_model();
	renamed.slug = Set(own_slug.to_string());
	renamed.update(db).await?;
	let first = add_device(harness, "First Computer", slug).await?;

	// Its index: the same folders and files, with IDs of their own.
	let own_location = location::Entity::find().one(db).await?.unwrap();
	let mut ids = BTreeMap::new();
	let mut entries = entry::Entity::find().all(db).await?;
	entries.sort_by_key(|entry| entry.id);
	for own in entries {
		let (own_id, parent) = (own.id, own.parent_id);
		let mut copy = own.into_active_model();
		copy.id = NotSet;
		copy.uuid = Set(Some(Uuid::new_v4()));
		copy.parent_id = Set(parent.map(|parent| ids[&parent]));
		// Its disk is not in this test, so the location says whose entry it is.
		copy.volume_id = Set(None);
		// Both devices have the same `doc.txt`, and each has a note of its own.
		if copy.name.as_ref() == "note" {
			copy.content_id = Set(None);
		}
		ids.insert(own_id, copy.insert(db).await?.id);
	}
	for own in directory_paths::Entity::find().all(db).await? {
		let row = directory_paths::ActiveModel {
			entry_id: Set(ids[&own.entry_id]),
			path: Set(own.path),
		};
		directory_paths::Entity::insert(row).exec(db).await?;
	}
	for own in entry_closure::Entity::find().all(db).await? {
		let row = entry_closure::ActiveModel {
			ancestor_id: Set(ids[&own.ancestor_id]),
			descendant_id: Set(ids[&own.descendant_id]),
			depth: Set(own.depth),
		};
		entry_closure::Entity::insert(row).exec(db).await?;
	}
	let mut copy = own_location.clone().into_active_model();
	copy.id = NotSet;
	copy.uuid = Set(Uuid::new_v4());
	copy.device_id = Set(first.id);
	copy.entry_id = Set(own_location.entry_id.map(|entry| ids[&entry]));
	copy.insert(db).await?;
	Ok(first.uuid)
}

async fn add_device(harness: &IndexingHarness, name: &str, slug: &str) -> Result<device::Model> {
	let db = harness.library.db().conn();
	let own = device::Entity::find().one(db).await?.unwrap();
	let mut added = own.into_active_model();
	added.id = NotSet;
	added.uuid = Set(Uuid::new_v4());
	added.name = Set(name.to_string());
	added.slug = Set(slug.to_string());
	Ok(added.insert(db).await?)
}

fn at(slug: &str, path: impl AsRef<Path>) -> Value {
	json!(WingPath::physical(
		slug.to_string(),
		path.as_ref().to_path_buf()
	))
}

/// Every change that takes an address, with the address of `slug` in each place.
fn changes(slug: &str, folder: &Path, elsewhere: &Path) -> Vec<(&'static str, Value)> {
	let there = |name: &str| at(slug, folder.join(name));
	let here = |path: PathBuf| at("local", path);
	let copy = |sources: Value, destination: Value, is_move: bool| {
		json!({
			"sources": {"paths": [sources]}, "destination": destination, "overwrite": true,
			"verify_checksum": false, "preserve_timestamps": true, "move_files": is_move,
			"copy_method": "Auto", "on_conflict": null
		})
	};
	let delete = |permanent| json!({"targets": {"paths": [there("doc.txt")]}, "permanent": permanent, "recursive": true});
	let mine = || here(folder.join("sub").join("note.txt"));
	let mut changes = vec![
		("files.delete", delete(true)),
		("files.delete", delete(false)),
		(
			"files.rename",
			json!({"target": there("doc.txt"), "new_name": "renamed.txt"}),
		),
		(
			"files.copy",
			copy(there("doc.txt"), here(elsewhere.join("copy.txt")), false),
		),
		(
			"files.copy",
			copy(there("doc.txt"), here(elsewhere.join("moved.txt")), true),
		),
		("files.copy", copy(mine(), there("doc.txt"), false)),
		(
			"files.copy",
			copy(there("doc.txt"), there("sub/doc.txt"), true),
		),
		(
			"files.createFolder",
			json!({"parent": there(""), "name": "made", "items": []}),
		),
		(
			"files.createFile",
			json!({"parent": there(""), "name": "made.txt"}),
		),
		(
			"files.createSymlink",
			json!({"target": mine(), "parent": there(""), "name": "link"}),
		),
		(
			"files.createFromTemplate",
			json!({"template": mine(), "parent": there(""), "name": "from.txt"}),
		),
		(
			"archive.compress",
			json!({
				"sources": [there("doc.txt")], "destination": there(""), "name": "bundle",
				"format": "zip"
			}),
		),
	];
	if cfg!(unix) {
		changes.push((
			"files.setPermissions",
			json!({"path": there("doc.txt"), "mode": 0o600, "recursive": false}),
		));
	}
	changes
}

#[tokio::test]
async fn a_change_with_the_address_of_the_other_device_never_touches_this_one() -> Result<()> {
	let shared = Shared::new("shared_slug_changes").await?;
	let before = shared.files();
	let first_device = shared.first_device.to_string();
	for slug in [&shared.slug, &first_device] {
		for (method, input) in changes(slug, &shared.folder, &shared.elsewhere()) {
			let answer = shared.call(&format!("action:{method}.input"), input).await;
			if *slug == shared.slug {
				let refused = answer.as_ref().expect_err(method);
				for part in ["First Computer", "local://local/", "nothing was done"] {
					assert!(refused.contains(part), "{method}: {refused}");
				}
				assert!(refused.contains(&first_device), "{method}: {refused}");
			} else if method == "files.rename" || method == "files.createFolder" {
				// These work on this disk only, so nobody has to wait for a job to hear it.
				let refused = answer.expect_err(method);
				assert!(refused.contains("is not on this device"), "{refused}");
			} else if let Ok(answer) = answer {
				// Without a connection to the first device there is nothing that it can do.
				let is_done = shared.job_succeeds(&answer).await;
				assert!(!is_done, "{method} says that it worked: {answer}");
			}
			assert_eq!(shared.files(), before, "{method} at {slug}");
		}
	}
	shared.harness.shutdown().await
}

#[tokio::test]
async fn trash_restore_requires_an_unambiguous_local_address() -> Result<()> {
	use wing_core::{
		infra::action::CoreAction,
		ops::trash::{TrashRestoreAction, TrashRestoreInput},
	};

	let shared = Shared::new("shared_slug_trash").await?;
	let restore = |slug: &str| {
		TrashRestoreAction::from_input(TrashRestoreInput {
			ids: vec![],
			original_paths: vec![
				WingPath::physical(slug.into(), shared.folder.join("doc.txt")).to_uri(),
			],
		})
	};
	assert!(restore(&shared.slug).is_err());
	assert!(restore(&shared.first_device.to_string()).is_err());
	assert!(restore("local").is_ok());
	assert!(restore(&wing_core::device::get_current_device_id().to_string()).is_ok());
	shared.harness.shutdown().await
}

#[tokio::test]
async fn this_device_answers_to_the_slug_of_the_library_and_to_no_device() -> Result<()> {
	let shared = Shared::new("shared_slug_own").await?;
	let id = wing_core::device::get_current_device_id().to_string();
	for slug in [&shared.own_slug, "local", &id] {
		for (method, input) in changes(slug, &shared.folder, &shared.elsewhere()) {
			std::fs::write(shared.folder.join("doc.txt"), "mine")?;
			for left in ["renamed.txt", "sub/doc.txt", "made.txt", "link", "from.txt"] {
				let _ = std::fs::remove_file(shared.folder.join(left));
			}
			let _ = std::fs::remove_dir(shared.folder.join("made"));
			let before = shared.files();
			let answer = shared
				.call(&format!("action:{method}.input"), input)
				.await
				.unwrap_or_else(|error| panic!("{method} at {slug}: {error}"));
			assert!(shared.job_succeeds(&answer).await, "{method} at {slug}");
			assert_ne!(shared.files(), before, "{method} at {slug} did nothing");
		}
	}
	shared.harness.shutdown().await
}

#[tokio::test]
async fn reading_shows_the_file_of_the_device_in_the_address() -> Result<()> {
	let shared = Shared::new("shared_slug_reading").await?;
	let doc = shared.folder.join("doc.txt");
	let read = |method: &str, input: Value| {
		let method = format!("query:{method}");
		let shared = &shared;
		async move { shared.call(&method, input).await }
	};
	let list = |slug: &str| {
		json!({
			"path": at(slug, &shared.folder), "limit": null, "include_hidden": false,
			"sort_by": "name", "folders_first": false
		})
	};

	// The lists give both devices the names that the paths have, so a location opens on its own
	// device and an app finds the device of a path.
	let locations = read("locations.list", Value::Null).await.unwrap();
	let mut names: Vec<_> = locations["locations"]
		.as_array()
		.unwrap()
		.iter()
		.map(|location| location["wing_path"]["Physical"]["device_slug"].clone())
		.map(|slug| slug.as_str().unwrap().to_string())
		.collect();
	names.sort();
	let this_device = wing_core::device::get_current_device_id().to_string();
	let mut expected = [this_device.clone(), shared.first_device.to_string()];
	expected.sort();
	assert_eq!(names, expected, "{locations}");
	let devices = json!({"include_offline": true, "include_details": false, "show_paired": false});
	for device in read("devices.list", devices)
		.await
		.unwrap()
		.as_array()
		.unwrap()
	{
		assert_eq!(device["slug"], device["id"], "{device}");
	}

	let mut ids = Vec::new();
	for name in &names {
		let listed = read("files.directory_listing", list(name)).await.unwrap();
		let files = listed["files"].as_array().unwrap();
		assert_eq!(files.len(), 2, "{listed}");
		for file in files {
			assert_eq!(
				file["wing_path"]["Physical"]["device_slug"], *name,
				"{file}"
			);
		}
		let file = files.iter().find(|file| file["name"] == "doc").unwrap();

		let text = WingPath::physical(name.clone(), &doc).to_uri();
		let found = read("files.by_path", json!({ "path": text }))
			.await
			.unwrap();
		assert_eq!(found["id"], file["id"], "{found}");
		assert_eq!(found["wing_path"], at(name, &doc));
		ids.push(file["id"].clone());
	}
	assert_ne!(ids[0], ids[1]);

	// What only the disk knows comes from this device or not at all.
	for (method, path) in [
		("files.permissions", &doc),
		("files.directory_sizes", &shared.folder),
	] {
		let input = |slug: &str| json!({ "path": at(slug, path) });
		let there = read(method, input(&shared.first_device.to_string())).await;
		assert!(there.is_err(), "{method}: {there:?}");
		if cfg!(unix) || method != "files.permissions" {
			let here = read(method, input(&this_device)).await;
			assert!(here.is_ok(), "{method}: {here:?}");
		}
	}

	// The shared slug shows no file at all, as an address and as text.
	let text = WingPath::physical(shared.slug.clone(), &doc).to_uri();
	for (method, input) in [
		("files.directory_listing", list(&shared.slug)),
		(
			"files.permissions",
			json!({ "path": at(&shared.slug, &doc) }),
		),
		("files.by_path", json!({ "path": text })),
		(
			"files.compare_folders",
			json!({ "left": text, "right": &shared.folder }),
		),
	] {
		let refused = read(method, input).await.expect_err(method);
		assert!(refused.contains("First Computer"), "{method}: {refused}");
	}
	let duplicates = json!({ "paths": [text], "algorithm": "content_hash", "threshold": 1.0 });
	for (method, input) in [
		("action:files.duplicate_detection.input", duplicates),
		("action:indexing.verify.input", json!({ "path": text })),
	] {
		let refused = shared.call(method, input).await.expect_err(method);
		assert!(refused.contains("First Computer"), "{method}: {refused}");
	}
	shared.harness.shutdown().await
}

/// Every device in the paths of `value`.
fn devices_in(value: &Value) -> BTreeSet<String> {
	match value {
		Value::Array(values) => values.iter().flat_map(devices_in).collect(),
		Value::Object(fields) => {
			let own = value["Physical"]["device_slug"].as_str().map(String::from);
			fields.values().flat_map(devices_in).chain(own).collect()
		}
		_ => BTreeSet::new(),
	}
}

/// A client compares the device of an event with the one of the folder that it shows, and sends
/// back what a list gave it. So lists, files and events have one name for each device.
#[tokio::test]
async fn every_answer_and_event_has_one_name_for_each_device() -> Result<()> {
	// The library renamed this device in both cases. In the second one nobody has its slug.
	for first_slug in [None, Some("first-computer")] {
		let shared = Shared::with_first_device("shared_slug_names", first_slug).await?;
		let this_device = match first_slug {
			None => wing_core::device::get_current_device_id().to_string(),
			Some(_) => shared.slug.clone(),
		};
		let first_device = match first_slug {
			None => shared.first_device.to_string(),
			Some(slug) => slug.to_string(),
		};
		let both = BTreeSet::from([this_device.clone(), first_device.clone()]);
		let ask = async |method: &str, input: Value| -> Value {
			let answer = shared.call(method, input).await;
			answer.unwrap_or_else(|error| panic!("{method}: {error}"))
		};

		let locations = ask("query:locations.list", Value::Null).await;
		assert_eq!(devices_in(&locations), both, "{locations}");
		let doc = shared.folder.join("doc.txt");
		let tag = json!({ "canonical_name": "Report", "aliases": [] });
		let tag = ask("action:tags.create.input", tag).await["tag_id"].clone();
		for (place, other) in [(&this_device, &first_device), (&first_device, &this_device)] {
			let only = BTreeSet::from([place.clone()]);
			let text = WingPath::physical(place.clone(), &doc).to_uri();
			let file = ask("query:files.by_path", json!({ "path": text })).await;
			assert_eq!(file["wing_path"], at(place, &doc));
			// The same content is on both devices.
			assert_eq!(devices_in(&file), both, "{file}");
			let id = &file["id"];
			let by_id = ask("query:files.by_id", json!({ "file_id": id })).await;
			assert_eq!(by_id["wing_path"], at(place, &doc));
			assert_eq!(devices_in(&by_id), both, "{by_id}");
			let copies = json!({ "entry_uuid": id });
			let copies = ask("query:files.alternate_instances", copies).await;
			assert_eq!(devices_in(&copies), both, "{copies}");

			// Every way to write the device gives the same answer.
			let library_slug = if place == &this_device {
				shared.own_slug.as_str()
			} else {
				first_slug.unwrap_or(&first_device)
			};
			for slug in [place.as_str(), library_slug] {
				let folder = at(slug, &shared.folder);
				let list = json!({
					"path": folder, "limit": null, "include_hidden": false, "sort_by": "name",
					"folders_first": false
				});
				let listed = ask("query:files.directory_listing", list).await;
				assert_eq!(listed["files"].as_array().unwrap().len(), 2, "{listed}");
				let paths = json!(listed["files"]
					.as_array()
					.unwrap()
					.iter()
					.map(|file| &file["wing_path"])
					.collect::<Vec<_>>());
				assert_eq!(devices_in(&paths), only, "{listed}");
			}

			// The event of a file goes to the listing of its own device only.
			let folder = shared.folder.join("sub");
			let text = WingPath::physical(place.clone(), folder.join("note.txt")).to_uri();
			let note = ask("query:files.by_path", json!({ "path": text })).await;
			let id = &note["id"];
			let mut events = shared.harness.core.events.subscribe();
			let targets = json!({ "type": "EntryUuid", "ids": [id] });
			let apply = json!({ "targets": targets, "tag_ids": [tag] });
			ask("action:tags.apply.input", apply).await;
			let event = tokio::time::timeout(Duration::from_secs(20), async {
				loop {
					let event = events.recv().await.unwrap();
					let paths = match &event {
						Event::ResourceChanged { metadata, .. }
						| Event::ResourceChangedBatch { metadata, .. } => metadata.as_ref(),
						_ => None,
					};
					// Without a path an event goes to every folder.
					if paths.is_some_and(|m| !m.affected_paths.is_empty()) {
						return event;
					}
				}
			})
			.await
			.expect("no event");
			let scope = |device: &str| WingPath::physical(device.to_string(), &folder);
			assert!(event.affects_path(&scope(place), false), "{event:?}");
			assert!(!event.affects_path(&scope(other), false), "{event:?}");
			assert_eq!(devices_in(&json!(event)), only, "{event:?}");
		}

		let tagged = json!({ "tag_id": tag, "include_children": false, "min_confidence": 0.0 });
		let tagged = ask("query:files.by_tag", tagged).await;
		assert_eq!(tagged["files"].as_array().unwrap().len(), 2, "{tagged}");
		assert_eq!(devices_in(&tagged), both, "{tagged}");
		let found = json!(FileSearchInput::simple("doc".into()));
		let found = ask("query:search.files", found).await;
		assert_eq!(found["results"].as_array().unwrap().len(), 2, "{found}");
		assert_eq!(devices_in(&found), both, "{found}");
		for location in locations["locations"].as_array().unwrap() {
			let unique = json!({ "location_id": location["id"], "limit": null });
			let unique = ask("query:files.unique_to_location", unique).await;
			assert!(devices_in(&unique).is_subset(&both), "{unique}");
		}
		for method in ["query:volumes.list", "query:locations.suggested"] {
			let input = if method == "query:volumes.list" {
				json!({ "filter": "All" })
			} else {
				Value::Null
			};
			let answer = ask(method, input).await;
			assert!(devices_in(&answer).is_subset(&both), "{method}: {answer}");
		}
		shared.harness.shutdown().await?;
	}
	Ok(())
}

/// Outside the index there is only what this device saw on its own disk.
#[tokio::test]
async fn a_folder_of_the_other_device_that_is_not_indexed_shows_no_file_of_this_one() -> Result<()>
{
	let shared = Shared::new("shared_slug_search").await?;
	let folder = shared.elsewhere();
	std::fs::write(folder.join("only-here.txt"), "mine")?;
	let list = json!({
		"path": at("local", &folder), "limit": null, "include_hidden": false,
		"sort_by": "name", "folders_first": false
	});
	let search = |slug: &str| {
		let mut input = FileSearchInput::simple("only-here".into());
		let path = WingPath::physical(slug.to_string(), &folder);
		input.scope = SearchScope::Path { path };
		let shared = &shared;
		async move {
			let found = shared.call("query:search.files", json!(input)).await;
			found.map(|found| found["results"].as_array().unwrap().len())
		}
	};
	// The first listing starts to look at the disk.
	let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
	loop {
		let _ = shared
			.call("query:files.directory_listing", list.clone())
			.await;
		if search("local").await == Ok(1) {
			break;
		}
		assert!(tokio::time::Instant::now() < deadline, "nothing found here");
		tokio::time::sleep(Duration::from_millis(100)).await;
	}
	let first_device = shared.first_device.to_string();
	assert_eq!(search(&first_device).await, Ok(0));

	let validate = |slug: &str| {
		let input = json!({ "path": at(slug, &folder) });
		shared.call("query:locations.validate_path", input)
	};
	assert!(validate("local").await.is_ok());
	let refused = validate(&first_device).await.unwrap_err();
	assert!(refused.contains("is not on this device"), "{refused}");
	shared.harness.shutdown().await
}

/// Items are synced with the path as the first device wrote it, where its own slug means itself.
#[tokio::test]
async fn a_folder_that_the_other_device_pinned_opens_on_that_device() -> Result<()> {
	let shared = Shared::new("shared_slug_pinned").await?;
	let wing = json!({ "name": "Work", "icon": "Folder", "color": "#3B82F6" });
	let wing = shared
		.call("action:wings.create.input", wing)
		.await
		.unwrap();
	let wing = &wing["wing"]["id"];
	let first_device = shared.first_device.to_string();
	let item = json!({
		"wing_id": wing, "group_id": null,
		"item_type": { "Path": { "wing_path": at(&first_device, &shared.folder) } }
	});
	shared
		.call("action:wings.add_item.input", item)
		.await
		.unwrap();
	let db = shared.harness.library.db().conn();
	let mut pinned = 0;
	for item in wing_item::Entity::find().all(db).await? {
		if item.item_type.contains(&first_device) {
			assert!(item.entry_uuid.is_some());
			let text = item.item_type.replace(&first_device, &shared.slug);
			let mut item = item.into_active_model();
			item.item_type = Set(text);
			item.update(db).await?;
			pinned += 1;
		}
	}
	assert_eq!(pinned, 1);

	let layout = json!({ "wing_id": wing });
	let layout = shared.call("query:wings.get_layout", layout).await.unwrap();
	let item = &layout["wing_items"][0];
	assert!(item["resolved_file"].is_object(), "{layout}");
	assert_eq!(devices_in(item), BTreeSet::from([first_device]), "{layout}");
	shared.harness.shutdown().await
}

#[tokio::test]
async fn a_device_that_joins_later_is_found_by_its_slug() -> Result<()> {
	let shared = Shared::new("shared_slug_late").await?;
	let library = &shared.harness.library;
	let id = add_device(&shared.harness, "Late", "late").await?.uuid;
	assert_eq!(library.resolve_device_slug("late"), None);
	// Any request with an address looks at the devices of the library.
	let input = json!({ "path": at("late", shared.folder.join("doc.txt")) });
	assert!(shared.call("query:files.permissions", input).await.is_err());
	assert_eq!(library.resolve_device_slug("late"), Some(id));
	shared.harness.shutdown().await
}

/// A version up to 3.20 saved this device under the slug that another one has now.
#[tokio::test]
async fn a_saved_job_with_the_shared_slug_is_not_continued() -> Result<()> {
	use wing_core::infra::job::traits::Job;

	let shared = Shared::new("shared_slug_jobs").await?;
	let jobs = shared.harness.library.jobs();
	let doc = shared.folder.join("doc.txt");
	let save = |slug: &str| {
		let targets = WingPathBatch::new(vec![WingPath::physical(slug.to_string(), &doc)]);
		let mut job = DeleteJob::new(targets, DeleteMode::Permanent);
		job.confirm_permanent = true;
		rmp_serde::to_vec(&job).unwrap()
	};
	let add = async |slug: &str, status: JobStatus| -> Result<JobId> {
		let id = JobId::new();
		database::jobs::ActiveModel {
			id: Set(id.to_string()),
			name: Set(DeleteJob::NAME.to_string()),
			state: Set(save(slug)),
			status: Set(status.to_string()),
			priority: Set(0),
			created_at: Set(wing_core::timestamp::Timestamp::now()),
			..Default::default()
		}
		.insert(jobs.database().conn())
		.await?;
		Ok(id)
	};
	// What the list of jobs shows
	let listed = async |id: JobId| -> (Value, String) {
		let input = json!({ "status": null });
		let list = shared.call("query:jobs.list", input).await.unwrap();
		let id = id.to_string();
		let mut jobs = list["jobs"].as_array().unwrap().iter();
		let job = jobs.find(|job| job["id"] == id).unwrap();
		let reason = job["error_message"].as_str().unwrap_or_default();
		(job["status"].clone(), reason.to_string())
	};

	// The start of the daemon ends it, whether it was running or paused. It must not wait for a
	// change of the names that gives the address one meaning, which can be the other device.
	for status in [JobStatus::Running, JobStatus::Paused] {
		let refused = add(&shared.slug, status).await?;
		let kept = add(&shared.own_slug, status).await?;
		jobs.reconcile_interrupted_jobs().await?;
		let (now, reason) = listed(refused).await;
		assert_eq!(now, "failed", "{status}");
		assert!(reason.contains("First Computer"), "{status}: {reason}");
		assert!(jobs.resume_job(refused).await.is_err());
		assert_eq!(listed(kept).await, (json!("paused"), String::new()));
		jobs.cancel_job(kept).await?;
	}
	assert!(doc.exists());

	// The same when the device got its name while the job was paused.
	let refused = add(&shared.slug, JobStatus::Paused).await?;
	let mut events = shared.harness.core.events.subscribe();
	let error = jobs.resume_job(refused).await.unwrap_err().to_string();
	assert!(error.contains("First Computer"), "{error}");
	assert_eq!(listed(refused).await, (json!("failed"), error.clone()));
	let told = tokio::time::timeout(Duration::from_secs(10), async {
		loop {
			if let Event::JobFailed { job_id, error, .. } = events.recv().await.unwrap() {
				return (job_id, error);
			}
		}
	});
	assert_eq!(told.await?, (refused.to_string(), error));
	assert!(doc.exists());

	let kept = add(&shared.own_slug, JobStatus::Paused).await?;
	jobs.resume_job(kept).await?;
	let receipt = json!({ "id": kept.to_string() });
	assert!(shared.job_succeeds(&receipt).await);
	assert!(!doc.exists());
	shared.harness.shutdown().await
}

/// A device announces the slug of its own `device.json` each time, also when the library gave it
/// another one. The library refuses two devices with one slug, so the whole update was lost.
#[tokio::test]
async fn a_device_that_registers_again_keeps_the_slug_that_the_library_gave_it() -> Result<()> {
	use wing_core::service::network::{
		protocol::{messaging::Message, LibraryMessage, MessagingProtocolHandler, ProtocolHandler},
		DeviceRegistry, SilentLogger,
	};

	let shared = Shared::new("shared_slug_register").await?;
	let context = shared.harness.core.context.clone();
	let registry = DeviceRegistry::new(
		context.device_manager.clone(),
		context.key_manager.clone(),
		std::sync::Arc::new(SilentLogger),
	);
	let registry = std::sync::Arc::new(tokio::sync::RwLock::new(registry));
	let mut handler = MessagingProtocolHandler::new(registry, None, Default::default());
	handler.set_context(context);
	let third = add_device(&shared.harness, "Laptop", "laptop").await?.uuid;
	for (announced, name, slug) in [
		// The slug of the first device, of nobody, and of this device
		(shared.slug.as_str(), "Third", format!("{}-3", shared.slug)),
		("desk", "Desk", "desk".to_string()),
		(&shared.own_slug, "Second", format!("{}-2", shared.own_slug)),
	] {
		let request = Message::Library(LibraryMessage::RegisterDeviceRequest {
			request_id: Uuid::new_v4(),
			library_id: Some(shared.harness.library.id()),
			device_id: third,
			device_name: name.to_string(),
			device_slug: announced.to_string(),
			os_name: "Linux".to_string(),
			os_version: None,
			hardware_model: None,
			cpu_model: None,
			cpu_architecture: None,
			cpu_cores_physical: None,
			cpu_cores_logical: None,
			cpu_frequency_mhz: None,
			memory_total_bytes: None,
			form_factor: None,
			manufacturer: None,
			gpu_models: None,
			boot_disk_type: None,
			boot_disk_capacity_bytes: None,
			swap_total_bytes: None,
		});
		let answer = handler
			.handle_request(third, serde_json::to_vec(&request)?)
			.await?;
		let Message::Library(LibraryMessage::RegisterDeviceResponse {
			success, message, ..
		}) = serde_json::from_slice(&answer)?
		else {
			panic!("another answer: {}", String::from_utf8_lossy(&answer));
		};
		assert!(success, "{announced}: {message:?}");
		let devices = device::Entity::find();
		let devices = devices.all(shared.harness.library.db().conn()).await?;
		let row = devices.iter().find(|device| device.uuid == third).unwrap();
		assert_eq!((&*row.name, &*row.slug), (name, &*slug));
		let own = devices.iter().find(|d| d.slug == shared.own_slug).unwrap();
		assert_eq!(own.uuid, wing_core::device::get_current_device_id());
	}
	shared.harness.shutdown().await
}

#[tokio::test]
async fn another_name_for_this_device_makes_the_addresses_readable_again() -> Result<()> {
	let mut shared = Shared::new("shared_slug_rename").await?;
	let renamed = json!({ "name": null, "slug": "my-laptop" });
	shared
		.call("action:device.update.input", renamed)
		.await
		.unwrap();
	// An open tab or a running job can still have the shared slug.
	let doc = shared.folder.join("doc.txt");
	let input = |slug: &str| json!({"path": at(slug, shared.folder.join("doc.txt"))});
	let refused = shared
		.call("query:files.permissions", input(&shared.slug))
		.await;
	assert!(refused.is_err(), "{refused:?}");

	shared.harness = shared.harness.restart().await?;
	let library = Some(shared.harness.library.id());
	let locations = RpcServer::execute_json_operation(
		"query:locations.list",
		library,
		Value::Null,
		&shared.harness.core,
	)
	.await
	.unwrap();
	let mut names: Vec<_> = locations["locations"]
		.as_array()
		.unwrap()
		.iter()
		.map(|location| location["wing_path"]["Physical"]["device_slug"].to_string())
		.collect();
	names.sort();
	let mut expected = [
		json!("my-laptop").to_string(),
		json!(shared.slug).to_string(),
	];
	expected.sort();
	assert_eq!(names, expected);
	assert!(doc.exists());
	shared.harness.shutdown().await
}
