//! Extra adapter registries.
//!
//! The official registry is built in. A user can add others by URL, each with the minisign
//! public key that signs its index; none is configured by default. They live in
//! `<store root>/registries.json`, and each one's last accepted index is cached in
//! `cache/registries/<name>/`.
//!
//! An extra registry is trusted only for what it signs: its adapters are always `community`, it
//! cannot publish an id the official registry publishes, and its revocations cover only its own
//! adapters. [`merge_indexes`] applies those rules and produces the one index the rest of the
//! store works with.

use std::collections::BTreeSet;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use super::{decode_public_key, verify_index, write_atomic, Store, StoreIndex, Trust};
use crate::error::{Error, Result};

/// Name the official registry goes by in listings; no extra registry may take it.
pub const OFFICIAL_REGISTRY: &str = "official";

/// A registry added by the user.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExtraRegistry {
	/// Short name shown on store cards: lowercase letters, digits and `-`, at most 32.
	pub name: String,
	/// URL of its `index.json`; the signature is read from the same URL plus `.minisig`, and
	/// relative archive and icon URLs in the index resolve against it.
	pub url: String,
	/// The minisign public key that signs its index: the `.pub` file or its base64 line.
	pub public_key: String,
}

impl ExtraRegistry {
	/// Refuses a name, URL or key the store could not use safely.
	pub fn validate(&self) -> Result<()> {
		let name = &self.name;
		let valid_name = !name.is_empty()
			&& name.len() <= 32
			&& name
				.chars()
				.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
			&& !name.starts_with('-');
		if !valid_name {
			return Err(Error::Store(format!(
				"registry name {name:?} must be 1 to 32 lowercase letters, digits or dashes"
			)));
		}
		if name == OFFICIAL_REGISTRY {
			return Err(Error::Store(format!(
				"{OFFICIAL_REGISTRY:?} is the built-in registry; choose another name"
			)));
		}
		let url = self.url.trim();
		let loopback = ["http://127.0.0.1", "http://localhost", "http://[::1]"]
			.iter()
			.any(|prefix| {
				url.strip_prefix(prefix)
					.is_some_and(|rest| rest.starts_with([':', '/']))
			});
		if !url.starts_with("https://") && !loopback {
			return Err(Error::Store(format!(
				"registry URL {url} must use https (plain http only on this machine)"
			)));
		}
		if decode_public_key(&self.public_key).is_none() {
			return Err(Error::Store(
				"the registry key is not a minisign public key".into(),
			));
		}
		Ok(())
	}
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct RegistriesFile {
	#[serde(default)]
	registries: Vec<ExtraRegistry>,
}

impl Store {
	fn registries_path(&self) -> PathBuf {
		self.root.join("registries.json")
	}

	fn registry_cache(&self, name: &str) -> PathBuf {
		self.root.join("cache").join("registries").join(name)
	}

	/// The extra registries, in the order they were added. Empty unless the user added one.
	pub fn registries(&self) -> Result<Vec<ExtraRegistry>> {
		match std::fs::read(self.registries_path()) {
			Ok(bytes) => serde_json::from_slice::<RegistriesFile>(&bytes)
				.map(|file| file.registries)
				.map_err(|e| Error::Store(format!("registries.json is damaged: {e}"))),
			Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
			Err(e) => Err(e.into()),
		}
	}

	fn write_registries(&self, registries: Vec<ExtraRegistry>) -> Result<()> {
		let bytes = serde_json::to_vec_pretty(&RegistriesFile { registries })
			.map_err(|e| Error::Store(format!("cannot write registries.json: {e}")))?;
		write_atomic(&self.registries_path(), &bytes)
	}

	/// Adds a registry after checking its name, URL and key. Its index is fetched later.
	pub fn add_registry(&self, registry: ExtraRegistry) -> Result<()> {
		let registry = ExtraRegistry {
			name: registry.name.trim().to_string(),
			url: registry.url.trim().to_string(),
			public_key: registry.public_key.trim().to_string(),
		};
		registry.validate()?;
		let mut registries = self.registries()?;
		if registries.iter().any(|r| r.name == registry.name) {
			return Err(Error::Store(format!(
				"a registry named {} already exists",
				registry.name
			)));
		}
		registries.push(registry);
		self.write_registries(registries)
	}

	/// Removes a registry and its cached index. Refuses while adapters installed from it remain,
	/// so nothing is left without a source for updates and revocations.
	pub fn remove_registry(&self, name: &str) -> Result<()> {
		let mut registries = self.registries()?;
		let before = registries.len();
		registries.retain(|r| r.name != name);
		if registries.len() == before {
			return Err(Error::Store(format!("there is no registry named {name}")));
		}
		let from_it: Vec<String> = self
			.installed()?
			.into_iter()
			.filter(|(_, entry)| entry.registry.as_deref() == Some(name))
			.map(|(id, _)| id)
			.collect();
		if !from_it.is_empty() {
			return Err(Error::Store(format!(
				"remove the adapters installed from {name} first: {}",
				from_it.join(", ")
			)));
		}
		self.write_registries(registries)?;
		match std::fs::remove_dir_all(self.registry_cache(name)) {
			Ok(()) => Ok(()),
			Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
			Err(e) => Err(e.into()),
		}
	}

	fn registry(&self, name: &str) -> Result<ExtraRegistry> {
		self.registries()?
			.into_iter()
			.find(|r| r.name == name)
			.ok_or_else(|| Error::Store(format!("there is no registry named {name}")))
	}

	/// Verifies an index downloaded from the extra registry `name` with that registry's key
	/// alone, refuses one older than the last accepted, and caches it.
	pub fn accept_registry_index(
		&self,
		name: &str,
		index: &[u8],
		signature: &str,
	) -> Result<StoreIndex> {
		let registry = self.registry(name)?;
		let parsed = verify_index(index, signature, &[registry.public_key.as_str()])?;
		let mut lockfile = self.read_lockfile()?;
		let last = lockfile.registry_sequences.get(name).copied().unwrap_or(0);
		if parsed.sequence < last {
			return Err(Error::Store(format!(
				"the {name} index is older ({}) than the last one accepted ({last})",
				parsed.sequence
			)));
		}
		let cache = self.registry_cache(name);
		std::fs::create_dir_all(&cache)?;
		write_atomic(&cache.join("index.json"), index)?;
		write_atomic(&cache.join("index.json.minisig"), signature.as_bytes())?;
		lockfile.lockfile_version = 1;
		lockfile
			.registry_sequences
			.insert(name.to_string(), parsed.sequence);
		self.write_lockfile(&lockfile)?;
		Ok(mark(parsed, name))
	}

	/// The last accepted index of the extra registry `name`, verified again.
	pub fn cached_registry_index(&self, name: &str) -> Result<Option<StoreIndex>> {
		let registry = self.registry(name)?;
		let cache = self.registry_cache(name);
		let index = match std::fs::read(cache.join("index.json")) {
			Ok(index) => index,
			Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
			Err(e) => return Err(e.into()),
		};
		let signature = std::fs::read_to_string(cache.join("index.json.minisig"))?;
		verify_index(&index, &signature, &[registry.public_key.as_str()])
			.map(|index| Some(mark(index, name)))
	}

	/// The cached indexes of the official and every extra registry, merged. `None` when no
	/// index was ever accepted. A damaged extra registry cache is skipped, not fatal.
	pub fn cached_indexes(&self) -> Result<Option<StoreIndex>> {
		let official = self.cached_index()?;
		let mut extras = Vec::new();
		for registry in self.registries()? {
			match self.cached_registry_index(&registry.name) {
				Ok(Some(index)) => extras.push(index),
				Ok(None) => {}
				Err(e) => {
					tracing::warn!(registry = %registry.name, error = %e, "cannot read cached registry index")
				}
			}
		}
		Ok(merge_indexes(official, extras))
	}
}

/// Tags every adapter of an extra registry's index with its name and lowers its trust.
fn mark(mut index: StoreIndex, name: &str) -> StoreIndex {
	for adapter in &mut index.adapters {
		adapter.registry = Some(name.to_string());
		adapter.trust = Trust::Community;
	}
	index
}

/// One index from the official index and the extra ones, in priority order.
///
/// The official index keeps its sequence and every adapter. An extra registry adds only ids that
/// no earlier index publishes, and only the revocations of the adapters it added. Without an
/// official index the result has sequence 0; with no index at all it is `None`.
pub fn merge_indexes(official: Option<StoreIndex>, extras: Vec<StoreIndex>) -> Option<StoreIndex> {
	if official.is_none() && extras.is_empty() {
		return None;
	}
	let mut merged = official.unwrap_or_else(|| StoreIndex {
		format: 1,
		sequence: 0,
		generated_at: String::new(),
		registry: String::new(),
		adapters: Vec::new(),
		revoked: Vec::new(),
	});
	for adapter in &mut merged.adapters {
		adapter.registry = None;
	}
	let mut taken: BTreeSet<String> = merged.adapters.iter().map(|a| a.id.clone()).collect();
	for extra in extras {
		let added: BTreeSet<String> = extra
			.adapters
			.iter()
			.filter(|a| !taken.contains(&a.id))
			.map(|a| a.id.clone())
			.collect();
		for adapter in extra.adapters {
			if added.contains(&adapter.id) {
				merged.adapters.push(adapter);
			} else {
				tracing::warn!(
					adapter = %adapter.id,
					registry = adapter.registry.as_deref().unwrap_or_default(),
					"another registry already publishes this adapter id; ignoring this one"
				);
			}
		}
		merged
			.revoked
			.extend(extra.revoked.into_iter().filter(|r| added.contains(&r.id)));
		taken.extend(added);
	}
	Some(merged)
}
