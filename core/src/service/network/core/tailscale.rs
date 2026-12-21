//! # Private peer discovery
//! Only configured online addresses become candidates. QUIC still checks the requested endpoint ID.

use std::{
	collections::HashMap,
	net::{Ipv4Addr, SocketAddr},
	time::Duration,
};

use anyhow::{ensure, Context};
use futures::{stream, stream::BoxStream, StreamExt};
use iroh::{
	address_lookup::{AddressLookup, Error, Item},
	EndpointAddr, EndpointId,
};
use serde::Deserialize;

pub(super) const PORT: u16 = 47691;

#[derive(Debug, Clone)]
pub(super) struct TailscaleDiscovery(pub Vec<String>);

#[derive(Deserialize)]
struct Status {
	#[serde(rename = "BackendState")]
	state: String,
	#[serde(rename = "Self")]
	local: Peer,
	#[serde(rename = "Peer", default)]
	peers: HashMap<String, Peer>,
}

#[derive(Deserialize)]
struct Peer {
	#[serde(rename = "Online")]
	online: bool,
	#[serde(rename = "TailscaleIPs")]
	ips: Vec<String>,
}

impl Peer {
	fn ip(&self) -> Option<Ipv4Addr> {
		self.ips
			.iter()
			.filter_map(|s| s.parse::<Ipv4Addr>().ok())
			.find(|ip| ip.octets()[0] == 100 && (64..128).contains(&ip.octets()[1]))
	}
}

impl TailscaleDiscovery {
	async fn status() -> anyhow::Result<Status> {
		// The CLI locates the platform-specific LocalAPI socket and handles authentication.
		let output = tokio::time::timeout(
			Duration::from_secs(4),
			tokio::process::Command::new("tailscale")
				.args(["status", "--json"])
				.kill_on_drop(true)
				.output(),
		)
		.await??;
		ensure!(output.status.success(), "tailscale status failed");
		let status: Status = serde_json::from_slice(&output.stdout)?;
		ensure!(
			status.state == "Running" && status.local.online,
			"Tailscale is offline"
		);
		Ok(status)
	}

	pub(super) async fn bind_address() -> anyhow::Result<SocketAddr> {
		let ip = Self::status()
			.await?
			.local
			.ip()
			.context("Missing Tailscale IPv4 address")?;
		Ok((ip, PORT).into())
	}

	fn candidates(&self, status: Status, id: EndpointId) -> EndpointAddr {
		status
			.peers
			.values()
			.filter(|p| p.online)
			.filter_map(Peer::ip)
			.filter(|ip| self.0.contains(&ip.to_string()) && Some(*ip) != status.local.ip())
			.fold(EndpointAddr::new(id), |addr, ip| {
				addr.with_ip_addr((ip, PORT).into())
			})
	}
}

impl AddressLookup for TailscaleDiscovery {
	fn resolve(&self, id: EndpointId) -> Option<BoxStream<'static, Result<Item, Error>>> {
		let discovery = self.clone();
		Some(
			stream::once(async move {
				let status = Self::status()
					.await
					.map_err(|e| Error::from_err_box("tailscale", e.into_boxed_dyn_error()))?;
				Ok(Item::new(
					discovery.candidates(status, id).into(),
					"tailscale",
					None,
				))
			})
			.boxed(),
		)
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn discovery_intersects_online_and_explicit_ipv4_peers() {
		let status: Status = serde_json::from_str(
			r#"{"BackendState":"Running","Self":{"Online":true,"TailscaleIPs":["100.64.0.1"]},"Peer":{
 "a":{"Online":true,"TailscaleIPs":["100.64.0.2"]},
 "b":{"Online":false,"TailscaleIPs":["100.64.0.3"]},
 "c":{"Online":true,"TailscaleIPs":["100.64.0.4"]},
 "d":{"Online":true,"TailscaleIPs":["10.0.0.1"]}}}"#,
		)
		.unwrap();
		let discovery = TailscaleDiscovery(vec![
			"100.64.0.2".into(),
			"100.64.0.3".into(),
			"10.0.0.1".into(),
		]);
		let id = iroh::SecretKey::from_bytes(&[7; 32]).public();
		assert_eq!(
			discovery.candidates(status, id),
			EndpointAddr::new(id).with_ip_addr("100.64.0.2:47691".parse().unwrap())
		);
	}
}
