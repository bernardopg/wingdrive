//! # Job Log Files
//!
//! `FileJobLogger` writes one plain-text log file per job, next to the job database, so a
//! user can read what a job did after the daemon log has rotated. The executor opens it
//! when job logging is enabled in `JobLoggingConfig`, and `JobContext::log` and friends
//! write through it.

use super::types::JobId;
use crate::config::JobLoggingConfig;
use std::{
	fs::{File, OpenOptions},
	io::Write,
	path::PathBuf,
	sync::{Arc, Mutex},
};

/// Appends timestamped lines to a job's log file.
pub struct FileJobLogger {
	job_id: JobId,
	file: Arc<Mutex<File>>,
	config: JobLoggingConfig,
}

impl FileJobLogger {
	/// Opens the log file for appending, creating it and its folder if needed.
	///
	/// Appending keeps the lines of earlier runs, so a resumed job's file shows the
	/// whole history of the job.
	pub fn new(
		job_id: JobId,
		log_path: PathBuf,
		config: JobLoggingConfig,
	) -> std::io::Result<Self> {
		if let Some(parent) = log_path.parent() {
			std::fs::create_dir_all(parent)?;
		}

		let file = OpenOptions::new()
			.create(true)
			.append(true)
			.open(&log_path)?;

		Ok(Self {
			job_id,
			file: Arc::new(Mutex::new(file)),
			config,
		})
	}

	/// Writes one line, skipping `DEBUG` lines unless the config includes them.
	pub fn log(&self, level: &str, message: &str) -> std::io::Result<()> {
		if level == "DEBUG" && !self.config.include_debug {
			return Ok(());
		}

		let formatted = format!(
			"[{}] {} {}: {}",
			jiff::ZonedDateTime::now().strftime("%Y-%m-%d %H:%M:%S%.3f"),
			level,
			self.job_id,
			message
		);

		let mut file = self.file.lock().unwrap();
		writeln!(file, "{}", formatted)?;
		file.flush()
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	fn config(include_debug: bool) -> JobLoggingConfig {
		JobLoggingConfig {
			include_debug,
			..JobLoggingConfig::default()
		}
	}

	#[test]
	fn writes_lines_and_skips_debug_unless_enabled() {
		let dir = tempfile::tempdir().unwrap();
		let path = dir.path().join("nested").join("job.log");
		let job_id = JobId::new();

		let logger = FileJobLogger::new(job_id, path.clone(), config(false)).unwrap();
		logger.log("INFO", "started").unwrap();
		logger.log("DEBUG", "hidden detail").unwrap();
		logger.log("ERROR", "went wrong").unwrap();

		let text = std::fs::read_to_string(&path).unwrap();
		let lines: Vec<&str> = text.lines().collect();
		assert_eq!(lines.len(), 2);
		assert!(lines[0].contains(&format!("INFO {job_id}: started")));
		assert!(lines[1].contains("ERROR") && lines[1].ends_with("went wrong"));
		assert!(!text.contains("hidden detail"));
	}

	#[test]
	fn reopening_appends_to_the_same_file() {
		let dir = tempfile::tempdir().unwrap();
		let path = dir.path().join("job.log");
		let job_id = JobId::new();

		FileJobLogger::new(job_id, path.clone(), config(true))
			.unwrap()
			.log("DEBUG", "first run")
			.unwrap();
		FileJobLogger::new(job_id, path.clone(), config(true))
			.unwrap()
			.log("INFO", "resumed run")
			.unwrap();

		let text = std::fs::read_to_string(&path).unwrap();
		assert!(text.contains("first run"));
		assert!(text.contains("resumed run"));
		assert_eq!(text.lines().count(), 2);
	}

	#[test]
	fn fails_when_the_folder_cannot_be_created() {
		let dir = tempfile::tempdir().unwrap();
		let blocker = dir.path().join("file");
		std::fs::write(&blocker, "not a folder").unwrap();
		assert!(FileJobLogger::new(JobId::new(), blocker.join("job.log"), config(false)).is_err());
	}
}
