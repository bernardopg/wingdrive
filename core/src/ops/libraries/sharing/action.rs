//! Records which sharing policy the owner of a library chose.
//!
//! The policy has its own operation instead of a field of
//! `config.library.update`, so that no client changes it as a side effect of
//! saving other settings.

use std::sync::Arc;

use serde::{Deserialize, Serialize};
use specta::Type;
use tracing::info;

use crate::{
	context::CoreContext,
	infra::action::{error::ActionError, LibraryAction},
	library::{sharing::ShareTarget, Library, LibraryProtection, SharingPolicy},
	service::network::protocol::access::changed,
};

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct LibrarySetSharingInput {
	pub policy: SharingPolicy,
}

pub struct LibrarySetSharingAction {
	input: LibrarySetSharingInput,
}

impl LibraryAction for LibrarySetSharingAction {
	type Input = LibrarySetSharingInput;
	type Output = LibraryProtection;

	fn from_input(input: Self::Input) -> Result<Self, String> {
		Ok(Self { input })
	}

	async fn execute(
		self,
		library: Arc<Library>,
		context: Arc<CoreContext>,
	) -> Result<Self::Output, ActionError> {
		let policy = self.input.policy;
		let synced_before = library
			.sharing_gate()
			.check(ShareTarget::PairedDevice)
			.await;
		library
			.update_config(|config| config.settings.sharing = Some(policy))
			.await?;
		info!(library_id = %library.id(), %policy, "Library sharing policy chosen");
		if synced_before.is_err() && policy.allows(ShareTarget::PairedDevice) {
			// The connected devices were refused when they connected. This also asks
			// them for what they changed since.
			changed(&context, &library);
		}
		Ok(library.protection().await)
	}

	fn action_kind(&self) -> &'static str {
		"library.set_sharing"
	}
}

crate::register_library_action!(LibrarySetSharingAction, "libraries.set_sharing");
