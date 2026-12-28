//! Finds the initiator of a pairing by its twelve words alone.
//!
//! mDNS needs multicast, which iOS denies to an app without a special entitlement and which
//! many networks filter. So the initiator also publishes a record that holds its node ID, under
//! a key that only the words give. The joiner derives the same key and reads the record. The
//! record lives in the same DNS service that already holds the address of every node.

use iroh::address_lookup::pkarr::{PkarrRelayClient, N0_DNS_PKARR_RELAY_PROD};
use iroh::endpoint_info::{EndpointData, EndpointInfo, UserData};
use iroh::{Endpoint, EndpointId, SecretKey};

use crate::service::network::{protocol::pairing::PairingCode, NetworkingError, Result};

/// Seconds a resolver may keep the record: a code is used within minutes.
const RECORD_TTL: u32 = 30;

/// The words are the only secret, so knowing this key means knowing the code. The public half
/// that the DNS service sees does not give the words away.
fn key_of(code: &PairingCode) -> SecretKey {
	SecretKey::from_bytes(&blake3::derive_key(
		"wingdrive.org 2026-12-27 pairing rendezvous",
		code.secret(),
	))
}

fn record(code: &PairingCode, initiator: EndpointId) -> Result<EndpointInfo> {
	let node_id = UserData::try_from(initiator.to_string()).map_err(failed)?;
	Ok(EndpointInfo::from_parts(
		key_of(code).public(),
		EndpointData::default().with_user_data(node_id),
	))
}

fn initiator_of(info: &EndpointInfo) -> Result<EndpointId> {
	let node_id = info
		.data
		.user_data()
		.ok_or_else(|| failed("the record holds no node ID"))?;
	node_id.as_ref().parse().map_err(failed)
}

fn client(endpoint: &Endpoint) -> Result<PkarrRelayClient> {
	Ok(PkarrRelayClient::new(
		N0_DNS_PKARR_RELAY_PROD.parse().map_err(failed)?,
		endpoint.tls_config().clone(),
		endpoint.dns_resolver().map_err(failed)?.clone(),
	))
}

fn failed(error: impl std::fmt::Display) -> NetworkingError {
	// With the cause: the outer error only names the lookup service.
	NetworkingError::ConnectionFailed(format!("{error:#}"))
}

/// Lets a joiner that has only the words of `code` find this node.
pub(super) async fn publish(endpoint: &Endpoint, code: &PairingCode) -> Result<()> {
	let packet = record(code, endpoint.id())?
		.to_pkarr_signed_packet(&key_of(code), RECORD_TTL)
		.map_err(failed)?;
	client(endpoint)?.publish(&packet).await.map_err(failed)
}

/// The node that shows the words of `code`.
pub(super) async fn look_up(endpoint: &Endpoint, code: &PairingCode) -> Result<EndpointId> {
	let packet = client(endpoint)?
		.resolve(key_of(code).public())
		.await
		.map_err(failed)?;
	initiator_of(&EndpointInfo::from_pkarr_signed_packet(&packet).map_err(failed)?)
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn a_wrong_code_does_not_name_the_internals() {
		use super::super::{why_nobody_was_found, NOT_ON_THIS_NETWORK, NO_RECORD_OF_THE_WORDS};

		let absent = [NOT_ON_THIS_NETWORK, NO_RECORD_OF_THE_WORDS].map(String::from);
		assert!(why_nobody_was_found(&absent).starts_with("No device shows this code"));
		let refused = [absent[1].clone(), "local network: could not connect".into()];
		assert!(why_nobody_was_found(&refused).contains("could not connect"));
	}

	#[test]
	fn the_words_alone_lead_to_the_initiator() {
		let node = SecretKey::generate().public();
		let shown = PairingCode::generate().unwrap().with_node_id(node);
		let typed = PairingCode::from_string(&shown.as_display()).unwrap();
		assert_eq!(typed.node_id(), None);
		assert_eq!(key_of(&typed).public(), key_of(&shown).public());

		let packet = record(&shown, node)
			.unwrap()
			.to_pkarr_signed_packet(&key_of(&shown), RECORD_TTL)
			.unwrap();
		let read = EndpointInfo::from_pkarr_signed_packet(&packet).unwrap();
		assert_eq!(initiator_of(&read).unwrap(), node);

		let other = PairingCode::generate().unwrap();
		assert_ne!(key_of(&other).public(), key_of(&shown).public());
	}
}
