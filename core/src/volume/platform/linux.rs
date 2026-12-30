//! Linux-specific volume detection helpers

use crate::volume::{
	classification::{get_classifier, VolumeDetectionInfo},
	error::{VolumeError, VolumeResult},
	medium::ClassSignal,
	mounts::MountTable,
	physical_disk::{self, DiskAnswers, UsbAnswers},
	types::{
		FormerIdentity, MountType, Volume, VolumeDetectionConfig, VolumeFingerprint, VolumeType,
	},
	utils,
};
use std::path::{Path, PathBuf};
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

		let mounts = MountTable::read().unwrap_or_default();
		parse_df_output(&output, device_id, &config, &mounts)
	})
	.await
	.map_err(|e| VolumeError::platform(format!("Task join error: {}", e)))?
}

fn parse_df_output(
	output: &Output,
	device_id: Uuid,
	config: &VolumeDetectionConfig,
	mounts: &MountTable,
) -> VolumeResult<Vec<Volume>> {
	// GNU df exits 1 when a disconnected mount fails, even after listing healthy volumes.
	let partial = output.status.code() == Some(1);
	let failure = || VolumeError::platform(format!("df command failed ({})", output.status));
	if !output.status.success() && !partial {
		return Err(failure());
	}
	let mut volumes = Vec::new();
	for line in String::from_utf8_lossy(&output.stdout).lines().skip(1) {
		if let Some(volume) = parse_df_line(line, device_id, config, mounts)? {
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
	mounts: &MountTable,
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
	let mount_point = parts[6..].join(" ");

	// Skip system filesystems unless requested
	if !config.include_system && utils::is_system_filesystem(filesystem_device) {
		return Ok(None);
	}

	// Skip virtual filesystems unless requested. WebDAV has the type of a virtual one.
	if !config.include_virtual
		&& utils::is_virtual_filesystem(filesystem_type)
		&& !utils::is_network_mount(filesystem_type, filesystem_device)
	{
		return Ok(None);
	}

	let mount = MountInfo {
		device: filesystem_device.to_string(),
		mount_point,
		filesystem_type: filesystem_type.to_string(),
		total_bytes: utils::parse_size_string(size_str)?,
		available_bytes: utils::parse_size_string(available_str)?,
	};
	Ok(Some(volume_of(mount, device_id, mounts)))
}

/// The volume that is mounted here.
fn volume_of(mount: MountInfo, device_id: Uuid, mounts: &MountTable) -> Volume {
	let mount_path = PathBuf::from(&mount.mount_point);
	let name = if mount.mount_point == "/" {
		"Root".to_string()
	} else {
		mount_path
			.file_name()
			.unwrap_or_default()
			.to_string_lossy()
			.to_string()
	};

	let is_network = utils::is_network_mount(&mount.filesystem_type, &mount.device);
	let mount_type = determine_mount_type(&mount.mount_point, &mount.device, is_network);
	let volume_type = if mount_type == MountType::System && mount_path.starts_with("/mnt") {
		VolumeType::Secondary
	} else {
		classify_volume(&mount_path, &mount.filesystem_type, is_network)
	};
	let is_user_visible = should_be_user_visible_linux(&mount_path, &mount.filesystem_type)
		|| (is_network && !utils::should_hide_by_mount_path(&mount_path));
	// Auto-track eligibility: only user-visible primary/user-data volumes
	let auto_track_eligible =
		is_user_visible && matches!(volume_type, VolumeType::Primary | VolumeType::UserData);

	let mounted = mounts.at(&mount_path);
	let filesystem = mounted.and_then(|mounted| mounts.filesystem_id(mounted));
	let (fingerprint, former) = identify(
		volume_type,
		&mount.device,
		&mount_path,
		filesystem.as_deref(),
		device_id,
		|| utils::read_or_create_dotfile_sync(&mount_path, device_id, None),
	);

	let mut volume = Volume::new(device_id, fingerprint, name, mount_path);
	volume.mount_points = mounted
		.into_iter()
		.flat_map(|mounted| mounts.aliases(mounted))
		.map(|alias| alias.point.clone())
		.collect();
	volume.mount_type = mount_type;
	volume.volume_type = volume_type;
	volume.set_class_signals(detect_class_signals(&mount.device, &mount.filesystem_type));
	let disks = device_name(&mount.device).map(|name| {
		let sys = Path::new("/sys");
		(physical_disk_in(sys, &name), former_disk_in(sys, &name))
	});
	let (physical_disk, former_disk) = disks.unwrap_or_default();
	volume.physical_disk = physical_disk;
	volume.former = FormerIdentity {
		fingerprints: former,
		disk: former_disk,
	};
	volume.file_system = utils::parse_filesystem_type(&mount.filesystem_type);
	volume.total_capacity = mount.total_bytes;
	volume.available_space = mount.available_bytes;
	volume.is_read_only = utils::is_read_only_mount(&volume.mount_point);
	volume.hardware_id = Some(mount.device);
	volume.is_user_visible = is_user_visible;
	volume.auto_track_eligible = auto_track_eligible;
	volume
}

/// The fingerprint of a volume, and the ones that an earlier version could have given it.
///
/// A mount point is a place. Another internal disk mounted there used to become the volume of the
/// first one, and took its row, its locations and its index. The filesystem on the disk has a name
/// of its own, see [`MountTable::filesystem_id`], so the mount point counts only where nothing
/// better is known, and for the root folder.
fn identify(
	volume_type: VolumeType,
	device: &str,
	mount_point: &Path,
	filesystem: Option<&str>,
	device_id: Uuid,
	read_marker: impl FnOnce() -> Option<Uuid>,
) -> (VolumeFingerprint, Vec<VolumeFingerprint>) {
	let by_place = VolumeFingerprint::from_primary_volume(mount_point, device_id);
	let by_filesystem = filesystem.map(|id| VolumeFingerprint::from_filesystem(id, device_id));
	match volume_type {
		VolumeType::Network => {
			let share =
				VolumeFingerprint::from_network_volume(device, &mount_point.to_string_lossy());
			(share, Vec::new())
		}
		VolumeType::External => match (read_marker(), by_filesystem) {
			(Some(id), known) => (
				VolumeFingerprint::from_external_volume(id, device_id),
				known.into_iter().chain([by_place]).collect(),
			),
			// The disk takes no files, so nothing on it says who it is.
			(None, Some(known)) => (known, vec![by_place]),
			(None, None) => (by_place, Vec::new()),
		},
		_ => match by_filesystem {
			Some(known) => (known, vec![by_place]),
			None => (by_place, Vec::new()),
		},
	}
}

/// Determine whether a Linux volume should be visible to the user in
/// the default UI view.
///
/// We still track hidden volumes internally (fingerprints remain stable,
/// locations can be added via path), but by default the user should only
/// see their own data drives — not OS/system mounts, nested app volumes,
/// or virtual filesystems.
fn should_be_user_visible_linux(mount_point: &Path, filesystem_type: &str) -> bool {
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
fn classify_volume(mount_point: &Path, filesystem_type: &str, is_network: bool) -> VolumeType {
	get_classifier().classify(&VolumeDetectionInfo {
		mount_point: mount_point.to_path_buf(),
		file_system: utils::parse_filesystem_type(filesystem_type),
		total_bytes_capacity: 0, // We don't have this info yet in some contexts
		is_removable: None,      // Would need additional detection
		is_network_drive: Some(is_network),
		device_model: None, // Would need additional detection
	})
}

/// Name that sysfs has for a mounted device. /dev/mapper/home and /dev/disk/by-uuid/... are links
/// to it.
fn device_name(device: &str) -> Option<String> {
	let path = std::fs::canonicalize(device).unwrap_or_else(|_| device.into());
	let name = path.strip_prefix("/dev").ok()?.to_str()?;
	(!name.is_empty()).then(|| name.to_string())
}

/// What the system says about the disk behind a mounted device.
fn detect_class_signals(device: &str, filesystem_type: &str) -> Vec<ClassSignal> {
	if utils::is_network_mount(filesystem_type, device) {
		return vec![ClassSignal::NetworkMount {
			name: filesystem_type.to_string(),
		}];
	}
	let mut signals = vec![ClassSignal::FileSystem {
		name: filesystem_type.to_string(),
	}];
	signals.extend(match device_name(device) {
		Some(name) => class_signals_in(Path::new("/sys"), &name),
		None => vec![ClassSignal::NoMetadata],
	});
	signals
}

/// What the system says about the disk that it started from: the same signals, in the same order,
/// that its volume gets.
pub fn boot_disk_signals() -> Vec<ClassSignal> {
	let mounts = MountTable::read().unwrap_or_default();
	match mounts.at(Path::new("/")) {
		Some(root) => detect_class_signals(&root.source, &root.file_system),
		None => vec![ClassSignal::NoMetadata],
	}
}

fn class_signals_in(sys: &Path, device_name: &str) -> Vec<ClassSignal> {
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
fn bus_signal(disk: &Path) -> Option<ClassSignal> {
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
fn rotation_rate(disk: &Path) -> Option<u16> {
	match std::fs::read(disk.join("device/vpd_pgb1")).ok()?[..] {
		[_, 0xb1, _, _, high, low, ..] => Some(u16::from_be_bytes([high, low])),
		_ => None,
	}
}

/// Name of the physical disks behind a block device, see [`physical_disk::identity`].
///
/// Names such as `/dev/sdb1` move between disks, so the name comes from what the disk itself says.
fn physical_disk_in(sys: &Path, device_name: &str) -> Option<String> {
	let disks = backing_disks(sys, device_name)?;
	let answers: Vec<_> = disks.iter().map(|disk| disk_answers(disk)).collect();
	physical_disk::identity(&answers)
}

/// The disks below partitions, LUKS, LVM and RAID, and the other devices of a btrfs filesystem.
fn backing_disks(sys: &Path, device_name: &str) -> Option<Vec<PathBuf>> {
	let class_block = sys.join("class/block");
	let mut waiting = btrfs_devices(sys, device_name);
	waiting.push(device_name.to_string());
	let mut disks = Vec::new();
	// A partition in LVM in LUKS on a partition needs four steps, for each disk of an array. The
	// limit only stops a malformed tree.
	for _ in 0..1024 {
		let Some(name) = waiting.pop() else {
			disks.sort();
			disks.dedup();
			return Some(disks);
		};
		let (disk, below) = layer(&class_block, &name)?;
		match below.is_empty() {
			true => disks.push(disk),
			false => waiting.extend(below),
		}
	}
	None
}

/// The disk of a block device, without its partition, and the devices that it is made of.
fn layer(class_block: &Path, device_name: &str) -> Option<(PathBuf, Vec<String>)> {
	let entry = class_block.join(device_name).canonicalize().ok()?;
	let disk = match entry.join("partition").exists() {
		true => entry.parent()?.to_path_buf(),
		false => entry,
	};
	let below = std::fs::read_dir(disk.join("slaves"))
		.into_iter()
		.flatten()
		.flatten()
		.map(|device| device.file_name().into_string().ok())
		.collect::<Option<_>>()?;
	Some((disk, below))
}

/// Every device of the btrfs filesystem on this one, or none for another filesystem. The mount
/// table names only one of them.
fn btrfs_devices(sys: &Path, device_name: &str) -> Vec<String> {
	std::fs::read_dir(sys.join("fs/btrfs"))
		.into_iter()
		.flatten()
		.flatten()
		.map(|filesystem| filesystem.path().join("devices"))
		.filter(|devices| devices.join(device_name).exists())
		.filter_map(|devices| std::fs::read_dir(devices).ok())
		.flat_map(|devices| devices.flatten())
		.filter_map(|device| device.file_name().into_string().ok())
		.collect()
}

/// Whether a btrfs filesystem on this device also stores data on other devices.
fn spans_btrfs_devices(sys: &Path, device_name: &str) -> bool {
	btrfs_devices(sys, device_name).len() > 1
}

/// Sysfs directory of the disk that holds a block device, below partitions, LUKS and LVM.
///
/// `None` when the device spans several disks, as RAID does.
fn backing_disk(class_block: &Path, device_name: &str) -> Option<PathBuf> {
	let mut name = device_name.to_string();
	for _ in 0..16 {
		let (disk, mut below) = layer(class_block, &name)?;
		match (below.pop(), below.is_empty()) {
			(None, _) => return Some(disk),
			(Some(next), true) => name = next,
			(Some(_), false) => return None,
		}
	}
	None
}

/// Text of a sysfs attribute with its padding collapsed, or `None` when it is empty.
fn attribute(path: &Path) -> Option<String> {
	let value = String::from_utf8_lossy(&std::fs::read(path).ok()?)
		.replace('\0', " ")
		.split_whitespace()
		.collect::<Vec<_>>()
		.join(" ");
	(!value.is_empty()).then_some(value)
}

/// Name of a disk that a hypervisor emulates.
fn virtual_disk_name(disk: &Path) -> Option<String> {
	Some(disk_model(disk)).filter(|model| physical_disk::is_emulated(model))
}

/// Vendor and model of a disk.
fn disk_model(disk: &Path) -> String {
	["vendor", "model"]
		.iter()
		.filter_map(|name| attribute(&disk.join("device").join(name)))
		.collect::<Vec<_>>()
		.join(" ")
}

/// What sysfs says about one whole disk.
fn disk_answers(disk: &Path) -> DiskAnswers {
	let device = |name: &str| attribute(&disk.join("device").join(name));
	DiskAnswers {
		// Two network block devices, or two virtual disks, can be files on one physical disk.
		hidden: matches!(
			bus_signal(disk),
			Some(ClassSignal::VirtualDisk { .. } | ClassSignal::NetworkDisk { .. })
		),
		model: disk_model(disk),
		// NVMe has the identifier on the namespace and the serial number on the drive.
		wwn: device("wwid").or_else(|| attribute(&disk.join("wwid"))),
		serial: device("serial").or_else(|| unit_serial_number(disk)),
		card: device("cid"),
		usb: usb_answers(disk),
	}
}

/// Serial number from the page where a SCSI or SATA disk states it.
fn unit_serial_number(disk: &Path) -> Option<String> {
	match std::fs::read(disk.join("device/vpd_pg80")).ok()?[..] {
		[_, 0x80, high, low, ref text @ ..] => {
			let length = usize::from(u16::from_be_bytes([high, low]));
			let text = text.get(..length).unwrap_or(text);
			Some(String::from_utf8_lossy(text).trim().to_string())
		}
		_ => None,
	}
}

/// The USB device that a disk is behind. Above it is its hub, whose serial number names no disk.
fn usb_answers(disk: &Path) -> Option<UsbAnswers> {
	let path = disk.canonicalize().ok()?;
	let usb = path.ancestors().find(|p| p.join("idVendor").exists())?;
	let number = |name: &str| {
		let text = attribute(&usb.join(name))?;
		u16::from_str_radix(&text, 16).ok()
	};
	Some(UsbAnswers {
		vendor: number("idVendor")?,
		product: number("idProduct")?,
		serial: attribute(&usb.join("serial")),
	})
}

/// The digest by which 3.20.0 and older knew the disk of a device. It only finds the volumes of
/// such a library again, see [`physical_disk::retire`].
fn former_disk_in(sys: &Path, device_name: &str) -> Option<String> {
	if spans_btrfs_devices(sys, device_name) {
		return None;
	}
	let hardware = former_hardware_id(&backing_disk(&sys.join("class/block"), device_name)?)?;
	let digest = blake3::hash(format!("physical_disk_v1:{hardware}").as_bytes());
	Some(digest.to_hex()[..32].to_string())
}

fn former_hardware_id(disk: &Path) -> Option<String> {
	if sysfs_path_has(disk, "session") || virtual_disk_name(disk).is_some() {
		return None;
	}
	let device = |name: &str| attribute(&disk.join("device").join(name));
	if let Some(cid) = device("cid") {
		return Some(format!("mmc:{cid}"));
	}
	if let Some(serial) = device("serial") {
		let model = device("model").unwrap_or_default();
		return Some(format!("nvme:{model}:{serial}"));
	}
	if let Some(wwid) = device("wwid") {
		return Some(format!("scsi:{wwid}"));
	}
	let path = disk.canonicalize().ok()?;
	let usb = path.ancestors().find(|p| p.join("idVendor").exists())?;
	let [vendor, product, serial] =
		["idVendor", "idProduct", "serial"].map(|name| attribute(&usb.join(name)));
	Some(format!("usb:{}:{}:{}", vendor?, product?, serial?))
}

/// Whether the disk of a device can be taken out, which the name of the device does not say:
/// `mmcblk0` and `nvme0n1` are whole disks that end in a digit.
///
/// USB hard disks often report removable=0, and so does the slot of an SD card.
fn is_removable_device(sys: &Path, device_name: &str) -> bool {
	backing_disk(&sys.join("class/block"), device_name).is_some_and(|disk| {
		attribute(&disk.join("removable")).as_deref() == Some("1")
			|| attribute(&disk.join("device/type")).as_deref() == Some("SD")
			|| sysfs_path_has(&disk, "usb")
	})
}

/// Whether the sysfs entry of a disk resolves to a path with a numbered `kind` device, such as
/// `usb2` for a disk behind a USB controller.
fn sysfs_path_has(disk: &Path, kind: &str) -> bool {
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
fn determine_mount_type(mount_point: &str, device: &str, is_network: bool) -> MountType {
	let is_removable =
		|| device_name(device).is_some_and(|name| is_removable_device(Path::new("/sys"), &name));
	// A share is one wherever it is mounted, so its path says nothing.
	if is_network {
		MountType::Network
	} else if mount_point == "/" || mount_point.starts_with("/boot") {
		MountType::System
	} else if utils::is_removable_media_mount(Path::new(mount_point))
		|| (mount_point.starts_with("/mnt/") && is_removable())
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
	let mounts = MountTable::read().unwrap_or_default();
	Ok(volume_of(mount, device_id, &mounts))
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::volume::{
		medium::{conclude, ClassConfidence},
		physical_disk::share_a_disk,
		types::{DiskType, FileSystem},
		udev,
	};

	fn config(include_system: bool, include_virtual: bool) -> VolumeDetectionConfig {
		VolumeDetectionConfig {
			include_system,
			include_virtual,
			..Default::default()
		}
	}

	fn df(line: &str, config: &VolumeDetectionConfig) -> Option<Volume> {
		parse_df_line(line, Uuid::new_v4(), config, &MountTable::default()).unwrap()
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
		let mounts = MountTable::default();
		let read = |output: &Output| parse_df_output(output, id, &config(false, false), &mounts);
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
			&everything,
			&MountTable::default()
		)
		.is_err());
	}

	#[test]
	fn mount_type_follows_mount_point_and_device() {
		let cases = [
			("/", "/dev/sda1", false, MountType::System),
			("/boot/efi", "/dev/sda1", false, MountType::System),
			("/srv/share", "//nas/share", true, MountType::Network),
			("/mnt/nfs", "nas:/export", true, MountType::Network),
			("/media/usb", "/dev/sdb1", false, MountType::External),
			(
				"/run/media/ana/USB",
				"/dev/sdb1",
				false,
				MountType::External,
			),
			("/mnt/disk", "/dev/wing-internal1", false, MountType::System),
			("/srv/data", "/dev/sdd1", false, MountType::System),
		];
		for (mount, device, is_network, expected) in cases {
			assert_eq!(
				determine_mount_type(mount, device, is_network),
				expected,
				"{mount}"
			);
		}
	}

	#[test]
	fn a_share_is_a_network_volume_at_every_mount_point_and_gets_no_file() {
		let config = config(false, false);
		for (source, kind) in [
			("//nas/share", "cifs"),
			("//nas/share", "smb3"),
			("nas:/export", "nfs"),
			("nas:/export", "nfs4"),
			("ana@nas:/", "fuse.sshfs"),
			("hostshare", "9p"),
			("https://cloud.example.com/dav/", "fuse"),
		] {
			// A folder that takes files stands for the server.
			let server = tempfile::tempdir().unwrap();
			for place in [
				"/mnt/nas",
				"/media/nas",
				"/run/media/ana/nas",
				"/home",
				"/srv/nas",
			] {
				let share = df(&format!("{source} {kind} 4T 1T 3T 25% {place}"), &config);
				let share = share.unwrap_or_else(|| panic!("{kind} at {place} is missing"));
				assert_eq!(share.volume_type, VolumeType::Network, "{kind} at {place}");
				assert_eq!(share.mount_type, MountType::Network, "{kind} at {place}");
				assert_eq!(
					share.fingerprint,
					VolumeFingerprint::from_network_volume(source, place)
				);
				assert_eq!(share.disk_type, DiskType::Unknown);
				assert_eq!(share.physical_disk, None);
				assert!(share.is_user_visible && !share.auto_track_eligible);
			}
			let place = server.path().to_str().unwrap();
			df(&format!("{source} {kind} 4T 1T 3T 25% {place}"), &config).unwrap();
			assert_eq!(std::fs::read_dir(place).unwrap().count(), 0, "{kind}");
		}
	}

	/// The marker that 3.20.0 left on a server names another volume than the share is now.
	#[test]
	fn a_marker_on_a_server_is_neither_read_nor_deleted() {
		let marker = || panic!("nobody reads a file from the server");
		let device_id = Uuid::new_v4();
		let place = Path::new("/mnt/nas");
		let share = identify(
			VolumeType::Network,
			"//nas/share",
			place,
			None,
			device_id,
			marker,
		);
		assert_eq!(
			share.0,
			VolumeFingerprint::from_network_volume("//nas/share", "/mnt/nas")
		);
		let server = tempfile::tempdir().unwrap();
		let left = crate::branding::volume_id_file(server.path());
		std::fs::write(&left, "from 3.20.0").unwrap();
		let line = format!("//nas/share cifs 4T 1T 3T 25% {}", server.path().display());
		df(&line, &config(false, false)).unwrap();
		assert_eq!(std::fs::read_to_string(left).unwrap(), "from 3.20.0");
	}

	/// The defect of VOL-007, in what the system says about two disks that take turns.
	#[test]
	fn another_internal_disk_at_the_same_mount_point_is_another_volume() {
		let system = tempfile::tempdir().unwrap();
		udev::write_record(system.path(), "8:1", "E:ID_FS_UUID=first\n");
		udev::write_record(system.path(), "8:17", "E:ID_FS_UUID=second\n");
		let device_id = Uuid::new_v4();
		let volume = |device: &str, number: &str, place: &str| {
			let table = format!("40 28 {number} / {place} rw - ext4 {device} rw\n");
			let mounts = MountTable::recorded(&table, system.path());
			let line = format!("{device} ext4 916G 1G 915G 1% {place}");
			parse_df_line(&line, device_id, &config(false, false), &mounts)
				.unwrap()
				.unwrap()
		};
		let first = volume("/dev/wing-test-a1", "8:1", "/srv/data");
		assert_eq!(first.volume_type, VolumeType::Secondary);
		let second = volume("/dev/wing-test-b1", "8:17", "/srv/data");
		assert_ne!(first.fingerprint, second.fingerprint);
		// The first disk is the same volume at another place, and under another device name.
		let moved = volume("/dev/wing-test-c1", "8:1", "/srv/other");
		assert_eq!(moved.fingerprint, first.fingerprint);
		// Both know the name that 3.20.0 had for the mount point.
		let by_place = VolumeFingerprint::from_primary_volume(Path::new("/srv/data"), device_id);
		assert_eq!(first.former.fingerprints, [by_place.clone()]);
		assert_eq!(second.former.fingerprints, [by_place]);
		// Without a UUID there is only the place.
		let unknown = volume("/dev/wing-test-d1", "8:33", "/srv/data");
		assert_eq!(
			unknown.fingerprint,
			VolumeFingerprint::from_primary_volume(Path::new("/srv/data"), device_id)
		);
		assert!(unknown.former.fingerprints.is_empty());
	}

	/// The volume and the index ask for the name of the same mounts, and must hear the same.
	#[test]
	fn the_root_folder_stays_one_volume_after_a_rollback_and_a_home_does_not() {
		let system = tempfile::tempdir().unwrap();
		udev::write_record(system.path(), "8:1", "E:ID_FS_UUID=pool\n");
		let device_id = Uuid::new_v4();
		let volume = |folder: &str, place: &str| {
			let table = format!("28 1 8:1 {folder} {place} rw - btrfs /dev/wing-test-a1 rw\n");
			let mounts = MountTable::recorded(&table, system.path());
			let line = format!("/dev/wing-test-a1 btrfs 916G 1G 915G 1% {place}");
			let volume = parse_df_line(&line, device_id, &config(false, false), &mounts);
			(
				volume.unwrap().unwrap(),
				mounts.filesystem_id(mounts.at(Path::new(place)).unwrap()),
			)
		};
		let by_place = |place| VolumeFingerprint::from_primary_volume(Path::new(place), device_id);
		for folder in ["/", "/@", "/@/.snapshots/42/snapshot"] {
			let (root, name) = volume(folder, "/");
			assert_eq!((root.fingerprint, name), (by_place("/"), None), "{folder}");
			assert!(root.former.fingerprints.is_empty());
		}
		let (home, name) = volume("/@home", "/home");
		assert_eq!(
			home.fingerprint,
			VolumeFingerprint::from_filesystem(&name.unwrap(), device_id)
		);
		let (other, _) = volume("/@home-restored", "/home");
		assert_ne!(other.fingerprint, home.fingerprint);
	}

	#[test]
	fn each_kind_of_volume_is_named_by_what_stays_with_it() {
		let device_id = Uuid::new_v4();
		let marker = Uuid::from_u128(7);
		let data = Path::new("/run/media/ana/data");
		let by_place = |place| VolumeFingerprint::from_primary_volume(place, device_id);
		let by_filesystem = VolumeFingerprint::from_filesystem("uuid", device_id);
		let name = |kind, place, filesystem, marker: Option<Uuid>| {
			identify(kind, "/dev/sdb1", place, filesystem, device_id, || marker)
		};
		assert_eq!(
			name(VolumeType::External, data, Some("uuid"), Some(marker)),
			(
				VolumeFingerprint::from_external_volume(marker, device_id),
				vec![by_filesystem.clone(), by_place(data)]
			)
		);
		// A write-protected disk has no marker.
		assert_eq!(
			name(VolumeType::External, data, Some("uuid"), None),
			(by_filesystem.clone(), vec![by_place(data)])
		);
		assert_eq!(
			name(VolumeType::External, data, None, None),
			(by_place(data), vec![])
		);
		let home = Path::new("/home");
		assert_eq!(
			name(VolumeType::UserData, home, Some("uuid"), None),
			(by_filesystem, vec![by_place(home)])
		);
	}

	#[test]
	fn a_whole_disk_whose_name_ends_in_a_digit_is_still_a_disk() {
		let sys = FakeSys::new();
		let slot = "platform/mmc_host/mmc0";
		sys.disk(slot, "mmcblk0", &[("type", "SD\n")]);
		sys.partition(slot, "mmcblk0", "mmcblk0p1");
		sys.disk("platform/mmc_host/mmc1", "mmcblk1", &[("type", "MMC\n")]);
		sys.disk("pci0/nvme/nvme0", "nvme0n1", &[]);
		sys.partition("pci0/nvme/nvme0", "nvme0n1", "nvme0n1p2");
		sys.disk("pci0/usb2/2-1/host6", "sdb", &[]);
		sys.partition("pci0/usb2/2-1/host6", "sdb", "sdb1");
		sys.stacked("dm-0", &["sdb1"]);
		sys.disk("pci0/ata1", "sda", &[]);
		sys.disk("pci0/ata3", "sdc", &[]);
		sys.write("pci0/ata3/block/sdc/removable", b"1\n");
		let removable = |name: &str| is_removable_device(sys.0.path(), name);
		// Regression: "mmcblk0" was looked up as "mmcblk", which does not exist.
		for name in ["mmcblk0", "mmcblk0p1", "sdb", "sdb1", "dm-0", "sdc"] {
			assert!(removable(name), "{name}");
		}
		for name in ["mmcblk1", "nvme0n1", "nvme0n1p2", "sda", "sdz1"] {
			assert!(!removable(name), "{name}");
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
			("hostshare", "9p"),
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
		assert!(!disk.contains("5000c500"), "the serial number stays here");
		for name in ["sda", "sda2", "dm-0", "dm-1"] {
			assert_eq!(sys.id(name).as_ref(), Some(&disk), "{name}");
		}
		let other = sys.id("sdb1").unwrap();
		assert_eq!(share_a_disk(&disk, &other), Some(false));
		assert_eq!(sys.id("sdz1"), None);
		// RAID is lost with either disk, so it is no second copy of what is on one of them.
		let raid = sys.id("md0").unwrap();
		for part in [&disk, &other] {
			assert_eq!(share_a_disk(&raid, part), Some(true));
		}

		sys.btrfs("one", &["sda1"]);
		assert_eq!(sys.id("sda1").as_ref(), Some(&disk));
		sys.btrfs("two", &["sda2", "sdb1"]);
		assert_eq!(sys.id("sda2").as_ref(), Some(&raid), "it also uses sdb1");
		assert_eq!(sys.id("sdb1").as_ref(), Some(&raid));
		// One of the two disks hides what it is.
		sys.disk("virtio1", "vda", &[]);
		sys.stacked("md1", &["sda1", "vda"]);
		assert_eq!(sys.id("md1"), None);
	}

	/// Two partitions of a USB disk and two internal NVMe drives, as `lsblk` showed them on the
	/// computer of the device check of 2026-12-27.
	#[test]
	fn copies_on_two_partitions_are_one_and_on_two_disks_are_two() {
		let sys = FakeSys::new();
		let bridge = "pci0/usb2/2-1";
		for (attribute, value) in [
			("idVendor", "0bc2"),
			("idProduct", "ab24"),
			("serial", "NA9ABCDE"),
		] {
			sys.write(&format!("{bridge}/{attribute}"), value.as_bytes());
		}
		let usb = format!("{bridge}/2-1:1.0/host6");
		sys.disk(
			&usb,
			"sda",
			&[("vendor", "Seagate "), ("model", "BUP Slim BK")],
		);
		sys.partition(&usb, "sda", "sda1");
		sys.partition(&usb, "sda", "sda2");
		for (bus, name, serial) in [
			("pci0/nvme/nvme0", "nvme0n1", "S4X1NX0M1"),
			("pci0/nvme/nvme1", "nvme1n1", "S4X1NX0M2"),
		] {
			sys.disk(bus, name, &[("model", "Fast 1TB"), ("serial", serial)]);
			sys.partition(bus, name, &format!("{name}p1"));
		}
		let volumes = ["sda1", "sda2", "nvme0n1p1", "nvme1n1p1"].map(|name| sys.id(name));
		let numbers = physical_disk::number_disks(&volumes.each_ref().map(|disk| disk.as_deref()));
		assert_eq!(numbers, [Some(0), Some(0), Some(2), Some(3)]);
	}

	#[test]
	fn a_sata_disk_states_its_serial_number_on_a_page_of_its_own() {
		let sys = FakeSys::new();
		sys.disk("ata1", "sda", &[("wwid", "naa.5000c500a1b2c3d4")]);
		let mut page = vec![0, 0x80, 0, 20];
		page.extend(b"            WL1234AB");
		sys.write("ata1/block/sda/device/vpd_pg80", &page);
		let disk = sys.0.path().join("class/block/sda");
		assert_eq!(
			disk_answers(&disk),
			DiskAnswers {
				wwn: Some("naa.5000c500a1b2c3d4".into()),
				serial: Some("WL1234AB".into()),
				..Default::default()
			}
		);
		// macOS shows only the serial number of the same disk.
		let mac = DiskAnswers {
			serial: Some("WL1234AB".into()),
			..Default::default()
		};
		let mac = physical_disk::identity(&[mac]).unwrap();
		assert_eq!(share_a_disk(&sys.id("sda").unwrap(), &mac), Some(true));
		sys.write("ata1/block/sda/device/vpd_pg80", &page[..3]);
		assert_eq!(unit_serial_number(&disk), None);
	}

	/// These values are in the libraries of 3.20.0. Computed there with the same answers.
	#[test]
	fn the_digest_of_an_older_version_can_be_computed_to_find_its_rows() {
		let sys = FakeSys::new();
		sys.disk("ata1", "sda", &[("wwid", "naa.5000c500a1b2c3d4\n")]);
		sys.partition("ata1", "sda", "sda1");
		sys.disk(
			"nvme0",
			"nvme0n1",
			&[("model", "Fast 1TB  "), ("serial", "S4X1 ")],
		);
		sys.disk("mmc0", "mmcblk0", &[("cid", "03534453"), ("serial", "0x1")]);
		sys.disk("virtio1", "vda", &[]);
		let old = |hardware: &str| {
			let digest = blake3::hash(format!("physical_disk_v1:{hardware}").as_bytes());
			Some(digest.to_hex()[..32].to_string())
		};
		let former = |name: &str| former_disk_in(sys.0.path(), name);
		assert_eq!(former("sda1"), old("scsi:naa.5000c500a1b2c3d4"));
		assert_eq!(former("nvme0n1"), old("nvme:Fast 1TB:S4X1"));
		assert_eq!(former("mmcblk0"), old("mmc:03534453"));
		assert_eq!(former("vda"), None);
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
		let (first, second) = ("eui.0025385201b42f5c", "eui.0025385201b42f5d");
		home.disk("nvme0", "nvme0n1", &nvme(first));
		home.disk("nvme0", "nvme0n2", &nvme(second));
		office.disk("virtual/nvme-subsys0", "nvme0n1", &nvme(first));
		let same = |one: Option<String>, other: Option<String>| share_a_disk(&one?, &other?);
		assert_eq!(same(home.id("nvme0n1"), home.id("nvme0n2")), Some(true));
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
		for device in ["tmpfs", "//nas/share", "/dev/", "/etc"] {
			assert_eq!(device_name(device), None, "{device}");
		}
		assert_eq!(sys.id("wing-test-none1"), None);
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
		// The mounts of the machine that runs this are not those of the test.
		let mounts = MountTable::default();
		let home = volume_of(
			MountInfo {
				device: "/dev/sda3".into(),
				mount_point: "/home".into(),
				filesystem_type: "ext4".into(),
				total_bytes: 100,
				available_bytes: 40,
			},
			device_id,
			&mounts,
		);
		assert_eq!(home.name, "home");
		assert_eq!(home.volume_type, VolumeType::UserData);
		assert_eq!(home.total_capacity, 100);
		assert_eq!(home.available_space, 40);
		assert!(home.auto_track_eligible);
		assert_eq!(
			home.fingerprint,
			VolumeFingerprint::from_primary_volume(Path::new("/home"), device_id)
		);

		let root = volume_of(
			MountInfo {
				device: "/dev/sda2".into(),
				mount_point: "/".into(),
				filesystem_type: "btrfs".into(),
				total_bytes: 1,
				available_bytes: 1,
			},
			device_id,
			&mounts,
		);
		assert_eq!(root.name, "Root");
		assert_eq!(root.file_system, FileSystem::Btrfs);

		let share = volume_of(
			MountInfo {
				device: "//nas/share".into(),
				mount_point: "/srv/share".into(),
				filesystem_type: "cifs".into(),
				total_bytes: 1,
				available_bytes: 1,
			},
			device_id,
			&mounts,
		);
		assert_eq!(share.volume_type, VolumeType::Network);
		assert_eq!(share.mount_type, MountType::Network);

		let usb = volume_of(
			MountInfo {
				device: "/dev/sdb1".into(),
				mount_point: "/media/wing-test-missing/usb".into(),
				filesystem_type: "vfat".into(),
				total_bytes: 1,
				available_bytes: 1,
			},
			device_id,
			&mounts,
		);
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
