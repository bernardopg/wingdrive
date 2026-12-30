//! Platform-specific volume detection helpers

use super::{
	medium::{conclude, ClassSignal},
	types::DiskType,
};

#[cfg(target_os = "macos")]
pub mod macos;

#[cfg(target_os = "linux")]
pub mod linux;

#[cfg(target_os = "windows")]
pub mod windows;

// What these two read from the system is recorded in their tests, which run everywhere.
#[cfg(any(target_os = "macos", test))]
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub mod macos_disk;

#[cfg(any(target_os = "windows", test))]
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
pub mod windows_disk;

#[cfg(target_os = "ios")]
pub mod ios;

// Also built for tests on other Unix systems: its detection takes the storage root as a parameter.
#[cfg(any(target_os = "android", all(test, unix)))]
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
pub mod android;

/// What the system says about the disk that this device started from.
///
/// The volume of that disk gets the same signals from the same functions, so the two never
/// disagree about its type.
pub fn boot_disk_signals() -> Vec<ClassSignal> {
	#[cfg(target_os = "linux")]
	return linux::boot_disk_signals();

	#[cfg(target_os = "macos")]
	return macos::boot_disk_signals();

	#[cfg(target_os = "windows")]
	return windows::boot_disk_signals();

	#[cfg(any(target_os = "ios", target_os = "android"))]
	return vec![ClassSignal::BuiltInFlash];

	#[cfg(not(any(
		target_os = "linux",
		target_os = "macos",
		target_os = "windows",
		target_os = "ios",
		target_os = "android"
	)))]
	return vec![ClassSignal::NoMetadata];
}

/// Medium of the disk that this device started from, as `disk_type` of its volume. `Unknown` when
/// nothing supports a type.
pub fn boot_disk_type() -> DiskType {
	conclude(&boot_disk_signals()).0
}
