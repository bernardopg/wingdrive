//! # Extension Manager
//!
//! Loads extensions from the `extensions` folder of the data directory and keeps their
//! compiled modules. Nothing of a guest stays alive between calls: each one gets a new
//! instance, see [`super::guest`].

use std::{
	collections::HashMap,
	path::{Component, Path, PathBuf},
	sync::Arc,
};

use thiserror::Error;
use tokio::{
	runtime::Handle,
	sync::{Mutex, RwLock},
};

use crate::{context::CoreContext, infra::api::ApiDispatcher};

use super::{
	guest::{Guest, GuestError},
	host_functions::PluginEnv,
	job_control::JobControl,
	job_registry::ExtensionJobRegistry,
	permissions::ExtensionPermissions,
	types::ExtensionManifest,
};

#[derive(Error, Debug)]
pub enum PluginError {
	#[error("Extension '{0}' is not loaded")]
	NotFound(String),

	#[error("Failed to load manifest: {0}")]
	ManifestLoadFailed(String),

	#[error("Failed to compile WASM module: {0}")]
	CompilationFailed(String),

	#[error("Failed to start WASM module: {0}")]
	InstantiationFailed(String),

	#[error("Extension already loaded: {0}")]
	AlreadyLoaded(String),

	#[error("Extension '{0}' has no job export '{1}'")]
	UnknownJob(String, String),

	#[error("I/O error: {0}")]
	Io(#[from] std::io::Error),
}

struct Extension {
	manifest: ExtensionManifest,
	guest: Guest,
	permissions: ExtensionPermissions,
}

/// Manages WASM plugin lifecycle
pub struct PluginManager {
	extensions: RwLock<HashMap<String, Arc<Extension>>>,
	/// Held while an extension loads, so that two loads of one id cannot mix their jobs.
	loading: Mutex<()>,
	plugin_dir: PathBuf,
	core_context: Arc<CoreContext>,
	api_dispatcher: Arc<ApiDispatcher>,
	job_registry: Arc<ExtensionJobRegistry>,
}

/// A job that is ready to run. `call` blocks its thread until the guest returns.
pub(super) struct PreparedJob {
	extension: Arc<Extension>,
	export_fn: String,
	env: PluginEnv,
}

impl PreparedJob {
	pub(super) fn call(self, context_json: &str, state_json: &str) -> Result<i32, GuestError> {
		self.extension
			.guest
			.run_job(self.env, &self.export_fn, context_json, state_json)
	}
}

impl PluginManager {
	/// Create new plugin manager
	pub fn new(
		plugin_dir: PathBuf,
		core_context: Arc<CoreContext>,
		api_dispatcher: Arc<ApiDispatcher>,
	) -> Self {
		Self {
			extensions: RwLock::new(HashMap::new()),
			loading: Mutex::new(()),
			plugin_dir,
			core_context,
			api_dispatcher,
			job_registry: Arc::new(ExtensionJobRegistry::new()),
		}
	}

	/// Get the job registry for extension jobs
	pub fn job_registry(&self) -> Arc<ExtensionJobRegistry> {
		self.job_registry.clone()
	}

	/// Loads an extension from its folder, `<extensions>/<id>/manifest.json` and the WASM
	/// file that the manifest names.
	///
	/// The folder name and the id in the manifest must agree, because jobs and permissions
	/// belong to the id. Compiling takes long, so it runs on a blocking thread. When
	/// `plugin_init` fails, the jobs it registered are removed again.
	pub async fn load_plugin(&self, plugin_id: &str) -> Result<(), PluginError> {
		let _loading = self.loading.lock().await;
		if self.is_loaded(plugin_id).await {
			return Err(PluginError::AlreadyLoaded(plugin_id.to_string()));
		}

		let manifest = self.read_manifest(plugin_id).await?;
		let wasm =
			tokio::fs::read(self.plugin_dir.join(plugin_id).join(&manifest.wasm_file)).await?;
		let permissions =
			ExtensionPermissions::from_manifest(manifest.id.clone(), &manifest.permissions);
		let env = self.env(&manifest.id, &permissions, None);
		let guest = tokio::task::spawn_blocking(move || {
			let guest = Guest::compile(&wasm).map_err(PluginError::CompilationFailed)?;
			guest
				.init(env)
				.map_err(|e| PluginError::InstantiationFailed(e.to_string()))?;
			Ok::<_, PluginError>(guest)
		})
		.await
		.unwrap_or_else(|e| Err(PluginError::InstantiationFailed(e.to_string())));
		let guest = guest.inspect_err(|_| {
			self.job_registry.unregister_extension_jobs(plugin_id);
		})?;

		tracing::info!(extension = plugin_id, version = %manifest.version, "Extension loaded");
		self.extensions.write().await.insert(
			plugin_id.to_string(),
			Arc::new(Extension {
				manifest,
				guest,
				permissions,
			}),
		);
		Ok(())
	}

	async fn read_manifest(&self, plugin_id: &str) -> Result<ExtensionManifest, PluginError> {
		let invalid = |problem: String| PluginError::ManifestLoadFailed(problem);
		// Job names have the form `<id>:<job>`, and the id names a folder.
		if !is_file_name(Path::new(plugin_id)) || plugin_id.contains(':') {
			return Err(invalid(format!("'{plugin_id}' is not an extension id")));
		}
		let path = self.plugin_dir.join(plugin_id).join("manifest.json");
		let json = tokio::fs::read(path)
			.await
			.map_err(|e| invalid(format!("Failed to read manifest: {e}")))?;
		let manifest: ExtensionManifest = serde_json::from_slice(&json)
			.map_err(|e| invalid(format!("Failed to parse manifest: {e}")))?;
		if manifest.id != plugin_id {
			return Err(invalid(format!(
				"the folder '{plugin_id}' holds the extension '{}'",
				manifest.id
			)));
		}
		if !is_file_name(&manifest.wasm_file) {
			return Err(invalid(format!(
				"wasm_file must name a file next to the manifest: {}",
				manifest.wasm_file.display()
			)));
		}
		Ok(manifest)
	}

	fn env(
		&self,
		extension_id: &str,
		permissions: &ExtensionPermissions,
		job: Option<Arc<JobControl>>,
	) -> PluginEnv {
		PluginEnv {
			extension_id: extension_id.to_string(),
			core_context: self.core_context.clone(),
			api_dispatcher: self.api_dispatcher.clone(),
			permissions: permissions.clone(),
			runtime: Handle::current(),
			job_registry: self.job_registry.clone(),
			job,
			memory: None,
		}
	}

	/// Binds a job export to one run. The export must be one that the extension registered,
	/// because the name comes from a stored job row.
	pub(super) async fn prepare_job(
		&self,
		extension_id: &str,
		export_fn: &str,
		control: Arc<JobControl>,
	) -> Result<PreparedJob, PluginError> {
		let extension = self
			.extensions
			.read()
			.await
			.get(extension_id)
			.cloned()
			.ok_or_else(|| PluginError::NotFound(extension_id.to_string()))?;
		if !self.job_registry.has_export(extension_id, export_fn) {
			return Err(PluginError::UnknownJob(
				extension_id.to_string(),
				export_fn.to_string(),
			));
		}
		Ok(PreparedJob {
			env: self.env(extension_id, &extension.permissions, Some(control)),
			extension,
			export_fn: export_fn.to_string(),
		})
	}

	/// Unloads an extension and removes its job types. A job that is running keeps the
	/// module until it ends.
	pub async fn unload_plugin(&self, plugin_id: &str) -> Result<(), PluginError> {
		self.extensions
			.write()
			.await
			.remove(plugin_id)
			.ok_or_else(|| PluginError::NotFound(plugin_id.to_string()))?;
		self.job_registry.unregister_extension_jobs(plugin_id);
		tracing::info!(extension = plugin_id, "Extension unloaded");
		Ok(())
	}

	/// Hot-reload a plugin (for development)
	pub async fn reload_plugin(&self, plugin_id: &str) -> Result<(), PluginError> {
		self.unload_plugin(plugin_id).await?;
		self.load_plugin(plugin_id).await
	}

	pub async fn is_loaded(&self, plugin_id: &str) -> bool {
		self.extensions.read().await.contains_key(plugin_id)
	}

	/// List all loaded plugins
	pub async fn list_plugins(&self) -> Vec<String> {
		self.extensions.read().await.keys().cloned().collect()
	}

	/// Get plugin manifest
	pub async fn get_manifest(&self, plugin_id: &str) -> Option<ExtensionManifest> {
		self.extensions
			.read()
			.await
			.get(plugin_id)
			.map(|extension| extension.manifest.clone())
	}
}

/// Whether the path is one plain name, with no folder, `..` or root in it.
fn is_file_name(path: &Path) -> bool {
	let mut components = path.components();
	matches!(components.next(), Some(Component::Normal(_))) && components.next().is_none()
}
