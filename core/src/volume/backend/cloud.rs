//! Cloud storage backend implementation using OpenDAL
//!
//! This module provides cloud storage support for S3, Google Drive, Dropbox,
//! OneDrive, and 40+ other services via Apache OpenDAL.

use async_trait::async_trait;
use bytes::Bytes;
use futures::TryStreamExt;
use opendal::Lister;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::time::SystemTime;
use tracing::debug;

use super::{BackendType, CloudServiceType, RawDirEntry, RawMetadata, VolumeBackend};
use crate::ops::indexing::state::EntryKind;
use crate::volume::error::VolumeError;

/// Cloud storage backend powered by OpenDAL
///
/// Provides unified access to S3, Google Drive, Dropbox, OneDrive, and 40+ other
/// cloud services. Uses OpenDAL's Operator abstraction for consistent I/O operations.
#[derive(Debug, Clone)]
pub struct CloudBackend {
	/// OpenDAL operator for cloud I/O
	operator: opendal::Operator,

	/// Cloud service type for metadata
	service_type: CloudServiceType,

	/// Root path within the cloud storage (e.g., bucket prefix)
	root: PathBuf,
}

impl CloudBackend {
	/// Create a new cloud backend for S3
	///
	/// # Example
	/// ```ignore
	/// let backend = CloudBackend::new_s3(
	///     "my-bucket",
	///     "us-west-2",
	///     "access_key_id",
	///     "secret_access_key",
	///     None, // Custom endpoint (None for AWS)
	/// ).await?;
	/// ```
	pub async fn new_s3(
		bucket: impl AsRef<str>,
		region: impl AsRef<str>,
		access_key_id: impl AsRef<str>,
		secret_access_key: impl AsRef<str>,
		endpoint: Option<String>,
	) -> Result<Self, VolumeError> {
		let mut builder = opendal::services::S3::default()
			.bucket(bucket.as_ref())
			.region(region.as_ref())
			.access_key_id(access_key_id.as_ref())
			.secret_access_key(secret_access_key.as_ref());

		if let Some(ep) = endpoint {
			builder = builder.endpoint(&ep);
		}

		let operator = opendal::Operator::new(builder)
			.map_err(|e| VolumeError::Platform(format!("Failed to create S3 operator: {}", e)))?;

		Ok(Self {
			operator,
			service_type: CloudServiceType::S3,
			root: PathBuf::from("/"),
		})
	}

	/// Create a new cloud backend for OneDrive
	pub async fn new_onedrive(
		access_token: impl AsRef<str>,
		refresh_token: impl AsRef<str>,
		client_id: impl AsRef<str>,
		client_secret: impl AsRef<str>,
		root: Option<String>,
	) -> Result<Self, VolumeError> {
		// OpenDAL rejects a builder that sets both tokens, so every OneDrive volume failed
		// to build. The refresh token lasts and lets OpenDAL fetch access tokens itself.
		let mut builder = opendal::services::Onedrive::default()
			.client_id(client_id.as_ref())
			.client_secret(client_secret.as_ref());
		builder = if refresh_token.as_ref().trim().is_empty() {
			builder.access_token(access_token.as_ref())
		} else {
			builder.refresh_token(refresh_token.as_ref())
		};

		if let Some(r) = &root {
			builder = builder.root(r);
		}

		let operator = opendal::Operator::new(builder).map_err(|e| {
			VolumeError::Platform(format!("Failed to create OneDrive operator: {}", e))
		})?;

		Ok(Self {
			operator,
			service_type: CloudServiceType::OneDrive,
			root: PathBuf::from(root.unwrap_or_else(|| "/".to_string())),
		})
	}

	/// Create a OneDrive backend that signs every request with `access_token`.
	///
	/// OpenDAL takes either an access token or a refresh token, not both, and
	/// its own refresh needs a client secret. Integrations that refresh tokens
	/// themselves build a new backend with each new access token.
	pub fn new_onedrive_with_access_token(
		access_token: impl AsRef<str>,
	) -> Result<Self, VolumeError> {
		let builder = opendal::services::Onedrive::default().access_token(access_token.as_ref());
		let operator = opendal::Operator::new(builder).map_err(|e| {
			VolumeError::Platform(format!("Failed to create OneDrive operator: {}", e))
		})?;
		Ok(Self {
			operator,
			service_type: CloudServiceType::OneDrive,
			root: PathBuf::from("/"),
		})
	}

	/// Create a new cloud backend for Dropbox
	///
	/// Uses OAuth 2.0 refresh token for long-term access. OpenDAL automatically
	/// refreshes the access token when it expires, ensuring continuous operation
	/// without manual intervention.
	pub async fn new_dropbox(
		refresh_token: impl AsRef<str>,
		client_id: impl AsRef<str>,
		client_secret: impl AsRef<str>,
		root: Option<String>,
	) -> Result<Self, VolumeError> {
		let mut builder = opendal::services::Dropbox::default()
			.refresh_token(refresh_token.as_ref())
			.client_id(client_id.as_ref())
			.client_secret(client_secret.as_ref());

		if let Some(r) = &root {
			builder = builder.root(r);
		}

		let operator = opendal::Operator::new(builder).map_err(|e| {
			VolumeError::Platform(format!("Failed to create Dropbox operator: {}", e))
		})?;

		Ok(Self {
			operator,
			service_type: CloudServiceType::Dropbox,
			root: PathBuf::from(root.unwrap_or_else(|| "/".to_string())),
		})
	}

	/// Create a new cloud backend for Azure Blob Storage
	pub async fn new_azure_blob(
		container: impl AsRef<str>,
		account_name: impl AsRef<str>,
		account_key: impl AsRef<str>,
		endpoint: Option<String>,
	) -> Result<Self, VolumeError> {
		let mut builder = opendal::services::Azblob::default()
			.container(container.as_ref())
			.account_name(account_name.as_ref())
			.account_key(account_key.as_ref());

		if let Some(ep) = endpoint {
			builder = builder.endpoint(&ep);
		}

		let operator = opendal::Operator::new(builder).map_err(|e| {
			VolumeError::Platform(format!("Failed to create Azure Blob operator: {}", e))
		})?;

		Ok(Self {
			operator,
			service_type: CloudServiceType::AzureBlob,
			root: PathBuf::from("/"),
		})
	}

	/// Create a new cloud backend for Google Cloud Storage
	pub async fn new_google_cloud_storage(
		bucket: impl AsRef<str>,
		credential: impl AsRef<str>,
		root: Option<String>,
		endpoint: Option<String>,
	) -> Result<Self, VolumeError> {
		let mut builder = opendal::services::Gcs::default()
			.bucket(bucket.as_ref())
			.credential(credential.as_ref());

		if let Some(r) = &root {
			builder = builder.root(r);
		}

		if let Some(ep) = endpoint {
			builder = builder.endpoint(&ep);
		}

		let operator = opendal::Operator::new(builder)
			.map_err(|e| VolumeError::Platform(format!("Failed to create GCS operator: {}", e)))?;

		Ok(Self {
			operator,
			service_type: CloudServiceType::GoogleCloudStorage,
			root: PathBuf::from(root.unwrap_or_else(|| "/".to_string())),
		})
	}

	/// Create a cloud backend from a pre-configured OpenDAL operator
	pub fn from_operator(operator: opendal::Operator, service_type: CloudServiceType) -> Self {
		Self {
			operator,
			service_type,
			root: PathBuf::from("/"),
		}
	}
}

impl CloudBackend {
	/// Convert path to cloud storage path (removes leading /)
	fn to_cloud_path(&self, path: &Path) -> String {
		cloud_path(&path.to_string_lossy(), std::path::is_separator)
	}

	/// What is at `path`, and the path that the service knows it by. OpenDAL wants a "/" at the
	/// end of a folder. Drive, OneDrive and Dropbox find it without one, S3 and its kind do not.
	async fn stat(&self, path: &Path) -> Result<(String, opendal::Metadata), VolumeError> {
		let mut cloud_path = self.to_cloud_path(path);
		let found = match self.operator.stat(&cloud_path).await {
			Err(error)
				if error.kind() == opendal::ErrorKind::NotFound && !cloud_path.ends_with('/') =>
			{
				let folder = format!("{cloud_path}/");
				match self.operator.stat(&folder).await {
					Err(other) if other.kind() == opendal::ErrorKind::NotFound => Err(error),
					found => found,
				}
			}
			found => found,
		}
		.map_err(map_opendal_error)?;
		// Without it a folder is a prefix, which its neighbours can share.
		if found.is_dir() && !cloud_path.is_empty() && !cloud_path.ends_with('/') {
			cloud_path.push('/');
		}
		Ok((cloud_path, found))
	}
}

/// Cloud storage knows only "/", and no path starts with one. The separators are an argument, so
/// that a test on any system can use those of Windows.
fn cloud_path(path: &str, is_separator: impl Fn(char) -> bool) -> String {
	path.replace(is_separator, "/")
		.trim_start_matches('/')
		.to_string()
}

#[async_trait]
impl VolumeBackend for CloudBackend {
	async fn read(&self, path: &Path) -> Result<Bytes, VolumeError> {
		let cloud_path = self.to_cloud_path(path);
		debug!("CloudBackend::read: {}", cloud_path);

		let data = self
			.operator
			.read(&cloud_path)
			.await
			.map_err(map_opendal_error)?;

		Ok(data.to_bytes())
	}

	async fn read_range(&self, path: &Path, range: Range<u64>) -> Result<Bytes, VolumeError> {
		let cloud_path = self.to_cloud_path(path);
		debug!(
			"CloudBackend::read_range: {} ({}..{})",
			cloud_path, range.start, range.end
		);

		let data = self
			.operator
			.read_with(&cloud_path)
			.range(range.start..range.end)
			.await
			.map_err(map_opendal_error)?;

		Ok(data.to_bytes())
	}

	async fn write(&self, path: &Path, data: Bytes) -> Result<(), VolumeError> {
		let cloud_path = self.to_cloud_path(path);
		debug!("CloudBackend::write: {} ({} bytes)", cloud_path, data.len());

		self.operator
			.write(&cloud_path, data)
			.await
			.map_err(map_opendal_error)?;

		Ok(())
	}

	async fn read_dir(&self, path: &Path) -> Result<Vec<RawDirEntry>, VolumeError> {
		// Without the trailing slash the listing is a key prefix: it returns the folder
		// itself and siblings such as `docs-backup/` instead of the folder's children.
		let mut cloud_path = self.to_cloud_path(path);
		if !cloud_path.is_empty() && !cloud_path.ends_with('/') {
			cloud_path.push('/');
		}
		debug!("CloudBackend::read_dir: {}", cloud_path);

		let mut entries = Vec::new();
		let lister = self
			.operator
			.lister(&cloud_path)
			.await
			.map_err(map_opendal_error)?;

		// Collect entries from async iterator

		let mut lister = lister;
		while let Some(entry_result) = lister.try_next().await.transpose() {
			let entry = entry_result.map_err(map_opendal_error)?;
			// Some services list the folder itself as its first entry.
			if entry.path() == cloud_path {
				continue;
			}

			let metadata = entry.metadata();
			let name = entry
				.name()
				.trim_end_matches('/')
				.split('/')
				.last()
				.unwrap_or(entry.name())
				.to_string();

			let kind = if metadata.is_dir() {
				EntryKind::Directory
			} else {
				EntryKind::File
			};

			entries.push(RawDirEntry {
				name,
				kind,
				size: metadata.content_length(),
				modified: metadata.last_modified().map(SystemTime::from),
				created: None,
				inode: None, // Cloud storage doesn't have inodes
				revision: metadata
					.content_md5()
					.or_else(|| metadata.etag())
					.or_else(|| metadata.version())
					.map(str::to_string),
			});
		}

		Ok(entries)
	}

	async fn metadata(&self, path: &Path) -> Result<RawMetadata, VolumeError> {
		let (cloud_path, metadata) = self.stat(path).await?;
		debug!("CloudBackend::metadata: {}", cloud_path);

		let kind = if metadata.is_dir() {
			EntryKind::Directory
		} else {
			EntryKind::File
		};

		let modified = metadata.last_modified().map(SystemTime::from);

		Ok(RawMetadata {
			kind,
			size: metadata.content_length(),
			modified,
			created: None, // Most cloud services don't provide creation time
			accessed: None,
			inode: None,       // Cloud storage doesn't have inodes
			permissions: None, // Cloud backends don't have Unix permissions
			revision: metadata
				.content_md5()
				.or_else(|| metadata.etag())
				.or_else(|| metadata.version())
				.map(str::to_string),
		})
	}

	async fn exists(&self, path: &Path) -> Result<bool, VolumeError> {
		// Only a clear no is a no. Callers write to a free name, or forget what is gone.
		match self.stat(path).await {
			Err(VolumeError::Io(error)) if error.kind() == std::io::ErrorKind::NotFound => {
				Ok(false)
			}
			found => found.map(|_| true),
		}
	}

	async fn delete(&self, path: &Path) -> Result<(), VolumeError> {
		let (cloud_path, metadata) = self.stat(path).await?;
		debug!("CloudBackend::delete: {}", cloud_path);

		if metadata.is_dir() {
			// Delete directory recursively
			self.operator
				.remove_all(&cloud_path)
				.await
				.map_err(map_opendal_error)?;
		} else {
			// Delete file
			self.operator
				.delete(&cloud_path)
				.await
				.map_err(map_opendal_error)?;
		}

		Ok(())
	}

	async fn create_directory(&self, path: &Path, recursive: bool) -> Result<(), VolumeError> {
		let mut cloud_path = self.to_cloud_path(path);
		debug!(
			"CloudBackend::create_directory: {} (recursive: {})",
			cloud_path, recursive
		);

		// Cloud storage directories are implicit, created by writing a marker object
		// Ensure path ends with / to indicate directory
		if !cloud_path.ends_with('/') {
			cloud_path.push('/');
		}

		// OpenDAL's create_dir creates the directory (some backends need explicit creation)
		self.operator
			.create_dir(&cloud_path)
			.await
			.map_err(map_opendal_error)?;

		Ok(())
	}

	async fn rename(&self, from: &Path, to: &Path) -> Result<(), VolumeError> {
		let from = self.to_cloud_path(from);
		let to = self.to_cloud_path(to);
		debug!("CloudBackend::rename: {} -> {}", from, to);
		self.operator
			.rename(&from, &to)
			.await
			.map(|_| ())
			.map_err(map_opendal_error)
	}

	/// The copy of an object store is one write of an object. Dropbox refuses a name that is in
	/// use, and OpenDAL deletes what has the name on OneDrive before it asks for the copy.
	fn copy_replaces(&self) -> bool {
		use CloudServiceType::*;
		matches!(
			self.service_type,
			S3 | GoogleCloudStorage | AzureBlob | BackblazeB2 | Wasabi | DigitalOceanSpaces
		)
	}

	async fn copy(&self, from: &Path, to: &Path) -> Result<(), VolumeError> {
		let from = self.to_cloud_path(from);
		let to = self.to_cloud_path(to);
		debug!("CloudBackend::copy: {} -> {}", from, to);
		self.operator
			.copy(&from, &to)
			.await
			.map(|_| ())
			.map_err(map_opendal_error)
	}

	fn is_local(&self) -> bool {
		false
	}

	fn backend_type(&self) -> BackendType {
		BackendType::Cloud(self.service_type)
	}
}

/// Keeps "not found" detectable through `std::io::ErrorKind` and reports
/// operations the service lacks as `Unsupported` so callers can fall back.
fn map_opendal_error(error: opendal::Error) -> VolumeError {
	match error.kind() {
		opendal::ErrorKind::NotFound => VolumeError::Io(std::io::Error::new(
			std::io::ErrorKind::NotFound,
			error.to_string(),
		)),
		opendal::ErrorKind::Unsupported => VolumeError::Unsupported(error.to_string()),
		opendal::ErrorKind::PermissionDenied => VolumeError::PermissionDenied(error.to_string()),
		// OpenDAL marks network failures and 5xx answers as temporary.
		_ if error.is_temporary() => VolumeError::Unavailable(error.to_string()),
		_ => VolumeError::Service(error.to_string()),
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	// Note: These tests require actual cloud credentials and are disabled by default
	// They serve as examples of how to use the CloudBackend

	#[tokio::test]
	#[ignore]
	async fn test_cloud_backend_s3() {
		// This test requires actual S3 credentials
		// Set these environment variables to run:
		// AWS_ACCESS_KEY_ID, AWS_SECRET_ACCESS_KEY, AWS_BUCKET, AWS_REGION

		let bucket = std::env::var("AWS_BUCKET").unwrap();
		let region = std::env::var("AWS_REGION").unwrap_or_else(|_| "us-east-1".to_string());
		let access_key = std::env::var("AWS_ACCESS_KEY_ID").unwrap();
		let secret_key = std::env::var("AWS_SECRET_ACCESS_KEY").unwrap();

		let backend = CloudBackend::new_s3(&bucket, &region, &access_key, &secret_key, None)
			.await
			.unwrap();

		// Test write
		let test_data = Bytes::from("Hello, cloud!");
		backend
			.write(Path::new("test.txt"), test_data.clone())
			.await
			.unwrap();

		// Test read
		let read_data = backend.read(Path::new("test.txt")).await.unwrap();
		assert_eq!(test_data, read_data);

		// Test metadata
		let metadata = backend.metadata(Path::new("test.txt")).await.unwrap();
		assert_eq!(metadata.size, test_data.len() as u64);
		assert_eq!(metadata.kind, EntryKind::File);

		// Test exists
		assert!(backend.exists(Path::new("test.txt")).await.unwrap());
	}

	fn memory_backend() -> CloudBackend {
		let operator = opendal::Operator::new(opendal::services::Memory::default()).unwrap();
		CloudBackend::from_operator(operator, CloudServiceType::Other)
	}

	fn is_not_found(error: &VolumeError) -> bool {
		matches!(error, VolumeError::Io(io) if io.kind() == std::io::ErrorKind::NotFound)
	}

	#[tokio::test]
	async fn files_are_written_read_listed_and_deleted() {
		let backend = memory_backend();
		assert!(!backend.is_local());
		assert_eq!(
			backend.backend_type(),
			BackendType::Cloud(CloudServiceType::Other)
		);

		backend
			.write(Path::new("/docs/a.txt"), Bytes::from_static(b"hello cloud"))
			.await
			.unwrap();
		backend
			.write(Path::new("docs/b.txt"), Bytes::from_static(b"b"))
			.await
			.unwrap();
		backend
			.create_directory(Path::new("/docs/sub"), true)
			.await
			.unwrap();

		assert_eq!(
			backend.read(Path::new("/docs/a.txt")).await.unwrap(),
			Bytes::from_static(b"hello cloud")
		);
		assert_eq!(
			backend
				.read_range(Path::new("/docs/a.txt"), 6..11)
				.await
				.unwrap(),
			Bytes::from_static(b"cloud")
		);

		let meta = backend.metadata(Path::new("/docs/a.txt")).await.unwrap();
		assert_eq!(meta.kind, EntryKind::File);
		assert_eq!(meta.size, 11);
		assert_eq!(meta.inode, None);
		assert_eq!(meta.permissions, None);
		let dir_meta = backend.metadata(Path::new("/docs/sub/")).await.unwrap();
		assert_eq!(dir_meta.kind, EntryKind::Directory);

		let mut entries = backend.read_dir(Path::new("/docs/")).await.unwrap();
		entries.sort_by(|a, b| a.name.cmp(&b.name));
		let names: Vec<_> = entries.iter().map(|e| (e.name.as_str(), e.kind)).collect();
		assert!(names.contains(&("a.txt", EntryKind::File)), "{names:?}");
		assert!(names.contains(&("b.txt", EntryKind::File)), "{names:?}");
		assert!(names.contains(&("sub", EntryKind::Directory)), "{names:?}");
		assert_eq!(
			names.len(),
			3,
			"the listed folder is not its own child: {names:?}"
		);
		assert!(entries.iter().all(|e| e.inode.is_none()));

		assert!(backend.exists(Path::new("/docs/a.txt")).await.unwrap());
		assert!(!backend.exists(Path::new("/docs/none.txt")).await.unwrap());

		backend.delete(Path::new("/docs/a.txt")).await.unwrap();
		assert!(!backend.exists(Path::new("/docs/a.txt")).await.unwrap());

		backend
			.write(Path::new("/docs/sub/c.txt"), Bytes::from_static(b"c"))
			.await
			.unwrap();
		backend.delete(Path::new("/docs/sub/")).await.unwrap();
		assert!(!backend.exists(Path::new("/docs/sub/c.txt")).await.unwrap());
	}

	#[test]
	fn a_path_from_windows_goes_to_the_service_with_slashes() {
		let on_windows = |c| c == '/' || c == '\\';
		assert_eq!(cloud_path("box\\deep\\a.txt", on_windows), "box/deep/a.txt");
		assert_eq!(cloud_path("/box\\deep/", on_windows), "box/deep/");
		// Elsewhere this is a name.
		assert_eq!(cloud_path("box/a\\b.txt", |c| c == '/'), "box/a\\b.txt");
	}

	/// The same with the separator of the system that runs this.
	#[tokio::test]
	async fn a_joined_path_finds_the_file() {
		let backend = memory_backend();
		let path = Path::new("box").join("deep").join("a.txt");
		backend
			.write(&path, Bytes::from_static(b"a"))
			.await
			.unwrap();
		let entries = backend.read_dir(Path::new("box/deep")).await.unwrap();
		assert_eq!(entries.len(), 1);
		assert_eq!(entries[0].name, "a.txt");
	}

	/// A path from a listing has no "/" at the end, and an object store has no folders.
	#[tokio::test]
	async fn a_folder_is_found_and_deleted_without_its_neighbours() {
		let backend = memory_backend();
		for path in ["docs/a.txt", "docs-old/b.txt", "docs.txt"] {
			let data = Bytes::from_static(b"x");
			backend.write(Path::new(path), data).await.unwrap();
		}
		let docs = Path::new("docs");
		assert_eq!(
			backend.metadata(docs).await.unwrap().kind,
			EntryKind::Directory
		);
		assert!(backend.exists(docs).await.unwrap());
		assert!(!backend.exists(Path::new("doc")).await.unwrap());
		backend.delete(docs).await.unwrap();
		assert!(is_not_found(&backend.metadata(docs).await.unwrap_err()));
		assert!(backend.exists(Path::new("docs-old/b.txt")).await.unwrap());
		assert!(backend.exists(Path::new("docs.txt")).await.unwrap());
	}

	#[tokio::test]
	async fn missing_paths_report_not_found() {
		let backend = memory_backend();
		let missing = Path::new("/nope.bin");
		assert!(is_not_found(&backend.read(missing).await.unwrap_err()));
		assert!(is_not_found(&backend.metadata(missing).await.unwrap_err()));
		assert!(is_not_found(&backend.delete(missing).await.unwrap_err()));
		assert!(is_not_found(
			&backend.read_range(missing, 0..1).await.unwrap_err()
		));
	}

	#[tokio::test]
	async fn rename_and_copy_succeed_or_report_unsupported() {
		let backend = memory_backend();
		backend
			.write(Path::new("/a.txt"), Bytes::from_static(b"a"))
			.await
			.unwrap();
		for result in [
			backend.copy(Path::new("/a.txt"), Path::new("/b.txt")).await,
			backend
				.rename(Path::new("/a.txt"), Path::new("/c.txt"))
				.await,
		] {
			match result {
				Ok(()) => {}
				Err(VolumeError::Unsupported(_)) => {}
				Err(other) => panic!("unexpected error: {other}"),
			}
		}
		// The trait defaults: no trash, no browser editing, no web link, no quota.
		assert!(matches!(
			backend.trash(Path::new("/a.txt")).await,
			Err(VolumeError::Unsupported(_))
		));
		assert!(!backend.edits_in_browser(Path::new("/a.txt")).await.unwrap());
		assert_eq!(backend.web_link(Path::new("/a.txt")).await.unwrap(), None);
		assert_eq!(backend.capacity().await.unwrap(), None);
	}

	#[tokio::test]
	async fn files_move_between_disk_and_cloud_in_chunks() {
		let backend = memory_backend();
		let dir = tempfile::tempdir().unwrap();

		// Larger than one transfer chunk, so the download reads two ranges.
		let size = super::super::TRANSFER_CHUNK_SIZE as usize + 1024;
		let data: Vec<u8> = (0..size).map(|i| (i % 251) as u8).collect();
		let source = dir.path().join("big.bin");
		std::fs::write(&source, &data).unwrap();

		let uploaded = backend
			.write_from_file(Path::new("/big.bin"), &source)
			.await
			.unwrap();
		assert_eq!(uploaded, size as u64);

		let target = dir.path().join("down.bin");
		let downloaded = backend
			.read_to_file(Path::new("/big.bin"), &target)
			.await
			.unwrap();
		assert_eq!(downloaded, size as u64);
		assert_eq!(std::fs::read(&target).unwrap(), data);
		assert!(!super::super::partial_download_path(&target).exists());

		backend
			.write(Path::new("/empty.bin"), Bytes::new())
			.await
			.unwrap();
		let empty = dir.path().join("empty.bin");
		assert_eq!(
			backend
				.read_to_file(Path::new("/empty.bin"), &empty)
				.await
				.unwrap(),
			0
		);
		assert_eq!(std::fs::read(&empty).unwrap(), b"");

		let error = backend
			.read_to_file(Path::new("/missing.bin"), &dir.path().join("x"))
			.await
			.unwrap_err();
		assert!(is_not_found(&error));
		assert!(!dir.path().join("x").exists());
		assert!(backend
			.write_from_file(Path::new("/x"), &dir.path().join("absent"))
			.await
			.is_err());
	}

	#[test]
	fn partial_downloads_sit_next_to_the_target() {
		assert_eq!(
			super::super::partial_download_path(Path::new("/tmp/report.pdf")),
			PathBuf::from("/tmp/report.pdf.wingpart")
		);
	}

	#[test]
	fn service_schemes_round_trip() {
		let services = [
			CloudServiceType::S3,
			CloudServiceType::GoogleDrive,
			CloudServiceType::OneDrive,
			CloudServiceType::Dropbox,
			CloudServiceType::AzureBlob,
			CloudServiceType::GoogleCloudStorage,
			CloudServiceType::BackblazeB2,
			CloudServiceType::Wasabi,
			CloudServiceType::DigitalOceanSpaces,
			CloudServiceType::Other,
		];
		for service in services {
			assert_eq!(
				CloudServiceType::from_scheme(service.scheme()),
				Some(service)
			);
		}
		assert_eq!(CloudServiceType::from_scheme("ftp"), None);
	}

	#[test]
	fn opendal_errors_map_to_volume_errors() {
		let cases = [
			(opendal::ErrorKind::Unsupported, "unsupported"),
			(opendal::ErrorKind::PermissionDenied, "permission"),
			(opendal::ErrorKind::Unexpected, "service"),
		];
		for (kind, expected) in cases {
			let mapped = map_opendal_error(opendal::Error::new(kind, "boom"));
			let label = match mapped {
				VolumeError::Unsupported(_) => "unsupported",
				VolumeError::PermissionDenied(_) => "permission",
				VolumeError::Service(_) => "service",
				other => panic!("unexpected mapping: {other}"),
			};
			assert_eq!(label, expected);
		}
		assert!(map_opendal_error(
			opendal::Error::new(opendal::ErrorKind::Unexpected, "connection reset").set_temporary()
		)
		.is_transient());
		assert!(is_not_found(&map_opendal_error(opendal::Error::new(
			opendal::ErrorKind::NotFound,
			"gone"
		))));
	}

	#[tokio::test]
	async fn service_constructors_build_without_network() {
		let s3 = CloudBackend::new_s3("bucket", "us-east-1", "key", "secret", None)
			.await
			.unwrap();
		assert_eq!(s3.backend_type(), BackendType::Cloud(CloudServiceType::S3));
		let minio = CloudBackend::new_s3(
			"bucket",
			"auto",
			"key",
			"secret",
			Some("http://127.0.0.1:9".to_string()),
		)
		.await
		.unwrap();
		assert_eq!(minio.to_cloud_path(Path::new("/a/b")), "a/b");

		let azure = CloudBackend::new_azure_blob(
			"container",
			"account",
			"a2V5",
			Some("http://127.0.0.1:9".to_string()),
		)
		.await
		.unwrap();
		assert_eq!(
			azure.backend_type(),
			BackendType::Cloud(CloudServiceType::AzureBlob)
		);

		let gcs = CloudBackend::new_google_cloud_storage(
			"bucket",
			"e30=",
			Some("/prefix".to_string()),
			Some("http://127.0.0.1:9".to_string()),
		)
		.await
		.unwrap();
		assert_eq!(gcs.root, PathBuf::from("/prefix"));

		let dropbox = CloudBackend::new_dropbox("refresh", "id", "secret", None)
			.await
			.unwrap();
		assert_eq!(dropbox.root, PathBuf::from("/"));

		// Regression: passing both tokens made OpenDAL refuse the builder.
		let both = CloudBackend::new_onedrive("access", "refresh", "id", "secret", None)
			.await
			.unwrap();
		assert_eq!(both.root, PathBuf::from("/"));
		let access_only =
			CloudBackend::new_onedrive("access", "", "id", "secret", Some("/Docs".into()))
				.await
				.unwrap();
		assert_eq!(access_only.root, PathBuf::from("/Docs"));

		let onedrive = CloudBackend::new_onedrive_with_access_token("token").unwrap();
		assert_eq!(
			onedrive.backend_type(),
			BackendType::Cloud(CloudServiceType::OneDrive)
		);
	}
}
