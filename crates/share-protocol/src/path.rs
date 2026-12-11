//! # Paths inside a share
//!
//! The viewer names files with virtual paths rooted at the share, such as `/photos/beach.jpg`. The
//! core maps them onto the shared Wing, folder, file or selection, so a path must never climb out
//! of that root. Parsing happens once, here, before any lookup: a path that does not parse is a
//! `scope_violation` and ends the session.

use thiserror::Error;

/// Longest path the core accepts, in bytes.
pub const MAX_PATH_LEN: usize = 4096;

/// Why a viewer path was refused.
#[derive(Debug, Error, PartialEq, Eq)]
pub enum PathError {
	#[error("share paths start with '/'")]
	NotAbsolute,
	#[error("share paths are at most {MAX_PATH_LEN} bytes")]
	TooLong,
	#[error("share paths may not contain '.', '..', empty segments, backslashes or NUL")]
	Forbidden,
}

/// Splits a viewer path into its segments, refusing anything that could leave the share root.
///
/// `/` gives no segments. A trailing slash is allowed so the viewer can name folders either way.
/// Backslashes are refused instead of treated as separators so a Windows owner cannot be tricked
/// into resolving `\..\` differently from a Linux owner.
pub fn parse_share_path(path: &str) -> Result<Vec<&str>, PathError> {
	if path.len() > MAX_PATH_LEN {
		return Err(PathError::TooLong);
	}
	let rest = path.strip_prefix('/').ok_or(PathError::NotAbsolute)?;
	let rest = rest.strip_suffix('/').unwrap_or(rest);
	if rest.is_empty() {
		return Ok(Vec::new());
	}
	let segments: Vec<&str> = rest.split('/').collect();
	let forbidden = |segment: &&str| {
		segment.is_empty()
			|| *segment == "."
			|| *segment == ".."
			|| segment.contains('\\')
			|| segment.contains('\0')
	};
	if segments.iter().any(forbidden) {
		return Err(PathError::Forbidden);
	}
	Ok(segments)
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn plain_paths_split_into_segments() {
		assert_eq!(parse_share_path("/"), Ok(vec![]));
		assert_eq!(parse_share_path("/a"), Ok(vec!["a"]));
		assert_eq!(parse_share_path("/a/b c/"), Ok(vec!["a", "b c"]));
		assert_eq!(parse_share_path("/ação/日本"), Ok(vec!["ação", "日本"]));
	}

	#[test]
	fn escapes_are_refused() {
		for path in [
			"/..",
			"/a/../b",
			"/./a",
			"//a",
			"/a//b",
			"/a\\..\\b",
			"/a\0",
			"/a/..",
		] {
			assert_eq!(
				parse_share_path(path),
				Err(PathError::Forbidden),
				"{path:?}"
			);
		}
		assert_eq!(parse_share_path("a"), Err(PathError::NotAbsolute));
		assert_eq!(parse_share_path(""), Err(PathError::NotAbsolute));
		let long = format!("/{}", "a".repeat(MAX_PATH_LEN));
		assert_eq!(parse_share_path(&long), Err(PathError::TooLong));
	}

	#[test]
	fn dots_inside_names_are_fine() {
		assert_eq!(
			parse_share_path("/.hidden/a..b/..."),
			Ok(vec![".hidden", "a..b", "..."])
		);
	}
}
