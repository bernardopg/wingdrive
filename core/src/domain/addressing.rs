//! Core addressing data structures for the Virtual Distributed File System
//!
//! This module contains the fundamental "nouns" of the addressing system -
//! the data structures that represent paths in WingDrive's distributed
//! file system.

use crate::device::{get_current_device_id, get_current_device_slug};
use crate::ops::sidecar::types::{SidecarFormat, SidecarKind, SidecarVariant};
use serde::{Deserialize, Serialize};
use specta::Type;
use std::fmt;
use std::path::{Path, PathBuf};
use uuid::Uuid;

/// Appends `name` to a stored directory path, keeping the separator it already uses.
///
/// Local Windows paths are stored with backslashes and cloud paths with slashes, so
/// the platform cannot decide. A path with any slash keeps using slashes, which leaves
/// every Unix path unchanged even when a folder name contains a backslash.
pub fn join_entry_path(directory: &str, name: &str) -> String {
	let separator = if directory.contains('\\') && !directory.contains('/') {
		'\\'
	} else {
		'/'
	};
	if directory.ends_with(separator) {
		format!("{directory}{name}")
	} else {
		format!("{directory}{separator}{name}")
	}
}

/// A path within the WingDrive Virtual Distributed File System
///
/// This is the core abstraction that enables cross-device operations.
/// An WingPath can represent:
/// - A physical file at a specific path on a specific device
/// - A content-addressed file that can be sourced from any device
/// - A sidecar (derivative data) attached to content
///
/// This enum-based approach enables resilient file operations by allowing
/// content-based paths to be resolved to optimal physical locations at runtime.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Type)]
pub enum WingPath {
	/// A direct pointer to a file at a specific path on a specific device
	Physical {
		/// The device slug (e.g., "jamies-macbook")
		device_slug: String,
		/// The local path on that device
		path: PathBuf,
	},
	/// A cloud storage path within a cloud volume
	Cloud {
		/// The cloud service type (S3, GoogleDrive, etc.)
		service: crate::volume::backend::CloudServiceType,
		/// The cloud identifier (bucket name, drive name, etc.)
		identifier: String,
		/// The cloud-native path (e.g., "bucket/key" for S3)
		path: String,
	},
	/// An abstract, location-independent handle that refers to file content
	Content {
		/// The unique content identifier
		content_id: Uuid,
	},
	/// A derivative data file (thumbnail, OCR text, embedding, etc.)
	/// Sidecars are content-scoped and addressed by content + kind + variant
	Sidecar {
		/// The content this sidecar is derived from
		content_id: Uuid,
		/// The type of sidecar (thumb, ocr, embeddings, etc.)
		kind: SidecarKind,
		/// The specific variant (e.g., "grid@2x", "1080p", "all-MiniLM-L6-v2")
		variant: SidecarVariant,
		/// The storage format (webp, json, msgpack, etc.)
		format: SidecarFormat,
	},
}

impl<'de> Deserialize<'de> for WingPath {
	fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
	where
		D: serde::Deserializer<'de>,
	{
		#[derive(Deserialize)]
		struct WingPathPhysicalHelper {
			device_slug: String,
			path: String,
		}

		#[derive(Deserialize)]
		struct WingPathCloudHelper {
			service: String,
			identifier: String,
			path: String,
		}

		#[derive(Deserialize)]
		struct WingPathContentHelper {
			content_id: String,
		}

		#[derive(Deserialize)]
		struct WingPathSidecarHelper {
			content_id: String,
			kind: String,
			variant: String,
			format: String,
		}

		#[derive(Deserialize)]
		#[serde(untagged)]
		enum WingPathHelper {
			Physical { Physical: WingPathPhysicalHelper },
			Cloud { Cloud: WingPathCloudHelper },
			Content { Content: WingPathContentHelper },
			Sidecar { Sidecar: WingPathSidecarHelper },
		}

		let helper = WingPathHelper::deserialize(deserializer)?;

		match helper {
			WingPathHelper::Physical { Physical: physical } => Ok(WingPath::Physical {
				device_slug: crate::library::device_names::decoded_slug(physical.device_slug)
					.map_err(serde::de::Error::custom)?,
				path: PathBuf::from(physical.path),
			}),
			WingPathHelper::Cloud { Cloud: cloud } => {
				let service = crate::volume::backend::CloudServiceType::from_scheme(&cloud.service)
					.ok_or_else(|| {
						serde::de::Error::custom(format!(
							"Unknown cloud service: {}",
							cloud.service
						))
					})?;
				Ok(WingPath::Cloud {
					service,
					identifier: cloud.identifier,
					path: cloud.path,
				})
			}
			WingPathHelper::Content { Content: content } => {
				let content_id =
					Uuid::parse_str(&content.content_id).map_err(serde::de::Error::custom)?;
				Ok(WingPath::Content { content_id })
			}
			WingPathHelper::Sidecar { Sidecar: sidecar } => {
				let content_id =
					Uuid::parse_str(&sidecar.content_id).map_err(serde::de::Error::custom)?;
				let kind = SidecarKind::try_from(sidecar.kind.as_str())
					.map_err(serde::de::Error::custom)?;
				let variant =
					SidecarVariant::parse(&sidecar.variant).map_err(serde::de::Error::custom)?;
				let format = SidecarFormat::try_from(sidecar.format.as_str())
					.map_err(serde::de::Error::custom)?;
				Ok(WingPath::Sidecar {
					content_id,
					kind,
					variant,
					format,
				})
			}
		}
	}
}

impl WingPath {
	/// Create a new physical WingPath
	pub fn new(device_slug: String, path: impl Into<PathBuf>) -> Self {
		Self::physical(device_slug, path)
	}

	/// Create a physical WingPath with specific device and path
	pub fn physical(device_slug: String, path: impl Into<PathBuf>) -> Self {
		Self::Physical {
			device_slug,
			path: path.into(),
		}
	}

	/// Create a cloud storage WingPath
	pub fn cloud(
		service: crate::volume::backend::CloudServiceType,
		identifier: String,
		path: impl Into<String>,
	) -> Self {
		Self::Cloud {
			service,
			identifier,
			path: path.into(),
		}
	}

	/// Create a content-addressed WingPath
	pub fn content(content_id: Uuid) -> Self {
		Self::Content { content_id }
	}

	/// Create a sidecar WingPath
	pub fn sidecar(
		content_id: Uuid,
		kind: SidecarKind,
		variant: impl Into<SidecarVariant>,
		format: SidecarFormat,
	) -> Self {
		Self::Sidecar {
			content_id,
			kind,
			variant: variant.into(),
			format,
		}
	}

	/// Create an WingPath for a local file on this device
	pub fn local(path: impl Into<PathBuf>) -> Self {
		// Client processes such as the CLI never register a device, so the
		// slug is empty there. An empty slug would be routed as a remote
		// device by the daemon; the "local" placeholder resolves to the
		// daemon's own device instead.
		let mut device_slug = get_current_device_slug();
		if device_slug.is_empty() {
			device_slug = "local".to_string();
		}
		Self::Physical {
			device_slug,
			path: path.into(),
		}
	}

	/// This path as `device_id` names it: a physical path's slug becomes that
	/// device's UUID, which every device recognises as itself. Slugs are only
	/// unique from one device's point of view, so paths sent to a peer must
	/// not carry the slug this device uses for it.
	pub fn addressed_to(&self, device_id: uuid::Uuid) -> Self {
		match self {
			Self::Physical { path, .. } => Self::Physical {
				device_slug: device_id.to_string(),
				path: path.clone(),
			},
			other => other.clone(),
		}
	}

	/// Check if the given device_slug refers to this device.
	/// Accepts the slug, the UUID string, or the "local" placeholder. The slug does not count when
	/// a library has another device with it.
	fn is_current_device(device_slug: &str) -> bool {
		device_slug == "local"
			// Older builds wrote this fallback for local entries; restored tabs still carry it.
			|| device_slug == "unknown-device"
			|| device_slug == get_current_device_slug()
			|| device_slug == get_current_device_id().to_string()
	}

	/// Whether two device slugs name different devices, treating the current
	/// device's slug, UUID and the `local` placeholder as the same device.
	pub fn slugs_name_different_devices(a: &str, b: &str) -> bool {
		let local_a = Self::is_current_device(a);
		let local_b = Self::is_current_device(b);
		if local_a || local_b {
			local_a != local_b
		} else {
			a != b
		}
	}

	/// The device a slug in a path stands for, by any of its names; `None` when no device
	/// that this process knows has or had it.
	pub(crate) fn device_named(device_slug: &str) -> Option<Uuid> {
		if Self::is_current_device(device_slug) {
			return Some(get_current_device_id());
		}
		Uuid::parse_str(device_slug)
			.ok()
			.or_else(|| crate::device::device_with_slug(device_slug))
	}

	/// The name that paths of this library use for a device, whose record has `slug`.
	///
	/// Two devices can come to a library with the same slug. It could then mean either here, and an
	/// operation on the files of the other one would run on this disk, so both go by their UUIDs.
	/// See `library::device_names` for what comes in with such a slug.
	pub(crate) fn device_name(id: Uuid, slug: &str) -> String {
		if id == get_current_device_id() {
			let current = get_current_device_slug();
			if current.is_empty() {
				slug.to_string()
			} else {
				current
			}
		} else if Self::is_current_device(slug) || slug == crate::device::own_slug() {
			id.to_string()
		} else {
			slug.to_string()
		}
	}

	/// Whether a path on `device_slug` is outside a subscription to a folder on `scope_slug`.
	///
	/// Paths in events carry the names of today. The scope can be older: a tab restored after a
	/// restart holds a slug from before a rename. A slug that no device has cannot rule a path
	/// out, or that tab would get no live updates at all.
	pub(crate) fn is_outside_scope_device(scope_slug: &str, device_slug: &str) -> bool {
		if scope_slug == device_slug {
			return false;
		}
		match (
			Self::device_named(scope_slug),
			Self::device_named(device_slug),
		) {
			(Some(scope), Some(device)) => scope != device,
			(None, Some(_)) => false,
			(_, None) => true,
		}
	}

	/// Whether two physical paths live on different devices.
	///
	/// The current device answers to its slug, its UUID and the `local`
	/// placeholder, so a raw slug comparison called a path recorded as
	/// `local` and one recorded as `archlinux` cross-device and sent a local
	/// copy over the network to this same device. Paths without a device
	/// (cloud, content, sidecar) are never cross-device.
	pub fn is_cross_device(&self, other: &Self) -> bool {
		match (self.device_slug(), other.device_slug()) {
			(Some(a), Some(b)) => Self::slugs_name_different_devices(a, b),
			_ => false,
		}
	}

	/// Check if this path is on the current device
	pub fn is_local(&self) -> bool {
		match self {
			Self::Physical { device_slug, .. } => Self::is_current_device(device_slug),
			Self::Cloud { .. } => false,
			Self::Content { .. } => false,
			Self::Sidecar { .. } => false,
		}
	}

	/// Get the local PathBuf if this is a local path
	pub fn as_local_path(&self) -> Option<&Path> {
		match self {
			Self::Physical { device_slug, path } => {
				if Self::is_current_device(device_slug) {
					Some(path)
				} else {
					None
				}
			}
			Self::Cloud { .. } => None,
			Self::Content { .. } => None,
			Self::Sidecar { .. } => None,
		}
	}

	/// Convert to a display string in unified addressing format
	/// This uses the identity-based format with no manager lookups needed
	pub fn display(&self) -> String {
		match self {
			Self::Physical { device_slug, path } => {
				format!("local://{}/{}", device_slug, path.display())
			}
			Self::Cloud {
				service,
				identifier,
				path,
			} => {
				format!("{}://{}/{}", service.scheme(), identifier, path)
			}
			Self::Content { content_id } => {
				format!("content://{}", content_id)
			}
			Self::Sidecar {
				content_id,
				kind,
				variant,
				format,
			} => {
				format!(
					"sidecar://{}/{}/{}.{}",
					content_id,
					kind.directory(),
					variant.as_str(),
					format.extension()
				)
			}
		}
	}

	/// Get just the file name
	pub fn file_name(&self) -> Option<std::borrow::Cow<'_, str>> {
		match self {
			Self::Physical { path, .. } => {
				path.file_name()?.to_str().map(std::borrow::Cow::Borrowed)
			}
			Self::Cloud { path, .. } => path.split('/').last().map(std::borrow::Cow::Borrowed),
			Self::Content { .. } => None, // Content paths don't have filenames
			Self::Sidecar {
				variant, format, ..
			} => {
				// Return the filename part: "grid@2x.webp"
				Some(std::borrow::Cow::Owned(format!(
					"{}.{}",
					variant.as_str(),
					format.extension()
				)))
			}
		}
	}

	/// Get the parent directory as an WingPath
	pub fn parent(&self) -> Option<WingPath> {
		match self {
			Self::Physical { device_slug, path } => path.parent().map(|p| Self::Physical {
				device_slug: device_slug.clone(),
				path: p.to_path_buf(),
			}),
			Self::Cloud {
				service,
				identifier,
				path,
			} => {
				let parent_path = path.trim_end_matches('/');
				if parent_path.is_empty() {
					return None;
				}
				// A top-level item's parent is the volume root, the empty path.
				Some(Self::Cloud {
					service: *service,
					identifier: identifier.clone(),
					path: parent_path
						.rfind('/')
						.map(|idx| parent_path[..idx].to_string())
						.unwrap_or_default(),
				})
			}
			Self::Content { .. } => None, // Content paths don't have parents
			Self::Sidecar { .. } => None, // Sidecar paths don't have parents
		}
	}

	/// Join with another path component
	/// Panics if called on a Content variant
	pub fn join(&self, path: impl AsRef<Path>) -> WingPath {
		match self {
			Self::Physical {
				device_slug,
				path: base_path,
			} => Self::Physical {
				device_slug: device_slug.clone(),
				path: base_path.join(path),
			},
			Self::Cloud {
				service,
				identifier,
				path: base_path,
			} => {
				let path_str = path.as_ref().to_string_lossy();
				let path_str = if base_path.is_empty() || base_path.ends_with('/') {
					path_str.strip_prefix('/').unwrap_or(&path_str)
				} else {
					path_str.as_ref()
				};
				let separator = if base_path.is_empty()
					|| base_path.ends_with('/')
					|| path_str.starts_with('/')
				{
					""
				} else {
					"/"
				};
				Self::Cloud {
					service: *service,
					identifier: identifier.clone(),
					path: format!("{}{}{}", base_path, separator, path_str),
				}
			}
			Self::Content { .. } => panic!("Cannot join paths to content addresses"),
			Self::Sidecar { .. } => panic!("Cannot join paths to sidecar addresses"),
		}
	}

	/// Get the volume that contains this path (if local and volume manager available)
	pub async fn get_volume(
		&self,
		volume_manager: &crate::volume::VolumeManager,
	) -> Option<crate::volume::Volume> {
		match self {
			Self::Physical { .. } => {
				if let Some(local_path) = self.as_local_path() {
					volume_manager.volume_for_path(local_path).await
				} else {
					None
				}
			}
			Self::Cloud {
				service,
				identifier,
				..
			} => {
				// Look up cloud volume by identity
				volume_manager.find_cloud_volume(*service, identifier).await
			}
			Self::Content { .. } => None, // Content paths don't have volumes until resolved
			Self::Sidecar { .. } => None, // Sidecar paths don't have volumes until resolved
		}
	}

	/// Check if this path is on the same volume as another path
	pub async fn same_volume(
		&self,
		other: &WingPath,
		volume_manager: &crate::volume::VolumeManager,
	) -> bool {
		match (self, other) {
			(Self::Physical { .. }, Self::Physical { .. }) => {
				if !self.is_local() || !other.is_local() {
					return false;
				}

				if let (Some(self_path), Some(other_path)) =
					(self.as_local_path(), other.as_local_path())
				{
					volume_manager.same_volume(self_path, other_path).await
				} else {
					false
				}
			}
			(
				Self::Cloud {
					service: s1,
					identifier: id1,
					..
				},
				Self::Cloud {
					service: s2,
					identifier: id2,
					..
				},
			) => {
				// Cloud paths are on the same volume if they have the same service and identifier
				s1 == s2 && id1 == id2
			}
			_ => false, // Content paths or mixed types can't be compared for volume
		}
	}

	/// The path of an entry from its text in `directory_paths`.
	///
	/// Folders of a cloud volume store a service URI such as `gdrive://me@x.com/a`; every
	/// other folder stores a filesystem path on `device_slug`.
	pub fn from_stored_location(device_slug: &str, stored: &str) -> Self {
		if let Some((scheme, rest)) = stored.split_once("://") {
			if let Some(service) = crate::volume::backend::CloudServiceType::from_scheme(scheme) {
				let (identifier, path) = rest.split_once('/').unwrap_or((rest, ""));
				return Self::Cloud {
					service,
					identifier: identifier.to_string(),
					path: path.trim_matches('/').to_string(),
				};
			}
		}
		Self::Physical {
			device_slug: device_slug.to_string(),
			path: stored.into(),
		}
	}

	/// The texts that `directory_paths` can hold for this folder, the inverse of
	/// [`from_stored_location`](Self::from_stored_location).
	///
	/// Cloud backends list some folders with a slash at the end and others without. Paths
	/// that are not folders of a volume have no stored form.
	pub fn stored_forms(&self) -> Vec<String> {
		match self {
			Self::Physical { path, .. } => vec![path.to_string_lossy().into_owned()],
			Self::Cloud {
				service,
				identifier,
				path,
			} => {
				let root = format!("{}://{}", service.scheme(), identifier);
				let folder = match path.trim_matches('/') {
					"" => root,
					path => format!("{root}/{path}"),
				};
				vec![format!("{folder}/"), folder]
			}
			Self::Content { .. } | Self::Sidecar { .. } => Vec::new(),
		}
	}

	/// Parse an WingPath from a URI string (unified addressing format)
	/// Examples:
	/// - "local://device-slug/path/to/file" -> Physical path
	/// - "s3://bucket/path/to/file" -> Cloud path
	/// - "content://content_id" -> Content path
	/// - "sidecar://content_id/thumbs/grid@2x.webp" -> Sidecar path
	/// - "/local/path" -> Local physical path
	///
	/// Note: This is a synchronous version that doesn't require context.
	/// For resolving slugs/identifiers to actual volumes/devices, use from_uri_with_context()
	pub fn from_uri(uri: &str) -> Result<Self, WingPathParseError> {
		let parts: Vec<&str> = uri.splitn(2, "://").collect();

		if parts.len() != 2 {
			// No scheme - assume local path
			return Ok(Self::local(uri));
		}

		let scheme = parts[0];
		let rest = parts[1];

		match scheme {
			"content" => {
				let content_id =
					Uuid::parse_str(rest).map_err(|_| WingPathParseError::InvalidContentId)?;
				Ok(Self::Content { content_id })
			}

			"local" => {
				let parts: Vec<&str> = rest.splitn(2, '/').collect();
				let slug = parts[0].to_string();
				let path = if parts.len() > 1 { parts[1] } else { "" };

				Ok(Self::Physical {
					device_slug: slug,
					path: PathBuf::from("/").join(path),
				})
			}

			"sidecar" => {
				// Parse: sidecar://550e8400-e29b-41d4-a716-446655440000/thumbs/grid@2x.webp
				let path_parts: Vec<&str> = rest.splitn(2, '/').collect();
				if path_parts.len() != 2 {
					return Err(WingPathParseError::InvalidSidecarPath);
				}

				let content_id = Uuid::parse_str(path_parts[0])
					.map_err(|_| WingPathParseError::InvalidContentId)?;

				let sidecar_path = path_parts[1];
				let sidecar_parts: Vec<&str> = sidecar_path.split('/').collect();
				if sidecar_parts.len() != 2 {
					return Err(WingPathParseError::InvalidSidecarPath);
				}

				let kind_dir = sidecar_parts[0];
				let file_name = sidecar_parts[1];

				// Parse kind from directory name
				let kind = match kind_dir {
					"thumbs" => SidecarKind::Thumb,
					"thumbstrips" => SidecarKind::Thumbstrip,
					"proxies" => SidecarKind::Proxy,
					"embeddings" => SidecarKind::Embeddings,
					"ocr" => SidecarKind::Ocr,
					"transcript" => SidecarKind::Transcript,
					"gaussian_splats" => SidecarKind::GaussianSplat,
					_ => return Err(WingPathParseError::InvalidSidecarKind),
				};

				// Parse variant and extension from filename
				let (variant_str, ext) = file_name
					.rsplit_once('.')
					.ok_or(WingPathParseError::MissingExtension)?;

				let variant = SidecarVariant::parse(variant_str)
					.map_err(|_| WingPathParseError::InvalidSidecarVariant)?;
				let format = SidecarFormat::try_from(ext)
					.map_err(|_| WingPathParseError::InvalidSidecarFormat)?;

				Ok(Self::Sidecar {
					content_id,
					kind,
					variant,
					format,
				})
			}

			_ => {
				// Try to parse as cloud service scheme
				let service = crate::volume::backend::CloudServiceType::from_scheme(scheme)
					.ok_or(WingPathParseError::UnknownScheme)?;

				let parts: Vec<&str> = rest.splitn(2, '/').collect();
				let identifier = parts[0].to_string();
				let path = if parts.len() > 1 {
					parts[1].to_string()
				} else {
					String::new()
				};

				Ok(Self::Cloud {
					service,
					identifier,
					path,
				})
			}
		}
	}

	/// Parse URI into WingPath with context validation (kept for backwards compatibility)
	///
	/// # Examples
	/// - "local://jamies-macbook/Users/james/file.txt" -> Physical path
	/// - "s3://my-bucket/photos/vacation.jpg" -> Cloud path
	/// - "content://550e8400-..." -> Content path
	///
	/// Note: This now simply delegates to from_uri() since identities are stored directly.
	/// Context can still be used for validation if needed in the future.
	pub async fn from_uri_with_context(
		uri: &str,
		_context: &crate::context::CoreContext,
	) -> Result<Self, WingPathParseError> {
		Self::from_uri(uri)
	}

	/// Convert to a URI string
	pub fn to_uri(&self) -> String {
		self.display()
	}

	/// Get the device slug if this is a Physical path
	pub fn device_slug(&self) -> Option<&str> {
		match self {
			Self::Physical { device_slug, .. } => Some(device_slug),
			Self::Cloud { .. } => None,
			Self::Content { .. } => None,
			Self::Sidecar { .. } => None,
		}
	}

	/// Legacy method - get device ID (deprecated, use device_slug instead)
	#[deprecated(note = "Use device_slug() instead")]
	pub fn device_id(&self) -> Option<Uuid> {
		// Return nil UUID - this method is deprecated
		None
	}

	/// Get the path if this is a Physical path
	pub fn path(&self) -> Option<&PathBuf> {
		match self {
			Self::Physical { path, .. } => Some(path),
			Self::Cloud { .. } => None,
			Self::Content { .. } => None,
			Self::Sidecar { .. } => None,
		}
	}

	/// Get the content ID if this is a Content or Sidecar path
	pub fn content_id(&self) -> Option<Uuid> {
		match self {
			Self::Content { content_id } => Some(*content_id),
			Self::Sidecar { content_id, .. } => Some(*content_id),
			Self::Physical { .. } => None,
			Self::Cloud { .. } => None,
		}
	}

	/// Get the cloud service and identifier if this is a Cloud path
	pub fn cloud_identity(&self) -> Option<(crate::volume::backend::CloudServiceType, &str)> {
		match self {
			Self::Cloud {
				service,
				identifier,
				..
			} => Some((*service, identifier.as_str())),
			Self::Physical { .. } => None,
			Self::Content { .. } => None,
			Self::Sidecar { .. } => None,
		}
	}

	/// Legacy method - get volume fingerprint (deprecated, use cloud_identity instead)
	#[deprecated(note = "Use cloud_identity() instead")]
	pub fn volume_fingerprint(&self) -> Option<&crate::volume::VolumeFingerprint> {
		// This method is deprecated - return None
		None
	}

	/// Get the cloud path if this is a Cloud path
	pub fn cloud_path(&self) -> Option<&str> {
		match self {
			Self::Cloud { path, .. } => Some(path),
			Self::Physical { .. } => None,
			Self::Content { .. } => None,
			Self::Sidecar { .. } => None,
		}
	}

	/// Check if this is a Physical path
	pub fn is_physical(&self) -> bool {
		matches!(self, Self::Physical { .. })
	}

	/// Check if this is a Cloud path
	pub fn is_cloud(&self) -> bool {
		matches!(self, Self::Cloud { .. })
	}

	/// Check if this is a Content path
	pub fn is_content(&self) -> bool {
		matches!(self, Self::Content { .. })
	}

	/// Check if this is a Sidecar path
	pub fn is_sidecar(&self) -> bool {
		matches!(self, Self::Sidecar { .. })
	}

	/// Try to get as a Physical path, returning device_slug and path
	pub fn as_physical(&self) -> Option<(&str, &PathBuf)> {
		match self {
			Self::Physical { device_slug, path } => Some((device_slug.as_str(), path)),
			Self::Cloud { .. } => None,
			Self::Content { .. } => None,
			Self::Sidecar { .. } => None,
		}
	}

	/// Try to get as a Cloud path, returning service, identifier, and path
	pub fn as_cloud(&self) -> Option<(crate::volume::backend::CloudServiceType, &str, &str)> {
		match self {
			Self::Cloud {
				service,
				identifier,
				path,
			} => Some((*service, identifier.as_str(), path.as_str())),
			Self::Physical { .. } => None,
			Self::Content { .. } => None,
			Self::Sidecar { .. } => None,
		}
	}

	/// Try to get as a Sidecar path, returning content_id, kind, variant, and format
	pub fn as_sidecar(&self) -> Option<(Uuid, &SidecarKind, &SidecarVariant, &SidecarFormat)> {
		match self {
			Self::Sidecar {
				content_id,
				kind,
				variant,
				format,
			} => Some((*content_id, kind, variant, format)),
			Self::Physical { .. } => None,
			Self::Cloud { .. } => None,
			Self::Content { .. } => None,
		}
	}

	/// Resolve this path using a JobContext
	pub async fn resolve_in_job<'a>(
		&self,
		job_ctx: &crate::infra::job::context::JobContext<'a>,
	) -> Result<WingPath, PathResolutionError> {
		// For now, if it's already physical or cloud, just return it
		// TODO: Implement proper resolution using job context's library and networking
		match self {
			Self::Physical { .. } => Ok(self.clone()),
			Self::Cloud { .. } => Ok(self.clone()), // Cloud paths are already resolved
			Self::Content { content_id } => {
				use crate::infra::db::entities::{content_identity, ContentIdentity, Entry};
				use sea_orm::{ColumnTrait, EntityTrait, QueryFilter};

				let db = job_ctx.library_db();

				let ci = ContentIdentity::find()
					.filter(content_identity::Column::Uuid.eq(Some(*content_id)))
					.one(db)
					.await
					.map_err(|e| PathResolutionError::DatabaseError(e.to_string()))?
					.ok_or(PathResolutionError::NoOnlineInstancesFound(*content_id))?;

				let entries = Entry::find()
					.filter(crate::infra::db::entities::entry::Column::ContentId.eq(Some(ci.id)))
					.all(db)
					.await
					.map_err(|e| PathResolutionError::DatabaseError(e.to_string()))?;

				let paths = crate::ops::indexing::PathResolver::wing_paths(
					db,
					job_ctx.library().this_device(),
					&entries,
				)
				.await?;
				entries
					.iter()
					.filter_map(|entry| paths.get(&entry.id))
					.find(|path| path.is_local())
					.cloned()
					.ok_or(PathResolutionError::NoOnlineInstancesFound(*content_id))
			}
			Self::Sidecar { content_id, .. } => {
				// TODO: Implement sidecar resolution
				Err(PathResolutionError::NoOnlineInstancesFound(*content_id))
			}
		}
	}
}

/// Error type for path resolution
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PathResolutionError {
	NoOnlineInstancesFound(Uuid),
	DeviceOffline(Uuid),
	NoActiveLibrary,
	DatabaseError(String),
	SidecarNotFound {
		content_id: Uuid,
		kind: String,
		variant: String,
	},
}

impl fmt::Display for PathResolutionError {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		match self {
			Self::NoOnlineInstancesFound(id) => {
				write!(f, "No online instances found for content: {}", id)
			}
			Self::DeviceOffline(id) => write!(f, "Device is offline: {}", id),
			Self::NoActiveLibrary => write!(f, "No active library"),
			Self::DatabaseError(msg) => write!(f, "Database error: {}", msg),
			Self::SidecarNotFound {
				content_id,
				kind,
				variant,
			} => write!(
				f,
				"Sidecar not found: {} {} {} for content {}",
				kind, variant, kind, content_id
			),
		}
	}
}

impl std::error::Error for PathResolutionError {}

impl From<sea_orm::DbErr> for PathResolutionError {
	fn from(err: sea_orm::DbErr) -> Self {
		PathResolutionError::DatabaseError(err.to_string())
	}
}

/// Error type for WingPath parsing
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WingPathParseError {
	InvalidFormat,
	InvalidDeviceId,
	InvalidVolumeId,
	InvalidContentId,
	UnknownScheme,
	VolumeNotFound,
	DeviceNotFound,
	InvalidSidecarPath,
	InvalidSidecarKind,
	InvalidSidecarVariant,
	InvalidSidecarFormat,
	MissingExtension,
}

impl fmt::Display for WingPathParseError {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		match self {
			Self::InvalidFormat => write!(f, "Invalid WingPath URI format"),
			Self::InvalidDeviceId => write!(f, "Invalid device ID in WingPath URI"),
			Self::InvalidVolumeId => write!(f, "Invalid volume ID in WingPath URI"),
			Self::InvalidContentId => write!(f, "Invalid content ID in WingPath URI"),
			Self::UnknownScheme => write!(f, "Unknown URI scheme"),
			Self::VolumeNotFound => write!(f, "Cloud volume not found"),
			Self::DeviceNotFound => write!(f, "Device not found by slug"),
			Self::InvalidSidecarPath => write!(f, "Invalid sidecar path format"),
			Self::InvalidSidecarKind => write!(f, "Invalid sidecar kind"),
			Self::InvalidSidecarVariant => write!(f, "Invalid sidecar variant"),
			Self::InvalidSidecarFormat => write!(f, "Invalid sidecar format"),
			Self::MissingExtension => write!(f, "Missing file extension in sidecar path"),
		}
	}
}

impl std::error::Error for WingPathParseError {}

impl fmt::Display for WingPath {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		write!(f, "{}", self.display())
	}
}

/// A batch of WingPaths, useful for operations on multiple files
#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq, Type)]
pub struct WingPathBatch {
	pub paths: Vec<WingPath>,
}

impl WingPathBatch {
	/// Create a new batch
	pub fn new(paths: Vec<WingPath>) -> Self {
		Self { paths }
	}

	/// Filter to only local paths
	pub fn local_only(&self) -> Vec<&Path> {
		self.paths
			.iter()
			.filter_map(|p| p.as_local_path())
			.collect()
	}

	/// Group by device slug
	pub fn by_device(&self) -> std::collections::HashMap<String, Vec<&WingPath>> {
		let mut map = std::collections::HashMap::new();
		for path in &self.paths {
			if let Some(device_slug) = path.device_slug() {
				map.entry(device_slug.to_string())
					.or_insert_with(Vec::new)
					.push(path);
			}
		}
		map
	}

	/// add multiple paths
	pub fn extend(&mut self, paths: Vec<WingPath>) {
		self.paths.extend(paths);
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn current_device_aliases_are_not_cross_device() {
		let current = crate::device::get_current_device_slug();
		let by_placeholder = WingPath::new("local".to_string(), "/a/file.txt");
		let by_slug = WingPath::new(current, "/a/dir");
		let by_id = WingPath::new(crate::device::get_current_device_id().to_string(), "/a/dir");
		let elsewhere = WingPath::new("other-device-is-cross-test".to_string(), "/b");

		assert!(!by_placeholder.is_cross_device(&by_slug));
		assert!(!by_slug.is_cross_device(&by_id));
		assert!(by_placeholder.is_cross_device(&elsewhere));
		assert!(elsewhere.is_cross_device(&by_slug));
		assert!(!elsewhere.is_cross_device(&elsewhere.clone()));
		let legacy = WingPath::Physical {
			device_slug: "unknown-device".to_string(),
			path: "/a/dir".into(),
		};
		assert_eq!(legacy.as_local_path(), Some(Path::new("/a/dir")));
		assert!(WingPath::new("peer-a".to_string(), "/x")
			.is_cross_device(&WingPath::new("peer-b".to_string(), "/x")));
	}

	#[test]
	fn a_device_that_shares_this_slug_goes_by_its_uuid() {
		let other = Uuid::new_v4();
		assert_eq!(WingPath::device_name(other, "studio-pc"), "studio-pc");
		// Any name of this device would do for the collision; `local` needs no global state.
		assert_eq!(WingPath::device_name(other, "local"), other.to_string());
		assert_eq!(WingPath::device_named(&other.to_string()), Some(other));
	}

	#[test]
	fn stored_forms_find_what_from_stored_location_reads() {
		for (uri, folder) in [
			("gdrive://me@x.com/", ""),
			("gdrive://me@x.com/a/b", "a/b"),
			("gdrive://me@x.com/a/b", "/a/b/"),
		] {
			let path = WingPath::cloud(
				crate::volume::backend::CloudServiceType::GoogleDrive,
				"me@x.com".into(),
				folder,
			);
			let forms = path.stored_forms();
			assert!(forms.contains(&uri.to_string()), "{forms:?}");
			for stored in &forms {
				let read = WingPath::from_stored_location("pc", stored);
				assert_eq!(
					read.cloud_path(),
					Some(folder.trim_matches('/')),
					"{stored}"
				);
			}
		}
		assert_eq!(
			WingPath::physical("pc".into(), "/home/u").stored_forms(),
			["/home/u"]
		);
		assert!(WingPath::content(Uuid::nil()).stored_forms().is_empty());
	}

	#[test]
	fn test_wdpath_physical_creation() {
		let device_slug = "test-device-abc123".to_string();
		let path = WingPath::new(device_slug.clone(), "/home/user/file.txt");

		match path {
			WingPath::Physical {
				device_slug: slug,
				path: p,
			} => {
				assert_eq!(slug, device_slug);
				assert_eq!(p, PathBuf::from("/home/user/file.txt"));
			}
			_ => panic!("Expected Physical variant"),
		}
	}

	#[test]
	fn test_wdpath_content_creation() {
		let content_id = Uuid::new_v4();
		let path = WingPath::content(content_id);

		match path {
			WingPath::Content { content_id: cid } => {
				assert_eq!(cid, content_id);
			}
			_ => panic!("Expected Content variant"),
		}
	}

	#[test]
	fn test_wdpath_display() {
		let device_slug = "test-device-abc123".to_string();
		let path = WingPath::new(device_slug.clone(), "/home/user/file.txt");

		let display = path.display();
		assert!(display.contains(&device_slug));
		assert!(display.contains("/home/user/file.txt"));
		assert!(display.starts_with("local://"));
	}

	#[test]
	fn test_wdpath_uri_parsing() {
		// Test content URI
		let content_id = Uuid::new_v4();
		let uri = format!("content://{}", content_id);
		let path = WingPath::from_uri(&uri).unwrap();
		match path {
			WingPath::Content { content_id: cid } => assert_eq!(cid, content_id),
			_ => panic!("Expected Content variant"),
		}

		// Test physical URI
		let device_slug = "test-device-abc123";
		let uri = format!("local://{}/home/user/file.txt", device_slug);
		let path = WingPath::from_uri(&uri).unwrap();
		match path {
			WingPath::Physical {
				device_slug: slug,
				path: p,
			} => {
				assert_eq!(slug, device_slug);
				assert_eq!(p, PathBuf::from("/home/user/file.txt"));
			}
			_ => panic!("Expected Physical variant"),
		}

		// Test cloud URI
		let uri = "s3://my-bucket/photos/vacation.jpg";
		let path = WingPath::from_uri(uri).unwrap();
		match path {
			WingPath::Cloud {
				service,
				identifier,
				path,
			} => {
				assert_eq!(service.scheme(), "s3");
				assert_eq!(identifier, "my-bucket");
				assert_eq!(path, "photos/vacation.jpg");
			}
			_ => panic!("Expected Cloud variant"),
		}

		// Test local path without scheme
		let path = WingPath::from_uri("/local/path").unwrap();
		assert!(path.is_local());
	}

	#[test]
	fn test_wdpath_sidecar_creation() {
		let content_id = Uuid::new_v4();
		let path = WingPath::sidecar(
			content_id,
			SidecarKind::Thumb,
			"grid@2x",
			SidecarFormat::Webp,
		);

		match path {
			WingPath::Sidecar {
				content_id: cid,
				kind,
				variant,
				format,
			} => {
				assert_eq!(cid, content_id);
				assert_eq!(kind, SidecarKind::Thumb);
				assert_eq!(variant.as_str(), "grid@2x");
				assert_eq!(format, SidecarFormat::Webp);
			}
			_ => panic!("Expected Sidecar variant"),
		}
	}

	#[test]
	fn test_wdpath_sidecar_display() {
		let content_id = Uuid::parse_str("550e8400-e29b-41d4-a716-446655440000").unwrap();
		let path = WingPath::sidecar(
			content_id,
			SidecarKind::Thumb,
			"grid@2x",
			SidecarFormat::Webp,
		);

		let display = path.display();
		assert_eq!(
			display,
			"sidecar://550e8400-e29b-41d4-a716-446655440000/thumbs/grid@2x.webp"
		);
	}

	#[test]
	fn test_wdpath_sidecar_uri_parsing() {
		let uri = "sidecar://550e8400-e29b-41d4-a716-446655440000/thumbs/grid@2x.webp";
		let path = WingPath::from_uri(uri).unwrap();

		match path {
			WingPath::Sidecar {
				content_id,
				kind,
				variant,
				format,
			} => {
				assert_eq!(
					content_id,
					Uuid::parse_str("550e8400-e29b-41d4-a716-446655440000").unwrap()
				);
				assert_eq!(kind, SidecarKind::Thumb);
				assert_eq!(variant.as_str(), "grid@2x");
				assert_eq!(format, SidecarFormat::Webp);
			}
			_ => panic!("Expected Sidecar variant"),
		}

		// Test other sidecar kinds
		let uri =
			"sidecar://550e8400-e29b-41d4-a716-446655440000/embeddings/all-MiniLM-L6-v2.msgpack";
		let path = WingPath::from_uri(uri).unwrap();
		match path {
			WingPath::Sidecar { kind, format, .. } => {
				assert_eq!(kind, SidecarKind::Embeddings);
				assert_eq!(format, SidecarFormat::MessagePack);
			}
			_ => panic!("Expected Sidecar variant"),
		}

		// Test OCR
		let uri = "sidecar://550e8400-e29b-41d4-a716-446655440000/ocr/default.json";
		let path = WingPath::from_uri(uri).unwrap();
		match path {
			WingPath::Sidecar { kind, .. } => {
				assert_eq!(kind, SidecarKind::Ocr);
			}
			_ => panic!("Expected Sidecar variant"),
		}
	}

	#[test]
	fn test_wdpath_sidecar_is_sidecar() {
		let content_id = Uuid::new_v4();
		let path = WingPath::sidecar(
			content_id,
			SidecarKind::Thumb,
			"grid@2x",
			SidecarFormat::Webp,
		);

		assert!(path.is_sidecar());
		assert!(!path.is_physical());
		assert!(!path.is_cloud());
		assert!(!path.is_content());
	}
}

#[cfg(test)]
mod join_entry_path_tests {
	#[test]
	fn stored_location_paths_keep_cloud_roots() {
		use super::WingPath;

		assert_eq!(
			WingPath::from_stored_location("pc", "gdrive://me@x.com/"),
			WingPath::Cloud {
				service: crate::volume::backend::CloudServiceType::GoogleDrive,
				identifier: "me@x.com".into(),
				path: String::new(),
			}
		);
		assert_eq!(
			WingPath::from_stored_location("pc", "s3://bucket/a/b"),
			WingPath::Cloud {
				service: crate::volume::backend::CloudServiceType::S3,
				identifier: "bucket".into(),
				path: "a/b".into(),
			}
		);
		assert_eq!(
			WingPath::from_stored_location("pc", "/home/u"),
			WingPath::Physical {
				device_slug: "pc".into(),
				path: "/home/u".into(),
			}
		);
	}

	use super::join_entry_path;

	#[test]
	fn keeps_the_separator_of_the_stored_path() {
		assert_eq!(join_entry_path("/home/me", "a.txt"), "/home/me/a.txt");
		assert_eq!(join_entry_path("/", "a.txt"), "/a.txt");
		assert_eq!(
			join_entry_path(r"C:\Users\me", "a.txt"),
			r"C:\Users\me\a.txt"
		);
		assert_eq!(join_entry_path("C:\\", "a.txt"), r"C:\a.txt");
		assert_eq!(
			join_entry_path("bucket/photos", "a.txt"),
			"bucket/photos/a.txt"
		);
	}

	#[test]
	fn a_backslash_in_a_unix_folder_name_stays_a_character() {
		assert_eq!(
			join_entry_path(r"/home/me/odd\name", "a.txt"),
			r"/home/me/odd\name/a.txt"
		);
	}

	#[test]
	fn parse_errors_cover_display_and_error_trait() {
		use super::{PathResolutionError, WingPathParseError};
		let err = WingPathParseError::InvalidFormat;
		let _ = &err as &dyn std::error::Error;
		assert_eq!(err.to_string(), "Invalid WingPath URI format");
		let res = PathResolutionError::NoActiveLibrary;
		assert_eq!(res.to_string(), "No active library");
		let db: PathResolutionError = sea_orm::DbErr::Custom("x".into()).into();
		let db_text = db.to_string();
		assert!(db_text.starts_with("Database error:"));
		assert!(db_text.contains('x'));
	}

	#[test]
	fn wingpath_batch_default_and_local_only() {
		use super::{WingPath, WingPathBatch};
		let batch = WingPathBatch::default();
		assert!(batch.paths.is_empty());
		assert!(batch.local_only().is_empty());
		assert!(batch.by_device().is_empty());
		let batch = WingPathBatch::new(vec![WingPath::content(uuid::Uuid::nil())]);
		assert!(batch.local_only().is_empty());
	}

	#[test]
	#[should_panic(expected = "Cannot join paths to content addresses")]
	fn join_panics_for_content() {
		use super::WingPath;
		let _ = WingPath::content(uuid::Uuid::nil()).join("x");
	}

	#[test]
	#[should_panic(expected = "Cannot join paths to sidecar addresses")]
	fn join_panics_for_sidecar() {
		use super::WingPath;
		let id = uuid::Uuid::nil();
		let path =
			WingPath::from_uri("sidecar://00000000-0000-0000-0000-000000000000/ocr/default.json")
				.unwrap();
		let _ = path.join("x");
		let _ = id;
	}
}
