use anyhow::{Context, Result};
use std::path::{Path, PathBuf};
use std::process::Command;

enum FileType {
	CargoToml,
	Json,
	InfoPlist,
}

/// All files that contain the WingDrive product version
fn version_files(root: &Path) -> Vec<(PathBuf, FileType)> {
	vec![
		(root.join("core/Cargo.toml"), FileType::CargoToml),
		(root.join("apps/server/Cargo.toml"), FileType::CargoToml),
		(root.join("apps/cli/Cargo.toml"), FileType::CargoToml),
		(
			root.join("apps/tauri/src-tauri/Cargo.toml"),
			FileType::CargoToml,
		),
		(
			root.join("apps/tauri/wing-tauri-core/Cargo.toml"),
			FileType::CargoToml,
		),
		(
			root.join("apps/tauri/src-tauri/tauri.conf.json"),
			FileType::Json,
		),
		(root.join("apps/tauri/package.json"), FileType::Json),
		// The Android app's versionName comes from app.json (apps/mobile/android/app/build.gradle).
		(root.join("apps/mobile/app.json"), FileType::Json),
		(root.join("apps/mobile/package.json"), FileType::Json),
		// The embedded core reports this version to paired devices on Android and iOS.
		(
			root.join("apps/mobile/modules/wing-mobile-core/core/Cargo.toml"),
			FileType::CargoToml,
		),
		// The iOS project is checked in, so Expo does not rewrite it from app.json.
		(
			root.join("apps/mobile/ios/WingDrive/Info.plist"),
			FileType::InfoPlist,
		),
	]
}

fn validate_version(version: &str) -> Result<()> {
	let (core, pre) = match version.split_once('-') {
		Some((core, pre)) => (core, Some(pre)),
		None => (version, None),
	};
	// The release workflow, the AUR packages and the Android version code accept these only.
	if let Some(pre) = pre {
		let valid = pre.split_once('.').is_some_and(|(label, n)| {
			["alpha", "beta", "rc"].contains(&label) && n.parse::<u32>().is_ok()
		});
		if !valid {
			anyhow::bail!("Invalid pre-release '{}'. Use alpha.N, beta.N or rc.N", pre);
		}
	}

	let parts: Vec<&str> = core.split('.').collect();
	if parts.len() != 3 {
		anyhow::bail!(
			"Invalid version: '{}'. Expected format: X.Y.Z or X.Y.Z-pre.N",
			version
		);
	}

	for part in &parts {
		part.parse::<u32>()
			.context(format!("Invalid version number: '{}'", part))?;
	}

	Ok(())
}

fn update_cargo_toml(content: &str, new_version: &str) -> Result<(String, String)> {
	let mut lines: Vec<String> = content.lines().map(|l| l.to_string()).collect();
	let mut old_version = String::new();
	let mut in_package = false;
	let mut found = false;

	for line in &mut lines {
		let trimmed = line.trim();

		if trimmed == "[package]" {
			in_package = true;
			continue;
		}
		if trimmed.starts_with('[') {
			in_package = false;
			continue;
		}

		if in_package && !found {
			if let Some(rest) = trimmed.strip_prefix("version") {
				let rest = rest.trim();
				if let Some(rest) = rest.strip_prefix('=') {
					let rest = rest.trim();
					if rest.starts_with('"') && rest.ends_with('"') {
						old_version = rest[1..rest.len() - 1].to_string();
						*line = line.replace(
							&format!("\"{}\"", old_version),
							&format!("\"{}\"", new_version),
						);
						found = true;
					}
				}
			}
		}
	}

	if !found {
		anyhow::bail!("Could not find version in [package] section");
	}

	let mut result = lines.join("\n");
	if content.ends_with('\n') {
		result.push('\n');
	}

	Ok((result, old_version))
}

fn update_json(content: &str, new_version: &str) -> Result<(String, String)> {
	let mut lines: Vec<String> = content.lines().map(|l| l.to_string()).collect();
	let mut old_version = String::new();
	let mut found = false;

	for line in &mut lines {
		let trimmed = line.trim();

		if !found && trimmed.starts_with("\"version\"") {
			if let Some(colon_pos) = trimmed.find(':') {
				let after_colon = trimmed[colon_pos + 1..].trim();
				let version_str = after_colon.trim_end_matches(',');
				if version_str.starts_with('"') && version_str.ends_with('"') {
					old_version = version_str[1..version_str.len() - 1].to_string();
					*line = line.replace(
						&format!("\"{}\"", old_version),
						&format!("\"{}\"", new_version),
					);
					found = true;
				}
			}
		}
	}

	if !found {
		anyhow::bail!("Could not find \"version\" field");
	}

	let mut result = lines.join("\n");
	if content.ends_with('\n') {
		result.push('\n');
	}

	Ok((result, old_version))
}

/// Sets `CFBundleShortVersionString`. Apple accepts three integers only, so a pre-release
/// such as `3.10.0-rc.1` is written as `3.10.0`.
fn update_info_plist(content: &str, new_version: &str) -> Result<(String, String)> {
	let short_version = new_version.split('-').next().unwrap_or(new_version);
	let mut lines: Vec<String> = content.lines().map(|l| l.to_string()).collect();
	let mut old_version = None;

	for index in 0..lines.len().saturating_sub(1) {
		if lines[index].trim() != "<key>CFBundleShortVersionString</key>" {
			continue;
		}
		let value = lines[index + 1].trim();
		if let Some(found) = value
			.strip_prefix("<string>")
			.and_then(|rest| rest.strip_suffix("</string>"))
		{
			let found = found.to_string();
			lines[index + 1] = lines[index + 1].replace(
				&format!("<string>{found}</string>"),
				&format!("<string>{short_version}</string>"),
			);
			old_version = Some(found);
		}
		break;
	}

	let old_version = old_version.context("Could not find CFBundleShortVersionString")?;
	let mut result = lines.join("\n");
	if content.ends_with('\n') {
		result.push('\n');
	}

	Ok((result, old_version))
}

pub fn bump(root: &Path, new_version: &str) -> Result<()> {
	validate_version(new_version)?;

	println!("Bumping version to {}...", new_version);
	println!();

	for (path, file_type) in version_files(root) {
		let relative = path.strip_prefix(root).unwrap_or(&path);

		if !path.exists() {
			println!("  ⚠ {} (not found, skipping)", relative.display());
			continue;
		}

		let content = std::fs::read_to_string(&path)
			.context(format!("Failed to read {}", relative.display()))?;

		let (new_content, old_version) = match file_type {
			FileType::CargoToml => update_cargo_toml(&content, new_version)?,
			FileType::Json => update_json(&content, new_version)?,
			FileType::InfoPlist => update_info_plist(&content, new_version)?,
		};

		if content != new_content {
			std::fs::write(&path, &new_content)
				.context(format!("Failed to write {}", relative.display()))?;
			println!(
				"  ✓ {} ({} → {})",
				relative.display(),
				old_version,
				new_version
			);
		} else {
			println!("  - {} (already {})", relative.display(), new_version);
		}
	}

	// The workspace crates carry the version too, so Cargo.lock changes with them.
	let status = Command::new("cargo")
		.args(["update", "--workspace", "--offline"])
		.current_dir(root)
		.status()
		.context("Failed to run cargo update")?;
	if !status.success() {
		anyhow::bail!("cargo update --workspace --offline failed");
	}

	// The release workflow runs the same check against the tag, so a mismatch fails here first.
	let tag = format!("v{}", new_version);
	let status = Command::new("python3")
		.args(["scripts/release/version.py", &tag])
		.current_dir(root)
		.status()
		.context("Failed to run scripts/release/version.py")?;
	if !status.success() {
		anyhow::bail!("scripts/release/version.py rejected {tag}");
	}

	// main only changes through pull requests, and the tag goes on the merge commit,
	// so committing or tagging here would put the tag on a commit main never has.
	println!();
	println!("Updated the version files and Cargo.lock to {new_version}. Next:");
	println!("  1. Add the CHANGELOG section, run the checks that cover the change and open a pull request.");
	println!("  2. After it merges and main's CI finishes, tag the merge commit:");
	println!("     git tag -a {tag} -m \"WingDrive {new_version}\" && git push origin {tag}");

	Ok(())
}

#[cfg(test)]
mod tests {
	use super::*;

	const PLIST: &str = "<dict>\n    <key>CFBundleShortVersionString</key>\n    <string>3.9.0</string>\n    <key>CFBundleVersion</key>\n    <string>1</string>\n</dict>\n";

	#[test]
	fn info_plist_takes_the_new_version() {
		let (updated, old) = update_info_plist(PLIST, "3.10.0").unwrap();
		assert_eq!(old, "3.9.0");
		assert!(updated.contains("<string>3.10.0</string>"));
		// The build number is not the product version.
		assert!(updated.contains("<key>CFBundleVersion</key>\n    <string>1</string>"));
	}

	#[test]
	fn info_plist_drops_the_pre_release_part() {
		let (updated, _) = update_info_plist(PLIST, "3.10.0-rc.1").unwrap();
		assert!(updated.contains("<string>3.10.0</string>"));
		assert!(!updated.contains("rc"));
	}

	#[test]
	fn info_plist_without_a_version_is_an_error() {
		assert!(update_info_plist("<dict>\n</dict>\n", "3.10.0").is_err());
	}
}
