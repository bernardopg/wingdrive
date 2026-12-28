use super::*;
use crate::service::network::{device::registry::tests::test_registry, utils::SilentLogger};

async fn fixture(identity_byte: u8) -> (PairingProtocolHandler, tempfile::TempDir) {
	let (registry, dir) = test_registry();
	let identity = NetworkIdentity::from_device_key(&[identity_byte; 32])
		.await
		.unwrap();
	let (commands, _) = tokio::sync::mpsc::unbounded_channel();
	let handler = PairingProtocolHandler::new(
		identity,
		Arc::new(RwLock::new(registry)),
		Arc::new(SilentLogger),
		commands,
		None,
		Arc::default(),
	);
	(handler, dir)
}

#[tokio::test]
async fn the_latest_pairing_code_follows_session_order_and_cancellation() {
	let (handler, _dir) = fixture(7).await;
	assert!(handler.get_current_pairing_code().await.is_none());

	let mut session_ids = Vec::new();
	for _ in 0..24 {
		let id = handler.start_pairing_session().await.unwrap();
		session_ids.push(id);
		assert_eq!(
			handler
				.get_current_pairing_code()
				.await
				.unwrap()
				.session_id(),
			id
		);
	}

	handler.cancel_session(session_ids.remove(8)).await.unwrap();

	while let Some(id) = session_ids.pop() {
		handler.cancel_session(id).await.unwrap();
		assert_eq!(
			handler
				.get_current_pairing_code()
				.await
				.map(|code| code.session_id()),
			session_ids.last().copied()
		);
	}
}

#[tokio::test]
async fn an_expired_session_and_duplicate_join_are_handled_without_networking() {
	let (handler, _dir) = fixture(7).await;
	let first = handler.start_pairing_session().await.unwrap();
	let joined = PairingCode::generate().unwrap();
	let joined_id = joined.session_id();

	handler
		.join_pairing_session(joined_id, joined.clone())
		.await
		.unwrap();
	assert!(handler
		.join_pairing_session(joined_id, joined)
		.await
		.is_err());
	assert_eq!(
		handler
			.get_current_pairing_code()
			.await
			.unwrap()
			.session_id(),
		joined_id
	);

	handler
		.active_sessions
		.write()
		.await
		.get_mut(&joined_id)
		.unwrap()
		.created_at = crate::timestamp::Timestamp::now() - ::time::Duration::minutes(11);
	assert_eq!(handler.cleanup_expired_sessions().await.unwrap(), 1);
	assert_eq!(handler.cleanup_expired_sessions().await.unwrap(), 0);
	assert_eq!(
		handler
			.get_current_pairing_code()
			.await
			.unwrap()
			.session_id(),
		first
	);
}

#[tokio::test]
async fn signed_pairing_registers_both_peers_and_persists_matching_keys() {
	let (initiator, _initiator_dir) = fixture(11).await;
	let (joiner, _joiner_dir) = fixture(23).await;
	let initiator_info = initiator.get_device_info().await.unwrap();
	let joiner_info = joiner.get_device_info().await.unwrap();
	assert_ne!(initiator_info.device_id, joiner_info.device_id);

	let id = initiator.start_pairing_session().await.unwrap();
	let code = initiator.get_current_pairing_code().await.unwrap();
	assert_eq!(id, code.session_id());
	joiner.join_pairing_session(id, code).await.unwrap();
	let request = PairingMessage::PairingRequest {
		session_id: id,
		device_info: joiner_info.clone(),
		public_key: joiner.identity.public_key_bytes(),
	};

	let response = initiator
		.handle_request(joiner_info.device_id, serde_json::to_vec(&request).unwrap())
		.await
		.unwrap();
	let PairingMessage::Challenge {
		session_id,
		challenge,
		device_info,
	} = serde_json::from_slice(&response).unwrap()
	else {
		panic!("expected the initiator's challenge")
	};
	assert_eq!(session_id, id);
	assert_eq!(device_info.device_id, initiator_info.device_id);

	let response = joiner
		.handle_pairing_challenge(session_id, challenge, device_info)
		.await
		.unwrap();
	let complete = initiator
		.handle_request(joiner_info.device_id, response)
		.await
		.unwrap();
	let PairingMessage::Complete {
		session_id,
		success,
		reason,
	} = serde_json::from_slice(&complete).unwrap()
	else {
		panic!("expected the signed challenge to complete the pairing")
	};
	assert_eq!(session_id, id);
	assert!(success);
	assert!(reason.is_none());

	joiner
		.handle_completion(
			session_id,
			success,
			reason,
			initiator_info.device_id,
			initiator_info.network_fingerprint.node_id.parse().unwrap(),
		)
		.await
		.unwrap();

	let initiator_registry = initiator.device_registry.read().await;
	let joiner_registry = joiner.device_registry.read().await;
	let initiator_credentials = initiator_registry
		.get_persisted_device(joiner_info.device_id)
		.await
		.unwrap();
	let joiner_credentials = joiner_registry
		.get_persisted_device(initiator_info.device_id)
		.await
		.unwrap();
	assert!(initiator_credentials.is_some() && joiner_credentials.is_some());
	let initiator_keys = initiator_registry
		.get_session_keys(joiner_info.device_id)
		.unwrap();
	let joiner_keys = joiner_registry
		.get_session_keys(initiator_info.device_id)
		.unwrap();
	assert!(initiator_keys.send_key == joiner_keys.receive_key);
	assert!(initiator_keys.receive_key == joiner_keys.send_key);

	for handler in [&initiator, &joiner] {
		let sessions = handler.get_active_sessions().await;
		assert_eq!(sessions.len(), 1);
		assert!(matches!(sessions[0].state, PairingState::Completed));
	}
}

async fn write_frame(stream: &mut (impl tokio::io::AsyncWrite + Unpin), payload: &[u8]) {
	use tokio::io::AsyncWriteExt;
	stream
		.write_all(&(payload.len() as u32).to_be_bytes())
		.await
		.unwrap();
	stream.write_all(payload).await.unwrap();
	stream.flush().await.unwrap();
}

async fn read_frame(stream: &mut (impl tokio::io::AsyncRead + Unpin)) -> Vec<u8> {
	use tokio::io::AsyncReadExt;
	let mut len = [0u8; 4];
	stream.read_exact(&mut len).await.unwrap();
	let mut payload = vec![0u8; u32::from_be_bytes(len) as usize];
	stream.read_exact(&mut payload).await.unwrap();
	payload
}

/// Serves `handler` on one end of an in-memory pipe and returns the other end.
fn serve(
	handler: Arc<PairingProtocolHandler>,
	remote: EndpointId,
) -> (tokio::io::DuplexStream, tokio::task::JoinHandle<()>) {
	let (client, server) = tokio::io::duplex(64 * 1024);
	let (read, write) = tokio::io::split(server);
	let task = tokio::spawn(async move {
		handler
			.handle_stream(Box::new(write), Box::new(read), remote)
			.await;
	});
	(client, task)
}

#[tokio::test]
async fn pairing_completes_over_a_framed_stream() {
	let (initiator, _initiator_dir) = fixture(41).await;
	let (joiner, _joiner_dir) = fixture(42).await;
	let initiator = Arc::new(initiator);
	let joiner_info = joiner.get_device_info().await.unwrap();
	let initiator_info = initiator.get_device_info().await.unwrap();

	let id = initiator.start_pairing_session().await.unwrap();
	let code = initiator.get_current_pairing_code().await.unwrap();
	joiner.join_pairing_session(id, code).await.unwrap();

	let (mut stream, task) = serve(initiator.clone(), joiner.identity.node_id());
	let request = PairingMessage::PairingRequest {
		session_id: id,
		device_info: joiner_info.clone(),
		public_key: joiner.identity.public_key_bytes(),
	};
	write_frame(&mut stream, &serde_json::to_vec(&request).unwrap()).await;
	let challenge = read_frame(&mut stream).await;

	// The joiner answers the challenge through handle_response without an
	// endpoint, so it records the failure to send instead of hanging.
	joiner
		.handle_response(
			initiator_info.device_id,
			initiator.identity.node_id(),
			challenge.clone(),
		)
		.await
		.unwrap();
	assert!(matches!(
		&joiner.get_active_sessions().await[0].state,
		PairingState::Failed { reason } if reason == "No endpoint available"
	));

	// Retry the challenge by hand and send the response over the stream.
	joiner
		.active_sessions
		.write()
		.await
		.get_mut(&id)
		.unwrap()
		.state = PairingState::Scanning;
	let PairingMessage::Challenge {
		challenge,
		device_info,
		..
	} = serde_json::from_slice(&challenge).unwrap()
	else {
		panic!("expected a challenge frame")
	};
	// A longer "challenge" could be an access record, and the joiner would sign it.
	let record = crate::library::access::record::Record::new(
		Uuid::nil(),
		crate::library::access::record::Statement::Root {
			manager: crate::library::access::record::Key::ed25519(&[1; 32]),
			first_way: crate::library::access::record::Key::ed25519(&[2; 32]),
			name: String::new(),
		},
	);
	let forged = record.to_sign().unwrap();
	assert!(joiner
		.handle_pairing_challenge(id, forged, device_info.clone())
		.await
		.is_err());
	let response = joiner
		.handle_pairing_challenge(id, challenge, device_info)
		.await
		.unwrap();
	write_frame(&mut stream, &response).await;
	let complete = read_frame(&mut stream).await;
	drop(stream);
	task.await.unwrap();

	joiner
		.handle_response(
			initiator_info.device_id,
			initiator.identity.node_id(),
			complete,
		)
		.await
		.unwrap();
	for handler in [initiator.as_ref(), &joiner] {
		assert!(matches!(
			handler.get_active_sessions().await[0].state,
			PairingState::Completed
		));
	}
	// The stream path names the joiner by its node until the pairing stores it.
	assert_eq!(
		initiator
			.device_registry
			.read()
			.await
			.get_device_by_node(joiner.identity.node_id()),
		Some(joiner_info.device_id)
	);
}

#[tokio::test]
async fn the_stream_closes_on_oversized_or_malformed_frames() {
	let (handler, _dir) = fixture(43).await;
	let handler = Arc::new(handler);
	let remote = iroh::SecretKey::generate().public();

	let (mut stream, task) = serve(handler.clone(), remote);
	{
		use tokio::io::AsyncWriteExt;
		stream
			.write_all(&((MAX_MESSAGE_SIZE as u32) + 1).to_be_bytes())
			.await
			.unwrap();
	}
	task.await.unwrap();

	let (mut stream, task) = serve(handler.clone(), remote);
	write_frame(&mut stream, b"not json").await;
	task.await.unwrap();

	// A message the handler rejects also ends the stream without a reply.
	let (mut stream, task) = serve(handler.clone(), remote);
	let bad = PairingMessage::Response {
		session_id: Uuid::new_v4(),
		response: vec![0; 64],
		device_info: handler.get_device_info().await.unwrap(),
	};
	write_frame(&mut stream, &serde_json::to_vec(&bad).unwrap()).await;
	task.await.unwrap();

	// A truncated frame closes the stream too.
	let (mut stream, task) = serve(handler, remote);
	{
		use tokio::io::AsyncWriteExt;
		stream.write_all(&16u32.to_be_bytes()).await.unwrap();
		stream.write_all(b"short").await.unwrap();
	}
	drop(stream);
	task.await.unwrap();
}

#[tokio::test]
async fn a_forged_challenge_response_fails_both_sides() {
	let (initiator, _initiator_dir) = fixture(51).await;
	let (joiner, _joiner_dir) = fixture(52).await;
	let joiner_info = joiner.get_device_info().await.unwrap();
	let initiator_info = initiator.get_device_info().await.unwrap();
	let id = initiator.start_pairing_session().await.unwrap();
	let code = initiator.get_current_pairing_code().await.unwrap();
	joiner.join_pairing_session(id, code).await.unwrap();

	// A response before any request finds no challenge and fails the session.
	let early = PairingMessage::Response {
		session_id: id,
		response: vec![0; 64],
		device_info: joiner_info.clone(),
	};
	assert!(initiator
		.handle_request(joiner_info.device_id, serde_json::to_vec(&early).unwrap())
		.await
		.is_err());
	assert!(matches!(
		initiator.get_active_sessions().await[0].state,
		PairingState::Failed { .. }
	));

	let request = PairingMessage::PairingRequest {
		session_id: id,
		device_info: joiner_info.clone(),
		public_key: joiner.identity.public_key_bytes(),
	};
	initiator
		.handle_request(joiner_info.device_id, serde_json::to_vec(&request).unwrap())
		.await
		.unwrap();

	// Signed by a different key than the one in the request.
	let forger = NetworkIdentity::from_device_key(&[99; 32]).await.unwrap();
	let PairingState::ChallengeReceived { challenge } =
		initiator.get_active_sessions().await[0].state.clone()
	else {
		panic!("expected the initiator to wait for the response")
	};
	let forged = PairingMessage::Response {
		session_id: id,
		response: forger.sign(&challenge).unwrap(),
		device_info: joiner_info.clone(),
	};
	let complete = initiator
		.handle_request(joiner_info.device_id, serde_json::to_vec(&forged).unwrap())
		.await
		.unwrap();
	let PairingMessage::Complete {
		success, reason, ..
	} = serde_json::from_slice(&complete).unwrap()
	else {
		panic!("expected a failure completion")
	};
	assert!(!success);
	assert!(matches!(
		&initiator.get_active_sessions().await[0].state,
		PairingState::Failed { reason } if reason == "Invalid challenge signature"
	));
	assert!(initiator
		.device_registry
		.read()
		.await
		.get_device_state(joiner_info.device_id)
		.is_none());

	joiner
		.handle_response(
			initiator_info.device_id,
			initiator.identity.node_id(),
			complete,
		)
		.await
		.unwrap();
	assert!(matches!(
		&joiner.get_active_sessions().await[0].state,
		PairingState::Failed { reason: why } if Some(why) == reason.as_ref()
	));
}

#[tokio::test]
async fn malformed_and_misrouted_messages_are_refused() {
	let (handler, _dir) = fixture(61).await;
	let node = iroh::SecretKey::generate().public();
	let device = Uuid::new_v4();

	assert!(handler.handle_request(device, b"{".to_vec()).await.is_err());
	assert!(handler
		.handle_response(device, node, b"{".to_vec())
		.await
		.is_err());

	// A request with a key of the wrong length is refused before any state changes.
	let id = handler.start_pairing_session().await.unwrap();
	let bad_key = PairingMessage::PairingRequest {
		session_id: id,
		device_info: handler.get_device_info().await.unwrap(),
		public_key: vec![1; 5],
	};
	assert!(handler
		.handle_request(device, serde_json::to_vec(&bad_key).unwrap())
		.await
		.is_err());
	assert!(matches!(
		&handler.get_active_sessions().await[0].state,
		PairingState::Failed { .. }
	));

	// Messages for the other direction are ignored.
	let complete = PairingMessage::Complete {
		session_id: id,
		success: true,
		reason: None,
	};
	assert!(handler
		.handle_request(device, serde_json::to_vec(&complete).unwrap())
		.await
		.unwrap()
		.is_empty());
	let request = PairingMessage::PairingRequest {
		session_id: id,
		device_info: handler.get_device_info().await.unwrap(),
		public_key: handler.identity.public_key_bytes(),
	};
	handler
		.handle_response(device, node, serde_json::to_vec(&request).unwrap())
		.await
		.unwrap();

	// A successful completion needs the challenge to have run first.
	let unknown = Uuid::new_v4();
	assert!(handler
		.handle_completion(unknown, true, None, device, node)
		.await
		.is_err());
	// A failure for an unknown session is only logged.
	handler
		.handle_completion(unknown, false, None, device, node)
		.await
		.unwrap();
	assert!(handler
		.handle_pairing_challenge(
			unknown,
			vec![0; 32],
			handler.get_device_info().await.unwrap()
		)
		.await
		.is_err());
}

#[tokio::test]
async fn the_state_machine_sends_pending_responses_and_times_out_scans() {
	let (handler, _dir) = fixture(71).await;
	let (commands, mut sent) = tokio::sync::mpsc::unbounded_channel();
	let handler = PairingProtocolHandler {
		command_sender: commands,
		..handler
	};
	let node = iroh::SecretKey::generate().public();
	let session = |state| PairingSession {
		id: Uuid::new_v4(),
		state,
		remote_device_id: None,
		remote_device_info: None,
		remote_public_key: None,
		shared_secret: None,
		created_at: crate::timestamp::Timestamp::now(),
	};

	let pending = session(PairingState::ResponsePending {
		challenge: vec![1],
		response_data: vec![7, 7],
		remote_node_id: Some(node),
	});
	let orphan = session(PairingState::ResponsePending {
		challenge: vec![1],
		response_data: vec![7, 7],
		remote_node_id: None,
	});
	let mut stale = session(PairingState::Scanning);
	stale.created_at = crate::timestamp::Timestamp::now() - ::time::Duration::minutes(6);
	let fresh = session(PairingState::Scanning);
	let ids = [pending.id, orphan.id, stale.id, fresh.id];
	{
		let mut sessions = handler.active_sessions.write().await;
		for s in [pending, orphan, stale, fresh] {
			sessions.insert(s.id, s);
		}
	}

	handler.process_state_transitions().await.unwrap();

	let sessions = handler.active_sessions.read().await;
	assert!(matches!(
		sessions[&ids[0]].state,
		PairingState::ResponseSent
	));
	assert!(matches!(
		&sessions[&ids[1]].state,
		PairingState::Failed { reason } if reason == "No remote node ID for response"
	));
	assert!(matches!(
		&sessions[&ids[2]].state,
		PairingState::Failed { reason } if reason == "Scanning timeout"
	));
	assert!(matches!(sessions[&ids[3]].state, PairingState::Scanning));
	match sent.try_recv().unwrap() {
		crate::service::network::core::event_loop::EventLoopCommand::SendMessageToNode {
			node_id,
			protocol,
			data,
		} => {
			assert_eq!(node_id, node);
			assert_eq!(protocol, "pairing");
			assert_eq!(data, vec![7, 7]);
		}
		_ => panic!("expected the pending response to be sent"),
	}
	assert!(sent.try_recv().is_err());
}

#[tokio::test]
async fn a_closed_command_channel_fails_the_pending_response() {
	let (handler, _dir) = fixture(72).await;
	let id = Uuid::new_v4();
	handler.active_sessions.write().await.insert(
		id,
		PairingSession {
			id,
			state: PairingState::ResponsePending {
				challenge: vec![],
				response_data: vec![1],
				remote_node_id: Some(iroh::SecretKey::generate().public()),
			},
			remote_device_id: None,
			remote_device_info: None,
			remote_public_key: None,
			shared_secret: None,
			created_at: crate::timestamp::Timestamp::now(),
		},
	);
	handler.process_state_transitions().await.unwrap();
	assert!(matches!(
		&handler.active_sessions.read().await[&id].state,
		PairingState::Failed { reason } if reason == "Internal channel closed"
	));
	assert!(handler
		.send_pairing_message_fire_and_forget(
			iroh::SecretKey::generate().public(),
			&PairingMessage::Complete {
				session_id: id,
				success: true,
				reason: None,
			},
		)
		.await
		.is_err());
}

#[tokio::test]
async fn a_disconnect_drops_only_that_devices_sessions() {
	let (handler, _dir) = fixture(81).await;
	let gone = Uuid::new_v4();
	let kept = handler.start_pairing_session().await.unwrap();
	let dropped = handler.start_pairing_session().await.unwrap();
	handler
		.active_sessions
		.write()
		.await
		.get_mut(&dropped)
		.unwrap()
		.remote_device_id = Some(gone);

	handler
		.handle_event(ProtocolEvent::DeviceConnected { device_id: gone })
		.await
		.unwrap();
	assert_eq!(handler.get_active_sessions().await.len(), 2);
	handler
		.handle_event(ProtocolEvent::DeviceDisconnected { device_id: gone })
		.await
		.unwrap();
	let remaining = handler.get_active_sessions().await;
	assert_eq!(remaining.len(), 1);
	assert_eq!(remaining[0].id, kept);
	assert_eq!(handler.protocol_name(), "pairing");
	assert!(handler
		.as_any()
		.downcast_ref::<PairingProtocolHandler>()
		.is_some());
}

#[tokio::test]
async fn persisted_sessions_survive_a_restart() {
	let (registry, dir) = test_registry();
	let registry = Arc::new(RwLock::new(registry));
	let identity = NetworkIdentity::from_device_key(&[91; 32]).await.unwrap();
	let build = |identity: NetworkIdentity| {
		let (commands, _) = tokio::sync::mpsc::unbounded_channel();
		PairingProtocolHandler::new_with_persistence(
			identity,
			registry.clone(),
			Arc::new(SilentLogger),
			commands,
			dir.path().join("pairing"),
			None,
			Arc::default(),
		)
	};

	let first = build(identity.clone());
	assert_eq!(first.load_persisted_sessions().await.unwrap(), 0);
	let waiting = first.start_pairing_session().await.unwrap();
	let joined = PairingCode::generate().unwrap();
	first
		.join_pairing_session(joined.session_id(), joined)
		.await
		.unwrap();

	let second = build(identity);
	assert_eq!(second.load_persisted_sessions().await.unwrap(), 2);
	let ids: Vec<_> = second
		.get_active_sessions()
		.await
		.into_iter()
		.map(|s| s.id)
		.collect();
	assert!(ids.contains(&waiting));

	// A handler without persistence has nothing to load.
	let (plain, _plain_dir) = fixture(92).await;
	assert_eq!(plain.load_persisted_sessions().await.unwrap(), 0);
}
