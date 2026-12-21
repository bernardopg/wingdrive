//! # Portable appearance
//!
//! Share only language and theme through a folder selected in the native picker.
//! A remote file must never supply a config patch, command or local path.

use std::io::{Read, Write};
use std::path::Path;

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Runtime};
use tauri_plugin_dialog::DialogExt;

#[derive(Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Appearance {
	theme: String,
	language: String,
}

fn exchange(folder: &Path, publish: Option<Appearance>) -> Result<Appearance, String> {
	let path = folder.join("wingdrive-appearance.json");
	if let Some(profile) = publish {
		let staging = folder.join(format!(".wingdrive-{}.tmp", uuid::Uuid::new_v4()));
		let mut file = std::fs::File::create_new(&staging).map_err(|e| e.to_string())?;
		let result = (|| -> std::io::Result<()> {
			file.write_all(&serde_json::to_vec(&profile)?)?;
			file.sync_all()?;
			drop(file);
			std::fs::rename(&staging, path)
		})();
		if let Err(e) = result {
			let _ = std::fs::remove_file(staging);
			return Err(e.to_string());
		}
		return Ok(profile);
	}
	let meta = path.symlink_metadata().map_err(|e| e.to_string())?;
	if !meta.is_file() || meta.len() > 1024 {
		return Err("Invalid appearance file".into());
	}
	let file = std::fs::File::open(path).map_err(|e| e.to_string())?;
	serde_json::from_reader(file.take(1025)).map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn sync_appearance<R: Runtime>(
	app: AppHandle<R>,
	publish: Option<Appearance>,
	title: String,
) -> Result<Option<Appearance>, String> {
	let Some(selection) = app.dialog().file().set_title(title).blocking_pick_folder() else {
		return Ok(None);
	};
	let folder = selection.into_path().map_err(|e| e.to_string())?;
	tokio::task::spawn_blocking(move || exchange(&folder, publish))
		.await
		.map_err(|e| e.to_string())?
		.map(Some)
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn portable_appearance_excludes_other_preferences() {
		let dir = tempfile::tempdir().unwrap();
		for theme in ["dark", "nord"] {
			let saved = exchange(
				dir.path(),
				Some(Appearance {
					theme: theme.into(),
					language: "pt".into(),
				}),
			)
			.unwrap();
			assert_eq!(exchange(dir.path(), None).unwrap(), saved);
		}
		std::fs::write(
			dir.path().join("wingdrive-appearance.json"),
			r#"{"theme":"dark","language":"pt","terminal_command":"unknown"}"#,
		)
		.unwrap();
		assert!(exchange(dir.path(), None).is_err());
	}
}
