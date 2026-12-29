//! Location - an indexed directory within a library
//!
//! Locations are directories that WingDrive actively monitors and indexes.
//! They can be on any device and are addressed using WingPath.

use crate::domain::addressing::WingPath;
use crate::domain::resource::Identifiable;

use serde::{Deserialize, Serialize};
use specta::Type;
use std::time::Duration;
use uuid::Uuid;

/// An indexed directory that WingDrive monitors
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct Location {
	/// Unique identifier
	pub id: Uuid,

	/// Library this location belongs to
	pub library_id: Uuid,

	/// Root path of this location (includes device!)
	pub wing_path: WingPath,

	/// Human-friendly name
	pub name: String,

	/// Indexing configuration
	pub index_mode: IndexMode,

	/// How often to rescan (None = manual only)
	pub scan_interval: Option<Duration>,

	/// Statistics
	pub total_size: u64,
	pub file_count: u64,
	pub directory_count: u64,

	/// Current state
	pub scan_state: ScanState,

	/// Timestamps
	pub created_at: crate::timestamp::Timestamp,
	pub updated_at: crate::timestamp::Timestamp,
	pub last_scan_at: Option<crate::timestamp::Timestamp>,

	/// Whether this location is currently available
	pub is_available: bool,

	/// Hidden glob patterns (e.g., [".*", "node_modules"])
	pub ignore_patterns: Vec<String>,

	/// Job execution policies for this location
	#[serde(default)]
	pub job_policies: JobPolicies,

	/// What the user wants from the data here. `None` when no class is set.
	#[serde(default)]
	pub logical_class: Option<LogicalClass>,
}

/// Storage intent of a location, chosen by the user.
///
/// It is independent of the medium the files are on
/// ([`DiskType`](crate::domain::volume::DiskType)) and setting it moves nothing.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Hash, Type)]
pub enum LogicalClass {
	/// Used often: belongs on fast storage
	Hot,

	/// Used from time to time
	Warm,

	/// Kept, rarely opened: fits slow or detached storage
	Cold,
}

impl LogicalClass {
	/// Value for the library database and sync
	pub fn as_str(self) -> &'static str {
		match self {
			Self::Hot => "hot",
			Self::Warm => "warm",
			Self::Cold => "cold",
		}
	}

	/// Reads a stored value. A class written by a newer version reads as not set.
	pub fn from_stored(value: &str) -> Option<Self> {
		[Self::Hot, Self::Warm, Self::Cold]
			.into_iter()
			.find(|class| class.as_str() == value)
	}
}

/// How deeply to index files in this location
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord, Type)]
pub enum IndexMode {
	/// Location exists but is not indexed
	None,

	/// Just filesystem metadata (name, size, dates)
	Shallow,

	/// Generate content IDs for deduplication
	Content,

	/// Full indexing - content IDs, text extraction, thumbnails
	Deep,
	/// A recovery pass retains the configured content depth.
	#[specta(skip)]
	Stale(Box<IndexMode>),
}

impl IndexMode {
	pub fn uses_mtime_pruning(&self) -> bool {
		matches!(self, Self::Stale(_))
	}

	pub fn inner_mode(&self) -> &Self {
		match self {
			Self::Stale(mode) => mode.inner_mode(),
			mode => mode,
		}
	}
}

/// Current scanning state of a location
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Type)]
pub enum ScanState {
	/// Not currently being scanned
	Idle,

	/// Currently scanning
	Scanning {
		/// Progress percentage (0-100)
		progress: u8,
	},

	/// Scan completed successfully
	Completed,

	/// Scan failed with error
	Failed,

	/// Scan was paused
	Paused,
}

impl Location {
	/// Create a new location
	pub fn new(library_id: Uuid, name: String, wing_path: WingPath, index_mode: IndexMode) -> Self {
		let now = crate::timestamp::Timestamp::now();
		Self {
			id: Uuid::new_v4(),
			library_id,
			wing_path,
			name,
			index_mode,
			scan_interval: None,
			total_size: 0,
			file_count: 0,
			directory_count: 0,
			scan_state: ScanState::Idle,
			created_at: now,
			updated_at: now,
			last_scan_at: None,
			is_available: true,
			ignore_patterns: vec![
				".*".to_string(),           // Hidden files
				"*.tmp".to_string(),        // Temporary files
				"node_modules".to_string(), // Node.js
				"__pycache__".to_string(),  // Python
				".git".to_string(),         // Git
			],
			job_policies: JobPolicies::default(),
			logical_class: None,
		}
	}

	/// Check if this location is currently being scanned
	pub fn is_scanning(&self) -> bool {
		matches!(self.scan_state, ScanState::Scanning { .. })
	}

	/// Check if this location needs scanning based on interval
	pub fn needs_scan(&self) -> bool {
		if !self.is_available {
			return false;
		}

		match (self.scan_interval, self.last_scan_at) {
			(Some(interval), Some(last_scan)) => {
				let next_scan = last_scan + ::time::Duration::try_from(interval).unwrap();
				crate::timestamp::Timestamp::now() >= next_scan
			}
			(Some(_), None) => true, // Never scanned but has interval
			(None, _) => false,      // Manual scan only
		}
	}

	/// Update scan progress
	pub fn set_scan_progress(&mut self, progress: u8) {
		self.scan_state = ScanState::Scanning {
			progress: progress.min(100),
		};
		self.updated_at = crate::timestamp::Timestamp::now();
	}

	/// Mark scan as completed
	pub fn complete_scan(&mut self, file_count: u64, directory_count: u64, total_size: u64) {
		self.scan_state = ScanState::Completed;
		self.file_count = file_count;
		self.directory_count = directory_count;
		self.total_size = total_size;
		self.last_scan_at = Some(crate::timestamp::Timestamp::now());
		self.updated_at = crate::timestamp::Timestamp::now();
	}

	/// Mark scan as failed
	pub fn fail_scan(&mut self) {
		self.scan_state = ScanState::Failed;
		self.updated_at = crate::timestamp::Timestamp::now();
	}

	/// Check if a path should be ignored
	pub fn should_ignore(&self, path: &str) -> bool {
		self.ignore_patterns.iter().any(|pattern| {
			// Simple glob matching (could use glob crate for full support)
			if pattern == ".*" {
				// Match files/directories starting with a dot
				path.split('/')
					.any(|part| part.starts_with('.') && part != ".")
			} else if pattern.starts_with("*.") {
				path.ends_with(&pattern[1..])
			} else if pattern.starts_with('.') {
				path.split('/').any(|part| part == pattern)
			} else {
				path.contains(pattern)
			}
		})
	}
}

impl Default for IndexMode {
	fn default() -> Self {
		IndexMode::Deep
	}
}

impl Identifiable for Location {
	fn id(&self) -> Uuid {
		self.id
	}

	fn resource_type() -> &'static str {
		"location"
	}

	async fn from_ids(
		db: &sea_orm::DatabaseConnection,
		ids: &[Uuid],
	) -> crate::common::errors::Result<Vec<Self>>
	where
		Self: Sized,
	{
		use crate::domain::addressing::WingPath;
		use crate::infra::db::entities::{device, directory_paths, entry, location};
		use sea_orm::{ColumnTrait, EntityTrait, QueryFilter};

		let locations_with_entries = location::Entity::find()
			.filter(location::Column::Uuid.is_in(ids.to_vec()))
			.find_also_related(entry::Entity)
			.all(db)
			.await?;

		let mut results = Vec::new();

		for (loc, entry_opt) in locations_with_entries {
			let Some(entry) = entry_opt else {
				tracing::warn!("Location {} has no root entry, skipping", loc.uuid);
				continue;
			};

			let Some(dir_path) = directory_paths::Entity::find_by_id(entry.id)
				.one(db)
				.await?
			else {
				tracing::warn!(
					"No directory path for location {} entry {}",
					loc.uuid,
					entry.id
				);
				continue;
			};

			let Some(device_model) = device::Entity::find_by_id(loc.device_id).one(db).await?
			else {
				tracing::warn!("Device not found for location {}", loc.uuid);
				continue;
			};

			// Note: Each library has its own database, so all locations in this DB
			// belong to the same library. The library_id field is populated from
			// context when needed, here we use Uuid::nil as a placeholder.
			let library_id = Uuid::nil();

			let wing_path =
				WingPath::from_stored_location(&device_model.path_name(), &dir_path.path);

			results.push(Location {
				is_available: crate::service::stale::is_available(db, loc.uuid).await?,
				..Location::from_db_model(&loc, library_id, wing_path)
			});
		}

		Ok(results)
	}
}

// Register Location as a simple resource
crate::register_resource!(Location);

impl Location {
	/// Build Location from database model (for event emission)
	pub fn from_db_model(
		model: &crate::infra::db::entities::location::Model,
		library_id: Uuid,
		wing_path: WingPath,
	) -> Self {
		let index_mode = match model.index_mode.as_str() {
			"none" => IndexMode::None,
			"shallow" => IndexMode::Shallow,
			"content" => IndexMode::Content,
			"deep" => IndexMode::Deep,
			_ => IndexMode::Deep,
		};

		let scan_state = match model.scan_state.as_str() {
			"pending" | "idle" => ScanState::Idle,
			"scanning" => ScanState::Scanning { progress: 0 },
			"completed" => ScanState::Completed,
			"error" | "failed" => ScanState::Failed,
			_ => ScanState::Idle,
		};

		let job_policies = model
			.job_policies
			.as_ref()
			.and_then(|json| serde_json::from_str(json).ok())
			.unwrap_or_default();

		Self {
			id: model.uuid,
			library_id,
			wing_path,
			name: model.name.clone().unwrap_or_else(|| "Unknown".to_string()),
			index_mode,
			scan_interval: None,
			total_size: model.total_byte_size as u64,
			file_count: model.total_file_count as u64,
			directory_count: 0, // Not tracked in DB model yet
			scan_state,
			created_at: model.created_at.into(),
			updated_at: model.updated_at.into(),
			last_scan_at: model.last_scan_at.map(|dt| dt.into()),
			is_available: true,
			ignore_patterns: vec![
				".*".to_string(),
				"*.tmp".to_string(),
				"node_modules".to_string(),
				"__pycache__".to_string(),
				".git".to_string(),
			],
			job_policies,
			logical_class: model
				.logical_class
				.as_deref()
				.and_then(LogicalClass::from_stored),
		}
	}
}

/// Job execution policies for a location
///
/// Controls which automated jobs run on this location and their configuration.
/// This allows per-location customization of thumbnail generation, OCR, speech-to-text, etc.
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct JobPolicies {
	/// An absent override keeps the library defaults.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub indexing: Option<crate::ops::indexing::RuleToggles>,
	/// Thumbnail generation policy
	#[serde(default)]
	pub thumbnail: ThumbnailPolicy,

	/// Thumbstrip generation policy
	#[serde(default)]
	pub thumbstrip: ThumbstripPolicy,

	/// Proxy/sidecar generation policy (video scrubbing)
	#[serde(default)]
	pub proxy: ProxyPolicy,

	/// OCR (text extraction) policy
	#[serde(default)]
	pub ocr: OcrPolicy,

	/// Speech-to-text transcription policy
	#[serde(default)]
	pub speech_to_text: SpeechPolicy,

	/// Object detection policy (future)
	#[serde(default)]
	pub object_detection: ObjectDetectionPolicy,
}

impl JobPolicies {
	pub(crate) fn indexing_rules(json: Option<&str>) -> Option<crate::ops::indexing::RuleToggles> {
		serde_json::from_str::<Self>(json?).ok()?.indexing
	}
}

impl Default for JobPolicies {
	fn default() -> Self {
		Self {
			indexing: None,
			thumbnail: ThumbnailPolicy::default(),
			thumbstrip: ThumbstripPolicy::default(),
			proxy: ProxyPolicy::default(),
			ocr: OcrPolicy::default(),
			speech_to_text: SpeechPolicy::default(),
			object_detection: ObjectDetectionPolicy::default(),
		}
	}
}

/// Thumbnail generation policy
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct ThumbnailPolicy {
	/// Whether to generate thumbnails for this location
	pub enabled: bool,

	/// Specific thumbnail sizes to generate (empty = use defaults)
	pub sizes: Vec<u32>,

	/// JPEG quality (0-100)
	pub quality: u8,

	/// Whether to regenerate existing thumbnails
	pub regenerate: bool,
}

impl Default for ThumbnailPolicy {
	fn default() -> Self {
		Self {
			enabled: true,
			sizes: vec![], // Empty = use defaults from ThumbnailVariants
			quality: 85,
			regenerate: false,
		}
	}
}

impl ThumbnailPolicy {
	/// Convert this policy to a ThumbnailJobConfig for job dispatch
	#[cfg(feature = "ffmpeg")]
	pub fn to_job_config(&self) -> crate::ops::media::thumbnail::ThumbnailJobConfig {
		use crate::ops::media::thumbnail::{ThumbnailJobConfig, ThumbnailVariants};

		let variants = if self.sizes.is_empty() {
			// Use defaults if no specific sizes configured
			ThumbnailVariants::defaults()
		} else {
			// Map configured sizes to variants
			self.sizes
				.iter()
				.filter_map(|&size| ThumbnailVariants::from_size(size))
				.collect()
		};

		ThumbnailJobConfig {
			variants,
			regenerate: self.regenerate,
			batch_size: 50,
			max_concurrent: 4,
			run_in_background: false,
		}
	}
}

/// Thumbstrip generation policy
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct ThumbstripPolicy {
	/// Whether to generate thumbstrips for this location
	pub enabled: bool,

	/// Whether to regenerate existing thumbstrips
	pub regenerate: bool,
}

impl Default for ThumbstripPolicy {
	fn default() -> Self {
		Self {
			enabled: false, // Disabled by default (expensive operation)
			regenerate: false,
		}
	}
}

impl ThumbstripPolicy {
	/// Convert this policy to a ThumbstripJobConfig for job dispatch
	#[cfg(feature = "ffmpeg")]
	pub fn to_job_config(&self) -> crate::ops::media::thumbstrip::ThumbstripJobConfig {
		crate::ops::media::thumbstrip::ThumbstripJobConfig {
			variants: crate::ops::media::thumbstrip::ThumbstripVariants::defaults(),
			regenerate: self.regenerate,
			batch_size: 10,
		}
	}
}

/// Proxy/sidecar generation policy (video scrubbing)
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct ProxyPolicy {
	/// Whether to generate proxy files for this location
	pub enabled: bool,

	/// Whether to regenerate existing proxies
	pub regenerate: bool,
}

impl Default for ProxyPolicy {
	fn default() -> Self {
		Self {
			enabled: false, // Disabled by default (expensive operation)
			regenerate: false,
		}
	}
}

/// OCR (text extraction) policy
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct OcrPolicy {
	/// Whether to run OCR on this location
	pub enabled: bool,

	/// Languages to use for OCR (e.g., ["eng", "spa"])
	pub languages: Vec<String>,

	/// Minimum confidence threshold (0.0 - 1.0)
	pub min_confidence: f32,

	/// Whether to reprocess files that already have text
	pub reprocess: bool,
}

impl Default for OcrPolicy {
	fn default() -> Self {
		Self {
			enabled: false,
			languages: vec!["eng".to_string()],
			min_confidence: 0.6,
			reprocess: false,
		}
	}
}

impl OcrPolicy {
	/// Convert this policy to an OcrJobConfig for job dispatch
	pub fn to_job_config(&self, location_id: Option<Uuid>) -> crate::ops::media::ocr::OcrJobConfig {
		crate::ops::media::ocr::OcrJobConfig {
			location_id,
			entry_uuid: None,
			languages: self.languages.clone(),
			min_confidence: self.min_confidence,
			reprocess: self.reprocess,
		}
	}
}

/// Speech-to-text transcription policy
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct SpeechPolicy {
	/// Whether to run speech-to-text on this location
	pub enabled: bool,

	/// Language for transcription
	pub language: Option<String>,

	/// Model to use (e.g., "base", "small", "medium", "large")
	pub model: String,

	/// Whether to reprocess files that already have transcriptions
	pub reprocess: bool,
}

impl Default for SpeechPolicy {
	fn default() -> Self {
		Self {
			enabled: false,
			language: None, // Auto-detect
			model: "base".to_string(),
			reprocess: false,
		}
	}
}

impl SpeechPolicy {
	/// Convert this policy to a SpeechToTextJobConfig for job dispatch
	#[cfg(feature = "speech-to-text")]
	pub fn to_job_config(
		&self,
		location_id: Option<Uuid>,
	) -> crate::ops::media::speech::SpeechToTextJobConfig {
		crate::ops::media::speech::SpeechToTextJobConfig {
			location_id,
			entry_uuid: None,
			language: self.language.clone(),
			model: self.model.clone(),
			reprocess: self.reprocess,
		}
	}
}

/// Object detection policy (for future AI features)
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct ObjectDetectionPolicy {
	/// Whether to run object detection on this location
	pub enabled: bool,

	/// Minimum confidence threshold (0.0 - 1.0)
	pub min_confidence: f32,

	/// Categories to detect (empty = all)
	pub categories: Vec<String>,

	/// Whether to reprocess files that already have object data
	pub reprocess: bool,
}

impl Default for ObjectDetectionPolicy {
	fn default() -> Self {
		Self {
			enabled: false,
			min_confidence: 0.7,
			categories: vec![],
			reprocess: false,
		}
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::domain::addressing::WingPath;

	#[test]
	fn test_location_creation() {
		let wing_path = WingPath::local("/Users/test/Documents");
		let location = Location::new(
			Uuid::new_v4(),
			"My Documents".to_string(),
			wing_path,
			IndexMode::Deep,
		);

		assert_eq!(location.name, "My Documents");
		assert_eq!(location.index_mode, IndexMode::Deep);
		assert!(location.is_available);
		assert!(!location.is_scanning());
	}

	#[test]
	fn test_ignore_patterns() {
		let wing_path = WingPath::local("/test");
		let location = Location::new(
			Uuid::new_v4(),
			"Test".to_string(),
			wing_path,
			IndexMode::Shallow,
		);

		assert!(location.should_ignore(".hidden_file"));
		assert!(location.should_ignore("file.tmp"));
		assert!(location.should_ignore("/path/to/node_modules/file.js"));
		assert!(!location.should_ignore("normal_file.txt"));
	}

	#[test]
	fn scans_move_through_their_states_and_follow_the_interval() {
		let mut location = Location::new(
			Uuid::new_v4(),
			"Photos".to_string(),
			WingPath::local("/photos"),
			IndexMode::Content,
		);
		// Manual-only locations are never due.
		assert!(!location.needs_scan());
		location.scan_interval = Some(std::time::Duration::from_secs(3600));
		assert!(location.needs_scan());

		location.set_scan_progress(250);
		assert!(location.is_scanning());
		assert_eq!(location.scan_state, ScanState::Scanning { progress: 100 });

		location.complete_scan(12, 3, 4096);
		assert_eq!(location.scan_state, ScanState::Completed);
		assert_eq!(
			(
				location.file_count,
				location.directory_count,
				location.total_size
			),
			(12, 3, 4096)
		);
		assert!(!location.needs_scan(), "scanned a moment ago");
		location.last_scan_at =
			Some(crate::timestamp::Timestamp::now() - ::time::Duration::hours(2));
		assert!(location.needs_scan());
		location.is_available = false;
		assert!(
			!location.needs_scan(),
			"an unavailable location is never due"
		);

		location.fail_scan();
		assert_eq!(location.scan_state, ScanState::Failed);
		assert!(!location.is_scanning());
		assert_eq!(IndexMode::default(), IndexMode::Deep);
		assert_eq!(<Location as Identifiable>::resource_type(), "location");
		assert_eq!(Identifiable::id(&location), location.id);
	}

	#[test]
	fn ignore_patterns_cover_dot_folders_and_suffixes() {
		let mut location = Location::new(
			Uuid::new_v4(),
			"Code".to_string(),
			WingPath::local("/code"),
			IndexMode::Shallow,
		);
		location.ignore_patterns = vec![".git".into(), "*.log".into(), "target".into()];
		assert!(location.should_ignore("/code/.git/HEAD"));
		assert!(!location.should_ignore("/code/.github/workflows"));
		assert!(location.should_ignore("/code/build.log"));
		assert!(location.should_ignore("/code/target/debug"));
		assert!(!location.should_ignore("/code/src/main.rs"));
	}

	#[test]
	fn database_rows_map_their_mode_state_and_policies() {
		let at = crate::timestamp::Timestamp::from_timestamp(1_750_000_000, 0).unwrap();
		let mut row = crate::infra::db::entities::location::Model {
			id: 1,
			uuid: Uuid::from_u128(9),
			device_id: 1,
			volume_id: None,
			entry_id: Some(2),
			name: None,
			index_mode: "shallow".into(),
			scan_state: "scanning".into(),
			last_scan_at: Some(at),
			error_message: None,
			total_file_count: 40,
			total_byte_size: 8192,
			job_policies: Some("not json".into()),
			logical_class: None,
			created_at: at,
			updated_at: at,
		};
		let library = Uuid::from_u128(1);
		let location = Location::from_db_model(&row, library, WingPath::local("/data"));
		assert_eq!(location.id, Uuid::from_u128(9));
		assert_eq!(location.library_id, library);
		assert_eq!(location.name, "Unknown");
		assert_eq!(location.index_mode, IndexMode::Shallow);
		assert_eq!(location.scan_state, ScanState::Scanning { progress: 0 });
		assert_eq!((location.file_count, location.total_size), (40, 8192));
		assert_eq!(location.last_scan_at, Some(at));
		assert!(location.ignore_patterns.contains(&".git".to_string()));

		for (class, expected) in [
			(None, None),
			(Some("hot"), Some(LogicalClass::Hot)),
			(Some("warm"), Some(LogicalClass::Warm)),
			(Some("cold"), Some(LogicalClass::Cold)),
			(Some("frozen"), None),
		] {
			row.logical_class = class.map(String::from);
			assert_eq!(
				Location::from_db_model(&row, library, WingPath::local("/data")).logical_class,
				expected
			);
		}
		for (mode, expected) in [
			("none", IndexMode::None),
			("content", IndexMode::Content),
			("deep", IndexMode::Deep),
			("unknown", IndexMode::Deep),
		] {
			row.index_mode = mode.into();
			assert_eq!(
				Location::from_db_model(&row, library, WingPath::local("/data")).index_mode,
				expected
			);
		}
		for (state, expected) in [
			("pending", ScanState::Idle),
			("idle", ScanState::Idle),
			("completed", ScanState::Completed),
			("error", ScanState::Failed),
			("failed", ScanState::Failed),
			("other", ScanState::Idle),
		] {
			row.scan_state = state.into();
			assert_eq!(
				Location::from_db_model(&row, library, WingPath::local("/data")).scan_state,
				expected
			);
		}
	}
}
