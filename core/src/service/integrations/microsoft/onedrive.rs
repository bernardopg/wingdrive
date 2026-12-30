//! # OneDrive volume backend
//!
//! `OneDriveBackend` exposes one account's OneDrive as a `VolumeBackend`.
//! File operations go through OpenDAL's OneDrive service, which can refresh
//! tokens itself but always sends a client secret (public clients have none)
//! and never hands back the refresh token Microsoft rotates. So the backend
//! gives OpenDAL only an access token from `MicrosoftTokenSource` and builds a
//! new operator whenever that token changes, which is cheap.
//!
//! Listing goes to Graph directly. OpenDAL's lister rejects the whole folder
//! when one child is neither a file nor a folder, and every personal OneDrive
//! has one at its root: the Personal Vault, which Graph lists with only a
//! `remoteItem` facet. OneNote notebooks (`package`) break it the same way.
//! WingDrive skips those children and lists the rest. Creating folders goes to
//! Graph too: OpenDAL addresses a folder in the drive root as `root:/children`,
//! which Graph rejects, and it replaces a folder that already exists. Deleting
//! goes to Graph as well: OpenDAL removes a folder by listing it, which fails
//! for the same reason, while one Graph request moves the whole folder to the
//! recycle bin.
//!
//! Deleting a OneDrive item moves it to the OneDrive recycle bin, so `trash`
//! and `delete` are the same request.
//!
//! Uploads from a file go to Graph through an upload session, in
//! `UPLOAD_CHUNK_SIZE` ranges read from disk, so a large file never sits in
//! memory whole. When a range fails because the network went away, the upload
//! waits up to `TRANSFER_PATIENCE` for Graph, asks the session which bytes it
//! still expects, and continues from there instead of sending the file again.

use std::ops::Range;
use std::path::Path;
use std::sync::Arc;
use std::time::SystemTime;

use async_trait::async_trait;
use bytes::Bytes;

use serde::de::IgnoredAny;
use serde::Deserialize;
use tokio::sync::Mutex;
use tracing::debug;
use url::Url;

use tokio::io::{AsyncReadExt, AsyncSeekExt};
use tracing::warn;

use super::tokens::MicrosoftTokenSource;
use super::MicrosoftEndpoints;
use crate::ops::indexing::state::EntryKind;
use crate::volume::backend::{
	names_of, retry_transient, BackendType, ByteProgress, CloudBackend, CloudServiceType,
	RawDirEntry, RawMetadata, VolumeBackend,
};
use crate::volume::error::VolumeError;

/// Size of one range sent to an upload session.
///
/// Graph takes ranges in multiples of 320 KiB and at most 60 MiB; 32 of them
/// (10 MiB) keep request overhead low without holding much memory per transfer.
pub const UPLOAD_CHUNK_SIZE: u64 = 32 * 320 * 1024;

/// How many times an upload starts a new session after Graph forgot the old one.
const UPLOAD_SESSION_ATTEMPTS: u32 = 3;

/// One account's OneDrive.
#[derive(Debug)]
pub struct OneDriveBackend {
	http: reqwest::Client,
	endpoints: MicrosoftEndpoints,
	tokens: Arc<MicrosoftTokenSource>,
	/// Operator built for the access token it holds.
	current: Mutex<Option<(String, CloudBackend)>>,
}

#[derive(Debug, Deserialize)]
struct DriveInfo {
	#[serde(default)]
	quota: Option<Quota>,
}

#[derive(Debug, Deserialize)]
struct Quota {
	#[serde(default)]
	total: Option<u64>,
	#[serde(default)]
	remaining: Option<u64>,
}

/// One page of a folder's children.
#[derive(Debug, Deserialize)]
struct ChildrenPage {
	value: Vec<DriveItem>,
	#[serde(rename = "@odata.nextLink", default)]
	next_link: Option<String>,
}

/// Answer to `createUploadSession`.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct UploadSession {
	upload_url: String,
}

/// What an upload session still expects, from a range upload or a status query.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct UploadProgress {
	#[serde(default)]
	next_expected_ranges: Vec<String>,
}

impl UploadProgress {
	/// First byte the session still expects; `None` when it expects nothing.
	fn next_offset(&self) -> Option<u64> {
		self.next_expected_ranges
			.first()
			.and_then(|range| range.split('-').next())
			.and_then(|start| start.parse().ok())
	}
}

/// Where an upload stands after one request.
#[derive(Debug, PartialEq, Eq)]
enum UploadStep {
	/// Graph expects more bytes, starting at this offset.
	Continue(u64),
	/// Graph stored the whole file.
	Done,
	/// Graph no longer knows the session: it expired or the last range completed it.
	Gone,
}

/// The fields of a Graph `driveItem` a listing needs.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct DriveItem {
	name: String,
	#[serde(default)]
	size: Option<u64>,
	#[serde(default)]
	folder: Option<IgnoredAny>,
	#[serde(default)]
	file: Option<IgnoredAny>,
	#[serde(default)]
	e_tag: Option<String>,
	#[serde(default)]
	last_modified_date_time: Option<crate::timestamp::Timestamp>,
	#[serde(default)]
	created_date_time: Option<crate::timestamp::Timestamp>,
}

impl DriveItem {
	/// The entry for a file or folder, or `None` for any other kind of item.
	fn into_entry(self) -> Option<RawDirEntry> {
		let (kind, size) = if self.folder.is_some() {
			// Graph reports a folder's total size; WingDrive lists folders as 0, like OpenDAL.
			(EntryKind::Directory, 0)
		} else if self.file.is_some() {
			(EntryKind::File, self.size.unwrap_or(0))
		} else {
			debug!(name = %self.name, "Skipping OneDrive item that is neither a file nor a folder");
			return None;
		};
		Some(RawDirEntry {
			name: self.name,
			kind,
			size,
			modified: self.last_modified_date_time.map(SystemTime::from),
			created: self.created_date_time.map(SystemTime::from),
			inode: None,
			// The same revision OpenDAL's `stat` reports, so sync sees no false edits.
			revision: self.e_tag,
		})
	}
}

impl OneDriveBackend {
	pub fn new(
		http: reqwest::Client,
		endpoints: MicrosoftEndpoints,
		tokens: Arc<MicrosoftTokenSource>,
	) -> Self {
		Self {
			http,
			endpoints,
			tokens,
			current: Mutex::new(None),
		}
	}

	/// The OpenDAL backend for the current access token.
	async fn backend(&self) -> Result<CloudBackend, VolumeError> {
		let token = self.tokens.access_token().await?;
		let mut current = self.current.lock().await;
		if let Some((held, backend)) = current.as_ref() {
			if *held == token {
				return Ok(backend.clone());
			}
		}
		let backend = CloudBackend::new_onedrive_with_access_token(&token)?;
		*current = Some((token, backend.clone()));
		Ok(backend)
	}

	/// Graph URL of the children of the folder at `path`, relative to the drive root.
	fn children_url(&self, path: &Path) -> Result<Url, VolumeError> {
		self.children_url_of(&path_parts(path)?)
	}

	/// Graph URL of the children of the folder whose path has these names.
	fn children_url_of(&self, parts: &[&str]) -> Result<Url, VolumeError> {
		self.item_url(parts, Some("children"))
	}

	/// Graph URL of the item whose path has these names, or of one of its
	/// relationships or actions, such as `children` or `createUploadSession`.
	fn item_url(&self, parts: &[&str], suffix: Option<&str>) -> Result<Url, VolumeError> {
		let mut url = Url::parse(&self.endpoints.graph)
			.map_err(|e| VolumeError::Service(format!("Invalid Graph URL: {e}")))?;
		let mut segments = url
			.path_segments_mut()
			.map_err(|_| VolumeError::Service("Invalid Graph URL".to_string()))?;
		segments.pop_if_empty().extend(["me", "drive"]);
		match parts.split_last() {
			None => {
				segments.push("root");
				if let Some(suffix) = suffix {
					segments.push(suffix);
				}
			}
			// Path addressing: `root:/a/b` and `root:/a/b:/children`. Each name is percent-encoded.
			Some((last, parents)) => {
				segments.push("root:").extend(parents);
				match suffix {
					Some(suffix) => {
						segments.push(&format!("{last}:")).push(suffix);
					}
					None => {
						segments.push(last);
					}
				}
			}
		}
		drop(segments);
		Ok(url)
	}

	async fn list_children(&self, path: &Path) -> Result<Vec<RawDirEntry>, VolumeError> {
		let mut next = Some(self.children_url(path)?.to_string());
		let mut entries = Vec::new();
		while let Some(url) = next.take() {
			let token = self.tokens.access_token().await?;
			let response = self
				.http
				.get(&url)
				.bearer_auth(token)
				.send()
				.await
				.map_err(|e| VolumeError::Unavailable(e.to_string()))?;
			let status = response.status();
			if status == reqwest::StatusCode::NOT_FOUND {
				return Err(VolumeError::NotFound(path.display().to_string()));
			}
			if status == reqwest::StatusCode::UNAUTHORIZED {
				self.tokens.invalidate().await;
			}
			if !status.is_success() {
				let body = response.text().await.unwrap_or_default();
				return Err(VolumeError::Service(format!(
					"OneDrive listing of {} failed ({status}): {body}",
					path.display()
				)));
			}
			let body = response
				.bytes()
				.await
				.map_err(|e| VolumeError::Service(e.to_string()))?;
			let page: ChildrenPage =
				serde_json::from_slice(&body).map_err(|e| VolumeError::Service(e.to_string()))?;
			entries.extend(page.value.into_iter().filter_map(DriveItem::into_entry));
			next = page.next_link;
		}
		Ok(entries)
	}

	/// Creates the folder named by the last of `parts` inside the folder named by the rest.
	///
	/// A folder that already exists counts as created.
	async fn create_folder(&self, parts: &[&str]) -> Result<(), VolumeError> {
		let Some((name, parent)) = parts.split_last() else {
			// The drive root always exists.
			return Ok(());
		};
		let url = self.children_url_of(parent)?;
		let token = self.tokens.access_token().await?;
		let response = self
			.http
			.post(url)
			.bearer_auth(token)
			.header(reqwest::header::CONTENT_TYPE, "application/json")
			.body(
				serde_json::json!({
					"name": name,
					"folder": {},
					"@microsoft.graph.conflictBehavior": "fail",
				})
				.to_string(),
			)
			.send()
			.await
			.map_err(|e| VolumeError::Unavailable(e.to_string()))?;
		let status = response.status();
		if status.is_success() || status == reqwest::StatusCode::CONFLICT {
			return Ok(());
		}
		if status == reqwest::StatusCode::NOT_FOUND {
			return Err(VolumeError::NotFound(parent.join("/")));
		}
		if status == reqwest::StatusCode::UNAUTHORIZED {
			self.tokens.invalidate().await;
		}
		let body = response.text().await.unwrap_or_default();
		Err(VolumeError::Service(format!(
			"Creating OneDrive folder {} failed ({status}): {body}",
			parts.join("/")
		)))
	}

	/// Moves the item at `path` to the OneDrive recycle bin; a folder goes with its contents.
	async fn delete_item(&self, path: &Path) -> Result<(), VolumeError> {
		let parts = path_parts(path)?;
		if parts.is_empty() {
			return Err(VolumeError::PermissionDenied(
				"The OneDrive root cannot be deleted".to_string(),
			));
		}
		let url = self.item_url(&parts, None)?;
		let token = self.tokens.access_token().await?;
		let response = self
			.http
			.delete(url)
			.bearer_auth(token)
			.send()
			.await
			.map_err(|e| VolumeError::Unavailable(e.to_string()))?;
		let status = response.status();
		if status.is_success() {
			return Ok(());
		}
		if status == reqwest::StatusCode::NOT_FOUND {
			return Err(VolumeError::NotFound(path.display().to_string()));
		}
		if status == reqwest::StatusCode::UNAUTHORIZED {
			self.tokens.invalidate().await;
		}
		let body = response.text().await.unwrap_or_default();
		Err(VolumeError::Service(format!(
			"Deleting OneDrive item {} failed ({status}): {body}",
			path.display()
		)))
	}

	/// Opens an upload session that replaces any file at the path these names form.
	async fn create_upload_session(&self, parts: &[&str]) -> Result<String, VolumeError> {
		let url = self.item_url(parts, Some("createUploadSession"))?;
		let token = self.tokens.access_token().await?;
		let response = self
			.http
			.post(url)
			.bearer_auth(token)
			.header(reqwest::header::CONTENT_TYPE, "application/json")
			.body(
				serde_json::json!({
					"item": { "@microsoft.graph.conflictBehavior": "replace" },
				})
				.to_string(),
			)
			.send()
			.await
			.map_err(|e| VolumeError::Unavailable(e.to_string()))?;
		let status = response.status();
		if status == reqwest::StatusCode::UNAUTHORIZED {
			// A fresh token on the next attempt.
			self.tokens.invalidate().await;
			return Err(VolumeError::Unavailable(
				"Graph refused the access token".to_string(),
			));
		}
		if status.is_server_error() || status == reqwest::StatusCode::TOO_MANY_REQUESTS {
			return Err(VolumeError::Unavailable(format!(
				"Graph could not start the upload ({status})"
			)));
		}
		let body = response
			.bytes()
			.await
			.map_err(|e| VolumeError::Unavailable(e.to_string()))?;
		if !status.is_success() {
			return Err(VolumeError::Service(format!(
				"Starting the OneDrive upload of {} failed ({status}): {}",
				parts.join("/"),
				String::from_utf8_lossy(&body)
			)));
		}
		let session: UploadSession =
			serde_json::from_slice(&body).map_err(|e| VolumeError::Service(e.to_string()))?;
		Ok(session.upload_url)
	}

	/// Sends bytes `offset..offset + chunk.len()` of a `total`-byte file to a session.
	///
	/// The session URL carries its own authorization, and Graph rejects requests
	/// to it that also send the access token, so none is sent.
	async fn put_range(
		&self,
		session: &str,
		offset: u64,
		total: u64,
		chunk: Bytes,
	) -> Result<UploadStep, VolumeError> {
		let end = offset + chunk.len() as u64;
		let response = self
			.http
			.put(session)
			.header(
				reqwest::header::CONTENT_RANGE,
				format!("bytes {}-{}/{}", offset, end - 1, total),
			)
			.body(chunk)
			.send()
			.await
			.map_err(|e| VolumeError::Unavailable(e.to_string()))?;
		upload_step(response).await
	}

	/// Asks a session which bytes it still expects.
	async fn upload_status(&self, session: &str) -> Result<UploadStep, VolumeError> {
		let response = self
			.http
			.get(session)
			.send()
			.await
			.map_err(|e| VolumeError::Unavailable(e.to_string()))?;
		upload_step(response).await
	}

	/// Uploads the local file `local` to `path`, replacing what is there.
	async fn upload_file(
		&self,
		path: &Path,
		local: &Path,
		progress: ByteProgress<'_>,
	) -> Result<u64, VolumeError> {
		let total = tokio::fs::metadata(local).await?.len();
		let parts = path_parts(path)?;
		if parts.is_empty() {
			return Err(VolumeError::PermissionDenied(
				"The OneDrive root is a folder".to_string(),
			));
		}
		if total == 0 {
			// Upload sessions take no empty file; a simple upload does.
			self.write(path, Bytes::new()).await?;
			progress(0);
			return Ok(0);
		}
		debug!(path = %path.display(), total, "Uploading to OneDrive");
		let mut file = tokio::fs::File::open(local).await?;
		let mut attempt = 0;
		'session: loop {
			attempt += 1;
			let mut session = OpenSession {
				http: &self.http,
				url: retry_transient("start upload", || self.create_upload_session(&parts)).await?,
				done: false,
			};
			let mut offset = 0u64;
			progress(0);
			loop {
				let end = (offset + UPLOAD_CHUNK_SIZE).min(total);
				file.seek(std::io::SeekFrom::Start(offset)).await?;
				let mut buffer = vec![0u8; (end - offset) as usize];
				file.read_exact(&mut buffer).await?;
				let step = match self
					.put_range(&session.url, offset, total, Bytes::from(buffer))
					.await
				{
					Ok(step) => step,
					// The range may have arrived in part or not at all. Ask the
					// session what it stored, waiting for the network.
					Err(error) if error.is_transient() => {
						warn!(%error, offset, total, "OneDrive upload interrupted, asking where to resume");
						retry_transient("resume upload", || self.upload_status(&session.url))
							.await?
					}
					Err(error) => return Err(error),
				};
				match step {
					UploadStep::Continue(next) if next < total => {
						offset = next;
						progress(offset);
					}
					UploadStep::Continue(_) | UploadStep::Done => {
						session.done = true;
						progress(total);
						return Ok(total);
					}
					UploadStep::Gone => {
						session.done = true;
						// The last range may have completed the file before its answer got lost.
						let stored = retry_transient("check upload", || self.metadata(path)).await;
						if matches!(&stored, Ok(meta) if meta.size == total) {
							progress(total);
							return Ok(total);
						}
						if attempt >= UPLOAD_SESSION_ATTEMPTS {
							return Err(VolumeError::Service(format!(
								"OneDrive forgot the upload session of {} {attempt} times",
								path.display()
							)));
						}
						warn!(path = %path.display(), "OneDrive upload session expired, starting it again");
						continue 'session;
					}
				}
			}
		}
	}
}

/// Reads where an upload stands from a session's answer.
async fn upload_step(response: reqwest::Response) -> Result<UploadStep, VolumeError> {
	let status = response.status();
	match status {
		reqwest::StatusCode::OK | reqwest::StatusCode::CREATED | reqwest::StatusCode::ACCEPTED => {
			let body = response
				.bytes()
				.await
				.map_err(|e| VolumeError::Unavailable(e.to_string()))?;
			// A finished upload answers with the item, which has no expected ranges.
			let progress: UploadProgress =
				serde_json::from_slice(&body).unwrap_or(UploadProgress {
					next_expected_ranges: Vec::new(),
				});
			Ok(match progress.next_offset() {
				Some(next) => UploadStep::Continue(next),
				None => UploadStep::Done,
			})
		}
		reqwest::StatusCode::NOT_FOUND | reqwest::StatusCode::GONE => Ok(UploadStep::Gone),
		// A range Graph already has, or another answer worth retrying: ask the
		// session where it stands.
		reqwest::StatusCode::RANGE_NOT_SATISFIABLE | reqwest::StatusCode::TOO_MANY_REQUESTS => Err(
			VolumeError::Unavailable(format!("OneDrive upload answered {status}")),
		),
		status if status.is_server_error() => Err(VolumeError::Unavailable(format!(
			"OneDrive upload answered {status}"
		))),
		status => {
			let body = response.text().await.unwrap_or_default();
			Err(VolumeError::Service(format!(
				"OneDrive upload failed ({status}): {body}"
			)))
		}
	}
}

/// The names in a path relative to the drive root.
fn path_parts(path: &Path) -> Result<Vec<&str>, VolumeError> {
	let path = path
		.to_str()
		.ok_or_else(|| VolumeError::Service(format!("Invalid OneDrive path: {path:?}")))?;
	Ok(names_of(path))
}

/// An upload session that was not finished. Graph keeps the bytes for days, so they go when
/// this is dropped with the upload.
struct OpenSession<'a> {
	http: &'a reqwest::Client,
	url: String,
	done: bool,
}

impl Drop for OpenSession<'_> {
	fn drop(&mut self) {
		if self.done {
			return;
		}
		let close = self.http.delete(&self.url).send();
		tokio::spawn(async move {
			if let Err(error) = close.await {
				debug!(%error, "Could not close a OneDrive upload");
			}
		});
	}
}

#[async_trait]
impl VolumeBackend for OneDriveBackend {
	async fn read(&self, path: &Path) -> Result<Bytes, VolumeError> {
		self.backend().await?.read(path).await
	}

	async fn read_range(&self, path: &Path, range: Range<u64>) -> Result<Bytes, VolumeError> {
		self.backend().await?.read_range(path, range).await
	}

	async fn write(&self, path: &Path, data: Bytes) -> Result<(), VolumeError> {
		self.backend().await?.write(path, data).await
	}

	async fn write_from_file_reporting(
		&self,
		path: &Path,
		local: &Path,
		progress: ByteProgress<'_>,
	) -> Result<u64, VolumeError> {
		self.upload_file(path, local, progress).await
	}

	async fn read_dir(&self, path: &Path) -> Result<Vec<RawDirEntry>, VolumeError> {
		self.list_children(path).await
	}

	async fn metadata(&self, path: &Path) -> Result<RawMetadata, VolumeError> {
		self.backend().await?.metadata(path).await
	}

	async fn exists(&self, path: &Path) -> Result<bool, VolumeError> {
		self.backend().await?.exists(path).await
	}

	async fn delete(&self, path: &Path) -> Result<(), VolumeError> {
		self.delete_item(path).await
	}

	async fn create_directory(&self, path: &Path, recursive: bool) -> Result<(), VolumeError> {
		let parts = path_parts(path)?;
		let first = if recursive { 1 } else { parts.len() };
		for end in first..=parts.len() {
			self.create_folder(&parts[..end]).await?;
		}
		Ok(())
	}

	fn is_local(&self) -> bool {
		false
	}

	fn backend_type(&self) -> BackendType {
		BackendType::Cloud(CloudServiceType::OneDrive)
	}

	async fn rename(&self, from: &Path, to: &Path) -> Result<(), VolumeError> {
		self.backend().await?.rename(from, to).await
	}

	async fn copy(&self, from: &Path, to: &Path) -> Result<(), VolumeError> {
		self.backend().await?.copy(from, to).await
	}

	async fn trash(&self, path: &Path) -> Result<(), VolumeError> {
		self.delete(path).await
	}

	async fn capacity(&self) -> Result<Option<(u64, u64)>, VolumeError> {
		let token = self.tokens.access_token().await?;
		let response = self
			.http
			.get(format!("{}/me/drive?$select=quota", self.endpoints.graph))
			.bearer_auth(token)
			.send()
			.await
			.map_err(|e| VolumeError::Unavailable(e.to_string()))?;
		if !response.status().is_success() {
			return Ok(None);
		}
		let body = response
			.bytes()
			.await
			.map_err(|e| VolumeError::Service(e.to_string()))?;
		let info: DriveInfo =
			serde_json::from_slice(&body).map_err(|e| VolumeError::Service(e.to_string()))?;
		Ok(info.quota.and_then(|q| Some((q.total?, q.remaining?))))
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn the_next_offset_is_the_start_of_the_first_expected_range() {
		let parse = |json: &str| {
			serde_json::from_str::<UploadProgress>(json)
				.unwrap()
				.next_offset()
		};
		assert_eq!(parse(r#"{"nextExpectedRanges":["26-"]}"#), Some(26));
		assert_eq!(
			parse(r#"{"nextExpectedRanges":["12345-55232","77829-99375"]}"#),
			Some(12345)
		);
		// A finished upload answers with the item, which expects nothing.
		assert_eq!(parse(r#"{"name":"a.bin","size":3,"file":{}}"#), None);
		assert_eq!(parse(r#"{"nextExpectedRanges":[]}"#), None);
	}

	#[test]
	fn upload_ranges_are_a_multiple_of_320_kib_and_at_most_60_mib() {
		assert_eq!(UPLOAD_CHUNK_SIZE % (320 * 1024), 0);
		assert!(UPLOAD_CHUNK_SIZE <= 60 * 1024 * 1024);
	}
}
