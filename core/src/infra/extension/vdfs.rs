//! # Scoped File Access
//!
//! The files that one invocation of a guest can read. A path is resolved on the disk before
//! it is compared with the grant, so `..`, a symbolic link and a neighbour with the same
//! prefix (`/a/b` against `/a/bc`) all end as what they really are: a path outside. The
//! guest gets a handle, never a file, and the handles go with the invocation.

use std::{
	collections::HashMap,
	fs::File,
	io::{ErrorKind, Read, Seek, SeekFrom},
	path::{Path, PathBuf},
	sync::Arc,
};

use thiserror::Error;

use super::grants::{Grantee, Grants};

/// Files that one invocation can keep open. The daemon needs its file descriptors too.
const MAX_OPEN_FILES: usize = 64;

/// Why a guest does not get what it asked for. It receives the code and the text, and can
/// go on. The text does not name the kind of error, because the SDK adds that again.
#[derive(Debug, Error)]
pub(super) enum VdfsError {
	#[error("{0}")]
	Denied(String),
	#[error("{0}")]
	NotFound(String),
	#[error("the handle belongs to no open file, or its access ended")]
	Expired,
	#[error("{0}")]
	Invalid(String),
	#[error("{0}")]
	Failed(String),
}

impl VdfsError {
	/// The number that the SDK turns back into an error, see `ffi::host_error` there.
	pub(super) fn code(&self) -> i32 {
		match self {
			Self::Denied(_) => -1,
			Self::NotFound(_) => -2,
			Self::Expired => -3,
			Self::Invalid(_) => -4,
			Self::Failed(_) => -5,
		}
	}
}

struct OpenFile {
	file: File,
	size: u64,
	grant_id: u64,
}

pub(super) struct Vdfs {
	grants: Arc<Grants>,
	grantee: Grantee,
	data_dir: PathBuf,
	open: HashMap<i64, OpenFile>,
}

impl Vdfs {
	pub(super) fn new(grants: Arc<Grants>, grantee: Grantee, data_dir: &Path) -> Self {
		Self {
			grants,
			grantee,
			data_dir: data_dir
				.canonicalize()
				.unwrap_or_else(|_| data_dir.to_path_buf()),
			open: HashMap::new(),
		}
	}

	/// Resolves a path and checks it. Returns the real path and the grant that covers it.
	///
	/// A path that does not even read like one inside the grant never reaches the disk. On
	/// Windows, resolving `\\server\share` would already send the user's credentials there.
	pub(super) fn resolve(&self, requested: &Path) -> Result<(PathBuf, u64), VdfsError> {
		let denied =
			|| VdfsError::Denied(format!("no access to {} was granted", requested.display()));
		if !requested.is_absolute() {
			return Err(VdfsError::Invalid("the path is not absolute".into()));
		}
		let grant = self
			.grants
			.current(&self.grantee)
			.filter(|grant| grant.names(requested))
			.ok_or_else(denied)?;
		let in_scope = |real: &Path| grant.covers(real) && !self.is_private(real);
		match requested.canonicalize() {
			Ok(real) if in_scope(&real) => Ok((real, grant.id())),
			Ok(_) => Err(denied()),
			// Outside the grant, a missing file must look like one that exists.
			Err(error) => {
				let parent = requested
					.ancestors()
					.skip(1)
					.find_map(|ancestor| ancestor.canonicalize().ok());
				if !parent.is_some_and(|parent| in_scope(&parent)) {
					Err(denied())
				} else if error.kind() == ErrorKind::NotFound {
					Err(VdfsError::NotFound(requested.display().to_string()))
				} else {
					Err(VdfsError::Failed(error.to_string()))
				}
			}
		}
	}

	/// The daemon's own folder and every library hold keys, tokens and the index of files
	/// that were not granted.
	fn is_private(&self, real: &Path) -> bool {
		real.starts_with(&self.data_dir)
			|| real
				.components()
				.any(|part| crate::branding::is_library_dir_name(part))
	}

	/// Opens a file for reading and returns its handle.
	pub(super) fn open(&mut self, requested: &Path) -> Result<i64, VdfsError> {
		if self.open.len() >= MAX_OPEN_FILES {
			return Err(VdfsError::Failed(format!(
				"{MAX_OPEN_FILES} files are open already"
			)));
		}
		let (path, grant_id) = self.resolve(requested)?;
		let failed = |error: std::io::Error| VdfsError::Failed(error.to_string());
		// Opening a named pipe waits for a writer, and that may never come.
		if !path.metadata().map_err(failed)?.is_file() {
			return Err(VdfsError::Invalid(format!(
				"{} is not a file",
				requested.display()
			)));
		}
		let file = File::open(&path).map_err(failed)?;
		// A folder on the way may have become a link since the check.
		if self.resolve(&path)? != (path, grant_id) {
			return Err(VdfsError::Denied(
				"the path changed while it was opened".into(),
			));
		}
		let size = file.metadata().map_err(failed)?.len();
		// A random handle cannot match one that a guest kept from an earlier invocation.
		let handle = (rand::random::<u64>() >> 1) as i64;
		self.open.insert(
			handle,
			OpenFile {
				file,
				size,
				grant_id,
			},
		);
		Ok(handle)
	}

	fn file(&mut self, handle: i64) -> Result<&mut OpenFile, VdfsError> {
		let grant = self.grants.current(&self.grantee).map(|grant| grant.id());
		self.open
			.get_mut(&handle)
			.filter(|file| Some(file.grant_id) == grant)
			.ok_or(VdfsError::Expired)
	}

	/// The size of the file when it was opened.
	pub(super) fn size(&mut self, handle: i64) -> Result<u64, VdfsError> {
		Ok(self.file(handle)?.size)
	}

	/// Reads up to `len` bytes. Fewer come back only at the end of the file. Pass the result
	/// on through [`Self::deliver`] with the grant that comes with it.
	pub(super) fn read(
		&mut self,
		handle: i64,
		offset: u64,
		len: usize,
	) -> Result<(Vec<u8>, u64), VdfsError> {
		let open = self.file(handle)?;
		let mut bytes = Vec::new();
		open.file
			.seek(SeekFrom::Start(offset))
			.and_then(|_| (&mut open.file).take(len as u64).read_to_end(&mut bytes))
			.map_err(|error| VdfsError::Failed(error.to_string()))?;
		Ok((bytes, open.grant_id))
	}

	pub(super) fn close(&mut self, handle: i64) -> Result<(), VdfsError> {
		self.open
			.remove(&handle)
			.map(drop)
			.ok_or(VdfsError::Expired)
	}

	/// Runs `deliver` unless the grant has been revoked since the data was read.
	pub(super) fn deliver<T>(
		&self,
		grant_id: u64,
		deliver: impl FnOnce() -> T,
	) -> Result<T, VdfsError> {
		self.grants
			.while_held(&self.grantee, grant_id, deliver)
			.ok_or(VdfsError::Expired)
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::infra::extension::grants::Root;
	use uuid::Uuid;

	fn vdfs(granted: &Path, data_dir: &Path) -> Vdfs {
		let grantee = Grantee {
			extension_id: "photos".into(),
			library_id: Uuid::from_u128(1),
		};
		let grants = Arc::new(Grants::default());
		grants.grant(
			grantee.clone(),
			vec![Root {
				given: granted.to_path_buf(),
				real: granted.canonicalize().unwrap(),
			}],
		);
		Vdfs::new(grants, grantee, data_dir)
	}

	#[test]
	fn a_guest_reads_in_parts_and_cannot_use_up_the_file_descriptors() {
		let folder = tempfile::tempdir().unwrap();
		let data = tempfile::tempdir().unwrap();
		let file = folder.path().join("note.txt");
		std::fs::write(&file, "0123456789").unwrap();
		let mut vdfs = vdfs(folder.path(), data.path());

		let handle = vdfs.open(&file).unwrap();
		assert_eq!(vdfs.size(handle).unwrap(), 10);
		assert_eq!(vdfs.read(handle, 8, 5).unwrap().0, b"89");
		assert!(vdfs.read(handle, 10, 5).unwrap().0.is_empty());
		assert!(vdfs.read(handle, u64::MAX, 5).is_err());

		for _ in 1..MAX_OPEN_FILES {
			vdfs.open(&file).unwrap();
		}
		assert!(matches!(vdfs.open(&file), Err(VdfsError::Failed(_))));
		vdfs.close(handle).unwrap();
		assert!(matches!(vdfs.close(handle), Err(VdfsError::Expired)));
		assert!(vdfs.open(&file).is_ok());
	}

	#[test]
	fn libraries_stay_closed_wherever_they_are() {
		let folder = tempfile::tempdir().unwrap();
		let data = folder.path().join("data");
		let library = folder
			.path()
			.join(format!("Mine.{}", crate::branding::LIBRARY_EXTENSION));
		for private in [&data, &library] {
			std::fs::create_dir(private).unwrap();
			std::fs::write(private.join("database.db"), "keys").unwrap();
		}
		let vdfs = vdfs(folder.path(), &data);
		for private in [&data, &library] {
			for path in [private.clone(), private.join("database.db")] {
				assert!(
					matches!(vdfs.resolve(&path), Err(VdfsError::Denied(_))),
					"{path:?}"
				);
			}
		}
	}

	#[cfg(unix)]
	#[test]
	fn a_named_pipe_is_not_opened() {
		let folder = tempfile::tempdir().unwrap();
		let pipe = folder.path().join("pipe");
		assert!(std::process::Command::new("mkfifo")
			.arg(&pipe)
			.status()
			.unwrap()
			.success());
		let data = tempfile::tempdir().unwrap();
		assert!(matches!(
			vdfs(folder.path(), data.path()).open(&pipe),
			Err(VdfsError::Invalid(_))
		));
	}
}
