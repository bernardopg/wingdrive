//! Disks that treat names as one when they differ only in case, as Windows, macOS, memory
//! cards and phones have them.
//!
//! The disk is a real one: the temporary folder where it folds names by itself, and otherwise
//! images of FAT, ext4 with `casefold` and exFAT, whichever this machine can mount. Mounting
//! needs root, directly or through `sudo -n`.

use std::{
	path::{Path, PathBuf},
	process::Command,
};

/// A mounted disk, unmounted when it is dropped.
pub struct FoldingDisk {
	pub kind: &'static str,
	pub root: PathBuf,
	mount_point: Option<PathBuf>,
	loop_device: Option<String>,
	_dir: tempfile::TempDir,
}

impl FoldingDisk {
	/// An empty folder on the disk.
	pub fn folder(&self, name: &str) -> PathBuf {
		let folder = self.root.join(name);
		std::fs::create_dir(&folder).unwrap();
		folder
	}
}

impl Drop for FoldingDisk {
	fn drop(&mut self) {
		if let Some(mount_point) = &self.mount_point {
			// Lazily, as a watcher may still hold it.
			let _ = as_root(&["umount", "-l", text(mount_point)]);
		}
		if let Some(device) = &self.loop_device {
			let _ = as_root(&["losetup", "-d", device]);
		}
	}
}

fn text(path: &Path) -> &str {
	path.to_str().unwrap()
}

/// Runs a command as root and returns what it printed.
pub fn as_root(command: &[&str]) -> Result<String, String> {
	#[cfg(unix)]
	// SAFETY: geteuid has no preconditions.
	let is_root = unsafe { libc::geteuid() } == 0;
	#[cfg(not(unix))]
	let is_root = true;
	let mut run = if is_root {
		Command::new(command[0])
	} else {
		let mut sudo = Command::new("sudo");
		sudo.args(["-n", command[0]]);
		sudo
	};
	let output = run
		.args(&command[1..])
		.output()
		.map_err(|error| format!("{command:?}: {error}"))?;
	if output.status.success() {
		Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
	} else {
		Err(format!(
			"{command:?}: {}",
			String::from_utf8_lossy(&output.stderr).trim()
		))
	}
}

/// Whether two names that differ only in case are one in `folder`.
pub fn folds_case(folder: &Path) -> bool {
	let probe = folder.join("probe-name");
	std::fs::write(&probe, "probe").unwrap();
	let folds = folder.join("PROBE-name").exists();
	std::fs::remove_file(&probe).unwrap();
	folds
}

/// Whether a precomposed and a decomposed name are one in `folder`.
pub fn folds_unicode_forms(folder: &Path) -> bool {
	let probe = folder.join("probe-\u{e9}");
	std::fs::write(&probe, "probe").unwrap();
	let folds = folder.join("probe-e\u{301}").exists();
	std::fs::remove_file(&probe).unwrap();
	folds
}

fn plain() -> Result<FoldingDisk, String> {
	let dir = tempfile::tempdir().unwrap();
	let root = dir.path().canonicalize().unwrap();
	if !folds_case(&root) {
		return Err("the temporary folder tells names apart".into());
	}
	Ok(FoldingDisk {
		kind: "temporary folder",
		root,
		mount_point: None,
		loop_device: None,
		_dir: dir,
	})
}

/// Makes an image with `format` and mounts it with `mount`, which gets the image and the place
/// and returns the loop device to release, if it made one.
fn mounted(
	kind: &'static str,
	format: &[&str],
	mount: impl FnOnce(&str, &str) -> Result<Option<String>, String>,
) -> Result<FoldingDisk, String> {
	let dir = tempfile::tempdir().unwrap();
	let image = dir.path().join("disk.img");
	// A copy leaves 256 MB free. The image takes only the room of what is written.
	std::fs::File::create(&image)
		.unwrap()
		.set_len(1 << 30)
		.unwrap();
	let place = dir.path().canonicalize().unwrap().join("disk");
	std::fs::create_dir(&place).unwrap();
	let made = Command::new(format[0])
		.args(&format[1..])
		.arg(&image)
		.output()
		.map_err(|error| format!("{}: {error}", format[0]))?;
	if !made.status.success() {
		return Err(format!(
			"{format:?}: {}",
			String::from_utf8_lossy(&made.stderr).trim()
		));
	}
	let loop_device = mount(text(&image), text(&place))?;
	let mut disk = FoldingDisk {
		kind,
		root: place.clone(),
		mount_point: Some(place),
		loop_device,
		_dir: dir,
	};
	if kind == "ext4 with casefold" {
		disk.root = disk.folder("folding");
		as_root(&["chattr", "+F", text(&disk.root)])?;
	}
	if !folds_case(&disk.root) {
		return Err(format!("{kind} tells names apart here"));
	}
	Ok(disk)
}

#[cfg(target_os = "linux")]
fn images() -> Vec<Result<FoldingDisk, String>> {
	// SAFETY: neither call has preconditions.
	let (uid, gid) = unsafe { (libc::geteuid(), libc::getegid()) };
	let owner = format!("root_owner={uid}:{gid}");
	let owned = format!("uid={uid},gid={gid}");
	let options = format!("loop,utf8,{owned}");
	vec![
		mounted("vfat", &["mkfs.vfat"], |image, place| {
			as_root(&["mount", "-t", "vfat", "-o", &options, image, place]).map(|_| None)
		}),
		mounted(
			"ext4 with casefold",
			&["mkfs.ext4", "-q", "-F", "-O", "casefold", "-E", &owner],
			|image, place| {
				as_root(&["mount", "-t", "ext4", "-o", "loop", image, place]).map(|_| None)
			},
		),
		mounted("exFAT", &["mkfs.exfat"], |image, place| {
			let device = as_root(&["losetup", "-f", "--show", image])?;
			let mounted = as_root(&["mount", "-t", "exfat", "-o", &owned, &device, place])
				.or_else(|_| as_root(&["mount.exfat-fuse", &device, place]));
			if let Err(error) = mounted {
				let _ = as_root(&["losetup", "-d", &device]);
				return Err(error);
			}
			Ok(Some(device))
		}),
	]
}

#[cfg(not(target_os = "linux"))]
fn images() -> Vec<Result<FoldingDisk, String>> {
	Vec::new()
}

/// Every disk of this kind that this machine can offer. CI has to offer one.
pub fn folding_disks() -> Vec<FoldingDisk> {
	let mut disks = Vec::new();
	for disk in std::iter::once(plain()).chain(images()) {
		match disk {
			Ok(disk) => disks.push(disk),
			Err(reason) => eprintln!("no folding disk: {reason}"),
		}
	}
	let kinds: Vec<_> = disks.iter().map(|disk| disk.kind).collect();
	eprintln!("folding disks: {kinds:?}");
	assert!(
		!disks.is_empty() || std::env::var_os("CI").is_none(),
		"CI must be able to mount a disk that ignores case"
	);
	disks
}
