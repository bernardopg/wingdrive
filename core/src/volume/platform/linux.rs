//! Linux-specific volume detection helpers

use crate::volume::{
	classification::{get_classifier, VolumeDetectionInfo},
	error::{VolumeError, VolumeResult},
	medium::ClassSignal,
	types::{FileSystem, MountType, Volume, VolumeDetectionConfig, VolumeFingerprint},
	utils,
};
use std::path::PathBuf;
use std::process::{Command, Output};
use tokio::task;
use tracing::debug;
use uuid::Uuid;

/// Mount information from /proc/mounts or df output
#[derive(Debug, Clone)]
pub struct MountInfo {
	pub device: String,
	pub mount_point: String,
	pub filesystem_type: String,
	pub total_bytes: u64,
	pub available_bytes: u64,
}

/// Detect Linux volumes using df command
pub async fn detect_volumes(
	device_id: Uuid,
	config: &VolumeDetectionConfig,
) -> VolumeResult<Vec<Volume>> {
	let config = config.clone(); // Clone to move into async block
	task::spawn_blocking(move || {
		// Use df to get mounted filesystems
		// The C locale keeps "1.5G" from turning into the localized "1,5G".
		let output = Command::new("df")
			.args(["-h", "-T"]) // -T shows filesystem type
			.env("LC_ALL", "C")
			.output()
			.map_err(|e| VolumeError::platform(format!("Failed to run df: {}", e)))?;

		parse_df_output(&output, device_id, &config)
	})
	.await
	.map_err(|e| VolumeError::platform(format!("Task join error: {}", e)))?
}

fn parse_df_output(
	output: &Output,
	device_id: Uuid,
	config: &VolumeDetectionConfig,
) -> VolumeResult<Vec<Volume>> {
	// GNU df exits 1 when a disconnected mount fails, even after listing healthy volumes.
	let partial = output.status.code() == Some(1);
	let failure = || VolumeError::platform(format!("df command failed ({})", output.status));
	if !output.status.success() && !partial {
		return Err(failure());
	}
	let mut volumes = Vec::new();
	for line in String::from_utf8_lossy(&output.stdout).lines().skip(1) {
		if let Some(volume) = parse_df_line(line, device_id, config)? {
			volumes.push(volume);
		}
	}
	if partial {
		// An empty scan would make the manager remove every known local volume.
		if volumes.is_empty() {
			return Err(failure());
		}
		debug!(
			count = volumes.len(),
			"Using partial df output after a mount failed"
		);
	}
	Ok(volumes)
}

/// Parse a single df output line into a Volume
fn parse_df_line(
	line: &str,
	device_id: Uuid,
	config: &VolumeDetectionConfig,
) -> VolumeResult<Option<Volume>> {
	let parts: Vec<&str> = line.split_whitespace().collect();
	if parts.len() < 7 {
		return Ok(None);
	}

	let filesystem_device = parts[0];
	let filesystem_type = parts[1];
	let size_str = parts[2];
	let _used_str = parts[3];
	let available_str = parts[4];
	// df separates columns with spaces and does not escape them in mount points, so
	// "/media/alice/My Drive" spans the last columns.
	let mount_point = &parts[6..].join(" ");
	let mount_point = mount_point.as_str();

	// Skip system filesystems unless requested
	if !config.include_system && utils::is_system_filesystem(filesystem_device) {
		return Ok(None);
	}

	// Skip virtual filesystems unless requested
	if !config.include_virtual && utils::is_virtual_filesystem(filesystem_type) {
		return Ok(None);
	}

	let mount_path = PathBuf::from(mount_point);

	let total_bytes = utils::parse_size_string(size_str)?;
	let available_bytes = utils::parse_size_string(available_str)?;

	let name = if mount_point == "/" {
		"Root".to_string()
	} else {
		mount_path
			.file_name()
			.unwrap_or_default()
			.to_string_lossy()
			.to_string()
	};

	let mount_type = determine_mount_type(mount_point, filesystem_device);
	let physical_disk = detect_physical_disk(filesystem_device);
	let file_system = utils::parse_filesystem_type(filesystem_type);
	let volume_type = if mount_type == MountType::System && mount_path.starts_with("/mnt") {
		crate::volume::types::VolumeType::Secondary
	} else {
		classify_volume(&mount_path, &file_system, &name)
	};

	// Determine if volume should be user-visible
	let is_user_visible = should_be_user_visible_linux(&mount_path, filesystem_type);

	// Auto-track eligibility: only user-visible primary/user-data volumes
	let auto_track_eligible = is_user_visible
		&& matches!(
			volume_type,
			crate::volume::types::VolumeType::Primary | crate::volume::types::VolumeType::UserData
		);

	// Generate stable fingerprint based on volume type
	let fingerprint = match volume_type {
		crate::volume::types::VolumeType::External => {
			// Try to read/create dotfile for external volumes
			if let Some(wingdrive_id) =
				utils::read_or_create_dotfile_sync(&mount_path, device_id, None)
			{
				VolumeFingerprint::from_external_volume(wingdrive_id, device_id)
			} else {
				// Fallback to mount_point + device_id for read-only external volumes
				VolumeFingerprint::from_primary_volume(&mount_path, device_id)
			}
		}
		crate::volume::types::VolumeType::Network => {
			// Use filesystem device as backend identifier for network volumes
			VolumeFingerprint::from_network_volume(filesystem_device, &mount_path.to_string_lossy())
		}
		_ => {
			// Primary, UserData, Secondary, System, Virtual, Unknown
			// All use stable mount_point + device_id
			VolumeFingerprint::from_primary_volume(&mount_path, device_id)
		}
	};

	let mut volume = Volume::new(device_id, fingerprint, name.clone(), mount_path);

	volume.mount_type = mount_type;
	volume.volume_type = volume_type;
	volume.set_class_signals(detect_class_signals(filesystem_device, filesystem_type));
	volume.physical_disk = physical_disk;
	volume.file_system = file_system;
	volume.total_capacity = total_bytes;
	volume.available_space = available_bytes;
	volume.is_read_only = utils::is_read_only_mount(&volume.mount_point);
	volume.hardware_id = Some(filesystem_device.to_string());
	volume.is_user_visible = is_user_visible;
	volume.auto_track_eligible = auto_track_eligible;

	Ok(Some(volume))
}

/// Determine whether a Linux volume should be visible to the user in
/// the default UI view.
///
/// We still track hidden volumes internally (fingerprints remain stable,
/// locations can be added via path), but by default the user should only
/// see their own data drives — not OS/system mounts, nested app volumes,
/// or virtual filesystems.
fn should_be_user_visible_linux(mount_point: &std::path::Path, filesystem_type: &str) -> bool {
	if utils::is_virtual_filesystem(filesystem_type) {
		return false;
	}

	if utils::is_system_mount_point(mount_point) {
		debug!("VISIBILITY: Hiding system mount: {}", mount_point.display());
		return false;
	}

	if utils::is_nested_app_mount(mount_point) {
		debug!(
			"VISIBILITY: Hiding nested app mount: {}",
			mount_point.display()
		);
		return false;
	}

	true
}

/// Classify a volume using the platform-specific classifier
fn classify_volume(
	mount_point: &PathBuf,
	file_system: &FileSystem,
	name: &str,
) -> crate::volume::types::VolumeType {
	let classifier = get_classifier();
	let detection_info = VolumeDetectionInfo {
		mount_point: mount_point.clone(),
		file_system: file_system.clone(),
		total_bytes_capacity: 0, // We don't have this info yet in some contexts
		is_removable: None,      // Would need additional detection
		is_network_drive: None,  // Would need additional detection
		device_model: None,      // Would need additional detection
	};

	classifier.classify(&detection_info)
}

/// What the system says about the disk behind a mounted device.
fn detect_class_signals(device: &str, filesystem_type: &str) -> Vec<ClassSignal> {
	if device.starts_with("//") || utils::is_network_filesystem(filesystem_type) {
		return vec![ClassSignal::NetworkMount {
			name: filesystem_type.to_string(),
		}];
	}
	// /dev/mapper/home and /dev/disk/by-uuid/... are links to the device sysfs knows.
	let path = std::fs::canonicalize(device).unwrap_or_else(|_| device.into());
	let name = path
		.strip_prefix("/dev")
		.ok()
		.and_then(|name| name.to_str());
	let mut signals = vec![ClassSignal::FileSystem {
		name: filesystem_type.to_string(),
	}];
	signals.extend(match name {
		Some(name) => class_signals_in(std::path::Path::new("/sys"), name),
		None => vec![ClassSignal::NoMetadata],
	});
	signals
}

fn class_signals_in(sys: &std::path::Path, device_name: &str) -> Vec<ClassSignal> {
	let class_block = sys.join("class/block");
	let single = backing_disk(&class_block, device_name);
	let spans_disks = single.is_none() || spans_btrfs_devices(sys, device_name);
	// The kernel summarizes the disks of an array on the array itself.
	let Some(disk) = single.or_else(|| class_block.join(device_name).canonicalize().ok()) else {
		return vec![ClassSignal::NoMetadata];
	};

	let bus = bus_signal(&disk);
	let rate = rotation_rate(&disk);
	let answer = match rate {
		Some(1) => ClassSignal::SolidState,
		Some(rpm) if rpm > 0x400 => ClassSignal::RotationRate { rpm },
		_ => match attribute(&disk.join("queue/rotational")).as_deref() {
			Some("0") => ClassSignal::NonRotational,
			Some("1") => ClassSignal::Rotational,
			_ => ClassSignal::NoMetadata,
		},
	};
	let silent = rate == Some(0) && answer == ClassSignal::Rotational;
	let bus = bus.or((answer != ClassSignal::NoMetadata).then_some(ClassSignal::UnknownTransport));
	bus.into_iter()
		.chain([answer])
		.chain(silent.then_some(ClassSignal::SilentDisk))
		.chain(spans_disks.then_some(ClassSignal::SpansDisks))
		.collect()
}

/// How a disk is connected, which decides whether its answers are its own.
fn bus_signal(disk: &std::path::Path) -> Option<ClassSignal> {
	let device = disk.file_name()?.to_str()?;
	let is = |prefix: &str| device.starts_with(prefix);
	let on = |bus: &str| sysfs_path_has(disk, bus);

	let hypervisor = virtual_disk_name(disk)
		.or_else(|| on("virtio").then(|| "virtio".into()))
		.or_else(|| is("loop").then(|| "loop".into()));
	if let Some(name) = hypervisor {
		return Some(ClassSignal::VirtualDisk { name });
	}
	let remote = [
		(on("session"), "iSCSI"),
		(is("nbd"), "NBD"),
		(is("rbd"), "RBD"),
		(
			disk.iter().any(|part| part == "nvme-fabrics"),
			"NVMe over Fabrics",
		),
	];
	if let Some((_, name)) = remote.into_iter().find(|(found, _)| *found) {
		return Some(ClassSignal::NetworkDisk { name: name.into() });
	}
	if on("usb") {
		return Some(ClassSignal::UsbBridge);
	}
	let direct = [
		(is("nvme"), "NVMe"),
		(is("mmcblk"), "MMC"),
		(on("ata"), "SATA"),
	];
	if let Some((_, name)) = direct.into_iter().find(|(found, _)| *found) {
		return Some(ClassSignal::Transport { name: name.into() });
	}
	on("host").then(|| ClassSignal::Controller {
		name: "SCSI".into(),
	})
}

/// Rotation speed from the page where a SCSI or SATA disk describes itself: 0 when it reports
/// none, 1 without moving parts, and rpm above 0x400. The kernel does not ask most USB sticks,
/// and older kernels do not show the page.
fn rotation_rate(disk: &std::path::Path) -> Option<u16> {
	match std::fs::read(disk.join("device/vpd_pgb1")).ok()?[..] {
		[_, 0xb1, _, _, high, low, ..] => Some(u16::from_be_bytes([high, low])),
		_ => None,
	}
}

/// Name of the disk that holds a partition: `sda1` -> `sda`, `nvme0n1p2` -> `nvme0n1`.
///
/// Disks whose names end in a digit separate the partition number with `p`. Trimming
/// only the digits turned `nvme0n1p2` into `nvme0n1p`, which has no /sys entry, so every
/// NVMe and SD card volume reported an unknown disk type.
fn parent_block_device(name: &str) -> &str {
	let without_number = name.trim_end_matches(|c: char| c.is_ascii_digit());
	match without_number.strip_suffix('p') {
		Some(disk) if disk.ends_with(|c: char| c.is_ascii_digit()) => disk,
		_ => without_number,
	}
}

/// Digest that names the one physical disk behind a mounted device, or `None` when no single disk
/// can be named.
///
/// Names such as `/dev/sdb1` move between disks, so the digest covers the serial number that the
/// disk reports. It is the same on every computer the disk is plugged into, and peers receive the
/// digest instead of the serial number. A wrong answer here would count one disk as two copies,
/// so everything that hides its hardware stays unknown.
fn detect_physical_disk(device: &str) -> Option<String> {
	// /dev/mapper/home and /dev/disk/by-uuid/... are links to the device sysfs knows.
	let path = std::fs::canonicalize(device).ok()?;
	let name = path.strip_prefix("/dev").ok()?.to_str()?;
	physical_disk_in(std::path::Path::new("/sys"), name)
}

fn physical_disk_in(sys: &std::path::Path, device_name: &str) -> Option<String> {
	if spans_btrfs_devices(sys, device_name) {
		return None;
	}
	let hardware = disk_hardware_id(&backing_disk(&sys.join("class/block"), device_name)?)?;
	let digest = blake3::hash(format!("physical_disk_v1:{hardware}").as_bytes());
	Some(digest.to_hex()[..32].to_string())
}

/// Whether a btrfs filesystem on this device also stores data on other devices. The mount table
/// names only one of them.
fn spans_btrfs_devices(sys: &std::path::Path, device_name: &str) -> bool {
	std::fs::read_dir(sys.join("fs/btrfs"))
		.into_iter()
		.flatten()
		.flatten()
		.map(|filesystem| filesystem.path().join("devices"))
		.filter(|devices| devices.join(device_name).exists())
		.any(|devices| std::fs::read_dir(devices).is_ok_and(|list| list.count() > 1))
}

/// Sysfs directory of the disk that holds a block device, below partitions, LUKS and LVM.
///
/// `None` when the device spans several disks, as RAID does.
fn backing_disk(class_block: &std::path::Path, device_name: &str) -> Option<PathBuf> {
	let mut name = device_name.to_string();
	// A partition in LVM in LUKS on a partition needs four. The limit only stops a malformed tree.
	for _ in 0..16 {
		let entry = class_block.join(&name).canonicalize().ok()?;
		let disk = if entry.join("partition").exists() {
			entry.parent()?.to_path_buf()
		} else {
			entry
		};
		let mut below = std::fs::read_dir(disk.join("slaves"))
			.into_iter()
			.flatten()
			.flatten();
		let Some(first) = below.next() else {
			return Some(disk);
		};
		if below.next().is_some() {
			return None;
		}
		name = first.file_name().to_str()?.to_string();
	}
	None
}

/// Text of a sysfs attribute with its padding collapsed, or `None` when it is empty.
fn attribute(path: &std::path::Path) -> Option<String> {
	let value = String::from_utf8_lossy(&std::fs::read(path).ok()?)
		.replace('\0', " ")
		.split_whitespace()
		.collect::<Vec<_>>()
		.join(" ");
	(!value.is_empty()).then_some(value)
}

/// Name of a disk that a hypervisor emulates.
fn virtual_disk_name(disk: &std::path::Path) -> Option<String> {
	let maker = ["vendor", "model"]
		.iter()
		.filter_map(|name| attribute(&disk.join("device").join(name)))
		.collect::<Vec<_>>()
		.join(" ");
	["QEMU", "VBOX", "VMWARE", "VIRTUAL"]
		.iter()
		.any(|name| maker.to_uppercase().contains(name))
		.then_some(maker)
}

/// Serial number of a disk with the bus that reported it.
fn disk_hardware_id(disk: &std::path::Path) -> Option<String> {
	// Two network block devices, or two virtual disks, can be files on one physical disk.
	if sysfs_path_has(disk, "session") {
		return None;
	}
	let device = |name: &str| attribute(&disk.join("device").join(name));
	if virtual_disk_name(disk).is_some() {
		return None;
	}
	let model = device("model").unwrap_or_default();

	if let Some(cid) = device("cid") {
		return Some(format!("mmc:{cid}"));
	}
	// The namespaces of one NVMe drive have different WWIDs, so the drive is named by its serial.
	if let Some(serial) = device("serial") {
		return Some(format!("nvme:{model}:{serial}"));
	}
	if let Some(wwid) = device("wwid") {
		return Some(format!("scsi:{wwid}"));
	}
	// USB sticks often answer only at the USB level. Above the stick is its hub, whose serial
	// number names no disk.
	let path = disk.canonicalize().ok()?;
	let usb = path.ancestors().find(|p| p.join("idVendor").exists())?;
	let [vendor, product, serial] =
		["idVendor", "idProduct", "serial"].map(|name| attribute(&usb.join(name)));
	Some(format!("usb:{}:{}:{}", vendor?, product?, serial?))
}

// USB hard disks often report removable=0. Their sysfs path still identifies the bus.
fn removable_device(device: &str) -> bool {
	let Some(name) = device
		.strip_prefix("/dev/")
		.filter(|n| !n.contains('/') && !n.is_empty())
	else {
		return false;
	};
	let disk = std::path::Path::new("/sys/class/block").join(parent_block_device(name));
	std::fs::read_to_string(disk.join("removable")).is_ok_and(|v| v.trim() == "1")
		|| sysfs_path_has(&disk, "usb")
}

/// Whether the sysfs entry of a disk resolves to a path with a numbered `kind` device, such as
/// `usb2` for a disk behind a USB controller.
fn sysfs_path_has(disk: &std::path::Path, kind: &str) -> bool {
	disk.canonicalize().is_ok_and(|path| {
		path.iter().any(|p| {
			p.to_str().is_some_and(|s| {
				s.strip_prefix(kind)
					.is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
			})
		})
	})
}

/// Determine mount type based on mount point and device
fn determine_mount_type(mount_point: &str, device: &str) -> MountType {
	if mount_point == "/" || mount_point.starts_with("/boot") {
		MountType::System
	} else if device.starts_with("//") || device.contains("nfs") {
		MountType::Network
	} else if utils::is_removable_media_mount(std::path::Path::new(mount_point))
		|| (mount_point.starts_with("/mnt/") && removable_device(device))
	{
		MountType::External
	} else {
		MountType::System
	}
}

/// Parse /proc/mounts for detailed mount information
pub async fn parse_proc_mounts() -> VolumeResult<Vec<MountInfo>> {
	task::spawn_blocking(|| {
		let contents = std::fs::read_to_string("/proc/mounts")
			.map_err(|e| VolumeError::platform(format!("Failed to read /proc/mounts: {}", e)))?;

		let mut mounts = Vec::new();

		for (device, mount_point, filesystem_type) in parse_mounts_table(&contents) {
			// Get size information using statvfs
			let (total_bytes, available_bytes) = get_filesystem_space(&mount_point)?;

			mounts.push(MountInfo {
				device,
				mount_point,
				filesystem_type,
				total_bytes,
				available_bytes,
			});
		}

		Ok(mounts)
	})
	.await
	.map_err(|e| VolumeError::platform(format!("Task join error: {}", e)))?
}

/// Device, mount point and filesystem type of each non-virtual entry in a mounts table.
fn parse_mounts_table(contents: &str) -> Vec<(String, String, String)> {
	contents
		.lines()
		.filter_map(|line| {
			let mut parts = line.split_whitespace();
			let device = parts.next()?;
			let mount_point = parts.next()?;
			let filesystem_type = parts.next()?;
			if utils::is_virtual_filesystem(filesystem_type) {
				return None;
			}
			Some((
				utils::unescape_mount_field(device),
				utils::unescape_mount_field(mount_point),
				filesystem_type.to_string(),
			))
		})
		.collect()
}

/// Get filesystem space using statvfs
fn get_filesystem_space(mount_point: &str) -> VolumeResult<(u64, u64)> {
	use std::ffi::CString;
	use std::mem;

	let path = CString::new(mount_point)
		.map_err(|e| VolumeError::platform(format!("Invalid path: {}", e)))?;

	unsafe {
		let mut statvfs: libc::statvfs = mem::zeroed();
		if libc::statvfs(path.as_ptr(), &mut statvfs) == 0 {
			let total_bytes = statvfs.f_blocks * statvfs.f_frsize;
			let available_bytes = statvfs.f_bavail * statvfs.f_frsize;
			Ok((total_bytes, available_bytes))
		} else {
			Ok((0, 0))
		}
	}
}

/// Create a Volume from MountInfo
pub fn create_volume_from_mount(mount: MountInfo, device_id: Uuid) -> VolumeResult<Volume> {
	let mount_path = PathBuf::from(&mount.mount_point);
	let file_system = utils::parse_filesystem_type(&mount.filesystem_type);

	let name = if mount.mount_point == "/" {
		"Root".to_string()
	} else {
		mount_path
			.file_name()
			.unwrap_or_default()
			.to_string_lossy()
			.to_string()
	};

	let mount_type = determine_mount_type(&mount.mount_point, &mount.device);
	let physical_disk = detect_physical_disk(&mount.device);
	let volume_type = if mount_type == MountType::System && mount_path.starts_with("/mnt") {
		crate::volume::types::VolumeType::Secondary
	} else {
		classify_volume(&mount_path, &file_system, &name)
	};

	let is_user_visible = should_be_user_visible_linux(&mount_path, &mount.filesystem_type);
	let auto_track_eligible = is_user_visible
		&& matches!(
			volume_type,
			crate::volume::types::VolumeType::Primary | crate::volume::types::VolumeType::UserData
		);

	// Generate stable fingerprint based on volume type
	let fingerprint = match volume_type {
		crate::volume::types::VolumeType::External => {
			// Try to read/create dotfile for external volumes
			if let Some(wingdrive_id) =
				utils::read_or_create_dotfile_sync(&mount_path, device_id, None)
			{
				VolumeFingerprint::from_external_volume(wingdrive_id, device_id)
			} else {
				// Fallback to mount_point + device_id for read-only external volumes
				VolumeFingerprint::from_primary_volume(&mount_path, device_id)
			}
		}
		crate::volume::types::VolumeType::Network => {
			// Use device as backend identifier for network volumes
			VolumeFingerprint::from_network_volume(&mount.device, &mount_path.to_string_lossy())
		}
		_ => {
			// Primary, UserData, Secondary, System, Virtual, Unknown
			// All use stable mount_point + device_id
			VolumeFingerprint::from_primary_volume(&mount_path, device_id)
		}
	};

	let mut volume = Volume::new(device_id, fingerprint, name.clone(), mount_path);

	volume.mount_type = mount_type;
	volume.volume_type = volume_type;
	volume.set_class_signals(detect_class_signals(&mount.device, &mount.filesystem_type));
	volume.physical_disk = physical_disk;
	volume.file_system = file_system;
	volume.total_capacity = mount.total_bytes;
	volume.available_space = mount.available_bytes;
	volume.is_read_only = utils::is_read_only_mount(&volume.mount_point);
	volume.hardware_id = Some(mount.device);
	volume.is_user_visible = is_user_visible;
	volume.auto_track_eligible = auto_track_eligible;

	Ok(volume)
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::volume::{
		medium::{conclude, ClassConfidence},
		types::{DiskType, VolumeType},
	};
	use std::path::Path;

	fn config(include_system: bool, include_virtual: bool) -> VolumeDetectionConfig {
		VolumeDetectionConfig {
			include_system,
			include_virtual,
			..Default::default()
		}
	}

	fn df(line: &str, config: &VolumeDetectionConfig) -> Option<Volume> {
		parse_df_line(line, Uuid::new_v4(), config).unwrap()
	}

	#[test]
	fn disconnected_mount_keeps_healthy_volumes_but_total_failure_is_not_an_empty_scan() {
		use std::os::unix::process::ExitStatusExt;
		let mut output = Output {
			status: std::process::ExitStatus::from_raw(1 << 8),
			stdout: b"Filesystem Type Size Used Avail Use% Mounted on\n/dev/sda1 ext4 40G 10G 30G 25% /\n/dev/sdb1 ext4 10G 1G 9G 10% /mnt/My Data\n".to_vec(),
			stderr: b"df: /tmp/disconnected: Transport endpoint is not connected".to_vec(),
		};
		let id = Uuid::new_v4();
		let read = |output: &Output| parse_df_output(output, id, &config(false, false));
		let found = read(&output).unwrap();
		assert_eq!(found.len(), 2);
		assert_eq!(found[0].mount_point, Path::new("/"));
		assert_eq!(found[1].mount_point, Path::new("/mnt/My Data"));
		output.status = std::process::ExitStatus::from_raw(9);
		assert!(read(&output).is_err());
		output.status = std::process::ExitStatus::from_raw(1 << 8);
		output.stdout = b"header\ntmpfs tmpfs 16G 1G 15G 7% /run/user/1000\n".to_vec();
		assert!(read(&output).is_err());
		output.stdout.clear();
		assert!(read(&output).is_err());
		output.status = std::process::ExitStatus::from_raw(0);
		assert!(read(&output).unwrap().is_empty());
	}

	#[test]
	fn df_lines_become_volumes() {
		let config = config(false, false);
		let gib = 1024u64.pow(3);

		let root = df("/dev/sda2 ext4 916G 500G 370G 58% /", &config).unwrap();
		assert_eq!(root.name, "Root");
		assert_eq!(root.volume_type, VolumeType::Primary);
		assert_eq!(root.mount_type, MountType::System);
		assert_eq!(root.file_system, FileSystem::Ext4);
		assert_eq!(root.total_capacity, 916 * gib);
		assert_eq!(root.available_space, 370 * gib);
		assert_eq!(root.hardware_id.as_deref(), Some("/dev/sda2"));
		assert!(root.is_user_visible);
		assert!(root.auto_track_eligible);

		let home = df("/dev/sda3 btrfs 1.5T 1T 500G 67% /home", &config).unwrap();
		assert_eq!(home.volume_type, VolumeType::UserData);
		assert!(home.auto_track_eligible);

		// Regression: the mount point was cut at its first space.
		let drive = df(
			"/dev/sdb1 exfat 1,8T 1,0T 800G 56% /media/wing-test-missing/My Drive",
			&config,
		)
		.unwrap();
		assert_eq!(
			drive.mount_point,
			PathBuf::from("/media/wing-test-missing/My Drive")
		);
		assert_eq!(drive.name, "My Drive");
		assert_eq!(drive.volume_type, VolumeType::External);
		assert_eq!(drive.mount_type, MountType::External);
		assert_eq!(drive.total_capacity, (1.8 * 1024f64.powi(4)) as u64);
		assert!(!drive.auto_track_eligible);

		let share = df("//nas/share cifs 4T 1T 3T 25% /srv/share", &config).unwrap();
		assert_eq!(share.volume_type, VolumeType::Network);
		assert_eq!(share.mount_type, MountType::Network);
		assert_eq!(
			share.fingerprint,
			VolumeFingerprint::from_network_volume("//nas/share", "/srv/share")
		);

		let layer = df(
			"/dev/sdc1 ext4 10G 1G 9G 10% /var/lib/docker/overlay2/abc/merged",
			&config,
		)
		.unwrap();
		assert!(!layer.is_user_visible);
		assert!(!layer.auto_track_eligible);
	}

	#[test]
	fn df_skips_short_system_and_virtual_lines_unless_asked() {
		let strict = config(false, false);
		assert!(df("Filesystem Type Size Used", &strict).is_none());
		assert!(df("/dev devtmpfs 4G 0 4G 0% /dev", &strict).is_none());
		assert!(df("tmpfs tmpfs 16G 1G 15G 7% /run/user/1000", &strict).is_none());

		let everything = config(true, true);
		let tmp = df("tmpfs tmpfs 16G 1G 15G 7% /run/user/1000", &everything).unwrap();
		assert!(!tmp.is_user_visible);
		assert!(parse_df_line(
			"/dev/x ext4 1.2.3G 1G 1G 1% /x",
			Uuid::new_v4(),
			&everything
		)
		.is_err());
	}

	#[test]
	fn mount_type_follows_mount_point_and_device() {
		let cases = [
			("/", "/dev/sda1", MountType::System),
			("/boot/efi", "/dev/sda1", MountType::System),
			("/srv/share", "//nas/share", MountType::Network),
			("/srv/nfs", "nas:/export/nfs", MountType::Network),
			("/media/usb", "/dev/sdb1", MountType::External),
			("/run/media/ana/USB", "/dev/sdb1", MountType::External),
			("/mnt/disk", "/dev/wing-internal1", MountType::System),
			("/srv/data", "/dev/sdd1", MountType::System),
		];
		for (mount, device, expected) in cases {
			assert_eq!(determine_mount_type(mount, device), expected, "{mount}");
		}
	}

	#[test]
	fn partitions_resolve_to_their_parent_disk() {
		let cases = [
			("sda1", "sda"),
			("sda", "sda"),
			("vdb12", "vdb"),
			("nvme0n1p2", "nvme0n1"),
			("mmcblk0p1", "mmcblk0"),
			("loop9", "loop"),
		];
		for (partition, disk) in cases {
			assert_eq!(parent_block_device(partition), disk, "{partition}");
		}
	}

	/// A sysfs tree with the block devices of several computers.
	struct FakeSys(tempfile::TempDir);

	impl FakeSys {
		fn new() -> Self {
			let sys = Self(tempfile::tempdir().unwrap());
			std::fs::create_dir_all(sys.0.path().join("class/block")).unwrap();
			sys
		}

		fn write(&self, path: &str, contents: &[u8]) {
			let path = self.0.path().join("devices").join(path);
			std::fs::create_dir_all(path.parent().unwrap()).unwrap();
			std::fs::write(path, contents).unwrap();
		}

		/// Add `<bus>/block/<name>` with the attributes that its disk reports.
		fn disk(&self, bus: &str, name: &str, attributes: &[(&str, &str)]) {
			let path = format!("{bus}/block/{name}");
			self.write(&format!("{path}/size"), b"1");
			for (attribute, value) in attributes {
				self.write(&format!("{path}/device/{attribute}"), value.as_bytes());
			}
			self.link(&path, name);
		}

		fn partition(&self, bus: &str, disk: &str, name: &str) {
			let path = format!("{bus}/block/{disk}/{name}");
			self.write(&format!("{path}/partition"), b"1\n");
			self.link(&path, name);
		}

		/// Add a mapper or RAID device on top of other block devices.
		fn stacked(&self, name: &str, below: &[&str]) {
			let path = format!("virtual/block/{name}");
			self.write(&format!("{path}/size"), b"1");
			for device in below {
				self.write(&format!("{path}/slaves/{device}"), b"");
			}
			self.link(&path, name);
		}

		fn btrfs(&self, uuid: &str, devices: &[&str]) {
			for device in devices {
				let path = self.0.path().join("fs/btrfs").join(uuid).join("devices");
				std::fs::create_dir_all(&path).unwrap();
				std::fs::write(path.join(device), "").unwrap();
			}
		}

		fn link(&self, device: &str, name: &str) {
			std::os::unix::fs::symlink(
				self.0.path().join("devices").join(device),
				self.0.path().join("class/block").join(name),
			)
			.unwrap();
		}

		fn id(&self, name: &str) -> Option<String> {
			physical_disk_in(self.0.path(), name)
		}

		fn rotational(&self, bus: &str, name: &str, flag: &str) {
			let path = format!("{bus}/block/{name}/queue/rotational");
			self.write(&path, format!("{flag}\n").as_bytes());
		}

		/// The page where the disk states its rotation speed.
		fn rotation_page(&self, bus: &str, name: &str, rate: u16) {
			let [high, low] = rate.to_be_bytes();
			let path = format!("{bus}/block/{name}/device/vpd_pgb1");
			self.write(&path, &[0, 0xb1, 0, 0x3c, high, low, 0, 0]);
		}

		fn class(&self, name: &str) -> (DiskType, ClassConfidence) {
			conclude(&class_signals_in(self.0.path(), name))
		}
	}

	#[test]
	fn the_class_reads_the_rotational_flag_of_the_disk_that_holds_the_partition() {
		let sys = FakeSys::new();
		for (bus, disk, partition, flag) in [
			("ata1", "sda", "sda1", "1"),
			("nvme0", "nvme0n1", "nvme0n1p2", "0"),
			("mmc0", "mmcblk0", "mmcblk0p1", "x"),
		] {
			sys.disk(bus, disk, &[]);
			sys.partition(bus, disk, partition);
			sys.rotational(bus, disk, flag);
		}
		let hdd = (DiskType::HDD, ClassConfidence::Medium);
		let ssd = (DiskType::SSD, ClassConfidence::High);
		let unknown = (DiskType::Unknown, ClassConfidence::Unknown);
		for (device, expected) in [
			("sda1", &hdd),
			("sda", &hdd),
			// Regression: NVMe partitions looked up "nvme0n1p" and found nothing.
			("nvme0n1p2", &ssd),
			("nvme0n1", &ssd),
			("mmcblk0p1", &unknown),
			("sdz1", &unknown),
		] {
			assert_eq!(&sys.class(device), expected, "{device}");
		}
		assert_eq!(
			class_signals_in(sys.0.path(), "nvme0n1p2"),
			[
				ClassSignal::Transport {
					name: "NVMe".into()
				},
				ClassSignal::NonRotational
			]
		);
		assert_eq!(
			class_signals_in(sys.0.path(), "sdz1"),
			[ClassSignal::NoMetadata]
		);
	}

	#[test]
	fn a_disk_that_hides_its_medium_is_only_classified_by_a_positive_answer() {
		let sys = FakeSys::new();
		for (bus, disk, flag) in [
			("usb2/2-1", "sdb", "1"),
			("usb2/2-2", "sdc", "0"),
			("virtio1", "vda", "1"),
			("virtio2", "vdb", "0"),
			("virtual", "loop3", "1"),
			("ata1", "sda", "1"),
			("pci0/host3/port-3:0", "sdd", "0"),
		] {
			sys.disk(bus, disk, &[]);
			sys.rotational(bus, disk, flag);
		}
		sys.disk(
			"ata2",
			"sde",
			&[("vendor", "ATA"), ("model", "QEMU HARDDISK")],
		);
		sys.rotational("ata2", "sde", "1");

		let unknown = (DiskType::Unknown, ClassConfidence::Unknown);
		for hidden in ["sdb", "vda", "loop3", "sde"] {
			assert_eq!(sys.class(hidden), unknown, "{hidden}");
		}
		assert_eq!(sys.class("sdc"), (DiskType::SSD, ClassConfidence::Medium));
		assert_eq!(sys.class("vdb"), (DiskType::SSD, ClassConfidence::Low));
		assert_eq!(sys.class("sda"), (DiskType::HDD, ClassConfidence::Medium));
		assert_eq!(sys.class("sdd"), (DiskType::SSD, ClassConfidence::Medium));
		assert_eq!(
			class_signals_in(sys.0.path(), "sdb"),
			[ClassSignal::UsbBridge, ClassSignal::Rotational]
		);
		assert_eq!(
			class_signals_in(sys.0.path(), "sde")[0],
			ClassSignal::VirtualDisk {
				name: "ATA QEMU HARDDISK".into()
			}
		);
	}

	#[test]
	fn a_disk_that_states_its_rotation_speed_is_believed_over_the_flag() {
		let sys = FakeSys::new();
		for (bus, disk, rate) in [
			("ata1", "sda", 7200),
			("ata2", "sdb", 0),
			("usb2/2-1", "sdc", 5400),
			("usb2/2-2", "sdd", 1),
			("usb2/2-3", "sde", 0),
		] {
			sys.disk(bus, disk, &[]);
			sys.rotational(bus, disk, "1");
			sys.rotation_page(bus, disk, rate);
		}
		use ClassConfidence::{High, Low, Medium, Unknown};
		assert_eq!(sys.class("sda"), (DiskType::HDD, High));
		assert_eq!(sys.class("sdb"), (DiskType::HDD, Low), "the disk is silent");
		assert_eq!(sys.class("sdc"), (DiskType::HDD, Medium));
		assert_eq!(sys.class("sdd"), (DiskType::SSD, Medium));
		assert_eq!(sys.class("sde"), (DiskType::Unknown, Unknown));
	}

	#[test]
	fn encrypted_and_combined_volumes_take_the_class_of_the_disks_below() {
		let sys = FakeSys::new();
		for (bus, disk, flag) in [("nvme0", "nvme0n1", "0"), ("ata1", "sda", "1")] {
			sys.disk(bus, disk, &[]);
			sys.rotational(bus, disk, flag);
		}
		sys.partition("nvme0", "nvme0n1", "nvme0n1p3");
		sys.stacked("dm-0", &["nvme0n1p3"]);
		sys.stacked("md0", &["nvme0n1", "sda"]);
		sys.rotational("virtual", "md0", "1");
		assert_eq!(sys.class("dm-0"), (DiskType::SSD, ClassConfidence::High));
		assert_eq!(sys.class("md0"), (DiskType::HDD, ClassConfidence::Low));

		sys.btrfs("pool", &["nvme0n1p3", "sda"]);
		assert_eq!(
			sys.class("nvme0n1p3"),
			(DiskType::SSD, ClassConfidence::Low),
			"the filesystem also uses sda"
		);
	}

	#[test]
	fn a_disk_in_another_computer_has_no_class() {
		for (device, filesystem) in [
			("//nas/share", "cifs"),
			("nas:/export", "nfs4"),
			("ana@nas:/", "fuse.sshfs"),
		] {
			let signals = detect_class_signals(device, filesystem);
			assert_eq!(
				signals,
				[ClassSignal::NetworkMount {
					name: filesystem.into()
				}]
			);
			assert_eq!(conclude(&signals).0, DiskType::Unknown);
		}

		let sys = FakeSys::new();
		for (bus, disk) in [
			("platform/host3/session1/target3", "sdb"),
			("virtual", "nbd0"),
			("virtual/nvme-fabrics/ctl/nvme1", "nvme1n1"),
		] {
			sys.disk(bus, disk, &[]);
			sys.rotational(bus, disk, "0");
			assert_eq!(sys.class(disk).0, DiskType::Unknown, "{disk}");
		}

		// Neither a device of this computer nor a server.
		assert_eq!(
			detect_class_signals("tank/data", "zfs"),
			[
				ClassSignal::FileSystem { name: "zfs".into() },
				ClassSignal::NoMetadata
			]
		);
	}

	#[test]
	fn partitions_and_the_layers_above_them_share_the_disk_that_holds_them() {
		let sys = FakeSys::new();
		sys.disk("ata1", "sda", &[("wwid", "naa.5000c500a1b2c3d4\n")]);
		sys.partition("ata1", "sda", "sda1");
		sys.partition("ata1", "sda", "sda2");
		sys.disk("ata2", "sdb", &[("wwid", "naa.5000c500ffffffff\n")]);
		sys.partition("ata2", "sdb", "sdb1");
		sys.stacked("dm-0", &["sda2"]);
		sys.stacked("dm-1", &["dm-0"]);
		sys.stacked("md0", &["sda1", "sdb1"]);

		let disk = sys.id("sda1").expect("a disk with a WWID has a name");
		assert_eq!(disk.len(), 32);
		assert!(!disk.contains("5000c500"), "the serial number stays here");
		for name in ["sda", "sda2", "dm-0", "dm-1"] {
			assert_eq!(sys.id(name).as_ref(), Some(&disk), "{name}");
		}
		assert!(sys.id("sdb1").is_some_and(|other| other != disk));
		assert_eq!(sys.id("md0"), None, "RAID spans two disks");
		assert_eq!(sys.id("sdz1"), None);

		sys.btrfs("one", &["sda1"]);
		assert_eq!(sys.id("sda1").as_ref(), Some(&disk));
		sys.btrfs("two", &["sda2", "sdb1"]);
		assert_eq!(sys.id("sda2"), None, "the filesystem also uses sdb1");
		assert_eq!(sys.id("sdb1"), None);
	}

	#[test]
	fn a_disk_keeps_its_name_when_the_kernel_calls_it_something_else() {
		let (home, office) = (FakeSys::new(), FakeSys::new());
		home.disk("ata1", "sdb", &[("wwid", "naa.5000c500a1b2c3d4")]);
		office.disk("ata7", "sde", &[("wwid", "naa.5000c500a1b2c3d4")]);
		assert!(home.id("sdb").is_some());
		assert_eq!(home.id("sdb"), office.id("sde"));

		// Two namespaces of one NVMe drive, and the same drive with multipath enabled.
		let nvme = |wwid| [("model", "Fast 1TB  "), ("serial", "S4X1 "), ("wwid", wwid)];
		home.disk("nvme0", "nvme0n1", &nvme("eui.01"));
		home.disk("nvme0", "nvme0n2", &nvme("eui.02"));
		office.disk("virtual/nvme-subsys0", "nvme0n1", &nvme("eui.01"));
		assert!(home.id("nvme0n1").is_some());
		assert_eq!(home.id("nvme0n1"), home.id("nvme0n2"));
		assert_eq!(home.id("nvme0n1"), office.id("nvme0n1"));

		// Two cards of one model report the same serial length but never the same CID.
		home.disk("mmc0", "mmcblk0", &[("cid", "03534453"), ("serial", "0x1")]);
		home.disk("mmc1", "mmcblk1", &[("cid", "03534454"), ("serial", "0x1")]);
		assert!(home.id("mmcblk0").is_some());
		assert_ne!(home.id("mmcblk0"), home.id("mmcblk1"));
	}

	#[test]
	fn a_usb_stick_without_a_wwid_is_named_by_its_own_serial_number() {
		let sys = FakeSys::new();
		for (attribute, value) in [("idVendor", "1d6b"), ("idProduct", "3"), ("serial", "hub")] {
			sys.write(&format!("usb2/{attribute}"), value.as_bytes());
		}
		for (port, name, serial) in [("2-1", "sdb", Some("4C53")), ("2-2", "sdc", None)] {
			let stick = format!("usb2/{port}");
			sys.write(&format!("{stick}/idVendor"), b"0781");
			sys.write(&format!("{stick}/idProduct"), b"5567");
			if let Some(serial) = serial {
				sys.write(&format!("{stick}/serial"), serial.as_bytes());
			}
			sys.disk(&stick, name, &[("model", "Cruzer Blade")]);
		}
		assert!(sys.id("sdb").is_some());
		assert_eq!(sys.id("sdc"), None, "the hub's serial number is not a disk");
	}

	#[test]
	fn a_device_that_hides_its_hardware_has_no_physical_disk() {
		let sys = FakeSys::new();
		sys.disk("virtio1", "vda", &[("vendor", "0x1af4")]);
		sys.disk("virtual", "loop3", &[]);
		sys.disk(
			"ata1",
			"sda",
			&[("model", "QEMU HARDDISK"), ("wwid", "t10.ATA QEMU QM00001")],
		);
		sys.disk(
			"nvme0",
			"nvme0n1",
			&[
				("model", "VMware Virtual NVMe Disk"),
				("serial", "VMWare_1"),
			],
		);
		sys.disk(
			"platform/host3/session1/target3",
			"sdb",
			&[("wwid", "naa.6001405")],
		);
		for name in ["vda", "loop3", "sda", "nvme0n1", "sdb"] {
			assert_eq!(sys.id(name), None, "{name}");
		}
		for device in ["tmpfs", "//nas/share", "/dev/wing-test-none1", "/etc"] {
			assert_eq!(detect_physical_disk(device), None, "{device}");
		}
	}

	#[test]
	fn mounts_table_skips_virtual_entries_and_unescapes_paths() {
		let table = "proc /proc proc rw,nosuid 0 0
sysfs /sys sysfs rw 0 0
/dev/nvme0n1p2 / ext4 rw,relatime 0 0
/dev/sdb1 /media/alice/My\\040Drive exfat rw 0 0
tmpfs /tmp tmpfs rw 0 0
short line
";
		let mounts = parse_mounts_table(table);
		assert_eq!(
			mounts,
			vec![
				("/dev/nvme0n1p2".into(), "/".into(), "ext4".into()),
				(
					"/dev/sdb1".into(),
					"/media/alice/My Drive".into(),
					"exfat".into()
				),
			]
		);
	}

	#[test]
	fn mount_fields_decode_octal_escapes_only() {
		let cases = [
			("plain", "plain"),
			("My\\040Drive", "My Drive"),
			("tab\\011here", "tab\there"),
			("back\\134slash", "back\\slash"),
			("café\\040bar", "café bar"),
			("bad\\9x", "bad\\9x"),
			("short\\04", "short\\04"),
			("big\\777", "big\\777"),
		];
		for (field, expected) in cases {
			assert_eq!(utils::unescape_mount_field(field), expected, "{field}");
		}
	}

	#[test]
	fn mount_info_becomes_a_volume() {
		let device_id = Uuid::new_v4();
		let home = create_volume_from_mount(
			MountInfo {
				device: "/dev/sda3".into(),
				mount_point: "/home".into(),
				filesystem_type: "ext4".into(),
				total_bytes: 100,
				available_bytes: 40,
			},
			device_id,
		)
		.unwrap();
		assert_eq!(home.name, "home");
		assert_eq!(home.volume_type, VolumeType::UserData);
		assert_eq!(home.total_capacity, 100);
		assert_eq!(home.available_space, 40);
		assert!(home.auto_track_eligible);
		assert_eq!(
			home.fingerprint,
			VolumeFingerprint::from_primary_volume(Path::new("/home"), device_id)
		);

		let root = create_volume_from_mount(
			MountInfo {
				device: "/dev/sda2".into(),
				mount_point: "/".into(),
				filesystem_type: "btrfs".into(),
				total_bytes: 1,
				available_bytes: 1,
			},
			device_id,
		)
		.unwrap();
		assert_eq!(root.name, "Root");
		assert_eq!(root.file_system, FileSystem::Btrfs);

		let share = create_volume_from_mount(
			MountInfo {
				device: "//nas/share".into(),
				mount_point: "/srv/share".into(),
				filesystem_type: "cifs".into(),
				total_bytes: 1,
				available_bytes: 1,
			},
			device_id,
		)
		.unwrap();
		assert_eq!(share.volume_type, VolumeType::Network);
		assert_eq!(share.mount_type, MountType::Network);

		let usb = create_volume_from_mount(
			MountInfo {
				device: "/dev/sdb1".into(),
				mount_point: "/media/wing-test-missing/usb".into(),
				filesystem_type: "vfat".into(),
				total_bytes: 1,
				available_bytes: 1,
			},
			device_id,
		)
		.unwrap();
		assert_eq!(usb.volume_type, VolumeType::External);
		assert_eq!(
			usb.fingerprint,
			VolumeFingerprint::from_primary_volume(
				Path::new("/media/wing-test-missing/usb"),
				device_id
			),
			"a read-only external drive falls back to its mount point"
		);
	}

	#[tokio::test]
	async fn host_mounts_and_df_are_read() {
		// A container root is an overlay, which both readers skip, so only check they run.
		let mounts = parse_proc_mounts().await.unwrap();
		assert!(mounts
			.iter()
			.all(|m| !utils::is_virtual_filesystem(&m.filesystem_type)));
		let (total, _) = get_filesystem_space("/").unwrap();
		assert!(total > 0);
		assert_eq!(get_filesystem_space("/wing-test-missing").unwrap(), (0, 0));
		assert!(get_filesystem_space("bad\0path").is_err());

		let volumes = detect_volumes(Uuid::new_v4(), &config(true, false))
			.await
			.unwrap();
		assert!(volumes
			.iter()
			.all(|v| !utils::is_virtual_filesystem(&v.file_system.to_string())));
	}
}
