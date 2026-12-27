//! What a folder holds, for a copy that sends it file by file.

use std::path::{Component, Path, PathBuf};

/// The contents of a folder, relative to it.
#[derive(Debug, Default, PartialEq)]
pub(crate) struct FolderTree {
	/// Every folder inside, each after the one that holds it
	pub folders: Vec<PathBuf>,
	pub files: Vec<PathBuf>,
	/// Links and special files, which another device may not be able to recreate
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
			let mut children =
				std::fs::read_dir(root.join(&folder))?.collect::<Result<Vec<_>, _>>()?;
			children.sort_by_key(|child| child.file_name());
			for child in children {
				let relative = folder.join(child.file_name());
				let kind = child.file_type()?;
				if kind.is_dir() {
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

	#[test]
	fn a_path_of_another_device_stays_below_the_folder() {
		let root = Path::new("/root");
		assert_eq!(inside(root, "a/b.txt"), Some(root.join("a").join("b.txt")));
		for outside in ["", "..", "a/../../b", "/etc/passwd"] {
			assert_eq!(inside(root, outside), None, "{outside}");
		}
	}
}
