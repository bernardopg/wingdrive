//! # Live mount table
//!
//! A folder whose disk left looks like a folder that was emptied. The volume manager learns
//! about a mount change seconds later, too late for a decision that deletes an index, so this
//! module asks the kernel at the moment of the question.
//!
//! Only Linux has a table to read. [`MountTable::read`] returns `None` elsewhere, and callers
//! are left with what the path itself shows.

use std::path::{Path, PathBuf};

/// One line of `/proc/self/mountinfo`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mount {
	/// Unique while the filesystem stays mounted: mounting the same disk again gives another one.
	id: u64,
	parent: u64,
	device: (u32, u32),
	/// Mounted from a device of this computer, not from the network or a FUSE program.
	pub is_local_disk: bool,
	/// Where the filesystem is mounted.
	pub point: PathBuf,
}

/// The filesystems mounted right now, in the order the kernel lists them.
#[derive(Debug, Clone, Default)]
pub struct MountTable {
	mounts: Vec<Mount>,
	block_devices: PathBuf,
}

impl MountTable {
	/// Reads the table of this process, or `None` where there is none to read.
	pub fn read() -> Option<Self> {
		if !cfg!(target_os = "linux") {
			return None;
		}
		let table = std::fs::read_to_string("/proc/self/mountinfo").ok()?;
		let mounts = parse(&table);
		(!mounts.is_empty()).then(|| Self {
			mounts,
			block_devices: "/sys/dev/block".into(),
		})
	}

	/// The mount that holds `path`: the deepest one a lookup of `path` goes through.
	pub fn holder(&self, path: &Path) -> Option<&Mount> {
		self.mounts
			.iter()
			.filter(|mount| path.starts_with(&mount.point) && self.is_reachable(mount))
			// The last of several filesystems stacked on one folder is the visible one.
			.max_by_key(|mount| mount.point.components().count())
	}

	/// The mounts on folders below `path`.
	pub fn below<'a>(&'a self, path: &'a Path) -> impl Iterator<Item = &'a Mount> {
		self.mounts.iter().filter(move |mount| {
			mount.point != path && mount.point.starts_with(path) && self.is_reachable(mount)
		})
	}

	/// Whether the disk of `mount` was pulled out while mounted. The mount stays behind and can
	/// still answer, on vfat with folders that read as empty.
	pub fn lost_its_device(&self, mount: &Mount) -> bool {
		let (major, minor) = mount.device;
		// Major 0 is a filesystem that reports no block device of its own: network, FUSE, btrfs.
		major != 0
			&& std::fs::read_dir(&self.block_devices)
				.is_ok_and(|mut devices| devices.next().is_some())
			&& self
				.block_devices
				.join(format!("{major}:{minor}"))
				.symlink_metadata()
				// A sandbox that hides the device proves nothing.
				.is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound)
	}

	/// A filesystem mounted over a folder hides the ones mounted below that folder before.
	fn is_reachable(&self, mount: &Mount) -> bool {
		let mut current = mount;
		for _ in 0..self.mounts.len() {
			let hidden = self.mounts.iter().any(|other| {
				other.id != current.id
					&& other.parent == current.parent
					&& other.point != current.point
					&& current.point.starts_with(&other.point)
			});
			if hidden {
				return false;
			}
			match self.mounts.iter().find(|other| other.id == current.parent) {
				Some(parent) if parent.id != current.id => current = parent,
				_ => return true,
			}
		}
		true
	}
}

fn parse(table: &str) -> Vec<Mount> {
	table
		.lines()
		.filter_map(|line| {
			let mut fields = line.split(' ');
			let id = fields.next()?.parse().ok()?;
			let parent = fields.next()?.parse().ok()?;
			let (major, minor) = fields.next()?.split_once(':')?;
			let point = fields.nth(1)?;
			let source = fields.skip_while(|field| *field != "-").nth(2)?;
			Some(Mount {
				id,
				parent,
				device: (major.parse().ok()?, minor.parse().ok()?),
				is_local_disk: source.starts_with("/dev/"),
				point: super::utils::unescape_mount_field(point).into(),
			})
		})
		.collect()
}

#[cfg(test)]
mod tests {
	use super::*;

	fn table(lines: &str) -> MountTable {
		MountTable {
			mounts: parse(lines),
			block_devices: PathBuf::new(),
		}
	}

	fn holder<'a>(table: &'a MountTable, path: &str) -> &'a str {
		table
			.holder(Path::new(path))
			.unwrap()
			.point
			.to_str()
			.unwrap()
	}

	const DISKS: &str = "\
28 1 254:0 / / rw,relatime shared:1 - ext4 /dev/vda rw
40 28 8:17 / /media/ana/My\\040Drive rw shared:9 - vfat /dev/sdb1 rw
41 28 0:50 / /home/ana/nas rw - fuse.sshfs ana@nas:/ rw
not a mount
";

	#[test]
	fn a_path_belongs_to_the_deepest_mount_above_it() {
		let table = table(DISKS);
		assert_eq!(table.mounts.len(), 3);
		let local: Vec<_> = table.mounts.iter().map(|m| m.is_local_disk).collect();
		assert_eq!(local, [true, true, false]);
		assert_eq!(holder(&table, "/media/ana/My Drive"), "/media/ana/My Drive");
		assert_eq!(
			holder(&table, "/media/ana/My Drive/a/b"),
			"/media/ana/My Drive"
		);
		// A name that only starts the same is another folder.
		assert_eq!(holder(&table, "/media/ana/My Drive 2"), "/");
		let below: Vec<_> = table
			.below(Path::new("/home/ana"))
			.map(|mount| mount.point.as_path())
			.collect();
		assert_eq!(below, [Path::new("/home/ana/nas")]);
		assert_eq!(table.below(Path::new("/home/ana/nas")).count(), 0);
	}

	#[test]
	fn a_mount_over_a_folder_hides_the_older_mounts_below_it() {
		// /mnt/a and /mnt/a/b, then another disk over /mnt/a.
		let table = table(
			"\
1 0 254:0 / / rw - ext4 /dev/vda rw
2 1 8:1 / /mnt/a rw - ext4 /dev/sda1 rw
3 2 8:2 / /mnt/a/b rw - ext4 /dev/sda2 rw
4 3 8:3 / /mnt/a/b/c rw - ext4 /dev/sda3 rw
5 2 8:4 / /mnt/a rw - ext4 /dev/sda4 rw
",
		);
		assert_eq!(table.holder(Path::new("/mnt/a")).unwrap().id, 5);
		assert_eq!(table.holder(Path::new("/mnt/a/b/c/d")).unwrap().id, 5);
		assert_eq!(table.below(Path::new("/mnt/a")).count(), 0);
	}

	#[test]
	fn a_pulled_disk_is_noticed_while_its_mount_is_still_there() {
		let devices = tempfile::tempdir().unwrap();
		let mut table = table(DISKS);
		table.block_devices = devices.path().to_owned();
		let usb = table.holder(Path::new("/media/ana/My Drive")).unwrap();
		let share = table.holder(Path::new("/home/ana/nas")).unwrap();

		// An empty or missing folder says nothing about devices.
		assert!(!table.lost_its_device(usb));
		std::fs::create_dir(devices.path().join("254:0")).unwrap();
		assert!(table.lost_its_device(usb));
		assert!(!table.lost_its_device(share));
		std::fs::create_dir(devices.path().join("8:17")).unwrap();
		assert!(!table.lost_its_device(usb));
	}

	#[cfg(target_os = "linux")]
	#[test]
	fn this_machine_has_a_mounted_root() {
		let table = MountTable::read().unwrap();
		let root = table.holder(Path::new("/")).unwrap();
		assert_eq!(root.point, Path::new("/"));
		assert!(!table.lost_its_device(root));
	}
}
