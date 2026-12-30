//! Tells a folder of another computer from one on a disk of this computer.
//!
//! SQLite's write-ahead log shares memory between the programs that have a database open. Two
//! computers that open the same network folder share no memory: each would trust its own view of
//! the log, and the database would be damaged without an error.

use std::path::Path;

/// Whether `folder` is on a file system that another computer may write to at the same time.
///
/// FUSE counts as one, because `sshfs`, `rclone` and GlusterFS look the same as a local mount.
/// A folder that cannot be asked about counts as local, as every other database of a library
/// does.
pub(crate) fn is_network_folder(folder: &Path) -> bool {
	ask(folder).unwrap_or(false)
}

/// File systems that computers share, by the number `statfs` gives: linux/magic.h and the
/// headers of the file systems that are not in it.
#[cfg(any(target_os = "linux", target_os = "android"))]
const SHARED: [u32; 15] = [
	0x0000_6969, // NFS
	0x0000_517b, // SMB
	0xff53_4d42, // CIFS
	0xfe53_4d42, // SMB 2 and later
	0x6573_5546, // FUSE
	0x0102_1997, // 9P, also Windows drives in WSL
	0x00c3_6400, // Ceph
	0x5346_414f, // AFS
	0x6b41_4653, // AFS of the kernel
	0x7375_7245, // Coda
	0x7461_636f, // OCFS2
	0x0116_1970, // GFS2
	0x0bd0_0bd0, // Lustre
	0x786f_4256, // VirtualBox shared folders
	0xbacb_acbc, // VMware shared folders
];

#[cfg(unix)]
fn statfs(folder: &Path) -> Option<libc::statfs> {
	use std::os::unix::ffi::OsStrExt;

	let path = std::ffi::CString::new(folder.as_os_str().as_bytes()).ok()?;
	let mut stat = std::mem::MaybeUninit::<libc::statfs>::uninit();
	// SAFETY: `path` ends with NUL and `stat` has room for the one struct written to it.
	if unsafe { libc::statfs(path.as_ptr(), stat.as_mut_ptr()) } != 0 {
		return None;
	}
	// SAFETY: `statfs` returned 0, so it filled `stat`.
	Some(unsafe { stat.assume_init() })
}

#[cfg(any(target_os = "linux", target_os = "android"))]
fn ask(folder: &Path) -> Option<bool> {
	// The type of the field differs between platforms, the number fits in 32 bits on all.
	#[allow(clippy::unnecessary_cast)]
	statfs(folder).map(|stat| SHARED.contains(&(stat.f_type as u32)))
}

#[cfg(any(target_os = "macos", target_os = "ios"))]
fn ask(folder: &Path) -> Option<bool> {
	statfs(folder).map(|stat| stat.f_flags & libc::MNT_LOCAL as u32 == 0)
}

#[cfg(windows)]
fn ask(folder: &Path) -> Option<bool> {
	use std::os::windows::ffi::OsStrExt;
	use windows_sys::Win32::Storage::FileSystem::{GetDriveTypeW, GetVolumePathNameW};

	const DRIVE_REMOTE: u32 = 4;
	let path: Vec<u16> = folder.as_os_str().encode_wide().chain([0]).collect();
	let mut root = vec![0_u16; path.len().max(260) + 1];
	// SAFETY: `path` ends with NUL, and the length given is that of `root`.
	let found = unsafe { GetVolumePathNameW(path.as_ptr(), root.as_mut_ptr(), root.len() as u32) };
	// SAFETY: the call above ended `root` with NUL.
	(found != 0).then(|| unsafe { GetDriveTypeW(root.as_ptr()) } == DRIVE_REMOTE)
}

#[cfg(not(any(unix, windows)))]
fn ask(_folder: &Path) -> Option<bool> {
	None
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn a_folder_of_this_computer_is_not_a_network_folder() {
		// The build folder, because a temporary folder may be a mount of its own in CI.
		assert!(!is_network_folder(Path::new(env!("CARGO_MANIFEST_DIR"))));
		assert!(!is_network_folder(Path::new(
			"a folder that does not exist"
		)));
	}

	/// `/proc` and `/sys` are not shared, and no number in the list may be one of a local disk.
	#[cfg(target_os = "linux")]
	#[test]
	fn local_file_systems_are_not_in_the_list() {
		const EXT4: u32 = 0xef53;
		const BTRFS: u32 = 0x9123_683e;
		const XFS: u32 = 0x5846_5342;
		const TMPFS: u32 = 0x0102_1994;
		const OVERLAY: u32 = 0x794c_7630;
		for local in [EXT4, BTRFS, XFS, TMPFS, OVERLAY] {
			assert!(!SHARED.contains(&local), "{local:#x}");
		}
		assert!(!is_network_folder(Path::new("/proc")));
	}
}
