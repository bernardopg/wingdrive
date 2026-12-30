//! APFS filesystem-specific detection and optimization
//!
//! This module handles APFS container detection and provides APFS-specific
//! optimizations like copy-on-write cloning. While primarily used on macOS,
//! this module is designed to work on any platform that supports APFS.

use crate::volume::{
	error::{VolumeError, VolumeResult},
	medium::{ClassEvidence, ClassSignal},
	types::{
		ApfsContainer, ApfsVolumeInfo, ApfsVolumeRole, DiskType, FileSystem, PathMapping, Volume,
		VolumeDetectionConfig,
	},
};
use std::path::PathBuf;
use std::process::Command;
use tokio::task;
use tracing::{debug, warn};
use uuid::Uuid;

/// Parse APFS container structure using diskutil
pub async fn detect_containers() -> VolumeResult<Vec<ApfsContainer>> {
	debug!("Starting APFS container detection");

	task::spawn_blocking(|| {
		// Use diskutil apfs list to get container information
		let output = Command::new("diskutil")
			.args(["apfs", "list"])
			.output()
			.map_err(|e| {
				VolumeError::platform(format!("Failed to run diskutil apfs list: {}", e))
			})?;

		if !output.status.success() {
			return Err(VolumeError::platform(format!(
				"diskutil apfs list failed with status: {}",
				output.status
			)));
		}

		let output_text = String::from_utf8_lossy(&output.stdout);
		parse_apfs_list_output(&output_text)
	})
	.await
	.map_err(|e| VolumeError::platform(format!("Task join error: {}", e)))?
}

/// Parse the output of `diskutil apfs list`
fn parse_apfs_list_output(output: &str) -> VolumeResult<Vec<ApfsContainer>> {
	debug!("APFS_PARSE: Starting to parse diskutil output");
	let mut containers = Vec::new();
	let mut current_container: Option<ApfsContainer> = None;
	let mut current_volumes = Vec::new();

	for line in output.lines() {
		let line = line.trim();

		// Container header: "+-- Container disk3 55E8C6B4-C7AC-48F5-B67A-A4B765DE3F41"
		if line.starts_with("+-- Container ") {
			// Save previous container if exists
			if let Some(mut container) = current_container.take() {
				container.volumes = current_volumes.clone();
				containers.push(container);
				current_volumes.clear();
			}

			// Parse new container
			let parts: Vec<&str> = line.split_whitespace().collect();
			if parts.len() >= 4 {
				let container_id = parts[2].to_string(); // e.g., "disk3"
				let uuid = parts[3].to_string();

				current_container = Some(ApfsContainer {
					container_id,
					uuid,
					physical_store: String::new(), // Will be filled later
					physical_stores: Vec::new(),   // Will be filled later
					total_capacity: 0,             // Will be filled later
					capacity_in_use: 0,            // Will be filled later
					capacity_free: 0,              // Will be filled later
					volumes: Vec::new(),
				});
			}
		}
		// Container capacity info: "Size (Capacity Ceiling): 994662584320 B (994.7 GB)"
		else if line.contains("Size (Capacity Ceiling):") {
			if let Some(container) = &mut current_container {
				if let Some(bytes_str) = extract_bytes_from_line(line) {
					container.total_capacity = bytes_str;
				}
			}
		}
		// Capacity in use: "Capacity In Use By Volumes: 853884600320 B (853.9 GB)"
		else if line.contains("Capacity In Use By Volumes:") {
			if let Some(container) = &mut current_container {
				if let Some(bytes_str) = extract_bytes_from_line(line) {
					container.capacity_in_use = bytes_str;
				}
			}
		}
		// Capacity free: "Capacity Not Allocated: 140777984000 B (140.8 GB)"
		else if line.contains("Capacity Not Allocated:") {
			if let Some(container) = &mut current_container {
				if let Some(bytes_str) = extract_bytes_from_line(line) {
					container.capacity_free = bytes_str;
				}
			}
		}
		// Physical store: "+-< Physical Store disk0s2 138391DF-DFE1-4AF1-ADAD-65B5A50334FA".
		// The detail line "APFS Physical Store Disk: disk0s2" below it must not match, or
		// its fourth word ("Store") replaces the disk name.
		else if line.contains("+-< Physical Store ") {
			if let Some(container) = &mut current_container {
				let parts: Vec<&str> = line.split_whitespace().collect();
				if parts.len() >= 4 {
					let store = parts[3].to_string(); // e.g., "disk0s2"
					if container.physical_stores.is_empty() {
						container.physical_store = store.clone();
					}
					container.physical_stores.push(store);
				}
			}
		}
		// Volume header: "+-> Volume disk3s5 589962A3-6036-4CAA-BE8E-0E90B5921035"
		// Can be prefixed with "|   " like "|   +-> Volume"
		else if line.starts_with("+-> Volume ") || line.contains("+-> Volume ") {
			let parts: Vec<&str> = line.split_whitespace().collect();
			debug!("APFS_PARSE: Found volume header, parts: {:?}", parts);
			if parts.len() >= 4 {
				let disk_id = parts[2].to_string(); // e.g., "disk3s5"
				let uuid = parts[3].to_string();

				let volume_info = ApfsVolumeInfo {
					disk_id: disk_id.clone(),
					uuid,
					role: ApfsVolumeRole::Other("Unknown".to_string()),
					name: String::new(),
					mount_point: None,
					snapshot_mount_point: None,
					capacity_consumed: 0,
					sealed: false,
					filevault: false,
				};
				debug!("APFS_PARSE: Added volume_info for {}", disk_id);
				current_volumes.push(volume_info);
			} else {
				debug!(
					"APFS_PARSE: Volume header has wrong number of parts: {}",
					parts.len()
				);
			}
		}
		// Volume role: "|   APFS Volume Disk (Role): disk3s5 (Data)"
		else if line.contains("APFS Volume Disk (Role):") && !current_volumes.is_empty() {
			let last_volume = current_volumes.last_mut().unwrap();
			if let Some(role_str) = extract_role_from_line(line) {
				last_volume.role = parse_apfs_role(&role_str);
			}
		}
		// Volume name: "|   Name: Data (Case-insensitive)". Skip "Snapshot Name:", which
		// follows it and would rename the volume after its update snapshot.
		else if line.contains("Name:")
			&& !line.contains("Snapshot Name:")
			&& !current_volumes.is_empty()
		{
			let last_volume = current_volumes.last_mut().unwrap();
			if let Some(name) = extract_name_from_line(line) {
				last_volume.name = name;
			}
		}
		// Mount point: "|   Mount Point: /System/Volumes/Data"
		else if line.contains("Mount Point:") && !current_volumes.is_empty() {
			let last_volume = current_volumes.last_mut().unwrap();
			debug!("Found mount point line: '{}'", line);

			if line.contains("Snapshot Mount Point:") {
				// Prefer snapshot mount point (e.g., / for root)
				if let Some(mount_point) = extract_mount_point_from_line(line) {
					debug!("Extracted snapshot mount point: '{}'", mount_point);
					last_volume.snapshot_mount_point = Some(PathBuf::from(mount_point));
				}
			} else {
				// Regular volume mount point
				if let Some(mount_point) = extract_mount_point_from_line(line) {
					debug!("Extracted mount point: '{}'", mount_point);
					last_volume.mount_point = Some(PathBuf::from(mount_point));
				}
			}
		}
		// Capacity consumed: "|   Capacity Consumed: 821093748736 B (821.1 GB)"
		else if line.contains("Capacity Consumed:") && !current_volumes.is_empty() {
			let last_volume = current_volumes.last_mut().unwrap();
			if let Some(bytes_str) = extract_bytes_from_line(line) {
				last_volume.capacity_consumed = bytes_str;
			}
		}
		// Sealed status: "|   Sealed: Yes"
		else if line.contains("Sealed:")
			&& !line.contains("Snapshot Sealed:")
			&& !current_volumes.is_empty()
		{
			let last_volume = current_volumes.last_mut().unwrap();
			last_volume.sealed = line.contains("Yes");
		}
		// FileVault status: "|   FileVault: Yes (Unlocked)"
		else if line.contains("FileVault:") && !current_volumes.is_empty() {
			let last_volume = current_volumes.last_mut().unwrap();
			last_volume.filevault = line.contains("Yes");
		}
	}

	// Save the last container
	if let Some(mut container) = current_container {
		container.volumes = current_volumes;
		containers.push(container);
	}

	debug!("APFS_PARSE: Parsed {} containers", containers.len());
	for container in &containers {
		debug!(
			"APFS_PARSE: Container {} has {} volumes",
			container.container_id,
			container.volumes.len()
		);
		for vol in &container.volumes {
			debug!(
				"APFS_PARSE:   Volume '{}' ({}), Mount: {:?}, Role: {:?}",
				vol.name, vol.disk_id, vol.mount_point, vol.role
			);
		}
	}

	Ok(containers)
}

/// Extract byte value from a line like "Size: 994662584320 B (994.7 GB)"
fn extract_bytes_from_line(line: &str) -> Option<u64> {
	// Look for pattern "NUMBER B"
	let parts: Vec<&str> = line.split_whitespace().collect();
	for i in 0..parts.len().saturating_sub(1) {
		if parts[i + 1] == "B" {
			if let Ok(bytes) = parts[i].parse::<u64>() {
				return Some(bytes);
			}
		}
	}
	None
}

/// Extract role from a line like "APFS Volume Disk (Role): disk3s5 (Data)"
fn extract_role_from_line(line: &str) -> Option<String> {
	// Look for text in parentheses at the end
	if let Some(start) = line.rfind('(') {
		if let Some(end) = line.rfind(')') {
			if start < end {
				return Some(line[start + 1..end].to_string());
			}
		}
	}
	None
}

/// Extract name from a line like "|   Name: Data (Case-insensitive)"
fn extract_name_from_line(line: &str) -> Option<String> {
	// Find "Name:" in the line and extract everything after it
	let name_pos = line.find("Name:")?;
	let name_part = line[name_pos + "Name:".len()..].trim();
	if let Some(paren_pos) = name_part.find('(') {
		Some(name_part[..paren_pos].trim().to_string())
	} else {
		Some(name_part.to_string())
	}
}

/// Extract mount point from a line like "|   Mount Point: /System/Volumes/Data"
fn extract_mount_point_from_line(line: &str) -> Option<String> {
	// Find "Mount Point:" in the line and extract everything after it
	let mount_point_pos = line.find("Mount Point:")?;
	let mount_part = line[mount_point_pos + "Mount Point:".len()..].trim();
	if mount_part == "Not Mounted" {
		None
	} else {
		Some(mount_part.to_string())
	}
}

/// Parse APFS volume role from string
fn parse_apfs_role(role_str: &str) -> ApfsVolumeRole {
	match role_str.to_lowercase().as_str() {
		"system" => ApfsVolumeRole::System,
		"data" => ApfsVolumeRole::Data,
		"preboot" => ApfsVolumeRole::Preboot,
		"recovery" => ApfsVolumeRole::Recovery,
		"vm" => ApfsVolumeRole::VM,
		other => ApfsVolumeRole::Other(other.to_string()),
	}
}

/// Convert APFS containers to Volume objects
pub fn containers_to_volumes(
	container: ApfsContainer,
	device_id: Uuid,
	config: &VolumeDetectionConfig,
) -> VolumeResult<Vec<Volume>> {
	debug!(
		"APFS_CONVERT: Converting container {} with {} volumes, include_system={}",
		container.container_id,
		container.volumes.len(),
		config.include_system
	);
	let mut volumes = Vec::new();

	for volume_info in &container.volumes {
		// Prefer snapshot mount point if available (e.g., / for root instead of /System/Volumes/Update/mnt1)
		let effective_mount_point = volume_info
			.snapshot_mount_point
			.as_ref()
			.or(volume_info.mount_point.as_ref());

		debug!(
			"APFS_CONVERT: Processing volume '{}' role={:?} mount={:?} snapshot={:?}",
			volume_info.name,
			volume_info.role,
			volume_info.mount_point,
			volume_info.snapshot_mount_point
		);

		// Only process mounted volumes (including snapshot mounts)
		if let Some(mount_point) = effective_mount_point {
			// Skip system volumes unless configured to include them
			if !config.include_system
				&& matches!(
					volume_info.role,
					ApfsVolumeRole::System | ApfsVolumeRole::Preboot | ApfsVolumeRole::Recovery
				) {
				debug!(
					"APFS_CONVERT: Skipping system volume: {} ({})",
					volume_info.name, volume_info.role
				);
				continue;
			}

			// Generate path mappings for Data volumes
			let path_mappings = if matches!(volume_info.role, ApfsVolumeRole::Data) {
				generate_macos_path_mappings()
			} else {
				Vec::new()
			};

			let volume_type = classify_volume_type(&volume_info.role, mount_point);
			let fingerprint = fingerprint_of(volume_info, &volume_type, mount_point, device_id);

			debug!(
				"APFS_CONVERT: Generated fingerprint {} for volume '{}' (consumed: {} bytes)",
				fingerprint.short_id(),
				volume_info.name,
				volume_info.capacity_consumed
			);

			// Determine mount and volume types
			let mount_type = determine_mount_type(&volume_info.role, mount_point);

			// Determine if volume should be user-visible
			let is_user_visible =
				should_be_user_visible(mount_point, &volume_info.role, &volume_info.name);

			// Auto-track eligibility: Only Primary volume (Data volume on modern macOS)
			let auto_track_eligible =
				matches!(volume_type, crate::volume::types::VolumeType::Primary) && is_user_visible;

			debug!(
				"APFS_CONVERT: Volume '{}' classified as Type={:?}, user_visible={}, auto_track_eligible={}",
				volume_info.name, volume_type, is_user_visible, auto_track_eligible
			);

			// Get space information (total capacity and available space)
			let (total_bytes, available_bytes) = get_volume_space_info(mount_point)?;

			// Create volume with APFS container information
			let now = crate::timestamp::Timestamp::now();

			// Collect all mount points (both regular and snapshot)
			let mut all_mount_points = vec![mount_point.clone()];
			if let Some(physical) = &volume_info.mount_point {
				if physical != mount_point {
					all_mount_points.push(physical.clone());
				}
			}

			// Determine display name - show "Macintosh HD" for the main Data volume
			let display_name = if mount_point.to_string_lossy() == "/System/Volumes/Data" {
				"Macintosh HD".to_string()
			} else {
				volume_info.name.clone()
			};

			let is_read_only =
				volume_info.sealed || crate::volume::utils::is_read_only_mount(&mount_point);

			let volume = Volume {
				// Use fingerprint to generate stable UUID
				id: uuid::Uuid::new_v5(&uuid::Uuid::NAMESPACE_OID, fingerprint.0.as_bytes()),
				fingerprint,
				device_id,
				name: volume_info.name.clone(),
				library_id: None,
				is_tracked: false,
				mount_point: mount_point.clone(),
				mount_points: all_mount_points,
				volume_type,
				mount_type,
				disk_type: DiskType::Unknown,
				class_evidence: ClassEvidence {
					confidence: Default::default(),
					signals: vec![ClassSignal::NoMetadata],
				},
				user_class: None,
				physical_disk: None,
				file_system: FileSystem::APFS,
				total_capacity: total_bytes,
				available_space: available_bytes,
				is_read_only,
				is_mounted: true,
				hardware_id: Some(volume_info.disk_id.clone()),
				backend: None,
				former: Default::default(),
				cloud_identifier: None,
				cloud_config: None,
				apfs_container: Some(container.clone()),
				container_volume_id: Some(volume_info.disk_id.clone()),
				path_mappings,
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
				display_name: Some(display_name),
				is_favorite: false,
				color: None,
				icon: None,
				error_message: None,
				supports_block_cloning: false,
			};

			volumes.push(volume);
			debug!(
				"APFS_CONVERT: Added APFS volume: {} at {}",
				volume_info.name,
				mount_point.display()
			);
		} else {
			debug!(
				"APFS_CONVERT: Skipping unmounted volume: {}",
				volume_info.name
			);
		}
	}

	debug!(
		"APFS_CONVERT: Converted {} volumes from container {}",
		volumes.len(),
		container.container_id
	);
	Ok(volumes)
}

/// What the system says about the disks that hold a container, asked with `info`, which returns
/// the text of `diskutil info` for a disk.
///
/// The volumes and the synthesized disk of a container do not say how the real disk is connected,
/// or that it is a disk image. So the question goes to the whole disk below each physical store.
pub fn disk_signals(stores: &[String], info: impl Fn(&str) -> Option<String>) -> Vec<ClassSignal> {
	let mut disks: Vec<&str> = stores.iter().map(|store| whole_disk(store)).collect();
	disks.sort_unstable();
	disks.dedup();
	let mut answers: Vec<_> = disks
		.iter()
		.map(|disk| match info(disk) {
			Some(info) => crate::volume::utils::parse_diskutil_signals(&info),
			None => vec![ClassSignal::NoMetadata],
		})
		.collect();
	// A Fusion drive is as slow as its hard disk whenever the file is not on the other one.
	answers.sort_by_key(|signals| !signals.contains(&ClassSignal::Rotational));
	let spans_disks = answers.len() > 1;
	let mut signals = match answers.is_empty() {
		true => vec![ClassSignal::NoMetadata],
		false => answers.swap_remove(0),
	};
	signals.extend(spans_disks.then_some(ClassSignal::SpansDisks));
	signals
}

/// The whole disk of a partition: `disk0` for `disk0s2` and for `/dev/disk0s2`.
pub fn whole_disk(partition: &str) -> &str {
	let name = partition.strip_prefix("/dev/").unwrap_or(partition);
	let number = name.strip_prefix("disk").unwrap_or_default();
	let digits = number.chars().take_while(char::is_ascii_digit).count();
	&name[..name.len() - (number.len() - digits)]
}

/// Determine mount type based on APFS volume role and mount point
fn determine_mount_type(
	role: &ApfsVolumeRole,
	mount_point: &PathBuf,
) -> crate::volume::types::MountType {
	use crate::volume::types::MountType;

	match role {
		ApfsVolumeRole::System
		| ApfsVolumeRole::Preboot
		| ApfsVolumeRole::Recovery
		| ApfsVolumeRole::VM => MountType::System,
		ApfsVolumeRole::Data => MountType::System, // Data volume is still system-level
		ApfsVolumeRole::Other(_) => {
			// For other volumes, check mount point
			if mount_point.starts_with("/Volumes/") {
				MountType::External
			} else {
				MountType::System
			}
		}
	}
}

/// An external disk can come back under another mount point, `/Volumes/NAME 1`, and another disk
/// can take the one it had. Only the UUID of the volume stays with it.
fn fingerprint_of(
	volume: &ApfsVolumeInfo,
	volume_type: &crate::volume::types::VolumeType,
	mount_point: &std::path::Path,
	device_id: Uuid,
) -> crate::volume::types::VolumeFingerprint {
	use crate::volume::types::{VolumeFingerprint, VolumeType};

	match (volume_type, Uuid::parse_str(&volume.uuid)) {
		(VolumeType::External, Ok(uuid)) => {
			VolumeFingerprint::from_external_volume(uuid, device_id)
		}
		_ => VolumeFingerprint::from_primary_volume(mount_point, device_id),
	}
}

/// Classify APFS volume type based on role and mount point
fn classify_volume_type(
	role: &ApfsVolumeRole,
	mount_point: &PathBuf,
) -> crate::volume::types::VolumeType {
	use crate::volume::types::VolumeType;

	match role {
		ApfsVolumeRole::System => VolumeType::System,
		// Data volume is the primary volume on modern macOS (Catalina+)
		// This is where all user data, applications, and writable files live
		ApfsVolumeRole::Data => VolumeType::Primary,
		ApfsVolumeRole::Preboot | ApfsVolumeRole::Recovery => VolumeType::System,
		ApfsVolumeRole::VM => VolumeType::System,
		ApfsVolumeRole::Other(_) => {
			if mount_point.starts_with("/Volumes/") {
				VolumeType::External
			} else {
				VolumeType::Secondary
			}
		}
	}
}

/// Determine if a volume should be visible to the user
/// Filters out system volumes that are redundant or not useful for user interaction
fn should_be_user_visible(mount_point: &PathBuf, role: &ApfsVolumeRole, name: &str) -> bool {
	let mount_str = mount_point.to_string_lossy();
	debug!(
		"VISIBILITY: Checking volume: name='{}' role={:?} mount='{}'",
		name, role, mount_str
	);

	// Hide system utility volumes
	match role {
		ApfsVolumeRole::Preboot | ApfsVolumeRole::Recovery | ApfsVolumeRole::VM => return false,
		_ => {}
	}

	// Hide specific mount points
	if mount_str.starts_with("/System/Volumes/Preboot")
		|| mount_str.starts_with("/System/Volumes/VM")
		|| mount_str.starts_with("/System/Volumes/Hardware")
		|| mount_str.starts_with("/System/Volumes/Update")
		|| mount_str.starts_with("/System/Volumes/xarts")
		|| mount_str.starts_with("/System/Volumes/iSCPreboot")
	{
		return false;
	}

	// Hide iOS Simulator volumes
	if mount_str.starts_with("/Library/Developer/CoreSimulator") {
		return false;
	}

	// Hide home autofs mounts (e.g., /System/Volumes/Data/home)
	if name.to_lowercase() == "home" && mount_str.ends_with("/home") {
		debug!(
			"VISIBILITY: Hiding home volume: name='{}' mount='{}'",
			name, mount_str
		);
		return false;
	}

	// Hide snapshot mounts (usually contain @ symbol)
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

	// Hide the root "/" volume if it's a system volume (prefer showing Data volume instead)
	// The Data volume is where actual user files live in modern macOS
	if mount_str.as_ref() == "/" && matches!(role, ApfsVolumeRole::System) {
		return false;
	}

	true
}

/// Get volume space information (platform-specific implementation needed)
fn get_volume_space_info(mount_point: &PathBuf) -> VolumeResult<(u64, u64)> {
	// This would need platform-specific implementation
	// For now, return zeros as placeholder
	#[cfg(target_os = "macos")]
	{
		use std::process::Command;

		let output = Command::new("df")
			.args(["-k", mount_point.to_str().unwrap_or("/")])
			.output()
			.map_err(|e| VolumeError::platform(format!("Failed to run df: {}", e)))?;

		if !output.status.success() {
			return Ok((0, 0));
		}

		let df_stdout = String::from_utf8_lossy(&output.stdout);
		for line in df_stdout.lines().skip(1) {
			let fields: Vec<&str> = line.split_whitespace().collect();
			if fields.len() >= 4 {
				let total_kb = fields[1].parse::<u64>().unwrap_or(0);
				let available_kb = fields[3].parse::<u64>().unwrap_or(0);
				return Ok((total_kb * 1024, available_kb * 1024));
			}
		}
	}

	Ok((0, 0))
}

/// APFS filesystem handler
pub struct ApfsHandler;

impl ApfsHandler {
	pub fn new() -> Self {
		Self
	}

	/// Check if two paths are on the same APFS container
	pub async fn same_physical_storage(
		&self,
		path1: &std::path::Path,
		path2: &std::path::Path,
	) -> bool {
		// Resolve paths to actual storage locations (handle firmlinks)
		let resolved_path1 = self.resolve_apfs_path(path1).await;
		let resolved_path2 = self.resolve_apfs_path(path2).await;

		// Get APFS container information for both paths
		if let (Ok(container1), Ok(container2)) = (
			self.get_container_for_path(&resolved_path1).await,
			self.get_container_for_path(&resolved_path2).await,
		) {
			// Same container = same physical storage
			return container1.container_id == container2.container_id;
		}

		false
	}

	/// Resolve APFS path through firmlinks
	async fn resolve_apfs_path(&self, path: &std::path::Path) -> PathBuf {
		let canonical_path = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
		let path_str = canonical_path.to_string_lossy();

		// Handle common firmlinks to /System/Volumes/Data
		if path_str.starts_with("/Users/") {
			return PathBuf::from(format!("/System/Volumes/Data{}", path_str));
		}
		if path_str.starts_with("/Applications/")
			&& !path_str.starts_with("/Applications/Utilities/")
		{
			return PathBuf::from(format!("/System/Volumes/Data{}", path_str));
		}
		if path_str.starts_with("/Library/") && !path_str.starts_with("/Library/Apple/") {
			return PathBuf::from(format!("/System/Volumes/Data{}", path_str));
		}
		if path_str.starts_with("/tmp/") {
			return PathBuf::from(format!("/System/Volumes/Data{}", path_str));
		}
		if path_str.starts_with("/var/") && !path_str.starts_with("/var/db/") {
			return PathBuf::from(format!("/System/Volumes/Data{}", path_str));
		}
		// /private contains etc, tmp, var subdirectories on the Data volume
		// When /tmp symlink canonicalizes, it becomes /private/tmp
		if path_str.starts_with("/private/") {
			return PathBuf::from(format!("/System/Volumes/Data{}", path_str));
		}

		canonical_path
	}

	/// Get APFS container information for a path
	async fn get_container_for_path(&self, path: &std::path::Path) -> VolumeResult<ApfsContainer> {
		// Get all containers and find the one containing this path
		let containers = detect_containers().await?;

		for container in containers {
			for volume in &container.volumes {
				if let Some(mount_point) = &volume.mount_point {
					if path.starts_with(mount_point) {
						return Ok(container);
					}
				}
			}
		}

		Err(VolumeError::platform(
			"Path not found in any APFS container".to_string(),
		))
	}
}

#[async_trait::async_trait]
impl super::FilesystemHandler for ApfsHandler {
	async fn enhance_volume(&self, volume: &mut Volume) -> VolumeResult<()> {
		// APFS volumes should already have container info from detection
		// Could add additional APFS-specific metadata here if needed
		Ok(())
	}

	async fn same_physical_storage(
		&self,
		path1: &std::path::Path,
		path2: &std::path::Path,
	) -> bool {
		self.same_physical_storage(path1, path2).await
	}

	fn get_copy_strategy(&self) -> Box<dyn crate::ops::files::copy::strategy::CopyStrategy> {
		// Use fast copy strategy for APFS (leverages copy-on-write)
		Box::new(crate::ops::files::copy::strategy::FastCopyStrategy)
	}

	fn contains_path(&self, volume: &crate::volume::types::Volume, path: &std::path::Path) -> bool {
		// Check primary mount point
		if path.starts_with(&volume.mount_point) {
			return true;
		}

		// Check additional mount points
		if volume.mount_points.iter().any(|mp| path.starts_with(mp)) {
			return true;
		}

		// APFS-specific: Check path mappings (firmlinks)
		for mapping in &volume.path_mappings {
			if path.starts_with(&mapping.virtual_path) {
				// Convert virtual path to actual path and check if it's on this volume
				if let Ok(relative_path) = path.strip_prefix(&mapping.virtual_path) {
					let actual_path = mapping.actual_path.join(relative_path);
					if actual_path.starts_with(&volume.mount_point) {
						return true;
					}
				}
			}
		}

		false
	}
}

/// Generate macOS path mappings for firmlinks
pub fn generate_macos_path_mappings() -> Vec<PathMapping> {
	vec![
		PathMapping {
			virtual_path: PathBuf::from("/Users"),
			actual_path: PathBuf::from("/System/Volumes/Data/Users"),
		},
		PathMapping {
			virtual_path: PathBuf::from("/Applications"),
			actual_path: PathBuf::from("/System/Volumes/Data/Applications"),
		},
		PathMapping {
			virtual_path: PathBuf::from("/Library"),
			actual_path: PathBuf::from("/System/Volumes/Data/Library"),
		},
		PathMapping {
			virtual_path: PathBuf::from("/tmp"),
			actual_path: PathBuf::from("/System/Volumes/Data/tmp"),
		},
		PathMapping {
			virtual_path: PathBuf::from("/var"),
			actual_path: PathBuf::from("/System/Volumes/Data/var"),
		},
		// /private is a firmlink that contains etc, tmp, var
		// When /tmp canonicalizes, it becomes /private/tmp
		PathMapping {
			virtual_path: PathBuf::from("/private"),
			actual_path: PathBuf::from("/System/Volumes/Data/private"),
		},
	]
}

#[cfg(test)]
mod tests {
	use std::path::Path;

	use super::*;

	#[test]
	fn test_extract_bytes_from_line() {
		assert_eq!(
			extract_bytes_from_line("Size (Capacity Ceiling): 994662584320 B (994.7 GB)"),
			Some(994662584320)
		);
		assert_eq!(
			extract_bytes_from_line("Capacity Consumed: 821093748736 B (821.1 GB)"),
			Some(821093748736)
		);
		assert_eq!(extract_bytes_from_line("No bytes here"), None);
	}

	#[test]
	fn test_extract_role_from_line() {
		assert_eq!(
			extract_role_from_line("APFS Volume Disk (Role): disk3s5 (Data)"),
			Some("Data".to_string())
		);
		assert_eq!(
			extract_role_from_line("APFS Volume Disk (Role): disk3s1 (System)"),
			Some("System".to_string())
		);
	}

	#[test]
	fn test_extract_name_from_line() {
		assert_eq!(
			extract_name_from_line("Name: Data (Case-insensitive)"),
			Some("Data".to_string())
		);
		assert_eq!(
			extract_name_from_line("Name: Macintosh HD (Case-insensitive)"),
			Some("Macintosh HD".to_string())
		);
	}

	#[test]
	fn test_extract_mount_point_from_line() {
		assert_eq!(
			extract_mount_point_from_line("Mount Point: /System/Volumes/Data"),
			Some("/System/Volumes/Data".to_string())
		);
		assert_eq!(
			extract_mount_point_from_line("Mount Point: Not Mounted"),
			None
		);
	}

	#[test]
	fn test_parse_apfs_role() {
		assert_eq!(parse_apfs_role("System"), ApfsVolumeRole::System);
		assert_eq!(parse_apfs_role("Data"), ApfsVolumeRole::Data);
		assert_eq!(parse_apfs_role("Preboot"), ApfsVolumeRole::Preboot);
		assert_eq!(parse_apfs_role("Recovery"), ApfsVolumeRole::Recovery);
		assert_eq!(parse_apfs_role("VM"), ApfsVolumeRole::VM);
		assert_eq!(
			parse_apfs_role("Custom"),
			ApfsVolumeRole::Other("custom".to_string())
		);
	}

	/// Output of `diskutil apfs list` on macOS 14 with one internal container and one
	/// external one, trimmed to the lines the parser reads plus a few it must ignore.
	const DISKUTIL_APFS_LIST: &str = r#"APFS Containers (2 found)
|
+-- Container disk3 55E8C6B4-C7AC-48F5-B67A-A4B765DE3F41
    ====================================================
    APFS Container Reference:     disk3
    Size (Capacity Ceiling):      994662584320 B (994.7 GB)
    Capacity In Use By Volumes:   853884600320 B (853.9 GB) (85.8% used)
    Capacity Not Allocated:       140777984000 B (140.8 GB) (14.2% free)
    |
    +-< Physical Store disk0s2 138391DF-DFE1-4AF1-ADAD-65B5A50334FA
    |   -----------------------------------------------------------
    |   APFS Physical Store Disk:   disk0s2
    |   Size:                       994662584320 B (994.7 GB)
    |
    +-> Volume disk3s1 9D3F3A1E-0000-4E1B-8C31-5F1D7E33AA01
    |   ---------------------------------------------------
    |   APFS Volume Disk (Role):   disk3s1 (System)
    |   Name:                      Macintosh HD (Case-insensitive)
    |   Mount Point:               /System/Volumes/Update/mnt1
    |   Capacity Consumed:         11038105600 B (11.0 GB)
    |   Sealed:                    Yes
    |   FileVault:                 Yes (Unlocked)
    |   Encrypted:                 No
    |   |
    |   Snapshot:                  F2E1A0B9-1111-4C2A-9B44-0A7C6E5D4F33
    |   Snapshot Name:             com.apple.os.update-0123456789ABCDEF
    |   Snapshot Disk:             disk3s1s1
    |   Snapshot Mount Point:      /
    |   Snapshot Sealed:           Yes
    |
    +-> Volume disk3s5 589962A3-6036-4CAA-BE8E-0E90B5921035
    |   ---------------------------------------------------
    |   APFS Volume Disk (Role):   disk3s5 (Data)
    |   Name:                      Data (Case-insensitive)
    |   Mount Point:               /System/Volumes/Data
    |   Capacity Consumed:         821093748736 B (821.1 GB)
    |   Sealed:                    No
    |   FileVault:                 Yes (Unlocked)
    |
    +-> Volume disk3s2 0B7E2C55-2222-4F3D-A1B2-C3D4E5F60718
    |   ---------------------------------------------------
    |   APFS Volume Disk (Role):   disk3s2 (Preboot)
    |   Name:                      Preboot (Case-insensitive)
    |   Mount Point:               /System/Volumes/Preboot
    |   Capacity Consumed:         7012345856 B (7.0 GB)
    |   Sealed:                    No
    |   FileVault:                 No
    |
    +-> Volume disk3s6 7A8B9C0D-3333-4E5F-8A9B-0C1D2E3F4A5B
        ---------------------------------------------------
        APFS Volume Disk (Role):   disk3s6 (VM)
        Name:                      VM (Case-insensitive)
        Mount Point:               Not Mounted
        Capacity Consumed:         20480 B (20.5 KB)
        Sealed:                    No
        FileVault:                 No

+-- Container disk5 AA11BB22-CC33-DD44-EE55-FF6677889900
    ====================================================
    APFS Container Reference:     disk5
    Size (Capacity Ceiling):      500107862016 B (500.1 GB)
    Capacity In Use By Volumes:   120000000000 B (120.0 GB) (24.0% used)
    Capacity Not Allocated:       380107862016 B (380.1 GB) (76.0% free)
    |
    +-< Physical Store disk4s2 12345678-AAAA-BBBB-CCCC-DDDDEEEEFFFF
    |   -----------------------------------------------------------
    |   APFS Physical Store Disk:   disk4s2
    |
    +-> Volume disk5s1 99887766-5544-3322-1100-AABBCCDDEEFF
        ---------------------------------------------------
        APFS Volume Disk (Role):   disk5s1 (No specific role)
        Name:                      Backup (Case-sensitive)
        Mount Point:               /Volumes/Backup
        Capacity Consumed:         120000000000 B (120.0 GB)
        Sealed:                    No
        FileVault:                 No
"#;

	#[test]
	fn parses_every_container_and_volume_from_diskutil() {
		let containers = parse_apfs_list_output(DISKUTIL_APFS_LIST).unwrap();
		assert_eq!(containers.len(), 2);

		let internal = &containers[0];
		assert_eq!(internal.container_id, "disk3");
		assert_eq!(internal.uuid, "55E8C6B4-C7AC-48F5-B67A-A4B765DE3F41");
		assert_eq!(internal.physical_store, "disk0s2");
		assert_eq!(internal.total_capacity, 994662584320);
		assert_eq!(internal.capacity_in_use, 853884600320);
		assert_eq!(internal.capacity_free, 140777984000);
		assert_eq!(internal.volumes.len(), 4);

		let system = &internal.volumes[0];
		assert_eq!(system.disk_id, "disk3s1");
		assert_eq!(system.role, ApfsVolumeRole::System);
		assert_eq!(system.name, "Macintosh HD");
		assert_eq!(
			system.mount_point,
			Some(PathBuf::from("/System/Volumes/Update/mnt1"))
		);
		assert_eq!(system.snapshot_mount_point, Some(PathBuf::from("/")));
		assert_eq!(system.capacity_consumed, 11038105600);
		assert!(system.sealed);
		assert!(system.filevault);

		let data = &internal.volumes[1];
		assert_eq!(data.role, ApfsVolumeRole::Data);
		assert_eq!(data.name, "Data");
		assert_eq!(
			data.mount_point,
			Some(PathBuf::from("/System/Volumes/Data"))
		);
		assert_eq!(data.snapshot_mount_point, None);
		assert!(!data.sealed);
		assert!(data.filevault);

		assert_eq!(internal.volumes[2].role, ApfsVolumeRole::Preboot);
		assert!(!internal.volumes[2].filevault);
		assert_eq!(internal.volumes[3].role, ApfsVolumeRole::VM);
		assert_eq!(internal.volumes[3].mount_point, None);

		let external = &containers[1];
		assert_eq!(external.container_id, "disk5");
		assert_eq!(external.physical_store, "disk4s2");
		assert_eq!(external.physical_stores, ["disk4s2"]);
		assert_eq!(external.volumes.len(), 1);
		assert_eq!(external.volumes[0].name, "Backup");
		assert_eq!(
			external.volumes[0].role,
			ApfsVolumeRole::Other("no specific role".to_string())
		);
	}

	#[test]
	fn a_fusion_drive_has_two_physical_stores() {
		let second = "    +-< Physical Store disk1s2 98765432-AAAA-BBBB-CCCC-DDDDEEEEFFFF\n";
		let list = DISKUTIL_APFS_LIST.replacen(
			"    +-> Volume disk3s1 ",
			&format!("{second}    |\n    +-> Volume disk3s1 "),
			1,
		);
		let container = parse_apfs_list_output(&list).unwrap().remove(0);
		assert_eq!(container.physical_stores, ["disk0s2", "disk1s2"]);
		assert_eq!(container.physical_store, "disk0s2");
	}

	/// The text of `diskutil info` for a whole disk, trimmed to the lines the parser reads.
	fn info(protocol: &str, solid_state: &str) -> String {
		format!(
			"   Protocol:                  {protocol}\n   Solid State:               {solid_state}\n"
		)
	}

	#[test]
	fn an_apfs_volume_has_the_signals_of_the_disk_below_its_container() {
		use crate::volume::medium::{conclude, ClassConfidence::*};
		use crate::volume::types::DiskType;

		let ask = |disk: &str| match disk {
			"disk0" => Some(info("Apple Fabric", "Yes")),
			"disk1" => Some(info("SATA", "No")),
			"disk4" => Some(info("USB", "Info not available")),
			"disk6" => Some(info("Disk Image", "Yes")),
			// The synthesized disk and the volume are the wrong ones to ask.
			_ => None,
		};
		let signals = |stores: &[&str]| {
			let stores: Vec<String> = stores.iter().map(|store| store.to_string()).collect();
			disk_signals(&stores, ask)
		};
		let class = |stores: &[&str]| conclude(&signals(stores));
		// Measured on macOS 26: the internal volume said "Unknown" with no metadata.
		assert_eq!(class(&["disk0s2"]), (DiskType::SSD, High));
		assert_eq!(
			signals(&["disk0s2"]),
			[
				ClassSignal::Transport {
					name: "Apple Fabric".into()
				},
				ClassSignal::NonRotational
			]
		);
		assert_eq!(class(&["disk4s2"]), (DiskType::Unknown, Unknown));
		// A disk image shows that it is one.
		assert!(matches!(
			signals(&["disk6s1"])[0],
			ClassSignal::VirtualDisk { .. }
		));
		assert_eq!(class(&["disk0s2", "disk1s2"]), (DiskType::HDD, Low));
		assert_eq!(signals(&["disk9s1"]), [ClassSignal::NoMetadata]);
		assert_eq!(signals(&[]), [ClassSignal::NoMetadata]);
	}

	#[test]
	fn a_partition_leads_to_its_whole_disk() {
		for (partition, disk) in [
			("disk0s2", "disk0"),
			("/dev/disk12s1s1", "disk12"),
			("disk4", "disk4"),
			("nothing", "nothing"),
		] {
			assert_eq!(whole_disk(partition), disk, "{partition}");
		}
	}

	#[test]
	fn parser_ignores_malformed_headers_and_empty_output() {
		assert!(parse_apfs_list_output("").unwrap().is_empty());
		let output = "+-- Container disk9\n    +-> Volume disk9s1\n    Name: Orphan\n";
		assert!(parse_apfs_list_output(output).unwrap().is_empty());
	}

	#[test]
	fn extract_helpers_reject_lines_without_their_marker() {
		assert_eq!(extract_role_from_line("no parentheses"), None);
		assert_eq!(extract_role_from_line("closing ) before ("), None);
		assert_eq!(extract_name_from_line("no marker"), None);
		assert_eq!(
			extract_name_from_line("Name: Untitled"),
			Some("Untitled".to_string())
		);
		assert_eq!(extract_mount_point_from_line("nothing"), None);
		assert_eq!(extract_bytes_from_line("12 GB"), None);
	}

	fn detection_config(include_system: bool) -> VolumeDetectionConfig {
		VolumeDetectionConfig {
			include_system,
			..Default::default()
		}
	}

	#[test]
	fn an_external_volume_stays_the_same_under_another_mount_point() {
		let device_id = Uuid::new_v4();
		let backup = |mount_point: &str| {
			let list = DISKUTIL_APFS_LIST.replace("/Volumes/Backup", mount_point);
			let container = parse_apfs_list_output(&list).unwrap().remove(1);
			containers_to_volumes(container, device_id, &detection_config(true))
				.unwrap()
				.remove(0)
		};
		let first = backup("/Volumes/Backup");
		let second = backup("/Volumes/Backup 1");
		assert_eq!(second.mount_point, PathBuf::from("/Volumes/Backup 1"));
		assert_eq!(second.fingerprint, first.fingerprint);
		assert_eq!(second.id, first.id);
	}

	#[test]
	fn containers_become_volumes_with_roles_mapped_to_types() {
		use crate::volume::types::{MountType, VolumeType};

		let containers = parse_apfs_list_output(DISKUTIL_APFS_LIST).unwrap();
		let device_id = Uuid::new_v4();

		let all = containers_to_volumes(containers[0].clone(), device_id, &detection_config(true))
			.unwrap();
		// The unmounted VM volume is skipped.
		assert_eq!(all.len(), 3);

		let root = all
			.iter()
			.find(|v| v.mount_point == PathBuf::from("/"))
			.unwrap();
		assert_eq!(root.volume_type, VolumeType::System);
		assert_eq!(root.mount_type, MountType::System);
		assert!(
			!root.is_user_visible,
			"the sealed system snapshot is hidden"
		);
		assert!(root.is_read_only);
		assert_eq!(
			root.mount_points,
			vec![
				PathBuf::from("/"),
				PathBuf::from("/System/Volumes/Update/mnt1")
			]
		);
		assert_eq!(root.hardware_id.as_deref(), Some("disk3s1"));
		assert_eq!(root.file_system, FileSystem::APFS);
		assert!(root.path_mappings.is_empty());

		let data = all
			.iter()
			.find(|v| v.mount_point == PathBuf::from("/System/Volumes/Data"))
			.unwrap();
		assert_eq!(data.volume_type, VolumeType::Primary);
		assert!(data.is_user_visible);
		assert!(data.auto_track_eligible);
		assert_eq!(data.display_name.as_deref(), Some("Macintosh HD"));
		assert_eq!(data.path_mappings, generate_macos_path_mappings());
		assert_eq!(data.apfs_container.as_ref().unwrap().container_id, "disk3");
		// The id derives from the fingerprint, so detection runs agree on it.
		let again =
			containers_to_volumes(containers[0].clone(), device_id, &detection_config(true))
				.unwrap();
		assert!(again.iter().any(|v| v.id == data.id));

		let preboot = all
			.iter()
			.find(|v| v.mount_point == PathBuf::from("/System/Volumes/Preboot"))
			.unwrap();
		assert!(!preboot.is_user_visible);
		assert!(!preboot.auto_track_eligible);

		let user_only =
			containers_to_volumes(containers[0].clone(), device_id, &detection_config(false))
				.unwrap();
		assert_eq!(user_only.len(), 1);
		assert_eq!(
			user_only[0].mount_point,
			PathBuf::from("/System/Volumes/Data")
		);

		let external =
			containers_to_volumes(containers[1].clone(), device_id, &detection_config(false))
				.unwrap();
		assert_eq!(external.len(), 1);
		assert_eq!(external[0].volume_type, VolumeType::External);
		assert_eq!(external[0].mount_type, MountType::External);
		assert_eq!(external[0].display_name.as_deref(), Some("Backup"));
		assert!(!external[0].auto_track_eligible);
	}

	#[test]
	fn roles_map_to_mount_and_volume_types() {
		use crate::volume::types::{MountType, VolumeType};

		let cases = [
			(
				ApfsVolumeRole::System,
				"/",
				MountType::System,
				VolumeType::System,
			),
			(
				ApfsVolumeRole::Data,
				"/System/Volumes/Data",
				MountType::System,
				VolumeType::Primary,
			),
			(
				ApfsVolumeRole::Preboot,
				"/System/Volumes/Preboot",
				MountType::System,
				VolumeType::System,
			),
			(
				ApfsVolumeRole::Recovery,
				"/System/Volumes/Recovery",
				MountType::System,
				VolumeType::System,
			),
			(
				ApfsVolumeRole::VM,
				"/System/Volumes/VM",
				MountType::System,
				VolumeType::System,
			),
			(
				ApfsVolumeRole::Other("x".into()),
				"/Volumes/Card",
				MountType::External,
				VolumeType::External,
			),
			(
				ApfsVolumeRole::Other("x".into()),
				"/Users/shared",
				MountType::System,
				VolumeType::Secondary,
			),
		];
		for (role, mount, mount_type, volume_type) in cases {
			let mount = PathBuf::from(mount);
			assert_eq!(determine_mount_type(&role, &mount), mount_type, "{role:?}");
			assert_eq!(classify_volume_type(&role, &mount), volume_type, "{role:?}");
		}
	}

	#[test]
	fn user_visibility_hides_system_helpers_snapshots_and_cryptexes() {
		let other = ApfsVolumeRole::Other("none".into());
		let hidden = [
			(
				"/System/Volumes/Preboot",
				ApfsVolumeRole::Preboot,
				"Preboot",
			),
			("/Volumes/Recovery", ApfsVolumeRole::Recovery, "Recovery"),
			("/System/Volumes/VM", ApfsVolumeRole::VM, "VM"),
			("/System/Volumes/Hardware", other.clone(), "Hardware"),
			("/System/Volumes/Update", other.clone(), "Update"),
			("/System/Volumes/xarts", other.clone(), "xarts"),
			("/System/Volumes/iSCPreboot", other.clone(), "iSCPreboot"),
			(
				"/Library/Developer/CoreSimulator/Volumes/iOS_21A",
				other.clone(),
				"iOS",
			),
			("/System/Volumes/Data/home", other.clone(), "Home"),
			(
				"/Volumes/com.apple.TimeMachine.localsnapshots/@2024",
				other.clone(),
				"Snap",
			),
			(
				"/private/var/run/com.apple.security.cryptexd/mnt/1",
				other.clone(),
				"Cryptex",
			),
			("/", ApfsVolumeRole::System, "Macintosh HD"),
		];
		for (mount, role, name) in hidden {
			assert!(
				!should_be_user_visible(&PathBuf::from(mount), &role, name),
				"{mount} should be hidden"
			);
		}

		let visible = [
			("/System/Volumes/Data", ApfsVolumeRole::Data, "Data"),
			("/Volumes/Backup", other.clone(), "Backup"),
			("/", ApfsVolumeRole::Data, "Legacy"),
		];
		for (mount, role, name) in visible {
			assert!(
				should_be_user_visible(&PathBuf::from(mount), &role, name),
				"{mount} should be visible"
			);
		}
	}

	#[tokio::test]
	async fn firmlinked_paths_resolve_into_the_data_volume() {
		let handler = ApfsHandler::new();
		let cases = [
			(
				"/Users/alice/Documents",
				"/System/Volumes/Data/Users/alice/Documents",
			),
			(
				"/Applications/Safari.app",
				"/System/Volumes/Data/Applications/Safari.app",
			),
			(
				"/Applications/Utilities/Terminal.app",
				"/Applications/Utilities/Terminal.app",
			),
			("/Library/Fonts", "/System/Volumes/Data/Library/Fonts"),
			("/Library/Apple/usr", "/Library/Apple/usr"),
			("/var/folders/x", "/System/Volumes/Data/var/folders/x"),
			("/var/db/receipts", "/var/db/receipts"),
			(
				"/private/etc/hosts",
				"/System/Volumes/Data/private/etc/hosts",
			),
			("/opt/homebrew", "/opt/homebrew"),
		];
		for (path, expected) in cases {
			let path = PathBuf::from(path);
			if path.exists() {
				continue;
			}
			assert_eq!(
				handler.resolve_apfs_path(&path).await,
				PathBuf::from(expected),
				"{}",
				path.display()
			);
		}
	}

	#[test]
	fn contains_path_follows_firmlink_mappings() {
		use super::super::FilesystemHandler;

		let mut volume = Volume::new(
			Uuid::new_v4(),
			crate::volume::types::VolumeFingerprint::from_hex("abc"),
			"Data".into(),
			PathBuf::from("/System/Volumes/Data"),
		);
		volume.path_mappings = generate_macos_path_mappings();
		volume.mount_points = vec![PathBuf::from("/Volumes/Alias")];
		let handler = ApfsHandler::new();

		assert!(handler.contains_path(&volume, Path::new("/System/Volumes/Data/Users")));
		assert!(handler.contains_path(&volume, Path::new("/Volumes/Alias/file")));
		assert!(handler.contains_path(&volume, Path::new("/Users/alice/notes.txt")));
		assert!(handler.contains_path(&volume, Path::new("/private/tmp/x")));
		assert!(!handler.contains_path(&volume, Path::new("/opt/homebrew")));

		volume.path_mappings = vec![PathMapping {
			virtual_path: PathBuf::from("/Elsewhere"),
			actual_path: PathBuf::from("/Volumes/Other"),
		}];
		assert!(!handler.contains_path(&volume, Path::new("/Elsewhere/file")));
	}

	#[tokio::test]
	async fn handler_reports_fast_copy_and_leaves_volumes_unchanged() {
		use super::super::FilesystemHandler;

		let handler = ApfsHandler::new();
		let _strategy = handler.get_copy_strategy();
		let mut volume = Volume::new(
			Uuid::new_v4(),
			crate::volume::types::VolumeFingerprint::from_hex("abc"),
			"Data".into(),
			PathBuf::from("/"),
		);
		handler.enhance_volume(&mut volume).await.unwrap();
		assert_eq!(volume.name, "Data");
		assert!(get_volume_space_info(&PathBuf::from("/")).is_ok());
	}
}
