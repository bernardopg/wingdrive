//! Packing an adapter folder into a store archive and an index entry.
//!
//! `wing adapter pack` uses this to turn a folder into a registry a developer can sign and add as
//! an extra registry, so an adapter can be installed from the store before it is submitted. The
//! archive follows the registry's `wingreg.pack`: entries under `<id>/` in name order, owners,
//! times and modes fixed, the same folders left out. Packing the same files twice gives the same
//! bytes.

use std::path::Path;

use serde_json::{json, Value};

use super::sha256_hex;
use crate::adapter::script::{AdapterManifest, RuntimeKind};
use crate::error::{Error, Result};

/// Folders `wingreg` leaves out of an archive.
const EXCLUDED: &[&str] = &[
	"__pycache__",
	"node_modules",
	".pytest_cache",
	".github",
	".git",
	"target",
];

/// What [`pack_adapter`] produced.
pub struct PackedAdapter {
	pub manifest: AdapterManifest,
	/// The `.tar.gz` archive.
	pub archive: Vec<u8>,
	/// The icon file's bytes, when the manifest names one.
	pub icon: Option<Vec<u8>>,
}

impl PackedAdapter {
	/// `<id>-<version>.tar.gz`.
	pub fn archive_name(&self) -> String {
		format!(
			"{}-{}.tar.gz",
			self.manifest.adapter.id, self.manifest.adapter.version
		)
	}

	/// `<id>-<version>.svg`.
	pub fn icon_name(&self) -> String {
		format!(
			"{}-{}.svg",
			self.manifest.adapter.id, self.manifest.adapter.version
		)
	}

	/// The index entry for this adapter, with archive and icon URLs relative to the index and
	/// `community` trust, in the shape of `index.json` format 1.
	pub fn index_entry(&self, source_path: &str) -> Value {
		let meta = &self.manifest.adapter;
		let runtime = &meta.runtime;
		let i18n: serde_json::Map<String, Value> = meta
			.i18n
			.iter()
			.filter_map(|(lang, text)| {
				let summary = text.summary.clone()?;
				Some((
					lang.clone(),
					json!({ "summary": summary, "description": text.description }),
				))
			})
			.collect();
		json!({
			"id": meta.id,
			"name": meta.name,
			"summary": meta.summary.clone().unwrap_or_default(),
			"description": meta.description,
			"version": meta.version,
			"author": meta.author,
			"license": meta.license,
			"homepage": (!meta.homepage.is_empty()).then(|| meta.homepage.clone()),
			"categories": meta.categories,
			"trust": "community",
			"contract": meta.contract,
			"runtime": {
				"kind": "python3",
				"entry": runtime.entry.clone().unwrap_or_default(),
			},
			"platforms": meta.platforms,
			"permissions": meta.permissions,
			"source": { "type": "local", "path": source_path },
			"icon": {
				"url": self.icon_name(),
				"sha256": self.icon.as_deref().map(sha256_hex).unwrap_or_default(),
			},
			"artifacts": [{
				"target": "any",
				"url": self.archive_name(),
				"sha256": sha256_hex(&self.archive),
				"size": self.archive.len(),
			}],
			"i18n": i18n,
		})
	}
}

/// Reads `dir/adapter.toml` and packs the folder.
///
/// Refuses a folder without a manifest, a compiled adapter (the registry does not publish those
/// yet), a contract other than the supported one and an entry or icon that is missing.
pub fn pack_adapter(dir: &Path) -> Result<PackedAdapter> {
	let manifest = AdapterManifest::from_file(&dir.join("adapter.toml"))?;
	let meta = &manifest.adapter;
	if meta.runtime.kind == Some(RuntimeKind::Binary) {
		return Err(Error::Store(
			"compiled adapters cannot be packed yet: the registry does not build them".into(),
		));
	}
	if meta.runtime.kind != Some(RuntimeKind::Python3) {
		return Err(Error::Store(
			"adapter.toml needs runtime.kind = \"python3\" and an entry (contract 1)".into(),
		));
	}
	let entry = meta.runtime.entry.as_deref().unwrap_or_default();
	if entry.is_empty() || !dir.join(entry).is_file() {
		return Err(Error::Store(format!("the entry {entry:?} is missing")));
	}
	let icon = match &meta.icon {
		Some(icon) => Some(
			std::fs::read(dir.join(icon))
				.map_err(|e| Error::Store(format!("the icon {icon} cannot be read: {e}")))?,
		),
		None => None,
	};
	let archive = pack_folder(dir, &meta.id)?;
	Ok(PackedAdapter {
		manifest,
		archive,
		icon,
	})
}

/// A reproducible `.tar.gz` of `dir` with every entry under `prefix/`.
pub fn pack_folder(dir: &Path, prefix: &str) -> Result<Vec<u8>> {
	let mut paths = Vec::new();
	collect(dir, dir, &mut paths)?;
	paths.sort();

	let gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::best());
	let mut tar = tar::Builder::new(gz);
	tar.mode(tar::HeaderMode::Deterministic);
	for relative in paths {
		let path = dir.join(&relative);
		let name = format!("{prefix}/{relative}");
		let mut header = tar::Header::new_gnu();
		header.set_mtime(0);
		header.set_uid(0);
		header.set_gid(0);
		if path.is_dir() {
			header.set_entry_type(tar::EntryType::Directory);
			header.set_mode(0o755);
			header.set_size(0);
			tar.append_data(&mut header, &name, std::io::empty())?;
		} else {
			let data = std::fs::read(&path)?;
			header.set_entry_type(tar::EntryType::Regular);
			header.set_mode(if executable(&path) { 0o755 } else { 0o644 });
			header.set_size(data.len() as u64);
			tar.append_data(&mut header, &name, data.as_slice())?;
		}
	}
	let gz = tar.into_inner()?;
	Ok(gz.finish()?)
}

/// Every file and folder under `dir`, as `/`-separated paths relative to `root`, skipping what
/// `wingreg` skips, links and compiled Python.
fn collect(root: &Path, dir: &Path, out: &mut Vec<String>) -> Result<()> {
	for entry in std::fs::read_dir(dir)? {
		let entry = entry?;
		let name = entry.file_name().to_string_lossy().into_owned();
		let kind = entry.file_type()?;
		if EXCLUDED.contains(&name.as_str()) || kind.is_symlink() || name.ends_with(".pyc") {
			continue;
		}
		let path = entry.path();
		let relative = path
			.strip_prefix(root)
			.map_err(|_| Error::Store(format!("{} is outside the adapter", path.display())))?
			.components()
			.map(|c| c.as_os_str().to_string_lossy().into_owned())
			.collect::<Vec<_>>()
			.join("/");
		if kind.is_dir() {
			out.push(relative);
			collect(root, &path, out)?;
		} else if kind.is_file() {
			out.push(relative);
		}
	}
	Ok(())
}

#[cfg(unix)]
fn executable(path: &Path) -> bool {
	use std::os::unix::fs::PermissionsExt;
	std::fs::metadata(path)
		.map(|m| m.permissions().mode() & 0o111 != 0)
		.unwrap_or(false)
}

#[cfg(not(unix))]
fn executable(_path: &Path) -> bool {
	false
}

/// Adds or replaces `entry` in the index at `index_path` (a new one when absent), raises its
/// sequence by one and returns the new sequence.
pub fn upsert_index_entry(index_path: &Path, entry: Value, registry: &str) -> Result<u64> {
	let mut index: Value = match std::fs::read(index_path) {
		Ok(bytes) => serde_json::from_slice(&bytes).map_err(|e| {
			Error::Store(format!(
				"{} is not an adapter index: {e}",
				index_path.display()
			))
		})?,
		Err(e) if e.kind() == std::io::ErrorKind::NotFound => json!({
			"format": 1,
			"sequence": 0,
			"generated_at": "",
			"registry": registry,
			"adapters": [],
			"revoked": [],
		}),
		Err(e) => return Err(e.into()),
	};
	let id = entry["id"].clone();
	let adapters = index["adapters"]
		.as_array_mut()
		.ok_or_else(|| Error::Store(format!("{} has no adapters list", index_path.display())))?;
	adapters.retain(|a| a["id"] != id);
	adapters.push(entry);
	adapters.sort_by(|a, b| a["id"].as_str().cmp(&b["id"].as_str()));
	let sequence = index["sequence"].as_u64().unwrap_or(0) + 1;
	index["sequence"] = json!(sequence);
	index["generated_at"] = json!(chrono::Utc::now().format("%Y-%m-%dT%H:%M:%SZ").to_string());
	let mut bytes = serde_json::to_vec_pretty(&index)
		.map_err(|e| Error::Store(format!("cannot write the index: {e}")))?;
	bytes.push(b'\n');
	std::fs::write(index_path, bytes)?;
	Ok(sequence)
}
