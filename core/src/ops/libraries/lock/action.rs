//! Locks an open, password-protected library.
//!
//! The databases of a protected library are always encrypted on disk. While
//! the library is open the daemon holds the password and answers every client.
//! Locking closes it, so the next request needs the password again. It is the
//! counterpart of `libraries.open`, which takes the password.

use std::sync::Arc;

use serde::{Deserialize, Serialize};
use specta::Type;
use uuid::Uuid;

use crate::{
	context::CoreContext,
	infra::action::{error::ActionError, CoreAction},
	library::{LibraryError, LibraryProtection},
};

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct LibraryLockInput {
	pub library_id: Uuid,
}

pub struct LibraryLockAction {
	input: LibraryLockInput,
}

impl CoreAction for LibraryLockAction {
	type Input = LibraryLockInput;
	type Output = LibraryProtection;

	fn from_input(input: Self::Input) -> Result<Self, String> {
		Ok(Self { input })
	}

	async fn execute(self, context: Arc<CoreContext>) -> Result<Self::Output, ActionError> {
		let id = self.input.library_id;
		let libraries = context.libraries().await;
		match libraries.lock_library(id).await {
			Ok(protection) => Ok(protection),
			Err(LibraryError::NotFound(_)) => Err(context.library_unavailable(id).await),
			Err(error @ LibraryError::NotProtected(_)) => Err(ActionError::Validation {
				field: "library_id".to_string(),
				message: error.to_string(),
			}),
			Err(other) => Err(other.into()),
		}
	}

	fn action_kind(&self) -> &'static str {
		"library.lock"
	}
}

crate::register_core_action!(LibraryLockAction, "libraries.lock");
