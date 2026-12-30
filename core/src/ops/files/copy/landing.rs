//! # Landing
//!
//! `core::ops::files::copy::landing` gives every item of one copy a place of its own.
//!
//! Disks differ in the names they treat as one. FAT, NTFS and APFS ignore case, APFS also the
//! Unicode form, FAT drops a dot at the end, and each has its own table. A copy that guesses
//! the rule loses a file where the guess is wrong. So nothing here knows a rule: the copy
//! remembers which names each folder held before it came, and it writes over those only, each
//! of them once. Anything else in its way was written by the copy itself, under a name that
//! the disk treats as the same, and the item gets another name.
//!
//! The device that writes runs this: the job for a copy that ends here, and the receiver for a
//! copy that another device sends. A copy with a cloud volume decides with the same
//! [`OldNames`], where a service has no disk to ask and only lists its names. A resumed copy
//! starts with what it wrote before in the list of old names. It finds the file that already
//! got another name by its content, so resuming adds no second one.
//!
//! ## Example
//! ```rust,ignore
//! let mut landing = Landing::default();
//! landing.open(&destination).await?;
//! let place = landing.publish(&partial, &destination.join("a.txt")).await?;
//! ```

use std::{
	collections::{HashMap, HashSet},
	ffi::{OsStr, OsString},
	io::{Error, ErrorKind, Result},
	path::{Path, PathBuf},
	sync::OnceLock,
	time::SystemTime,
};

use serde::{Deserialize, Serialize};
use tokio::fs;

use super::strategy::partial_path;
use crate::{
	ops::files::plan::names_like,
	service::network::protocol::{folder_tree::fold_key, staged_receive::rename_replace},
};

/// What is at a path that a copy wants to write.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Spot {
	Free,
	/// Something from before the copy, under this name on the disk
	Old(OsString),
	/// Something the copy wrote, or that came since it started. Also said when the disk does
	/// not tell what it is: the item then gets another name, and nothing is lost.
	Own,
}

/// The names in a folder that the copy may still write over.
#[derive(Default)]
pub(crate) struct OldNames {
	names: HashSet<OsString>,
	/// The names that some disk may treat as one, to find an old item under another spelling
	/// without a look at the whole folder
	alike: OnceLock<HashMap<String, Vec<OsString>>>,
}

impl OldNames {
	pub(crate) fn new(names: HashSet<OsString>) -> Self {
		Self {
			names,
			alike: OnceLock::new(),
		}
	}

	/// The copy may not write over `name` any more.
	pub(crate) fn remove(&mut self, name: &OsStr) {
		self.names.remove(name);
	}

	/// Whose the item at `path` is. The disk tells which name leads to it.
	pub(crate) async fn on_disk(&self, path: &Path, found: &std::fs::Metadata) -> Spot {
		let name = path.file_name().unwrap_or_default();
		let mut spelled = None;
		if !self.names.contains(name) {
			for name in self.alike(name) {
				if is_same_item(path, found, &path.with_file_name(name)).await {
					spelled = Some(name.as_os_str());
					break;
				}
			}
		}
		whose(&self.names, name, spelled)
	}

	/// Whose the item called `name` is on a service, which cannot be asked. It is an old one
	/// only when no other item could have this name. `is_own` says whether the copy wrote one.
	pub(crate) fn on_service(&self, name: &OsStr, is_own: bool) -> Spot {
		let mut alike = self.alike(name).filter(|_| !is_own);
		let spelled = match (alike.next(), alike.next()) {
			(Some(only), None) => Some(only.as_os_str()),
			_ => None,
		};
		whose(&self.names, name, spelled)
	}

	fn alike(&self, name: &OsStr) -> impl Iterator<Item = &OsString> {
		let key = |name: &OsStr| fold_key(&name.to_string_lossy());
		self.alike
			.get_or_init(|| {
				let mut alike: HashMap<_, Vec<_>> = HashMap::new();
				for name in &self.names {
					alike.entry(key(name)).or_default().push(name.clone());
				}
				alike
			})
			.get(&key(name))
			.into_iter()
			.flatten()
			.filter(|name| self.names.contains(*name))
	}
}

/// Decides whose the item at `name` is. `old` holds the names from before the copy, and
/// `spelled` is how the disk writes the name of the item that `name` leads to.
fn whose(old: &HashSet<OsString>, name: &OsStr, spelled: Option<&OsStr>) -> Spot {
	[Some(name), spelled]
		.into_iter()
		.flatten()
		.find(|name| old.contains(*name))
		.map_or(Spot::Own, |name| Spot::Old(name.to_os_string()))
}

/// A file that the copy wrote, as it left it.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct WrittenFile {
	path: PathBuf,
	size: u64,
	modified: Option<SystemTime>,
}

/// What a copy wrote, to take it back when the copy does not arrive whole.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub(crate) struct Written {
	folders: Vec<PathBuf>,
	files: Vec<WrittenFile>,
}

impl Written {
	/// Removes all of it. A file that somebody changed since, or put there, stays, and so does
	/// the folder around it.
	pub(crate) async fn remove(self) {
		for file in self.files {
			let same = fs::symlink_metadata(&file.path)
				.await
				.is_ok_and(|meta| meta.len() == file.size && meta.modified().ok() == file.modified);
			if same {
				let _ = fs::remove_file(&file.path).await;
			}
		}
		// The inner folders were made last.
		for folder in self.folders.iter().rev() {
			let _ = fs::remove_dir(folder).await;
		}
	}
}

/// The places that one copy gave to its items.
#[derive(Default)]
pub(crate) struct Landing {
	/// The names that the copy may still write over, by folder
	old: HashMap<PathBuf, OldNames>,
	/// Folders of the copy, and the folder on the disk that each became
	folders: HashMap<PathBuf, PathBuf>,
	/// Files that got another name: the wanted path and the real one
	renamed: Vec<(PathBuf, PathBuf)>,
	/// Folders that are one with another folder of the copy: the wanted path and the real one
	merged: Vec<(PathBuf, PathBuf)>,
	/// What to remove when the copy has to be taken back, if it may have to
	written: Option<Written>,
	/// Whether a link to a folder is as good as a folder
	through_links: bool,
}

impl Landing {
	/// Remembers what it writes, for [`Self::take_back`].
	pub(crate) fn that_can_be_taken_back(mut self) -> Self {
		self.written.get_or_insert_default();
		self
	}

	/// For a copy that goes on after an earlier run left `written`, and that can still take that
	/// back.
	pub(crate) fn that_goes_on(written: Written) -> Self {
		Self {
			written: Some(written),
			..Default::default()
		}
	}

	/// What the copy wrote, for a job that stops now and goes on later. `None` when there is
	/// nothing yet, or a name that the state of a job cannot hold.
	pub(crate) fn written(&self) -> Option<Written> {
		let written = self.written.as_ref()?;
		let mut paths = written
			.files
			.iter()
			.map(|file| &file.path)
			.chain(&written.folders)
			.peekable();
		paths.peek()?;
		paths
			.all(|path| path.to_str().is_some())
			.then(|| written.clone())
	}

	/// For another run of the same copy, which can still take back what this one wrote.
	pub(crate) fn again(self) -> Self {
		Self {
			written: self.written,
			through_links: self.through_links,
			..Default::default()
		}
	}

	/// Writes into a folder behind a link that is already there. The caller has to check where
	/// it leads.
	pub(crate) fn through_links(mut self) -> Self {
		self.through_links = true;
		self
	}

	/// Starts in `folder`, which is made if it is missing. What it holds now counts as old.
	pub(crate) async fn open(&mut self, folder: &Path) -> Result<()> {
		if self.folders.contains_key(folder) {
			return Ok(());
		}
		let made = fs::create_dir(folder).await;
		if let Err(error) = &made {
			if !self.is_folder(folder).await {
				return Err(not_a_folder(folder, error));
			}
		}
		let real = self.behind(folder).await?;
		if made.is_ok() {
			self.made(real.clone());
		} else {
			let names = OldNames::new(names_in(&real).await?);
			self.old.insert(real.clone(), names);
		}
		self.folders.insert(folder.to_path_buf(), real);
		Ok(())
	}

	async fn is_folder(&self, path: &Path) -> bool {
		if self.through_links {
			fs::metadata(path).await.is_ok_and(|meta| meta.is_dir())
		} else {
			is_folder_itself(path).await
		}
	}

	/// The folder that a link leads to, so that it is known by one path.
	async fn behind(&self, folder: &Path) -> Result<PathBuf> {
		if self.through_links {
			fs::canonicalize(folder).await
		} else {
			Ok(folder.to_path_buf())
		}
	}

	/// Starts in the folder that holds the selected items, which may not exist yet. `landed`
	/// are the items of this copy that an earlier run finished.
	pub(crate) async fn open_selection(&mut self, folder: &Path, landed: &[PathBuf]) -> Result<()> {
		let names = match names_in(folder).await {
			Err(error) if error.kind() == ErrorKind::NotFound => HashSet::new(),
			names => names?,
		};
		self.old.insert(folder.to_path_buf(), OldNames::new(names));
		self.folders
			.insert(folder.to_path_buf(), folder.to_path_buf());
		for path in landed {
			self.take(path).await?;
		}
		Ok(())
	}

	fn made(&mut self, folder: PathBuf) {
		if let Some(written) = &mut self.written {
			written.folders.push(folder.clone());
		}
		self.old.insert(folder, OldNames::default());
	}

	/// Makes `path`, a folder of the copy. Its parent was opened or made before.
	///
	/// Two folders that the disk treats as one become one. Their files stay apart, as
	/// [`Self::publish`] asks the folder on the disk.
	pub(crate) async fn folder(&mut self, path: &Path) -> Result<()> {
		if self.folders.contains_key(path) {
			return Ok(());
		}
		let (parent, name) = self.locate(path)?;
		let place = parent.join(name);
		let real = match fs::create_dir(&place).await {
			Ok(()) => {
				self.made(place.clone());
				place
			}
			Err(error) if !self.is_folder(&place).await => {
				return Err(not_a_folder(&place, &error))
			}
			Err(_) => self.existing_folder(path, &parent, &place).await?,
		};
		self.folders.insert(path.to_path_buf(), real);
		Ok(())
	}

	/// The folder on the disk that `place` leads to: one from before the copy, or another
	/// one of the copy.
	async fn existing_folder(
		&mut self,
		wanted: &Path,
		parent: &Path,
		place: &Path,
	) -> Result<PathBuf> {
		let name = place.file_name().unwrap_or_default();
		let named = if self.old[parent].names.contains(name) {
			place.to_path_buf()
		} else {
			self.same_folder(parent, place).await?
		};
		if let (Some(names), Some(name)) = (self.old.get_mut(parent), named.file_name()) {
			names.names.remove(name);
		}
		let real = self.behind(&named).await?;
		if self.old.contains_key(&real) {
			self.merged.push((wanted.to_path_buf(), real.clone()));
			return Ok(real);
		}
		let names = OldNames::new(names_in(&real).await?);
		self.old.insert(real.clone(), names);
		Ok(real)
	}

	/// Finds the name of the folder behind `place` with a file that is visible under both
	/// names. Every filesystem answers that, also those without stable inodes.
	async fn same_folder(&self, parent: &Path, place: &Path) -> Result<PathBuf> {
		let probe = partial_path(&place.join("probe"));
		fs::OpenOptions::new()
			.write(true)
			.create_new(true)
			.open(&probe)
			.await?;
		let file = probe.file_name().unwrap_or_default();
		let mut found = None;
		// The likely ones first, as a look at each folder takes long where there are many.
		let likely = self
			.old
			.get(parent)
			.zip(place.file_name())
			.into_iter()
			.flat_map(|(old, name)| old.alike(name))
			.map(|name| parent.join(name));
		let own = self
			.old
			.keys()
			.filter(|folder| folder.parent() == Some(parent))
			.cloned();
		let listed = names_in(parent).await.unwrap_or_default();
		let listed = listed.iter().map(|name| parent.join(name));
		for folder in likely.chain(own).chain(listed) {
			// Behind a link is the same folder, but not under its own name.
			let is_folder = fs::symlink_metadata(&folder)
				.await
				.is_ok_and(|meta| meta.is_dir());
			if is_folder && fs::symlink_metadata(folder.join(file)).await.is_ok() {
				found = Some(folder);
				break;
			}
		}
		let _ = fs::remove_file(&probe).await;
		Ok(found.unwrap_or_else(|| place.to_path_buf()))
	}

	/// Moves a finished `partial` to `target`, or to another name when an item of this copy
	/// has that one. Returns where it is.
	pub(crate) async fn publish(&mut self, partial: &Path, target: &Path) -> Result<PathBuf> {
		let (folder, name) = self.locate(target)?;
		let wanted = folder.join(name);
		let place = match self.look(&wanted).await? {
			Spot::Free => wanted.clone(),
			Spot::Old(_) if is_folder_itself(&wanted).await => {
				return Err(Error::new(
					ErrorKind::AlreadyExists,
					"There is a folder with this name",
				))
			}
			Spot::Old(_) => wanted.clone(),
			Spot::Own => self.another_name(partial, &wanted).await?,
		};
		// Before the rename: afterwards the disk may spell the old name in the new way.
		self.take(&place).await?;
		rename_replace(partial, &place).await?;
		self.note(&place).await;
		if place != wanted {
			self.renamed.push((target.to_path_buf(), place.clone()));
		}
		Ok(place)
	}

	/// Whether an earlier run of this copy wrote `target` with the same content. It counts as
	/// written by this run then.
	pub(crate) async fn has_landed(&mut self, source: &Path, target: &Path) -> Result<bool> {
		let (folder, name) = self.locate(target)?;
		Ok(self.is_old(target)
			&& same_content(source, &folder.join(name)).await?
			&& self.take_old(target).await?)
	}

	/// Whether something from before the copy has exactly this name.
	pub(crate) fn is_old(&self, target: &Path) -> bool {
		self.locate(target)
			.is_ok_and(|(folder, name)| self.old[&folder].names.contains(name))
	}

	/// Takes over what an earlier run left at `target`. `false` when another item of this copy
	/// did so first.
	pub(crate) async fn take_old(&mut self, target: &Path) -> Result<bool> {
		let (folder, name) = self.locate(target)?;
		let place = folder.join(name);
		if !matches!(self.look(&place).await?, Spot::Old(_)) {
			return Ok(false);
		}
		self.take(&place).await?;
		Ok(true)
	}

	/// The folder on the disk and the name for `path`.
	fn locate<'p>(&self, path: &'p Path) -> Result<(PathBuf, &'p OsStr)> {
		path.parent()
			.and_then(|parent| self.folders.get(parent))
			.cloned()
			.zip(path.file_name())
			.ok_or_else(|| {
				Error::other(format!(
					"{} is not in a folder of this copy",
					path.display()
				))
			})
	}

	/// What is at `path`, a place in a folder that was opened or made.
	pub(crate) async fn look(&self, path: &Path) -> Result<Spot> {
		let found = match fs::symlink_metadata(path).await {
			Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Spot::Free),
			found => found?,
		};
		Ok(
			match path.parent().and_then(|folder| self.old.get(folder)) {
				Some(old) => old.on_disk(path, &found).await,
				None => Spot::Own,
			},
		)
	}

	/// The first name like `wanted` that is free, or that an earlier run of this copy gave to
	/// the same content.
	async fn another_name(&self, partial: &Path, wanted: &Path) -> Result<PathBuf> {
		for candidate in names_like(wanted)?.skip(1) {
			match self.look(&candidate).await? {
				Spot::Free => return Ok(candidate),
				Spot::Old(_) if same_content(partial, &candidate).await? => return Ok(candidate),
				Spot::Old(_) | Spot::Own => {}
			}
		}
		Err(crate::ops::files::plan::no_free_name())
	}

	/// The first name like `wanted` that nothing has.
	pub(crate) async fn free_name(&self, wanted: &Path) -> Result<PathBuf> {
		for candidate in names_like(wanted)?.skip(1) {
			if self.look(&candidate).await? == Spot::Free {
				return Ok(candidate);
			}
		}
		Err(crate::ops::files::plan::no_free_name())
	}

	/// Whether the item at `path` is one of `landed`, the items that this copy finished.
	pub(crate) async fn is_own(&self, path: &Path, landed: &[PathBuf]) -> Result<bool> {
		if landed.is_empty() || self.look(path).await? != Spot::Own {
			return Ok(false);
		}
		if landed.iter().any(|landed| may_be_one_name(landed, path)) {
			return Ok(true);
		}
		// A name can lead to an item in a way that no spelling shows, as the short names of
		// FAT do.
		let found = fs::symlink_metadata(path).await?;
		for landed in landed {
			if is_same_item(path, &found, landed).await {
				return Ok(true);
			}
		}
		Ok(false)
	}

	/// The copy writes at `path` now, so what is there after this is its own.
	pub(crate) async fn take(&mut self, path: &Path) -> Result<()> {
		if let Spot::Old(name) = self.look(path).await? {
			if let Some(names) = path.parent().and_then(|folder| self.old.get_mut(folder)) {
				names.names.remove(&name);
			}
		}
		Ok(())
	}

	async fn note(&mut self, path: &Path) {
		let Some(written) = &mut self.written else {
			return;
		};
		if let Ok(meta) = fs::symlink_metadata(path).await {
			written.files.push(WrittenFile {
				path: path.to_path_buf(),
				size: meta.len(),
				modified: meta.modified().ok(),
			});
		}
	}

	/// Removes what this copy wrote, for one that failed, see [`Written::remove`].
	pub(crate) async fn take_back(self) {
		if let Some(written) = self.written {
			written.remove().await;
		}
	}

	/// The files that got another name: where the copy wanted them, and where they are.
	pub(crate) fn renamed(&self) -> &[(PathBuf, PathBuf)] {
		&self.renamed
	}

	/// The folders that became one with another folder of the copy.
	pub(crate) fn merged(&self) -> &[(PathBuf, PathBuf)] {
		&self.merged
	}
}

/// What to say about a file that got another name.
pub(crate) fn renamed_note(wanted: &Path, kept_as: &Path) -> String {
	format!(
		"\"{}\" was saved as \"{}\", because its name and the name of another item of this copy are one name at the destination",
		shown(wanted),
		shown(kept_as)
	)
}

/// What to say about two folders that became one.
pub(crate) fn merged_note(wanted: &Path, kept_as: &Path) -> String {
	format!(
		"The files of \"{}\" are in \"{}\", because both folders have one name at the destination",
		shown(wanted),
		shown(kept_as)
	)
}

/// The name of an item, also from a path of a Windows device.
fn shown(path: &Path) -> String {
	let name = path.file_name().unwrap_or_default().to_string_lossy();
	let is_windows = name.contains(":\\") || name.starts_with("\\\\");
	match name.rfind('\\').filter(|_| is_windows) {
		Some(at) => name[at + 1..].to_string(),
		None => name.into_owned(),
	}
}

/// Whether some disk may treat both paths as one. For a disk that cannot be asked, or does not
/// say how it spells a name.
pub(crate) fn may_be_one_name(a: &Path, b: &Path) -> bool {
	fold_key(&a.to_string_lossy()) == fold_key(&b.to_string_lossy())
}

fn not_a_folder(path: &Path, error: &Error) -> Error {
	if error.kind() == ErrorKind::AlreadyExists {
		Error::new(
			ErrorKind::AlreadyExists,
			format!("{} is there and is not a folder", path.display()),
		)
	} else {
		Error::new(error.kind(), format!("{}: {error}", path.display()))
	}
}

/// Whether `path` is a folder, and not a link to one.
async fn is_folder_itself(path: &Path) -> bool {
	fs::symlink_metadata(path)
		.await
		.is_ok_and(|meta| meta.is_dir())
}

async fn names_in(folder: &Path) -> Result<HashSet<OsString>> {
	let folder = folder.to_path_buf();
	tokio::task::spawn_blocking(move || {
		std::fs::read_dir(folder)?
			.map(|entry| entry.map(|entry| entry.file_name()))
			.collect()
	})
	.await
	.map_err(Error::other)?
}

/// Whether `other` is a second name of the item `found` at `path`. A disk that does not tell
/// says no.
async fn is_same_item(path: &Path, found: &std::fs::Metadata, other: &Path) -> bool {
	#[cfg(unix)]
	{
		use std::os::unix::fs::MetadataExt;

		let _ = path;
		fs::symlink_metadata(other)
			.await
			.is_ok_and(|other| other.dev() == found.dev() && other.ino() == found.ino())
	}
	#[cfg(not(unix))]
	{
		// Windows answers with the names as they are on the disk.
		let _ = found;
		match (fs::canonicalize(path).await, fs::canonicalize(other).await) {
			(Ok(path), Ok(other)) => path == other,
			_ => false,
		}
	}
}

/// Whether two files, or two links, hold the same.
async fn same_content(a: &Path, b: &Path) -> Result<bool> {
	let (a, b) = (a.to_path_buf(), b.to_path_buf());
	tokio::task::spawn_blocking(move || {
		use std::io::Read;

		let (left, right) = (a.symlink_metadata()?, b.symlink_metadata()?);
		if left.file_type().is_symlink() && right.file_type().is_symlink() {
			return Ok(std::fs::read_link(a)? == std::fs::read_link(b)?);
		}
		if !left.is_file() || !right.is_file() || left.len() != right.len() {
			return Ok(false);
		}
		let open = |path| std::fs::File::open(path).map(std::io::BufReader::new);
		let (mut left, mut right) = (open(a)?, open(b)?);
		let (mut a, mut b) = (vec![0; 64 * 1024], vec![0; 64 * 1024]);
		loop {
			let read = left.read(&mut a)?;
			if read == 0 {
				return Ok(right.read(&mut b)? == 0);
			}
			if right.read_exact(&mut b[..read]).is_err() || a[..read] != b[..read] {
				return Ok(false);
			}
		}
	})
	.await
	.map_err(Error::other)?
}

#[cfg(test)]
mod tests {
	use super::*;

	fn names(names: &[&str]) -> HashSet<OsString> {
		names.iter().map(OsString::from).collect()
	}

	fn text(path: &Path) -> String {
		std::fs::read_to_string(path).unwrap()
	}

	/// The names in a folder, sorted.
	fn listed(folder: &Path) -> Vec<String> {
		let mut names: Vec<_> = std::fs::read_dir(folder)
			.unwrap()
			.map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
			.collect();
		names.sort();
		names
	}

	async fn publish(landing: &mut Landing, target: &Path, content: &str) -> PathBuf {
		let partial = partial_path(target);
		std::fs::write(&partial, content).unwrap();
		landing.publish(&partial, target).await.unwrap()
	}

	/// The decision without a disk: what a disk that treats names as one answers is `spelled`.
	#[test]
	fn only_a_name_from_before_the_copy_may_go() {
		let old = names(&["a.txt", "caf\u{e9}"]);
		let ask = |name: &str, spelled: Option<&str>| {
			whose(&old, OsStr::new(name), spelled.map(OsStr::new))
		};
		assert_eq!(ask("a.txt", None), Spot::Old("a.txt".into()));
		// Another case and another Unicode form lead to the old file.
		assert_eq!(ask("A.TXT", Some("a.txt")), Spot::Old("a.txt".into()));
		assert_eq!(
			ask("cafe\u{301}", Some("caf\u{e9}")),
			Spot::Old("caf\u{e9}".into())
		);
		// The copy wrote these, or nobody knows who did.
		assert_eq!(ask("b.txt", Some("B.txt")), Spot::Own);
		assert_eq!(ask("A.TXT", None), Spot::Own);

		// Only names that may be the same are compared on the disk.
		let mut old = OldNames::new(old);
		let alike = |old: &OldNames, name: &str| old.alike(OsStr::new(name)).count();
		assert_eq!(alike(&old, "A.TXT"), 1);
		assert_eq!(alike(&old, "cafe\u{301}"), 1);
		assert_eq!(alike(&old, "b.txt"), 0);
		old.names.remove(OsStr::new("a.txt"));
		assert_eq!(alike(&old, "A.TXT"), 0);
	}

	/// Two items for one place are the same case as two names that a disk treats as one, and
	/// need no such disk.
	#[tokio::test]
	async fn an_old_file_goes_once_and_the_next_item_gets_another_name() {
		let dir = tempfile::tempdir().unwrap();
		let root = dir.path().join("photos");
		std::fs::create_dir(&root).unwrap();
		std::fs::write(root.join("a.txt"), "old").unwrap();
		std::fs::write(root.join("a (1).txt"), "also old").unwrap();
		let mut landing = Landing::default();
		landing.open(&root).await.unwrap();

		let target = root.join("a.txt");
		assert_eq!(publish(&mut landing, &target, "first").await, target);
		let second = publish(&mut landing, &target, "second").await;
		assert_eq!(second, root.join("a (2).txt"));
		assert_eq!(text(&target), "first");
		assert_eq!(text(&root.join("a (1).txt")), "also old");
		assert_eq!(text(&second), "second");
		assert_eq!(landing.renamed(), [(target.clone(), second.clone())]);

		// Another run of the copy finds both, and writes no third file.
		let mut landing = Landing::default();
		landing.open(&root).await.unwrap();
		assert_eq!(publish(&mut landing, &target, "first").await, target);
		assert_eq!(publish(&mut landing, &target, "second").await, second);
		assert_eq!(listed(&root), ["a (1).txt", "a (2).txt", "a.txt"]);
	}

	/// On Windows and macOS the temporary folder ignores case, and this is the real case.
	#[tokio::test]
	async fn names_that_differ_only_in_case_both_get_a_place() {
		let dir = tempfile::tempdir().unwrap();
		let root = dir.path().join("photos");
		let mut landing = Landing::default();
		landing.open(&root).await.unwrap();
		for folder in ["Docs", "docs"] {
			landing.folder(&root.join(folder)).await.unwrap();
		}
		let mut places = Vec::new();
		for (path, content) in [
			("a.txt", "lower"),
			("A.txt", "upper"),
			("Docs/x", "x in Docs"),
			("docs/x", "x in docs"),
		] {
			let mut target = root.clone();
			target.extend(path.split('/'));
			let place = publish(&mut landing, &target, content).await;
			places.push((place, content));
		}
		for (place, content) in &places {
			assert_eq!(&text(place), content);
		}
		let one = std::fs::read_dir(&root).unwrap().count() == 3;
		assert_eq!(landing.merged().len(), usize::from(one));
		assert_eq!(landing.renamed().len(), if one { 2 } else { 0 });
	}

	#[tokio::test]
	async fn an_item_of_the_selection_is_known_after_a_restart() {
		let dir = tempfile::tempdir().unwrap();
		let root = dir.path().to_path_buf();
		std::fs::write(root.join("a.txt"), "came with an earlier run").unwrap();
		std::fs::write(root.join("b.txt"), "old").unwrap();
		let landed = [root.join("a.txt")];
		let mut landing = Landing::default();
		landing.open_selection(&root, &landed).await.unwrap();

		assert!(landing.is_own(&landed[0], &landed).await.unwrap());
		assert!(!landing.is_own(&root.join("b.txt"), &landed).await.unwrap());
		assert!(!landing.is_own(&root.join("c.txt"), &landed).await.unwrap());
		assert_eq!(
			landing.free_name(&landed[0]).await.unwrap(),
			root.join("a (1).txt")
		);
		// What came from elsewhere since is neither old nor of this copy.
		std::fs::write(root.join("d.txt"), "somebody else").unwrap();
		assert!(!landing.is_own(&root.join("d.txt"), &landed).await.unwrap());

		// A folder that is not there yet holds nothing.
		let mut landing = Landing::default();
		landing
			.open_selection(&root.join("missing"), &[])
			.await
			.unwrap();
		assert_eq!(
			landing.look(&root.join("missing").join("x")).await.unwrap(),
			Spot::Free
		);
	}

	#[tokio::test]
	async fn a_copy_taken_back_leaves_what_others_put_there() {
		let dir = tempfile::tempdir().unwrap();
		let root = dir.path().join("photos");
		for touched in [false, true] {
			let mut landing = Landing::default().that_can_be_taken_back();
			landing.open(&root).await.unwrap();
			landing.folder(&root.join("deep")).await.unwrap();
			publish(&mut landing, &root.join("deep").join("a"), "a").await;
			let edited = publish(&mut landing, &root.join("b"), "b").await;
			if touched {
				std::fs::write(&edited, "edited since").unwrap();
				std::fs::write(root.join("mine"), "mine").unwrap();
			}
			landing.take_back().await;
			assert_eq!(root.exists(), touched);
		}
		assert_eq!(listed(&root), ["b", "mine"]);
	}

	#[test]
	fn a_note_shows_names_and_no_paths() {
		let wanted = Path::new("C:\\Users\\me\\photos/a.txt");
		let kept_as = Path::new("\\\\?\\C:\\Users\\me\\photos\\a (1).txt");
		assert!(renamed_note(wanted, kept_as).starts_with("\"a.txt\" was saved as \"a (1).txt\""));
		let (wanted, kept_as) = (Path::new("/x/docs"), Path::new("/x/Docs"));
		assert!(merged_note(wanted, kept_as).starts_with("The files of \"docs\" are in \"Docs\""));
	}

	#[tokio::test]
	async fn files_and_folders_do_not_take_each_others_place() {
		let dir = tempfile::tempdir().unwrap();
		let root = dir.path().join("photos");
		std::fs::create_dir_all(root.join("folder")).unwrap();
		std::fs::write(root.join("file"), "old").unwrap();
		let mut landing = Landing::default();
		landing.open(&root).await.unwrap();

		let error = landing.folder(&root.join("file")).await.unwrap_err();
		assert!(error.to_string().contains("is not a folder"), "{error}");
		let partial = partial_path(&root.join("folder"));
		std::fs::write(&partial, "x").unwrap();
		let error = landing
			.publish(&partial, &root.join("folder"))
			.await
			.unwrap_err();
		assert!(error.to_string().contains("a folder"), "{error}");
		// Nothing has a place outside of the copy.
		assert!(landing
			.publish(&partial, &dir.path().join("elsewhere"))
			.await
			.is_err());
		assert_eq!(text(&root.join("file")), "old");
	}
}
