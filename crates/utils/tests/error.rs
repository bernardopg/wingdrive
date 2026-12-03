//! Error types shared by the crates.

use std::{error::Error as _, io, path::Path};

use wing_utils::error::{report_error, FileIOError, NonUtf8PathError};

#[test]
fn file_io_error_names_the_path_and_keeps_the_source() {
	let err = FileIOError::from_std_io_err(
		"/data/photo.jpg",
		io::Error::new(io::ErrorKind::NotFound, "no such file"),
	);

	assert_eq!(err.path.as_ref(), Path::new("/data/photo.jpg"));
	assert_eq!(err.maybe_context, None);
	assert_eq!(
		err.to_string(),
		"file I/O error: no such file; path: '/data/photo.jpg'"
	);
	let source = err.source().expect("the I/O error is the source");
	assert_eq!(source.to_string(), "no such file");
}

#[test]
fn file_io_error_shows_its_context() {
	let err = FileIOError::from_std_io_err_with_msg(
		Path::new("/data/notes.txt"),
		io::Error::new(io::ErrorKind::PermissionDenied, "denied"),
		"while reading notes",
	);

	assert_eq!(err.maybe_context.as_deref(), Some("while reading notes"));
	assert_eq!(err.source.kind(), io::ErrorKind::PermissionDenied);
	assert_eq!(
		err.to_string(),
		"file I/O error (while reading notes): denied; path: '/data/notes.txt'"
	);
	assert!(format!("{err:?}").contains("PermissionDenied"));
}

#[test]
fn non_utf8_path_error_shows_the_path() {
	let err = NonUtf8PathError(Path::new("/data/bad").into());
	assert_eq!(
		err.to_string(),
		"Received a non UTF-8 path: <path='\"/data/bad\"'>"
	);
}

#[test]
fn report_error_accepts_success_and_failure() {
	report_error(&Ok::<(), String>(()));
	report_error(&Err::<(), _>(FileIOError::from_std_io_err(
		"/x",
		io::Error::other("boom"),
	)));
}
