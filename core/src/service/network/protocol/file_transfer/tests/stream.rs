use super::super::*;
use crate::service::network::{
	device::registry::tests::{pair_stale_phone, test_registry},
	protocol::ProtocolHandler,
	utils::SilentLogger,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt, DuplexStream};

/// Gives the handler a registry with one paired device. Returns its ID and
/// node, and the folder that has to outlive the registry.
async fn pair(handler: &mut FileTransferProtocolHandler) -> (Uuid, EndpointId, tempfile::TempDir) {
	let (mut registry, dir) = test_registry();
	let (device_id, node) = pair_stale_phone(&mut registry).await;
	handler.set_device_registry(Arc::new(tokio::sync::RwLock::new(registry)));
	(device_id, node, dir)
}

/// Pushes `data` as `node`, declaring `declared` bytes, and returns the
/// answer to its completion, if the stream lived that long.
async fn push(
	handler: &FileTransferProtocolHandler,
	node: EndpointId,
	destination: &Path,
	data: &[u8],
	declared: u64,
) -> Option<FileTransferMessage> {
	let id = Uuid::new_v4();
	let hash = blake3::hash(data);
	let mut frames = Vec::new();
	for message in [
		FileTransferMessage::TransferRequest {
			transfer_id: id,
			file_metadata: FileMetadata {
				name: "file".into(),
				size: declared,
				modified: None,
				is_directory: false,
				checksum: Some("é".repeat(20)),
				mime_type: None,
			},
			transfer_mode: TransferMode::TrustedCopy,
			chunk_size: 64 * 1024,
			total_chunks: 1,
			destination_path: destination.to_string_lossy().into_owned(),
		},
		FileTransferMessage::FileChunk {
			transfer_id: id,
			chunk_index: 0,
			data: data.to_vec(),
			nonce: [0; 12],
			chunk_checksum: *hash.as_bytes(),
		},
		FileTransferMessage::TransferComplete {
			transfer_id: id,
			final_checksum: hash.to_hex().to_string(),
			total_bytes: data.len() as u64,
		},
	] {
		// A sender has no chunk for an empty file.
		if data.is_empty() && matches!(message, FileTransferMessage::FileChunk { .. }) {
			continue;
		}
		let bytes = rmp_serde::to_vec(&message).unwrap();
		frames.push(0);
		frames.extend_from_slice(&(bytes.len() as u32).to_be_bytes());
		frames.extend_from_slice(&bytes);
	}
	exchange(handler, node, &frames).await
}

/// Sends raw bytes over one stream and returns the first reply.
async fn exchange(
	handler: &FileTransferProtocolHandler,
	node: EndpointId,
	bytes: &[u8],
) -> Option<FileTransferMessage> {
	let (mut client, server) = tokio::io::duplex(1024 * 1024);
	let (server_read, server_write) = tokio::io::split(server);
	client.write_all(bytes).await.unwrap();
	client.shutdown().await.unwrap();
	handler
		.handle_stream(Box::new(server_write), Box::new(server_read), node)
		.await;
	let mut reply = Vec::new();
	client.read_to_end(&mut reply).await.unwrap();
	(!reply.is_empty()).then(|| rmp_serde::from_slice(&reply[5..]).unwrap())
}

fn error_text(reply: Option<FileTransferMessage>) -> String {
	match reply {
		Some(FileTransferMessage::TransferError { message, .. }) => message,
		other => panic!("expected an error, got {other:?}"),
	}
}

#[tokio::test]
async fn unpaired_nodes_can_neither_write_nor_read() {
	let root = tempfile::tempdir().unwrap();
	let allowed = root.path().canonicalize().unwrap();
	let secret = allowed.join("secret.txt");
	tokio::fs::write(&secret, b"secret").await.unwrap();
	let mut handler = FileTransferProtocolHandler::new_default(Arc::new(SilentLogger));
	handler.set_allowed_paths(vec![allowed.clone()]);
	let stranger = iroh::SecretKey::generate().public();
	let pull = {
		let bytes = rmp_serde::to_vec(&FileTransferMessage::PullRequest {
			transfer_id: Uuid::new_v4(),
			source_path: secret,
			requested_by: Uuid::new_v4(),
		})
		.unwrap();
		let mut frame = vec![0];
		frame.extend_from_slice(&(bytes.len() as u32).to_be_bytes());
		frame.extend_from_slice(&bytes);
		frame
	};

	// Without a registry nobody can be recognized, so nobody is served.
	let planted = allowed.join("planted.txt");
	assert!(push(&handler, stranger, &planted, b"x", 1).await.is_none());
	let (_, phone, _dir) = pair(&mut handler).await;
	assert!(push(&handler, stranger, &planted, b"x", 1).await.is_none());
	assert!(exchange(&handler, stranger, &pull).await.is_none());
	assert!(!planted.exists());

	assert!(matches!(
		exchange(&handler, phone, &pull).await,
		Some(FileTransferMessage::PullResponse { accepted: true, .. })
	));
}

#[tokio::test]
async fn oversized_frames_and_chunks_past_the_declared_size_are_refused() {
	let root = tempfile::tempdir().unwrap();
	let allowed = root.path().canonicalize().unwrap();
	let mut handler = FileTransferProtocolHandler::new_default(Arc::new(SilentLogger));
	handler.set_allowed_paths(vec![allowed.clone()]);
	let (_, phone, _dir) = pair(&mut handler).await;

	let mut frame = vec![0];
	frame.extend_from_slice(&u32::MAX.to_be_bytes());
	assert!(exchange(&handler, phone, &frame).await.is_none());

	let destination = allowed.join("file");
	let error = error_text(push(&handler, phone, &destination, b"12345", 4).await);
	assert!(error.contains("past the declared size"), "{error}");
	assert!(!destination.exists());
}

#[tokio::test]
async fn an_accepted_drop_limits_its_sender_even_inside_a_location() {
	let dir = tempfile::tempdir().unwrap();
	let root = dir.path().canonicalize().unwrap();
	let context = crate::service::wingdrop::tests::context_receiving_in(&root);
	let inbox = root.join("inbox");
	let mut handler = FileTransferProtocolHandler::new_default(Arc::new(SilentLogger));
	handler.set_context(context.clone());
	let (device_id, phone, _registry_dir) = pair(&mut handler).await;
	let drops = &context.wingdrop;
	let accept = |name: &str| {
		let offer = drops
			.receive_offer(
				crate::service::wingdrop::tests::offer_of(name, 3),
				device_id,
				"phone".into(),
			)
			.unwrap();
		let (_, destinations) = drops.accept(offer.id, &inbox).unwrap();
		(offer.id, destinations[0].clone())
	};

	let (first, path) = accept("a.txt");
	let cache = context.ephemeral_cache();
	cache.mark_indexing_complete(&inbox, crate::ops::indexing::IndexScope::Current);
	// The inbox is a library location too, which alone would allow the rest.
	handler.set_allowed_paths(vec![inbox.clone()]);
	let error = error_text(push(&handler, phone, &path, b"1234", 4).await);
	assert!(error.contains("larger than offered"), "{error}");
	assert!(cache.is_indexed(&inbox));
	assert!(matches!(
		push(&handler, phone, &path, b"123", 3).await,
		Some(FileTransferMessage::TransferFinalAck { .. })
	));
	assert_eq!(std::fs::read(&path).unwrap(), b"123");
	assert!(
		!cache.is_indexed(&inbox),
		"Show must rescan a previously opened inbox"
	);
	let error = error_text(push(&handler, phone, &path, b"456", 3).await);
	assert!(error.contains("already received"), "{error}");
	assert_eq!(drops.finish(first, device_id, &[]).unwrap(), [path.clone()]);

	// A file that appears at the reserved name is kept.
	let (_, path) = accept("b.txt");
	std::fs::write(&path, "mine").unwrap();
	error_text(push(&handler, phone, &path, b"123", 3).await);
	assert_eq!(std::fs::read(&path).unwrap(), b"mine");

	// After a cancel the location does not let the sender in again.
	let (third, path) = accept("c.txt");
	assert!(drops.cancel_incoming(third, None, None));
	let error = error_text(push(&handler, phone, &path, b"123", 3).await);
	assert!(error.contains("cancelled"), "{error}");
	assert!(!path.exists());
	crate::service::network::protocol::staged_receive::tests::eventually(
		"the partials to go",
		|| {
			std::fs::read_dir(&inbox)
				.unwrap()
				.all(|entry| !staged_receive::is_staging_name(&entry.unwrap().path()))
		},
	)
	.await;
}

#[tokio::test]
async fn trust_lets_a_sender_write_what_it_offered_and_nothing_else() {
	use crate::service::wingdrop::WingdropMessage;

	let dir = tempfile::tempdir().unwrap();
	let root = dir.path().canonicalize().unwrap();
	let context = crate::service::wingdrop::tests::context_receiving_in(&root);
	let inbox = root.join("inbox");
	std::fs::create_dir_all(&inbox).unwrap();
	let private = inbox.join("private.txt");
	std::fs::write(&private, "mine").unwrap();
	let mut handler = FileTransferProtocolHandler::new_default(Arc::new(SilentLogger));
	handler.set_context(context.clone());
	let (device_id, phone, _registry_dir) = pair(&mut handler).await;

	// What the messaging handler does for a device with a grant.
	let offer = crate::service::wingdrop::tests::offer_of("a.txt", 3);
	let (_, auto) = context.wingdrop.handle_message(
		device_id,
		"phone".into(),
		WingdropMessage::Offer(offer),
		&context.events,
		Some(inbox.clone()),
	);
	let accepted = auto.expect("a trusted sender skips the prompt");
	let path = accepted.destinations[0].clone();

	for elsewhere in [
		private.clone(),
		inbox.join("b.txt"),
		inbox.join("../a.txt"),
		root.join("a.txt"),
	] {
		let error = error_text(push(&handler, phone, &elsewhere, b"123", 3).await);
		assert!(error.contains("not allowed"), "{elsewhere:?}: {error}");
	}
	let error = error_text(push(&handler, phone, &path, b"1234", 4).await);
	assert!(error.contains("larger than offered"), "{error}");
	assert!(matches!(
		push(&handler, phone, &path, b"123", 3).await,
		Some(FileTransferMessage::TransferFinalAck { .. })
	));

	// It can read neither the folder, nor its neighbours, nor its own file.
	for source in [private.clone(), inbox.clone(), path.clone()] {
		let bytes = rmp_serde::to_vec(&FileTransferMessage::PullRequest {
			transfer_id: Uuid::new_v4(),
			source_path: source.clone(),
			requested_by: device_id,
		})
		.unwrap();
		let mut frame = vec![0];
		frame.extend_from_slice(&(bytes.len() as u32).to_be_bytes());
		frame.extend_from_slice(&bytes);
		assert!(
			matches!(
				exchange(&handler, phone, &frame).await,
				Some(FileTransferMessage::PullResponse {
					accepted: false,
					..
				})
			),
			"{source:?}"
		);
	}
	assert_eq!(std::fs::read(&private).unwrap(), b"mine");
	assert!(!root.join("a.txt").exists());
}

async fn send(stream: &mut DuplexStream, message: &FileTransferMessage) {
	let bytes = rmp_serde::to_vec(message).unwrap();
	stream.write_u8(0).await.unwrap();
	stream
		.write_u32(u32::try_from(bytes.len()).unwrap())
		.await
		.unwrap();
	stream.write_all(&bytes).await.unwrap();
}

async fn receive(stream: &mut DuplexStream) -> FileTransferMessage {
	assert_eq!(stream.read_u8().await.unwrap(), 0);
	let size = stream.read_u32().await.unwrap();
	assert!(size < 64 * 1024);
	let mut bytes = vec![0u8; size as usize];
	stream.read_exact(&mut bytes).await.unwrap();
	rmp_serde::from_slice(&bytes).unwrap()
}

#[tokio::test]
async fn push_stream_writes_the_file_and_returns_the_final_acknowledgment() {
	let root = tempfile::tempdir().unwrap();
	let allowed = root.path().canonicalize().unwrap();
	let destination = allowed.join("received.bin");
	let mut handler = FileTransferProtocolHandler::new_default(Arc::new(SilentLogger));
	handler.set_allowed_paths(vec![allowed]);
	let (_, node, _registry_dir) = pair(&mut handler).await;
	let (mut client, server) = tokio::io::duplex(8192);
	let (server_read, server_write) = tokio::io::split(server);
	let stream = handler.handle_stream(Box::new(server_write), Box::new(server_read), node);
	let id = Uuid::new_v4();
	let data = b"isolated file stream fixture";
	let hash = blake3::hash(data);

	let exchange = async {
		send(
			&mut client,
			&FileTransferMessage::TransferRequest {
				transfer_id: id,
				file_metadata: FileMetadata {
					name: "received.bin".into(),
					size: data.len() as u64,
					modified: None,
					is_directory: false,
					checksum: Some(hash.to_hex().to_string()),
					mime_type: None,
				},
				transfer_mode: TransferMode::TrustedCopy,
				chunk_size: 64 * 1024,
				total_chunks: 1,
				destination_path: destination.to_string_lossy().into_owned(),
			},
		)
		.await;
		send(
			&mut client,
			&FileTransferMessage::FileChunk {
				transfer_id: id,
				chunk_index: 0,
				data: data.to_vec(),
				nonce: [0; 12],
				chunk_checksum: *hash.as_bytes(),
			},
		)
		.await;
		send(
			&mut client,
			&FileTransferMessage::TransferComplete {
				transfer_id: id,
				final_checksum: hash.to_hex().to_string(),
				total_bytes: data.len() as u64,
			},
		)
		.await;

		assert!(matches!(
			receive(&mut client).await,
			FileTransferMessage::TransferFinalAck {transfer_id} if transfer_id == id
		));
		client.shutdown().await.unwrap();
	};
	tokio::time::timeout(std::time::Duration::from_secs(5), async {
		tokio::join!(stream, exchange)
	})
	.await
	.unwrap();
	assert_eq!(tokio::fs::read(destination).await.unwrap(), data);
	assert_eq!(
		handler.get_session(&id).unwrap().state,
		TransferState::Completed
	);
}

#[tokio::test]
async fn an_empty_file_can_be_sent_and_offered() {
	let root = tempfile::tempdir().unwrap();
	let allowed = root.path().canonicalize().unwrap();
	let destination = allowed.join("empty.txt");
	let mut handler = FileTransferProtocolHandler::new_default(Arc::new(SilentLogger));
	handler.set_allowed_paths(vec![allowed]);
	let (_, node, _registry_dir) = pair(&mut handler).await;

	assert!(matches!(
		push(&handler, node, &destination, b"", 0).await,
		Some(FileTransferMessage::TransferFinalAck { .. })
	));
	assert_eq!(std::fs::metadata(&destination).unwrap().len(), 0);

	let id = handler
		.initiate_transfer(Uuid::new_v4(), destination, TransferMode::TrustedCopy)
		.await
		.unwrap();
	let metadata = handler.get_session(&id).unwrap().file_metadata;
	assert_eq!((metadata.size, metadata.checksum), (0, None));
}

#[tokio::test]
async fn pull_stream_reports_metadata_chunks_and_the_full_checksum() {
	let root = tempfile::tempdir().unwrap();
	let allowed = root.path().canonicalize().unwrap();
	let source = allowed.join("source.bin");
	let payload = b"first chunk through last chunk";
	tokio::fs::write(&source, payload).await.unwrap();
	let mut handler = FileTransferProtocolHandler::new(
		TransferConfig {
			chunk_size: 8,
			..TransferConfig::default()
		},
		Arc::new(SilentLogger),
	);
	handler.set_allowed_paths(vec![allowed]);
	let (_, node, _registry_dir) = pair(&mut handler).await;
	let (mut client, server) = tokio::io::duplex(8192);
	let (server_read, server_write) = tokio::io::split(server);
	let stream = handler.handle_stream(Box::new(server_write), Box::new(server_read), node);
	let id = Uuid::new_v4();
	let exchange = async {
		send(
			&mut client,
			&FileTransferMessage::PullRequest {
				transfer_id: id,
				source_path: source,
				requested_by: Uuid::new_v4(),
			},
		)
		.await;

		let FileTransferMessage::PullResponse {
			transfer_id,
			file_metadata: Some(metadata),
			accepted: true,
			error: None,
		} = receive(&mut client).await
		else {
			panic!("expected pull acceptance with metadata");
		};
		assert_eq!(transfer_id, id);
		assert_eq!(metadata.name, "source.bin");
		assert_eq!(metadata.size, payload.len() as u64);
		assert!(!metadata.is_directory);

		for (index, expected) in payload.chunks(8).enumerate() {
			let FileTransferMessage::FileChunk {
				transfer_id,
				chunk_index,
				data,
				chunk_checksum,
				..
			} = receive(&mut client).await
			else {
				panic!("expected a pull data chunk");
			};
			assert_eq!(transfer_id, id);
			assert_eq!(chunk_index, index as u32);
			assert_eq!(data, expected);
			assert_eq!(chunk_checksum, *blake3::hash(expected).as_bytes());
		}

		let FileTransferMessage::TransferComplete {
			transfer_id,
			final_checksum,
			total_bytes,
		} = receive(&mut client).await
		else {
			panic!("expected pull completion");
		};
		assert_eq!(transfer_id, id);
		assert_eq!(total_bytes, payload.len() as u64);
		assert_eq!(final_checksum, blake3::hash(payload).to_hex().as_str());
		client.shutdown().await.unwrap();
	};
	tokio::time::timeout(std::time::Duration::from_secs(5), async {
		tokio::join!(stream, exchange)
	})
	.await
	.unwrap();
}

fn frame(message: &FileTransferMessage) -> Vec<u8> {
	let bytes = rmp_serde::to_vec(message).unwrap();
	let mut frame = vec![0];
	frame.extend_from_slice(&(bytes.len() as u32).to_be_bytes());
	frame.extend_from_slice(&bytes);
	frame
}

#[tokio::test]
async fn folders_of_a_copy_are_made_inside_the_location_only() {
	let dir = tempfile::tempdir().unwrap();
	let base = dir.path().canonicalize().unwrap();
	let allowed = base.join("location");
	std::fs::create_dir(&allowed).unwrap();
	let mut handler = FileTransferProtocolHandler::new_default(Arc::new(SilentLogger));
	handler.set_allowed_paths(vec![allowed.clone()]);
	let (_, phone, _registry_dir) = pair(&mut handler).await;
	let create = async |node, root: &Path, folders: &[&str]| {
		let request = FileTransferMessage::CreateFolders {
			root: root.to_string_lossy().into_owned(),
			folders: folders.iter().map(|name| name.to_string()).collect(),
		};
		match exchange(&handler, node, &frame(&request)).await {
			Some(FileTransferMessage::CreateFoldersResponse { error }) => Some(error),
			None => None,
			other => panic!("unexpected answer {other:?}"),
		}
	};
	let photos = allowed.join("photos");

	let stranger = iroh::SecretKey::generate().public();
	assert_eq!(create(stranger, &photos, &[]).await, None);
	assert!(!photos.exists());

	// Twice: a copy into a folder that exists adds to it.
	for _ in 0..2 {
		assert_eq!(
			create(phone, &photos, &["2026", "2026/empty"]).await,
			Some(None)
		);
	}
	assert!(photos.join("2026/empty").is_dir());

	assert!(create(phone, &base.join("outside"), &[])
		.await
		.unwrap()
		.is_some());
	assert!(create(phone, &photos, &["../../outside"])
		.await
		.unwrap()
		.is_some());
	#[cfg(unix)]
	{
		std::os::unix::fs::symlink(&base, photos.join("exit")).unwrap();
		assert!(create(phone, &photos, &["exit/outside"])
			.await
			.unwrap()
			.is_some());
	}
	assert!(!base.join("outside").exists());
}

#[tokio::test]
async fn a_peer_learns_what_exists_only_where_it_may_write() {
	let dir = tempfile::tempdir().unwrap();
	let base = dir.path().canonicalize().unwrap();
	let allowed = base.join("location");
	std::fs::create_dir(&allowed).unwrap();
	std::fs::write(allowed.join("taken.txt"), "x").unwrap();
	std::fs::write(base.join("private.txt"), "x").unwrap();
	let mut handler = FileTransferProtocolHandler::new_default(Arc::new(SilentLogger));
	handler.set_allowed_paths(vec![allowed.clone()]);
	let (_, phone, _registry_dir) = pair(&mut handler).await;

	let request = FileTransferMessage::TargetsRequest {
		paths: ["location/taken.txt", "location/free.txt", "private.txt"]
			.map(|name| base.join(name).to_string_lossy().into_owned())
			.to_vec(),
	};
	let answer = exchange(&handler, phone, &frame(&request)).await;
	let Some(FileTransferMessage::TargetsResponse { taken }) = answer else {
		panic!("unexpected answer {answer:?}");
	};
	assert_eq!(taken, [true, false, false]);
}

#[tokio::test]
async fn a_pull_of_a_folder_answers_with_what_is_in_it() {
	let dir = tempfile::tempdir().unwrap();
	let base = dir.path().canonicalize().unwrap();
	let allowed = base.join("location");
	std::fs::create_dir_all(allowed.join("photos/2026")).unwrap();
	std::fs::write(allowed.join("photos/2026/a.jpg"), "x").unwrap();
	#[cfg(unix)]
	std::os::unix::fs::symlink("2026/a.jpg", allowed.join("photos/link")).unwrap();
	std::fs::create_dir(base.join("private")).unwrap();
	let mut handler = FileTransferProtocolHandler::new_default(Arc::new(SilentLogger));
	handler.set_allowed_paths(vec![allowed.clone()]);
	let (_, phone, _registry_dir) = pair(&mut handler).await;
	let pull = async |source_path| {
		let request = FileTransferMessage::PullRequest {
			transfer_id: Uuid::new_v4(),
			source_path,
			requested_by: Uuid::new_v4(),
		};
		exchange(&handler, phone, &frame(&request)).await
	};

	let answer = pull(allowed.join("photos")).await;
	let Some(FileTransferMessage::FolderContents {
		folders,
		files,
		left_out,
		..
	}) = answer
	else {
		panic!("unexpected answer {answer:?}");
	};
	assert_eq!(left_out, usize::from(cfg!(unix)));
	assert_eq!(folders, ["2026"]);
	assert_eq!(files, ["2026/a.jpg"]);

	// What cannot be read gets an answer with the reason, not silence.
	#[cfg(unix)]
	{
		use std::os::unix::fs::PermissionsExt;
		let locked = allowed.join("photos/lost+found");
		std::fs::create_dir(&locked).unwrap();
		std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).unwrap();
		// Root reads everything.
		if std::fs::read_dir(&locked).is_err() {
			let answer = pull(allowed.join("photos")).await;
			let Some(FileTransferMessage::TransferError { message, .. }) = answer else {
				panic!("unexpected answer {answer:?}");
			};
			assert!(message.contains("lost+found"), "{message}");
		}
		std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755)).unwrap();
	}

	assert!(matches!(
		pull(base.join("private")).await,
		Some(FileTransferMessage::PullResponse {
			accepted: false,
			..
		})
	));
}

#[tokio::test]
async fn an_answer_that_the_other_device_refuses_is_not_sent() {
	let mut tree = FolderTree {
		files: vec![PathBuf::new(); MAX_FOLDER_ITEMS],
		..Default::default()
	};
	let id = Uuid::new_v4();
	assert!(FileTransferProtocolHandler::folder_contents(id, &tree).is_ok());
	tree.files.push(PathBuf::new());
	let error = FileTransferProtocolHandler::folder_contents(id, &tree).unwrap_err();
	assert!(
		error.to_string().contains("one by one"),
		"says what to do: {error}"
	);

	let mut sent = Vec::new();
	let long = FileTransferMessage::CreateFoldersResponse {
		error: Some("x".repeat(MAX_MESSAGE)),
	};
	let error = FileTransferProtocolHandler::answer(&mut sent, &long)
		.await
		.unwrap_err();
	assert!(error.to_string().contains("byte limit"), "{error}");
	assert!(sent.is_empty(), "not even the type byte");
}
