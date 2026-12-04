//! `adapters.store.install`: installs or updates one adapter from the store.

use std::sync::Arc;

use serde::{Deserialize, Serialize};
use specta::Type;

use wing_archive::store::{Store, StoreIndex};

use super::{
	current_index, download_archive, index_url_for, open, reload_libraries, StorePermissions,
};
use crate::{
	context::CoreContext,
	infra::action::{error::ActionError, CoreAction},
};

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct InstallAdapterInput {
	pub id: String,
	/// The user saw the permissions the adapter asks for and accepted them. Required when the
	/// adapter declares any, and again when an update asks for more.
	#[serde(default)]
	pub accept_permissions: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct InstallAdapterOutput {
	pub id: String,
	pub version: String,
	/// The version this install replaced, when it was an update.
	pub previous_version: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InstallAdapterAction {
	input: InstallAdapterInput,
}

impl CoreAction for InstallAdapterAction {
	type Input = InstallAdapterInput;
	type Output = InstallAdapterOutput;

	fn from_input(input: Self::Input) -> Result<Self, String> {
		if input.id.trim().is_empty() {
			return Err("Adapter id cannot be empty".to_string());
		}
		Ok(Self { input })
	}

	async fn execute(self, context: Arc<CoreContext>) -> Result<Self::Output, ActionError> {
		let store = open(&context).map_err(ActionError::Internal)?;
		let index = current_index(&store).await.map_err(ActionError::Internal)?;
		let output = install_from_index(
			&store,
			&index,
			self.input.id.trim(),
			self.input.accept_permissions,
		)
		.await?;
		reload_libraries(&context, None).await;
		Ok(output)
	}

	fn action_kind(&self) -> &'static str {
		"adapters.store.install"
	}
}

crate::register_core_action!(InstallAdapterAction, "adapters.store.install");

/// Installs or updates `id` from `index`: refuses a revoked version, an adapter for another
/// system and permissions the user has not accepted, then downloads, verifies and unpacks it.
/// The caller reloads the libraries.
pub(super) async fn install_from_index(
	store: &Store,
	index: &StoreIndex,
	id: &str,
	accept_permissions: bool,
) -> Result<InstallAdapterOutput, ActionError> {
	let adapter = index.adapter(id).ok_or_else(|| ActionError::Validation {
		field: "id".to_string(),
		message: format!("{id} is not in the adapter store"),
	})?;
	if let Some(revocation) = index.revocation(id, &adapter.version) {
		return Err(ActionError::Internal(format!(
			"{id} {} is revoked: {}",
			adapter.version, revocation.reason
		)));
	}
	if !adapter.supports_this_platform() {
		return Err(ActionError::Internal(format!(
			"{id} does not run on {}",
			wing_archive::store::current_os()
		)));
	}

	let installed = store
		.installed()
		.map_err(|e| ActionError::Internal(e.to_string()))?
		.remove(id);
	if let Some(entry) = &installed {
		if entry.registry != adapter.registry {
			return Err(ActionError::Internal(format!(
				"{id} is installed from {}; remove it before installing the one from {}",
				entry
					.registry
					.as_deref()
					.unwrap_or(wing_archive::store::OFFICIAL_REGISTRY),
				adapter
					.registry
					.as_deref()
					.unwrap_or(wing_archive::store::OFFICIAL_REGISTRY)
			)));
		}
	}
	let asked = StorePermissions::from(&adapter.permissions);
	let needs_consent = match &installed {
		None => !asked.is_empty(),
		Some(_) => store
			.updates(index)
			.map_err(|e| ActionError::Internal(e.to_string()))?
			.iter()
			.any(|u| u.id == id && u.new_permissions),
	};
	if needs_consent && !accept_permissions {
		return Err(ActionError::Validation {
			field: "accept_permissions".to_string(),
			message: format!(
				"{id} asks for permissions (read: {:?}, network: {:?}, secrets: {:?}, tools: {:?}); accept them to install",
				asked.read, asked.network, asked.secrets, asked.tools
			),
		});
	}

	let index_url = index_url_for(store, adapter).map_err(ActionError::Internal)?;
	let archive = download_archive(adapter, &index_url)
		.await
		.map_err(ActionError::Internal)?;
	let entry = store
		.install(adapter, &archive)
		.map_err(|e| ActionError::Internal(e.to_string()))?;
	Ok(InstallAdapterOutput {
		id: id.to_string(),
		version: entry.version,
		previous_version: installed.map(|e| e.version),
	})
}
