//! One state per paired device, with its reasons.
//!
//! Clients show what is computed here and only translate it.

use serde::{Deserialize, Serialize};
use specta::Type;

use crate::domain::device::ConnectionMethod;

/// How much a device needs attention. The names are the states clients show.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum DeviceSeverity {
	/// Reachable, and paired on both sides
	Ok,
	/// It works, with a limit worth knowing
	Warning,
	/// Not reachable now
	#[default]
	Offline,
	/// Someone has to act, or files will not arrive
	Error,
}

/// Why a device is in its state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum DeviceHealthReason {
	/// The device has no record of the pairing
	NotPairedThere,
	/// The stored pairing does not name the identity of a device
	IdentityMismatch,
	/// The device cannot write to the folder that receives files
	DestinationNotWritable,
	/// No connection to the device
	Unreachable,
	/// The devices run versions that do not work together
	IncompatibleVersion,
	/// All traffic goes through a relay
	RelayOnly,
	/// The device has little space left for files
	LowSpace,
	/// The last files sent to the device did not arrive
	LastDropFailed,
}

impl DeviceHealthReason {
	pub fn severity(self) -> DeviceSeverity {
		match self {
			Self::NotPairedThere | Self::IdentityMismatch | Self::DestinationNotWritable => {
				DeviceSeverity::Error
			}
			Self::Unreachable => DeviceSeverity::Offline,
			Self::IncompatibleVersion | Self::RelayOnly | Self::LowSpace | Self::LastDropFailed => {
				DeviceSeverity::Warning
			}
		}
	}
}

/// The state of a paired device.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct DeviceHealth {
	pub severity: DeviceSeverity,
	/// Everything that applies, the most severe first. The first one explains
	/// the severity.
	pub reasons: Vec<DeviceHealthReason>,
}

/// Whether a device can store the files it is sent, as it says itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum ReceivingState {
	Ready,
	LowSpace,
	NotWritable,
}

/// What is known about a paired device.
#[derive(Debug, Clone, Copy)]
pub struct HealthFacts<'a> {
	pub is_connected: bool,
	pub method: Option<ConnectionMethod>,
	/// Whether the device has the pairing too. `None` before it said so.
	pub known_there: Option<bool>,
	pub is_identity_valid: bool,
	pub app_version: &'a str,
	/// `None` before the device said it, and for versions that do not
	pub receiving: Option<ReceivingState>,
	pub last_drop_failed: bool,
}

impl DeviceHealth {
	pub fn of(facts: HealthFacts<'_>) -> Self {
		use DeviceHealthReason as Reason;
		let applies = [
			(Reason::NotPairedThere, facts.known_there == Some(false)),
			(Reason::IdentityMismatch, !facts.is_identity_valid),
			(
				Reason::DestinationNotWritable,
				facts.receiving == Some(ReceivingState::NotWritable),
			),
			(Reason::Unreachable, !facts.is_connected),
			(
				Reason::IncompatibleVersion,
				!is_compatible(facts.app_version, env!("CARGO_PKG_VERSION")),
			),
			(
				Reason::RelayOnly,
				facts.is_connected && facts.method == Some(ConnectionMethod::RelayProxy),
			),
			(
				Reason::LowSpace,
				facts.receiving == Some(ReceivingState::LowSpace),
			),
			(Reason::LastDropFailed, facts.last_drop_failed),
		];
		let reasons: Vec<_> = applies
			.into_iter()
			.filter_map(|(reason, applies)| applies.then_some(reason))
			.collect();
		Self {
			severity: reasons
				.first()
				.map_or(DeviceSeverity::Ok, |reason| reason.severity()),
			reasons,
		}
	}
}

/// Protocols may change between major versions only. A version that cannot be
/// read is no reason to warn.
fn is_compatible(theirs: &str, ours: &str) -> bool {
	let major = |version: &str| version.split('.').next()?.parse::<u32>().ok();
	match (major(theirs), major(ours)) {
		(Some(theirs), Some(ours)) => theirs == ours,
		_ => true,
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	const FINE: HealthFacts<'static> = HealthFacts {
		is_connected: true,
		method: Some(ConnectionMethod::LocalNetwork),
		known_there: Some(true),
		is_identity_valid: true,
		app_version: env!("CARGO_PKG_VERSION"),
		receiving: Some(ReceivingState::Ready),
		last_drop_failed: false,
	};

	#[test]
	fn each_severity_and_every_combination_that_matters() {
		let offline = HealthFacts {
			is_connected: false,
			method: None,
			..FINE
		};
		let not_writable = Some(ReceivingState::NotWritable);
		let low_space = Some(ReceivingState::LowSpace);
		let relay = Some(ConnectionMethod::RelayProxy);
		let table: [(&str, HealthFacts); 16] = [
			("fine", FINE),
			(
				"fine, but not yet known",
				HealthFacts {
					known_there: None,
					receiving: None,
					method: None,
					..FINE
				},
			),
			(
				"over the tailnet",
				HealthFacts {
					method: Some(ConnectionMethod::Tailscale),
					..FINE
				},
			),
			(
				"an odd version",
				HealthFacts {
					app_version: "nightly",
					..FINE
				},
			),
			(
				"paired here only",
				HealthFacts {
					known_there: Some(false),
					..FINE
				},
			),
			(
				"another identity",
				HealthFacts {
					is_identity_valid: false,
					..FINE
				},
			),
			(
				"nowhere to write",
				HealthFacts {
					receiving: not_writable,
					..FINE
				},
			),
			(
				"relay",
				HealthFacts {
					method: relay,
					..FINE
				},
			),
			(
				"older major",
				HealthFacts {
					app_version: "1.9.0",
					..FINE
				},
			),
			(
				"low space",
				HealthFacts {
					receiving: low_space,
					..FINE
				},
			),
			(
				"failed drop",
				HealthFacts {
					last_drop_failed: true,
					..FINE
				},
			),
			(
				"several warnings",
				HealthFacts {
					method: relay,
					receiving: low_space,
					last_drop_failed: true,
					..FINE
				},
			),
			("away", offline),
			(
				"away after a failed drop",
				HealthFacts {
					last_drop_failed: true,
					..offline
				},
			),
			(
				"away and paired here only",
				HealthFacts {
					known_there: Some(false),
					..offline
				},
			),
			(
				"everything at once",
				HealthFacts {
					known_there: Some(false),
					receiving: not_writable,
					method: relay,
					last_drop_failed: true,
					..FINE
				},
			),
		];
		// The clients are tested with the same list.
		let expected: serde_json::Value = serde_json::from_str(include_str!(
			"../../../../../packages/ts-client/src/__fixtures__/deviceHealth.json"
		))
		.unwrap();
		let computed: Vec<_> = table
			.into_iter()
			.map(|(name, facts)| {
				serde_json::json!({
					"name": name,
					"isConnected": facts.is_connected,
					"health": DeviceHealth::of(facts),
				})
			})
			.collect();
		assert_eq!(serde_json::Value::from(computed), expected);
	}

	#[test]
	fn a_minor_version_apart_is_compatible() {
		assert!(is_compatible("3.17.0", "3.18.1"));
		assert!(!is_compatible("2.9.0", "3.0.0"));
		assert!(!is_compatible("4.0.0", "3.18.0"));
		assert!(is_compatible("", "3.18.0"));
	}
}
