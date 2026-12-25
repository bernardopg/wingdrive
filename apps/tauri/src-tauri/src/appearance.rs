//! # Portable appearance
//!
//! Share only language and theme through a folder selected in the native picker.
//! A remote file must never supply a config patch, command or local path.
//!
//! The folder holds two files. [`SHARED`] names a built-in theme and the language, and every
//! version reads it. A custom theme adds [`SHARED_THEME`], which older versions ignore: they
//! show the built-in theme it starts from. It is also a theme file that Settings can import.

use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Runtime};
use tauri_plugin_dialog::DialogExt;

/// What a device shows. With `custom`, `theme` is the built-in theme it starts from.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Appearance {
	theme: String,
	language: String,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	custom: Option<SharedTheme>,
}

/// A theme that a person made, in the fields of `CustomTheme` of the core, which checks the
/// colors when the interface saves it.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SharedTheme {
	id: uuid::Uuid,
	name: String,
	base: String,
	colors: BTreeMap<String, String>,
}

/// The content of [`SHARED`]. Older versions refuse any other field.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Profile {
	theme: String,
	language: String,
}

/// The content of [`SHARED_THEME`], in the format of an exported theme
/// (packages/interface/src/theme/themeFile.ts).
#[derive(Serialize, Deserialize)]
struct ThemeFile {
	format: String,
	version: u32,
	#[serde(flatten)]
	theme: SharedTheme,
}

const THEME_FORMAT: &str = "wingdrive-theme";
/// Raise it when a theme gets a color that this version does not know. Other devices then
/// show the built-in theme until they are updated.
const THEME_VERSION: u32 = 1;
const MAX_PROFILE_BYTES: u64 = 1024;
const MAX_THEME_BYTES: u64 = 16 * 1024;

fn read_small(path: &Path, limit: u64) -> Result<Vec<u8>, String> {
	let meta = path.symlink_metadata().map_err(|e| e.to_string())?;
	if !meta.is_file() || meta.len() > limit {
		return Err("Invalid appearance file".into());
	}
	let file = std::fs::File::open(path).map_err(|e| e.to_string())?;
	let mut bytes = Vec::new();
	file.take(limit + 1)
		.read_to_end(&mut bytes)
		.map_err(|e| e.to_string())?;
	if bytes.len() as u64 > limit {
		return Err("Invalid appearance size".into());
	}
	Ok(bytes)
}

/// The custom theme beside the profile, if it belongs to the theme that the profile names.
/// Another one was left there by a device that then chose a different theme in an older version.
fn read_shared_theme(folder: &Path, base: &str) -> Result<Option<SharedTheme>, String> {
	let path = folder.join(SHARED_THEME);
	if !matches!(base, "dark" | "light") || !path.try_exists().map_err(|e| e.to_string())? {
		return Ok(None);
	}
	let value: serde_json::Value =
		serde_json::from_slice(&read_small(&path, MAX_THEME_BYTES)?).map_err(|e| e.to_string())?;
	if value["format"] != THEME_FORMAT {
		return Err("Invalid theme file".into());
	}
	if value["version"] != THEME_VERSION {
		return Ok(None);
	}
	let file: ThemeFile = serde_json::from_value(value).map_err(|e| e.to_string())?;
	Ok(Some(file.theme).filter(|theme| theme.base == base))
}

/// Writes the custom theme before the profile, so no device reads a profile that waits for it.
fn publish_files(folder: &Path, appearance: &Appearance, replace: bool) -> Result<(), String> {
	let theme_path = folder.join(SHARED_THEME);
	if let Some(theme) = &appearance.custom {
		if theme.base != appearance.theme {
			return Err("The theme does not match its base".into());
		}
		let file = ThemeFile {
			format: THEME_FORMAT.into(),
			version: THEME_VERSION,
			theme: theme.clone(),
		};
		write_json(&theme_path, &file, true)?;
	}
	let profile = Profile {
		theme: appearance.theme.clone(),
		language: appearance.language.clone(),
	};
	write_json(&folder.join(SHARED), &profile, replace)?;
	if appearance.custom.is_none() {
		match std::fs::remove_file(theme_path) {
			Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.to_string()),
			_ => (),
		}
	}
	Ok(())
}

fn exchange(folder: &Path, publish: Option<Appearance>) -> Result<Appearance, String> {
	if let Some(appearance) = publish {
		publish_files(folder, &appearance, true)?;
		return Ok(appearance);
	}
	let value: Profile =
		serde_json::from_slice(&read_small(&folder.join(SHARED), MAX_PROFILE_BYTES)?)
			.map_err(|e| e.to_string())?;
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
	Ok(Appearance {
		custom: read_shared_theme(folder, &value.theme)?,
		theme: value.theme,
		language: value.language,
	})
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
const SHARED_THEME: &str = "wingdrive-appearance.wingtheme.json";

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
			publish_files(&folder, &local, false)?;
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
		// A custom theme and the built-in one it starts from change together.
		let theme_of =
			|appearance: &Appearance| (appearance.theme.clone(), appearance.custom.clone());
		let (Some((theme, custom)), Some(language)) = (
			merge(theme_of(&pair.base), theme_of(&local), theme_of(&remote)),
			merge(
				pair.base.language.clone(),
				local.language.clone(),
				remote.language.clone(),
			),
		) else {
			self.status = Status::Conflict;
			return Ok(None);
		};
		let merged = Appearance {
			theme,
			language,
			custom,
		};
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

/// Takes the side that changed since `base`, or nothing when both changed to different values.
fn merge<T: PartialEq>(base: T, here: T, there: T) -> Option<T> {
	if here == base {
		Some(there)
	} else if there == base || here == there {
		Some(here)
	} else {
		None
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
					custom: None,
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
			custom: None,
		}
	}

	/// The accent tells two versions of the same theme apart.
	fn custom(base: &str, accent: &str) -> Appearance {
		Appearance {
			custom: Some(SharedTheme {
				id: uuid::Uuid::from_u128(7),
				name: "Harbor".into(),
				base: base.into(),
				colors: BTreeMap::from([("accent".into(), accent.into())]),
			}),
			..profile(base, "en")
		}
	}

	/// What a version without custom themes reads: only the first file, with no extra field.
	fn older_version(folder: &Path) -> Profile {
		serde_json::from_slice(&std::fs::read(folder.join(SHARED)).unwrap()).unwrap()
	}

	#[test]
	fn a_custom_theme_travels_with_its_changes() {
		let a = tempfile::tempdir().unwrap();
		let b = tempfile::tempdir().unwrap();
		let shared = tempfile::tempdir().unwrap();
		let mut first = AutoSync::new(a.path());
		let mut second = AutoSync::new(b.path());
		let start = profile("dark", "en");
		first.enable(shared.path().into(), start.clone()).unwrap();
		second.enable(shared.path().into(), start.clone()).unwrap();
		first.tick(start.clone()).unwrap();
		second.tick(start.clone()).unwrap();

		// The base stays "dark", so only the second file tells that the theme changed.
		let harbor = custom("dark", "#0f766e");
		first.tick(harbor.clone()).unwrap();
		assert_eq!(second.tick(start.clone()).unwrap(), Some(harbor.clone()));
		assert_eq!(second.tick(harbor.clone()).unwrap(), None);
		assert_eq!(second.status, Status::Active);
		assert_eq!(older_version(shared.path()).theme, "dark");

		let edited = custom("dark", "#b45309");
		second.tick(edited.clone()).unwrap();
		assert_eq!(first.tick(harbor.clone()).unwrap(), Some(edited.clone()));
		first.tick(edited.clone()).unwrap();

		// Two different edits are a conflict, and nothing is overwritten.
		first.tick(custom("dark", "#111111")).unwrap();
		assert_eq!(second.tick(custom("dark", "#222222")).unwrap(), None);
		assert_eq!(second.status, Status::Conflict);

		first.tick(profile("nord", "en")).unwrap();
		assert!(!shared.path().join(SHARED_THEME).exists());
		assert_eq!(second.tick(edited).unwrap(), Some(profile("nord", "en")));
	}

	#[test]
	fn an_older_version_can_change_the_theme_of_a_custom_one() {
		let a = tempfile::tempdir().unwrap();
		let shared = tempfile::tempdir().unwrap();
		let mut sync = AutoSync::new(a.path());
		let harbor = custom("light", "#0f766e");
		sync.enable(shared.path().into(), harbor.clone()).unwrap();
		assert_eq!(sync.tick(harbor.clone()).unwrap(), None);
		assert_eq!(older_version(shared.path()).theme, "light");

		let nord = Profile {
			theme: "nord".into(),
			language: "en".into(),
		};
		write_json(&shared.path().join(SHARED), &nord, true).unwrap();
		assert_eq!(sync.tick(harbor).unwrap(), Some(profile("nord", "en")));
	}

	#[test]
	fn a_theme_file_from_a_newer_version_gives_the_base_and_a_broken_one_waits() {
		let shared = tempfile::tempdir().unwrap();
		let path = shared.path().join(SHARED_THEME);
		exchange(shared.path(), Some(custom("dark", "#0f766e"))).unwrap();
		let text = std::fs::read_to_string(&path).unwrap();

		let newer = text.replace("\"version\":1", "\"version\":2");
		assert_ne!(newer, text);
		std::fs::write(&path, newer).unwrap();
		assert_eq!(
			exchange(shared.path(), None).unwrap(),
			profile("dark", "en")
		);

		for broken in [
			"{".to_owned(),
			"{}".to_owned(),
			text.replace("Harbor", &"x".repeat(MAX_THEME_BYTES as usize)),
			text.replace("\"id\"", "\"other\""),
		] {
			std::fs::write(&path, broken).unwrap();
			assert!(exchange(shared.path(), None).is_err());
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
