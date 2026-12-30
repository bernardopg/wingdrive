//! # Copy Strategy Implementations
//!
//! `core::ops::files::copy::strategy` provides 4 specialized copy strategies, each optimized
//! for specific scenarios. The router selects strategies based on user preferences and system
//! topology to maximize performance while respecting user intent.
//!
//! ## Why Multiple Strategies?
//!
//! A single copy implementation can't optimize for all scenarios. Same-volume moves are instant
//! (metadata update only). CoW filesystems can clone files without copying data. Cross-volume
//! copies need progress tracking and cancellation. Network transfers require encryption and
//! fault tolerance.
//!
//! ## Strategy Selection
//!
//! 1. **`LocalMoveStrategy`** - Atomic filesystem rename (same volume, microseconds)
//! 2. **`FastCopyStrategy`** - CoW-optimized copy (APFS clones, Btrfs reflinks)
//! 3. **`LocalStreamCopyStrategy`** - Chunked streaming with progress (cross-volume)
//! 4. **`RemoteTransferStrategy`** - Encrypted network transfer (cross-device)
//!
//! The router picks RemoteTransferStrategy for cross-device transfers, LocalMoveStrategy for
//! same-volume moves, and FastCopyStrategy for same-volume copies in Atomic mode. Streaming
//! mode or cross-volume operations use LocalStreamCopyStrategy for progress tracking.
//!
//! ## Example
//! ```rust,no_run
//! use wingdrive_core::ops::files::copy::strategy::{CopyStrategy, LocalMoveStrategy};
//! use wingdrive_core::domain::addressing::WingPath;
//!
//! let strategy = LocalMoveStrategy;
//! let bytes_moved = strategy
//!     .execute(&ctx, &source_path, &dest_path, &request)
//!     .await?;
//! ```

use crate::{
	domain::addressing::WingPath,
	infra::job::prelude::*,
	ops::files::copy::job::CopyPhase,
	service::network::{
		core::FILE_TRANSFER_ALPN,
		protocol::{
			file_transfer::TransferState,
			folder_tree::{inside, portable, FolderTree},
			frame,
		},
	},
	volume::VolumeManager,
};
use anyhow::Result;
use async_trait::async_trait;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use tokio::fs;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::Mutex;
use tracing::{debug, error, info};

use super::{
	landing::{may_be_one_name, Landing},
	peer::Receiver,
};

/// Progress callback for strategy implementations to report granular progress
/// Parameters: bytes_copied_for_current_file, total_bytes_for_current_file
pub type ProgressCallback<'a> = Box<dyn Fn(u64, u64) + Send + Sync + 'a>;

/// What a strategy gets for one item, besides its two paths.
pub struct CopyRequest<'r, 'a> {
	pub verify_checksum: bool,
	pub progress: Option<&'r ProgressCallback<'a>>,
	/// Takes the number of files in the item, when it is known better than before the copy.
	pub files_found: Option<&'r (dyn Fn(usize) + Send + Sync)>,
	/// Where the files of a folder go on this device
	pub(super) landing: &'r Mutex<Landing>,
	/// The device that the item goes to, when it is another one
	pub(super) receiver: Option<&'r Receiver>,
}

/// Strategy pattern for file copy operations with different performance characteristics.
///
/// Each implementation optimizes for specific scenarios (same-volume moves, CoW filesystems,
/// cross-device transfers). The trait abstracts these differences so callers don't need to
/// know which strategy is running - they all provide the same interface with progress callbacks
/// and checksum verification.
#[async_trait]
pub trait CopyStrategy: Send + Sync {
	/// Executes the copy strategy for a single source path
	async fn execute<'a>(
		&self,
		ctx: &JobContext<'a>,
		source: &WingPath,
		destination: &WingPath,
		request: &CopyRequest<'_, 'a>,
	) -> Result<u64>;
}

/// Strategy for an atomic move on the same volume
pub struct LocalMoveStrategy;

#[async_trait]
impl CopyStrategy for LocalMoveStrategy {
	async fn execute<'a>(
		&self,
		ctx: &JobContext<'a>,
		source: &WingPath,
		destination: &WingPath,
		request: &CopyRequest<'_, 'a>,
	) -> Result<u64> {
		let source_path = source
			.as_local_path()
			.ok_or_else(|| anyhow::anyhow!("Source path is not local"))?;
		let dest_path = destination
			.as_local_path()
			.ok_or_else(|| anyhow::anyhow!("Destination path is not local"))?;

		// Read size before rename since source path becomes invalid after move.
		// The link itself is what moves, so a dangling one is fine.
		let metadata = selection_metadata(source_path).await?;
		let size = if metadata.is_dir() {
			get_path_size(source_path).await?
		} else {
			metadata.len()
		};

		// Send initial progress event so UI shows 0% before the instant rename.
		if let Some(callback) = request.progress {
			callback(0, size);
		}

		if let Some(parent) = dest_path.parent() {
			fs::create_dir_all(parent).await?;
		}

		match rename_item(source_path, dest_path).await {
			Err(error) if error.kind() == std::io::ErrorKind::CrossesDevices => {
				// The volume manager takes a disk that it does not know for the volume above it.
				// The job deletes the source of a move that copied.
				ctx.log(format!(
					"{} is on another filesystem, copying",
					dest_path.display()
				));
				return LocalStreamCopyStrategy
					.execute(ctx, source, destination, request)
					.await;
			}
			renamed => renamed?,
		}

		if let Some(callback) = request.progress {
			callback(size, u64::MAX);
		}

		ctx.log(format!(
			"Atomic move: {} -> {}",
			source_path.display(),
			dest_path.display()
		));

		Ok(size)
	}
}

/// Strategy for streaming a copy between different local volumes
pub struct LocalStreamCopyStrategy;

#[async_trait]
impl CopyStrategy for LocalStreamCopyStrategy {
	async fn execute<'a>(
		&self,
		ctx: &JobContext<'a>,
		source: &WingPath,
		destination: &WingPath,
		request: &CopyRequest<'_, 'a>,
	) -> Result<u64> {
		let source_path = source
			.as_local_path()
			.ok_or_else(|| anyhow::anyhow!("Source path is not local"))?;
		let dest_path = destination
			.as_local_path()
			.ok_or_else(|| anyhow::anyhow!("Destination path is not local"))?;

		// Query volume characteristics for optimal buffer sizing (SSD vs HDD, USB speeds, etc).
		let (source_vol, dest_vol) = if let Some(volume_manager) = ctx.volume_manager() {
			let source_vol = volume_manager.volume_for_path(source_path).await;
			let dest_vol = volume_manager.volume_for_path(dest_path).await;
			(source_vol, dest_vol)
		} else {
			(None, None)
		};

		let volume_info = match (&source_vol, &dest_vol) {
			(Some(s), Some(d)) => Some((s, d)),
			_ => None,
		};

		let bytes_copied =
			copy_file_streaming(source_path, dest_path, volume_info, ctx, request).await?;

		ctx.log(format!(
			"Streaming copy: {} -> {} ({} bytes)",
			source_path.display(),
			dest_path.display(),
			bytes_copied
		));

		Ok(bytes_copied)
	}
}

/// Fast copy strategy leveraging CoW filesystem optimizations.
///
/// Uses std::fs::copy which automatically invokes APFS clones, Btrfs reflinks, ZFS clones,
/// and ReFS block clones when available. On traditional filesystems, falls back to standard
/// copy. Directory copies delegate to streaming strategy since std::fs::copy only handles files.
pub struct FastCopyStrategy;

#[async_trait]
impl CopyStrategy for FastCopyStrategy {
	async fn execute<'a>(
		&self,
		ctx: &JobContext<'a>,
		source: &WingPath,
		destination: &WingPath,
		request: &CopyRequest<'_, 'a>,
	) -> Result<u64> {
		let source_path = source
			.as_local_path()
			.ok_or_else(|| anyhow::anyhow!("Source path is not local"))?;
		let dest_path = destination
			.as_local_path()
			.ok_or_else(|| anyhow::anyhow!("Destination path is not local"))?;

		if let Some(size) = copy_selected_link(source_path, dest_path).await? {
			if let Some(callback) = request.progress {
				callback(size, u64::MAX);
			}
			return Ok(size);
		}

		let metadata = fs::metadata(source_path).await?;
		if metadata.is_dir() {
			// std::fs::copy only handles files; delegate recursive copies to streaming strategy.
			ctx.log(format!(
				"FastCopyStrategy delegating directory to LocalStreamCopyStrategy: {}",
				source_path.display()
			));
			return LocalStreamCopyStrategy
				.execute(ctx, source, destination, request)
				.await;
		}

		if let Some(parent) = dest_path.parent() {
			fs::create_dir_all(parent).await?;
		}

		// Copy under a temporary name: `std::fs::copy` truncates its target first,
		// so a copy that failed half-way destroyed the file it was replacing.
		let partial = partial_path(dest_path);
		let copied = tokio::task::spawn_blocking({
			let source_path = source_path.to_path_buf();
			let partial = partial.clone();
			move || -> Result<u64, std::io::Error> { std::fs::copy(&source_path, &partial) }
		})
		.await?;
		let bytes_copied = match copied {
			Ok(bytes) => bytes,
			Err(error) => {
				let _ = fs::remove_file(&partial).await;
				return Err(error.into());
			}
		};
		let published =
			publish_fast_copy(source_path, &partial, dest_path, request.verify_checksum).await;
		if let Err(error) = published {
			let _ = fs::remove_file(&partial).await;
			return Err(error);
		}

		// Signal file completion to aggregator
		if let Some(callback) = request.progress {
			callback(bytes_copied, u64::MAX);
		}

		ctx.log(format!(
			"Fast copy: {} -> {} ({} bytes)",
			source_path.display(),
			dest_path.display(),
			bytes_copied
		));

		Ok(bytes_copied)
	}
}

/// Strategy for transferring a file to/from another device
pub struct RemoteTransferStrategy;

impl RemoteTransferStrategy {
	/// Detect the transfer direction based on source and destination paths.
	/// Returns Push if source is local and destination is remote.
	/// Returns Pull if source is remote and destination is local.
	fn detect_direction(
		source: &WingPath,
		destination: &WingPath,
	) -> crate::service::network::protocol::TransferDirection {
		use crate::service::network::protocol::TransferDirection;

		let source_is_local = source.is_local();
		let dest_is_local = destination.is_local();

		match (source_is_local, dest_is_local) {
			(true, false) => TransferDirection::Push,
			(false, true) => TransferDirection::Pull,
			(true, true) => {
				// Both local - this shouldn't use RemoteTransferStrategy
				// Default to Push to match existing behavior
				debug!("Both source and destination are local - defaulting to Push");
				TransferDirection::Push
			}
			(false, false) => {
				// Both remote - not supported yet (would require relay)
				// Default to Push for now
				debug!("Both source and destination are remote - defaulting to Push");
				TransferDirection::Push
			}
		}
	}

	/// Execute a PUSH operation (local -> remote)
	async fn execute_push<'a>(
		&self,
		ctx: &JobContext<'a>,
		source: &WingPath,
		destination: &WingPath,
		request: &CopyRequest<'_, 'a>,
	) -> Result<u64> {
		let dest_device_slug = destination.device_slug().ok_or_else(|| {
			anyhow::anyhow!("Destination must have a device slug for cross-device transfer")
		})?;

		let library = ctx.library();
		let dest_device_id = library
			.resolve_device_slug(dest_device_slug)
			.ok_or_else(|| anyhow::anyhow!(
				"Could not resolve destination device slug '{}' to UUID in library {}. Device may not be registered in this library.",
				dest_device_slug,
				library.id()
			))?;

		debug!(
			"RemoteTransferStrategy PUSH: {} -> device:{} ({})",
			source, dest_device_slug, dest_device_id
		);

		let local_path = source
			.as_local_path()
			.ok_or_else(|| anyhow::anyhow!("Source must be local path for PUSH operation"))?;
		let destination_path = destination
			.path()
			.map(|p| p.to_string_lossy().to_string())
			.unwrap_or_default();
		let receiver = request
			.receiver
			.ok_or_else(|| anyhow::anyhow!("The other device was not asked for a place"))?;
		if local_path.is_dir() {
			return push_folder_to_device(
				ctx,
				local_path,
				dest_device_id,
				&destination_path,
				receiver,
				request,
			)
			.await;
		}
		push_to_receiver(
			ctx,
			local_path,
			dest_device_id,
			destination_path,
			receiver,
			request.progress,
		)
		.await
	}

	/// Execute a PULL operation (remote -> local)
	async fn execute_pull<'a>(
		&self,
		ctx: &JobContext<'a>,
		source: &WingPath,
		destination: &WingPath,
		request: &CopyRequest<'_, 'a>,
	) -> Result<u64> {
		let pull = |source, destination, place| {
			self.pull_item(
				ctx,
				source,
				destination,
				request.verify_checksum,
				place,
				request.progress,
			)
		};
		let place = PullPlace::At {
			replace: !request.verify_checksum,
		};
		let (folders, files, left_out) =
			match pull(source.clone(), destination.clone(), place).await? {
				Pulled::File(bytes) => return Ok(bytes),
				Pulled::Folder {
					folders,
					files,
					left_out,
				} => (folders, files, left_out),
			};
		if let Some(found) = request.files_found {
			found(files.len());
		}

		let root = destination
			.as_local_path()
			.ok_or_else(|| anyhow::anyhow!("Destination must be local path for PULL operation"))?;
		let below = |name: &str| {
			inside(root, name)
				.ok_or_else(|| anyhow::anyhow!("The other device sent an unsafe path: {name}"))
		};
		// For a resumed job: the folder it finds is its own.
		if let Some(source) = source.path() {
			ctx.save_state(&directory_marker(source, root)).await?;
		}
		if let Some(parent) = root.parent() {
			fs::create_dir_all(parent).await?;
		}
		{
			let mut landing = request.landing.lock().await;
			landing.open(root).await?;
			for folder in &folders {
				landing.folder(&below(folder)?).await?;
			}
		}
		let mut total = 0;
		for file in &files {
			ctx.check_interrupt().await.map_err(|_| interrupted())?;
			let target = WingPath::local(below(file)?);
			// The conflict policy was applied to the folder. One that is merged into
			// takes the new files, and a resumed job finds its own.
			let place = PullPlace::In(request.landing);
			match pull(source.join(file), target, place).await {
				Ok(Pulled::File(bytes)) => total += bytes,
				Ok(Pulled::Folder { .. }) => anyhow::bail!("{file} became a folder"),
				Err(e) => return Err(in_folder(file, e)),
			}
		}
		if left_out > 0 {
			ctx.add_non_critical_error(not_sent(left_out, root));
		}
		Ok(total)
	}

	/// Asks a device for one path, and writes it here when it is a file.
	async fn pull_item<'a>(
		&self,
		ctx: &JobContext<'a>,
		source: WingPath,
		destination: WingPath,
		verify_checksum: bool,
		place: PullPlace<'_>,
		progress_callback: Option<&ProgressCallback<'a>>,
	) -> Result<Pulled> {
		let (source_device_slug, source_path) = source
			.as_physical()
			.ok_or_else(|| anyhow::anyhow!("Source must be a physical path for PULL operation"))?;

		let local_dest_path = destination
			.as_local_path()
			.ok_or_else(|| anyhow::anyhow!("Destination must be local path for PULL operation"))?;

		let library = ctx.library();
		let source_device_id = library
			.resolve_device_slug(source_device_slug)
			.ok_or_else(|| anyhow::anyhow!(
				"Could not resolve source device slug '{}' to UUID in library {}. Device may not be registered in this library.",
				source_device_slug,
				library.id()
			))?;

		debug!(
			"RemoteTransferStrategy PULL: device:{} ({}) -> {}",
			source_device_slug,
			source_device_id,
			local_dest_path.display()
		);

		info!(
			"Initiating PULL transfer: device:{}:{} -> {}",
			source_device_slug,
			source_path.display(),
			local_dest_path.display()
		);

		ctx.log(format!(
			"Initiating PULL transfer: device:{}:{} -> {}",
			source_device_slug,
			source_path.display(),
			local_dest_path.display()
		));

		let networking = ctx
			.networking_service()
			.ok_or_else(|| anyhow::anyhow!("Networking service not available"))?;

		let networking_guard = &*networking;

		// Resolve device slug to node_id for network routing
		let device_registry = networking_guard.device_registry();
		let registry = device_registry.read().await;
		let node_id = registry
			.get_node_by_device(source_device_id)
			.ok_or_else(|| {
				anyhow::anyhow!(
					"Could not find node_id for device {} (slug: {}). Device may be offline.",
					source_device_id,
					source_device_slug
				)
			})?;
		drop(registry);

		ctx.log(format!(
			"Opening PULL connection to node {} (device {})",
			node_id, source_device_id
		));

		// Connect to remote device
		let connection =
			unless_interrupted(ctx, networking_guard.dial(node_id, FILE_TRANSFER_ALPN))
				.await?
				.map_err(|e| anyhow::anyhow!("Failed to connect to device: {}", e))?;

		let (mut send_stream, mut recv_stream) = connection
			.open_bi()
			.await
			.map_err(|e| anyhow::anyhow!("Failed to open bidirectional stream: {}", e))?;

		// Send PullRequest
		let transfer_id = uuid::Uuid::new_v4();
		let current_device_id = crate::device::get_current_device_id();
		// Normalize path separators to forward slashes for cross-platform transmission.
		// The receiving device may use a different OS separator (Windows \ vs Unix /).
		let normalized_source_path =
			PathBuf::from(source_path.to_string_lossy().replace('\\', "/"));
		let pull_request =
			crate::service::network::protocol::file_transfer::FileTransferMessage::PullRequest {
				transfer_id,
				source_path: normalized_source_path,
				requested_by: current_device_id,
			};

		let request_data = rmp_serde::to_vec(&pull_request)?;

		ctx.log(format!(
			"Sending PullRequest {} for path: {}",
			transfer_id,
			source_path.display()
		));

		use tokio::io::{AsyncReadExt, AsyncWriteExt};

		send_stream.write_u8(0).await?;
		send_stream
			.write_all(&(request_data.len() as u32).to_be_bytes())
			.await?;
		send_stream.write_all(&request_data).await?;
		send_stream.flush().await?;

		// The other device may read the whole file for its checksum before it answers.
		let answer = async {
			recv_stream.read_exact(&mut [0u8; 1]).await?;
			// The answer for a folder is the list of what it holds.
			next_frame(&mut recv_stream, frame::MAX_FOLDER_LIST).await
		};
		let answer = unless_interrupted(ctx, answer).await??;
		let response: crate::service::network::protocol::file_transfer::FileTransferMessage =
			rmp_serde::from_slice(&answer)?;

		let file_metadata = match response {
			crate::service::network::protocol::file_transfer::FileTransferMessage::PullResponse {
				accepted: true,
				file_metadata: Some(metadata),
				..
			} => {
				ctx.log(format!(
					"PullRequest accepted: {} bytes",
					metadata.size
				));
				metadata
			}
			crate::service::network::protocol::file_transfer::FileTransferMessage::PullResponse {
				accepted: false,
				error,
				..
			} => {
				let err_msg = error.unwrap_or_else(|| "Unknown error".to_string());
				return Err(anyhow::anyhow!("Pull request rejected: {}", err_msg));
			}
			crate::service::network::protocol::file_transfer::FileTransferMessage::TransferError {
				message,
				..
			} => anyhow::bail!("Pull request failed: {message}"),
			crate::service::network::protocol::file_transfer::FileTransferMessage::FolderContents {
				folders,
				files,
				left_out,
				..
			} => {
				return Ok(Pulled::Folder {
					folders,
					files,
					left_out,
				})
			}
			_ => {
				return Err(anyhow::anyhow!(
					"Unexpected response to pull request"
				));
			}
		};

		let file_size = file_metadata.size;

		// Ensure parent directory exists
		if let Some(parent) = local_dest_path.parent() {
			fs::create_dir_all(parent).await?;
		}

		// Determine final file path
		let final_dest_path = if matches!(place, PullPlace::At { .. })
			&& (local_dest_path.is_dir() || local_dest_path.to_string_lossy().ends_with('/'))
		{
			// Destination is a directory - append source filename
			let dir_path = local_dest_path.to_path_buf();
			fs::create_dir_all(&dir_path).await?;

			// Sanitize remote filename to prevent path traversal attacks
			let safe_name = std::path::Path::new(&file_metadata.name)
				.file_name()
				.map(|n| n.to_string_lossy().to_string())
				.unwrap_or_else(|| "unnamed_file".to_string());

			dir_path.join(&safe_name)
		} else {
			local_dest_path.to_path_buf()
		};

		// Bytes land in a partial beside the destination, renamed into place
		// only after the size and hash check out. Dropping it on any early
		// return removes it and leaves the destination as it was.
		let staged = {
			let protocol_registry = networking_guard.protocol_registry();
			let registry_guard = protocol_registry.read().await;
			let handler = registry_guard
				.get_handler("file_transfer")
				.ok_or_else(|| anyhow::anyhow!("File transfer protocol not registered"))?;
			let file_transfer = handler
				.as_any()
				.downcast_ref::<crate::service::network::protocol::FileTransferProtocolHandler>()
				.ok_or_else(|| anyhow::anyhow!("Invalid file transfer protocol handler"))?;
			file_transfer.stage_receive(&final_dest_path).await?
		};
		// Chunks are 64 KiB. Written one by one, each went to the blocking pool on its own,
		// which held a pull from the homelab at 12 MB/s on a link that carries 77 MB/s.
		let mut file = tokio::io::BufWriter::with_capacity(
			4 * 1024 * 1024,
			fs::OpenOptions::new()
				.write(true)
				.open(staged.path())
				.await?,
		);
		let mut hasher = if verify_checksum {
			Some(blake3::Hasher::new())
		} else {
			None
		};
		let mut total_bytes_received = 0u64;
		// Progress goes out every MiB: per chunk it was 16 job updates for each MiB received.
		let mut reported_bytes = 0u64;

		ctx.log(format!(
			"Receiving file chunks to: {}",
			final_dest_path.display()
		));

		// Track whether we received a proper TransferComplete message
		let mut transfer_completed = false;

		// Receive file chunks
		loop {
			let arrives = async {
				if let Err(e) = recv_stream.read_exact(&mut [0u8; 1]).await {
					// Check if this is an expected EOF (connection closed cleanly)
					let err_str = e.to_string();
					if err_str.contains("finish") || err_str.contains("closed") {
						// Connection closed - will check transfer_completed below
						return Ok(None);
					}
					return Err(anyhow::anyhow!("Failed to read message type: {}", e));
				}
				let message = next_frame(&mut recv_stream, frame::MAX_MESSAGE).await?;
				Ok(Some(message))
			};
			let Some(msg_buf) = unless_interrupted(ctx, arrives).await?? else {
				break;
			};

			let msg: crate::service::network::protocol::file_transfer::FileTransferMessage =
				rmp_serde::from_slice(&msg_buf)?;

			match msg {
				crate::service::network::protocol::file_transfer::FileTransferMessage::FileChunk {
					chunk_index,
					data,
					chunk_checksum,
					..
				} => {
					// Verify chunk checksum
					let calculated = blake3::hash(&data);
					if calculated.as_bytes() != &chunk_checksum {
						return Err(anyhow::anyhow!(
							"Chunk {} checksum mismatch",
							chunk_index
						));
					}

					// Write chunk
					file.write_all(&data).await?;
					if let Some(h) = &mut hasher {
						h.update(&data);
					}
					total_bytes_received += data.len() as u64;

					// Progress callback
					if let Some(cb) = progress_callback {
						if total_bytes_received - reported_bytes >= 1024 * 1024
							|| total_bytes_received == file_size
						{
							reported_bytes = total_bytes_received;
							cb(total_bytes_received, file_size);
						}
					}

					if chunk_index % 100 == 0 {
						debug!(
							"PULL progress: chunk {}, {} / {} bytes",
							chunk_index, total_bytes_received, file_size
						);
					}
				}
				crate::service::network::protocol::file_transfer::FileTransferMessage::TransferComplete {
					final_checksum,
					total_bytes,
					..
				} => {
					// Verify byte count first
					if total_bytes != total_bytes_received || file_size != total_bytes_received {
						return Err(anyhow::anyhow!(
							"Byte count mismatch: expected {}, got {}",
							total_bytes,
							total_bytes_received
						));
					}

					// Verify final checksum if enabled
					if verify_checksum {
						if let Some(h) = hasher.take() {
							let calculated = h.finalize();
							let calculated_hex = calculated.to_hex().to_string();

							if final_checksum.is_empty() {
								return Err(anyhow::anyhow!("Missing final checksum"));
							} else if calculated_hex != final_checksum {
								error!(
									"Final checksum mismatch: expected {}, got {}",
									final_checksum, calculated_hex
								);
								return Err(anyhow::anyhow!("Final checksum mismatch"));
							}
						}
					}

					transfer_completed = true;
					ctx.log(format!(
						"PULL transfer completed: {} bytes received",
						total_bytes_received
					));
					break;
				}
				crate::service::network::protocol::file_transfer::FileTransferMessage::TransferError {
					message,
					..
				} => {
					return Err(anyhow::anyhow!("Transfer error: {}", message));
				}
				_ => {
					debug!("Received unexpected message during PULL transfer");
				}
			}
		}

		// Verify transfer completed properly
		if !transfer_completed {
			return Err(anyhow::anyhow!(
				"Transfer interrupted: received {} of {} bytes before connection closed",
				total_bytes_received,
				file_size
			));
		}

		file.flush().await?;
		drop(file);
		match place {
			PullPlace::At { replace } => staged.publish(&final_dest_path, replace).await?,
			PullPlace::In(landing) => {
				let mut landing = landing.lock().await;
				staged.land(&mut landing, &final_dest_path).await?;
			}
		}

		info!(
			"PULL transfer completed: {} bytes from device:{} to {}",
			total_bytes_received,
			source_device_slug,
			final_dest_path.display()
		);

		ctx.log(format!(
			"PULL transfer completed successfully: {} bytes from device:{} to {}",
			total_bytes_received,
			source_device_slug,
			final_dest_path.display()
		));

		// Signal file completion to aggregator
		if let Some(callback) = progress_callback {
			callback(total_bytes_received, u64::MAX);
		}

		Ok(Pulled::File(total_bytes_received))
	}
}

#[async_trait]
impl CopyStrategy for RemoteTransferStrategy {
	async fn execute<'a>(
		&self,
		ctx: &JobContext<'a>,
		source: &WingPath,
		destination: &WingPath,
		request: &CopyRequest<'_, 'a>,
	) -> Result<u64> {
		use crate::service::network::protocol::TransferDirection;

		let direction = Self::detect_direction(source, destination);

		debug!(
			"RemoteTransferStrategy: {} -> {} (direction: {:?})",
			source, destination, direction
		);

		match direction {
			TransferDirection::Push => self.execute_push(ctx, source, destination, request).await,
			TransferDirection::Pull => self.execute_pull(ctx, source, destination, request).await,
		}
	}
}

/// Where a pulled file goes.
enum PullPlace<'p> {
	/// To its path. `replace` says whether a file that is there already goes.
	At { replace: bool },
	/// To the place that a folder has for it
	In(&'p Mutex<Landing>),
}

/// What a paired device answered to a request for one of its paths.
enum Pulled {
	/// A file, now written here, with its size
	File(u64),
	/// A folder: what is in it, relative to it
	Folder {
		folders: Vec<String>,
		files: Vec<String>,
		left_out: usize,
	},
}

/// Names the file of a folder that failed. An interruption stays what it is.
fn in_folder(file: &str, error: anyhow::Error) -> anyhow::Error {
	if is_interruption(&error) {
		return error;
	}
	anyhow::anyhow!("{file}: {error}")
}

/// Sends a folder to `destination` on a paired device: its folders first, then
/// every file as one transfer. Links stay here, as in a Wingdrop.
async fn push_folder_to_device<'a>(
	ctx: &JobContext<'a>,
	local_path: &Path,
	dest_device_id: uuid::Uuid,
	destination: &str,
	receiver: &Receiver,
	request: &CopyRequest<'_, 'a>,
) -> Result<u64> {
	let tree = FolderTree::read(local_path)
		.await
		.map_err(|e| SourceUnreadable(e.to_string()))?;
	if let Some(found) = request.files_found {
		found(tree.files.len());
	}
	// For a resumed job: the folder it finds there is its own.
	ctx.save_state(&directory_marker(local_path, Path::new(destination)))
		.await?;
	receiver.create_folders(destination, &tree).await?;

	let mut sent = 0;
	for file in &tree.files {
		ctx.check_interrupt().await.map_err(|_| interrupted())?;
		let name = portable(file);
		sent += push_to_receiver(
			ctx,
			&local_path.join(file),
			dest_device_id,
			format!("{}/{name}", destination.trim_end_matches('/')),
			receiver,
			request.progress,
		)
		.await
		.map_err(|e| in_folder(&name, e))?;
	}
	if tree.left_out > 0 {
		ctx.add_non_critical_error(not_sent(tree.left_out, local_path));
	}
	Ok(sent)
}

/// Sends one file of a copy, and notes when it got another name there.
async fn push_to_receiver<'a>(
	ctx: &JobContext<'a>,
	local_path: &Path,
	dest_device_id: uuid::Uuid,
	wanted: String,
	receiver: &Receiver,
	progress_callback: Option<&ProgressCallback<'a>>,
) -> Result<u64> {
	let place = receiver.place(wanted.clone()).await?;
	let sent = push_file_to_device(
		ctx,
		local_path,
		dest_device_id,
		place,
		0,
		receiver.copy_id(),
		progress_callback,
	)
	.await?;
	if let Some(kept_as) = &sent.landed_as {
		receiver.note(super::landing::renamed_note(
			Path::new(&wanted),
			Path::new(kept_as),
		));
	}
	Ok(sent.bytes)
}

fn not_sent(count: usize, folder: &Path) -> String {
	format!(
		"{count} links, special files or unreadable names of {} were not sent",
		folder.display()
	)
}

/// The receiver answered that it does not take or keep a file, unlike a
/// transfer that broke on the way.
#[derive(Debug, thiserror::Error)]
#[error("Receiver rejected the transfer ({error_type:?}): {message}")]
pub(crate) struct ReceiverRefused {
	pub(crate) error_type: crate::service::network::protocol::file_transfer::TransferErrorType,
	pub(crate) message: String,
}

/// The file to send could not be read here, so trying the connection again
/// cannot help.
#[derive(Debug, thiserror::Error)]
#[error("Could not read the file: {0}")]
pub(crate) struct SourceUnreadable(pub(crate) String);

/// A file that a paired device confirmed.
pub(crate) struct Sent {
	pub(crate) bytes: u64,
	/// Its path there, when the device gave it another name
	pub(crate) landed_as: Option<String>,
}

/// Sends one local file to `destination_path` on a paired device, checking
/// its hash end to end. `progress_callback` gets the bytes sent so far.
///
/// `offset` is where the receiver said it wants the file from, a multiple of
/// the chunk size; 0 sends all of it. `copy_id` names the copy that the file
/// belongs to, for a device that follows it.
pub(crate) async fn push_file_to_device<'a>(
	ctx: &JobContext<'a>,
	local_path: &Path,
	dest_device_id: uuid::Uuid,
	destination_path: String,
	offset: u64,
	copy_id: Option<uuid::Uuid>,
	progress_callback: Option<&ProgressCallback<'a>>,
) -> Result<Sent> {
	// Per file, so that a policy change or a lock stops a long send.
	crate::library::sharing::check_paths(
		ctx.library().core_context(),
		Some(ctx.library()),
		&[local_path.to_path_buf()],
		crate::library::sharing::ShareTarget::PairedDevice,
	)
	.await?;

	// Not the one of the context: a job resumed at startup is older than it.
	let networking = ctx
		.library()
		.core_context()
		.get_networking()
		.await
		.ok_or_else(|| anyhow::anyhow!("Networking service not available"))?;

	let metadata = tokio::fs::metadata(local_path)
		.await
		.map_err(|e| SourceUnreadable(e.to_string()))?;
	let file_size = metadata.len();

	let checksum = calculate_file_checksum(local_path)
		.await
		.map_err(|e| SourceUnreadable(e.to_string()))?;

	info!(
		"Initiating PUSH transfer: {} ({} bytes) -> device {}",
		local_path.display(),
		file_size,
		dest_device_id
	);

	ctx.log(format!(
		"Initiating PUSH transfer: {} ({} bytes) -> device {}",
		local_path.display(),
		file_size,
		dest_device_id
	));

	let file_metadata = crate::service::network::protocol::FileMetadata {
		name: local_path
			.file_name()
			.unwrap_or_default()
			.to_string_lossy()
			.to_string(),
		size: file_size,
		modified: metadata.modified().ok(),
		is_directory: metadata.is_dir(),
		checksum,
		mime_type: None,
	};

	let networking_guard = &*networking;
	let protocol_registry = networking_guard.protocol_registry();
	let registry_guard = protocol_registry.read().await;

	let file_transfer_handler = registry_guard
		.get_handler("file_transfer")
		.ok_or_else(|| anyhow::anyhow!("File transfer protocol not registered"))?;

	let file_transfer_protocol = file_transfer_handler
		.as_any()
		.downcast_ref::<crate::service::network::protocol::FileTransferProtocolHandler>()
		.ok_or_else(|| anyhow::anyhow!("Invalid file transfer protocol handler"))?;

	let transfer_id = file_transfer_protocol
		.initiate_transfer(
			dest_device_id,
			local_path.to_path_buf(),
			crate::service::network::protocol::TransferMode::TrustedCopy,
		)
		.await?;

	debug!("PUSH transfer initiated with ID: {}", transfer_id);
	ctx.log(format!("PUSH transfer initiated with ID: {}", transfer_id));

	let result = stream_file_data(
		local_path,
		transfer_id,
		file_transfer_protocol,
		file_size,
		dest_device_id,
		destination_path,
		file_metadata,
		offset,
		copy_id,
		&networking,
		ctx,
		progress_callback,
	)
	.await;

	match result {
		Ok(landed_as) => {
			info!("PUSH transfer completed: {} bytes", file_size);
			ctx.log(format!(
				"PUSH transfer completed successfully: {} bytes",
				file_size
			));
			Ok(Sent {
				bytes: file_size,
				landed_as,
			})
		}
		Err(e) => {
			error!("PUSH transfer failed: {}", e);
			ctx.log(format!("PUSH transfer FAILED: {}", e));
			let state = if is_interruption(&e) {
				TransferState::Cancelled
			} else {
				TransferState::Failed(e.to_string())
			};
			let _ = file_transfer_protocol.update_session_state(&transfer_id, state);
			Err(e)
		}
	}
}

/// Helper function to get size of a path (file or directory)
async fn get_path_size(path: &Path) -> Result<u64, std::io::Error> {
	let mut total = 0u64;
	let mut stack = vec![path.to_path_buf()];

	while let Some(current_path) = stack.pop() {
		// Links count as themselves: following them looped on links to an ancestor
		// and failed the whole move on a dangling one.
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

/// Copy a single file with streaming and progress tracking
async fn copy_single_file<'a>(
	source: &Path,
	destination: &Path,
	volume_info: Option<(&crate::volume::Volume, &crate::volume::Volume)>,
	ctx: &JobContext<'a>,
	verify_checksum: bool,
	file_size: u64,
	progress_callback: Option<&ProgressCallback<'a>>,
) -> Result<u64, std::io::Error> {
	let result = publish_file(
		source,
		destination,
		None,
		volume_info,
		ctx,
		verify_checksum,
		file_size,
		progress_callback,
		&AtomicBool::new(false),
	)
	.await?;

	// Signal completion so aggregator knows the file is done.
	if let Some(callback) = progress_callback {
		callback(result, u64::MAX);
	}

	Ok(result)
}

/// Marks an error as "the job was cancelled or paused", not a failed item.
///
/// Checking for an interruption consumes the request, so the job cannot ask
/// again after a strategy returns; the error has to carry the answer.
#[derive(Debug)]
struct CopyInterrupted;

impl std::fmt::Display for CopyInterrupted {
	fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		f.write_str("Operation cancelled")
	}
}

impl std::error::Error for CopyInterrupted {}

pub(super) fn interrupted() -> std::io::Error {
	std::io::Error::new(std::io::ErrorKind::Interrupted, CopyInterrupted)
}

/// Waits for something from another device, and stops when the job is cancelled or paused.
pub(super) async fn unless_interrupted<T>(
	ctx: &JobContext<'_>,
	wait: impl std::future::Future<Output = T>,
) -> std::io::Result<T> {
	tokio::select! {
		// First, as the next chunk of a fast transfer is always there.
		biased;
		() = ctx.interrupted() => Err(interrupted()),
		done = wait => Ok(done),
	}
}

/// Whether a transfer with a cloud volume stopped because the job was cancelled or paused.
pub(super) fn is_stop(error: &crate::volume::VolumeError) -> bool {
	matches!(
		error,
		crate::volume::VolumeError::Io(io)
			if io.get_ref().is_some_and(|inner| inner.is::<CopyInterrupted>())
	)
}

/// Whether a strategy stopped because the job was cancelled or paused.
pub(crate) fn is_interruption(error: &anyhow::Error) -> bool {
	error.chain().any(|cause| {
		// A transfer passes on what the check answered.
		matches!(cause.downcast_ref(), Some(JobError::Interrupted))
			|| cause
				.downcast_ref::<std::io::Error>()
				.and_then(std::io::Error::get_ref)
				.is_some_and(|inner| inner.is::<CopyInterrupted>())
	})
}

/// Starts the name of a copy in progress. No index lists it, see `NO_UNFINISHED_COPIES`.
pub(crate) const PARTIAL_PREFIX: &str = ".wing-part-";

/// Name for a copy in progress, next to its final name.
///
/// A copy is written here and renamed into place when it is complete, so a
/// cancelled or failed copy leaves neither a truncated file under the real
/// name nor a hole where the file it was replacing used to be.
pub(crate) fn partial_path(destination: &Path) -> PathBuf {
	let id = uuid::Uuid::new_v4().simple();
	destination.with_file_name(format!("{PARTIAL_PREFIX}{id}"))
}

/// Options that create the file behind a [`partial_path`].
///
/// On Unix only its owner can open it. Its content can be private, and the permissions it ends up
/// with come just before the rename: with the usual ones, everyone could read it until then.
pub(crate) fn new_partial() -> std::fs::OpenOptions {
	let mut options = std::fs::OpenOptions::new();
	options.write(true).create_new(true);
	#[cfg(unix)]
	std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
	options
}

/// Moves a finished copy into place. A copy that has to match its source is compared before that,
/// so that a damaged one never gets the name, nor replaces what had it.
async fn publish_fast_copy(
	source: &Path,
	partial: &Path,
	destination: &Path,
	verify_checksum: bool,
) -> Result<()> {
	if verify_checksum
		&& calculate_file_checksum(source).await? != calculate_file_checksum(partial).await?
	{
		anyhow::bail!("Checksum verification failed");
	}
	fs::rename(partial, destination).await?;
	Ok(())
}

/// Renames an item, also when only the spelling of its name changes.
///
/// Linux takes `photo.JPG` and `photo.jpg` for one item on a disk that ignores case, and a rename
/// from one to the other then succeeds without doing anything. Such an item goes through a third
/// name. Two hard links to one file stay as they are, as with any rename.
pub(crate) async fn rename_item(from: &Path, to: &Path) -> std::io::Result<()> {
	fs::rename(from, to).await?;
	if from == to
		|| from.parent() != to.parent()
		|| fs::symlink_metadata(from).await.is_err()
		|| !is_listed(from).await?
		|| is_listed(to).await?
	{
		return Ok(());
	}
	// Not the name of a partial copy: those are deleted after a crash.
	let between = to.with_file_name(format!("wing-rename-{}", uuid::Uuid::new_v4().simple()));
	fs::rename(from, &between).await?;
	if let Err(error) = fs::rename(&between, to).await {
		fs::rename(&between, from).await?;
		return Err(error);
	}
	Ok(())
}

/// Whether the folder of `path` lists its name in this spelling.
pub(super) async fn is_listed(path: &Path) -> std::io::Result<bool> {
	let (Some(folder), Some(name)) = (path.parent(), path.file_name()) else {
		return Ok(false);
	};
	let mut entries = fs::read_dir(folder).await?;
	while let Some(entry) = entries.next_entry().await? {
		if entry.file_name() == name {
			return Ok(true);
		}
	}
	Ok(false)
}

/// Metadata of a selected path. On Unix a symbolic link is the item itself.
async fn selection_metadata(path: &Path) -> Result<std::fs::Metadata, std::io::Error> {
	#[cfg(unix)]
	{
		fs::symlink_metadata(path).await
	}
	#[cfg(not(unix))]
	{
		fs::metadata(path).await
	}
}

/// Recreates `source` at `destination` when it is a symbolic link, with the
/// same target, and returns the link's size. `None` for anything else.
///
/// The link the user selected is copied as a link, like the ones inside a
/// folder: following it copied data from outside the selection, and a
/// dangling link failed the whole job.
async fn copy_selected_link(
	source: &Path,
	destination: &Path,
) -> Result<Option<u64>, std::io::Error> {
	#[cfg(unix)]
	{
		let metadata = fs::symlink_metadata(source).await?;
		if !metadata.file_type().is_symlink() {
			return Ok(None);
		}
		if let Some(parent) = destination.parent() {
			fs::create_dir_all(parent).await?;
		}
		// Through a temporary name, so replacing an existing item is one rename.
		let partial = partial_path(destination);
		fs::symlink(fs::read_link(source).await?, &partial).await?;
		if let Err(error) = fs::rename(&partial, destination).await {
			let _ = fs::remove_file(&partial).await;
			return Err(error);
		}
		Ok(Some(metadata.len()))
	}
	#[cfg(not(unix))]
	{
		let _ = (source, destination);
		Ok(None)
	}
}

/// Publish only a complete, verified copy. A file in a folder goes where `landing` puts it.
async fn publish_file<'a>(
	source: &Path,
	destination: &Path,
	landing: Option<&Mutex<Landing>>,
	volume_info: Option<(&crate::volume::Volume, &crate::volume::Volume)>,
	ctx: &JobContext<'a>,
	verify_checksum: bool,
	file_size: u64,
	progress_callback: Option<&ProgressCallback<'a>>,
	stop: &AtomicBool,
) -> Result<u64, std::io::Error> {
	if let Some(parent) = destination.parent() {
		fs::create_dir_all(parent).await?;
	}

	let partial = partial_path(destination);
	let written = write_file_contents(
		source,
		&partial,
		volume_info,
		ctx,
		verify_checksum,
		file_size,
		progress_callback,
		stop,
	)
	.await;
	let published = match written {
		Ok(_) if stop.load(Ordering::Relaxed) => Err(interrupted()),
		Ok(bytes) => match landing {
			Some(landing) => {
				let mut landing = landing.lock().await;
				landing.publish(&partial, destination).await.map(|_| bytes)
			}
			None => fs::rename(&partial, destination).await.map(|()| bytes),
		},
		Err(error) => Err(error),
	};
	if published.is_err() {
		let _ = fs::remove_file(&partial).await;
	}
	published
}

/// What tells a folder from every other one, whatever path leads to it. `None` where the
/// system does not say.
async fn identity(folder: &Path) -> Option<(u64, u64)> {
	#[cfg(unix)]
	{
		use std::os::unix::fs::MetadataExt;
		let metadata = fs::symlink_metadata(folder).await.ok()?;
		Some((metadata.dev(), metadata.ino()))
	}
	#[cfg(not(unix))]
	{
		let _ = folder;
		None
	}
}

fn goes_into_itself(source: &Path, destination: &Path) -> std::io::Error {
	std::io::Error::new(
		std::io::ErrorKind::InvalidInput,
		format!(
			"{} and {} are one folder on the disk, or one is inside the other",
			source.display(),
			destination.display()
		),
	)
}

/// Streams `source` into `destination`, which must be a name nobody else uses.
pub(crate) async fn write_file_contents<'a>(
	source: &Path,
	destination: &Path,
	volume_info: Option<(&crate::volume::Volume, &crate::volume::Volume)>,
	ctx: &JobContext<'a>,
	verify_checksum: bool,
	file_size: u64,
	progress_callback: Option<&ProgressCallback<'a>>,
	stop: &AtomicBool,
) -> Result<u64, std::io::Error> {
	let mut source_file = fs::File::open(source).await?;
	let mut dest_file = fs::OpenOptions::from(new_partial())
		.open(destination)
		.await?;

	// Use smaller of source/dest optimal sizes to avoid overwhelming slower device.
	let chunk_size = if let Some((source_vol, dest_vol)) = volume_info {
		source_vol
			.optimal_chunk_size()
			.min(dest_vol.optimal_chunk_size())
	} else {
		64 * 1024
	};

	let mut buffer = vec![0u8; chunk_size];
	let mut total_copied = 0u64;
	let mut last_progress_update = std::time::Instant::now();

	let mut source_hasher = if verify_checksum {
		Some(blake3::Hasher::new())
	} else {
		None
	};

	loop {
		if stop.load(Ordering::Relaxed) || ctx.check_interrupt().await.is_err() {
			// Clean up partial file so resume doesn't see corrupted data.
			let _ = fs::remove_file(destination).await;
			return Err(interrupted());
		}

		let bytes_read = source_file.read(&mut buffer).await?;
		if bytes_read == 0 {
			break;
		}

		let chunk = &buffer[..bytes_read];
		dest_file.write_all(chunk).await?;
		total_copied += bytes_read as u64;

		if let Some(hasher) = &mut source_hasher {
			hasher.update(chunk);
		}

		// Throttle progress updates to 50ms intervals for UI smoothness without overhead.
		if last_progress_update.elapsed() >= std::time::Duration::from_millis(50) {
			if let Some(callback) = progress_callback {
				callback(total_copied, file_size);

				if total_copied % (100 * 1024 * 1024) < bytes_read as u64 {
					ctx.log(format!(
						"Strategy progress callback: {} / {} bytes",
						total_copied, file_size
					));
				}
			}
			last_progress_update = std::time::Instant::now();

			// Yield to scheduler so progress reporting and cancellation checks can run.
			tokio::task::yield_now().await;
		}
	}

	dest_file.flush().await?;
	dest_file.sync_all().await?;

	if let Some(source_hasher) = source_hasher {
		let source_hash = source_hasher.finalize();
		crate::infra::job::hold::at("written", destination).await;
		verify_written_file(destination, source_hash).await?;
		ctx.log(format!(
			"Checksum verification passed for {}: {}",
			destination.display(),
			source_hash.to_hex()
		));
	}

	#[cfg(unix)]
	{
		use std::os::unix::fs::PermissionsExt;
		let source_metadata = fs::metadata(source).await?;
		let permissions = std::fs::Permissions::from_mode(source_metadata.permissions().mode());
		fs::set_permissions(destination, permissions).await?;
	}

	Ok(total_copied)
}

// Recheck both files on resume. A name, timestamp or sampled hash alone
// cannot authorize skipping the write before a move deletes its source.
pub(crate) async fn already_published(
	source: &Path,
	dest: &Path,
	ctx: &JobContext<'_>,
) -> std::io::Result<bool> {
	let Ok(meta) = fs::symlink_metadata(dest).await else {
		return Ok(false);
	};
	if !meta.is_file() || meta.len() != fs::metadata(source).await?.len() {
		return Ok(false);
	}
	let mut left = fs::File::open(source).await?;
	let mut right = fs::File::open(dest).await?;
	let mut a = vec![0; 65536];
	let mut b = vec![0; 65536];
	loop {
		ctx.check_interrupt().await.map_err(|_| interrupted())?;
		let n = left.read(&mut a).await?;
		if n == 0 {
			return Ok(right.read(&mut b).await? == 0);
		}
		right.read_exact(&mut b[..n]).await?;
		if a[..n] != b[..n] {
			return Ok(false);
		}
	}
}

pub(super) fn directory_marker(source: &Path, destination: &Path) -> (Vec<u8>, Vec<u8>) {
	(
		source.as_os_str().as_encoded_bytes().to_vec(),
		destination.as_os_str().as_encoded_bytes().to_vec(),
	)
}

/// Copy file with streaming and progress tracking for cross-volume operations
async fn copy_file_streaming<'a>(
	source: &Path,
	destination: &Path,
	volume_info: Option<(&crate::volume::Volume, &crate::volume::Volume)>,
	ctx: &JobContext<'a>,
	request: &CopyRequest<'_, 'a>,
) -> Result<u64, std::io::Error> {
	let CopyRequest {
		verify_checksum,
		progress: progress_callback,
		landing,
		..
	} = *request;
	if let Some(parent) = destination.parent() {
		fs::create_dir_all(parent).await?;
	}

	if let Some(size) = copy_selected_link(source, destination).await? {
		if let Some(callback) = progress_callback {
			callback(size, u64::MAX);
		}
		return Ok(size);
	}

	let metadata = fs::metadata(source).await?;
	if metadata.is_dir() {
		let marker = directory_marker(source, destination);
		let resume = ctx
			.load_state::<(Vec<u8>, Vec<u8>)>()
			.await
			.ok()
			.flatten()
			.as_ref()
			== Some(&marker);
		ctx.save_state(&marker)
			.await
			.map_err(std::io::Error::other)?;
		landing.lock().await.open(destination).await?;
		let (from, to) = (identity(source).await, identity(destination).await);
		let mut total_size = 0u64;

		// Collect all files first to avoid holding directory handles during copy.
		let mut files_to_copy = Vec::new();
		let mut stack = vec![(source.to_path_buf(), destination.to_path_buf())];

		while let Some((src_path, dest_path)) = stack.pop() {
			ctx.check_interrupt().await.map_err(|_| interrupted())?;
			// Recreate links inside the folder: following them copied data from outside
			// the selection, recursed into links to an ancestor and dropped dangling ones.
			#[cfg(unix)]
			if fs::symlink_metadata(&src_path)
				.await?
				.file_type()
				.is_symlink()
			{
				let mut landing = landing.lock().await;
				if resume && landing.has_landed(&src_path, &dest_path).await? {
					continue;
				}
				let partial = partial_path(&dest_path);
				fs::symlink(fs::read_link(&src_path).await?, &partial).await?;
				if let Err(error) = landing.publish(&partial, &dest_path).await {
					let _ = fs::remove_file(&partial).await;
					return Err(error);
				}
				continue;
			}
			let entry_type = fs::symlink_metadata(&src_path).await?.file_type();
			if !entry_type.is_file() && !entry_type.is_dir() && !entry_type.is_symlink() {
				// Skipping it made the copy look complete, and a move then
				// deleted the source folder with the item still inside.
				return Err(std::io::Error::new(
					std::io::ErrorKind::Unsupported,
					format!(
						"Cannot copy {}: pipes, sockets and device files are not supported",
						src_path.display()
					),
				));
			}
			if src_path.is_file() {
				files_to_copy.push((src_path, dest_path));
			} else if src_path.is_dir() {
				// A bind mount hides from the check of the paths that one folder is in the
				// other. The copy would find what it writes, and a move delete it.
				if to.is_some() && identity(&src_path).await == to {
					return Err(goes_into_itself(source, destination));
				}
				if src_path != source {
					landing.lock().await.folder(&dest_path).await?;
					if from.is_some() && identity(&dest_path).await == from {
						return Err(goes_into_itself(source, destination));
					}
				}
				let mut dir = fs::read_dir(&src_path).await?;
				let mut names = Vec::new();
				while let Some(entry) = dir.next_entry().await? {
					names.push(entry.file_name());
				}
				// In one order, so that a resumed copy gives the same names again. The stack
				// turns it around.
				names.sort_unstable_by(|a, b| b.cmp(a));
				for name in names {
					stack.push((src_path.join(&name), dest_path.join(&name)));
				}
			}
		}

		let keys = match volume_info {
			Some((src, dst)) => vec![src.fingerprint.0.clone(), dst.fingerprint.0.clone()],
			None => vec!["unclassified".into()],
		};
		let pools = super::lanes::pools(keys);
		let mut pending = files_to_copy.as_slice();
		while !pending.is_empty() {
			let limited = crate::infra::job::budget::pace(ctx)
				.await
				.map_err(|_| interrupted())?;
			let limit = if limited { 1 } else { super::lanes::workers() };
			let limit = limit.min(pending.len());
			// Two files for one place go in order, so that each gets the same name again when
			// the job resumes.
			let in_order = pending[..limit]
				.iter()
				.enumerate()
				.any(|(at, (_, a))| pending[..at].iter().any(|(_, b)| may_be_one_name(a, b)));
			let (batch, rest) = pending.split_at(if in_order { 1 } else { limit });
			pending = rest;
			let stop = AtomicBool::new(false);
			let mut work = futures::stream::FuturesUnordered::new();
			for (src, dst) in batch {
				let pools = &pools;
				let stop = &stop;
				work.push(async move {
					let mut permits = Vec::new();
					for pool in pools {
						let permit = pool.acquire();
						tokio::pin!(permit);
						loop {
							tokio::select! {
								result = &mut permit => {
									permits.push(result.expect("volume pool stays open"));
									break;
								}
								_ = tokio::time::sleep(std::time::Duration::from_millis(100)) => {
									if stop.load(Ordering::Relaxed) || ctx.check_interrupt().await.is_err() {return Err(interrupted());}
								}
							}
						}
					}
					if stop.load(Ordering::Relaxed) || ctx.check_interrupt().await.is_err() {
						return Err(interrupted());
					}
					let size = fs::metadata(src).await?.len();
					// Only a file under its own name can be known without writing it again.
					if resume
						&& landing.lock().await.is_old(dst)
						&& already_published(src, dst, ctx).await?
						&& landing.lock().await.take_old(dst).await?
					{
						return Ok(size);
					}
					publish_file(src, dst, Some(landing), volume_info, ctx, verify_checksum, size,
						if batch.len() == 1 { progress_callback } else { None }, stop).await
				});
			}
			// Drain every writer before rollback, so no late rename can undo it.
			let mut failure = None;
			while let Some(result) = futures::StreamExt::next(&mut work).await {
				match result {
					Ok(bytes) => {
						total_size += bytes;
						if let Some(callback) = progress_callback {
							callback(bytes, u64::MAX);
						}
					}
					Err(error) => {
						stop.store(true, Ordering::Relaxed);
						failure.get_or_insert(error);
					}
				}
			}
			if let Some(error) = failure {
				return Err(error);
			}
		}
		ctx.check_interrupt().await.map_err(|_| interrupted())?;
		return Ok(total_size);
	}

	let file_size = metadata.len();
	copy_single_file(
		source,
		destination,
		volume_info,
		ctx,
		verify_checksum,
		file_size,
		progress_callback,
	)
	.await
}

/// Calculate file checksum for integrity verification
/// Compare the file on disk with the hash of the bytes that were written.
///
/// Hashing the written buffer again would only repeat the source hash, so the
/// destination is read back after `sync_all`, from the disk where the system
/// allows it. A mismatch removes the copy.
async fn verify_written_file(
	destination: &Path,
	expected: blake3::Hash,
) -> Result<(), std::io::Error> {
	let mut file = fs::File::open(destination).await?;
	crate::infra::fs::page_cache::forget(&file);
	let mut hasher = blake3::Hasher::new();
	let mut buffer = vec![0u8; 64 * 1024];
	loop {
		let read = file.read(&mut buffer).await?;
		if read == 0 {
			break;
		}
		hasher.update(&buffer[..read]);
	}
	let actual = hasher.finalize();
	if actual != expected {
		let _ = fs::remove_file(destination).await;
		return Err(std::io::Error::new(
			std::io::ErrorKind::InvalidData,
			format!(
				"Checksum verification failed: source={}, dest={}",
				expected.to_hex(),
				actual.to_hex()
			),
		));
	}
	Ok(())
}

/// The content hash of a file; `None` when it is empty.
async fn calculate_file_checksum(path: &Path) -> Result<Option<String>> {
	crate::domain::content_identity::ContentHashGenerator::content_hash_unless_empty(path)
		.await
		.map_err(|e| anyhow::anyhow!("Failed to generate content hash: {}", e))
}

/// Reads the message that follows a type byte.
async fn next_frame(recv: &mut iroh::endpoint::RecvStream, limit: usize) -> Result<Vec<u8>> {
	frame::read_frame(recv, limit).await?.ok_or_else(|| {
		anyhow::anyhow!("The other device closed the stream in the middle of an answer")
	})
}

/// Fills `buffer`, except at the end of the file: the receiver places a chunk
/// by its index, so only the last one may be short.
async fn read_chunk(
	file: &mut (impl tokio::io::AsyncRead + Unpin),
	buffer: &mut [u8],
) -> std::io::Result<usize> {
	use tokio::io::AsyncReadExt;

	let mut filled = 0;
	while filled < buffer.len() {
		let read = file.read(&mut buffer[filled..]).await?;
		if read == 0 {
			break;
		}
		filled += read;
	}
	Ok(filled)
}

/// Stream file data in chunks to the remote device using a persistent connection. Returns
/// the path of a file that got another name there.
async fn stream_file_data<'a>(
	file_path: &Path,
	transfer_id: uuid::Uuid,
	file_transfer_protocol: &crate::service::network::protocol::FileTransferProtocolHandler,
	total_size: u64,
	destination_device_id: uuid::Uuid,
	destination_path: String,
	file_metadata: crate::service::network::protocol::FileMetadata,
	offset: u64,
	copy_id: Option<uuid::Uuid>,
	networking: &crate::service::network::NetworkingService,
	ctx: &JobContext<'a>,
	progress_callback: Option<&ProgressCallback<'a>>,
) -> Result<Option<String>> {
	use tokio::io::{AsyncReadExt, AsyncWriteExt};

	debug!(
		"Streaming {} bytes to device {}",
		total_size, destination_device_id
	);

	let changed = || anyhow::anyhow!("{} changed while it was being sent", file_path.display());
	// The receiver agreed to `total_size` bytes; a file that is still growing
	// is sent as it was when measured.
	let mut file = tokio::fs::File::open(file_path).await?.take(total_size);
	let mut buffer = vec![0u8; 64 * 1024];
	let mut chunk_index = 0u32;
	let mut bytes_transferred = 0u64;
	let mut file_hasher = blake3::Hasher::new();
	// The final hash covers what the receiver already has, too. Read before
	// connecting, so the receiver does not wait for it.
	while bytes_transferred < offset {
		ctx.check_interrupt().await?;
		let bytes_read = read_chunk(&mut file, &mut buffer).await?;
		if bytes_read == 0 {
			return Err(changed());
		}
		file_hasher.update(&buffer[..bytes_read]);
		bytes_transferred += bytes_read as u64;
		chunk_index += 1;
	}

	let networking_guard = networking;

	// Map device UUID to Iroh node_id for network routing.
	let device_registry = networking_guard.device_registry();
	let registry = device_registry.read().await;
	let node_id = registry
		.get_node_by_device(destination_device_id)
		.ok_or_else(|| {
			anyhow::anyhow!(
				"Could not find node_id for device {}",
				destination_device_id
			)
		})?;
	drop(registry);

	ctx.log(format!(
		"Opening persistent connection to node {} (device {}) for file transfer",
		node_id, destination_device_id
	));

	let connection = networking_guard
		.dial(node_id, FILE_TRANSFER_ALPN)
		.await
		.map_err(|e| anyhow::anyhow!("Failed to connect to device: {}", e))?;

	// Bidirectional stream allows receiving acknowledgment after transfer completion.
	let (mut send_stream, mut recv_stream) = connection
		.open_bi()
		.await
		.map_err(|e| anyhow::anyhow!("Failed to open stream: {}", e))?;

	let chunk_size = 64 * 1024u32;
	let total_chunks = ((total_size + chunk_size as u64 - 1) / chunk_size as u64) as u32;

	let transfer_request =
		crate::service::network::protocol::file_transfer::FileTransferMessage::TransferRequest {
			transfer_id,
			file_metadata,
			transfer_mode: crate::service::network::protocol::TransferMode::TrustedCopy,
			chunk_size,
			total_chunks,
			destination_path: destination_path.clone(),
		};

	let request_data = rmp_serde::to_vec(&transfer_request)?;

	ctx.log(format!(
		"Sending TransferRequest for {} bytes ({} chunks) to destination: {}",
		total_size, total_chunks, destination_path
	));

	if let Some(copy_id) = copy_id {
		use crate::service::network::protocol::file_transfer::{CopyStep, FileTransferMessage};

		let belongs = rmp_serde::to_vec(&FileTransferMessage::Copy {
			copy_id,
			step: CopyStep::Continue,
		})?;
		send_stream.write_u8(0).await?;
		send_stream.write_u32(belongs.len() as u32).await?;
		send_stream.write_all(&belongs).await?;
	}
	send_stream.write_u8(0).await?;
	send_stream
		.write_all(&(request_data.len() as u32).to_be_bytes())
		.await?;
	send_stream.write_all(&request_data).await?;
	send_stream.flush().await?;

	ctx.log("TransferRequest sent, now sending file chunks".to_string());

	ctx.log(format!(
		"Starting to stream {} chunks ({} bytes) to device {}",
		total_chunks, total_size, destination_device_id
	));

	loop {
		ctx.check_interrupt().await?;

		let bytes_read = read_chunk(&mut file, &mut buffer).await?;
		if bytes_read == 0 {
			break;
		}

		// Checksum before encryption so receiver can verify decrypted data.
		let chunk_data = &buffer[..bytes_read];
		let chunk_checksum = blake3::hash(chunk_data);
		file_hasher.update(chunk_data);

		// Skip encryption - Iroh already provides E2E encryption for the connection
		let encrypted_data = chunk_data.to_vec();
		let nonce = [0u8; 12]; // Dummy nonce since we're not encrypting

		let chunk_message =
			crate::service::network::protocol::file_transfer::FileTransferMessage::FileChunk {
				transfer_id,
				chunk_index,
				data: encrypted_data,
				nonce,
				chunk_checksum: *chunk_checksum.as_bytes(),
			};

		let message_data = rmp_serde::to_vec(&chunk_message)?;

		send_stream.write_u8(0).await?;
		send_stream
			.write_all(&(message_data.len() as u32).to_be_bytes())
			.await
			.map_err(|e| anyhow::anyhow!("Failed to write message length: {}", e))?;
		send_stream
			.write_all(&message_data)
			.await
			.map_err(|e| anyhow::anyhow!("Failed to write chunk data: {}", e))?;
		send_stream
			.flush()
			.await
			.map_err(|e| anyhow::anyhow!("Failed to flush stream: {}", e))?;

		file_transfer_protocol.record_chunk_received(
			&transfer_id,
			chunk_index,
			bytes_read as u64,
		)?;

		bytes_transferred += bytes_read as u64;
		if let Some(callback) = progress_callback {
			callback(bytes_transferred, total_size);
		}

		chunk_index += 1;

		if chunk_index == 1 || chunk_index % 100 == 0 || chunk_index == total_chunks as u32 {
			ctx.log(format!(
				"Sent chunk {}/{} ({} bytes total)",
				chunk_index, total_chunks, bytes_transferred
			));
		}

		tokio::task::yield_now().await;
	}

	if bytes_transferred != total_size {
		return Err(changed());
	}

	ctx.log(format!(
		"All {} chunks sent, sending completion message",
		chunk_index
	));

	// Full blake3 of the sent bytes; the receiver hashes the landed file the same way.
	let final_checksum = file_hasher.finalize().to_hex().to_string();
	let completion_message =
		crate::service::network::protocol::file_transfer::FileTransferMessage::TransferComplete {
			transfer_id,
			final_checksum,
			total_bytes: bytes_transferred,
		};

	let completion_data = rmp_serde::to_vec(&completion_message)?;

	send_stream.write_u8(0).await?;
	send_stream
		.write_all(&(completion_data.len() as u32).to_be_bytes())
		.await?;
	send_stream.write_all(&completion_data).await?;
	send_stream.flush().await?;

	ctx.log(format!(
		"Completion message sent, waiting for final acknowledgment from receiver"
	));

	send_stream
		.finish()
		.map_err(|e| anyhow::anyhow!("Failed to finish stream: {}", e))?;

	ctx.log("Waiting for TransferFinalAck from receiver...".to_string());

	let mut msg_type = [0u8; 1];
	recv_stream.read_exact(&mut msg_type).await?;

	if msg_type[0] != 0 {
		return Err(anyhow::anyhow!("Unexpected response type: {}", msg_type[0]));
	}

	let msg_buf = next_frame(&mut recv_stream, frame::MAX_MESSAGE).await?;

	let ack_message: crate::service::network::protocol::file_transfer::FileTransferMessage =
		rmp_serde::from_slice(&msg_buf)?;

	let mut landed_as = None;
	match ack_message {
		crate::service::network::protocol::file_transfer::FileTransferMessage::TransferFinalAck { transfer_id: ack_id } => {
			if ack_id != transfer_id {
				return Err(anyhow::anyhow!("Received ack for wrong transfer: expected {}, got {}", transfer_id, ack_id));
			}
			ctx.log("Received TransferFinalAck from receiver - transfer confirmed!".to_string());
		}
		crate::service::network::protocol::file_transfer::FileTransferMessage::TransferLandedAs { transfer_id: ack_id, path } if ack_id == transfer_id => {
			ctx.log(format!("The receiver confirmed the transfer as {path}"));
			landed_as = Some(path);
		}
		crate::service::network::protocol::file_transfer::FileTransferMessage::TransferError { error_type, message, .. } => {
			return Err(ReceiverRefused { error_type, message }.into());
		}
		_ => {
			return Err(anyhow::anyhow!("Expected TransferFinalAck, got different message type"));
		}
	}

	// Only mark completed after receiver confirms to detect network failures.
	file_transfer_protocol.update_session_state(
		&transfer_id,
		crate::service::network::protocol::file_transfer::TransferState::Completed,
	)?;

	ctx.log(format!(
		"File streaming completed and acknowledged: {} chunks, {} bytes sent to device {}",
		chunk_index, bytes_transferred, destination_device_id
	));

	// Signal file completion to aggregator
	if let Some(callback) = progress_callback {
		callback(bytes_transferred, u64::MAX);
	}

	Ok(landed_as)
}

#[cfg(test)]
mod tests {
	use super::verify_written_file;

	/// The fast copy compared the two files after the rename, when the old one was gone.
	#[tokio::test]
	async fn a_damaged_fast_copy_does_not_take_the_place_of_the_old_file() {
		let dir = tempfile::tempdir().unwrap();
		let [source, destination] = ["source", "destination"].map(|name| dir.path().join(name));
		let partial = super::partial_path(&destination);
		std::fs::write(&source, "content").unwrap();
		std::fs::write(&destination, "old").unwrap();
		std::fs::write(&partial, "contenT").unwrap();
		let error = super::publish_fast_copy(&source, &partial, &destination, true)
			.await
			.unwrap_err();
		assert!(error.to_string().contains("verification"), "{error}");
		assert_eq!(std::fs::read(&destination).unwrap(), b"old");

		std::fs::write(&partial, "content").unwrap();
		super::publish_fast_copy(&source, &partial, &destination, true)
			.await
			.unwrap();
		assert_eq!(std::fs::read(&destination).unwrap(), b"content");
		assert!(!partial.exists());
	}

	#[cfg(unix)]
	#[tokio::test]
	async fn selected_dangling_link_is_copied_without_following_it() {
		use std::os::unix::fs::symlink;

		let dir = tempfile::tempdir().unwrap();
		let source = dir.path().join("source");
		let destination = dir.path().join("nested/destination");
		symlink("../missing", &source).unwrap();
		let bytes = super::copy_selected_link(&source, &destination)
			.await
			.unwrap();
		assert!(bytes.is_some());
		assert_eq!(
			std::fs::read_link(destination).unwrap(),
			std::path::Path::new("../missing")
		);
	}

	#[cfg(unix)]
	#[tokio::test]
	async fn selected_link_replaces_file_without_touching_link_target() {
		use std::os::unix::fs::symlink;

		let dir = tempfile::tempdir().unwrap();
		let source = dir.path().join("source");
		let destination = dir.path().join("destination");
		let target = dir.path().join("target");
		std::fs::write(&target, b"target content").unwrap();
		std::fs::write(&destination, b"old content").unwrap();
		symlink("target", &source).unwrap();
		super::copy_selected_link(&source, &destination)
			.await
			.unwrap();
		assert_eq!(
			std::fs::read_link(destination).unwrap(),
			std::path::Path::new("target")
		);
		assert_eq!(std::fs::read(target).unwrap(), b"target content");
	}

	#[cfg(unix)]
	#[tokio::test]
	async fn selected_regular_file_is_left_for_the_regular_copy_path() {
		let dir = tempfile::tempdir().unwrap();
		let source = dir.path().join("source");
		let destination = dir.path().join("destination");
		std::fs::write(&source, b"content").unwrap();
		assert!(super::copy_selected_link(&source, &destination)
			.await
			.unwrap()
			.is_none());
		assert!(!destination.exists());
	}

	#[cfg(unix)]
	#[tokio::test]
	async fn failed_link_publication_removes_temporary_link() {
		use std::os::unix::fs::symlink;

		let dir = tempfile::tempdir().unwrap();
		let source = dir.path().join("source");
		let destination = dir.path().join("destination");
		symlink("missing", &source).unwrap();
		std::fs::create_dir(&destination).unwrap();
		assert!(super::copy_selected_link(&source, &destination)
			.await
			.is_err());
		assert!(destination.is_dir());
		assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 2);
	}

	#[tokio::test]
	async fn written_file_check_reads_the_destination_back() {
		let dir = tempfile::tempdir().unwrap();
		let path = dir.path().join("copy.bin");
		tokio::fs::write(&path, b"expected bytes").await.unwrap();
		verify_written_file(&path, blake3::hash(b"expected bytes"))
			.await
			.unwrap();

		// A destination that differs from what was sent fails and is removed.
		tokio::fs::write(&path, b"corrupted bytes").await.unwrap();
		let error = verify_written_file(&path, blake3::hash(b"expected bytes"))
			.await
			.unwrap_err();
		assert_eq!(error.kind(), std::io::ErrorKind::InvalidData);
		assert!(!path.exists());
	}
}
