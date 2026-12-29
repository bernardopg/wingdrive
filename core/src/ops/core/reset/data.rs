//! # Data of an instance
//!
//! What a reset deletes. The folder of an instance is not only WingDrive's: the default one has
//! the folders of the named instances inside, a server receives files there, and people put
//! backups beside their libraries. So the names below are deleted and everything else stays.
//!
//! A link is deleted as a link. Somebody who keeps the libraries on another disk behind one still
//! has them there afterwards.

use std::{
	fs, io,
	path::{Path, PathBuf},
};

use crate::{infra::daemon::address::Hold, library::LibraryLock};

/// Files and folders that WingDrive writes for one instance.
///
/// Left out on purpose: `daemon.lock` has the port of the instance, `cli.json` belongs to `wing`
/// and all instances, `Wingdrop` can have received files, and `file-chooser-portal.json` is what
/// the desktop app needs to give the system its own file chooser back.
const OWN_DATA: &[&str] = &[
	"libraries",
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
/// what is about to go.
pub fn remove_data(hold: &Hold) -> Vec<(String, Outcome)> {
	remove_own_data(hold.data_dir())
}

/// Deletes the data in `folder` without a hold, for the daemon that has the lock itself. Goes on
/// after what it cannot delete.
pub(super) fn remove_own_data(folder: &Path) -> Vec<(String, Outcome)> {
	own_data(folder)
		.into_iter()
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

/// A database in `folder` that a process has open.
///
/// Daemons of version 3.20 and earlier have no lock on their folder, but every version locks its
/// secrets from the start to the end, and each library while it is open.
pub fn open_database(folder: &Path) -> Option<PathBuf> {
	let secrets = folder.join("secrets.redb");
	let opened = redb::ReadOnlyDatabase::open(&secrets);
	if matches!(opened, Err(redb::DatabaseError::DatabaseAlreadyOpen)) {
		return Some(secrets);
	}
	fs::read_dir(folder.join("libraries"))
		.ok()?
		.flatten()
		.map(|entry| entry.path())
		.find(|path| crate::branding::is_library_dir_name(path) && LibraryLock::is_locked(path))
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
			write(at("secrets.redb.v2-1234.backup")),
			write(at("networking").join("vouching_queue.db")),
			write(at("spacedrive.json")),
			write(at("wingdrop").join("history").join("1-a.files.jsonl")),
			write(at("wingdrop").join("open").join("a.json")),
			write(at("wingdrop").join("incoming").join("b.jsonl")),
		];
		let kept = [
			write(at("instances").join("dev").join("device.json")),
			write(at("Wingdrop").join("photo.jpg")),
			write(at("cli.json")),
			write(at("libraries of 2024").join("library.db")),
			write(at("secrets.redb.txt")),
			write(at("Models").join("mine.bin")),
		];
		let hold = Hold::take(folder.path(), Duration::ZERO).await.unwrap();
		let removed = remove_data(&hold);
		assert_eq!(removed.len(), gone.len(), "{removed:?}");
		assert!(gone.iter().all(|path| !path.exists()));
		assert!(kept.iter().all(|path| path.exists()));
		assert!(at("daemon.lock").exists());
		assert!(remove_data(&hold).is_empty());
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
		assert_eq!(open_database(folder.path()), Some(library));
		drop(lock);
		assert_eq!(open_database(folder.path()), None);
	}
}
