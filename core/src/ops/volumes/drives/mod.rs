//! `volumes.drives` lists the drives that are plugged in but not mounted, and `volumes.mount`
//! mounts one. Both act on this device, so they need no library.

use std::sync::Arc;

use serde::{Deserialize, Serialize};
use specta::Type;

use crate::{
	context::CoreContext,
	infra::{
		action::{error::ActionError, CoreAction},
		query::{CoreQuery, QueryResult},
	},
	volume::drives::UnmountedDrive,
};

#[derive(Debug, Clone, Default, Serialize, Deserialize, Type)]
pub struct DrivesInput {}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct DrivesOutput {
	/// Drives that can be mounted, removable ones first.
	pub drives: Vec<UnmountedDrive>,
	/// Whether removable drives mount on their own when plugged in.
	pub auto_mount_removable: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DrivesQuery;

impl CoreQuery for DrivesQuery {
	type Input = DrivesInput;
	type Output = DrivesOutput;

	fn from_input(_input: Self::Input) -> QueryResult<Self> {
		Ok(Self)
	}

	async fn execute(
		self,
		context: Arc<CoreContext>,
		_session: crate::infra::api::SessionContext,
	) -> QueryResult<Self::Output> {
		Ok(DrivesOutput {
			drives: context.volume_manager.unmounted_drives().await,
			auto_mount_removable: context.volume_manager.auto_mount_removable(),
		})
	}
}

crate::register_core_query!(DrivesQuery, "volumes.drives");

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct MountDriveInput {
	/// Block device from `volumes.drives`, such as `/dev/sdb1`.
	pub device: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct MountDriveOutput {
	pub device: String,
	/// Where the drive was mounted.
	pub mount_point: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MountDriveAction {
	input: MountDriveInput,
}

impl CoreAction for MountDriveAction {
	type Input = MountDriveInput;
	type Output = MountDriveOutput;

	fn from_input(input: Self::Input) -> Result<Self, String> {
		if !crate::volume::drives::is_device_path(input.device.trim()) {
			return Err(format!("{} is not a device path", input.device));
		}
		Ok(Self { input })
	}

	async fn execute(self, context: Arc<CoreContext>) -> Result<Self::Output, ActionError> {
		let device = self.input.device.trim().to_string();
		let mount_point = context
			.volume_manager
			.mount_drive(&device)
			.await
			.map_err(ActionError::Internal)?;
		Ok(MountDriveOutput {
			device,
			mount_point: mount_point.to_string_lossy().into_owned(),
		})
	}

	fn action_kind(&self) -> &'static str {
		"volumes.mount"
	}
}

crate::register_core_action!(MountDriveAction, "volumes.mount");
