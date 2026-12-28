//! What a copy asks the paired device it writes to, before it sends files.

use std::{
	path::{Path, PathBuf},
	sync::Arc,
	time::{Duration, SystemTime},
};

use anyhow::{Context, Result};
use tokio::io::AsyncWriteExt;
use uuid::Uuid;

use crate::{
	library::Library,
	service::network::{
		core::FILE_TRANSFER_ALPN,
		protocol::{
			file_transfer::FileTransferMessage,
			folder_tree::{portable, FolderTree},
			frame,
		},
		NetworkingService,
	},
};

/// Paths in one request, to stay far below the largest frame.
const PATHS_PER_REQUEST: usize = 2000;

/// How long a question about the destination may hold up a copy or a dialog.
const ANSWER_TIMEOUT: Duration = Duration::from_secs(10);

/// Sends one request to a paired device and returns its answer. `None` when it
/// closes the stream without one: its version does not know the request.
async fn ask(
	network: &NetworkingService,
	peer: Uuid,
	request: &FileTransferMessage,
) -> Result<Option<FileTransferMessage>> {
	let node = network
		.device_registry()
		.read()
		.await
		.get_node_by_device(peer)
		.context("The device is not connected")?;
	// Only the answer about a folder lists what it holds.
	let limit = match request {
		FileTransferMessage::PullRequest { .. } => frame::MAX_FOLDER_LIST,
		_ => frame::MAX_MESSAGE,
	};
	let request = rmp_serde::to_vec(request)?;
	let connection = network.dial(node, FILE_TRANSFER_ALPN).await?;
	let (mut send, mut receive) = connection.open_bi().await?;
	send.write_u8(0).await?;
	frame::write_frame(&mut send, &request, frame::MAX_MESSAGE).await?;
	send.finish()?;
	// A type byte comes before the message.
	if receive.read(&mut [0]).await?.is_none() {
		return Ok(None);
	}
	let message = frame::read_frame(&mut receive, limit)
		.await?
		.context("The answer is cut short")?;
	Ok(Some(rmp_serde::from_slice(&message)?))
}

async fn network_of(library: &Library) -> Result<Arc<NetworkingService>> {
	library
		.core_context()
		.get_networking()
		.await
		.context("Networking service not available")
}

/// Makes `destination` and the folders of `tree` below it on a paired device.
pub(super) async fn create_folders(
	library: &Library,
	peer: Uuid,
	destination: &str,
	tree: &FolderTree,
) -> Result<()> {
	let network = network_of(library).await?;
	let folders: Vec<String> = tree.folders.iter().map(|path| portable(path)).collect();
	// An empty folder still needs one request, for itself.
	let mut batches: Vec<&[String]> = folders.chunks(PATHS_PER_REQUEST).collect();
	if batches.is_empty() {
		batches.push(&[]);
	}
	for batch in batches {
		let request = FileTransferMessage::CreateFolders {
			root: destination.to_string(),
			folders: batch.to_vec(),
		};
		match ask(&network, peer, &request).await? {
			Some(FileTransferMessage::CreateFoldersResponse { error: None }) => {}
			Some(FileTransferMessage::CreateFoldersResponse { error: Some(error) }) => {
				anyhow::bail!("{error}")
			}
			_ => anyhow::bail!(
				"The other device runs a WingDrive that cannot receive folders. Update it, then try again"
			),
		}
	}
	Ok(())
}

/// Whether `path` on a paired device is a folder that it lets this one copy.
pub(super) async fn is_folder(library: &Library, peer: Uuid, path: &Path) -> bool {
	let Ok(network) = network_of(library).await else {
		return false;
	};
	let request = FileTransferMessage::PullRequest {
		transfer_id: Uuid::new_v4(),
		source_path: path.to_string_lossy().replace('\\', "/").into(),
		requested_by: crate::device::get_current_device_id(),
	};
	matches!(
		tokio::time::timeout(ANSWER_TIMEOUT, ask(&network, peer, &request)).await,
		Ok(Ok(Some(FileTransferMessage::FolderContents { .. })))
	)
}

/// Which of `paths` already exist on the paired device behind `slug`. `None`
/// when it is unknown or too old to be asked, and an error when it did not
/// answer: something may be there then.
pub(crate) async fn taken(
	library: &Library,
	slug: &str,
	paths: &[&Path],
) -> Result<Option<Vec<bool>>> {
	let Some(peer) = library.resolve_device_slug(slug) else {
		return Ok(None);
	};
	let network = network_of(library).await?;
	let mut all = Vec::with_capacity(paths.len());
	for batch in paths.chunks(PATHS_PER_REQUEST) {
		let request = FileTransferMessage::TargetsRequest {
			paths: batch
				.iter()
				.map(|path| path.to_string_lossy().into_owned())
				.collect(),
		};
		let answer = tokio::time::timeout(ANSWER_TIMEOUT, ask(&network, peer, &request))
			.await
			.context("The device did not answer in time")??;
		match answer {
			Some(FileTransferMessage::TargetsResponse { taken }) if taken.len() == batch.len() => {
				all.extend(taken)
			}
			Some(answer) => anyhow::bail!("Unexpected answer: {answer:?}"),
			None => return Ok(None),
		}
	}
	Ok(Some(all))
}

/// What a source held before it was sent. A move deletes the source only when
/// this still describes it: anything else exists on this device alone.
pub(super) struct Snapshot {
	files: Vec<(PathBuf, u64, Option<SystemTime>)>,
	left_out: usize,
	/// The receiver may keep only one of two names that differ in case.
	may_collide: bool,
}

impl Snapshot {
	pub(super) async fn of(path: &Path) -> std::io::Result<Self> {
		let tree = if path.is_dir() {
			FolderTree::read(path).await?
		} else {
			FolderTree {
				files: vec![PathBuf::new()],
				..Default::default()
			}
		};
		let may_collide = tree.has_names_that_differ_only_in_case();
		let mut files = Vec::with_capacity(tree.files.len());
		for relative in tree.files {
			// Joining nothing would add a separator to the name of a file.
			let file = if relative.as_os_str().is_empty() {
				path.to_path_buf()
			} else {
				path.join(&relative)
			};
			let meta = tokio::fs::metadata(file).await?;
			files.push((relative, meta.len(), meta.modified().ok()));
		}
		Ok(Self {
			files,
			left_out: tree.left_out,
			may_collide,
		})
	}

	/// The error says why the source has to stay.
	pub(super) async fn is_still(&self, path: &Path) -> std::result::Result<(), String> {
		if path.to_str().is_none() {
			return Err("its name is not valid UTF-8 and was changed on the way".into());
		}
		if self.left_out > 0 {
			return Err(format!(
				"{} links, special files or unreadable names in it were not sent",
				self.left_out
			));
		}
		if self.may_collide {
			return Err("two names in it differ only in case, and the other device may have kept one of them".into());
		}
		let now = Self::of(path).await.map_err(|e| e.to_string())?;
		if now.left_out > 0 || now.files != self.files {
			return Err("it changed while it was being sent".into());
		}
		Ok(())
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[tokio::test]
	async fn a_moved_source_goes_only_when_all_of_it_was_sent() {
		let dir = tempfile::tempdir().unwrap();
		let folder = dir.path().join("photos");
		std::fs::create_dir_all(folder.join("empty")).unwrap();
		std::fs::write(folder.join("a.jpg"), "a").unwrap();

		for source in [folder.clone(), folder.join("a.jpg")] {
			let before = Snapshot::of(&source).await.unwrap();
			assert_eq!(before.is_still(&source).await, Ok(()));
		}

		let before = Snapshot::of(&folder).await.unwrap();
		std::fs::write(folder.join("late.jpg"), "b").unwrap();
		assert!(before.is_still(&folder).await.is_err());

		#[cfg(unix)]
		{
			std::os::unix::fs::symlink("a.jpg", folder.join("link")).unwrap();
			let before = Snapshot::of(&folder).await.unwrap();
			assert!(before.is_still(&folder).await.is_err());
		}

		#[cfg(target_os = "linux")]
		{
			let folder = dir.path().join("case");
			std::fs::create_dir(&folder).unwrap();
			std::fs::write(folder.join("a.txt"), "1").unwrap();
			std::fs::write(folder.join("A.txt"), "2").unwrap();
			let before = Snapshot::of(&folder).await.unwrap();
			assert!(before.is_still(&folder).await.is_err());
		}
	}
}
