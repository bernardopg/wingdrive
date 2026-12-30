//! # Job Log Files
//!
//! `FileJobLogger` writes one plain-text log file per job, next to the job database, so a
//! user can read what a job did after the daemon log has rotated. The executor opens it
//! when job logging is enabled in `JobLoggingConfig`, and `JobContext::log` and friends
//! write through it.
//!
//! A job can run for days, so the file has a limit. When the next line would pass it, the
//! middle of the file is cut out: the first quarter of the limit says how the job began, the
//! newest quarter what it does now, and a line between them how many lines are missing. The
//! other half is room for the lines until the next cut, so each byte is copied about once.
//!
//! A cut needs room on the disk for a moment. When it fails, the job is not told: its lines are
//! dropped and counted, and the next cut is tried a minute later. A full disk is when a job
//! logs most errors, and a try for each of them would read the whole file every time.

use super::types::JobId;
use crate::config::JobLoggingConfig;
use std::{
	fs::{File, OpenOptions},
	io::{BufRead, BufReader, Read, Seek, SeekFrom, Write},
	path::{Path, PathBuf},
	sync::Mutex,
	time::{Duration, Instant},
};

use tracing::warn;

/// A lower limit would not hold two lines about cuts next to the three quarters of a cut file
/// and its next line.
const SMALLEST_LIMIT: u64 = 2048;
/// How long lines are dropped after a cut that failed.
const RETRY_CUT_AFTER: Duration = Duration::from_secs(60);

/// Appends timestamped lines to a job's log file and keeps the file below its limit.
pub struct FileJobLogger {
	job_id: JobId,
	path: PathBuf,
	/// `None` when there is no limit.
	limit: Option<u64>,
	include_debug: bool,
	file: Mutex<LogFile>,
}

struct LogFile {
	/// `None` only while the file is being replaced, and after that failed.
	file: Option<File>,
	size: u64,
	/// Set while the file cannot be cut.
	blocked: Option<Blocked>,
}

struct Blocked {
	until: Instant,
	dropped: u64,
}

impl LogFile {
	#[cfg(all(test, unix))]
	fn try_again_now(&mut self) {
		self.blocked.as_mut().unwrap().until = Instant::now();
	}

	fn open(path: &Path) -> std::io::Result<Self> {
		let file = OpenOptions::new().create(true).append(true).open(path)?;
		let size = file.metadata()?.len();
		Ok(Self {
			file: Some(file),
			size,
			blocked: None,
		})
	}
}

impl FileJobLogger {
	/// Opens the log file for appending, creating it and its folder if needed.
	///
	/// Appending keeps the lines of earlier runs, so a resumed job's file shows the
	/// whole history of the job. `max_file_size` is the limit in bytes. 0 means none, and
	/// anything below 2 KiB means 2 KiB.
	pub fn new(
		job_id: JobId,
		log_path: PathBuf,
		config: JobLoggingConfig,
	) -> std::io::Result<Self> {
		if let Some(parent) = log_path.parent() {
			std::fs::create_dir_all(parent)?;
		}
		Ok(Self {
			job_id,
			file: Mutex::new(LogFile::open(&log_path)?),
			path: log_path,
			limit: (config.max_file_size > 0).then(|| config.max_file_size.max(SMALLEST_LIMIT)),
			include_debug: config.include_debug,
		})
	}

	/// Writes one line, skipping `DEBUG` lines unless the config includes them.
	///
	/// The file is never longer than its limit, also not for a moment. A line that alone needs
	/// more than a quarter of it is shortened.
	pub fn log(&self, level: &str, message: &str) -> std::io::Result<()> {
		if level == "DEBUG" && !self.include_debug {
			return Ok(());
		}

		let mut line = format!("{} {level} {}: {message}", timestamp(), self.job_id);
		if let Some(limit) = self.limit {
			shorten(&mut line, (limit / 4) as usize - 1);
		}
		line.push('\n');

		let mut log = self.file.lock().unwrap_or_else(|e| e.into_inner());
		if let Some(limit) = self.limit {
			let is_full = log.blocked.is_some() || log.size + line.len() as u64 > limit;
			if is_full && !self.make_room(&mut log, limit) {
				return Ok(());
			}
		}
		if log.file.is_none() {
			*log = LogFile::open(&self.path)?;
		}
		let Some(file) = &mut log.file else {
			return Ok(());
		};
		let written = file.write_all(line.as_bytes());
		log.size = match &written {
			Ok(()) => log.size + line.len() as u64,
			// A part of the line can be in the file.
			Err(_) => file.metadata()?.len(),
		};
		written
	}

	/// Cuts the file, unless that failed a moment ago. When it returns `false`, the next line
	/// must not be written and is counted.
	fn make_room(&self, log: &mut LogFile, limit: u64) -> bool {
		if let Some(blocked) = &mut log.blocked {
			if Instant::now() < blocked.until {
				blocked.dropped += 1;
				return false;
			}
		}
		let dropped = log.blocked.as_ref().map_or(0, |blocked| blocked.dropped);
		let Err(error) = self.cut(log, limit, dropped) else {
			return true;
		};
		if log.blocked.is_none() {
			warn!(job = %self.job_id, "A job log reached its limit and cannot be cut. Its next lines are dropped: {error}");
		}
		log.blocked = Some(Blocked {
			until: Instant::now() + RETRY_CUT_AFTER,
			dropped: dropped + 1,
		});
		false
	}

	/// Takes the middle out of the file.
	///
	/// The new file is written next to the old one and takes its place in one step, so a
	/// daemon that stops here leaves one of them whole. `dropped` lines followed the last one of
	/// the file and are not in it.
	fn cut(&self, log: &mut LogFile, limit: u64, dropped: u64) -> std::io::Result<()> {
		let part = limit / 4;
		let mut old = BufReader::new(File::open(&self.path)?);
		let size = old.get_ref().metadata()?.len();
		let folder = self.path.parent().unwrap_or(Path::new("."));
		// Named like a log, so that one that a crash leaves here is removed with the old logs.
		let mut new = tempfile::Builder::new()
			.prefix("cut-")
			.suffix(".log")
			.tempfile_in(folder)?;
		new.as_file()
			.set_permissions(old.get_ref().metadata()?.permissions())?;

		let mut position = 0;
		let mut removed = 0;
		let mut line = Vec::new();
		let next = |old: &mut BufReader<File>, line: &mut Vec<u8>| {
			line.clear();
			old.read_until(b'\n', line).map(|length| length as u64)
		};
		// The beginning, up to an earlier cut.
		loop {
			let length = next(&mut old, &mut line)?;
			if length == 0 {
				break;
			}
			position += length;
			if let Some(earlier) = lines_cut_before(&line) {
				removed = earlier;
				break;
			}
			if position > part {
				removed = 1;
				break;
			}
			new.write_all(&line)?;
		}
		// The middle, up to the first whole line of the newest part.
		while position < size.saturating_sub(part) {
			let length = next(&mut old, &mut line)?;
			if length == 0 {
				break;
			}
			position += length;
			removed += lines_cut_before(&line).unwrap_or(1);
		}
		let gap = |lines: u64| {
			let (now, job) = (timestamp(), self.job_id);
			format!("{now} {CUT} {job}: {lines} {CUT_REASON} {limit} bytes\n")
		};
		new.write_all(gap(removed).as_bytes())?;
		old.seek(SeekFrom::Start(position))?;
		std::io::copy(&mut old.take(size - position), &mut new)?;
		if dropped > 0 {
			new.write_all(gap(dropped).as_bytes())?;
		}
		new.flush()?;

		// Windows does not replace a file that this process has open.
		log.file = None;
		if let Err(e) = new.persist(&self.path) {
			// Someone else has it open. Its content can still be replaced.
			std::fs::copy(e.file.path(), &self.path)?;
		}
		*log = LogFile::open(&self.path)?;
		Ok(())
	}
}

const CUT: &str = "CUT";
const CUT_REASON: &str = "lines are missing here, because the log reached its limit of";

fn timestamp() -> impl std::fmt::Display {
	jiff::ZonedDateTime::now()
		.strftime("[%Y-%m-%d %H:%M:%S%.3f]")
		.to_string()
}

/// How many lines a line that stands for a cut replaced. `None` for a line of the job.
fn lines_cut_before(line: &[u8]) -> Option<u64> {
	let line = std::str::from_utf8(line).ok()?;
	let (_, line) = line.split_once("] ")?;
	let (_, line) = line.strip_prefix(CUT)?.split_once(": ")?;
	let (count, reason) = line.split_once(' ')?;
	reason.starts_with(CUT_REASON).then(|| count.parse().ok())?
}

/// Shortens a line to `length` bytes and says so.
fn shorten(line: &mut String, length: usize) {
	if line.len() <= length {
		return;
	}
	let note = format!(" [{} bytes in full]", line.len());
	let mut end = length.saturating_sub(note.len());
	while !line.is_char_boundary(end) {
		end -= 1;
	}
	line.truncate(end);
	line.push_str(&note);
}

#[cfg(test)]
mod tests {
	use std::sync::Arc;

	use super::*;

	fn config(include_debug: bool) -> JobLoggingConfig {
		JobLoggingConfig {
			include_debug,
			..JobLoggingConfig::default()
		}
	}

	fn limited(max_file_size: u64) -> JobLoggingConfig {
		JobLoggingConfig {
			max_file_size,
			..JobLoggingConfig::default()
		}
	}

	/// What a job logged, where a number stands for `line <number>`, and how many lines
	/// each cut took out.
	#[derive(Debug, PartialEq)]
	enum Entry {
		Line(u64),
		Cut(u64),
	}

	fn entries(path: &Path) -> Vec<Entry> {
		let text = std::fs::read_to_string(path).unwrap();
		assert!(text.ends_with('\n'), "the last line is not whole");
		text.lines()
			.map(|line| match lines_cut_before(line.as_bytes()) {
				Some(count) => Entry::Cut(count),
				None => Entry::Line(
					line.rsplit_once("line ")
						.and_then(|(_, number)| number.trim_end_matches('.').parse().ok())
						.unwrap_or_else(|| panic!("not a whole line: {line:?}")),
				),
			})
			.collect()
	}

	/// The lines from the first one to the last, with one gap that is counted.
	fn assert_complete(entries: &[Entry], written: u64) {
		let cut = entries
			.iter()
			.position(|entry| matches!(entry, Entry::Cut(_)))
			.expect("the file was cut");
		let Entry::Cut(removed) = entries[cut] else {
			unreachable!()
		};
		let newest = &entries[cut + 1..];
		assert!(cut > 0 && !newest.is_empty(), "{entries:?}");
		let expected: Vec<_> = (0..cut as u64)
			.map(Entry::Line)
			.chain([Entry::Cut(removed)])
			.chain((cut as u64 + removed..written).map(Entry::Line))
			.collect();
		assert_eq!(entries, expected);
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

	/// Checked after every line, over many cuts and several runs of the job, one of them
	/// with another limit.
	#[test]
	fn keeps_the_beginning_the_newest_lines_and_the_count_of_the_others() {
		let dir = tempfile::tempdir().unwrap();
		let path = dir.path().join("job.log");
		let mut written = 0;
		for limit in [4096, 4096, 3000, 8192, SMALLEST_LIMIT] {
			let logger = FileJobLogger::new(JobId::new(), path.clone(), limited(limit)).unwrap();
			for _ in 0..700 {
				// Lines of different lengths, so that cuts fall everywhere.
				let dots = ".".repeat(written as usize % 41);
				logger
					.log("INFO", &format!("line {written}{dots}"))
					.unwrap();
				written += 1;
				let size = std::fs::metadata(&path).unwrap().len();
				assert!(size <= limit, "{size} bytes with a limit of {limit}");
				let entries = entries(&path);
				assert_eq!(entries.last(), Some(&Entry::Line(written - 1)));
				if written > 700 {
					assert_complete(&entries, written);
				}
			}
		}
		let left: Vec<_> = std::fs::read_dir(dir.path()).unwrap().collect();
		assert_eq!(left.len(), 1, "a cut left something behind: {left:?}");
	}

	#[test]
	fn loses_no_line_when_many_threads_log_during_the_cuts() {
		const THREADS: u64 = 8;
		const LINES: u64 = 500;
		let dir = tempfile::tempdir().unwrap();
		let path = dir.path().join("job.log");
		let logger =
			Arc::new(FileJobLogger::new(JobId::new(), path.clone(), limited(8192)).unwrap());
		let threads: Vec<_> = (0..THREADS)
			.map(|_| {
				let logger = Arc::clone(&logger);
				std::thread::spawn(move || {
					for number in 0..LINES {
						logger.log("INFO", &format!("line {number}")).unwrap();
					}
				})
			})
			.collect();
		for thread in threads {
			thread.join().unwrap();
		}
		let total: u64 = entries(&path)
			.iter()
			.map(|entry| match entry {
				Entry::Line(_) => 1,
				Entry::Cut(removed) => *removed,
			})
			.sum();
		assert_eq!(total, THREADS * LINES);
	}

	/// A full disk is when jobs log most errors, and each try to cut copies a part of the file.
	///
	/// Not on Windows, which moves no folder that has an open file in it.
	#[cfg(unix)]
	#[test]
	fn a_failed_cut_is_not_tried_again_for_every_line() {
		const LIMIT: u64 = 4096;
		let dir = tempfile::tempdir().unwrap();
		let (folder, away) = (dir.path().join("logs"), dir.path().join("away"));
		let path = folder.join("job.log");
		let logger = FileJobLogger::new(JobId::new(), path.clone(), limited(LIMIT)).unwrap();
		let mut written = 0;
		let mut log = |lines: u64| {
			for _ in 0..lines {
				let _ = logger.log("INFO", &format!("line {written}"));
				written += 1;
			}
		};
		log(30);
		// Nothing can be made in a folder that is not there. The open file still takes lines.
		std::fs::rename(&folder, &away).unwrap();
		log(100);
		let full = std::fs::read(away.join("job.log")).unwrap();
		assert!(full.len() as u64 <= LIMIT, "{} bytes", full.len());
		std::fs::rename(&away, &folder).unwrap();
		log(100);
		assert_eq!(std::fs::read(&path).unwrap(), full, "it was tried again");

		// Later it is, and the lines that were dropped meanwhile are counted.
		logger.file.lock().unwrap().try_again_now();
		log(50);
		let size = std::fs::metadata(&path).unwrap().len();
		assert!(size <= LIMIT, "{size} bytes");
		let entries = entries(&path);
		assert_eq!(entries.last(), Some(&Entry::Line(279)), "{entries:?}");
		let total: u64 = entries
			.iter()
			.map(|entry| match entry {
				Entry::Line(_) => 1,
				Entry::Cut(removed) => *removed,
			})
			.sum();
		assert_eq!(total, 280, "{entries:?}");
	}

	#[test]
	fn a_line_longer_than_the_file_is_shortened() {
		let dir = tempfile::tempdir().unwrap();
		let path = dir.path().join("job.log");
		let logger = FileJobLogger::new(JobId::new(), path.clone(), limited(2048)).unwrap();
		for _ in 0..20 {
			logger.log("INFO", &"é".repeat(5000)).unwrap();
			assert!(std::fs::metadata(&path).unwrap().len() <= 2048);
		}
		let text = std::fs::read_to_string(&path).unwrap();
		let last = text.lines().last().unwrap();
		assert!(
			last.contains("éé") && last.ends_with("bytes in full]"),
			"{last}"
		);
	}

	#[test]
	fn zero_means_no_limit() {
		let dir = tempfile::tempdir().unwrap();
		let path = dir.path().join("job.log");
		let logger = FileJobLogger::new(JobId::new(), path.clone(), limited(0)).unwrap();
		for _ in 0..100 {
			logger.log("INFO", &"x".repeat(1000)).unwrap();
		}
		assert!(std::fs::metadata(&path).unwrap().len() > 100_000);
	}
}
