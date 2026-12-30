//! macOS-specific volume detection helpers

use crate::volume::{
	classification::{get_classifier, VolumeDetectionInfo},
	error::{VolumeError, VolumeResult},
	medium::{conclude, ClassEvidence, ClassSignal},
	mounts::{Mount, MountTable},
	types::{FileSystem, MountType, Volume, VolumeDetectionConfig, VolumeFingerprint},
	utils,
};
use std::path::PathBuf;
use std::process::Command;
use tokio::task;
use tracing::debug;
use uuid::Uuid;

/// Detect non-APFS volumes using traditional df method.
/// `apfs_mount_points` contains mount points already detected by the APFS detector,
/// so they can be skipped here to avoid duplicates.
pub async fn detect_non_apfs_volumes(
	device_id: Uuid,
	config: &VolumeDetectionConfig,
	apfs_mount_points: std::collections::HashSet<String>,
) -> VolumeResult<Vec<Volume>> {
	let config = config.clone(); // Clone to move into async block
	task::spawn_blocking(move || {
		let mut volumes = Vec::new();
		let mounts = MountTable::read().unwrap_or_default();

		// Use df to get mounted filesystems
		let df_output = Command::new("df")
			.args(["-H"])
			.output()
			.map_err(|e| VolumeError::platform(format!("Failed to run df: {}", e)))?;

		if !df_output.status.success() {
			return Ok(volumes); // Return empty if df fails
		}

		let df_stdout = String::from_utf8_lossy(&df_output.stdout);
		for line in df_stdout.lines().skip(1) {
			// Skip header
			let fields: Vec<&str> = line.split_whitespace().collect();
			if fields.len() >= 9 {
				let filesystem = fields[0];
				let mut mount_point = fields[8..].join(" ");
				// Remove leading "- " if present (can happen with some df formats)
				if mount_point.starts_with("- ") {
					mount_point = mount_point[2..].to_string();
				}

				// Skip volumes already detected by the APFS detector
				if apfs_mount_points.contains(&mount_point) {
					continue;
				}

				// Skip certain filesystems
				if should_skip_filesystem(filesystem) {
					debug!("Skipping {} filesystem: {}", filesystem, mount_point);
					continue;
				}

				// Skip system filesystems unless requested
				if !config.include_system && utils::is_system_filesystem(filesystem) {
					continue;
				}

				// Skip virtual filesystems unless requested
				if !config.include_virtual && utils::is_virtual_filesystem(filesystem) {
					continue;
				}

				// Parse sizes (in bytes)
				let total_bytes = utils::parse_size_string(fields[1]).unwrap_or(0);
				let available_bytes = utils::parse_size_string(fields[3]).unwrap_or(0);

				let mount_path = PathBuf::from(&mount_point);
				let name = extract_volume_name(&mount_path);

				// A share is one wherever it is mounted, and Finder mounts it at /Volumes too.
				let share = mounts
					.at(&mount_path)
					.filter(|mount| mount.is_network())
					.map(|mount: &Mount| mount.file_system.as_str())
					.or_else(|| utils::is_network_mount("", filesystem).then_some("share"));
				let mount_type = if share.is_some() {
					MountType::Network
				} else if mount_point.starts_with("/Volumes/") {
					MountType::External
				} else {
					MountType::System
				};

				let signals = match share {
					Some(name) => vec![ClassSignal::NetworkMount { name: name.into() }],
					None => detect_class_signals(&mount_path),
				};
				let (disk_type, confidence) = conclude(&signals);
				let is_read_only = utils::is_read_only_mount(&mount_path);
				let file_system = match share {
					Some(name) => utils::parse_filesystem_type(name),
					None => detect_filesystem(&mount_path)
						.unwrap_or(FileSystem::Other("Unknown".to_string())),
				};

				let volume_type = classify_volume(&mount_path, &file_system, share.is_some());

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
						// Use filesystem as backend identifier for network volumes
						VolumeFingerprint::from_network_volume(
							filesystem,
							&mount_path.to_string_lossy(),
						)
					}
					_ => {
						// Primary, UserData, Secondary, System, Virtual, Unknown
						// All use stable mount_point + device_id
						VolumeFingerprint::from_primary_volume(&mount_path, device_id)
					}
				};

				// Check if volume should be user-visible
				let is_user_visible = should_be_user_visible(&mount_path, &name, filesystem);

				// Auto-track eligibility: Only Primary volumes that are user-visible
				let auto_track_eligible =
					matches!(volume_type, crate::volume::types::VolumeType::Primary)
						&& is_user_visible;

				let now = crate::timestamp::Timestamp::now();

				let volume = Volume {
					// Use fingerprint to generate stable UUID (so untracked volumes don't duplicate in UI)
					id: uuid::Uuid::new_v5(&uuid::Uuid::NAMESPACE_OID, fingerprint.0.as_bytes()),
					fingerprint,

					device_id,
					name: name.clone(),
					library_id: None,
					is_tracked: false,
					mount_point: mount_path.clone(),
					mount_points: vec![mount_path],
					volume_type,
					mount_type,
					disk_type,
					class_evidence: ClassEvidence {
						confidence,
						signals,
					},
					user_class: None,
					// The caller knows the I/O registry, which names the disk.
					physical_disk: None,
					file_system,
					total_capacity: total_bytes,
					available_space: available_bytes,
					is_read_only,
					is_mounted: true,
					hardware_id: Some(filesystem.to_string()),
					backend: None,
					former: Default::default(),
					cloud_identifier: None,
					cloud_config: None,
					apfs_container: None,
					container_volume_id: None,
					path_mappings: Vec::new(),
					is_user_visible,
					auto_track_eligible,
					read_speed_mbps: None,
					write_speed_mbps: None,
					created_at: now,
					updated_at: now,
					last_seen_at: now,
					total_files: None,
					total_directories: None,
					last_stats_update: None,
					display_name: Some(name),
					is_favorite: false,
					color: None,
					icon: None,
					error_message: None,
					supports_block_cloning: false,
				};
				volumes.push(volume);
			}
		}
		Ok(volumes)
	})
	.await
	.map_err(|e| VolumeError::platform(format!("Task join error: {}", e)))?
}

/// Classify a volume using the platform-specific classifier
fn classify_volume(
	mount_point: &PathBuf,
	file_system: &FileSystem,
	is_network: bool,
) -> crate::volume::types::VolumeType {
	let classifier = get_classifier();
	let detection_info = VolumeDetectionInfo {
		mount_point: mount_point.clone(),
		file_system: file_system.clone(),
		total_bytes_capacity: 0, // We don't have this info yet in some contexts
		is_removable: None,      // Would need additional detection
		is_network_drive: Some(is_network),
		device_model: None, // Would need additional detection
	};

	classifier.classify(&detection_info)
}

/// Check if filesystem should be skipped
fn should_skip_filesystem(filesystem: &str) -> bool {
	matches!(
		filesystem,
		"devfs" | "tmpfs" | "proc" | "sysfs" | "fdescfs" | "kernfs"
	)
}

/// Extract volume name from mount path
fn extract_volume_name(mount_path: &PathBuf) -> String {
	if let Some(name) = mount_path.file_name() {
		name.to_string_lossy().to_string()
	} else if mount_path.to_string_lossy() == "/" {
		"Macintosh HD".to_string()
	} else {
		mount_path.to_string_lossy().to_string()
	}
}

/// What `diskutil` says about the disk behind a mounted filesystem.
fn detect_class_signals(mount_point: &PathBuf) -> Vec<ClassSignal> {
	match disk_info(mount_point.to_str().unwrap_or("/")) {
		Some(info) => utils::parse_diskutil_signals(&info),
		None => vec![ClassSignal::NoMetadata],
	}
}

/// The text of `diskutil info` for a disk, a partition or a mount point.
pub fn disk_info(target: &str) -> Option<String> {
	let output = Command::new("diskutil")
		.args(["info", target])
		.output()
		.ok()?;
	output
		.status
		.success()
		.then(|| String::from_utf8_lossy(&output.stdout).into_owned())
}

/// What macOS says about the disk that it started from: the same signals that its volumes get.
pub fn boot_disk_signals() -> Vec<ClassSignal> {
	let stores = disk_info("/").map(|info| super::macos_disk::stores_of(&info));
	crate::volume::fs::apfs::disk_signals(&stores.unwrap_or_default(), disk_info)
}

/// Detect filesystem type using diskutil
fn detect_filesystem(mount_point: &PathBuf) -> VolumeResult<FileSystem> {
	let output = Command::new("diskutil")
		.args(["info", mount_point.to_str().unwrap_or("/")])
		.output();

	match output {
		Ok(output) if output.status.success() => {
			let info = String::from_utf8_lossy(&output.stdout);
			if info.contains("APFS") {
				Ok(FileSystem::APFS)
			} else if info.contains("HFS+") {
				Ok(FileSystem::Other("HFS+".to_string()))
			} else if info.contains("ExFAT") {
				Ok(FileSystem::ExFAT)
			} else if info.contains("FAT32") {
				Ok(FileSystem::FAT32)
			} else {
				Ok(FileSystem::Other("Unknown".to_string()))
			}
		}
		_ => Ok(FileSystem::Other("Unknown".to_string())),
	}
}

/// Determine if a non-APFS volume should be visible to the user
fn should_be_user_visible(mount_point: &PathBuf, name: &str, filesystem: &str) -> bool {
	let mount_str = mount_point.to_string_lossy();

	// Hide autofs mounts (e.g., map auto_home)
	if filesystem.starts_with("map ") {
		debug!(
			"VISIBILITY: Hiding autofs volume: name='{}' mount='{}'",
			name, mount_str
		);
		return false;
	}

	// Hide home autofs mounts (e.g., /System/Volumes/Data/home)
	if name.to_lowercase() == "home" && mount_str.ends_with("/home") {
		debug!(
			"VISIBILITY: Hiding home volume (non-APFS): name='{}' mount='{}'",
			name, mount_str
		);
		return false;
	}

	// Hide all system volumes (under /System/Volumes/)
	if mount_str.starts_with("/System/Volumes/") {
		debug!(
			"VISIBILITY: Hiding system volume: name='{}' mount='{}'",
			name, mount_str
		);
		return false;
	}

	// Hide iOS Simulator volumes
	if mount_str.starts_with("/Library/Developer/CoreSimulator") {
		return false;
	}

	// Hide snapshot mounts
	if mount_str.contains("@") {
		return false;
	}

	// Hide cryptex volumes (e.g., MetalToolchainCryptex)
	if mount_str.starts_with("/private/var/run/com.apple.security.cryptexd/") {
		debug!(
			"VISIBILITY: Hiding cryptex volume: name='{}' mount='{}'",
			name, mount_str
		);
		return false;
	}

	// Hide mounted disk images (e.g., /Volumes/dmg.XXXXX)
	if name.starts_with("dmg.") {
		debug!(
			"VISIBILITY: Hiding disk image volume: name='{}' mount='{}'",
			name, mount_str
		);
		return false;
	}

	true
}

/// Get volume space information using df
pub fn get_volume_space_info(mount_point: &PathBuf) -> VolumeResult<(u64, u64)> {
	let output = Command::new("df")
		.args(["-k", mount_point.to_str().unwrap_or("/")])
		.output()
		.map_err(|e| VolumeError::platform(format!("Failed to run df: {}", e)))?;

	if !output.status.success() {
		return Ok((0, 0)); // Return zeros if df fails
	}

	let df_stdout = String::from_utf8_lossy(&output.stdout);
	for line in df_stdout.lines().skip(1) {
		// Skip header
		let fields: Vec<&str> = line.split_whitespace().collect();
		if fields.len() >= 4 {
			// df -k returns sizes in 1K blocks
			let total_kb = fields[1].parse::<u64>().unwrap_or(0);
			let available_kb = fields[3].parse::<u64>().unwrap_or(0);
			return Ok((total_kb * 1024, available_kb * 1024));
		}
	}

	Ok((0, 0))
}
