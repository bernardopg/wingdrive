//! Database query support for copy operations
//!
//! Provides instant size and file count estimates by querying
//! WingDrive's indexed data, enabling immediate progress feedback.

use crate::{domain::addressing::WingPath, ops::indexing::PathResolver};
use anyhow::Result;
use sea_orm::DatabaseConnection;
use uuid::Uuid;

/// Database query engine for copy preparation
pub struct CopyDatabaseQuery {
	db: DatabaseConnection,
	this_device: Uuid,
}

impl CopyDatabaseQuery {
	/// `this_device` is the `Library::this_device` of the library.
	pub fn new(db: DatabaseConnection, this_device: Uuid) -> Self {
		Self { db, this_device }
	}

	/// Get instant estimates for multiple source paths
	pub async fn get_estimates_for_paths(&self, sources: &[WingPath]) -> Result<PathEstimates> {
		let mut total_files = 0u64;
		let mut total_bytes = 0u64;
		let mut indexed_paths = 0u64;

		for source in sources {
			// Use canonical PathResolver for all path types
			match PathResolver::resolve_to_entry(&self.db, self.this_device, source).await {
				Ok(Some(entry)) => {
					let (file_count, total_size) = match entry.kind {
						0 => (1u64, entry.size as u64),                              // File
						1 => (entry.file_count as u64, entry.aggregate_size as u64), // Directory
						_ => (0, 0),
					};
					total_files += file_count;
					total_bytes += total_size;
					indexed_paths += 1;
				}
				Ok(None) | Err(_) => {
					// Entry not found or query failed - will calculate from filesystem later
					continue;
				}
			}
		}

		Ok(PathEstimates {
			file_count: total_files,
			total_size: total_bytes,
			indexed_paths,
			total_paths: sources.len() as u64,
		})
	}
}

/// Aggregate estimates for multiple paths
#[derive(Debug, Clone)]
pub struct PathEstimates {
	pub file_count: u64,
	pub total_size: u64,
	pub indexed_paths: u64,
	pub total_paths: u64,
}

impl PathEstimates {
	/// Check if we have complete information from the database
	pub fn is_complete(&self) -> bool {
		self.indexed_paths == self.total_paths
	}

	/// Get a confidence score (0.0 to 1.0) for the estimates
	pub fn confidence(&self) -> f32 {
		if self.total_paths == 0 {
			0.0
		} else {
			self.indexed_paths as f32 / self.total_paths as f32
		}
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn test_path_estimates() {
		let estimates = PathEstimates {
			file_count: 100,
			total_size: 1024 * 1024 * 100, // 100MB
			indexed_paths: 3,
			total_paths: 4,
		};

		assert!(!estimates.is_complete());
		assert_eq!(estimates.confidence(), 0.75);
	}
}
