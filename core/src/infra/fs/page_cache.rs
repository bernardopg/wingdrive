//! # Page Cache
//!
//! A file that was just written is still in memory. Reading it back then checks the memory and
//! says nothing about the disk.

/// Drops the pages of a flushed file from memory, so that the next read comes from the disk.
///
/// Linux and Android only. Elsewhere, and on a filesystem that ignores the request, the read can
/// still come from memory. Pages that are not flushed yet stay.
pub fn forget(file: &tokio::fs::File) {
	#[cfg(any(target_os = "linux", target_os = "android"))]
	{
		use std::os::fd::AsRawFd;
		// SAFETY: the descriptor belongs to `file`, which outlives the call.
		let _ = unsafe { libc::posix_fadvise(file.as_raw_fd(), 0, 0, libc::POSIX_FADV_DONTNEED) };
	}
	#[cfg(not(any(target_os = "linux", target_os = "android")))]
	let _ = file;
}

#[cfg(test)]
mod tests {
	use tokio::io::AsyncReadExt;

	/// Resident pages of a file, from `mincore`.
	#[cfg(target_os = "linux")]
	fn pages_in_memory(file: &tokio::fs::File, length: usize) -> usize {
		use std::os::fd::AsRawFd;
		let mut pages = vec![0u8; length.div_ceil(4096)];
		// SAFETY: the mapping covers `length` bytes of an open file and is removed again, and
		// `pages` has one byte for each page of it.
		unsafe {
			let map = libc::mmap(
				std::ptr::null_mut(),
				length,
				libc::PROT_READ,
				libc::MAP_SHARED,
				file.as_raw_fd(),
				0,
			);
			assert_ne!(map, libc::MAP_FAILED);
			assert_eq!(libc::mincore(map, length, pages.as_mut_ptr().cast()), 0);
			libc::munmap(map, length);
		}
		pages.iter().filter(|page| **page & 1 == 1).count()
	}

	#[tokio::test]
	async fn a_forgotten_file_still_reads_the_same() {
		// Not the temporary folder, which can be a tmpfs without a disk below it.
		let dir = tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR")).unwrap();
		let path = dir.path().join("file");
		let content = vec![7u8; 1 << 20];
		tokio::fs::write(&path, &content).await.unwrap();
		let mut file = tokio::fs::File::open(&path).await.unwrap();
		file.sync_all().await.unwrap();
		#[cfg(target_os = "linux")]
		let before = pages_in_memory(&file, content.len());
		super::forget(&file);
		#[cfg(target_os = "linux")]
		assert!(
			before == 0 || pages_in_memory(&file, content.len()) < before,
			"the pages stayed in memory"
		);
		let mut read = Vec::new();
		file.read_to_end(&mut read).await.unwrap();
		assert_eq!(read, content);
	}
}
