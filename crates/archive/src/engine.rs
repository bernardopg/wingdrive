//! Engine: top-level orchestrator that wires together all subsystems.
//!
//! This is what consumers instantiate. The Engine manages sources (archived data),
//! adapters, search, and the processing pipeline.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use crate::adapter::script::ScriptAdapter;
use crate::adapter::{Adapter, AdapterRegistry, SyncReport};
use crate::embed::EmbeddingModel;
use crate::error::{Error, Result};
use crate::registry::{NewSource, Registry, SourceInfo, SyncPhase, SyncProgress};
use crate::safety::{SafetyModel, SafetyPolicy, Screener, TrustTier};
use crate::search::router::SearchRouter;
use crate::search::{SearchFilter, SearchOutcome};
use crate::source::SourceManager;
use crate::writer::Screened;

/// How often a running sync says how far it is.
const PROGRESS_INTERVAL: Duration = Duration::from_secs(1);
/// Texts the screening reads at once.
const SCREENING_BATCH: usize = 64;

/// Configuration for initializing the engine.
pub struct EngineConfig {
	/// Path to the data directory where sources are stored.
	pub data_dir: PathBuf,
}

/// The top-level archive engine. Holds all subsystems.
pub struct Engine {
	config: EngineConfig,
	registry: Arc<Registry>,
	sources: Arc<SourceManager>,
	adapters: AdapterRegistry,
	search: SearchRouter,
	embedding: Arc<EmbeddingModel>,
	safety: Option<Arc<dyn Screener>>,
	/// How far each running sync is, by source.
	running: Arc<Mutex<HashMap<String, SyncProgress>>>,
	/// One lock for each source, held by whoever writes to it: a verdict must be stored for the
	/// text that was read, not for one that a sync put in its place meanwhile.
	writing: Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
}

/// The progress of one sync, gone when the sync ends, also when it is cancelled.
struct Running {
	source_id: String,
	running: Arc<Mutex<HashMap<String, SyncProgress>>>,
}

impl Running {
	fn set(&self, phase: SyncPhase, done: u64, total: Option<u64>) {
		self.running
			.lock()
			.unwrap_or_else(PoisonError::into_inner)
			.insert(self.source_id.clone(), SyncProgress { phase, done, total });
	}
}

impl Drop for Running {
	fn drop(&mut self) {
		self.running
			.lock()
			.unwrap_or_else(PoisonError::into_inner)
			.remove(&self.source_id);
	}
}

impl Engine {
	/// Create a new engine rooted at the given data directory.
	pub async fn new(config: EngineConfig) -> Result<Self> {
		Self::with_pool_options(config, sqlx::sqlite::SqlitePoolOptions::new()).await
	}

	/// Apply the library's connection policy to the registry and every source.
	pub async fn with_pool_options(
		config: EngineConfig,
		pool_options: sqlx::sqlite::SqlitePoolOptions,
	) -> Result<Self> {
		let data_dir = &config.data_dir;

		// Ensure data directory exists
		std::fs::create_dir_all(data_dir)?;

		// Initialize registry (registry.db)
		let registry_path = data_dir.join("registry.db");
		let registry_url = format!("sqlite:{}?mode=rwc", registry_path.display());
		let pool = pool_options.clone().connect(&registry_url).await?;
		let registry = Arc::new(Registry::new(pool).await?);

		// Initialize source manager
		let sources_dir = data_dir.join("sources");
		std::fs::create_dir_all(&sources_dir)?;
		let sources = Arc::new(SourceManager::with_pool_options(sources_dir, pool_options));

		// Initialize embedding model
		let cache_dir = data_dir.join("models");
		std::fs::create_dir_all(&cache_dir)?;
		let embedding = Arc::new(EmbeddingModel::with_cache_dir(&cache_dir)?);

		// Initialize safety screening model (optional — non-fatal if it fails)
		let models_dir = data_dir.join("models");
		std::fs::create_dir_all(&models_dir)?;
		let safety: Option<Arc<dyn Screener>> = match SafetyModel::new(&models_dir) {
			Ok(model) => {
				tracing::info!(version = model.version(), "safety screening model loaded");
				Some(Arc::new(model))
			}
			Err(e) => {
				tracing::warn!(error = %e, "safety screening model failed to load — records will be marked as 'unscreened'");
				None
			}
		};

		// Initialize search router
		let search = SearchRouter::new(registry.clone(), sources.clone(), embedding.clone());

		// Load adapters from adapters directory
		let adapters = AdapterRegistry::new();
		let adapters_dir = data_dir.join("adapters");
		std::fs::create_dir_all(&adapters_dir)?;
		Self::load_script_adapters(&adapters_dir, &adapters)?;

		let engine = Self {
			config,
			registry,
			sources,
			adapters,
			search,
			embedding,
			safety,
			running: Arc::default(),
			writing: Mutex::default(),
		};
		engine.fail_interrupted_syncs().await?;
		engine.count_items_again().await?;
		Ok(engine)
	}

	/// Use `screener` instead of the built-in safety screening.
	pub fn with_screener(mut self, screener: Arc<dyn Screener>) -> Self {
		self.safety = Some(screener);
		self
	}

	/// Replaces, once, the item counts of 3.20 and earlier: they added comments and other
	/// records that the source's list does not show.
	async fn count_items_again(&self) -> Result<()> {
		if !self.registry.counts_every_model().await? {
			return Ok(());
		}
		for source in self.registry.list_sources().await? {
			match self.sources.item_count(&source.id).await {
				Ok(count) => self.registry.set_item_count(&source.id, count).await?,
				// Its next sync counts it.
				Err(e) => {
					tracing::warn!(source_id = %source.id, error = %e, "cannot count the source's items")
				}
			}
		}
		self.registry.counted_items().await
	}

	/// The lock of a source, see [`Self::writing`].
	fn write_lock(&self, source_id: &str) -> Arc<tokio::sync::Mutex<()>> {
		self.writing
			.lock()
			.unwrap_or_else(PoisonError::into_inner)
			.entry(source_id.to_string())
			.or_default()
			.clone()
	}

	/// How far the sync of a source is; `None` when none runs.
	pub fn progress(&self, source_id: &str) -> Option<SyncProgress> {
		self.running
			.lock()
			.unwrap_or_else(PoisonError::into_inner)
			.get(source_id)
			.copied()
	}

	fn with_progress(&self, mut source: SourceInfo) -> SourceInfo {
		source.progress = self.progress(&source.id);
		source
	}

	/// Mark the syncs a restart cut short as failed.
	///
	/// No sync can be running before the engine exists, so a source still marked as syncing lost
	/// its sync with the previous process and would otherwise wait forever.
	async fn fail_interrupted_syncs(&self) -> Result<()> {
		for source in self.registry.list_sources().await? {
			if source.status == "syncing" {
				tracing::warn!(source_id = %source.id, "the last sync was interrupted");
				self.record_failed_sync(&source.id).await?;
			}
		}
		Ok(())
	}

	/// Mark a source's last sync as failed and count what it holds. `last_synced` keeps the time
	/// of the last sync that finished.
	async fn record_failed_sync(&self, source_id: &str) -> Result<()> {
		let count = match self.sources.item_count(source_id).await {
			Ok(count) => Some(count),
			Err(e) => {
				tracing::warn!(source_id, error = %e, "cannot count the source's items");
				None
			}
		};
		self.registry
			.update_source_status(source_id, "error", count, None)
			.await
	}

	/// Load all script adapters from the adapters directory.
	pub fn load_script_adapters(
		adapters_dir: &std::path::Path,
		registry: &AdapterRegistry,
	) -> Result<()> {
		for entry in std::fs::read_dir(adapters_dir)? {
			let entry = entry?;
			let path = entry.path();
			if path.is_dir() && path.join("adapter.toml").exists() {
				match ScriptAdapter::from_dir(&path) {
					Ok(adapter) => {
						tracing::info!(
							adapter_id = %adapter.id(),
							adapter_name = %adapter.name(),
							"loaded script adapter"
						);
						registry.register(Arc::new(adapter));
					}
					Err(e) => {
						tracing::warn!(
							path = %path.display(),
							error = %e,
							"failed to load adapter"
						);
					}
				}
			}
		}
		Ok(())
	}

	// ── Public API ──────────────────────────────────────────────────────

	/// Access the registry (list sources, data types).
	pub fn registry(&self) -> &Registry {
		&self.registry
	}

	/// Access the source manager.
	pub fn sources(&self) -> &SourceManager {
		&self.sources
	}

	/// Access the search router.
	pub fn search_router(&self) -> &SearchRouter {
		&self.search
	}

	/// Access the embedding model.
	pub fn embedding(&self) -> &EmbeddingModel {
		&self.embedding
	}

	/// Access the adapter registry.
	pub fn adapters(&self) -> &AdapterRegistry {
		&self.adapters
	}

	/// The data directory path.
	pub fn data_dir(&self) -> &std::path::Path {
		&self.config.data_dir
	}

	/// Cross-source search.
	pub async fn search(&self, query: &str, filter: Option<SearchFilter>) -> Result<SearchOutcome> {
		let mut outcome = self.search.search(query, filter).await?;
		for searched in &mut outcome.sources {
			searched.source = self.with_progress(searched.source.clone());
		}
		Ok(outcome)
	}

	/// Create a new source from an adapter and config.
	pub async fn create_source(
		&self,
		name: &str,
		adapter_id: &str,
		config: serde_json::Value,
	) -> Result<SourceInfo> {
		// Find adapter
		let adapter = self
			.adapters
			.get(adapter_id)
			.ok_or_else(|| Error::AdapterNotFound(adapter_id.to_string()))?;

		// Get the adapter's data type
		let data_type = adapter.data_type().to_string();

		// The schema comes from the registered adapter: store installs live outside the library.
		let schema = adapter.schema().cloned().ok_or_else(|| {
			Error::Other(format!(
				"adapter '{adapter_id}' does not declare a record schema"
			))
		})?;

		// Create registry entry — trust tier comes from the adapter
		let trust_tier = adapter.trust_tier();
		let source_info = self
			.registry
			.create_source(&NewSource {
				name: name.to_string(),
				data_type,
				adapter_id: adapter_id.to_string(),
				config,
				trust_tier,
			})
			.await?;

		// Create source folder + database
		self.sources.create(&source_info.id, &schema).await?;

		Ok(source_info)
	}

	/// Delete a source that this library registered: its folder, then its registry entry.
	///
	/// Nothing is deleted for an id the registry does not know. The entry goes last, so a crash
	/// or a file that cannot be removed leaves the source in the list, empty or in part, where
	/// deleting it again finishes the work. The other order would leave the person's data in a
	/// folder that no list shows and no id reaches, and that library backups would still copy.
	pub async fn delete_source(&self, source_id: &str) -> Result<()> {
		let source = self.registry.get_source(source_id).await?;
		self.sources.delete(&source.id).await?;
		self.registry.delete_source(&source.id).await
	}

	/// One source from the registry.
	pub async fn get_source(&self, source_id: &str) -> Result<SourceInfo> {
		let source = self.registry.get_source(source_id).await?;
		Ok(self.with_progress(source))
	}

	/// Rename a source or replace its config. `None` leaves that field as it is.
	pub async fn update_source(
		&self,
		source_id: &str,
		name: Option<&str>,
		config: Option<&serde_json::Value>,
	) -> Result<SourceInfo> {
		self.registry.update_source(source_id, name, config).await
	}

	/// Trigger a sync for a source.
	pub async fn sync(&self, source_id: &str) -> Result<SyncReport> {
		self.sync_with(source_id, serde_json::Map::new()).await
	}

	/// Sync a source with `secrets` added to its stored config for this run only.
	///
	/// Secret config values (tokens, passwords) are kept out of the registry; the caller
	/// reads them from its own encrypted store and hands them over here.
	///
	/// A second sync of the same source waits for the first. While it runs, the source's
	/// `progress` says how far it is and its `item_count` follows what was stored.
	pub async fn sync_with(
		&self,
		source_id: &str,
		secrets: serde_json::Map<String, serde_json::Value>,
	) -> Result<SyncReport> {
		let lock = self.write_lock(source_id);
		let _turn = lock.lock().await;
		let source_info = self.registry.get_source(source_id).await?;
		let running = Running {
			source_id: source_id.to_string(),
			running: self.running.clone(),
		};
		running.set(SyncPhase::Importing, 0, None);
		self.registry
			.update_source_status(source_id, "syncing", None, None)
			.await?;
		let result = self.run_sync(&source_info, secrets, &running).await;
		if !matches!(&result, Ok(report) if report.error.is_none()) {
			self.record_failed_sync(source_id).await?;
		}
		result
	}

	async fn run_sync(
		&self,
		source_info: &SourceInfo,
		secrets: serde_json::Map<String, serde_json::Value>,
		running: &Running,
	) -> Result<SyncReport> {
		let source_id = source_info.id.as_str();

		// Find adapter
		let adapter = self
			.adapters
			.get(&source_info.adapter_id)
			.ok_or_else(|| Error::AdapterNotFound(source_info.adapter_id.clone()))?;

		// Open database with migration check
		let db = if let Some(current_schema) = adapter.schema() {
			let (db, migration_result) = self
				.sources
				.open_with_migration(source_id, current_schema)
				.await?;

			if !migration_result.applied.is_empty() {
				tracing::info!(
					source_id,
					actions = ?migration_result.applied,
					"schema migration applied during sync"
				);
			}

			db
		} else {
			self.sources.open(source_id).await?
		};

		// Build config with secrets resolved at the library level
		let mut config = source_info.config.clone();
		if let Some(obj) = config.as_object_mut() {
			obj.extend(secrets);
		}

		// Inject _data_dir for script adapters
		let data_dir = self.sources.source_dir(source_id)?;
		if let Some(obj) = config.as_object_mut() {
			obj.insert(
				"_data_dir".to_string(),
				serde_json::Value::String(data_dir.to_string_lossy().to_string()),
			);
		}

		let report = self.import(&*adapter, &db, &config, running).await?;

		// Post-sync: screen new records for prompt injection
		if report.error.is_none() {
			match self
				.screen_new_records(source_info, &db, Some(running))
				.await
			{
				Ok(count) if count > 0 => {
					tracing::info!(
						source_id,
						screened = count,
						trust_tier = %source_info.trust_tier,
						mode = %source_info.safety_mode,
						"safety screening after sync"
					);
				}
				Ok(_) => {}
				Err(e) => {
					tracing::warn!(source_id, error = %e, "post-sync safety screening failed (non-fatal)");
				}
			}
		}

		// Post-sync: embed new/updated records
		if report.error.is_none() {
			match self.embed_new_records(source_id, &db).await {
				Ok(count) if count > 0 => {
					tracing::info!(
						source_id,
						embedded = count,
						"generated embeddings after sync"
					);
				}
				Ok(_) => {}
				Err(e) => {
					tracing::warn!(source_id, error = %e, "post-sync embedding failed (non-fatal)");
				}
			}
		}

		if report.error.is_none() {
			let total_count = db.item_count().await?;
			let now = wing_time::now_rfc3339();
			self.registry
				.update_source_status(source_id, "idle", Some(total_count), Some(&now))
				.await?;
		}

		Ok(report)
	}

	/// Runs the adapter, and says once a second how many items the source holds.
	async fn import(
		&self,
		adapter: &dyn Adapter,
		db: &crate::db::SourceDb,
		config: &serde_json::Value,
		running: &Running,
	) -> Result<SyncReport> {
		let mut sync = adapter.sync(db, config);
		let mut tick = tokio::time::interval(PROGRESS_INTERVAL);
		tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
		loop {
			tokio::select! {
				report = &mut sync => return report,
				_ = tick.tick() => {
					// Best effort, no reason to stop the import: the sync counts again when it ends.
					let counted = async {
						let items = db.item_count().await?;
						running.set(SyncPhase::Importing, items as u64, None);
						self.registry.set_item_count(&running.source_id, items).await
					};
					if let Err(e) = counted.await {
						tracing::debug!(error = %e, "items not counted during the sync");
					}
				}
			}
		}
	}

	/// Screens the records that syncs stored without a verdict, and returns how many: those of
	/// models that earlier versions did not screen, and those of a sync that failed or was cut
	/// short. No adapter runs. A source that is syncing is left to its sync.
	pub async fn screen_pending(&self) -> Result<usize> {
		let mut screened = 0;
		for source in self.registry.list_sources().await? {
			let lock = self.write_lock(&source.id);
			let Ok(_turn) = lock.try_lock() else {
				continue;
			};
			let result = async {
				let db = self.open_registered(&source.id).await?;
				self.screen_new_records(&source, &db, None).await
			};
			match result.await {
				Ok(count) => screened += count,
				Err(e) => {
					tracing::warn!(source_id = %source.id, error = %e, "stored records not screened")
				}
			}
		}
		Ok(screened)
	}

	/// Screen the records of every model that have no verdict yet.
	async fn screen_new_records(
		&self,
		source: &SourceInfo,
		db: &crate::db::SourceDb,
		running: Option<&Running>,
	) -> Result<usize> {
		let total = db.unscreened_count().await?;
		if total == 0 {
			return Ok(0);
		}
		let policy = SafetyPolicy {
			mode: source.safety_mode,
			quarantine_threshold: source.quarantine_threshold,
			flag_threshold: source.flag_threshold,
			skip_screening: source.trust_tier == TrustTier::Authored
				&& source.safety_mode != crate::safety::SafetyMode::Strict,
		};
		// Without a screener, or for a source that only the person writes, no text is read.
		let unread = match &self.safety {
			_ if policy.skip_screening => Some("skipped"),
			None => Some("none"),
			Some(_) => None,
		};
		let mut screened = 0;
		let mut writer = db.writer().await?;
		for model in db.schema().models.keys() {
			loop {
				if let Some(running) = running {
					let done = (screened as u64).min(total);
					running.set(SyncPhase::Screening, done, Some(total));
				}
				let count = match (unread, &self.safety) {
					(None, Some(screener)) => {
						Self::screen_batch(&**screener, &policy, source, &mut writer, model).await?
					}
					(version, _) => {
						let version = version.unwrap_or("none");
						writer.mark_unread_as_safe(model, version).await? as usize
					}
				};
				if count == 0 {
					break;
				}
				screened += count;
			}
		}
		writer.finish().await?;
		Ok(screened)
	}

	/// Reads the next records of `model` that wait and stores their verdicts.
	async fn screen_batch(
		screener: &dyn Screener,
		policy: &SafetyPolicy,
		source: &SourceInfo,
		writer: &mut crate::writer::SourceWriter<'_>,
		model: &str,
	) -> Result<usize> {
		let records = writer.unscreened(model, SCREENING_BATCH).await?;
		if records.is_empty() {
			return Ok(0);
		}
		let texts: Vec<String> = records.iter().map(|r| r.content.clone()).collect();
		let verdicts = screener.screen_batch(texts).await?;
		if verdicts.len() != records.len() {
			return Err(Error::Safety(format!(
				"{} verdicts for {} records",
				verdicts.len(),
				records.len()
			)));
		}
		let screened: Vec<Screened<'_>> = records
			.iter()
			.zip(&verdicts)
			.map(|(record, verdict)| Screened {
				id: &record.id,
				score: verdict.score,
				verdict: verdict.verdict_string(policy.quarantine_threshold, policy.flag_threshold),
				version: screener.version(),
			})
			.collect();
		for record in &screened {
			if record.verdict == "quarantined" {
				tracing::warn!(
					source_id = %source.id,
					model,
					record_id = record.id,
					score = record.score,
					trust_tier = %source.trust_tier,
					"record quarantined — suspected prompt injection"
				);
			}
		}
		writer.mark_screened(model, &screened).await?;
		Ok(records.len())
	}

	/// Embed records that are new or updated since their last embedding.
	async fn embed_new_records(&self, source_id: &str, db: &crate::db::SourceDb) -> Result<usize> {
		const BATCH_SIZE: usize = 64;
		let mut total_embedded = 0;

		let lance_dir = self.sources.source_dir(source_id)?.join("embeddings.lance");
		let vector_store = crate::search::vector::VectorStore::open_or_create(&lance_dir).await?;

		loop {
			let records = db.records_needing_embedding(BATCH_SIZE).await?;
			if records.is_empty() {
				break;
			}

			let count = records.len();
			let texts: Vec<String> = records.iter().map(|r| r.content.clone()).collect();

			let embeddings = self.embedding.embed_batch(texts).await?;

			for (record, embedding) in records.iter().zip(embeddings.iter()) {
				if let Err(e) = vector_store
					.upsert(&record.id, &record.content, embedding)
					.await
				{
					tracing::warn!(
						source_id,
						record_id = %record.id,
						error = %e,
						"failed to upsert embedding"
					);
				}
			}

			let ids: Vec<String> = records.iter().map(|r| r.id.clone()).collect();
			db.mark_embedded(&ids).await?;

			total_embedded += count;

			if count < BATCH_SIZE {
				break;
			}
		}

		Ok(total_embedded)
	}

	/// List all sources.
	pub async fn list_sources(&self) -> Result<Vec<SourceInfo>> {
		let sources = self.registry.list_sources().await?;
		Ok(sources
			.into_iter()
			.map(|source| self.with_progress(source))
			.collect())
	}

	/// List items from a source's primary model table.
	pub async fn list_items(
		&self,
		source_id: &str,
		limit: usize,
		offset: usize,
	) -> Result<Vec<crate::db::ItemRow>> {
		let db = self.open_registered(source_id).await?;
		db.list_items(limit, offset).await
	}

	/// Open a source that this library registered.
	///
	/// The id comes from a client. Without the registry, `../` in it would reach the folder of
	/// another library's source, and a folder left behind by a removed source would still answer.
	async fn open_registered(&self, source_id: &str) -> Result<crate::db::SourceDb> {
		let source = self.registry.get_source(source_id).await?;
		self.sources.open(&source.id).await
	}

	/// One record of a source by its id.
	pub async fn get_item(
		&self,
		source_id: &str,
		item_id: &str,
	) -> Result<Option<crate::db::ItemRow>> {
		let db = self.open_registered(source_id).await?;
		db.get_item(item_id).await
	}

	/// The records related to one of a source, see [`crate::db::SourceDb::related`].
	pub async fn related_items(
		&self,
		source_id: &str,
		item_id: &str,
		limit: usize,
		cursor: Option<&str>,
	) -> Result<Option<Vec<crate::related::RelatedGroup>>> {
		let db = self.open_registered(source_id).await?;
		db.related(item_id, limit, cursor).await
	}

	/// Get config fields for an adapter (from its manifest).
	pub fn adapter_config_fields(
		&self,
		adapter_id: &str,
	) -> Result<Vec<crate::adapter::script::ConfigField>> {
		let adapter = self
			.adapters
			.get(adapter_id)
			.ok_or_else(|| Error::AdapterNotFound(adapter_id.to_string()))?;
		Ok(adapter.config_fields().to_vec())
	}

	/// Config field labels in other languages: language, then field key.
	pub fn config_translations(
		&self,
		adapter_id: &str,
	) -> Result<
		std::collections::BTreeMap<
			String,
			std::collections::BTreeMap<String, crate::adapter::script::ConfigFieldTranslation>,
		>,
	> {
		let adapter = self
			.adapters
			.get(adapter_id)
			.ok_or_else(|| Error::AdapterNotFound(adapter_id.to_string()))?;
		Ok(adapter
			.translations()
			.map(|all| {
				all.iter()
					.map(|(lang, text)| (lang.clone(), text.config.clone()))
					.collect()
			})
			.unwrap_or_default())
	}

	/// Config values an adapter suggests for this machine (see `ScriptAdapter::detect`).
	pub async fn detect_config(
		&self,
		adapter_id: &str,
	) -> Result<crate::adapter::script::Suggestions> {
		let adapter = self
			.adapters
			.get(adapter_id)
			.ok_or_else(|| Error::AdapterNotFound(adapter_id.to_string()))?;
		Ok(adapter.detect().await)
	}

	/// Check whether a source adapter directory has changed compared to the installed version.
	pub fn check_adapter_update(
		&self,
		adapter_id: &str,
		source_dir: &std::path::Path,
	) -> Option<bool> {
		let installed_toml = self
			.config
			.data_dir
			.join("adapters")
			.join(adapter_id)
			.join("adapter.toml");
		let source_toml = source_dir.join("adapter.toml");

		if !installed_toml.exists() || !source_toml.exists() {
			return None;
		}

		let installed_content = std::fs::read(&installed_toml).ok()?;
		let source_content = std::fs::read(&source_toml).ok()?;

		let installed_hash = blake3::hash(&installed_content);
		let source_hash = blake3::hash(&source_content);

		Some(installed_hash != source_hash)
	}

	/// List adapters with update-available status.
	pub fn list_adapters_with_updates(
		&self,
		source_adapters_dir: Option<&std::path::Path>,
	) -> Vec<crate::adapter::AdapterInfo> {
		let mut infos = self.adapters.list();

		if let Some(source_dir) = source_adapters_dir {
			for info in &mut infos {
				let adapter_source = source_dir.join(&info.id);
				if let Some(has_update) = self.check_adapter_update(&info.id, &adapter_source) {
					info.update_available = has_update;
				}
			}
		}

		infos
	}

	/// Update an installed adapter from a source directory.
	///
	/// Backs up the installed adapter, copies new files, and re-registers.
	/// Schema migrations happen automatically on next sync.
	pub fn update_adapter(
		&self,
		adapter_id: &str,
		source_dir: &std::path::Path,
	) -> Result<crate::adapter::AdapterUpdateResult> {
		let new_adapter = ScriptAdapter::from_dir(source_dir)?;
		if new_adapter.id() != adapter_id {
			return Err(Error::Other(format!(
				"adapter ID mismatch: expected '{}', got '{}'",
				adapter_id,
				new_adapter.id()
			)));
		}

		let installed_dir = self.config.data_dir.join("adapters").join(adapter_id);
		if !installed_dir.exists() {
			return Err(Error::AdapterNotFound(adapter_id.to_string()));
		}

		// Read old version
		let old_manifest = crate::adapter::script::AdapterManifest::from_file(
			&installed_dir.join("adapter.toml"),
		)?;
		let old_version = old_manifest.adapter.version.clone();
		let new_version = new_adapter.manifest().adapter.version.clone();

		// Schema diff
		let old_schema = ScriptAdapter::from_dir(&installed_dir)?.schema().clone();
		let new_schema = new_adapter.schema().clone();
		let schema_changed = crate::schema::migration::schema_hash(&old_schema)
			!= crate::schema::migration::schema_hash(&new_schema);

		// Backup
		let backup_name = format!("{}.bak.{}", adapter_id, wing_time::backup_suffix());
		let backup_dir = self.config.data_dir.join("adapters").join(&backup_name);
		std::fs::rename(&installed_dir, &backup_dir)?;

		tracing::info!(adapter_id, backup = %backup_dir.display(), "backed up adapter before update");

		// Copy new files (restore backup on failure)
		if let Err(e) = copy_dir_recursive(source_dir, &installed_dir) {
			tracing::error!(adapter_id, error = %e, "update failed, restoring backup");
			if installed_dir.exists() {
				let _ = std::fs::remove_dir_all(&installed_dir);
			}
			std::fs::rename(&backup_dir, &installed_dir)?;
			return Err(e);
		}

		// Re-register
		let adapter = ScriptAdapter::from_dir(&installed_dir)?;
		self.adapters.register(Arc::new(adapter));

		tracing::info!(adapter_id, %old_version, %new_version, schema_changed, "adapter updated");

		Ok(crate::adapter::AdapterUpdateResult {
			adapter_id: adapter_id.to_string(),
			old_version,
			new_version,
			schema_changed,
			backup_path: backup_dir.to_string_lossy().to_string(),
		})
	}

	/// Install a script adapter from a directory path (sideloading).
	pub fn install_adapter(&self, source_dir: &std::path::Path) -> Result<String> {
		let adapter = ScriptAdapter::from_dir(source_dir)?;
		let adapter_id = adapter.id().to_string();

		let dest = self.config.data_dir.join("adapters").join(&adapter_id);
		if dest.exists() {
			return Err(Error::AlreadyExists(format!("adapter: {adapter_id}")));
		}

		copy_dir_recursive(source_dir, &dest)?;

		let adapter = ScriptAdapter::from_dir(&dest)?;
		self.adapters.register(Arc::new(adapter));

		tracing::info!(adapter_id = %adapter_id, "installed adapter");

		Ok(adapter_id)
	}
}

/// Recursively copy a directory.
fn copy_dir_recursive(src: &std::path::Path, dest: &std::path::Path) -> Result<()> {
	std::fs::create_dir_all(dest)?;
	for entry in std::fs::read_dir(src)? {
		let entry = entry?;
		let src_path = entry.path();
		let dest_path = dest.join(entry.file_name());

		if src_path.is_dir() {
			copy_dir_recursive(&src_path, &dest_path)?;
		} else {
			std::fs::copy(&src_path, &dest_path)?;
		}
	}
	Ok(())
}
