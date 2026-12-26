//! Reports what protects each library: encryption on disk, whether it is open
//! in this daemon, and its sharing policy.
//!
//! A core query, because a locked library cannot answer for itself.

use std::sync::Arc;

use serde::{Deserialize, Serialize};
use specta::Type;
use uuid::Uuid;

use crate::{
	context::CoreContext,
	infra::query::{CoreQuery, QueryError, QueryResult},
	library::LibraryProtection,
};

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct LibraryProtectionInput {
	/// One library, or every library this daemon knows.
	#[serde(default)]
	pub library_id: Option<Uuid>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct LibraryProtectionQuery {
	input: LibraryProtectionInput,
}

impl CoreQuery for LibraryProtectionQuery {
	type Input = LibraryProtectionInput;
	type Output = Vec<LibraryProtection>;

	fn from_input(input: Self::Input) -> QueryResult<Self> {
		Ok(Self { input })
	}

	async fn execute(
		self,
		context: Arc<CoreContext>,
		_session: crate::infra::api::SessionContext,
	) -> QueryResult<Self::Output> {
		let libraries = context.libraries().await;
		let Some(id) = self.input.library_id else {
			return libraries
				.protection()
				.await
				.map_err(|e| QueryError::Internal(e.to_string()));
		};
		// The sidecar routes ask this for every preview, so an open library does
		// not cost a walk through the libraries folder.
		if let Some(library) = libraries.get_library(id).await {
			return Ok(vec![library.protection().await]);
		}
		libraries
			.protection()
			.await
			.map_err(|e| QueryError::Internal(e.to_string()))?
			.into_iter()
			.find(|library| library.library_id == id)
			.map(|library| vec![library])
			.ok_or(QueryError::LibraryNotFound(id))
	}
}

crate::register_core_query!(LibraryProtectionQuery, "libraries.protection");
