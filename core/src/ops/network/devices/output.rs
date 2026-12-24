//! Output types for paired devices query

use crate::{domain::device::ConnectionMethod, service::network::device::DeviceHealth};

use serde::{Deserialize, Serialize};
use specta::Type;
use uuid::Uuid;

/// Information about a paired device
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct PairedDeviceInfo {
	/// Device ID
	pub id: Uuid,

	/// Device name
	pub name: String,

	/// Device type
	pub device_type: String,

	/// OS version
	pub os_version: String,

	/// App version
	pub app_version: String,

	/// Whether the device is currently connected
	pub is_connected: bool,

	/// When the device was last seen
	pub last_seen: crate::timestamp::Timestamp,

	/// Whether that device has this pairing too, as it last said itself. False
	/// means that nothing works between the two until they are paired again.
	/// Null when it has not said yet.
	#[serde(default)]
	pub known_there: Option<bool>,

	/// How the device is doing and why. Clients show this and decide nothing
	/// by themselves.
	#[serde(default)]
	pub health: DeviceHealth,

	/// The route to the device while it is connected. Null until the route is
	/// settled; a relay is named after it has been the only route for 30 s.
	#[serde(default)]
	pub connection_method: Option<ConnectionMethod>,

	/// Round-trip time in milliseconds, updated every 10 s
	#[serde(default)]
	pub latency_ms: Option<u32>,
}

/// A device that says it is paired with this one, which has no record of it
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct UnpairedCallerInfo {
	/// Network identity of the device
	pub node_id: String,

	/// The name the device gives itself. It is not verified.
	pub name: String,

	/// The type the device gives itself
	pub device_type: String,

	/// When it last tried to reach this device
	pub last_seen: crate::timestamp::Timestamp,
}

/// Output from listing paired devices
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ListPairedDevicesOutput {
	/// List of paired devices
	pub devices: Vec<PairedDeviceInfo>,

	/// Devices that called lately and believe they are paired with this one
	#[serde(default)]
	pub unpaired_callers: Vec<UnpairedCallerInfo>,

	/// Total number of paired devices
	pub total: usize,

	/// Number of currently connected devices
	pub connected: usize,
}
