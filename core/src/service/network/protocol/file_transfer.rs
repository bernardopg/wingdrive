//! File transfer protocol for cross-device file operations

use super::folder_tree::{self, portable, FolderTree};
use super::frame::{self, FrameError, MAX_FOLDER_ITEMS, MAX_FOLDER_LIST, MAX_MESSAGE};
use super::incoming_copy::{CopyKey, IncomingCopies, IncomingCopy, SharedCopy};
use super::staged_receive::{self, StagedReceive};
use crate::ops::files::{copy::landing::Landing, journal::Journal};
use crate::service::network::utils::logging::NetworkLogger;
use crate::service::network::{NetworkingError, Result};
use crate::service::wingdrop::{WingdropError, WingdropState, WriteGrant};
use async_trait::async_trait;
use iroh::EndpointId;
use serde::{Deserialize, Serialize};
use std::{
	collections::HashMap,
	path::{Path, PathBuf},
	sync::{Arc, RwLock},
	time::{Duration, SystemTime},
};
use tokio::{fs::File, io::AsyncReadExt};
use uuid::Uuid;

// Encryption imports
use chacha20poly1305::{
	aead::{Aead, Generate, KeyInit},
	ChaCha20Poly1305, Nonce,
};
use hkdf::Hkdf;
use sha2::Sha256;

/// How many chunks of a pull go out between two checks that the peer may still
/// read the file: 16 MiB with the default chunk size.
const ACCESS_CHECK_CHUNKS: u32 = 256;

/// Why a file of a copy is refused that this device forgot.
const COPY_UNKNOWN: &str = "This device does not know the copy any more. Start the copy again";

/// Why nothing can be set aside without a library.
const NO_HISTORY: &str =
	"What is there cannot be set aside, because no library is open on that device to remember it";

/// Offset between chunks of a push.
const PUSH_CHUNK_SIZE: u64 = 64 * 1024;

/// Session keys for device-to-device encryption
#[derive(Debug, Clone)]
pub struct SessionKeys {
	pub send_key: Vec<u8>,    // 32-byte HKDF-derived send key
	pub receive_key: Vec<u8>, // 32-byte HKDF-derived receive key
}

/// File transfer protocol handler
pub struct FileTransferProtocolHandler {
	/// Active transfer sessions
	sessions: Arc<RwLock<HashMap<Uuid, TransferSession>>>,
	/// Partials for pushes this device is receiving, keyed by transfer id.
	/// Removing an entry without committing it deletes the partial.
	staged: Arc<std::sync::Mutex<HashMap<Uuid, StagedReceive>>>,
	/// The copies that paired devices write here
	copies: IncomingCopies,
	/// Protocol configuration
	config: TransferConfig,
	/// Device registry for session keys
	device_registry:
		Option<Arc<tokio::sync::RwLock<crate::service::network::device::DeviceRegistry>>>,
	/// Logger for protocol operations
	logger: Arc<dyn NetworkLogger>,
	/// Allowed paths for file transfers (indexed locations).
	/// File writes are restricted to these directories for security.
	allowed_paths: Arc<RwLock<Vec<PathBuf>>>,
	/// Core context for dynamic location lookup (if available).
	core_context: Option<std::sync::Arc<crate::context::CoreContext>>,
}

/// Configuration for file transfers
#[derive(Debug, Clone)]
pub struct TransferConfig {
	/// Default chunk size for file streaming
	pub chunk_size: u32,
	/// Maximum concurrent transfers
	pub max_concurrent_transfers: u32,
	/// Transfer timeout
	pub transfer_timeout: Duration,
	/// Enable integrity verification
	pub verify_checksums: bool,
}

impl Default for TransferConfig {
	fn default() -> Self {
		Self {
			chunk_size: 64 * 1024, // 64KB chunks
			max_concurrent_transfers: 10,
			transfer_timeout: Duration::from_secs(300), // 5 minutes
			verify_checksums: true,
		}
	}
}

/// Active transfer session
#[derive(Debug, Clone)]
pub struct TransferSession {
	pub id: Uuid,
	pub file_metadata: FileMetadata,
	pub mode: TransferMode,
	pub state: TransferState,
	pub created_at: SystemTime,
	/// When the transfer ended, while it is over
	pub ended_at: Option<SystemTime>,
	pub bytes_transferred: u64,
	pub chunks_received: Vec<u32>,
	pub source_device: Option<Uuid>,
	pub destination_device: Option<Uuid>,
	pub destination_path: String,
	/// The accepted Wingdrop this file belongs to
	pub wingdrop: Option<WriteGrant>,
	/// The copy this file belongs to
	pub(crate) copy: Option<SharedCopy>,
}

impl TransferSession {
	fn set_state(&mut self, state: TransferState) {
		let goes_on = matches!(state, TransferState::Pending | TransferState::Active);
		self.ended_at = (!goes_on).then(SystemTime::now);
		self.state = state;
	}
}

/// Transfer state machine
#[derive(Debug, Clone, PartialEq)]
pub enum TransferState {
	/// Waiting for transfer to be accepted
	Pending,
	/// Transfer in progress
	Active,
	/// Transfer completed successfully
	Completed,
	/// Transfer failed
	Failed(String),
	/// Transfer cancelled
	Cancelled,
}

/// Transfer modes for different use cases
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum TransferMode {
	/// Trusted device copy (automatic, uses session keys)
	TrustedCopy,
	/// Ephemeral sharing (requires consent, uses ephemeral keys)
	EphemeralShare {
		ephemeral_pubkey: [u8; 32],
		sender_identity: String,
	},
}

/// File metadata for transfer operations
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FileMetadata {
	pub name: String,
	pub size: u64,
	pub modified: Option<SystemTime>,
	pub is_directory: bool,
	pub checksum: Option<String>, // ContentHashGenerator hash
	pub mime_type: Option<String>,
}

/// Universal message types for file operations
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum FileTransferMessage {
	/// Request to initiate file transfer (PUSH: sender → receiver)
	TransferRequest {
		transfer_id: Uuid,
		file_metadata: FileMetadata,
		transfer_mode: TransferMode,
		chunk_size: u32,
		total_chunks: u32,
		destination_path: String,
	},

	/// Response to transfer request
	TransferResponse {
		transfer_id: Uuid,
		accepted: bool,
		reason: Option<String>,
		supported_resume: bool,
	},

	/// File data chunk
	FileChunk {
		transfer_id: Uuid,
		chunk_index: u32,
		data: Vec<u8>,            // Encrypted data
		nonce: [u8; 12],          // ChaCha20-Poly1305 nonce
		chunk_checksum: [u8; 32], // Checksum of original (unencrypted) data
	},

	/// Acknowledge received chunk
	ChunkAck {
		transfer_id: Uuid,
		chunk_index: u32,
		next_expected: u32,
	},

	/// Transfer completion notification
	TransferComplete {
		transfer_id: Uuid,
		/// Hex blake3 of every file byte (`ContentHashGenerator::generate_integrity_hash`).
		/// Empty when the sender could not compute it.
		final_checksum: String,
		total_bytes: u64,
	},

	/// Transfer error or cancellation
	TransferError {
		transfer_id: Uuid,
		error_type: TransferErrorType,
		message: String,
		recoverable: bool,
	},

	/// Final acknowledgment from receiver after getting TransferComplete
	TransferFinalAck {
		transfer_id: Uuid,
	},

	/// Request to pull a file from remote device (PULL: requester ← source)
	PullRequest {
		/// Unique identifier for this transfer
		transfer_id: Uuid,
		/// The path on the remote device to pull from
		source_path: PathBuf,
		/// The device ID making the request
		requested_by: Uuid,
	},

	/// Response to a pull request
	PullResponse {
		transfer_id: Uuid,
		/// File metadata if accepted
		file_metadata: Option<FileMetadata>,
		/// Whether the pull was accepted
		accepted: bool,
		/// Error message if rejected
		error: Option<String>,
	},
	DigestRequest {
		source_path: PathBuf,
	},
	DigestResponse {
		sha256: Option<String>,
	},
	/// Makes the folders of a copied folder, before its files arrive (PUSH)
	CreateFolders {
		root: String,
		/// Relative to `root`, with `/`, each after the one that holds it
		#[serde(deserialize_with = "frame::folder_items")]
		folders: Vec<String>,
	},
	CreateFoldersResponse {
		error: Option<String>,
	},
	/// Which of these destinations exist, so that a copy does not replace one unasked
	TargetsRequest {
		#[serde(deserialize_with = "frame::folder_items")]
		paths: Vec<String>,
	},
	TargetsResponse {
		taken: Vec<bool>,
	},
	/// Answers a `PullRequest` for a folder. The requester pulls each file.
	FolderContents {
		transfer_id: Uuid,
		/// Relative to the folder, with `/`, each after the one that holds it
		#[serde(deserialize_with = "frame::folder_items")]
		folders: Vec<String>,
		#[serde(deserialize_with = "frame::folder_items")]
		files: Vec<String>,
		/// Links, special files and names that are not valid UTF-8, which are not sent
		#[serde(default)]
		left_out: usize,
	},
	/// A step of a copy of selected items (PUSH). It carries what no single file can say.
	/// WingDrive 3.20 and older skip it, and close the stream without an answer.
	Copy {
		copy_id: Uuid,
		step: CopyStep,
	},
	CopyAnswer(CopyAnswer),
	/// Instead of `TransferFinalAck`, for a file of a copy that got another name
	TransferLandedAs {
		transfer_id: Uuid,
		path: String,
	},
}

/// What a device that copies something here says about the copy.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum CopyStep {
	/// Starts a copy into `folder`, or goes on with it. `landed` names the items in there that
	/// an earlier run finished.
	Open {
		folder: String,
		#[serde(deserialize_with = "frame::folder_items")]
		landed: Vec<String>,
	},
	/// More names for `Open`, which takes only so many.
	Landed {
		#[serde(deserialize_with = "frame::folder_items")]
		names: Vec<String>,
	},
	/// Asks for the place of a selected item. With `replace`, an item that is there goes, also
	/// one of another kind. `item` is a number that grows with every item.
	Begin {
		item: u64,
		path: String,
		folder: bool,
		replace: bool,
	},
	/// What follows on this stream belongs to the item that began. Has no answer.
	Continue,
	/// The item arrived whole, or what it was to replace has to come back. A single file that
	/// arrived ends with its transfer. An item whose `Begin` got no answer ends with this as
	/// well, and a `Begin` that comes later is refused.
	End { item: u64, arrived: bool },
	/// The job is over, and nothing more of the copy comes.
	Close,
}

/// The answer to a [`CopyStep`], and to `CreateFolders` when folders became one.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum CopyAnswer {
	/// The item goes to `path`, which is another name when the copy has the wanted one already.
	Ready {
		path: String,
	},
	/// Something from before the copy is there and stays.
	Taken,
	/// This device restarted, forgot the copy or never heard of it.
	Unknown,
	Refused {
		reason: String,
	},
	/// Folders that are one with another folder of the copy here: the wanted path and the real
	/// one.
	Merged {
		folders: Vec<(String, String)>,
	},
	/// The item, or the copy, is over.
	Ended,
	/// As `Ended`. What was set aside is back, and nothing of the item is left.
	PutBack,
	/// As `Ended`. What was set aside is not back. The undo history has it.
	InHistory,
}

/// Types of transfer errors
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum TransferErrorType {
	NetworkError,
	FileSystemError,
	PermissionDenied,
	InsufficientSpace,
	ChecksumMismatch,
	Timeout,
	Cancelled,
	ProtocolError,
	PathNotFound,
	AccessDenied,
}

/// Transfer direction for cross-device operations
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransferDirection {
	/// Local source -> Remote destination (existing PUSH behavior)
	Push,
	/// Remote source -> Local destination (new PULL behavior)
	Pull,
}

impl FileTransferProtocolHandler {
	/// Create a new file transfer protocol handler
	pub fn new(config: TransferConfig, logger: Arc<dyn NetworkLogger>) -> Self {
		Self {
			sessions: Arc::new(RwLock::new(HashMap::new())),
			staged: Arc::new(std::sync::Mutex::new(HashMap::new())),
			copies: IncomingCopies::default(),
			config,
			device_registry: None,
			logger,
			allowed_paths: Arc::new(RwLock::new(Vec::new())),
			core_context: None,
		}
	}

	/// The start of a checksum, for logs. It comes from the peer, so nothing
	/// says it is hexadecimal or even ASCII.
	fn short_checksum(checksum: &str) -> String {
		match checksum.get(..16) {
			Some(start) if checksum.len() > 16 => format!("{start}..."),
			_ => checksum.to_string(),
		}
	}

	/// Helper function to create a truncated version of FileTransferMessage for logging
	fn truncate_message_for_logging(message: &FileTransferMessage) -> String {
		match message {
			FileTransferMessage::TransferRequest {
				transfer_id,
				file_metadata,
				transfer_mode,
				chunk_size,
				total_chunks,
				destination_path,
			} => {
				format!("TransferRequest {{ transfer_id: {}, file_metadata: FileMetadata {{ name: \"{}\", size: {}, is_directory: {}, checksum: {:?}, .. }}, transfer_mode: {:?}, chunk_size: {}, total_chunks: {}, destination_path: \"{}\" }}",
					transfer_id, file_metadata.name, file_metadata.size, file_metadata.is_directory,
					file_metadata.checksum.as_ref().map(|c| c.get(..16).unwrap_or(c)).unwrap_or("None"),
					transfer_mode, chunk_size, total_chunks, destination_path)
			}
			FileTransferMessage::FileChunk {
				transfer_id,
				chunk_index,
				data,
				nonce,
				chunk_checksum,
			} => {
				format!("FileChunk {{ transfer_id: {}, chunk_index: {}, data: [{} bytes], nonce: [{} bytes], chunk_checksum: [{} bytes] }}",
					transfer_id, chunk_index, data.len(), nonce.len(), chunk_checksum.len())
			}
			FileTransferMessage::TransferComplete {
				transfer_id,
				final_checksum,
				total_bytes,
			} => {
				format!("TransferComplete {{ transfer_id: {}, final_checksum: \"{}\", total_bytes: {} }}",
					transfer_id,
					Self::short_checksum(final_checksum),
					total_bytes)
			}
			FileTransferMessage::TransferResponse {
				transfer_id,
				accepted,
				reason,
				supported_resume,
			} => {
				format!("TransferResponse {{ transfer_id: {}, accepted: {}, reason: {:?}, supported_resume: {} }}",
					transfer_id, accepted, reason, supported_resume)
			}
			FileTransferMessage::ChunkAck {
				transfer_id,
				chunk_index,
				next_expected,
			} => {
				format!(
					"ChunkAck {{ transfer_id: {}, chunk_index: {}, next_expected: {} }}",
					transfer_id, chunk_index, next_expected
				)
			}
			FileTransferMessage::TransferError {
				transfer_id,
				error_type,
				message,
				recoverable,
			} => {
				format!("TransferError {{ transfer_id: {}, error_type: {:?}, message: \"{}\", recoverable: {} }}",
					transfer_id, error_type, message, recoverable)
			}
			FileTransferMessage::TransferFinalAck { transfer_id } => {
				format!("TransferFinalAck {{ transfer_id: {} }}", transfer_id)
			}
			FileTransferMessage::PullRequest {
				transfer_id,
				source_path,
				requested_by,
			} => {
				format!(
					"PullRequest {{ transfer_id: {}, source_path: \"{}\", requested_by: {} }}",
					transfer_id,
					source_path.display(),
					requested_by
				)
			}
			FileTransferMessage::PullResponse {
				transfer_id,
				file_metadata,
				accepted,
				error,
			} => {
				format!(
					"PullResponse {{ transfer_id: {}, file_metadata: {:?}, accepted: {}, error: {:?} }}",
					transfer_id,
					file_metadata.as_ref().map(|m| &m.name),
					accepted,
					error
				)
			}
			FileTransferMessage::DigestRequest { .. } => "DigestRequest".into(),
			FileTransferMessage::DigestResponse { .. } => "DigestResponse".into(),
			FileTransferMessage::CreateFolders { root, folders } => {
				format!(
					"CreateFolders {{ root: \"{root}\", folders: {} }}",
					folders.len()
				)
			}
			FileTransferMessage::CreateFoldersResponse { error } => {
				format!("CreateFoldersResponse {{ error: {error:?} }}")
			}
			FileTransferMessage::TargetsRequest { paths } => {
				format!("TargetsRequest {{ paths: {} }}", paths.len())
			}
			FileTransferMessage::TargetsResponse { .. } => "TargetsResponse".into(),
			FileTransferMessage::FolderContents { folders, files, .. } => format!(
				"FolderContents {{ folders: {}, files: {} }}",
				folders.len(),
				files.len()
			),
			FileTransferMessage::Copy { copy_id, step } => {
				let step = match step {
					CopyStep::Open { landed, .. } => format!("Open {{ landed: {} }}", landed.len()),
					CopyStep::Landed { names } => format!("Landed {{ names: {} }}", names.len()),
					step => format!("{step:?}"),
				};
				format!("Copy {{ copy_id: {copy_id}, step: {step} }}")
			}
			FileTransferMessage::CopyAnswer(answer) => format!("CopyAnswer({answer:?})"),
			FileTransferMessage::TransferLandedAs { transfer_id, path } => {
				format!("TransferLandedAs {{ transfer_id: {transfer_id}, path: \"{path}\" }}")
			}
		}
	}

	/// Set the device registry for session key lookup
	pub fn set_device_registry(
		&mut self,
		device_registry: Arc<tokio::sync::RwLock<crate::service::network::device::DeviceRegistry>>,
	) {
		self.device_registry = Some(device_registry);
	}

	/// Set the allowed paths for file transfers.
	/// Only paths under these directories will be accepted for read/write operations.
	/// This is a critical security measure to prevent arbitrary file access.
	pub fn set_allowed_paths(&self, paths: Vec<PathBuf>) {
		let mut allowed = self.allowed_paths.write().unwrap();
		*allowed = paths;
	}

	/// Add a single allowed path.
	pub fn add_allowed_path(&self, path: PathBuf) {
		let mut allowed = self.allowed_paths.write().unwrap();
		if !allowed.iter().any(|p| p == &path) {
			allowed.push(path);
		}
	}

	/// Set the core context for dynamic location lookup.
	/// This enables the handler to query registered locations from all libraries.
	pub fn set_context(&mut self, context: std::sync::Arc<crate::context::CoreContext>) {
		self.core_context = Some(context);
	}

	/// The journal that names open partials, when a data directory is known.
	fn receive_journal(&self) -> Option<PathBuf> {
		self.core_context
			.as_ref()
			.map(|context| context.data_dir.join(staged_receive::JOURNAL_DIR))
	}

	/// Remove partials that receives killed with an earlier process left.
	///
	/// Call this once, before the handler is registered, so no receive of
	/// this process has written a journal entry yet.
	pub async fn sweep_abandoned_receives(&self) {
		if let Some(journal) = self.receive_journal() {
			staged_receive::sweep(&journal).await;
		}
	}

	/// Open a partial beside `destination` for a file arriving from a peer.
	pub(crate) async fn stage_receive(&self, destination: &Path) -> std::io::Result<StagedReceive> {
		StagedReceive::create(destination, self.receive_journal().as_deref()).await
	}

	/// Stage a push this device has accepted, so its chunks have a file to land in.
	async fn stage_push(
		&self,
		transfer_id: Uuid,
		destination: &Path,
		grant: Option<&WriteGrant>,
	) -> Result<()> {
		let staged = match self.wingdrop().zip(grant.cloned()) {
			Some((state, grant)) => StagedReceive::of_wingdrop(state, grant).await,
			None => self.stage_receive(destination).await,
		}
		.map_err(|e| {
			NetworkingError::file_system_error(format!("Failed to stage received file: {}", e))
		})?;
		let mut receives = self.staged.lock().unwrap();
		match receives.entry(transfer_id) {
			std::collections::hash_map::Entry::Vacant(entry) => {
				entry.insert(staged);
			}
			std::collections::hash_map::Entry::Occupied(_) => {
				return Err(NetworkingError::Protocol("Transfer already active".into()));
			}
		}
		Ok(())
	}

	/// Verify a received push and move it to its destination.
	///
	/// The partial must hold exactly `total_bytes` and hash to
	/// `final_checksum` when verification is enabled. Only then is it
	/// renamed over the destination. On any failure the partial is removed and
	/// the destination is left as it was.
	///
	/// Returns the place of a file that got another name.
	async fn finish_push(
		&self,
		transfer_id: Uuid,
		final_checksum: &str,
		total_bytes: u64,
	) -> Result<Option<PathBuf>> {
		let result = self
			.verify_and_commit_push(transfer_id, final_checksum, total_bytes)
			.await;
		match &result {
			Ok(_) => self.update_session_state(&transfer_id, TransferState::Completed)?,
			Err(e) => {
				let _ =
					self.update_session_state(&transfer_id, TransferState::Failed(e.to_string()));
			}
		}
		result
	}

	async fn verify_and_commit_push(
		&self,
		transfer_id: Uuid,
		final_checksum: &str,
		total_bytes: u64,
	) -> Result<Option<PathBuf>> {
		let session = self
			.get_session(&transfer_id)
			.ok_or_else(|| NetworkingError::transfer_not_found_error(transfer_id))?;
		let destination = PathBuf::from(session.destination_path);
		let wingdrop = self.wingdrop().zip(session.wingdrop);
		if let Some((state, grant)) = &wingdrop {
			state
				.check_grant(grant)
				.map_err(|e| NetworkingError::Protocol(e.to_string()))?;
		}
		let staged = self
			.staged
			.lock()
			.unwrap()
			.remove(&transfer_id)
			.ok_or_else(|| NetworkingError::transfer_not_found_error(transfer_id))?;

		let active = session.source_device.is_some_and(|sender| {
			wingdrop.is_some()
				|| self
					.wingdrop()
					.is_none_or(|state| !state.is_revoked(sender, &destination))
		});
		if !active {
			return Err(NetworkingError::Protocol(
				"Receive is no longer active".into(),
			));
		}
		let verified = self
			.verify_push(
				staged.path(),
				session.file_metadata.size,
				final_checksum,
				total_bytes,
			)
			.await;
		if let Err(error) = verified {
			// Continuing it would only fail again.
			if let Some((state, grant)) = wingdrop {
				let _ = tokio::task::spawn_blocking(move || state.discard_partial(&grant)).await;
			}
			return Err(error);
		}

		if let Some((state, grant)) = &wingdrop {
			let (state, grant) = (state.clone(), grant.clone());
			// Something else has the name now, so continuing cannot help.
			run_blocking(move || {
				state
					.claim_destination(&grant)
					.inspect_err(|_| state.discard_partial(&grant))
			})
			.await?;
		}
		let not_moved = |e: std::io::Error| {
			NetworkingError::file_system_error(format!(
				"Failed to move received file into place: {e}"
			))
		};
		if let (None, Some(copy)) = (&wingdrop, &session.copy) {
			let mut copy = copy.lock().await;
			let aside = self.journal_for_aside(session.source_device, &destination, copy.id());
			let landed = copy
				.land(staged, &destination, aside)
				.await
				.map_err(not_moved)?;
			let renamed = landed.file_name() != destination.file_name();
			return Ok(renamed.then_some(landed));
		}
		if wingdrop.is_none() && is_folder(&destination).await {
			return Err(NetworkingError::Protocol(older_sender(
				&destination,
				"folder",
				"file",
			)));
		}
		let committed = staged.commit(&destination).await.map_err(not_moved);
		let Some((state, grant)) = wingdrop else {
			return committed.map(|()| None);
		};
		// The drop may have been cancelled while the file was moving.
		let landed = committed.and_then(|()| {
			state
				.file_landed(&grant)
				.map_err(|e| NetworkingError::Protocol(e.to_string()))
		});
		if landed.is_err() {
			let _ = tokio::task::spawn_blocking(move || state.discard_file(&grant)).await;
		} else if let Some(context) = &self.core_context {
			// A sandboxed inbox may have no filesystem watcher. A folder drop also adds
			// its top-level directory to the inbox.
			if let Some(inbox) = grant.destination.parent() {
				for parent in grant
					.path
					.ancestors()
					.skip(1)
					.take_while(|p| p.starts_with(inbox))
				{
					context.ephemeral_cache().invalidate_path(parent);
				}
			}
		}
		landed.map(|()| None)
	}

	/// Compares a complete partial with what the sender announced.
	async fn verify_push(
		&self,
		partial: &Path,
		size: u64,
		final_checksum: &str,
		total_bytes: u64,
	) -> Result<()> {
		let landed = tokio::fs::metadata(partial)
			.await
			.map_err(|e| NetworkingError::file_system_error(e.to_string()))?
			.len();
		if landed != total_bytes || landed != size {
			return Err(NetworkingError::Protocol(format!(
				"Size mismatch: expected {} bytes, received {}",
				size, landed
			)));
		}
		if !self.config.verify_checksums {
			return Ok(());
		}
		if final_checksum.is_empty() {
			return Err(NetworkingError::Protocol("Missing final checksum".into()));
		}
		let received_checksum = self.calculate_integrity_checksum(partial).await?;
		if received_checksum != final_checksum {
			return Err(NetworkingError::Protocol(format!(
				"Final checksum mismatch: expected {}, got {}",
				final_checksum, received_checksum
			)));
		}
		tracing::debug!("File checksum verified: {}", received_checksum);
		Ok(())
	}

	/// The Wingdrops of this device, when the core is attached.
	fn wingdrop(&self) -> Option<Arc<WingdropState>> {
		self.core_context.as_ref().map(|ctx| ctx.wingdrop.clone())
	}

	/// Get all allowed paths by combining static allowed_paths with dynamic locations.
	/// This queries all libraries for their registered locations asynchronously.
	async fn get_all_allowed_paths(&self) -> Vec<PathBuf> {
		let mut paths = Vec::new();

		// Add statically configured allowed paths (clone to avoid holding lock across await)
		let static_paths = {
			let allowed = self.allowed_paths.read().unwrap();
			allowed.clone()
		};

		paths.extend(static_paths);

		// Add dynamic location paths from all libraries via CoreContext
		if let Some(ctx) = &self.core_context {
			let library_manager_guard = ctx.library_manager.read().await;
			if let Some(library_manager) = library_manager_guard.as_ref() {
				// Get all active libraries
				let library_list = library_manager.list().await;
				for library in library_list {
					// Get locations for this library using LocationManager
					let location_manager =
						crate::location::LocationManager::new((*ctx.events).clone());
					if let Ok(locations) = location_manager.list_locations(&library).await {
						for loc in locations {
							paths.push(loc.path.clone());
						}
					}
				}
			}
		}

		paths
	}

	/// Decides whether `device_id` may write a file of `size` bytes at `path`:
	/// one of its accepted Wingdrops covers it, or it is inside a library
	/// location. Returns where to write.
	///
	/// Wingdrops come first. Their folder is often inside a location as well,
	/// where nothing would hold the sender to what the user accepted.
	async fn authorize_write(
		&self,
		device_id: Uuid,
		path: &Path,
		size: u64,
	) -> Result<(PathBuf, Option<WriteGrant>)> {
		let refused =
			|why: String| NetworkingError::Protocol(format!("Destination path not allowed: {why}"));
		if let Some(state) = self.wingdrop() {
			if state.is_revoked(device_id, path) {
				return Err(refused("this Wingdrop was cancelled".to_string()));
			}
			let target = path.to_path_buf();
			let grant =
				tokio::task::spawn_blocking(move || state.begin_file(device_id, &target, size))
					.await
					.map_err(|e| NetworkingError::Protocol(e.to_string()))?;
			if let Some(grant) = grant {
				let grant = grant.map_err(|e| refused(e.to_string()))?;
				return Ok((grant.path.clone(), Some(grant)));
			}
		}
		if self.is_path_allowed(path).await {
			return Ok((path.to_path_buf(), None));
		}
		Err(refused(path.display().to_string()))
	}

	/// The paired device behind a node, if any.
	async fn paired_device(&self, node_id: EndpointId) -> Option<Uuid> {
		let registry = self.device_registry.as_ref()?.read().await;
		registry
			.paired_peer_by_node(node_id)
			.map(|peer| peer.device_id)
	}

	/// Writes one message as the answer on a stream.
	async fn answer(
		send: &mut (dyn tokio::io::AsyncWrite + Send + Unpin),
		message: &FileTransferMessage,
	) -> Result<()> {
		use tokio::io::AsyncWriteExt;

		let failed = |e: &dyn std::fmt::Display| {
			NetworkingError::Protocol(format!("Failed to write the answer: {e}"))
		};
		let limit = Self::answer_limit(message);
		let message = rmp_serde::to_vec(message).map_err(|e| failed(&e))?;
		// Checked before the type byte: the caller answers with the error instead.
		frame::check_size(&message, limit)?;
		send.write_u8(0).await.map_err(|e| failed(&e))?;
		frame::write_frame(send, &message, limit)
			.await
			.map_err(|e| failed(&e))
	}

	/// Lists a folder for the device that copies it, unless it holds more than that
	/// device accepts.
	fn folder_contents(transfer_id: Uuid, tree: &FolderTree) -> Result<FileTransferMessage> {
		if tree.folders.len().max(tree.files.len()) > MAX_FOLDER_ITEMS {
			return Err(NetworkingError::Protocol(format!(
				"The folder holds more than {MAX_FOLDER_ITEMS} files or folders. Copy the folders in it one by one"
			)));
		}
		let names = |paths: &[PathBuf]| paths.iter().map(|p| portable(p)).collect();
		Ok(FileTransferMessage::FolderContents {
			transfer_id,
			folders: names(&tree.folders),
			files: names(&tree.files),
			left_out: tree.left_out,
		})
	}

	/// Largest answer of this kind, for the side that sends it.
	fn answer_limit(message: &FileTransferMessage) -> usize {
		match message {
			FileTransferMessage::FolderContents { .. } => MAX_FOLDER_LIST,
			_ => MAX_MESSAGE,
		}
	}

	/// Makes `root` and `folders` below it for a folder that a paired device
	/// copies here. Folders that exist stay as they are.
	async fn create_folders(
		&self,
		device: Uuid,
		landing: &mut Landing,
		root: &Path,
		folders: &[String],
	) -> Result<()> {
		let refused = |path: &Path| NetworkingError::Protocol(not_allowed(path));
		let failed = |e: std::io::Error| {
			NetworkingError::file_system_error(format!("Could not make the folder {e}"))
		};
		self.check_copy(device, CopyAccess::Write, root)
			.await
			.map_err(NetworkingError::Protocol)?;
		landing.open(root).await.map_err(failed)?;
		let real_root = root.canonicalize().map_err(|_| refused(root))?;
		for relative in folders {
			let folder = folder_tree::inside(root, relative).ok_or_else(|| refused(root))?;
			// A link that is already there may lead out of the folder.
			let stays = folder
				.parent()
				.and_then(|parent| parent.canonicalize().ok())
				.is_some_and(|parent| parent.starts_with(&real_root));
			if !stays {
				return Err(refused(&folder));
			}
			landing.folder(&folder).await.map_err(failed)?;
		}
		Ok(())
	}

	/// Makes the folders of a copy and answers what became of them. Without `copy` the sender
	/// does not name its copies, and the folder stands for one.
	async fn folders_of_copy(
		&self,
		device: Uuid,
		copy: Option<&SharedCopy>,
		root: &str,
		folders: &[String],
	) -> FileTransferMessage {
		let root_path = Path::new(root);
		let is_named = copy.is_some();
		let copy = match copy {
			Some(copy) => copy.clone(),
			None => {
				let allowed = self.check_copy(device, CopyAccess::Write, root_path).await;
				if allowed.is_ok()
					&& tokio::fs::metadata(root_path)
						.await
						.is_ok_and(|meta| !meta.is_dir())
				{
					return FileTransferMessage::CreateFoldersResponse {
						error: Some(older_sender(root_path, "file", "folder")),
					};
				}
				let key = CopyKey::Folder(device, root_path.to_path_buf());
				match self.copies.get(&key) {
					// A folder with many others inside takes more than one request.
					Some(copy) if !copy.lock().await.has_started() => copy,
					_ => self.copies.insert(key, IncomingCopy::of_folder(root_path)),
				}
			}
		};
		let mut copy = copy.lock().await;
		let error = match copy.folder(root_path) {
			Some(landing) => {
				let known = landing.merged().len();
				let made = self.create_folders(device, landing, root_path, folders);
				match made.await {
					// An older sender does not know this answer.
					Ok(()) if is_named && landing.merged().len() > known => {
						let text = |path: &Path| path.to_string_lossy().into_owned();
						return FileTransferMessage::CopyAnswer(CopyAnswer::Merged {
							folders: landing.merged()[known..]
								.iter()
								.map(|(wanted, real)| (text(wanted), text(real)))
								.collect(),
						});
					}
					made => made.err().map(|e| e.to_string()),
				}
			}
			None => Some("This folder is not the item that began".to_string()),
		};
		if let Some(error) = &error {
			tracing::warn!(%device, %root, %error, "Could not make the folders of a copy");
		}
		FileTransferMessage::CreateFoldersResponse { error }
	}

	/// Follows a copy that a paired device makes here.
	async fn copy_step(&self, device: Uuid, copy_id: Uuid, step: CopyStep) -> CopyAnswer {
		let key = CopyKey::Named(device, copy_id);
		let refused = |reason: String| CopyAnswer::Refused { reason };
		// The words of the system stay here: they would tell what is there.
		let unreadable = |folder: &Path, error: std::io::Error| {
			tracing::warn!(%device, folder = %folder.display(), %error, "Could not open a copy");
			refused(format!("{} cannot be opened as a folder", folder.display()))
		};
		let known = self.copies.get(&key);
		match (step, known) {
			(CopyStep::Open { folder, landed }, earlier) => {
				let folder = PathBuf::from(folder);
				if let Err(reason) = self.check_copy(device, CopyAccess::Write, &folder).await {
					return refused(reason);
				}
				let Some(landed) = items_in(&folder, &landed) else {
					return refused(NO_NAME.into());
				};
				let mut copy = match IncomingCopy::open(copy_id, &folder, landed).await {
					Ok(copy) => copy,
					Err(e) => return unreadable(&folder, e),
				};
				if let Some(earlier) = earlier {
					copy.continue_from(&mut *earlier.lock().await);
				}
				self.copies.insert(key, copy);
				CopyAnswer::Ready {
					path: folder.to_string_lossy().into_owned(),
				}
			}
			(_, None) => CopyAnswer::Unknown,
			(CopyStep::Landed { names }, Some(copy)) => {
				let mut copy = copy.lock().await;
				let folder = copy.folder_of_items().to_path_buf();
				if let Err(reason) = self.check_copy(device, CopyAccess::Write, &folder).await {
					return refused(reason);
				}
				let Some(landed) = items_in(&folder, &names) else {
					return refused(NO_NAME.into());
				};
				match copy.add_landed(landed).await {
					Ok(()) => CopyAnswer::Ready {
						path: folder.to_string_lossy().into_owned(),
					},
					Err(e) => unreadable(&folder, e),
				}
			}
			(
				CopyStep::Begin {
					item,
					path,
					folder,
					replace,
				},
				Some(copy),
			) => {
				// Before anything else, so that the end of the item waits for all of this.
				let mut copy = copy.lock().await;
				let path = PathBuf::from(path);
				let access = if replace && !folder {
					CopyAccess::SetAside
				} else {
					CopyAccess::Write
				};
				if let Err(reason) = self.check_copy(device, access, &path).await {
					return refused(reason);
				}
				let aside = self.journal_for_aside(Some(device), &path, copy_id);
				copy.begin(item, path.clone(), folder, replace, aside)
					.await
					.unwrap_or_else(|e| refused(format!("{}: {e}", path.display())))
			}
			// Without a look at the access: what this device set aside has to come back also
			// when the other one may not write here any more.
			(CopyStep::End { item, arrived }, Some(copy)) => {
				copy.lock().await.end(item, arrived).await
			}
			(CopyStep::Close, Some(_)) => {
				self.copies.close(&key);
				self.clean_up_histories().await;
				CopyAnswer::Ended
			}
			(CopyStep::Continue, Some(_)) => refused("Nothing follows".into()),
		}
	}

	/// Decides what `device` may do at `path` with a copy. Every step of a copy, the folders of
	/// it and what it sets aside ask here and nowhere else.
	///
	/// The reason goes to the device. It says the same whatever is at the path.
	async fn check_copy(
		&self,
		device: Uuid,
		access: CopyAccess,
		path: &Path,
	) -> std::result::Result<(), String> {
		if !self.is_path_allowed(path).await {
			tracing::warn!(%device, path = %path.display(), "Refused a copy to a place that is not shared");
			return Err(not_allowed(path));
		}
		if access == CopyAccess::SetAside && self.is_shared_root(path).await {
			return Err(format!(
				"{} is a location of this device, and nothing can replace it",
				path.display()
			));
		}
		Ok(())
	}

	/// The undo journal for something at `path` that a copy of `device` sets aside, or why it
	/// has to stay.
	async fn journal_for_aside(
		&self,
		device: Option<Uuid>,
		path: &Path,
		copy_id: Uuid,
	) -> std::result::Result<Journal, String> {
		let device = device.ok_or_else(|| not_allowed(path))?;
		self.check_copy(device, CopyAccess::SetAside, path).await?;
		self.journal_for(path, copy_id)
			.await
			.ok_or_else(|| format!("{}: {NO_HISTORY}", path.display()))
	}

	/// The undo journal of the library that `path` belongs to, or of any open one, for what a
	/// copy replaces here. It lists the copy under the id that the sender gave it.
	async fn journal_for(&self, path: &Path, copy_id: Uuid) -> Option<Journal> {
		let context = self.core_context.as_ref()?;
		let libraries = self.open_libraries().await;
		let mut chosen = libraries.first()?;
		for library in &libraries {
			let locations = crate::location::LocationManager::new((*context.events).clone())
				.list_locations(library)
				.await
				.unwrap_or_default();
			if locations
				.iter()
				.any(|location| path.starts_with(&location.path))
			{
				chosen = library;
				break;
			}
		}
		Some(Journal::of_copy(chosen.jobs().database().conn(), copy_id).await)
	}

	async fn open_libraries(&self) -> Vec<Arc<crate::library::Library>> {
		let Some(context) = &self.core_context else {
			return Vec::new();
		};
		match context.library_manager.read().await.as_ref() {
			Some(manager) => manager.list().await,
			None => Vec::new(),
		}
	}

	/// Lets the undo histories forget what expired. A device that only receives has no file job
	/// of its own that would do it.
	async fn clean_up_histories(&self) {
		for library in self.open_libraries().await {
			crate::ops::files::journal::clean_up(library.jobs().database().conn());
		}
	}

	/// Whether `path` is itself one of the folders that paired devices may write to.
	async fn is_shared_root(&self, path: &Path) -> bool {
		let Ok(path) = path.canonicalize() else {
			return false;
		};
		self.get_all_allowed_paths()
			.await
			.iter()
			.any(|root| root.canonicalize().is_ok_and(|root| root == path))
	}

	/// Check if a path is within one of the allowed paths.
	/// Uses canonicalization to prevent traversal attacks.
	async fn is_path_allowed(&self, path: &std::path::Path) -> bool {
		// Canonicalize the target path to resolve symlinks and `..`
		let canonical_path = match path.canonicalize() {
			Ok(p) => p,
			Err(_) => {
				// If the path doesn't exist yet (for writes), check the parent
				if let Some(parent) = path.parent() {
					match parent.canonicalize() {
						Ok(p) => p,
						Err(e) => {
							tracing::warn!(
								path = ?path,
								error = %e,
								"File transfer path validation failed: parent directory doesn't exist"
							);
							return false; // Parent doesn't exist
						}
					}
				} else {
					tracing::warn!(
						path = ?path,
						"File transfer path validation failed: no parent directory"
					);
					return false; // No parent (root path)
				}
			}
		};

		// Get all allowed paths (static + dynamic from locations)
		let allowed_paths = self.get_all_allowed_paths().await;

		// If no allowed paths are configured and no context, deny all (fail-safe)
		if allowed_paths.is_empty() {
			tracing::warn!("No allowed paths configured for file transfer - denying access");
			return false;
		}

		for allowed_root in allowed_paths.iter() {
			// Canonicalize the allowed root for comparison
			let canonical_root = match allowed_root.canonicalize() {
				Ok(p) => p,
				Err(_) => continue, // Skip non-existent allowed paths
			};

			// Check if the target path starts with the allowed root
			if canonical_path.starts_with(&canonical_root) {
				return true;
			}
		}

		tracing::warn!(
			path = ?path,
			allowed_paths = ?allowed_paths.iter().take(5).collect::<Vec<_>>(),
			"File transfer denied: path is not within any allowed location"
		);
		false
	}

	/// Derive chunk encryption key from session keys
	fn derive_chunk_key(
		&self,
		session_send_key: &[u8],
		transfer_id: &Uuid,
		chunk_index: u32,
	) -> Result<[u8; 32]> {
		let hk = Hkdf::<Sha256>::new(None, session_send_key);
		let info = format!("wingdrive-chunk-{}-{}", transfer_id, chunk_index);
		let mut key = [0u8; 32];
		hk.expand(info.as_bytes(), &mut key)
			.map_err(|e| NetworkingError::Protocol(format!("Key derivation failed: {}", e)))?;
		Ok(key)
	}

	/// Encrypt chunk data using ChaCha20-Poly1305
	pub fn encrypt_chunk(
		&self,
		session_send_key: &[u8],
		transfer_id: &Uuid,
		chunk_index: u32,
		data: &[u8],
	) -> Result<(Vec<u8>, [u8; 12])> {
		// Derive chunk-specific key
		let chunk_key = self.derive_chunk_key(session_send_key, transfer_id, chunk_index)?;

		// Create cipher
		let cipher = ChaCha20Poly1305::new_from_slice(&chunk_key)
			.map_err(|e| NetworkingError::Protocol(format!("Cipher creation failed: {}", e)))?;

		// Generate nonce
		let nonce = Nonce::generate();

		// Encrypt data
		let ciphertext = cipher
			.encrypt(&nonce, data)
			.map_err(|e| NetworkingError::Protocol(format!("Encryption failed: {}", e)))?;

		Ok((ciphertext, nonce.into()))
	}

	/// Decrypt chunk data using ChaCha20-Poly1305
	fn decrypt_chunk(
		&self,
		session_receive_key: &[u8],
		transfer_id: &Uuid,
		chunk_index: u32,
		encrypted_data: &[u8],
		nonce: &[u8; 12],
	) -> Result<Vec<u8>> {
		// Derive same chunk-specific key (using receive key)
		let chunk_key = self.derive_chunk_key(session_receive_key, transfer_id, chunk_index)?;

		// Create cipher
		let cipher = ChaCha20Poly1305::new_from_slice(&chunk_key)
			.map_err(|e| NetworkingError::Protocol(format!("Cipher creation failed: {}", e)))?;

		// Decrypt data
		let nonce = Nonce::from_slice(nonce);
		let plaintext = cipher
			.decrypt(nonce, encrypted_data)
			.map_err(|e| NetworkingError::Protocol(format!("Decryption failed: {}", e)))?;

		Ok(plaintext)
	}

	/// Get session keys for a device from the device registry
	pub async fn get_session_keys_for_device(&self, device_id: Uuid) -> Result<SessionKeys> {
		let device_registry = self
			.device_registry
			.as_ref()
			.ok_or_else(|| NetworkingError::Protocol("Device registry not set".to_string()))?;

		let registry_guard = device_registry.read().await;
		let session_keys = registry_guard.get_session_keys(device_id).ok_or_else(|| {
			NetworkingError::Protocol(format!("No session keys found for device {}", device_id))
		})?;

		tracing::debug!(
			"Retrieved session keys for device {}: send_key={}, receive_key={}",
			device_id,
			hex::encode(&session_keys.send_key[..8]),
			hex::encode(&session_keys.receive_key[..8])
		);

		Ok(SessionKeys {
			send_key: session_keys.send_key,
			receive_key: session_keys.receive_key,
		})
	}

	/// Create with default configuration
	pub fn new_default(logger: Arc<dyn NetworkLogger>) -> Self {
		Self::new(TransferConfig::default(), logger)
	}

	/// Initiate a file transfer to a device
	pub async fn initiate_transfer(
		&self,
		target_device: Uuid,
		file_path: PathBuf,
		transfer_mode: TransferMode,
	) -> Result<Uuid> {
		// Read file metadata
		let metadata = tokio::fs::metadata(&file_path).await.map_err(|e| {
			NetworkingError::file_system_error(format!("Failed to read file metadata: {}", e))
		})?;

		let file_metadata = FileMetadata {
			name: file_path
				.file_name()
				.unwrap_or_default()
				.to_string_lossy()
				.to_string(),
			size: metadata.len(),
			modified: metadata.modified().ok(),
			is_directory: metadata.is_dir(),
			checksum: if self.config.verify_checksums {
				self.calculate_file_checksum(&file_path).await?
			} else {
				None
			},
			mime_type: None, // TODO: Add MIME type detection
		};

		let transfer_id = Uuid::new_v4();
		let session = TransferSession {
			id: transfer_id,
			file_metadata: file_metadata.clone(),
			mode: transfer_mode.clone(),
			state: TransferState::Pending,
			created_at: SystemTime::now(),
			ended_at: None,
			bytes_transferred: 0,
			chunks_received: Vec::new(),
			source_device: None, // Will be set when we know our device ID
			destination_device: Some(target_device),
			destination_path: std::env::temp_dir().to_string_lossy().to_string(), // Default destination, will be set by caller
			wingdrop: None,
			copy: None,
		};

		// Store session
		{
			let mut sessions = self.sessions.write().unwrap();
			sessions.insert(transfer_id, session);
		}

		Ok(transfer_id)
	}

	/// Get transfer session by ID
	pub fn get_session(&self, transfer_id: &Uuid) -> Option<TransferSession> {
		let sessions = self.sessions.read().unwrap();
		sessions.get(transfer_id).cloned()
	}

	/// Update transfer session state
	pub fn update_session_state(&self, transfer_id: &Uuid, state: TransferState) -> Result<()> {
		let mut sessions = self.sessions.write().unwrap();
		if let Some(session) = sessions.get_mut(transfer_id) {
			session.set_state(state);
			Ok(())
		} else {
			Err(NetworkingError::transfer_not_found_error(*transfer_id))
		}
	}

	/// Record chunk received
	pub fn record_chunk_received(
		&self,
		transfer_id: &Uuid,
		chunk_index: u32,
		bytes: u64,
	) -> Result<()> {
		let mut sessions = self.sessions.write().unwrap();
		if let Some(session) = sessions.get_mut(transfer_id) {
			session.chunks_received.push(chunk_index);
			session.bytes_transferred += bytes;
			Ok(())
		} else {
			Err(NetworkingError::transfer_not_found_error(*transfer_id))
		}
	}

	/// The content hash of a file; `None` when it is empty
	async fn calculate_file_checksum(&self, path: &Path) -> Result<Option<String>> {
		crate::domain::content_identity::ContentHashGenerator::content_hash_unless_empty(path)
			.await
			.map_err(|e| {
				NetworkingError::file_system_error(format!(
					"Failed to generate content hash: {}",
					e
				))
			})
	}

	/// Hash every byte of a file for end-to-end transfer verification.
	///
	/// The sampled content hash identifies files in the stores but skips most
	/// bytes of a large file, so it cannot prove a transfer arrived intact.
	/// Both transfer directions compare this full hash on both ends.
	async fn calculate_integrity_checksum(&self, path: &Path) -> Result<String> {
		crate::domain::content_identity::ContentHashGenerator::generate_integrity_hash(path)
			.await
			.map_err(|e| {
				NetworkingError::file_system_error(format!(
					"Failed to generate integrity hash: {}",
					e
				))
			})
	}

	/// Handle transfer request message
	async fn handle_transfer_request(
		&self,
		from_device: Uuid,
		request: FileTransferMessage,
	) -> Result<FileTransferMessage> {
		if let FileTransferMessage::TransferRequest {
			transfer_id,
			file_metadata,
			transfer_mode,
			destination_path,
			..
		} = request
		{
			// SECURITY: Validate destination path is within allowed locations
			let (dest_path, wingdrop) = match self
				.authorize_write(
					from_device,
					Path::new(&destination_path),
					file_metadata.size,
				)
				.await
			{
				Ok(allowed) => allowed,
				Err(error) => {
					tracing::warn!(
						path = %destination_path,
						from_device = %from_device,
						%error,
						"Transfer request rejected"
					);
					return Ok(FileTransferMessage::TransferResponse {
						transfer_id,
						accepted: false,
						reason: Some(error.to_string()),
						supported_resume: false,
					});
				}
			};

			// For trusted devices, auto-accept transfers
			let accepted = match transfer_mode {
				TransferMode::TrustedCopy => true,
				TransferMode::EphemeralShare { .. } => {
					// For ephemeral shares, would need user consent
					// For now, auto-accept but this should trigger UI prompt
					true
				}
			};

			if accepted {
				if let Err(e) = self
					.stage_push(transfer_id, &dest_path, wingdrop.as_ref())
					.await
				{
					return Ok(FileTransferMessage::TransferResponse {
						transfer_id,
						accepted: false,
						reason: Some(e.to_string()),
						supported_resume: false,
					});
				}

				// Create session for incoming transfer
				let session = TransferSession {
					id: transfer_id,
					file_metadata,
					mode: transfer_mode,
					state: TransferState::Active,
					created_at: SystemTime::now(),
					ended_at: None,
					bytes_transferred: 0,
					chunks_received: Vec::new(),
					source_device: Some(from_device),
					destination_device: None, // We are the destination
					destination_path: dest_path.to_string_lossy().into_owned(),
					wingdrop,
					copy: None,
				};

				let mut sessions = self.sessions.write().unwrap();
				sessions.insert(transfer_id, session);
			}

			Ok(FileTransferMessage::TransferResponse {
				transfer_id,
				accepted,
				reason: if accepted {
					None
				} else {
					Some("User declined".to_string())
				},
				supported_resume: true,
			})
		} else {
			Err(NetworkingError::Protocol(
				"Invalid transfer request message".to_string(),
			))
		}
	}

	/// Handle file chunk message
	async fn handle_file_chunk(
		&self,
		from_device: Uuid,
		chunk: FileTransferMessage,
	) -> Result<FileTransferMessage> {
		if let FileTransferMessage::FileChunk {
			transfer_id,
			chunk_index,
			data,
			nonce,
			chunk_checksum,
		} = chunk
		{
			// Get session keys for decryption
			let session_keys = self.get_session_keys_for_device(from_device).await?;

			// Decrypt chunk data
			let decrypted_data = self.decrypt_chunk(
				&session_keys.receive_key,
				&transfer_id,
				chunk_index,
				&data,
				&nonce,
			)?;

			// Verify chunk checksum (of decrypted data)
			if self.config.verify_checksums {
				let calculated_checksum = blake3::hash(&decrypted_data);
				if calculated_checksum.as_bytes() != &chunk_checksum {
					return Ok(FileTransferMessage::TransferError {
						transfer_id,
						error_type: TransferErrorType::ChecksumMismatch,
						message: format!("Chunk {} checksum mismatch", chunk_index),
						recoverable: true,
					});
				}
			}

			// Record chunk received (using decrypted size)
			self.record_chunk_received(&transfer_id, chunk_index, decrypted_data.len() as u64)?;

			// Write decrypted chunk to file
			self.write_chunk_to_file(&transfer_id, chunk_index, &decrypted_data)
				.await
				.map_err(|e| {
					NetworkingError::Protocol(format!("Failed to write chunk to file: {}", e))
				})?;

			// Calculate next expected chunk
			let next_expected = {
				let sessions = self.sessions.read().unwrap();
				if let Some(session) = sessions.get(&transfer_id) {
					let mut received_chunks = session.chunks_received.clone();
					received_chunks.sort();

					// Find the first missing chunk
					let mut next = 0;
					for &chunk in &received_chunks {
						if chunk == next {
							next += 1;
						} else {
							break;
						}
					}
					next
				} else {
					return Err(NetworkingError::transfer_not_found_error(transfer_id));
				}
			};

			Ok(FileTransferMessage::ChunkAck {
				transfer_id,
				chunk_index,
				next_expected,
			})
		} else {
			Err(NetworkingError::Protocol(
				"Invalid file chunk message".to_string(),
			))
		}
	}

	/// Handle transfer completion
	async fn handle_transfer_complete(
		&self,
		from_device: Uuid,
		completion: FileTransferMessage,
	) -> Result<FileTransferMessage> {
		if let FileTransferMessage::TransferComplete {
			transfer_id,
			final_checksum,
			total_bytes,
		} = completion
		{
			if let Err(e) = self
				.finish_push(transfer_id, &final_checksum, total_bytes)
				.await
			{
				return Ok(FileTransferMessage::TransferError {
					transfer_id,
					error_type: TransferErrorType::ChecksumMismatch,
					message: e.to_string(),
					recoverable: false,
				});
			}

			tracing::info!(
				"File transfer {} completed: {} bytes",
				transfer_id,
				total_bytes
			);

			// Return final acknowledgment
			Ok(FileTransferMessage::TransferFinalAck { transfer_id })
		} else {
			Err(NetworkingError::Protocol(
				"Invalid transfer complete message".to_string(),
			))
		}
	}

	/// Get active transfers
	pub fn get_active_transfers(&self) -> Vec<TransferSession> {
		let sessions = self.sessions.read().unwrap();
		sessions
			.values()
			.filter(|session| {
				matches!(
					session.state,
					TransferState::Active | TransferState::Pending
				)
			})
			.cloned()
			.collect()
	}

	/// Cancel a transfer
	pub fn cancel_transfer(&self, transfer_id: &Uuid) -> Result<()> {
		self.update_session_state(transfer_id, TransferState::Cancelled)
	}

	/// Adds the record of a transfer that ended at that time.
	#[cfg(test)]
	pub(crate) fn remember_ended(&self, ended_at: SystemTime) -> Uuid {
		let id = Uuid::new_v4();
		let session = TransferSession {
			id,
			file_metadata: FileMetadata {
				name: "file".into(),
				size: 0,
				modified: None,
				is_directory: false,
				checksum: None,
				mime_type: None,
			},
			mode: TransferMode::TrustedCopy,
			state: TransferState::Completed,
			created_at: ended_at,
			ended_at: Some(ended_at),
			bytes_transferred: 0,
			chunks_received: Vec::new(),
			source_device: None,
			destination_device: None,
			destination_path: String::new(),
			wingdrop: None,
			copy: None,
		};
		self.sessions.write().unwrap().insert(id, session);
		id
	}

	/// Forgets the transfers that have been over for `max_age`. One that lasted longer than
	/// that can still be asked for when it ends.
	pub fn cleanup_old_transfers(&self, max_age: Duration) {
		let now = SystemTime::now();
		let is_recent = |ended_at: SystemTime| {
			now.duration_since(ended_at)
				.map_or(true, |time_since| time_since < max_age)
		};
		self.sessions
			.write()
			.unwrap()
			.retain(|_, session| session.ended_at.is_none_or(is_recent));
	}

	/// Write a file chunk to the destination file
	async fn write_chunk_to_file(
		&self,
		transfer_id: &Uuid,
		chunk_index: u32,
		data: &[u8],
	) -> std::result::Result<(), String> {
		let (destination, source_device, size, grant) = self
			.sessions
			.read()
			.unwrap()
			.get(transfer_id)
			.map(|session| {
				(
					PathBuf::from(&session.destination_path),
					session.source_device,
					session.file_metadata.size,
					session.wingdrop.clone(),
				)
			})
			.ok_or_else(|| "Transfer session not found".to_string())?;

		// The declared size is what was checked against the offer and the free
		// space; an index past it would grow the file without limit.
		let offset = chunk_index as u64 * PUSH_CHUNK_SIZE;
		if offset + data.len() as u64 > size {
			return Err(format!("Chunk {chunk_index} is past the declared size"));
		}

		let allowed = match (self.wingdrop(), &grant, source_device) {
			(Some(state), Some(grant), _) => state.record_bytes(grant, offset, data.len() as u64),
			(Some(state), None, Some(sender)) if state.is_revoked(sender, &destination) => {
				Err(WingdropError::UnknownDrop)
			}
			_ => Ok(()),
		};
		if let Err(error) = allowed {
			// Nothing will complete this file, so its partial goes now rather
			// than when the sender closes the stream.
			self.staged.lock().unwrap().remove(transfer_id);
			return Err(match error {
				WingdropError::UnknownDrop => {
					"The receiving device cancelled this transfer".to_string()
				}
				error => error.to_string(),
			});
		}
		// Chunks land in the transfer's partial, never at the destination, so
		// a receive that stops early leaves the destination as it was.
		let file_path = self
			.staged
			.lock()
			.unwrap()
			.get(transfer_id)
			.map(|staged| staged.path().to_path_buf())
			.ok_or_else(|| "Transfer session not found".to_string())?;

		let written = write_at(&file_path, offset, data).await;
		if written.is_err() && grant.is_some() {
			// What follows would leave a gap in a partial that is kept.
			self.staged.lock().unwrap().remove(transfer_id);
		}
		written
	}

	/// Handle incoming transfer request
	async fn handle_incoming_transfer_request(
		&self,
		device_id: Uuid,
		transfer_id: Uuid,
		file_metadata: FileMetadata,
		destination_path: String,
		copy: Option<SharedCopy>,
	) -> Result<()> {
		self.logger
			.info(&format!(
				"Handling transfer request for file: {} ({} bytes) -> {}",
				file_metadata.name, file_metadata.size, destination_path
			))
			.await;

		// Validate destination path is within allowed locations
		// This prevents arbitrary file write attacks from malicious peers.
		let (dest_path_buf, wingdrop) = match self
			.authorize_write(device_id, Path::new(&destination_path), file_metadata.size)
			.await
		{
			Ok(allowed) => allowed,
			Err(error) => {
				self.logger
					.warn(&format!("Transfer {transfer_id} rejected: {error}"))
					.await;
				return Err(error);
			}
		};

		// Every byte lands in a partial that replaces the destination only once
		// the completion verifies, so a push that stops early leaves the old
		// file intact. A zero-byte source sends no chunks and commits the
		// empty partial.
		self.stage_push(transfer_id, &dest_path_buf, wingdrop.as_ref())
			.await?;

		// Create new transfer session
		let session = TransferSession {
			id: transfer_id,
			file_metadata: file_metadata.clone(),
			mode: TransferMode::TrustedCopy,
			state: TransferState::Pending,
			created_at: SystemTime::now(),
			ended_at: None,
			bytes_transferred: 0,
			chunks_received: Vec::new(),
			source_device: Some(device_id),
			destination_device: None,
			destination_path: dest_path_buf.to_string_lossy().into_owned(),
			copy: copy.filter(|_| wingdrop.is_none()),
			wingdrop,
		};

		// Store session
		{
			let mut sessions = self.sessions.write().unwrap();
			sessions.insert(transfer_id, session);
		}

		// Accept the transfer (for trusted devices, auto-accept)
		self.update_session_state(&transfer_id, TransferState::Active)?;
		self.logger
			.info(&format!(
				"Auto-accepted transfer {} from trusted device {}",
				transfer_id, device_id
			))
			.await;

		Ok(())
	}

	/// Handle incoming file chunk
	async fn handle_incoming_file_chunk(
		&self,
		transfer_id: Uuid,
		chunk_index: u32,
		encrypted_data: Vec<u8>,
		nonce: [u8; 12],
		chunk_checksum: [u8; 32],
	) -> Result<()> {
		self.logger
			.debug(&format!(
				"Handling file chunk {} for transfer {}",
				chunk_index, transfer_id
			))
			.await;

		// Get the source device ID from the session
		let source_device_id = {
			let sessions = self.sessions.read().unwrap();
			if let Some(session) = sessions.get(&transfer_id) {
				session.source_device.ok_or_else(|| {
					NetworkingError::Protocol("No source device for transfer".to_string())
				})?
			} else {
				return Err(NetworkingError::Protocol(
					"Transfer session not found".to_string(),
				));
			}
		};

		// Skip decryption - Iroh already provides E2E encryption for the connection
		let chunk_data = encrypted_data;

		self.logger
			.debug(&format!(
				"Received chunk {} ({} bytes)",
				chunk_index,
				chunk_data.len()
			))
			.await;

		// Verify chunk checksum (of plaintext data)
		let calculated_checksum = blake3::hash(&chunk_data);
		if calculated_checksum.as_bytes() != &chunk_checksum {
			self.logger
				.error(&format!(
					"Chunk {} checksum mismatch after decryption",
					chunk_index
				))
				.await;
			return Err(NetworkingError::Protocol(format!(
				"Chunk {} checksum mismatch after decryption",
				chunk_index
			)));
		}

		self.logger
			.debug(&format!("Checksum verified for chunk {}", chunk_index))
			.await;

		// Write chunk to file
		if let Err(e) = self
			.write_chunk_to_file(&transfer_id, chunk_index, &chunk_data)
			.await
		{
			return Err(NetworkingError::Protocol(format!(
				"Failed to write chunk {}: {}",
				chunk_index, e
			)));
		}

		// Update session progress
		{
			let mut sessions = self.sessions.write().unwrap();
			if let Some(session) = sessions.get_mut(&transfer_id) {
				session.bytes_transferred += chunk_data.len() as u64;
				session.chunks_received.push(chunk_index);
				session.chunks_received.sort();
			}
		}

		self.logger
			.debug(&format!(
				"Successfully processed chunk {} for transfer {}",
				chunk_index, transfer_id
			))
			.await;
		Ok(())
	}

	/// Handle incoming transfer completion
	async fn handle_incoming_transfer_complete(
		&self,
		transfer_id: Uuid,
		final_checksum: String,
		total_bytes: u64,
	) -> Result<Option<PathBuf>> {
		let truncated_checksum = Self::short_checksum(&final_checksum);
		self.logger
			.info(&format!(
				"Handling transfer completion for transfer {} ({} bytes, checksum: {})",
				transfer_id, total_bytes, truncated_checksum
			))
			.await;

		let renamed = self
			.finish_push(transfer_id, &final_checksum, total_bytes)
			.await?;

		self.logger
			.info(&format!("Transfer {} completed successfully", transfer_id))
			.await;
		Ok(renamed)
	}

	/// Validate that a path is safe to access for PULL requests.
	/// Prevents directory traversal attacks and enforces access boundaries.
	/// SECURITY: Only allows access to files within registered locations.
	///
	/// The error is what the peer may read.
	async fn validate_path_access(
		&self,
		path: &std::path::Path,
		_requested_by: Uuid,
	) -> std::result::Result<(), String> {
		let refused = || Err("Access denied".to_string());
		// Normalize path to prevent directory traversal.
		// canonicalize() resolves all symlinks and `..` components.
		let normalized = match path.canonicalize() {
			Ok(p) => p,
			Err(_) => return refused(), // Path doesn't exist or can't be accessed
		};

		// Verify the path exists and is a file (not a directory for file transfers)
		if !normalized.exists() || normalized.is_dir() {
			return refused();
		}

		self.may_leave(&normalized).await
	}

	/// Whether a paired device may read a file of an open library.
	///
	/// Also asked while a file is on its way, so a file that is gone by then
	/// does not count as refused.
	async fn may_leave(&self, path: &std::path::Path) -> std::result::Result<(), String> {
		// Validate path is within allowed locations
		// This prevents arbitrary file read attacks from malicious peers.
		if !self.is_path_allowed(path).await {
			tracing::warn!(
				"Path access denied: {:?} is not within allowed locations",
				path
			);
			return Err("Access denied".to_string());
		}

		// Inside a location, but the library of that location may not share.
		if let Some(context) = &self.core_context {
			if let Err(denied) = crate::library::sharing::check_paths(
				context,
				None,
				&[path.to_path_buf()],
				crate::library::sharing::ShareTarget::PairedDevice,
			)
			.await
			{
				tracing::warn!("Refused a file to a paired device: {denied}");
				return Err(denied.for_peer());
			}
		}

		Ok(())
	}

	async fn digest_for_peer(&self, peer: Uuid, source_path: &Path) -> Option<String> {
		use crate::service::network::device::DeviceState;
		let registry = self.device_registry.as_ref()?;
		let paired = matches!(
			registry.read().await.get_device_state(peer),
			Some(
				DeviceState::Paired { .. }
					| DeviceState::Connected { .. }
					| DeviceState::Disconnected { .. }
			)
		);
		if !paired || self.validate_path_access(source_path, peer).await.is_err() {
			return None;
		}
		crate::ops::files::query::file_checksum::checksum_local_file(source_path)
			.await
			.ok()
	}

	/// Handle an incoming PULL request - stream file back to requester
	pub async fn handle_pull_request(
		&self,
		transfer_id: Uuid,
		source_path: PathBuf,
		requested_by: Uuid,
		send: &mut (dyn tokio::io::AsyncWrite + Send + Unpin),
	) -> Result<()> {
		use tokio::io::AsyncWriteExt;

		// Convert forward-slash-normalized path back to native separators.
		// Paths are normalized to '/' for cross-platform transmission (see strategy.rs).
		let source_path = PathBuf::from(
			source_path
				.to_string_lossy()
				.replace('/', std::path::MAIN_SEPARATOR_STR),
		);

		self.logger
			.info(&format!(
				"Handling PULL request {} for path: {} from device {}",
				transfer_id,
				source_path.display(),
				requested_by
			))
			.await;

		if let Ok(folder) = source_path.canonicalize() {
			if folder.is_dir() && self.may_leave(&folder).await.is_ok() {
				let tree = FolderTree::read(&folder).await.map_err(|e| {
					NetworkingError::file_system_error(format!("Could not read the folder {e}"))
				})?;
				return Self::answer(send, &Self::folder_contents(transfer_id, &tree)?).await;
			}
		}

		// Security validation
		if let Err(reason) = self.validate_path_access(&source_path, requested_by).await {
			self.logger
				.warn(&format!(
					"PULL request {} rejected: access denied for path {}",
					transfer_id,
					source_path.display()
				))
				.await;

			let response = FileTransferMessage::PullResponse {
				transfer_id,
				file_metadata: None,
				accepted: false,
				error: Some(reason),
			};

			let response_data = rmp_serde::to_vec(&response)
				.map_err(|e| NetworkingError::Protocol(format!("Serialization failed: {}", e)))?;

			send.write_u8(0).await.map_err(|e| {
				NetworkingError::Protocol(format!("Failed to write message type: {}", e))
			})?;
			send.write_all(&(response_data.len() as u32).to_be_bytes())
				.await
				.map_err(|e| {
					NetworkingError::Protocol(format!("Failed to write message length: {}", e))
				})?;
			send.write_all(&response_data).await.map_err(|e| {
				NetworkingError::Protocol(format!("Failed to write response: {}", e))
			})?;
			send.flush()
				.await
				.map_err(|e| NetworkingError::Protocol(format!("Failed to flush stream: {}", e)))?;

			return Ok(());
		}

		// Get file metadata
		let metadata = tokio::fs::metadata(&source_path).await.map_err(|e| {
			NetworkingError::file_system_error(format!("Failed to read file metadata: {}", e))
		})?;

		let file_size = metadata.len();

		// Calculate checksum
		let checksum = self
			.calculate_file_checksum(&source_path)
			.await
			.ok()
			.flatten();

		let file_metadata = FileMetadata {
			name: source_path
				.file_name()
				.unwrap_or_default()
				.to_string_lossy()
				.to_string(),
			size: file_size,
			modified: metadata.modified().ok(),
			is_directory: metadata.is_dir(),
			checksum: checksum.clone(),
			mime_type: None,
		};

		// Send acceptance response
		let response = FileTransferMessage::PullResponse {
			transfer_id,
			file_metadata: Some(file_metadata.clone()),
			accepted: true,
			error: None,
		};

		let response_data = rmp_serde::to_vec(&response)
			.map_err(|e| NetworkingError::Protocol(format!("Serialization failed: {}", e)))?;

		send.write_u8(0).await.map_err(|e| {
			NetworkingError::Protocol(format!("Failed to write message type: {}", e))
		})?;
		send.write_all(&(response_data.len() as u32).to_be_bytes())
			.await
			.map_err(|e| {
				NetworkingError::Protocol(format!("Failed to write message length: {}", e))
			})?;
		send.write_all(&response_data)
			.await
			.map_err(|e| NetworkingError::Protocol(format!("Failed to write response: {}", e)))?;
		send.flush()
			.await
			.map_err(|e| NetworkingError::Protocol(format!("Failed to flush stream: {}", e)))?;

		self.logger
			.info(&format!(
				"PULL request {} accepted, streaming {} bytes",
				transfer_id, file_size
			))
			.await;

		// Stream file chunks to requester
		self.stream_file_for_pull(transfer_id, &source_path, send)
			.await?;

		Ok(())
	}

	/// Stream file data back to a PULL requester.
	///
	/// The final checksum is a blake3 over the bytes as they are sent, so the
	/// receiver can verify it against its own streaming hash without either
	/// side reading the file a second time.
	async fn stream_file_for_pull(
		&self,
		transfer_id: Uuid,
		source_path: &PathBuf,
		send: &mut (dyn tokio::io::AsyncWrite + Send + Unpin),
	) -> Result<()> {
		use tokio::io::{AsyncReadExt, AsyncWriteExt};

		// Read ahead in large blocks: a 64 KiB read per chunk went to the blocking pool
		// on its own for every chunk.
		let mut file = tokio::io::BufReader::with_capacity(
			4 * 1024 * 1024,
			File::open(source_path).await.map_err(|e| {
				NetworkingError::file_system_error(format!("Failed to open file: {}", e))
			})?,
		);

		let chunk_size = self.config.chunk_size as usize;
		let mut buffer = vec![0u8; chunk_size];
		let mut chunk_index = 0u32;
		let mut bytes_sent = 0u64;
		let mut file_hasher = blake3::Hasher::new();

		loop {
			// Fill the whole chunk so only the last one is short.
			let mut bytes_read = 0;
			while bytes_read < chunk_size {
				let n = file.read(&mut buffer[bytes_read..]).await.map_err(|e| {
					NetworkingError::file_system_error(format!("Failed to read file: {}", e))
				})?;
				if n == 0 {
					break;
				}
				bytes_read += n;
			}

			if bytes_read == 0 {
				break;
			}

			// Locking the library or turning sharing off stops a long read as well.
			if chunk_index > 0 && chunk_index % ACCESS_CHECK_CHUNKS == 0 {
				if let Err(message) = self.may_leave(source_path).await {
					write_message(
						send,
						&FileTransferMessage::TransferError {
							transfer_id,
							error_type: TransferErrorType::AccessDenied,
							message: message.clone(),
							recoverable: false,
						},
					)
					.await?;
					return Err(NetworkingError::Protocol(message));
				}
			}

			let chunk_data = &buffer[..bytes_read];
			let chunk_checksum = blake3::hash(chunk_data);
			file_hasher.update(chunk_data);

			// Skip encryption - Iroh provides E2E encryption
			let chunk_message = FileTransferMessage::FileChunk {
				transfer_id,
				chunk_index,
				data: chunk_data.to_vec(),
				nonce: [0u8; 12], // Dummy nonce since we're not encrypting
				chunk_checksum: *chunk_checksum.as_bytes(),
			};

			let message_data = rmp_serde::to_vec(&chunk_message)
				.map_err(|e| NetworkingError::Protocol(format!("Serialization failed: {}", e)))?;

			send.write_u8(0).await.map_err(|e| {
				NetworkingError::Protocol(format!("Failed to write message type: {}", e))
			})?;
			send.write_all(&(message_data.len() as u32).to_be_bytes())
				.await
				.map_err(|e| {
					NetworkingError::Protocol(format!("Failed to write message length: {}", e))
				})?;
			send.write_all(&message_data)
				.await
				.map_err(|e| NetworkingError::Protocol(format!("Failed to write chunk: {}", e)))?;
			send.flush()
				.await
				.map_err(|e| NetworkingError::Protocol(format!("Failed to flush stream: {}", e)))?;

			bytes_sent += bytes_read as u64;
			chunk_index += 1;

			if chunk_index % 100 == 0 {
				self.logger
					.debug(&format!(
						"PULL transfer {}: sent chunk {}, {} bytes total",
						transfer_id, chunk_index, bytes_sent
					))
					.await;
			}
		}

		// Send completion message
		let completion_message = FileTransferMessage::TransferComplete {
			transfer_id,
			final_checksum: file_hasher.finalize().to_hex().to_string(),
			total_bytes: bytes_sent,
		};

		let completion_data = rmp_serde::to_vec(&completion_message)
			.map_err(|e| NetworkingError::Protocol(format!("Serialization failed: {}", e)))?;

		send.write_u8(0).await.map_err(|e| {
			NetworkingError::Protocol(format!("Failed to write message type: {}", e))
		})?;
		send.write_all(&(completion_data.len() as u32).to_be_bytes())
			.await
			.map_err(|e| {
				NetworkingError::Protocol(format!("Failed to write message length: {}", e))
			})?;
		send.write_all(&completion_data)
			.await
			.map_err(|e| NetworkingError::Protocol(format!("Failed to write completion: {}", e)))?;
		send.flush()
			.await
			.map_err(|e| NetworkingError::Protocol(format!("Failed to flush stream: {}", e)))?;

		self.logger
			.info(&format!(
				"PULL transfer {} completed: {} chunks, {} bytes",
				transfer_id, chunk_index, bytes_sent
			))
			.await;

		Ok(())
	}
}

#[async_trait]
impl super::ProtocolHandler for FileTransferProtocolHandler {
	fn protocol_name(&self) -> &str {
		"file_transfer"
	}

	fn as_any(&self) -> &dyn std::any::Any {
		self
	}

	async fn handle_stream(
		&self,
		mut send: Box<dyn tokio::io::AsyncWrite + Send + Unpin>,
		mut recv: Box<dyn tokio::io::AsyncRead + Send + Unpin>,
		remote_node_id: EndpointId,
	) {
		use tokio::io::{AsyncReadExt, AsyncWriteExt};

		self.logger
			.debug(&format!(
				"FILE_TRANSFER: handle_stream called from node {}",
				remote_node_id
			))
			.await;

		// Only paired devices have files to exchange. Refused before a byte is
		// read, as any node that knows this one's ID can open a stream.
		if self.paired_device(remote_node_id).await.is_none() {
			tracing::warn!(%remote_node_id, "Refused a file transfer stream from an unpaired node");
			return;
		}

		// Read transfer type (1 byte)
		let mut transfer_type = [0u8; 1];
		if let Err(e) = recv.read_exact(&mut transfer_type).await {
			self.logger
				.error(&format!("Failed to read transfer type: {}", e))
				.await;
			return;
		}

		self.logger
			.debug(&format!(
				"FILE_TRANSFER: Received transfer type: {}",
				transfer_type[0]
			))
			.await;

		match transfer_type[0] {
			0 => {
				// File metadata request - this is now a message stream
				// Keep reading messages until stream closes or TransferComplete received
				// Note: The first type byte (0) was already read above
				let mut first_message = true;
				// Why the receiver refused this stream's transfer, reported back on
				// TransferComplete instead of a misleading "transfer not found".
				let mut rejection: Option<(TransferErrorType, String)> = None;
				// The copy that this stream belongs to, when the sender named one.
				let mut copy: Option<SharedCopy> = None;
				let mut receives = StreamReceives {
					staged: self.staged.clone(),
					sessions: self.sessions.clone(),
					transfer_ids: Vec::new(),
				};

				loop {
					// For messages after the first, read the type byte
					if !first_message {
						let mut msg_type = [0u8; 1];
						match recv.read_exact(&mut msg_type).await {
							Ok(_) => {
								if msg_type[0] != 0 {
									self.logger
										.error(&format!(
											"Unexpected message type in stream: {}",
											msg_type[0]
										))
										.await;
									break;
								}
							}
							Err(e) => {
								self.logger
									.debug(&format!("Stream ended or error reading type: {}", e))
									.await;
								break;
							}
						}
					}
					first_message = false;

					let msg_buf = match frame::read_frame(&mut recv, MAX_MESSAGE).await {
						Ok(Some(message)) => message,
						Ok(None) | Err(FrameError::Io(_)) => {
							tracing::warn!(%remote_node_id, "File transfer stream ended before a message");
							break;
						}
						Err(e) => {
							tracing::warn!(%remote_node_id, error = %e, "Closing file transfer stream");
							break;
						}
					};

					// Deserialize and handle
					if let Ok(message) = rmp_serde::from_slice::<FileTransferMessage>(&msg_buf) {
						self.logger
							.debug(&format!(
								"Received file transfer message: {}",
								Self::truncate_message_for_logging(&message)
							))
							.await;

						// Looked up for every message: unpairing stops a
						// transfer that already runs.
						let Some(device_id) = self.paired_device(remote_node_id).await else {
							tracing::warn!(%remote_node_id, "Closing file transfer stream: the device is no longer paired");
							break;
						};

						// Process the message based on type
						match message {
							FileTransferMessage::TransferRequest {
								transfer_id,
								file_metadata,
								destination_path,
								..
							} => {
								if rejection.is_some() {
									continue;
								}
								let copy = copy.clone().or_else(|| {
									self.copies.around(device_id, Path::new(&destination_path))
								});
								if let Err(e) = self
									.handle_incoming_transfer_request(
										device_id,
										transfer_id,
										file_metadata,
										destination_path,
										copy,
									)
									.await
								{
									self.logger
										.error(&format!("Failed to handle transfer request: {}", e))
										.await;
									let message = e.to_string();
									let error_type = if message.contains("not allowed") {
										TransferErrorType::PermissionDenied
									} else {
										TransferErrorType::ProtocolError
									};
									rejection = Some((error_type, message));
								} else {
									receives.transfer_ids.push(transfer_id);
								}
							}
							FileTransferMessage::FileChunk {
								transfer_id,
								chunk_index,
								data,
								nonce,
								chunk_checksum,
							} => {
								if !receives.transfer_ids.contains(&transfer_id) {
									continue;
								}
								if let Err(e) = self
									.handle_incoming_file_chunk(
										transfer_id,
										chunk_index,
										data,
										nonce,
										chunk_checksum,
									)
									.await
								{
									self.logger
										.error(&format!("Failed to handle file chunk: {}", e))
										.await;
									// The first failure is the cause; the size check
									// at the end would only name its effect.
									rejection.get_or_insert((
										TransferErrorType::FileSystemError,
										e.to_string(),
									));
								}
							}
							FileTransferMessage::TransferComplete {
								transfer_id,
								final_checksum,
								total_bytes,
							} => {
								let result = if receives.transfer_ids.contains(&transfer_id) {
									self.handle_incoming_transfer_complete(
										transfer_id,
										final_checksum,
										total_bytes,
									)
									.await
								} else {
									Err(NetworkingError::transfer_not_found_error(transfer_id))
								};
								if let Err(e) = &result {
									self.logger
										.error(&format!(
											"Failed to handle transfer completion: {}",
											e
										))
										.await;

									let (error_type, message) =
										rejection.take().unwrap_or_else(|| {
											(TransferErrorType::ChecksumMismatch, e.to_string())
										});
									let error_message = FileTransferMessage::TransferError {
										transfer_id,
										error_type,
										message,
										recoverable: false,
									};
									if let Ok(error_data) = rmp_serde::to_vec(&error_message) {
										let _ = send.write_u8(0).await;
										let _ = send
											.write_all(&(error_data.len() as u32).to_be_bytes())
											.await;
										let _ = send.write_all(&error_data).await;
										let _ = send.flush().await;
									}
								} else {
									// Send TransferFinalAck response back to sender
									self.logger
										.info(&format!(
											"Sending TransferFinalAck for transfer {}",
											transfer_id
										))
										.await;

									let renamed = result.ok().flatten();
									if let Some(path) = &renamed {
										tracing::warn!(path = %path.display(), "A received file got another name, as this disk treats its name and another one of the same copy as one");
									}
									// An older sender knows only the plain answer.
									let ack_message = match renamed {
										Some(path) if copy.is_some() => {
											FileTransferMessage::TransferLandedAs {
												transfer_id,
												path: path.to_string_lossy().into_owned(),
											}
										}
										_ => FileTransferMessage::TransferFinalAck { transfer_id },
									};
									if let Ok(ack_data) = rmp_serde::to_vec(&ack_message) {
										// Send type (0) + length + data
										let _ = send.write_u8(0).await;
										let _ = send
											.write_all(&(ack_data.len() as u32).to_be_bytes())
											.await;
										let _ = send.write_all(&ack_data).await;
										let _ = send.flush().await;

										self.logger
											.info(&format!(
												"TransferFinalAck sent for transfer {}",
												transfer_id
											))
											.await;
									}
								}
							}
							FileTransferMessage::PullRequest {
								transfer_id,
								source_path,
								requested_by,
							} => {
								// Handle PULL request - stream file back to requester
								self.logger
									.info(&format!(
										"Received PullRequest {} for path: {} from device {}",
										transfer_id,
										source_path.display(),
										requested_by
									))
									.await;

								if let Err(e) = self
									.handle_pull_request(
										transfer_id,
										source_path,
										requested_by,
										&mut *send,
									)
									.await
								{
									self.logger
										.error(&format!("Failed to handle PULL request: {}", e))
										.await;
									// Without an answer the other device would wait forever.
									let failure = FileTransferMessage::TransferError {
										transfer_id,
										error_type: TransferErrorType::FileSystemError,
										message: e.to_string(),
										recoverable: false,
									};
									let _ = Self::answer(&mut *send, &failure).await;
								}
							}
							FileTransferMessage::DigestRequest { source_path } => {
								let response = FileTransferMessage::DigestResponse {
									sha256: self.digest_for_peer(device_id, &source_path).await,
								};
								let _ = Self::answer(&mut *send, &response).await;
								break;
							}
							FileTransferMessage::CreateFolders { root, folders } => {
								let response = match &rejection {
									Some((_, reason)) => {
										FileTransferMessage::CreateFoldersResponse {
											error: Some(reason.clone()),
										}
									}
									None => {
										self.folders_of_copy(
											device_id,
											copy.as_ref(),
											&root,
											&folders,
										)
										.await
									}
								};
								let _ = Self::answer(&mut *send, &response).await;
								break;
							}
							FileTransferMessage::Copy {
								copy_id,
								step: CopyStep::Continue,
							} => {
								copy = self.copies.get(&CopyKey::Named(device_id, copy_id));
								if copy.is_none() {
									rejection = Some((
										TransferErrorType::ProtocolError,
										COPY_UNKNOWN.to_string(),
									));
								}
							}
							FileTransferMessage::Copy { copy_id, step } => {
								let answer = self.copy_step(device_id, copy_id, step).await;
								let response = FileTransferMessage::CopyAnswer(answer);
								let _ = Self::answer(&mut *send, &response).await;
								break;
							}
							FileTransferMessage::TargetsRequest { paths } => {
								let mut taken = Vec::with_capacity(paths.len());
								for path in &paths {
									let path = Path::new(path);
									// Only about places where this device may write.
									taken.push(
										tokio::fs::symlink_metadata(path).await.is_ok()
											&& self.is_path_allowed(path).await,
									);
								}
								let response = FileTransferMessage::TargetsResponse { taken };
								let _ = Self::answer(&mut *send, &response).await;
								break;
							}
							_ => {
								self.logger
									.warn("Received unexpected file transfer message type")
									.await;
							}
						}
					} // Close the if let Ok(message)
				} // Close the loop
			}
			1 => {
				// File data stream
				// This would be a raw file transfer
				// For now, just read and discard
				let mut buffer = vec![0u8; 8192];
				while let Ok(n) = recv.read(&mut buffer).await {
					if n == 0 {
						break;
					}
					// Process file data chunk
				}
			}
			_ => {
				self.logger
					.error(&format!("Unknown transfer type: {}", transfer_type[0]))
					.await;
			}
		}
	}

	async fn handle_request(&self, from_device: Uuid, request_data: Vec<u8>) -> Result<Vec<u8>> {
		let paired = match &self.device_registry {
			Some(registry) => registry.read().await.paired_peer(from_device).is_some(),
			None => false,
		};
		if !paired {
			return Err(NetworkingError::Protocol("Unknown device".to_string()));
		}

		// Deserialize the request
		let request: FileTransferMessage = rmp_serde::from_slice(&request_data).map_err(|e| {
			NetworkingError::Protocol(format!("Failed to deserialize request: {}", e))
		})?;

		let response = match request {
			FileTransferMessage::TransferRequest { .. } => {
				self.handle_transfer_request(from_device, request).await?
			}
			FileTransferMessage::FileChunk { .. } => {
				self.handle_file_chunk(from_device, request).await?
			}
			FileTransferMessage::TransferComplete { .. } => {
				self.handle_transfer_complete(from_device, request).await?
			}
			_ => {
				return Err(NetworkingError::Protocol(
					"Unsupported request message type".to_string(),
				));
			}
		};

		// Serialize the response
		rmp_serde::to_vec(&response)
			.map_err(|e| NetworkingError::Protocol(format!("Failed to serialize response: {}", e)))
	}

	async fn handle_response(
		&self,
		from_device: Uuid,
		_from_node: EndpointId,
		response_data: Vec<u8>,
	) -> Result<()> {
		// Deserialize the response
		let response: FileTransferMessage = rmp_serde::from_slice(&response_data).map_err(|e| {
			NetworkingError::Protocol(format!("Failed to deserialize response: {}", e))
		})?;

		match response {
			FileTransferMessage::TransferResponse {
				transfer_id,
				accepted,
				reason,
				..
			} => {
				if accepted {
					self.update_session_state(&transfer_id, TransferState::Active)?;
					self.logger
						.info(&format!(
							"Transfer {} accepted by device {}",
							transfer_id, from_device
						))
						.await;
				} else {
					let reason = reason.unwrap_or_else(|| "No reason given".to_string());
					self.update_session_state(&transfer_id, TransferState::Failed(reason.clone()))?;
					self.logger
						.warn(&format!(
							"Transfer {} rejected by device {}: {}",
							transfer_id, from_device, reason
						))
						.await;
				}
			}
			FileTransferMessage::ChunkAck {
				transfer_id,
				chunk_index,
				next_expected,
			} => {
				self.logger
					.debug(&format!(
						"Chunk {} acknowledged for transfer {}, next expected: {}",
						chunk_index, transfer_id, next_expected
					))
					.await;
				// TODO: Continue sending next chunks
			}
			FileTransferMessage::TransferError {
				transfer_id,
				error_type,
				message,
				..
			} => {
				self.update_session_state(&transfer_id, TransferState::Failed(message.clone()))?;
				self.logger
					.error(&format!(
						"Transfer {} error: {:?} - {}",
						transfer_id, error_type, message
					))
					.await;
			}
			FileTransferMessage::TransferFinalAck { transfer_id } => {
				self.logger
					.info(&format!(
						"Transfer {} fully acknowledged by receiver",
						transfer_id
					))
					.await;
				// The sender can now consider the transfer fully and cleanly closed
			}
			_ => {
				return Err(NetworkingError::Protocol(
					"Unsupported response message type".to_string(),
				));
			}
		}

		Ok(())
	}

	async fn handle_event(&self, event: super::ProtocolEvent) -> Result<()> {
		match event {
			super::ProtocolEvent::DeviceConnected { device_id } => {
				self.logger
					.info(&format!(
						"Device {} connected - file transfer available",
						device_id
					))
					.await;
			}
			super::ProtocolEvent::DeviceDisconnected { device_id } => {
				self.logger
					.info(&format!(
						"Device {} disconnected - pausing active transfers",
						device_id
					))
					.await;
				// TODO: Pause transfers to this device
			}
			super::ProtocolEvent::ConnectionFailed { device_id, reason } => {
				self.logger
					.warn(&format!(
						"Connection to device {} failed: {} - cancelling transfers",
						device_id, reason
					))
					.await;
				// TODO: Cancel transfers to this device
			}
			_ => {}
		}
		Ok(())
	}
}

/// Why a file does not take the place of a folder here, nor the reverse: only a sender that
/// names its copies says that Replace was chosen.
fn older_sender(path: &Path, there: &str, arriving: &str) -> String {
	format!(
		"There is a {there} named {} here, and a {arriving} from an older WingDrive cannot take its place. Update WingDrive on the device that sends, or remove the {there} first",
		path.display()
	)
}

/// What a copy wants to do at a path.
#[derive(Debug, Clone, Copy, PartialEq)]
enum CopyAccess {
	/// Look at what is there, and write
	Write,
	/// Move what is there out of the way as well
	SetAside,
}

const NO_NAME: &str = "A copy can only name the items in its own folder";

/// Where the items called `names` are in `folder`. `None` when one is not a plain name: it
/// comes from another device, and `join` would follow it to another place.
fn items_in(folder: &Path, names: &[String]) -> Option<Vec<PathBuf>> {
	let is_plain = |name: &str| {
		let mut parts = Path::new(name).components();
		// The comparison finds what `components` leaves out, as in `name/`.
		matches!(
			(parts.next(), parts.next()),
			(Some(std::path::Component::Normal(only)), None) if only == name
		)
	};
	names
		.iter()
		.map(|name| is_plain(name).then(|| folder.join(name)))
		.collect()
}

fn not_allowed(path: &Path) -> String {
	format!("Destination path not allowed: {}", path.display())
}

/// Whether `path` is a folder, and not a link to one.
async fn is_folder(path: &Path) -> bool {
	tokio::fs::symlink_metadata(path)
		.await
		.is_ok_and(|meta| meta.is_dir())
}

/// Writes one message of a pull stream: type, length, body.
async fn write_message(
	send: &mut (dyn tokio::io::AsyncWrite + Send + Unpin),
	message: &FileTransferMessage,
) -> Result<()> {
	use tokio::io::AsyncWriteExt;

	let data = rmp_serde::to_vec(message)
		.map_err(|e| NetworkingError::Protocol(format!("Serialization failed: {}", e)))?;
	let failed = |e| NetworkingError::Protocol(format!("Failed to write message: {}", e));
	send.write_u8(0).await.map_err(failed)?;
	send.write_all(&(data.len() as u32).to_be_bytes())
		.await
		.map_err(failed)?;
	send.write_all(&data).await.map_err(failed)?;
	send.flush().await.map_err(failed)
}

async fn write_at(path: &Path, offset: u64, data: &[u8]) -> std::result::Result<(), String> {
	use tokio::io::{AsyncSeekExt, AsyncWriteExt};

	let mut file = tokio::fs::OpenOptions::new()
		.write(true)
		.open(path)
		.await
		.map_err(|e| format!("Failed to open file for writing: {}", e))?;

	// Seek to the correct position and write the chunk
	file.seek(std::io::SeekFrom::Start(offset))
		.await
		.map_err(|e| format!("Failed to seek in file: {}", e))?;
	file.write_all(data)
		.await
		.map_err(|e| format!("Failed to write chunk data: {}", e))?;
	file.flush()
		.await
		.map_err(|e| format!("Failed to flush file: {}", e))
}

/// Runs a Wingdrop step that touches the disk off the async workers.
async fn run_blocking<T: Send + 'static>(
	step: impl FnOnce() -> std::result::Result<T, crate::service::wingdrop::WingdropError>
		+ Send
		+ 'static,
) -> Result<T> {
	tokio::task::spawn_blocking(step)
		.await
		.map_err(|e| NetworkingError::Protocol(e.to_string()))?
		.map_err(|e| NetworkingError::Protocol(e.to_string()))
}

/// The pushes one stream carried, abandoned when the stream ends.
///
/// A sender streams a whole push over one stream, so a push whose
/// completion has not arrived by the time the stream closes, errors or is
/// dropped with its task will never finish. Dropping its partial here keeps
/// it from sitting beside the destination until the next start.
struct StreamReceives {
	staged: Arc<std::sync::Mutex<HashMap<Uuid, StagedReceive>>>,
	sessions: Arc<RwLock<HashMap<Uuid, TransferSession>>>,
	transfer_ids: Vec<Uuid>,
}

impl Drop for StreamReceives {
	fn drop(&mut self) {
		if let Ok(mut sessions) = self.sessions.write() {
			for id in &self.transfer_ids {
				if let Some(session) = sessions.get_mut(id) {
					// The record stays for a while, and would keep the names of a whole
					// folder with it.
					session.copy = None;
					if session.state == TransferState::Active {
						session.set_state(TransferState::Failed(
							"stream closed before the transfer completed".into(),
						));
					}
				}
			}
		}
		let abandoned: Vec<StagedReceive> = {
			let Ok(mut staged) = self.staged.lock() else {
				return;
			};
			self.transfer_ids
				.iter()
				.filter_map(|id| staged.remove(id))
				.collect()
		};
		if abandoned.is_empty() {
			return;
		}
		tracing::warn!(
			count = abandoned.len(),
			"A stream closed before its receives were complete"
		);
	}
}

impl NetworkingError {
	pub fn transfer_not_found(transfer_id: Uuid) -> Self {
		Self::Protocol(format!("Transfer not found: {}", transfer_id))
	}

	pub fn file_system(message: String) -> Self {
		Self::Protocol(format!("File system error: {}", message))
	}
}

// Custom error variants for file transfer
impl NetworkingError {
	pub fn transfer_not_found_error(transfer_id: Uuid) -> Self {
		Self::Protocol(format!("Transfer not found: {}", transfer_id))
	}

	pub fn file_system_error(message: String) -> Self {
		Self::Protocol(format!("File system error: {}", message))
	}
}

#[cfg(test)]
mod tests {
	mod stream;

	use super::*;
	use crate::service::network::protocol::ProtocolHandler;
	use crate::service::network::utils::logging::SilentLogger;

	#[tokio::test]
	async fn test_file_transfer_handler_creation() {
		let logger = Arc::new(SilentLogger);
		let handler = FileTransferProtocolHandler::new_default(logger);
		assert_eq!(handler.protocol_name(), "file_transfer");
		assert!(handler.get_active_transfers().is_empty());
	}

	#[tokio::test]
	async fn test_transfer_session_lifecycle() {
		let logger = Arc::new(SilentLogger);
		let handler = FileTransferProtocolHandler::new_default(logger);
		let transfer_id = Uuid::new_v4();

		// Initially no session
		assert!(handler.get_session(&transfer_id).is_none());

		// Update state should fail for non-existent session
		assert!(handler
			.update_session_state(&transfer_id, TransferState::Active)
			.is_err());
	}

	/// How long the transfer took does not count: a client can ask for its result after a long
	/// one as well.
	#[tokio::test]
	async fn the_record_of_a_transfer_goes_a_while_after_its_end() {
		const HOUR: Duration = Duration::from_secs(3600);

		let handler = FileTransferProtocolHandler::new_default(Arc::new(SilentLogger));
		let file = tempfile::NamedTempFile::new().unwrap();
		let mut started = Vec::new();
		for _ in 0..4 {
			let path = file.path().to_path_buf();
			let transfer =
				handler.initiate_transfer(Uuid::new_v4(), path, TransferMode::TrustedCopy);
			started.push(transfer.await.unwrap());
		}
		for session in handler.sessions.write().unwrap().values_mut() {
			session.created_at -= 2 * HOUR;
		}
		let states = [
			TransferState::Active,
			TransferState::Completed,
			TransferState::Failed("no".into()),
			TransferState::Cancelled,
		];
		for (id, state) in started.iter().zip(&states) {
			handler.update_session_state(id, state.clone()).unwrap();
		}
		let left = || {
			let states = started.iter().filter_map(|id| handler.get_session(id));
			states.map(|session| session.state).collect::<Vec<_>>()
		};
		handler.cleanup_old_transfers(HOUR);
		assert_eq!(left(), states);
		handler.cleanup_old_transfers(Duration::ZERO);
		assert_eq!(left(), [TransferState::Active]);
	}

	/// Accept a push of `size` bytes to `name` under an allowed root.
	async fn accept_push(
		handler: &FileTransferProtocolHandler,
		root: &Path,
		name: &str,
		size: u64,
	) -> (Uuid, PathBuf) {
		handler.add_allowed_path(root.to_path_buf());
		let destination = root.join(name);
		let transfer_id = Uuid::new_v4();
		let metadata = FileMetadata {
			name: name.to_string(),
			size,
			modified: None,
			is_directory: false,
			checksum: None,
			mime_type: None,
		};
		handler
			.handle_incoming_transfer_request(
				Uuid::new_v4(),
				transfer_id,
				metadata,
				destination.to_string_lossy().to_string(),
				None,
			)
			.await
			.unwrap();
		(transfer_id, destination)
	}

	async fn push_chunks(handler: &FileTransferProtocolHandler, transfer_id: Uuid, payload: &[u8]) {
		for (index, chunk) in payload.chunks(64 * 1024).enumerate() {
			handler
				.write_chunk_to_file(&transfer_id, index as u32, chunk)
				.await
				.unwrap();
		}
	}

	fn partials(dir: &Path) -> Vec<String> {
		std::fs::read_dir(dir)
			.unwrap()
			.filter_map(|entry| entry.ok())
			.map(|entry| entry.file_name().to_string_lossy().to_string())
			.filter(|name| name.starts_with(".wing-part-"))
			.collect()
	}

	fn temp_root() -> (tempfile::TempDir, PathBuf) {
		let dir = tempfile::tempdir().unwrap();
		let root = dir.path().canonicalize().unwrap();
		(dir, root)
	}

	#[tokio::test]
	async fn test_push_completion_verifies_full_file_hash() {
		let handler = FileTransferProtocolHandler::new_default(Arc::new(SilentLogger));
		let (_dir, root) = temp_root();
		let payload = vec![7u8; 3 * 1024 * 1024];
		let (transfer_id, destination) =
			accept_push(&handler, &root, "received.bin", payload.len() as u64).await;
		push_chunks(&handler, transfer_id, &payload).await;
		assert!(
			!destination.exists(),
			"chunks must not land at the destination before verification"
		);

		let good = blake3::hash(&payload).to_hex().to_string();
		handler
			.handle_incoming_transfer_complete(transfer_id, good, payload.len() as u64)
			.await
			.expect("matching full hash completes the transfer");
		assert_eq!(
			handler.get_session(&transfer_id).unwrap().state,
			TransferState::Completed
		);
		assert_eq!(tokio::fs::read(&destination).await.unwrap(), payload);
		assert!(partials(&root).is_empty());
	}

	#[tokio::test]
	async fn test_push_replaces_longer_destination_without_stale_bytes() {
		let handler = FileTransferProtocolHandler::new_default(Arc::new(SilentLogger));
		let (_dir, root) = temp_root();
		let payload = vec![2u8; 1024];
		let (transfer_id, destination) =
			accept_push(&handler, &root, "shrunk.bin", payload.len() as u64).await;
		tokio::fs::write(&destination, vec![1u8; 10 * 1024])
			.await
			.unwrap();

		push_chunks(&handler, transfer_id, &payload).await;
		let hash = blake3::hash(&payload).to_hex().to_string();
		handler
			.handle_incoming_transfer_complete(transfer_id, hash, payload.len() as u64)
			.await
			.unwrap();
		assert_eq!(tokio::fs::read(&destination).await.unwrap(), payload);
	}

	#[tokio::test]
	async fn duplicate_transfer_does_not_replace_the_active_receive() {
		let handler = FileTransferProtocolHandler::new_default(Arc::new(SilentLogger));
		let (_dir, root) = temp_root();
		let (id, destination) = accept_push(&handler, &root, "existing", 3).await;
		push_chunks(&handler, id, b"new").await;
		assert!(handler
			.stage_push(id, &root.join("second"), None)
			.await
			.is_err());
		let digest = blake3::hash(b"new").to_hex().to_string();
		handler
			.handle_incoming_transfer_complete(id, digest, 3)
			.await
			.unwrap();
		assert_eq!(tokio::fs::read(destination).await.unwrap(), b"new");
		assert!(!root.join("second").exists());
	}

	#[tokio::test]
	async fn missing_digest_and_short_payload_preserve_existing_destination() {
		for (declared, digest) in [
			(3, String::new()),
			(4, blake3::hash(b"new").to_hex().to_string()),
		] {
			let handler = FileTransferProtocolHandler::new_default(Arc::new(SilentLogger));
			let (_dir, root) = temp_root();
			let (id, destination) = accept_push(&handler, &root, "existing", declared).await;
			tokio::fs::write(&destination, b"old").await.unwrap();
			push_chunks(&handler, id, b"new").await;
			assert!(handler
				.handle_incoming_transfer_complete(id, digest, 3)
				.await
				.is_err());
			assert_eq!(tokio::fs::read(destination).await.unwrap(), b"old");
		}
	}

	#[tokio::test]
	async fn test_zero_byte_push_lands_empty_destination_on_completion() {
		let handler = FileTransferProtocolHandler::new_default(Arc::new(SilentLogger));
		let (_dir, root) = temp_root();
		let destination = root.join("emptied.bin");
		tokio::fs::write(&destination, vec![1u8; 10 * 1024])
			.await
			.unwrap();

		let (transfer_id, destination) = accept_push(&handler, &root, "emptied.bin", 0).await;
		assert_eq!(
			tokio::fs::metadata(&destination).await.unwrap().len(),
			10 * 1024,
			"the old file stays until the empty push verifies"
		);

		let empty_hash = blake3::hash(&[]).to_hex().to_string();
		handler
			.handle_incoming_transfer_complete(transfer_id, empty_hash, 0)
			.await
			.expect("a zero-byte push verifies against the empty partial");
		assert_eq!(tokio::fs::metadata(&destination).await.unwrap().len(), 0);
		assert!(partials(&root).is_empty());
	}

	#[tokio::test]
	async fn test_push_keeps_destination_until_verified() {
		let handler = FileTransferProtocolHandler::new_default(Arc::new(SilentLogger));
		let (_dir, root) = temp_root();
		let destination = root.join("kept.bin");
		let existing = vec![1u8; 10 * 1024];
		tokio::fs::write(&destination, &existing).await.unwrap();

		let payload = vec![3u8; 200 * 1024];
		let (transfer_id, destination) =
			accept_push(&handler, &root, "kept.bin", payload.len() as u64).await;
		push_chunks(&handler, transfer_id, &payload[..128 * 1024]).await;

		assert_eq!(
			tokio::fs::read(&destination).await.unwrap(),
			existing,
			"a push that has not completed must not touch the old file"
		);
		assert_eq!(partials(&root).len(), 1);
	}

	#[tokio::test]
	async fn test_push_completion_rejects_corrupted_file() {
		let handler = FileTransferProtocolHandler::new_default(Arc::new(SilentLogger));
		let (_dir, root) = temp_root();
		// Large enough that the sampled content hash would skip the middle.
		let mut payload = vec![7u8; 3 * 1024 * 1024];
		let sent_hash = blake3::hash(&payload).to_hex().to_string();
		let middle = payload.len() / 2;
		payload[middle] ^= 0xff;
		let (transfer_id, destination) =
			accept_push(&handler, &root, "received.bin", payload.len() as u64).await;
		push_chunks(&handler, transfer_id, &payload).await;

		let result = handler
			.handle_incoming_transfer_complete(transfer_id, sent_hash, payload.len() as u64)
			.await;
		assert!(result.is_err(), "a flipped byte must fail verification");
		assert!(
			matches!(
				handler.get_session(&transfer_id).unwrap().state,
				TransferState::Failed(_)
			),
			"session must record the failure"
		);
		assert!(
			!destination.exists(),
			"corrupted file must not be left at the destination"
		);
		crate::service::network::protocol::staged_receive::tests::eventually(
			"the corrupted partial to be removed",
			|| partials(&root).is_empty(),
		)
		.await;
	}

	#[tokio::test]
	async fn test_short_push_keeps_old_destination() {
		let handler = FileTransferProtocolHandler::new_default(Arc::new(SilentLogger));
		let (_dir, root) = temp_root();
		let destination = root.join("short.bin");
		tokio::fs::write(&destination, b"old").await.unwrap();

		let payload = vec![5u8; 100 * 1024];
		let (transfer_id, destination) =
			accept_push(&handler, &root, "short.bin", payload.len() as u64).await;
		push_chunks(&handler, transfer_id, &payload[..64 * 1024]).await;

		let result = handler
			.handle_incoming_transfer_complete(
				transfer_id,
				blake3::hash(&payload).to_hex().to_string(),
				payload.len() as u64,
			)
			.await;
		assert!(result.is_err(), "missing bytes must fail the size check");
		assert_eq!(tokio::fs::read(&destination).await.unwrap(), b"old");
		crate::service::network::protocol::staged_receive::tests::eventually(
			"the short partial to be removed",
			|| partials(&root).is_empty(),
		)
		.await;
	}

	#[tokio::test]
	async fn test_stream_end_discards_unfinished_push() {
		let handler = FileTransferProtocolHandler::new_default(Arc::new(SilentLogger));
		let (_dir, root) = temp_root();
		let payload = vec![9u8; 200 * 1024];
		let (transfer_id, destination) =
			accept_push(&handler, &root, "dropped.bin", payload.len() as u64).await;
		push_chunks(&handler, transfer_id, &payload[..64 * 1024]).await;
		assert_eq!(partials(&root).len(), 1);

		drop(StreamReceives {
			staged: handler.staged.clone(),
			sessions: handler.sessions.clone(),
			transfer_ids: vec![transfer_id],
		});

		crate::service::network::protocol::staged_receive::tests::eventually(
			"the partial to go",
			|| partials(&root).is_empty(),
		)
		.await;
		assert!(!destination.exists());
		assert!(matches!(
			handler.get_session(&transfer_id).unwrap().state,
			TransferState::Failed(_)
		));
	}

	// Path validation security tests

	#[tokio::test]
	async fn test_is_path_allowed_rejects_paths_outside_allowed_locations() {
		let logger = Arc::new(SilentLogger);
		let handler = FileTransferProtocolHandler::new_default(logger);

		// Create a temp directory as the only allowed location
		let temp_dir = std::env::temp_dir().join("wingdrive_test_allowed");
		std::fs::create_dir_all(&temp_dir).ok();
		handler.set_allowed_paths(vec![temp_dir.clone()]);

		// Test: Path outside allowed location should be REJECTED
		let outside_path = std::path::Path::new("/etc/passwd");
		assert!(
			!handler.is_path_allowed(outside_path).await,
			"Paths outside allowed locations must be rejected"
		);

		// Test: Windows system path should be REJECTED
		#[cfg(windows)]
		{
			let system_path = std::path::Path::new("C:\\Windows\\System32\\config\\SAM");
			assert!(
				!handler.is_path_allowed(system_path).await,
				"System paths must be rejected"
			);
		}

		// Clean up
		std::fs::remove_dir_all(&temp_dir).ok();
	}

	#[tokio::test]
	async fn test_is_path_allowed_accepts_paths_inside_allowed_locations() {
		let logger = Arc::new(SilentLogger);
		let handler = FileTransferProtocolHandler::new_default(logger);

		// Create a temp directory as the allowed location
		let temp_dir = std::env::temp_dir().join("wingdrive_test_allowed_inner");
		let inner_path = temp_dir.join("subdir").join("file.txt");
		std::fs::create_dir_all(inner_path.parent().unwrap()).ok();
		std::fs::write(&inner_path, "test content").ok();

		handler.set_allowed_paths(vec![temp_dir.clone()]);

		// Test: Path inside allowed location should be ACCEPTED
		assert!(
			handler.is_path_allowed(&inner_path).await,
			"Paths inside allowed locations should be accepted"
		);

		// Clean up
		std::fs::remove_dir_all(&temp_dir).ok();
	}

	#[tokio::test]
	async fn test_is_path_allowed_rejects_traversal_attempts() {
		let logger = Arc::new(SilentLogger);
		let handler = FileTransferProtocolHandler::new_default(logger);

		// Create a temp directory as the only allowed location
		let temp_dir = std::env::temp_dir().join("wingdrive_test_traversal");
		std::fs::create_dir_all(&temp_dir).ok();
		handler.set_allowed_paths(vec![temp_dir.clone()]);

		// Test: Path traversal attempt should be REJECTED
		// Note: canonicalize() will resolve this, but if it resolves outside, it's rejected
		let traversal_path = temp_dir.join("..").join("..").join("etc").join("passwd");
		assert!(
			!handler.is_path_allowed(&traversal_path).await,
			"Path traversal attempts must be rejected"
		);

		// Clean up
		std::fs::remove_dir_all(&temp_dir).ok();
	}

	#[tokio::test]
	async fn test_is_path_allowed_denies_all_when_no_paths_configured() {
		let logger = Arc::new(SilentLogger);
		let handler = FileTransferProtocolHandler::new_default(logger);

		// Don't configure any allowed paths - this should deny ALL access (fail-safe)
		let any_path = std::env::temp_dir().join("some_file.txt");
		assert!(
			!handler.is_path_allowed(&any_path).await,
			"When no allowed paths configured, all access should be denied"
		);
	}

	#[tokio::test]
	async fn test_add_allowed_path_works() {
		let logger = Arc::new(SilentLogger);
		let handler = FileTransferProtocolHandler::new_default(logger);

		let temp_dir = std::env::temp_dir().join("wingdrive_test_add_path");
		std::fs::create_dir_all(&temp_dir).ok();
		let file_path = temp_dir.join("test_file.txt");
		std::fs::write(&file_path, "content").ok();

		// Initially denied
		assert!(!handler.is_path_allowed(&file_path).await);

		// Add the path
		handler.add_allowed_path(temp_dir.clone());

		// Now allowed
		assert!(
			handler.is_path_allowed(&file_path).await,
			"add_allowed_path should permit access to paths within the added directory"
		);

		// Clean up
		std::fs::remove_dir_all(&temp_dir).ok();
	}
}
