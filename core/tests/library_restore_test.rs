//! Backup and restore of a password-protected library between two profiles.
//!
//! Every step goes through the daemon's RPC entry point with networking off. A
//! refused restore must leave the backup, the source library and every library
//! of the destination profile byte for byte as they were.
//!
//! ```bash
//! cargo test -p wing-core --test library_restore_test -- --test-threads=1
//! ```

mod helpers;

use std::{
	collections::{BTreeMap, HashSet},
	path::{Path, PathBuf},
	sync::Arc,
	time::Duration,
};

use anyhow::{Context, Result};
use helpers::TestConfigBuilder;
use serde_json::{json, Value};
use tempfile::TempDir;
use uuid::Uuid;
use wing_core::{
	domain::addressing::WingPath,
	infra::daemon::rpc::RpcServer,
	library::Library,
	ops::search::input::{FileSearchInput, SearchMode},
	Core,
};

const PASSWORD: &str = "throwaway ' ; ação 011";

/// Tables a restore must bring back unchanged, column by column.
const TABLES: [&str; 11] = [
	"entries",
	"entry_closure",
	"directory_paths",
	"content_identities",
	"tag",
	"tag_relationship",
	"tag_closure",
	"user_metadata",
	"user_metadata_tag",
	"search_vectors",
	"sidecar",
];

async fn profile(dir: &Path) -> Result<Arc<Core>> {
	tokio::fs::create_dir_all(dir).await?;
	let mut config = TestConfigBuilder::new(dir.to_path_buf()).build()?;
	// A location needs a detected volume.
	config.services.volume_monitoring_enabled = true;
	config.save()?;
	let core = Core::new(dir.to_path_buf())
		.await
		.map_err(|e| anyhow::anyhow!("{e}"))?;
	Ok(Arc::new(core))
}

async fn stop(core: Arc<Core>) -> Result<()> {
	core.libraries.close_all().await?;
	core.shutdown().await.map_err(|e| anyhow::anyhow!("{e}"))
}

async fn rpc(core: &Arc<Core>, library: Option<Uuid>, method: &str, input: Value) -> Result<Value> {
	RpcServer::execute_json_operation(method, library, input, core)
		.await
		.map_err(anyhow::Error::msg)
}

async fn create(core: &Arc<Core>, name: &str, password: Option<&str>) -> Result<Arc<Library>> {
	let mut input = json!({ "name": name });
	if let Some(password) = password {
		input["password"] = json!(password);
	}
	let created = rpc(core, None, "action:libraries.create.input", input).await?;
	let id = serde_json::from_value(created["library_id"].clone())?;
	core.libraries.get_library(id).await.context("not open")
}

async fn export(core: &Arc<Core>, library: Uuid, path: &Path, generated: bool) -> Result<Value> {
	rpc(
		core,
		Some(library),
		"action:libraries.export.input",
		json!({
			"library_id": library,
			"export_path": path,
			"include_thumbnails": generated,
			"include_previews": generated,
		}),
	)
	.await
}

async fn restore(core: &Arc<Core>, backup: &Path, password: Option<&str>) -> Result<Value> {
	let mut input = json!({ "backup_path": backup });
	if let Some(password) = password {
		input["password"] = json!(password);
	}
	rpc(core, None, "action:libraries.restore.input", input).await
}

async fn refused(core: &Arc<Core>, backup: &Path, password: Option<&str>, reason: &str) {
	let error = restore(core, backup, password)
		.await
		.expect_err(reason)
		.to_string();
	assert!(error.contains(reason), "expected {reason:?}, got {error:?}");
	assert!(!error.contains(PASSWORD), "the error repeats the password");
}

/// Every row of `table`, with all its columns, in a stable order.
async fn rows(library: &Library, table: &str) -> Result<Vec<String>> {
	let pool = library.db().conn().get_sqlite_connection_pool();
	let columns: Vec<String> =
		sqlx::query_scalar("SELECT 'quote(\"' || name || '\")' FROM pragma_table_info(?)")
			.bind(table)
			.fetch_all(pool)
			.await?;
	assert!(!columns.is_empty(), "no table {table}");
	let sql = format!(
		"SELECT {} AS row FROM \"{table}\" ORDER BY row",
		columns.join(" || '|' || ")
	);
	Ok(sqlx::query_scalar(sqlx::AssertSqlSafe(sql))
		.fetch_all(pool)
		.await?)
}

async fn column(library: &Library, sql: &'static str) -> Result<Vec<String>> {
	Ok(sqlx::query_scalar(sql)
		.fetch_all(library.db().conn().get_sqlite_connection_pool())
		.await?)
}

async fn jobs(library: &Library) -> Result<Vec<String>> {
	let mut jobs: Vec<String> = library
		.jobs()
		.list_jobs(None)
		.await?
		.iter()
		.map(|job| format!("{} {} {:?}", job.id, job.name, job.status))
		.collect();
	jobs.sort();
	Ok(jobs)
}

/// Every file and folder below `root` with its content.
fn tree(root: &Path) -> BTreeMap<PathBuf, Option<Vec<u8>>> {
	let mut found = BTreeMap::new();
	let mut pending = vec![root.to_path_buf()];
	while let Some(dir) = pending.pop() {
		for entry in std::fs::read_dir(&dir).unwrap() {
			let path = entry.unwrap().path();
			if path.is_dir() {
				pending.push(path.clone());
				found.insert(path, None);
			} else {
				let bytes = std::fs::read(&path).unwrap();
				found.insert(path, Some(bytes));
			}
		}
	}
	found
}

fn copy_tree(from: &Path, to: &Path) {
	std::fs::create_dir_all(to).unwrap();
	for entry in std::fs::read_dir(from).unwrap() {
		let path = entry.unwrap().path();
		let target = to.join(path.file_name().unwrap());
		if path.is_dir() {
			copy_tree(&path, &target);
		} else {
			std::fs::copy(&path, &target).unwrap();
		}
	}
}

fn edit_manifest(backup: &Path, edit: impl FnOnce(&mut Value)) {
	let path = backup.join("backup.json");
	let mut manifest = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
	edit(&mut manifest);
	std::fs::write(path, serde_json::to_vec(&manifest).unwrap()).unwrap();
}

/// Indexes two files, tags one and builds search vectors.
async fn fill(core: &Arc<Core>, library: &Arc<Library>, files: &Path) -> Result<()> {
	std::fs::create_dir_all(files.join("nested"))?;
	std::fs::write(files.join("opaque.txt"), "pagamento boleto")?;
	std::fs::write(files.join("nested/invoice.txt"), "invoice of december")?;
	let id = Some(library.id());
	let slug = wing_core::device::get_current_device_slug();
	rpc(
		core,
		id,
		"action:locations.add.input",
		json!({
			"path": WingPath::new(slug, files.to_path_buf()),
			"name": "Papers",
			"mode": "Deep",
			"job_policies": null,
		}),
	)
	.await?;
	let mut entry = Vec::new();
	for _ in 0..300 {
		entry = column(
			library,
			"SELECT lower(hex(uuid)) FROM entries WHERE name='opaque' AND content_id IS NOT NULL",
		)
		.await?;
		if !entry.is_empty() && library.jobs().list_running_jobs().await.is_empty() {
			break;
		}
		tokio::time::sleep(Duration::from_millis(100)).await;
	}
	let entry: Uuid = entry
		.first()
		.context("opaque.txt was not indexed")?
		.parse()?;
	let tag = rpc(
		core,
		id,
		"action:tags.create.input",
		json!({ "canonical_name": "Taxes", "aliases": ["fiscal"] }),
	)
	.await?;
	rpc(
		core,
		id,
		"action:tags.apply.input",
		json!({ "targets": { "type": "EntryUuid", "ids": [entry] }, "tag_ids": [tag["tag_id"]] }),
	)
	.await?;
	let mut search = FileSearchInput::simple("invoice".into());
	search.mode = SearchMode::Semantic;
	for _ in 0..100 {
		rpc(
			core,
			id,
			"query:search.files",
			serde_json::to_value(&search)?,
		)
		.await?;
		if !rows(library, "search_vectors").await?.is_empty() {
			return Ok(());
		}
		tokio::time::sleep(Duration::from_millis(100)).await;
	}
	anyhow::bail!("no search vectors were stored")
}

#[tokio::test]
async fn protected_backup_restores_on_a_second_profile() -> Result<()> {
	let dir = TempDir::new()?;
	let backup = dir.path().join("backup");
	let source = profile(&dir.path().join("a")).await?;
	let library = create(&source, "Protected", Some(PASSWORD)).await?;
	let id = library.id();
	fill(&source, &library, &dir.path().join("files")).await?;
	library.init_source_manager().await?;
	let sources = library.source_manager().unwrap().engine().sources();
	let schema = wing_archive::schema::parser::parse(
		"[data_type]\nid='proof'\nname='Proof'\n[models.item]\nfields.title='string'\n\
		 [search]\nprimary_model='item'\ntitle='title'\npreview='title'\nsearch_fields=['title']\n",
	)?;
	sources.create("fixture", &schema).await?;
	std::fs::write(library.path().join("mirror-policies.json"), "{}")?;

	// The library stays open while the backup runs.
	let exported = export(&source, id, &backup, false).await?;
	assert_eq!(exported["library_id"], json!(id));
	let mut tables = BTreeMap::new();
	for table in TABLES {
		tables.insert(table, rows(&library, table).await?);
	}
	for table in ["entries", "tag", "user_metadata_tag", "search_vectors"] {
		assert!(
			!tables[table].is_empty(),
			"{table} is empty, so it proves nothing"
		);
	}
	let locations = "SELECT hex(uuid) || name || device_id || entry_id FROM locations ORDER BY 1";
	let devices = "SELECT hex(uuid) FROM devices";
	let source_locations = column(&library, locations).await?;
	assert_eq!(source_locations.len(), 1);
	let source_devices = column(&library, devices).await?;
	let source_jobs = jobs(&library).await?;
	assert!(!source_jobs.is_empty());
	let source_path = library.path().to_path_buf();
	drop(library);
	stop(source).await?;

	let names: HashSet<PathBuf> = tree(&backup)
		.into_keys()
		.filter(|path| path.is_file())
		.map(|path| path.strip_prefix(&backup).unwrap().to_path_buf())
		.collect();
	for name in ["library.json", "library.db", "jobs.db", "backup.json"] {
		assert!(
			names.contains(Path::new(name)),
			"{name} is not in {names:?}"
		);
	}
	assert!(names.contains(Path::new("archive/sources/fixture/data.db")));
	assert!(!names.contains(Path::new("mirror-policies.json")));
	let backup_files = tree(&backup);
	for (path, bytes) in &backup_files {
		let Some(bytes) = bytes else { continue };
		let holds = |text: &str| bytes.windows(text.len()).any(|w| w == text.as_bytes());
		assert!(!holds(PASSWORD), "{} has the password", path.display());
		if path.extension().is_some_and(|ext| ext == "db") {
			assert!(!holds("SQLite format 3"), "{} is plain", path.display());
			assert!(!holds("opaque"), "{} is readable", path.display());
		}
	}
	let source_files = tree(&source_path);

	let target = profile(&dir.path().join("b")).await?;
	let restored = restore(&target, &backup, Some(PASSWORD)).await?;
	assert_eq!(restored["library_id"], json!(id));
	assert_eq!(restored["name"], "Protected");
	let library = target.libraries.get_library(id).await.unwrap();
	assert!(library.path().starts_with(dir.path().join("b")));
	for (table, expected) in &tables {
		assert_eq!(&rows(&library, table).await?, expected, "{table}");
	}
	assert_eq!(column(&library, locations).await?, source_locations);
	assert_eq!(jobs(&library).await?, source_jobs);
	let devices = column(&library, devices).await?;
	for device in &source_devices {
		assert!(devices.contains(device));
	}
	library.init_source_manager().await?;
	let sources = library.source_manager().unwrap().engine().sources();
	sources.open("fixture").await?;
	assert_eq!(tree(&source_path), source_files, "the source changed");
	assert_eq!(tree(&backup), backup_files, "the backup changed");

	// The password is needed again after a restart, as for any protected library.
	let path = library.path().to_path_buf();
	drop(library);
	target.libraries.close_library(id).await?;
	let open = |input| rpc(&target, None, "action:libraries.open.input", input);
	assert!(open(json!({ "path": path })).await.is_err());
	open(json!({ "path": path, "password": PASSWORD })).await?;
	stop(target).await
}

#[tokio::test]
async fn refused_restores_change_nothing() -> Result<()> {
	let dir = TempDir::new()?;
	let backup = dir.path().join("backup");
	let source = profile(&dir.path().join("a")).await?;
	let library = create(&source, "Protected", Some(PASSWORD)).await?;
	let source_path = library.path().to_path_buf();
	export(&source, library.id(), &backup, false).await?;
	sqlx::query("INSERT INTO seaql_migrations VALUES ('m99991231_000001_future', 0)")
		.execute(library.db().conn().get_sqlite_connection_pool())
		.await?;
	let newer = dir.path().join("newer");
	export(&source, library.id(), &newer, false).await?;
	drop(library);
	stop(source).await?;

	// Another library that has the same name and must survive.
	let target = profile(&dir.path().join("b")).await?;
	let other = create(&target, "Protected", None).await?;
	let other_path = other.path().to_path_buf();
	target.libraries.close_library(other.id()).await?;
	drop(other);
	let libraries = other_path.parent().unwrap().to_path_buf();

	let before = [&source_path, &backup, &libraries].map(|path| tree(path));
	let unchanged = |case: &str| {
		for (path, expected) in [&source_path, &backup, &libraries].iter().zip(&before) {
			assert!(
				tree(path) == *expected,
				"{case}: {} changed",
				path.display()
			);
		}
	};

	refused(&target, &backup, None, "password required").await;
	unchanged("missing password");
	refused(
		&target,
		&backup,
		Some("wrong"),
		"Incorrect library password",
	)
	.await;
	unchanged("wrong password");
	refused(&target, &backup, Some("  "), "Invalid library password").await;
	unchanged("blank password");
	refused(&target, &source_path, Some(PASSWORD), "no backup.json").await;
	unchanged("not a backup");
	refused(&target, &newer, Some(PASSWORD), "m99991231_000001_future").await;
	unchanged("schema from a newer version");

	let damaged = dir.path().join("damaged");
	let size = |file: &str| std::fs::metadata(backup.join(file)).unwrap().len();
	type Damage<'a> = (&'a str, Box<dyn Fn() + 'a>, &'a str);
	let mut cases: Vec<Damage> = Vec::new();
	for file in ["library.json", "library.db", "jobs.db"] {
		for keep in [0, size(file) / 2, size(file) - 1] {
			let path = damaged.join(file);
			cases.push((
				"truncated",
				Box::new(move || {
					let file = std::fs::OpenOptions::new().write(true).open(&path);
					file.unwrap().set_len(keep).unwrap();
				}),
				"size the backup recorded",
			));
		}
		let path = damaged.join(file);
		cases.push((
			"missing",
			Box::new(move || std::fs::remove_file(&path).unwrap()),
			"missing from the backup",
		));
	}
	cases.push((
		"flipped byte",
		Box::new(|| {
			let path = damaged.join("library.db");
			let mut bytes = std::fs::read(&path).unwrap();
			let middle = bytes.len() / 2;
			bytes[middle] ^= 1;
			std::fs::write(path, bytes).unwrap();
		}),
		"digest the backup recorded",
	));
	cases.push((
		"tampered page with a matching digest",
		Box::new(|| {
			let path = damaged.join("jobs.db");
			let mut bytes = std::fs::read(&path).unwrap();
			let last = bytes.len() - 100;
			bytes[last] ^= 1;
			let digest = blake3::hash(&bytes).to_hex().to_string();
			std::fs::write(path, bytes).unwrap();
			edit_manifest(&damaged, |manifest| {
				for file in manifest["files"].as_array_mut().unwrap() {
					if file["path"] == "jobs.db" {
						file["blake3"] = json!(digest);
					}
				}
			});
		}),
		"jobs.db is damaged",
	));
	cases.push((
		"truncated manifest",
		Box::new(|| {
			let path = damaged.join("backup.json");
			let bytes = std::fs::read(&path).unwrap();
			std::fs::write(path, &bytes[..bytes.len() / 2]).unwrap();
		}),
		"backup.json is damaged",
	));
	for path in [
		"../escape.db",
		"/etc/hostname",
		"mirror-policies.json",
		"sidecars//x",
	] {
		let damaged = &damaged;
		cases.push((
			"crafted path",
			Box::new(move || {
				edit_manifest(damaged, |manifest| {
					manifest["files"][0]["path"] = json!(path);
				})
			}),
			"unexpected file",
		));
	}
	cases.push((
		"no jobs database listed",
		Box::new(|| {
			edit_manifest(&damaged, |manifest| {
				let files = manifest["files"].as_array_mut().unwrap();
				files.retain(|file| file["path"] != "jobs.db");
			})
		}),
		"does not list jobs.db",
	));
	for (field, value, reason) in [
		("format", json!("other"), "is damaged"),
		("version", json!(2), "not supported"),
		("library_id", json!(Uuid::new_v4()), "another library"),
	] {
		let damaged = &damaged;
		cases.push((
			"wrong manifest field",
			Box::new(move || edit_manifest(damaged, |manifest| manifest[field] = value.clone())),
			reason,
		));
	}
	for (case, damage, reason) in cases {
		copy_tree(&backup, &damaged);
		damage();
		refused(&target, &damaged, Some(PASSWORD), reason).await;
		unchanged(case);
		std::fs::remove_dir_all(&damaged)?;
	}

	// The same name gets a new folder. The same ID is refused, open or closed.
	let restored = restore(&target, &backup, Some(PASSWORD)).await?;
	let path: PathBuf = serde_json::from_value(restored["path"].clone())?;
	assert_ne!(path, other_path);
	refused(&target, &backup, Some(PASSWORD), "already open").await;
	let id = serde_json::from_value(restored["library_id"].clone())?;
	target.libraries.close_library(id).await?;
	let closed = tree(&libraries);
	refused(&target, &backup, Some(PASSWORD), "already exists").await;
	refused(&target, &backup, Some("wrong"), "already exists").await;
	assert!(
		tree(&libraries) == closed,
		"a repeated restore changed a library"
	);
	assert!(tree(&backup) == before[1], "the backup changed");
	stop(target).await
}

#[tokio::test]
async fn unprotected_backup_keeps_generated_files_and_never_overwrites() -> Result<()> {
	let dir = TempDir::new()?;
	let backup = dir.path().join("backup");
	let source = profile(&dir.path().join("a")).await?;
	let library = create(&source, "Plain", None).await?;
	let id = library.id();
	for file in [
		"sidecars/content/ab/cd/thumb.webp",
		"previews/deep/one.webp",
	] {
		let path = library.path().join(file);
		std::fs::create_dir_all(path.parent().unwrap())?;
		std::fs::write(path, file)?;
	}

	let error = export(&source, id, &dir.path().join("x.winglibrary"), false)
		.await
		.unwrap_err();
	assert!(error.to_string().contains(".winglibrary"), "{error}");
	std::fs::create_dir(&backup)?;
	std::fs::write(backup.join("keep.txt"), "mine")?;
	let error = export(&source, id, &backup, true).await.unwrap_err();
	assert!(error.to_string().contains("already exists"), "{error}");
	assert_eq!(tree(&backup).len(), 1);
	std::fs::remove_file(backup.join("keep.txt"))?;

	let exported = export(&source, id, &backup, true).await?;
	for file in exported["exported_files"].as_array().unwrap() {
		assert!(Path::new(file.as_str().unwrap()).is_file(), "{file}");
	}
	let leftovers = std::fs::read_dir(dir.path())?
		.filter(|entry| {
			let name = entry.as_ref().unwrap().file_name();
			name.to_string_lossy().starts_with(".wing-")
		})
		.count();
	assert_eq!(leftovers, 0, "a refused export left its staging folder");
	let first = tree(&backup);
	assert!(export(&source, id, &backup, true).await.is_err());
	assert!(tree(&backup) == first, "a second export changed the backup");
	drop(library);
	stop(source).await?;

	let target = profile(&dir.path().join("b")).await?;
	refused(&target, &backup, Some("unneeded"), "has no password").await;
	// A new profile starts with a default library.
	let libraries = target.libraries.count_library_directories().await;
	// Two restores at once: one wins, the other finds the library there.
	let (one, two) = tokio::join!(
		restore(&target, &backup, None),
		restore(&target, &backup, None)
	);
	assert!(one.is_ok() != two.is_ok(), "{one:?} {two:?}");
	let restored = one.or(two)?;
	let path: PathBuf = serde_json::from_value(restored["path"].clone())?;
	for file in [
		"sidecars/content/ab/cd/thumb.webp",
		"previews/deep/one.webp",
	] {
		assert_eq!(std::fs::read_to_string(path.join(file))?, file);
	}
	assert_eq!(
		target.libraries.count_library_directories().await,
		libraries + 1,
		"the losing restore left a library behind"
	);
	stop(target).await
}

/// A daemon that dies during a backup leaves its hidden folder and the note about it.
#[tokio::test]
async fn the_next_start_removes_an_unfinished_backup() -> Result<()> {
	let dir = TempDir::new()?;
	let data = dir.path().join("a");
	let notes = data.join("unfinished-backups");
	let target = dir.path().join("target");
	std::fs::create_dir(&target)?;

	// A backup that ends takes its note along.
	let core = profile(&data).await?;
	let library = create(&core, "Saved", None).await?;
	let destination = target.join("backup");
	export(&core, library.id(), &destination, false).await?;
	assert_eq!(std::fs::read_dir(&notes)?.count(), 0);
	drop(library);
	stop(core).await?;

	let cut = |name: &str, folder: &Path| -> Result<PathBuf> {
		let hidden = folder.join(name);
		std::fs::create_dir_all(hidden.join("sidecars"))?;
		std::fs::write(hidden.join("library.db"), "half")?;
		std::fs::write(
			notes.join(name).with_extension("json"),
			serde_json::to_vec(&hidden)?,
		)?;
		Ok(hidden)
	};
	let left = cut(".wing-backup-cut", &target)?;
	// Another daemon writes this one, and only its own data folder knows.
	let foreign = target.join(".wing-backup-foreign");
	std::fs::create_dir(&foreign)?;
	// Its disk is not there at the next start.
	let disk = dir.path().join("disk");
	std::fs::create_dir(&disk)?;
	let unplugged = cut(".wing-backup-unplugged", &disk)?;
	let away = dir.path().join("away");
	std::fs::rename(&disk, &away)?;
	// A note never leads to anything else.
	let precious = cut("precious", &target)?;
	std::fs::write(notes.join("damaged.json"), "/tmp")?;

	stop(profile(&data).await?).await?;
	assert!(!left.exists(), "the hidden folder stays");
	assert!(foreign.exists() && precious.join("library.db").exists());
	assert!(destination.join("backup.json").exists());
	let names = |folder: &Path| -> Vec<String> {
		std::fs::read_dir(folder)
			.unwrap()
			.map(|entry| entry.unwrap().file_name().into_string().unwrap())
			.collect()
	};
	assert_eq!(names(&notes), [".wing-backup-unplugged.json"]);

	std::fs::rename(&away, &disk)?;
	stop(profile(&data).await?).await?;
	assert!(!unplugged.exists());
	assert_eq!(names(&notes), Vec::<String>::new());
	Ok(())
}
