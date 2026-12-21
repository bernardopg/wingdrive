//! On-demand SHA-256 of one local file, for checking it against a published checksum.
//!
//! Content identity (`cas_id`) samples large files, so it cannot be compared with a
//! hash a download page publishes. This query reads the whole file instead, and
//! only when the Inspector asks for it.

use crate::{
	context::CoreContext,
	domain::addressing::WingPath,
	infra::query::{LibraryQuery, QueryError, QueryResult},
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use specta::Type;
use std::{io::Read, path::Path};

/// Input for hashing one local file.
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct FileChecksumInput {
	/// Physical path of the file on this device.
	pub path: WingPath,
}

/// SHA-256 digest of the file's full contents.
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct FileChecksumOutput {
	/// Lowercase hexadecimal digest, as `sha256sum` prints it.
	pub sha256: String,
}

/// Hashes a local file off the async runtime, so large files do not stall the daemon.
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct FileChecksumQuery {
	pub input: FileChecksumInput,
}

impl LibraryQuery for FileChecksumQuery {
	type Input = FileChecksumInput;
	type Output = FileChecksumOutput;

	fn from_input(input: Self::Input) -> QueryResult<Self> {
		Ok(Self { input })
	}

	async fn execute(
		self,
		context: std::sync::Arc<CoreContext>,
		session: crate::infra::api::SessionContext,
	) -> QueryResult<Self::Output> {
		let input = self.input.path;
		let sha256 = if let Some(path) = input.as_local_path() {
			checksum_local_file(path).await?
		} else {
			let (slug, path) = input.as_physical().ok_or_else(|| {
				QueryError::InvalidInput("Checksums require a physical file".into())
			})?;
			let library_id = session
				.current_library_id
				.ok_or_else(|| QueryError::InvalidInput("Select a library".into()))?;
			let library = context
				.libraries()
				.await
				.get_library(library_id)
				.await
				.ok_or(QueryError::LibraryNotFound(library_id))?;
			let peer = library.resolve_device_slug(slug).ok_or_else(|| {
				QueryError::InvalidInput("Device is missing from the library".into())
			})?;
			remote_checksum(&context, peer, path)
				.await
				.map_err(|e| QueryError::Internal(e.to_string()))?
		};
		Ok(FileChecksumOutput { sha256 })
	}
}

pub(crate) async fn remote_checksum(
	context: &CoreContext,
	peer: uuid::Uuid,
	path: &Path,
) -> anyhow::Result<String> {
	use crate::service::network::protocol::file_transfer::FileTransferMessage;
	use anyhow::{ensure, Context};
	use tokio::io::{AsyncReadExt, AsyncWriteExt};

	let network = context
		.get_networking()
		.await
		.context("Networking is unavailable")?;
	let node = network
		.device_registry()
		.read()
		.await
		.get_node_by_device(peer)
		.context("Device is unavailable")?;
	let endpoint = network
		.endpoint()
		.context("Networking endpoint is unavailable")?;
	let request = rmp_serde::to_vec(&FileTransferMessage::DigestRequest {
		source_path: path.to_owned(),
	})?;
	let checksum = tokio::time::timeout(std::time::Duration::from_secs(30), async {
		let connection = endpoint
			.connect(iroh::EndpointAddr::new(node), b"wingdrive/filetransfer/1")
			.await?;
		let (mut sender, mut receiver) = connection.open_bi().await?;
		sender.write_u8(0).await?;
		sender.write_u32(u32::try_from(request.len())?).await?;
		sender.write_all(&request).await?;
		sender.flush().await?;
		ensure!(receiver.read_u8().await? == 0, "Unexpected digest response");
		let len = receiver.read_u32().await? as usize;
		ensure!(len <= 512, "Invalid digest response size");
		let mut response = vec![0; len];
		receiver.read_exact(&mut response).await?;
		match rmp_serde::from_slice::<FileTransferMessage>(&response)? {
			FileTransferMessage::DigestResponse {
				sha256: Some(digest),
			} => Ok(digest),
			_ => anyhow::bail!("Peer could not hash the source"),
		}
	})
	.await??;
	Ok(checksum)
}

/// Validates and hashes one local file; the query's body, kept apart so tests reach it.
pub(crate) async fn checksum_local_file(path: &Path) -> QueryResult<String> {
	if !path.is_absolute() {
		return Err(QueryError::InvalidInput(format!(
			"Path is not absolute: {}",
			path.display()
		)));
	}

	let metadata = tokio::fs::metadata(path)
		.await
		.map_err(|error| QueryError::io_error(path.display().to_string(), error))?;
	if !metadata.is_file() {
		return Err(QueryError::InvalidInput(format!(
			"Path is not a file: {}",
			path.display()
		)));
	}

	let hash_path = path.to_path_buf();
	tokio::task::spawn_blocking(move || sha256_file(&hash_path))
		.await
		.map_err(|error| QueryError::Internal(format!("Checksum worker failed: {error}")))?
		.map_err(|error| QueryError::io_error(path.display().to_string(), error))
}

fn sha256_file(path: &Path) -> std::io::Result<String> {
	let mut file = std::fs::File::open(path)?;
	let mut hasher = Sha256::new();
	let mut buffer = vec![0u8; 1024 * 1024];
	loop {
		let read = file.read(&mut buffer)?;
		if read == 0 {
			break;
		}
		hasher.update(&buffer[..read]);
	}
	Ok(hex::encode(hasher.finalize()))
}

crate::register_library_query!(FileChecksumQuery, "files.checksum");

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn matches_known_sha256_digests() {
		let temporary = tempfile::tempdir().unwrap();
		let empty = temporary.path().join("empty");
		let abc = temporary.path().join("abc");
		std::fs::write(&empty, b"").unwrap();
		std::fs::write(&abc, b"abc").unwrap();

		assert_eq!(
			sha256_file(&empty).unwrap(),
			"e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
		);
		assert_eq!(
			sha256_file(&abc).unwrap(),
			"ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
		);
	}

	#[test]
	fn hashes_across_buffer_boundaries() {
		let temporary = tempfile::tempdir().unwrap();
		let large = temporary.path().join("large");
		// Three full buffers plus a tail, so the read loop runs several times.
		let contents = vec![b'a'; 3 * 1024 * 1024 + 17];
		std::fs::write(&large, &contents).unwrap();

		assert_eq!(
			sha256_file(&large).unwrap(),
			hex::encode(Sha256::digest(&contents))
		);
	}
	#[tokio::test]
	async fn query_body_hashes_files_and_rejects_other_paths() {
		let temporary = tempfile::tempdir().unwrap();
		let abc = temporary.path().join("abc");
		std::fs::write(&abc, b"abc").unwrap();

		assert_eq!(
			checksum_local_file(&abc).await.unwrap(),
			"ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
		);
		assert!(matches!(
			checksum_local_file(Path::new("relative/abc")).await,
			Err(QueryError::InvalidInput(_))
		));
		assert!(matches!(
			checksum_local_file(temporary.path()).await,
			Err(QueryError::InvalidInput(_))
		));
		assert!(checksum_local_file(&temporary.path().join("missing"))
			.await
			.is_err());
	}
}
