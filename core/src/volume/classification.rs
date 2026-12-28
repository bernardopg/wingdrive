//! Volume classification system for platform-aware volume type detection

use crate::volume::types::{FileSystem, VolumeType};
use std::path::Path;

/// Information needed for volume classification
#[derive(Debug, Clone)]
pub struct VolumeDetectionInfo {
	pub mount_point: std::path::PathBuf,
	pub file_system: FileSystem,
	pub total_bytes_capacity: u64,
	pub is_removable: Option<bool>,
	pub is_network_drive: Option<bool>,
	pub device_model: Option<String>,
}

impl VolumeDetectionInfo {
	/// Whether another computer serves the files. Every classifier asks this before it looks at
	/// the path, because a share can be mounted anywhere.
	fn is_network(&self) -> bool {
		self.is_network_drive.unwrap_or(false)
			|| crate::volume::utils::is_network_filesystem(self.file_system.as_str())
	}
}

/// Trait for platform-specific volume classification
pub trait VolumeClassifier {
	fn classify(&self, volume_info: &VolumeDetectionInfo) -> VolumeType;
}

/// macOS volume classifier
pub struct MacOSClassifier;

impl VolumeClassifier for MacOSClassifier {
	fn classify(&self, info: &VolumeDetectionInfo) -> VolumeType {
		if info.is_network() {
			return VolumeType::Network;
		}
		let mount_str = info.mount_point.to_string_lossy();

		match mount_str.as_ref() {
			// Primary system drive (legacy pre-Catalina)
			"/" => VolumeType::Primary,

			// Primary data volume (modern macOS Catalina+ with APFS system/data split)
			// This is where all user data, applications, and writable files live
			path if path.starts_with("/System/Volumes/Data") => VolumeType::Primary,

			// System internal volumes (preboot, recovery, VM, etc.)
			path if path.starts_with("/System/Volumes/") => VolumeType::System,

			// macOS autofs system and /home mount
			path if mount_str.contains("auto_home")
				|| mount_str.as_ref() == "/home"
				|| info.file_system == FileSystem::Other("autofs".to_string()) =>
			{
				VolumeType::System
			}

			// External drives
			path if path.starts_with("/Volumes/") => {
				if info.is_removable.unwrap_or(false) {
					VolumeType::External
				} else {
					// Could be user-created APFS volume
					VolumeType::Secondary
				}
			}

			// Network mounts
			path if path.starts_with("/Network/") => VolumeType::Network,

			_ => VolumeType::Unknown,
		}
	}
}

/// Windows volume classifier
pub struct WindowsClassifier;

impl VolumeClassifier for WindowsClassifier {
	fn classify(&self, info: &VolumeDetectionInfo) -> VolumeType {
		if info.is_network() {
			return VolumeType::Network;
		}
		let mount_str = info.mount_point.to_string_lossy();

		match mount_str.as_ref() {
			// Primary system drive (usually C:)
			"C:\\" => VolumeType::Primary,

			// Recovery and EFI partitions
			path if path.contains("Recovery")
				|| path.contains("EFI")
				|| (info.file_system == FileSystem::FAT32
					&& info.total_bytes_capacity < 1_000_000_000) =>
			{
				VolumeType::System
			}

			// Other drive letters
			path if path.len() == 3 && path.ends_with(":\\") => {
				if info.is_removable.unwrap_or(false) {
					VolumeType::External
				} else {
					VolumeType::Secondary
				}
			}

			// Network drives
			path if path.starts_with("\\\\") => VolumeType::Network,

			_ => VolumeType::Unknown,
		}
	}
}

/// Linux volume classifier
pub struct LinuxClassifier;

impl VolumeClassifier for LinuxClassifier {
	fn classify(&self, info: &VolumeDetectionInfo) -> VolumeType {
		if info.is_network() {
			return VolumeType::Network;
		}
		let mount_str = info.mount_point.to_string_lossy();

		match mount_str.as_ref() {
			// Root filesystem
			"/" => VolumeType::Primary,

			// User data partition
			"/home" => VolumeType::UserData,

			// System/virtual filesystems. Compare path components, so a drive mounted at
			// /development or /system-backup is not taken for /dev or /sys.
			_ if ["/proc", "/sys", "/dev", "/boot"]
				.iter()
				.any(|root| info.mount_point.starts_with(root)) =>
			{
				VolumeType::System
			}

			// External/removable media
			path if crate::volume::utils::is_removable_media_mount(&info.mount_point)
				|| path.starts_with("/mnt/")
				|| info.is_removable.unwrap_or(false) =>
			{
				VolumeType::External
			}

			_ => VolumeType::Secondary,
		}
	}
}

/// iOS volume classifier
///
/// iOS presents unified device storage with no user-accessible separate volumes.
/// All classification happens during detection - this classifier always returns Primary.
#[cfg(target_os = "ios")]
pub struct IosClassifier;

#[cfg(target_os = "ios")]
impl VolumeClassifier for IosClassifier {
	fn classify(&self, _info: &VolumeDetectionInfo) -> VolumeType {
		// iOS only has one volume type - the system volume
		// All classification happens during detection
		VolumeType::Primary
	}
}

/// Fallback classifier for unknown platforms
pub struct UnknownClassifier;

impl VolumeClassifier for UnknownClassifier {
	fn classify(&self, info: &VolumeDetectionInfo) -> VolumeType {
		// Basic classification based on common patterns
		if info.is_network() {
			VolumeType::Network
		} else if info.is_removable.unwrap_or(false) {
			VolumeType::External
		} else {
			VolumeType::Unknown
		}
	}
}

/// Get the appropriate classifier for the current platform
pub fn get_classifier() -> Box<dyn VolumeClassifier> {
	#[cfg(target_os = "macos")]
	return Box::new(MacOSClassifier);

	#[cfg(target_os = "windows")]
	return Box::new(WindowsClassifier);

	#[cfg(target_os = "linux")]
	return Box::new(LinuxClassifier);

	#[cfg(target_os = "ios")]
	return Box::new(IosClassifier);

	#[cfg(not(any(
		target_os = "macos",
		target_os = "windows",
		target_os = "linux",
		target_os = "ios"
	)))]
	return Box::new(UnknownClassifier);
}

#[cfg(test)]
mod tests {
	use super::*;
	use std::path::PathBuf;

	fn info(mount: &str, file_system: FileSystem) -> VolumeDetectionInfo {
		VolumeDetectionInfo {
			mount_point: PathBuf::from(mount),
			file_system,
			total_bytes_capacity: 500_000_000_000,
			is_removable: None,
			is_network_drive: None,
			device_model: None,
		}
	}

	fn removable(mut info: VolumeDetectionInfo) -> VolumeDetectionInfo {
		info.is_removable = Some(true);
		info
	}

	#[test]
	fn linux_classifier_maps_mount_points_to_types() {
		let ext4 = || FileSystem::Ext4;
		let cases = [
			(info("/", ext4()), VolumeType::Primary),
			(info("/home", ext4()), VolumeType::UserData),
			(info("/proc", ext4()), VolumeType::System),
			(info("/sys/fs/cgroup", ext4()), VolumeType::System),
			(info("/dev/shm", ext4()), VolumeType::System),
			(info("/boot/efi", ext4()), VolumeType::System),
			(info("/media/usb", ext4()), VolumeType::External),
			(info("/run/media/ana/USB", ext4()), VolumeType::External),
			(info("/mnt/backup", ext4()), VolumeType::External),
			(removable(info("/srv/card", ext4())), VolumeType::External),
			(
				info("/srv/nas", FileSystem::Other("nfs".into())),
				VolumeType::Network,
			),
			(
				info("/srv/share", FileSystem::Other("cifs".into())),
				VolumeType::Network,
			),
			(info("/srv/data", ext4()), VolumeType::Secondary),
			// Regression: string prefixes classified these as system mounts.
			(info("/development", ext4()), VolumeType::Secondary),
			(info("/system-backup", ext4()), VolumeType::Secondary),
			(info("/bootcamp", ext4()), VolumeType::Secondary),
			(info("/processing", ext4()), VolumeType::Secondary),
		];
		for (info, expected) in cases {
			assert_eq!(
				LinuxClassifier.classify(&info),
				expected,
				"{}",
				info.mount_point.display()
			);
		}
	}

	#[test]
	fn a_share_is_a_network_volume_wherever_it_is_mounted() {
		let places: [(&dyn VolumeClassifier, &[&str]); 4] = [
			(
				&LinuxClassifier,
				&[
					"/",
					"/home",
					"/mnt/nas",
					"/media/ana/nas",
					"/run/media/ana/nas",
					"/srv/nas",
				],
			),
			(
				&MacOSClassifier,
				&["/Volumes/nas", "/opt/nas", "/Users/ana/nas"],
			),
			(&WindowsClassifier, &["C:\\", "Z:\\", "\\\\nas\\share"]),
			(&UnknownClassifier, &["/storage/nas"]),
		];
		for (classifier, mounts) in places {
			for mount in mounts {
				for file_system in ["nfs", "nfs4", "cifs", "smb3", "fuse.sshfs", "9p", "SMB"] {
					let share = info(mount, FileSystem::from_string(file_system));
					let share = removable(share);
					let found = classifier.classify(&share);
					assert_eq!(found, VolumeType::Network, "{file_system} {mount}");
				}
				// The type of a WebDAV mount says nothing, so detection says it.
				let mut dav = info(mount, FileSystem::Other("fuse".into()));
				dav.is_network_drive = Some(true);
				assert_eq!(classifier.classify(&dav), VolumeType::Network, "{mount}");
			}
		}
	}

	#[test]
	fn macos_classifier_maps_mount_points_to_types() {
		let apfs = || FileSystem::APFS;
		let cases = [
			(info("/", apfs()), VolumeType::Primary),
			(info("/System/Volumes/Data", apfs()), VolumeType::Primary),
			(info("/System/Volumes/Preboot", apfs()), VolumeType::System),
			(info("/home", apfs()), VolumeType::System),
			(info("/Users/auto_home", apfs()), VolumeType::System),
			(
				info("/net", FileSystem::Other("autofs".into())),
				VolumeType::System,
			),
			(
				removable(info("/Volumes/USB", apfs())),
				VolumeType::External,
			),
			(info("/Volumes/Work", apfs()), VolumeType::Secondary),
			(info("/Network/Servers/nas", apfs()), VolumeType::Network),
			(info("/opt/other", apfs()), VolumeType::Unknown),
		];
		for (info, expected) in cases {
			assert_eq!(
				MacOSClassifier.classify(&info),
				expected,
				"{}",
				info.mount_point.display()
			);
		}
	}

	#[test]
	fn windows_classifier_maps_drive_letters_to_types() {
		let ntfs = || FileSystem::NTFS;
		let mut small_fat = info("E:\\", FileSystem::FAT32);
		small_fat.total_bytes_capacity = 100_000_000;
		let cases = [
			(info("C:\\", ntfs()), VolumeType::Primary),
			(info("D:\\Recovery", ntfs()), VolumeType::System),
			(info("\\\\?\\EFI", ntfs()), VolumeType::System),
			(small_fat, VolumeType::System),
			(info("D:\\", ntfs()), VolumeType::Secondary),
			(
				removable(info("F:\\", FileSystem::ExFAT)),
				VolumeType::External,
			),
			(info("\\\\nas\\share", ntfs()), VolumeType::Network),
			(info("D:\\Mounts\\Disk", ntfs()), VolumeType::Unknown),
		];
		for (info, expected) in cases {
			assert_eq!(
				WindowsClassifier.classify(&info),
				expected,
				"{}",
				info.mount_point.display()
			);
		}
	}

	#[test]
	fn fallback_classifier_uses_removable_and_network_hints() {
		let mut network = info("/x", FileSystem::Ext4);
		network.is_network_drive = Some(true);
		assert_eq!(
			UnknownClassifier.classify(&removable(info("/x", FileSystem::Ext4))),
			VolumeType::External
		);
		assert_eq!(UnknownClassifier.classify(&network), VolumeType::Network);
		assert_eq!(
			UnknownClassifier.classify(&info("/x", FileSystem::Ext4)),
			VolumeType::Unknown
		);
	}

	#[test]
	fn platform_classifier_matches_the_host() {
		let classifier = get_classifier();
		#[cfg(target_os = "linux")]
		assert_eq!(
			classifier.classify(&info("/home", FileSystem::Ext4)),
			VolumeType::UserData
		);
		#[cfg(target_os = "windows")]
		assert_eq!(
			classifier.classify(&info("C:\\", FileSystem::NTFS)),
			VolumeType::Primary
		);
		#[cfg(target_os = "macos")]
		assert_eq!(
			classifier.classify(&info("/System/Volumes/Data", FileSystem::APFS)),
			VolumeType::Primary
		);
		let _ = classifier;
	}
}
