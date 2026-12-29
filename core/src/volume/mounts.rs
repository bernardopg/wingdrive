//! # Live mount table
//!
//! A folder whose disk left looks like a folder that was emptied. The volume manager learns
//! about a mount change seconds later, too late for a decision that deletes an index, so this
//! module asks the kernel at the moment of the question.
//!
//! Linux and macOS have a table to read. [`MountTable::read`] returns `None` elsewhere, and
//! callers are left with what the path itself shows.

use std::path::{Path, PathBuf};

/// One mounted filesystem: a line of `/proc/self/mountinfo`, or an entry of `getfsstat`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mount {
	/// Unique among the filesystems mounted at one moment. Linux gives the number of a filesystem
	/// that left to the next one, see [`MountTable::with_serial`].
	id: u64,
	/// `None` where nobody asked for it, or where the kernel has none.
	serial: Option<u64>,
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
		let mounts = read_mounts()?;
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

	/// `mount` with a number that no other mount gets until the computer restarts.
	///
	/// A disk that takes the mount point of another one can also get its mount ID and its device
	/// number, and then the two have equal lines in the table. This looks at the mount point, so
	/// ask it only of a filesystem that answers.
	pub fn with_serial(&self, mount: &Mount) -> Mount {
		Mount {
			// Linux 6.8 counts mounts. Linux 5.15 counts disks, which does not tell a disk from
			// itself when it was away for a moment.
			serial: mount_number(&mount.point).or_else(|| self.disk_number(mount)),
			..mount.clone()
		}
	}

	/// The kernel adds one for each disk that is connected and each medium that is inserted.
	fn disk_number(&self, mount: &Mount) -> Option<u64> {
		let (major, minor) = mount.device;
		let device = self.block_devices.join(format!("{major}:{minor}"));
		// A partition is a folder inside the one of its disk, and only the disk has the number.
		let number = std::fs::read_to_string(device.join("diskseq"))
			.or_else(|_| std::fs::read_to_string(device.join("../diskseq")));
		number.ok()?.trim().parse().ok()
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

#[cfg(target_os = "linux")]
fn mount_number(point: &Path) -> Option<u64> {
	use std::os::unix::ffi::OsStrExt;

	let point = std::ffi::CString::new(point.as_os_str().as_bytes()).ok()?;
	let mut answer = std::mem::MaybeUninit::<libc::statx>::zeroed();
	// SAFETY: `point` ends in NUL and `answer` has room for the whole structure.
	let failed = unsafe {
		libc::statx(
			libc::AT_FDCWD,
			point.as_ptr(),
			libc::AT_NO_AUTOMOUNT | libc::AT_STATX_DONT_SYNC,
			libc::STATX_MNT_ID_UNIQUE,
			answer.as_mut_ptr(),
		)
	};
	// SAFETY: every bit pattern is a valid `statx`, and it was zeroed.
	let answer = unsafe { answer.assume_init() };
	// An older kernel ignores the question, or answers with the ID that it gives again.
	(failed == 0 && answer.stx_mask & libc::STATX_MNT_ID_UNIQUE != 0).then_some(answer.stx_mnt_id)
}

#[cfg(not(target_os = "linux"))]
fn mount_number(_point: &Path) -> Option<u64> {
	None
}

#[cfg(target_os = "linux")]
fn read_mounts() -> Option<Vec<Mount>> {
	std::fs::read_to_string("/proc/self/mountinfo")
		.ok()
		.map(|table| parse(&table))
}

#[cfg(target_os = "macos")]
fn read_mounts() -> Option<Vec<Mount>> {
	use std::{ffi::CStr, os::unix::ffi::OsStrExt};

	let ask = |buffer: &mut [std::mem::MaybeUninit<libc::statfs>]| {
		let (list, size) = match buffer.len() {
			0 => (std::ptr::null_mut(), 0),
			_ => (
				buffer.as_mut_ptr().cast(),
				i32::try_from(std::mem::size_of_val(buffer)).ok()?,
			),
		};
		// SAFETY: the pointer and the size describe `buffer`, or ask only for the count.
		// MNT_NOWAIT returns what the kernel holds, so a share that does not answer cannot block.
		usize::try_from(unsafe { libc::getfsstat(list, size, libc::MNT_NOWAIT) }).ok()
	};
	// Room for disks that are mounted between the two calls.
	let mut buffer = vec![std::mem::MaybeUninit::uninit(); ask(&mut [])? + 16];
	let count = ask(&mut buffer)?;
	let filesystems = buffer.iter().take(count).map(|entry| {
		// SAFETY: getfsstat filled the first `count` entries, with names that end in NUL.
		unsafe {
			let entry = entry.assume_init_ref();
			(
				std::mem::transmute::<libc::fsid_t, [u32; 2]>(entry.f_fsid),
				CStr::from_ptr(entry.f_mntfromname.as_ptr()),
				CStr::from_ptr(entry.f_mntonname.as_ptr()),
			)
		}
	});
	Some(nest(filesystems.map(|(id, source, point)| {
		(
			id,
			source.to_bytes().starts_with(b"/dev/"),
			std::ffi::OsStr::from_bytes(point.to_bytes()).into(),
		)
	})))
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn read_mounts() -> Option<Vec<Mount>> {
	None
}

/// Mounts from a list without parents, in the order they were mounted. The parent of each is the
/// deepest one that was there before it.
#[cfg(any(target_os = "macos", test))]
fn nest(filesystems: impl Iterator<Item = ([u32; 2], bool, PathBuf)>) -> Vec<Mount> {
	let mut mounts: Vec<Mount> = Vec::new();
	for ([device, kind], is_local_disk, point) in filesystems {
		let parent = mounts
			.iter()
			.filter(|mount| point.starts_with(&mount.point))
			.max_by_key(|mount| mount.point.components().count())
			.map_or(0, |mount| mount.id);
		mounts.push(Mount {
			id: u64::from(device) << 32 | u64::from(kind),
			serial: None,
			parent,
			device: (0, 0),
			is_local_disk,
			point,
		});
	}
	mounts
}

#[cfg(any(target_os = "linux", test))]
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
				serial: None,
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
	fn a_list_without_parents_is_nested_by_the_folders() {
		let mounts = nest(
			[
				([16, 26], true, "/"),
				([17, 26], true, "/System/Volumes/Data"),
				([18, 19], false, "/System/Volumes/Data/home"),
				([19, 26], true, "/Volumes/Photos"),
			]
			.into_iter()
			.map(|(id, local, point)| (id, local, point.into())),
		);
		let table = MountTable {
			mounts,
			block_devices: PathBuf::new(),
		};
		assert_eq!(holder(&table, "/Volumes/Photos/2026"), "/Volumes/Photos");
		assert_eq!(holder(&table, "/Volumes/Photos 1"), "/");
		assert_eq!(
			holder(&table, "/System/Volumes/Data/home/ana"),
			"/System/Volumes/Data/home"
		);
		let data = table.holder(Path::new("/System/Volumes/Data/x")).unwrap();
		assert!(data.is_local_disk && !table.lost_its_device(data));
		assert_eq!(table.below(Path::new("/Volumes")).count(), 1);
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

	/// Before Linux 6.8 the disk says whether it is another one: on its own when the whole disk
	/// is mounted, through its folder when a partition is.
	#[cfg(unix)]
	#[test]
	fn a_disk_has_a_number_that_the_next_one_does_not_get() {
		let system = tempfile::tempdir().unwrap();
		let folder = system.path().join("devices/sdb");
		std::fs::create_dir_all(folder.join("sdb1")).unwrap();
		std::fs::create_dir(system.path().join("block")).unwrap();
		let mut table = table(DISKS);
		table.block_devices = system.path().join("block");
		let link = |name| {
			let link = system.path().join("block").join(name);
			std::os::unix::fs::symlink(folder.join("sdb1"), link).unwrap();
		};
		let usb = table.holder(Path::new("/media/ana/My Drive")).unwrap();
		assert_eq!(table.disk_number(usb), None);
		link("8:17");
		assert_eq!(table.disk_number(usb), None, "a kernel without the number");
		let plug_in = |number: &str| std::fs::write(folder.join("diskseq"), number).unwrap();
		plug_in("11\n");
		let first = table.with_serial(usb);
		assert_eq!(first, table.with_serial(usb));
		plug_in("12\n");
		let second = table.with_serial(usb);
		assert_eq!((first.serial, second.serial), (Some(11), Some(12)));
		assert_ne!(first, second);
		let share = table.holder(Path::new("/home/ana/nas")).unwrap();
		assert_eq!(table.with_serial(share), *share);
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
