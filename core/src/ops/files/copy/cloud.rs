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
//! Progress counts bytes, not files: the batch sums the sources' sizes before
//! it starts, and each backend reports how far a file got as the service
//! confirms each range. A range sent again after a dropped connection reports
//! the same offset instead of adding to it, so the percentage never passes 100.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use super::action::FileConflictResolution;
use super::job::{CopyError, CopyPhase, CopyProgress, FileCopyOutput, MoveMode};
use crate::domain::addressing::WingPath;
use crate::infra::job::prelude::*;
use crate::ops::indexing::state::EntryKind;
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

/// Picks "name (2).ext", "name (3).ext", ... until the name is free.
async fn free_name(destination: &Endpoint) -> Result<Endpoint, VolumeError> {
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
	for counter in 2.. {
		let candidate = destination.with_name(&format!("{stem} ({counter}){extension}"));
		if candidate.kind().await?.is_none() {
			return Ok(candidate);
		}
	}
	unreachable!("an unbounded counter always finds a free name")
}

/// Saved in the job's checkpoint before each file a cloud copy writes.
#[derive(Debug, Default, Serialize, Deserialize)]
struct CloudCopyCheckpoint {
	/// Destination of the file being written.
	writing: Option<String>,
}

/// What a cloud copy records so that a run after a restart can tell its own
/// files from files the user already had.
///
/// Some services leave a partial or empty file when an upload stops (OneDrive
/// creates the item first). A resumed run replaces the file the stopped run was
/// writing, and takes a file of the source's size as copied by that run. Any
/// other existing file follows the conflict resolution as usual.
pub struct TransferJournal<'a> {
	ctx: Option<&'a JobContext<'a>>,
	/// Destination the stopped run was writing.
	interrupted: Option<String>,
	/// Whether an earlier run of this job wrote files.
	resumed: bool,
}

impl<'a> TransferJournal<'a> {
	/// A journal that records nothing, for transfers outside a job.
	pub fn none() -> Self {
		Self {
			ctx: None,
			interrupted: None,
			resumed: false,
		}
	}

	/// Loads what an earlier run of the job recorded.
	pub async fn load(ctx: &'a JobContext<'a>) -> Self {
		let checkpoint = ctx.load_state::<CloudCopyCheckpoint>().await.ok().flatten();
		Self {
			ctx: Some(ctx),
			resumed: checkpoint.is_some(),
			interrupted: checkpoint.and_then(|c| c.writing),
		}
	}

	async fn writing(&self, destination: &Endpoint) {
		if let Some(ctx) = self.ctx {
			let checkpoint = CloudCopyCheckpoint {
				writing: Some(destination.display()),
			};
			if let Err(error) = ctx.save_state(&checkpoint).await {
				ctx.log(format!("Could not record the file being copied: {error}"));
			}
		}
	}
}

/// Copies or moves `source` to exactly `destination`, recursing into folders.
///
/// Returns `Ok(false)` when the item was skipped because of a conflict.
pub fn transfer_tree<'a>(
	source: &'a Endpoint,
	destination: &'a Endpoint,
	is_move: bool,
	conflict: Option<FileConflictResolution>,
	totals: &'a mut TransferTotals,
	on_file: &'a dyn TransferObserver,
	journal: &'a TransferJournal<'a>,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<bool, VolumeError>> + Send + 'a>> {
	Box::pin(async move {
		let kind = source.kind().await?.ok_or_else(|| {
			VolumeError::Io(std::io::Error::new(
				std::io::ErrorKind::NotFound,
				format!("{} does not exist", source.display()),
			))
		})?;
		let mut destination = destination.clone();
		if let Some(existing) = destination.kind().await? {
			let merge_folders = kind == EntryKind::Directory && existing == EntryKind::Directory;
			let files = kind == EntryKind::File && existing == EntryKind::File;
			if files && journal.interrupted.as_deref() == Some(destination.display().as_str()) {
				// The stopped run was writing this file: replace what it left.
				destination.remove(existing).await?;
			} else if files && journal.resumed && destination.size().await? == source.size().await?
			{
				// Finished by the stopped run.
				totals.copied += 1;
				totals.settled_bytes += source.size().await?;
				if is_move {
					source.remove(EntryKind::File).await?;
				}
				on_file.file_done(&destination.display(), totals);
				return Ok(true);
			} else if !merge_folders {
				match conflict {
					Some(FileConflictResolution::Overwrite) => destination.remove(existing).await?,
					Some(FileConflictResolution::AutoModifyName) => {
						destination = free_name(&destination).await?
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
			for name in source.children().await? {
				let child_source = source.join(&name);
				let child_destination = destination.join(&name);
				match transfer_tree(
					&child_source,
					&child_destination,
					is_move,
					conflict,
					totals,
					on_file,
					journal,
				)
				.await
				{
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

		if kind == EntryKind::Symlink {
			// Links point at local paths that mean nothing on another storage service.
			totals.skipped += 1;
			return Ok(false);
		}

		journal.writing(&destination).await;
		let name = destination.display();
		let bytes = transfer_file(source, &destination, &|done| on_file.bytes(&name, done)).await?;
		totals.copied += 1;
		totals.bytes += bytes;
		totals.settled_bytes += bytes;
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

	let journal = TransferJournal::load(ctx).await;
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
				&journal,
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
	use super::*;
	use crate::volume::backend::{LocalBackend, TRANSFER_CHUNK_SIZE};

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
			&TransferJournal::none(),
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
			&TransferJournal::none(),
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
			&TransferJournal::none(),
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
			&TransferJournal::none(),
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
			&TransferJournal::none(),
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
		let journal = TransferJournal {
			ctx: None,
			interrupted: Some(target.join("partial.txt").display()),
			resumed: true,
		};
		let mut totals = TransferTotals::default();
		let complete = transfer_tree(&source, &target, false, None, &mut totals, &noop, &journal)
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
			&TransferJournal::none(),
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
			&TransferJournal::none()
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
			&TransferJournal::none(),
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
			&TransferJournal::none(),
		)
		.await
		.unwrap();
		assert_eq!(
			std::fs::read_to_string(a.path().join("f.txt")).unwrap(),
			"new"
		);
	}
}
