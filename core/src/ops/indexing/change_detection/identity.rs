//! # The folder behind an inode
//!
//! A move keeps the inode, so a known inode at a new path tells that a folder moved. A disk also
//! gives the inode of a deleted folder to the next new one, which then took over its entry, with
//! the UUID, the tags and the entries of the files that were in it.
//!
//! The birth time tells them apart. It stays with a folder through every move, and the index has
//! it to the second. Where the system has none, or had none when the folder was indexed, a file
//! that is still in the folder tells. The time of the last change does not: it is out of date in
//! the index as soon as something was added to the folder.

use std::time::SystemTime;

use crate::timestamp::Timestamp;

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
}
