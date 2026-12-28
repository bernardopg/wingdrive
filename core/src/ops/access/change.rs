//! Changes who has access to what.

use std::sync::Arc;

use serde::{Deserialize, Serialize};
use specta::Type;
use uuid::Uuid;

use super::{
	paired_peer, set_role,
	view::{device_access, library_access, registered, DeviceAccess, LibraryAccess},
};
use crate::{
	context::CoreContext,
	infra::action::{error::ActionError, CoreAction},
	library::{
		access::{
			record::Subject, AccessError, AccessQuestion, AccessRequest, Role, StandingChoice,
		},
		Library,
	},
	service::network::protocol::access::changed,
};

/// The answer to "What may this device see?".
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum DeviceChoice {
	/// Every library of this device, also one that is created later.
	Everything { role: Role },
	/// These libraries and no other one.
	Libraries { libraries: Vec<LibraryRole> },
	/// Nothing. A Wingdrop still asks.
	Nothing,
}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct LibraryRole {
	pub library_id: Uuid,
	pub role: Role,
}

fn no_second_manager(role: Role) -> Result<(), ActionError> {
	if role < Role::Manager {
		return Ok(());
	}
	Err(ActionError::Validation {
		field: "role".into(),
		message: "A second manager needs a recovery way first, and this version cannot make one. \
		          Use viewer or editor"
			.into(),
	})
}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct SetDeviceAccessInput {
	pub device_id: Uuid,
	pub choice: DeviceChoice,
}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct SetDeviceAccessOutput {
	pub access: DeviceAccess,
	/// Libraries in which the device has another role than the one that was chosen.
	pub unchanged: Vec<UnchangedLibrary>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct UnchangedLibrary {
	pub library_id: Uuid,
	pub library_name: String,
	pub cause: UnchangedCause,
	/// The cause as a sentence, for the command line.
	pub reason: String,
}

/// Why a choice does not count in a library.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum UnchangedCause {
	/// Another computer manages the library.
	NotManager { manager_name: String },
	/// The library is on several devices, and its first manager has to be named.
	NoManagerYet,
	/// The device manages the library itself.
	Manager,
	/// The library gives this role to every paired device, and the larger one
	/// counts.
	EveryPairedDevice { role: Role },
}

impl std::fmt::Display for UnchangedCause {
	fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		match self {
			Self::NotManager { manager_name } => {
				AccessError::NotManager(manager_name.clone()).fmt(f)
			}
			Self::NoManagerYet => AccessError::NoManagerYet.fmt(f),
			Self::Manager => f.write_str("The device manages this library itself"),
			Self::EveryPairedDevice { role } => write!(
				f,
				"In this library every paired device has the role {role}, and the larger role \
				 counts. End that with `wing access everyone off`, or give this device nothing at \
				 all"
			),
		}
	}
}

/// Decides what a paired device may see on this one.
pub struct SetDeviceAccessAction {
	input: SetDeviceAccessInput,
}

impl CoreAction for SetDeviceAccessAction {
	type Input = SetDeviceAccessInput;
	type Output = SetDeviceAccessOutput;

	fn from_input(input: Self::Input) -> Result<Self, String> {
		Ok(Self { input })
	}

	async fn execute(self, context: Arc<CoreContext>) -> Result<Self::Output, ActionError> {
		let SetDeviceAccessInput { device_id, choice } = self.input;
		let who = paired_peer(&context, device_id).await?;
		let open = context.libraries().await.list().await;
		let standing = match &choice {
			DeviceChoice::Everything { role } => {
				no_second_manager(*role)?;
				StandingChoice::Everything(*role)
			}
			DeviceChoice::Libraries { libraries } => {
				for wanted in libraries {
					no_second_manager(wanted.role)?;
					if !open.iter().any(|library| library.id() == wanted.library_id) {
						return Err(ActionError::LibraryNotFound(wanted.library_id));
					}
				}
				StandingChoice::Chosen
			}
			DeviceChoice::Nothing => StandingChoice::Nothing,
		};
		let mut before = Vec::with_capacity(open.len());
		for library in &open {
			before.push(context.access.role(&who, library.id()).await);
		}
		// First, so that "nothing" holds from this moment on.
		context.access.choose(&who, standing).await?;

		let mut unchanged = Vec::new();
		for (library, before) in open.iter().zip(before) {
			let role = match &choice {
				DeviceChoice::Everything { role } => Some(*role),
				DeviceChoice::Libraries { libraries } => libraries
					.iter()
					.find(|wanted| wanted.library_id == library.id())
					.map(|wanted| wanted.role),
				DeviceChoice::Nothing => None,
			};
			let overview = context.access.overview(library.id()).await?;
			if role.is_none() && overview.decision.is_none() {
				continue;
			}
			let mut told = false;
			let obstacle = match set_role(&context, library, &who, role).await {
				Ok(is_new) => {
					told = is_new;
					None
				}
				Err(AccessError::NotManager(manager_name)) => {
					Some(UnchangedCause::NotManager { manager_name })
				}
				Err(AccessError::NoManagerYet) => Some(UnchangedCause::NoManagerYet),
				Err(error) => return Err(error.into()),
			};
			let now = context.access.role(&who, library.id()).await;
			if before.is_none() && now.is_some() && !told {
				// Only the choice of this device was in the way, so no record tells the
				// other one that it may come in again.
				changed(&context, library);
			}
			// Nothing to take away is no failure.
			if now == role {
				continue;
			}
			let given = context.access.given(&who, library.id()).await?;
			let cause = match (obstacle, given.by_switch) {
				(Some(obstacle), _) => obstacle,
				(None, Some(role)) if now == Some(role) => {
					UnchangedCause::EveryPairedDevice { role }
				}
				(None, _) => UnchangedCause::Manager,
			};
			unchanged.push(UnchangedLibrary {
				library_id: library.id(),
				library_name: library.name().await,
				reason: cause.to_string(),
				cause,
			});
		}
		Ok(SetDeviceAccessOutput {
			access: device_access(&context, &who).await?,
			unchanged,
		})
	}

	fn action_kind(&self) -> &'static str {
		"access.set_device"
	}
}

async fn open_library(context: &CoreContext, id: Uuid) -> Result<Arc<Library>, ActionError> {
	match context.get_library(id).await {
		Some(library) => Ok(library),
		None => Err(context.library_unavailable(id).await),
	}
}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct ManageLibraryInput {
	pub library_id: Uuid,
	/// The registered devices that stay, each with its role. The others get
	/// nothing until somebody gives it to them.
	#[serde(default)]
	pub devices: Vec<DeviceRole>,
	/// "These are all mine": every registered device that is paired here stays as
	/// an editor.
	#[serde(default)]
	pub all: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct DeviceRole {
	pub device_id: Uuid,
	pub role: Role,
}

/// Names this computer the first manager of a library, and confirms the devices
/// that are in it.
pub struct ManageLibraryAction {
	input: ManageLibraryInput,
}

impl CoreAction for ManageLibraryAction {
	type Input = ManageLibraryInput;
	type Output = LibraryAccess;

	fn from_input(input: Self::Input) -> Result<Self, String> {
		Ok(Self { input })
	}

	async fn execute(self, context: Arc<CoreContext>) -> Result<Self::Output, ActionError> {
		let library = open_library(&context, self.input.library_id).await?;
		let peers: Vec<_> = registered(&context, &library)
			.await
			.map_err(|error| ActionError::Database(error.to_string()))?
			.into_iter()
			.filter_map(|(_, peer)| peer)
			.collect();
		let mut confirmed = Vec::new();
		if self.input.all {
			confirmed.extend(peers.iter().map(|peer| (peer, Role::Editor)));
		}
		for DeviceRole { device_id, role } in self.input.devices {
			no_second_manager(role)?;
			let peer = peers
				.iter()
				.find(|peer| peer.device_id == device_id)
				.ok_or(ActionError::DeviceNotFound(device_id))?;
			confirmed.retain(|(known, _)| known.device_id != device_id);
			confirmed.push((peer, role));
		}
		context.access.manage(&library, false).await?;
		for (peer, role) in confirmed {
			set_role(&context, &library, peer, Some(role)).await?;
		}
		context.access.apply_standing_choices(&library).await?;
		changed(&context, &library);
		library_access(&context, &library).await
	}

	fn action_kind(&self) -> &'static str {
		"access.manage_library"
	}
}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct SetEveryPairedDeviceInput {
	pub library_id: Uuid,
	/// Null turns the switch off.
	pub role: Option<Role>,
}

/// The switch of a library for every paired device.
///
/// It covers the devices that are paired with whichever device is asked, and no
/// device that was only introduced.
pub struct SetEveryPairedDeviceAction {
	input: SetEveryPairedDeviceInput,
}

impl CoreAction for SetEveryPairedDeviceAction {
	type Input = SetEveryPairedDeviceInput;
	type Output = LibraryAccess;

	fn from_input(input: Self::Input) -> Result<Self, String> {
		Ok(Self { input })
	}

	async fn execute(self, context: Arc<CoreContext>) -> Result<Self::Output, ActionError> {
		let SetEveryPairedDeviceInput { library_id, role } = self.input;
		if let Some(role) = role {
			no_second_manager(role)?;
		}
		let library = open_library(&context, library_id).await?;
		if role.is_some() {
			context.access.manage(&library, true).await?;
		}
		if context
			.access
			.set_role(&library, Subject::EveryPaired, "", role)
			.await?
		{
			changed(&context, &library);
		}
		library_access(&context, &library).await
	}

	fn action_kind(&self) -> &'static str {
		"access.set_every_paired_device"
	}
}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct AnswerAccessRequestInput {
	pub request_id: Uuid,
	pub accept: bool,
}

/// Answers a question of another device. A device that asks what it may see is
/// answered with `access.set_device` instead, and only dismissed here.
pub struct AnswerAccessRequestAction {
	input: AnswerAccessRequestInput,
}

impl CoreAction for AnswerAccessRequestAction {
	type Input = AnswerAccessRequestInput;
	type Output = AccessRequest;

	fn from_input(input: Self::Input) -> Result<Self, String> {
		Ok(Self { input })
	}

	async fn execute(self, context: Arc<CoreContext>) -> Result<Self::Output, ActionError> {
		let AnswerAccessRequestInput { request_id, accept } = self.input;
		let request = context
			.access
			.requests()
			.into_iter()
			.find(|request| request.id == request_id)
			.ok_or(AccessError::RequestGone)?;
		if accept && request.question == AccessQuestion::Look {
			return Err(ActionError::Validation {
				field: "accept".into(),
				message: "Choose what the device may see with `access.set_device`".into(),
			});
		}
		// Joining can fail, and then the question stays open.
		if let (
			true,
			AccessQuestion::Library {
				library_id,
				library_name,
			},
		) = (accept, &request.question)
		{
			let who = paired_peer(&context, request.device_id).await?;
			crate::ops::network::sync_setup::join(&context, &who, *library_id, library_name)
				.await?;
		}
		let request = context.access.answer(&context, request_id, accept).await?;
		if let (true, AccessQuestion::Manager { library_id, .. }) = (accept, &request.question) {
			changed(&context, &open_library(&context, *library_id).await?);
		}
		Ok(request)
	}

	fn action_kind(&self) -> &'static str {
		"access.answer_request"
	}
}

crate::register_core_action!(SetDeviceAccessAction, "access.set_device");
crate::register_core_action!(ManageLibraryAction, "access.manage_library");
crate::register_core_action!(SetEveryPairedDeviceAction, "access.set_every_paired_device");
crate::register_core_action!(AnswerAccessRequestAction, "access.answer_request");
