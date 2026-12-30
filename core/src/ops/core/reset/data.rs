//! # Data of an instance
//!
//! What a reset deletes. The folder of an instance is not only WingDrive's: the default one has
//! the folders of the named instances inside, a server receives files there, and people put
//! backups beside their libraries. So the names below are deleted and everything else stays.
//!
//! A link is deleted as a link. Somebody who keeps the libraries on another disk behind one still
//! has them there afterwards.
//!
//! The libraries do not go like the rest, because another computer or container can share them
//! and have one open. `library::reset` deletes them one by one.

use std::{
	fs, io,
	path::{Path, PathBuf},
};

use uuid::Uuid;

use crate::{
	infra::daemon::address::Hold,
	library::{
		note,
		reset::{delete_libraries, Remaining},
		LibraryLock,
	},
};

const LIBRARIES: &str = "libraries";

/// Files and folders that WingDrive writes for one instance.
///
/// Left out on purpose: `daemon.lock` has the port of the instance, `cli.json` belongs to `wing`
/// and all instances, `Wingdrop` can have received files, and `file-chooser-portal.json` is what
/// the desktop app needs to give the system its own file chooser back.
const OWN_DATA: &[&str] = &[
	LIBRARIES,
	"wingdrive.json",
	// Settings of the time before the rename. They would come back without `wingdrive.json`.
	"spacedrive.json",
	"device.json",
	"device_key",
	"secrets.redb",
	"networking",
	"session_state.json",
	"adapters",
	"extensions",
	"models",
	"cache",
	"cloud-edit",
	"receiving",
	// Notes about backups and new libraries, see `library::note`
	"unfinished",
	"logs",
	"job_logs",
	// Of the desktop app
	"desktop_settings.json",
	"appearance-sync.json",
	"current_library_id.txt",
];

/// What `wingdrop` holds: the past drops with their file lists, and the journals of open ones.
///
/// The folder itself is not in the list above. On a disk that ignores case it can be `Wingdrop`
/// too, where received files are.
const WINGDROP_RECORDS: [&str; 3] = ["wingdrop/history", "wingdrop/open", "wingdrop/incoming"];

/// Copies of the secrets from before a change of their format have a random part in their name.
const SECRETS_COPY: (&str, &str) = ("secrets.redb.", ".backup");

/// What became of one entry of the folder.
#[derive(Debug)]
pub enum Outcome {
	Removed,
	/// It was a link. What it leads to is still there.
	Unlinked(PathBuf),
	Failed(io::Error),
}

/// The names in `folder` that a reset deletes.
///
/// Read from the folder, because on Windows and macOS a `Models` of somebody else answers to
/// `models` too.
pub fn own_data(folder: &Path) -> Vec<String> {
	let is_secrets_copy =
		|name: &str| name.starts_with(SECRETS_COPY.0) && name.ends_with(SECRETS_COPY.1);
	let kind = |name: &str| {
		folder
			.join(name)
			.symlink_metadata()
			.map(|data| data.file_type())
	};
	let mut names: Vec<_> = names_in(folder)
		.filter(|name| {
			OWN_DATA.contains(&name.as_str())
				|| is_secrets_copy(name)
				|| (name == "wingdrop" && kind(name).is_ok_and(|kind| kind.is_symlink()))
		})
		.collect();
	// Asked for by name, because the folder can be listed as `Wingdrop`. A link leads to files
	// that stay.
	if kind("wingdrop").is_ok_and(|kind| kind.is_dir()) {
		let records = names_in(&folder.join("wingdrop")).map(|name| format!("wingdrop/{name}"));
		names.extend(records.filter(|name| WINGDROP_RECORDS.contains(&name.as_str())));
	}
	names.sort();
	names
}

fn names_in(folder: &Path) -> impl Iterator<Item = String> {
	fs::read_dir(folder)
		.into_iter()
		.flatten()
		.flatten()
		.filter_map(|entry| entry.file_name().into_string().ok())
}

/// Deletes the data of the instance whose folder is held. The hold keeps a daemon from opening
/// what is about to go. Also says which libraries stay.
pub async fn remove_data(hold: &Hold) -> (Vec<(String, Outcome)>, Remaining) {
	let folder = hold.data_dir().to_path_buf();
	// As at the next start, which would find no notes any more.
	note::clean_up(&folder).await;
	let libraries = folder.join(LIBRARIES);
	let kind = tokio::fs::symlink_metadata(&libraries).await;
	let target = tokio::fs::read_link(&libraries).await;
	let remaining = delete_libraries(&libraries).await;
	let mut outcomes = tokio::task::spawn_blocking(move || remove_own_data(&folder))
		.await
		.unwrap_or_else(|e| vec![("data".to_string(), Outcome::Failed(io::Error::other(e)))]);
	// The folder itself can stay, with files of a person or because a disk is mounted there.
	if kind.is_ok() && remaining.is_empty() {
		let outcome = target.map_or(Outcome::Removed, Outcome::Unlinked);
		outcomes.push((LIBRARIES.to_string(), outcome));
	}
	(outcomes, remaining)
}

/// Deletes the data in `folder` without a hold, for the daemon that has the lock itself. Goes on
/// after what it cannot delete, and leaves the libraries to the caller.
pub(super) fn remove_own_data(folder: &Path) -> Vec<(String, Outcome)> {
	own_data(folder)
		.into_iter()
		.filter(|name| name != LIBRARIES)
		.filter_map(|name| {
			let outcome = remove(&folder.join(&name)).transpose()?;
			Some((name, outcome.unwrap_or_else(Outcome::Failed)))
		})
		.collect()
}

/// Deletes `path` and what is in it, without following a link. `None` when nothing is there.
fn remove(path: &Path) -> io::Result<Option<Outcome>> {
	let kind = match fs::symlink_metadata(path) {
		Ok(metadata) => metadata.file_type(),
		Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
		Err(error) => return Err(error),
	};
	if kind.is_symlink() {
		let target = fs::read_link(path).unwrap_or_default();
		remove_link(path, kind)?;
		return Ok(Some(Outcome::Unlinked(target)));
	}
	if kind.is_dir() {
		fs::remove_dir_all(path)?;
	} else {
		fs::remove_file(path)?;
	}
	Ok(Some(Outcome::Removed))
}

#[cfg(not(windows))]
fn remove_link(path: &Path, _kind: fs::FileType) -> io::Result<()> {
	fs::remove_file(path)
}

/// Windows has links to folders, junctions included, that go like a folder.
#[cfg(windows)]
fn remove_link(path: &Path, kind: fs::FileType) -> io::Result<()> {
	use std::os::windows::fs::FileTypeExt;
	if kind.is_symlink_dir() {
		fs::remove_dir(path)
	} else {
		fs::remove_file(path)
	}
}

/// A database in `folder` that the daemon of this folder has open.
///
/// Daemons of version 3.20 and earlier have no lock on their folder, but every version locks its
/// secrets from the start to the end, and each library while it is open.
pub fn open_database(folder: &Path) -> Option<PathBuf> {
	let secrets = folder.join("secrets.redb");
	let opened = redb::ReadOnlyDatabase::open(&secrets);
	if matches!(opened, Err(redb::DatabaseError::DatabaseAlreadyOpen)) {
		return Some(secrets);
	}
	// A daemon writes this file when it starts, so without it none can have been here.
	let device = device_of(folder)?;
	fs::read_dir(folder.join(LIBRARIES))
		.ok()?
		.flatten()
		.map(|entry| entry.path())
		.find(|path| crate::branding::is_library_dir_name(path) && is_open(path, device))
}

/// The device ID of the daemon that has its data in `folder`.
fn device_of(folder: &Path) -> Option<Uuid> {
	let config = fs::read(folder.join("device.json")).ok()?;
	let config: serde_json::Value = serde_json::from_slice(&config).ok()?;
	config["id"].as_str()?.parse().ok()
}

/// Whether the daemon with this ID has the library open.
///
/// One with other data can share the libraries folder. It can go on, because a reset leaves its
/// library alone. Whoever does not say who it is counts as the daemon of this folder.
fn is_open(library: &Path, device: Uuid) -> bool {
	LibraryLock::is_locked(library)
		&& LibraryLock::read_lock_info(library)
			.ok()
			.flatten()
			.is_none_or(|owner| owner.device_id == device)
}

#[cfg(test)]
mod tests {
	use std::time::Duration;

	use super::*;

	fn write(path: PathBuf) -> PathBuf {
		fs::create_dir_all(path.parent().unwrap()).unwrap();
		fs::write(&path, "text").unwrap();
		path
	}

	#[tokio::test]
	async fn only_the_data_of_the_instance_goes() {
		let folder = tempfile::tempdir().unwrap();
		let at = |name: &str| folder.path().join(name);
		let gone = [
			write(at("libraries").join("A.winglibrary").join("library.db")),
			write(at("libraries").join(".wing-restore-1").join("library.db")),
			write(at("secrets.redb.v2-1234.backup")),
			write(at("networking").join("vouching_queue.db")),
			write(at("spacedrive.json")),
			write(at("unfinished").join("1.json")),
			write(at("wingdrop").join("history").join("1-a.files.jsonl")),
			write(at("wingdrop").join("open").join("a.json")),
			write(at("wingdrop").join("incoming").join("b.jsonl")),
		];
		let kept = [
			write(at("instances").join("dev").join("device.json")),
			write(at("Wingdrop").join("photo.jpg")),
			write(at("cli.json")),
			write(at("libraries").join("copy of A").join("library.db")),
			write(at("libraries").join("notes.txt")),
			write(at("libraries of 2024").join("library.db")),
			write(at("secrets.redb.txt")),
			write(at("Models").join("mine.bin")),
		];
		let hold = Hold::take(folder.path(), Duration::ZERO).await.unwrap();
		let (removed, remaining) = remove_data(&hold).await;
		assert!(remaining.is_empty(), "{remaining:?}");
		let names: Vec<_> = removed.iter().map(|(name, _)| name.as_str()).collect();
		assert_eq!(
			names,
			[
				"networking",
				"secrets.redb.v2-1234.backup",
				"spacedrive.json",
				"unfinished",
				"wingdrop/history",
				"wingdrop/incoming",
				"wingdrop/open",
				"libraries",
			]
		);
		assert!(gone.iter().all(|path| !path.exists()));
		assert!(kept.iter().all(|path| path.exists()));
		assert!(at("daemon.lock").exists());
	}

	/// A crash of the daemon left the note, and there is no next start of it.
	#[tokio::test]
	async fn a_reset_removes_the_backup_that_a_crash_left_on_another_disk() {
		let (folder, disk) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
		let hidden = disk.path().join(".wing-backup-1");
		let mine = write(disk.path().join("mine.txt"));
		write(hidden.join("library.db"));
		let note = write(folder.path().join("unfinished").join("1.json"));
		fs::write(&note, serde_json::to_vec(&hidden).unwrap()).unwrap();
		let hold = Hold::take(folder.path(), Duration::ZERO).await.unwrap();
		remove_data(&hold).await;
		assert!(!hidden.exists() && !note.exists());
		assert!(mine.exists());
	}

	/// The two names are one folder on Windows and macOS. `Wingdrop` is the older one here, so that
	/// it is the name in the list.
	#[test]
	fn the_records_of_wingdrop_go_from_a_folder_with_received_files() {
		let folder = tempfile::tempdir().unwrap();
		let at = |name: &str| folder.path().join(name);
		let photo = write(at("Wingdrop").join("photo.jpg"));
		let records = write(at("wingdrop").join("history").join("1-a.json"));
		let removed = remove_own_data(folder.path());
		assert!(
			matches!(&removed[..], [(name, Outcome::Removed)] if name == "wingdrop/history"),
			"{removed:?}"
		);
		assert!(photo.exists() && !records.exists());
	}

	#[cfg(unix)]
	#[test]
	fn records_of_wingdrop_behind_a_link_stay() {
		let folder = tempfile::tempdir().unwrap();
		let elsewhere = tempfile::tempdir().unwrap();
		let records = write(elsewhere.path().join("history").join("1-a.json"));
		let link = folder.path().join("wingdrop");
		std::os::unix::fs::symlink(elsewhere.path(), &link).unwrap();
		let removed = remove_own_data(folder.path());
		assert!(
			matches!(&removed[..], [(name, Outcome::Unlinked(_))] if name == "wingdrop"),
			"{removed:?}"
		);
		assert!(records.exists() && link.symlink_metadata().is_err());
	}

	#[test]
	fn an_open_database_shows() {
		let folder = tempfile::tempdir().unwrap();
		assert_eq!(open_database(folder.path()), None);
		let secrets = folder.path().join("secrets.redb");
		let database = redb::Database::create(&secrets).unwrap();
		assert_eq!(open_database(folder.path()), Some(secrets));
		drop(database);
		assert_eq!(open_database(folder.path()), None);

		let library = folder.path().join("libraries").join("A.winglibrary");
		fs::create_dir_all(&library).unwrap();
		assert_eq!(open_database(folder.path()), None);
		let lock = LibraryLock::acquire(&library).unwrap();
		assert_eq!(open_database(folder.path()), None);
		let owner = LibraryLock::read_lock_info(&library).unwrap().unwrap();
		let device = |id: Uuid| {
			let config = serde_json::json!({ "id": id }).to_string();
			fs::write(folder.path().join("device.json"), config).unwrap();
		};
		// The libraries folder can be shared with a daemon that has other data.
		device(Uuid::new_v4());
		assert_eq!(open_database(folder.path()), None);
		device(owner.device_id);
		assert_eq!(open_database(folder.path()), Some(library));
		drop(lock);
		assert_eq!(open_database(folder.path()), None);
	}
}
