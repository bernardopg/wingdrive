//! SourceManager: library-scoped wrapper around wing-archive Engine.

use std::{
	future::Future,
	path::PathBuf,
	sync::{
		atomic::{AtomicBool, Ordering},
		Arc, Mutex, PoisonError,
	},
};

use tokio::task::JoinHandle;
use tracing::{info, warn};
use uuid::Uuid;
use wing_archive::{Engine, EngineConfig};

use crate::crypto::key_manager::{KeyManager, KeyManagerError};

/// A config field a user filled wrong, named so the add source form can point at it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigProblem {
	/// The field's `key` in `[[adapter.config]]`.
	pub key: String,
	pub message: String,
}

impl ConfigProblem {
	fn new(key: &str, message: String) -> Self {
		Self {
			key: key.to_string(),
			message,
		}
	}
}

/// Manages archive data sources for a single library.
///
/// Config values of fields the adapter marks `secret` (tokens, passwords) never reach the
/// archive registry, which stores config as plain JSON: they live in the encrypted secret
/// store under [`SourceManager::secret_key`] and join the config only while a sync runs.
pub struct SourceManager {
	engine: Arc<Engine>,
	installed_dir: PathBuf,
	secrets: Arc<KeyManager>,
	library_id: Uuid,
	/// The task of [`Self::screen_pending`].
	screening: Mutex<Option<JoinHandle<()>>>,
	/// Set by [`Self::stop`]: a sync that ends with the library starts no work after it.
	stopped: AtomicBool,
}

impl Drop for SourceManager {
	fn drop(&mut self) {
		if let Some(task) = self.screening_task() {
			task.abort();
		}
	}
}

/// Points at a folder of adapters under development, loaded next to the installed ones.
pub const DEV_ADAPTERS_ENV: &str = "WINGDRIVE_DEV_ADAPTERS";

impl SourceManager {
	/// Create a new source manager rooted at the library's archive directory.
	///
	/// `installed_dir` is where the adapter store installs adapters for every library
	/// (`<data dir>/adapters/installed`); they are registered here so any library can use them.
	pub async fn new(
		library_path: PathBuf,
		installed_dir: PathBuf,
		secrets: Arc<KeyManager>,
		library_id: Uuid,
	) -> Result<Self, String> {
		Self::with_pool_options(
			library_path,
			installed_dir,
			secrets,
			library_id,
			sqlx::sqlite::SqlitePoolOptions::new(),
		)
		.await
	}

	pub(crate) async fn with_pool_options(
		library_path: PathBuf,
		installed_dir: PathBuf,
		secrets: Arc<KeyManager>,
		library_id: Uuid,
		pool_options: sqlx::sqlite::SqlitePoolOptions,
	) -> Result<Self, String> {
		let data_dir = library_path.join("archive");

		let config = EngineConfig {
			data_dir: data_dir.clone(),
		};
		let engine = Engine::with_pool_options(config, pool_options)
			.await
			.map_err(|e| format!("Failed to initialize archive engine: {e}"))?;

		let manager = Self {
			engine: Arc::new(engine),
			installed_dir,
			secrets,
			library_id,
			screening: Mutex::new(None),
			stopped: AtomicBool::new(false),
		};
		manager.reload_installed();
		info!("Source manager initialized at {}", library_path.display());
		Ok(manager)
	}

	/// Screens, in the background, the records that earlier syncs stored without a verdict: those
	/// that WingDrive 3.20 and earlier never screened, and those of a sync that was cut short.
	/// Ends with [`Self::stop`]; the next call goes on where it stopped.
	pub fn screen_pending(&self) {
		if self.stopped.load(Ordering::Acquire) {
			return;
		}
		let earlier = self.screening_task();
		if let Some(earlier) = &earlier {
			earlier.abort();
		}
		let engine = self.engine.clone();
		let library_id = self.library_id;
		let task = tokio::spawn(async move {
			// It lets go of the source it reads when it has ended, not when it is told to. Until
			// then this one would leave that source out.
			if let Some(earlier) = earlier {
				let _ = earlier.await;
			}
			match engine.screen_pending().await {
				Ok(0) => {}
				Ok(screened) => info!(%library_id, screened, "Screened stored source records"),
				Err(e) => warn!(%library_id, error = %e, "Stored source records not screened"),
			}
		});
		*self
			.screening
			.lock()
			.unwrap_or_else(PoisonError::into_inner) = Some(task);
	}

	fn screening_task(&self) -> Option<JoinHandle<()>> {
		self.screening
			.lock()
			.unwrap_or_else(PoisonError::into_inner)
			.take()
	}

	/// Ends the background work and closes the registry, before the library closes.
	pub async fn stop(&self) {
		self.stopped.store(true, Ordering::Release);
		if let Some(task) = self.screening_task() {
			task.abort();
			let _ = task.await;
		}
		self.engine.registry().pool().close().await;
	}

	/// How far the sync of a source is; `None` when none runs.
	pub fn progress(&self, source_id: &str) -> Option<wing_archive::SyncProgress> {
		self.engine.progress(source_id)
	}

	/// Registers the adapters the store installed, and the ones in `WINGDRIVE_DEV_ADAPTERS` when
	/// that variable points at a folder of adapters under development.
	///
	/// Called at start and after every store install or update, so a new version takes effect
	/// without restarting the daemon.
	pub fn reload_installed(&self) {
		let dev_dir = std::env::var_os(DEV_ADAPTERS_ENV).map(PathBuf::from);
		for dir in std::iter::once(self.installed_dir.clone()).chain(dev_dir) {
			if !dir.is_dir() {
				continue;
			}
			if let Err(e) = Engine::load_script_adapters(&dir, self.engine.adapters()) {
				warn!(path = %dir.display(), error = %e, "failed to load adapters");
			}
		}
		self.disable_revoked();
	}

	/// Unloads installed adapters whose version the signed index revokes, so a revoked version
	/// stops running at once instead of waiting for the user to update it.
	fn disable_revoked(&self) {
		let Some(root) = self.installed_dir.parent() else {
			return;
		};
		let Ok(store) = wing_archive::store::Store::open(root.to_path_buf()) else {
			return;
		};
		let (Ok(Some(index)), Ok(installed)) = (store.cached_indexes(), store.installed()) else {
			return;
		};
		for (id, entry) in installed {
			// A revocation covers the adapter its registry publishes, not one with the same id
			// installed from another registry. The official index may revoke an adapter it no
			// longer lists.
			let same_registry = index
				.adapter(&id)
				.map_or(entry.registry.is_none(), |published| {
					published.registry == entry.registry
				});
			if !same_registry {
				continue;
			}
			if let Some(revocation) = index.revocation(&id, &entry.version) {
				warn!(
					adapter = %id,
					version = %entry.version,
					reason = %revocation.reason,
					"adapter version revoked by the store; disabled"
				);
				self.engine.adapters().unregister(&id);
			}
		}
	}

	/// Drops an adapter the store removed, so it no longer appears in this library.
	pub fn unregister_adapter(&self, adapter_id: &str) {
		self.engine.adapters().unregister(adapter_id);
	}

	/// List all sources.
	pub async fn list_sources(&self) -> Result<Vec<wing_archive::SourceInfo>, String> {
		self.engine
			.list_sources()
			.await
			.map_err(|e| format!("Failed to list sources: {e}"))
	}

	/// Create a new source. Secret values go to the secret store, the rest to the registry.
	pub async fn create_source(
		&self,
		name: &str,
		adapter_id: &str,
		mut config: serde_json::Value,
	) -> Result<wing_archive::SourceInfo, String> {
		let secrets = self.take_secrets(adapter_id, &mut config)?;
		let source = self
			.engine
			.create_source(name, adapter_id, config)
			.await
			.map_err(|e| format!("Failed to create source: {e}"))?;
		if let Err(e) = self.store_secrets(&source.id, secrets).await {
			let _ = self.engine.delete_source(&source.id).await;
			return Err(e);
		}
		Ok(source)
	}

	/// Rename a source or change its config.
	///
	/// `config` holds the fields to change; `null` removes a field. A secret field that is
	/// empty or missing keeps its stored value, so a form never has to show a token to save
	/// other changes.
	pub async fn update_source(
		&self,
		source_id: &str,
		name: Option<&str>,
		config: Option<serde_json::Value>,
	) -> Result<wing_archive::SourceInfo, String> {
		let source = self.get_source(source_id).await?;
		let new_config = match config {
			None => None,
			Some(mut changes) => {
				let secrets = self.take_secrets(&source.adapter_id, &mut changes)?;
				self.store_secrets(source_id, secrets).await?;
				let mut merged = source.config.clone();
				if let (Some(merged), Some(changes)) = (merged.as_object_mut(), changes.as_object())
				{
					for (key, value) in changes {
						if value.is_null() {
							merged.remove(key);
						} else {
							merged.insert(key.clone(), value.clone());
						}
					}
				}
				Some(merged)
			}
		};
		self.engine
			.update_source(source_id, name, new_config.as_ref())
			.await
			.map_err(|e| format!("Failed to update source: {e}"))
	}

	/// Delete a source and its stored secrets.
	pub async fn delete_source(&self, source_id: &str) -> Result<(), String> {
		let adapter_id = self.get_source(source_id).await.ok().map(|s| s.adapter_id);
		self.engine
			.delete_source(source_id)
			.await
			.map_err(|e| format!("Failed to delete source: {e}"))?;
		if let Some(adapter_id) = adapter_id {
			for key in self.secret_fields(&adapter_id) {
				let _ = self
					.secrets
					.delete_secret(&self.secret_key(source_id, &key))
					.await;
			}
		}
		Ok(())
	}

	/// Sync a source, with its secrets read from the secret store for this run.
	pub async fn sync_source(&self, source_id: &str) -> Result<wing_archive::SyncReport, String> {
		let report = self
			.sync_source_until(source_id, std::future::pending())
			.await?;
		report.ok_or_else(|| "The sync was stopped".to_string())
	}

	/// Like [`Self::sync_source`], but ends as soon as `stop` completes, and then returns `None`.
	///
	/// The source keeps what was stored and says that its last sync did not finish. The stored
	/// records are screened in the background, so whoever stops a sync does not wait for that.
	pub async fn sync_source_until(
		&self,
		source_id: &str,
		stop: impl Future<Output = ()> + Send,
	) -> Result<Option<wing_archive::SyncReport>, String> {
		let source = self.get_source(source_id).await?;

		// Sources created before secrets left the registry still hold them in plain text.
		let mut config = source.config.clone();
		let legacy = self.take_secrets(&source.adapter_id, &mut config)?;
		if !legacy.is_empty() {
			self.store_secrets(source_id, legacy).await?;
			self.engine
				.update_source(source_id, None, Some(&config))
				.await
				.map_err(|e| format!("Failed to move secrets out of the registry: {e}"))?;
			info!(source_id, "Moved source secrets to the secret store");
		}

		let mut secrets = serde_json::Map::new();
		for key in self.secret_fields(&source.adapter_id) {
			match self
				.secrets
				.get_secret(&self.secret_key(source_id, &key))
				.await
			{
				Ok(bytes) => {
					let value = String::from_utf8(bytes)
						.map_err(|_| format!("Stored secret {key} is not text"))?;
					secrets.insert(key, serde_json::Value::String(value));
				}
				Err(KeyManagerError::KeyNotFound(_)) => {}
				Err(e) => return Err(format!("Failed to read secret {key}: {e}")),
			}
		}

		match self.engine.sync_until(source_id, secrets, stop).await {
			Err(wing_archive::Error::Stopped) => {
				self.screen_pending();
				Ok(None)
			}
			Ok(report) => Ok(Some(report)),
			Err(e) => Err(format!("Failed to sync source: {e}")),
		}
	}

	/// A source's adapter, its config without secrets (legacy plain-text ones are hidden too)
	/// and the secret fields that have a stored value.
	pub async fn source_config(
		&self,
		source_id: &str,
	) -> Result<(String, serde_json::Value, Vec<String>), String> {
		let source = self.get_source(source_id).await?;
		let mut config = source.config.clone();
		let legacy = self.take_secrets(&source.adapter_id, &mut config)?;
		let mut stored = self.stored_secrets(source_id).await?;
		for (key, _) in legacy {
			if !stored.contains(&key) {
				stored.push(key);
			}
		}
		Ok((source.adapter_id, config, stored))
	}

	/// Which secret fields of a source have a stored value.
	pub async fn stored_secrets(&self, source_id: &str) -> Result<Vec<String>, String> {
		let source = self.get_source(source_id).await?;
		let mut stored = Vec::new();
		for key in self.secret_fields(&source.adapter_id) {
			if self
				.secrets
				.get_secret(&self.secret_key(source_id, &key))
				.await
				.is_ok()
			{
				stored.push(key);
			}
		}
		Ok(stored)
	}

	/// Secret store key of one secret config field of a source.
	fn secret_key(&self, source_id: &str, field: &str) -> String {
		format!("source-secret:{}:{source_id}:{field}", self.library_id)
	}

	/// Config fields the adapter marks secret.
	/// Checks the config a user sends for an adapter's source against its manifest: a required
	/// field has a value, a field with a `pattern` matches it, and a `path_type = "folder"` or
	/// `"file"` field names one that exists on this machine. With `only`, just those keys are checked, as an edit that leaves the other
	/// fields alone. Secret fields are left to the secret store.
	pub fn check_config(
		&self,
		adapter_id: &str,
		config: &serde_json::Value,
		only: Option<&[String]>,
	) -> Result<(), ConfigProblem> {
		let Ok(fields) = self.engine.adapter_config_fields(adapter_id) else {
			return Ok(());
		};
		for field in fields {
			if field.secret || only.is_some_and(|keys| !keys.contains(&field.key)) {
				continue;
			}
			let value = config
				.get(&field.key)
				.and_then(|value| value.as_str())
				.map(str::trim)
				.filter(|value| !value.is_empty());
			let Some(value) = value else {
				let missing = config.get(&field.key).is_none_or(|value| {
					value.is_null() || value.as_str().is_some_and(|text| text.trim().is_empty())
				});
				if missing && field.required && field.default.is_none() {
					return Err(ConfigProblem::new(
						&field.key,
						format!("{} is required", field.name),
					));
				}
				continue;
			};
			if !field.fits_pattern(value) {
				return Err(ConfigProblem::new(
					&field.key,
					format!("{}: {value} is not in the expected format", field.name),
				));
			}
			let kind = match field.path_type.as_deref() {
				Some("folder") => "folder",
				Some("file") => "file",
				_ => continue,
			};
			let path = match value.strip_prefix('~') {
				Some(rest) if rest.is_empty() || rest.starts_with('/') => dirs::home_dir()
					.map(|home| home.join(rest.trim_start_matches('/')))
					.unwrap_or_else(|| std::path::PathBuf::from(value)),
				_ => std::path::PathBuf::from(value),
			};
			let fits = path.is_absolute()
				&& if kind == "folder" {
					path.is_dir()
				} else {
					path.is_file()
				};
			if !fits {
				return Err(ConfigProblem::new(
					&field.key,
					format!("{}: {value} is not a {kind} on this device", field.name),
				));
			}
		}
		Ok(())
	}

	fn secret_fields(&self, adapter_id: &str) -> Vec<String> {
		self.engine
			.adapter_config_fields(adapter_id)
			.map(|fields| {
				fields
					.into_iter()
					.filter(|field| field.secret)
					.map(|field| field.key)
					.collect()
			})
			.unwrap_or_default()
	}

	/// Remove the secret fields from `config` and return the non-empty ones.
	fn take_secrets(
		&self,
		adapter_id: &str,
		config: &mut serde_json::Value,
	) -> Result<Vec<(String, String)>, String> {
		let Some(object) = config.as_object_mut() else {
			return Ok(Vec::new());
		};
		let mut taken = Vec::new();
		for key in self.secret_fields(adapter_id) {
			match object.remove(&key) {
				Some(serde_json::Value::String(value)) if !value.is_empty() => {
					taken.push((key, value))
				}
				Some(serde_json::Value::String(_)) | Some(serde_json::Value::Null) | None => {}
				Some(other) => return Err(format!("Secret field {key} must be text, got {other}")),
			}
		}
		Ok(taken)
	}

	async fn store_secrets(
		&self,
		source_id: &str,
		secrets: Vec<(String, String)>,
	) -> Result<(), String> {
		for (key, value) in secrets {
			self.secrets
				.set_secret(&self.secret_key(source_id, &key), value.as_bytes())
				.await
				.map_err(|e| format!("Failed to store secret {key}: {e}"))?;
		}
		Ok(())
	}

	pub(crate) async fn get_source(
		&self,
		source_id: &str,
	) -> Result<wing_archive::SourceInfo, String> {
		self.engine
			.get_source(source_id)
			.await
			.map_err(|e| format!("Failed to read source: {e}"))
	}

	/// List items from a source.
	pub async fn list_items(
		&self,
		source_id: &str,
		limit: usize,
		offset: usize,
	) -> Result<Vec<wing_archive::db::ItemRow>, String> {
		self.list_items_after(source_id, None, limit, offset).await
	}

	/// The items of a source below a position, see
	/// [`wing_archive::db::SourceDb::list_items_after`].
	pub async fn list_items_after(
		&self,
		source_id: &str,
		after: Option<i64>,
		limit: usize,
		offset: usize,
	) -> Result<Vec<wing_archive::db::ItemRow>, String> {
		self.engine
			.list_items_after(source_id, after, limit, offset)
			.await
			.map_err(|e| format!("Failed to list items: {e}"))
	}

	/// One item of a source by its id.
	pub async fn get_item(
		&self,
		source_id: &str,
		item_id: &str,
	) -> Result<Option<wing_archive::db::ItemRow>, String> {
		self.engine
			.get_item(source_id, item_id)
			.await
			.map_err(|e| format!("Failed to read item: {e}"))
	}

	/// The records related to one of a source, grouped by relation; `None` when the source has
	/// no such record.
	pub async fn related_items(
		&self,
		source_id: &str,
		item_id: &str,
		limit: usize,
		cursor: Option<&str>,
	) -> Result<Option<Vec<wing_archive::RelatedGroup>>, String> {
		self.engine
			.related_items(source_id, item_id, limit, cursor)
			.await
			.map_err(|e| format!("Failed to read related items: {e}"))
	}

	/// Searches the items of every source, or of one, for the words in `query`.
	pub async fn search(
		&self,
		query: &str,
		source_id: Option<String>,
		limit: usize,
	) -> Result<wing_archive::SearchOutcome, String> {
		self.engine
			.search(
				query,
				Some(wing_archive::SearchFilter {
					source_id,
					limit: Some(limit),
					..Default::default()
				}),
			)
			.await
			.map_err(|e| format!("Failed to search sources: {e}"))
	}

	/// Adapters registered in this library. Updates come from the adapter store.
	pub fn list_adapters(&self) -> Vec<wing_archive::AdapterInfo> {
		self.engine.list_adapters_with_updates(None)
	}

	/// Reload an adapter whose files changed, such as one in `WINGDRIVE_DEV_ADAPTERS`.
	///
	/// New versions come from the store (`adapters.store.install`), which reloads every library
	/// itself; this re-reads the installed and development folders so an edited adapter takes
	/// effect without restarting the daemon. Its sources migrate their data at their next sync.
	/// This used to refuse every call, so `wing sources reload-adapter` never worked.
	pub fn update_adapter(
		&self,
		adapter_id: &str,
	) -> Result<wing_archive::AdapterUpdateResult, String> {
		let describe = || {
			self.engine.adapters().get(adapter_id).map(|adapter| {
				let schema = adapter
					.schema()
					.map(wing_archive::schema::migration::schema_hash)
					.unwrap_or_default();
				(adapter.version().to_string(), schema)
			})
		};
		let (old_version, old_schema) = describe().ok_or_else(|| {
			format!("No adapter {adapter_id} in this library; install it from the adapter store")
		})?;
		self.reload_installed();
		let (new_version, new_schema) = describe()
			.ok_or_else(|| format!("Adapter {adapter_id} is no longer installed or was revoked"))?;
		Ok(wing_archive::AdapterUpdateResult {
			adapter_id: adapter_id.to_string(),
			old_version,
			new_version,
			schema_changed: old_schema != new_schema,
			backup_path: String::new(),
		})
	}

	/// Get config fields for an adapter.
	pub fn adapter_config_fields(
		&self,
		adapter_id: &str,
	) -> Result<Vec<wing_archive::adapter::script::ConfigField>, String> {
		self.engine
			.adapter_config_fields(adapter_id)
			.map_err(|e| format!("Failed to get adapter config: {e}"))
	}

	/// Config field labels in other languages: language, then field key.
	pub fn config_translations(
		&self,
		adapter_id: &str,
	) -> std::collections::BTreeMap<
		String,
		std::collections::BTreeMap<String, wing_archive::adapter::script::ConfigFieldTranslation>,
	> {
		self.engine
			.config_translations(adapter_id)
			.unwrap_or_default()
	}

	/// Config values the adapter suggests for this machine, keyed by config field.
	pub async fn detect_config(
		&self,
		adapter_id: &str,
	) -> Result<wing_archive::adapter::script::Suggestions, String> {
		self.engine
			.detect_config(adapter_id)
			.await
			.map_err(|e| format!("Failed to detect adapter config: {e}"))
	}

	/// Get the underlying engine.
	pub fn engine(&self) -> &Engine {
		&self.engine
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use serde_json::json;

	const MANIFEST: &str = r#"
[adapter]
id = "fixture"
name = "Fixture"
summary = "Local test adapter"
version = "1.0.0"
author = "WingDrive"
license = "MIT"
contract = 1
platforms = ["linux", "macos", "windows"]

[adapter.runtime]
kind = "python3"
entry = "sync.py"

[[adapter.config]]
key = "token"
name = "Token"
type = "string"
secret = true

[[adapter.config]]
key = "folder"
name = "Folder"
type = "string"

[data_type]
id = "fixture"
name = "Fixture"

[models.note]
fields.title = "string"
fields.body = "text"

[search]
primary_model = "note"
title = "title"
preview = "body"
search_fields = ["title", "body"]
"#;

	/// Log lines written while a test runs, at every level.
	#[derive(Clone, Default)]
	struct CapturedLogs(Arc<std::sync::Mutex<Vec<u8>>>);

	impl std::io::Write for CapturedLogs {
		fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
			self.0.lock().unwrap().extend_from_slice(buf);
			Ok(buf.len())
		}

		fn flush(&mut self) -> std::io::Result<()> {
			Ok(())
		}
	}

	impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for CapturedLogs {
		type Writer = Self;

		fn make_writer(&'a self) -> Self::Writer {
			self.clone()
		}
	}

	/// Files below `dir` whose bytes contain `needle`.
	fn files_containing(dir: &std::path::Path, needle: &[u8]) -> Vec<std::path::PathBuf> {
		let mut found = Vec::new();
		let mut pending = vec![dir.to_path_buf()];
		while let Some(dir) = pending.pop() {
			for entry in std::fs::read_dir(&dir).unwrap() {
				let path = entry.unwrap().path();
				if path.is_dir() {
					pending.push(path);
				} else if std::fs::read(&path)
					.unwrap()
					.windows(needle.len())
					.any(|window| window == needle)
				{
					found.push(path);
				}
			}
		}
		found
	}

	/// Installs the fixture adapter with a sync script that checks the token it receives
	/// and stores only whether it matched, so the source database never holds the token.
	async fn manager_with_checking_adapter(
		root: &std::path::Path,
		expected_token: &str,
	) -> (SourceManager, Arc<KeyManager>) {
		let installed = root.join("installed");
		let adapter = installed.join("fixture");
		std::fs::create_dir_all(&adapter).unwrap();
		std::fs::write(adapter.join("adapter.toml"), MANIFEST).unwrap();
		std::fs::write(
			adapter.join("sync.py"),
			format!(
				"import json, sys\ndata = json.load(sys.stdin)\nok = data['config'].get('token') == {expected_token:?}\nprint(json.dumps({{'upsert': 'note', 'external_id': 'token', 'fields': {{'title': 'token', 'body': 'received' if ok else 'missing'}}}}))\n"
			),
		)
		.unwrap();
		let keys = Arc::new(
			KeyManager::new_with_fallback(root.to_path_buf(), Some(root.join("device.key")))
				.unwrap(),
		);
		let manager = SourceManager::new(
			root.join("library"),
			installed,
			keys.clone(),
			Uuid::new_v4(),
		)
		.await
		.unwrap();
		(manager, keys)
	}

	/// Runs alone in a child process with a global subscriber. A scoped subscriber
	/// (`set_default`) misses events while other tests run in parallel: tracing caches each
	/// callsite's interest for the whole process, and a callsite first hit on a thread without
	/// a subscriber can stay silent, so the check saw no logs at all on CI.
	#[test]
	fn secrets_reach_the_adapter_but_not_the_source_database_or_logs() {
		const CHILD: &str = "WING_TEST_SECRETS_LOG_CHECK";
		const TOKEN: &str = "synthetic-token-7f3a9c";
		if std::env::var_os(CHILD).is_none() {
			let output = std::process::Command::new(std::env::current_exe().unwrap())
				.args([
					"data::manager::tests::secrets_reach_the_adapter_but_not_the_source_database_or_logs",
					"--exact",
					"--test-threads=1",
				])
				.env(CHILD, "1")
				.output()
				.unwrap();
			assert!(
				output.status.success(),
				"the check failed in its own process:\n{}",
				String::from_utf8_lossy(&output.stdout)
			);
			return;
		}

		let logs = CapturedLogs::default();
		let subscriber = tracing_subscriber::fmt()
			.with_max_level(tracing::Level::TRACE)
			.with_writer(logs.clone())
			.with_ansi(false)
			.finish();
		tracing::subscriber::set_global_default(subscriber).unwrap();

		tokio::runtime::Builder::new_current_thread()
			.enable_all()
			.build()
			.unwrap()
			.block_on(async {
				let temp = tempfile::tempdir().unwrap();
				let (manager, _keys) = manager_with_checking_adapter(temp.path(), TOKEN).await;
				let source = manager
					.create_source(
						"Checked",
						"fixture",
						json!({"token": TOKEN, "folder": "one"}),
					)
					.await
					.unwrap();
				manager
					.update_source(&source.id, None, Some(json!({"token": TOKEN})))
					.await
					.unwrap();
				let report = manager.sync_source(&source.id).await.unwrap();
				assert_eq!(report.error, None);

				let items = manager.list_items(&source.id, 10, 0).await.unwrap();
				assert_eq!(items[0].preview.as_deref(), Some("received"));
				assert_eq!(
					files_containing(&temp.path().join("library"), TOKEN.as_bytes()),
					Vec::<std::path::PathBuf>::new(),
					"the token was written to the library's files"
				);
				let logs = String::from_utf8(logs.0.lock().unwrap().clone()).unwrap();
				assert!(!logs.is_empty(), "the subscriber captured nothing");
				assert!(!logs.contains(TOKEN), "the token reached the logs:\n{logs}");
			});
	}

	/// A wrong folder or a missing required field is refused before the source exists, with the
	/// field named, instead of failing at the first sync.
	#[tokio::test]
	async fn config_checks_name_the_field_a_user_filled_wrong() {
		let temp = tempfile::tempdir().unwrap();
		let installed = temp.path().join("installed");
		let adapter = installed.join("fixture");
		std::fs::create_dir_all(&adapter).unwrap();
		let manifest = MANIFEST.replace(
			"key = \"folder\"\nname = \"Folder\"\ntype = \"string\"",
			"key = \"folder\"\nname = \"Folder\"\ntype = \"string\"\npath_type = \"folder\"\nrequired = true",
		);
		let manifest = manifest.replace(
			"[data_type]",
			"[[adapter.config]]\nkey = \"username\"\nname = \"User name\"\npattern = '[A-Za-z0-9]+(-[A-Za-z0-9]+)*'\n\n[data_type]",
		);
		assert!(manifest.contains("path_type"));
		std::fs::write(adapter.join("adapter.toml"), manifest).unwrap();
		std::fs::write(adapter.join("sync.py"), "").unwrap();
		let keys = Arc::new(
			KeyManager::new_with_fallback(temp.path().to_path_buf(), Some(temp.path().join("k")))
				.unwrap(),
		);
		let manager =
			SourceManager::new(temp.path().join("library"), installed, keys, Uuid::new_v4())
				.await
				.unwrap();

		let problem = |config| manager.check_config("fixture", &config, None).unwrap_err();
		assert_eq!(
			problem(json!({})),
			ConfigProblem::new("folder", "Folder is required".to_string())
		);
		assert_eq!(
			problem(json!({"folder": "  "})).message,
			"Folder is required"
		);
		assert_eq!(
			problem(json!({"folder": "/does/not/exist"})).message,
			"Folder: /does/not/exist is not a folder on this device"
		);
		let file = temp.path().join("note.md");
		std::fs::write(&file, "").unwrap();
		assert!(problem(json!({"folder": file}))
			.message
			.ends_with("is not a folder on this device"));
		assert!(problem(json!({"folder": "relative/notes"}))
			.message
			.contains("is not a folder"));

		let folder = temp.path().display().to_string();
		manager
			.check_config("fixture", &json!({"folder": folder}), None)
			.unwrap();
		// A field with a `pattern` takes only values it matches whole; an empty optional one is
		// left alone.
		assert_eq!(
			problem(json!({"folder": folder, "username": "bernardo pg"})),
			ConfigProblem::new(
				"username",
				"User name: bernardo pg is not in the expected format".to_string()
			)
		);
		assert_eq!(
			problem(json!({"folder": folder, "username": "github.com/octocat"})).key,
			"username"
		);
		for username in ["octo-cat", " bernardopg ", ""] {
			manager
				.check_config(
					"fixture",
					&json!({"folder": folder, "username": username}),
					None,
				)
				.unwrap();
		}
		// An edit checks only the fields it changes, and never the secret ones.
		manager
			.check_config(
				"fixture",
				&json!({"token": "x"}),
				Some(&["token".to_string()]),
			)
			.unwrap();
		assert_eq!(
			manager
				.check_config(
					"fixture",
					&json!({"folder": "/nope"}),
					Some(&["folder".to_string()])
				)
				.unwrap_err()
				.key,
			"folder"
		);
		// An adapter that is not installed leaves the check to the engine.
		manager.check_config("missing", &json!({}), None).unwrap();
	}

	#[tokio::test]
	async fn sync_moves_plain_text_secrets_out_of_the_registry() {
		const TOKEN: &str = "synthetic-legacy-token";
		let temp = tempfile::tempdir().unwrap();
		let (manager, keys) = manager_with_checking_adapter(temp.path(), TOKEN).await;
		// A source created before secrets left the registry.
		let source = manager
			.engine()
			.create_source(
				"Legacy",
				"fixture",
				json!({"token": TOKEN, "folder": "one"}),
			)
			.await
			.unwrap();
		assert_eq!(source.config["token"], TOKEN);
		let (_, config, stored) = manager.source_config(&source.id).await.unwrap();
		assert_eq!(config, json!({"folder": "one"}));
		assert_eq!(stored, vec!["token"]);

		let report = manager.sync_source(&source.id).await.unwrap();
		assert_eq!(report.error, None);
		let items = manager.list_items(&source.id, 10, 0).await.unwrap();
		assert_eq!(items[0].preview.as_deref(), Some("received"));
		let migrated = manager.get_source(&source.id).await.unwrap();
		assert_eq!(migrated.config, json!({"folder": "one"}));
		assert_eq!(
			keys.get_secret(&manager.secret_key(&source.id, "token"))
				.await
				.unwrap(),
			TOKEN.as_bytes()
		);
	}

	/// The library search reaches every source, finds nothing in a library without sources,
	/// and stops returning a source's items once the source is removed.
	#[tokio::test]
	async fn search_spans_sources_and_forgets_removed_ones() {
		let temp = tempfile::tempdir().unwrap();
		let installed = temp.path().join("installed");
		let adapter = installed.join("fixture");
		std::fs::create_dir_all(&adapter).unwrap();
		std::fs::write(adapter.join("adapter.toml"), MANIFEST).unwrap();
		std::fs::write(
			adapter.join("sync.py"),
			"import json, sys\nfolder = json.load(sys.stdin)['config']['folder']\nprint(json.dumps({'upsert': 'note', 'external_id': folder, 'fields': {'title': 'Note from ' + folder, 'body': 'The harness plan for ' + folder}}))\n",
		)
		.unwrap();
		let keys = Arc::new(
			KeyManager::new_with_fallback(temp.path().to_path_buf(), Some(temp.path().join("k")))
				.unwrap(),
		);
		let manager =
			SourceManager::new(temp.path().join("library"), installed, keys, Uuid::new_v4())
				.await
				.unwrap();
		assert!(manager
			.search("harness", None, 10)
			.await
			.unwrap()
			.results
			.is_empty());

		let mut sources = Vec::new();
		for (name, folder) in [("Vault", "vault"), ("Issues", "issues")] {
			let source = manager
				.create_source(name, "fixture", json!({"folder": folder}))
				.await
				.unwrap();
			assert_eq!(manager.sync_source(&source.id).await.unwrap().error, None);
			sources.push(source);
		}

		let hits = manager.search("harness", None, 10).await.unwrap().results;
		let mut found: Vec<_> = hits
			.iter()
			.map(|hit| (hit.source_name.as_str(), hit.external_id.as_str()))
			.collect();
		found.sort();
		assert_eq!(found, [("Issues", "issues"), ("Vault", "vault")]);
		assert!(hits.iter().all(|hit| hit.adapter_id == "fixture"));
		let hit = &hits[0];
		let item = manager
			.get_item(&hit.source_id, &hit.id)
			.await
			.unwrap()
			.unwrap();
		assert_eq!(item.title, hit.title);

		let one = manager
			.search("harness", Some(sources[0].id.clone()), 10)
			.await
			.unwrap()
			.results;
		assert_eq!(one.len(), 1);
		assert_eq!(one[0].source_id, sources[0].id);
		assert_eq!(
			manager
				.search("harness", None, 1)
				.await
				.unwrap()
				.results
				.len(),
			1
		);

		manager.delete_source(&sources[1].id).await.unwrap();
		let hits = manager.search("harness", None, 10).await.unwrap().results;
		assert_eq!(hits.len(), 1);
		assert_eq!(hits[0].source_name, "Vault");
	}

	#[tokio::test]
	async fn source_lifecycle_keeps_secrets_out_of_registry() {
		let temp = tempfile::tempdir().unwrap();
		let installed = temp.path().join("installed");
		let adapter = installed.join("fixture");
		std::fs::create_dir_all(&adapter).unwrap();
		std::fs::write(adapter.join("adapter.toml"), MANIFEST).unwrap();
		std::fs::write(adapter.join("sync.py"), "import json, sys\ndata = json.load(sys.stdin)\nprint(json.dumps({'upsert': 'note', 'external_id': 'input', 'fields': {'title': 'input', 'body': json.dumps(data['config'])}}))\n").unwrap();
		let keys = Arc::new(
			KeyManager::new_with_fallback(
				temp.path().to_path_buf(),
				Some(temp.path().join("device.key")),
			)
			.unwrap(),
		);
		let manager = SourceManager::new(
			temp.path().join("library"),
			installed,
			keys.clone(),
			Uuid::new_v4(),
		)
		.await
		.unwrap();
		assert!(manager
			.list_adapters()
			.iter()
			.any(|adapter| adapter.id == "fixture"));
		assert_eq!(manager.adapter_config_fields("fixture").unwrap().len(), 2);
		let source = manager
			.create_source(
				"First",
				"fixture",
				json!({"token":"synthetic-token", "folder":"one", "remove":"yes"}),
			)
			.await
			.unwrap();
		assert_eq!(source.config, json!({"folder":"one", "remove":"yes"}));
		assert_eq!(manager.list_sources().await.unwrap().len(), 1);
		let (adapter_id, config, stored) = manager.source_config(&source.id).await.unwrap();
		assert_eq!(adapter_id, "fixture");
		assert_eq!(config, source.config);
		assert_eq!(stored, vec!["token"]);
		let updated = manager
			.update_source(
				&source.id,
				Some("Renamed"),
				Some(json!({"token":"", "folder":"two", "remove":null})),
			)
			.await
			.unwrap();
		assert_eq!(updated.name, "Renamed");
		assert_eq!(updated.config, json!({"folder":"two"}));
		assert_eq!(
			keys.get_secret(&manager.secret_key(&source.id, "token"))
				.await
				.unwrap(),
			b"synthetic-token"
		);
		assert!(manager
			.update_source(&source.id, None, Some(json!({"token":42})))
			.await
			.unwrap_err()
			.contains("must be text"));
		assert_eq!(
			manager.list_items(&source.id, 10, 0).await.unwrap().len(),
			0
		);
		let report = manager.sync_source(&source.id).await.unwrap();
		assert_eq!(report.error, None);
		let items = manager.list_items(&source.id, 10, 0).await.unwrap();
		assert_eq!(items.len(), 1);
		let received: serde_json::Value =
			serde_json::from_str(items[0].preview.as_deref().unwrap()).unwrap();
		assert_eq!(
			received,
			json!({"token": "synthetic-token", "folder": "two"})
		);
		manager.delete_source(&source.id).await.unwrap();
		assert!(manager.list_sources().await.unwrap().is_empty());
		assert!(keys
			.get_secret(&manager.secret_key(&source.id, "token"))
			.await
			.is_err());
		assert!(manager.source_config(&source.id).await.is_err());
		manager.unregister_adapter("fixture");
		assert!(!manager
			.list_adapters()
			.iter()
			.any(|adapter| adapter.id == "fixture"));
		assert!(manager
			.update_adapter("fixture")
			.unwrap_err()
			.contains("adapter store"));
	}

	/// Keeps its thread busy with the first question until `answer` sends, as a model that
	/// computes does, and answers the others at once.
	struct BusyAtFirst {
		asked: std::sync::atomic::AtomicUsize,
		waiting: tokio::sync::Notify,
		answer: std::sync::Mutex<std::sync::mpsc::Receiver<()>>,
	}

	impl wing_archive::Screener for BusyAtFirst {
		fn version(&self) -> &str {
			"busy at first"
		}

		fn screen_batch<'a>(
			&'a self,
			texts: Vec<String>,
		) -> std::pin::Pin<
			Box<
				dyn Future<Output = wing_archive::Result<Vec<wing_archive::SafetyVerdict>>>
					+ Send
					+ 'a,
			>,
		> {
			Box::pin(async move {
				if self.asked.fetch_add(1, Ordering::Relaxed) == 0 {
					self.waiting.notify_one();
					let _ = self.answer.lock().unwrap().recv();
				}
				let safe = wing_archive::SafetyVerdict {
					score: 0,
					is_malicious: false,
				};
				Ok(vec![safe; texts.len()])
			})
		}
	}

	/// A sync that is cancelled starts the screening again. The source that the earlier one was
	/// reading must not be skipped because that one has not let go of it yet.
	#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
	async fn a_screening_that_starts_again_reads_the_source_it_was_reading() {
		let temp = tempfile::tempdir().unwrap();
		let installed = temp.path().join("installed");
		let adapter = installed.join("fixture");
		std::fs::create_dir_all(&adapter).unwrap();
		std::fs::write(adapter.join("adapter.toml"), MANIFEST).unwrap();
		std::fs::write(adapter.join("sync.py"), "").unwrap();
		let keys = Arc::new(
			KeyManager::new_with_fallback(temp.path().to_path_buf(), Some(temp.path().join("k")))
				.unwrap(),
		);
		let library = temp.path().join("library");
		let mut manager = SourceManager::new(library.clone(), installed, keys, Uuid::new_v4())
			.await
			.unwrap();
		let config = json!({"folder": "one"});
		let source = manager.create_source("One", "fixture", config).await;
		let source = source.unwrap();
		let (answer, question) = std::sync::mpsc::channel();
		let screener = Arc::new(BusyAtFirst {
			asked: Default::default(),
			waiting: Default::default(),
			answer: std::sync::Mutex::new(question),
		});
		let engine = Engine::new(EngineConfig {
			data_dir: library.join("archive"),
		});
		let engine = engine.await.unwrap().with_screener(screener.clone());
		manager.engine = Arc::new(engine);
		let db = manager.engine.sources().open(&source.id).await.unwrap();
		let fields = json!({"title": "Plan"});
		db.upsert("note", "1", &fields).await.unwrap();

		let soon = std::time::Duration::from_secs(10);
		manager.screen_pending();
		tokio::time::timeout(soon, screener.waiting.notified())
			.await
			.expect("the first screening reads the source");
		manager.screen_pending();
		let mut second = manager.screening_task().unwrap();
		// One that does not wait for the first ends here, without the source.
		let moment = std::time::Duration::from_millis(300);
		let ended = tokio::time::timeout(moment, &mut second).await;
		answer.send(()).unwrap();
		if ended.is_err() {
			tokio::time::timeout(soon, second)
				.await
				.expect("the second screening ends")
				.unwrap();
		}
		assert_eq!(db.unscreened_count().await.unwrap(), 0);
	}
}
