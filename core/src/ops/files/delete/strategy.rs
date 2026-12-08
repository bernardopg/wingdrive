//! Delete strategy implementations for different deletion scenarios
//!
//! This module implements 2 distinct delete strategies:
//! 1. **LocalDeleteStrategy** - Local file deletion (trash, permanent, secure)
//! 2. **RemoteDeleteStrategy** - Cross-device deletion via network

use crate::{domain::addressing::WingPath, infra::job::prelude::*};
use anyhow::Result;
use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use tokio::fs;
use uuid::Uuid;

use super::job::DeleteMode;

/// Result of a delete operation for a single path
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeleteResult {
	pub path: WingPath,
	pub success: bool,
	pub bytes_freed: u64,
	pub error: Option<String>,
}

/// Strategy for executing delete operations
#[async_trait]
pub trait DeleteStrategy: Send + Sync {
	/// Execute deletion of paths
	async fn execute(
		&self,
		ctx: &JobContext<'_>,
		paths: &[WingPath],
		mode: DeleteMode,
	) -> Result<Vec<DeleteResult>>;
}

/// Local deletion strategy for same-device operations
pub struct LocalDeleteStrategy;

fn ensure_secure_overwrite_supported(
	detector: &super::cow::CowFilesystemDetector,
	path: &Path,
) -> Result<(), std::io::Error> {
	match detector.is_cow_filesystem(path) {
		Some(false) => Ok(()),
		Some(true) => {
			tracing::warn!(
				path = %path.display(),
				"Refusing secure delete on a copy-on-write filesystem"
			);
			Err(std::io::Error::new(
				std::io::ErrorKind::Unsupported,
				"secure delete is ineffective and can exhaust space on copy-on-write filesystems; use permanent delete instead",
			))
		}
		None => {
			tracing::warn!(
				path = %path.display(),
				"Refusing secure delete on an unclassified filesystem"
			);
			Err(std::io::Error::new(
				std::io::ErrorKind::Unsupported,
				"secure delete requires a filesystem with verified overwrite-in-place behavior; use permanent delete instead",
			))
		}
	}
}

#[async_trait]
impl DeleteStrategy for LocalDeleteStrategy {
	async fn execute(
		&self,
		ctx: &JobContext<'_>,
		paths: &[WingPath],
		mode: DeleteMode,
	) -> Result<Vec<DeleteResult>> {
		let mut results = Vec::new();

		for path in paths {
			let result = match path {
				// Local physical path - use direct filesystem (fast path)
				_ if path.is_local() => {
					let local_path = path
						.as_local_path()
						.ok_or_else(|| anyhow::anyhow!("Path is not local"))?;

					let size = self.get_path_size(local_path).await.unwrap_or(0);

					let deletion_result = match mode {
						#[cfg(target_os = "android")]
						DeleteMode::Trash => {
							crate::ops::trash::put_android(
								ctx.library().core_context().data_dir.clone(),
								local_path.to_path_buf(),
							)
							.await
						}
						#[cfg(not(target_os = "android"))]
						DeleteMode::Trash => self.move_to_trash(local_path).await,
						DeleteMode::Permanent => self.permanent_delete(local_path).await,
						DeleteMode::Secure => self.secure_delete(local_path).await,
					};

					DeleteResult {
						path: path.clone(),
						success: deletion_result.is_ok(),
						bytes_freed: if deletion_result.is_ok() { size } else { 0 },
						error: deletion_result.err().map(|e| e.to_string()),
					}
				}

				// Cloud path - use VolumeBackend
				_ if path.is_cloud() => self.delete_cloud_path(ctx, path, mode.clone()).await,

				// Remote physical or content paths not supported
				_ => DeleteResult {
					path: path.clone(),
					success: false,
					bytes_freed: 0,
					error: Some("Path is remote or unsupported".to_string()),
				},
			};

			results.push(result);
		}

		Ok(results)
	}
}

impl LocalDeleteStrategy {
	/// Delete a cloud path using VolumeBackend
	async fn delete_cloud_path(
		&self,
		ctx: &JobContext<'_>,
		path: &WingPath,
		mode: DeleteMode,
	) -> DeleteResult {
		// Overwriting blocks on a remote service proves nothing about its replicas.
		if matches!(mode, DeleteMode::Secure) {
			return DeleteResult {
				path: path.clone(),
				success: false,
				bytes_freed: 0,
				error: Some("Secure deletion is not possible on cloud storage".to_string()),
			};
		}

		// Get volume manager
		let volume_manager = match ctx.volume_manager() {
			Some(vm) => vm,
			None => {
				return DeleteResult {
					path: path.clone(),
					success: false,
					bytes_freed: 0,
					error: Some("Volume manager not available".to_string()),
				}
			}
		};

		// Extract cloud path components
		let (service, identifier, cloud_path) = match path.as_cloud() {
			Some((s, i, p)) => (s, i, p),
			None => {
				return DeleteResult {
					path: path.clone(),
					success: false,
					bytes_freed: 0,
					error: Some("Path is not a cloud path".to_string()),
				}
			}
		};

		// Get the volume by service and identifier
		let volume = match volume_manager.find_cloud_volume(service, identifier).await {
			Some(v) => v,
			None => {
				return DeleteResult {
					path: path.clone(),
					success: false,
					bytes_freed: 0,
					error: Some(format!(
						"Cloud volume not found: {} ({})",
						service.scheme(),
						identifier
					)),
				}
			}
		};

		// Get backend
		let backend = match volume.backend.as_ref() {
			Some(b) => b,
			None => {
				return DeleteResult {
					path: path.clone(),
					success: false,
					bytes_freed: 0,
					error: Some("Volume backend not available".to_string()),
				}
			}
		};

		// Get size before deletion (optional, for metrics)
		let size = match backend.metadata(Path::new(cloud_path)).await {
			Ok(metadata) => metadata.size,
			Err(_) => 0, // If we can't get metadata, proceed anyway
		};

		// Trash goes to the service's own trash when it has one, so the item can
		// be restored there; services without a trash refuse instead of deleting.
		let deletion = match mode {
			DeleteMode::Trash => match backend.trash(Path::new(cloud_path)).await {
				Err(crate::volume::error::VolumeError::Unsupported(_)) => {
					Err(crate::volume::error::VolumeError::Unsupported(
						"this cloud service has no trash; delete permanently instead".to_string(),
					))
				}
				other => other,
			},
			_ => backend.delete(Path::new(cloud_path)).await,
		};
		match deletion {
			Ok(_) => DeleteResult {
				path: path.clone(),
				success: true,
				bytes_freed: size,
				error: None,
			},
			Err(e) => DeleteResult {
				path: path.clone(),
				success: false,
				bytes_freed: 0,
				error: Some(format!("Cloud deletion failed: {}", e)),
			},
		}
	}

	/// Get size of a path (file or directory) using iterative approach
	async fn get_path_size(&self, path: &Path) -> Result<u64, std::io::Error> {
		let mut total = 0u64;
		let mut stack = vec![path.to_path_buf()];

		while let Some(current_path) = stack.pop() {
			// A link frees only itself, not the data it points to.
			let metadata = fs::symlink_metadata(&current_path).await?;

			if metadata.is_file() {
				total += metadata.len();
			} else if metadata.is_dir() {
				let mut dir = fs::read_dir(&current_path).await?;
				while let Some(entry) = dir.next_entry().await? {
					stack.push(entry.path());
				}
			}
		}

		Ok(total)
	}

	/// Move file to the system trash/recycle bin.
	///
	/// Uses the `trash` crate for native platform support:
	/// - Windows: SHFileOperation → Recycle Bin
	/// - macOS: NSFileManager → Trash (see `ops::trash::move_to_system_trash`)
	/// - Linux: XDG trash spec
	#[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
	pub async fn move_to_trash(&self, path: &Path) -> Result<(), std::io::Error> {
		let path = path.to_path_buf();
		tokio::task::spawn_blocking(move || {
			crate::ops::trash::move_to_system_trash(&path).map_err(|e| {
				std::io::Error::new(
					std::io::ErrorKind::Other,
					format!("Failed to move to trash: {}", e),
				)
			})
		})
		.await
		.map_err(|e| std::io::Error::new(std::io::ErrorKind::Other, e.to_string()))??;

		Ok(())
	}

	#[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
	pub async fn move_to_trash(&self, _path: &Path) -> Result<(), std::io::Error> {
		Err(std::io::Error::new(
			std::io::ErrorKind::Unsupported,
			"move to trash is not supported on this platform",
		))
	}

	/// Permanently delete file or directory
	pub async fn permanent_delete(&self, path: &Path) -> Result<(), std::io::Error> {
		// Read the link itself so a dangling link can be deleted too.
		let metadata = fs::symlink_metadata(path).await?;

		if metadata.is_file() || metadata.file_type().is_symlink() {
			fs::remove_file(path).await?;
		} else if metadata.is_dir() {
			fs::remove_dir_all(path).await?;
		}

		Ok(())
	}

	/// Securely deletes a path when its filesystem supports in-place overwrites.
	///
	/// Copy-on-write filesystems return `Unsupported` because overwrite passes allocate
	/// new extents without erasing the original data and can exhaust filesystem space.
	pub async fn secure_delete(&self, path: &Path) -> Result<(), std::io::Error> {
		let detector = super::cow::CowFilesystemDetector::new();
		ensure_secure_overwrite_supported(&detector, path)?;

		let metadata = fs::symlink_metadata(path).await?;

		if metadata.file_type().is_symlink() {
			fs::remove_file(path).await?;
		} else if metadata.is_file() {
			self.secure_overwrite_file(path, metadata.len()).await?;
			fs::remove_file(path).await?;
		} else if metadata.is_dir() {
			let files = self.collect_secure_delete_files(path, &detector).await?;
			for (file, size) in files {
				self.secure_overwrite_file(&file, size).await?;
				fs::remove_file(file).await?;
			}
			fs::remove_dir_all(path).await?;
		}

		Ok(())
	}

	/// Securely overwrite a file with random data
	async fn secure_overwrite_file(&self, path: &Path, size: u64) -> Result<(), std::io::Error> {
		use rand::Rng;
		use tokio::io::{AsyncSeekExt, AsyncWriteExt};

		let mut file = fs::OpenOptions::new()
			.write(true)
			.truncate(false)
			.open(path)
			.await?;

		// Overwrite with random data (3 passes)
		for _ in 0..3 {
			file.seek(std::io::SeekFrom::Start(0)).await?;

			let mut remaining = size;

			while remaining > 0 {
				let chunk_size = std::cmp::min(remaining, 64 * 1024) as usize;

				let buffer = {
					let mut rng = rand::rng();
					let mut buf = vec![0u8; chunk_size];
					rng.fill_bytes(&mut buf);
					buf
				};

				file.write_all(&buffer).await?;
				remaining -= chunk_size as u64;
			}

			file.flush().await?;
			file.sync_all().await?;
		}

		Ok(())
	}

	/// Collects regular files without following symlinks or crossing into CoW mounts.
	async fn collect_secure_delete_files(
		&self,
		path: &Path,
		detector: &super::cow::CowFilesystemDetector,
	) -> Result<Vec<(PathBuf, u64)>, std::io::Error> {
		let mut stack = vec![path.to_path_buf()];
		let mut files = Vec::new();

		while let Some(current_path) = stack.pop() {
			ensure_secure_overwrite_supported(detector, &current_path)?;
			let mut dir = fs::read_dir(&current_path).await?;

			while let Some(entry) = dir.next_entry().await? {
				let entry_path = entry.path();
				let file_type = entry.file_type().await?;

				if file_type.is_symlink() {
					continue;
				}
				if file_type.is_dir() {
					stack.push(entry_path);
					continue;
				}
				if file_type.is_file() {
					ensure_secure_overwrite_supported(detector, &entry_path)?;
					files.push((entry_path, entry.metadata().await?.len()));
				}
			}
		}

		Ok(files)
	}
}

/// Remote deletion strategy for cross-device operations
pub struct RemoteDeleteStrategy;

#[async_trait]
impl DeleteStrategy for RemoteDeleteStrategy {
	async fn execute(
		&self,
		ctx: &JobContext<'_>,
		paths: &[WingPath],
		mode: DeleteMode,
	) -> Result<Vec<DeleteResult>> {
		// A selection can mix paths on this device with paths on others; the router
		// sends all of it here, so the paths on this device are deleted directly.
		let (here, remote): (Vec<WingPath>, Vec<WingPath>) = paths
			.iter()
			.cloned()
			.partition(|path| path.is_local() || path.is_cloud());
		let mut all_results = if here.is_empty() {
			Vec::new()
		} else {
			LocalDeleteStrategy
				.execute(ctx, &here, mode.clone())
				.await?
		};

		// Group the other paths by the device their slug names. A slug the library
		// does not know is reported as a failure instead of being dropped.
		let mut by_device: HashMap<Uuid, Vec<WingPath>> = HashMap::new();
		for path in remote {
			let slug = path.device_slug().unwrap_or("unknown").to_owned();
			match ctx.library().resolve_device_slug(&slug) {
				Some(device_id) => by_device.entry(device_id).or_default().push(path),
				None => all_results.push(DeleteResult {
					path,
					success: false,
					bytes_freed: 0,
					error: Some(format!("Device {slug} is not part of this library")),
				}),
			}
		}

		// Send delete request to each device
		for (device_id, device_paths) in by_device {
			let results = self
				.delete_on_device(ctx, device_id, &device_paths, mode.clone())
				.await?;
			all_results.extend(results);
		}

		Ok(all_results)
	}
}

impl RemoteDeleteStrategy {
	async fn delete_on_device(
		&self,
		ctx: &JobContext<'_>,
		device_id: Uuid,
		paths: &[WingPath],
		mode: DeleteMode,
	) -> Result<Vec<DeleteResult>> {
		let networking = ctx
			.networking_service()
			.ok_or_else(|| anyhow::anyhow!("Networking service not available"))?;

		let request_id = Uuid::new_v4();

		// Create delete request
		let request = FileDeleteMessage::Request {
			paths: paths
				.iter()
				.map(|path| path.addressed_to(device_id))
				.collect(),
			mode,
			request_id,
		};

		// Serialize request
		let request_data = rmp_serde::to_vec(&request)?;

		ctx.log(format!(
			"Sending delete request to device {} for {} paths",
			device_id,
			paths.len()
		));

		// Send request via networking service
		let networking_guard = &*networking;
		networking_guard
			.send_message(device_id, "file_delete", request_data)
			.await?;

		// TODO: Implement proper request/response pattern
		// For now, return optimistic results
		// In production, we need to wait for response from remote device
		let results = paths
			.iter()
			.map(|path| DeleteResult {
				path: path.clone(),
				success: true,
				bytes_freed: 0,
				error: None,
			})
			.collect();

		ctx.log(format!(
			"Delete request sent to device {}, {} paths",
			device_id,
			paths.len()
		));

		Ok(results)
	}
}

/// Network protocol message for remote deletion
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum FileDeleteMessage {
	Request {
		paths: Vec<WingPath>,
		mode: DeleteMode,
		request_id: Uuid,
	},
	Response {
		request_id: Uuid,
		results: Vec<DeleteResult>,
	},
}
