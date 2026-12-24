//! # Portable appearance
//!
//! Share only language and theme through a folder selected in the native picker.
//! A remote file must never supply a config patch, command or local path.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Runtime};
use tauri_plugin_dialog::DialogExt;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Appearance {
	theme: String,
	language: String,
}

fn exchange(folder: &Path, publish: Option<Appearance>) -> Result<Appearance, String> {
	let path = folder.join(SHARED);
	if let Some(profile) = publish {
		write_json(&path, &profile, true)?;
		return Ok(profile);
	}
	let meta = path.symlink_metadata().map_err(|e| e.to_string())?;
	if !meta.is_file() || meta.len() > 1024 {
		return Err("Invalid appearance file".into());
	}
	let file = std::fs::File::open(path).map_err(|e| e.to_string())?;
	let mut bytes = Vec::new();
	file.take(1025)
		.read_to_end(&mut bytes)
		.map_err(|e| e.to_string())?;
	if bytes.len() > 1024 {
		return Err("Invalid appearance size".into());
	}
	let value: Appearance = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
	if !matches!(value.language.as_str(), "en" | "pt")
		|| !matches!(
			value.theme.as_str(),
			"system"
				| "dark"
				| "light"
				| "classic-dark"
				| "classic-light"
				| "midnight"
				| "noir"
				| "slate"
				| "nord"
				| "mocha"
				| "t3-code"
				| "t3-chat"
				| "grove"
				| "ocean"
				| "ember"
				| "iris"
				| "catppuccin"
				| "gruvbox"
				| "solarized"
				| "rose-pine"
				| "dracula"
				| "tokyo-night"
		) {
		return Err("Invalid appearance".into());
	}
	Ok(value)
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

/// A theme file has about 2 KB.
const MAX_TEXT_BYTES: usize = 64 * 1024;

/// Writes a small text file, such as an exported theme, where the person chooses in the native dialog.
/// The webview gives only the content and a suggested name, never the path.
#[tauri::command]
pub async fn save_text_file<R: Runtime>(
	app: AppHandle<R>,
	suggested_name: String,
	text: String,
	title: String,
) -> Result<bool, String> {
	if text.len() > MAX_TEXT_BYTES {
		return Err("The file is too large".into());
	}
	let Some(selection) = app
		.dialog()
		.file()
		.set_title(title)
		.set_file_name(suggested_name)
		.blocking_save_file()
	else {
		return Ok(false);
	};
	let path = selection.into_path().map_err(|e| e.to_string())?;
	tokio::fs::write(path, text)
		.await
		.map_err(|e| e.to_string())?;
	Ok(true)
}

const SHARED: &str = "wingdrive-appearance.json";

#[derive(Serialize, Deserialize)]
struct Pair {
	folder: PathBuf,
	base: Appearance,
}

#[derive(Clone, Copy, Serialize, PartialEq, Debug)]
#[serde(rename_all = "camelCase")]
enum Status {
	Off,
	Active,
	Conflict,
	Unavailable,
	Pending,
}

#[derive(Serialize)]
pub struct ResultState {
	status: Status,
	profile: Option<Appearance>,
}

pub struct AutoSync {
	path: PathBuf,
	status: Status,
}

impl AutoSync {
	pub fn new(dir: &Path) -> Self {
		let path = dir.join("appearance-sync.json");
		let status = if path.exists() {
			Status::Pending
		} else {
			Status::Off
		};
		Self { path, status }
	}

	fn enable(&mut self, folder: PathBuf, local: Appearance) -> Result<(), String> {
		let shared = folder.join(SHARED);
		if shared.try_exists().map_err(|e| e.to_string())? {
			exchange(&folder, None)?;
		} else {
			// Never replace a file that appeared while the picker was open.
			write_json(&shared, &local, false)?;
		}
		write_json(
			&self.path,
			&Pair {
				folder,
				base: local,
			},
			true,
		)?;
		self.status = Status::Pending;
		Ok(())
	}

	fn disable(&mut self) -> Result<(), String> {
		match std::fs::remove_file(&self.path) {
			Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.to_string()),
			_ => self.status = Status::Off,
		}
		Ok(())
	}

	fn tick(&mut self, local: Appearance) -> Result<Option<Appearance>, String> {
		if self.status == Status::Off {
			return Ok(None);
		}
		self.status = Status::Unavailable;
		let mut pair: Pair =
			serde_json::from_slice(&std::fs::read(&self.path).map_err(|e| e.to_string())?)
				.map_err(|e| e.to_string())?;
		let remote = exchange(&pair.folder, None)?;
		let merge = |base: &String, here: &String, there: &String| {
			if here == base {
				Some(there.clone())
			} else if there == base || here == there {
				Some(here.clone())
			} else {
				None
			}
		};
		let (Some(theme), Some(language)) = (
			merge(&pair.base.theme, &local.theme, &remote.theme),
			merge(&pair.base.language, &local.language, &remote.language),
		) else {
			self.status = Status::Conflict;
			return Ok(None);
		};
		let merged = Appearance { theme, language };
		if merged != remote {
			if exchange(&pair.folder, None)? != remote {
				return Ok(None);
			}
			exchange(&pair.folder, Some(merged.clone()))?;
		}
		// A failed daemon write must retry without publishing stale local values.
		if local != merged {
			self.status = Status::Pending;
			return Ok(Some(merged));
		}
		if pair.base != merged {
			pair.base = merged;
			write_json(&self.path, &pair, true)?;
		}
		self.status = Status::Active;
		Ok(None)
	}
}

fn write_json(path: &Path, value: &impl Serialize, replace: bool) -> Result<(), String> {
	let staging = path.with_file_name(format!(".wingdrive-{}.tmp", uuid::Uuid::new_v4()));
	let mut file = std::fs::File::create_new(&staging).map_err(|e| e.to_string())?;
	let result = (|| -> std::io::Result<()> {
		file.write_all(&serde_json::to_vec(value)?)?;
		file.sync_all()?;
		drop(file);
		if replace {
			std::fs::rename(&staging, path)
		} else {
			std::fs::hard_link(&staging, path)
		}
	})();
	if !replace || result.is_err() {
		let _ = std::fs::remove_file(staging);
	}
	result.map_err(|e| e.to_string())
}

pub type SyncState = std::sync::Arc<std::sync::Mutex<AutoSync>>;

#[tauri::command]
pub async fn appearance_sync<R: Runtime>(
	app: AppHandle<R>,
	window: tauri::Window<R>,
	state: tauri::State<'_, SyncState>,
	action: String,
	profile: Option<Appearance>,
	title: Option<String>,
) -> Result<ResultState, String> {
	let folder = if action == "enable" {
		app.dialog()
			.file()
			.set_title(title.ok_or("Missing title")?)
			.blocking_pick_folder()
			.map(|selection| selection.into_path().map_err(|e| e.to_string()))
			.transpose()?
	} else {
		None
	};
	if action == "tick" && window.label() != "main" {
		return Err("Main window required".into());
	}
	let sync = state.inner().clone();
	tokio::task::spawn_blocking(move || {
		let mut sync = sync.lock().map_err(|e| e.to_string())?;
		let mut apply = None;
		match action.as_str() {
			"enable" => {
				if let Some(folder) = folder {
					sync.enable(folder, profile.ok_or("Missing profile")?)?;
				}
			}
			"disable" => sync.disable()?,
			"status" => (),
			"tick" => apply = sync.tick(profile.ok_or("Missing profile")?)?,
			_ => return Err("Invalid action".into()),
		}
		Ok(ResultState {
			status: sync.status,
			profile: apply,
		})
	})
	.await
	.map_err(|e| e.to_string())?
}

#[cfg(test)]
mod tests {
	use super::*;

	#[tokio::test]
	async fn only_main_can_apply_changes_and_disable_stops_sync() {
		use tauri::{Manager, WebviewUrl, WebviewWindowBuilder};
		let app = tauri::test::mock_app();
		let dir = tempfile::tempdir().unwrap();
		let shared = tempfile::tempdir().unwrap();
		let mut sync = AutoSync::new(dir.path());
		sync.enable(shared.path().into(), profile("dark", "en"))
			.unwrap();
		app.manage(SyncState::new(std::sync::Mutex::new(sync)));
		for label in ["main", "secondary"] {
			WebviewWindowBuilder::new(&app, label, WebviewUrl::default())
				.build()
				.unwrap();
		}
		let invoke = |label: &str, action: &str, data| {
			appearance_sync(
				app.handle().clone(),
				app.get_webview_window(label).unwrap().as_ref().window(),
				app.state(),
				action.into(),
				data,
				None,
			)
		};
		assert_eq!(
			invoke("main", "status", None).await.unwrap().status,
			Status::Pending
		);
		assert_eq!(
			invoke("secondary", "tick", None).await.err().unwrap(),
			"Main window required"
		);
		assert_eq!(
			invoke("main", "tick", None).await.err().unwrap(),
			"Missing profile"
		);
		assert_eq!(
			invoke("main", "invalid", None).await.err().unwrap(),
			"Invalid action"
		);
		invoke("main", "tick", Some(profile("light", "pt")))
			.await
			.unwrap();
		assert_eq!(
			exchange(shared.path(), None).unwrap(),
			profile("light", "pt")
		);
		assert_eq!(
			invoke("main", "disable", None).await.unwrap().status,
			Status::Off
		);
		assert_eq!(AutoSync::new(dir.path()).status, Status::Off);
	}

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

	fn profile(theme: &str, language: &str) -> Appearance {
		Appearance {
			theme: theme.into(),
			language: language.into(),
		}
	}

	#[test]
	fn two_devices_merge_retry_and_restart() {
		let a = tempfile::tempdir().unwrap();
		let b = tempfile::tempdir().unwrap();
		let shared = tempfile::tempdir().unwrap();
		let mut first = AutoSync::new(a.path());
		let mut second = AutoSync::new(b.path());
		let start = profile("dark", "en");
		let other = profile("light", "pt");
		first.enable(shared.path().into(), start.clone()).unwrap();
		second.enable(shared.path().into(), other.clone()).unwrap();
		for _ in 0..2 {
			assert_eq!(second.tick(other.clone()).unwrap(), Some(start.clone()));
		}
		assert_eq!(second.tick(start.clone()).unwrap(), None);
		let mut second = AutoSync::new(b.path());
		first.tick(profile("nord", "en")).unwrap();
		let merged = profile("nord", "pt");
		assert_eq!(
			second.tick(profile("dark", "pt")).unwrap(),
			Some(merged.clone())
		);
		assert_eq!(
			first.tick(profile("nord", "en")).unwrap(),
			Some(merged.clone())
		);
		assert_eq!(second.tick(merged.clone()).unwrap(), None);
		second.disable().unwrap();
		assert_eq!(AutoSync::new(b.path()).tick(start).unwrap(), None);
		assert_eq!(exchange(shared.path(), None).unwrap(), merged);
	}

	#[test]
	fn conflicts_missing_and_invalid_files_do_not_trigger_publication() {
		let a = tempfile::tempdir().unwrap();
		let shared = tempfile::tempdir().unwrap();
		let mut sync = AutoSync::new(a.path());
		sync.enable(shared.path().into(), profile("dark", "en"))
			.unwrap();
		let remote = profile("light", "en");
		exchange(shared.path(), Some(remote.clone())).unwrap();
		let local = profile("nord", "en");
		assert_eq!(sync.tick(local.clone()).unwrap(), None);
		assert_eq!(sync.status, Status::Conflict);
		assert_eq!(exchange(shared.path(), None).unwrap(), remote);
		let path = shared.path().join(SHARED);
		std::fs::remove_file(&path).unwrap();
		assert!(sync.tick(local.clone()).is_err());
		assert!(!path.exists());
		for invalid in [
			r#"{"theme":"other","language":"en"}"#.to_owned(),
			" ".repeat(1025),
		] {
			std::fs::write(&path, &invalid).unwrap();
			assert!(sync.tick(local.clone()).is_err());
			assert_eq!(std::fs::read_to_string(&path).unwrap(), invalid);
		}
		exchange(shared.path(), Some(local.clone())).unwrap();
		assert_eq!(sync.tick(local).unwrap(), None);
		assert_eq!(sync.status, Status::Active);
	}
}
