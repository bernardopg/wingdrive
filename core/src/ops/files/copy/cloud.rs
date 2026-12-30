//! # Copies and moves that involve a cloud volume
//!
//! The local copy strategies work on filesystem paths. When a source or the
//! destination is a `WingPath::Cloud`, `FileCopyJob` hands the whole batch to
//! this module, which moves bytes through `VolumeBackend`: uploads stream from
//! the local file, downloads write through a temporary sibling, and a copy
//! between two cloud volumes goes through a temporary file under the system
//! temp folder. A move inside one cloud volume uses the service's own rename,
//! which is instant even for folders, and a copy inside one volume uses its
//! server-side copy when the service has one.
//!
//! Conflicts follow the job's `FileConflictResolution`, the same as local
//! copies. A move deletes each source only after its copy succeeded.
//!
//! Some services treat names as one that differ only in case, as many disks do. The rule of
//! `landing` holds here too: the copy writes over what was there before it came, once, and
//! never over an item of its own. The second of two such files gets another name.
//!
//! An old item stays until the new one is there. Uploads and downloads replace a file in one
//! step when it is complete. Where nothing does that, as between a file and a folder, the old
//! item gets a name such as "photos (old)" meanwhile, which a person can see. It comes back
//! when the new one does not arrive.
//!
//! A pause and a cancel stop a transfer within a file. `journal` holds where a job goes on.
//!
//! Progress counts bytes, not files: the batch sums the sources' sizes before
//! it starts, and each backend reports how far a file got as the service
//! confirms each range. A range sent again after a dropped connection reports
//! the same offset instead of adding to it, so the percentage never passes 100.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use super::action::FileConflictResolution;
use super::job::{is_one_item, CopyError, CopyPhase, CopyProgress, FileCopyOutput, MoveMode};
use super::landing::{merged_note, renamed_note, Spot};
use super::strategy::is_stop;
use crate::domain::addressing::WingPath;
use crate::infra::job::prelude::*;
use crate::ops::indexing::state::EntryKind;
use crate::service::network::protocol::folder_tree::fold_key;
use crate::volume::backend::{
	copy_on_disk, retry_transient, ByteProgress, NameHold, VolumeBackend,
};
use crate::volume::error::VolumeError;
use crate::volume::VolumeManager;

mod journal;

pub use journal::TransferJournal;
use journal::{Aside, Batch, Selected, Siblings, Turn};

/// One side of a transfer.
#[derive(Clone)]
pub enum Endpoint {
	Local(PathBuf),
	Cloud {
		backend: Arc<dyn VolumeBackend>,
		path: PathBuf,
		/// "scheme://identifier", equal for two paths on the same volume.
		volume: String,
	},
}

impl std::fmt::Debug for Endpoint {
	fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		f.write_str(&self.display())
	}
}

impl Endpoint {
	/// Resolves a `WingPath` on this device or on a mounted cloud volume.
	pub async fn resolve(path: &WingPath, volumes: Option<&VolumeManager>) -> Result<Self, String> {
		if let Some(local) = path.as_local_path() {
			return Ok(Self::Local(local.to_path_buf()));
		}
		let (service, identifier, cloud_path) = path
			.as_cloud()
			.ok_or_else(|| format!("{} is on another device", path.display()))?;
		let volumes = volumes.ok_or("Volume manager not available")?;
		let volume = volumes
			.find_cloud_volume(service, identifier)
			.await
			.ok_or_else(|| {
				format!(
					"Cloud volume {}://{} is not connected",
					service.scheme(),
					identifier
				)
			})?;
		let backend = volume
			.backend
			.clone()
			.ok_or_else(|| "Cloud volume has no backend".to_string())?;
		Ok(Self::Cloud {
			backend,
			path: PathBuf::from(cloud_path.trim_matches('/')),
			volume: format!("{}://{}", service.scheme(), identifier),
		})
	}

	pub fn display(&self) -> String {
		match self {
			Self::Local(path) => path.display().to_string(),
			Self::Cloud { path, volume, .. } => format!("{volume}/{}", path.display()),
		}
	}

	fn path(&self) -> &Path {
		match self {
			Self::Local(path) | Self::Cloud { path, .. } => path,
		}
	}

	fn raw_path(&self) -> String {
		self.path().to_string_lossy().into_owned()
	}

	/// Another path on the same disk or service.
	fn at(&self, path: &str) -> Self {
		let mut other = self.clone();
		match &mut other {
			Self::Local(other) | Self::Cloud { path: other, .. } => *other = PathBuf::from(path),
		}
		other
	}

	fn name(&self) -> Option<String> {
		self.path()
			.file_name()
			.map(|n| n.to_string_lossy().into_owned())
	}

	pub fn join(&self, name: &str) -> Self {
		match self {
			Self::Local(path) => Self::Local(path.join(name)),
			Self::Cloud {
				backend,
				path,
				volume,
			} => Self::Cloud {
				backend: backend.clone(),
				path: path.join(name),
				volume: volume.clone(),
			},
		}
	}

	/// The folder that holds this path.
	fn parent(&self) -> Option<Self> {
		match self {
			Self::Local(path) => path.parent().map(|path| Self::Local(path.to_path_buf())),
			Self::Cloud {
				backend,
				path,
				volume,
			} => path.parent().map(|path| Self::Cloud {
				backend: backend.clone(),
				path: path.to_path_buf(),
				volume: volume.clone(),
			}),
		}
	}

	fn with_name(&self, name: &str) -> Self {
		match self {
			Self::Local(path) => Self::Local(path.with_file_name(name)),
			Self::Cloud {
				backend,
				path,
				volume,
			} => Self::Cloud {
				backend: backend.clone(),
				path: path.with_file_name(name),
				volume: volume.clone(),
			},
		}
	}

	fn same_volume(&self, other: &Self) -> bool {
		matches!((self, other), (Self::Cloud { volume: a, .. }, Self::Cloud { volume: b, .. }) if a == b)
	}

	/// The names in this path.
	fn names(&self) -> Vec<String> {
		let names = self.path().components();
		names
			.map(|name| name.as_os_str().to_string_lossy().into_owned())
			.collect()
	}

	/// Whether this path leads to `folder` or below it, or would when something is there.
	///
	/// Two paths can lead to one item: OneDrive and Dropbox ignore the case of a name, a folder
	/// on Google Drive can be in two accounts, and a disk has links.
	async fn is_in(&self, folder: &Self) -> Result<bool, VolumeError> {
		let (backend, other) = match (self, folder) {
			(Self::Cloud { backend, .. }, Self::Cloud { backend: other, .. }) => (backend, other),
			(Self::Local(path), Self::Local(folder)) => {
				let folder = WingPath::local(folder);
				if is_one_item(&WingPath::local(path), &folder).await {
					return Ok(true);
				}
				for above in path.ancestors().skip(1) {
					// A link to the folder is a way into it.
					let Ok(above) = tokio::fs::canonicalize(above).await else {
						continue;
					};
					if is_one_item(&WingPath::local(above), &folder).await {
						return Ok(true);
					}
				}
				return Ok(false);
			}
			_ => return Ok(false),
		};
		if self.same_volume(folder) {
			let (names, wanted) = (self.names(), folder.names());
			let Some(names) = names.get(..wanted.len()) else {
				return Ok(false);
			};
			let pairs = || names.iter().zip(&wanted);
			if pairs().any(|(name, wanted)| fold_key(name) != fold_key(wanted)) {
				return Ok(false);
			}
			let mut at = self.at("");
			for (name, wanted) in pairs() {
				if name != wanted && !at.has_as_one(name, wanted).await? {
					return Ok(false);
				}
				at = at.join(name);
			}
			return Ok(true);
		}
		if backend.backend_type() != other.backend_type() {
			return Ok(false);
		}
		let Some(id) = folder.id().await? else {
			return Ok(false);
		};
		let mut at = Some(self.clone());
		while let Some(item) = at {
			if item.id().await?.as_ref() == Some(&id) {
				return Ok(true);
			}
			at = item.parent();
		}
		Ok(false)
	}

	/// Whether two spellings of a name lead to one item in this folder. A service lists both
	/// only when they are two.
	async fn has_as_one(&self, name: &str, other: &str) -> Result<bool, VolumeError> {
		let listed = self.children().await?;
		if [name, other]
			.iter()
			.all(|name| listed.iter().any(|it| it == name))
		{
			return Ok(false);
		}
		let both = (
			self.join(name).kind().await?,
			self.join(other).kind().await?,
		);
		Ok(matches!(both, (Some(_), Some(_))))
	}

	async fn id(&self) -> Result<Option<String>, VolumeError> {
		match self {
			Self::Local(_) => Ok(None),
			Self::Cloud { backend, path, .. } => backend.item_id(path).await,
		}
	}

	/// The kind of entry at this path, or `None` when nothing is there.
	pub async fn kind(&self) -> Result<Option<EntryKind>, VolumeError> {
		match self {
			Self::Local(path) => match tokio::fs::symlink_metadata(path).await {
				Ok(m) if m.is_dir() => Ok(Some(EntryKind::Directory)),
				Ok(m) if m.file_type().is_symlink() => Ok(Some(EntryKind::Symlink)),
				Ok(_) => Ok(Some(EntryKind::File)),
				Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
				Err(e) => Err(e.into()),
			},
			Self::Cloud { backend, path, .. } => {
				if path.as_os_str().is_empty() {
					return Ok(Some(EntryKind::Directory));
				}
				match backend.metadata(path).await {
					Ok(m) => Ok(Some(m.kind)),
					Err(VolumeError::Io(e)) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
					Err(e) => Err(e),
				}
			}
		}
	}

	/// Size in bytes of the file at this path.
	async fn size(&self) -> Result<u64, VolumeError> {
		match self {
			Self::Local(path) => Ok(tokio::fs::metadata(path).await?.len()),
			Self::Cloud { backend, path, .. } => Ok(backend.metadata(path).await?.size),
		}
	}

	/// Bytes of every file at or below this path; links count as nothing.
	///
	/// A cloud folder is listed once more than the copy itself lists it, which
	/// is the price of a percentage that moves with the bytes.
	fn tree_size(
		&self,
	) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<u64, VolumeError>> + Send + '_>>
	{
		Box::pin(async move {
			match self.kind().await? {
				Some(EntryKind::File) => self.size().await,
				Some(EntryKind::Directory) => {
					let mut total = 0;
					for name in self.children().await? {
						total += self.join(&name).tree_size().await?;
					}
					Ok(total)
				}
				_ => Ok(0),
			}
		})
	}

	async fn children(&self) -> Result<Vec<String>, VolumeError> {
		match self {
			Self::Local(path) => {
				let mut names = Vec::new();
				let mut entries = tokio::fs::read_dir(path).await?;
				while let Some(entry) = entries.next_entry().await? {
					names.push(entry.file_name().to_string_lossy().into_owned());
				}
				Ok(names)
			}
			Self::Cloud { backend, path, .. } => Ok(backend
				.read_dir(path)
				.await?
				.into_iter()
				.map(|e| e.name)
				.collect()),
		}
	}

	async fn create_dir(&self) -> Result<(), VolumeError> {
		match self {
			Self::Local(path) => Ok(tokio::fs::create_dir_all(path).await?),
			Self::Cloud { backend, path, .. } => backend.create_directory(path, true).await,
		}
	}

	async fn remove(&self, kind: EntryKind) -> Result<(), VolumeError> {
		match self {
			Self::Local(path) if kind == EntryKind::Directory => {
				Ok(tokio::fs::remove_dir_all(path).await?)
			}
			Self::Local(path) => Ok(tokio::fs::remove_file(path).await?),
			Self::Cloud { backend, path, .. } => backend.delete(path).await,
		}
	}

	/// Removes what a person did not choose to delete, to the trash if the service has one.
	async fn discard(&self, kind: EntryKind) -> Result<(), VolumeError> {
		if let Self::Cloud { backend, path, .. } = self {
			match backend.trash(path).await {
				Err(VolumeError::Unsupported(_)) => {}
				done => return done,
			}
		}
		self.remove(kind).await
	}

	/// Gives the item another name on the same disk or service, where nothing has that name.
	async fn rename(&self, to: &Self) -> Result<(), VolumeError> {
		match (self, to) {
			(Self::Local(from), Self::Local(to)) => Ok(tokio::fs::rename(from, to).await?),
			(Self::Cloud { backend, path, .. }, Self::Cloud { path: to, .. }) => {
				backend.rename(path, to).await
			}
			_ => Err(VolumeError::Unsupported("rename to another volume".into())),
		}
	}
}

/// Copies one file between endpoints through this device and returns the bytes moved. A file at
/// the destination stays as it is until the new one is complete.
///
/// `progress` hears how many bytes of the file have moved, counted from its start.
pub async fn transfer_file(
	source: &Endpoint,
	destination: &Endpoint,
	progress: ByteProgress<'_>,
) -> Result<u64, VolumeError> {
	match (source, destination) {
		(Endpoint::Local(from), Endpoint::Local(to)) => copy_on_disk(from, to, progress).await,
		// An upload that fails because the service went away starts that file again
		// once it is back. Drive and OneDrive continue their upload sessions on their own first.
		(Endpoint::Local(from), Endpoint::Cloud { backend, path, .. }) => {
			retry_transient("upload", || {
				backend.write_from_file_reporting(path, from, progress)
			})
			.await
		}
		(Endpoint::Cloud { backend, path, .. }, Endpoint::Local(to)) => {
			if let Some(parent) = to.parent() {
				tokio::fs::create_dir_all(parent).await?;
			}
			backend.read_to_file_reporting(path, to, progress).await
		}
		(
			Endpoint::Cloud {
				backend: from_backend,
				path: from,
				..
			},
			Endpoint::Cloud {
				backend: to_backend,
				path: to,
				..
			},
		) => {
			let temp = tempfile::Builder::new()
				.prefix("wingdrive-cloud-copy-")
				.tempfile()?
				.into_temp_path();
			// The file moves twice, down then up: each pass is half of its bytes.
			let bytes = from_backend
				.read_to_file_reporting(from, &temp, &|done| progress(done / 2))
				.await?;
			let upload_half = |done: u64| progress(bytes - bytes / 2 + done.min(bytes) / 2);
			retry_transient("upload", || {
				to_backend.write_from_file_reporting(to, &temp, &upload_half)
			})
			.await?;
			drop(temp);
			Ok(bytes)
		}
	}
}

/// Running totals of a cloud transfer.
#[derive(Debug, Default, Clone, Serialize, Deserialize)]
pub struct TransferTotals {
	pub copied: usize,
	pub skipped: usize,
	/// Bytes moved.
	pub bytes: u64,
	/// Bytes the progress counts as done: moved, kept from a stopped run, or skipped.
	pub settled_bytes: u64,
	pub failed: Vec<CopyError>,
	/// Failures that a record of an earlier run counts and does not name
	pub more_failed: usize,
	/// What the person should know about items that arrived in another place than they asked for.
	pub notes: Vec<String>,
}

impl TransferTotals {
	fn failures(&self) -> usize {
		self.failed.len() + self.more_failed
	}

	/// The counts from before the item that was to replace `old`.
	fn before(&self, old: &Aside) -> Self {
		let mut totals = self.clone();
		totals
			.failed
			.truncate(old.failures.saturating_sub(self.more_failed));
		let more = self.bytes.saturating_sub(old.bytes);
		totals.settled_bytes = self.settled_bytes.saturating_sub(more);
		(totals.copied, totals.bytes) = (old.copied, old.bytes);
		totals
	}

	/// The same counts with at most `most` failures and notes by name.
	fn brief(&self, most: usize) -> Self {
		let named = self.failed.len().min(most);
		Self {
			failed: self.failed[..named].to_vec(),
			more_failed: self.failures() - named,
			notes: self.notes[..self.notes.len().min(most)].to_vec(),
			..*self
		}
	}
}

/// What a transfer tells its job while it runs.
pub trait TransferObserver: Send + Sync {
	/// An item finished or was skipped; `totals` already counts it.
	fn file_done(&self, name: &str, totals: &TransferTotals);

	/// `bytes` of the file `name` moved so far, counted from the start of the file.
	fn bytes(&self, name: &str, bytes: u64) {
		let _ = (name, bytes);
	}

	/// A selected item begins.
	fn begins(&self, source: &Endpoint, destination: &Endpoint) {
		let _ = (source, destination);
	}

	/// A selected item failed.
	fn failed(&self, error: &CopyError) {
		let _ = error;
	}
}

impl<F: Fn(&str, &TransferTotals) + Send + Sync> TransferObserver for F {
	fn file_done(&self, name: &str, totals: &TransferTotals) {
		self(name, totals)
	}
}

/// "name (2).ext", "name (3).ext", ... next to `destination`.
fn other_names(destination: &Endpoint) -> impl Iterator<Item = Endpoint> + '_ {
	let name = destination.name().unwrap_or_default();
	let path = Path::new(&name);
	let stem = path
		.file_stem()
		.map(|s| s.to_string_lossy().into_owned())
		.unwrap_or_default();
	let extension = path
		.extension()
		.map(|e| format!(".{}", e.to_string_lossy()))
		.unwrap_or_default();
	(2u64..).map(move |counter| destination.with_name(&format!("{stem} ({counter}){extension}")))
}

/// "photos (old)", "photos (old 2)", ... for an item that waits next to its place. A person who
/// looks at the folder has to see it, so the name is a plain one.
fn old_names(place: &Endpoint) -> impl Iterator<Item = String> {
	let name = place.name().unwrap_or_default();
	let (stem, extension) = match name.rfind('.') {
		Some(dot) if dot > 0 => name.split_at(dot),
		_ => (&name[..], ""),
	};
	let (stem, extension) = (stem.to_string(), extension.to_string());
	(1u64..).map(move |number| match number {
		1 => format!("{stem} (old){extension}"),
		_ => format!("{stem} (old {number}){extension}"),
	})
}

/// Says why an item stays where it is.
fn refused(reason: String) -> VolumeError {
	VolumeError::Io(std::io::Error::new(
		std::io::ErrorKind::InvalidInput,
		reason,
	))
}

/// Copies or moves `source` to `destination`, recursing into folders. An item of the same
/// copy that is there already stays, and `source` gets a name next to it.
///
/// Returns `Ok(false)` when the item was skipped because of a conflict.
pub async fn transfer_tree(
	source: &Endpoint,
	destination: &Endpoint,
	is_move: bool,
	conflict: Option<FileConflictResolution>,
	totals: &mut TransferTotals,
	on_file: &dyn TransferObserver,
	journal: &mut TransferJournal<'_>,
) -> Result<bool, VolumeError> {
	let mut transfer = Transfer {
		is_move,
		conflict,
		totals,
		on_file,
		journal,
	};
	transfer
		.selected(source, destination, &Siblings::default())
		.await
}

/// One run of a copy or move.
struct Transfer<'t, 'j> {
	is_move: bool,
	conflict: Option<FileConflictResolution>,
	totals: &'t mut TransferTotals,
	on_file: &'t dyn TransferObserver,
	journal: &'t mut TransferJournal<'j>,
}

/// What becomes of an item.
enum Decision {
	/// It goes to this place, and takes that of an old item of this kind.
	Goes(Endpoint, Option<EntryKind>),
	/// Nothing is left to do. Says whether the item is there.
	Settled(bool),
}

impl Transfer<'_, '_> {
	/// Copies or moves the selected items, and goes on after one that fails. `shown` are the
	/// items as the person chose them. Fails only when the job has to stop.
	async fn batch(
		&mut self,
		sources: &[Result<Endpoint, String>],
		shown: &[String],
		destination: &Endpoint,
		into_folder: bool,
	) -> Result<(), VolumeError> {
		let names: Vec<_> = sources
			.iter()
			.map(|source| source.as_ref().ok().and_then(Endpoint::name))
			.collect();
		let siblings = match into_folder {
			true => Siblings::of(names.iter().flatten().map(String::as_str)),
			false => Siblings::default(),
		};
		// The names of the selected items have to stay as well, while the first ones go.
		let mut holds = Vec::new();
		let folders = sources.iter().flatten().filter_map(Endpoint::parent);
		let target = match into_folder {
			true => Some(destination.clone()),
			false => destination.parent(),
		};
		for folder in folders.chain(target) {
			let key = folder.display();
			if !holds.iter().any(|(held, _)| *held == key) {
				// A folder that cannot be listed fails with its items below.
				if let Ok(Some(hold)) = self.hold(&folder).await {
					holds.push(hold);
				}
			}
		}
		self.finish_the_last(sources, destination).await?;

		for (index, (source, name)) in sources.iter().zip(names).enumerate() {
			self.journal.source = index;
			self.journal.closes = 0;
			let outcome = match (source, name) {
				(Ok(source), Some(name)) => {
					let place = match into_folder {
						true => destination.join(&name),
						false => destination.clone(),
					};
					self.on_file.begins(source, &place);
					self.selected(source, &place, &siblings).await
				}
				_ if self.journal.is_past() => Ok(true),
				(source, _) => {
					let reason = match source {
						Ok(_) => "source has no name",
						Err(error) => error,
					};
					self.give_up(destination).await;
					let depth = destination.names().len() + usize::from(into_folder);
					match self.journal.has_moved_all(depth) {
						true => Ok(true),
						false => Err(VolumeError::InvalidData(reason.to_string())),
					}
				}
			};
			match outcome {
				Ok(_) => {}
				Err(error) if is_stop(&error) => return Err(error),
				Err(error) => {
					let error = CopyError {
						source: PathBuf::from(&shown[index]),
						destination: PathBuf::from(destination.display()),
						error: error.to_string(),
					};
					self.on_file.failed(&error);
					self.totals.failed.push(error);
				}
			}
		}
		self.give_up(destination).await;
		Ok(())
	}

	/// Gives back an old item that still waits for a new one. The source of the new one cannot be
	/// reached, or somebody took it away.
	async fn give_up(&mut self, destination: &Endpoint) {
		if let Some(old) = self.journal.aside.clone() {
			let place = destination.at(&old.place);
			let gone = Err(VolumeError::NotFound(old.place.clone()));
			let _ = self.settle(Some(old), None, &place, gone).await;
		}
	}

	/// Counts the item that a killed run moved last, when it could not say so any more. The
	/// source of that item is gone, so nothing else would find out. A source that is gone proves
	/// nothing by itself, and neither does an item at the place, which can be the old one.
	async fn finish_the_last(
		&mut self,
		sources: &[Result<Endpoint, String>],
		destination: &Endpoint,
	) -> Result<(), VolumeError> {
		let last = self.journal.stopped_at().filter(|_| self.is_move);
		let Some(last) = last.filter(|last| last.arrived || last.renames) else {
			return Ok(());
		};
		let source = match sources.get(last.source) {
			Some(Ok(source)) => Some(source),
			// Its volume is away. The record says that the new item is whole.
			Some(Err(_)) if last.arrived => None,
			_ => return Ok(()),
		};
		// Its path was made of the names that the folders had then.
		let mut holds = Vec::new();
		let folders: Vec<_> = Path::new(&last.path).ancestors().skip(1).collect();
		if let Some(source) = source {
			for folder in folders.iter().rev() {
				if let Ok(hold) = self.hold(&source.at(&folder.to_string_lossy())).await {
					holds.extend(hold);
				}
			}
		}
		let place = destination.at(&last.place);
		if !Self::is_gone(source, &last.path).await? || place.kind().await?.is_none() {
			return Ok(());
		}
		let (files, bytes) = last.adds;
		self.totals.copied += files;
		self.totals.bytes += bytes;
		self.totals.settled_bytes += match last.renames && files > 0 {
			// These bytes did not go through this device.
			true => place.tree_size().await?,
			false => bytes,
		};
		self.journal.pass();

		// It may have been the last one in a folder that takes the place of an old item.
		let Some(old) = self.journal.aside.clone() else {
			return Ok(());
		};
		let Ok(rest) = Path::new(&last.place).strip_prefix(&old.place) else {
			return Ok(());
		};
		let depth = rest.components().count();
		if depth > last.closes {
			return Ok(());
		}
		let folder = Path::new(&last.path)
			.ancestors()
			.nth(depth)
			.unwrap_or(Path::new(""));
		if Self::is_gone(source, &folder.to_string_lossy()).await? {
			let place = destination.at(&old.place);
			let _ = self.settle(Some(old), None, &place, Ok(true)).await;
		}
		Ok(())
	}

	/// Whether nothing is at this path of a source. The record decides when its volume is away.
	async fn is_gone(source: Option<&Endpoint>, path: &str) -> Result<bool, VolumeError> {
		match source {
			Some(source) => Ok(source.at(path).kind().await?.is_none()),
			None => Ok(true),
		}
	}

	/// Copies or moves a selected item, unless it is its own destination.
	async fn selected(
		&mut self,
		source: &Endpoint,
		wanted: &Endpoint,
		siblings: &Siblings,
	) -> Result<bool, VolumeError> {
		let turn = self.journal.turn(source);
		if matches!(turn, Turn::Done) {
			return self.item(source, wanted, siblings).await;
		}
		let respells = |old: Aside| old.is_source;
		if matches!(turn, Turn::At(_))
			&& self
				.journal
				.aside_of(&wanted.raw_path())
				.is_some_and(respells)
		{
			self.journal.reach(source, wanted).await?;
			return self.respell(source, wanted).await;
		}
		let holds = source.is_in(wanted).await?;
		self.journal.selected = Selected {
			size: self
				.journal
				.sizes
				.get(self.journal.source)
				.copied()
				.flatten(),
			inside: holds.then(|| source.clone()),
			path: source.raw_path(),
		};
		if matches!(turn, Turn::New) && wanted.is_in(source).await? {
			if !holds {
				return Err(refused(format!(
					"{} cannot go into itself",
					source.display()
				)));
			}
			if self.is_move && source.same_volume(wanted) && source.name() != wanted.name() {
				self.journal.reach(source, wanted).await?;
				return self.respell(source, wanted).await;
			}
			let replaces = self.conflict == Some(FileConflictResolution::Overwrite);
			if replaces || source.kind().await? == Some(EntryKind::Directory) {
				return Err(refused(format!("{} is already there", source.display())));
			}
			// A file at its own path needs conflict resolution. Only a folder can recurse.
			self.journal.selected.inside = None;
		}
		self.item(source, wanted, siblings).await
	}

	/// Changes how the name of an item is spelled, where a service takes both spellings for one.
	///
	/// Dropbox does not do that in one step, so the item goes through a third name.
	async fn respell(&mut self, source: &Endpoint, place: &Endpoint) -> Result<bool, VolumeError> {
		let known = self.journal.aside_of(&place.raw_path());
		let between = match known.and_then(|old| old.name) {
			Some(name) => name,
			None => {
				let name = Self::free_name(place).await?;
				self.journal.aside = Some(Aside {
					place: place.raw_path(),
					name: Some(name.clone()),
					is_moved: false,
					is_folder: source.kind().await? == Some(EntryKind::Directory),
					copied: self.totals.copied,
					bytes: self.totals.bytes,
					failures: self.totals.failures(),
					is_source: true,
				});
				self.journal.begin(source, place, true, self.totals).await;
				name
			}
		};
		let result = Self::rename_through(source, &place.with_name(&between), place).await;
		self.journal.aside = None;
		result?;
		self.count_moved(source, place).await;
		Ok(true)
	}

	/// The run before this one can have stopped after each of the two steps.
	async fn rename_through(
		source: &Endpoint,
		between: &Endpoint,
		place: &Endpoint,
	) -> Result<(), VolumeError> {
		if between.kind().await?.is_none() {
			let folder = place.parent().unwrap_or_else(|| place.at(""));
			let mut names = folder.children().await?.into_iter();
			if names.any(|name| Some(name) == place.name()) {
				return Ok(());
			}
			source.rename(between).await?;
		}
		let Err(error) = between.rename(place).await else {
			return Ok(());
		};
		match between.rename(source).await {
			Ok(()) => Err(error),
			Err(_) => Err(refused(format!(
				"{error}. The item has the name \"{}\" now",
				between.name().unwrap_or_default()
			))),
		}
	}

	/// Counts an item that a service moved in one step.
	async fn count_moved(&mut self, source: &Endpoint, place: &Endpoint) {
		let selected = &self.journal.selected;
		let known = selected.size.filter(|_| selected.path == source.raw_path());
		self.totals.settled_bytes += match known {
			Some(size) => size,
			// Nothing is at the source any more.
			None => self.journal.measure(place.tree_size()).await,
		};
		self.totals.copied += 1;
		self.on_file.file_done(&place.display(), self.totals);
	}

	/// Copies or moves one item with all that is in it. `siblings` are the names of the items
	/// that go to the same folder.
	fn item<'a>(
		&'a mut self,
		source: &'a Endpoint,
		wanted: &'a Endpoint,
		siblings: &'a Siblings,
	) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<bool, VolumeError>> + Send + 'a>>
	{
		Box::pin(async move {
			let turn = self.journal.turn(source);
			if matches!(turn, Turn::Done) {
				// A move that finished an item removed it, so this one was skipped or failed.
				return Ok(!self.is_move);
			}
			self.journal.reach(source, wanted).await?;
			let Some(kind) = self.journal.wait(source.kind()).await?? else {
				// The earlier run can have moved the last of it, and stopped before it could say
				// so. Otherwise somebody took it away.
				let result = match self.journal.has_moved(source) {
					true => Ok(true),
					false => Err(VolumeError::Io(std::io::Error::new(
						std::io::ErrorKind::NotFound,
						format!("{} does not exist", source.display()),
					))),
				};
				let (Turn::At(place) | Turn::Inside(place)) = turn else {
					return result;
				};
				let Some(old) = self.journal.aside_in(&wanted.at(&place)) else {
					return result;
				};
				let place = wanted.at(&old.place);
				return self.settle(Some(old), None, &place, result).await;
			};
			if kind == EntryKind::Symlink {
				// Links point at local paths that mean nothing on another storage service.
				self.totals.skipped += 1;
				return Ok(false);
			}

			let again = matches!(turn, Turn::At(_));
			let (place, old) = match turn {
				Turn::At(place) | Turn::Inside(place) => {
					let place = wanted.at(&place);
					let old = match self.journal.aside_of(&place.raw_path()) {
						Some(old) => self.move_aside(old, source, kind, &place).await?,
						None => None,
					};
					(place, old)
				}
				Turn::New | Turn::Done => {
					match self.find_place(source, wanted, kind, siblings).await? {
						Decision::Settled(done) => return Ok(done),
						Decision::Goes(place, None) => (place, None),
						Decision::Goes(place, Some(existing)) => {
							let old = self.put_aside(source, kind, &place, existing).await?;
							(place, old)
						}
					}
				}
			};
			let result = self.content(source, &place, kind, again).await;
			self.settle(old, Some(source), &place, result).await
		})
	}

	/// Decides where an item goes, and what happens to one that is there.
	async fn find_place(
		&mut self,
		source: &Endpoint,
		wanted: &Endpoint,
		kind: EntryKind,
		siblings: &Siblings,
	) -> Result<Decision, VolumeError> {
		if let Some(selected) = &self.journal.selected.inside {
			if wanted.is_in(selected).await? {
				return Err(refused(format!(
					"{} cannot go into itself",
					selected.display()
				)));
			}
		}
		let is_move = self.is_move;
		let journal = &mut *self.journal;
		let mut place = wanted.clone();
		let mut replaces = None;
		// The name of the item from before the copy that this one takes the place of.
		let mut replaced = None;
		let mut finished = false;
		let mut merges = false;
		if let (Some(existing), Some(name)) = (place.kind().await?, place.name()) {
			let files = kind == EntryKind::File && existing == EntryKind::File;
			let folders = kind == EntryKind::Directory && existing == EntryKind::Directory;
			let old = match journal.places.look(&place).await? {
				Spot::Old(it) => Some(it.to_string_lossy().into_owned()),
				Spot::Free | Spot::Own => None,
			};
			let own = journal.places.own_name(&place);
			// A move that an older version stopped may have written it for another item, whose
			// source is gone.
			let in_doubt = journal.resumed
				&& is_move
				&& old.as_ref().or(own.as_ref()).is_some_and(|it| *it != name);
			let unfinished = files && journal.left_unfinished(&place).await?;
			match (old, own) {
				(old, _) if unfinished => {
					replaces = Some(existing);
					replaced = old;
				}
				(Some(it), _) if folders => {
					place = place.with_name(&it);
					replaced = Some(it);
					merges = true;
				}
				(None, Some(it)) if folders => {
					place = place.with_name(&it);
					merges = true;
					let (wanted, kept_as) = (wanted.display(), place.display());
					let note = merged_note(Path::new(&wanted), Path::new(&kept_as));
					self.totals.notes.push(note);
				}
				(Some(it), _) if !in_doubt => {
					if files && journal.has_finished(source, &place, is_move).await? {
						finished = true;
						replaced = Some(it);
					} else {
						match self.conflict {
							Some(FileConflictResolution::Overwrite) => {
								replaces = Some(existing);
								replaced = Some(it);
							}
							Some(FileConflictResolution::AutoModifyName) => {
								(place, finished) =
									journal.another_name(source, wanted, kind, is_move).await?
							}
							Some(FileConflictResolution::Skip) => {
								self.totals.skipped += 1;
								self.totals.settled_bytes += source.tree_size().await.unwrap_or(0);
								self.on_file.file_done(&place.display(), self.totals);
								return Ok(Decision::Settled(false));
							}
							Some(FileConflictResolution::Abort) | None => {
								return Err(VolumeError::Io(std::io::Error::new(
									std::io::ErrorKind::AlreadyExists,
									format!("{} already exists", place.display()),
								)));
							}
						}
					}
				}
				_ => {
					(place, finished) = journal.another_name(source, wanted, kind, is_move).await?;
					let (wanted, kept_as) = (wanted.display(), place.display());
					let note = renamed_note(Path::new(&wanted), Path::new(&kept_as));
					self.totals.notes.push(note);
				}
			}
			if folders && in_doubt {
				journal.places.keep_all(&place);
			}
		}
		let holds_the_source = replaces == Some(EntryKind::Directory)
			&& journal.selected.inside.is_some()
			&& source.is_in(&place).await?;
		if holds_the_source {
			return Err(refused(format!(
				"{} would replace the folder that it is in",
				source.display()
			)));
		}
		let may_want = match (wanted.name(), place.name()) {
			(Some(wanted), Some(given)) => siblings.may_want(&wanted, &given),
			_ => false,
		};
		let places = &mut journal.places;
		places.take(&place, kind, replaced.as_deref(), may_want);
		if kind == EntryKind::Directory && !merges {
			places.made(&place);
		}
		if finished {
			// By the run of an older version.
			let bytes = source.size().await?;
			self.totals.copied += 1;
			self.totals.bytes += bytes;
			self.totals.settled_bytes += bytes;
			self.on_file.file_done(&place.display(), self.totals);
			return Ok(Decision::Settled(true));
		}
		Ok(Decision::Goes(place, replaces))
	}

	/// Puts the old item at `place` aside, unless the new one replaces it in one step.
	async fn put_aside(
		&mut self,
		source: &Endpoint,
		kind: EntryKind,
		place: &Endpoint,
		existing: EntryKind,
	) -> Result<Option<Aside>, VolumeError> {
		if kind == EntryKind::File && existing != EntryKind::Directory {
			let in_one_step = match place {
				Endpoint::Local(_) => true,
				Endpoint::Cloud { backend, path, .. } => {
					// The content of a Google Doc cannot be replaced from outside.
					(backend.copy_replaces() || !source.same_volume(place))
						&& !backend.edits_in_browser(path).await?
				}
			};
			if in_one_step {
				return Ok(None);
			}
		}
		let old = Aside {
			place: place.raw_path(),
			name: Some(Self::free_name(place).await?),
			is_moved: false,
			is_folder: existing == EntryKind::Directory,
			copied: self.totals.copied,
			bytes: self.totals.bytes,
			failures: self.totals.failures(),
			is_source: false,
		};
		// First the record: a run that is killed after the rename has to find the item.
		self.journal.aside = Some(old.clone());
		self.journal.begin(source, place, false, self.totals).await;
		self.move_aside(old, source, kind, place).await
	}

	/// A name next to `place` that nothing has.
	async fn free_name(place: &Endpoint) -> Result<String, VolumeError> {
		for name in old_names(place) {
			if place.with_name(&name).kind().await?.is_none() {
				return Ok(name);
			}
		}
		unreachable!("an unbounded counter always finds a free name")
	}

	/// Gives a recorded item its other name, unless the run before this one did.
	async fn move_aside(
		&mut self,
		mut old: Aside,
		source: &Endpoint,
		kind: EntryKind,
		place: &Endpoint,
	) -> Result<Option<Aside>, VolumeError> {
		let Some(name) = &old.name else {
			return Ok(Some(old));
		};
		let aside = place.with_name(name);
		let is_there = aside.kind().await?.is_some();
		if old.is_moved && !is_there {
			// The run before this one was killed after it let the old item go.
			self.journal.aside = None;
			return Ok(None);
		}
		let renamed = match is_there || place.kind().await?.is_none() {
			true => Ok(()),
			false => place.rename(&aside).await,
		};
		match renamed {
			Ok(()) => {
				old.is_moved = true;
				self.journal.aside = Some(old.clone());
				Ok(Some(old))
			}
			// What cannot be renamed goes through this device, and that replaces a file.
			Err(VolumeError::Unsupported(_)) if kind == EntryKind::File && !old.is_folder => {
				self.journal.aside = None;
				Ok(None)
			}
			// An object store has no rename. There a file and a folder can have one name.
			Err(VolumeError::Unsupported(_)) => {
				old.name = None;
				self.journal.aside = Some(old.clone());
				self.journal.begin(source, place, false, self.totals).await;
				Ok(Some(old))
			}
			Err(error) => {
				self.journal.aside = None;
				Err(error)
			}
		}
	}

	/// Ends an item whose place an old one had. The old one goes when the new one is whole, and
	/// comes back otherwise.
	async fn settle(
		&mut self,
		old: Option<Aside>,
		source: Option<&Endpoint>,
		place: &Endpoint,
		result: Result<bool, VolumeError>,
	) -> Result<bool, VolumeError> {
		let Some(old) = old else {
			return result;
		};
		let stopped = matches!(&result, Err(error) if is_stop(error));
		if stopped && self.journal.is_paused() {
			// The job goes on with it, and the record says where the old item is.
			return result;
		}
		let is_whole = result.is_ok() && self.totals.failures() == old.failures;
		let settled = if is_whole {
			self.let_go(&old, place).await
		} else {
			self.give_back(&old, source, place).await
		};
		if let Err(error) = settled {
			let name = old.name.clone().or(place.name()).unwrap_or_default();
			self.totals.notes.push(format!(
				"\"{}\" was to be replaced and is still there as \"{name}\": {error}",
				place.name().unwrap_or_default()
			));
		}
		self.journal.aside = None;
		result
	}

	/// The item at `place` that is a folder, or not, where a service has both of one name.
	fn one_of_two(place: &Endpoint, is_folder: bool) -> Endpoint {
		if is_folder {
			place.at(&format!("{}/", place.raw_path()))
		} else {
			place.clone()
		}
	}

	async fn let_go(&self, old: &Aside, place: &Endpoint) -> Result<(), VolumeError> {
		let old_place = match &old.name {
			Some(name) => place.with_name(name),
			None => Self::one_of_two(place, old.is_folder),
		};
		match old_place.kind().await? {
			// Without an old file beside it, the path of the file leads to the new folder.
			Some(kind) if (kind == EntryKind::Directory) == old.is_folder => {
				old_place.discard(kind).await
			}
			_ => Ok(()),
		}
	}

	async fn give_back(
		&mut self,
		old: &Aside,
		source: Option<&Endpoint>,
		place: &Endpoint,
	) -> Result<(), VolumeError> {
		if let Some(name) = &old.name {
			if place.with_name(name).kind().await?.is_none() {
				// A killed run recorded the name and did not get to the rename.
				return Ok(());
			}
		}
		let new = match &old.name {
			Some(_) => place.clone(),
			// Beside the old one is one of the other kind.
			None => Self::one_of_two(place, !old.is_folder),
		};
		let arrived = new
			.kind()
			.await?
			.filter(|kind| old.name.is_some() || (*kind == EntryKind::Directory) != old.is_folder);
		if let Some(kind) = arrived {
			if self.has_no_other_copy(source, &new, kind).await? {
				return Err(VolumeError::InvalidData(
					"what takes its place did not arrive whole, and holds files that have no other copy"
						.into(),
				));
			}
		}
		self.journal.start_over(old, self.totals).await;
		if let Some(kind) = arrived {
			new.discard(kind).await?;
		}
		if let Some(name) = &old.name {
			place.with_name(name).rename(place).await?;
		}
		self.totals.copied = old.copied;
		self.totals.bytes = old.bytes;
		Ok(())
	}

	/// Whether something at `place` is not at the source as well: a move took it from there, or
	/// somebody else put it here meanwhile.
	fn has_no_other_copy<'a>(
		&'a self,
		source: Option<&'a Endpoint>,
		place: &'a Endpoint,
		kind: EntryKind,
	) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<bool, VolumeError>> + Send + 'a>>
	{
		Box::pin(async move {
			let there = match source {
				Some(source) => source.kind().await?,
				None => None,
			};
			if kind != EntryKind::Directory {
				return Ok(there != Some(kind));
			}
			for name in place.children().await? {
				let child = place.join(&name);
				let Some(kind) = child.kind().await? else {
					continue;
				};
				let from = source.map(|source| source.join(&name));
				// Under another name it is a copy of this run, as long as nothing is moved.
				let is_renamed = !self.is_move && self.journal.places.wrote(place, &name);
				if kind != EntryKind::Directory && is_renamed {
					continue;
				}
				if self.has_no_other_copy(from.as_ref(), &child, kind).await? {
					return Ok(true);
				}
			}
			Ok(false)
		})
	}

	/// Moves the content of an item to its place. `again` says that an earlier run was at it.
	async fn content(
		&mut self,
		source: &Endpoint,
		place: &Endpoint,
		kind: EntryKind,
		again: bool,
	) -> Result<bool, VolumeError> {
		// A move inside one cloud volume is a server-side rename, folders included.
		if self.is_move && source.same_volume(place) && place.kind().await?.is_none() {
			self.journal.begin(source, place, true, self.totals).await;
			match source.rename(place).await {
				Ok(()) => {
					self.count_moved(source, place).await;
					return Ok(true);
				}
				Err(VolumeError::Unsupported(_)) => {}
				Err(error) => return Err(error),
			}
		}
		if kind == EntryKind::Directory {
			self.folder(source, place).await
		} else {
			self.file(source, place, again).await
		}
	}

	async fn folder(&mut self, source: &Endpoint, place: &Endpoint) -> Result<bool, VolumeError> {
		self.journal.open(source, place, self.totals).await;
		place.create_dir().await?;
		let holds = [self.hold(source).await?, self.hold(place).await?];
		// In the same order in every run, see `journal`.
		let mut names = self.journal.wait(source.children()).await??;
		if let Some(name) = self.journal.stopped_in(source) {
			// When it went between the two runs, no listing tells that it was ever there.
			if !names.contains(&name) && !self.journal.has_moved(&source.join(&name)) {
				names.push(name);
			}
		}
		names.sort();
		let siblings = Siblings::of(names.iter().map(String::as_str));
		let mut complete = true;
		let mut seen = HashSet::new();
		let (closes, count) = (self.journal.closes, names.len());
		for (index, name) in names.into_iter().enumerate() {
			self.journal.closes = match complete && index + 1 == count {
				true => closes + 1,
				false => 0,
			};
			let child = source.join(&name);
			let child_place = place.join(&name);
			let result = if seen.insert(name) {
				self.item(&child, &child_place, &siblings).await
			} else if matches!(self.journal.turn(&child), Turn::Done) {
				Ok(false)
			} else {
				Err(VolumeError::InvalidData(
					"The folder has two items with this name, and only one of them can be read"
						.into(),
				))
			};
			match result {
				Ok(true) => {}
				Ok(false) => complete = false,
				Err(error) if is_stop(&error) => return Err(error),
				Err(error) => {
					complete = false;
					self.totals.failed.push(CopyError {
						source: PathBuf::from(child.display()),
						destination: PathBuf::from(child_place.display()),
						error: error.to_string(),
					});
				}
			}
		}
		self.journal.closes = closes;
		for (folder, _) in holds.iter().flatten() {
			self.journal.held.remove(folder);
		}
		// Keep a source folder that still holds skipped or failed items.
		if self.is_move && complete {
			// The files in it are counted already.
			self.journal
				.arrived(source, place, (0, 0), self.totals)
				.await;
			match source.remove(EntryKind::Directory).await {
				// A folder of an object store is gone with the last thing in it.
				Err(VolumeError::Io(e)) if e.kind() == std::io::ErrorKind::NotFound => {}
				removed => removed?,
			}
		}
		Ok(complete)
	}

	/// Keeps the names in a folder as they are while the copy works there. The record has them
	/// too, for a later run.
	async fn hold(&mut self, folder: &Endpoint) -> Result<Option<(String, NameHold)>, VolumeError> {
		let Endpoint::Cloud { backend, path, .. } = folder else {
			return Ok(None);
		};
		let key = folder.display();
		let known = self.journal.held.get(&key).cloned().unwrap_or_default();
		let Some(hold) = backend.hold_names(path, &known).await? else {
			return Ok(None);
		};
		if !hold.names.is_empty() {
			self.journal.held.insert(key.clone(), hold.names.clone());
		}
		Ok(Some((key, hold)))
	}

	async fn file(
		&mut self,
		source: &Endpoint,
		place: &Endpoint,
		again: bool,
	) -> Result<bool, VolumeError> {
		self.journal.begin(source, place, false, self.totals).await;
		let bytes = match self.copy_inside(source, place, again).await? {
			Some(bytes) => bytes,
			None => {
				let (on_file, name) = (self.on_file, place.display());
				let progress = |done| on_file.bytes(&name, done);
				let transfer = transfer_file(source, place, &progress);
				self.journal.wait(transfer).await??
			}
		};
		if self.is_move {
			self.journal
				.arrived(source, place, (1, bytes), self.totals)
				.await;
		}
		self.totals.copied += 1;
		self.totals.bytes += bytes;
		self.totals.settled_bytes += bytes;
		if self.is_move {
			source.remove(EntryKind::File).await?;
		}
		self.on_file.file_done(&place.display(), self.totals);
		Ok(true)
	}

	/// Lets a service copy a file to another place on the same volume. `None` when it cannot.
	///
	/// A pause or a cancel waits for this. The service would go on alone, and leave a file that
	/// nobody knows of.
	async fn copy_inside(
		&self,
		source: &Endpoint,
		place: &Endpoint,
		again: bool,
	) -> Result<Option<u64>, VolumeError> {
		let (Endpoint::Cloud { backend, path, .. }, Endpoint::Cloud { path: to, .. }) =
			(source, place)
		else {
			return Ok(None);
		};
		if !source.same_volume(place) {
			return Ok(None);
		}
		if again && !backend.copy_replaces() {
			// What the earlier run left, as an old item would be aside.
			match place.kind().await? {
				Some(left) if backend.edits_in_browser(to).await? => place.discard(left).await?,
				// Through this device, which writes over it.
				Some(_) => return Ok(None),
				None => {}
			}
		}
		match backend.copy(path, to).await {
			Ok(()) => {
				let bytes = backend.metadata(to).await.map(|m| m.size).unwrap_or(0);
				self.on_file.bytes(&place.display(), bytes);
				Ok(Some(bytes))
			}
			Err(VolumeError::Unsupported(_)) => Ok(None),
			Err(error) => Err(error),
		}
	}
}

/// Shortest time between two progress updates while a file is moving.
const PROGRESS_INTERVAL: Duration = Duration::from_millis(250);

/// Turns a batch's totals and the bytes of the file in flight into job progress.
struct BatchProgress<'a> {
	ctx: &'a JobContext<'a>,
	is_move: bool,
	total_files: usize,
	/// Bytes of every source, or 0 when some size was unknown.
	total_bytes: u64,
	started_at: Instant,
	state: Mutex<ProgressState>,
}

#[derive(Default)]
struct ProgressState {
	files: usize,
	errors: usize,
	settled: u64,
	current: String,
	/// Furthest point the file in flight reached. A file that starts again keeps
	/// it, so the bar holds still instead of going back.
	current_bytes: u64,
	last_sent: Option<Instant>,
}

impl ProgressState {
	/// Records how far the file `name` got.
	fn record_bytes(&mut self, name: &str, bytes: u64) {
		if self.current != name {
			self.current = name.to_string();
			self.current_bytes = 0;
		}
		self.current_bytes = self.current_bytes.max(bytes);
	}

	/// Records a finished or skipped item.
	fn record_file(&mut self, name: &str, totals: &TransferTotals) {
		self.files = totals.copied;
		self.errors = totals.failures();
		self.settled = totals.settled_bytes;
		self.current = name.to_string();
		self.current_bytes = 0;
	}

	/// Bytes done, never more than `total` when the total is known.
	fn done(&self, total: u64) -> u64 {
		let done = self.settled + self.current_bytes;
		if total > 0 {
			done.min(total)
		} else {
			done
		}
	}
}

impl BatchProgress<'_> {
	fn send(&self, state: &ProgressState) {
		let elapsed = self.started_at.elapsed();
		let done = state.done(self.total_bytes);
		let rate = if elapsed.as_secs_f64() > 0.0 {
			done as f64 / elapsed.as_secs_f64()
		} else {
			0.0
		};
		let estimated_remaining = (self.total_bytes > 0 && rate > 0.0)
			.then(|| Duration::from_secs_f64((self.total_bytes - done) as f64 / rate));
		let progress = CopyProgress {
			phase: CopyPhase::Copying,
			current_file: state.current.clone(),
			current_source_path: None,
			files_copied: state.files,
			total_files: self.total_files.max(state.files),
			bytes_copied: done,
			total_bytes: self.total_bytes,
			current_operation: if self.is_move { "Moving" } else { "Copying" }.to_string(),
			estimated_remaining,
			preparation_complete: true,
			error_count: state.errors,
			transfer_rate: rate as f32,
			elapsed: Some(elapsed),
			strategy_metadata: None,
		};
		self.ctx
			.progress(Progress::generic(progress.to_generic_progress()));
	}
}

impl TransferObserver for BatchProgress<'_> {
	fn begins(&self, source: &Endpoint, destination: &Endpoint) {
		self.ctx.log(format!(
			"{} {} -> {}",
			if self.is_move { "Moving" } else { "Copying" },
			source.display(),
			destination.display()
		));
	}

	fn failed(&self, error: &CopyError) {
		self.ctx
			.add_non_critical_error(format!("{}: {}", error.source.display(), error.error));
	}

	fn file_done(&self, name: &str, totals: &TransferTotals) {
		let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
		state.record_file(name, totals);
		state.last_sent = Some(Instant::now());
		self.send(&state);
	}

	fn bytes(&self, name: &str, bytes: u64) {
		let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
		state.record_bytes(name, bytes);
		if state
			.last_sent
			.is_some_and(|sent| sent.elapsed() < PROGRESS_INTERVAL)
		{
			return;
		}
		state.last_sent = Some(Instant::now());
		self.send(&state);
	}
}

/// Runs a whole `FileCopyJob` batch that touches a cloud volume.
pub async fn run_cloud_batch(
	ctx: &JobContext<'_>,
	sources: &[WingPath],
	destination: &WingPath,
	move_mode: Option<&MoveMode>,
	is_move: bool,
	conflict: Option<FileConflictResolution>,
	started_at: Instant,
) -> JobResult<FileCopyOutput> {
	let volumes = ctx.volume_manager();
	let destination_endpoint = Endpoint::resolve(destination, volumes.as_deref())
		.await
		.map_err(JobError::execution)?;
	let failed = |e: VolumeError| match is_stop(&e) {
		true => JobError::Interrupted,
		false => JobError::execution(e.to_string()),
	};
	let rename = matches!(move_mode, Some(MoveMode::Rename));
	let (mut journal, mut totals) = TransferJournal::load(ctx).await;
	let mut resolved = Vec::with_capacity(sources.len());
	for source in sources {
		resolved.push(Endpoint::resolve(source, volumes.as_deref()).await);
	}
	let batch = match journal.batch {
		Some(batch) => {
			ctx.log("Resuming where the last run stopped");
			batch
		}
		None => {
			if journal.resumed {
				ctx.log("Resuming: files the stopped run finished are kept");
			}
			let is_folder =
				destination_endpoint.kind().await.map_err(failed)? == Some(EntryKind::Directory);
			if !rename && !is_folder && sources.len() > 1 {
				destination_endpoint.create_dir().await.map_err(failed)?;
			}
			// Without a size for every source the percentage falls back to counting files.
			for source in &resolved {
				let size = match source {
					Ok(source) => journal.wait(source.tree_size()).await.map_err(failed)?.ok(),
					Err(_) => None,
				};
				journal.sizes.push(size);
			}
			let total_bytes: Option<u64> = journal.sizes.iter().copied().sum();
			Batch {
				into_folder: !rename && (is_folder || sources.len() > 1),
				total_bytes: total_bytes.unwrap_or(0),
			}
		}
	};
	journal.batch = Some(batch);
	let report = BatchProgress {
		ctx,
		is_move,
		total_files: sources.len(),
		total_bytes: batch.total_bytes,
		started_at,
		state: Mutex::new(ProgressState::default()),
	};

	let shown: Vec<_> = sources.iter().map(|source| source.display()).collect();
	let mut transfer = Transfer {
		is_move,
		conflict,
		totals: &mut totals,
		on_file: &report,
		journal: &mut journal,
	};
	let done = transfer
		.batch(&resolved, &shown, &destination_endpoint, batch.into_folder)
		.await;
	if let Err(error) = done {
		if is_stop(&error) && journal.is_paused() {
			journal.pause(&totals).await;
		} else {
			for note in totals.notes {
				ctx.add_non_critical_error(note);
			}
		}
		return Err(failed(error));
	}

	for note in std::mem::take(&mut totals.notes) {
		ctx.add_non_critical_error(note);
	}
	ctx.log(format!(
		"Cloud {} finished: {} files, {} bytes, {} skipped, {} failed",
		if is_move { "move" } else { "copy" },
		totals.copied,
		totals.bytes,
		totals.skipped,
		totals.failures()
	));
	if totals.copied == 0 && totals.failures() > 0 && totals.skipped == 0 {
		return Err(JobError::execution(
			totals
				.failed
				.iter()
				.map(|f| format!("{}: {}", f.source.display(), f.error))
				.collect::<Vec<_>>()
				.join("; "),
		));
	}
	Ok(FileCopyOutput {
		copied_count: totals.copied,
		failed_count: totals.failures(),
		skipped_count: totals.skipped,
		total_bytes: totals.bytes,
		duration: started_at.elapsed(),
		failed_copies: totals.failed,
		is_move_operation: is_move,
	})
}

#[cfg(test)]
mod tests {
	use bytes::Bytes;

	use super::*;
	use crate::volume::backend::{
		BackendType, CloudBackend, CloudServiceType, LocalBackend, RawDirEntry, RawMetadata,
		TRANSFER_CHUNK_SIZE,
	};

	fn cloud(root: &Path, volume: &str, path: &str) -> Endpoint {
		Endpoint::Cloud {
			backend: Arc::new(LocalBackend::new(root)),
			path: PathBuf::from(path),
			volume: volume.to_string(),
		}
	}

	fn noop(_: &str, _: &TransferTotals) {}

	/// Collects every byte report, per file.
	#[derive(Default)]
	struct Recorder {
		bytes: Mutex<Vec<(String, u64)>>,
		files: Mutex<Vec<(String, u64)>>,
	}

	impl TransferObserver for Recorder {
		fn file_done(&self, name: &str, totals: &TransferTotals) {
			self.files
				.lock()
				.unwrap()
				.push((name.to_string(), totals.settled_bytes));
		}

		fn bytes(&self, name: &str, bytes: u64) {
			self.bytes.lock().unwrap().push((name.to_string(), bytes));
		}
	}

	#[test]
	fn the_count_holds_still_when_a_file_starts_again_and_stops_at_the_total() {
		let mut state = ProgressState::default();
		state.record_bytes("a", 40);
		// A file whose upload starts again reports from 0; the bar keeps its place.
		state.record_bytes("a", 10);
		assert_eq!(state.done(100), 40);
		state.record_bytes("a", 60);
		assert_eq!(state.done(100), 60);
		let totals = TransferTotals {
			copied: 1,
			settled_bytes: 60,
			..Default::default()
		};
		state.record_file("a", &totals);
		state.record_bytes("b", 30);
		assert_eq!(state.done(100), 90);
		// A service that reports more than the file's size never pushes past 100%.
		state.record_bytes("b", 80);
		assert_eq!(state.done(100), 100);
		// Without a known total the count is the sum.
		assert_eq!(state.done(0), 140);
	}

	#[tokio::test]
	async fn downloads_report_each_range_and_sizes_cover_whole_trees() {
		let local = tempfile::tempdir().unwrap();
		let a = tempfile::tempdir().unwrap();
		let size = TRANSFER_CHUNK_SIZE as usize * 2 + 5;
		std::fs::create_dir_all(a.path().join("album/sub")).unwrap();
		std::fs::write(a.path().join("album/big.bin"), vec![7u8; size]).unwrap();
		std::fs::write(a.path().join("album/sub/two.jpg"), "22").unwrap();

		let source = cloud(a.path(), "gdrive://a", "album");
		assert_eq!(source.tree_size().await.unwrap(), size as u64 + 2);

		let recorder = Recorder::default();
		let mut totals = TransferTotals::default();
		transfer_tree(
			&source,
			&Endpoint::Local(local.path().join("album")),
			false,
			None,
			&mut totals,
			&recorder,
			&mut TransferJournal::none(),
		)
		.await
		.unwrap();
		assert_eq!(totals.settled_bytes, size as u64 + 2);

		let big = local.path().join("album/big.bin").display().to_string();
		let reports: Vec<u64> = recorder
			.bytes
			.lock()
			.unwrap()
			.iter()
			.filter(|(name, _)| *name == big)
			.map(|(_, bytes)| *bytes)
			.collect();
		let chunk = TRANSFER_CHUNK_SIZE;
		assert_eq!(reports, [chunk, chunk * 2, size as u64]);
		let files = recorder.files.lock().unwrap();
		assert_eq!(files.last().unwrap().1, size as u64 + 2);
	}

	#[tokio::test]
	async fn upload_download_and_cross_volume_copy() {
		let local = tempfile::tempdir().unwrap();
		let a = tempfile::tempdir().unwrap();
		let b = tempfile::tempdir().unwrap();
		std::fs::create_dir_all(local.path().join("album/sub")).unwrap();
		std::fs::write(local.path().join("album/one.jpg"), "1").unwrap();
		std::fs::write(local.path().join("album/sub/two.jpg"), "22").unwrap();

		let mut totals = TransferTotals::default();
		transfer_tree(
			&Endpoint::Local(local.path().join("album")),
			&cloud(a.path(), "gdrive://a", "album"),
			false,
			None,
			&mut totals,
			&noop,
			&mut TransferJournal::none(),
		)
		.await
		.unwrap();
		assert_eq!((totals.copied, totals.bytes), (2, 3));
		assert_eq!(
			std::fs::read_to_string(a.path().join("album/sub/two.jpg")).unwrap(),
			"22"
		);

		// Cloud to cloud on different volumes goes through a temp file.
		let mut totals = TransferTotals::default();
		transfer_tree(
			&cloud(a.path(), "gdrive://a", "album/one.jpg"),
			&cloud(b.path(), "s3://b", "one.jpg"),
			false,
			None,
			&mut totals,
			&noop,
			&mut TransferJournal::none(),
		)
		.await
		.unwrap();
		assert_eq!(
			std::fs::read_to_string(b.path().join("one.jpg")).unwrap(),
			"1"
		);

		// Download with a move deletes the cloud source.
		let mut totals = TransferTotals::default();
		transfer_tree(
			&cloud(b.path(), "s3://b", "one.jpg"),
			&Endpoint::Local(local.path().join("back.jpg")),
			true,
			None,
			&mut totals,
			&noop,
			&mut TransferJournal::none(),
		)
		.await
		.unwrap();
		assert_eq!(
			std::fs::read_to_string(local.path().join("back.jpg")).unwrap(),
			"1"
		);
		assert!(!b.path().join("one.jpg").exists());
	}

	#[tokio::test]
	async fn same_volume_move_is_a_rename() {
		let a = tempfile::tempdir().unwrap();
		std::fs::create_dir_all(a.path().join("x/deep")).unwrap();
		std::fs::write(a.path().join("x/deep/f.txt"), "f").unwrap();
		let mut totals = TransferTotals::default();
		transfer_tree(
			&cloud(a.path(), "gdrive://a", "x"),
			&cloud(a.path(), "gdrive://a", "y"),
			true,
			None,
			&mut totals,
			&noop,
			&mut TransferJournal::none(),
		)
		.await
		.unwrap();
		assert_eq!(totals.copied, 1, "one rename for the whole folder");
		assert!(a.path().join("y/deep/f.txt").exists());
		assert!(!a.path().join("x").exists());
	}

	/// A run after a restart replaces the partial file the stopped run left,
	/// keeps files that run finished, and still refuses the user's own files.
	#[tokio::test]
	async fn a_resumed_copy_tells_its_own_files_from_the_users() {
		let local = tempfile::tempdir().unwrap();
		let cloud_root = tempfile::tempdir().unwrap();
		std::fs::create_dir(local.path().join("batch")).unwrap();
		for (name, body) in [
			("done.txt", "done!"),
			("partial.txt", "full body"),
			("user.txt", "new"),
		] {
			std::fs::write(local.path().join("batch").join(name), body).unwrap();
		}
		std::fs::create_dir(cloud_root.path().join("batch")).unwrap();
		// What the stopped run left: a finished file and an empty placeholder.
		std::fs::write(cloud_root.path().join("batch/done.txt"), "done!").unwrap();
		std::fs::write(cloud_root.path().join("batch/partial.txt"), "").unwrap();
		// A file the user had, with another size.
		std::fs::write(cloud_root.path().join("batch/user.txt"), "the user's").unwrap();

		let source = Endpoint::Local(local.path().join("batch"));
		let target = cloud(cloud_root.path(), "onedrive://a", "batch");
		let mut journal = after_a_stop(Some(target.join("partial.txt")));
		let mut totals = TransferTotals::default();
		let complete = transfer_tree(
			&source,
			&target,
			false,
			None,
			&mut totals,
			&noop,
			&mut journal,
		)
		.await
		.unwrap();

		assert!(!complete, "the user's file is not replaced");
		assert_eq!(totals.copied, 2);
		assert_eq!(totals.failed.len(), 1);
		assert!(totals.failed[0].error.contains("already exists"));
		assert_eq!(
			std::fs::read_to_string(cloud_root.path().join("batch/partial.txt")).unwrap(),
			"full body"
		);
		assert_eq!(
			std::fs::read_to_string(cloud_root.path().join("batch/user.txt")).unwrap(),
			"the user's"
		);
	}

	#[tokio::test]
	async fn a_file_copied_to_its_own_folder_follows_the_conflict_choice() {
		let root = tempfile::tempdir().unwrap();
		std::fs::write(root.path().join("a.txt"), "original").unwrap();
		for file in [
			cloud(root.path(), "gdrive://a", "a.txt"),
			Endpoint::Local(root.path().join("a.txt")),
		] {
			let mut totals = TransferTotals::default();
			for choice in [
				None,
				Some(FileConflictResolution::Skip),
				Some(FileConflictResolution::AutoModifyName),
			] {
				let result = transfer_tree(
					&file,
					&file,
					false,
					choice,
					&mut totals,
					&noop,
					&mut TransferJournal::none(),
				)
				.await;
				match choice {
					None => assert!(result.unwrap_err().to_string().contains("already exists")),
					Some(FileConflictResolution::Skip) => assert!(!result.unwrap()),
					_ => assert!(result.unwrap()),
				}
			}
			assert_eq!((totals.copied, totals.skipped), (1, 1));
			let copy = root.path().join("a (2).txt");
			assert_eq!(std::fs::read_to_string(&copy).unwrap(), "original");
			assert_eq!(
				std::fs::read_to_string(root.path().join("a.txt")).unwrap(),
				"original"
			);
			std::fs::remove_file(copy).unwrap();
		}
	}

	#[tokio::test]
	async fn conflicts_follow_the_resolution() {
		let local = tempfile::tempdir().unwrap();
		let a = tempfile::tempdir().unwrap();
		std::fs::write(local.path().join("f.txt"), "new").unwrap();
		std::fs::write(a.path().join("f.txt"), "old").unwrap();
		let source = Endpoint::Local(local.path().join("f.txt"));
		let target = cloud(a.path(), "gdrive://a", "f.txt");

		let mut totals = TransferTotals::default();
		let error = transfer_tree(
			&source,
			&target,
			false,
			None,
			&mut totals,
			&noop,
			&mut TransferJournal::none(),
		)
		.await
		.unwrap_err();
		assert!(error.to_string().contains("already exists"));

		assert!(!transfer_tree(
			&source,
			&target,
			false,
			Some(FileConflictResolution::Skip),
			&mut totals,
			&noop,
			&mut TransferJournal::none()
		)
		.await
		.unwrap());
		assert_eq!(
			std::fs::read_to_string(a.path().join("f.txt")).unwrap(),
			"old"
		);

		transfer_tree(
			&source,
			&target,
			false,
			Some(FileConflictResolution::AutoModifyName),
			&mut totals,
			&noop,
			&mut TransferJournal::none(),
		)
		.await
		.unwrap();
		assert_eq!(
			std::fs::read_to_string(a.path().join("f (2).txt")).unwrap(),
			"new"
		);

		transfer_tree(
			&source,
			&target,
			false,
			Some(FileConflictResolution::Overwrite),
			&mut totals,
			&noop,
			&mut TransferJournal::none(),
		)
		.await
		.unwrap();
		assert_eq!(
			std::fs::read_to_string(a.path().join("f.txt")).unwrap(),
			"new"
		);
	}

	/// A storage service in memory. Paths use "/", and a folder is an item without content.
	#[derive(Debug, Default)]
	struct Service {
		items: Mutex<std::collections::BTreeMap<String, Option<Bytes>>>,
		/// Treats names as one that differ only in case, as OneDrive and Dropbox do.
		ignores_case: bool,
		/// Lists this name a second time, for a service that lets two items have one name.
		twice: Option<&'static str>,
		/// Renames and copies items, to a name that nothing has.
		renames: bool,
		/// The file with this content cannot be read.
		broken: Option<&'static str>,
		/// Nothing can get this path.
		refuses: Option<&'static str>,
	}

	impl Service {
		fn that_ignores_case() -> Arc<Self> {
			Arc::new(Self {
				ignores_case: true,
				..Default::default()
			})
		}

		fn with(self: Arc<Self>, files: &[(&str, &str)]) -> Arc<Self> {
			for (path, content) in files {
				for (at, _) in path.match_indices('/') {
					let folder = path[..at].to_string();
					self.items.lock().unwrap().entry(folder).or_default();
				}
				let content = Some(Bytes::from(content.to_string()));
				self.items.lock().unwrap().insert(path.to_string(), content);
			}
			self
		}

		fn at(self: &Arc<Self>, path: &str) -> Endpoint {
			Endpoint::Cloud {
				backend: self.clone(),
				path: PathBuf::from(path),
				volume: format!("onedrive://{:p}", Arc::as_ptr(self)),
			}
		}

		fn files(&self) -> Vec<(String, String)> {
			let items = self.items.lock().unwrap();
			let text = |content: &Bytes| String::from_utf8(content.to_vec()).unwrap();
			items
				.iter()
				.filter_map(|(path, content)| Some((path.clone(), text(content.as_ref()?))))
				.collect()
		}

		/// The contents at `folder` or below it, sorted.
		fn contents(&self, folder: &str) -> Vec<String> {
			let below = format!("{folder}/");
			let mut contents: Vec<String> = self
				.files()
				.into_iter()
				.filter(|(path, _)| path.starts_with(&below))
				.map(|(_, content)| content)
				.collect();
			contents.sort();
			contents
		}

		/// The path as the service writes it.
		fn spelled(&self, path: &Path) -> String {
			let mut found = String::new();
			for part in path.components() {
				let part = part.as_os_str().to_string_lossy();
				let wanted = match &found[..] {
					"" => part.into_owned(),
					folder => format!("{folder}/{part}"),
				};
				let same = |other: &&String| {
					self.ignores_case && other.to_lowercase() == wanted.to_lowercase()
				};
				let items = self.items.lock().unwrap();
				found = match items.keys().find(same) {
					Some(other) if !items.contains_key(&wanted) => other.clone(),
					_ => wanted,
				};
			}
			found
		}

		fn copy_to_free(&self, from: &Path, to: &Path) -> Result<(), VolumeError> {
			if !self.renames {
				return Err(VolumeError::Unsupported("rename or copy".into()));
			}
			self.item(from)?;
			if self.item(to).is_ok() {
				return Err(VolumeError::Service(format!("{} is in use", to.display())));
			}
			let (from, to) = (self.spelled(from), self.spelled(to));
			let below = format!("{from}/");
			if to.starts_with(&below) {
				return Err(VolumeError::Service(format!("{to} is in what moves")));
			}
			if self.refuses == Some(&to[..]) {
				return Err(VolumeError::Service(format!("{to} is no name here")));
			}
			let mut items = self.items.lock().unwrap();
			let moved: Vec<_> = items
				.iter()
				.filter(|(path, _)| **path == from || path.starts_with(&below))
				.map(|(path, content)| (format!("{to}{}", &path[from.len()..]), content.clone()))
				.collect();
			items.extend(moved);
			Ok(())
		}

		fn item(&self, path: &Path) -> Result<Option<Bytes>, VolumeError> {
			let path = self.spelled(path);
			let items = self.items.lock().unwrap();
			items.get(&path).cloned().ok_or_else(|| {
				VolumeError::Io(std::io::Error::new(std::io::ErrorKind::NotFound, path))
			})
		}
	}

	#[async_trait::async_trait]
	impl VolumeBackend for Service {
		async fn read(&self, path: &Path) -> Result<Bytes, VolumeError> {
			Ok(self.item(path)?.unwrap_or_default())
		}

		async fn read_range(
			&self,
			path: &Path,
			range: std::ops::Range<u64>,
		) -> Result<Bytes, VolumeError> {
			let content = self.read(path).await?;
			if self.broken.is_some_and(|broken| content == broken) {
				return Err(VolumeError::Service("broken".into()));
			}
			Ok(content.slice(range.start as usize..range.end as usize))
		}

		async fn write(&self, path: &Path, data: Bytes) -> Result<(), VolumeError> {
			let path = self.spelled(path);
			self.items.lock().unwrap().insert(path, Some(data));
			Ok(())
		}

		async fn read_dir(&self, path: &Path) -> Result<Vec<RawDirEntry>, VolumeError> {
			let folder = self.spelled(path);
			let items = self.items.lock().unwrap();
			let listed = items.iter().filter_map(|(path, content)| {
				let name = path.strip_prefix(&folder)?;
				let name = match &folder[..] {
					"" => name,
					_ => name.strip_prefix('/')?,
				};
				(!name.is_empty() && !name.contains('/')).then(|| RawDirEntry {
					name: name.to_string(),
					kind: match content {
						Some(_) => EntryKind::File,
						None => EntryKind::Directory,
					},
					size: content.as_ref().map_or(0, |content| content.len() as u64),
					modified: None,
					created: None,
					inode: None,
					revision: None,
				})
			});
			let mut listed: Vec<_> = listed.collect();
			let twice = listed
				.iter()
				.find(|entry| Some(&entry.name[..]) == self.twice);
			listed.extend(twice.cloned());
			Ok(listed)
		}

		async fn metadata(&self, path: &Path) -> Result<RawMetadata, VolumeError> {
			let content = self.item(path)?;
			Ok(RawMetadata {
				kind: match &content {
					Some(_) => EntryKind::File,
					None => EntryKind::Directory,
				},
				size: content.map_or(0, |content| content.len() as u64),
				modified: None,
				created: None,
				accessed: None,
				inode: None,
				permissions: None,
				revision: None,
			})
		}

		async fn exists(&self, path: &Path) -> Result<bool, VolumeError> {
			Ok(self.item(path).is_ok())
		}

		async fn delete(&self, path: &Path) -> Result<(), VolumeError> {
			let path = self.spelled(path);
			let below = format!("{path}/");
			let mut items = self.items.lock().unwrap();
			items.retain(|item, _| *item != path && !item.starts_with(&below));
			Ok(())
		}

		async fn create_directory(&self, path: &Path, _: bool) -> Result<(), VolumeError> {
			let path = self.spelled(path);
			self.items.lock().unwrap().entry(path).or_default();
			Ok(())
		}

		fn is_local(&self) -> bool {
			false
		}

		fn backend_type(&self) -> BackendType {
			BackendType::Cloud(CloudServiceType::OneDrive)
		}

		async fn rename(&self, from: &Path, to: &Path) -> Result<(), VolumeError> {
			self.copy_to_free(from, to)?;
			self.delete(from).await
		}

		async fn copy(&self, from: &Path, to: &Path) -> Result<(), VolumeError> {
			if self.renames && self.item(from)?.is_none() {
				return Err(VolumeError::Unsupported("a folder".into()));
			}
			self.copy_to_free(from, to)
		}
	}

	const EVERY_CHOICE: [Option<FileConflictResolution>; 5] = [
		None,
		Some(FileConflictResolution::Abort),
		Some(FileConflictResolution::Skip),
		Some(FileConflictResolution::AutoModifyName),
		Some(FileConflictResolution::Overwrite),
	];

	/// Two files, and two folders with a file of one name, that differ only in case.
	const TWINS: [(&str, &str); 6] = [
		("box/A.txt", "upper"),
		("box/a.txt", "lower"),
		("box/Docs/x.txt", "x in Docs"),
		("box/docs/x.txt", "x in docs"),
		("box/docs/only.txt", "only in docs"),
		("box/z.txt", "z"),
	];

	fn all_of(files: &[(&str, &str)]) -> Vec<String> {
		let mut contents: Vec<String> = files.iter().map(|file| file.1.to_string()).collect();
		contents.sort();
		contents
	}

	/// Copies `source` as the job does, and returns what it counted.
	async fn transfer(
		source: &Endpoint,
		target: &Endpoint,
		is_move: bool,
		conflict: Option<FileConflictResolution>,
		journal: &mut TransferJournal<'_>,
	) -> TransferTotals {
		let mut totals = TransferTotals::default();
		transfer_tree(
			source,
			target,
			is_move,
			conflict,
			&mut totals,
			&noop,
			journal,
		)
		.await
		.unwrap();
		totals
	}

	/// The journal of a run that goes on after 3.20 was cut off while it wrote `writing`.
	fn after_a_stop(writing: Option<Endpoint>) -> TransferJournal<'static> {
		TransferJournal::of_3_20(writing.map(|writing| writing.display()))
	}

	#[tokio::test]
	async fn names_that_a_service_treats_as_one_lose_no_content() {
		for conflict in EVERY_CHOICE {
			for is_move in [false, true] {
				let source = Arc::new(Service::default()).with(&TWINS);
				let target = Service::that_ignores_case();
				let mut journal = TransferJournal::none();
				let (from, to) = (source.at("box"), target.at("box"));
				let totals = transfer(&from, &to, is_move, conflict, &mut journal).await;

				let case = format!("{conflict:?}, move: {is_move}, {:?}", target.files());
				assert_eq!(target.contents("box"), all_of(&TWINS), "{case}");
				assert_eq!((totals.copied, totals.failed.len()), (6, 0), "{case}");
				// Two files got another name, and one folder became part of the other.
				assert_eq!(totals.notes.len(), 3, "{:?}", totals.notes);
				assert_eq!(source.files().is_empty(), is_move, "{case}");
			}
		}
	}

	/// The same for a folder on this device. Windows and macOS ignore case there.
	#[tokio::test]
	async fn a_download_keeps_files_whose_names_the_disk_treats_as_one() {
		for conflict in EVERY_CHOICE {
			let source = Arc::new(Service::default()).with(&TWINS);
			let dir = tempfile::tempdir().unwrap();
			let to = Endpoint::Local(dir.path().join("box"));
			let mut journal = TransferJournal::none();
			let totals = transfer(&source.at("box"), &to, true, conflict, &mut journal).await;
			assert_eq!((totals.copied, totals.failed.len()), (6, 0));

			let mut contents = Vec::new();
			let mut folders = vec![dir.path().to_path_buf()];
			while let Some(folder) = folders.pop() {
				for entry in std::fs::read_dir(folder).unwrap() {
					let path = entry.unwrap().path();
					if path.is_dir() {
						folders.push(path);
					} else {
						contents.push(std::fs::read_to_string(path).unwrap());
					}
				}
			}
			contents.sort();
			assert_eq!(contents, all_of(&TWINS), "{conflict:?}");
		}
	}

	/// Replace is for what was there before, under whatever spelling, and only once.
	#[tokio::test]
	async fn replace_takes_an_old_file_and_none_of_its_own() {
		let source = Arc::new(Service::default()).with(&TWINS);
		let target = Service::that_ignores_case().with(&[
			("box/a.TXT", "old a"),
			("box/DOCS/X.txt", "old x"),
			("box/DOCS/kept.txt", "kept"),
		]);
		let replace = Some(FileConflictResolution::Overwrite);
		let mut journal = TransferJournal::none();
		transfer(
			&source.at("box"),
			&target.at("box"),
			false,
			replace,
			&mut journal,
		)
		.await;
		let mut expected = all_of(&TWINS);
		expected.push("kept".into());
		expected.sort();
		assert_eq!(target.contents("box"), expected, "{:?}", target.files());
	}

	/// A service that tells the names apart keeps them, and nothing gets another name.
	#[tokio::test]
	async fn a_service_that_tells_names_apart_gets_every_name() {
		let source = Arc::new(Service::default()).with(&TWINS);
		let target = Arc::new(Service::default()).with(&[("box/a.txt", "old")]);
		let replace = Some(FileConflictResolution::Overwrite);
		let mut journal = TransferJournal::none();
		let (from, to) = (source.at("box"), target.at("box"));
		let totals = transfer(&from, &to, false, replace, &mut journal).await;
		assert_eq!(target.files(), source.files());
		assert_eq!(totals.notes, Vec::<String>::new());
	}

	#[tokio::test]
	async fn a_resumed_copy_finds_the_names_that_it_gave() {
		let source = Arc::new(Service::default()).with(&TWINS);
		let target = Service::that_ignores_case();
		let (from, to) = (source.at("box"), target.at("box"));
		for conflict in EVERY_CHOICE {
			transfer(&from, &to, false, None, &mut TransferJournal::none()).await;
			let whole = target.files();
			assert_eq!(whole.len(), TWINS.len());
			// The run stopped in the middle of a file that had got another name.
			let partial = target.at("box/a (2).txt");
			let left = [("box/a (2).txt", "lo")];
			let target = target.clone().with(&left);
			let mut journal = after_a_stop(Some(partial));
			let totals = transfer(&from, &to, false, conflict, &mut journal).await;
			assert_eq!(target.files(), whole, "{conflict:?}");
			assert_eq!((totals.copied, totals.failed.len()), (6, 0), "{conflict:?}");
			target.delete(Path::new("box")).await.unwrap();
		}
	}

	/// Keep both, with a file of the user that has the name of two files of the copy. The run
	/// stopped in the second of them.
	#[tokio::test]
	async fn a_resumed_copy_takes_each_file_for_finished_once() {
		let source = Arc::new(Service::default()).with(&TWINS);
		let target = Service::that_ignores_case().with(&[("box/Docs/x.txt", "the user's")]);
		let (from, to) = (source.at("box"), target.at("box"));
		let both = Some(FileConflictResolution::AutoModifyName);
		transfer(&from, &to, false, both, &mut TransferJournal::none()).await;
		let whole = target.files();
		assert_eq!(whole.len(), TWINS.len() + 1);

		let target = target.with(&[("box/Docs/x (3).txt", "x ")]);
		let mut journal = after_a_stop(Some(target.at("box/Docs/x (3).txt")));
		let totals = transfer(&from, &to, false, both, &mut journal).await;
		assert_eq!(target.files(), whole);
		assert_eq!((totals.copied, totals.failed.len()), (6, 0));
	}

	/// The stopped run moved "A.txt" and the folder "Docs", so their only copy is at the
	/// destination, where the names of what is left lead to them.
	#[tokio::test]
	async fn a_resumed_move_does_not_replace_what_it_moved_before() {
		let source = Arc::new(Service::default()).with(&TWINS[1..2]);
		let source = source.with(&TWINS[3..]);
		let target = Service::that_ignores_case().with(&TWINS[..1]);
		let target = target.with(&TWINS[2..3]);
		let replace = Some(FileConflictResolution::Overwrite);
		let mut journal = after_a_stop(None);
		let (from, to) = (source.at("box"), target.at("box"));
		let totals = transfer(&from, &to, true, replace, &mut journal).await;
		assert_eq!(
			target.contents("box"),
			all_of(&TWINS),
			"{:?}",
			target.files()
		);
		assert_eq!((totals.copied, totals.failed.len()), (4, 0));
		assert!(source.files().is_empty());
	}

	/// The stopped run was writing a file whose path another file of the copy leads to as well.
	/// Only the part that it left is removed, and not what this run puts in its place.
	#[tokio::test]
	async fn a_resumed_run_removes_the_unfinished_file_once() {
		for conflict in EVERY_CHOICE {
			for is_move in [false, true] {
				for (path, left) in [
					("box/Docs/x.txt", Some("x i")),
					// The service keeps nothing of an upload that stops.
					("box/Docs/x.txt", None),
					// "A.txt" could not be read then, so "a.txt" had its place.
					("box/a.txt", Some("lo")),
				] {
					let source = Arc::new(Service::default()).with(&TWINS);
					let mut target = Service::that_ignores_case();
					if let Some(left) = left {
						target = target.with(&[(path, left)]);
					}
					let mut journal = after_a_stop(Some(target.at(path)));
					let (from, to) = (source.at("box"), target.at("box"));
					transfer(&from, &to, is_move, conflict, &mut journal).await;

					let case = format!("{path}, {left:?}, {conflict:?}, move: {is_move}");
					let mut expected = all_of(&TWINS);
					// A copy cannot tell whose "a.txt" is when "A.txt" comes, so it asks.
					let asks = !is_move && path == "box/a.txt";
					let replaces = matches!(
						conflict,
						Some(
							FileConflictResolution::Overwrite
								| FileConflictResolution::AutoModifyName
						)
					);
					if asks && !replaces {
						expected.retain(|content| content != "upper");
					}
					let files = target.files();
					assert_eq!(target.contents("box"), expected, "{case}: {files:?}");
				}
			}
		}
	}

	/// A move deletes each source that it finished, so one that is left was not copied. The
	/// file of the same size at the destination is another one.
	#[tokio::test]
	async fn a_resumed_move_keeps_a_source_that_it_did_not_copy() {
		let source = Arc::new(Service::default()).with(&[("box/a.txt", "mine")]);
		let target = Arc::new(Service::default()).with(&[("box/a.txt", "your")]);
		let mut journal = after_a_stop(None);
		let (from, to) = (source.at("box"), target.at("box"));
		let totals = transfer(&from, &to, true, None, &mut journal).await;
		assert_eq!(totals.failed.len(), 1);
		assert_eq!(source.contents("box"), ["mine"]);
		assert_eq!(target.contents("box"), ["your"]);
	}

	/// A path leads to one of two items with the same name. The other one is not copied, and
	/// the result has to say so.
	#[tokio::test]
	async fn an_item_that_no_path_leads_to_is_reported() {
		for is_move in [false, true] {
			let source = Arc::new(Service {
				twice: Some("a.txt"),
				..Default::default()
			});
			let source = source.with(&[("box/a.txt", "one of two")]);
			let target = Arc::new(Service::default());
			let replace = Some(FileConflictResolution::Overwrite);
			let mut journal = TransferJournal::none();
			let (from, to) = (source.at("box"), target.at("box"));
			let totals = transfer(&from, &to, is_move, replace, &mut journal).await;
			assert_eq!((totals.copied, totals.failed.len()), (1, 1));
			assert!(totals.failed[0].error.contains("two items with this name"));
			// The folder stays, with what could not be read.
			assert!(from.kind().await.unwrap().is_some());
		}
	}

	/// Links are not copied, so they replace nothing.
	#[cfg(unix)]
	#[tokio::test]
	async fn a_link_leaves_what_is_at_the_destination() {
		let dir = tempfile::tempdir().unwrap();
		let link = dir.path().join("a.txt");
		std::os::unix::fs::symlink("elsewhere", &link).unwrap();
		let target = Arc::new(Service::default()).with(&[("box/a.txt", "old")]);
		let replace = Some(FileConflictResolution::Overwrite);
		let mut journal = TransferJournal::none();
		let to = target.at("box/a.txt");
		let totals = transfer(&Endpoint::Local(link), &to, false, replace, &mut journal).await;
		assert_eq!((totals.copied, totals.skipped), (0, 1));
		assert_eq!(target.contents("box"), ["old"]);
	}

	/// Ends a run at one of the steps that change something, before or after the step.
	#[derive(Debug, Default)]
	struct Killer {
		steps: std::sync::atomic::AtomicUsize,
		/// The step at which nothing comes back any more, from 1 on
		at: std::sync::atomic::AtomicUsize,
		killed: tokio::sync::Notify,
	}

	impl Killer {
		async fn step(&self) {
			use std::sync::atomic::Ordering::SeqCst;
			if self.steps.fetch_add(1, SeqCst) + 1 == self.at.load(SeqCst) {
				self.killed.notify_one();
				std::future::pending::<()>().await;
			}
		}
	}

	/// A service that can be killed at each request that changes something, and while a file is
	/// read. Reading needs no more, as nothing changes between two reads.
	#[derive(Debug)]
	struct Mortal(Arc<dyn VolumeBackend>, Arc<Killer>);

	#[async_trait::async_trait]
	impl VolumeBackend for Mortal {
		async fn read(&self, path: &Path) -> Result<Bytes, VolumeError> {
			self.0.read(path).await
		}

		async fn read_range(
			&self,
			path: &Path,
			range: std::ops::Range<u64>,
		) -> Result<Bytes, VolumeError> {
			self.1.step().await;
			self.0.read_range(path, range).await
		}

		async fn write(&self, path: &Path, data: Bytes) -> Result<(), VolumeError> {
			self.1.step().await;
			let done = self.0.write(path, data).await;
			self.1.step().await;
			done
		}

		async fn read_dir(&self, path: &Path) -> Result<Vec<RawDirEntry>, VolumeError> {
			self.0.read_dir(path).await
		}

		async fn metadata(&self, path: &Path) -> Result<RawMetadata, VolumeError> {
			self.0.metadata(path).await
		}

		async fn exists(&self, path: &Path) -> Result<bool, VolumeError> {
			self.0.exists(path).await
		}

		async fn delete(&self, path: &Path) -> Result<(), VolumeError> {
			self.1.step().await;
			let done = self.0.delete(path).await;
			self.1.step().await;
			done
		}

		async fn create_directory(&self, path: &Path, all: bool) -> Result<(), VolumeError> {
			self.1.step().await;
			self.0.create_directory(path, all).await
		}

		fn is_local(&self) -> bool {
			false
		}

		fn backend_type(&self) -> BackendType {
			self.0.backend_type()
		}

		async fn rename(&self, from: &Path, to: &Path) -> Result<(), VolumeError> {
			self.1.step().await;
			let done = self.0.rename(from, to).await;
			self.1.step().await;
			done
		}

		fn copy_replaces(&self) -> bool {
			self.0.copy_replaces()
		}

		async fn copy(&self, from: &Path, to: &Path) -> Result<(), VolumeError> {
			self.1.step().await;
			let done = self.0.copy(from, to).await;
			self.1.step().await;
			done
		}
	}

	/// The kinds of services that a copy meets.
	#[derive(Clone, Copy, Debug, PartialEq)]
	enum Kind {
		/// Renames and copies, refuses a name that is in use, and ignores case: Dropbox, OneDrive.
		Drive,
		/// The same, and tells names apart by their case: Google Drive.
		Google,
		/// Has no rename and no folders, so a file and a folder can have one name: S3 and its kind.
		ObjectStore,
		/// A folder on this device.
		Disk,
	}

	/// A place that a test fills and looks at from outside.
	struct Shelf {
		kind: Kind,
		backend: Arc<dyn VolumeBackend>,
		dir: tempfile::TempDir,
	}

	impl Shelf {
		fn new(kind: Kind) -> Self {
			let dir = tempfile::tempdir().unwrap();
			let backend: Arc<dyn VolumeBackend> = match kind {
				Kind::Drive | Kind::Google => Arc::new(Service {
					ignores_case: kind == Kind::Drive,
					renames: true,
					..Default::default()
				}),
				Kind::ObjectStore => {
					let memory = opendal::services::Memory::default();
					let operator = opendal::Operator::new(memory).unwrap();
					Arc::new(CloudBackend::from_operator(operator, CloudServiceType::S3))
				}
				Kind::Disk => Arc::new(LocalBackend::new(dir.path())),
			};
			Self { kind, backend, dir }
		}

		fn at(&self, path: &str, killer: &Arc<Killer>) -> Endpoint {
			match self.kind {
				Kind::Disk => Endpoint::Local(self.dir.path().join(path)),
				_ => Endpoint::Cloud {
					backend: Arc::new(Mortal(self.backend.clone(), killer.clone())),
					path: PathBuf::from(path),
					volume: format!("service://{:p}", Arc::as_ptr(&self.backend)),
				},
			}
		}

		/// Adds files, and empty folders by a path with a "/" at the end.
		async fn put(&self, files: &[(&str, &str)]) {
			for (path, content) in files {
				if let Some(folder) = path.strip_suffix('/') {
					let folder = Path::new(folder);
					self.backend.create_directory(folder, true).await.unwrap();
					continue;
				}
				if let Some((folder, _)) = path.rsplit_once('/') {
					if self.kind != Kind::ObjectStore {
						let folder = Path::new(folder);
						self.backend.create_directory(folder, true).await.unwrap();
					}
				}
				let content = Bytes::from(content.to_string());
				self.backend.write(Path::new(path), content).await.unwrap();
			}
		}

		/// Every file with its content, and every folder that is empty, sorted.
		async fn files(&self) -> Vec<(String, String)> {
			let mut found = Vec::new();
			let mut pending = vec![String::new()];
			while let Some(folder) = pending.pop() {
				let entries = self.backend.read_dir(Path::new(&folder)).await.unwrap();
				if entries.is_empty() && !folder.is_empty() {
					found.push((format!("{folder}/"), String::new()));
				}
				for entry in entries {
					let path = match &folder[..] {
						"" => entry.name,
						folder => format!("{folder}/{}", entry.name),
					};
					if entry.kind == EntryKind::Directory {
						pending.push(path);
					} else {
						let content = self.backend.read(Path::new(&path)).await.unwrap();
						let content = String::from_utf8(content.to_vec()).unwrap();
						found.push((path, content));
					}
				}
			}
			found.sort();
			found
		}
	}

	/// One case: what is selected, what is at the destination before, and what the copy does.
	#[derive(Clone, Copy, Debug)]
	struct Case {
		from: Kind,
		to: Kind,
		/// Both sides on one volume
		inside: bool,
		is_move: bool,
		conflict: Option<FileConflictResolution>,
		/// The run after the kill is paused before it does anything, and a third one goes on.
		pauses: bool,
	}

	/// Folders and a file. One old file goes for a file, one for a folder, and one old folder for a
	/// file. Two names are one where case does not count. An empty folder, and one that ends with an
	/// empty folder, have no file that could say that they arrived. Both come to a free place and to
	/// one that an old file has.
	const SELECTED: [&str; 7] = [
		"from/box",
		"from/empty",
		"from/empty2",
		"from/more/Box",
		"from/nest",
		"from/nest2",
		"from/z.txt",
	];
	const NEW: [(&str, &str); 15] = [
		("from/box/a.txt", "new a"),
		("from/box/file", "new file"),
		("from/box/folder/1.txt", "new 1"),
		("from/box/folder/2.txt", "new 2"),
		("from/empty/", ""),
		("from/empty2/", ""),
		("from/more/Box/A.txt", "other a"),
		("from/more/Box/folder/1.txt", "other 1"),
		("from/more/Box/last.txt", "last"),
		("from/nest/in.txt", "new in"),
		("from/nest/last/", ""),
		("from/nest2/in.txt", "new in 2"),
		("from/nest2/last/", ""),
		("from/z.txt", "new z"),
		("from/left.txt", "not selected"),
	];
	const OLD: [(&str, &str); 7] = [
		("to/box/a.txt", "old a"),
		("to/box/folder", "old file"),
		("to/box/file/deep.txt", "old deep"),
		("to/box/kept.txt", "old kept"),
		("to/empty2", "old empty"),
		("to/nest2", "old nest"),
		("to/z.txt", "old z"),
	];

	/// Runs a case, and kills it at step `at`. The next run goes on. Returns what is there in the
	/// end with the counts, and whether the first run was killed.
	async fn run_and_kill(case: Case, at: usize) -> (String, bool) {
		let source = Shelf::new(case.from);
		let other = (!case.inside).then(|| Shelf::new(case.to));
		let target = other.as_ref().unwrap_or(&source);
		// An object store alone tells the two boxes apart.
		source.put(&NEW).await;
		target.put(&OLD).await;

		let killer = Arc::new(Killer::default());
		killer.at.store(at, std::sync::atomic::Ordering::SeqCst);
		let record = Mutex::new(None);
		let sources = SELECTED.map(|path| Ok(source.at(path, &killer)));
		let shown = SELECTED.map(str::to_string);
		let to = target.at("to", &killer);
		let run = async || {
			let (mut journal, mut totals) = TransferJournal::from_record(&record);
			let mut transfer = Transfer {
				is_move: case.is_move,
				conflict: case.conflict,
				totals: &mut totals,
				on_file: &noop,
				journal: &mut journal,
			};
			transfer.batch(&sources, &shown, &to, true).await.unwrap();
			totals
		};
		let (totals, killed) = tokio::select! {
			totals = run() => (totals, false),
			() = killer.killed.notified() => {
				let there = target.files().await;
				for (path, content) in OLD {
					// Somewhere under a name that a person can see, unless the new item is there.
					let is_there = there.iter().any(|(_, it)| it == content);
					let is_in = |it: &str, folder: &str| {
						it.strip_prefix(folder).is_some_and(|rest| rest.starts_with('/'))
					};
					let is_new = there.iter().any(|(it, content)| {
						let same_place = it == path || is_in(it, path) || is_in(path, it);
						same_place && !content.starts_with("old")
					});
					assert!(is_there || is_new, "{case:?} at {at}: {content} is lost, {there:?}");
				}
				let hidden = there.iter().any(|(path, _)| path.contains("/."));
				assert!(!hidden, "{case:?} at {at}: {there:?}");
				if case.pauses {
					let (mut journal, mut totals) = TransferJournal::from_record(&record);
					let mut transfer = Transfer {
						is_move: case.is_move,
						conflict: case.conflict,
						totals: &mut totals,
						on_file: &noop,
						journal: &mut journal,
					};
					transfer.finish_the_last(&sources, &to).await.unwrap();
					journal.pause(&totals).await;
				}
				(run().await, true)
			}
		};
		let counts = (
			totals.copied,
			totals.skipped,
			totals.failures(),
			totals.bytes,
			totals.settled_bytes,
		);
		let mut there = target.files().await;
		if other.is_some() {
			there.extend(source.files().await);
		}
		// A disk has the partial file of a run that was really killed. Here it is dropped.
		(format!("{counts:?} {there:#?}"), killed)
	}

	/// A run is killed at every step that changes something, before and after it. The next run
	/// ends with the same files and the same counts as one that was never killed.
	#[test]
	fn a_killed_run_goes_on_as_if_nothing_had_happened() {
		let ways = [
			(Kind::Disk, Kind::Drive, false),
			(Kind::Disk, Kind::ObjectStore, false),
			(Kind::Drive, Kind::Disk, false),
			(Kind::Drive, Kind::ObjectStore, false),
			(Kind::ObjectStore, Kind::Drive, false),
			(Kind::Drive, Kind::Drive, true),
			(Kind::ObjectStore, Kind::ObjectStore, true),
		];
		// These are thousands of short runs.
		let wrong: Vec<String> = std::thread::scope(|scope| {
			let runs = ways.map(|way| {
				scope.spawn(move || {
					let runtime = tokio::runtime::Builder::new_current_thread()
						.enable_all()
						.build()
						.unwrap();
					runtime.block_on(kill_at_every_step(way))
				})
			});
			runs.into_iter()
				.flat_map(|run| run.join().unwrap())
				.collect()
		});
		let cases: Vec<_> = wrong.iter().filter_map(|it| it.lines().next()).collect();
		let count = cases.len();
		assert!(wrong.is_empty(), "{count}: {cases:#?}\n{}", wrong[0]);
	}

	async fn kill_at_every_step((from, to, inside): (Kind, Kind, bool)) -> Vec<String> {
		let mut wrong = Vec::new();
		for is_move in [false, true] {
			for conflict in EVERY_CHOICE {
				let replaces = conflict == Some(FileConflictResolution::Overwrite);
				for pauses in [false, true] {
					let case = Case {
						from,
						to,
						inside,
						is_move,
						conflict,
						pauses,
					};
					if pauses && !replaces {
						continue;
					}
					let (whole, _) = run_and_kill(case, 0).await;
					for at in 1.. {
						let (after, killed) = run_and_kill(case, at).await;
						if !killed {
							assert!(
								at > SELECTED.len() || !replaces,
								"{case:?}: only {at} steps"
							);
							break;
						}
						if after != whole {
							wrong.push(format!("{case:?} at {at}: {after}\ninstead of {whole}"));
						}
					}
				}
			}
		}
		wrong
	}

	/// The result of the case above without a kill, so that the comparison means something.
	#[tokio::test]
	async fn every_new_file_arrives_and_every_old_one_has_its_end() {
		for (to, inside) in [
			(Kind::Drive, false),
			(Kind::ObjectStore, false),
			(Kind::Drive, true),
		] {
			let case = Case {
				from: Kind::Drive,
				to,
				inside,
				is_move: true,
				conflict: Some(FileConflictResolution::Overwrite),
				pauses: false,
			};
			let (whole, _) = run_and_kill(case, 0).await;
			for folder in ["to/empty/", "to/empty2/", "to/nest/last/", "to/nest2/last/"] {
				assert!(whole.contains(folder), "{case:?}: no {folder}, {whole}");
			}
			for (path, content) in NEW {
				assert!(whole.contains(content), "{case:?}: {path} is lost, {whole}");
			}
			assert!(whole.contains("old kept"), "{whole}");
			for gone in [
				"old a",
				"old file",
				"old deep",
				"old z",
				"old empty",
				"old nest",
				"(old)",
			] {
				assert!(
					!whole.contains(gone),
					"{case:?}: {gone} is still there, {whole}"
				);
			}
		}
	}

	/// What goes from the source while the job is stopped.
	#[derive(Clone, Copy, Debug)]
	struct Loss {
		selected: &'static str,
		gone: &'static str,
		new: &'static [(&'static str, &'static str)],
		old: &'static [(&'static str, &'static str)],
	}

	const TWO: &[(&str, &str)] = &[("from/box/a.txt", "new a"), ("from/box/b.txt", "new b")];
	const LOSSES: [Loss; 9] = [
		// A file that replaces a file
		Loss {
			selected: "from/a.txt",
			gone: "from/a.txt",
			new: &[("from/a.txt", "new a")],
			old: &[("to/a.txt", "old a")],
		},
		// A folder that joins a folder, and replaces the files in it
		Loss {
			selected: "from/box",
			gone: "from/box",
			new: TWO,
			old: &[("to/box/a.txt", "old a"), ("to/box/b.txt", "old b")],
		},
		// One file in it
		Loss {
			selected: "from/box",
			gone: "from/box/a.txt",
			new: TWO,
			old: &[("to/box/a.txt", "old a"), ("to/box/b.txt", "old b")],
		},
		Loss {
			selected: "from/box",
			gone: "from/box/b.txt",
			new: TWO,
			old: &[("to/box/a.txt", "old a"), ("to/box/b.txt", "old b")],
		},
		// A folder that takes the place of a file
		Loss {
			selected: "from/box",
			gone: "from/box",
			new: TWO,
			old: &[("to/box", "old box")],
		},
		Loss {
			selected: "from/box",
			gone: "from/box/b.txt",
			new: TWO,
			old: &[("to/box", "old box")],
		},
		// The same, a folder deeper
		Loss {
			selected: "from/box",
			gone: "from/box",
			new: &[
				("from/box/deep/a.txt", "new a"),
				("from/box/deep/b.txt", "new b"),
				("from/box/z.txt", "new z"),
			],
			old: &[("to/box", "old box")],
		},
		Loss {
			selected: "from/box",
			gone: "from/box/deep",
			new: &[
				("from/box/deep/a.txt", "new a"),
				("from/box/deep/b.txt", "new b"),
				("from/box/z.txt", "new z"),
			],
			old: &[("to/box/deep", "old deep")],
		},
		// A file that takes the place of a folder
		Loss {
			selected: "from/a",
			gone: "from/a",
			new: &[("from/a", "new a")],
			old: &[("to/a/deep.txt", "old a")],
		},
	];

	/// A run is killed at every step, and the source is gone before the next one: a disk was
	/// unplugged, or somebody renamed a folder. What did not arrive is a failure, it counts for
	/// nothing, and the old item is there.
	#[tokio::test]
	async fn a_source_that_goes_between_two_runs_is_a_failure() {
		let ways = [
			(Kind::Disk, Kind::Drive, false),
			(Kind::Disk, Kind::ObjectStore, false),
			(Kind::Drive, Kind::Disk, false),
			(Kind::ObjectStore, Kind::Drive, false),
			(Kind::Drive, Kind::Drive, true),
			(Kind::ObjectStore, Kind::ObjectStore, true),
		];
		let mut wrong = Vec::new();
		for (from, to, inside) in ways {
			for loss in LOSSES {
				for is_move in [true, false] {
					for at in 1.. {
						let source = Shelf::new(from);
						let other = (!inside).then(|| Shelf::new(to));
						let target = other.as_ref().unwrap_or(&source);
						source.put(loss.new).await;
						target.put(loss.old).await;
						target.put(&[("to/other.txt", "other")]).await;
						let of_target = async || {
							let mut files = target.files().await;
							files.retain(|(path, _)| path.starts_with("to/"));
							files
						};
						let before = of_target().await;

						let killer = Arc::new(Killer::default());
						killer.at.store(at, std::sync::atomic::Ordering::SeqCst);
						let record = Mutex::new(None);
						let sources = [Ok(source.at(loss.selected, &killer))];
						let shown = [loss.selected.to_string()];
						let to_folder = target.at("to", &killer);
						let run = async || {
							let (mut journal, mut totals) = TransferJournal::from_record(&record);
							let mut transfer = Transfer {
								is_move,
								conflict: Some(FileConflictResolution::Overwrite),
								totals: &mut totals,
								on_file: &noop,
								journal: &mut journal,
							};
							let done = transfer.batch(&sources, &shown, &to_folder, true).await;
							done.unwrap();
							totals
						};
						let killed = tokio::select! {
							_ = run() => false,
							() = killer.killed.notified() => true,
						};
						if !killed {
							break;
						}
						let (journal, _) = TransferJournal::from_record(&record);
						let gone = source.at(loss.gone, &killer);
						// No listing tells of an item that went before its turn.
						let was_at = loss.gone == loss.selected
							|| journal
								.stopped_at()
								.is_some_and(|at| Path::new(&at.path).starts_with(gone.path()));
						let _ = source.backend.delete(Path::new(loss.gone)).await;
						let totals = run().await;

						let there = of_target().await;
						let has = |content: &str| there.iter().any(|(_, it)| it == content);
						let arrived = loss.new.iter().filter(|(_, it)| has(it)).count();
						let is_whole = loss.new.iter().all(|(path, it)| {
							has(it) || (!was_at && Path::new(path).starts_with(loss.gone))
						});
						let mut faults = Vec::new();
						if !is_whole && totals.failures() == 0 {
							faults.push("no failure".to_string());
						}
						if totals.copied > arrived {
							faults.push(format!("counts {}, {arrived} arrived", totals.copied));
						}
						for (path, content) in loss.old {
							let is_replaced = is_whole
								|| there
									.iter()
									.any(|(it, content)| it == path && content.starts_with("new"));
							if !has(content) && !is_replaced {
								faults.push(format!("{content} is lost"));
							}
						}
						if arrived == 0 {
							if there != before {
								faults.push("not as before".to_string());
							}
							if (totals.failures(), totals.bytes) != (1, 0) {
								faults.push("not one failure".to_string());
							}
						}
						if !faults.is_empty() {
							let Loss {
								selected,
								gone,
								old,
								..
							} = loss;
							wrong.push(format!(
								"{from:?} -> {to:?}, move: {is_move}, {selected} over {old:?} without \
								 {gone}, killed at {at}: {faults:?}, there {there:?}, copied {}, failed {}",
								totals.copied,
								totals.failures(),
							));
						}
					}
				}
			}
		}
		assert!(wrong.is_empty(), "{}: {wrong:#?}", wrong.len());
	}

	/// Runs a job with two selected items until it ends. It is killed at step `at` of the first run
	/// and at step `again` of the second one, and `reaches` says for each run whether the volume of
	/// `lost` is connected. Returns what is there in the end, the totals and how many runs were
	/// killed.
	async fn run_with_a_volume_that_goes(
		lost: &(&'static str, &'static [(&'static str, &'static str)]),
		old: &[(&str, &str)],
		is_first: bool,
		is_move: bool,
		reaches: [bool; 3],
		kills: [usize; 2],
	) -> (Vec<(String, String)>, TransferTotals, usize) {
		let (gone, stays, target) = (
			Shelf::new(Kind::Drive),
			Shelf::new(Kind::Disk),
			Shelf::new(Kind::Drive),
		);
		gone.put(lost.1).await;
		stays.put(&[("from/big.txt", "new big")]).await;
		target.put(old).await;
		let record = Mutex::new(None);
		let mut killed = 0;
		for (run, is_there) in reaches.into_iter().enumerate() {
			let killer = Arc::new(Killer::default());
			let at = kills.get(run).copied().unwrap_or(0);
			killer.at.store(at, std::sync::atomic::Ordering::SeqCst);
			let mut sources = [
				match is_there {
					true => Ok(gone.at(lost.0, &killer)),
					false => Err("the volume is not connected".to_string()),
				},
				Ok(stays.at("from/big.txt", &killer)),
			];
			let mut shown = [lost.0.to_string(), "from/big.txt".to_string()];
			if !is_first {
				sources.reverse();
				shown.reverse();
			}
			let to = target.at("to", &killer);
			let (mut journal, mut totals) = TransferJournal::from_record(&record);
			let mut transfer = Transfer {
				is_move,
				conflict: Some(FileConflictResolution::Overwrite),
				totals: &mut totals,
				on_file: &noop,
				journal: &mut journal,
			};
			let done = tokio::select! {
				done = transfer.batch(&sources, &shown, &to, true) => {
					done.unwrap();
					true
				}
				() = killer.killed.notified() => false,
			};
			if done {
				return (target.files().await, totals, killed);
			}
			killed += 1;
		}
		unreachable!("the last run is not killed")
	}

	/// The volume of a selected item is not connected in some of the runs. The item counts once,
	/// as moved or as failed, however often the job goes on.
	#[tokio::test]
	async fn an_item_on_a_volume_that_goes_away_counts_once() {
		const FILE: (&str, &[(&str, &str)]) = ("from/a", &[("from/a", "new a")]);
		const FOLDER: (&str, &[(&str, &str)]) = ("from/a", &[("from/a/in.txt", "new a")]);
		let mut wrong = Vec::new();
		for (lost, old) in [
			(FILE, ("to/a", "old a")),
			(FILE, ("to/a/deep.txt", "old a")),
			(FOLDER, ("to/a/in.txt", "old a")),
			(FOLDER, ("to/a", "old a")),
		] {
			for (is_first, is_move) in [(true, true), (true, false), (false, true), (false, false)]
			{
				for reaches in [
					[false, false, false],
					[true, false, false],
					[true, false, true],
				] {
					'first: for at in 1.. {
						for again in 0.. {
							let (there, totals, killed) = run_with_a_volume_that_goes(
								&lost,
								&[old, ("to/other.txt", "other")],
								is_first,
								is_move,
								reaches,
								[at, again],
							)
							.await;
							if killed == 0 {
								break 'first;
							}
							let has = |content: &str| there.iter().any(|(_, it)| it == content);
							let mut faults = Vec::new();
							if totals.copied + totals.failures() != 2 {
								faults.push("not each once");
							}
							if !has("new big") {
								faults.push("the other item is lost");
							}
							if !has("old a") && !has("new a") {
								faults.push("the old item is lost");
							}
							if totals.copied == 2 && !has("new a") {
								faults.push("counts what did not arrive");
							}
							let is_aside = there.iter().any(|(path, _)| path.contains("(old)"));
							if is_aside && !has("new a") {
								faults.push("the old item has not its name");
							}
							if !faults.is_empty() {
								wrong.push(format!(
									"{} over {old:?}, first: {is_first}, move: {is_move}, \
									 {reaches:?}, killed at {at} and {again}: {faults:?}, copied {}, \
									 failed {:?}, there {there:?}",
									lost.1[0].0,
									totals.copied,
									totals.failed.iter().map(|it| &it.error).collect::<Vec<_>>()
								));
							}
							if again > 0 && killed == 1 {
								break;
							}
						}
					}
				}
			}
		}
		assert!(wrong.is_empty(), "{}: {wrong:#?}", wrong.len());
	}

	/// An old item that nothing replaces in one step comes back when the new one fails, also on
	/// a service without a rename.
	#[tokio::test]
	async fn an_old_item_of_another_kind_comes_back() {
		for kind in [Kind::Drive, Kind::ObjectStore, Kind::Disk] {
			for (path, new, old) in [
				(
					"folder",
					vec![("from/folder/1.txt", "1")],
					("to/folder", "old file"),
				),
				(
					"file",
					vec![("from/file", "1")],
					("to/file/deep.txt", "old deep"),
				),
			] {
				let source = Arc::new(Service {
					broken: Some("1"),
					..Default::default()
				});
				let source = source.with(&new);
				let target = Shelf::new(kind);
				target.put(&[old, ("to/other.txt", "other")]).await;
				let before = target.files().await;
				let to = target.at(&format!("to/{path}"), &Arc::default());
				let from = source.at(&format!("from/{path}"));
				let replace = Some(FileConflictResolution::Overwrite);
				let mut totals = TransferTotals::default();
				let mut journal = TransferJournal::none();
				let _ = transfer_tree(&from, &to, false, replace, &mut totals, &noop, &mut journal)
					.await;
				assert_eq!(target.files().await, before, "{kind:?}, {path}");
				assert_eq!((totals.copied, totals.bytes), (0, 0));
			}
		}
	}

	/// The source is the destination, is in it or holds it.
	#[derive(Clone, Copy, Debug)]
	struct Knot {
		files: &'static [(&'static str, &'static str)],
		source: &'static str,
		to: &'static str,
		into_folder: bool,
		/// Only a service that ignores case takes the two paths for one.
		by_case: bool,
		/// Some of what is in the source has another place to go to.
		goes_in_part: bool,
	}

	const BOX: &[(&str, &str)] = &[
		("x/box/a.txt", "a"),
		("x/box/deep/b.txt", "b"),
		("x/z.txt", "z"),
	];
	const NESTED: &[(&str, &str)] = &[
		("x/a/a/a/last.txt", "last"),
		("x/a/a/one.txt", "one"),
		("x/a/two.txt", "two"),
		("x/z.txt", "z"),
	];

	const fn knot(
		files: &'static [(&'static str, &'static str)],
		source: &'static str,
		to: &'static str,
	) -> Knot {
		Knot {
			files,
			source,
			to,
			into_folder: true,
			by_case: false,
			goes_in_part: false,
		}
	}

	const fn by_case(knot: Knot) -> Knot {
		Knot {
			by_case: true,
			..knot
		}
	}

	const HELD: &[(&str, &str)] = &[("x/a/a", "file"), ("x/a/two.txt", "two"), ("x/z.txt", "z")];

	/// The inner folder of the source belongs where the source is.
	const INNER: Knot = Knot {
		goes_in_part: true,
		..knot(NESTED, "x/a/a", "x")
	};

	const KNOTS: [Knot; 14] = [
		knot(BOX, "x/z.txt", "x"),
		knot(BOX, "x/box", "x"),
		knot(BOX, "x/box", "x/box"),
		knot(BOX, "x/box", "x/box/deep"),
		Knot {
			into_folder: false,
			..knot(BOX, "x/box", "x/box/new")
		},
		INNER,
		// A file takes the place of the folder that it is in.
		knot(HELD, "x/a/a", "x"),
		by_case(knot(BOX, "x/z.txt", "X")),
		by_case(knot(BOX, "X/Z.txt", "x")),
		by_case(knot(BOX, "x/box", "X")),
		by_case(knot(BOX, "x/box", "x/BOX")),
		by_case(knot(BOX, "x/box", "X/Box/DEEP")),
		by_case(Knot { to: "X", ..INNER }),
		by_case(Knot {
			source: "x/A/a",
			..INNER
		}),
	];

	/// Copies or moves an item to where it is, or a folder into itself. Returns what is there in
	/// the end, or `None` when the run did not end.
	async fn tie(
		kind: Kind,
		knot: Knot,
		is_move: bool,
		conflict: Option<FileConflictResolution>,
	) -> Option<(Vec<(String, String)>, TransferTotals)> {
		let shelf = Shelf::new(kind);
		shelf.put(knot.files).await;
		let killer = Arc::new(Killer::default());
		killer.at.store(300, std::sync::atomic::Ordering::SeqCst);
		let (mut journal, mut totals) = (TransferJournal::none(), TransferTotals::default());
		let mut transfer = Transfer {
			is_move,
			conflict,
			totals: &mut totals,
			on_file: &noop,
			journal: &mut journal,
		};
		let sources = [Ok(shelf.at(knot.source, &killer))];
		let shown = [knot.source.to_string()];
		let to = shelf.at(knot.to, &killer);
		tokio::select! {
			done = transfer.batch(&sources, &shown, &to, knot.into_folder) => done.unwrap(),
			() = killer.killed.notified() => return None,
		}
		Some((shelf.files().await, totals))
	}

	/// Nothing gets lost, and nothing goes on for ever, whatever a person chose.
	#[tokio::test]
	async fn an_item_that_is_its_own_destination_stays() {
		let mut wrong = Vec::new();
		for kind in [Kind::Drive, Kind::Google, Kind::ObjectStore] {
			for knot in KNOTS {
				if knot.by_case && kind != Kind::Drive {
					continue;
				}
				for is_move in [false, true] {
					for conflict in EVERY_CHOICE {
						let what = format!(
							"{kind:?}, {} -> {}, move: {is_move}, {conflict:?}",
							knot.source, knot.to
						);
						let Some((there, totals)) = tie(kind, knot, is_move, conflict).await else {
							wrong.push(format!("{what}: does not end"));
							continue;
						};
						let lost: Vec<_> = knot
							.files
							.iter()
							.filter(|(_, old)| !there.iter().any(|(_, it)| it == old))
							.collect();
						let mut before: Vec<_> = knot
							.files
							.iter()
							.map(|(path, it)| (path.to_string(), it.to_string()))
							.collect();
						before.sort();
						let replaces = conflict == Some(FileConflictResolution::Overwrite);
						// Replace has nothing to do here, and says so.
						let is_right =
							totals.failures() == 1 && (knot.goes_in_part || there == before);
						let changed = replaces && !is_right;
						if !lost.is_empty() || changed {
							wrong.push(format!(
								"{what}: lost {lost:?}, there {there:?}, copied {}, failed {:?}",
								totals.copied,
								totals.failed.iter().map(|it| &it.error).collect::<Vec<_>>()
							));
						}
					}
				}
			}
		}
		assert!(wrong.is_empty(), "{}: {wrong:#?}", wrong.len());
	}

	/// Only the case of a name changes, and the service takes both names for one. The run is
	/// killed at every step.
	#[tokio::test]
	async fn the_case_of_a_name_changes() {
		for (old, new) in [
			("x/z.txt", "x/Z.txt"),
			("x/box", "x/Box"),
			("X/box", "x/Box"),
		] {
			for conflict in EVERY_CHOICE {
				for at in 0.. {
					let case = format!("{old} -> {new}, {conflict:?}, killed at {at}");
					let shelf = Shelf::new(Kind::Drive);
					shelf.put(BOX).await;
					let killer = Arc::new(Killer::default());
					killer.at.store(at, std::sync::atomic::Ordering::SeqCst);
					let record = Mutex::new(None);
					let (source, to) = ([Ok(shelf.at(old, &killer))], shelf.at(new, &killer));
					let run = async || {
						let (mut journal, mut totals) = TransferJournal::from_record(&record);
						let mut transfer = Transfer {
							is_move: true,
							conflict,
							totals: &mut totals,
							on_file: &noop,
							journal: &mut journal,
						};
						let shown = [old.to_string()];
						transfer.batch(&source, &shown, &to, false).await.unwrap();
						totals
					};
					let (totals, killed) = tokio::select! {
						totals = run() => (totals, false),
						() = killer.killed.notified() => {
							let contents: Vec<_> =
								shelf.files().await.into_iter().map(|(_, it)| it).collect();
							assert_eq!(contents.len(), BOX.len(), "{case}: {contents:?}");
							(run().await, true)
						}
					};
					let expected = BOX.iter().map(|(path, content)| {
						(path.replace(&old.to_lowercase(), new), content.to_string())
					});
					let mut expected: Vec<_> = expected.collect();
					expected.sort();
					assert_eq!(shelf.files().await, expected, "{case}: {:?}", totals.failed);
					let bytes = if new == "x/Z.txt" { 1 } else { 2 };
					let counts = (totals.copied, totals.failures(), totals.settled_bytes);
					assert_eq!(counts, (1, 0, bytes), "{case}");
					if at > 0 && !killed {
						assert!(at > 4, "{case}");
						break;
					}
				}
			}
		}
	}

	#[tokio::test]
	async fn an_item_gets_its_name_back_when_the_service_refuses_the_new_one() {
		let service = Arc::new(Service {
			ignores_case: true,
			renames: true,
			refuses: Some("x/Z.txt"),
			..Default::default()
		});
		let service = service.with(BOX);
		let mut totals = TransferTotals::default();
		let done = transfer_tree(
			&service.at("x/z.txt"),
			&service.at("x/Z.txt"),
			true,
			None,
			&mut totals,
			&noop,
			&mut TransferJournal::none(),
		)
		.await;
		assert!(done.unwrap_err().to_string().contains("no name here"));
		let before = Arc::new(Service::default()).with(BOX).files();
		assert_eq!(service.files(), before);
		assert_eq!(totals.copied, 0);
	}

	/// A folder that a service moves in one step counts with the bytes that are in it.
	#[tokio::test]
	async fn the_progress_counts_what_a_service_moves() {
		for old in [("y/other.txt", "other"), ("y/box/other.txt", "other")] {
			let shelf = Shelf::new(Kind::Google);
			shelf.put(BOX).await;
			shelf.put(&[old]).await;
			let (from, to) = (
				shelf.at("x/box", &Arc::default()),
				shelf.at("y/box", &Arc::default()),
			);
			let mut journal = TransferJournal::none();
			let totals = transfer(&from, &to, true, None, &mut journal).await;
			// The bytes did not go through this device.
			assert_eq!((totals.settled_bytes, totals.bytes), (2, 0), "{old:?}");
		}
	}

	/// A folder took the place of a file, and somebody put a file into it before it failed.
	/// Neither that file nor the old one may go.
	#[tokio::test]
	async fn a_file_of_somebody_else_stays_in_a_folder_that_failed() {
		let source = Arc::new(Service {
			broken: Some("2"),
			..Default::default()
		});
		let source = source.with(&[("from/photos/1.txt", "1"), ("from/photos/2.txt", "2")]);
		let target = Arc::new(Service {
			renames: true,
			..Default::default()
		});
		let target = target.with(&[("to/photos", "old")]);
		let somebody = |_: &str, _: &TransferTotals| {
			target.clone().with(&[("to/photos/mine.txt", "mine")]);
		};
		let mut totals = TransferTotals::default();
		let done = transfer_tree(
			&source.at("from/photos"),
			&target.at("to/photos"),
			false,
			Some(FileConflictResolution::Overwrite),
			&mut totals,
			&somebody,
			&mut TransferJournal::none(),
		)
		.await;
		assert!(matches!(done, Ok(false)), "{done:?}");
		assert_eq!(target.contents("to"), ["1", "mine", "old"]);
		assert_eq!((totals.failed.len(), totals.notes.len()), (1, 1));
		assert!(
			totals.notes[0].contains("photos (old)"),
			"{:?}",
			totals.notes
		);
	}
}
