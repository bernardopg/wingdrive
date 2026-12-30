//! Job output types

use crate::ops::indexing::{metrics::IndexerMetrics, state::IndexerStats};

use super::progress::Progress;
use serde::{Deserialize, Serialize};
use specta::Type;
use std::fmt;

/// Output from a completed job
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
#[serde(tag = "type", content = "data")]
pub enum JobOutput {
	/// Job completed successfully with no specific output
	Success,

	/// File copy job output
	///
	/// A copy job that finishes with failures or skipped items still completes,
	/// so callers must read the counts to tell a partial copy from a full one.
	/// The extra fields default to zero so job history stored by older builds
	/// still deserializes.
	FileCopy {
		copied_count: usize,
		#[serde(default)]
		failed_count: usize,
		#[serde(default)]
		skipped_count: usize,
		total_bytes: u64,
		/// First failure messages, capped to keep job history small.
		#[serde(default)]
		errors: Vec<String>,
	},

	/// Indexer job output
	Indexed {
		stats: IndexerStats,
		metrics: IndexerMetrics,
	},

	/// Thumbnail generation output
	ThumbnailsGenerated {
		generated_count: usize,
		failed_count: usize,
	},

	/// Thumbnail generation output (detailed)
	ThumbnailGeneration {
		generated_count: u64,
		skipped_count: u64,
		error_count: u64,
		total_size_bytes: u64,
		/// Files that were gone, or of which this device could read no copy
		#[serde(default)]
		missing_count: u64,
	},

	/// File move/rename operation output
	FileMove {
		moved_count: usize,
		failed_count: usize,
		#[serde(default)]
		skipped_count: usize,
		total_bytes: u64,
		/// First failure messages, capped to keep job history small.
		#[serde(default)]
		errors: Vec<String>,
	},

	/// File delete operation output
	FileDelete {
		deleted_count: usize,
		failed_count: usize,
		total_bytes: u64,
	},

	/// Undo of an earlier copy, move, rename or trash job
	FileUndo {
		undone_count: usize,
		skipped_count: usize,
		/// Why each skipped item was left alone, capped to keep history small.
		#[serde(default)]
		skipped: Vec<String>,
	},

	/// Duplicate detection output
	DuplicateDetection {
		duplicate_groups: usize,
		total_duplicates: usize,
		potential_savings: u64,
		/// Files with identical bytes, one entry per set
		#[serde(default)]
		groups: Vec<DuplicateSet>,
	},

	/// File validation output
	FileValidation {
		validated_count: usize,
		issues_found: usize,
		total_bytes_validated: u64,
	},

	/// OCR text extraction output
	OcrExtraction {
		total_processed: usize,
		success_count: usize,
		error_count: usize,
	},

	/// Speech-to-text transcription output
	SpeechToText {
		total_processed: usize,
		success_count: usize,
		error_count: usize,
		/// Files that were gone, or of which this device could read no copy
		#[serde(default)]
		missing_count: usize,
	},

	/// Gaussian splat generation output
	GaussianSplat {
		total_processed: usize,
		success_count: usize,
		error_count: usize,
		/// Files that were gone, or of which this device could read no copy
		#[serde(default)]
		missing_count: usize,
	},

	/// Generic output with custom data
	#[specta(skip)]
	Custom(serde_json::Value),
}

impl JobOutput {
	/// Create a custom output
	pub fn custom<T: Serialize>(data: T) -> Self {
		Self::Custom(serde_json::to_value(data).unwrap_or(serde_json::Value::Null))
	}

	/// Get indexed output if this is an indexed job
	pub fn as_indexed(&self) -> Option<IndexedOutput> {
		match self {
			Self::Indexed { stats, metrics } => Some(IndexedOutput {
				total_files: stats.files,
				total_dirs: stats.dirs,
				total_bytes: stats.bytes,
			}),
			_ => None,
		}
	}

	/// Convert output to a progress representation (for final progress)
	pub fn as_progress(&self) -> Option<Progress> {
		match self {
			Self::Success => Some(Progress::percentage(1.0)),
			Self::FileCopy {
				copied_count,
				total_bytes,
				..
			} => Some(Progress::generic(
				crate::infra::job::generic_progress::GenericProgress::new(
					1.0,
					"Completed",
					format!("Copied {} files", copied_count),
				)
				.with_bytes(*total_bytes, *total_bytes),
			)),
			Self::Indexed { stats, metrics } => Some(Progress::generic(
				crate::infra::job::generic_progress::GenericProgress::new(
					1.0,
					"Completed",
					format!("Indexed {} files, {} directories", stats.files, stats.dirs),
				)
				.with_bytes(stats.bytes, stats.bytes),
			)),
			Self::ThumbnailGeneration {
				generated_count, ..
			} => Some(Progress::generic(
				crate::infra::job::generic_progress::GenericProgress::new(
					1.0,
					"Completed",
					format!("Generated {} thumbnails", generated_count),
				),
			)),
			Self::FileMove { moved_count, .. } => Some(Progress::percentage(1.0)),
			Self::FileDelete { deleted_count, .. } => Some(Progress::percentage(1.0)),
			Self::DuplicateDetection {
				duplicate_groups, ..
			} => Some(Progress::percentage(1.0)),
			Self::FileValidation {
				validated_count, ..
			} => Some(Progress::percentage(1.0)),
			_ => Some(Progress::percentage(1.0)),
		}
	}
}

/// Files that share the same bytes, verified by a full-content hash.
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct DuplicateSet {
	/// Size of each copy in bytes
	pub size: u64,
	pub paths: Vec<crate::domain::addressing::WingPath>,
}

/// Typed output for indexed jobs
#[derive(Debug, Clone)]
pub struct IndexedOutput {
	pub total_files: u64,
	pub total_dirs: u64,
	pub total_bytes: u64,
}

impl Default for JobOutput {
	fn default() -> Self {
		Self::Success
	}
}

impl fmt::Display for JobOutput {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		match self {
			Self::Success => write!(f, "Success"),
			Self::FileCopy {
				copied_count,
				failed_count,
				skipped_count,
				total_bytes,
				..
			} => {
				write!(
					f,
					"Copied {} files ({} failed, {} skipped, {} bytes)",
					copied_count, failed_count, skipped_count, total_bytes
				)
			}
			Self::Indexed { stats, metrics } => {
				write!(
					f,
					"Indexed {} files, {} directories ({} bytes)",
					stats.files, stats.dirs, stats.bytes
				)
			}
			Self::ThumbnailsGenerated {
				generated_count,
				failed_count,
			} => {
				write!(
					f,
					"Generated {} thumbnails ({} failed)",
					generated_count, failed_count
				)
			}
			Self::ThumbnailGeneration {
				generated_count,
				skipped_count,
				error_count,
				missing_count,
				total_size_bytes,
			} => {
				write!(
					f,
					"Generated {} thumbnails ({} skipped, {} errors{}, {} bytes)",
					generated_count,
					skipped_count,
					error_count,
					without_a_copy(*missing_count),
					total_size_bytes
				)
			}
			Self::FileMove {
				moved_count,
				failed_count,
				skipped_count,
				total_bytes,
				..
			} => {
				write!(
					f,
					"Moved {} files ({} failed, {} skipped, {} bytes)",
					moved_count, failed_count, skipped_count, total_bytes
				)
			}
			Self::FileDelete {
				deleted_count,
				failed_count,
				total_bytes,
			} => {
				write!(
					f,
					"Deleted {} files ({} failed, {} bytes)",
					deleted_count, failed_count, total_bytes
				)
			}
			Self::FileUndo {
				undone_count,
				skipped_count,
				..
			} => {
				write!(
					f,
					"Undid {} items ({} skipped)",
					undone_count, skipped_count
				)
			}
			Self::DuplicateDetection {
				duplicate_groups,
				total_duplicates,
				potential_savings,
				..
			} => {
				write!(
					f,
					"Found {} duplicate groups ({} duplicates, {} bytes savings)",
					duplicate_groups, total_duplicates, potential_savings
				)
			}
			Self::FileValidation {
				validated_count,
				issues_found,
				total_bytes_validated,
			} => {
				write!(
					f,
					"Validated {} files ({} issues, {} bytes)",
					validated_count, issues_found, total_bytes_validated
				)
			}
			Self::OcrExtraction {
				total_processed,
				success_count,
				error_count,
			} => {
				write!(
					f,
					"OCR: {} processed ({} success, {} errors)",
					total_processed, success_count, error_count
				)
			}
			Self::SpeechToText {
				total_processed,
				success_count,
				error_count,
				missing_count,
			} => {
				write!(
					f,
					"Speech-to-text: {} processed ({} success, {} errors{})",
					total_processed,
					success_count,
					error_count,
					without_a_copy(*missing_count as u64)
				)
			}
			Self::GaussianSplat {
				total_processed,
				success_count,
				error_count,
				missing_count,
			} => {
				write!(
					f,
					"Gaussian splat: {} processed ({} success, {} errors{})",
					total_processed,
					success_count,
					error_count,
					without_a_copy(*missing_count as u64)
				)
			}
			Self::Custom(_) => write!(f, "Custom output"),
		}
	}
}

/// The part of a summary about files that a job had to leave out. Empty when there were none.
fn without_a_copy(count: u64) -> String {
	match count {
		0 => String::new(),
		count => format!(", {count} without a readable copy"),
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn file_copy_output_from_older_builds_still_deserializes() {
		let stored = r#"{"type":"FileCopy","data":{"copied_count":2,"total_bytes":10}}"#;
		let output: JobOutput = serde_json::from_str(stored).unwrap();
		match output {
			JobOutput::FileCopy {
				copied_count,
				failed_count,
				skipped_count,
				errors,
				..
			} => {
				assert_eq!(copied_count, 2);
				assert_eq!(failed_count, 0);
				assert_eq!(skipped_count, 0);
				assert!(errors.is_empty());
			}
			other => panic!("unexpected output {other:?}"),
		}
	}

	#[test]
	fn file_move_output_from_older_builds_still_deserializes() {
		let stored =
			r#"{"type":"FileMove","data":{"moved_count":1,"failed_count":1,"total_bytes":3}}"#;
		let output: JobOutput = serde_json::from_str(stored).unwrap();
		assert!(matches!(
			output,
			JobOutput::FileMove {
				moved_count: 1,
				failed_count: 1,
				skipped_count: 0,
				..
			}
		));
	}

	#[test]
	fn every_output_has_a_summary_and_a_final_progress() {
		let cases = [
			(r#"{"type":"Success"}"#, "Success"),
			(
				r#"{"type":"FileCopy","data":{"copied_count":2,"failed_count":1,"skipped_count":3,"total_bytes":10}}"#,
				"Copied 2 files (1 failed, 3 skipped, 10 bytes)",
			),
			(
				r#"{"type":"ThumbnailsGenerated","data":{"generated_count":4,"failed_count":1}}"#,
				"Generated 4 thumbnails (1 failed)",
			),
			(
				r#"{"type":"ThumbnailGeneration","data":{"generated_count":5,"skipped_count":1,"error_count":0,"total_size_bytes":900}}"#,
				"Generated 5 thumbnails (1 skipped, 0 errors, 900 bytes)",
			),
			(
				r#"{"type":"ThumbnailGeneration","data":{"generated_count":5,"skipped_count":1,"error_count":0,"missing_count":2,"total_size_bytes":900}}"#,
				"Generated 5 thumbnails (1 skipped, 0 errors, 2 without a readable copy, 900 bytes)",
			),
			(
				r#"{"type":"FileMove","data":{"moved_count":1,"failed_count":0,"total_bytes":7}}"#,
				"Moved 1 files (0 failed, 0 skipped, 7 bytes)",
			),
			(
				r#"{"type":"FileDelete","data":{"deleted_count":3,"failed_count":1,"total_bytes":30}}"#,
				"Deleted 3 files (1 failed, 30 bytes)",
			),
			(
				r#"{"type":"FileUndo","data":{"undone_count":2,"skipped_count":1}}"#,
				"Undid 2 items (1 skipped)",
			),
			(
				r#"{"type":"DuplicateDetection","data":{"duplicate_groups":2,"total_duplicates":5,"potential_savings":100}}"#,
				"Found 2 duplicate groups (5 duplicates, 100 bytes savings)",
			),
			(
				r#"{"type":"FileValidation","data":{"validated_count":9,"issues_found":1,"total_bytes_validated":99}}"#,
				"Validated 9 files (1 issues, 99 bytes)",
			),
			(
				r#"{"type":"OcrExtraction","data":{"total_processed":3,"success_count":2,"error_count":1}}"#,
				"OCR: 3 processed (2 success, 1 errors)",
			),
			(
				r#"{"type":"SpeechToText","data":{"total_processed":1,"success_count":1,"error_count":0}}"#,
				"Speech-to-text: 1 processed (1 success, 0 errors)",
			),
			(
				r#"{"type":"GaussianSplat","data":{"total_processed":2,"success_count":0,"error_count":2}}"#,
				"Gaussian splat: 2 processed (0 success, 2 errors)",
			),
			(
				r#"{"type":"GaussianSplat","data":{"total_processed":2,"success_count":1,"error_count":0,"missing_count":1}}"#,
				"Gaussian splat: 2 processed (1 success, 0 errors, 1 without a readable copy)",
			),
		];
		for (json, summary) in cases {
			let output: JobOutput = serde_json::from_str(json).unwrap();
			assert_eq!(output.to_string(), summary);
			assert!(output.as_indexed().is_none());
			let progress = output.as_progress().unwrap();
			assert_eq!(progress.as_percentage(), Some(1.0), "{summary}");
		}

		let copy: JobOutput = serde_json::from_str(cases[1].0).unwrap();
		assert_eq!(
			copy.as_progress().unwrap().to_string(),
			"Copied 2 files - 100.0%"
		);
		let thumbs: JobOutput = serde_json::from_str(cases[3].0).unwrap();
		assert_eq!(
			thumbs.as_progress().unwrap().to_string(),
			"Generated 5 thumbnails - 100.0%"
		);

		let custom = JobOutput::custom(serde_json::json!({"rows": 3}));
		assert_eq!(custom.to_string(), "Custom output");
		assert!(matches!(JobOutput::default(), JobOutput::Success));
	}
}
