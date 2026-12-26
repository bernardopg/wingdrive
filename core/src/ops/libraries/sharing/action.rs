//! Records which sharing policy the owner of a library chose.
//!
//! The policy has its own operation instead of a field of
//! `config.library.update`, so that no client changes it as a side effect of
//! saving other settings.

use std::sync::Arc;

use serde::{Deserialize, Serialize};
use specta::Type;
use tracing::{info, warn};

use crate::{
	context::CoreContext,
	infra::action::{error::ActionError, LibraryAction},
	library::{sharing::ShareTarget, Library, LibraryProtection, SharingPolicy},
	service::sync::peer::PeerSync,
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
		_context: Arc<CoreContext>,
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
			if let Some(sync) = library.sync_service() {
				tokio::spawn(catch_up(sync.peer_sync().clone()));
			}
		}
		Ok(library.protection().await)
	}

	fn action_kind(&self) -> &'static str {
		"library.set_sharing"
	}
}

/// Asks connected devices for what they changed while this library did not sync.
///
/// A new connection does this by itself, and here the connection never broke.
async fn catch_up(sync: Arc<PeerSync>) {
	let partners = match sync
		.network()
		.get_connected_sync_partners(sync.library_id(), sync.db())
		.await
	{
		Ok(partners) => partners,
		Err(error) => {
			warn!(%error, "Could not find the devices to sync with");
			return;
		}
	};
	for partner in partners {
		if let Err(error) = sync.exchange_watermarks_and_catchup(partner).await {
			warn!(%partner, %error, "Could not start to sync with a device");
		}
	}
}

crate::register_library_action!(LibrarySetSharingAction, "libraries.set_sharing");
