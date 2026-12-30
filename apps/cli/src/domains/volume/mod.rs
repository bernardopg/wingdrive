mod args;

use anyhow::Result;
use clap::Subcommand;

use crate::util::prelude::*;

use crate::context::Context;
use wing_core::domain::volume::{DiskType, Volume, VolumeFingerprint};
use wing_core::ops::volumes::{
	add_cloud::VolumeAddCloudOutput, remove_cloud::VolumeRemoveCloudOutput,
	speed_test::action::VolumeSpeedTestInput, IndexVolumeInput, IndexVolumeOutput,
	VolumeEjectInput, VolumeEjectOutput, VolumeRefreshOutput, VolumeSetClassInput,
	VolumeSetClassOutput, VolumeSpeedTestOutput, VolumeTrackOutput, VolumeUntrackOutput,
};
use wing_core::ops::volumes::{
	refresh::VolumeRefreshInput, track::VolumeTrackInput, untrack::VolumeUntrackInput,
};

use wing_core::ops::volumes::drives::{
	DrivesInput, DrivesOutput, MountDriveInput, MountDriveOutput,
};

use self::args::*;

#[derive(Subcommand, Debug)]
pub enum VolumeCmd {
	/// Add a cloud storage volume to the library
	AddCloud(VolumeAddCloudArgs),
	/// Remove a cloud storage volume from the library
	RemoveCloud(VolumeRemoveCloudArgs),
	/// List volumes tracked in the library
	List {
		/// Include volumes the library does not track yet
		#[arg(long)]
		all: bool,
	},
	/// Scan for volumes and auto-track eligible ones
	Scan,
	/// Track a volume in the library (fingerprint from `wing volume list --all`)
	Track(VolumeTrackArgs),
	/// Stop tracking a volume
	Untrack {
		/// Volume ID from `wing volume list`
		volume_id: uuid::Uuid,
	},
	/// Safely eject a removable volume: unmount it and power off its drive
	Eject { fingerprint: String },
	/// List drives that are plugged in but not mounted (Linux)
	Drives,
	/// Mount a drive from `wing volume drives` and print where it was mounted
	Mount {
		/// Block device, such as /dev/sdb1
		device: String,
	},
	/// Recount how much data only each volume holds
	Refresh {
		/// Recount even when the numbers are recent
		#[arg(long)]
		force: bool,
	},
	/// Measure a volume's read and write speed, writing at most 10 MB for at most 30 seconds
	///
	/// The result is one more signal for the class that `wing volume list` shows. It never runs
	/// on its own, and never on a read-only volume.
	SpeedTest { fingerprint: String },
	/// Say what kind of disk holds a volume, for when WingDrive cannot tell
	SetClass(VolumeSetClassArgs),
	/// Index a whole volume without adding it as a location
	Index(VolumeIndexArgs),
}

pub async fn run(ctx: &Context, cmd: VolumeCmd) -> Result<()> {
	match cmd {
		VolumeCmd::AddCloud(args) => {
			let display_name = args.name.clone();
			let service = format!("{:?}", args.service);

			let input = args.validate_and_build().map_err(|e| anyhow::anyhow!(e))?;

			let out: VolumeAddCloudOutput = execute_action!(ctx, input);

			print_output!(ctx, &out, |o: &VolumeAddCloudOutput| {
				println!(
					"Added cloud volume '{}' ({})",
					o.volume_name,
					o.fingerprint.short_id()
				);
				println!("Service: {:?}", o.service);
				println!("Fingerprint: {}", o.fingerprint);
			});
		}
		VolumeCmd::RemoveCloud(args) => {
			let fingerprint_display = args.fingerprint.clone();

			confirm_or_abort(
				&format!(
					"This will remove cloud volume {} from the library. Credentials will be deleted. Continue?",
					fingerprint_display
				),
				args.yes,
			)?;

			let input: wing_core::ops::volumes::remove_cloud::VolumeRemoveCloudInput =
				args.try_into().map_err(|e: String| anyhow::anyhow!(e))?;

			let out: VolumeRemoveCloudOutput = execute_action!(ctx, input);

			print_output!(ctx, &out, |o: &VolumeRemoveCloudOutput| {
				println!("Removed cloud volume {}", o.fingerprint);
			});
		}
		VolumeCmd::List { all } => {
			ctx.require_current_library()?;

			let input = wing_core::ops::volumes::list::query::VolumeListQueryInput {
				filter: if all {
					wing_core::ops::volumes::VolumeFilter::All
				} else {
					wing_core::ops::volumes::VolumeFilter::TrackedOnly
				},
			};
			let output: wing_core::ops::volumes::list::output::VolumeListOutput =
				execute_query!(ctx, input);

			print_output!(
				ctx,
				&output,
				|output: &wing_core::ops::volumes::list::output::VolumeListOutput| {
					print_volume_list(output)
				}
			);
		}
		VolumeCmd::Scan => {
			println!("Volume scanning must be triggered by the backend.");
			println!("Restart the application to trigger volume detection.");
		}
		VolumeCmd::Track(args) => {
			let out: VolumeTrackOutput = execute_action!(ctx, VolumeTrackInput::from(args));
			print_output!(ctx, &out, |o: &VolumeTrackOutput| {
				println!("Tracking {} ({})", o.name, o.volume_id);
			});
		}
		VolumeCmd::Untrack { volume_id } => {
			let out: VolumeUntrackOutput = execute_action!(ctx, VolumeUntrackInput { volume_id });
			print_output!(ctx, &out, |o: &VolumeUntrackOutput| {
				if o.success {
					println!("Stopped tracking {}", o.volume_id);
				} else {
					println!("Could not stop tracking {}", o.volume_id);
				}
			});
		}
		VolumeCmd::Eject { fingerprint } => {
			let out: VolumeEjectOutput = execute_action!(ctx, VolumeEjectInput { fingerprint });
			print_output!(ctx, &out, |o: &VolumeEjectOutput| {
				let verdict = if o.success {
					"Ejected"
				} else {
					"Could not eject"
				};
				match &o.message {
					Some(message) => println!("{verdict} {}: {message}", o.fingerprint),
					None => println!("{verdict} {}", o.fingerprint),
				}
			});
		}
		VolumeCmd::Drives => {
			let out: DrivesOutput = execute_query!(ctx, DrivesInput {});
			print_output!(ctx, &out, print_drives);
		}
		VolumeCmd::Mount { device } => {
			let out: MountDriveOutput = execute_action!(ctx, MountDriveInput { device });
			print_output!(ctx, &out, |o: &MountDriveOutput| {
				println!("Mounted {} at {}", o.device, o.mount_point);
			});
		}
		VolumeCmd::Refresh { force } => {
			let out: VolumeRefreshOutput = execute_action!(ctx, VolumeRefreshInput { force });
			print_output!(ctx, &out, |o: &VolumeRefreshOutput| {
				println!(
					"Refreshed {} volume(s), {} failed",
					o.volumes_refreshed, o.volumes_failed
				);
			});
		}
		VolumeCmd::SpeedTest { fingerprint } => {
			let input = VolumeSpeedTestInput {
				fingerprint: VolumeFingerprint(fingerprint),
			};
			let out: VolumeSpeedTestOutput = execute_action!(ctx, input);
			print_output!(ctx, &out, |o: &VolumeSpeedTestOutput| {
				let speed = |s: Option<u32>| s.map(|s| format!("{s} MB/s")).unwrap_or("n/a".into());
				println!("Read: {}", speed(o.read_speed_mbps));
				println!("Write: {}", speed(o.write_speed_mbps));
			});
		}
		VolumeCmd::SetClass(args) => {
			let out: VolumeSetClassOutput = execute_action!(ctx, VolumeSetClassInput::from(args));
			print_output!(ctx, &out, |o: &VolumeSetClassOutput| {
				println!("{}", o.volume.display_name());
				print!("{}", describe_class(&o.volume));
			});
		}
		VolumeCmd::Index(args) => {
			let out: IndexVolumeOutput = execute_action!(ctx, IndexVolumeInput::from(args));
			print_output!(ctx, &out, |o: &IndexVolumeOutput| {
				println!("{} (job {})", o.message, o.job_id);
			});
		}
	}
	Ok(())
}

fn print_volume_list(output: &wing_core::ops::volumes::list::output::VolumeListOutput) {
	if output.volumes.is_empty() {
		println!("No volumes tracked in the current library.");
		println!("\nVolumes must be detected and tracked by the backend.");
		return;
	}

	println!("Tracked {} volume(s):\n", output.volumes.len());

	for volume in &output.volumes {
		println!("{}", volume.display_name.as_ref().unwrap_or(&volume.name));
		println!("   ID: {}", volume.id);
		println!("   Fingerprint: {}", volume.fingerprint);
		println!("   Type: {:?}", volume.volume_type);
		print!("{}", describe_class(volume));
		println!("   Mount: {}", volume.mount_point.display());
		println!(
			"   Capacity: {} total, {} available",
			format_bytes(volume.total_capacity),
			format_bytes(volume.available_space),
		);
		println!(
			"   Visible: {}, Tracked: {}, Mounted: {}",
			volume.is_user_visible, volume.is_tracked, volume.is_mounted,
		);
		println!();
	}
}

/// The class of a volume, where it comes from and the signals behind the suggestion.
fn describe_class(volume: &Volume) -> String {
	let evidence = &volume.class_evidence;
	let source = match (&volume.user_class, &volume.disk_type) {
		(None, DiskType::Unknown) => "not detected".to_string(),
		(None, _) => format!("{} confidence", evidence.confidence),
		(Some(_), DiskType::Unknown) => "set by you; not detected".to_string(),
		(Some(_), detected) => format!(
			"set by you; detected {detected}, {} confidence",
			evidence.confidence
		),
	};
	let mut text = format!("   Medium: {} ({source})\n", volume.class());
	for signal in &evidence.signals {
		text.push_str(&format!("     - {signal}\n"));
	}
	text
}

fn format_bytes(bytes: u64) -> String {
	const UNITS: &[&str] = &["B", "KB", "MB", "GB", "TB", "PB"];
	if bytes == 0 {
		return "0 B".to_string();
	}
	let mut value = bytes as f64;
	let mut unit = 0;
	while value >= 1024.0 && unit < UNITS.len() - 1 {
		value /= 1024.0;
		unit += 1;
	}
	if unit == 0 {
		format!("{} {}", bytes, UNITS[unit])
	} else {
		format!("{:.2} {}", value, UNITS[unit])
	}
}

fn print_drives(out: &DrivesOutput) {
	if out.drives.is_empty() {
		println!("No drives waiting to be mounted.");
	}
	for drive in &out.drives {
		println!(
			"{}  {}  {}  {}{}",
			drive.device,
			drive.label.as_deref().unwrap_or("-"),
			drive.file_system,
			human_bytes(drive.size),
			if drive.removable { "  removable" } else { "" }
		);
	}
	println!(
		"Automatic mounting of removable drives: {}",
		if out.auto_mount_removable {
			"on"
		} else {
			"off"
		}
	);
}

pub(crate) fn human_bytes(bytes: u64) -> String {
	const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
	let mut value = bytes as f64;
	let mut unit = 0;
	while value >= 1000.0 && unit < UNITS.len() - 1 {
		value /= 1000.0;
		unit += 1;
	}
	if unit == 0 {
		format!("{bytes} B")
	} else {
		format!("{value:.1} {}", UNITS[unit])
	}
}

#[cfg(test)]
mod tests {
	use super::{describe_class, human_bytes, DiskType, Volume, VolumeFingerprint};
	use wing_core::volume::medium::ClassSignal;

	#[test]
	fn a_volume_explains_its_class_and_a_choice_does_not_hide_the_suggestion() {
		let mut volume = Volume::new(
			uuid::Uuid::nil(),
			VolumeFingerprint("fp".into()),
			"USB".into(),
			"/mnt/usb".into(),
		);
		volume.set_class_signals(vec![ClassSignal::UsbBridge, ClassSignal::NonRotational]);
		let signals =
			"     - connected by USB: the bridge can hide the disk\n     - rotational flag: off\n";
		assert_eq!(
			describe_class(&volume),
			format!("   Medium: SSD (medium confidence)\n{signals}")
		);
		volume.user_class = Some(DiskType::HDD);
		assert_eq!(
			describe_class(&volume),
			format!("   Medium: HDD (set by you; detected SSD, medium confidence)\n{signals}")
		);

		volume.set_class_signals(Vec::new());
		assert_eq!(
			describe_class(&volume),
			"   Medium: HDD (set by you; not detected)\n"
		);
		volume.user_class = None;
		assert_eq!(
			describe_class(&volume),
			"   Medium: Unknown (not detected)\n"
		);
	}

	#[test]
	fn drive_sizes_read_like_a_disk_label() {
		assert_eq!(human_bytes(512), "512 B");
		assert_eq!(human_bytes(30_000_000_000), "30.0 GB");
		assert_eq!(human_bytes(512_110_190_592), "512.1 GB");
		assert_eq!(human_bytes(2_000_000_000_000), "2.0 TB");
	}
}
