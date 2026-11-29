//! Filesystem-specific volume detection and optimization

pub mod apfs;
pub mod generic;

#[cfg(target_os = "linux")]
pub mod btrfs;

#[cfg(target_os = "linux")]
pub mod zfs;

#[cfg(target_os = "windows")]
pub mod refs;

#[cfg(target_os = "windows")]
pub mod ntfs;

use crate::volume::{
	error::VolumeResult,
	types::{FileSystem, Volume},
};
use std::path::Path;

/// Trait for filesystem-specific volume enhancement
#[async_trait::async_trait]
pub trait FilesystemHandler: Send + Sync {
	/// Enhance a volume with filesystem-specific capabilities
	async fn enhance_volume(&self, volume: &mut Volume) -> VolumeResult<()>;

	/// Check if two paths are on the same physical storage for this filesystem
	async fn same_physical_storage(&self, path1: &Path, path2: &Path) -> bool;

	/// Get the optimal copy strategy for this filesystem
	fn get_copy_strategy(&self) -> Box<dyn crate::ops::files::copy::strategy::CopyStrategy>;

	/// Check if a path is contained within a volume (filesystem-specific logic)
	/// This allows each filesystem to implement custom path resolution logic
	fn contains_path(&self, volume: &Volume, path: &Path) -> bool;
}

/// Get the appropriate filesystem handler for a given filesystem type
pub fn get_filesystem_handler(filesystem: &FileSystem) -> Box<dyn FilesystemHandler> {
	match filesystem {
		FileSystem::APFS => Box::new(apfs::ApfsHandler::new()),

		#[cfg(target_os = "linux")]
		FileSystem::Btrfs => Box::new(btrfs::BtrfsHandler::new()),

		#[cfg(target_os = "linux")]
		FileSystem::ZFS => Box::new(zfs::ZfsHandler::new()),

		#[cfg(target_os = "windows")]
		FileSystem::ReFS => Box::new(refs::RefsHandler::new()),

		#[cfg(target_os = "windows")]
		FileSystem::NTFS => Box::new(ntfs::NtfsHandler::new()),

		_ => Box::new(generic::GenericFilesystemHandler),
	}
}

/// Check if two paths are on the same physical storage using filesystem-specific logic
pub async fn same_physical_storage(path1: &Path, path2: &Path, filesystem: &FileSystem) -> bool {
	let handler = get_filesystem_handler(filesystem);
	handler.same_physical_storage(path1, path2).await
}

/// Get the optimal copy strategy for a filesystem
pub fn get_copy_strategy(
	filesystem: &FileSystem,
) -> Box<dyn crate::ops::files::copy::strategy::CopyStrategy> {
	let handler = get_filesystem_handler(filesystem);
	handler.get_copy_strategy()
}

/// Check if a path is contained within a volume using filesystem-specific logic
pub fn contains_path(volume: &Volume, path: &Path) -> bool {
	let handler = get_filesystem_handler(&volume.file_system);
	handler.contains_path(volume, path)
}

/// Get the stable volume GUID path (e.g. `\\?\Volume{guid}\`) for the volume containing `path`.
///
/// Uses `GetVolumePathNameW` to resolve the mount point root, then
/// `GetVolumeNameForVolumeMountPointW` to retrieve the stable GUID.
/// Returns `None` if either API call fails.
#[cfg(windows)]
pub(crate) fn volume_guid(path: &Path) -> Option<String> {
	use std::ffi::OsString;
	use std::os::windows::ffi::{OsStrExt, OsStringExt};
	use windows_sys::Win32::Storage::FileSystem::{
		GetVolumeNameForVolumeMountPointW, GetVolumePathNameW,
	};

	let wide: Vec<u16> = path
		.as_os_str()
		.encode_wide()
		.chain(std::iter::once(0))
		.collect();

	// Step 1: resolve mount point root (e.g. "C:\")
	let mut root_buf = vec![0u16; 1024];
	if unsafe { GetVolumePathNameW(wide.as_ptr(), root_buf.as_mut_ptr(), root_buf.len() as u32) }
		== 0
	{
		return None;
	}

	// Step 2: get stable volume GUID path
	let mut guid_buf = vec![0u16; 50]; // "\\?\Volume{GUID}\" is ~49 chars
	if unsafe {
		GetVolumeNameForVolumeMountPointW(
			root_buf.as_ptr(),
			guid_buf.as_mut_ptr(),
			guid_buf.len() as u32,
		)
	} == 0
	{
		return None;
	}

	let len = guid_buf
		.iter()
		.position(|&c| c == 0)
		.unwrap_or(guid_buf.len());
	Some(
		OsString::from_wide(&guid_buf[..len])
			.to_string_lossy()
			.into_owned(),
	)
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::volume::types::VolumeFingerprint;
	use std::path::PathBuf;

	fn volume(file_system: FileSystem, mount: &str) -> Volume {
		let mut volume = Volume::new(
			uuid::Uuid::new_v4(),
			VolumeFingerprint::from_hex("abc"),
			"test".into(),
			PathBuf::from(mount),
		);
		volume.file_system = file_system;
		volume
	}

	#[test]
	fn every_filesystem_gets_a_handler_that_checks_mount_points() {
		let filesystems = [
			FileSystem::APFS,
			FileSystem::Btrfs,
			FileSystem::ZFS,
			FileSystem::ReFS,
			FileSystem::NTFS,
			FileSystem::Ext4,
			FileSystem::FAT32,
			FileSystem::ExFAT,
			FileSystem::Other("xfs".into()),
		];
		for file_system in filesystems {
			let mut volume = volume(file_system.clone(), "/mnt/disk");
			volume.mount_points = vec![PathBuf::from("/media/alias")];
			assert!(
				contains_path(&volume, Path::new("/mnt/disk/a/b")),
				"{file_system:?}"
			);
			assert!(
				contains_path(&volume, Path::new("/media/alias/c")),
				"{file_system:?}"
			);
			assert!(
				!contains_path(&volume, Path::new("/mnt/diskette")),
				"{file_system:?}"
			);
			assert!(volume.contains_path(&PathBuf::from("/mnt/disk")));
			let _strategy = get_copy_strategy(&file_system);
		}
	}

	#[tokio::test]
	async fn generic_handler_compares_device_ids() {
		let dir = tempfile::tempdir().unwrap();
		let a = dir.path().join("a");
		let b = dir.path().join("b");
		std::fs::write(&a, b"a").unwrap();
		std::fs::write(&b, b"b").unwrap();
		let other = FileSystem::Other("generic".into());

		#[cfg(unix)]
		assert!(same_physical_storage(&a, &b, &other).await);
		assert!(!same_physical_storage(&a, &dir.path().join("missing"), &other).await);

		let mut vol = volume(other, "/");
		get_filesystem_handler(&FileSystem::Ext4)
			.enhance_volume(&mut vol)
			.await
			.unwrap();
		assert_eq!(vol.name, "test");
	}

	#[test]
	fn volume_utilities_resolve_relative_paths_and_the_deepest_volume() {
		use crate::volume::{util, VolumeExt};

		let mut root = volume(FileSystem::Ext4, "/");
		root.available_space = 100;
		let mut data = volume(FileSystem::Ext4, "/mnt/data");
		data.mount_points = vec![PathBuf::from("/srv/data")];

		assert!(root.has_space(100));
		assert!(!root.has_space(101));
		assert!(VolumeExt::contains_path(&data, Path::new("/mnt/data/x")));
		assert!(util::is_path_on_volume(Path::new("/srv/data/x"), &data));
		assert_eq!(
			util::relative_path_on_volume(Path::new("/mnt/data/a/b"), &data),
			Some(PathBuf::from("a/b"))
		);
		assert_eq!(
			util::relative_path_on_volume(Path::new("/srv/data/c"), &data),
			Some(PathBuf::from("c"))
		);
		assert_eq!(
			util::relative_path_on_volume(Path::new("/opt/x"), &data),
			None
		);

		let volumes = [root.clone(), data.clone()];
		let found =
			util::find_volume_for_path(Path::new("/mnt/data/file"), volumes.iter()).unwrap();
		assert_eq!(found.mount_point, PathBuf::from("/mnt/data"));
		let found = util::find_volume_for_path(Path::new("/etc/hosts"), volumes.iter()).unwrap();
		assert_eq!(found.mount_point, PathBuf::from("/"));
		assert!(util::find_volume_for_path(Path::new("/x"), [data].iter()).is_none());
	}

	#[tokio::test]
	async fn availability_needs_a_mounted_existing_mount_point() {
		use crate::volume::VolumeExt;

		let dir = tempfile::tempdir().unwrap();
		let mut vol = volume(FileSystem::Ext4, dir.path().to_str().unwrap());
		assert!(vol.is_available().await);
		vol.is_mounted = false;
		assert!(!vol.is_available().await);
		vol.is_mounted = true;
		vol.mount_point = dir.path().join("gone");
		assert!(!vol.is_available().await);
	}
}
