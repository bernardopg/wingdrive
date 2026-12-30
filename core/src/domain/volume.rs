//! Volume domain model - unified volume representation
//!
//! This represents volumes in WingDrive, combining runtime detection capabilities
//! with database tracking and user preferences. Supports local, network, and cloud volumes.

use crate::domain::resource::Identifiable;
use crate::volume::medium::{conclude, ClassEvidence, ClassSignal};

use serde::{Deserialize, Serialize};
use specta::Type;
use std::fmt;
use std::path::PathBuf;
use std::sync::Arc;
use uuid::Uuid;

/// Dotfile name for persistent volume identification

/// Unique fingerprint for a storage volume
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq, Hash, Type)]
pub struct VolumeFingerprint(pub String);

impl VolumeFingerprint {
	/// Create fingerprint for primary/system volume using stable mount point + device
	/// This is used for system volumes where the mount point is stable and never changes
	pub fn from_primary_volume(mount_point: &std::path::Path, device_id: Uuid) -> Self {
		let mut hasher = blake3::Hasher::new();
		hasher.update(b"stable_primary_v1:");

		// Normalize path for consistent fingerprinting: case-insensitive on Windows/macOS
		// prevents "C:\" vs "c:\" from generating different fingerprints.
		let path_str = mount_point.to_string_lossy();
		let normalized = if cfg!(windows) || cfg!(target_os = "macos") {
			path_str.to_lowercase()
		} else {
			path_str.into_owned()
		};

		// Trim trailing slash/backslash for consistency, but preserve root paths (e.g. "C:\", "/")
		let trimmed = normalized.trim_end_matches(['/', '\\']);
		let final_path = if trimmed.is_empty() {
			&normalized
		} else {
			trimmed
		};

		hasher.update(final_path.as_bytes());
		hasher.update(device_id.as_bytes());
		Self(hasher.finalize().to_hex().to_string())
	}

	/// Create fingerprint for external volume using dotfile UUID
	/// This is used for removable drives with a .wingdrive-volume-id file
	pub fn from_external_volume(wingdrive_id: Uuid, device_id: Uuid) -> Self {
		let mut hasher = blake3::Hasher::new();
		hasher.update(b"stable_external_v1:");
		hasher.update(wingdrive_id.as_bytes());
		hasher.update(device_id.as_bytes());
		Self(hasher.finalize().to_hex().to_string())
	}

	/// Create fingerprint for an internal volume from the filesystem on it.
	///
	/// `filesystem` comes from [`MountTable::filesystem_id`](crate::volume::mounts::MountTable).
	/// It goes with the disk to another mount point, and another disk at the same mount point has
	/// another one.
	pub fn from_filesystem(filesystem: &str, device_id: Uuid) -> Self {
		let mut hasher = blake3::Hasher::new();
		hasher.update(b"stable_filesystem_v1:");
		hasher.update(filesystem.as_bytes());
		hasher.update(device_id.as_bytes());
		Self(hasher.finalize().to_hex().to_string())
	}

	/// Create fingerprint for network/cloud volume using backend identifier
	/// This is used for network shares, cloud storage, etc.
	pub fn from_network_volume(backend_id: &str, mount_uri: &str) -> Self {
		let mut hasher = blake3::Hasher::new();
		hasher.update(b"stable_network_v1:");
		hasher.update(backend_id.as_bytes());
		hasher.update(mount_uri.as_bytes());
		Self(hasher.finalize().to_hex().to_string())
	}

	/// Create a fingerprint from a WingDrive identifier UUID
	/// Deprecated: Use from_external_volume instead for proper device binding
	pub fn from_wingdrive_id(wingdrive_id: Uuid) -> Self {
		let mut hasher = blake3::Hasher::new();
		hasher.update(b"wingdrive_id:");
		hasher.update(wingdrive_id.as_bytes());
		Self(hasher.finalize().to_hex().to_string())
	}

	/// Generate 8-character short ID for display
	pub fn short_id(&self) -> String {
		self.0.chars().take(8).collect()
	}

	/// Generate 12-character medium ID for disambiguation
	pub fn medium_id(&self) -> String {
		self.0.chars().take(12).collect()
	}

	/// Create fingerprint from hex string
	pub fn from_hex(hex: impl Into<String>) -> Self {
		Self(hex.into())
	}

	/// Create fingerprint from string (alias for from_hex)
	pub fn from_string(s: &str) -> Result<Self, String> {
		Ok(Self(s.to_string()))
	}

	/// Check if a string could be a short ID
	pub fn is_short_id(s: &str) -> bool {
		s.len() == 8 && s.chars().all(|c| c.is_ascii_hexdigit())
	}

	/// Check if a string could be a medium ID
	pub fn is_medium_id(s: &str) -> bool {
		s.len() == 12 && s.chars().all(|c| c.is_ascii_hexdigit())
	}

	/// Check if this fingerprint matches a short or medium ID
	pub fn matches_short_id(&self, short_id: &str) -> bool {
		if Self::is_short_id(short_id) {
			self.short_id() == short_id
		} else if Self::is_medium_id(short_id) {
			self.medium_id() == short_id
		} else {
			false
		}
	}
}

impl fmt::Display for VolumeFingerprint {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		write!(f, "{}", self.0)
	}
}

/// Represents an APFS container (physical storage with multiple volumes)
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Type)]
pub struct ApfsContainer {
	pub container_id: String,
	pub uuid: String,
	/// The first partition that holds the container
	pub physical_store: String,
	/// Every partition that holds the container. A Fusion drive has two, on two disks
	#[serde(default)]
	pub physical_stores: Vec<String>,
	pub total_capacity: u64,
	pub capacity_in_use: u64,
	pub capacity_free: u64,
	pub volumes: Vec<ApfsVolumeInfo>,
}

/// APFS volume information within a container
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Type)]
pub struct ApfsVolumeInfo {
	pub disk_id: String,
	pub uuid: String,
	pub role: ApfsVolumeRole,
	pub name: String,
	pub mount_point: Option<PathBuf>,
	pub snapshot_mount_point: Option<PathBuf>,
	pub capacity_consumed: u64,
	pub sealed: bool,
	pub filevault: bool,
}

/// APFS volume roles in the container
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Type)]
pub enum ApfsVolumeRole {
	System,
	Data,
	Preboot,
	Recovery,
	VM,
	Other(String),
}

impl fmt::Display for ApfsVolumeRole {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		match self {
			ApfsVolumeRole::System => write!(f, "System"),
			ApfsVolumeRole::Data => write!(f, "Data"),
			ApfsVolumeRole::Preboot => write!(f, "Preboot"),
			ApfsVolumeRole::Recovery => write!(f, "Recovery"),
			ApfsVolumeRole::VM => write!(f, "VM"),
			ApfsVolumeRole::Other(role) => write!(f, "{}", role),
		}
	}
}

/// Path mapping for resolving virtual paths to actual storage locations
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Type)]
pub struct PathMapping {
	pub virtual_path: PathBuf,
	pub actual_path: PathBuf,
}

/// WingDrive volume identifier file content
/// This file is created in the root of writable volumes for persistent identification
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WingDriveVolumeId {
	pub id: Uuid,
	pub created: crate::timestamp::Timestamp,
	pub device_name: Option<String>,
	pub volume_name: String,
	pub device_id: Uuid,
	pub library_id: Uuid, // TODO: Populate this, super helpful when another library comes across this file. Thinking about it now we should probably make this file accept multiple of these entries in case two libraries need to track the same volume.
}

/// Summary information about a volume (for updates and caching)
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct VolumeInfo {
	pub is_mounted: bool,
	pub total_bytes_available: u64,
	pub read_speed_mbps: Option<u64>,
	pub write_speed_mbps: Option<u64>,
	pub error_status: Option<String>,
}

/// Information about a tracked volume in the database
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TrackedVolume {
	pub id: i32,
	pub uuid: Uuid,
	pub device_id: Uuid,
	pub fingerprint: VolumeFingerprint,
	pub display_name: Option<String>,
	pub tracked_at: crate::timestamp::Timestamp,
	pub last_seen_at: crate::timestamp::Timestamp,
	pub is_online: bool,
	pub total_capacity: Option<u64>,
	pub available_capacity: Option<u64>,
	pub read_speed_mbps: Option<u32>,
	pub write_speed_mbps: Option<u32>,
	pub last_speed_test_at: Option<crate::timestamp::Timestamp>,
	pub file_system: Option<String>,
	pub mount_point: Option<String>,
	pub is_removable: Option<bool>,
	pub is_network_drive: Option<bool>,
	pub device_model: Option<String>,
	/// Medium suggested while the volume was last connected
	pub disk_type: DiskType,
	/// Confidence and signals behind `disk_type`
	pub class_evidence: ClassEvidence,
	/// Medium that the user chose
	pub user_class: Option<DiskType>,
	/// Disk that held the volume while it was last connected
	pub physical_disk: Option<String>,
	pub volume_type: String,
	pub is_user_visible: Option<bool>,
	pub auto_track_eligible: Option<bool>,
	/// Ephemeral indexing statistics
	pub total_files: Option<u64>,
	pub total_directories: Option<u64>,
	pub last_stats_update: Option<crate::timestamp::Timestamp>,
}

/// Events emitted by the Volume Manager when volume state changes
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum VolumeEvent {
	VolumeAdded(Volume),
	VolumeRemoved {
		fingerprint: VolumeFingerprint,
	},
	VolumeUpdated {
		fingerprint: VolumeFingerprint,
		old: VolumeInfo,
		new: VolumeInfo,
	},
	VolumeSpeedTested {
		fingerprint: VolumeFingerprint,
		read_speed_mbps: u64,
		write_speed_mbps: u64,
	},
	VolumeMountChanged {
		fingerprint: VolumeFingerprint,
		is_mounted: bool,
	},
	VolumeError {
		fingerprint: VolumeFingerprint,
		error: String,
	},
}

/// Configuration for volume detection and monitoring
#[derive(Debug, Clone)]
pub struct VolumeDetectionConfig {
	pub include_system: bool,
	pub include_virtual: bool,
	pub refresh_interval_secs: u64,
}

impl Default for VolumeDetectionConfig {
	fn default() -> Self {
		Self {
			include_system: true,
			include_virtual: false,
			refresh_interval_secs: 30,
		}
	}
}

/// Helper function to skip serializing Unknown volume types
fn is_unknown_volume_type(volume_type: &VolumeType) -> bool {
	matches!(volume_type, VolumeType::Unknown)
}

/// Helper function to skip serializing Unknown file systems
fn is_unknown_file_system(file_system: &FileSystem) -> bool {
	matches!(file_system, FileSystem::Other(s) if s.eq_ignore_ascii_case("unknown"))
}

/// A volume in WingDrive - unified model for runtime and database
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct Volume {
	/// Unique identifier (used in WingPath addressing)
	pub id: Uuid,

	/// Volume fingerprint for identification
	pub fingerprint: VolumeFingerprint,

	/// Device this volume is attached to
	pub device_id: Uuid,

	/// Human-readable name
	pub name: String,

	/// Library this volume belongs to (None for untracked volumes)
	pub library_id: Option<Uuid>,

	/// Whether this volume is being tracked by WingDrive
	pub is_tracked: bool,

	/// Primary mount point
	pub mount_point: PathBuf,

	/// Additional mount points for the same volume
	pub mount_points: Vec<PathBuf>,

	/// Volume type/category
	#[serde(default, skip_serializing_if = "is_unknown_volume_type")]
	pub volume_type: VolumeType,

	/// Mount type classification
	pub mount_type: MountType,

	/// Disk type that detection suggests. `user_class` wins over it when there is one.
	///
	/// Always sent, like `user_class`: clients merge an update into the volume that they show, so
	/// a missing field would leave the old value there.
	#[serde(default)]
	pub disk_type: DiskType,

	/// Why detection suggests `disk_type`, and how sure it is.
	#[serde(default)]
	pub class_evidence: ClassEvidence,

	/// Disk type that the user chose for this volume.
	#[serde(default)]
	pub user_class: Option<DiskType>,

	/// Digest that names the physical disks holding this volume, the same in every computer.
	///
	/// Compare two of them with [`share_a_disk`](crate::volume::physical_disk::share_a_disk): a
	/// volume can be on several disks, and a system may not know every name of a disk. None means
	/// unknown, which is not evidence that the volume has a disk of its own.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub physical_disk: Option<String>,

	/// Filesystem type
	#[serde(default, skip_serializing_if = "is_unknown_file_system")]
	pub file_system: FileSystem,

	/// Total capacity in bytes
	pub total_capacity: u64,

	/// Currently available space in bytes
	pub available_space: u64,

	/// Whether volume is read-only
	pub is_read_only: bool,

	/// Whether volume is currently mounted/available
	/// Also deserializes from legacy "is_online" field for backwards compatibility
	#[serde(alias = "is_online")]
	pub is_mounted: bool,

	/// Hardware identifier (device path, UUID, etc.)
	pub hardware_id: Option<String>,

	/// I/O backend for this volume (not serialized)
	#[serde(skip)]
	#[specta(skip)]
	pub backend: Option<Arc<dyn crate::volume::VolumeBackend>>,

	/// Names of this volume in older libraries (not serialized)
	#[serde(skip)]
	#[specta(skip)]
	pub former: FormerIdentity,

	/// Cloud identifier (bucket/drive/container name) for cloud volumes
	/// This is separate from mount_point to allow display names with suffixes
	/// while maintaining the correct cloud resource identifier for backend operations
	pub cloud_identifier: Option<String>,

	/// Cloud service configuration (service-specific settings like region, endpoint)
	pub cloud_config: Option<serde_json::Value>,

	/// APFS container information (macOS only)
	pub apfs_container: Option<ApfsContainer>,

	/// Container-relative volume ID for same-container detection
	pub container_volume_id: Option<String>,

	/// Path resolution mappings (for firmlinks/symlinks)
	pub path_mappings: Vec<PathMapping>,

	/// Whether this volume should be visible in default views
	pub is_user_visible: bool,

	/// Whether this volume should be auto-tracked
	pub auto_track_eligible: bool,

	/// Performance metrics
	pub read_speed_mbps: Option<u64>,
	pub write_speed_mbps: Option<u64>,

	/// Timestamps
	pub created_at: crate::timestamp::Timestamp,
	pub updated_at: crate::timestamp::Timestamp,
	pub last_seen_at: crate::timestamp::Timestamp,

	/// Statistics
	pub total_files: Option<u64>,
	pub total_directories: Option<u64>,
	pub last_stats_update: Option<crate::timestamp::Timestamp>,

	/// User preferences
	pub display_name: Option<String>,
	pub is_favorite: bool,
	pub color: Option<String>,
	pub icon: Option<String>,

	/// Error state
	pub error_message: Option<String>,

	/// Whether the volume supports block cloning / copy-on-write
	/// Set by filesystem-specific enhance_volume() (e.g. ReFS IOCTL version check)
	#[serde(default)]
	pub supports_block_cloning: bool,
}

/// What an earlier version called a volume.
///
/// Detection fills it when the rules for a name changed, so that the volume manager can give the row
/// of an older library the new name instead of starting another one.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FormerIdentity {
	/// Fingerprints that the volume can have in an older library, the likeliest first.
	pub fingerprints: Vec<VolumeFingerprint>,
	/// Digest of the physical disk in the form of 3.20.0. It can be turned back into a serial
	/// number, so it stays in memory.
	pub disk: Option<String>,
}

/// Volume type classification
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
pub enum VolumeType {
	/// Primary system drive containing OS and user data
	Primary,
	/// Dedicated user data volumes (separate from OS)
	UserData,
	/// External or removable storage devices
	External,
	/// Secondary internal storage (additional drives/partitions)
	Secondary,
	/// System/OS internal volumes (hidden from normal view)
	System,
	/// Network attached storage
	Network,
	/// Cloud storage mounts
	Cloud,
	/// Virtual/temporary storage
	Virtual,
	/// Unknown or unclassified volumes
	Unknown,
}

impl Default for VolumeType {
	fn default() -> Self {
		Self::Unknown
	}
}

impl VolumeType {
	/// Should this volume type be auto-tracked by default?
	pub fn auto_track_by_default(&self) -> bool {
		matches!(self, VolumeType::Primary)
	}

	/// Should this volume be shown in the default UI view?
	pub fn show_by_default(&self) -> bool {
		!matches!(self, VolumeType::System | VolumeType::Unknown)
	}

	/// User-friendly display name for the volume type
	pub fn display_name(&self) -> &'static str {
		match self {
			VolumeType::Primary => "Primary Drive",
			VolumeType::UserData => "User Data",
			VolumeType::External => "External Drive",
			VolumeType::Secondary => "Secondary Drive",
			VolumeType::System => "System Volume",
			VolumeType::Network => "Network Drive",
			VolumeType::Cloud => "Cloud Storage",
			VolumeType::Virtual => "Virtual Storage",
			VolumeType::Unknown => "Unknown",
		}
	}

	/// Icon/indicator for CLI display
	pub fn icon(&self) -> &'static str {
		match self {
			VolumeType::Primary => "[PRI]",
			VolumeType::UserData => "[USR]",
			VolumeType::External => "[EXT]",
			VolumeType::Secondary => "[SEC]",
			VolumeType::System => "[SYS]",
			VolumeType::Network => "[NET]",
			VolumeType::Cloud => "[CLD]",
			VolumeType::Virtual => "[VRT]",
			VolumeType::Unknown => "[UNK]",
		}
	}
}

/// Mount type classification
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Type)]
pub enum MountType {
	/// System mount (root, boot, etc.)
	System,

	/// External device mount
	External,

	/// Network mount
	Network,

	/// User mount
	User,
}

impl fmt::Display for MountType {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		match self {
			MountType::System => write!(f, "System"),
			MountType::External => write!(f, "External"),
			MountType::Network => write!(f, "Network"),
			MountType::User => write!(f, "User"),
		}
	}
}

impl MountType {
	pub fn from_string(mount_type: &str) -> Self {
		match mount_type.to_uppercase().as_str() {
			"SYSTEM" => Self::System,
			"EXTERNAL" => Self::External,
			"NETWORK" => Self::Network,
			"USER" => Self::User,
			_ => Self::System,
		}
	}
}

/// Physical class of a volume: the medium that holds its data.
///
/// It says nothing about what the user wants from the data, which is
/// [`LogicalClass`](crate::domain::location::LogicalClass) on a location. A medium the
/// platform does not report stays `Unknown`, because later decisions about where data may
/// live cannot tell a guess from a fact. Provider storage also stays `Unknown`:
/// `VolumeType::Cloud` already identifies it, and its medium is not visible. The user can
/// choose a class for any volume, see [`Volume::class`].
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Hash, Type)]
pub enum DiskType {
	/// Solid State Drive
	SSD,

	/// Hard Disk Drive
	HDD,

	/// Network storage
	Network,

	/// Virtual/RAM disk
	Virtual,

	/// Unknown type
	Unknown,
}

impl Default for DiskType {
	fn default() -> Self {
		Self::Unknown
	}
}

impl fmt::Display for DiskType {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		match self {
			DiskType::SSD => write!(f, "SSD"),
			DiskType::HDD => write!(f, "HDD"),
			DiskType::Network => write!(f, "Network"),
			DiskType::Virtual => write!(f, "Virtual"),
			DiskType::Unknown => write!(f, "Unknown"),
		}
	}
}

impl DiskType {
	pub fn from_string(disk_type: &str) -> Self {
		match disk_type.to_uppercase().as_str() {
			"SSD" => Self::SSD,
			"HDD" => Self::HDD,
			"NETWORK" => Self::Network,
			"VIRTUAL" => Self::Virtual,
			_ => Self::Unknown,
		}
	}

	/// Value for the library database, where an unknown medium is NULL.
	pub fn to_stored(&self) -> Option<String> {
		(*self != Self::Unknown).then(|| self.to_string())
	}
}

/// Filesystem type
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Hash, Type)]
pub enum FileSystem {
	/// Apple File System
	APFS,

	/// NT File System (Windows)
	NTFS,

	/// Fourth Extended Filesystem (Linux)
	Ext4,

	/// B-tree Filesystem (Linux)
	Btrfs,

	/// ZFS
	ZFS,

	/// Resilient File System (Windows)
	ReFS,

	/// File Allocation Table 32
	FAT32,

	/// Extended File Allocation Table
	ExFAT,

	/// Hierarchical File System Plus (macOS legacy)
	HFSPlus,

	/// Network File System
	NFS,

	/// Server Message Block
	SMB,

	/// Other filesystem
	Other(String),
}

impl Default for FileSystem {
	fn default() -> Self {
		Self::Other("Unknown".to_string())
	}
}

impl Identifiable for Volume {
	fn id(&self) -> Uuid {
		self.id
	}

	fn resource_type() -> &'static str
	where
		Self: Sized,
	{
		"volume"
	}

	/// Load volumes from database by UUID
	///
	/// Note: Volumes are primarily in-memory resources managed by VolumeManager.
	/// This queries the database for tracked volume records and converts them
	/// to offline Volume instances. For live volume data, use VolumeManager directly.
	async fn from_ids(
		db: &sea_orm::DatabaseConnection,
		ids: &[Uuid],
	) -> crate::common::errors::Result<Vec<Self>>
	where
		Self: Sized,
	{
		use crate::infra::db::entities::volume;
		use sea_orm::{ColumnTrait, EntityTrait, QueryFilter};

		let volume_models = volume::Entity::find()
			.filter(volume::Column::Uuid.is_in(ids.to_vec()))
			.all(db)
			.await?;

		// Convert database models to domain Volume via TrackedVolume
		Ok(volume_models
			.into_iter()
			.map(|model| model.to_tracked_volume().to_offline_volume())
			.collect())
	}
}

// Register Volume as a simple resource
crate::register_resource!(Volume);

impl Volume {
	/// Create a new tracked volume
	pub fn new(
		device_id: Uuid,
		fingerprint: VolumeFingerprint,
		name: String,
		mount_point: PathBuf,
	) -> Self {
		let now = crate::timestamp::Timestamp::now();
		Self {
			id: Uuid::new_v4(),
			library_id: None,
			device_id,
			fingerprint,
			name: name.clone(),
			mount_point,
			mount_points: Vec::new(),
			volume_type: VolumeType::Unknown,
			mount_type: MountType::System,
			disk_type: DiskType::Unknown,
			class_evidence: ClassEvidence::default(),
			user_class: None,
			physical_disk: None,
			file_system: FileSystem::Other("Unknown".to_string()),
			total_capacity: 0,
			available_space: 0,
			is_read_only: false,
			is_mounted: true,
			is_tracked: false,
			hardware_id: None,
			backend: None,
			former: FormerIdentity::default(),
			cloud_identifier: None,
			cloud_config: None,
			apfs_container: None,
			container_volume_id: None,
			path_mappings: Vec::new(),
			is_user_visible: true,
			auto_track_eligible: true,
			read_speed_mbps: None,
			write_speed_mbps: None,
			created_at: now,
			updated_at: now,
			last_seen_at: now,
			total_files: None,
			total_directories: None,
			last_stats_update: None,
			display_name: Some(name),
			is_favorite: false,
			color: None,
			icon: None,
			error_message: None,
			supports_block_cloning: false,
		}
	}

	/// The detected volume as one library knows it.
	///
	/// Detection runs before a library opens and gives the volume an id of its own. Clients know
	/// the volume by the id in the library, and would show one with another id as a second volume.
	pub fn in_library(mut self, library_id: Uuid, row: &TrackedVolume) -> Self {
		self.id = row.uuid;
		self.is_tracked = true;
		self.library_id = Some(library_id);
		self.user_class = row.user_class.clone();
		// The name is the one that somebody gave the volume in this library.
		if let Some(name) = &row.display_name {
			self.display_name = Some(name.clone());
		}
		self
	}

	/// Medium of the volume: what the user chose, or else what detection suggests.
	pub fn class(&self) -> &DiskType {
		self.user_class.as_ref().unwrap_or(&self.disk_type)
	}

	/// Replace the signals behind the suggested medium, and the suggestion with them.
	pub fn set_class_signals(&mut self, signals: Vec<ClassSignal>) {
		let (disk_type, confidence) = conclude(&signals);
		self.disk_type = disk_type;
		self.class_evidence = ClassEvidence {
			confidence,
			signals,
		};
	}

	/// Weigh a new measurement in place of the previous one.
	pub fn set_probe(&mut self, probe: ClassSignal) {
		let mut signals = std::mem::take(&mut self.class_evidence.signals);
		signals.retain(|signal| !matches!(signal, ClassSignal::Probe { .. }));
		signals.push(probe);
		self.set_class_signals(signals);
	}

	/// Mark volume as tracked
	pub fn track(&mut self, library_id: Option<Uuid>) {
		self.is_tracked = true;
		self.library_id = library_id;
		self.updated_at = crate::timestamp::Timestamp::now();
	}

	/// Mark volume as untracked
	pub fn untrack(&mut self) {
		self.is_tracked = false;
		self.library_id = None;
		self.updated_at = crate::timestamp::Timestamp::now();
	}

	/// Set display preferences
	pub fn set_display_preferences(
		&mut self,
		display_name: Option<String>,
		color: Option<String>,
		icon: Option<String>,
	) {
		self.display_name = display_name;
		self.color = color;
		self.icon = icon;
		self.updated_at = crate::timestamp::Timestamp::now();
	}

	/// Mark as favorite
	pub fn set_favorite(&mut self, is_favorite: bool) {
		self.is_favorite = is_favorite;
		self.updated_at = crate::timestamp::Timestamp::now();
	}

	/// Update statistics
	pub fn update_statistics(&mut self, total_files: u64, total_directories: u64) {
		self.total_files = Some(total_files);
		self.total_directories = Some(total_directories);
		self.last_stats_update = Some(crate::timestamp::Timestamp::now());
		self.updated_at = crate::timestamp::Timestamp::now();
	}

	/// Set error state
	pub fn set_error(&mut self, error: String) {
		self.error_message = Some(error);
		self.is_mounted = false;
		self.updated_at = crate::timestamp::Timestamp::now();
	}

	/// Clear error state
	pub fn clear_error(&mut self) {
		self.error_message = None;
		self.updated_at = crate::timestamp::Timestamp::now();
	}

	/// Get display name (fallback to name)
	pub fn display_name(&self) -> &str {
		self.display_name.as_ref().unwrap_or(&self.name)
	}

	/// Check if volume supports copy-on-write
	pub fn supports_cow(&self) -> bool {
		match self.file_system {
			FileSystem::APFS | FileSystem::Btrfs | FileSystem::ZFS => true,
			FileSystem::ReFS => self.supports_block_cloning,
			_ => false,
		}
	}

	/// Get capacity utilization percentage
	pub fn utilization_percentage(&self) -> f64 {
		if self.total_capacity == 0 {
			return 0.0;
		}
		let used = self.total_capacity.saturating_sub(self.available_space);
		(used as f64 / self.total_capacity as f64) * 100.0
	}

	/// Check if volume needs space warning
	pub fn needs_space_warning(&self, threshold_percent: f64) -> bool {
		self.utilization_percentage() > threshold_percent
	}

	/// Field alias: uuid -> id (for backward compatibility)
	pub fn uuid(&self) -> Uuid {
		self.id
	}

	/// Field alias: total_bytes_capacity -> total_capacity
	pub fn total_bytes_capacity(&self) -> u64 {
		self.total_capacity
	}

	/// Field alias: total_bytes_available -> available_space
	pub fn total_bytes_available(&self) -> u64 {
		self.available_space
	}

	/// Field alias: read_only -> is_read_only
	pub fn read_only(&self) -> bool {
		self.is_read_only
	}

	/// Field alias: error_status -> error_message
	pub fn error_status(&self) -> Option<&String> {
		self.error_message.as_ref()
	}

	/// Field alias: last_updated -> updated_at
	pub fn last_updated(&self) -> crate::timestamp::Timestamp {
		self.updated_at
	}

	/// Update volume information
	pub fn update_info(&mut self, info: VolumeInfo) {
		self.is_mounted = info.is_mounted;
		self.available_space = info.total_bytes_available;
		self.read_speed_mbps = info.read_speed_mbps;
		self.write_speed_mbps = info.write_speed_mbps;
		self.error_message = info.error_status;
		self.updated_at = crate::timestamp::Timestamp::now();
	}

	/// Check if this volume supports fast copy operations (CoW)
	pub fn supports_fast_copy(&self) -> bool {
		self.supports_cow()
	}

	/// Get the optimal chunk size for copying to/from this volume
	pub fn optimal_chunk_size(&self) -> usize {
		match self.class() {
			DiskType::SSD => 1024 * 1024, // 1MB for SSDs
			DiskType::HDD => 256 * 1024,  // 256KB for HDDs
			_ => 64 * 1024,               // 64KB default
		}
	}

	/// Estimate copy speed between this and another volume
	pub fn estimate_copy_speed(&self, other: &Volume) -> Option<u64> {
		let self_read = self.read_speed_mbps?;
		let other_write = other.write_speed_mbps?;
		Some(self_read.min(other_write))
	}

	/// Check if a path is contained within this volume
	pub fn contains_path(&self, path: &PathBuf) -> bool {
		crate::volume::fs::contains_path(self, path)
	}

	/// Whether this is provider storage, including volumes recorded as network mounts.
	pub fn is_cloud(&self) -> bool {
		self.volume_type == VolumeType::Cloud || self.parse_cloud_identity().is_some()
	}

	/// Parse cloud service and identifier from cloud_identifier or mount point
	/// Returns None for non-cloud volumes or unparseable mount points
	///
	/// # Examples
	/// - With cloud_identifier="my-bucket" and mount_point="s3://my-bucket-2" → Some((S3, "my-bucket"))
	/// - "s3://my-bucket" → Some((S3, "my-bucket"))
	/// - "gdrive://My Drive" → Some((GoogleDrive, "My Drive"))
	/// - "/mnt/local" → None
	pub fn parse_cloud_identity(
		&self,
	) -> Option<(crate::volume::backend::CloudServiceType, String)> {
		use crate::volume::backend::CloudServiceType;

		// If we have a stored cloud_identifier, use it with the service from mount_point
		if let Some(ref cloud_id) = self.cloud_identifier {
			let mount_str = self.mount_point.to_string_lossy();
			let parts: Vec<&str> = mount_str.splitn(2, "://").collect();

			if parts.len() == 2 {
				if let Some(service) = CloudServiceType::from_scheme(parts[0]) {
					return Some((service, cloud_id.clone()));
				}
			}
		}

		// Fallback to parsing mount_point for backwards compatibility
		let mount_str = self.mount_point.to_string_lossy();
		let parts: Vec<&str> = mount_str.splitn(2, "://").collect();

		if parts.len() != 2 {
			return None;
		}

		let service = CloudServiceType::from_scheme(parts[0])?;
		let identifier = parts[1].trim_start_matches('/').to_string();

		Some((service, identifier))
	}
}

impl From<&Volume> for VolumeInfo {
	fn from(volume: &Volume) -> Self {
		Self {
			is_mounted: volume.is_mounted,
			total_bytes_available: volume.available_space,
			read_speed_mbps: volume.read_speed_mbps,
			write_speed_mbps: volume.write_speed_mbps,
			error_status: volume.error_message.clone(),
		}
	}
}

impl TrackedVolume {
	/// Convert a TrackedVolume back to a Volume for display purposes
	/// This is used for offline volumes that aren't currently detected
	pub fn to_offline_volume(&self) -> Volume {
		Volume {
			id: self.uuid,
			fingerprint: self.fingerprint.clone(),
			device_id: self.device_id,
			name: self
				.display_name
				.clone()
				.unwrap_or_else(|| "Unknown".to_string()),
			library_id: None,
			is_tracked: true,
			mount_point: PathBuf::from(
				self.mount_point
					.clone()
					.unwrap_or_else(|| "Not connected".to_string()),
			),
			mount_points: Vec::new(),
			volume_type: match self.volume_type.as_str() {
				"Primary" => VolumeType::Primary,
				"UserData" => VolumeType::UserData,
				"External" => VolumeType::External,
				"Secondary" => VolumeType::Secondary,
				"System" => VolumeType::System,
				"Network" => VolumeType::Network,
				"Cloud" => VolumeType::Cloud,
				"Virtual" => VolumeType::Virtual,
				_ => VolumeType::Unknown,
			},
			mount_type: MountType::External,
			disk_type: self.disk_type.clone(),
			class_evidence: self.class_evidence.clone(),
			user_class: self.user_class.clone(),
			physical_disk: self.physical_disk.clone(),
			file_system: FileSystem::from_string(
				&self
					.file_system
					.clone()
					.unwrap_or_else(|| "Unknown".to_string()),
			),
			total_capacity: self.total_capacity.unwrap_or(0),
			available_space: self.available_capacity.unwrap_or(0),
			is_read_only: false,
			is_mounted: false,
			hardware_id: self.device_model.clone(),
			backend: None,
			former: FormerIdentity::default(),
			cloud_identifier: None,
			cloud_config: None,
			apfs_container: None,
			container_volume_id: None,
			path_mappings: Vec::new(),
			is_user_visible: self.is_user_visible.unwrap_or(true),
			auto_track_eligible: self.auto_track_eligible.unwrap_or(false),
			read_speed_mbps: self.read_speed_mbps.map(|s| s as u64),
			write_speed_mbps: self.write_speed_mbps.map(|s| s as u64),
			created_at: self.tracked_at,
			updated_at: self.last_seen_at,
			last_seen_at: self.last_seen_at,
			total_files: None,
			total_directories: None,
			last_stats_update: None,
			display_name: self.display_name.clone(),
			is_favorite: false,
			color: None,
			icon: None,
			error_message: None,
			supports_block_cloning: false,
		}
	}
}

impl FileSystem {
	/// Convert to string for storage
	pub fn as_str(&self) -> &str {
		match self {
			FileSystem::APFS => "APFS",
			FileSystem::NTFS => "NTFS",
			FileSystem::Ext4 => "ext4",
			FileSystem::Btrfs => "btrfs",
			FileSystem::ZFS => "ZFS",
			FileSystem::ReFS => "ReFS",
			FileSystem::FAT32 => "FAT32",
			FileSystem::ExFAT => "exFAT",
			FileSystem::HFSPlus => "HFS+",
			FileSystem::NFS => "NFS",
			FileSystem::SMB => "SMB",
			FileSystem::Other(name) => name.as_str(),
		}
	}

	/// Create from string
	pub fn from_string(s: &str) -> Self {
		match s.to_uppercase().as_str() {
			"APFS" => FileSystem::APFS,
			"NTFS" => FileSystem::NTFS,
			"EXT4" => FileSystem::Ext4,
			"BTRFS" => FileSystem::Btrfs,
			"ZFS" => FileSystem::ZFS,
			"REFS" => FileSystem::ReFS,
			"FAT32" => FileSystem::FAT32,
			"EXFAT" => FileSystem::ExFAT,
			"HFS+" => FileSystem::HFSPlus,
			"NFS" => FileSystem::NFS,
			"SMB" => FileSystem::SMB,
			_ => FileSystem::Other(s.to_string()),
		}
	}
}

impl std::fmt::Display for VolumeType {
	fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		match self {
			VolumeType::Primary => write!(f, "Primary"),
			VolumeType::UserData => write!(f, "UserData"),
			VolumeType::External => write!(f, "External"),
			VolumeType::Secondary => write!(f, "Secondary"),
			VolumeType::System => write!(f, "System"),
			VolumeType::Network => write!(f, "Network"),
			VolumeType::Cloud => write!(f, "Cloud"),
			VolumeType::Virtual => write!(f, "Virtual"),
			VolumeType::Unknown => write!(f, "Unknown"),
		}
	}
}

impl std::fmt::Display for FileSystem {
	fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		write!(f, "{}", self.as_str())
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::volume::medium::ClassConfidence;
	use std::path::PathBuf;

	#[test]
	fn test_volume_creation() {
		let fingerprint = VolumeFingerprint("test-fingerprint".to_string());
		let volume = Volume::new(
			Uuid::new_v4(),
			fingerprint.clone(),
			"Test Volume".to_string(),
			PathBuf::from("/mnt/test"),
		);

		assert_eq!(volume.name, "Test Volume");
		assert_eq!(volume.fingerprint, fingerprint);
		assert_eq!(volume.display_name(), "Test Volume");
		assert!(!volume.is_tracked);
		assert!(!volume.is_favorite);
	}

	#[test]
	fn test_volume_tracking() {
		let fingerprint = VolumeFingerprint("test".to_string());
		let mut volume = Volume::new(
			Uuid::new_v4(),
			fingerprint,
			"Test".to_string(),
			PathBuf::from("/test"),
		);

		let library_id = Uuid::new_v4();
		volume.track(Some(library_id));

		assert!(volume.is_tracked);
		assert_eq!(volume.library_id, Some(library_id));

		volume.untrack();
		assert!(!volume.is_tracked);
		assert_eq!(volume.library_id, None);
	}

	#[test]
	fn test_filesystem_conversion() {
		assert_eq!(FileSystem::from_string("APFS"), FileSystem::APFS);
		assert_eq!(FileSystem::from_string("ext4"), FileSystem::Ext4);
		assert_eq!(
			FileSystem::from_string("unknown"),
			FileSystem::Other("unknown".to_string())
		);

		assert_eq!(FileSystem::APFS.to_string(), "APFS");
		assert_eq!(FileSystem::Ext4.to_string(), "ext4");
	}

	#[test]
	fn test_utilization_calculation() {
		let fingerprint = VolumeFingerprint("test".to_string());
		let mut volume = Volume::new(
			Uuid::new_v4(),
			fingerprint,
			"Test".to_string(),
			PathBuf::from("/test"),
		);

		volume.total_capacity = 1000;
		volume.available_space = 300;

		assert!((volume.utilization_percentage() - 70.0).abs() < f64::EPSILON);
		assert!(volume.needs_space_warning(60.0));
		assert!(!volume.needs_space_warning(80.0));
	}

	#[test]
	fn test_cow_support() {
		let fingerprint = VolumeFingerprint("test".to_string());
		let mut volume = Volume::new(
			Uuid::new_v4(),
			fingerprint,
			"Test".to_string(),
			PathBuf::from("/test"),
		);

		volume.file_system = FileSystem::APFS;
		assert!(volume.supports_cow());

		volume.file_system = FileSystem::NTFS;
		assert!(!volume.supports_cow());

		volume.file_system = FileSystem::Btrfs;
		assert!(volume.supports_cow());

		// ReFS requires explicit block cloning support (detected via IOCTL)
		volume.file_system = FileSystem::ReFS;
		assert!(!volume.supports_cow());
		volume.supports_block_cloning = true;
		assert!(volume.supports_cow());
	}

	fn sample_volume() -> Volume {
		Volume::new(
			Uuid::new_v4(),
			VolumeFingerprint::from_hex("0123456789abcdef0123"),
			"Media".to_string(),
			PathBuf::from("/mnt/media"),
		)
	}

	#[test]
	fn fingerprints_are_stable_and_match_their_short_forms() {
		let network = VolumeFingerprint::from_network_volume("smb", "//nas/share");
		assert_eq!(
			network,
			VolumeFingerprint::from_network_volume("smb", "//nas/share")
		);
		assert_ne!(
			network,
			VolumeFingerprint::from_network_volume("smb", "//nas/other")
		);
		let id = Uuid::from_u128(42);
		assert_eq!(
			VolumeFingerprint::from_wingdrive_id(id),
			VolumeFingerprint::from_wingdrive_id(id)
		);
		assert_ne!(
			VolumeFingerprint::from_wingdrive_id(id).to_string(),
			network.to_string()
		);

		let fingerprint = VolumeFingerprint::from_string("0123456789abcdef0123").unwrap();
		assert_eq!(fingerprint.short_id(), "01234567");
		assert_eq!(fingerprint.medium_id(), "0123456789ab");
		assert_eq!(fingerprint.to_string(), "0123456789abcdef0123");
		assert!(VolumeFingerprint::is_short_id("01234567"));
		assert!(!VolumeFingerprint::is_short_id("0123456g"));
		assert!(VolumeFingerprint::is_medium_id("0123456789ab"));
		assert!(!VolumeFingerprint::is_medium_id("01234567"));
		assert!(fingerprint.matches_short_id("01234567"));
		assert!(fingerprint.matches_short_id("0123456789ab"));
		assert!(!fingerprint.matches_short_id("76543210"));
		assert!(!fingerprint.matches_short_id("0123"));
	}

	#[test]
	fn enum_names_round_trip_through_their_parsers() {
		for role in [
			ApfsVolumeRole::System,
			ApfsVolumeRole::Data,
			ApfsVolumeRole::Preboot,
			ApfsVolumeRole::Recovery,
			ApfsVolumeRole::VM,
		] {
			assert!(!role.to_string().is_empty());
		}
		assert_eq!(ApfsVolumeRole::Other("Update".into()).to_string(), "Update");

		for mount in [
			MountType::System,
			MountType::External,
			MountType::Network,
			MountType::User,
		] {
			assert_eq!(MountType::from_string(&mount.to_string()), mount);
			assert_eq!(
				MountType::from_string(&mount.to_string().to_lowercase()),
				mount
			);
		}
		assert_eq!(MountType::from_string("tmpfs"), MountType::System);

		for disk in [
			DiskType::SSD,
			DiskType::HDD,
			DiskType::Network,
			DiskType::Virtual,
			DiskType::Unknown,
		] {
			assert_eq!(DiskType::from_string(&disk.to_string()), disk);
			assert_eq!(disk.to_stored().is_none(), disk == DiskType::Unknown);
		}
		assert_eq!(DiskType::from_string("nvme"), DiskType::Unknown);
		assert_eq!(DiskType::default(), DiskType::Unknown);

		for fs in [
			FileSystem::APFS,
			FileSystem::NTFS,
			FileSystem::Ext4,
			FileSystem::Btrfs,
			FileSystem::ZFS,
			FileSystem::ReFS,
			FileSystem::FAT32,
			FileSystem::ExFAT,
			FileSystem::HFSPlus,
			FileSystem::NFS,
			FileSystem::SMB,
		] {
			assert_eq!(FileSystem::from_string(fs.as_str()), fs);
			assert_eq!(FileSystem::from_string(&fs.to_string()), fs);
		}
		assert_eq!(
			FileSystem::from_string("xfs"),
			FileSystem::Other("xfs".into())
		);
		assert_eq!(FileSystem::Other("xfs".into()).as_str(), "xfs");
		assert_eq!(FileSystem::default(), FileSystem::Other("Unknown".into()));
	}

	#[test]
	fn volume_types_choose_tracking_display_and_offline_names() {
		let all = [
			VolumeType::Primary,
			VolumeType::UserData,
			VolumeType::External,
			VolumeType::Secondary,
			VolumeType::System,
			VolumeType::Network,
			VolumeType::Cloud,
			VolumeType::Virtual,
			VolumeType::Unknown,
		];
		let mut icons = std::collections::HashSet::new();
		for kind in all {
			assert!(icons.insert(kind.icon()));
			assert!(!kind.display_name().is_empty());
			assert_eq!(kind.auto_track_by_default(), kind == VolumeType::Primary);
			assert_eq!(
				kind.show_by_default(),
				!matches!(kind, VolumeType::System | VolumeType::Unknown)
			);

			// A tracked volume keeps its type while the disk is disconnected.
			let tracked = TrackedVolume {
				id: 1,
				uuid: Uuid::from_u128(7),
				device_id: Uuid::from_u128(8),
				fingerprint: VolumeFingerprint::from_hex("abc"),
				display_name: None,
				tracked_at: crate::timestamp::Timestamp::now(),
				last_seen_at: crate::timestamp::Timestamp::now(),
				is_online: false,
				total_capacity: Some(1000),
				available_capacity: None,
				read_speed_mbps: Some(120),
				write_speed_mbps: None,
				last_speed_test_at: None,
				file_system: Some("btrfs".into()),
				mount_point: None,
				is_removable: Some(true),
				is_network_drive: None,
				device_model: Some("Portable SSD".into()),
				disk_type: DiskType::SSD,
				class_evidence: ClassEvidence {
					confidence: ClassConfidence::Medium,
					signals: vec![ClassSignal::UsbBridge, ClassSignal::NonRotational],
				},
				user_class: Some(DiskType::HDD),
				physical_disk: Some("disk-a".into()),
				volume_type: kind.to_string(),
				is_user_visible: None,
				auto_track_eligible: Some(true),
				total_files: None,
				total_directories: None,
				last_stats_update: None,
			};
			let offline = tracked.to_offline_volume();
			assert_eq!(offline.disk_type, DiskType::SSD);
			assert_eq!(offline.class_evidence, tracked.class_evidence);
			assert_eq!(offline.class(), &DiskType::HDD);
			assert_eq!(offline.physical_disk.as_deref(), Some("disk-a"));
			assert_eq!(offline.volume_type, kind);
			assert_eq!(offline.name, "Unknown");
			assert_eq!(offline.mount_point, PathBuf::from("Not connected"));
			assert_eq!(offline.file_system, FileSystem::Btrfs);
			assert_eq!(offline.total_capacity, 1000);
			assert_eq!(offline.available_space, 0);
			assert_eq!(offline.read_speed_mbps, Some(120));
			assert!(offline.is_tracked && !offline.is_mounted);
			assert!(offline.is_user_visible && offline.auto_track_eligible);
			assert_eq!(offline.hardware_id.as_deref(), Some("Portable SSD"));

			let library = Uuid::from_u128(9);
			let known = sample_volume().in_library(library, &tracked);
			assert_eq!((known.id, known.library_id), (tracked.uuid, Some(library)));
			assert!(known.is_tracked && known.is_mounted);
			assert_eq!(known.class(), &DiskType::HDD);
		}
	}

	#[test]
	fn volume_state_changes_update_preferences_errors_and_statistics() {
		let mut volume = sample_volume();
		volume.set_display_preferences(
			Some("Photos".into()),
			Some("#ff0000".into()),
			Some("Camera".into()),
		);
		assert_eq!(volume.display_name(), "Photos");
		assert_eq!(volume.color.as_deref(), Some("#ff0000"));
		volume.set_favorite(true);
		assert!(volume.is_favorite);
		volume.update_statistics(10, 2);
		assert_eq!(
			(volume.total_files, volume.total_directories),
			(Some(10), Some(2))
		);
		assert!(volume.last_stats_update.is_some());

		volume.is_mounted = true;
		volume.set_error("I/O error".into());
		assert!(!volume.is_mounted);
		assert_eq!(volume.error_status().map(String::as_str), Some("I/O error"));
		volume.clear_error();
		assert_eq!(volume.error_status(), None);

		volume.total_capacity = 0;
		assert_eq!(volume.utilization_percentage(), 0.0);
		volume.total_capacity = 200;
		volume.available_space = 50;
		assert_eq!(volume.total_bytes_capacity(), 200);
		assert_eq!(volume.total_bytes_available(), 50);
		assert_eq!(volume.uuid(), volume.id);
		assert!(!volume.read_only());
		assert!(volume.last_updated() <= crate::timestamp::Timestamp::now());

		volume.update_info(VolumeInfo {
			is_mounted: true,
			total_bytes_available: 150,
			read_speed_mbps: Some(500),
			write_speed_mbps: Some(300),
			error_status: Some("slow".into()),
		});
		let info = VolumeInfo::from(&volume);
		assert!(info.is_mounted);
		assert_eq!(info.total_bytes_available, 150);
		assert_eq!(info.error_status.as_deref(), Some("slow"));

		let mut target = sample_volume();
		assert_eq!(volume.estimate_copy_speed(&target), None);
		target.write_speed_mbps = Some(200);
		assert_eq!(volume.estimate_copy_speed(&target), Some(200));
		target.write_speed_mbps = Some(800);
		assert_eq!(volume.estimate_copy_speed(&target), Some(500));

		volume.disk_type = DiskType::SSD;
		assert_eq!(volume.optimal_chunk_size(), 1024 * 1024);
		volume.disk_type = DiskType::HDD;
		assert_eq!(volume.optimal_chunk_size(), 256 * 1024);
		volume.disk_type = DiskType::Network;
		assert_eq!(volume.optimal_chunk_size(), 64 * 1024);
		volume.user_class = Some(DiskType::SSD);
		assert_eq!(volume.optimal_chunk_size(), 1024 * 1024);
		volume.file_system = FileSystem::ZFS;
		assert!(volume.supports_fast_copy());
		volume.file_system = FileSystem::Ext4;
		assert!(!volume.supports_fast_copy());
	}

	#[test]
	fn a_choice_and_a_measurement_change_the_class_and_can_be_taken_back() {
		let mut volume = sample_volume();
		volume.set_class_signals(vec![ClassSignal::UsbBridge, ClassSignal::Rotational]);
		assert_eq!(volume.class(), &DiskType::Unknown);

		volume.user_class = Some(DiskType::SSD);
		volume.set_probe(ClassSignal::Probe {
			read_us: 9_000,
			write_us: 12_000,
			spread: false,
		});
		assert_eq!(volume.disk_type, DiskType::HDD);
		assert_eq!(volume.class(), &DiskType::SSD, "the user wins");
		volume.user_class = None;
		assert_eq!(volume.class(), &DiskType::HDD);

		// The second measurement replaces the first one, with everything that it suggested.
		volume.set_probe(ClassSignal::Probe {
			read_us: 1_500,
			write_us: 1_500,
			spread: false,
		});
		assert_eq!(volume.class(), &DiskType::Unknown);
		assert_eq!(volume.class_evidence.signals.len(), 3);

		// A client keeps the old value of a field that an update leaves out.
		let sent = serde_json::to_value(&volume).unwrap();
		assert_eq!(sent["disk_type"], "Unknown");
		assert!(sent["user_class"].is_null() && sent.get("user_class").is_some());
	}

	#[test]
	fn cloud_identity_comes_from_the_identifier_or_the_mount_uri() {
		use crate::volume::backend::CloudServiceType;

		let mut volume = sample_volume();
		assert!(!volume.is_cloud());
		assert_eq!(volume.parse_cloud_identity(), None);

		volume.mount_point = PathBuf::from("s3://bucket/photos");
		assert_eq!(
			volume.parse_cloud_identity(),
			Some((CloudServiceType::S3, "bucket/photos".to_string()))
		);
		assert!(volume.is_cloud());

		// A stored identifier wins over the path in the mount URI.
		volume.cloud_identifier = Some("account-42".into());
		assert_eq!(
			volume.parse_cloud_identity(),
			Some((CloudServiceType::S3, "account-42".to_string()))
		);

		volume.mount_point = PathBuf::from("ftp://host/share");
		assert_eq!(volume.parse_cloud_identity(), None);
		volume.volume_type = VolumeType::Cloud;
		assert!(volume.is_cloud());
	}
}
