//! # What udev knows about a block device
//!
//! udev writes one file for each device to `/run/udev/data`, readable for everyone. `lsblk` shows
//! only some of it, and reading the file needs neither root nor another process. Two answers matter
//! here: the UUID of the filesystem on a device, and `UDISKS_IGNORE`, with which the owner of a
//! computer hides a disk from file managers.
//!
//! Containers have no udev, so an empty answer means that nobody knows.

use std::{collections::HashMap, path::Path};

/// Properties of the block device `number`, such as `8:17`, below the system folder `root`.
pub fn properties(root: &Path, number: &str) -> HashMap<String, String> {
	let record = root.join("run/udev/data").join(format!("b{number}"));
	parse(&std::fs::read_to_string(record).unwrap_or_default())
}

fn parse(record: &str) -> HashMap<String, String> {
	record
		.lines()
		.filter_map(|line| line.strip_prefix("E:")?.split_once('='))
		.map(|(name, value)| (name.to_string(), value.to_string()))
		.collect()
}

/// Whether a rule of the system hides the device from desktops, as udisks reads it.
pub fn is_ignored(properties: &HashMap<String, String>) -> bool {
	properties
		.get("UDISKS_IGNORE")
		.is_some_and(|value| value == "1")
}

/// A `/run/udev/data` in a temporary folder, for tests. Windows takes no `:` in a file name.
#[cfg(all(test, unix))]
pub(crate) fn write_record(root: &Path, number: &str, record: &str) {
	let folder = root.join("run/udev/data");
	std::fs::create_dir_all(&folder).unwrap();
	std::fs::write(folder.join(format!("b{number}")), record).unwrap();
}

#[cfg(test)]
mod tests {
	use super::*;

	/// Record of a partition on a USB disk, without the links and tags of the real one.
	#[cfg(unix)]
	const RECORD: &str = "\
S:disk/by-uuid/1de92d36-263f-4bc1-bef9-703923c7621e
I:7231847
E:ID_BUS=usb
E:ID_FS_LABEL=Backup = 2026
E:ID_FS_UUID=1de92d36-263f-4bc1-bef9-703923c7621e
E:UDISKS_IGNORE=1
G:systemd
";

	#[cfg(unix)]
	#[test]
	fn a_record_gives_its_properties_and_a_missing_one_gives_none() {
		let root = tempfile::tempdir().unwrap();
		write_record(root.path(), "8:17", RECORD);
		let found = properties(root.path(), "8:17");
		assert_eq!(found.len(), 4);
		assert_eq!(found["ID_FS_UUID"], "1de92d36-263f-4bc1-bef9-703923c7621e");
		assert_eq!(found["ID_FS_LABEL"], "Backup = 2026");
		assert!(is_ignored(&found));
		assert!(properties(root.path(), "8:18").is_empty());
		assert!(!is_ignored(&properties(root.path(), "8:18")));
	}

	#[test]
	fn only_one_hides_a_device() {
		for (value, hides) in [("1", true), ("0", false), ("", false)] {
			let record = parse(&format!("E:UDISKS_IGNORE={value}\n"));
			assert_eq!(is_ignored(&record), hides, "{value:?}");
		}
	}
}
