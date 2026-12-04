//! `adapters.store.lock`: the lockfile of the installed adapters, to restore them elsewhere.

use std::sync::Arc;

use serde::{Deserialize, Serialize};
use specta::Type;

use super::open;
use crate::{
	context::CoreContext,
	infra::query::{CoreQuery, QueryError, QueryResult},
};

#[derive(Debug, Clone, Default, Serialize, Deserialize, Type)]
pub struct AdapterLockInput {}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct AdapterLockOutput {
	/// `adapters.lock.json` as JSON text: exact version, archive SHA-256, commit, registry and
	/// accepted permissions of every installed adapter. `adapters.store.restore` reads it.
	pub lockfile: String,
	/// How many adapters it lists.
	pub adapters: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AdapterLockQuery;

impl CoreQuery for AdapterLockQuery {
	type Input = AdapterLockInput;
	type Output = AdapterLockOutput;

	fn from_input(_input: Self::Input) -> QueryResult<Self> {
		Ok(Self)
	}

	async fn execute(
		self,
		context: Arc<CoreContext>,
		_session: crate::infra::api::SessionContext,
	) -> QueryResult<Self::Output> {
		let store = open(&context).map_err(QueryError::Internal)?;
		let internal = |e: wing_archive::Error| QueryError::Internal(e.to_string());
		let adapters = store.installed().map_err(internal)?.len() as u32;
		let lockfile = store.lockfile_json().map_err(internal)?;
		Ok(AdapterLockOutput { lockfile, adapters })
	}
}

crate::register_core_query!(AdapterLockQuery, "adapters.store.lock");
