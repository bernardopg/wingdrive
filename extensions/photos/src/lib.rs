//! Photos Extension for WingDrive
//!
//! Mirrors Apple Photos and Google Photos capabilities:
//! - Automatic face detection and clustering
//! - Place identification from GPS/EXIF
//! - Moment generation (time + location clustering)
//! - Smart search with scene understanding
//! - Memories and featured photos
//! - Albums and shared albums
//!
//! This demonstrates the full VDFS SDK specification.

/// Preserve the timestamp representation inside optional fields and date ranges.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, serde::Deserialize)]
#[serde(transparent)]
pub struct PhotoTimestamp(#[serde(with = "wing_time::timestamp")] pub time::OffsetDateTime);

mod actions;
mod agent;
mod config;
mod jobs;
mod models;
mod queries;
mod tasks;
mod utils;

pub use actions::*;
pub use config::*;
pub use models::*;
pub use queries::*;

use wingdrive_sdk::extension;

#[extension(
	id = "com.wingdrive.photos",
    name = "Photos",
    version = "1.0.0",
    description = "Advanced photo management with faces, places, and intelligent organization",
    min_core_version = "2.0.0",
    required_features = ["exif_extraction", "ai_models"],
    permissions = [
        Permission::ReadEntries,
        Permission::ReadSidecars(kinds = vec!["exif", "thumbnail"]),
        Permission::WriteSidecars(kinds = vec!["faces", "places", "scene"]),
        Permission::WriteTags,
        Permission::WriteCustomFields(namespace = "photos"),
        Permission::UseModel(category = "face_detection", preference = ModelPreference::LocalOnly),
        Permission::UseModel(category = "scene_classification", preference = ModelPreference::LocalOnly),
        Permission::DispatchJobs,
    ]
)]
pub struct Photos {
	config: PhotosConfig,
}

#[test]
fn photo_ranges_keep_utc_precision_across_midnight() {
	let values: (PhotoTimestamp, PhotoTimestamp) = serde_json::from_str(
		r#"["2024-03-01T00:15:00.120+01:00","2024-03-01T00:00:00Z"]"#,
	).unwrap();
	assert_eq!(values.0.0.month().to_string(), "February");
	assert_eq!(serde_json::to_string(&values).unwrap(),
		r#"["2024-02-29T23:15:00.120Z","2024-03-01T00:00:00Z"]"#);
}
