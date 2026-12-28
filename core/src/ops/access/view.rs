//! Reads who has access to what.

use std::sync::Arc;

use serde::{Deserialize, Serialize};
use specta::Type;
use uuid::Uuid;

use crate::{
	context::CoreContext,
	infra::{
		action::error::ActionError,
		query::{CoreQuery, QueryError, QueryResult},
	},
	library::{
		access::{
			record::{Key, Resource, Subject},
			AccessError, AccessRequest, Role, StandingChoice,
		},
		Library,
	},
	service::network::device::PairedPeer,
	timestamp::Timestamp,
};

/// What one paired device may see on this one.
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct DeviceAccess {
	pub device_id: Uuid,
	pub device_name: String,
	/// The answer of the user, or null when nobody answered yet. Then the device
	/// sees only what its libraries already give it.
	pub choice: Option<StandingChoice>,
	/// Another device introduced it. It gets nothing before an answer.
	pub introduced: bool,
	pub libraries: Vec<DeviceLibrary>,
}

/// The access of a device to one open library.
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct DeviceLibrary {
	pub library_id: Uuid,
	pub library_name: String,
	/// What it may do now, or null. The larger one of the next two roles, and null
	/// when the user of this device chose nothing for it.
	pub role: Option<Role>,
	/// The role that was given to this device, or null.
	pub given: Option<Role>,
	/// The role that this device has because every paired device has it, or null.
	/// It ends with the switch of the library or with the choice "nothing".
	pub every_paired_device: Option<Role>,
	/// This computer can change it. Otherwise another one manages the library, or
	/// its first manager has to be named.
	pub can_change: bool,
	/// The computer that manages the library, if there is one.
	pub manager_name: Option<String>,
}

/// Who may use one library.
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct LibraryAccess {
	pub library_id: Uuid,
	pub library_name: String,
	/// The computer that manages it, or null when nobody was named.
	pub manager_name: Option<String>,
	pub managed_here: bool,
	/// The same digits are on the screen of every device that follows this manager.
	pub code: Option<String>,
	/// What a device may do because it is paired, or null.
	pub every_paired_device: Option<Role>,
	/// The devices that are registered in the library or have access to it.
	pub devices: Vec<LibraryDevice>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct LibraryDevice {
	/// Null for a device that has access and never joined.
	pub device_id: Option<Uuid>,
	pub name: String,
	/// Its form factor, or its system when that is not known.
	pub kind: Option<String>,
	pub joined_at: Option<Timestamp>,
	pub this_device: bool,
	/// Paired with this device. Access can be given only to a device that proved
	/// its key here.
	pub paired: bool,
	/// Null before the owner confirmed it.
	pub role: Option<Role>,
	/// When it got the role, by the clock of the manager.
	pub since: Option<i64>,
}

fn internal(error: impl std::fmt::Display) -> QueryError {
	QueryError::Internal(error.to_string())
}

pub(super) async fn device_access(
	context: &CoreContext,
	who: &PairedPeer,
) -> Result<DeviceAccess, AccessError> {
	let mut libraries = Vec::new();
	for library in context.libraries().await.list().await {
		let overview = context.access.overview(library.id()).await?;
		let given = context.access.given(who, library.id()).await?;
		libraries.push(DeviceLibrary {
			library_id: library.id(),
			library_name: library.name().await,
			role: context.access.role(who, library.id()).await,
			given: given.by_name,
			every_paired_device: given.by_switch,
			can_change: context.access.may_manage(&library).await.is_ok(),
			manager_name: overview.decision.map(|_| overview.manager_name),
		});
	}
	libraries.sort_by_cached_key(|library| library.library_name.to_lowercase());
	Ok(DeviceAccess {
		device_id: who.device_id,
		device_name: who.device_name.clone(),
		choice: context.access.choice(who).await?,
		introduced: who.introduced,
		libraries,
	})
}

/// The registered devices with the paired device behind each.
pub(super) async fn registered(
	context: &CoreContext,
	library: &Library,
) -> Result<
	Vec<(
		crate::infra::db::entities::device::Model,
		Option<PairedPeer>,
	)>,
	sea_orm::DbErr,
> {
	use crate::infra::db::entities::device;
	use sea_orm::EntityTrait;
	let rows = device::Entity::find().all(library.db().conn()).await?;
	let registry = context.get_networking().await.map(|n| n.device_registry());
	let mut devices = Vec::with_capacity(rows.len());
	for row in rows {
		let peer = match &registry {
			Some(registry) => registry.read().await.paired_peer(row.uuid),
			None => None,
		};
		devices.push((row, peer));
	}
	Ok(devices)
}

pub(super) async fn library_access(
	context: &CoreContext,
	library: &Library,
) -> Result<LibraryAccess, ActionError> {
	let id = library.id();
	let overview = context.access.overview(id).await?;
	let own = context.access.own_key().await?;
	let grants: Vec<_> = overview
		.decision
		.iter()
		.flat_map(|decision| &decision.grants)
		.filter(|grant| grant.resource == Resource::Library)
		.collect();
	let managers = overview.decision.as_ref().map(|d| &d.managers);
	let is_manager = |key: &Key| managers.is_some_and(|managers| managers.contains(key));
	let role_of = |key: &Key| {
		let grant = grants
			.iter()
			.find(|grant| grant.subject == Subject::Device(key.clone()));
		let since = grant.and_then(|grant| overview.made_at.get(&grant.id).copied());
		match (is_manager(key), grant) {
			(true, _) => (Some(Role::Manager), None),
			(_, Some(grant)) => (Some(grant.role), since),
			_ => (None, None),
		}
	};
	let this_device = context
		.device_manager
		.device_id()
		.map_err(|error| ActionError::Internal(error.to_string()))?;
	let mut listed = Vec::new();
	let mut devices = Vec::new();
	let rows = registered(context, library)
		.await
		.map_err(|error| ActionError::Database(error.to_string()))?;
	for (row, peer) in rows {
		let key = match &peer {
			_ if row.uuid == this_device => Some(own.clone()),
			Some(peer) => Some(Key::of_node(&peer.node_id)),
			None => None,
		};
		let (role, since) = key.as_ref().map_or((None, None), role_of);
		listed.extend(key);
		devices.push(LibraryDevice {
			device_id: Some(row.uuid),
			name: row.name,
			kind: row.form_factor.or(Some(row.os)),
			joined_at: Some(row.created_at),
			this_device: row.uuid == this_device,
			paired: peer.is_some(),
			role,
			since,
		});
	}
	for grant in &grants {
		if let Subject::Device(key) = &grant.subject {
			if !listed.contains(key) {
				devices.push(LibraryDevice {
					device_id: None,
					name: grant.name.clone(),
					kind: None,
					joined_at: None,
					this_device: false,
					paired: false,
					role: Some(grant.role),
					since: overview.made_at.get(&grant.id).copied(),
				});
			}
		}
	}
	devices.sort_by_cached_key(|device| (!device.this_device, device.name.to_lowercase()));
	Ok(LibraryAccess {
		library_id: id,
		library_name: library.name().await,
		managed_here: is_manager(&own),
		manager_name: overview.decision.as_ref().map(|_| overview.manager_name),
		code: overview.code,
		every_paired_device: grants
			.iter()
			.filter(|grant| grant.subject == Subject::EveryPaired)
			.map(|grant| grant.role)
			.max(),
		devices,
	})
}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct DevicesAccessInput {
	/// One paired device, or all of them.
	#[serde(default)]
	pub device_id: Option<Uuid>,
}

/// What each paired device may see.
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct DevicesAccessQuery {
	input: DevicesAccessInput,
}

impl CoreQuery for DevicesAccessQuery {
	type Input = DevicesAccessInput;
	type Output = Vec<DeviceAccess>;

	fn from_input(input: Self::Input) -> QueryResult<Self> {
		Ok(Self { input })
	}

	async fn execute(
		self,
		context: Arc<CoreContext>,
		_session: crate::infra::api::SessionContext,
	) -> QueryResult<Self::Output> {
		let networking = context
			.get_networking()
			.await
			.ok_or_else(|| internal("Networking not initialized"))?;
		let peers = networking.device_registry().read().await.paired_peers();
		let mut devices = Vec::new();
		for peer in peers {
			if self.input.device_id.is_none_or(|id| id == peer.device_id) {
				devices.push(device_access(&context, &peer).await.map_err(internal)?);
			}
		}
		Ok(devices)
	}
}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct LibraryAccessInput {
	pub library_id: Uuid,
}

/// Who may use a library, and which registered devices wait for the owner.
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct LibraryAccessQuery {
	input: LibraryAccessInput,
}

impl CoreQuery for LibraryAccessQuery {
	type Input = LibraryAccessInput;
	type Output = LibraryAccess;

	fn from_input(input: Self::Input) -> QueryResult<Self> {
		Ok(Self { input })
	}

	async fn execute(
		self,
		context: Arc<CoreContext>,
		_session: crate::infra::api::SessionContext,
	) -> QueryResult<Self::Output> {
		let library = context
			.get_library(self.input.library_id)
			.await
			.ok_or_else(|| internal("This library is not open"))?;
		library_access(&context, &library).await.map_err(internal)
	}
}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct AccessRequestsInput;

/// The questions of other devices that wait for an answer.
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct AccessRequestsQuery;

impl CoreQuery for AccessRequestsQuery {
	type Input = AccessRequestsInput;
	type Output = Vec<AccessRequest>;

	fn from_input(_: Self::Input) -> QueryResult<Self> {
		Ok(Self)
	}

	async fn execute(
		self,
		context: Arc<CoreContext>,
		_session: crate::infra::api::SessionContext,
	) -> QueryResult<Self::Output> {
		Ok(context.access.requests())
	}
}

crate::register_core_query!(DevicesAccessQuery, "access.devices");
crate::register_core_query!(LibraryAccessQuery, "access.library");
crate::register_core_query!(AccessRequestsQuery, "access.requests");
