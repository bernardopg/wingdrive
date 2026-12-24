//! Query for listing paired devices

use super::output::{ListPairedDevicesOutput, PairedDeviceInfo, UnpairedCallerInfo};
use crate::{
	context::CoreContext,
	infra::query::{CoreQuery, QueryError, QueryResult},
	service::network::device::DeviceState,
};

use serde::{Deserialize, Serialize};
use specta::Type;
use std::sync::Arc;

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ListPairedDevicesInput {
	/// Whether to include only connected devices
	#[serde(default)]
	pub connected_only: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct ListPairedDevicesQuery {
	connected_only: bool,
}

impl CoreQuery for ListPairedDevicesQuery {
	type Input = ListPairedDevicesInput;
	type Output = ListPairedDevicesOutput;

	fn from_input(input: Self::Input) -> QueryResult<Self> {
		Ok(Self {
			connected_only: input.connected_only,
		})
	}

	async fn execute(
		self,
		context: Arc<CoreContext>,
		_session: crate::infra::api::SessionContext,
	) -> QueryResult<Self::Output> {
		// Get networking service
		let networking = context
			.get_networking()
			.await
			.ok_or_else(|| QueryError::Internal("Networking not initialized".to_string()))?;

		// Get the Iroh endpoint for verifying actual connection status
		let endpoint = networking.endpoint();

		let device_registry = networking.device_registry();
		let registry = device_registry.read().await;

		let all_devices = registry.get_all_devices();
		let mut devices = Vec::new();
		let mut connected_count = 0;

		for (device_id, state) in all_devices {
			// Extract device info from state
			let device_info = match &state {
				DeviceState::Paired { info, .. } => Some(info.clone()),
				DeviceState::Connected { info, .. } => Some(info.clone()),
				DeviceState::Disconnected { info, .. } => Some(info.clone()),
				_ => None,
			};

			// Verify actual connection status with Iroh endpoint
			// This is the source of truth, not the cached DeviceState
			let is_actually_connected = if let Some(ep) = endpoint {
				registry.is_node_connected(ep, device_id).await
			} else {
				// No endpoint available, fall back to cached state
				matches!(state, DeviceState::Connected { .. })
			};

			if is_actually_connected {
				connected_count += 1;
			}

			// Skip if we only want connected devices and this one isn't connected
			if self.connected_only && !is_actually_connected {
				continue;
			}

			if let Some(info) = device_info {
				let device_type_str = format!("{:?}", info.device_type);

				devices.push(PairedDeviceInfo {
					id: device_id, // Use HashMap key, not info.device_id
					name: info.device_name.clone(),
					device_type: device_type_str,
					os_version: info.os_version.clone(),
					app_version: info.app_version.clone(),
					is_connected: is_actually_connected,
					last_seen: last_seen_at(
						&state,
						is_actually_connected,
						crate::timestamp::Timestamp::now(),
					),
					known_there: registry.known_there(device_id),
				});
			}
		}

		let total = devices.len();

		let unpaired_callers = registry
			.unpaired_callers()
			.map(|caller| UnpairedCallerInfo {
				node_id: caller.node_id.to_string(),
				name: caller.device_name.clone(),
				device_type: format!("{:?}", caller.device_type),
				last_seen: caller.last_seen,
			})
			.collect();

		Ok(ListPairedDevicesOutput {
			devices,
			unpaired_callers,
			total,
			connected: connected_count,
		})
	}
}

/// When the device was last seen. A connected device is seen now, and a disconnected
/// one when it dropped; the stored timestamp only records the last pairing or connect.
fn last_seen_at(
	state: &DeviceState,
	is_connected: bool,
	now: crate::timestamp::Timestamp,
) -> crate::timestamp::Timestamp {
	if is_connected {
		return now;
	}
	match state {
		DeviceState::Disconnected { last_seen, .. } => *last_seen,
		DeviceState::Paired { info, .. } | DeviceState::Connected { info, .. } => info.last_seen,
		_ => now,
	}
}

crate::register_core_query!(ListPairedDevicesQuery, "network.devices.list");

#[cfg(test)]
mod tests {
	use super::*;
	use crate::service::network::{
		device::{DeviceInfo, DeviceType, DisconnectionReason, SessionKeys},
		utils::identity::NetworkFingerprint,
	};
	use ::time::Duration;
	use uuid::Uuid;

	fn info(last_seen: crate::timestamp::Timestamp) -> DeviceInfo {
		DeviceInfo {
			device_id: Uuid::new_v4(),
			device_name: "phone".to_string(),
			device_slug: "phone".to_string(),
			device_type: DeviceType::Mobile,
			os_version: "android".to_string(),
			app_version: "3.9.0".to_string(),
			network_fingerprint: NetworkFingerprint {
				node_id: "node".to_string(),
				public_key_hash: "hash".to_string(),
			},
			last_seen,
		}
	}

	#[test]
	fn a_connected_device_is_seen_now() {
		let now = crate::timestamp::Timestamp::now();
		let paired = now - Duration::days(2);
		let state = DeviceState::Paired {
			info: info(paired),
			session_keys: SessionKeys::from_shared_secret(vec![7; 32]),
			paired_at: paired,
		};

		assert_eq!(last_seen_at(&state, true, now), now);
		assert_eq!(last_seen_at(&state, false, now), paired);
	}

	#[test]
	fn a_disconnected_device_was_seen_when_it_dropped() {
		let now = crate::timestamp::Timestamp::now();
		let connected = now - Duration::days(2);
		let dropped = now - Duration::minutes(5);
		let state = DeviceState::Disconnected {
			info: info(connected),
			session_keys: SessionKeys::from_shared_secret(vec![7; 32]),
			last_seen: dropped,
			reason: DisconnectionReason::ConnectionLost,
		};

		assert_eq!(last_seen_at(&state, false, now), dropped);
	}
}
