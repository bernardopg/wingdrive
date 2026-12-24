//! Which paired device a command means.

use anyhow::Result;
use uuid::Uuid;
use wing_core::ops::network::{
	devices::output::PairedDeviceInfo,
	wingdrop::{WingdropPeer, WingdropPeersInput},
};

use crate::context::Context;
use crate::util::prelude::*;

/// A paired device, as either list of them has it.
pub(super) trait Paired: Clone {
	fn id(&self) -> Uuid;
	fn name(&self) -> &str;
	fn is_connected(&self) -> bool;
}

impl Paired for WingdropPeer {
	fn id(&self) -> Uuid {
		self.device_id
	}
	fn name(&self) -> &str {
		&self.device_name
	}
	fn is_connected(&self) -> bool {
		self.is_connected
	}
}

impl Paired for PairedDeviceInfo {
	fn id(&self) -> Uuid {
		self.id
	}
	fn name(&self) -> &str {
		&self.name
	}
	fn is_connected(&self) -> bool {
		self.is_connected
	}
}

/// The paired device called `wanted`, or with that ID.
pub(super) async fn find(ctx: &Context, wanted: &str) -> Result<WingdropPeer> {
	let peers: Vec<WingdropPeer> = execute_core_query!(ctx, WingdropPeersInput);
	pick(&peers, wanted)
}

/// As [`find`], but takes an ID as it is: the daemon says what is wrong with it.
pub(super) async fn find_id(ctx: &Context, wanted: &str) -> Result<Uuid> {
	match wanted.parse() {
		Ok(id) => Ok(id),
		Err(_) => Ok(find(ctx, wanted).await?.device_id),
	}
}

/// Two devices may have the same name, so a name counts only when one device
/// has it. Case decides when that leaves one.
pub(super) fn pick<T: Paired>(peers: &[T], wanted: &str) -> Result<T> {
	let matching =
		|same: &dyn Fn(&T) -> bool| -> Vec<&T> { peers.iter().filter(|peer| same(peer)).collect() };
	let mut found = match wanted.parse::<Uuid>() {
		Ok(id) => matching(&|peer| peer.id() == id),
		Err(_) => matching(&|peer| peer.name() == wanted),
	};
	if found.is_empty() {
		let lower = wanted.to_lowercase();
		found = matching(&|peer| peer.name().to_lowercase() == lower);
	}
	if let [one] = found[..] {
		return Ok(one.clone());
	}
	let list = |peers: Vec<&T>| -> String {
		peers
			.iter()
			.map(|peer| {
				let state = if peer.is_connected() {
					"connected"
				} else {
					"not connected"
				};
				format!("\n  {}  {} ({state})", peer.id(), peer.name())
			})
			.collect()
	};
	if !found.is_empty() {
		anyhow::bail!(
			"{} paired devices are called \"{wanted}\". Use the ID of one:{}",
			found.len(),
			list(found)
		);
	}
	if peers.is_empty() {
		anyhow::bail!("No device is paired with this one. See `wing network pair --help`.");
	}
	anyhow::bail!(
		"No paired device is called \"{wanted}\". Paired devices:{}",
		list(peers.iter().collect())
	)
}

#[cfg(test)]
mod tests {
	use super::*;

	fn peer(id: u128, name: &str) -> WingdropPeer {
		WingdropPeer {
			device_id: Uuid::from_u128(id),
			device_name: name.into(),
			is_connected: id % 2 == 1,
			auto_accept: false,
			auto_accept_since: None,
		}
	}

	fn picked(peers: &[WingdropPeer], wanted: &str) -> Result<Uuid, String> {
		pick(peers, wanted)
			.map(|peer| peer.device_id)
			.map_err(|error| error.to_string())
	}

	#[test]
	fn a_name_counts_when_one_device_has_it() {
		let peers = [
			peer(1, "Phone"),
			peer(2, "archlinux"),
			peer(3, "archlinux"),
			peer(4, "phone"),
			peer(5, "Tablet"),
		];
		let id = Uuid::from_u128;
		assert_eq!(picked(&peers, "Phone"), Ok(id(1)));
		assert_eq!(picked(&peers, "tablet"), Ok(id(5)));
		assert_eq!(picked(&peers, &id(3).to_string()), Ok(id(3)));

		let error = picked(&peers, "archlinux").unwrap_err();
		assert_eq!(
			error,
			format!(
				"2 paired devices are called \"archlinux\". Use the ID of one:\n  {}  archlinux (not connected)\n  {}  archlinux (connected)",
				id(2),
				id(3)
			)
		);
		// Neither is written that way.
		assert!(picked(&peers, "PHONE")
			.unwrap_err()
			.starts_with("2 paired devices"));
		let error = picked(&peers, "Server").unwrap_err();
		assert!(error.starts_with("No paired device is called \"Server\""));
		assert!(error.contains("Tablet"));
		assert!(picked(&peers, &id(9).to_string()).is_err());
		assert!(picked(&[], "Phone").unwrap_err().contains("No device"));
	}
}
