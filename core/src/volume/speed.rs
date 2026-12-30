//! # Measuring a volume
//!
//! The speed test runs only when the user asks for it. It reports how fast a volume reads and
//! writes, and a [`ClassSignal::Probe`] with the time of single small accesses, which can tell a
//! moving head from flash where the system does not say what the disk is.
//!
//! The test writes to somebody's disk, so it stays small. [`SpeedTestConfig`] limits its bytes
//! and its time, a read-only volume is refused before anything is opened, and the scratch file
//! has no name while it is in use: the system frees it when the test ends, fails or is killed.
//!
//! Every hard disk has up to half a gigabyte of memory, and answers a read of what it has just
//! written from there, as fast as flash. So the reads that are timed come from the files that are
//! on the volume already: 32 blocks of 4 KiB, spread over at least [`SPREAD_BYTES`]. The blocks are
//! thrown away, and the files keep their access times. A volume without that much on it leaves only
//! the flushed writes to tell, which the probe says with `spread: false`.

use std::{
	fs::File,
	io::{Read, Seek, SeekFrom, Write},
	path::{Path, PathBuf},
	time::{Duration, Instant},
};

use tracing::{debug, instrument};

use crate::volume::{
	error::{VolumeError, VolumeResult},
	medium::ClassSignal,
	types::Volume,
	utils,
};

/// Limits of one test
#[derive(Debug, Clone)]
pub struct SpeedTestConfig {
	/// Most bytes that the test writes. Below 68 KiB there is nothing to measure.
	pub max_bytes: usize,
	/// Longest time that the caller waits
	pub max_time: Duration,
}

impl Default for SpeedTestConfig {
	fn default() -> Self {
		Self {
			max_bytes: 10 * MIB,
			max_time: Duration::from_secs(30),
		}
	}
}

/// Result of a speed test
#[derive(Debug, Clone)]
pub struct SpeedTestResult {
	/// Write speed in MB/s
	pub write_speed_mbps: u64,
	/// Read speed in MB/s
	pub read_speed_mbps: u64,
	/// Times of single accesses. `None` where the file cache of the system cannot be avoided.
	pub probe: Option<ClassSignal>,
}

const MIB: usize = 1024 * 1024;
/// Size of a single access, the block of most filesystems.
const BLOCK: usize = 4096;
/// Flushed writes to time. Each one costs a hard disk a turn of the platter.
const WRITE_SAMPLES: usize = 16;
/// Random reads to time.
const READ_SAMPLES: usize = 32;
/// The files to read from hold at least this much together, which is more than the memory of a hard
/// disk.
pub const SPREAD_BYTES: u64 = 1024 * 1024 * 1024;
/// Names to look at for files to read from, and the longest time for it.
const SPREAD_NAMES: usize = 4096;
const SPREAD_TIME: Duration = Duration::from_secs(3);

/// Run a speed test on the given volume
#[instrument(skip(volume), fields(volume_name = %volume.name))]
pub async fn run_speed_test(volume: &Volume) -> VolumeResult<SpeedTestResult> {
	run_speed_test_with_config(volume, SpeedTestConfig::default()).await
}

/// Run a speed test with custom limits
///
/// A disk that hangs inside a system call can only be abandoned, so the caller gets
/// `VolumeError::Timeout` on time and the thread ends when the disk answers.
#[instrument(skip(volume, config), fields(volume_name = %volume.name))]
pub async fn run_speed_test_with_config(
	volume: &Volume,
	config: SpeedTestConfig,
) -> VolumeResult<SpeedTestResult> {
	if !volume.is_mounted {
		return Err(VolumeError::NotMounted(volume.name.clone()));
	}
	if volume.is_cloud() {
		return Err(VolumeError::Unsupported(
			"a speed test needs a mounted disk".into(),
		));
	}

	debug!("Starting speed test with config: {:?}", config);
	let known_read_only = volume.is_read_only;
	let (name, root) = (volume.name.clone(), volume.mount_point.clone());
	let SpeedTestConfig {
		max_bytes,
		max_time,
	} = config;
	let deadline = Instant::now() + max_time;
	let test = tokio::task::spawn_blocking(move || {
		// Detection can be half a minute old, and a mount turns read-only after a disk error.
		if known_read_only || utils::is_read_only_mount(&root) {
			return Err(VolumeError::ReadOnly(name));
		}
		measure(&root, max_bytes, deadline)
	});
	let result = tokio::time::timeout(max_time, test)
		.await
		.map_err(|_| VolumeError::Timeout)?
		.map_err(std::io::Error::other)??;

	debug!(
		"Speed test completed: {} MB/s write, {} MB/s read",
		result.write_speed_mbps, result.read_speed_mbps
	);
	Ok(result)
}

/// Opens a file without a name on the filesystem mounted at `root`.
///
/// The top folder of a system volume belongs to root, so folders where the user can write are
/// tried too, but only on the same filesystem. `/tmp` is often in memory, and a test there would
/// describe another device.
fn scratch_file(root: &Path) -> VolumeResult<File> {
	let mut folders = vec![
		root.to_owned(),
		root.join("tmp"),
		root.join(".wingdrive_temp"),
	];
	folders.extend(dirs::home_dir());
	folders.extend([PathBuf::from("/var/tmp"), std::env::temp_dir()]);

	let mut refused = None;
	for folder in folders.iter().filter(|folder| is_on_volume(root, folder)) {
		match tempfile::tempfile_in(folder) {
			Ok(file) => return Ok(file),
			Err(error) => {
				refused.get_or_insert(error);
			}
		}
	}
	Err(refused
		.unwrap_or_else(|| std::io::ErrorKind::NotFound.into())
		.into())
}

#[cfg(unix)]
fn is_on_volume(root: &Path, folder: &Path) -> bool {
	use std::os::unix::fs::MetadataExt;

	let device = |path: &Path| std::fs::metadata(path).map(|info| info.dev());
	matches!((device(root), device(folder)), (Ok(a), Ok(b)) if a == b)
}

#[cfg(not(unix))]
fn is_on_volume(root: &Path, folder: &Path) -> bool {
	folder.starts_with(root)
}

/// Blocks of the file, so that the file and the flushed writes together stay within the limit.
fn data_blocks(max_bytes: usize) -> usize {
	(max_bytes / BLOCK).saturating_sub(WRITE_SAMPLES).max(1)
}

fn measure(root: &Path, max_bytes: usize, deadline: Instant) -> VolumeResult<SpeedTestResult> {
	let in_time = || match Instant::now() < deadline {
		true => Ok(()),
		false => Err(VolumeError::Timeout),
	};
	in_time()?;
	let mut file = scratch_file(root)?;

	let blocks = data_blocks(max_bytes);
	// Random bytes, because some filesystems and disks compress what they store.
	let mut data = vec![0; blocks * BLOCK];
	blake3::Hasher::new().finalize_xof().fill(&mut data);

	let start = Instant::now();
	for chunk in data.chunks(MIB) {
		in_time()?;
		file.write_all(chunk)?;
	}
	in_time()?;
	file.sync_all()?;
	let write_speed_mbps = speed(data.len(), start.elapsed());

	// Without this the read comes from memory.
	drop_cache(&file, false);
	file.seek(SeekFrom::Start(0))?;
	let start = Instant::now();
	for chunk in data.chunks_mut(MIB) {
		in_time()?;
		file.read_exact(chunk)?;
	}
	let read_speed_mbps = speed(data.len(), start.elapsed());

	// The stride is a prime, so the samples are far apart and do not repeat.
	let position = |sample: usize| (sample * 7919 % blocks * BLOCK) as u64;
	let block = &mut data[..BLOCK];
	let mut writes = Vec::with_capacity(WRITE_SAMPLES);
	for sample in 0..WRITE_SAMPLES {
		in_time()?;
		file.seek(SeekFrom::Start(position(sample)))?;
		let start = Instant::now();
		file.write_all(block)?;
		file.sync_data()?;
		writes.push(start.elapsed());
	}
	let mut reads = spread_reads(root, SPREAD_BYTES, deadline);
	let spread = reads.len() >= READ_SAMPLES / 2;
	in_time()?;
	if !spread {
		reads.clear();
	}
	if !spread && drop_cache(&file, true) {
		for sample in 0..READ_SAMPLES.min(blocks) {
			in_time()?;
			file.seek(SeekFrom::Start(position(sample)))?;
			let start = Instant::now();
			file.read_exact(block)?;
			reads.push(start.elapsed());
		}
	}
	let probe = median(reads)
		.zip(median(writes))
		.map(|(read_us, write_us)| ClassSignal::Probe {
			read_us,
			write_us,
			spread,
		});

	Ok(SpeedTestResult {
		write_speed_mbps,
		read_speed_mbps,
		probe,
	})
}

/// Files of the volume to read from, with their sizes, the ones near the top first.
///
/// It stops at a limit of names and of time, because a disk can hold millions of files.
#[cfg(any(target_os = "linux", target_os = "android"))]
fn spread_files(root: &Path, deadline: Instant) -> Vec<(PathBuf, u64)> {
	use std::os::unix::fs::MetadataExt;

	let Ok(top) = std::fs::metadata(root) else {
		return Vec::new();
	};
	let deadline = deadline.min(Instant::now() + SPREAD_TIME);
	// SAFETY: geteuid has no preconditions.
	let user = unsafe { libc::geteuid() };
	let mut folders = std::collections::VecDeque::from([root.to_owned()]);
	let mut files = Vec::new();
	let mut names = 0;
	while let Some(folder) = folders.pop_front() {
		let Ok(entries) = std::fs::read_dir(folder) else {
			continue;
		};
		for entry in entries.flatten() {
			names += 1;
			if names > SPREAD_NAMES || Instant::now() >= deadline {
				return files;
			}
			// Without following links, which can lead to another disk.
			let Ok(info) = entry.metadata() else {
				continue;
			};
			let is_here = info.dev() == top.dev();
			// The empty parts of a sparse file are on no disk.
			let is_stored = info.blocks() * 512 >= info.len();
			// Only the owner of a file may read it without changing its access time.
			let is_mine = user == 0 || info.uid() == user;
			let is_large = info.len() >= MIB as u64;
			if info.is_dir() && is_here {
				folders.push_back(entry.path());
			} else if info.is_file() && is_here && is_stored && is_mine && is_large {
				files.push((entry.path(), info.len()));
			}
		}
	}
	files
}

/// Times of single reads, spread evenly over the files that are on the volume. Empty when they hold
/// less than `least` bytes together.
#[cfg(any(target_os = "linux", target_os = "android"))]
fn spread_reads(root: &Path, least: u64, deadline: Instant) -> Vec<Duration> {
	use std::os::unix::fs::{FileExt, OpenOptionsExt};

	let files = spread_files(root, deadline);
	let total: u64 = files.iter().map(|(_, size)| size).sum();
	if total < least {
		return Vec::new();
	}
	let mut block = [0; BLOCK];
	let mut times = Vec::with_capacity(READ_SAMPLES);
	for sample in 0..READ_SAMPLES {
		if Instant::now() >= deadline {
			break;
		}
		// 13 and 32 have no common factor, so this visits every part once and never the next one.
		let part = (sample * 13 % READ_SAMPLES) as u64;
		let mut position = total / READ_SAMPLES as u64 * part;
		let place = files.iter().find(|(_, size)| {
			let is_here = position + (BLOCK as u64) <= *size;
			if !is_here {
				position = position.saturating_sub(*size);
			}
			is_here
		});
		let Some((path, _)) = place else {
			continue;
		};
		let file = std::fs::OpenOptions::new()
			.read(true)
			.custom_flags(libc::O_NOATIME | libc::O_NONBLOCK)
			.open(path);
		let Ok(file) = file else {
			continue;
		};
		let position = position / BLOCK as u64 * BLOCK as u64;
		if !drop_cache(&file, true) {
			continue;
		}
		let start = Instant::now();
		if file.read_exact_at(&mut block, position).is_ok() {
			times.push(start.elapsed());
		}
	}
	times
}

/// The file cache cannot be avoided here, so a time would say nothing.
#[cfg(not(any(target_os = "linux", target_os = "android")))]
fn spread_reads(_root: &Path, _least: u64, _deadline: Instant) -> Vec<Duration> {
	Vec::new()
}

/// Whole MB/s, at least 1 so that a slow disk does not look like one that was not measured.
fn speed(bytes: usize, time: Duration) -> u64 {
	let speed = bytes as f64 / MIB as f64 / time.as_secs_f64().max(f64::EPSILON);
	(speed as u64).max(1)
}

/// Median in microseconds. One slow access of a busy disk does not move it.
fn median(mut times: Vec<Duration>) -> Option<u32> {
	times.sort();
	times
		.get(times.len() / 2)
		.map(|time| u32::try_from(time.as_micros()).unwrap_or(u32::MAX))
}

/// Asks the system to forget the pages of a file, and with `scattered` not to read ahead.
/// Returns whether the system has a way to ask.
#[cfg(any(target_os = "linux", target_os = "android"))]
fn drop_cache(file: &File, scattered: bool) -> bool {
	use std::os::fd::AsRawFd;

	let advise = |advice| {
		// SAFETY: the descriptor belongs to an open file, and advice changes no data.
		unsafe { libc::posix_fadvise(file.as_raw_fd(), 0, 0, advice) == 0 }
	};
	advise(libc::POSIX_FADV_DONTNEED) && (!scattered || advise(libc::POSIX_FADV_RANDOM))
}

#[cfg(not(any(target_os = "linux", target_os = "android")))]
fn drop_cache(_file: &File, _scattered: bool) -> bool {
	false
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::volume::{types::MountType, VolumeFingerprint};

	fn volume(mount_point: &Path) -> Volume {
		let device_id = uuid::Uuid::new_v4();
		let mut volume = Volume::new(
			device_id,
			VolumeFingerprint::from_primary_volume(mount_point, device_id),
			"Test Volume".to_string(),
			mount_point.to_path_buf(),
		);
		volume.mount_type = MountType::External;
		volume
	}

	fn is_empty(folder: &Path) -> bool {
		std::fs::read_dir(folder).unwrap().next().is_none()
	}

	fn small() -> SpeedTestConfig {
		SpeedTestConfig {
			max_bytes: MIB,
			max_time: Duration::from_secs(20),
		}
	}

	#[tokio::test]
	async fn a_test_measures_the_volume_and_leaves_nothing_behind() {
		let folder = tempfile::tempdir().unwrap();
		let result = run_speed_test_with_config(&volume(folder.path()), small())
			.await
			.unwrap();
		assert!(result.read_speed_mbps > 0 && result.write_speed_mbps > 0);
		assert_eq!(result.probe.is_some(), cfg!(target_os = "linux"));
		assert!(is_empty(folder.path()));
	}

	/// The reads touch files of the user, so nothing about those may change.
	#[cfg(target_os = "linux")]
	#[test]
	fn spread_reads_use_the_files_on_the_volume_and_leave_no_trace() {
		use std::os::unix::fs::MetadataExt;

		let folder = tempfile::tempdir().unwrap();
		let deadline = Instant::now() + Duration::from_secs(20);
		let nested = folder.path().join("photos/2026");
		std::fs::create_dir_all(&nested).unwrap();
		let files = [
			folder.path().join("film"),
			folder.path().join("photos/one"),
			nested.join("two"),
		];
		for (number, file) in files.iter().enumerate() {
			std::fs::write(file, vec![number as u8 + 1; MIB]).unwrap();
			File::open(file).unwrap().sync_all().unwrap();
		}
		// None of these is a place to read from.
		std::fs::write(folder.path().join("note"), "small").unwrap();
		std::fs::File::create(folder.path().join("sparse"))
			.unwrap()
			.set_len(1 << 40)
			.unwrap();
		std::os::unix::fs::symlink("/", folder.path().join("root")).unwrap();
		let mut found = spread_files(folder.path(), deadline);
		found.sort();
		let mut expected = files.clone().map(|file| (file, MIB as u64));
		expected.sort();
		assert_eq!(found, expected);

		let content = || {
			files
				.clone()
				.map(|file| blake3::hash(&std::fs::read(file).unwrap()))
		};
		let state = || {
			files.clone().map(|file| {
				let info = std::fs::metadata(&file).unwrap();
				(info.atime_nsec(), info.mtime_nsec(), info.ctime_nsec())
			})
		};
		// A look at the content can set the access times itself, so it stays outside.
		let written = content();
		let before = state();
		let times = spread_reads(folder.path(), 2 * MIB as u64, deadline);
		assert_eq!(times.len(), READ_SAMPLES);
		assert_eq!(state(), before);
		assert_eq!(content(), written);

		// Too little to be spread over a disk: the memory of the disk can hold all of it.
		assert!(spread_reads(folder.path(), SPREAD_BYTES, deadline).is_empty());
		assert!(spread_reads(folder.path(), 0, Instant::now()).is_empty());
		assert!(spread_reads(Path::new("/wing-test-missing"), 1, deadline).is_empty());
	}

	#[test]
	fn the_scratch_file_has_no_name_that_a_crash_could_leave() {
		let folder = tempfile::tempdir().unwrap();
		let mut file = scratch_file(folder.path()).unwrap();
		file.write_all(b"scratch").unwrap();
		if cfg!(unix) {
			assert!(is_empty(folder.path()));
			assert!(is_on_volume(folder.path(), folder.path()));
			assert!(!is_on_volume(folder.path(), &folder.path().join("missing")));
		}
		drop(file);
		assert!(is_empty(folder.path()));
	}

	#[test]
	fn the_file_and_the_flushed_writes_stay_within_the_limit() {
		let written = |max_bytes| (data_blocks(max_bytes) + WRITE_SAMPLES) * BLOCK;
		assert_eq!(written(SpeedTestConfig::default().max_bytes), 10 * MIB);
		for limit in [68 << 10, 100_000, MIB + 1] {
			assert!(written(limit) <= limit, "{limit}");
		}
		let folder = tempfile::tempdir().unwrap();
		let deadline = Instant::now() + Duration::from_secs(20);
		measure(folder.path(), 0, deadline).unwrap();
	}

	#[tokio::test]
	async fn a_test_that_runs_out_of_time_fails_and_leaves_nothing_behind() {
		let folder = tempfile::tempdir().unwrap();
		let config = SpeedTestConfig {
			max_bytes: 64 * MIB,
			max_time: Duration::from_millis(1),
		};
		let error = run_speed_test_with_config(&volume(folder.path()), config)
			.await
			.unwrap_err();
		assert!(matches!(error, VolumeError::Timeout), "{error}");
		assert!(is_empty(folder.path()));

		let late = measure(folder.path(), MIB, Instant::now()).unwrap_err();
		assert!(matches!(late, VolumeError::Timeout), "{late}");
		assert!(is_empty(folder.path()));
	}

	#[tokio::test]
	async fn a_volume_that_cannot_be_written_is_refused_before_anything_is_opened() {
		let folder = tempfile::tempdir().unwrap();
		let refuse = async |change: fn(&mut Volume)| {
			let mut volume = volume(folder.path());
			change(&mut volume);
			run_speed_test_with_config(&volume, small())
				.await
				.unwrap_err()
		};
		let error = refuse(|volume| volume.is_read_only = true).await;
		assert!(matches!(error, VolumeError::ReadOnly(_)), "{error}");
		let error = refuse(|volume| volume.is_mounted = false).await;
		assert!(matches!(error, VolumeError::NotMounted(_)), "{error}");
		let error = refuse(|volume| volume.mount_point = "s3://bucket".into()).await;
		assert!(matches!(error, VolumeError::Unsupported(_)), "{error}");
		let error = refuse(|volume| volume.mount_point = "/wing-test-missing".into()).await;
		assert!(matches!(error, VolumeError::Io(_)), "{error}");
		assert!(is_empty(folder.path()));
	}

	#[test]
	fn the_median_ignores_one_slow_access() {
		let millis = |values: &[u64]| values.iter().map(|v| Duration::from_millis(*v)).collect();
		assert_eq!(median(millis(&[1, 900, 2])), Some(2_000));
		assert_eq!(median(Vec::new()), None);
		assert_eq!(median(vec![Duration::from_secs(1 << 40)]), Some(u32::MAX));
		assert_eq!(speed(MIB, Duration::from_secs(60)), 1);
	}
}
