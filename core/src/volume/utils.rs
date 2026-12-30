//! Shared utilities for volume detection across platforms

use crate::{
	domain::volume::WingDriveVolumeId,
	volume::{
		error::{VolumeError, VolumeResult},
		medium::ClassSignal,
		types::FileSystem,
	},
};
use std::path::Path;
use tracing::warn;
use uuid::Uuid;

/// Parse size strings from df output (e.g., "1.5G", "931Gi", "1024K")
pub fn parse_size_string(size_str: &str) -> VolumeResult<u64> {
	if size_str == "-" {
		return Ok(0);
	}

	// Skip invalid size strings that don't look like numbers
	if size_str.is_empty() || size_str.chars().all(char::is_alphabetic) {
		return Ok(0);
	}

	let size_str = normalize_decimal_comma(size_str);
	let (number_part, unit) = if let Some(pos) = size_str.find(char::is_alphabetic) {
		(&size_str[..pos], &size_str[pos..])
	} else {
		(size_str.as_str(), "")
	};

	let number: f64 = number_part
		.parse()
		.map_err(|_| VolumeError::InvalidData(format!("Invalid size: {}", size_str)))?;

	let multiplier = match unit.to_uppercase().as_str() {
		"" | "B" => 1,
		"K" | "KB" | "KI" => 1024,
		"M" | "MB" | "MI" => 1024 * 1024,
		"G" | "GB" | "GI" => 1024 * 1024 * 1024,
		"T" | "TB" | "TI" => 1024u64.pow(4),
		"P" | "PB" | "PI" => 1024u64.pow(5),
		"E" | "EB" | "EI" => 1024u64.pow(6),
		_ => {
			warn!("Unknown size unit: {}", unit);
			1
		}
	};

	Ok((number * multiplier as f64) as u64)
}

/// Read a decimal comma as a decimal point and drop thousands separators.
///
/// `df -h` follows the locale, so a pt_BR or de_DE host prints "1,5G". Removing every
/// comma read that as 15G. A comma followed by one or two digits is a decimal comma;
/// one followed by three digits groups thousands ("1,024K").
fn normalize_decimal_comma(size_str: &str) -> String {
	let mut out = String::with_capacity(size_str.len());
	let mut rest = size_str;
	while let Some(pos) = rest.find(',') {
		out.push_str(&rest[..pos]);
		rest = &rest[pos + 1..];
		let digits = rest.chars().take_while(char::is_ascii_digit).count();
		if digits != 3 && !out.contains('.') {
			out.push('.');
		}
	}
	out.push_str(rest);
	out
}

/// Check if a filesystem should be considered a system filesystem
pub fn is_system_filesystem(filesystem: &str) -> bool {
	matches!(
		filesystem,
		"/" | "/dev" | "/proc" | "/sys" | "/tmp" | "/var/tmp"
	)
}

/// Check if a filesystem is virtual (not backed by physical storage)
pub fn is_virtual_filesystem(filesystem: &str) -> bool {
	let fs_lower = filesystem.to_lowercase();
	matches!(
		fs_lower.as_str(),
		"devfs"
			| "sysfs"
			| "proc"
			| "tmpfs"
			| "ramfs"
			| "devtmpfs"
			| "overlay"
			| "overlayfs"
			| "fuse"
			| "fusectl"
			| "cgroup"
			| "cgroup2"
			| "squashfs"
			| "efivarfs"
			| "pstore"
			| "bpf"
			| "debugfs"
			| "tracefs"
			| "configfs"
			| "securityfs"
			| "autofs"
			| "binfmt_misc"
			| "mqueue"
			| "hugetlbfs"
			| "rpc_pipefs"
			| "nsfs"
			| "selinuxfs"
			| "pipefs"
			| "sockfs"
	) || fs_lower.starts_with("map ")
		|| fs_lower.contains("auto_")
}

/// Whether a filesystem of this type lives on another computer, or on the host of this one.
///
/// Prefer [`is_network_mount`] where the source of the mount is known, because WebDAV and some FUSE
/// programs do not show in the type.
pub fn is_network_filesystem(filesystem_type: &str) -> bool {
	let name = filesystem_type.to_lowercase();
	let name = name.strip_prefix("fuse.").unwrap_or(&name);
	matches!(
		name,
		"nfs"
			| "nfs4"
			| "cifs" | "smb"
			| "smb3" | "smbfs"
			| "smbnetfs"
			| "afpfs"
			| "afs" | "ceph"
			| "ceph-fuse"
			| "cephfs"
			| "glusterfs"
			| "lustre"
			| "beegfs"
			| "orangefs"
			| "moosefs"
			| "mfs" | "juicefs"
			| "seaweedfs"
			| "davfs"
			| "davfs2"
			| "webdav"
			| "ncpfs"
			| "sshfs"
			| "curlftpfs"
			| "ftpfs"
			| "rclone"
			| "s3fs" | "goofys"
			| "gcsfuse"
			| "blobfuse"
			| "blobfuse2"
			// Folders that the host of a virtual machine shares.
			| "9p"
			| "virtiofs"
			| "vboxsf"
			| "vmhgfs"
			| "vmhgfs-fuse"
			| "prl_fs"
	)
}

/// Whether a mount shows files that another computer, or the host of this one, serves.
///
/// This decides before the path does. A share is a share under `/mnt`, `/media` or `/home` too, and
/// WingDrive must not leave files of its own on a server.
pub fn is_network_mount(filesystem_type: &str, source: &str) -> bool {
	let is_fuse = ["fuse", "macfuse", "osxfuse"]
		.iter()
		.any(|name| filesystem_type.to_lowercase().starts_with(name));
	// Pools of local folders name them as their source, and mergerfs drops what all of them start
	// with: `1:2` stands for `/mnt/disk1:/mnt/disk2`.
	let is_pool = ["mergerfs", "mhddfs", "unionfs", "unionfs-fuse"]
		.iter()
		.any(|name| filesystem_type.to_lowercase() == format!("fuse.{name}"));
	// `ana@nas:/photos` and `remote:photos`
	let names_a_host = || !is_pool && !source.starts_with('/') && source.contains(':');
	is_network_filesystem(filesystem_type)
		|| source.starts_with("//")
		|| source.contains("://")
		|| (is_fuse && names_a_host())
}

/// Whether the filesystem mounted here refuses every write right now.
///
/// A mount can turn read-only while the daemon runs, for example after a disk error, so callers
/// that are about to write ask again.
#[cfg(unix)]
pub fn is_read_only_mount(mount_point: &Path) -> bool {
	use std::os::unix::ffi::OsStrExt;

	let Ok(path) = std::ffi::CString::new(mount_point.as_os_str().as_bytes()) else {
		return false;
	};
	// SAFETY: `path` ends with NUL and `stats` is a plain C structure that the call fills.
	unsafe {
		let mut stats: libc::statvfs = std::mem::zeroed();
		libc::statvfs(path.as_ptr(), &mut stats) == 0 && stats.f_flag & libc::ST_RDONLY != 0
	}
}

/// Windows reports this per volume during detection.
#[cfg(not(unix))]
pub fn is_read_only_mount(_mount_point: &Path) -> bool {
	false
}

/// Check if a Linux mount point is a known OS/system path that should be
/// hidden from the user-visible volume list.
///
/// Covers the standard Linux filesystem hierarchy plus TrueNAS Scale's
/// additional split-root datasets (it uses separate ZFS datasets for
/// `/usr`, `/var`, `/etc`, etc. to support atomic updates).
///
/// `/` and `/home` are deliberately absent. They are the Linux equivalents of
/// Macintosh HD, which macOS classifies as `VolumeType::Primary` and shows;
/// the Linux classifier agrees (`/` => Primary, `/home` => UserData). Hiding
/// them left a desktop install with no way to reach the user's own files.
#[cfg(target_os = "linux")]
pub fn is_system_mount_point(mount_point: &Path) -> bool {
	let path_str = mount_point.to_string_lossy();

	// Exact matches for system paths
	matches!(
		path_str.as_ref(),
		"/usr" | "/var"
			| "/etc"
			| "/opt"
			| "/srv"
			| "/root"
			| "/boot"
			| "/run"
			| "/dev"
			| "/proc"
			| "/sys"
			| "/tmp"
			| "/audit"
			| "/data"
			| "/conf"
			| "/mnt"
			| "/lost+found"
	) ||
	// System subpaths
	path_str.starts_with("/boot/")
		|| path_str.starts_with("/sys/")
		|| path_str.starts_with("/proc/")
		|| path_str.starts_with("/dev/")
		|| (path_str.starts_with("/run/") && !is_removable_media_mount(mount_point))
		|| path_str.starts_with("/var/log")
		|| path_str.starts_with("/var/db/")
		|| path_str.starts_with("/var/lib/systemd")
		|| path_str.starts_with("/var/local/")
		|| path_str.starts_with("/var/cache/")
}

/// Whether a mount point is where the desktop mounts removable media: UDisks2 uses
/// `/run/media/<user>/<label>` (Arch, Fedora, openSUSE) or `/media/<user>/<label>` (Debian,
/// Ubuntu), and older setups `/media/<label>`.
pub fn is_removable_media_mount(mount_point: &Path) -> bool {
	let path = mount_point.to_string_lossy();
	path.starts_with("/run/media/") || path.starts_with("/media/")
}

/// Check if a mount point looks like a nested app/container volume that
/// shouldn't be exposed as a user-facing volume.
///
/// Catches Docker/Kubernetes layer mounts, snap packages, ZFS snapshot
/// directories, and TrueNAS Scale's iX Apps (each app creates many
/// nested ZFS datasets under `ix-applications/` — and the root of that
/// hierarchy itself should also be hidden).
#[cfg(target_os = "linux")]
pub fn is_nested_app_mount(mount_point: &Path) -> bool {
	let path_str = mount_point.to_string_lossy();

	// Match root directories as well as anything under them
	let is_under = |needle: &str| -> bool {
		path_str.contains(&format!("/{needle}/")) || path_str.ends_with(&format!("/{needle}"))
	};

	is_under(".ix-apps")
		|| is_under("ix-applications")
		|| path_str.contains("/docker/overlay2/")
		|| path_str.contains("/containerd/")
		|| path_str.contains("/kubelet/")
		|| path_str.contains("/snap/")
		|| path_str.contains("/.snapshots/")
		|| path_str.contains("/.zfs/snapshot/")
}

/// Re-evaluate whether a mount path should be hidden from the user based on
/// current platform visibility rules. Shared between the volume list query
/// and the library statistics calculation so both consistently hide system
/// mounts and nested app/container volumes even when the tracked DB row
/// predates these filters (and so has a stale `is_user_visible = true`).
#[cfg(target_os = "linux")]
pub fn should_hide_by_mount_path(mount_point: &Path) -> bool {
	is_system_mount_point(mount_point) || is_nested_app_mount(mount_point)
}

#[cfg(not(target_os = "linux"))]
pub fn should_hide_by_mount_path(_mount_point: &Path) -> bool {
	false
}

/// Undo the octal escapes the kernel writes in /proc/mounts (`\040` for a space).
///
/// Without this, "/media/alice/My Drive" was looked up as "/media/alice/My\040Drive",
/// which statvfs cannot find.
pub(crate) fn unescape_mount_field(field: &str) -> String {
	let bytes = field.as_bytes();
	let mut out = Vec::with_capacity(bytes.len());
	let mut i = 0;
	while i < bytes.len() {
		if bytes[i] == b'\\' && i + 4 <= bytes.len() {
			let octal = &bytes[i + 1..i + 4];
			if octal.iter().all(|b| (b'0'..=b'7').contains(b)) {
				let value = octal
					.iter()
					.fold(0u16, |acc, digit| acc * 8 + u16::from(digit - b'0'));
				if let Ok(value) = u8::try_from(value) {
					out.push(value);
					i += 4;
					continue;
				}
			}
		}
		out.push(bytes[i]);
		i += 1;
	}
	String::from_utf8_lossy(&out).into_owned()
}

/// Parse filesystem type from string to FileSystem enum
pub fn parse_filesystem_type(fs_type: &str) -> FileSystem {
	match fs_type.to_lowercase().as_str() {
		"apfs" => FileSystem::APFS,
		"btrfs" => FileSystem::Btrfs,
		"zfs" => FileSystem::ZFS,
		"refs" => FileSystem::ReFS,
		"ntfs" => FileSystem::NTFS,
		"ext2" | "ext3" | "ext4" => FileSystem::Ext4,
		"xfs" => FileSystem::Other("XFS".to_string()),
		"fat32" | "vfat" => FileSystem::FAT32,
		"exfat" => FileSystem::ExFAT,
		"hfs+" | "hfsplus" => FileSystem::Other("HFS+".to_string()),
		_ => FileSystem::Other(fs_type.to_string()),
	}
}

/// What `diskutil info` says about the medium of a volume.
///
/// The `Solid State` field is present for every disk, with `Yes`, `No` or
/// `Info not available`, so its name alone proves nothing.
pub fn parse_diskutil_signals(info: &str) -> Vec<ClassSignal> {
	let field = |name: &str| {
		info.lines()
			.find_map(|line| line.trim().strip_prefix(name))
			.map(str::trim)
	};
	let answer = match field("Solid State:") {
		Some("Yes") => ClassSignal::NonRotational,
		Some("No") => ClassSignal::Rotational,
		_ => ClassSignal::NoMetadata,
	};
	let bus = match field("Protocol:") {
		Some("USB") => ClassSignal::UsbBridge,
		Some("Disk Image") => ClassSignal::VirtualDisk {
			name: "Disk Image".into(),
		},
		Some(name @ ("SATA" | "NVMe" | "PCI-Express" | "Apple Fabric")) => {
			ClassSignal::Transport { name: name.into() }
		}
		_ => ClassSignal::UnknownTransport,
	};
	vec![bus, answer]
}

/// Read or create .wingdrive-volume-id file on external volumes (async version)
/// This file provides persistent identification for removable drives
/// Returns the UUID from the file, or None if the volume is read-only
pub async fn read_or_create_dotfile(
	mount_point: &Path,
	device_id: Uuid,
	library_id: Option<Uuid>,
) -> Option<Uuid> {
	let mount_point = mount_point.to_owned();
	tokio::task::spawn_blocking(move || {
		read_or_create_dotfile_sync(&mount_point, device_id, library_id)
	})
	.await
	.ok()
	.flatten()
}

/// Read or create .wingdrive-volume-id file on external volumes (sync version)
/// This file provides persistent identification for removable drives
/// Returns the UUID from the file, or None if the volume is read-only
pub fn read_or_create_dotfile_sync(
	mount_point: &Path,
	device_id: Uuid,
	library_id: Option<Uuid>,
) -> Option<Uuid> {
	let id_file_path = crate::branding::volume_id_file(mount_point);

	let read_id = || -> std::io::Result<Uuid> {
		let file = std::fs::File::open(&id_file_path)?;
		let marker: WingDriveVolumeId = serde_json::from_reader(file)?;
		Ok(marker.id)
	};
	match read_id() {
		Ok(id) => return Some(id),
		Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
		Err(_) => return None,
	}
	let wingdrive_id = WingDriveVolumeId {
		id: Uuid::new_v4(),
		created: crate::timestamp::Timestamp::now(),
		device_name: None,
		volume_name: mount_point
			.file_name()
			.map(|n| n.to_string_lossy().to_string())
			.unwrap_or_else(|| "Unknown".to_string()),
		device_id,
		library_id: library_id.unwrap_or(Uuid::nil()),
	};

	let mut staged = tempfile::NamedTempFile::new_in(mount_point).ok()?;
	serde_json::to_writer_pretty(staged.as_file_mut(), &wingdrive_id).ok()?;
	staged.as_file().sync_all().ok()?;
	match staged.persist_noclobber(&id_file_path) {
		Ok(_) => Some(wingdrive_id.id),
		Err(error) if error.error.kind() == std::io::ErrorKind::AlreadyExists => read_id().ok(),
		Err(_) => None,
	}
}

#[cfg(test)]
mod tests {
	#[test]
	fn diskutil_names_the_medium_only_when_macos_knows_it() {
		use crate::volume::{
			medium::{conclude, ClassConfidence::*},
			types::DiskType,
		};

		for (protocol, solid_state, expected) in [
			("Apple Fabric", "Yes", (DiskType::SSD, High)),
			("SATA", "No", (DiskType::HDD, Medium)),
			("FireWire", "Yes", (DiskType::SSD, Medium)),
			("USB", "Yes", (DiskType::SSD, Medium)),
			("USB", "No", (DiskType::Unknown, Unknown)),
			("USB", "Info not available", (DiskType::Unknown, Unknown)),
			("Disk Image", "Yes", (DiskType::SSD, Low)),
		] {
			let info = format!(
				"   Protocol:                  {protocol}\n   Solid State:               {solid_state}\n"
			);
			let signals = super::parse_diskutil_signals(&info);
			assert_eq!(conclude(&signals), expected, "{info}");
		}
		assert_eq!(
			conclude(&super::parse_diskutil_signals("")),
			(DiskType::Unknown, Unknown)
		);
	}

	#[cfg(unix)]
	#[test]
	fn a_folder_that_takes_writes_is_not_on_a_read_only_mount() {
		let dir = tempfile::tempdir().unwrap();
		assert!(!super::is_read_only_mount(dir.path()));
		assert!(!super::is_read_only_mount(&dir.path().join("missing")));
		assert!(!super::is_read_only_mount(std::path::Path::new("/nul\0")));
	}

	#[test]
	fn simultaneous_hosts_read_the_same_portable_marker() {
		let volume = tempfile::tempdir().unwrap();
		let barrier = std::sync::Barrier::new(4);
		let ids = std::thread::scope(|scope| {
			let workers: Vec<_> = (0..4)
				.map(|_| {
					scope.spawn(|| {
						barrier.wait();
						super::read_or_create_dotfile_sync(
							volume.path(),
							uuid::Uuid::new_v4(),
							None,
						)
						.unwrap()
					})
				})
				.collect();
			workers
				.into_iter()
				.map(|worker| worker.join().unwrap())
				.collect::<Vec<_>>()
		});
		assert!(ids.iter().all(|id| id == &ids[0]));
	}

	#[test]
	fn portable_marker_keeps_its_identity_at_a_new_mount_path() {
		let host = tempfile::tempdir().unwrap();
		let old_mount = host.path().join("old-mount");
		let new_mount = host.path().join("new-mount");
		std::fs::create_dir(&old_mount).unwrap();
		let first_host = uuid::Uuid::new_v4();
		let new_host = uuid::Uuid::new_v4();
		let id = super::read_or_create_dotfile_sync(&old_mount, first_host, None).unwrap();
		std::fs::rename(&old_mount, &new_mount).unwrap();
		assert_eq!(
			super::read_or_create_dotfile_sync(&new_mount, new_host, None),
			Some(id)
		);
		let marker: crate::domain::volume::WingDriveVolumeId = serde_json::from_reader(
			std::fs::File::open(crate::branding::volume_id_file(&new_mount)).unwrap(),
		)
		.unwrap();
		assert_eq!(marker.device_id, first_host);
	}

	#[test]
	fn damaged_portable_marker_survives_detection() {
		let volume = tempfile::tempdir().unwrap();
		let marker = crate::branding::volume_id_file(volume.path());
		std::fs::write(&marker, b"broken").unwrap();
		assert!(
			super::read_or_create_dotfile_sync(volume.path(), uuid::Uuid::new_v4(), None).is_none()
		);
		assert_eq!(std::fs::read(marker).unwrap(), b"broken");
	}

	use super::*;

	#[test]
	fn test_parse_size_string() {
		assert_eq!(parse_size_string("1024").unwrap(), 1024);
		assert_eq!(parse_size_string("1K").unwrap(), 1024);
		assert_eq!(parse_size_string("1M").unwrap(), 1024 * 1024);
		assert_eq!(parse_size_string("1G").unwrap(), 1024 * 1024 * 1024);
		assert_eq!(
			parse_size_string("1.5G").unwrap(),
			(1.5 * 1024.0 * 1024.0 * 1024.0) as u64
		);
		assert_eq!(parse_size_string("-").unwrap(), 0);
	}

	#[test]
	fn sizes_accept_locale_commas_binary_suffixes_and_reject_garbage() {
		let gib = 1024u64.pow(3);
		// Regression: "1,5G" from a pt_BR df was read as 15G.
		assert_eq!(parse_size_string("1,5G").unwrap(), gib + gib / 2);
		assert_eq!(parse_size_string("0,25T").unwrap(), 1024u64.pow(4) / 4);
		assert_eq!(parse_size_string("1,024K").unwrap(), 1024 * 1024);
		assert_eq!(parse_size_string("1,048,576").unwrap(), 1_048_576);
		assert_eq!(parse_size_string("931Gi").unwrap(), 931 * gib);
		assert_eq!(parse_size_string("2TB").unwrap(), 2 * 1024u64.pow(4));
		assert_eq!(parse_size_string("1P").unwrap(), 1024u64.pow(5));
		assert_eq!(parse_size_string("1E").unwrap(), 1024u64.pow(6));
		assert_eq!(parse_size_string("12B").unwrap(), 12);
		assert_eq!(
			parse_size_string("3Q").unwrap(),
			3,
			"unknown units count bytes"
		);
		assert_eq!(parse_size_string("").unwrap(), 0);
		assert_eq!(parse_size_string("none").unwrap(), 0);
		assert!(parse_size_string("1.2.3G").is_err());
		assert!(parse_size_string("12%").is_err());
	}

	#[test]
	fn a_share_is_recognised_by_its_type_or_by_its_source() {
		for (kind, source) in [
			("nfs", "nas:/export"),
			("nfs4", "nas:/export"),
			("cifs", "//nas/share"),
			("smb3", "//nas/share"),
			("smbfs", "//ana@nas/share"),
			("fuse.sshfs", "ana@nas:/"),
			("fuse.rclone", "remote:photos"),
			("fuse.s3fs", "s3fs"),
			("9p", "hostshare"),
			("virtiofs", "hostshare"),
			// davfs2 mounts with the plain type.
			("fuse", "https://cloud.example.com/dav/"),
			("webdav", "https://cloud.example.com/dav/"),
			("fuse", "curlftpfs#ftp://nas/"),
			("macfuse", "ana@nas:/photos"),
			("fuse.unknown", "nas:/photos"),
		] {
			assert!(is_network_mount(kind, source), "{kind} {source}");
		}
		for (kind, source) in [
			("ext4", "/dev/sda1"),
			("fuseblk", "/dev/sdb1"),
			("btrfs", "/dev/mapper/home"),
			("zfs", "tank/data"),
			("fuse.mergerfs", "/mnt/a:/mnt/b"),
			("fuse.mergerfs", "1:2"),
			("fuse.mergerfs", "disk1/media:disk2/media"),
			("fuse.gocryptfs", "/home/ana/.secret"),
			("fuse.portal", "portal"),
			("overlay", "overlay"),
			("tmpfs", "tmpfs"),
			("apfs", "/dev/disk3s5"),
			("autofs", "map auto_home"),
		] {
			assert!(!is_network_mount(kind, source), "{kind} {source}");
		}
	}

	#[test]
	fn virtual_and_system_filesystems_are_recognised() {
		for fs in [
			"devfs",
			"sysfs",
			"TMPFS",
			"overlay",
			"fuse",
			"cgroup2",
			"squashfs",
			"efivarfs",
			"autofs",
			"nsfs",
			"map auto_home",
			"auto_master",
		] {
			assert!(is_virtual_filesystem(fs), "{fs}");
		}
		for fs in ["ext4", "btrfs", "zfs", "nfs4", "fuse.sshfs"] {
			assert!(!is_virtual_filesystem(fs), "{fs}");
		}
		for fs in ["/dev", "/sys", "/tmp", "/var/tmp"] {
			assert!(is_system_filesystem(fs), "{fs}");
		}
		assert!(!is_system_filesystem("/dev/sda1"));
	}

	#[test]
	fn every_filesystem_name_maps_to_its_type() {
		let cases = [
			("APFS", FileSystem::APFS),
			("zfs", FileSystem::ZFS),
			("ReFS", FileSystem::ReFS),
			("ntfs", FileSystem::NTFS),
			("ext2", FileSystem::Ext4),
			("ext3", FileSystem::Ext4),
			("xfs", FileSystem::Other("XFS".into())),
			("vfat", FileSystem::FAT32),
			("fat32", FileSystem::FAT32),
			("exfat", FileSystem::ExFAT),
			("hfsplus", FileSystem::Other("HFS+".into())),
			("hfs+", FileSystem::Other("HFS+".into())),
			("nfs4", FileSystem::Other("nfs4".into())),
		];
		for (name, expected) in cases {
			assert_eq!(parse_filesystem_type(name), expected, "{name}");
		}
	}

	#[cfg(target_os = "linux")]
	#[test]
	fn nested_app_mounts_are_hidden_and_user_folders_are_not() {
		for path in [
			"/var/lib/docker/overlay2/abc/merged",
			"/run/containerd/io.containerd/x",
			"/var/lib/kubelet/pods/1",
			"/var/lib/snap/core",
			"/home/.snapshots/12/snapshot",
			"/tank/.zfs/snapshot/daily",
			"/mnt/pool/ix-applications",
		] {
			assert!(is_nested_app_mount(Path::new(path)), "{path}");
		}
		for path in ["/home/alice/docker", "/mnt/pool/snapshots", "/media/usb"] {
			assert!(!is_nested_app_mount(Path::new(path)), "{path}");
		}
		for path in [
			"/run/user/1000",
			"/var/cache/pacman",
			"/var/lib/systemd/x",
			"/lost+found",
		] {
			assert!(is_system_mount_point(Path::new(path)), "{path}");
		}
		assert!(!is_system_mount_point(Path::new("/media/usb")));
		// UDisks2 mounts removable drives under /run/media/<user>; they are user data.
		assert!(!is_system_mount_point(Path::new("/run/media/alice/USB")));
		assert!(is_removable_media_mount(Path::new("/run/media/alice/USB")));
		assert!(is_removable_media_mount(Path::new("/media/alice/SD card")));
		assert!(!is_removable_media_mount(Path::new("/run/user/1000")));
		assert!(!is_removable_media_mount(Path::new("/mnt/backup")));
	}

	#[tokio::test]
	async fn async_marker_reader_matches_the_sync_one() {
		let volume = tempfile::tempdir().unwrap();
		let library = Uuid::new_v4();
		let id = read_or_create_dotfile(volume.path(), Uuid::new_v4(), Some(library))
			.await
			.unwrap();
		assert_eq!(
			read_or_create_dotfile_sync(volume.path(), Uuid::new_v4(), None),
			Some(id)
		);
		let marker: WingDriveVolumeId = serde_json::from_reader(
			std::fs::File::open(crate::branding::volume_id_file(volume.path())).unwrap(),
		)
		.unwrap();
		assert_eq!(marker.library_id, library);
		assert!(
			read_or_create_dotfile(&volume.path().join("missing"), Uuid::new_v4(), None)
				.await
				.is_none()
		);
	}

	#[test]
	fn test_filesystem_detection() {
		assert!(is_virtual_filesystem("tmpfs"));
		assert!(is_virtual_filesystem("proc"));
		assert!(!is_virtual_filesystem("ext4"));

		assert!(is_system_filesystem("/"));
		assert!(is_system_filesystem("/proc"));
		assert!(!is_system_filesystem("/home"));
	}

	#[test]
	fn test_parse_filesystem_type() {
		assert!(matches!(parse_filesystem_type("apfs"), FileSystem::APFS));
		assert!(matches!(parse_filesystem_type("btrfs"), FileSystem::Btrfs));
		assert!(matches!(parse_filesystem_type("ext4"), FileSystem::Ext4));
		assert!(matches!(
			parse_filesystem_type("unknown"),
			FileSystem::Other(_)
		));
	}

	#[cfg(target_os = "linux")]
	#[test]
	fn test_should_hide_by_mount_path_linux() {
		// System mounts — always hidden
		assert!(should_hide_by_mount_path(Path::new("/usr")));
		assert!(should_hide_by_mount_path(Path::new("/var")));
		assert!(should_hide_by_mount_path(Path::new("/etc")));
		assert!(should_hide_by_mount_path(Path::new("/boot/grub")));
		assert!(should_hide_by_mount_path(Path::new("/var/log/journal")));
		assert!(should_hide_by_mount_path(Path::new(
			"/var/db/system/netdata"
		)));
		assert!(should_hide_by_mount_path(Path::new("/sys/firmware/efi")));

		// TrueNAS Scale app-managed datasets
		assert!(should_hide_by_mount_path(Path::new("/mnt/.ix-apps")));
		assert!(should_hide_by_mount_path(Path::new("/mnt/.ix-apps/docker")));
		assert!(should_hide_by_mount_path(Path::new(
			"/mnt/pool/ix-applications"
		)));
		assert!(should_hide_by_mount_path(Path::new(
			"/mnt/pool/ix-applications/releases/plex/volumes/ix_volumes/ix-plex_data"
		)));

		// The desktop's own drives — the whole point of a file browser
		assert!(!should_hide_by_mount_path(Path::new("/")));
		assert!(!should_hide_by_mount_path(Path::new("/home")));

		// User data — not hidden
		assert!(!should_hide_by_mount_path(Path::new("/mnt/pool")));
		assert!(!should_hide_by_mount_path(Path::new("/mnt/pool/footage")));
		assert!(!should_hide_by_mount_path(Path::new(
			"/mnt/pool/calvin-nas"
		)));
	}
}
