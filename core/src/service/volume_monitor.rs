//! Volume monitoring service
//!
//! Periodically refreshes volume information and updates tracked volumes in the database.

use crate::{
	context::CoreContext, infra::event::EventBus, library::LibraryManager, service::Service,
	volume::VolumeManager,
};
use anyhow::Result;
use std::sync::{
	atomic::{AtomicBool, Ordering},
	Arc, Weak,
};
use std::time::Duration;
use tokio::sync::RwLock;
use tracing::{debug, error, info, warn};

/// Configuration for volume monitoring
#[derive(Debug, Clone)]
pub struct VolumeMonitorConfig {
	/// How often to refresh volume information (in seconds)
	pub refresh_interval_secs: u64,
	/// Whether to update tracked volumes in the database
	pub update_tracked_volumes: bool,
}

impl Default for VolumeMonitorConfig {
	fn default() -> Self {
		Self {
			refresh_interval_secs: 30,
			update_tracked_volumes: true,
		}
	}
}

/// Background service that monitors volume state changes
pub struct VolumeMonitorService {
	volume_manager: Arc<VolumeManager>,
	library_manager: Weak<LibraryManager>,
	config: VolumeMonitorConfig,
	running: Arc<AtomicBool>,
	handle: RwLock<Option<tokio::task::JoinHandle<()>>>,
}

impl VolumeMonitorService {
	/// Create a new volume monitor service
	pub fn new(
		volume_manager: Arc<VolumeManager>,
		library_manager: Weak<LibraryManager>,
		config: VolumeMonitorConfig,
	) -> Self {
		Self {
			volume_manager,
			library_manager,
			config,
			running: Arc::new(AtomicBool::new(false)),
			handle: RwLock::new(None),
		}
	}

	/// Monitor volumes and update tracked volumes in libraries
	async fn monitor_loop(
		volume_manager: Arc<VolumeManager>,
		library_manager: Weak<LibraryManager>,
		config: VolumeMonitorConfig,
		running: Arc<AtomicBool>,
	) {
		let mut interval = tokio::time::interval(Duration::from_secs(config.refresh_interval_secs));

		while running.load(Ordering::SeqCst) {
			interval.tick().await;

			// The volume manager detects volumes on its own timer once it is initialized
			if !volume_manager.is_monitoring().await {
				if let Err(e) = volume_manager.refresh_volumes().await {
					error!("Failed to refresh volumes: {}", e);
					continue;
				}
			}

			// Update tracked volumes if enabled and library manager is available
			if config.update_tracked_volumes {
				if let Some(lib_manager) = library_manager.upgrade() {
					debug!("Updating tracked volumes across libraries");

					// Get all open libraries
					let libraries = lib_manager.get_open_libraries().await;

					for library in &libraries {
						// Get tracked volumes for this library
						match volume_manager.get_tracked_volumes(&library).await {
							Ok(tracked_volumes) => {
								for tracked in tracked_volumes {
									// Check if volume is still present
									if let Some(current_volume) =
										volume_manager.get_volume(&tracked.fingerprint).await
									{
										// Update volume state if changed or due for a refresh
										if tracked_volume_needs_update(
											&tracked,
											&current_volume,
											volume_manager.device_id,
											crate::timestamp::Timestamp::now(),
										) {
											if let Err(e) = volume_manager
												.update_tracked_volume_state(
													&library,
													&tracked.fingerprint,
													&current_volume,
												)
												.await
											{
												error!(
                                                    "Failed to update tracked volume {} in library {}: {}",
                                                    tracked.fingerprint,
                                                    library.id(),
                                                    e
                                                );
											} else {
												debug!(
                                                    "Updated tracked volume {} in library {} (online: {} -> {})",
                                                    tracked.fingerprint,
                                                    library.id(),
                                                    tracked.is_online,
                                                    current_volume.is_mounted
                                                );
											}
										}
									} else if vanished_volume_goes_offline(
										&tracked,
										volume_manager.device_id,
									) {
										// Detection no longer returns it: an unplugged drive,
										// or one that left while the daemon was down.
										match volume_manager
											.mark_tracked_volume_offline(
												&library,
												&tracked.fingerprint,
											)
											.await
										{
											Ok(()) => info!(
												"Tracked volume {} vanished; marked offline in library {}",
												tracked.fingerprint,
												library.id()
											),
											Err(e) => error!(
												"Failed to mark vanished volume {} offline in library {}: {}",
												tracked.fingerprint,
												library.id(),
												e
											),
										}
									}
								}
							}
							Err(e) => {
								error!(
									"Failed to get tracked volumes for library {}: {}",
									library.id(),
									e
								);
							}
						}
					}

					// Check for new external volumes to auto-track
					let all_volumes = volume_manager.get_all_volumes().await;
					for volume in all_volumes {
						// Only consider external volumes
						if matches!(volume.mount_type, crate::volume::types::MountType::External) {
							for library in &libraries {
								// Check if auto-tracking is enabled
								let config = library.config().await;
								if config.settings.auto_track_external_volumes {
									// Check if not already tracked
									if !volume_manager
										.is_volume_tracked(&library, &volume.fingerprint)
										.await
										.unwrap_or(false)
									{
										// Auto-track the external volume
										match volume_manager
											.track_volume(&library, &volume.fingerprint, None)
											.await
										{
											Ok(_) => {
												info!(
                                                    "Auto-tracked external volume '{}' in library '{}'",
                                                    volume.name,
                                                    library.name().await
                                                );
											}
											Err(e) => {
												debug!(
													"Failed to auto-track external volume '{}': {}",
													volume.name, e
												);
											}
										}
									}
								}
							}
						}
					}
				} else {
					debug!("Library manager not available, skipping tracked volume updates");
				}
			}
		}

		info!("Volume monitoring stopped");
	}
}

/// How long a mounted volume keeps its stored state before the owner writes it again.
///
/// Peers read a volume's free space from the owner's record and resume its sync from
/// `last_seen_at`. Writing only on mount changes left both frozen for a drive that never leaves.
const TRACKED_STATE_REFRESH_SECS: i64 = 60 * 60;

/// Whether this device should write a detected volume's state again: it was mounted or
/// unmounted, it is on another physical disk, its class rests on other signals, or its stored
/// state is older than [`TRACKED_STATE_REFRESH_SECS`].
///
/// The disk does not wait for the hour, because redundancy counts copies by it: a library from
/// before `physical_disk` would call every copy unproven until then.
fn tracked_volume_needs_update(
	tracked: &crate::volume::types::TrackedVolume,
	detected: &crate::volume::types::Volume,
	device_id: uuid::Uuid,
	now: crate::timestamp::Timestamp,
) -> bool {
	// One share at the same path has the same fingerprint on two computers.
	if tracked.device_id != detected.device_id {
		return false;
	}
	if tracked.is_online != detected.is_mounted {
		return true;
	}
	tracked.device_id == device_id
		&& detected.is_mounted
		&& (tracked
			.mount_point
			.as_deref()
			.is_some_and(|stored| std::path::Path::new(stored) != detected.mount_point)
			|| tracked.physical_disk != detected.physical_disk
			|| tracked.class_evidence != detected.class_evidence
			|| now
				.signed_duration_since(tracked.last_seen_at)
				.whole_seconds()
				>= TRACKED_STATE_REFRESH_SECS)
}

/// Whether a tracked volume that detection no longer returns should go offline.
///
/// Only this device's rows are touched: the table holds every paired device's
/// volumes, and local detection says nothing about a peer's drives. Cloud volumes
/// are skipped because they are restored from the database, not detected, and stay
/// out of memory while their credentials are unavailable. A mounted share is
/// detected like a disk, and goes offline like one.
fn vanished_volume_goes_offline(
	tracked: &crate::volume::types::TrackedVolume,
	device_id: uuid::Uuid,
) -> bool {
	tracked.is_online && tracked.device_id == device_id && !tracked.to_offline_volume().is_cloud()
}

#[async_trait::async_trait]
impl Service for VolumeMonitorService {
	async fn start(&self) -> Result<()> {
		if self.running.swap(true, Ordering::SeqCst) {
			warn!("Volume monitor service already running");
			return Ok(());
		}

		let volume_manager = self.volume_manager.clone();
		let library_manager = self.library_manager.clone();
		let config = self.config.clone();
		let handle = tokio::spawn(Self::monitor_loop(
			volume_manager,
			library_manager,
			config,
			self.running.clone(),
		));

		*self.handle.write().await = Some(handle);

		info!(
			"Volume monitor service started (refresh every {}s)",
			self.config.refresh_interval_secs
		);

		Ok(())
	}

	async fn stop(&self) -> Result<()> {
		self.running.store(false, Ordering::SeqCst);

		if let Some(handle) = self.handle.write().await.take() {
			handle.abort();
		}

		info!("Volume monitor service stopped");
		Ok(())
	}

	fn is_running(&self) -> bool {
		self.running.load(Ordering::SeqCst)
	}

	fn name(&self) -> &'static str {
		"volume_monitor"
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::volume::{types::TrackedVolume, VolumeFingerprint};

	fn tracked(device_id: uuid::Uuid, is_online: bool, is_network_drive: bool) -> TrackedVolume {
		TrackedVolume {
			id: 1,
			uuid: uuid::Uuid::new_v4(),
			device_id,
			fingerprint: VolumeFingerprint("usb".into()),
			display_name: None,
			tracked_at: crate::timestamp::Timestamp::now(),
			last_seen_at: crate::timestamp::Timestamp::now(),
			is_online,
			total_capacity: None,
			available_capacity: None,
			read_speed_mbps: None,
			write_speed_mbps: None,
			last_speed_test_at: None,
			file_system: None,
			mount_point: None,
			is_removable: Some(true),
			is_network_drive: is_network_drive.then_some(true),
			device_model: None,
			disk_type: Default::default(),
			class_evidence: Default::default(),
			user_class: None,
			physical_disk: None,
			volume_type: "External".into(),
			is_user_visible: None,
			auto_track_eligible: None,
			total_files: None,
			total_directories: None,
			last_stats_update: None,
		}
	}

	#[test]
	fn only_this_devices_online_local_volumes_go_offline() {
		let this = uuid::Uuid::new_v4();
		let peer = uuid::Uuid::new_v4();

		assert!(vanished_volume_goes_offline(
			&tracked(this, true, false),
			this
		));
		assert!(!vanished_volume_goes_offline(
			&tracked(this, false, false),
			this
		));
		assert!(!vanished_volume_goes_offline(
			&tracked(peer, true, false),
			this
		));
		// A share that was unmounted is gone like a disk. Provider storage is not detected.
		let mut share = tracked(this, true, true);
		share.mount_point = Some("/mnt/nas".into());
		assert!(vanished_volume_goes_offline(&share, this));
		let mut cloud = tracked(this, true, true);
		cloud.mount_point = Some("s3://photos".into());
		assert!(!vanished_volume_goes_offline(&cloud, this));
	}

	#[test]
	fn the_same_share_on_a_peer_is_another_volume() {
		let (this, peer) = (uuid::Uuid::new_v4(), uuid::Uuid::new_v4());
		let mut detected = crate::volume::types::Volume::new(
			this,
			VolumeFingerprint("usb".into()),
			"nas".into(),
			"/mnt/nas".into(),
		);
		detected.is_mounted = true;
		// The row of a peer is never online here, which looked like a change every 30 seconds.
		let now = crate::timestamp::Timestamp::now();
		let needs = |device| {
			tracked_volume_needs_update(&tracked(device, false, true), &detected, this, now)
		};
		assert!(!needs(peer));
		assert!(needs(this));
	}

	#[test]
	fn mounted_volumes_are_written_again_once_their_state_is_old() {
		let this = uuid::Uuid::new_v4();
		let peer = uuid::Uuid::new_v4();
		let volume = tracked(this, true, false);
		let fresh = volume.last_seen_at + time::Duration::minutes(5);
		let old = volume.last_seen_at + time::Duration::hours(2);

		let detected = |is_mounted: bool, disk: Option<&str>| {
			let mut detected = crate::volume::types::Volume::new(
				this,
				VolumeFingerprint("usb".into()),
				"USB".into(),
				"/mnt/usb".into(),
			);
			detected.is_mounted = is_mounted;
			detected.physical_disk = disk.map(Into::into);
			detected
		};
		let needs = |tracked: &TrackedVolume, is_mounted, disk, now| {
			tracked_volume_needs_update(tracked, &detected(is_mounted, disk), this, now)
		};

		assert!(!needs(&volume, true, None, fresh));
		assert!(needs(&volume, false, None, fresh));
		assert!(needs(&volume, true, None, old));
		assert!(!needs(&tracked(peer, true, false), true, None, old));
		assert!(!needs(&tracked(this, false, false), false, None, old));

		// The disk is new information, or another disk is mounted at the same place.
		assert!(needs(&volume, true, Some("disk-a"), fresh));
		let mut known = volume.clone();
		known.physical_disk = Some("disk-a".into());
		assert!(!needs(&known, true, Some("disk-a"), fresh));
		assert!(needs(&known, true, Some("disk-b"), fresh));
		assert!(needs(&known, true, None, fresh));
		assert!(!needs(
			&tracked(peer, true, false),
			true,
			Some("disk-a"),
			fresh
		));

		// The same disk came back somewhere else.
		let mut moved = volume.clone();
		moved.mount_point = Some("/mnt/usb".into());
		assert!(!needs(&moved, true, None, fresh));
		moved.mount_point = Some("/mnt/usb1".into());
		assert!(needs(&moved, true, None, fresh));

		// So is another reason for its class.
		let mut measured = detected(true, None);
		measured.set_class_signals(vec![crate::volume::medium::ClassSignal::UsbBridge]);
		assert!(tracked_volume_needs_update(&volume, &measured, this, fresh));
	}
}
