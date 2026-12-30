//! # Live mount table
//!
//! A folder whose disk left looks like a folder that was emptied. The volume manager learns
//! about a mount change seconds later, too late for a decision that deletes an index, so this
//! module asks the kernel at the moment of the question.
//!
//! Linux and macOS have a table to read. [`MountTable::read`] returns `None` elsewhere, and
//! callers are left with what the path itself shows.
//!
//! The table also says which filesystem is mounted, see [`MountTable::filesystem_id`]. A mount point
//! is a place and not a disk: another disk can be mounted there a minute later.

use std::path::{Path, PathBuf};

use super::{udev, utils};

/// Whether this mount point is known by its place, whatever is mounted there.
///
/// Nobody swaps the disk of the running system for another one, but the system can start from
/// another subvolume: `snapper rollback` and transactional updates do that. A computer that was
/// installed again or got a larger disk is still the same place for its user, too. Volumes and
/// the record of an index both ask here, so that they never disagree about it.
pub fn is_system_root(point: &Path) -> bool {
	point == Path::new("/")
}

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
	/// Folder of the filesystem that is mounted: `/` for all of it, or a subvolume of btrfs.
	root: String,
	/// What is mounted: a device, or the address of a share.
	pub source: String,
	/// Type of the filesystem, as the kernel names it.
	pub file_system: String,
	/// Mounted from a device of this computer, not from the network or a FUSE program.
	pub is_local_disk: bool,
	/// Where the filesystem is mounted.
	pub point: PathBuf,
}

impl Mount {
	/// A folder keeps its inode here for as long as it exists. FAT, exFAT and many FUSE programs
	/// number the folders anew with each mount.
	pub fn keeps_inodes(&self) -> bool {
		keeps_inodes(&self.file_system)
	}

	/// Whether another computer, or the host of a virtual machine, serves the files.
	pub fn is_network(&self) -> bool {
		utils::is_network_mount(&self.file_system, &self.source)
	}
}

/// The filesystems mounted right now, in the order the kernel lists them.
#[derive(Debug, Clone, Default)]
pub struct MountTable {
	mounts: Vec<Mount>,
	/// Folder that holds `sys` and `run`. `/`, except in tests.
	system: PathBuf,
}

impl MountTable {
	/// Reads the table of this process, or `None` where there is none to read.
	pub fn read() -> Option<Self> {
		let mounts = read_mounts()?;
		(!mounts.is_empty()).then(|| Self {
			mounts,
			system: "/".into(),
		})
	}

	/// The visible filesystem mounted on exactly this folder.
	pub fn at(&self, point: &Path) -> Option<&Mount> {
		self.holder(point).filter(|mount| mount.point == point)
	}

	/// Name of the filesystem that is mounted, or `None` when it has none that lasts.
	///
	/// It stays the same at another mount point and on another computer, and another disk at the
	/// same mount point has another one. The name is the UUID that the filesystem got when it was
	/// created, with the mounted folder when that is not the top: subvolumes of one btrfs disk
	/// share the UUID and hold different files. The root folder has none, see [`is_system_root`].
	pub fn filesystem_id(&self, mount: &Mount) -> Option<String> {
		if !mount.is_local_disk || is_system_root(&mount.point) {
			return None;
		}
		// The kernel answers for what is mounted now. udev answers for the device, a moment late when
		// another disk gets its number, and not at all in a container.
		let from_kernel = || kernel_uuid(&mount.point);
		let has_kernel_uuid = matches!(
			mount.file_system.as_str(),
			"ext2" | "ext3" | "ext4" | "xfs" | "btrfs" | "f2fs" | "bcachefs"
		);
		let from_udev = || {
			udev::properties(&self.system, &self.device_number(mount)?)
				.remove("ID_FS_UUID")
				.filter(|uuid| !uuid.is_empty())
		};
		let uuid = has_kernel_uuid
			.then(from_kernel)
			.flatten()
			.or_else(from_udev)?;
		Some(match mount.root.as_str() {
			"/" => uuid,
			folder => format!("{uuid}:{folder}"),
		})
	}

	/// Every other visible mount of the same folder of the same filesystem.
	pub fn aliases<'a>(&'a self, mount: &'a Mount) -> impl Iterator<Item = &'a Mount> {
		self.mounts.iter().filter(move |other| {
			other.id != mount.id
				&& (other.device, &other.root) == (mount.device, &mount.root)
				&& mount.device != (0, 0)
				&& self.at(&other.point) == Some(other)
		})
	}

	/// `major:minor` of the block device of a mount.
	fn device_number(&self, mount: &Mount) -> Option<String> {
		// btrfs reports a number of its own, because it can use several devices.
		if mount.device.0 != 0 {
			return Some(format!("{}:{}", mount.device.0, mount.device.1));
		}
		let source = Path::new(&mount.source);
		// /dev/mapper/home is a link to the device that sysfs knows.
		let device = source.canonicalize().unwrap_or_else(|_| source.into());
		let name = device
			.strip_prefix("/dev")
			.ok()?
			.to_str()?
			.replace('/', "!");
		let number = self.system.join("sys/class/block").join(name).join("dev");
		Some(std::fs::read_to_string(number).ok()?.trim().to_string())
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
			&& std::fs::read_dir(self.system.join("sys/dev/block"))
				.is_ok_and(|mut devices| devices.next().is_some())
			&& self
				.system
				.join("sys/dev/block")
				.join(format!("{major}:{minor}"))
				.symlink_metadata()
				// A sandbox that hides the device proves nothing.
				.is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound)
	}

	/// The table that these lines of `mountinfo` describe, with `system` in place of `/`.
	#[cfg(test)]
	pub(crate) fn recorded(lines: &str, system: &Path) -> Self {
		Self {
			mounts: parse(lines),
			system: system.into(),
		}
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

/// UUID of the filesystem that holds `path`. Linux 6.9 and later answer without root.
#[cfg(target_os = "linux")]
fn kernel_uuid(path: &Path) -> Option<String> {
	use std::os::fd::AsRawFd;

	/// `FS_IOC_GETFSUUID` from `linux/fs.h`, which fills `struct fsuuid2`.
	const GET_UUID: u32 = 0x8011_1500;

	let folder = std::fs::File::open(path).ok()?;
	let mut answer = [0_u8; 17];
	// SAFETY: the call writes at most 17 bytes, the length and the UUID, to `answer`.
	let result = unsafe { libc::ioctl(folder.as_raw_fd(), GET_UUID as _, answer.as_mut_ptr()) };
	let uuid = uuid::Uuid::from_slice(&answer[1..]).ok()?;
	(result == 0 && answer[0] == 16 && !uuid.is_nil()).then(|| uuid.to_string())
}

#[cfg(not(target_os = "linux"))]
fn kernel_uuid(_path: &Path) -> Option<String> {
	None
}

/// See [`Mount::keeps_inodes`]. A filesystem that is not known to do so does not count.
fn keeps_inodes(filesystem: &str) -> bool {
	matches!(
		filesystem,
		"ext2"
			| "ext3"
			| "ext4"
			| "xfs"
			| "btrfs"
			| "zfs"
			| "f2fs"
			| "bcachefs"
			| "jfs"
			| "ntfs3"
			| "tmpfs"
			| "nfs"
			| "nfs4"
			| "apfs"
			| "hfs"
	)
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
				CStr::from_ptr(entry.f_fstypename.as_ptr()),
				CStr::from_ptr(entry.f_mntfromname.as_ptr()),
				CStr::from_ptr(entry.f_mntonname.as_ptr()),
			)
		}
	});
	Some(nest(filesystems.map(|(id, file_system, source, point)| {
		(
			id,
			file_system.to_string_lossy().into_owned(),
			source.to_string_lossy().into_owned(),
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
fn nest(filesystems: impl Iterator<Item = ([u32; 2], String, String, PathBuf)>) -> Vec<Mount> {
	let mut mounts: Vec<Mount> = Vec::new();
	for ([device, kind], file_system, source, point) in filesystems {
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
			root: "/".into(),
			is_local_disk: source.starts_with("/dev/"),
			source,
			file_system,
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
			let root = utils::unescape_mount_field(fields.next()?);
			let point = fields.next()?;
			let mut fields = fields.skip_while(|field| *field != "-").skip(1);
			let file_system = fields.next()?.to_string();
			let source = utils::unescape_mount_field(fields.next()?);
			Some(Mount {
				id,
				serial: None,
				parent,
				device: (major.parse().ok()?, minor.parse().ok()?),
				root,
				is_local_disk: source.starts_with("/dev/"),
				source,
				file_system,
				point: utils::unescape_mount_field(point).into(),
			})
		})
		.collect()
}

#[cfg(test)]
mod tests {
	use super::*;

	fn table(lines: &str) -> MountTable {
		MountTable::recorded(lines, Path::new("/no/such/system"))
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
		let keeps: Vec<_> = table.mounts.iter().map(|m| m.keeps_inodes()).collect();
		assert_eq!(keeps, [true, false, false]);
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
				([16, 26], "apfs", "/dev/disk3s1s1", "/"),
				([17, 26], "apfs", "/dev/disk3s5", "/System/Volumes/Data"),
				(
					[18, 19],
					"autofs",
					"map auto_home",
					"/System/Volumes/Data/home",
				),
				([19, 26], "hfs", "/dev/disk4s2", "/Volumes/Photos"),
				([20, 27], "smbfs", "//ana@nas/share", "/Volumes/share"),
			]
			.into_iter()
			.map(|(id, kind, source, point)| (id, kind.into(), source.into(), point.into())),
		);
		let table = MountTable {
			mounts,
			system: PathBuf::new(),
		};
		let is_network = |point: &str| table.at(Path::new(point)).unwrap().is_network();
		assert!(is_network("/Volumes/share"));
		assert!(!is_network("/Volumes/Photos") && !is_network("/"));
		assert_eq!(holder(&table, "/Volumes/Photos/2026"), "/Volumes/Photos");
		assert_eq!(holder(&table, "/Volumes/Photos 1"), "/");
		assert_eq!(
			holder(&table, "/System/Volumes/Data/home/ana"),
			"/System/Volumes/Data/home"
		);
		let data = table.holder(Path::new("/System/Volumes/Data/x")).unwrap();
		assert!(data.is_local_disk && !table.lost_its_device(data));
		assert_eq!(table.below(Path::new("/Volumes")).count(), 2);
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

	#[test]
	fn a_pulled_disk_is_noticed_while_its_mount_is_still_there() {
		let system = tempfile::tempdir().unwrap();
		let table = MountTable::recorded(DISKS, system.path());
		let devices = system.path().join("sys/dev/block");
		std::fs::create_dir_all(&devices).unwrap();
		let usb = table.holder(Path::new("/media/ana/My Drive")).unwrap();
		let share = table.holder(Path::new("/home/ana/nas")).unwrap();

		// An empty or missing folder says nothing about devices.
		assert!(!table.lost_its_device(usb));
		std::fs::create_dir(devices.join("254:0")).unwrap();
		assert!(table.lost_its_device(usb));
		assert!(!table.lost_its_device(share));
		std::fs::create_dir(devices.join("8:17")).unwrap();
		assert!(!table.lost_its_device(usb));
	}

	#[cfg(unix)]
	#[test]
	fn a_filesystem_keeps_its_name_and_another_one_at_the_same_place_has_another() {
		let system = tempfile::tempdir().unwrap();
		let first = "1de92d36-263f-4bc1-bef9-703923c7621e";
		let second = "98929a2b-f224-4dbb-a943-e629d742df00";
		udev::write_record(system.path(), "8:1", &format!("E:ID_FS_UUID={first}\n"));
		udev::write_record(system.path(), "8:17", &format!("E:ID_FS_UUID={second}\n"));
		udev::write_record(system.path(), "259:3", &format!("E:ID_FS_UUID={first}\n"));
		let name = |line: &str, point: &str| {
			let table = MountTable::recorded(line, system.path());
			table.filesystem_id(table.at(Path::new(point)).unwrap())
		};
		let first = Some(first.to_string());
		let data = "/wing-test/data";
		let at_data = |device: &str, source: &str| {
			let line = format!("40 28 {device} / {data} rw shared:9 - ext4 {source} rw\n");
			name(&line, data)
		};
		assert_eq!(at_data("8:1", "/dev/sda1"), first);
		assert_eq!(at_data("8:17", "/dev/sdb1"), Some(second.to_string()));
		// The same disk under another device name and at another place.
		let moved = "41 28 259:3 / /wing-test/moved rw - ext4 /dev/nvme0n1p3 rw\n";
		assert_eq!(name(moved, "/wing-test/moved"), first);
		assert_eq!(at_data("8:33", "/dev/sdc1"), None, "nobody knows this one");
	}

	#[cfg(unix)]
	#[test]
	fn subvolumes_of_one_btrfs_disk_are_different_filesystems() {
		let system = tempfile::tempdir().unwrap();
		let device = system.path().join("sys/class/block/wing-test1");
		std::fs::create_dir_all(&device).unwrap();
		std::fs::write(device.join("dev"), "8:1\n").unwrap();
		udev::write_record(system.path(), "8:1", "E:ID_FS_UUID=pool\n");
		let table = MountTable::recorded(
			"\
40 28 0:50 /@home /wing-test/home rw - btrfs /dev/wing-test1 rw
41 28 0:50 /@data /wing-test/data rw - btrfs /dev/wing-test1 rw
42 28 0:50 /@data /wing-test/copy rw - btrfs /dev/wing-test1 rw
43 28 0:51 / /wing-test/nas rw - nfs4 nas:/export rw
28 1 0:50 /@/.snapshots/42/snapshot / rw - btrfs /dev/wing-test1 rw
",
			system.path(),
		);
		let at = |point: &str| table.at(Path::new(point)).unwrap();
		let name = |point: &str| table.filesystem_id(at(point));
		assert_eq!(name("/wing-test/home").as_deref(), Some("pool:/@home"));
		assert_eq!(name("/wing-test/data").as_deref(), Some("pool:/@data"));
		assert_eq!(name("/wing-test/nas"), None);
		assert_eq!(name("/"), None, "the running system is a place");
		let aliases = |point: &str| {
			let found = table.aliases(at(point)).map(|mount| mount.point.clone());
			found.collect::<Vec<_>>()
		};
		assert_eq!(aliases("/wing-test/data"), [Path::new("/wing-test/copy")]);
		assert!(aliases("/wing-test/home").is_empty());
	}

	#[cfg(target_os = "linux")]
	#[test]
	fn this_machine_has_a_mounted_root() {
		let table = MountTable::read().unwrap();
		let root = table.holder(Path::new("/")).unwrap();
		assert_eq!(root.point, Path::new("/"));
		assert!(!table.lost_its_device(root));
		// Whether the kernel answers depends on its version and on the filesystem.
		assert_eq!(table.filesystem_id(root), table.filesystem_id(root));
		assert_eq!(kernel_uuid(Path::new("/proc/self/mountinfo")), None);
	}
}
