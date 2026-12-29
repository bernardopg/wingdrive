//! Device management module
//!
//! Handles persistent device identification across WingDrive installations

pub mod config;
mod id;
mod manager;

pub use config::DeviceConfig;
pub(crate) use id::start_addressing;
pub use id::{
	address_this_device_by_id, device_with_slug, get_current_device_id, get_current_device_slug,
	is_addressed_by_id, is_device_connected, own_slug, remember_device_slug, set_current_device_id,
	set_current_device_slug, set_device_connected, CURRENT_DEVICE_ID, CURRENT_DEVICE_SLUG,
};
pub use manager::{DeviceError, DeviceManager};

// Re-export domain types
pub use crate::domain::device::{Device, OperatingSystem};
