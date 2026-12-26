//! Shared utility functions
//
// Note: Device ID management has been moved to device::manager for better
// module organization. Import from there instead:
// use crate::device::manager::{get_current_device_id, set_current_device_id};

/// Strip Windows extended path prefixes produced by `std::fs::canonicalize()`.
///
/// On Windows, `canonicalize()` returns paths like `\\?\C:\...` (local) or
/// `\\?\UNC\server\share\...` (network). These prefixes break `starts_with()`
/// matching throughout the codebase and must be normalized.
///
/// - `\\?\UNC\server\share\...` → `\\server\share\...`
/// - `\\?\C:\...` → `C:\...`
/// - All other paths are returned unchanged.
#[cfg(windows)]
pub fn strip_windows_extended_prefix(path: std::path::PathBuf) -> std::path::PathBuf {
	if let Some(s) = path.to_str() {
		if s.starts_with(r"\\?\UNC\") {
			// \\?\UNC\server\share\... → \\server\share\...
			std::path::PathBuf::from(format!(r"\\{}", &s[8..]))
		} else if let Some(stripped) = s.strip_prefix(r"\\?\") {
			// Only strip \\?\ when followed by a drive letter (e.g. C:\).
			// Leave volume GUIDs (\\?\Volume{...}\) and other verbatim
			// forms untouched — they are invalid without the prefix.
			if stripped.as_bytes().get(1) == Some(&b':') {
				std::path::PathBuf::from(stripped)
			} else {
				path
			}
		} else {
			path
		}
	} else {
		path
	}
}

/// No-op on non-Windows platforms.
#[cfg(not(windows))]
pub fn strip_windows_extended_prefix(path: std::path::PathBuf) -> std::path::PathBuf {
	path
}

#[cfg(test)]
mod tests {
	use super::*;
	use std::path::PathBuf;

	fn strip(path: &str) -> PathBuf {
		strip_windows_extended_prefix(PathBuf::from(path))
	}

	#[test]
	fn a_plain_path_is_unchanged() {
		assert_eq!(strip("/tmp/some/path"), PathBuf::from("/tmp/some/path"));
	}

	/// A backslash is an ordinary character in a file name here, so a name that looks like
	/// a Windows prefix has to survive.
	#[cfg(not(windows))]
	#[test]
	fn a_name_that_looks_like_a_windows_prefix_is_unchanged() {
		for path in [r"\\?\C:\Users\test", r"\\?\UNC\server\share"] {
			assert_eq!(strip(path), PathBuf::from(path));
		}
	}

	// `PathBuf` treats `C:/x` and `C:\x` as equal, so the Windows cases compare the text.

	#[cfg(windows)]
	#[test]
	fn drive_and_network_prefixes_are_removed() {
		for (verbatim, plain) in [
			(r"\\?\C:\Users\test\file.txt", r"C:\Users\test\file.txt"),
			(r"\\?\C:\", r"C:\"),
			(r"\\?\d:\Dados\ação.txt", r"d:\Dados\ação.txt"),
			(r"\\?\UNC\server\share\dir", r"\\server\share\dir"),
			(r"\\?\UNC\server\share", r"\\server\share"),
		] {
			assert_eq!(strip(verbatim).as_os_str(), plain, "{verbatim}");
		}
	}

	#[cfg(windows)]
	#[test]
	fn paths_that_need_the_prefix_or_have_none_are_unchanged() {
		for path in [
			r"\\?\Volume{b75e2c83-0000-0000-0000-602f00000000}\dir",
			r"\\?\GLOBALROOT\Device\HarddiskVolumeShadowCopy1\dir",
			r"\\?\",
			r"\\.\PhysicalDrive0",
			r"\\server\share\dir",
			r"C:\plain\path",
		] {
			assert_eq!(strip(path).as_os_str(), path);
		}
	}

	#[cfg(windows)]
	#[test]
	fn a_canonical_path_loses_the_prefix_and_still_opens_the_same_file() {
		let folder = tempfile::tempdir().unwrap();
		let file = folder.path().join("file.txt");
		std::fs::write(&file, b"x").unwrap();

		let canonical = strip_windows_extended_prefix(file.canonicalize().unwrap());

		assert!(!canonical.to_string_lossy().starts_with(r"\\?\"));
		assert_eq!(
			canonical.canonicalize().unwrap(),
			file.canonicalize().unwrap()
		);
	}
}
