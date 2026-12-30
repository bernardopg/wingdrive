//! Global Device ID Management
//!
//! This module manages the global device ID that is accessible throughout the application.
//! The device ID is stored globally for performance and convenience reasons.
//!
//! ## Why Global?
//! - **Performance**: Device ID is accessed frequently across the codebase. Global access
//!   avoids the overhead of Arc/RwLock on every access.
//! - **Convenience**: No need to pass CoreContext everywhere just to get the device ID.
//! - **Simplicity**: Device ID is immutable once set and doesn't need complex lifecycle management.
//! - **Thread Safety**: Works seamlessly in both sync and async contexts.
//!
//! ## Why Not Part of DeviceManager?
//! While the DeviceManager handles device configuration and lifecycle, the global device ID
//! serves a different purpose - it's a runtime cache for quick access. The DeviceManager
//! deals with device state (keys, config, etc.) while this is just the device identifier.
//!
//! ## Architectural Trade-offs
//! **Pros:**
//! - Fast access without context passing
//! - Simple API (`get_current_device_id()`)
//! - No error handling needed
//! - Works anywhere in the codebase
//!
//! **Cons:**
//! - Not "pure" dependency injection
//! - Global mutable state (though read-only after initialization)
//! - Harder to test in isolation
//!
//! ## Module Organization
//! Originally in `common/utils.rs`, moved to `device/id.rs` for better module organization.
//! Device ID management belongs with other device-related code, even though it's
//! implemented as global functions rather than DeviceManager methods.
//!
//! ## Usage Pattern
//! ```rust
//! // Set once during initialization
//! set_current_device_id(device_manager.device_id()?);
//!
//! // Use anywhere in the codebase
//! let device_id = get_current_device_id();
//! ```

use std::collections::HashMap;
use std::sync::{
	atomic::{AtomicBool, Ordering},
	RwLock,
};

use once_cell::sync::Lazy;
use uuid::Uuid;

/// Global reference to current device ID
/// This is set during Core initialization
pub static CURRENT_DEVICE_ID: Lazy<RwLock<Uuid>> = Lazy::new(|| RwLock::new(Uuid::nil()));

/// The slug in `device.json`
/// This is set during Core initialization
pub static CURRENT_DEVICE_SLUG: Lazy<RwLock<String>> = Lazy::new(|| RwLock::new(String::new()));

/// Whether a library has another device with the slug of `device.json`.
static ADDRESSED_BY_ID: AtomicBool = AtomicBool::new(false);

/// Initialize the current device ID
pub fn set_current_device_id(id: Uuid) {
	if let Ok(mut device_id) = CURRENT_DEVICE_ID.write() {
		*device_id = id;
	}
}

/// Set the current device slug, at startup and when the device is renamed
pub fn set_current_device_slug(slug: String) {
	remember_device_slug(&slug, get_current_device_id());
	if let Ok(mut device_slug) = CURRENT_DEVICE_SLUG.write() {
		*device_slug = slug;
	}
}

/// The slugs that devices have, or had since this process started.
///
/// An open tab keeps the slug its folder was opened with. After a rename that slug is in no
/// device record any more, and only this map still tells whose it was.
static DEVICE_SLUGS: Lazy<RwLock<HashMap<String, Uuid>>> =
	Lazy::new(|| RwLock::new(HashMap::new()));

/// Record the slug of a device. The latest device to have a slug keeps it.
pub fn remember_device_slug(slug: &str, id: Uuid) {
	if slug.is_empty() || id.is_nil() || device_with_slug(slug) == Some(id) {
		return;
	}
	if let Ok(mut slugs) = DEVICE_SLUGS.write() {
		slugs.insert(slug.to_string(), id);
	}
}

/// The device that has the slug, or was the last one to have it.
pub fn device_with_slug(slug: &str) -> Option<Uuid> {
	DEVICE_SLUGS.read().ok()?.get(slug).copied()
}

/// Get the current device ID
pub fn get_current_device_id() -> Uuid {
	match CURRENT_DEVICE_ID.read() {
		Ok(guard) => *guard,
		Err(_) => Uuid::nil(),
	}
}

/// What paths call this device.
///
/// This is the slug of `device.json`, or the device ID when a library has another device with that
/// slug. `library::device_names` says why.
pub fn get_current_device_slug() -> String {
	if is_addressed_by_id() {
		return get_current_device_id().to_string();
	}
	own_slug()
}

/// Whether paths name this device by its ID.
pub fn is_addressed_by_id() -> bool {
	ADDRESSED_BY_ID.load(Ordering::Relaxed)
}

/// From now on, paths name this device by its ID. Lasts until the core starts again, because the
/// slug can be in an open tab or a running job by then, and has to mean one device all the time.
pub fn address_this_device_by_id() {
	ADDRESSED_BY_ID.store(true, Ordering::Relaxed);
}

/// Sets what a core that starts knows from `device.json`.
pub(crate) fn start_addressing(slug: String, is_ambiguous: bool) {
	set_current_device_slug(slug);
	ADDRESSED_BY_ID.store(is_ambiguous, Ordering::Relaxed);
}

/// The slug in `device.json`, by which this device introduces itself to others.
pub fn own_slug() -> String {
	match CURRENT_DEVICE_SLUG.read() {
		Ok(guard) => guard.clone(),
		Err(_) => String::new(),
	}
}

/// Devices the network layer currently holds a connection to.
///
/// A device resource event built from a database row has no network state. Sync applies device
/// rows and emits such events, so without this set every synced device row told the interface
/// that a connected device was offline, until the next connection change.
static CONNECTED_DEVICE_IDS: Lazy<RwLock<std::collections::HashSet<Uuid>>> =
	Lazy::new(|| RwLock::new(std::collections::HashSet::new()));

/// Record whether the network layer is connected to a device.
pub fn set_device_connected(device_id: Uuid, connected: bool) {
	if let Ok(mut ids) = CONNECTED_DEVICE_IDS.write() {
		if connected {
			ids.insert(device_id);
		} else {
			ids.remove(&device_id);
		}
	}
}

/// Whether the network layer is connected to a device. The local device is never "connected".
pub fn is_device_connected(device_id: Uuid) -> bool {
	device_id != get_current_device_id()
		&& CONNECTED_DEVICE_IDS
			.read()
			.map(|ids| ids.contains(&device_id))
			.unwrap_or(false)
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn connection_state_follows_the_network_layer() {
		let peer = Uuid::new_v4();
		assert!(!is_device_connected(peer));
		set_device_connected(peer, true);
		assert!(is_device_connected(peer));
		set_device_connected(peer, false);
		assert!(!is_device_connected(peer));
	}

	#[test]
	fn test_device_id_management() {
		let test_id = Uuid::new_v4();

		// Initially should be nil
		assert!(get_current_device_id().is_nil());

		// Set device ID
		set_current_device_id(test_id);

		// Should return the set ID
		assert_eq!(get_current_device_id(), test_id);

		// Reset for other tests
		set_current_device_id(Uuid::nil());
		assert!(get_current_device_id().is_nil());
	}
}
