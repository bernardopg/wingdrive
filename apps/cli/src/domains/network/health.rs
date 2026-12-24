//! The state of a paired device in words. The core decides it, with its reasons.

use wing_core::{
	domain::device::ConnectionMethod,
	ops::network::devices::output::PairedDeviceInfo,
	service::network::device::{DeviceHealthReason, DeviceSeverity},
};

/// The state, with the route to a connected device.
pub fn status(device: &PairedDeviceInfo) -> String {
	let state = match device.health.severity {
		DeviceSeverity::Ok => "Connected",
		DeviceSeverity::Warning => "Connected, needs attention",
		DeviceSeverity::Offline => "Offline",
		DeviceSeverity::Error if device.is_connected => "Error, connected",
		DeviceSeverity::Error => "Error, offline",
	};
	let route = device.connection_method.map(|method| match method {
		ConnectionMethod::LocalNetwork => "local network",
		ConnectionMethod::DirectInternet => "direct over the internet",
		ConnectionMethod::Tailscale => "Tailscale",
		ConnectionMethod::RelayProxy => "through a relay",
	});
	let latency = device.latency_ms.map(|latency| format!("{latency} ms"));
	let details: Vec<_> = route
		.map(str::to_string)
		.into_iter()
		.chain(latency)
		.collect();
	if details.is_empty() {
		state.to_string()
	} else {
		format!("{state} ({})", details.join(", "))
	}
}

/// One line per reason, the most severe first. Being away is the status
/// already.
pub fn reasons(device: &PairedDeviceInfo) -> Vec<String> {
	device
		.health
		.reasons
		.iter()
		.filter_map(|reason| {
			let text = match reason {
				DeviceHealthReason::NotPairedThere => {
					"that device has no record of this pairing. Run `wing network pair generate` here and enter the code there."
				}
				DeviceHealthReason::IdentityMismatch => {
					"the stored pairing does not match the identity of that device. Pair the devices again."
				}
				DeviceHealthReason::DestinationNotWritable => {
					"that device cannot write to the folder that receives files."
				}
				DeviceHealthReason::Unreachable => return None,
				DeviceHealthReason::IncompatibleVersion => {
					"the WingDrive versions of the two devices do not work together. Update the older one."
				}
				DeviceHealthReason::RelayOnly => {
					"no direct connection. Transfers go through a relay and can be slow."
				}
				DeviceHealthReason::LowSpace => {
					"that device has less than about 1 GB free for files."
				}
				DeviceHealthReason::LastDropFailed => {
					"the last files sent there did not arrive. See `wing network wingdrop outgoing`."
				}
			};
			let kind = match reason.severity() {
				DeviceSeverity::Error => "Error",
				_ => "Warning",
			};
			Some(format!("{kind}: {text}"))
		})
		.collect()
}

#[cfg(test)]
mod tests {
	use serde::Deserialize;
	use uuid::Uuid;
	use wing_core::service::network::device::DeviceHealth;

	use super::*;

	/// The cases the core, the desktop and the phone are tested with too.
	#[derive(Deserialize)]
	#[serde(rename_all = "camelCase")]
	struct Case {
		name: String,
		is_connected: bool,
		health: DeviceHealth,
	}

	#[test]
	fn every_state_of_the_core_has_its_words() {
		let cases: Vec<Case> = serde_json::from_str(include_str!(
			"../../../../../packages/ts-client/src/__fixtures__/deviceHealth.json"
		))
		.unwrap();
		for case in cases {
			let device = PairedDeviceInfo {
				id: Uuid::new_v4(),
				name: "peer".into(),
				device_type: "Desktop".into(),
				os_version: "linux".into(),
				app_version: "3".into(),
				is_connected: case.is_connected,
				last_seen: wing_core::timestamp::Timestamp::now(),
				known_there: None,
				health: case.health.clone(),
				connection_method: None,
				latency_ms: None,
			};
			let status = status(&device);
			let expected = match case.health.severity {
				DeviceSeverity::Ok => "Connected",
				DeviceSeverity::Warning => "Connected, needs attention",
				DeviceSeverity::Offline => "Offline",
				DeviceSeverity::Error => "Error",
			};
			assert!(status.starts_with(expected), "{}: {status}", case.name);
			let lines = reasons(&device);
			let shown = case
				.health
				.reasons
				.iter()
				.filter(|reason| **reason != DeviceHealthReason::Unreachable);
			assert_eq!(lines.len(), shown.count(), "{}", case.name);
			assert_eq!(
				lines
					.first()
					.is_some_and(|line| line.starts_with("Error: ")),
				case.health.severity == DeviceSeverity::Error,
				"{}",
				case.name
			);
		}
	}

	#[test]
	fn the_route_is_part_of_the_status() {
		let device = PairedDeviceInfo {
			id: Uuid::new_v4(),
			name: "peer".into(),
			device_type: "Desktop".into(),
			os_version: "linux".into(),
			app_version: "3".into(),
			is_connected: true,
			last_seen: wing_core::timestamp::Timestamp::now(),
			known_there: Some(true),
			health: DeviceHealth {
				severity: DeviceSeverity::Ok,
				reasons: Vec::new(),
			},
			connection_method: Some(ConnectionMethod::LocalNetwork),
			latency_ms: Some(3),
		};
		assert_eq!(status(&device), "Connected (local network, 3 ms)");
	}
}
