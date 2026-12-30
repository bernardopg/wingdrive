//! # What is behind an inode
//!
//! A move keeps the inode, so a known inode at a new path tells that a file or a folder moved. A
//! disk also gives the inode of something deleted to the next new file or folder, which then took
//! over its entry, with the UUID, the tags and the entries of the files that were in it.
//!
//! The birth time tells them apart. It stays with a file through every move and edit, and the
//! index has it to the second. Where the system has none, or had none when the entry was made, a
//! file is known by its size and time, and a folder by a file that is still in it. The time of a
//! folder tells nothing: it is out of date in the index as soon as something was added to it.

use std::{fs::Metadata, path::Path, time::SystemTime};

use crate::{ops::indexing::database_storage::DatabaseStorage, timestamp::Timestamp};

/// Whether a file is the indexed one, when both have the same inode.
///
/// `is_unchanged` says that it has the size and time that were indexed. A file that was edited is
/// known by its birth time alone.
pub(crate) fn is_same_file(
	created: Timestamp,
	born: Option<SystemTime>,
	is_unchanged: bool,
) -> bool {
	let is_born_then = |born| Timestamp::from(born).timestamp() == created.timestamp();
	is_unchanged || born.is_some_and(is_born_then)
}

/// Whether a folder is the indexed one, when both have the same inode.
///
/// `created` and `indexed_at` are those of the entry, and `holds_known_file` says that a file of
/// the entry is still in the folder. Without evidence the folder is new: a wrong match gives it
/// the tags of a deleted one, and a missed match loses the tags of one folder.
pub(crate) fn is_same_folder(
	created: Timestamp,
	indexed_at: Option<Timestamp>,
	born: Option<SystemTime>,
	holds_known_file: bool,
) -> bool {
	let Some(born) = born.map(Timestamp::from) else {
		return holds_known_file;
	};
	// The entry can have another date in place of the birth time, which the system did not have.
	// A folder that was born after the entry was written is another one even then.
	born.timestamp() == created.timestamp()
		|| (holds_known_file && indexed_at.is_some_and(|indexed_at| born <= indexed_at))
}

/// Whether one of the files directly in `folder` is known by its inode and what the disk says.
pub(crate) fn holds_file(folder: &Path, is_known: impl Fn(u64, &Metadata) -> bool) -> bool {
	let Ok(names) = std::fs::read_dir(folder) else {
		return false;
	};
	names.flatten().any(|name| {
		let path = name.path();
		path.symlink_metadata().is_ok_and(|metadata| {
			metadata.is_file()
				&& DatabaseStorage::get_inode(&path, &metadata)
					.is_some_and(|inode| is_known(inode, &metadata))
		})
	})
}

#[cfg(test)]
mod tests {
	use std::time::Duration;

	use super::*;

	#[test]
	fn a_folder_is_known_by_its_birth_or_by_a_file_in_it() {
		let at = |seconds: f64| SystemTime::UNIX_EPOCH + Duration::from_secs_f64(seconds);
		let (created, indexed) = (Timestamp::from(at(100.0)), Some(Timestamp::from(at(200.0))));
		for (born, holds_known_file, same) in [
			(Some(at(100.9)), false, true),
			(Some(at(100.9)), true, true),
			// Not the date in the index, which is that of another folder, or not a birth time.
			(Some(at(150.0)), false, false),
			(Some(at(150.0)), true, true),
			// Born after the entry was written, whatever is in it now.
			(Some(at(201.0)), false, false),
			(Some(at(201.0)), true, false),
			(None, false, false),
			(None, true, true),
		] {
			assert_eq!(
				is_same_folder(created, indexed, born, holds_known_file),
				same,
				"born {born:?}, holds a known file: {holds_known_file}"
			);
		}
	}

	#[test]
	fn an_edited_file_is_known_by_its_birth() {
		let at = |seconds: f64| SystemTime::UNIX_EPOCH + Duration::from_secs_f64(seconds);
		let created = Timestamp::from(at(100.0));
		for (born, is_unchanged, same) in [
			(Some(at(100.9)), false, true),
			(Some(at(101.0)), false, false),
			(Some(at(101.0)), true, true),
			(None, false, false),
			(None, true, true),
		] {
			assert_eq!(
				is_same_file(created, born, is_unchanged),
				same,
				"born {born:?}, unchanged: {is_unchanged}"
			);
		}
	}

	#[cfg(target_os = "linux")]
	#[test]
	fn a_folder_holds_only_the_files_directly_in_it() {
		use std::os::unix::fs::MetadataExt;

		let folder = tempfile::tempdir().unwrap();
		let deep = folder.path().join("deep");
		std::fs::create_dir(&deep).unwrap();
		std::fs::write(folder.path().join("a.txt"), "a").unwrap();
		std::fs::write(deep.join("b.txt"), "b").unwrap();
		let inode = |path: &Path| path.symlink_metadata().unwrap().ino();
		let holds = |wanted: u64| holds_file(folder.path(), |inode, _| inode == wanted);
		assert!(holds(inode(&folder.path().join("a.txt"))));
		assert!(!holds(inode(&deep.join("b.txt"))) && !holds(inode(&deep)));
		assert!(!holds_file(&folder.path().join("missing"), |_, _| true));
	}
}
