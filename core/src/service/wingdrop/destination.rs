//! Whether this device can store the files it is sent.
//!
//! Paired devices are told, so a sender sees the problem before it sends.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use super::{destination_root, AUTO_ACCEPT_SPARE_BYTES};
use crate::context::CoreContext;
use crate::service::network::device::ReceivingState;

/// How often the folder is looked at. The answer costs no disk access beyond
/// the folder's own metadata.
const CHECK_INTERVAL: Duration = Duration::from_secs(60);

/// Watches the folder that receives drops for as long as the core runs, and
/// tells connected peers when its state changes.
pub fn watch_destination(context: &Arc<CoreContext>) {
	let context = Arc::downgrade(context);
	tokio::spawn(async move {
		loop {
			// Gone with the core.
			let Some(context) = context.upgrade() else {
				return;
			};
			check_destination(&context).await;
			drop(context);
			tokio::time::sleep(CHECK_INTERVAL).await;
		}
	});
}

/// Looks at the folder now, and tells connected peers when its state changed.
pub async fn check_destination(context: &CoreContext) {
	let data_dir = context.data_dir.clone();
	let receiving = tokio::task::spawn_blocking(move || {
		// Unreadable settings refuse every offer, and say so there.
		let config = crate::config::AppConfig::load_from(&data_dir)
			.ok()?
			.wingdrop;
		config
			.enabled
			.then(|| receiving_state(&destination_root(config.destination.as_deref(), &data_dir)))
	})
	.await
	.unwrap_or_default();
	if let Some(networking) = context.get_networking().await {
		networking
			.device_registry()
			.write()
			.await
			.set_receiving(receiving);
	}
}

/// The state of `root`, or of the folder it will be created in.
fn receiving_state(root: &Path) -> ReceivingState {
	let Some(existing) = root.ancestors().find(|folder| folder.exists()) else {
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
