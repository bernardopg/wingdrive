//! The folder that receives drops, and whether it can.
//!
//! Paired devices are told, so a sender sees the problem before it sends.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use specta::Type;

use super::{WingdropCause, AUTO_ACCEPT_SPARE_BYTES};
use crate::config::app_config::WingdropConfig;
use crate::context::CoreContext;
use crate::service::network::device::ReceivingState;

/// Names the folder that receives drops while the settings name none. A server
/// without a desktop has no Downloads folder that outlives its container.
pub const FOLDER_VARIABLE: &str = "WING_WINGDROP_DIR";

/// How often the folder is looked at. The answer costs no disk access beyond
/// the folder's own metadata.
const CHECK_INTERVAL: Duration = Duration::from_secs(60);

/// Where the folder that receives drops was chosen.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum WingdropFolderSource {
	Settings,
	/// The `WING_WINGDROP_DIR` variable
	Environment,
	/// The system's Downloads folder, or a folder next to the data
	Default,
}

/// The folder that receives drops, as it is now.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct WingdropFolder {
	pub path: PathBuf,
	pub source: WingdropFolderSource,
	pub state: ReceivingState,
	/// `None` when the filesystem does not say
	pub free_bytes: Option<u64>,
	/// Whether the folder is part of the container this runs in. Recreating the
	/// container deletes the files.
	pub lost_with_container: bool,
}

impl WingdropFolder {
	/// Looks at the folder `config` leads to. Touches the disk.
	pub fn read(config: &WingdropConfig, data_dir: &Path) -> Self {
		let (path, source) = choose(config.destination.as_deref(), data_dir);
		let existing = existing_part(&path);
		Self {
			state: receiving_state(&path),
			free_bytes: existing.and_then(crate::infra::fs::free_space::available_bytes),
			lost_with_container: existing.is_some_and(is_in_container_layer),
			path,
			source,
		}
	}
}

/// Folder that receives drops: the one in the settings, else the one of
/// [`FOLDER_VARIABLE`], else the system's default.
///
/// Mobile apps may only write inside their container. On iOS the default is a
/// folder in Documents, which the Files app and the Explorer show; on Android
/// it is next to the core's data. Elsewhere it is Downloads. The bare home
/// folder is never the default: programs run files with well-known names
/// there, and a new `.profile` would not even overwrite anything.
pub fn destination_root(configured: Option<&Path>, data_dir: &Path) -> PathBuf {
	choose(configured, data_dir).0
}

fn choose(configured: Option<&Path>, data_dir: &Path) -> (PathBuf, WingdropFolderSource) {
	let variable = std::env::var_os(FOLDER_VARIABLE).filter(|value| !value.is_empty());
	if let Some(chosen) = chosen(configured, variable.map(PathBuf::from)) {
		return chosen;
	}
	let default = if cfg!(target_os = "ios") {
		ios_root(data_dir)
	} else if cfg!(target_os = "android") {
		data_dir.join("Wingdrop")
	} else {
		default_root(dirs::download_dir(), dirs::home_dir(), data_dir)
	};
	(default, WingdropFolderSource::Default)
}

/// `Documents` resolved, as the volume and the locations of an iPhone are.
fn ios_root(data_dir: &Path) -> PathBuf {
	dirs::document_dir()
		.map(|documents| documents.canonicalize().unwrap_or(documents))
		.unwrap_or_else(|| data_dir.to_path_buf())
		.join("Wingdrop")
}

/// Moves what earlier versions received from the app's private data, where
/// nobody could open it, to the folder in use now. A name already taken there
/// keeps its old place.
fn move_received(from: &Path, to: &Path) -> std::io::Result<()> {
	if from == to || !from.is_dir() {
		return Ok(());
	}
	std::fs::create_dir_all(to)?;
	for entry in std::fs::read_dir(from)? {
		let entry = entry?;
		let target = to.join(entry.file_name());
		if !target.try_exists()? {
			std::fs::rename(entry.path(), target)?;
		}
	}
	// Only an empty folder goes away.
	let _ = std::fs::remove_dir(from);
	Ok(())
}

fn chosen(
	configured: Option<&Path>,
	variable: Option<PathBuf>,
) -> Option<(PathBuf, WingdropFolderSource)> {
	configured
		.map(|path| (path.to_path_buf(), WingdropFolderSource::Settings))
		.or_else(|| variable.map(|path| (path, WingdropFolderSource::Environment)))
}

fn default_root(downloads: Option<PathBuf>, home: Option<PathBuf>, data_dir: &Path) -> PathBuf {
	downloads
		// `xdg-user-dirs` points a disabled folder at the home folder.
		.filter(|downloads| Some(downloads) != home.as_ref())
		.unwrap_or_else(|| home.as_deref().unwrap_or(data_dir).join("Wingdrop"))
}

/// Watches the folder that receives drops for as long as the core runs, and
/// tells connected peers when its state changes.
pub fn watch_destination(context: &Arc<CoreContext>) {
	let data_dir = context.data_dir.clone();
	let context = Arc::downgrade(context);
	tokio::spawn(async move {
		if cfg!(target_os = "ios") {
			let moved = tokio::task::spawn_blocking(move || {
				move_received(&data_dir.join("Wingdrop"), &ios_root(&data_dir))
			})
			.await;
			if let Ok(Err(error)) = moved {
				tracing::warn!("Could not move the received files to Documents: {error}");
			}
		}
		let mut last = None;
		loop {
			// Gone with the core.
			let Some(context) = context.upgrade() else {
				return;
			};
			let folder = check_destination(&context).await;
			drop(context);
			let seen = folder
				.as_ref()
				.map(|folder| (folder.path.clone(), folder.state));
			if seen != last {
				if let Some(folder) = &folder {
					log_folder(folder);
				}
				last = seen;
			}
			tokio::time::sleep(CHECK_INTERVAL).await;
		}
	});
}

fn log_folder(folder: &WingdropFolder) {
	let path = folder.path.display();
	match folder.state {
		ReceivingState::NotWritable => tracing::warn!(
			"Wingdrop cannot receive files: {path} is not a folder WingDrive can write to. \
			 Fix its permissions or mount, or choose another one with {FOLDER_VARIABLE} or \
			 `wing settings set --wingdrop-destination <folder>`"
		),
		ReceivingState::LowSpace => tracing::warn!(
			free_bytes = folder.free_bytes,
			"Little space is left in {path}, the folder for Wingdrop files"
		),
		ReceivingState::Ready => {
			tracing::info!(
				free_bytes = folder.free_bytes,
				"Wingdrop files go to {path}"
			)
		}
	}
	if folder.lost_with_container {
		tracing::warn!(
			"{path} is inside the container, so received files are lost when it is recreated. \
			 Choose a folder in a mounted volume"
		);
	}
}

/// The folder as it is now, or `None` while Wingdrop is off.
pub async fn current_folder(context: &CoreContext) -> Option<WingdropFolder> {
	let data_dir = context.data_dir.clone();
	tokio::task::spawn_blocking(move || {
		// Unreadable settings refuse every offer, and say so there.
		let config = crate::config::AppConfig::load_from(&data_dir)
			.ok()?
			.wingdrop;
		config
			.enabled
			.then(|| WingdropFolder::read(&config, &data_dir))
	})
	.await
	.unwrap_or_default()
}

/// Looks at the folder now, and tells connected peers when its state changed.
pub async fn check_destination(context: &CoreContext) -> Option<WingdropFolder> {
	let folder = current_folder(context).await;
	if let Some(networking) = context.get_networking().await {
		networking
			.device_registry()
			.write()
			.await
			.set_receiving(folder.as_ref().map(|folder| folder.state));
	}
	folder
}

/// Why a drop that still has to write `bytes` cannot land in `root`, whoever
/// answers it. The sender hears it before it waits.
pub(super) fn why_not(root: &Path, bytes: u64) -> Option<(WingdropCause, &'static str)> {
	if !is_writable(root) {
		return Some((
			WingdropCause::NotWritable,
			"This device cannot write to the folder for received files",
		));
	}
	if let Err(error) = crate::infra::fs::free_space::ensure_space_for(existing_part(root)?, bytes)
	{
		tracing::warn!(folder = %root.display(), %error, "Refused a Wingdrop offer");
		return Some((
			WingdropCause::NoSpace,
			"This device does not have enough free space",
		));
	}
	None
}

/// Whether files can be written to `root`, which may not exist yet.
pub(super) fn is_writable(root: &Path) -> bool {
	receiving_state(root) != ReceivingState::NotWritable
}

/// `root`, or the folder it will be created in.
fn existing_part(root: &Path) -> Option<&Path> {
	root.ancestors().find(|folder| folder.exists())
}

/// The state of `root`, or of the folder it will be created in.
fn receiving_state(root: &Path) -> ReceivingState {
	// Relative to what the daemon was started in, which nobody chose.
	if !root.is_absolute() {
		return ReceivingState::NotWritable;
	}
	let Some(existing) = existing_part(root) else {
		return ReceivingState::NotWritable;
	};
	if !existing.is_dir() || !can_write(existing) {
		return ReceivingState::NotWritable;
	}
	match crate::infra::fs::free_space::available_bytes(existing) {
		Some(free) if free < AUTO_ACCEPT_SPARE_BYTES => ReceivingState::LowSpace,
		_ => ReceivingState::Ready,
	}
}

/// Whether `folder` is on the writable layer of the Docker or Podman container
/// this runs in, and on none of its mounts.
#[cfg(target_os = "linux")]
fn is_in_container_layer(folder: &Path) -> bool {
	use std::os::unix::fs::MetadataExt;

	let device = |path: &Path| std::fs::metadata(path).map(|meta| meta.dev()).ok();
	["/.dockerenv", "/run/.containerenv"]
		.iter()
		.any(|mark| Path::new(mark).exists())
		&& device(folder).is_some_and(|on| device(Path::new("/")) == Some(on))
}

#[cfg(not(target_os = "linux"))]
fn is_in_container_layer(_folder: &Path) -> bool {
	false
}

/// Asks the system without writing anything: a file created here would wake
/// every watcher of the folder.
#[cfg(unix)]
fn can_write(folder: &Path) -> bool {
	use std::os::unix::ffi::OsStrExt;

	let Ok(folder) = std::ffi::CString::new(folder.as_os_str().as_bytes()) else {
		return false;
	};
	// SAFETY: `folder` is NUL-terminated and outlives the call.
	unsafe { libc::access(folder.as_ptr(), libc::W_OK | libc::X_OK) == 0 }
}

/// Windows decides per file, so only an attempt would tell.
#[cfg(not(unix))]
fn can_write(_folder: &Path) -> bool {
	true
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn drops_never_default_to_the_bare_home_folder() {
		let (home, data) = (PathBuf::from("/home/me"), Path::new("/data"));
		let root = |downloads: Option<&str>, home: Option<&PathBuf>| {
			default_root(downloads.map(PathBuf::from), home.cloned(), data)
		};
		assert_eq!(
			root(Some("/home/me/Downloads"), Some(&home)),
			Path::new("/home/me/Downloads")
		);
		assert_eq!(root(Some("/home/me"), Some(&home)), home.join("Wingdrop"));
		assert_eq!(root(None, Some(&home)), home.join("Wingdrop"));
		assert_eq!(root(None, None), Path::new("/data/Wingdrop"));
		assert_eq!(
			destination_root(Some(Path::new("/inbox")), data),
			Path::new("/inbox")
		);
	}

	#[test]
	fn files_received_before_move_to_the_new_folder_without_replacing_any() {
		let dir = tempfile::tempdir().unwrap();
		let (old, new) = (dir.path().join("private"), dir.path().join("Documents"));
		move_received(&old, &new).unwrap();
		assert!(!new.exists());

		std::fs::create_dir_all(old.join("folder")).unwrap();
		std::fs::create_dir_all(&new).unwrap();
		std::fs::write(old.join("folder/a.txt"), "a").unwrap();
		std::fs::write(old.join("same.txt"), "old").unwrap();
		std::fs::write(new.join("same.txt"), "new").unwrap();
		move_received(&old, &new).unwrap();
		assert_eq!(std::fs::read(new.join("folder/a.txt")).unwrap(), b"a");
		assert_eq!(std::fs::read(new.join("same.txt")).unwrap(), b"new");
		assert_eq!(std::fs::read(old.join("same.txt")).unwrap(), b"old");

		std::fs::remove_file(new.join("same.txt")).unwrap();
		move_received(&old, &new).unwrap();
		assert!(!old.exists());
	}

	#[test]
	fn the_settings_win_over_the_variable() {
		let variable = || Some(PathBuf::from("/data/Wingdrop"));
		assert_eq!(
			chosen(Some(Path::new("/inbox")), variable()),
			Some(("/inbox".into(), WingdropFolderSource::Settings))
		);
		assert_eq!(
			chosen(None, variable()),
			Some(("/data/Wingdrop".into(), WingdropFolderSource::Environment))
		);
		assert_eq!(chosen(None, None), None);
	}

	#[test]
	fn a_drop_that_cannot_land_is_refused_before_anybody_answers() {
		let dir = tempfile::tempdir().unwrap();
		let cause = |root: &Path, bytes| why_not(root, bytes).map(|(cause, _)| cause);
		let inbox = dir.path().join("Wingdrop");
		assert_eq!(cause(&inbox, 1), None);
		assert_eq!(cause(&inbox, u64::MAX), Some(WingdropCause::NoSpace));
		assert_eq!(
			cause(Path::new("Wingdrop"), 1),
			Some(WingdropCause::NotWritable)
		);

		// With what other drops still have to write, and with the reserve.
		let free = crate::infra::fs::free_space::available_bytes(dir.path()).unwrap();
		assert_eq!(cause(&inbox, free), Some(WingdropCause::NoSpace));

		std::fs::write(&inbox, b"in the way").unwrap();
		assert_eq!(cause(&inbox, 1), Some(WingdropCause::NotWritable));
	}

	#[test]
	fn a_folder_that_does_not_exist_yet_is_judged_by_its_parent() {
		let dir = tempfile::tempdir().unwrap();
		assert_ne!(
			receiving_state(&dir.path().join("Wingdrop/today")),
			ReceivingState::NotWritable
		);

		let file = dir.path().join("file");
		std::fs::write(&file, b"in the way").unwrap();
		assert_eq!(receiving_state(&file), ReceivingState::NotWritable);
	}

	#[cfg(unix)]
	#[test]
	fn a_read_only_folder_cannot_receive() {
		use std::os::unix::fs::PermissionsExt;

		let dir = tempfile::tempdir().unwrap();
		let locked = dir.path().join("locked");
		std::fs::create_dir(&locked).unwrap();
		let mode = |mode| {
			std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(mode)).unwrap()
		};
		mode(0o555);
		// Root may write anywhere.
		// SAFETY: `geteuid` has no preconditions.
		if unsafe { libc::geteuid() } != 0 {
			assert_eq!(receiving_state(&locked), ReceivingState::NotWritable);
		}
		mode(0o755);
		assert_ne!(receiving_state(&locked), ReceivingState::NotWritable);
	}
}
