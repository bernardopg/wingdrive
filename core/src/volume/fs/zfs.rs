//! ZFS filesystem-specific detection and optimization
//!
//! This module handles ZFS pool and dataset detection and provides ZFS-specific
//! optimizations like clone operations and snapshot-based copies.

use crate::volume::{error::VolumeResult, types::Volume};
use async_trait::async_trait;
use std::path::{Path, PathBuf};
use std::process::Command;
use tokio::task;
use tracing::{debug, warn};

/// Directories that hold `zfs` and `zpool`. A daemon launched outside a login
/// shell (systemd user service, TrueNAS) often lacks them on `PATH`.
const SBIN_DIRS: &[&str] = &["/sbin", "/usr/sbin", "/usr/local/sbin"];

/// First existing `<dir>/<name>`, or the bare name for a `PATH` lookup.
fn resolve_bin(name: &str, dirs: &[&str]) -> PathBuf {
	dirs.iter()
		.map(|dir| Path::new(dir).join(name))
		.find(|path| path.exists())
		.unwrap_or_else(|| PathBuf::from(name))
}

fn zfs_bin() -> &'static Path {
	static BIN: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
	BIN.get_or_init(|| resolve_bin("zfs", SBIN_DIRS))
}

fn zpool_bin() -> &'static Path {
	static BIN: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
	BIN.get_or_init(|| resolve_bin("zpool", SBIN_DIRS))
}

/// ZFS filesystem handler
pub struct ZfsHandler;

impl ZfsHandler {
	pub fn new() -> Self {
		Self
	}

	/// Check if two paths are on the same ZFS pool
	pub async fn same_physical_storage(&self, path1: &Path, path2: &Path) -> bool {
		// Check if both paths are on ZFS datasets in the same pool
		if let (Ok(dataset1), Ok(dataset2)) = (
			self.get_dataset_info(path1).await,
			self.get_dataset_info(path2).await,
		) {
			// Same pool = same physical storage (can use clones)
			return dataset1.pool_name == dataset2.pool_name;
		}

		false
	}

	/// Get ZFS dataset information for a path
	async fn get_dataset_info(&self, path: &Path) -> VolumeResult<ZfsDatasetInfo> {
		let path = path.to_path_buf();

		task::spawn_blocking(move || {
			// Use zfs list to find the dataset containing this path
			let output = Command::new(zfs_bin())
				.args([
					"list",
					"-H",
					"-o",
					"name,mountpoint,used,available,type",
					"-t",
					"filesystem",
				])
				.output()
				.map_err(|e| {
					crate::volume::error::VolumeError::platform(format!(
						"Failed to run zfs list: {}",
						e
					))
				})?;

			if !output.status.success() {
				return Err(crate::volume::error::VolumeError::platform(
					"zfs list command failed".to_string(),
				));
			}

			let output_text = String::from_utf8_lossy(&output.stdout);
			find_dataset_for_path(&output_text, &path)
		})
		.await
		.map_err(|e| {
			crate::volume::error::VolumeError::platform(format!("Task join error: {}", e))
		})?
	}

	/// Get ZFS pool information
	pub async fn get_pool_info(&self, pool_name: &str) -> VolumeResult<ZfsPoolInfo> {
		let pool_name = pool_name.to_string();

		task::spawn_blocking(move || {
			let output = Command::new(zpool_bin())
				.args(["status", "-v", &pool_name])
				.output()
				.map_err(|e| {
					crate::volume::error::VolumeError::platform(format!(
						"Failed to run zpool status: {}",
						e
					))
				})?;

			if !output.status.success() {
				return Err(crate::volume::error::VolumeError::platform(
					"zpool status command failed".to_string(),
				));
			}

			let output_text = String::from_utf8_lossy(&output.stdout);
			parse_zpool_status(&output_text)
		})
		.await
		.map_err(|e| {
			crate::volume::error::VolumeError::platform(format!("Task join error: {}", e))
		})?
	}

	/// Check if ZFS clone operations are supported
	pub async fn supports_clones(&self, path: &Path) -> bool {
		// ZFS always supports clones, but check if the dataset allows it
		if let Ok(dataset_info) = self.get_dataset_info(path).await {
			// Check if clones property is enabled (usually is by default)
			return !dataset_info.readonly;
		}
		false
	}

	/// Get all datasets in a pool
	pub async fn get_pool_datasets(&self, pool_name: &str) -> VolumeResult<Vec<ZfsDatasetInfo>> {
		let pool_name = pool_name.to_string();

		task::spawn_blocking(move || {
			let output = Command::new(zfs_bin())
				.args([
					"list",
					"-H",
					"-r",
					"-o",
					"name,mountpoint,used,available,type",
					"-t",
					"filesystem",
					&pool_name,
				])
				.output()
				.map_err(|e| {
					crate::volume::error::VolumeError::platform(format!(
						"Failed to run zfs list: {}",
						e
					))
				})?;

			if !output.status.success() {
				return Err(crate::volume::error::VolumeError::platform(
					"zfs list command failed".to_string(),
				));
			}

			let output_text = String::from_utf8_lossy(&output.stdout);
			parse_zfs_datasets(&output_text)
		})
		.await
		.map_err(|e| {
			crate::volume::error::VolumeError::platform(format!("Task join error: {}", e))
		})?
	}
}

#[async_trait]
impl super::FilesystemHandler for ZfsHandler {
	async fn enhance_volume(&self, volume: &mut Volume) -> VolumeResult<()> {
		// Add ZFS-specific information like pool and dataset details
		if let Some(mount_point) = volume.mount_point.to_str() {
			if let Ok(dataset_info) = self.get_dataset_info(Path::new(mount_point)).await {
				debug!("Enhanced ZFS volume with dataset info: {:?}", dataset_info);
				// Could store dataset info in volume metadata if needed
			}
		}
		Ok(())
	}

	async fn same_physical_storage(&self, path1: &Path, path2: &Path) -> bool {
		self.same_physical_storage(path1, path2).await
	}

	fn get_copy_strategy(&self) -> Box<dyn crate::ops::files::copy::strategy::CopyStrategy> {
		// Use fast copy strategy for ZFS (can leverage clones)
		Box::new(crate::ops::files::copy::strategy::FastCopyStrategy)
	}

	fn contains_path(&self, volume: &Volume, path: &std::path::Path) -> bool {
		// Check primary mount point
		if path.starts_with(&volume.mount_point) {
			return true;
		}

		// Check additional mount points
		if volume.mount_points.iter().any(|mp| path.starts_with(mp)) {
			return true;
		}

		// TODO: ZFS-specific logic for datasets and pools
		// ZFS datasets can be mounted at arbitrary locations within the same pool
		// This would require checking if paths are within the same ZFS pool
		// even if they have different mount points

		false
	}
}

/// ZFS dataset information
#[derive(Debug, Clone)]
pub struct ZfsDatasetInfo {
	pub name: String,
	pub pool_name: String,
	pub mount_point: Option<PathBuf>,
	pub used_bytes: u64,
	pub available_bytes: u64,
	pub dataset_type: String,
	pub readonly: bool,
}

/// ZFS pool information
#[derive(Debug, Clone)]
pub struct ZfsPoolInfo {
	pub name: String,
	pub state: String,
	pub status: String,
	pub devices: Vec<String>,
	pub errors: u64,
}

/// Find the ZFS dataset that contains a given path
fn find_dataset_for_path(
	zfs_list_output: &str,
	target_path: &Path,
) -> VolumeResult<ZfsDatasetInfo> {
	let mut best_match: Option<ZfsDatasetInfo> = None;
	let mut best_match_len = 0;

	for line in zfs_list_output.lines() {
		let fields: Vec<&str> = line.split('\t').collect();
		if fields.len() >= 5 {
			let name = fields[0];
			let mountpoint = fields[1];
			let used = fields[2];
			let available = fields[3];
			let dataset_type = fields[4];

			if mountpoint != "-" && mountpoint != "legacy" {
				let mount_path = Path::new(mountpoint);
				if target_path.starts_with(mount_path) && mountpoint.len() > best_match_len {
					let pool_name = name.split('/').next().unwrap_or(name).to_string();

					best_match = Some(ZfsDatasetInfo {
						name: name.to_string(),
						pool_name,
						mount_point: Some(mount_path.to_path_buf()),
						used_bytes: parse_zfs_size(used).unwrap_or(0),
						available_bytes: parse_zfs_size(available).unwrap_or(0),
						dataset_type: dataset_type.to_string(),
						readonly: false, // Would need additional property check
					});
					best_match_len = mountpoint.len();
				}
			}
		}
	}

	best_match.ok_or_else(|| {
		crate::volume::error::VolumeError::platform("Path not found in any ZFS dataset".to_string())
	})
}

/// Parse zfs list output to get all datasets
fn parse_zfs_datasets(zfs_list_output: &str) -> VolumeResult<Vec<ZfsDatasetInfo>> {
	let mut datasets = Vec::new();

	for line in zfs_list_output.lines() {
		let fields: Vec<&str> = line.split('\t').collect();
		if fields.len() >= 5 {
			let name = fields[0];
			let mountpoint = fields[1];
			let used = fields[2];
			let available = fields[3];
			let dataset_type = fields[4];

			let pool_name = name.split('/').next().unwrap_or(name).to_string();
			let mount_point = if mountpoint != "-" && mountpoint != "legacy" {
				Some(PathBuf::from(mountpoint))
			} else {
				None
			};

			datasets.push(ZfsDatasetInfo {
				name: name.to_string(),
				pool_name,
				mount_point,
				used_bytes: parse_zfs_size(used).unwrap_or(0),
				available_bytes: parse_zfs_size(available).unwrap_or(0),
				dataset_type: dataset_type.to_string(),
				readonly: false, // Would need additional property check
			});
		}
	}

	Ok(datasets)
}

/// Parse zpool status output
fn parse_zpool_status(status_output: &str) -> VolumeResult<ZfsPoolInfo> {
	let mut name = String::new();
	let mut state = String::new();
	let mut status = String::new();
	let mut devices = Vec::new();
	let mut errors = 0;

	let mut in_config = false;

	for line in status_output.lines() {
		let line = line.trim();

		if line.starts_with("pool:") {
			name = line.strip_prefix("pool:").unwrap_or("").trim().to_string();
		} else if line.starts_with("state:") {
			state = line.strip_prefix("state:").unwrap_or("").trim().to_string();
		} else if line.starts_with("status:") {
			status = line
				.strip_prefix("status:")
				.unwrap_or("")
				.trim()
				.to_string();
		} else if line.starts_with("config:") {
			in_config = true;
		} else if in_config && line.starts_with("errors:") {
			in_config = false;
			if let Some(error_str) = line
				.strip_prefix("errors:")
				.and_then(|s| s.trim().split_whitespace().next())
			{
				errors = error_str.parse().unwrap_or(0);
			}
		} else if in_config && (line.starts_with("/dev/") || line.contains("disk")) {
			// Extract device names from config section
			if let Some(device) = line.split_whitespace().next() {
				if device.starts_with("/dev/") {
					devices.push(device.to_string());
				}
			}
		}
	}

	Ok(ZfsPoolInfo {
		name,
		state,
		status,
		devices,
		errors,
	})
}

/// Parse ZFS size strings like "123K", "456M", "789G"
fn parse_zfs_size(size_str: &str) -> Option<u64> {
	if size_str == "-" || size_str.is_empty() {
		return Some(0);
	}

	let size_str = size_str.trim();
	let (number_part, unit) = if let Some(pos) = size_str.find(char::is_alphabetic) {
		(&size_str[..pos], &size_str[pos..])
	} else {
		(size_str, "")
	};

	let number: f64 = number_part.parse().ok()?;

	// An unknown suffix returns None instead of being read as bytes, which turned "2E"
	// into 2 bytes. `as u64` saturates, so a zettabyte figure caps at u64::MAX.
	let multiplier: f64 = match unit.to_uppercase().as_str() {
		"" | "B" => 1.0,
		"K" => 1024.0,
		"M" => 1024f64.powi(2),
		"G" => 1024f64.powi(3),
		"T" => 1024f64.powi(4),
		"P" => 1024f64.powi(5),
		"E" => 1024f64.powi(6),
		"Z" => 1024f64.powi(7),
		_ => return None,
	};

	Some((number * multiplier) as u64)
}

/// Fetch `zfs list` output once for reuse across multiple volumes
pub async fn fetch_zfs_list_output() -> VolumeResult<String> {
	task::spawn_blocking(|| {
		let output = Command::new(zfs_bin())
			.args([
				"list",
				"-H",
				"-o",
				"name,mountpoint,used,available,type",
				"-t",
				"filesystem",
			])
			.output()
			.map_err(|e| {
				crate::volume::error::VolumeError::platform(format!(
					"Failed to run zfs list: {}",
					e
				))
			})?;

		if !output.status.success() {
			return Err(crate::volume::error::VolumeError::platform(
				"zfs list command failed".to_string(),
			));
		}

		Ok(String::from_utf8_lossy(&output.stdout).to_string())
	})
	.await
	.map_err(|e| crate::volume::error::VolumeError::platform(format!("Task join error: {}", e)))?
}

/// Enhance a volume using pre-fetched `zfs list` output (no subprocess call)
///
/// Also applies ZFS-aware user-visibility rules:
/// - Datasets on known system pools (e.g. `boot-pool` on TrueNAS Scale)
///   are marked as system-level and hidden.
/// - Datasets under known app/container parent paths (e.g. `ix-applications`)
///   are hidden.
///
/// Capacity fix: for pool-root datasets, `df` under-reports Size because it
/// only counts the root dataset's *own* used bytes plus avail. Descendant
/// datasets hold the real data but `df` can't see them from the root. ZFS's
/// `zfs list` exposes the root's `used` property which *does* include
/// descendants, so we override `total_capacity` with `used + available` to
/// reflect the pool's true usable capacity (e.g. 62 TB instead of 15 TB on
/// a 60 TB raidz2 pool that's mostly full of data in child datasets).
pub fn enhance_volume_with_cached_output(volume: &mut Volume, zfs_list_output: &str) {
	if let Some(mount_point) = volume.mount_point.to_str() {
		if let Ok(dataset_info) = find_dataset_for_path(zfs_list_output, Path::new(mount_point)) {
			debug!("Enhanced ZFS volume with dataset info: {:?}", dataset_info);

			// If this volume IS the pool root (dataset name equals pool name),
			// overwrite the df-derived capacity with the pool-wide total from
			// `zfs list`. Only the pool root carries descendant-inclusive
			// `used`, so this correction only applies there — leaf datasets
			// would over-report if we did it for them (each would claim the
			// whole pool's capacity).
			if dataset_info.name == dataset_info.pool_name {
				let pool_total = dataset_info
					.used_bytes
					.saturating_add(dataset_info.available_bytes);
				debug!(
					"ZFS pool root '{}' at {}: overriding total_capacity {} → {} (used={}, avail={})",
					dataset_info.pool_name,
					mount_point,
					volume.total_capacity,
					pool_total,
					dataset_info.used_bytes,
					dataset_info.available_bytes,
				);
				volume.total_capacity = pool_total;
				volume.available_space = dataset_info.available_bytes;
			}

			if is_system_zfs_pool(&dataset_info.pool_name) {
				debug!(
					"VISIBILITY: Hiding ZFS volume on system pool '{}': {}",
					dataset_info.pool_name, mount_point
				);
				volume.is_user_visible = false;
				volume.auto_track_eligible = false;
				volume.volume_type = crate::volume::types::VolumeType::System;
			} else if is_app_managed_dataset(&dataset_info.name) {
				debug!(
					"VISIBILITY: Hiding app-managed ZFS dataset '{}': {}",
					dataset_info.name, mount_point
				);
				volume.is_user_visible = false;
				volume.auto_track_eligible = false;
			}
		}
	}
}

/// Known ZFS pool names that contain the operating system rather than user
/// data. Datasets on these pools are never user-visible.
///
/// TrueNAS Scale uses `boot-pool` for its OS. Other appliances may add more
/// entries here as we encounter them.
fn is_system_zfs_pool(pool_name: &str) -> bool {
	matches!(pool_name, "boot-pool" | "rpool" | "zroot")
}

/// Heuristic: a ZFS dataset is "app-managed" if its hierarchical name
/// contains a segment that identifies it as belonging to a container/app
/// management layer rather than user-visible storage.
///
/// e.g. `pool/ix-applications/releases/plex/volumes/ix_volumes/ix-plex_data`
fn is_app_managed_dataset(dataset_name: &str) -> bool {
	dataset_name.contains("/ix-applications/")
		|| dataset_name.contains("/.ix-apps/")
		|| dataset_name.contains("/docker/")
		|| dataset_name.contains("/containerd/")
}

/// Enhance volume with ZFS-specific information from mount point
pub async fn enhance_volume_from_mount(volume: &mut Volume) -> VolumeResult<()> {
	use super::FilesystemHandler;

	let handler = ZfsHandler;
	handler.enhance_volume(volume).await
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn resolve_bin_prefers_the_first_sbin_dir_that_has_it() {
		let empty = tempfile::tempdir().unwrap();
		let sbin = tempfile::tempdir().unwrap();
		std::fs::write(sbin.path().join("zfs"), b"").unwrap();
		let dirs = [
			empty.path().to_str().unwrap(),
			sbin.path().to_str().unwrap(),
		];

		assert_eq!(resolve_bin("zfs", &dirs), sbin.path().join("zfs"));
		assert_eq!(resolve_bin("zpool", &dirs), PathBuf::from("zpool"));
	}

	#[test]
	fn test_parse_zfs_size() {
		assert_eq!(parse_zfs_size("1024"), Some(1024));
		assert_eq!(parse_zfs_size("1K"), Some(1024));
		assert_eq!(parse_zfs_size("1M"), Some(1024 * 1024));
		assert_eq!(parse_zfs_size("1G"), Some(1024 * 1024 * 1024));
		assert_eq!(
			parse_zfs_size("1.5G"),
			Some((1.5 * 1024.0 * 1024.0 * 1024.0) as u64)
		);
		assert_eq!(parse_zfs_size("-"), Some(0));
	}

	#[test]
	fn test_find_dataset_for_path() {
		let zfs_output = "tank\t/tank\t100M\t900M\tfilesystem\ntank/home\t/home\t50M\t450M\tfilesystem\ntank/var\t/var\t25M\t225M\tfilesystem";

		let dataset = find_dataset_for_path(zfs_output, Path::new("/home/user/file.txt")).unwrap();
		assert_eq!(dataset.name, "tank/home");
		assert_eq!(dataset.pool_name, "tank");
		assert_eq!(dataset.mount_point, Some(PathBuf::from("/home")));
	}

	#[test]
	fn zfs_sizes_cover_every_suffix_zfs_prints() {
		assert_eq!(parse_zfs_size(""), Some(0));
		assert_eq!(parse_zfs_size(" 2K "), Some(2048));
		assert_eq!(parse_zfs_size("512B"), Some(512));
		assert_eq!(parse_zfs_size("1T"), Some(1024u64.pow(4)));
		assert_eq!(parse_zfs_size("1P"), Some(1024u64.pow(5)));
		assert_eq!(parse_zfs_size("2E"), Some(2 * 1024u64.pow(6)));
		assert_eq!(parse_zfs_size("1Z"), Some(u64::MAX));
		assert_eq!(parse_zfs_size("1g"), Some(1024 * 1024 * 1024));
		assert_eq!(parse_zfs_size("3Q"), None);
		assert_eq!(parse_zfs_size("abc"), None);
	}

	const ZFS_LIST: &str = "tank\t/mnt/tank\t40T\t20T\tfilesystem\n\
		tank/media\t/mnt/tank/media\t30T\t20T\tfilesystem\n\
		tank/ix-applications/releases/plex\t/mnt/tank/ix-applications/releases/plex\t1G\t20T\tfilesystem\n\
		tank/legacy\tlegacy\t1G\t20T\tfilesystem\n\
		tank/unmounted\t-\t1G\t20T\tfilesystem\n\
		boot-pool/ROOT/24.04\t/\t3G\t200G\tfilesystem\n\
		short line";

	#[test]
	fn dataset_lookup_prefers_the_deepest_mount() {
		let media = find_dataset_for_path(ZFS_LIST, Path::new("/mnt/tank/media/movies")).unwrap();
		assert_eq!(media.name, "tank/media");
		assert_eq!(media.used_bytes, 30 * 1024u64.pow(4));
		assert_eq!(media.available_bytes, 20 * 1024u64.pow(4));
		assert_eq!(media.dataset_type, "filesystem");
		assert!(!media.readonly);

		let root = find_dataset_for_path(ZFS_LIST, Path::new("/etc")).unwrap();
		assert_eq!(root.pool_name, "boot-pool");

		assert!(find_dataset_for_path("", Path::new("/")).is_err());
		// Component matching: /mnt/tankx is not inside /mnt/tank.
		let only_tank = "tank\t/mnt/tank\t1G\t1G\tfilesystem";
		assert!(find_dataset_for_path(only_tank, Path::new("/mnt/tankx")).is_err());
	}

	#[test]
	fn dataset_listing_keeps_unmounted_datasets_without_a_mount_point() {
		let datasets = parse_zfs_datasets(ZFS_LIST).unwrap();
		assert_eq!(datasets.len(), 6);
		let legacy = datasets.iter().find(|d| d.name == "tank/legacy").unwrap();
		assert_eq!(legacy.mount_point, None);
		assert_eq!(legacy.pool_name, "tank");
		let unmounted = datasets
			.iter()
			.find(|d| d.name == "tank/unmounted")
			.unwrap();
		assert_eq!(unmounted.mount_point, None);
		assert_eq!(
			datasets[0].mount_point.as_deref(),
			Some(Path::new("/mnt/tank"))
		);
		assert!(parse_zfs_datasets("").unwrap().is_empty());
	}

	#[test]
	fn zpool_status_reports_state_devices_and_errors() {
		let status = "  pool: tank
 state: DEGRADED
status: One or more devices could not be used.
config:

	NAME                        STATE     READ WRITE CKSUM
	tank                        DEGRADED     0     0     0
	  raidz2-0                  DEGRADED     0     0     0
	    /dev/disk/by-id/ata-A   ONLINE       0     0     0
	    /dev/sdb                FAULTED      0     0     0
	    sdc                     ONLINE       0     0     0

errors: 3 data errors, use '-v' for a list
";
		let info = parse_zpool_status(status).unwrap();
		assert_eq!(info.name, "tank");
		assert_eq!(info.state, "DEGRADED");
		assert_eq!(info.status, "One or more devices could not be used.");
		assert_eq!(info.devices, vec!["/dev/disk/by-id/ata-A", "/dev/sdb"]);
		assert_eq!(info.errors, 3);

		let healthy = parse_zpool_status(
			"pool: rpool\nstate: ONLINE\nconfig:\nerrors: No known data errors\n",
		)
		.unwrap();
		assert_eq!(healthy.state, "ONLINE");
		assert_eq!(healthy.errors, 0);
		assert!(healthy.devices.is_empty());
	}

	fn zfs_volume(mount: &str) -> Volume {
		let mut volume = Volume::new(
			uuid::Uuid::new_v4(),
			crate::volume::types::VolumeFingerprint::from_hex("abc"),
			"zfs".into(),
			PathBuf::from(mount),
		);
		volume.total_capacity = 15;
		volume.available_space = 5;
		volume.volume_type = crate::volume::types::VolumeType::Secondary;
		volume
	}

	#[test]
	fn cached_output_fixes_pool_root_capacity_and_hides_system_and_app_datasets() {
		let mut root = zfs_volume("/mnt/tank");
		enhance_volume_with_cached_output(&mut root, ZFS_LIST);
		assert_eq!(root.total_capacity, 60 * 1024u64.pow(4));
		assert_eq!(root.available_space, 20 * 1024u64.pow(4));
		assert!(root.is_user_visible);

		let mut leaf = zfs_volume("/mnt/tank/media");
		enhance_volume_with_cached_output(&mut leaf, ZFS_LIST);
		assert_eq!(leaf.total_capacity, 15, "leaf datasets keep the df figure");
		assert!(leaf.is_user_visible);

		let mut app = zfs_volume("/mnt/tank/ix-applications/releases/plex");
		enhance_volume_with_cached_output(&mut app, ZFS_LIST);
		assert!(!app.is_user_visible);
		assert!(!app.auto_track_eligible);
		assert_eq!(app.volume_type, crate::volume::types::VolumeType::Secondary);

		let mut boot = zfs_volume("/");
		enhance_volume_with_cached_output(&mut boot, ZFS_LIST);
		assert!(!boot.is_user_visible);
		assert_eq!(boot.volume_type, crate::volume::types::VolumeType::System);

		let mut elsewhere = zfs_volume("/srv/other");
		elsewhere.mount_point = PathBuf::from("/srv/other");
		enhance_volume_with_cached_output(&mut elsewhere, "");
		assert_eq!(elsewhere.total_capacity, 15);
		assert!(elsewhere.is_user_visible);
	}

	#[test]
	fn system_pools_and_app_datasets_are_recognised() {
		for pool in ["boot-pool", "rpool", "zroot"] {
			assert!(is_system_zfs_pool(pool), "{pool}");
		}
		assert!(!is_system_zfs_pool("tank"));
		for dataset in [
			"tank/ix-applications/releases/x",
			"tank/.ix-apps/app",
			"tank/docker/overlay",
			"tank/containerd/snap",
		] {
			assert!(is_app_managed_dataset(dataset), "{dataset}");
		}
		assert!(!is_app_managed_dataset("tank/media/docker-notes"));
	}

	#[tokio::test]
	async fn handler_matches_mount_points_and_falls_back_without_zfs() {
		use super::super::FilesystemHandler;

		let handler = ZfsHandler::new();
		let mut volume = zfs_volume("/mnt/tank");
		volume.mount_points = vec![PathBuf::from("/tank")];
		assert!(handler.contains_path(&volume, Path::new("/mnt/tank/a")));
		assert!(handler.contains_path(&volume, Path::new("/tank/a")));
		assert!(!handler.contains_path(&volume, Path::new("/srv/a")));
		let _strategy = handler.get_copy_strategy();

		// A missing path is in no dataset, whether or not zfs is installed.
		let missing = Path::new("/nonexistent-wing-zfs/a");
		let same = FilesystemHandler::same_physical_storage(&handler, missing, missing).await;
		if !zfs_bin().exists() {
			assert!(!same);
		}
		assert!(enhance_volume_from_mount(&mut volume).await.is_ok());
	}
}
