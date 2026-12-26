//! Library configuration types

use serde::{Deserialize, Serialize};
use specta::Type;
use tokio::io::AsyncWriteExt;
use uuid::Uuid;

/// Library configuration stored in library.json
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct LibraryConfig {
	/// Version of the configuration format
	pub version: u32,

	/// Unique identifier for this library
	pub id: Uuid,

	/// Human-readable name
	pub name: String,

	/// Optional description
	pub description: Option<String>,

	/// When the library was created
	pub created_at: crate::timestamp::Timestamp,

	/// When the library was last modified
	pub updated_at: crate::timestamp::Timestamp,

	/// Library-specific settings
	pub settings: LibrarySettings,

	/// Library statistics
	pub statistics: LibraryStatistics,
}

/// Library-specific settings
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct LibrarySettings {
	/// Whether to generate thumbnails for media files
	pub generate_thumbnails: bool,

	/// Thumbnail quality (0-100)
	pub thumbnail_quality: u8,

	/// Whether to enable AI-powered tagging
	pub enable_ai_tagging: bool,

	/// Whether sync is enabled for this library
	pub sync_enabled: bool,

	/// Whether the library is encrypted at rest
	pub encryption_enabled: bool,

	/// Custom thumbnail sizes to generate
	pub thumbnail_sizes: Vec<u32>,

	/// File extensions to ignore during indexing
	pub ignored_extensions: Vec<String>,

	/// TODO: ai slop config pls remove this
	pub max_file_size: Option<u64>,

	/// Whether to automatically track system volumes
	pub auto_track_system_volumes: bool,

	/// Whether to automatically track external volumes when connected
	pub auto_track_external_volumes: bool,

	/// Indexer settings (rule toggles and related)
	#[serde(default)]
	pub indexer: IndexerSettings,

	/// Where the content may go. Empty until the owner chooses: then a protected
	/// library shares nothing and any other library is not restricted.
	#[serde(default)]
	pub sharing: Option<super::sharing::SharingPolicy>,
}

impl LibraryConfig {
	/// Load library configuration from a JSON file
	pub async fn load(path: &std::path::Path) -> Result<Self, super::error::LibraryError> {
		let config_data = tokio::fs::read_to_string(path)
			.await
			.map_err(|e| super::error::LibraryError::IoError(e))?;
		let config: LibraryConfig = serde_json::from_str(&config_data)
			.map_err(|e| super::error::LibraryError::JsonError(e))?;
		Ok(config)
	}

	/// Save library configuration to a JSON file, replacing it atomically.
	///
	/// Several tasks write library.json without coordinating: the statistics
	/// recalculation a finished job spawns, config updates, and the save on
	/// shutdown. Truncating the file in place let two of them interleave and
	/// leave the shorter document with the tail of the longer one appended,
	/// which the next open could not parse and the library stayed closed.
	/// Writing beside the file and renaming over it makes every reader see
	/// one complete document.
	pub async fn save(&self, path: &std::path::Path) -> Result<(), super::error::LibraryError> {
		let json = serde_json::to_string_pretty(self)?;
		let staging = path.with_extension(format!("json.{}.tmp", Uuid::now_v7()));
		// The rename only orders metadata; without syncing the data first a
		// crash can persist the rename while the bytes are still in the page
		// cache, leaving an empty library.json at the final name.
		let written = async {
			let mut file = tokio::fs::File::create(&staging).await?;
			file.write_all(json.as_bytes()).await?;
			// tokio's File reports a failed write at flush, and sync_all
			// swallows that result; without this a short write is renamed in.
			file.flush().await?;
			file.sync_all().await?;
			tokio::fs::rename(&staging, path).await
		}
		.await;
		if let Err(e) = written {
			let _ = tokio::fs::remove_file(&staging).await;
			return Err(e.into());
		}
		if let Some(parent) = path.parent() {
			if let Ok(dir) = tokio::fs::File::open(parent).await {
				let _ = dir.sync_all().await;
			}
		}
		Ok(())
	}
}

impl Default for LibrarySettings {
	fn default() -> Self {
		Self {
			generate_thumbnails: true,
			thumbnail_quality: 85,
			enable_ai_tagging: false,
			sync_enabled: false,
			encryption_enabled: false,
			thumbnail_sizes: vec![128, 256, 512],
			ignored_extensions: vec![
				".tmp".to_string(),
				".temp".to_string(),
				".cache".to_string(),
				".part".to_string(),
			],
			max_file_size: Some(100 * 1024 * 1024 * 1024), // 100GB
			auto_track_system_volumes: true,               // Default to true for user convenience
			auto_track_external_volumes: false,            // Default to false for privacy
			indexer: IndexerSettings::default(),
			sharing: None,
		}
	}
}

/// Indexer settings controlling rule toggles
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct IndexerSettings {
	#[serde(default = "IndexerSettings::default_true")]
	pub no_system_files: bool,
	#[serde(default = "IndexerSettings::default_true")]
	pub no_git: bool,
	#[serde(default = "IndexerSettings::default_true")]
	pub no_dev_dirs: bool,
	#[serde(default)]
	pub no_hidden: bool,
	#[serde(default = "IndexerSettings::default_true")]
	pub gitignore: bool,
	#[serde(default)]
	pub only_images: bool,
}

impl IndexerSettings {
	fn default_true() -> bool {
		true
	}
}

impl Default for IndexerSettings {
	fn default() -> Self {
		Self {
			no_system_files: true,
			no_git: true,
			no_dev_dirs: true,
			no_hidden: false,
			gitignore: true,
			only_images: false,
		}
	}
}

/// Library statistics
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct LibraryStatistics {
	/// Total number of files indexed
	pub total_files: u64,

	/// Total size of all files in bytes
	pub total_size: u64,

	/// Number of locations in this library
	pub location_count: u32,

	/// Number of tags created
	pub tag_count: u32,

	/// Number of devices in this library (v2 field, defaults to 0 for old configs)
	#[serde(default)]
	pub device_count: u32,

	/// Number of unique content identities in this library (v2 field, defaults to 0 for old configs)
	#[serde(default)]
	pub unique_content_count: u64,

	/// Total storage capacity across all volumes in bytes (v2 field, defaults to 0 for old configs)
	#[serde(default)]
	pub total_capacity: u64,

	/// Available storage across all volumes in bytes (v2 field, defaults to 0 for old configs)
	#[serde(default)]
	pub available_capacity: u64,

	/// Number of thumbnails generated
	pub thumbnail_count: u64,

	/// Database file size in bytes
	pub database_size: u64,

	/// Total number of sidecar files (all types: thumbnails, embeddings, etc.)
	#[serde(default)]
	pub sidecar_count: u64,

	/// Total size of all sidecar files in bytes
	#[serde(default)]
	pub sidecar_size: u64,

	/// Files found by the last browse index of each volume. That index stays
	/// out of the library, so these are not part of `total_files`.
	#[serde(default)]
	pub browsed_file_count: u64,

	/// Last time the library was fully indexed
	pub last_indexed: Option<crate::timestamp::Timestamp>,

	/// When these statistics were last updated
	pub updated_at: crate::timestamp::Timestamp,
}

impl Default for LibraryStatistics {
	fn default() -> Self {
		Self {
			total_files: 0,
			total_size: 0,
			location_count: 0,
			tag_count: 0,
			device_count: 0,
			unique_content_count: 0,
			total_capacity: 0,
			available_capacity: 0,
			thumbnail_count: 0,
			database_size: 0,
			sidecar_count: 0,
			sidecar_size: 0,
			browsed_file_count: 0,
			last_indexed: None,
			updated_at: crate::timestamp::Timestamp::now(),
		}
	}
}

/// Thumbnail generation metadata
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ThumbnailMetadata {
	/// Version of the thumbnail format
	pub version: u32,

	/// Quality setting used for generation
	pub quality: u8,

	/// Sizes that were generated
	pub sizes: Vec<u32>,

	/// When this metadata was created
	pub created_at: crate::timestamp::Timestamp,
}

impl Default for ThumbnailMetadata {
	fn default() -> Self {
		Self {
			version: 1,
			quality: 85,
			sizes: vec![128, 256, 512],
			created_at: crate::timestamp::Timestamp::now(),
		}
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	fn config(name: &str) -> LibraryConfig {
		LibraryConfig {
			version: crate::library::LIBRARY_CONFIG_VERSION,
			id: Uuid::nil(),
			name: name.to_string(),
			description: None,
			created_at: crate::timestamp::Timestamp::now(),
			updated_at: crate::timestamp::Timestamp::now(),
			settings: LibrarySettings::default(),
			statistics: LibraryStatistics::default(),
		}
	}

	/// The statistics task, a config update and the shutdown save can all
	/// write library.json at once. Whichever lands last, the file is one
	/// whole document, never a short one with the tail of a long one.
	#[test]
	fn concurrent_saves_leave_a_loadable_config() {
		use std::sync::{Arc, Barrier};

		let dir = tempfile::tempdir().unwrap();
		let path = dir.path().join("library.json");
		let short = config("a");
		let long = config(&"b".repeat(4000));
		for _ in 0..500 {
			let barrier = Arc::new(Barrier::new(2));
			let writers: Vec<_> = [short.clone(), long.clone()]
				.into_iter()
				.map(|config| {
					let (barrier, path) = (barrier.clone(), path.clone());
					std::thread::spawn(move || {
						let runtime = tokio::runtime::Builder::new_current_thread()
							.enable_all()
							.build()
							.unwrap();
						barrier.wait();
						runtime.block_on(config.save(&path))
					})
				})
				.collect();
			for writer in writers {
				writer.join().unwrap().unwrap();
			}
			let loaded: LibraryConfig =
				serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
			assert!(loaded.name == short.name || loaded.name == long.name);
		}
		let leftovers: Vec<_> = std::fs::read_dir(dir.path())
			.unwrap()
			.map(|entry| entry.unwrap().file_name())
			.collect();
		assert_eq!(leftovers, vec![std::ffi::OsString::from("library.json")]);
	}
}
