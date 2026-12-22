//! Proxy pairing without a network: the handlers exchange their messages
//! through the event loop command channel, which the tests read directly.

use tokio::sync::mpsc::UnboundedReceiver;

use super::*;
use crate::service::network::{
	core::event_loop::EventLoopCommand,
	device::{registry::tests::test_registry, PairingType, TrustLevel},
	utils::SilentLogger,
};

struct Peer {
	handler: PairingProtocolHandler,
	commands: UnboundedReceiver<EventLoopCommand>,
	_dir: tempfile::TempDir,
}

impl Peer {
	async fn new(identity_byte: u8) -> Self {
		let (registry, dir) = test_registry();
		let identity = NetworkIdentity::from_device_key(&[identity_byte; 32])
			.await
			.unwrap();
		let (sender, commands) = tokio::sync::mpsc::unbounded_channel();
		let handler = PairingProtocolHandler::new(
			identity,
			Arc::new(RwLock::new(registry)),
			Arc::new(SilentLogger),
			sender,
			None,
			Arc::default(),
		);
		Self {
			handler,
			commands,
			_dir: dir,
		}
	}

	async fn device_id(&self) -> Uuid {
		self.handler.get_device_info().await.unwrap().device_id
	}

	fn node_id(&self) -> EndpointId {
		self.handler.identity.node_id()
	}

	/// Returns the next pairing message the handler queued for the event loop.
	fn sent(&mut self) -> (EndpointId, PairingMessage) {
		match self.commands.try_recv().expect("a queued pairing message") {
			EventLoopCommand::SendMessageToNode {
				node_id,
				protocol,
				data,
			} => {
				assert_eq!(protocol, "pairing");
				(node_id, serde_json::from_slice(&data).unwrap())
			}
			_ => panic!("expected a SendMessageToNode command"),
		}
	}

	fn nothing_sent(&mut self) -> bool {
		self.commands.try_recv().is_err()
	}

	/// Reads the rejection reason of a ProxyPairingResponse sent to `to`.
	fn rejection(&mut self, to: EndpointId) -> String {
		let (node_id, message) = self.sent();
		assert_eq!(node_id, to);
		match message {
			PairingMessage::ProxyPairingResponse {
				accepted, reason, ..
			} => {
				assert!(!accepted);
				reason.expect("a rejection reason")
			}
			other => panic!("expected a proxy pairing response, got {other:?}"),
		}
	}
}

/// Runs the signed challenge exchange and returns the pairing session ID.
async fn pair_directly(initiator: &Peer, joiner: &Peer) -> Uuid {
	let joiner_info = joiner.handler.get_device_info().await.unwrap();
	let initiator_info = initiator.handler.get_device_info().await.unwrap();
	let id = initiator.handler.start_pairing_session().await.unwrap();
	let code = initiator.handler.get_current_pairing_code().await.unwrap();
	joiner.handler.join_pairing_session(id, code).await.unwrap();

	let request = PairingMessage::PairingRequest {
		session_id: id,
		device_info: joiner_info.clone(),
		public_key: joiner.handler.identity.public_key_bytes(),
	};
	let challenge = initiator
		.handler
		.handle_request(joiner_info.device_id, serde_json::to_vec(&request).unwrap())
		.await
		.unwrap();
	let PairingMessage::Challenge {
		challenge,
		device_info,
		..
	} = serde_json::from_slice(&challenge).unwrap()
	else {
		panic!("expected a challenge")
	};
	let response = joiner
		.handler
		.handle_pairing_challenge(id, challenge, device_info)
		.await
		.unwrap();
	let complete = initiator
		.handler
		.handle_request(joiner_info.device_id, response)
		.await
		.unwrap();
	joiner
		.handler
		.handle_response(initiator_info.device_id, initiator.node_id(), complete)
		.await
		.unwrap();
	id
}

/// Builds the request the voucher sends to `target`, as `start_proxy_vouching`
/// would over a live connection.
async fn vouch_request(
	voucher: &Peer,
	session_id: Uuid,
	target: Uuid,
	timestamp: crate::timestamp::Timestamp,
) -> PairingMessage {
	let session = voucher.handler.active_sessions.read().await[&session_id].clone();
	let vouchee_info = session.remote_device_info.unwrap();
	let vouchee_key = session.remote_public_key.unwrap();
	let voucher_id = voucher.device_id().await;
	let payload =
		voucher
			.handler
			.build_vouch_payload(session_id, &vouchee_info, &vouchee_key, timestamp);
	let signature = voucher.handler.sign_vouch_payload(&payload).unwrap();
	let (receiver_keys, _) = voucher
		.handler
		.derive_proxy_session_keys(
			voucher_id,
			target,
			vouchee_info.device_id,
			&vouchee_key,
			session.shared_secret.as_ref().unwrap(),
		)
		.unwrap();
	PairingMessage::ProxyPairingRequest {
		session_id,
		vouchee_device_info: vouchee_info,
		vouchee_public_key: vouchee_key,
		voucher_device_id: voucher_id,
		voucher_signature: signature,
		timestamp,
		proxied_session_keys: receiver_keys,
	}
}

/// A voucher paired with both the new device and an existing peer.
struct Triangle {
	voucher: Peer,
	vouchee: Peer,
	target: Peer,
	session_id: Uuid,
}

async fn triangle() -> Triangle {
	let voucher = Peer::new(31).await;
	let vouchee = Peer::new(32).await;
	let target = Peer::new(33).await;
	pair_directly(&voucher, &target).await;
	let session_id = pair_directly(&voucher, &vouchee).await;
	Triangle {
		voucher,
		vouchee,
		target,
		session_id,
	}
}

fn status_of(session: &VouchingSession, device_id: Uuid) -> (VouchStatus, Option<String>) {
	let vouch = session
		.vouches
		.iter()
		.find(|v| v.device_id == device_id)
		.expect("a vouch entry for the device");
	(vouch.status.clone(), vouch.reason.clone())
}

#[tokio::test]
async fn a_vouched_device_pairs_with_the_target_through_the_voucher() {
	let mut t = triangle().await;
	let target_id = t.target.device_id().await;
	let vouchee_id = t.vouchee.device_id().await;
	let voucher_id = t.voucher.device_id().await;

	// Direct pairing opened a vouching session for the new device.
	let pending = t
		.voucher
		.handler
		.get_vouching_session(t.session_id)
		.await
		.unwrap();
	assert!(matches!(pending.state, VouchingSessionState::Pending));
	assert_eq!(pending.vouchee_device_id, vouchee_id);

	// Without a live connection the vouch waits in the queue.
	let started = t
		.voucher
		.handler
		.start_proxy_vouching(t.session_id, vec![target_id])
		.await
		.unwrap();
	assert!(matches!(started.state, VouchingSessionState::InProgress));
	assert!(matches!(
		status_of(&started, target_id).0,
		VouchStatus::Queued
	));
	assert!(t.voucher.nothing_sent());

	let request = vouch_request(
		&t.voucher,
		t.session_id,
		target_id,
		crate::timestamp::Timestamp::now(),
	)
	.await;
	t.target
		.handler
		.handle_pairing_message(request.clone(), t.voucher.node_id())
		.await
		.unwrap();

	let (to, response) = t.target.sent();
	assert_eq!(to, t.voucher.node_id());
	let PairingMessage::ProxyPairingResponse {
		accepting_device_id,
		accepted,
		..
	} = &response
	else {
		panic!("expected an acceptance")
	};
	assert!(*accepted);
	assert_eq!(*accepting_device_id, target_id);

	// The same vouch cannot be replayed once the device is paired.
	t.target
		.handler
		.handle_pairing_message(request, t.voucher.node_id())
		.await
		.unwrap();
	assert_eq!(
		t.target.rejection(t.voucher.node_id()),
		"Device already paired"
	);

	t.voucher
		.handler
		.handle_pairing_message(response, t.target.node_id())
		.await
		.unwrap();
	let finished = t
		.voucher
		.handler
		.get_vouching_session(t.session_id)
		.await
		.unwrap();
	assert!(matches!(finished.state, VouchingSessionState::Completed));
	assert!(matches!(
		status_of(&finished, target_id).0,
		VouchStatus::Accepted
	));
	assert!(t.voucher.handler.vouching_keys.read().await.is_empty());

	let (to, complete) = t.voucher.sent();
	assert_eq!(to, t.vouchee.node_id());
	let PairingMessage::ProxyPairingComplete {
		accepted_by,
		rejected_by,
		voucher_device_id,
		..
	} = &complete
	else {
		panic!("expected the completion for the vouchee")
	};
	assert_eq!(*voucher_device_id, voucher_id);
	assert_eq!(accepted_by.len(), 1);
	assert!(rejected_by.is_empty());

	t.vouchee
		.handler
		.handle_pairing_message(complete, t.voucher.node_id())
		.await
		.unwrap();

	let vouchee_registry = t.vouchee.handler.device_registry.read().await;
	let target_registry = t.target.handler.device_registry.read().await;
	let vouchee_keys = vouchee_registry.get_session_keys(target_id).unwrap();
	let target_keys = target_registry.get_session_keys(vouchee_id).unwrap();
	assert!(vouchee_keys.send_key == target_keys.receive_key);
	assert!(vouchee_keys.receive_key == target_keys.send_key);
	assert!(vouchee_keys.send_key != vouchee_keys.receive_key);

	for (registry, device) in [
		(&vouchee_registry, target_id),
		(&target_registry, vouchee_id),
	] {
		let stored = registry
			.get_persisted_device(device)
			.await
			.unwrap()
			.unwrap();
		assert!(matches!(stored.pairing_type, PairingType::Proxied));
		assert_eq!(stored.vouched_by, Some(voucher_id));
		assert!(stored.vouched_at.is_some());
	}
}

#[tokio::test]
async fn the_target_refuses_vouches_it_cannot_verify() {
	let mut t = triangle().await;
	let target_id = t.target.device_id().await;
	let voucher_node = t.voucher.node_id();
	let now = crate::timestamp::Timestamp::now();
	let valid = vouch_request(&t.voucher, t.session_id, target_id, now).await;

	// A known voucher must speak from its own node.
	let stranger = iroh::SecretKey::generate().public();
	t.target
		.handler
		.handle_pairing_message(valid.clone(), stranger)
		.await
		.unwrap();
	assert_eq!(t.target.rejection(stranger), "Voucher node mismatch");

	// An unknown voucher is refused.
	let PairingMessage::ProxyPairingRequest {
		session_id,
		vouchee_device_info,
		vouchee_public_key,
		voucher_signature,
		timestamp,
		proxied_session_keys,
		..
	} = valid.clone()
	else {
		unreachable!()
	};
	let unknown = PairingMessage::ProxyPairingRequest {
		session_id,
		vouchee_device_info: vouchee_device_info.clone(),
		vouchee_public_key: vouchee_public_key.clone(),
		voucher_device_id: Uuid::new_v4(),
		voucher_signature: voucher_signature.clone(),
		timestamp,
		proxied_session_keys: proxied_session_keys.clone(),
	};
	t.target
		.handler
		.handle_pairing_message(unknown, stranger)
		.await
		.unwrap();
	assert_eq!(t.target.rejection(stranger), "Voucher not paired");

	// A tampered signature fails verification.
	let mut forged_signature = voucher_signature.clone();
	forged_signature[0] ^= 0xff;
	let forged = PairingMessage::ProxyPairingRequest {
		session_id,
		vouchee_device_info: vouchee_device_info.clone(),
		vouchee_public_key: vouchee_public_key.clone(),
		voucher_device_id: t.voucher.device_id().await,
		voucher_signature: forged_signature,
		timestamp,
		proxied_session_keys: proxied_session_keys.clone(),
	};
	t.target
		.handler
		.handle_pairing_message(forged, voucher_node)
		.await
		.unwrap();
	assert_eq!(
		t.target.rejection(voucher_node),
		"Invalid voucher signature"
	);

	// A signature older than the configured maximum age has expired.
	let stale = vouch_request(
		&t.voucher,
		t.session_id,
		target_id,
		now - ::time::Duration::hours(1),
	)
	.await;
	t.target
		.handler
		.handle_pairing_message(stale, voucher_node)
		.await
		.unwrap();
	assert_eq!(t.target.rejection(voucher_node), "Vouch signature expired");

	// Keys that do not differ per direction are refused.
	let mut flat_keys = proxied_session_keys.clone();
	flat_keys.receive_key = flat_keys.send_key.clone();
	let flat = PairingMessage::ProxyPairingRequest {
		session_id,
		vouchee_device_info: vouchee_device_info.clone(),
		vouchee_public_key: vouchee_public_key.clone(),
		voucher_device_id: t.voucher.device_id().await,
		voucher_signature: voucher_signature.clone(),
		timestamp,
		proxied_session_keys: flat_keys,
	};
	t.target
		.handler
		.handle_pairing_message(flat, voucher_node)
		.await
		.unwrap();
	assert_eq!(t.target.rejection(voucher_node), "Invalid session keys");

	// A malformed vouchee key is an error, not a reply.
	let bad_key = PairingMessage::ProxyPairingRequest {
		session_id,
		vouchee_device_info,
		vouchee_public_key: vec![1, 2, 3],
		voucher_device_id: t.voucher.device_id().await,
		voucher_signature,
		timestamp,
		proxied_session_keys,
	};
	assert!(t
		.target
		.handler
		.handle_pairing_message(bad_key, voucher_node)
		.await
		.is_err());

	// An untrusted voucher cannot vouch.
	let voucher_id = t.voucher.device_id().await;
	t.target
		.handler
		.device_registry
		.read()
		.await
		.persistence()
		.set_device_trust_level(voucher_id, TrustLevel::Unreliable)
		.await
		.unwrap();
	t.target
		.handler
		.handle_pairing_message(valid, voucher_node)
		.await
		.unwrap();
	assert_eq!(
		t.target.rejection(voucher_node),
		"Voucher not trusted for proxy pairing"
	);

	let target_registry = t.target.handler.device_registry.read().await;
	assert!(target_registry
		.get_device_state(t.vouchee.device_id().await)
		.is_none());
}

#[tokio::test]
async fn a_vouch_waits_for_the_user_when_auto_accept_is_off() {
	let mut t = triangle().await;
	let target_id = t.target.device_id().await;
	let vouchee_id = t.vouchee.device_id().await;
	let voucher_node = t.voucher.node_id();
	t.target
		.handler
		.set_proxy_config(ProxyPairingConfig {
			auto_accept_vouched: false,
			..ProxyPairingConfig::default()
		})
		.await;

	assert!(t
		.target
		.handler
		.confirm_proxy_pairing(t.session_id, true)
		.await
		.is_err());

	let request = vouch_request(
		&t.voucher,
		t.session_id,
		target_id,
		crate::timestamp::Timestamp::now(),
	)
	.await;
	t.target
		.handler
		.handle_pairing_message(request.clone(), voucher_node)
		.await
		.unwrap();
	assert!(t.target.nothing_sent());
	assert!(t
		.target
		.handler
		.pending_proxy_confirmations
		.read()
		.await
		.contains_key(&t.session_id));

	t.target
		.handler
		.confirm_proxy_pairing(t.session_id, false)
		.await
		.unwrap();
	assert_eq!(
		t.target.rejection(voucher_node),
		"User rejected proxy pairing"
	);
	assert!(t
		.target
		.handler
		.device_registry
		.read()
		.await
		.get_device_state(vouchee_id)
		.is_none());

	t.target
		.handler
		.handle_pairing_message(request, voucher_node)
		.await
		.unwrap();
	t.target
		.handler
		.confirm_proxy_pairing(t.session_id, true)
		.await
		.unwrap();
	let (to, response) = t.target.sent();
	assert_eq!(to, voucher_node);
	assert!(matches!(
		response,
		PairingMessage::ProxyPairingResponse { accepted: true, .. }
	));
	let stored = t
		.target
		.handler
		.device_registry
		.read()
		.await
		.get_persisted_device(vouchee_id)
		.await
		.unwrap()
		.unwrap();
	assert!(matches!(stored.pairing_type, PairingType::Proxied));
}

#[tokio::test]
async fn invalid_vouch_targets_are_rejected_and_the_vouchee_is_told() {
	let mut t = triangle().await;
	let voucher_id = t.voucher.device_id().await;
	let vouchee_id = t.vouchee.device_id().await;
	let unknown = Uuid::new_v4();

	let session = t
		.voucher
		.handler
		.start_proxy_vouching(t.session_id, vec![voucher_id, vouchee_id, unknown])
		.await
		.unwrap();
	assert!(matches!(session.state, VouchingSessionState::Completed));
	for (device, reason) in [
		(voucher_id, "Invalid vouch target"),
		(vouchee_id, "Invalid vouch target"),
		(unknown, "Target device not paired"),
	] {
		let (status, why) = status_of(&session, device);
		assert!(matches!(status, VouchStatus::Rejected));
		assert_eq!(why.as_deref(), Some(reason));
	}

	let (to, complete) = t.voucher.sent();
	assert_eq!(to, t.vouchee.node_id());
	let PairingMessage::ProxyPairingComplete {
		accepted_by,
		rejected_by,
		..
	} = &complete
	else {
		panic!("expected the completion for the vouchee")
	};
	assert!(accepted_by.is_empty());
	assert_eq!(rejected_by.len(), 3);

	// The vouchee records nothing when every target refused.
	t.vouchee
		.handler
		.handle_pairing_message(complete, t.voucher.node_id())
		.await
		.unwrap();
	assert_eq!(
		t.vouchee
			.handler
			.device_registry
			.read()
			.await
			.get_paired_devices()
			.len(),
		1
	);
}

#[tokio::test]
async fn vouching_requires_a_completed_pairing_session() {
	let mut t = triangle().await;
	assert!(t
		.voucher
		.handler
		.start_proxy_vouching(Uuid::new_v4(), vec![])
		.await
		.is_err());

	let open = t.voucher.handler.start_pairing_session().await.unwrap();
	assert!(t
		.voucher
		.handler
		.start_proxy_vouching(open, vec![])
		.await
		.is_err());

	// No targets finishes the vouching session at once.
	let session = t
		.voucher
		.handler
		.start_proxy_vouching(t.session_id, vec![])
		.await
		.unwrap();
	assert!(matches!(session.state, VouchingSessionState::Completed));
	let (to, _) = t.voucher.sent();
	assert_eq!(to, t.vouchee.node_id());

	// A response for an unknown session changes nothing.
	t.voucher
		.handler
		.handle_proxy_pairing_response(Uuid::new_v4(), Uuid::new_v4(), true, None)
		.await
		.unwrap();
	assert!(t.voucher.nothing_sent());
}

#[tokio::test]
async fn auto_vouch_sends_new_devices_to_every_paired_peer() {
	let voucher = Peer::new(41).await;
	let target = Peer::new(42).await;
	let vouchee = Peer::new(43).await;
	pair_directly(&voucher, &target).await;
	voucher
		.handler
		.set_proxy_config(ProxyPairingConfig {
			auto_vouch_to_all: true,
			..ProxyPairingConfig::default()
		})
		.await;

	let session_id = pair_directly(&voucher, &vouchee).await;
	let session = voucher
		.handler
		.get_vouching_session(session_id)
		.await
		.unwrap();
	assert!(matches!(session.state, VouchingSessionState::InProgress));
	assert_eq!(session.vouches.len(), 1);
	assert_eq!(session.vouches[0].device_id, target.device_id().await);
	assert!(matches!(session.vouches[0].status, VouchStatus::Queued));
}

#[tokio::test]
async fn the_vouching_queue_retires_entries_that_can_no_longer_be_sent() {
	let mut t = triangle().await;
	let target_id = t.target.device_id().await;
	let dir = tempfile::TempDir::new().unwrap();
	t.voucher
		.handler
		.init_vouching_queue(dir.path().to_path_buf())
		.await
		.unwrap();
	t.voucher
		.handler
		.start_proxy_vouching(t.session_id, vec![target_id])
		.await
		.unwrap();

	let queue = t
		.voucher
		.handler
		.vouching_queue
		.read()
		.await
		.clone()
		.unwrap();
	let entries = queue.list_entries().await.unwrap();
	assert_eq!(entries.len(), 1);
	let entry = entries[0].clone();
	assert!(matches!(entry.status, VouchQueueStatus::Queued));
	assert_eq!(entry.target_device_id, target_id);

	// Without an endpoint a queued entry stays put.
	t.voucher.handler.process_vouching_queue().await.unwrap();
	assert_eq!(queue.list_entries().await.unwrap().len(), 1);
	assert!(t.voucher.nothing_sent());

	// An entry whose vouching session is gone is dropped silently.
	let orphan = VouchingQueueEntry {
		session_id: Uuid::new_v4(),
		..entry.clone()
	};
	queue.upsert_entry(&orphan).await.unwrap();

	// Too many retries make the target unreachable.
	queue
		.upsert_entry(&VouchingQueueEntry {
			retry_count: 5,
			..entry.clone()
		})
		.await
		.unwrap();
	t.voucher.handler.process_vouching_queue().await.unwrap();
	assert!(queue.list_entries().await.unwrap().is_empty());

	let session = t
		.voucher
		.handler
		.get_vouching_session(t.session_id)
		.await
		.unwrap();
	let (status, reason) = status_of(&session, target_id);
	assert!(matches!(status, VouchStatus::Unreachable));
	assert_eq!(reason.as_deref(), Some("Vouch retry limit exceeded"));
	assert!(matches!(session.state, VouchingSessionState::Completed));

	let (_, complete) = t.voucher.sent();
	let PairingMessage::ProxyPairingComplete { rejected_by, .. } = complete else {
		panic!("expected the completion for the vouchee")
	};
	assert_eq!(rejected_by.len(), 1);
	assert_eq!(rejected_by[0].reason, "Vouch retry limit exceeded");
}

#[tokio::test]
async fn expired_and_unanswered_vouches_become_unreachable() {
	for (entry_change, expected) in [
		(
			Box::new(|entry: &mut VouchingQueueEntry| {
				entry.expires_at =
					crate::timestamp::Timestamp::now() - ::time::Duration::seconds(1);
			}) as Box<dyn Fn(&mut VouchingQueueEntry)>,
			"Vouch expired",
		),
		(
			Box::new(|entry: &mut VouchingQueueEntry| {
				entry.status = VouchQueueStatus::Waiting;
				entry.last_attempt_at =
					Some(crate::timestamp::Timestamp::now() - ::time::Duration::hours(1));
			}),
			"Proxy response timeout",
		),
	] {
		let t = triangle().await;
		let target_id = t.target.device_id().await;
		let dir = tempfile::TempDir::new().unwrap();
		t.voucher
			.handler
			.init_vouching_queue(dir.path().to_path_buf())
			.await
			.unwrap();
		t.voucher
			.handler
			.start_proxy_vouching(t.session_id, vec![target_id])
			.await
			.unwrap();
		let queue = t
			.voucher
			.handler
			.vouching_queue
			.read()
			.await
			.clone()
			.unwrap();
		let mut entry = queue.list_entries().await.unwrap().remove(0);
		entry_change(&mut entry);
		queue.upsert_entry(&entry).await.unwrap();

		t.voucher.handler.process_vouching_queue().await.unwrap();
		assert!(queue.list_entries().await.unwrap().is_empty());
		let session = t
			.voucher
			.handler
			.get_vouching_session(t.session_id)
			.await
			.unwrap();
		let (status, reason) = status_of(&session, target_id);
		assert!(matches!(status, VouchStatus::Unreachable));
		assert_eq!(reason.as_deref(), Some(expected));
	}
}

#[tokio::test]
async fn a_rejected_vouch_drops_its_keys_and_queue_entry() {
	let t = triangle().await;
	let target_id = t.target.device_id().await;
	let dir = tempfile::TempDir::new().unwrap();
	t.voucher
		.handler
		.init_vouching_queue(dir.path().to_path_buf())
		.await
		.unwrap();
	t.voucher
		.handler
		.start_proxy_vouching(t.session_id, vec![target_id])
		.await
		.unwrap();
	assert!(t
		.voucher
		.handler
		.vouching_keys
		.read()
		.await
		.contains_key(&(t.session_id, target_id)));

	t.voucher
		.handler
		.handle_proxy_pairing_response(
			t.session_id,
			target_id,
			false,
			Some("not today".to_string()),
		)
		.await
		.unwrap();

	assert!(t.voucher.handler.vouching_keys.read().await.is_empty());
	let queue = t
		.voucher
		.handler
		.vouching_queue
		.read()
		.await
		.clone()
		.unwrap();
	assert!(queue.list_entries().await.unwrap().is_empty());
	let session = t
		.voucher
		.handler
		.get_vouching_session(t.session_id)
		.await
		.unwrap();
	let (status, reason) = status_of(&session, target_id);
	assert!(matches!(status, VouchStatus::Rejected));
	assert_eq!(reason.as_deref(), Some("not today"));
}
