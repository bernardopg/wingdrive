//! Drives that are plugged in but not mounted, and mounting, unmounting and powering them off.
//!
//! On Linux the block devices come from `lsblk` and every change goes through UDisks2 with
//! `udisksctl`, the service file managers use. UDisks2 mounts under `/run/media/<user>` without
//! root and asks polkit, so a removable drive mounts without a password and an internal one asks
//! the session's authentication agent. Other platforms mount drives themselves and report none
//! here.
//!
//! A udev rule can hide a disk from desktops with `UDISKS_IGNORE=1`: a recovery partition, or the
//! disk of a backup that only its own service may mount. `lsblk` shows such a disk like any other,
//! so [`hide_ignored`] asks udev. A hidden drive is neither listed nor mounted here.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use specta::Type;

use super::udev;

/// A partition, or a whole disk with a filesystem, that could be mounted and is not.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct UnmountedDrive {
	/// Block device path, such as `/dev/sdb1`.
	pub device: String,
	/// Filesystem label, if it has one.
	pub label: Option<String>,
	/// Filesystem type as `lsblk` reports it (`vfat`, `exfat`, `ntfs`, `ext4`, ...).
	pub file_system: String,
	/// Size in bytes.
	pub size: u64,
	/// Whether the disk is removable or hot-pluggable (USB drives, SD cards). These mount on
	/// their own when plugged in, if the setting allows it.
	pub removable: bool,
}

/// One row of `lsblk`, flattened out of its tree.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct BlockDevice {
	pub path: String,
	/// The disk that holds a partition (`/dev/sdb` for `/dev/sdb1`).
	pub parent: Option<String>,
	pub label: Option<String>,
	pub file_system: Option<String>,
	pub size: u64,
	/// `RM` or `HOTPLUG` of the device or of its disk.
	pub removable: bool,
	/// `disk`, `part`, `loop`, `rom`, `crypt`, ...
	pub kind: String,
	/// GPT or MBR partition type.
	pub part_type: Option<String>,
	pub mount_points: Vec<String>,
	/// `major:minor`, by which udev knows the device.
	pub number: Option<String>,
	/// A rule of the system hides the device from desktops.
	pub hidden: bool,
}

/// Columns `lsblk` is asked for. `-b` makes `SIZE` a byte count.
pub const LSBLK_ARGS: &[&str] = &[
	"-J",
	"-b",
	"-o",
	"PATH,PKNAME,LABEL,FSTYPE,SIZE,RM,HOTPLUG,TYPE,PARTTYPE,MOUNTPOINTS,MAJ:MIN",
];

/// Filesystems that hold no files to browse or that another layer opens first.
const NOT_MOUNTABLE: &[&str] = &[
	"swap",
	"crypto_LUKS",
	"LVM2_member",
	"linux_raid_member",
	"zfs_member",
	"bcache",
	"BitLocker",
	"squashfs",
];

/// Partition types a file manager hides: EFI system, BIOS boot, Microsoft reserved, Windows
/// recovery, and the MBR equivalents of EFI and Windows recovery.
const HIDDEN_PART_TYPES: &[&str] = &[
	"c12a7328-f81f-11d2-ba4b-00a0c93ec93b",
	"21686148-6449-6e6f-744e-656564454649",
	"e3c9e316-0b5c-4db8-817d-f92df00215ae",
	"de94bba4-06d1-4d40-a16a-bfd50179d6ac",
	"0xef",
	"0x27",
];

/// Parse `lsblk -J` output into a flat list; a disk's removable flag carries to its partitions.
pub fn parse_lsblk(json: &str) -> Vec<BlockDevice> {
	let Ok(value) = serde_json::from_str::<serde_json::Value>(json) else {
		return Vec::new();
	};
	let mut out = Vec::new();
	if let Some(devices) = value.get("blockdevices").and_then(|v| v.as_array()) {
		for device in devices {
			flatten(device, None, false, &mut out);
		}
	}
	out
}

fn flatten(
	value: &serde_json::Value,
	parent: Option<&str>,
	parent_removable: bool,
	out: &mut Vec<BlockDevice>,
) {
	let text = |key: &str| {
		value
			.get(key)
			.and_then(|v| v.as_str())
			.map(str::trim)
			.filter(|s| !s.is_empty())
			.map(str::to_string)
	};
	// Newer lsblk prints booleans and numbers; older versions print "1" and "1024".
	let flag = |key: &str| match value.get(key) {
		Some(serde_json::Value::Bool(b)) => *b,
		Some(serde_json::Value::String(s)) => s == "1",
		Some(serde_json::Value::Number(n)) => n.as_u64() == Some(1),
		_ => false,
	};
	let size = match value.get("size") {
		Some(serde_json::Value::Number(n)) => n.as_u64().unwrap_or(0),
		Some(serde_json::Value::String(s)) => s.parse().unwrap_or(0),
		_ => 0,
	};
	let Some(path) = text("path") else {
		return;
	};
	let mount_points = match value.get("mountpoints") {
		Some(serde_json::Value::Array(points)) => points
			.iter()
			.filter_map(|p| p.as_str())
			.filter(|p| !p.is_empty())
			.map(str::to_string)
			.collect(),
		_ => text("mountpoint").into_iter().collect(),
	};
	let removable = parent_removable || flag("rm") || flag("hotplug");
	let device = BlockDevice {
		parent: text("pkname")
			.map(|name| format!("/dev/{name}"))
			.or_else(|| parent.map(str::to_string)),
		label: text("label"),
		file_system: text("fstype"),
		size,
		removable,
		kind: text("type").unwrap_or_default(),
		part_type: text("parttype").map(|t| t.to_lowercase()),
		mount_points,
		number: text("maj:min"),
		hidden: false,
		path: path.clone(),
	};
	out.push(device);
	if let Some(children) = value.get("children").and_then(|v| v.as_array()) {
		for child in children {
			flatten(child, Some(&path), removable, out);
		}
	}
}

/// Marks the devices that a udev rule hides, below the system folder `root`. A rule for a disk
/// counts for its partitions too, because rules often name only the disk.
pub fn hide_ignored(devices: &mut [BlockDevice], root: &Path) {
	let ignored: HashSet<String> = devices
		.iter()
		.filter(|device| {
			let number = device.number.as_deref();
			number.is_some_and(|number| udev::is_ignored(&udev::properties(root, number)))
		})
		.map(|device| device.path.clone())
		.collect();
	for device in devices {
		let is_on_ignored = |path: &String| ignored.contains(path);
		device.hidden =
			is_on_ignored(&device.path) || device.parent.as_ref().is_some_and(is_on_ignored);
	}
}

/// Whether a device holds a filesystem a user would open: a partition or a whole disk
/// formatted without a partition table, or an optical disc, that is not mounted.
pub fn is_mountable(device: &BlockDevice) -> bool {
	if device.hidden || !matches!(device.kind.as_str(), "part" | "disk" | "rom") {
		return false;
	}
	let Some(file_system) = device.file_system.as_deref() else {
		return false;
	};
	if NOT_MOUNTABLE.contains(&file_system) || device.size == 0 {
		return false;
	}
	if let Some(part_type) = device.part_type.as_deref() {
		if HIDDEN_PART_TYPES.contains(&part_type) {
			return false;
		}
	}
	device.mount_points.is_empty()
}

/// The drives that could be mounted, removable ones first.
pub fn unmounted_drives(devices: &[BlockDevice]) -> Vec<UnmountedDrive> {
	let mut drives: Vec<UnmountedDrive> = devices
		.iter()
		.filter(|d| is_mountable(d))
		.map(|d| UnmountedDrive {
			device: d.path.clone(),
			label: d.label.clone(),
			file_system: d.file_system.clone().unwrap_or_default(),
			size: d.size,
			removable: d.removable,
		})
		.collect();
	drives.sort_by(|a, b| b.removable.cmp(&a.removable).then(a.device.cmp(&b.device)));
	drives
}

/// What ejecting `device` should do after unmounting it: the disk to power off, when it is
/// removable and none of its other partitions stays mounted.
pub fn disk_to_power_off(devices: &[BlockDevice], device: &str) -> Option<String> {
	let entry = devices.iter().find(|d| d.path == device)?;
	if !entry.removable {
		return None;
	}
	let disk = entry.parent.clone().unwrap_or_else(|| entry.path.clone());
	let others_mounted = devices.iter().any(|d| {
		d.path != device
			&& (d.path == disk || d.parent.as_deref() == Some(disk.as_str()))
			&& !d.mount_points.is_empty()
	});
	(!others_mounted).then_some(disk)
}

/// Devices that already carry a filesystem. A removable drive outside this set at the next scan
/// was plugged in since, and mounts on its own; one the user unmounted stays in it and stays
/// unmounted.
pub fn known_filesystems(devices: &[BlockDevice]) -> HashSet<String> {
	devices
		.iter()
		.filter(|d| d.file_system.is_some())
		.map(|d| d.path.clone())
		.collect()
}

/// A hash of the mount table and of the block device names; it changes when a drive is plugged
/// in, pulled out, mounted or unmounted. Reading both costs a few microseconds.
#[cfg(target_os = "linux")]
pub fn mount_signature() -> u64 {
	use std::hash::{Hash, Hasher};
	let mut hasher = std::collections::hash_map::DefaultHasher::new();
	std::fs::read("/proc/self/mounts")
		.unwrap_or_default()
		.hash(&mut hasher);
	let mut names: Vec<_> = std::fs::read_dir("/sys/class/block")
		.map(|entries| entries.flatten().map(|e| e.file_name()).collect())
		.unwrap_or_default();
	names.sort();
	names.hash(&mut hasher);
	hasher.finish()
}

/// The mount point in `udisksctl mount` output: "Mounted /dev/sdb1 at /run/media/ana/USB" (older
/// versions end the line with a period).
pub fn parse_mounted_at(stdout: &str) -> Option<PathBuf> {
	let line = stdout.lines().find(|l| l.starts_with("Mounted "))?;
	let (_, at) = line.split_once(" at ")?;
	let at = at.trim();
	let at = at.strip_suffix('.').unwrap_or(at);
	(!at.is_empty()).then(|| PathBuf::from(at))
}

/// The reason in `udisksctl` error output. Without a terminal it first complains that it cannot
/// start its textual polkit agent, then asks the session's agent; the real error is the last line:
/// "Error mounting /dev/sdb1: GDBus.Error:org.freedesktop.UDisks2.Error.NotAuthorizedDismissed:
/// Not authorized to perform operation".
pub fn udisksctl_error(stderr: &str) -> String {
	let line = stderr
		.lines()
		.map(str::trim)
		.filter(|l| !l.is_empty() && !l.contains("textual authentication agent"))
		.last()
		.unwrap_or("udisksctl failed");
	match line.split_once("GDBus.Error:") {
		Some((_, rest)) => rest
			.split_once(": ")
			.map(|(_, reason)| reason.trim())
			.unwrap_or(rest)
			.to_string(),
		None => line.to_string(),
	}
}

/// A device path `udisksctl` may be pointed at: `/dev/` followed by a plain name.
pub fn is_device_path(device: &str) -> bool {
	device.strip_prefix("/dev/").is_some_and(|name| {
		!name.is_empty()
			&& name
				.chars()
				.all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '/' | '.' | ':'))
			&& !name.split('/').any(|part| part == ".." || part.is_empty())
	})
}

#[cfg(target_os = "linux")]
mod linux {
	use super::*;
	use tokio::process::Command;

	/// Every block device, or none when `lsblk` is missing or fails.
	pub async fn block_devices() -> Vec<BlockDevice> {
		match Command::new("lsblk").args(LSBLK_ARGS).output().await {
			Ok(output) if output.status.success() => {
				let mut devices = parse_lsblk(&String::from_utf8_lossy(&output.stdout));
				hide_ignored(&mut devices, Path::new("/"));
				devices
			}
			_ => Vec::new(),
		}
	}

	async fn udisksctl(args: &[&str]) -> Result<String, String> {
		let output = Command::new("udisksctl")
			.args(args)
			.env("LC_ALL", "C")
			.output()
			.await
			.map_err(|e| format!("udisksctl is not available ({e}); install udisks2"))?;
		if output.status.success() {
			Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
		} else {
			Err(udisksctl_error(&String::from_utf8_lossy(&output.stderr)))
		}
	}

	/// Mount through UDisks2 and return where it was mounted.
	pub async fn mount(device: &str) -> Result<PathBuf, String> {
		let stdout = udisksctl(&["mount", "-b", device]).await?;
		if let Some(path) = parse_mounted_at(&stdout) {
			return Ok(path);
		}
		block_devices()
			.await
			.into_iter()
			.find(|d| d.path == device)
			.and_then(|d| d.mount_points.into_iter().next())
			.map(PathBuf::from)
			.ok_or_else(|| format!("{device} was mounted but its mount point is unknown"))
	}

	/// Unmount through UDisks2, then power off its disk when it is removable and nothing else on
	/// it is mounted, so it can be pulled out. Returns what was done.
	pub async fn eject(device: &str) -> Result<String, String> {
		udisksctl(&["unmount", "-b", device]).await?;
		let devices = block_devices().await;
		match disk_to_power_off(&devices, device) {
			Some(disk) => match udisksctl(&["power-off", "-b", &disk]).await {
				Ok(_) => Ok(format!("{device} unmounted; {disk} can be removed")),
				// Some card readers refuse to power off; the card is unmounted all the same.
				Err(e) => Ok(format!("{device} unmounted ({disk} stays powered: {e})")),
			},
			None => Ok(format!("{device} unmounted")),
		}
	}
}

#[cfg(target_os = "linux")]
pub use linux::{block_devices, eject, mount};

#[cfg(not(target_os = "linux"))]
pub async fn block_devices() -> Vec<BlockDevice> {
	Vec::new()
}

#[cfg(not(target_os = "linux"))]
pub async fn mount(_device: &str) -> Result<PathBuf, String> {
	Err("This system mounts drives itself".to_string())
}

#[cfg(test)]
mod tests {
	use super::*;

	/// `lsblk -J -b` on a laptop with a USB stick (two partitions, one mounted), an empty SD
	/// reader, a USB hard disk in fstab, a Windows disk and the system disk.
	const LSBLK: &str = r#"{
	"blockdevices": [
		{"path":"/dev/sda", "pkname":null, "label":null, "fstype":null, "size":1000204886016, "rm":false, "hotplug":true, "type":"disk", "parttype":null, "mountpoints":[null],
			"children": [
				{"path":"/dev/sda1", "pkname":"sda", "label":"devcache", "fstype":"btrfs", "size":1000203837440, "rm":false, "hotplug":true, "type":"part", "parttype":"0fc63daf-8483-4772-8e79-3d69d8477de4", "mountpoints":["/mnt/devcache"]}
			]
		},
		{"path":"/dev/sdb", "pkname":null, "label":null, "fstype":null, "size":0, "rm":true, "hotplug":true, "type":"disk", "parttype":null, "mountpoints":[null]},
		{"path":"/dev/sdc", "maj:min":" 8:32", "pkname":null, "label":null, "fstype":null, "size":31000000000, "rm":"1", "hotplug":"1", "type":"disk", "parttype":null, "mountpoints":[null],
			"children": [
				{"path":"/dev/sdc1", "maj:min":" 8:33", "pkname":"sdc", "label":"PHOTOS", "fstype":"exfat", "size":"30000000000", "rm":"1", "hotplug":"1", "type":"part", "parttype":"0x7", "mountpoints":[null]},
				{"path":"/dev/sdc2", "pkname":"sdc", "label":"BOOT", "fstype":"vfat", "size":"1000000000", "rm":"1", "hotplug":"1", "type":"part", "parttype":"0xc", "mountpoints":["/run/media/ana/BOOT"]}
			]
		},
		{"path":"/dev/nvme0n1", "pkname":null, "label":null, "fstype":null, "size":512110190592, "rm":false, "hotplug":false, "type":"disk", "parttype":null, "mountpoints":[null],
			"children": [
				{"path":"/dev/nvme0n1p1", "pkname":"nvme0n1", "label":null, "fstype":null, "size":16777216, "rm":false, "hotplug":false, "type":"part", "parttype":"e3c9e316-0b5c-4db8-817d-f92df00215ae", "mountpoints":[null]},
				{"path":"/dev/nvme0n1p2", "maj:min":"259:2", "pkname":"nvme0n1", "label":"Windows", "fstype":"ntfs", "size":511000000000, "rm":false, "hotplug":false, "type":"part", "parttype":"ebd0a0a2-b9e5-4433-87c0-68b6b72699c7", "mountpoints":[null]},
				{"path":"/dev/nvme0n1p3", "pkname":"nvme0n1", "label":null, "fstype":"ntfs", "size":945815552, "rm":false, "hotplug":false, "type":"part", "parttype":"DE94BBA4-06D1-4D40-A16A-BFD50179D6AC", "mountpoints":[null]}
			]
		},
		{"path":"/dev/nvme1n1", "pkname":null, "label":null, "fstype":null, "size":1000204886016, "rm":false, "hotplug":false, "type":"disk", "parttype":null, "mountpoints":[null],
			"children": [
				{"path":"/dev/nvme1n1p1", "pkname":"nvme1n1", "label":null, "fstype":"vfat", "size":1073741824, "rm":false, "hotplug":false, "type":"part", "parttype":"c12a7328-f81f-11d2-ba4b-00a0c93ec93b", "mountpoints":["/boot"]},
				{"path":"/dev/nvme1n1p2", "pkname":"nvme1n1", "label":null, "fstype":"btrfs", "size":999000000000, "rm":false, "hotplug":false, "type":"part", "parttype":null, "mountpoints":["/home", "/"]},
				{"path":"/dev/nvme1n1p3", "pkname":"nvme1n1", "label":null, "fstype":"swap", "size":8000000000, "rm":false, "hotplug":false, "type":"part", "parttype":null, "mountpoints":[null]}
			]
		},
		{"path":"/dev/loop0", "pkname":null, "label":null, "fstype":"squashfs", "size":4096, "rm":false, "hotplug":false, "type":"loop", "parttype":null, "mountpoints":[null]},
		{"path":"/dev/zram0", "pkname":null, "label":"zram0", "fstype":"swap", "size":4294967296, "rm":false, "hotplug":false, "type":"disk", "parttype":null, "mountpoints":["[SWAP]"]}
	]
}"#;

	#[test]
	fn lsblk_flattens_partitions_under_their_disk() {
		let devices = parse_lsblk(LSBLK);
		let sdc1 = devices.iter().find(|d| d.path == "/dev/sdc1").unwrap();
		assert_eq!(sdc1.parent.as_deref(), Some("/dev/sdc"));
		assert_eq!(sdc1.size, 30_000_000_000);
		assert!(sdc1.removable, "old lsblk prints flags as \"1\"");
		assert_eq!(sdc1.label.as_deref(), Some("PHOTOS"));
		let root = devices.iter().find(|d| d.path == "/dev/nvme1n1p2").unwrap();
		assert_eq!(root.mount_points, vec!["/home", "/"]);
		assert!(!root.removable);
		assert!(parse_lsblk("not json").is_empty());
	}

	#[test]
	fn only_unmounted_filesystems_a_user_opens_are_listed() {
		let drives = unmounted_drives(&parse_lsblk(LSBLK));
		let listed: Vec<&str> = drives.iter().map(|d| d.device.as_str()).collect();
		// The USB stick's unmounted partition first, then the Windows data partition. Not the
		// empty card reader, the mounted ones, Microsoft reserved, Windows recovery, EFI, swap or
		// loop devices.
		assert_eq!(listed, vec!["/dev/sdc1", "/dev/nvme0n1p2"]);
		assert!(drives[0].removable);
		assert!(!drives[1].removable);
		assert_eq!(drives[1].label.as_deref(), Some("Windows"));
		assert_eq!(drives[1].file_system, "ntfs");
	}

	#[cfg(unix)]
	#[test]
	fn a_drive_that_the_system_hides_is_neither_listed_nor_mounted() {
		let listed = |hidden: &str| {
			let system = tempfile::tempdir().unwrap();
			udev::write_record(system.path(), hidden, "E:UDISKS_IGNORE=1\n");
			udev::write_record(system.path(), "8:1", "E:UDISKS_IGNORE=1\n");
			let mut devices = parse_lsblk(LSBLK);
			hide_ignored(&mut devices, system.path());
			let drives = unmounted_drives(&devices);
			drives.into_iter().map(|d| d.device).collect::<Vec<_>>()
		};
		// The rule names the partition, or the disk that holds it.
		assert_eq!(listed("8:33"), ["/dev/nvme0n1p2"]);
		assert_eq!(listed("8:32"), ["/dev/nvme0n1p2"]);
		assert_eq!(listed("259:2"), ["/dev/sdc1"]);
		assert_eq!(listed("8:99"), ["/dev/sdc1", "/dev/nvme0n1p2"]);
	}

	#[test]
	fn ejecting_powers_off_a_removable_disk_once_nothing_on_it_is_mounted() {
		let mut devices = parse_lsblk(LSBLK);
		// sdc2 is mounted, sdc1 is not: ejecting sdc2 leaves nothing mounted on sdc.
		assert_eq!(
			disk_to_power_off(&devices, "/dev/sdc2").as_deref(),
			Some("/dev/sdc")
		);
		// With sdc1 mounted too, the disk stays on.
		devices
			.iter_mut()
			.find(|d| d.path == "/dev/sdc1")
			.unwrap()
			.mount_points = vec!["/run/media/ana/PHOTOS".into()];
		assert_eq!(disk_to_power_off(&devices, "/dev/sdc2"), None);
		// Internal disks are never powered off.
		assert_eq!(disk_to_power_off(&devices, "/dev/nvme0n1p2"), None);
		// Neither is a device lsblk does not know.
		assert_eq!(disk_to_power_off(&devices, "/dev/sdz1"), None);
	}

	#[test]
	fn a_drive_counts_as_plugged_in_once_it_shows_a_filesystem() {
		let devices = parse_lsblk(LSBLK);
		let known = known_filesystems(&devices);
		assert!(known.contains("/dev/sdc1"));
		// Disks and partitions udev has not probed yet carry no filesystem.
		assert!(!known.contains("/dev/sdc"));
		assert!(!known.contains("/dev/nvme0n1p1"));
	}

	#[test]
	fn udisksctl_mount_output_gives_the_mount_point() {
		assert_eq!(
			parse_mounted_at("Mounted /dev/sdc1 at /run/media/ana/MY PHOTOS\n"),
			Some(PathBuf::from("/run/media/ana/MY PHOTOS"))
		);
		assert_eq!(
			parse_mounted_at("Mounted /dev/sdc1 at /media/ana/USB."),
			Some(PathBuf::from("/media/ana/USB"))
		);
		assert_eq!(parse_mounted_at("Error"), None);
	}

	#[test]
	fn udisksctl_errors_keep_the_reason_not_the_agent_warning() {
		let stderr = "Error creating textual authentication agent: Error opening current controlling terminal for the process (`/dev/tty'): No such device or address (polkit-error-quark, 0)\nError mounting /dev/nvme0n1p2: GDBus.Error:org.freedesktop.UDisks2.Error.NotAuthorizedCanObtain: Not authorized to perform operation\n";
		assert_eq!(
			udisksctl_error(stderr),
			"Not authorized to perform operation"
		);
		assert_eq!(
			udisksctl_error("Error unmounting /dev/sdc1: target is busy\n"),
			"Error unmounting /dev/sdc1: target is busy"
		);
		assert_eq!(udisksctl_error(""), "udisksctl failed");
	}

	#[test]
	fn only_plain_device_paths_reach_udisksctl() {
		for ok in [
			"/dev/sdb1",
			"/dev/nvme0n1p2",
			"/dev/mapper/luks-1",
			"/dev/disk/by-uuid/AB-12",
		] {
			assert!(is_device_path(ok), "{ok}");
		}
		for bad in [
			"sdb1",
			"/dev/",
			"/dev/../etc/passwd",
			"/dev/sdb1;rm",
			"/dev//sdb",
			"-b",
		] {
			assert!(!is_device_path(bad), "{bad}");
		}
	}
}
