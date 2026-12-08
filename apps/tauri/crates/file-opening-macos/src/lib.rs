#![cfg(target_os = "macos")]

use file_opening::{FileOpener, OpenResult, OpenWithApp};
use std::path::{Path, PathBuf};
use swift_rs::*;

swift!(fn get_apps_for_path(path: &SRString) -> SRString);
swift!(fn open_path_with_default(path: &SRString) -> SRString);
swift!(fn open_path_with_app(path: &SRString, app_id: &SRString) -> SRString);
swift!(fn open_paths_with_app(paths: &SRString, app_id: &SRString) -> SRString);

pub struct MacFileOpener;

impl FileOpener for MacFileOpener {
	fn get_apps_for_file(&self, path: &Path) -> Result<Vec<OpenWithApp>, String> {
		let path_str = path.to_string_lossy().to_string();
		let sr_path = SRString::from(path_str.as_str());

		unsafe {
			let result = get_apps_for_path(&sr_path).to_string();
			serde_json::from_str(&result).map_err(|e| e.to_string())
		}
	}

	fn open_with_default(&self, path: &Path) -> Result<OpenResult, String> {
		let path_str = path.to_string_lossy().to_string();
		let sr_path = SRString::from(path_str.as_str());

		unsafe {
			let result = open_path_with_default(&sr_path).to_string();
			serde_json::from_str(&result).map_err(|e| e.to_string())
		}
	}

	fn open_with_app(&self, path: &Path, app_id: &str) -> Result<OpenResult, String> {
		let path_str = path.to_string_lossy().to_string();
		let sr_path = SRString::from(path_str.as_str());
		let sr_app_id = SRString::from(app_id);

		unsafe {
			let result = open_path_with_app(&sr_path, &sr_app_id).to_string();
			serde_json::from_str(&result).map_err(|e| e.to_string())
		}
	}

	fn open_files_with_app(
		&self,
		paths: &[PathBuf],
		app_id: &str,
	) -> Result<Vec<OpenResult>, String> {
		// Use null-delimited paths for multiple files
		let paths_str = paths
			.iter()
			.map(|p| p.to_string_lossy())
			.collect::<Vec<_>>()
			.join("\0");
		let sr_paths = SRString::from(paths_str.as_str());
		let sr_app_id = SRString::from(app_id);

		unsafe {
			let result = open_paths_with_app(&sr_paths, &sr_app_id).to_string();
			serde_json::from_str(&result).map_err(|e| e.to_string())
		}
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use std::fs;

	/// A file in a fresh temporary folder, removed with the folder.
	fn temp_file(name: &str) -> (PathBuf, PathBuf) {
		let dir =
			std::env::temp_dir().join(format!("wingdrive-open-with-{}-{name}", std::process::id()));
		fs::create_dir_all(&dir).unwrap();
		let path = dir.join(name);
		fs::write(&path, "WingDrive").unwrap();
		(dir, path)
	}

	#[test]
	fn text_files_list_textedit_as_the_default() {
		let (dir, path) = temp_file("notes.txt");
		let apps = MacFileOpener.get_apps_for_file(&path);
		fs::remove_dir_all(dir).unwrap();
		let apps = apps.expect("listing .txt handlers");
		let textedit = apps
			.iter()
			.find(|app| app.id == "com.apple.TextEdit")
			.unwrap_or_else(|| panic!("TextEdit opens .txt files: {apps:?}"));
		assert_eq!(textedit.name, "TextEdit");
		assert!(textedit.is_default, "{apps:?}");
		assert!(apps[0].is_default, "the default comes first: {apps:?}");
		assert_eq!(apps.iter().filter(|app| app.is_default).count(), 1);
		let mut ids: Vec<_> = apps.iter().map(|app| &app.id).collect();
		ids.sort();
		ids.dedup();
		assert_eq!(ids.len(), apps.len(), "each app once: {apps:?}");
	}

	#[test]
	fn unknown_app_is_reported_without_opening_anything() {
		let (dir, path) = temp_file("unknown-app.txt");
		let result = MacFileOpener.open_with_app(&path, "org.wingdrive.no-such-app");
		fs::remove_dir_all(dir).unwrap();
		assert!(
			matches!(result, Ok(OpenResult::AppNotFound { .. })),
			"{result:?}"
		);
	}

	#[test]
	fn missing_files_are_reported_without_opening_anything() {
		let path = PathBuf::from("/wingdrive-missing-folder/notes.txt");
		let default = MacFileOpener.open_with_default(&path);
		assert!(
			matches!(default, Ok(OpenResult::FileNotFound { .. })),
			"{default:?}"
		);
		let with_app = MacFileOpener.open_with_app(&path, "com.apple.TextEdit");
		assert!(
			matches!(with_app, Ok(OpenResult::FileNotFound { .. })),
			"{with_app:?}"
		);
		let several = MacFileOpener
			.open_files_with_app(&[path.clone(), path], "com.apple.TextEdit")
			.unwrap();
		assert!(
			several
				.iter()
				.all(|result| matches!(result, OpenResult::FileNotFound { .. })),
			"{several:?}"
		);
	}
}
