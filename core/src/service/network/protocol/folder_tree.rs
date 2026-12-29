//! What a folder holds, for a copy that sends it file by file.

use std::path::{Component, Path, PathBuf};

/// The contents of a folder, relative to it.
#[derive(Debug, Default, PartialEq)]
pub(crate) struct FolderTree {
	/// Every folder inside, each after the one that holds it
	pub folders: Vec<PathBuf>,
	pub files: Vec<PathBuf>,
	/// What another device may not be able to recreate: links, special files, and names
	/// that are not valid UTF-8. Two of those can read the same after the conversion.
	pub left_out: usize,
}

impl FolderTree {
	/// Reads the folder without following links.
	pub(crate) async fn read(root: &Path) -> std::io::Result<Self> {
		let root = root.to_path_buf();
		tokio::task::spawn_blocking(move || Self::walk(&root))
			.await
			.map_err(std::io::Error::other)?
	}

	fn walk(root: &Path) -> std::io::Result<Self> {
		let mut tree = Self::default();
		let mut pending = vec![PathBuf::new()];
		while let Some(folder) = pending.pop() {
			let mut children = std::fs::read_dir(root.join(&folder))
				.and_then(|children| children.collect::<Result<Vec<_>, _>>())
				.map_err(|e| {
					std::io::Error::new(e.kind(), format!("{}: {e}", root.join(&folder).display()))
				})?;
			children.sort_by_key(|child| child.file_name());
			for child in children {
				let relative = folder.join(child.file_name());
				let kind = child.file_type()?;
				if child.file_name().to_str().is_none() {
					tree.left_out += 1;
				} else if kind.is_dir() {
					tree.folders.push(relative.clone());
					pending.push(relative);
				} else if kind.is_file() {
					tree.files.push(relative);
				} else {
					tree.left_out += 1;
				}
			}
		}
		Ok(tree)
	}

	/// Whether two paths may be one on another disk, see [`fold_key`].
	pub(crate) fn has_names_that_may_be_one(&self) -> bool {
		let mut seen = std::collections::HashSet::new();
		self.folders
			.iter()
			.chain(&self.files)
			.any(|path| !seen.insert(fold_key(&portable(path))))
	}
}

/// The same text for all names that some disk may treat as one: in another case, in another
/// Unicode form, or with dots and spaces at the end.
///
/// No disk has exactly this rule. It serves where the disk cannot be asked, and only to be
/// careful with more names than needed.
pub(crate) fn fold_key(path: &str) -> String {
	use unicode_normalization::UnicodeNormalization;

	let parts: Vec<String> = path
		.split('/')
		.map(|name| {
			name.nfkd()
				.flat_map(char::to_uppercase)
				.flat_map(char::to_lowercase)
				.collect::<String>()
				.trim_end_matches(['.', ' '])
				.to_string()
		})
		.collect();
	parts.join("/")
}

/// A relative path as every system reads it.
pub(crate) fn portable(relative: &Path) -> String {
	relative
		.components()
		.map(|part| part.as_os_str().to_string_lossy())
		.collect::<Vec<_>>()
		.join("/")
}

/// `relative`, as another device names it, below `root`. `None` when it would
/// lead out of it.
pub(crate) fn inside(root: &Path, relative: &str) -> Option<PathBuf> {
	let relative = Path::new(relative);
	let stays = relative
		.components()
		.all(|part| matches!(part, Component::Normal(_)));
	(stays && relative.components().next().is_some()).then(|| root.join(relative))
}

#[cfg(test)]
mod tests {
	use super::*;

	#[tokio::test]
	async fn reads_nested_and_empty_folders_but_no_links() {
		let dir = tempfile::tempdir().unwrap();
		let root = dir.path();
		std::fs::create_dir_all(root.join("a/b/hollow")).unwrap();
		std::fs::write(root.join("a/b/deep.txt"), "x").unwrap();
		std::fs::write(root.join("top.txt"), "").unwrap();
		#[cfg(unix)]
		std::os::unix::fs::symlink(root, root.join("a/loop")).unwrap();

		let tree = FolderTree::read(root).await.unwrap();
		let names = |paths: &[PathBuf]| paths.iter().map(|p| portable(p)).collect::<Vec<_>>();
		assert_eq!(names(&tree.folders), ["a", "a/b", "a/b/hollow"]);
		assert_eq!(names(&tree.files), ["top.txt", "a/b/deep.txt"]);
		assert_eq!(tree.left_out, usize::from(cfg!(unix)));
	}

	#[cfg(target_os = "linux")]
	#[tokio::test]
	async fn names_that_could_replace_each_other_are_found() {
		use std::os::unix::ffi::OsStrExt;
		let dir = tempfile::tempdir().unwrap();
		let root = dir.path();
		for name in [b"caf\xe9.txt".as_slice(), b"caf\xe8.txt", b"plain.txt"] {
			std::fs::write(root.join(std::ffi::OsStr::from_bytes(name)), "x").unwrap();
		}
		let tree = FolderTree::read(root).await.unwrap();
		assert_eq!(tree.files, [PathBuf::from("plain.txt")]);
		assert_eq!(tree.left_out, 2);
		assert!(!tree.has_names_that_may_be_one());

		std::fs::write(root.join("Plain.txt"), "y").unwrap();
		let tree = FolderTree::read(root).await.unwrap();
		assert!(tree.has_names_that_may_be_one());
	}

	#[test]
	fn names_that_a_disk_may_treat_as_one_share_a_key() {
		for (a, b) in [
			("a.txt", "A.txt"),
			("Docs/x", "docs/X"),
			("caf\u{e9}", "cafe\u{301}"),
			("STRASSE", "stra\u{df}e"),
			("\u{130}", "i\u{307}"),
			("name.", "name"),
		] {
			assert_eq!(fold_key(a), fold_key(b), "{a} and {b}");
		}
		for (a, b) in [("a.txt", "b.txt"), ("a/b", "ab"), ("cafe", "caf\u{e9}")] {
			assert_ne!(fold_key(a), fold_key(b), "{a} and {b}");
		}
	}

	#[test]
	fn a_path_of_another_device_stays_below_the_folder() {
		let root = Path::new("/root");
		assert_eq!(inside(root, "a/b.txt"), Some(root.join("a").join("b.txt")));
		for outside in ["", "..", "a/../../b", "/etc/passwd"] {
			assert_eq!(inside(root, outside), None, "{outside}");
		}
	}
}
