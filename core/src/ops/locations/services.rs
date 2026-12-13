//! # Location service controls
//!
//! Local paths are resolved from the caller's active library on the owning device.

use std::sync::Arc;

use serde::{Deserialize, Serialize};
use specta::Type;
use uuid::Uuid;

use crate::{
	context::CoreContext,
	infra::{
		action::{error::ActionError, CoreAction, LibraryAction},
		api::SessionContext,
		query::{CoreQuery, LibraryQuery, QueryError, QueryResult},
	},
	library::Library,
	ops::config::app::{
		get::ServiceConfigOutput, GetAppConfigQuery, GetAppConfigQueryInput, UpdateAppConfigAction,
		UpdateAppConfigInput, UpdateAppConfigOutput,
	},
	service::stale::{self, RecoverySettings, RecoveryStatus},
};

#[derive(Clone, Debug, Serialize, Deserialize, Type)]
pub struct LocationServicesInput {
	pub location_id: Uuid,
}

pub struct LocationServices(LocationServicesInput);

impl LibraryQuery for LocationServices {
	type Input = LocationServicesInput;
	type Output = RecoveryStatus;
	fn from_input(input: Self::Input) -> QueryResult<Self> {
		Ok(Self(input))
	}
	async fn execute(
		self,
		context: Arc<CoreContext>,
		session: SessionContext,
	) -> QueryResult<Self::Output> {
		let id = session
			.current_library_id
			.ok_or_else(|| QueryError::Internal("No library selected".into()))?;
		let library = context
			.libraries()
			.await
			.get_library(id)
			.await
			.ok_or_else(|| QueryError::Internal("Unknown library".into()))?;
		stale::status(&library, self.0.location_id)
			.await
			.map_err(|e| QueryError::Internal(e.to_string()))
	}
}

#[derive(Clone, Debug, Serialize, Deserialize, Type)]
pub struct UpdateLocationServicesInput {
	pub location_id: Uuid,
	pub settings: RecoverySettings,
}

pub struct UpdateLocationServices(UpdateLocationServicesInput);

impl LibraryAction for UpdateLocationServices {
	type Input = UpdateLocationServicesInput;
	type Output = RecoveryStatus;
	fn from_input(input: Self::Input) -> Result<Self, String> {
		Ok(Self(input))
	}
	async fn execute(
		self,
		library: Arc<Library>,
		_: Arc<CoreContext>,
	) -> Result<Self::Output, ActionError> {
		stale::update(&library, self.0.location_id, self.0.settings)
			.await
			.map_err(|e| ActionError::Internal(e.to_string()))
	}
	fn action_kind(&self) -> &'static str {
		"locations.updateServiceSettings"
	}
}

#[derive(Clone, Debug, Serialize, Deserialize, Type)]
pub struct TriggerRecoveryInput {
	pub location_id: Uuid,
}

#[derive(Clone, Debug, Serialize, Deserialize, Type)]
pub struct TriggerRecoveryOutput {
	pub job_id: Uuid,
}

pub struct TriggerRecovery(TriggerRecoveryInput);

impl LibraryAction for TriggerRecovery {
	type Input = TriggerRecoveryInput;
	type Output = TriggerRecoveryOutput;
	fn from_input(input: Self::Input) -> Result<Self, String> {
		Ok(Self(input))
	}
	async fn execute(
		self,
		library: Arc<Library>,
		_: Arc<CoreContext>,
	) -> Result<Self::Output, ActionError> {
		stale::trigger(&library, self.0.location_id)
			.await
			.map(|job_id| TriggerRecoveryOutput { job_id })
			.map_err(|e| ActionError::Internal(e.to_string()))
	}
	fn action_kind(&self) -> &'static str {
		"locations.triggerStaleDetection"
	}
}

#[derive(Clone, Debug, Serialize, Deserialize, Type)]
pub struct GetServicesInput;

pub struct GetServices;
impl CoreQuery for GetServices {
	type Input = GetServicesInput;
	type Output = ServiceConfigOutput;
	fn from_input(_: Self::Input) -> QueryResult<Self> {
		Ok(Self)
	}
	async fn execute(
		self,
		context: Arc<CoreContext>,
		session: SessionContext,
	) -> QueryResult<Self::Output> {
		Ok(GetAppConfigQuery::from_input(GetAppConfigQueryInput)?
			.execute(context, session)
			.await?
			.services)
	}
}

#[derive(Clone, Debug, Serialize, Deserialize, Type)]
pub struct UpdateServicesInput {
	pub recovery_enabled: bool,
}

pub struct UpdateServices(UpdateServicesInput);
impl CoreAction for UpdateServices {
	type Input = UpdateServicesInput;
	type Output = UpdateAppConfigOutput;
	fn from_input(input: Self::Input) -> Result<Self, String> {
		Ok(Self(input))
	}
	async fn execute(self, context: Arc<CoreContext>) -> Result<Self::Output, ActionError> {
		let input = UpdateAppConfigInput {
			recovery_enabled: Some(self.0.recovery_enabled),
			..Default::default()
		};
		UpdateAppConfigAction::from_input(input)
			.map_err(ActionError::Internal)?
			.execute(context)
			.await
	}
	fn action_kind(&self) -> &'static str {
		"services.updateConfig"
	}
}

crate::register_library_query!(LocationServices, "locations.getServiceSettings");
crate::register_library_action!(UpdateLocationServices, "locations.updateServiceSettings");
crate::register_library_action!(TriggerRecovery, "locations.triggerStaleDetection");
crate::register_core_query!(GetServices, "services.getConfig");
crate::register_core_action!(UpdateServices, "services.updateConfig");
