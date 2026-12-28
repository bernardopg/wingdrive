//! # What another device may see
//!
//! The operations behind the question at the end of a pairing, the device page,
//! the page of a library, and `wing access`. They change signed records and the
//! choices of this device; `library::access` decides what those mean.
//!
//! A change reaches the other devices of the library by itself when they are
//! connected, and otherwise when they connect again.

mod change;
mod view;

pub use change::*;
pub use view::*;

use std::sync::Arc;

use uuid::Uuid;

use crate::{
	context::CoreContext,
	infra::action::error::ActionError,
	library::{
		access::{record::Key, record::Subject, AccessError, Role, StandingChoice},
		Library,
	},
	service::network::{
		device::PairedPeer,
		protocol::access::{changed, tell_ended},
	},
};

/// The paired device with this ID.
pub(crate) async fn paired_peer(
	context: &CoreContext,
	device_id: Uuid,
) -> Result<PairedPeer, ActionError> {
	let networking = context
		.get_networking()
		.await
		.ok_or_else(|| ActionError::Internal("Networking not initialized".to_string()))?;
	let registry = networking.device_registry();
	let peer = registry.read().await.paired_peer(device_id);
	peer.ok_or(ActionError::DeviceNotFound(device_id))
}

/// Gives a device at least `role` in a library, because the user shares it now.
///
/// The library gets its first manager here, unless it is on other devices too.
pub(crate) async fn give_at_least(
	context: &Arc<CoreContext>,
	library: &Arc<Library>,
	who: &PairedPeer,
	role: Role,
) -> Result<(), ActionError> {
	// Sharing is a newer answer than "nothing".
	if context.access.choice(who).await? == Some(StandingChoice::Nothing) {
		context.access.choose(who, StandingChoice::Chosen).await?;
	}
	if context.access.role(who, library.id()).await >= Some(role) {
		return Ok(());
	}
	set_role(context, library, who, Some(role)).await?;
	Ok(())
}

/// Ends the grants of a device that leaves a library.
pub(crate) async fn take_back(
	context: &Arc<CoreContext>,
	library: &Arc<Library>,
	who: &PairedPeer,
) -> Result<(), AccessError> {
	set_role(context, library, who, None).await.map(|_| ())
}

/// Changes the grants of one device in one library, and tells the others. Returns
/// whether anything changed.
async fn set_role(
	context: &Arc<CoreContext>,
	library: &Arc<Library>,
	who: &PairedPeer,
	role: Option<Role>,
) -> Result<bool, AccessError> {
	if role.is_some() {
		context.access.manage(library, true).await?;
	}
	let subject = Subject::Device(Key::of_node(&who.node_id));
	let is_new = context
		.access
		.set_role(library, subject, &who.device_name, role)
		.await?;
	if is_new {
		changed(context, library);
		if context.access.role(who, library.id()).await.is_none() {
			tell_ended(context, library.id(), who);
		}
	}
	Ok(is_new)
}
