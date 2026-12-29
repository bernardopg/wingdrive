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
//! Progress counts bytes, not files: the batch sums the sources' sizes before
//! it starts, and each backend reports how far a file got as the service
//! confirms each range. A range sent again after a dropped connection reports
//! the same offset instead of adding to it, so the percentage never passes 100.

use std::collections::{HashMap, HashSet};
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use super::action::FileConflictResolution;
use super::job::{CopyError, CopyPhase, CopyProgress, FileCopyOutput, MoveMode};
use super::landing::{merged_note, renamed_note, OldNames, Spot};
use crate::domain::addressing::WingPath;
use crate::infra::job::prelude::*;
use crate::ops::indexing::state::EntryKind;
use crate::service::network::protocol::folder_tree::fold_key;
use crate::volume::backend::{retry_transient, ByteProgress, VolumeBackend};
use crate::volume::error::VolumeError;
use crate::volume::VolumeManager;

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
}

/// Copies one file between endpoints and returns the bytes moved.
///
/// `progress` hears how many bytes of the file have moved, counted from its start.
pub async fn transfer_file(
	source: &Endpoint,
	destination: &Endpoint,
	progress: ByteProgress<'_>,
) -> Result<u64, VolumeError> {
	match (source, destination) {
		(Endpoint::Local(from), Endpoint::Local(to)) => {
			let bytes = tokio::fs::copy(from, to).await?;
			progress(bytes);
			Ok(bytes)
		}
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
			if source.same_volume(destination) {
				match from_backend.copy(from, to).await {
					Ok(()) => {
						let bytes = from_backend.metadata(to).await.map(|m| m.size).unwrap_or(0);
						progress(bytes);
						return Ok(bytes);
					}
					Err(VolumeError::Unsupported(_)) => {}
					Err(error) => return Err(error),
				}
			}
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
#[derive(Debug, Default)]
pub struct TransferTotals {
	pub copied: usize,
	pub skipped: usize,
	/// Bytes moved.
	pub bytes: u64,
	/// Bytes the progress counts as done: moved, kept from a stopped run, or skipped.
	pub settled_bytes: u64,
	pub failed: Vec<CopyError>,
	/// What the person should know about items that arrived in another place than they asked for.
	pub notes: Vec<String>,
}

/// What a transfer tells its job while it runs.
pub trait TransferObserver: Send + Sync {
	/// An item finished or was skipped; `totals` already counts it.
	fn file_done(&self, name: &str, totals: &TransferTotals);

	/// `bytes` of the file `name` moved so far, counted from the start of the file.
	fn bytes(&self, name: &str, bytes: u64) {
		let _ = (name, bytes);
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

/// The names in one folder of the destination.
#[derive(Default)]
struct Names {
	/// Listed when something is in the way for the first time, as a folder on a service can
	/// be long.
	old: Option<OldNames>,
	/// Names of what the copy wrote or merged into, by the form that all spellings of a name
	/// share
	own: HashMap<String, Vec<String>>,
}

/// Whose the items in the folders of the destination are, by the rule of [`landing`].
///
/// [`landing`]: super::landing
#[derive(Default)]
struct Places(HashMap<String, Names>);

impl Places {
	/// Whose the item is that `place` leads to.
	async fn look(&mut self, place: &Endpoint) -> Result<Spot, VolumeError> {
		let (Some(folder), Some(name)) = (place.parent(), place.name()) else {
			return Ok(Spot::Own);
		};
		let Names { old, own } = self.0.entry(folder.display()).or_default();
		if old.is_none() {
			*old = Some(old_names(folder.children().await?, own));
		}
		let Some(old) = old else {
			return Ok(Spot::Own);
		};
		if let Endpoint::Local(path) = place {
			let found = tokio::fs::symlink_metadata(path).await?;
			// Some disks do not tell which item it is, and then both files stay. That would
			// split a folder in two, so there the names decide.
			if !found.is_dir() {
				return Ok(old.on_disk(path, &found).await);
			}
		}
		Ok(old.on_service(OsStr::new(&name), own.contains_key(&fold_key(&name))))
	}

	/// The name of the item of this copy that `place` leads to, when there is only one.
	fn own_name(&self, place: &Endpoint) -> Option<String> {
		let name = place.name()?;
		let own = &self.0.get(&place.parent()?.display())?.own;
		match own.get(&fold_key(&name))?.as_slice() {
			own if own.contains(&name) => Some(name),
			[only] => Some(only.clone()),
			_ => None,
		}
	}

	/// The copy writes to `place` now. `replaced` is the old name of what was there.
	fn take(&mut self, place: &Endpoint, replaced: Option<&str>) {
		let (Some(folder), Some(name)) = (place.parent(), place.name()) else {
			return;
		};
		let names = self.0.entry(folder.display()).or_default();
		if let Some(old) = &mut names.old {
			for taken in [Some(&name[..]), replaced].into_iter().flatten() {
				old.remove(OsStr::new(taken));
			}
		}
		let own = names.own.entry(fold_key(&name)).or_default();
		if !own.contains(&name) {
			own.push(name);
		}
	}

	/// Nothing that is in `folder` now may be replaced.
	fn keep_all(&mut self, folder: &Endpoint) {
		self.0.entry(folder.display()).or_default().old = Some(OldNames::default());
	}
}

/// The names in `listed` that are not from the copy, which wrote `own`.
fn old_names(listed: Vec<String>, own: &HashMap<String, Vec<String>>) -> OldNames {
	let all: HashSet<&String> = listed.iter().collect();
	let is_old = |name: &&String| {
		// The service may list what the copy wrote under another spelling.
		!own.get(&fold_key(name)).is_some_and(|own| {
			own.contains(name) || own.iter().any(|written| !all.contains(written))
		})
	};
	OldNames::new(listed.iter().filter(is_old).map(OsString::from).collect())
}

/// Saved in the job's checkpoint before each file a cloud copy writes.
#[derive(Debug, Default, Serialize, Deserialize)]
struct CloudCopyCheckpoint {
	/// Destination of the file being written. Empty between two files.
	writing: Option<String>,
}

/// What a cloud copy records so that a run after a restart can tell its own
/// files from files the user already had.
///
/// Some services leave a partial or empty file when an upload stops (OneDrive
/// creates the item first). A resumed run replaces the file the stopped run was
/// writing, and takes a file of the source's size as copied by that run. A move
/// deletes the source of each file it finished, so there every source that is
/// left still has to be copied. Any other existing file follows the conflict
/// resolution as usual.
pub struct TransferJournal<'a> {
	ctx: Option<&'a JobContext<'a>>,
	/// Destination the stopped run was writing.
	interrupted: Option<String>,
	/// Whether an earlier run of this job wrote files.
	resumed: bool,
	places: Places,
}

impl<'a> TransferJournal<'a> {
	/// A journal that records nothing, for transfers outside a job.
	pub fn none() -> Self {
		Self {
			ctx: None,
			interrupted: None,
			resumed: false,
			places: Places::default(),
		}
	}

	/// Loads what an earlier run of the job recorded.
	pub async fn load(ctx: &'a JobContext<'a>) -> Self {
		let checkpoint = ctx.load_state::<CloudCopyCheckpoint>().await.ok().flatten();
		Self {
			ctx: Some(ctx),
			resumed: checkpoint.is_some(),
			interrupted: checkpoint.and_then(|c| c.writing),
			places: Places::default(),
		}
	}

	/// Whether the stopped run was writing the file at `destination`.
	fn was_writing(&self, destination: &Endpoint) -> bool {
		self.interrupted.as_deref() == Some(destination.display().as_str())
	}

	/// Whether the file at `destination` is the part that the stopped run left. What this run
	/// wrote or moved to the same path since then is complete, and may be the only copy.
	async fn left_unfinished(&mut self, destination: &Endpoint) -> Result<bool, VolumeError> {
		if !self.was_writing(destination) {
			return Ok(false);
		}
		let is_old = matches!(self.places.look(destination).await?, Spot::Old(_));
		Ok(is_old || self.places.own_name(destination).is_none())
	}

	/// Whether the stopped run copied the file `source` to the file `destination`.
	async fn has_finished(
		&self,
		source: &Endpoint,
		destination: &Endpoint,
		is_move: bool,
	) -> Result<bool, VolumeError> {
		Ok(self.resumed && !is_move && destination.size().await? == source.size().await?)
	}

	/// The first other name for `source` that is free, or that the stopped run gave it. With
	/// it comes whether that run finished the file.
	async fn another_name(
		&mut self,
		source: &Endpoint,
		destination: &Endpoint,
		kind: EntryKind,
		is_move: bool,
	) -> Result<(Endpoint, bool), VolumeError> {
		for candidate in other_names(destination) {
			let Some(existing) = candidate.kind().await? else {
				return Ok((candidate, false));
			};
			let files = kind == EntryKind::File && existing == EntryKind::File;
			if !self.resumed || !files {
				continue;
			}
			if self.left_unfinished(&candidate).await? {
				candidate.remove(existing).await?;
				return Ok((candidate, false));
			}
			let is_old = matches!(self.places.look(&candidate).await?, Spot::Old(_));
			if is_old && self.has_finished(source, &candidate, is_move).await? {
				return Ok((candidate, true));
			}
		}
		unreachable!("an unbounded counter always finds a free name")
	}

	/// Records the file that is written now, or with `None` that the last one is complete. A
	/// run after a restart removes the recorded file.
	async fn writing(&self, destination: Option<&Endpoint>) {
		if let Some(ctx) = self.ctx {
			let checkpoint = CloudCopyCheckpoint {
				writing: destination.map(Endpoint::display),
			};
			if let Err(error) = ctx.save_state(&checkpoint).await {
				ctx.log(format!("Could not record the file being copied: {error}"));
			}
		}
	}
}

/// Copies or moves `source` to `destination`, recursing into folders. An item of the same
/// copy that is there already stays, and `source` gets a name next to it.
///
/// Returns `Ok(false)` when the item was skipped because of a conflict.
pub fn transfer_tree<'a, 'j: 'a>(
	source: &'a Endpoint,
	destination: &'a Endpoint,
	is_move: bool,
	conflict: Option<FileConflictResolution>,
	totals: &'a mut TransferTotals,
	on_file: &'a dyn TransferObserver,
	journal: &'a mut TransferJournal<'j>,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<bool, VolumeError>> + Send + 'a>> {
	Box::pin(async move {
		let kind = source.kind().await?.ok_or_else(|| {
			VolumeError::Io(std::io::Error::new(
				std::io::ErrorKind::NotFound,
				format!("{} does not exist", source.display()),
			))
		})?;
		if kind == EntryKind::Symlink {
			// Links point at local paths that mean nothing on another storage service.
			totals.skipped += 1;
			return Ok(false);
		}

		let wanted = destination;
		let mut destination = destination.clone();
		// The name of the item from before the copy that this one takes the place of.
		let mut replaced = None;
		let mut finished = false;
		if let (Some(existing), Some(name)) = (destination.kind().await?, destination.name()) {
			let files = kind == EntryKind::File && existing == EntryKind::File;
			let folders = kind == EntryKind::Directory && existing == EntryKind::Directory;
			let old = match journal.places.look(&destination).await? {
				Spot::Old(it) => Some(it.to_string_lossy().into_owned()),
				Spot::Free | Spot::Own => None,
			};
			let own = journal.places.own_name(&destination);
			// A stopped move may have written it for another item, whose source is gone.
			let in_doubt = journal.resumed
				&& is_move
				&& old.as_ref().or(own.as_ref()).is_some_and(|it| *it != name);
			let unfinished = files && journal.left_unfinished(&destination).await?;
			match (old, own) {
				(old, _) if unfinished => {
					destination.remove(existing).await?;
					replaced = old;
				}
				(Some(it), _) if folders => {
					destination = destination.with_name(&it);
					replaced = Some(it);
				}
				(None, Some(it)) if folders => {
					destination = destination.with_name(&it);
					let (wanted, kept_as) = (wanted.display(), destination.display());
					let note = merged_note(Path::new(&wanted), Path::new(&kept_as));
					totals.notes.push(note);
				}
				(Some(it), _) if !in_doubt => {
					if files && journal.has_finished(source, &destination, is_move).await? {
						finished = true;
						replaced = Some(it);
					} else {
						match conflict {
							Some(FileConflictResolution::Overwrite) => {
								destination.remove(existing).await?;
								replaced = Some(it);
							}
							Some(FileConflictResolution::AutoModifyName) => {
								(destination, finished) =
									journal.another_name(source, wanted, kind, is_move).await?
							}
							Some(FileConflictResolution::Skip) => {
								totals.skipped += 1;
								totals.settled_bytes += source.tree_size().await.unwrap_or(0);
								on_file.file_done(&destination.display(), totals);
								return Ok(false);
							}
							Some(FileConflictResolution::Abort) | None => {
								return Err(VolumeError::Io(std::io::Error::new(
									std::io::ErrorKind::AlreadyExists,
									format!("{} already exists", destination.display()),
								)));
							}
						}
					}
				}
				_ => {
					(destination, finished) =
						journal.another_name(source, wanted, kind, is_move).await?;
					let (wanted, kept_as) = (wanted.display(), destination.display());
					let note = renamed_note(Path::new(&wanted), Path::new(&kept_as));
					totals.notes.push(note);
				}
			}
			if folders && in_doubt {
				journal.places.keep_all(&destination);
			}
		}
		journal.places.take(&destination, replaced.as_deref());
		if finished {
			// By the stopped run.
			totals.copied += 1;
			totals.settled_bytes += source.size().await?;
			on_file.file_done(&destination.display(), totals);
			return Ok(true);
		}

		// A move inside one cloud volume is a server-side rename, folders included.
		if is_move && source.same_volume(&destination) && destination.kind().await?.is_none() {
			if let (
				Endpoint::Cloud {
					backend,
					path: from,
					..
				},
				Endpoint::Cloud { path: to, .. },
			) = (source, &destination)
			{
				match backend.rename(from, to).await {
					Ok(()) => {
						totals.copied += 1;
						totals.settled_bytes += source.tree_size().await.unwrap_or(0);
						on_file.file_done(&destination.display(), totals);
						return Ok(true);
					}
					Err(VolumeError::Unsupported(_)) => {}
					Err(error) => return Err(error),
				}
			}
		}

		if kind == EntryKind::Directory {
			destination.create_dir().await?;
			let mut complete = true;
			// In the same order after a restart, so that each item finds the name it had.
			let mut names = source.children().await?;
			names.sort();
			let mut seen = HashSet::new();
			for name in names {
				let child_source = source.join(&name);
				let child_destination = destination.join(&name);
				let result = if seen.insert(name) {
					transfer_tree(
						&child_source,
						&child_destination,
						is_move,
						conflict,
						totals,
						on_file,
						journal,
					)
					.await
				} else {
					Err(VolumeError::InvalidData(
						"The folder has two items with this name, and only one of them can be read"
							.into(),
					))
				};
				match result {
					Ok(true) => {}
					Ok(false) => complete = false,
					Err(error) => {
						complete = false;
						totals.failed.push(CopyError {
							source: PathBuf::from(child_source.display()),
							destination: PathBuf::from(child_destination.display()),
							error: error.to_string(),
						});
					}
				}
			}
			// Keep a source folder that still holds skipped or failed items.
			if is_move && complete {
				source.remove(EntryKind::Directory).await?;
			}
			return Ok(complete);
		}

		journal.writing(Some(&destination)).await;
		let name = destination.display();
		let bytes = transfer_file(source, &destination, &|done| on_file.bytes(&name, done)).await?;
		totals.copied += 1;
		totals.bytes += bytes;
		totals.settled_bytes += bytes;
		// Before the source goes, because then this is the only copy.
		journal.writing(None).await;
		if is_move {
			source.remove(EntryKind::File).await?;
		}
		on_file.file_done(&name, totals);
		Ok(true)
	})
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
		self.errors = totals.failed.len();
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
	let destination_is_folder = destination_endpoint
		.kind()
		.await
		.map_err(|e| JobError::execution(e.to_string()))?
		== Some(EntryKind::Directory);
	let rename = matches!(move_mode, Some(MoveMode::Rename));
	if !rename && !destination_is_folder && sources.len() > 1 {
		destination_endpoint
			.create_dir()
			.await
			.map_err(|e| JobError::execution(e.to_string()))?;
	}

	let mut journal = TransferJournal::load(ctx).await;
	if journal.resumed {
		ctx.log("Resuming: files the stopped run finished are kept");
	}
	let mut totals = TransferTotals::default();
	let total_sources = sources.len();
	// Without a size for every source the percentage falls back to counting files.
	let mut total_bytes = Some(0u64);
	for source in sources {
		let size = match Endpoint::resolve(source, volumes.as_deref()).await {
			Ok(endpoint) => endpoint.tree_size().await.ok(),
			Err(_) => None,
		};
		total_bytes = total_bytes.zip(size).map(|(sum, size)| sum + size);
	}
	let report = BatchProgress {
		ctx,
		is_move,
		total_files: total_sources,
		total_bytes: total_bytes.unwrap_or(0),
		started_at,
		state: Mutex::new(ProgressState::default()),
	};

	for source in sources {
		ctx.check_interrupt().await?;
		let outcome = async {
			let source_endpoint = Endpoint::resolve(source, volumes.as_deref())
				.await
				.map_err(|e| VolumeError::InvalidData(e))?;
			let target = if rename || (!destination_is_folder && total_sources == 1) {
				destination_endpoint.clone()
			} else {
				let name = source_endpoint
					.name()
					.ok_or_else(|| VolumeError::InvalidData("source has no name".into()))?;
				destination_endpoint.join(&name)
			};
			ctx.log(format!(
				"{} {} -> {}",
				if is_move { "Moving" } else { "Copying" },
				source_endpoint.display(),
				target.display()
			));
			transfer_tree(
				&source_endpoint,
				&target,
				is_move,
				conflict,
				&mut totals,
				&report,
				&mut journal,
			)
			.await
		}
		.await;
		if let Err(error) = outcome {
			ctx.add_non_critical_error(format!("{}: {error}", source.display()));
			totals.failed.push(CopyError {
				source: PathBuf::from(source.display()),
				destination: PathBuf::from(destination.display()),
				error: error.to_string(),
			});
		}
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
		totals.failed.len()
	));
	if totals.copied == 0 && !totals.failed.is_empty() && totals.skipped == 0 {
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
		failed_count: totals.failed.len(),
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
		BackendType, CloudServiceType, LocalBackend, RawDirEntry, RawMetadata, TRANSFER_CHUNK_SIZE,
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
		let mut journal = TransferJournal {
			ctx: None,
			interrupted: Some(target.join("partial.txt").display()),
			resumed: true,
			places: Places::default(),
		};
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

	/// The journal of a run that goes on after `writing` was cut off.
	fn after_a_stop(writing: Option<Endpoint>) -> TransferJournal<'static> {
		TransferJournal {
			interrupted: writing.map(|writing| writing.display()),
			resumed: true,
			..TransferJournal::none()
		}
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
}
