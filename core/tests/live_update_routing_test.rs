//! Every path of an entry names the device or the cloud volume that holds it.
//!
//! The library here belongs to two devices with the same home folder, the way two
//! computers of one person do. Rows of the other device are written the way sync
//! writes them, so no second machine is needed. Each case then compares what the
//! queries answer and what the change events carry.

use std::sync::{
	atomic::{AtomicUsize, Ordering},
	Arc,
};
use std::{path::Path, time::Duration};

use anyhow::{Context, Result};
use sea_orm::{ActiveModelTrait, ColumnTrait, DatabaseConnection, EntityTrait, QueryFilter, Set};
use serde_json::{json, Value};
use tempfile::TempDir;
use uuid::Uuid;
use wing_core::{
	domain::{addressing::WingPath, file::File, resource_manager::ResourceManager, ContentKind},
	infra::{
		daemon::rpc::RpcServer,
		db::entities::{
			content_identity, device, directory_paths, entry, entry_closure, location, volume,
		},
		event::{Event, EventSubscriber},
		sync::Syncable,
	},
	library::Library,
	location::{create_location, IndexMode, LocationCreateArgs},
	ops::indexing::{ephemeral::extract_persistent_uuids_for_path, IndexerJob},
	timestamp::Timestamp,
	Core,
};

const SERVER: &str = "home-server";

struct Shelf {
	core: Arc<Core>,
	library: Arc<Library>,
	/// The folder both devices have at the same path.
	photos: String,
	/// This device's volume and its entry for `photos`.
	here: Tree,
	/// The other device's volume and its entry for `photos`.
	server: Tree,
	_temp: TempDir,
}

#[derive(Clone, Copy)]
struct Tree {
	device: Uuid,
	volume: i32,
	folder: i32,
	location: Uuid,
}

impl Shelf {
	/// Both devices have the shared folder in the index.
	async fn new() -> Result<Self> {
		let (core, library, photos, temp) = Self::open().await?;
		let db = library.db().conn();
		let here = add_tree(db, &this_device(&core, db).await?, &photos).await?;
		let server = add_tree(db, &add_device(db, SERVER).await?, &photos).await?;
		Ok(Self {
			core,
			library,
			photos,
			here,
			server,
			_temp: temp,
		})
	}

	async fn open() -> Result<(Arc<Core>, Arc<Library>, String, TempDir)> {
		let temp = TempDir::new()?;
		let core = Arc::new(
			Core::new(temp.path().join("core"))
				.await
				.map_err(|e| anyhow::anyhow!("{e}"))?,
		);
		let library = core
			.libraries
			.create_library("Shelf", None, core.context.clone())
			.await?;
		let photos = temp.path().join("home").join("photos");
		tokio::fs::create_dir_all(&photos).await?;
		let photos = photos.to_string_lossy().into_owned();
		Ok((core, library, photos, temp))
	}

	fn db(&self) -> &DatabaseConnection {
		self.library.db().conn()
	}

	async fn rpc(&self, method: &str, payload: Value) -> Result<Value> {
		RpcServer::execute_json_operation(method, Some(self.library.id()), payload, &self.core)
			.await
			.map_err(anyhow::Error::msg)
	}

	/// The path of `name` in the shared folder of the other device.
	fn on_server(&self, name: &str) -> WingPath {
		WingPath::physical(SERVER.into(), format!("{}/{name}", self.photos))
	}

	/// The path of `name` in the shared folder of this device.
	fn on_this_device(&self, name: &str) -> WingPath {
		WingPath::local(format!("{}/{name}", self.photos))
	}

	/// The names a listing of the shared folder of `device` shows, with their paths.
	async fn listed(
		&self,
		method: &str,
		device: &str,
		descendants: bool,
	) -> Result<Vec<(String, Value)>> {
		let response = self
			.rpc(
				method,
				json!({
					"path": WingPath::physical(device.into(), &self.photos),
					"include_descendants": descendants,
					"sort_by": "name"
				}),
			)
			.await?;
		Ok(named_paths(&response["files"]))
	}

	async fn stop(self) -> Result<()> {
		self.core
			.shutdown()
			.await
			.map_err(|e| anyhow::anyhow!("{e}"))
	}
}

async fn this_device(core: &Core, db: &DatabaseConnection) -> Result<device::Model> {
	device::Entity::find()
		.filter(device::Column::Uuid.eq(core.device.device_id()?))
		.one(db)
		.await?
		.context("this device has a row")
}

fn named_paths(files: &Value) -> Vec<(String, Value)> {
	files
		.as_array()
		.into_iter()
		.flatten()
		.map(|file| {
			(
				file["name"].as_str().unwrap_or_default().to_string(),
				file["wing_path"].clone(),
			)
		})
		.collect()
}

async fn add_device(db: &DatabaseConnection, slug: &str) -> Result<device::Model> {
	let now = Timestamp::now();
	Ok(device::ActiveModel {
		uuid: Set(Uuid::new_v4()),
		name: Set(slug.into()),
		slug: Set(slug.into()),
		os: Set("Linux".into()),
		network_addresses: Set(json!([])),
		is_online: Set(false),
		last_seen_at: Set(now),
		capabilities: Set(json!({})),
		created_at: Set(now),
		updated_at: Set(now),
		sync_enabled: Set(true),
		..Default::default()
	}
	.insert(db)
	.await?)
}

async fn add_volume(db: &DatabaseConnection, device: Uuid) -> Result<i32> {
	let now = Timestamp::now();
	Ok(volume::ActiveModel {
		uuid: Set(Uuid::new_v4()),
		device_id: Set(device),
		fingerprint: Set(Uuid::new_v4().to_string()),
		tracked_at: Set(now),
		last_seen_at: Set(now),
		is_online: Set(true),
		..Default::default()
	}
	.insert(db)
	.await?
	.id)
}

/// A device's volume with one indexed location at `path`.
async fn add_tree(db: &DatabaseConnection, device: &device::Model, path: &str) -> Result<Tree> {
	let volume = add_volume(db, device.uuid).await?;
	let folder = add_folder(db, volume, None, path).await?;
	let now = Timestamp::now();
	let location = location::ActiveModel {
		uuid: Set(Uuid::new_v4()),
		device_id: Set(device.id),
		volume_id: Set(Some(volume)),
		entry_id: Set(Some(folder)),
		name: Set(Some("Photos".into())),
		index_mode: Set("content".into()),
		scan_state: Set("completed".into()),
		total_file_count: Set(0),
		total_byte_size: Set(0),
		created_at: Set(now),
		updated_at: Set(now),
		..Default::default()
	}
	.insert(db)
	.await?;
	Ok(Tree {
		device: device.uuid,
		volume,
		folder,
		location: location.uuid,
	})
}

async fn add_entry(
	db: &DatabaseConnection,
	volume: i32,
	parent: Option<i32>,
	(name, extension): (&str, Option<&str>),
	kind: i32,
	content: Option<i32>,
) -> Result<entry::Model> {
	let now = Timestamp::now();
	let entry = entry::ActiveModel {
		uuid: Set(Some(Uuid::new_v4())),
		name: Set(name.into()),
		kind: Set(kind),
		extension: Set(extension.map(Into::into)),
		content_id: Set(content),
		size: Set(5),
		aggregate_size: Set(0),
		child_count: Set(0),
		file_count: Set(0),
		created_at: Set(now),
		modified_at: Set(now),
		indexed_at: Set(Some(now)),
		parent_id: Set(parent),
		volume_id: Set(Some(volume)),
		..Default::default()
	}
	.insert(db)
	.await?;
	let mut ancestors = vec![(entry.id, 0)];
	if let Some(parent) = parent {
		for row in entry_closure::Entity::find()
			.filter(entry_closure::Column::DescendantId.eq(parent))
			.all(db)
			.await?
		{
			ancestors.push((row.ancestor_id, row.depth + 1));
		}
	}
	entry_closure::Entity::insert_many(ancestors.into_iter().map(|(ancestor, depth)| {
		entry_closure::ActiveModel {
			ancestor_id: Set(ancestor),
			descendant_id: Set(entry.id),
			depth: Set(depth),
		}
	}))
	.exec(db)
	.await?;
	Ok(entry)
}

/// Adds the folder stored at `path` and returns its entry id.
async fn add_folder(
	db: &DatabaseConnection,
	volume: i32,
	parent: Option<i32>,
	path: &str,
) -> Result<i32> {
	let name = path.trim_end_matches('/').rsplit('/').next().unwrap();
	let folder = add_entry(db, volume, parent, (name, None), 1, None).await?;
	directory_paths::ActiveModel {
		entry_id: Set(folder.id),
		path: Set(path.into()),
	}
	.insert(db)
	.await?;
	Ok(folder.id)
}

async fn add_photo(
	db: &DatabaseConnection,
	volume: i32,
	parent: i32,
	name: &str,
	content: i32,
) -> Result<entry::Model> {
	let name = (name, Some("jpg"));
	add_entry(db, volume, Some(parent), name, 0, Some(content)).await
}

async fn add_content(db: &DatabaseConnection, hash: &str) -> Result<i32> {
	let now = Timestamp::now();
	Ok(content_identity::ActiveModel {
		uuid: Set(Some(Uuid::new_v4())),
		content_hash: Set(hash.into()),
		kind_id: Set(ContentKind::Image as i32),
		total_size: Set(5),
		entry_count: Set(1),
		first_seen_at: Set(now),
		last_verified_at: Set(now),
		..Default::default()
	}
	.insert(db)
	.await?
	.id)
}

/// The next change event that carries the file `id`, with that file.
async fn file_event(events: &mut EventSubscriber, id: Uuid) -> Result<(Event, Value)> {
	tokio::time::timeout(Duration::from_secs(20), async {
		loop {
			let event = events.recv().await?;
			let file = match &event {
				Event::ResourceChangedBatch {
					resource_type,
					resources,
					..
				} if resource_type == "file" => resources
					.as_array()
					.into_iter()
					.flatten()
					.find(|file| file["id"] == json!(id))
					.cloned(),
				Event::ResourceChanged {
					resource_type,
					resource,
					..
				} if resource_type == "file" && resource["id"] == json!(id) => Some(resource.clone()),
				_ => None,
			};
			if let Some(file) = file {
				return anyhow::Ok((event, file));
			}
		}
	})
	.await
	.context("no event for the file within 20 s")?
}

#[tokio::test]
async fn a_tag_or_favorite_keeps_a_file_on_its_device() -> Result<()> {
	let shelf = Shelf::new().await?;
	let content = add_content(shelf.db(), "beach").await?;
	let beach = add_photo(
		shelf.db(),
		shelf.server.volume,
		shelf.server.folder,
		"beach",
		content,
	)
	.await?;
	let id = beach.uuid.unwrap();
	let expected = json!(shelf.on_server("beach.jpg"));
	let tag = shelf
		.rpc(
			"action:tags.create.input",
			json!({ "canonical_name": "Summer", "aliases": [] }),
		)
		.await?["tag_id"]
		.clone();

	for (method, payload) in [
		(
			"action:tags.apply.input",
			json!({ "targets": { "type": "EntryUuid", "ids": [id] }, "tag_ids": [tag] }),
		),
		(
			"action:metadata.set_favorite.input",
			json!({ "entry_uuid": id, "is_favorite": true }),
		),
	] {
		let mut events = shelf.core.events.subscribe();
		shelf.rpc(method, payload).await?;
		let (event, file) = file_event(&mut events, id).await?;
		assert_eq!(file["wing_path"], expected, "{method}");
		assert_eq!(file["is_local"], false, "{method}");
		for descendants in [false, true] {
			let folder = |slug: &str| WingPath::physical(slug.into(), &shelf.photos);
			assert!(
				event.affects_path(&folder(SERVER), descendants),
				"{method}: the listing of the other device gets its file"
			);
			assert!(
				!event.affects_path(&folder("local"), descendants),
				"{method}: the listing of this device does not"
			);
		}
	}

	// The file opens from the listing: every query that leads to it names the same place.
	let by_id = shelf
		.rpc("query:files.by_id", json!({ "file_id": id }))
		.await?;
	assert_eq!(by_id["wing_path"], expected);
	assert_eq!(by_id["favorite"], true);
	let listed = shelf
		.listed("query:files.directory_listing", SERVER, false)
		.await?;
	assert_eq!(listed, [("beach".to_string(), expected)]);
	shelf.stop().await
}

#[tokio::test]
async fn the_same_folder_on_two_devices_is_two_listings() -> Result<()> {
	let shelf = Shelf::new().await?;
	let db = shelf.db();
	let (sea, sky) = (add_content(db, "sea").await?, add_content(db, "sky").await?);
	add_photo(db, shelf.server.volume, shelf.server.folder, "sea", sea).await?;
	let album = format!("{}/album", shelf.photos);
	for tree in [shelf.here, shelf.server] {
		let album = add_folder(db, tree.volume, Some(tree.folder), &album).await?;
		let name = if tree.device == shelf.here.device {
			"here"
		} else {
			"there"
		};
		add_photo(db, tree.volume, album, name, sky).await?;
	}

	// A new file on this device, at a path the other device has too.
	let new = add_photo(db, shelf.here.volume, shelf.here.folder, "new", sky).await?;
	let mut events = shelf.core.events.subscribe();
	ResourceManager::new(Arc::new(db.clone()), shelf.core.events.clone())
		.emit_resource_events("entry", vec![new.uuid.unwrap()])
		.await?;
	let (_, file) = file_event(&mut events, new.uuid.unwrap()).await?;
	assert_eq!(file["wing_path"], json!(shelf.on_this_device("new.jpg")));
	assert_eq!(file["is_local"], true);

	for device in ["local".to_string(), shelf.here.device.to_string()] {
		let names: Vec<_> = shelf
			.listed("query:files.directory_listing", &device, false)
			.await?
			.into_iter()
			.map(|(name, _)| name)
			.collect();
		assert_eq!(names, ["album", "new"], "{device}");
	}
	for device in [SERVER.to_string(), shelf.server.device.to_string()] {
		let files = shelf
			.listed("query:files.directory_listing", &device, false)
			.await?;
		assert_eq!(
			files,
			[
				("album".to_string(), json!(shelf.on_server("album"))),
				("sea".to_string(), json!(shelf.on_server("sea.jpg"))),
			],
			"{device}"
		);
	}

	// The Media view of the folder, with its subfolders.
	assert_eq!(
		shelf
			.listed("query:files.media_listing", SERVER, true)
			.await?,
		[
			("sea".to_string(), json!(shelf.on_server("sea.jpg"))),
			(
				"there".to_string(),
				json!(shelf.on_server("album/there.jpg"))
			),
		]
	);
	assert_eq!(
		shelf
			.listed("query:files.media_listing", "local", true)
			.await?,
		[
			(
				"here".to_string(),
				json!(shelf.on_this_device("album/here.jpg"))
			),
			("new".to_string(), json!(shelf.on_this_device("new.jpg"))),
		]
	);
	shelf.stop().await
}

#[tokio::test]
async fn a_shortcut_on_this_device_does_not_hide_the_folder_of_another() -> Result<()> {
	let shelf = Shelf::new().await?;
	let db = shelf.db();
	// The default locations of a library are shortcuts: they index nothing.
	let mut shortcut: location::ActiveModel = location::Entity::find()
		.filter(location::Column::Uuid.eq(shelf.here.location))
		.one(db)
		.await?
		.context("location")?
		.into();
	shortcut.index_mode = Set("none".into());
	shortcut.update(db).await?;
	let sea = add_content(db, "sea").await?;
	let there = add_photo(db, shelf.server.volume, shelf.server.folder, "sea", sea).await?;

	assert_eq!(
		shelf
			.listed("query:files.directory_listing", SERVER, false)
			.await?,
		[("sea".to_string(), json!(shelf.on_server("sea.jpg")))]
	);
	// The file on this disk has the same name, but it is another file: it takes neither the
	// identity nor the tags of the one on the other device.
	tokio::fs::write(std::path::Path::new(&shelf.photos).join("sea.jpg"), "here").await?;
	let here = shelf
		.rpc(
			"query:files.directory_listing",
			json!({ "path": WingPath::physical("local".into(), &shelf.photos), "sort_by": "name" }),
		)
		.await?;
	let files = here["files"].as_array().unwrap();
	assert_eq!(files.len(), 1, "{here}");
	assert_eq!(files[0]["name"], "sea");
	assert_eq!(files[0]["is_local"], true);
	assert_ne!(files[0]["id"], json!(there.uuid.unwrap()));
	shelf.stop().await
}

/// The device that asks is the one of the library, and not the last one that a core in this
/// process started with.
#[tokio::test]
async fn a_second_core_in_the_process_leaves_the_folders_of_the_first_in_place() -> Result<()> {
	let shelf = Shelf::new().await?;
	let db = shelf.db();
	let content = add_content(db, "beach").await?;
	let beach = add_photo(db, shelf.here.volume, shelf.here.folder, "beach", content).await?;
	let (server, folder) = (shelf.server.volume, shelf.server.folder);
	add_photo(db, server, folder, "dune", content).await?;
	let (second, _library, _photos, _temp) = Shelf::open().await?;

	for method in ["query:files.directory_listing", "query:files.media_listing"] {
		// The first request discovers the name collision and switches local paths to IDs.
		let local = shelf.listed(method, "local", false).await?;
		assert_eq!(
			local,
			[(
				"beach".to_string(),
				json!(shelf.on_this_device("beach.jpg"))
			)],
			"{method} on local"
		);
		assert_eq!(
			shelf.listed(method, SERVER, false).await?,
			[("dune".to_string(), json!(shelf.on_server("dune.jpg")))],
			"{method} on {SERVER}"
		);
	}
	let file = shelf
		.rpc("query:files.by_id", json!({ "file_id": beach.uuid }))
		.await?;
	assert_eq!(file["wing_path"], json!(shelf.on_this_device("beach.jpg")));
	let folder = Path::new(&shelf.photos);
	let uuids = extract_persistent_uuids_for_path(db, shelf.library.this_device(), folder).await?;
	assert_eq!(uuids.get(&folder.join("beach.jpg")).copied(), beach.uuid);
	assert!(!uuids.contains_key(&folder.join("dune.jpg")));
	second
		.shutdown()
		.await
		.map_err(|e| anyhow::anyhow!("{e}"))?;
	shelf.stop().await
}

/// Untracking a volume leaves the entries of a scan of the whole volume, and with no location
/// above them nothing says any more on which device they are.
#[tokio::test]
async fn a_folder_of_an_unknown_device_stays_in_its_listing() -> Result<()> {
	let shelf = Shelf::new().await?;
	let db = shelf.db();
	let content = add_content(db, "dune").await?;
	let (volume, folder) = (shelf.server.volume, shelf.server.folder);
	add_photo(db, volume, folder, "dune", content).await?;
	add_photo(db, shelf.here.volume, shelf.here.folder, "beach", content).await?;
	location::Entity::delete_many()
		.filter(location::Column::Uuid.eq(shelf.server.location))
		.exec(db)
		.await?;
	volume::Entity::delete_by_id(volume).exec(db).await?;

	let listing = "query:files.directory_listing";
	assert_eq!(
		shelf.listed(listing, SERVER, false).await?,
		[("dune".to_string(), json!(shelf.on_server("dune.jpg")))]
	);
	// The folder that is known to be here still comes before the one that may be.
	let here = shelf.listed(listing, "local", false).await?;
	assert_eq!(
		here,
		[(
			"beach".to_string(),
			json!(shelf.on_this_device("beach.jpg"))
		)]
	);
	shelf.stop().await
}

/// A Mac makes the UUID of a network volume from its address and mount point.
/// Two of them with the same share then sync one row, which names the one that wrote it last.
#[tokio::test]
async fn a_volume_that_two_devices_share_does_not_move_the_folders_of_one_to_the_other(
) -> Result<()> {
	let shelf = Shelf::new().await?;
	let db = shelf.db();
	let content = add_content(db, "beach").await?;
	let beach = add_photo(db, shelf.here.volume, shelf.here.folder, "beach", content).await?;
	let (volume, folder) = (shelf.server.volume, shelf.server.folder);
	add_photo(db, volume, folder, "dune", content).await?;
	let share = volume::Entity::find_by_id(shelf.here.volume)
		.one(db)
		.await?
		.context("volume")?;
	let mut theirs = share.to_sync_json()?;
	theirs["device_id"] = json!(shelf.server.device);
	volume::Model::apply_state_change(theirs, db).await?;
	let owner = volume::Entity::find_by_id(share.id).one(db).await?;
	assert_eq!(owner.map(|row| row.device_id), Some(shelf.server.device));

	let listing = "query:files.directory_listing";
	for (device, name, place) in [
		("local", "beach", shelf.on_this_device("beach.jpg")),
		(SERVER, "dune", shelf.on_server("dune.jpg")),
	] {
		assert_eq!(
			shelf.listed(listing, device, false).await?,
			[(name.to_string(), json!(place))],
			"{device}"
		);
	}
	let file = shelf
		.rpc("query:files.by_id", json!({ "file_id": beach.uuid }))
		.await?;
	assert_eq!(file["wing_path"], json!(shelf.on_this_device("beach.jpg")));
	let folder = Path::new(&shelf.photos);
	let uuids = extract_persistent_uuids_for_path(db, shelf.here.device, folder).await?;
	assert_eq!(uuids.get(&folder.join("beach.jpg")).copied(), beach.uuid);
	shelf.stop().await
}

#[tokio::test]
async fn a_new_file_is_not_indexed_into_the_folder_of_another_device() -> Result<()> {
	let (core, library, photos, _temp) = Shelf::open().await?;
	let db = library.db().conn();
	let server = add_tree(db, &add_device(db, SERVER).await?, &photos).await?;
	let album = format!("{photos}/album");
	let album_there = add_folder(db, server.volume, Some(server.folder), &album).await?;

	// This device indexes its folder before it has an album of its own.
	let mut events = core.events.subscribe();
	let location = create_location(
		library.clone(),
		&core.events,
		LocationCreateArgs {
			path: photos.clone().into(),
			name: None,
			index_mode: IndexMode::Shallow,
		},
		this_device(&core, db).await?.id,
	)
	.await?;
	tokio::time::timeout(Duration::from_secs(60), async {
		while !matches!(events.recv().await?, Event::IndexingCompleted { .. }) {}
		anyhow::Ok(())
	})
	.await
	.context("the first scan did not end within 60 s")??;

	// A scan of the new album alone finds only the other device's album at that path.
	let on_disk = std::path::PathBuf::from(&album);
	tokio::fs::create_dir(&on_disk).await?;
	tokio::fs::write(on_disk.join("new.jpg"), "new").await?;
	let location = location::Entity::find_by_id(location)
		.one(db)
		.await?
		.context("location")?;
	let scan = |folder: std::path::PathBuf| {
		let mode = IndexMode::Shallow.into();
		let job = IndexerJob::from_location(location.uuid, WingPath::local(folder), mode);
		let library = library.clone();
		async move {
			let handle = library.jobs().dispatch(job).await?;
			let outcome = tokio::time::timeout(Duration::from_secs(60), handle.wait()).await;
			anyhow::Ok(outcome.context("a scan did not end within 60 s")?)
		}
	};
	let files_in = |folder: i32| async move {
		let rows = entry::Entity::find()
			.filter(entry::Column::ParentId.eq(folder))
			.all(db)
			.await?;
		anyhow::Ok(rows.into_iter().map(|row| row.name).collect::<Vec<_>>())
	};
	// The scan may refuse a folder that is not in the index yet. It may not take another one.
	let _ = scan(on_disk).await?;
	assert_eq!(files_in(album_there).await?, Vec::<String>::new());

	scan(photos.clone().into()).await??;
	assert_eq!(files_in(album_there).await?, Vec::<String>::new());
	let album_here = entry::Entity::find()
		.filter(entry::Column::ParentId.eq(location.entry_id))
		.filter(entry::Column::Name.eq("album"))
		.one(db)
		.await?
		.context("the album of this device")?;
	assert_eq!(files_in(album_here.id).await?, ["new"]);
	core.shutdown().await.map_err(|e| anyhow::anyhow!("{e}"))
}

#[tokio::test]
async fn every_query_names_the_place_of_an_entry_the_same_way() -> Result<()> {
	let shelf = Shelf::new().await?;
	let db = shelf.db();
	let content = add_content(db, "shared").await?;
	let there = add_photo(
		db,
		shelf.server.volume,
		shelf.server.folder,
		"there",
		content,
	)
	.await?;
	let here = add_photo(db, shelf.here.volume, shelf.here.folder, "here", content).await?;
	// An album that another device also indexes from a cloud drive.
	let drive = add_volume(db, shelf.server.device).await?;
	let cloud_root = add_folder(db, drive, None, "gdrive://sam@example.com/").await?;
	let cloud = add_photo(db, drive, cloud_root, "cloud", content).await?;
	let cloud_path = WingPath::from_uri("gdrive://sam@example.com/cloud.jpg")?;

	let expected = [
		(&here, json!(shelf.on_this_device("here.jpg"))),
		(&there, json!(shelf.on_server("there.jpg"))),
		(&cloud, json!(cloud_path)),
	];
	let ids: Vec<Uuid> = expected.iter().map(|(e, _)| e.uuid.unwrap()).collect();
	let all: Vec<Value> = expected.iter().map(|(_, path)| path.clone()).collect();
	let sorted = |mut paths: Vec<Value>| {
		paths.sort_by_key(|path| path.to_string());
		paths
	};

	let files = File::from_entry_uuids(db, shelf.library.this_device(), &ids).await?;
	assert_eq!(files.len(), 3);
	for file in &files {
		let (_, path) = expected
			.iter()
			.find(|(entry, _)| entry.uuid == Some(file.id))
			.unwrap();
		assert_eq!(&json!(file.wing_path), path);
		// The own path comes first, then the copies.
		assert_eq!(&json!(file.alternate_paths[0]), path);
		assert_eq!(
			sorted(file.alternate_paths.iter().map(|p| json!(p)).collect()),
			sorted(all.clone())
		);
	}

	for (entry, path) in &expected {
		let id = entry.uuid.unwrap();
		let file = shelf
			.rpc("query:files.by_id", json!({ "file_id": id }))
			.await?;
		assert_eq!(&file["wing_path"], path);
		let others: Vec<Value> = all.iter().filter(|p| p != &path).cloned().collect();
		assert_eq!(
			sorted(file["alternate_paths"].as_array().unwrap().clone()),
			sorted(others)
		);
	}
	let here_by_path = shelf
		.rpc(
			"query:files.by_path",
			json!({ "path": format!("{}/here.jpg", shelf.photos) }),
		)
		.await?;
	assert_eq!(
		sorted(here_by_path["alternate_paths"].as_array().unwrap().clone()),
		sorted(vec![all[1].clone(), all[2].clone()])
	);

	let paths_of = |files: &Value| {
		sorted(
			named_paths(files)
				.into_iter()
				.map(|(_, path)| path)
				.collect(),
		)
	};
	let instances = shelf
		.rpc(
			"query:files.alternate_instances",
			json!({ "entry_uuid": ids[0] }),
		)
		.await?;
	assert_eq!(paths_of(&instances["instances"]), sorted(all.clone()));

	let tag = shelf
		.rpc(
			"action:tags.create.input",
			json!({ "canonical_name": "Shared", "aliases": [] }),
		)
		.await?["tag_id"]
		.clone();
	shelf
		.rpc(
			"action:tags.apply.input",
			json!({ "targets": { "type": "EntryUuid", "ids": ids }, "tag_ids": [tag] }),
		)
		.await?;
	let tagged = shelf
		.rpc(
			"query:files.by_tag",
			json!({ "tag_id": tag, "include_children": false, "min_confidence": 0.0 }),
		)
		.await?;
	assert_eq!(paths_of(&tagged["files"]), sorted(all.clone()));

	// An empty query is how the interface lists recents and favorites.
	for query in ["", "there", "cloud"] {
		let found = shelf
			.rpc(
				"query:search.files",
				json!({
					"query": query,
					"scope": "Library",
					"mode": "Fast",
					"filters": { "file_types": ["jpg"], "locations": null, "date_range": null,
						"size_range": null, "tags": null, "content_types": null,
						"include_hidden": null, "include_archived": null },
					"sort": { "field": "Name", "direction": "Asc" },
					"pagination": { "limit": 50, "offset": 0 }
				}),
			)
			.await?;
		let results: Vec<Value> = found["results"]
			.as_array()
			.unwrap()
			.iter()
			.map(|result| result["file"].clone())
			.collect();
		let wanted: Vec<Value> = match query {
			"" => all.clone(),
			"there" => vec![all[1].clone()],
			_ => vec![all[2].clone()],
		};
		assert_eq!(paths_of(&json!(results)), sorted(wanted), "query {query:?}");
	}

	let alone = add_content(db, "alone").await?;
	add_photo(db, shelf.server.volume, shelf.server.folder, "alone", alone).await?;
	let unique = shelf
		.rpc(
			"query:files.unique_to_location",
			json!({ "location_id": shelf.server.location, "limit": null }),
		)
		.await?;
	assert_eq!(
		named_paths(&unique["unique_files"]),
		[("alone".to_string(), json!(shelf.on_server("alone.jpg")))]
	);
	shelf.stop().await
}

#[tokio::test]
async fn an_indexed_cloud_folder_lists_the_photos_of_its_subfolders() -> Result<()> {
	let shelf = Shelf::new().await?;
	let db = shelf.db();
	let content = add_content(db, "cloud").await?;
	let drive = add_volume(db, shelf.here.device).await?;
	let root = add_folder(db, drive, None, "gdrive://sam@example.com/").await?;
	// Backends store a folder with or without the slash at its end.
	let trips = add_folder(db, drive, Some(root), "gdrive://sam@example.com/trips/").await?;
	let rome = add_folder(
		db,
		drive,
		Some(trips),
		"gdrive://sam@example.com/trips/rome",
	)
	.await?;
	add_photo(db, drive, root, "cover", content).await?;
	add_photo(db, drive, trips, "map", content).await?;
	let forum = add_photo(db, drive, rome, "forum", content).await?;
	let at = |path: &str| {
		WingPath::from_uri(&format!("gdrive://sam@example.com/{path}")).expect("cloud path")
	};

	for (folder, descendants, expected) in [
		(
			"",
			true,
			&["cover.jpg", "trips/rome/forum.jpg", "trips/map.jpg"][..],
		),
		(
			"trips",
			true,
			&["trips/rome/forum.jpg", "trips/map.jpg"][..],
		),
		("trips", false, &["trips/map.jpg"][..]),
		("trips/rome", true, &["trips/rome/forum.jpg"][..]),
	] {
		let media = shelf
			.rpc(
				"query:files.media_listing",
				json!({
					"path": at(folder), "include_descendants": descendants, "sort_by": "name"
				}),
			)
			.await?;
		let paths: Vec<Value> = named_paths(&media["files"])
			.into_iter()
			.map(|(_, path)| path)
			.collect();
		let expected: Vec<Value> = expected.iter().map(|path| json!(at(path))).collect();
		assert_eq!(paths, expected, "folder {folder:?}");
	}

	// A live update of a photo carries the same address, so the view keeps it.
	let mut events = shelf.core.events.subscribe();
	let id = forum.uuid.unwrap();
	shelf
		.rpc(
			"action:metadata.set_favorite.input",
			json!({ "entry_uuid": id, "is_favorite": true }),
		)
		.await?;
	let (event, file) = file_event(&mut events, id).await?;
	assert_eq!(file["wing_path"], json!(at("trips/rome/forum.jpg")));
	assert_eq!(file["is_local"], false);
	assert!(event.affects_path(&at("trips"), true));
	assert!(event.affects_path(&at("trips/rome"), false));
	assert!(!event.affects_path(&at("other"), true));
	shelf.stop().await
}

/// How many statements building the files of `ids` sends to the database.
async fn statements(db: &DatabaseConnection, ids: &[Uuid]) -> Result<usize> {
	let count = Arc::new(AtomicUsize::new(0));
	let mut counted = db.clone();
	counted.set_metric_callback({
		let count = count.clone();
		move |_| {
			count.fetch_add(1, Ordering::SeqCst);
		}
	});
	let files =
		File::from_entry_uuids(&counted, wing_core::device::get_current_device_id(), ids).await?;
	anyhow::ensure!(files.len() == ids.len(), "every entry becomes a file");
	Ok(count.load(Ordering::SeqCst))
}

#[tokio::test]
async fn a_batch_of_a_thousand_entries_runs_no_query_per_entry() -> Result<()> {
	let shelf = Shelf::new().await?;
	let db = shelf.db();
	let mut ids = Vec::new();
	for n in 0..1_000 {
		// Half of the files are on each device, and each has a copy on the other one.
		if n % 2 == 0 {
			let content = add_content(db, &format!("hash-{n}")).await?;
			for tree in [shelf.here, shelf.server] {
				let name = format!("photo-{n}");
				let photo = add_photo(db, tree.volume, tree.folder, &name, content).await?;
				ids.push(photo.uuid.unwrap());
			}
		}
	}
	assert_eq!(ids.len(), 1_000);
	let few = statements(db, &ids[..10]).await?;
	let many = statements(db, &ids).await?;
	eprintln!("statements for 10 files: {few}, for 1,000 files: {many}");
	assert!(many <= few + 4, "{few} for 10 files, {many} for 1,000");
	assert!(many <= 16, "{many} statements for 1,000 files");
	shelf.stop().await
}
