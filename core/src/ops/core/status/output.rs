use serde::{Deserialize, Serialize};
use specta::Type;
use uuid::Uuid;

use crate::ops::libraries::list::output::LibraryInfo;
use crate::ops::network::status::output::NetworkStatus;
use crate::service::wingdrop::WingdropFolder;

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct CoreStatus {
	pub version: String,
	pub built_at: String,
	pub library_count: usize,
	pub device_info: DeviceInfo,
	pub libraries: Vec<LibraryInfo>,
	pub services: ServiceStatus,
	pub network: NetworkStatus,
	pub system: SystemInfo,
	/// The folder that receives drops. `None` while Wingdrop is off, and for
	/// daemons up to 3.17
	#[serde(default)]
	pub wingdrop: Option<WingdropFolder>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct DeviceInfo {
	pub id: Uuid,
	pub name: String,
	pub slug: String,
	pub os: String,
	pub hardware_model: Option<String>,
	pub created_at: crate::timestamp::Timestamp,
}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct ServiceStatus {
	pub location_watcher: ServiceState,
	pub networking: ServiceState,
	pub volume_monitor: ServiceState,
	pub file_sharing: ServiceState,
}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct ServiceState {
	pub running: bool,
	pub details: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct PairedDeviceInfo {
	pub id: Uuid,
	pub name: String,
	pub os: String,
	pub is_online: bool,
	pub last_seen: crate::timestamp::Timestamp,
	pub paired_at: crate::timestamp::Timestamp,
}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct SystemInfo {
	pub uptime: Option<u64>, // seconds
	pub data_directory: String,
	pub instance_name: Option<String>,
	pub current_library: Option<String>,
}
