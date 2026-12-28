//! # Library backups
//!
//! A backup is a folder with the library's settings and databases plus
//! `backup.json`, a manifest with the size and BLAKE3 digest of every file.
//! Databases are written by SQLite itself, so a backup of an open library is
//! consistent per database and a protected one keeps its password.
//!
//! A backup is built in a hidden folder beside the destination and renamed into
//! place at the end. A library is restored in its own new folder, which stays
//! locked and marked as unfinished until everything is checked, as `folder`
//! describes. A wrong password, a damaged backup or a crash therefore never
//! leaves a half-written library or backup that looks whole, and nothing that
//! exists is ever overwritten.
//!
//! A crash leaves the hidden folder or the marked one behind. The lock tells
//! about the second. The first can be anywhere, so a note in the data folder
//! names it. Only one daemon at a time uses a data folder, so at the start of
//! the next one the writer of every note there is gone.

use std::{
	collections::HashSet,
	path::{Component, Path, PathBuf},
};

use serde::{Deserialize, Serialize};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tracing::{info, warn};
use uuid::Uuid;

use super::{
	config::LibraryConfig,
	error::{LibraryError, Result},
	Library, LIBRARY_CONFIG_VERSION, LIBRARY_DB_FILENAME,
};
use crate::{
	infra::db::{cipher, cipher::LibraryPassword, close_with_timeout, Database},
	ops::files::undo::rename_no_replace_blocking,
};

pub const MANIFEST_FILENAME: &str = "backup.json";
const FORMAT: &str = "wingdrive-library-backup";
const FORMAT_VERSION: u32 = 1;
pub(super) const CONFIG_FILENAME: &str = "library.json";
const JOBS_DB_FILENAME: &str = "jobs.db";
const SYNC_DB_FILENAME: &str = "sync.db";
/// The `library.json` of a restored library until everything else is checked.
pub(super) const RESTORED_CONFIG_FILENAME: &str = "restored.json";
const STAGING_PREFIX: &str = ".wing-backup-";
/// Folder in the data folder with one note for each backup that is being written.
const NOTES_DIR: &str = "unfinished-backups";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BackupFile {
	/// Relative to the backup folder, with `/` on every platform.
	pub path: String,
	pub size: u64,
	pub blake3: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BackupManifest {
	pub format: String,
	pub version: u32,
	pub library_id: Uuid,
	pub library_name: String,
	pub created_at: crate::timestamp::Timestamp,
	/// The databases need the library password.
	pub protected: bool,
	pub files: Vec<BackupFile>,
}

fn invalid(message: impl Into<String>) -> LibraryError {
	LibraryError::Backup(message.into())
}

/// Only the files a backup writes are accepted back. A crafted manifest cannot
/// escape the library folder or plant state such as a mirror schedule.
fn is_backup_path(path: &str) -> bool {
	if path.contains(['\\', ':', '\0'])
		|| !Path::new(path)
			.components()
			.all(|part| matches!(part, Component::Normal(_)))
	{
		return false;
	}
	match path.split('/').collect::<Vec<_>>().as_slice() {
		[CONFIG_FILENAME | LIBRARY_DB_FILENAME | JOBS_DB_FILENAME | SYNC_DB_FILENAME] => true,
		["archive", "registry.db"] => true,
		["archive", "sources", source, "data.db"] => !source.is_empty(),
		["sidecars" | "thumbnails" | "previews", rest @ ..] => {
			!rest.is_empty() && rest.iter().all(|part| !part.is_empty())
		}
		_ => false,
	}
}

fn is_database(path: &str) -> bool {
	matches!(
		path,
		LIBRARY_DB_FILENAME | JOBS_DB_FILENAME | SYNC_DB_FILENAME
	) || path.starts_with("archive/")
}

pub(super) async fn sync_dir(path: &Path) {
	// Windows cannot open a folder for this; the rename is still atomic there.
	if let Ok(dir) = tokio::fs::File::open(path).await {
		let _ = dir.sync_all().await;
	}
}

/// Says where the hidden folder of a backup is, for as long as it is there.
struct Note(PathBuf);

impl Note {
	async fn write(data_dir: &Path, staging: &Path) -> std::io::Result<Self> {
		let notes = data_dir.join(NOTES_DIR);
		tokio::fs::create_dir_all(&notes).await?;
		let name = staging.file_name().unwrap_or_default();
		let note = Self(notes.join(name).with_extension("json"));
		let mut file = tokio::fs::File::create_new(&note.0).await?;
		file.write_all(&serde_json::to_vec(staging)?).await?;
		file.flush().await?;
		file.sync_all().await?;
		Ok(note)
	}
}

impl Drop for Note {
	fn drop(&mut self) {
		let _ = std::fs::remove_file(&self.0);
	}
}

/// Removes the hidden folders of backups that a crash cut.
///
/// For the start of the daemon, when it has the data folder and has not written a
/// backup yet. A folder on a disk that is not there keeps its note.
pub(crate) async fn remove_unfinished(data_dir: &Path) {
	let Ok(mut notes) = tokio::fs::read_dir(data_dir.join(NOTES_DIR)).await else {
		return;
	};
	while let Ok(Some(note)) = notes.next_entry().await {
		let note = note.path();
		let staging: Option<PathBuf> = tokio::fs::read(&note)
			.await
			.ok()
			.and_then(|contents| serde_json::from_slice(&contents).ok());
		let removed = match staging {
			Some(staging) => remove_staging(&staging).await,
			// Cut before it had the path, and the folder comes after the note.
			None => Ok(true),
		};
		match removed {
			Ok(true) => {
				let _ = tokio::fs::remove_file(&note).await;
			}
			Ok(false) => {}
			Err(e) => warn!(
				"Failed to remove the unfinished backup of {:?}: {}",
				note, e
			),
		}
	}
}

/// Returns `false` while nobody can say whether the folder is still there.
async fn remove_staging(staging: &Path) -> std::io::Result<bool> {
	let is_ours = staging
		.file_name()
		.and_then(|name| name.to_str())
		.is_some_and(|name| name.starts_with(STAGING_PREFIX));
	if !is_ours {
		return Ok(true);
	}
	match tokio::fs::remove_dir_all(staging).await {
		Ok(()) => {
			info!(
				"Removed {:?}, a backup that was not completely written",
				staging
			);
			Ok(true)
		}
		Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
			let parent = staging.parent().unwrap_or(staging);
			tokio::fs::try_exists(parent).await
		}
		Err(e) => Err(e),
	}
}

/// Copies one file and returns the size and digest of the bytes written.
async fn copy_hashed(source: &Path, destination: &Path) -> std::io::Result<(u64, String)> {
	let mut input = tokio::fs::File::open(source).await?;
	if let Some(parent) = destination.parent() {
		tokio::fs::create_dir_all(parent).await?;
	}
	let mut output = tokio::fs::File::create_new(destination).await?;
	let mut hasher = blake3::Hasher::new();
	let mut buffer = vec![0; 1024 * 1024];
	let mut size = 0;
	loop {
		let read = input.read(&mut buffer).await?;
		if read == 0 {
			break;
		}
		hasher.update(&buffer[..read]);
		output.write_all(&buffer[..read]).await?;
		size += read as u64;
	}
	output.flush().await?;
	output.sync_all().await?;
	Ok((size, hasher.finalize().to_hex().to_string()))
}

async fn describe(root: &Path, path: &str) -> Result<BackupFile> {
	// Opened for writing because Windows only flushes a writable handle.
	let mut file = tokio::fs::OpenOptions::new()
		.read(true)
		.write(true)
		.open(root.join(path))
		.await?;
	file.sync_all().await?;
	let mut hasher = blake3::Hasher::new();
	let mut buffer = vec![0; 1024 * 1024];
	let mut size = 0;
	loop {
		let read = file.read(&mut buffer).await?;
		if read == 0 {
			break;
		}
		hasher.update(&buffer[..read]);
		size += read as u64;
	}
	Ok(BackupFile {
		path: path.to_owned(),
		size,
		blake3: hasher.finalize().to_hex().to_string(),
	})
}

/// Writes a snapshot of a database that other connections may be using.
///
/// Copying the files would miss pages still in the WAL. `VACUUM INTO` reads one
/// transaction, and SQLCipher encrypts the result with the same password.
async fn snapshot_database(
	source: &Path,
	destination: &Path,
	password: Option<&LibraryPassword>,
) -> Result<()> {
	if let Some(parent) = destination.parent() {
		tokio::fs::create_dir_all(parent).await?;
	}
	let target = destination
		.to_str()
		.ok_or_else(|| invalid("The backup folder needs a UTF-8 path"))?;
	let conn = cipher::connect(&format!("sqlite://{}", source.display()), 1, password).await?;
	let written = sqlx::query("VACUUM INTO ?")
		.bind(target)
		.execute(conn.get_sqlite_connection_pool())
		.await;
	let closed = close_with_timeout(conn).await;
	written.map_err(|e| invalid(format!("Could not copy a library database: {e}")))?;
	closed?;
	Ok(())
}

/// The databases this library has, as backup paths.
async fn databases(root: &Path) -> Result<Vec<String>> {
	let mut paths = vec![LIBRARY_DB_FILENAME.to_owned(), JOBS_DB_FILENAME.to_owned()];
	for optional in [SYNC_DB_FILENAME, "archive/registry.db"] {
		if tokio::fs::try_exists(root.join(optional)).await? {
			paths.push(optional.to_owned());
		}
	}
	match tokio::fs::read_dir(root.join("archive/sources")).await {
		Ok(mut sources) => {
			while let Some(source) = sources.next_entry().await? {
				if !tokio::fs::try_exists(source.path().join("data.db")).await? {
					continue;
				}
				let name = source.file_name();
				let name = name
					.to_str()
					.ok_or_else(|| invalid("An archive source has a name that is not UTF-8"))?;
				paths.push(format!("archive/sources/{name}/data.db"));
			}
		}
		Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
		Err(e) => return Err(e.into()),
	}
	Ok(paths)
}

/// Copies a folder of generated files, skipping any removed meanwhile.
async fn copy_generated(
	root: &Path,
	staging: &Path,
	folder: &str,
	files: &mut Vec<BackupFile>,
) -> Result<()> {
	let mut pending = vec![folder.to_owned()];
	while let Some(directory) = pending.pop() {
		let mut entries = match tokio::fs::read_dir(root.join(&directory)).await {
			Ok(entries) => entries,
			Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
			Err(e) => return Err(e.into()),
		};
		while let Some(entry) = entries.next_entry().await? {
			let name = entry.file_name();
			let Some(name) = name.to_str() else { continue };
			let path = format!("{directory}/{name}");
			let kind = entry.file_type().await?;
			if kind.is_dir() {
				pending.push(path);
			} else if kind.is_file() && is_backup_path(&path) {
				match copy_hashed(&entry.path(), &staging.join(&path)).await {
					Ok((size, blake3)) => files.push(BackupFile { path, size, blake3 }),
					Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
					Err(e) => return Err(e.into()),
				}
			}
		}
	}
	Ok(())
}

/// Moves a finished staging folder to its real name, never over something else.
async fn publish(staging: tempfile::TempDir, destination: &Path) -> Result<()> {
	let (from, to) = (staging.path().to_owned(), destination.to_owned());
	tokio::task::spawn_blocking(move || rename_no_replace_blocking(&from, &to))
		.await
		.map_err(std::io::Error::other)?
		.map_err(|e| match e.kind() {
			std::io::ErrorKind::AlreadyExists => {
				LibraryError::AlreadyExists(destination.to_path_buf())
			}
			_ => e.into(),
		})?;
	if let Some(parent) = destination.parent() {
		sync_dir(parent).await;
	}
	Ok(())
}

impl Library {
	/// Writes a restorable backup of this open library to a new folder.
	///
	/// Each database is consistent on its own; a change made while the backup
	/// runs can be in one and not in another. Mirror schedules are left out on
	/// purpose, so that a restored copy never starts writing to folders the
	/// original still mirrors.
	pub async fn export_backup(
		&self,
		destination: &Path,
		include_thumbnails: bool,
		include_previews: bool,
	) -> Result<BackupManifest> {
		// Opening a library changes it, and the library watcher opens any folder
		// with this extension that appears beside the others.
		if crate::branding::is_library_dir_name(destination) {
			return Err(invalid(
				"Choose a backup folder without the .winglibrary extension",
			));
		}
		let parent = destination
			.parent()
			.ok_or_else(|| invalid("Choose a folder for the backup"))?;
		match tokio::fs::read_dir(destination).await {
			Ok(mut entries) => {
				if entries.next_entry().await?.is_some() {
					return Err(LibraryError::AlreadyExists(destination.to_path_buf()));
				}
			}
			Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
			Err(e) => return Err(e.into()),
		}
		let name = format!("{STAGING_PREFIX}{}", Uuid::new_v4().simple());
		let hidden = std::path::absolute(parent)?.join(&name);
		// Before the folder, and dropped after it. A full data disk must not stop a backup
		// to another one.
		let _note = Note::write(&self.core_context.data_dir, &hidden)
			.await
			.inspect_err(|e| warn!("A crash would leave {:?} behind: {}", hidden, e));
		let staging = tempfile::Builder::new()
			.prefix(&name)
			.rand_bytes(0)
			.tempdir_in(parent)?;
		let root = staging.path();
		let password = self.db().password.as_ref();

		let config = self.config().await;
		config.save(&root.join(CONFIG_FILENAME)).await?;
		let mut files = vec![describe(root, CONFIG_FILENAME).await?];
		for path in databases(self.path()).await? {
			snapshot_database(&self.path().join(&path), &root.join(&path), password).await?;
			files.push(describe(root, &path).await?);
		}
		let mut generated = Vec::new();
		if include_thumbnails {
			generated.extend(["sidecars", "thumbnails"]);
		}
		if include_previews {
			generated.push("previews");
		}
		for folder in generated {
			copy_generated(self.path(), root, folder, &mut files).await?;
		}

		let manifest = BackupManifest {
			format: FORMAT.to_owned(),
			version: FORMAT_VERSION,
			library_id: self.id(),
			library_name: config.name,
			created_at: crate::timestamp::Timestamp::now(),
			protected: password.is_some(),
			files,
		};
		let mut file = tokio::fs::File::create_new(root.join(MANIFEST_FILENAME)).await?;
		file.write_all(&serde_json::to_vec_pretty(&manifest)?)
			.await?;
		file.flush().await?;
		file.sync_all().await?;
		sync_dir(root).await;

		// Only succeeds on an empty folder, which the rename would refuse.
		if let Err(e) = tokio::fs::remove_dir(destination).await {
			if e.kind() != std::io::ErrorKind::NotFound {
				return Err(e.into());
			}
		}
		publish(staging, destination).await?;
		Ok(manifest)
	}
}

/// Reads the manifest and rejects one this version cannot restore.
pub(super) async fn read_manifest(backup: &Path) -> Result<BackupManifest> {
	let bytes = match tokio::fs::read(backup.join(MANIFEST_FILENAME)).await {
		Ok(bytes) => bytes,
		Err(e)
			if matches!(
				e.kind(),
				std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
			) =>
		{
			return Err(invalid(format!(
				"This folder has no {MANIFEST_FILENAME}, so it is not a library backup"
			)));
		}
		Err(e) => return Err(e.into()),
	};
	let manifest: BackupManifest = serde_json::from_slice(&bytes)
		.map_err(|e| invalid(format!("{MANIFEST_FILENAME} is damaged: {e}")))?;
	if manifest.format != FORMAT
		|| manifest.library_id.is_nil()
		|| manifest.library_name.trim().is_empty()
	{
		return Err(invalid(format!("{MANIFEST_FILENAME} is damaged")));
	}
	if manifest.version != FORMAT_VERSION {
		return Err(invalid(format!(
			"Backup format {} is not supported by this version of WingDrive",
			manifest.version
		)));
	}
	let mut seen = HashSet::new();
	for file in &manifest.files {
		if !is_backup_path(&file.path) || !seen.insert(file.path.as_str()) {
			return Err(invalid(format!(
				"{MANIFEST_FILENAME} lists an unexpected file: {}",
				file.path
			)));
		}
	}
	for required in [CONFIG_FILENAME, LIBRARY_DB_FILENAME, JOBS_DB_FILENAME] {
		if !seen.contains(required) {
			return Err(invalid(format!(
				"{MANIFEST_FILENAME} does not list {required}"
			)));
		}
	}
	Ok(manifest)
}

/// Copies a backup into the new folder of a library and proves that the copy opens.
///
/// The config gets the name `RESTORED_CONFIG_FILENAME`, because its own would make the
/// folder a library.
///
/// The backup itself is only read. Opening its databases in place would write
/// to them, so every check that needs SQLite runs on the copy.
pub(super) async fn stage(
	backup: &Path,
	manifest: &BackupManifest,
	folder: &Path,
	password: Option<&LibraryPassword>,
) -> Result<()> {
	match (manifest.protected, password) {
		(true, None) => return Err(invalid("Library password required")),
		(false, Some(_)) => return Err(invalid("This backup has no password")),
		(_, Some(password)) => password.validate()?,
		(false, None) => {}
	}
	for file in &manifest.files {
		let source = backup.join(&file.path);
		let damaged = |problem: &str| invalid(format!("{} {problem}", file.path));
		match tokio::fs::symlink_metadata(&source).await {
			Ok(metadata) if metadata.is_file() && metadata.len() == file.size => {}
			Ok(_) => return Err(damaged("does not have the size the backup recorded")),
			Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
				return Err(damaged("is missing from the backup"));
			}
			Err(e) => return Err(e.into()),
		}
		let name = match file.path.as_str() {
			CONFIG_FILENAME => RESTORED_CONFIG_FILENAME,
			path => path,
		};
		let (size, digest) = copy_hashed(&source, &folder.join(name)).await?;
		if size != file.size || digest != file.blake3 {
			return Err(damaged("does not match the digest the backup recorded"));
		}
	}

	let config = LibraryConfig::load(&folder.join(RESTORED_CONFIG_FILENAME)).await?;
	if config.id != manifest.library_id {
		return Err(invalid("library.json belongs to another library"));
	}
	if config.version > LIBRARY_CONFIG_VERSION {
		return Err(invalid("The backup comes from a newer WingDrive"));
	}
	for file in manifest.files.iter().filter(|f| is_database(&f.path)) {
		check_database(&folder.join(&file.path), &file.path, password).await?;
	}
	// Migrating here keeps a schema this version cannot upgrade out of the
	// libraries folder.
	let db = Database::open_with_password(&folder.join(LIBRARY_DB_FILENAME), password).await?;
	let migrated = db.migrate().await;
	let closed = close_with_timeout(db.conn().clone()).await;
	migrated?;
	closed?;
	for name in ["previews", "exports", "sidecars"] {
		tokio::fs::create_dir_all(folder.join(name)).await?;
	}
	sync_dir(folder).await;
	Ok(())
}

/// Reads every page, which also makes SQLCipher authenticate every page.
async fn check_database(path: &Path, name: &str, password: Option<&LibraryPassword>) -> Result<()> {
	let conn = cipher::connect(&format!("sqlite://{}", path.display()), 1, password).await?;
	let result: std::result::Result<String, _> = sqlx::query_scalar("PRAGMA quick_check(1)")
		.fetch_one(conn.get_sqlite_connection_pool())
		.await;
	let closed = close_with_timeout(conn).await;
	match result {
		Ok(result) if result == "ok" => {}
		Ok(result) => return Err(invalid(format!("{name} is damaged: {result}"))),
		Err(e) => return Err(invalid(format!("{name} is damaged: {e}"))),
	}
	closed?;
	Ok(())
}

/// Paths of the files a backup holds, for the export result.
pub fn written_files(destination: &Path, manifest: &BackupManifest) -> Vec<PathBuf> {
	manifest
		.files
		.iter()
		.map(|file| destination.join(&file.path))
		.chain([destination.join(MANIFEST_FILENAME)])
		.collect()
}
