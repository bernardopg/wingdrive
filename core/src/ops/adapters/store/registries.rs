//! `adapters.store.registries.*`: extra adapter registries, each with its own signing key.
//!
//! None is configured by default. Adding one does not download anything; the next
//! `adapters.store.refresh` fetches it next to the official registry.

use std::sync::Arc;

use serde::{Deserialize, Serialize};
use specta::Type;
use wing_archive::store::ExtraRegistry;

use super::open;
use crate::{
	context::CoreContext,
	infra::{
		action::{error::ActionError, CoreAction},
		query::{CoreQuery, QueryError, QueryResult},
	},
};

/// One extra registry as clients show it.
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct RegistryInfo {
	pub name: String,
	pub url: String,
	/// The base64 line of its minisign public key.
	pub public_key: String,
	/// Sequence of its last accepted index, or `None` before the first refresh.
	pub sequence: Option<u32>,
	/// Adapters its last accepted index publishes.
	pub adapters: u32,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, Type)]
pub struct ListRegistriesInput {}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ListRegistriesQuery;

impl CoreQuery for ListRegistriesQuery {
	type Input = ListRegistriesInput;
	type Output = Vec<RegistryInfo>;

	fn from_input(_input: Self::Input) -> QueryResult<Self> {
		Ok(Self)
	}

	async fn execute(
		self,
		context: Arc<CoreContext>,
		_session: crate::infra::api::SessionContext,
	) -> QueryResult<Self::Output> {
		let store = open(&context).map_err(QueryError::Internal)?;
		let registries = store
			.registries()
			.map_err(|e| QueryError::Internal(e.to_string()))?;
		Ok(registries
			.into_iter()
			.map(|registry| {
				let cached = store.cached_registry_index(&registry.name).ok().flatten();
				RegistryInfo {
					sequence: cached
						.as_ref()
						.map(|i| i.sequence.min(u32::MAX as u64) as u32),
					adapters: cached.map(|i| i.adapters.len() as u32).unwrap_or(0),
					public_key: registry
						.public_key
						.lines()
						.last()
						.unwrap_or_default()
						.trim()
						.to_string(),
					name: registry.name,
					url: registry.url,
				}
			})
			.collect())
	}
}

crate::register_core_query!(ListRegistriesQuery, "adapters.store.registries.list");

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct AddRegistryInput {
	pub name: String,
	/// URL of its `index.json` (https, or http on this machine).
	pub url: String,
	/// Its minisign public key: the `.pub` file or its base64 line.
	pub public_key: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct RegistryChangeOutput {
	pub name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AddRegistryAction {
	registry: ExtraRegistry,
}

impl CoreAction for AddRegistryAction {
	type Input = AddRegistryInput;
	type Output = RegistryChangeOutput;

	fn from_input(input: Self::Input) -> Result<Self, String> {
		let registry = ExtraRegistry {
			name: input.name.trim().to_string(),
			url: input.url.trim().to_string(),
			public_key: input.public_key.trim().to_string(),
		};
		registry.validate().map_err(|e| e.to_string())?;
		Ok(Self { registry })
	}

	async fn execute(self, context: Arc<CoreContext>) -> Result<Self::Output, ActionError> {
		let store = open(&context).map_err(ActionError::Internal)?;
		let name = self.registry.name.clone();
		store
			.add_registry(self.registry)
			.map_err(|e| ActionError::Internal(e.to_string()))?;
		Ok(RegistryChangeOutput { name })
	}

	fn action_kind(&self) -> &'static str {
		"adapters.store.registries.add"
	}
}

crate::register_core_action!(AddRegistryAction, "adapters.store.registries.add");

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct RemoveRegistryInput {
	pub name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RemoveRegistryAction {
	input: RemoveRegistryInput,
}

impl CoreAction for RemoveRegistryAction {
	type Input = RemoveRegistryInput;
	type Output = RegistryChangeOutput;

	fn from_input(input: Self::Input) -> Result<Self, String> {
		if input.name.trim().is_empty() {
			return Err("Registry name cannot be empty".to_string());
		}
		Ok(Self { input })
	}

	async fn execute(self, context: Arc<CoreContext>) -> Result<Self::Output, ActionError> {
		let store = open(&context).map_err(ActionError::Internal)?;
		let name = self.input.name.trim().to_string();
		store
			.remove_registry(&name)
			.map_err(|e| ActionError::Internal(e.to_string()))?;
		Ok(RegistryChangeOutput { name })
	}

	fn action_kind(&self) -> &'static str {
		"adapters.store.registries.remove"
	}
}

crate::register_core_action!(RemoveRegistryAction, "adapters.store.registries.remove");
