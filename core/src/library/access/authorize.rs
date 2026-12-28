//! # The one question of every entry of the network
//!
//! [`authorize`] says whether a paired device may do something with a library, a
//! path or this device. Every handler of a message from another device asks it
//! before it reads, writes or names anything. `who` is the paired device behind
//! the key of the connection. A device ID inside a message is never used.
//!
//! A refusal is the same whether the thing exists or not. Only a device that
//! has access to a library hears why it cannot use it now.

use std::path::{Path, PathBuf};

use uuid::Uuid;

use super::{control::StandingChoice, AccessControl, Role};
use crate::{
	context::CoreContext,
	library::{
		sharing::{local_location_roots, ShareTarget},
		SharingGate,
	},
	service::network::device::PairedPeer,
};

/// What a device wants to do.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Action {
	/// Read files, the index, or what jobs do.
	Read,
	/// Add, change or delete files or records.
	Change,
	/// Write down that it uses the library.
	Register,
	/// Put a library of its own on this device.
	Create,
}

/// What it wants to do it with.
#[derive(Clone, Copy)]
pub enum Resource<'a> {
	Library(Uuid, &'a SharingGate),
	/// A file or folder of this device, which may not exist yet.
	Path(&'a Path),
	NewLibrary,
}

/// No, in the words that the other device may read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Refused {
	reason: String,
	/// The user of this device can say yes.
	pub undecided: bool,
}

impl Refused {
	pub(crate) const NO_ACCESS: &'static str = "Access denied";

	pub(crate) fn no_access() -> Self {
		Self {
			reason: Self::NO_ACCESS.into(),
			undecided: false,
		}
	}

	pub fn for_peer(&self) -> &str {
		&self.reason
	}
}

/// Asks whether `who` may do `action` with `resource`.
pub async fn authorize(
	context: &CoreContext,
	who: &PairedPeer,
	action: Action,
	resource: Resource<'_>,
) -> Result<(), Refused> {
	let access = &context.access;
	access
		.asked
		.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
	let answer = match resource {
		Resource::Library(id, gate) => in_library(access, who, action, id, gate).await,
		Resource::Path(path) => at_path(context, who, action, path).await,
		Resource::NewLibrary => new_library(access, who).await,
	};
	if let Err(refused) = &answer {
		// Every paired device asks for jobs and libraries when it connects.
		tracing::debug!(device_id = %who.device_id, ?action, reason = %refused.reason, "Refused a paired device");
	}
	answer
}

fn needs(action: Action) -> Role {
	match action {
		Action::Read | Action::Register => Role::Viewer,
		Action::Change | Action::Create => Role::Editor,
	}
}

async fn in_library(
	access: &AccessControl,
	who: &PairedPeer,
	action: Action,
	id: Uuid,
	gate: &SharingGate,
) -> Result<(), Refused> {
	let role = access.role(who, id).await;
	// The library was joined there a moment ago, and its records are on their way.
	let joining = action == Action::Register && access.is_joining(who, id).await;
	if role.is_none() && !joining {
		return Err(Refused::no_access());
	}
	gate.check(ShareTarget::PairedDevice)
		.await
		.map_err(|denied| Refused {
			reason: denied.for_peer(),
			undecided: false,
		})?;
	if joining || role >= Some(needs(action)) {
		return Ok(());
	}
	Err(Refused {
		reason: "This device may only read here".into(),
		undecided: false,
	})
}

/// The path without links. For something that does not exist yet, where it
/// would be.
async fn real_path(path: &Path) -> Option<PathBuf> {
	if let Ok(real) = tokio::fs::canonicalize(path).await {
		return Some(real);
	}
	let parent = tokio::fs::canonicalize(path.parent()?).await.ok()?;
	Some(parent.join(path.file_name()?))
}

/// A path belongs to every open library that has a location around it. One of
/// them has to allow the action, and none of them may forbid sharing.
async fn at_path(
	context: &CoreContext,
	who: &PairedPeer,
	action: Action,
	path: &Path,
) -> Result<(), Refused> {
	let Some(real) = real_path(path).await else {
		return Err(Refused::no_access());
	};
	let Some(manager) = context.library_manager.read().await.clone() else {
		return Err(Refused::no_access());
	};
	let mut answer = Err(Refused::no_access());
	for library in manager.list().await {
		let roots = match local_location_roots(&library).await {
			Ok(roots) => roots,
			Err(error) => {
				// Without its locations nobody can say that the path is not its own.
				tracing::warn!(library_id = %library.id(), %error, "Could not read the locations of a library");
				return Err(Refused::no_access());
			}
		};
		let inside = roots.iter().any(|root| real.starts_with(root));
		// A folder is read with everything in it.
		let around = roots.iter().any(|root| root.starts_with(&real));
		if !inside && !around {
			continue;
		}
		let gate = library.sharing_gate();
		let here = in_library(&context.access, who, action, library.id(), &gate).await;
		if gate.check(ShareTarget::PairedDevice).await.is_err() {
			return here.and(Err(Refused::no_access()));
		}
		if inside && answer.is_err() {
			answer = match here {
				// The most useful reason that the device may hear.
				Err(refused) if refused == Refused::no_access() => answer,
				here => here,
			};
		}
	}
	answer
}

/// A library of another device shows nothing of the ones that are here. So a
/// device that this user paired may bring one, unless the user said that it gets
/// nothing. One that was only introduced has to wait for the user.
async fn new_library(access: &AccessControl, who: &PairedPeer) -> Result<(), Refused> {
	match access.choice(who).await {
		Ok(Some(StandingChoice::Everything(_) | StandingChoice::Chosen)) => Ok(()),
		Ok(None) if !who.introduced => Ok(()),
		Ok(None) => Err(Refused {
			reason: "Waiting for an answer on the other device".into(),
			undecided: true,
		}),
		Ok(Some(StandingChoice::Nothing)) => Err(Refused::no_access()),
		Err(error) => {
			tracing::error!(%error, "The access choices cannot be read");
			Err(Refused::no_access())
		}
	}
}
