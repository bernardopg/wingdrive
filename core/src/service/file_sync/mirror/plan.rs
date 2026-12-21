//! # Local mirror preview
//! The index selects eligible paths. Reading both trees independently prevents a
//! missing index row from authorizing removal of an excluded file.

use anyhow::{ensure, Context, Result};
use serde::{Deserialize, Serialize};
use std::{
	collections::{BTreeMap, BTreeSet},
	fs::{self, File},
	path::{Path, PathBuf},
};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
pub enum Change {
	CreateDirectory,
	Copy,
	Replace,
	Remove,
	TypeConflict,
	Excluded(String),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
pub struct Operation {
	pub path: PathBuf,
	pub change: Change,
	pub bytes: u64,
	pub previous_bytes: u64,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
pub struct Summary {
	pub operations: Vec<Operation>,
	pub bytes_to_copy: u64,
	pub bytes_to_retain: u64,
	pub replacements: usize,
	pub removals: usize,
	pub conflicts: usize,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) enum Item {
	Directory,
	File(u64, String),
	Excluded(String),
}

impl Item {
	fn bytes(&self) -> u64 {
		match self {
			Self::File(n, _) => *n,
			_ => 0,
		}
	}
}

pub(super) type Tree = BTreeMap<PathBuf, Item>;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Snapshot {
	pub root: PathBuf,
	pub identity: (u64, u64),
	pub entries: Tree,
}

pub(super) fn identity(path: &Path) -> Result<(u64, u64)> {
	let m = fs::symlink_metadata(path)?;
	ensure!(
		m.is_dir() && !link(&m),
		"Unsafe mirror root {}",
		path.display()
	);
	#[cfg(unix)]
	{
		use std::os::unix::fs::MetadataExt;
		Ok((m.dev(), m.ino()))
	}
	#[cfg(windows)]
	{
		use std::os::windows::fs::OpenOptionsExt;
		use std::os::windows::io::AsRawHandle;
		use windows_sys::Win32::Storage::FileSystem::{
			GetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION, FILE_FLAG_BACKUP_SEMANTICS,
		};
		let file = File::options()
			.read(true)
			.custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
			.open(path)?;
		let mut info = std::mem::MaybeUninit::<BY_HANDLE_FILE_INFORMATION>::uninit();
		// The handle stays open until Windows has filled the output buffer.
		let info = unsafe {
			ensure!(
				GetFileInformationByHandle(file.as_raw_handle(), info.as_mut_ptr()) != 0,
				"Cannot identify mirror volume"
			);
			info.assume_init()
		};
		let id = (u64::from(info.nFileIndexHigh) << 32) | u64::from(info.nFileIndexLow);
		ensure!(id != 0, "No stable directory identity");
		Ok((u64::from(info.dwVolumeSerialNumber), id))
	}
	#[cfg(not(any(unix, windows)))]
	anyhow::bail!("Unsupported mirror filesystem")
}

fn link(m: &fs::Metadata) -> bool {
	#[cfg(windows)]
	{
		use std::os::windows::fs::MetadataExt;
		m.file_attributes() & 0x400 != 0
	}
	#[cfg(not(windows))]
	m.is_symlink()
}

pub(super) fn inspect(path: &Path) -> Result<Option<Item>> {
	let m = match fs::symlink_metadata(path) {
		Ok(m) => m,
		Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
		Err(e) => return Err(e.into()),
	};
	Ok(Some(if link(&m) || !(m.is_dir() || m.is_file()) {
		Item::Excluded("link or special file".into())
	} else if m.is_dir() {
		Item::Directory
	} else {
		let mut h = blake3::Hasher::new();
		let n = std::io::copy(&mut File::open(path)?, &mut h)?;
		ensure!(n == m.len(), "File changed during preview");
		Item::File(n, h.finalize().to_hex().to_string())
	}))
}

impl Snapshot {
	pub fn read(root: &Path) -> Result<Self> {
		identity(root)?;
		let root = root.canonicalize()?;
		let id = identity(&root)?;
		let mut entries = Tree::new();
		let mut dirs = vec![PathBuf::new()];
		while let Some(dir) = dirs.pop() {
			for f in fs::read_dir(root.join(&dir))? {
				let f = f?;
				let path = dir.join(f.file_name());
				let name = f
					.file_name()
					.into_string()
					.map_err(|_| anyhow::anyhow!("Non-UTF8 mirror path"))?;
				let item = if name.starts_with(".wing-undo-") {
					Item::Excluded("local undo storage".into())
				} else {
					inspect(&f.path())?.context("Tree changed during preview")?
				};
				let item = if item == Item::Directory {
					if identity(&f.path())?.0 != id.0 {
						Item::Excluded("nested volume".into())
					} else {
						dirs.push(path.clone());
						item
					}
				} else {
					item
				};
				entries.insert(path, item);
			}
		}
		ensure!(identity(&root)? == id, "Mirror root changed");
		Ok(Self {
			root,
			identity: id,
			entries,
		})
	}
}

pub(super) fn describe(
	source: &Tree,
	target: &Tree,
	allowed: Option<&[BTreeSet<PathBuf>; 2]>,
) -> Summary {
	let mut out = Summary::default();
	let mut blocked = BTreeSet::new();
	let mut protected = BTreeSet::new();
	for path in source.keys().chain(target.keys()).collect::<BTreeSet<_>>() {
		let (a, b) = (source.get(path), target.get(path));
		let change = if path.ancestors().skip(1).any(|p| blocked.contains(p)) {
			Change::Excluded("ancestor excluded or in conflict".into())
		} else if let Some(Item::Excluded(reason)) = [a, b]
			.into_iter()
			.flatten()
			.find(|i| matches!(i, Item::Excluded(_)))
		{
			Change::Excluded(reason.clone())
		} else if allowed.is_some_and(|sets| {
			(a.is_some() && !sets[0].contains(path)) || (b.is_some() && !sets[1].contains(path))
		}) {
			Change::Excluded("outside the indexed selection".into())
		} else {
			match (a, b) {
				_ if a == b => continue,
				(Some(Item::Directory), None) => Change::CreateDirectory,
				(Some(_), None) => Change::Copy,
				(None, Some(_)) => Change::Remove,
				(Some(Item::File(..)), Some(Item::File(..))) => Change::Replace,
				_ => Change::TypeConflict,
			}
		};
		if matches!(change, Change::TypeConflict | Change::Excluded(_)) {
			blocked.insert(path.clone());
			protected.extend(path.ancestors().skip(1).map(Path::to_owned));
		}
		out.operations.push(Operation {
			path: path.clone(),
			change,
			bytes: a.map_or(0, Item::bytes),
			previous_bytes: b.map_or(0, Item::bytes),
		});
	}
	for op in &mut out.operations {
		match op.change {
			Change::Remove if protected.contains(&op.path) => {
				op.change = Change::Excluded("contains protected entries".into())
			}
			Change::Remove => {
				out.removals += 1;
				out.bytes_to_retain += op.previous_bytes;
			}
			Change::Replace => {
				out.replacements += 1;
				out.bytes_to_copy += op.bytes;
				out.bytes_to_retain += op.previous_bytes;
			}
			Change::Copy => out.bytes_to_copy += op.bytes,
			Change::TypeConflict => out.conflicts += 1,
			_ => {}
		}
	}
	out
}
