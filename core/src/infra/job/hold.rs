//! # Holds
//!
//! Lets a test stop a job of a running daemon at a named step, to pull a disk, damage a file or
//! kill the process exactly there. Only debug builds have it.
//!
//! `WINGDRIVE_JOB_HOLDS` names a folder. A file `<step>` in it asks the next job that reaches the
//! step to stop. The job renames the file to `<step>.reached`, with the path it works on inside,
//! and continues when that file is gone.

use std::path::Path;

/// Stops here while a test holds this step.
#[cfg(debug_assertions)]
pub(crate) async fn at(step: &str, path: &Path) {
	let Some(folder) = std::env::var_os("WINGDRIVE_JOB_HOLDS") else {
		return;
	};
	let request = Path::new(&folder).join(step);
	let reached = Path::new(&folder).join(format!("{step}.reached"));
	if !request.exists()
		|| std::fs::write(&request, path.as_os_str().as_encoded_bytes()).is_err()
		|| std::fs::rename(&request, &reached).is_err()
	{
		return;
	}
	while reached.exists() {
		tokio::time::sleep(std::time::Duration::from_millis(5)).await;
	}
}

#[cfg(not(debug_assertions))]
pub(crate) async fn at(_step: &str, _path: &Path) {}
