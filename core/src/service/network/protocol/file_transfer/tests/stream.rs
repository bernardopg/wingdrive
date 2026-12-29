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

/// Sends one file as `push` does, as a part of the copy `copy_id` when there is one.
async fn push_of_copy(
	handler: &FileTransferProtocolHandler,
	node: EndpointId,
	copy_id: Option<Uuid>,
	destination: &Path,
	data: &[u8],
) -> Option<FileTransferMessage> {
	let id = Uuid::new_v4();
	let hash = blake3::hash(data);
	let mut bytes = Vec::new();
	if let Some(copy_id) = copy_id {
		bytes.extend(frame(&FileTransferMessage::Copy {
			copy_id,
			step: CopyStep::Continue,
		}));
	}
	for message in [
		FileTransferMessage::TransferRequest {
			transfer_id: id,
			file_metadata: FileMetadata {
				name: "file".into(),
				size: data.len() as u64,
				modified: None,
				is_directory: false,
				checksum: None,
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
		bytes.extend(frame(&message));
	}
	exchange(handler, node, &bytes).await
}

async fn make_folders(
	handler: &FileTransferProtocolHandler,
	node: EndpointId,
	copy_id: Option<Uuid>,
	root: &Path,
	folders: &[&str],
) -> Option<FileTransferMessage> {
	let mut bytes = Vec::new();
	if let Some(copy_id) = copy_id {
		bytes.extend(frame(&FileTransferMessage::Copy {
			copy_id,
			step: CopyStep::Continue,
		}));
	}
	bytes.extend(frame(&FileTransferMessage::CreateFolders {
		root: root.to_string_lossy().into_owned(),
		folders: folders.iter().map(|folder| folder.to_string()).collect(),
	}));
	exchange(handler, node, &bytes).await
}

/// Two files for one path are what two names are on a disk that treats them as one, so this
/// needs no such disk. An older sender does not say that both are of one copy.
#[tokio::test]
async fn a_folder_from_an_older_sender_never_loses_a_file_to_its_own() {
	let dir = tempfile::tempdir().unwrap();
	let allowed = dir.path().canonicalize().unwrap();
	let mut handler = FileTransferProtocolHandler::new_default(Arc::new(SilentLogger));
	handler.set_allowed_paths(vec![allowed.clone()]);
	let (_, phone, _registry_dir) = pair(&mut handler).await;
	let root = allowed.join("photos");
	std::fs::create_dir_all(root.join("deep")).unwrap();
	std::fs::write(root.join("deep/a.txt"), "old").unwrap();

	let made = |answer| {
		assert!(
			matches!(
				answer,
				Some(FileTransferMessage::CreateFoldersResponse { error: None })
			),
			"{answer:?}"
		);
	};
	let sent = |answer| {
		assert!(
			matches!(answer, Some(FileTransferMessage::TransferFinalAck { .. })),
			"{answer:?}"
		);
	};
	// The second round is the same copy once more: it replaces, as the sender chose.
	for (first, second, count) in [("1", "2", 2), ("3", "4", 3)] {
		// Many folders come in more than one request.
		made(make_folders(&handler, phone, None, &root, &["deep"]).await);
		made(make_folders(&handler, phone, None, &root, &["other"]).await);
		let target = root.join("deep/a.txt");
		sent(push_of_copy(&handler, phone, None, &target, first.as_bytes()).await);
		sent(push_of_copy(&handler, phone, None, &target, second.as_bytes()).await);
		assert_eq!(std::fs::read_to_string(&target).unwrap(), first);
		let mut found: Vec<_> = std::fs::read_dir(root.join("deep"))
			.unwrap()
			.map(|entry| std::fs::read_to_string(entry.unwrap().path()).unwrap())
			.collect();
		found.sort();
		assert!(found.contains(&second.to_string()), "{found:?}");
		assert_eq!(found.len(), count, "{found:?}");
	}

	// Two folders that are one here, for which a link stands in. The older sender does not
	// know the answer that names them.
	#[cfg(unix)]
	{
		std::os::unix::fs::symlink("deep", root.join("link")).unwrap();
		made(make_folders(&handler, phone, None, &root, &["deep", "link"]).await);
		let through_link = root.join("link/new.txt");
		let direct = root.join("deep/new.txt");
		sent(push_of_copy(&handler, phone, None, &direct, b"direct").await);
		sent(push_of_copy(&handler, phone, None, &through_link, b"through").await);
		assert_eq!(std::fs::read(&direct).unwrap(), b"direct");
		assert_eq!(
			std::fs::read(root.join("deep/new (1).txt")).unwrap(),
			b"through"
		);
	}

	// A single file is no part of a folder, and replaces as before.
	let single = allowed.join("single.txt");
	sent(push_of_copy(&handler, phone, None, &single, b"1").await);
	sent(push_of_copy(&handler, phone, None, &single, b"2").await);
	assert_eq!(std::fs::read(&single).unwrap(), b"2");

	// An item of another kind stays, and the older sender gets the reason.
	let answer = make_folders(&handler, phone, None, &single, &[]).await;
	let Some(FileTransferMessage::CreateFoldersResponse { error: Some(error) }) = answer else {
		panic!("unexpected answer {answer:?}");
	};
	assert!(error.contains("older WingDrive"), "{error}");
	let error = error_text(push_of_copy(&handler, phone, None, &root, b"3").await);
	assert!(error.contains("older WingDrive"), "{error}");
	assert_eq!(std::fs::read(&single).unwrap(), b"2");
	assert!(root.join("deep/a.txt").is_file());
}

#[tokio::test]
async fn a_named_copy_is_followed_until_it_ends() {
	let dir = tempfile::tempdir().unwrap();
	let base = dir.path().canonicalize().unwrap();
	let allowed = base.join("location");
	std::fs::create_dir(&allowed).unwrap();
	let mut handler = FileTransferProtocolHandler::new_default(Arc::new(SilentLogger));
	handler.set_allowed_paths(vec![allowed.clone()]);
	let (_, phone, _registry_dir) = pair(&mut handler).await;
	let copy_id = Uuid::new_v4();
	let text = |path: &Path| path.to_string_lossy().into_owned();
	let step = async |step| {
		let request = FileTransferMessage::Copy { copy_id, step };
		match exchange(&handler, phone, &frame(&request)).await {
			Some(FileTransferMessage::CopyAnswer(answer)) => answer,
			answer => panic!("unexpected answer {answer:?}"),
		}
	};
	let number = std::cell::Cell::new(0);
	let begin = async |path: &Path, folder, replace| {
		number.set(number.get() + 1);
		step(CopyStep::Begin {
			item: number.get(),
			path: text(path),
			folder,
			replace,
		})
		.await
	};
	let ready = |path: &Path| CopyAnswer::Ready { path: text(path) };
	let a = allowed.join("a.txt");

	// Before it opened, or after this device restarted, nothing is written.
	assert_eq!(begin(&a, false, true).await, CopyAnswer::Unknown);
	let error = error_text(push_of_copy(&handler, phone, Some(copy_id), &a, b"x").await);
	assert!(error.contains("does not know the copy"), "{error}");
	let answer = make_folders(&handler, phone, Some(copy_id), &allowed.join("d"), &[]).await;
	assert!(
		matches!(
			&answer,
			Some(FileTransferMessage::CreateFoldersResponse { error: Some(e) }) if e.contains("does not know the copy")
		),
		"{answer:?}"
	);
	assert_eq!(std::fs::read_dir(&allowed).unwrap().count(), 0);

	std::fs::write(&a, "old").unwrap();
	let open = |landed: &[&str]| CopyStep::Open {
		folder: text(&allowed),
		landed: landed.iter().map(|name| name.to_string()).collect(),
	};
	assert_eq!(step(open(&[])).await, ready(&allowed));
	assert_eq!(begin(&a, false, false).await, CopyAnswer::Taken);
	assert_eq!(begin(&a, false, true).await, ready(&a));
	assert!(matches!(
		push_of_copy(&handler, phone, Some(copy_id), &a, b"new").await,
		Some(FileTransferMessage::TransferFinalAck { .. })
	));
	let end = CopyStep::End {
		item: number.get(),
		arrived: true,
	};
	assert_eq!(step(end).await, CopyAnswer::Ended);

	// The next item with this name gets another one, also after a restart.
	let other = allowed.join("a (1).txt");
	assert_eq!(begin(&a, false, true).await, ready(&other));
	assert_eq!(step(open(&["a.txt"])).await, ready(&allowed));
	assert_eq!(begin(&a, false, false).await, ready(&other));
	assert_eq!(std::fs::read(&a).unwrap(), b"new");

	// A file that lands under another name is reported so.
	let folder = allowed.join("photos");
	assert_eq!(begin(&folder, true, false).await, ready(&folder));
	let answer = make_folders(&handler, phone, Some(copy_id), &folder, &["deep"]).await;
	assert!(matches!(
		answer,
		Some(FileTransferMessage::CreateFoldersResponse { error: None })
	));
	let inner = folder.join("deep").join("x");
	push_of_copy(&handler, phone, Some(copy_id), &inner, b"1").await;
	let answer = push_of_copy(&handler, phone, Some(copy_id), &inner, b"2").await;
	assert!(
		matches!(
			&answer,
			Some(FileTransferMessage::TransferLandedAs { path, .. }) if path.ends_with("x (1)")
		),
		"{answer:?}"
	);

	// So are two folders that are one here, for which a link stands in.
	#[cfg(unix)]
	{
		let folder = allowed.join("linked");
		std::fs::create_dir_all(folder.join("deep")).unwrap();
		std::os::unix::fs::symlink("deep", folder.join("link")).unwrap();
		assert_eq!(begin(&folder, true, true).await, ready(&folder));
		let answer = make_folders(&handler, phone, Some(copy_id), &folder, &["deep", "link"]).await;
		assert!(
			matches!(
				&answer,
				Some(FileTransferMessage::CopyAnswer(CopyAnswer::Merged { folders }))
					if folders.len() == 1 && folders[0].0.ends_with("link")
			),
			"{answer:?}"
		);
	}

	// Without a library nothing can be set aside, so the old item stays.
	let blocked = allowed.join("blocked");
	std::fs::write(&blocked, "old").unwrap();
	let answer = begin(&blocked, true, true).await;
	assert!(
		matches!(&answer, CopyAnswer::Refused { reason } if reason.contains("library")),
		"{answer:?}"
	);
	assert_eq!(std::fs::read(&blocked).unwrap(), b"old");

	// Outside of the places that are shared nothing is told or done.
	let outside = base.join("private");
	assert!(matches!(
		begin(&outside, true, true).await,
		CopyAnswer::Refused { .. }
	));
	assert!(!outside.exists());
	let answer = begin(&allowed, false, true).await;
	assert!(
		matches!(&answer, CopyAnswer::Refused { reason } if reason.contains("a location")),
		"{answer:?}"
	);
}

/// A copy is opened with one folder and some names, and both come from the other device. The
/// answer must not tell it anything about places that it may not write to.
#[tokio::test]
async fn opening_a_copy_tells_nothing_about_other_folders() {
	let dir = tempfile::tempdir().unwrap();
	let base = dir.path().canonicalize().unwrap();
	let allowed = base.join("location");
	std::fs::create_dir(&allowed).unwrap();
	std::fs::write(allowed.join("file"), "x").unwrap();
	let private = base.join("private");
	std::fs::create_dir(&private).unwrap();
	std::fs::write(private.join("file"), "x").unwrap();
	let mut handler = FileTransferProtocolHandler::new_default(Arc::new(SilentLogger));
	handler.set_allowed_paths(vec![allowed.clone()]);
	let (_, phone, _registry_dir) = pair(&mut handler).await;
	let open = async |folder: &Path, landed: &[&str]| {
		let request = FileTransferMessage::Copy {
			copy_id: Uuid::new_v4(),
			step: CopyStep::Open {
				folder: folder.to_string_lossy().into_owned(),
				landed: landed.iter().map(|name| name.to_string()).collect(),
			},
		};
		match exchange(&handler, phone, &frame(&request)).await {
			Some(FileTransferMessage::CopyAnswer(answer)) => answer,
			answer => panic!("unexpected answer {answer:?}"),
		}
	};
	let refused = |answer: CopyAnswer| match answer {
		CopyAnswer::Refused { reason } => reason,
		answer => panic!("not refused: {answer:?}"),
	};

	// A folder, a file, nothing at all, and what a link inside of the location leads to.
	let mut elsewhere = vec![
		private.clone(),
		private.join("file"),
		private.join("missing"),
		private.join("missing").join("deeper"),
		base.join("missing"),
		allowed.join("..").join("private"),
	];
	#[cfg(unix)]
	{
		std::os::unix::fs::symlink(&private, allowed.join("exit")).unwrap();
		elsewhere.push(allowed.join("exit"));
	}
	for folder in &elsewhere {
		assert_eq!(
			refused(open(folder, &[]).await),
			format!("Destination path not allowed: {}", folder.display())
		);
	}

	// A folder that is still to be made is no error, and one that cannot be read is told
	// without the words of the system.
	let ready = |path: &Path| CopyAnswer::Ready {
		path: path.to_string_lossy().into_owned(),
	};
	let new = allowed.join("new");
	assert_eq!(open(&new, &[]).await, ready(&new));
	let reason = refused(open(&allowed.join("file"), &[]).await);
	assert!(!reason.contains("os error"), "{reason}");

	// `join` would follow these out of the folder.
	let absolute = private.join("file").to_string_lossy().into_owned();
	for name in [
		absolute.as_str(),
		"..",
		".",
		"",
		"../private/file",
		"deep/file",
		"file/",
	] {
		let reason = refused(open(&allowed, &["file", name]).await);
		assert!(!reason.contains("os error"), "{name}: {reason}");
	}
	assert_eq!(open(&allowed, &["file", "..."]).await, ready(&allowed));
}

/// A copy keeps the names of a whole folder. The record of a finished transfer stays, and must
/// not keep the copy with it.
#[tokio::test]
async fn a_finished_transfer_does_not_keep_its_copy() {
	let dir = tempfile::tempdir().unwrap();
	let allowed = dir.path().canonicalize().unwrap();
	let mut handler = FileTransferProtocolHandler::new_default(Arc::new(SilentLogger));
	handler.set_allowed_paths(vec![allowed.clone()]);
	let (device, phone, _registry_dir) = pair(&mut handler).await;
	let copy_id = Uuid::new_v4();
	let open = async || {
		let request = FileTransferMessage::Copy {
			copy_id,
			step: CopyStep::Open {
				folder: allowed.to_string_lossy().into_owned(),
				landed: Vec::new(),
			},
		};
		exchange(&handler, phone, &frame(&request)).await;
		let copy = handler.copies.get(&CopyKey::Named(device, copy_id));
		Arc::downgrade(&copy.expect("the copy is open"))
	};
	let copy = open().await;
	let folder = allowed.join("photos");
	let begun = handler
		.copies
		.get(&CopyKey::Named(device, copy_id))
		.unwrap();
	begin_for_test(&begun, &folder).await;
	drop(begun);
	make_folders(&handler, phone, Some(copy_id), &folder, &[]).await;
	let answer = push_of_copy(&handler, phone, Some(copy_id), &folder.join("a"), b"a").await;
	assert!(
		matches!(answer, Some(FileTransferMessage::TransferFinalAck { .. })),
		"{answer:?}"
	);
	// Another run takes the place of the first one.
	open().await;
	assert!(copy.upgrade().is_none());
}

async fn begin_for_test(copy: &SharedCopy, folder: &Path) {
	copy.lock()
		.await
		.begin(1, folder.to_path_buf(), true, false, async {
			Err(String::new())
		})
		.await
		.unwrap();
}

/// A job that goes on can have finished more items than one message takes.
#[tokio::test]
async fn a_copy_knows_every_item_of_a_long_earlier_run() {
	let dir = tempfile::tempdir().unwrap();
	let base = dir.path().canonicalize().unwrap();
	let allowed = base.join("location");
	std::fs::create_dir(&allowed).unwrap();
	let mut handler = FileTransferProtocolHandler::new_default(Arc::new(SilentLogger));
	handler.set_allowed_paths(vec![allowed.clone()]);
	let (_, phone, _registry_dir) = pair(&mut handler).await;
	let copy_id = Uuid::new_v4();
	let text = |path: &Path| path.to_string_lossy().into_owned();
	let step = async |step| {
		let request = FileTransferMessage::Copy { copy_id, step };
		match exchange(&handler, phone, &frame(&request)).await {
			Some(FileTransferMessage::CopyAnswer(answer)) => answer,
			answer => panic!("unexpected answer {answer:?}"),
		}
	};
	let ready = |path: &Path| CopyAnswer::Ready { path: text(path) };

	let names: Vec<String> = (0..5000).map(|number| format!("{number:04}.txt")).collect();
	let ends = [&names[0], &names[2500], &names[4999]];
	for name in ends {
		std::fs::write(allowed.join(name), "came with an earlier run").unwrap();
	}
	std::fs::write(allowed.join("old.txt"), "old").unwrap();
	// Names come only after the copy was opened, and only plain ones.
	let landed = |names: &[String]| CopyStep::Landed {
		names: names.to_vec(),
	};
	assert_eq!(step(landed(&names)).await, CopyAnswer::Unknown);
	let mut batches = names.chunks(2000);
	let open = CopyStep::Open {
		folder: text(&allowed),
		landed: batches.next().unwrap().to_vec(),
	};
	assert_eq!(step(open).await, ready(&allowed));
	for batch in batches {
		assert_eq!(step(landed(batch)).await, ready(&allowed));
	}
	let answer = step(landed(&["../private".to_string()])).await;
	assert!(matches!(answer, CopyAnswer::Refused { .. }), "{answer:?}");

	let mut item = 0;
	let mut begin = async |name: &str| {
		item += 1;
		step(CopyStep::Begin {
			item,
			path: text(&allowed.join(name)),
			folder: false,
			replace: true,
		})
		.await
	};
	for name in ends {
		let other = name.replace(".txt", " (1).txt");
		assert_eq!(begin(name).await, ready(&allowed.join(other)));
	}
	// What was there before the copy may still go.
	assert_eq!(begin("old.txt").await, ready(&allowed.join("old.txt")));

	// The job is over. Nothing keeps the names of the folder then.
	assert_eq!(step(CopyStep::Close).await, CopyAnswer::Ended);
	assert_eq!(begin("old.txt").await, CopyAnswer::Unknown);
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
