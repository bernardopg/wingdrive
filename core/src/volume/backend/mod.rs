//! Volume backend implementations
//!
//! This module provides the backend abstraction layer for heterogeneous storage I/O.

use async_trait::async_trait;
use bytes::Bytes;
use std::collections::HashMap;
use std::fmt::Debug;
use std::future::Future;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use crate::ops::indexing::state::EntryKind;
use crate::volume::error::VolumeError;

pub mod cloud;
pub mod local;

pub use cloud::CloudBackend;
pub use local::LocalBackend;

/// Minimal I/O backend trait for volume operations
///
/// This trait provides only low-level filesystem operations. All domain logic
/// (Entry creation, content identification, etc.) is handled by existing
/// WingDrive infrastructure that consumes these raw operations.
#[async_trait]
pub trait VolumeBackend: Send + Sync + Debug {
	/// Read entire file content
	async fn read(&self, path: &Path) -> Result<Bytes, VolumeError>;

	/// Read specific byte range from file (critical for cloud efficiency)
	async fn read_range(&self, path: &Path, range: Range<u64>) -> Result<Bytes, VolumeError>;

	/// Write file content
	async fn write(&self, path: &Path, data: Bytes) -> Result<(), VolumeError>;

	/// List directory entries (returns minimal metadata)
	async fn read_dir(&self, path: &Path) -> Result<Vec<RawDirEntry>, VolumeError>;

	/// Get file/directory metadata
	async fn metadata(&self, path: &Path) -> Result<RawMetadata, VolumeError>;

	/// Check if path exists (optimized when possible)
	async fn exists(&self, path: &Path) -> Result<bool, VolumeError>;

	/// Delete file or directory
	async fn delete(&self, path: &Path) -> Result<(), VolumeError>;

	/// Create a directory at the specified path
	async fn create_directory(&self, path: &Path, recursive: bool) -> Result<(), VolumeError>;

	/// Backend identification (used to optimize operations)
	fn is_local(&self) -> bool;

	/// Get backend type identifier
	fn backend_type(&self) -> BackendType;

	/// Renames or moves a file or directory inside this backend.
	///
	/// Backends that cannot move server side return `VolumeError::Unsupported`,
	/// and callers fall back to copy plus delete.
	async fn rename(&self, from: &Path, to: &Path) -> Result<(), VolumeError> {
		let _ = (from, to);
		Err(VolumeError::Unsupported(
			"rename is not supported by this backend".to_string(),
		))
	}

	/// Whether `copy` onto an existing file replaces it in one step.
	///
	/// Otherwise the caller has to put that file aside first: some services refuse the copy,
	/// one adds a second file of the same name, and one deletes the old file before it starts.
	fn copy_replaces(&self) -> bool {
		false
	}

	/// Copies a file inside this backend without moving its bytes through the client.
	async fn copy(&self, from: &Path, to: &Path) -> Result<(), VolumeError> {
		let _ = (from, to);
		Err(VolumeError::Unsupported(
			"server-side copy is not supported by this backend".to_string(),
		))
	}

	/// Moves a file or directory to the service's recoverable trash.
	///
	/// Services without a trash return `VolumeError::Unsupported` so the caller
	/// can ask before deleting permanently.
	async fn trash(&self, path: &Path) -> Result<(), VolumeError> {
		let _ = path;
		Err(VolumeError::Unsupported(
			"trash is not supported by this backend".to_string(),
		))
	}

	/// What the service knows the item at `path` by, whatever path or account leads to it.
	///
	/// Two paths with one id are one item, which a copy would write over itself and a move
	/// delete. `None` when the service does not say, or when nothing is there.
	async fn item_id(&self, path: &Path) -> Result<Option<String>, VolumeError> {
		let _ = path;
		Ok(None)
	}

	/// Keeps the names of the items in the folder at `path` while the returned hold lives.
	///
	/// A service that lets several items share a name tells them apart by numbers, and those
	/// follow the items that are left when one goes. A copy that moves such items one by one
	/// would lose sight of the others. `known` are the names of an earlier hold, for a copy
	/// that goes on. `None` when names never change by themselves.
	async fn hold_names(
		&self,
		path: &Path,
		known: &HeldNames,
	) -> Result<Option<NameHold>, VolumeError> {
		let _ = (path, known);
		Ok(None)
	}

	/// Uploads a local file to `path`, replacing any file already there.
	///
	/// The old file stays readable until the new one is complete.
	async fn write_from_file(&self, path: &Path, local: &Path) -> Result<u64, VolumeError> {
		self.write_from_file_reporting(path, local, &|_| {}).await
	}

	/// `write_from_file` that tells `progress` how far the upload got.
	///
	/// The default reads the whole file into memory and reports only the end.
	/// Backends with resumable or chunked uploads override it so large files do
	/// not need that much RAM and report each range the service confirmed.
	async fn write_from_file_reporting(
		&self,
		path: &Path,
		local: &Path,
		progress: ByteProgress<'_>,
	) -> Result<u64, VolumeError> {
		let data = tokio::fs::read(local).await?;
		let size = data.len() as u64;
		self.write(path, Bytes::from(data)).await?;
		progress(size);
		Ok(size)
	}

	/// Downloads `path` into the local file `local`, replacing it.
	async fn read_to_file(&self, path: &Path, local: &Path) -> Result<u64, VolumeError> {
		self.read_to_file_reporting(path, local, &|_| {}).await
	}

	/// `read_to_file` that tells `progress` how many bytes are written after each range.
	///
	/// The default reads in ranges of `TRANSFER_CHUNK_SIZE` so a large file never
	/// sits in memory whole. The data goes to a sibling temporary file first, so a
	/// download that fails or is dropped leaves the old file and no truncated one. When
	/// the service cannot be reached, each range is retried for up to
	/// `TRANSFER_PATIENCE`, so a dropped connection continues where it stopped.
	async fn read_to_file_reporting(
		&self,
		path: &Path,
		local: &Path,
		progress: ByteProgress<'_>,
	) -> Result<u64, VolumeError> {
		use tokio::io::AsyncWriteExt;

		let size = retry_transient("read metadata", || self.metadata(path))
			.await?
			.size;
		let (partial, mut file) = PartialFile::create(local)?;
		let mut written = 0u64;
		if size == 0 {
			// Some services report no size for exported documents, so read whole.
			let data = retry_transient("download", || self.read(path)).await?;
			file.write_all(&data).await?;
			written = data.len() as u64;
			progress(written);
		} else {
			while written < size {
				let end = (written + TRANSFER_CHUNK_SIZE).min(size);
				let chunk =
					retry_transient("download", || self.read_range(path, written..end)).await?;
				if chunk.is_empty() {
					break;
				}
				file.write_all(&chunk).await?;
				written += chunk.len() as u64;
				progress(written);
			}
		}
		file.flush().await?;
		file.sync_all().await?;
		drop(file);
		tokio::fs::rename(&partial.0, local).await?;
		Ok(written)
	}

	/// Whether `path` can only be edited in the service's web app.
	///
	/// Google Docs, Sheets and Slides export to Office formats for reading,
	/// but an edited export cannot be written back as the same document.
	async fn edits_in_browser(&self, path: &Path) -> Result<bool, VolumeError> {
		let _ = path;
		Ok(false)
	}

	/// Returns a URL that opens `path` in the service's web interface, if it has one.
	async fn web_link(&self, path: &Path) -> Result<Option<String>, VolumeError> {
		let _ = path;
		Ok(None)
	}

	/// Reports storage totals as `(total, available)` bytes when the service exposes them.
	async fn capacity(&self) -> Result<Option<(u64, u64)>, VolumeError> {
		Ok(None)
	}
}

/// Receives how many bytes of one file a transfer has moved so far, counted
/// from the start of the file.
///
/// A range sent again after a dropped connection reports the offset the service
/// confirmed rather than adding to a running sum, so the count never runs past
/// the file's size. It can go back when a service forgets a partial upload and
/// the file starts again.
pub type ByteProgress<'a> = &'a (dyn Fn(u64) + Send + Sync);

/// Chunk size for ranged downloads and chunked uploads.
///
/// Google Drive requires resumable upload chunks to be multiples of 256 KiB, and
/// 8 MiB keeps request overhead low without holding much memory per transfer.
pub const TRANSFER_CHUNK_SIZE: u64 = 8 * 1024 * 1024;

/// How long a transfer waits for an unreachable storage service before it fails.
pub const TRANSFER_PATIENCE: Duration = Duration::from_secs(10 * 60);

/// Longest pause between two attempts while a service is unreachable.
const RETRY_MAX_DELAY: Duration = Duration::from_secs(30);

/// Runs `op` until it succeeds, fails for a reason other than the network, or
/// the service has been unreachable for `TRANSFER_PATIENCE`.
///
/// Waits start at one second and double up to 30 seconds. `what` names the
/// step in the log.
pub async fn retry_transient<T, F, Fut>(what: &str, op: F) -> Result<T, VolumeError>
where
	F: FnMut() -> Fut,
	Fut: Future<Output = Result<T, VolumeError>>,
{
	retry_transient_for(what, TRANSFER_PATIENCE, Duration::from_secs(1), op).await
}

/// `retry_transient` with its limits as arguments, for tests.
pub async fn retry_transient_for<T, F, Fut>(
	what: &str,
	patience: Duration,
	first_delay: Duration,
	mut op: F,
) -> Result<T, VolumeError>
where
	F: FnMut() -> Fut,
	Fut: Future<Output = Result<T, VolumeError>>,
{
	let started = tokio::time::Instant::now();
	let mut delay = first_delay;
	loop {
		match op().await {
			Err(error) if error.is_transient() && started.elapsed() < patience => {
				tracing::warn!(%error, step = what, retry_in = ?delay, "Storage service unreachable, waiting");
				tokio::time::sleep(delay).await;
				delay = (delay * 2).min(RETRY_MAX_DELAY);
			}
			result => return result,
		}
	}
}

/// Names that a service gave to items by a number, by the id of the item.
pub type HeldNames = HashMap<String, String>;

/// Keeps the names of the items in one folder, see [`VolumeBackend::hold_names`].
pub struct NameHold {
	pub names: HeldNames,
	release: Option<Box<dyn FnOnce() + Send + Sync>>,
}

impl NameHold {
	pub fn new(names: HeldNames, release: impl FnOnce() + Send + Sync + 'static) -> Self {
		Self {
			names,
			release: Some(Box::new(release)),
		}
	}
}

impl Drop for NameHold {
	fn drop(&mut self) {
		if let Some(release) = self.release.take() {
			release();
		}
	}
}

/// The names in a path on a service. A service knows only `/`, while `Path::join` puts a `\`
/// between two names on Windows.
pub(crate) fn names_of(path: &str) -> Vec<&str> {
	split_names(path, std::path::is_separator)
}

fn split_names(path: &str, is_separator: impl Fn(char) -> bool) -> Vec<&str> {
	path.split(is_separator)
		.filter(|name| !name.is_empty())
		.collect()
}

/// The unfinished file of a download. It goes when this is dropped, wherever the download was,
/// unless it was renamed into place.
struct PartialFile(PathBuf);

impl PartialFile {
	fn create(target: &Path) -> std::io::Result<(Self, tokio::fs::File)> {
		let partial = Self(partial_download_path(target));
		// Not on the blocking pool, where the file would still be made after a cancel dropped
		// the download, and nobody would remove it.
		let file = std::fs::File::create(&partial.0)?;
		Ok((partial, tokio::fs::File::from_std(file)))
	}
}

impl Drop for PartialFile {
	fn drop(&mut self) {
		let _ = std::fs::remove_file(&self.0);
	}
}

/// Copies a file on this device through a temporary sibling, so that a file that is there
/// stays until the new one is whole.
pub(crate) async fn copy_on_disk(
	from: &Path,
	to: &Path,
	progress: ByteProgress<'_>,
) -> Result<u64, VolumeError> {
	let permissions = tokio::fs::metadata(from).await?.permissions();
	let bytes = LocalBackend::new("")
		.read_to_file_reporting(&std::path::absolute(from)?, to, progress)
		.await?;
	// Best effort, as some disks have none.
	let _ = tokio::fs::set_permissions(to, permissions).await;
	Ok(bytes)
}

/// Temporary sibling path a download writes to before it is renamed into place.
pub fn partial_download_path(local: &Path) -> std::path::PathBuf {
	let mut name = local
		.file_name()
		.map(|name| name.to_os_string())
		.unwrap_or_default();
	name.push(".wingpart");
	local.with_file_name(name)
}

/// Backend type identifier
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BackendType {
	Local,
	Cloud(CloudServiceType),
}

/// Cloud service type identifier
#[derive(
	Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize, specta::Type,
)]
pub enum CloudServiceType {
	#[serde(rename = "s3")]
	S3,
	#[serde(rename = "gdrive")]
	GoogleDrive,
	#[serde(rename = "dropbox")]
	Dropbox,
	#[serde(rename = "onedrive")]
	OneDrive,
	#[serde(rename = "gcs")]
	GoogleCloudStorage,
	#[serde(rename = "azblob")]
	AzureBlob,
	#[serde(rename = "b2")]
	BackblazeB2,
	#[serde(rename = "wasabi")]
	Wasabi,
	#[serde(rename = "spaces")]
	DigitalOceanSpaces,
	#[serde(rename = "cloud")]
	Other,
}

impl CloudServiceType {
	/// Get the URI scheme for this cloud service
	/// Used for service-native addressing (e.g., "s3://bucket/path")
	pub fn scheme(&self) -> &'static str {
		match self {
			Self::S3 => "s3",
			Self::GoogleDrive => "gdrive",
			Self::OneDrive => "onedrive",
			Self::Dropbox => "dropbox",
			Self::AzureBlob => "azblob",
			Self::GoogleCloudStorage => "gcs",
			Self::BackblazeB2 => "b2",
			Self::Wasabi => "wasabi",
			Self::DigitalOceanSpaces => "spaces",
			Self::Other => "cloud",
		}
	}

	/// Parse cloud service type from URI scheme
	/// Returns None if the scheme doesn't match any known service
	pub fn from_scheme(scheme: &str) -> Option<Self> {
		match scheme {
			"s3" => Some(Self::S3),
			"gdrive" => Some(Self::GoogleDrive),
			"onedrive" => Some(Self::OneDrive),
			"dropbox" => Some(Self::Dropbox),
			"azblob" => Some(Self::AzureBlob),
			"gcs" => Some(Self::GoogleCloudStorage),
			"b2" => Some(Self::BackblazeB2),
			"wasabi" => Some(Self::Wasabi),
			"spaces" => Some(Self::DigitalOceanSpaces),
			"cloud" => Some(Self::Other),
			_ => None,
		}
	}
}

/// Raw directory entry returned by volume backends
#[derive(Debug, Clone)]
pub struct RawDirEntry {
	pub name: String,
	pub kind: EntryKind,
	pub size: u64,
	pub modified: Option<SystemTime>,
	/// Birth time, when the filesystem records one
	pub created: Option<SystemTime>,
	pub inode: Option<u64>,
	/// Content revision reported by the service (an MD5, ETag or version id).
	///
	/// Sync compares it with the last value it saw to detect remote edits that
	/// keep the size and timestamp.
	pub revision: Option<String>,
}

/// Raw metadata returned by volume backends
#[derive(Debug, Clone)]
pub struct RawMetadata {
	pub kind: EntryKind,
	pub size: u64,
	pub modified: Option<SystemTime>,
	pub created: Option<SystemTime>,
	pub accessed: Option<SystemTime>,
	pub inode: Option<u64>,
	/// Unix permission bits (mode), None for cloud backends or Windows
	pub permissions: Option<u32>,
	/// Content revision reported by the service, see `RawDirEntry::revision`.
	pub revision: Option<String>,
}

#[cfg(test)]
mod path_tests {
	use super::split_names;

	/// `Path::join` writes these on Windows. The test names the separators, so it runs anywhere.
	#[test]
	fn a_path_from_windows_has_the_same_names() {
		let on_windows = |c| c == '/' || c == '\\';
		for path in ["box\\deep\\a.txt", "/box/deep\\a.txt", "box/deep/a.txt"] {
			assert_eq!(split_names(path, on_windows), ["box", "deep", "a.txt"]);
		}
		// Elsewhere a file can have this name.
		assert_eq!(
			split_names("box/a\\b.txt", |c| c == '/'),
			["box", "a\\b.txt"]
		);
	}
}

#[cfg(test)]
mod retry_tests {
	use std::sync::atomic::{AtomicU32, Ordering};

	use super::*;

	#[tokio::test(start_paused = true)]
	async fn transient_errors_are_retried_until_the_service_answers() {
		let calls = AtomicU32::new(0);
		let result = retry_transient_for(
			"test",
			Duration::from_secs(60),
			Duration::from_secs(1),
			|| {
				let call = calls.fetch_add(1, Ordering::SeqCst);
				async move {
					if call < 3 {
						Err(VolumeError::Unavailable("offline".into()))
					} else {
						Ok(call)
					}
				}
			},
		)
		.await;
		assert_eq!(result.unwrap(), 3);
	}

	#[tokio::test(start_paused = true)]
	async fn other_errors_fail_at_once() {
		let calls = AtomicU32::new(0);
		let result: Result<(), _> = retry_transient_for(
			"test",
			Duration::from_secs(60),
			Duration::from_secs(1),
			|| {
				calls.fetch_add(1, Ordering::SeqCst);
				async { Err(VolumeError::PermissionDenied("no".into())) }
			},
		)
		.await;
		assert!(matches!(result, Err(VolumeError::PermissionDenied(_))));
		assert_eq!(calls.load(Ordering::SeqCst), 1);
	}

	#[tokio::test(start_paused = true)]
	async fn an_outage_longer_than_the_patience_fails() {
		let calls = AtomicU32::new(0);
		let result: Result<(), _> = retry_transient_for(
			"test",
			Duration::from_secs(60),
			Duration::from_secs(1),
			|| {
				calls.fetch_add(1, Ordering::SeqCst);
				async { Err(VolumeError::Unavailable("offline".into())) }
			},
		)
		.await;
		assert!(matches!(result, Err(VolumeError::Unavailable(_))));
		// 1 + 2 + 4 + 8 + 16 + 30 seconds of waits pass 60 seconds after the seventh try.
		assert_eq!(calls.load(Ordering::SeqCst), 7);
	}
}
