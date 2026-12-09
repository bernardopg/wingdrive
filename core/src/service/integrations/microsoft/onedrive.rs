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

use std::ops::Range;
use std::path::Path;
use std::sync::Arc;
use std::time::SystemTime;

use async_trait::async_trait;
use bytes::Bytes;
use chrono::{DateTime, Utc};
use serde::de::IgnoredAny;
use serde::Deserialize;
use tokio::sync::Mutex;
use tracing::debug;
use url::Url;

use super::tokens::MicrosoftTokenSource;
use super::MicrosoftEndpoints;
use crate::ops::indexing::state::EntryKind;
use crate::volume::backend::{
	BackendType, CloudBackend, CloudServiceType, RawDirEntry, RawMetadata, VolumeBackend,
};
use crate::volume::error::VolumeError;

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
	last_modified_date_time: Option<DateTime<Utc>>,
	#[serde(default)]
	created_date_time: Option<DateTime<Utc>>,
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
		self.item_url(parts, true)
	}

	/// Graph URL of the item whose path has these names, or of its children.
	fn item_url(&self, parts: &[&str], children: bool) -> Result<Url, VolumeError> {
		let mut url = Url::parse(&self.endpoints.graph)
			.map_err(|e| VolumeError::Service(format!("Invalid Graph URL: {e}")))?;
		let mut segments = url
			.path_segments_mut()
			.map_err(|_| VolumeError::Service("Invalid Graph URL".to_string()))?;
		segments.pop_if_empty().extend(["me", "drive"]);
		match parts.split_last() {
			None => {
				segments.push("root");
				if children {
					segments.push("children");
				}
			}
			// Path addressing: `root:/a/b` and `root:/a/b:/children`. Each name is percent-encoded.
			Some((last, parents)) => {
				segments.push("root:").extend(parents);
				if children {
					segments.push(&format!("{last}:")).push("children");
				} else {
					segments.push(last);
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
		let url = self.item_url(&parts, false)?;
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
}

/// The names in a path relative to the drive root.
fn path_parts(path: &Path) -> Result<Vec<&str>, VolumeError> {
	let path = path
		.to_str()
		.ok_or_else(|| VolumeError::Service(format!("Invalid OneDrive path: {path:?}")))?;
	Ok(path.split('/').filter(|part| !part.is_empty()).collect())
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
