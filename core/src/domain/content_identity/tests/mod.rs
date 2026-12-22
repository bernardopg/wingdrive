use super::*;

#[tokio::test]
async fn small_files_match_the_in_memory_identity_at_the_sampling_boundary() {
	let root = tempfile::tempdir().unwrap();
	let path = root.path().join("content.bin");
	for size in [1, 8192, MINIMUM_FILE_SIZE as usize] {
		let bytes: Vec<u8> = (0..size).map(|i| (i % 251) as u8).collect();
		tokio::fs::write(&path, &bytes).await.unwrap();
		assert_eq!(
			ContentHashGenerator::generate_content_hash(&path)
				.await
				.unwrap(),
			ContentHashGenerator::generate_from_content(&bytes),
			"size {size}"
		);
	}
}

#[tokio::test]
async fn empty_files_have_no_content_identity_but_have_an_integrity_digest() {
	let root = tempfile::tempdir().unwrap();
	let path = root.path().join("empty");
	tokio::fs::write(&path, []).await.unwrap();
	assert!(matches!(
		ContentHashGenerator::generate_content_hash(&path).await,
		Err(ContentHashError::EmptyFile)
	));
	assert_eq!(
		ContentHashGenerator::generate_integrity_hash(&path)
			.await
			.unwrap(),
		blake3::hash(&[]).to_hex().to_string()
	);
}

#[tokio::test]
async fn missing_files_propagate_io_errors_for_both_hash_tiers_and_verification() {
	let root = tempfile::tempdir().unwrap();
	let path = root.path().join("missing");
	for result in [
		ContentHashGenerator::generate_content_hash(&path).await,
		ContentHashGenerator::generate_integrity_hash(&path).await,
	] {
		assert!(matches!(result, Err(ContentHashError::Io(_))));
	}
	assert!(matches!(
		ContentHashGenerator::verify_content_hash(&path, "missing").await,
		Err(ContentHashError::Io(_))
	));
}

#[tokio::test]
async fn verification_detects_changed_bytes_and_renaming_preserves_identity() {
	let root = tempfile::tempdir().unwrap();
	let path = root.path().join("original");
	let renamed = root.path().join("renamed");
	tokio::fs::write(&path, b"original bytes").await.unwrap();
	let hash = ContentHashGenerator::generate_content_hash(&path)
		.await
		.unwrap();
	assert!(ContentHashGenerator::verify_content_hash(&path, &hash)
		.await
		.unwrap());
	tokio::fs::rename(&path, &renamed).await.unwrap();
	assert!(ContentHashGenerator::verify_content_hash(&renamed, &hash)
		.await
		.unwrap());
	tokio::fs::write(&renamed, b"modified bytes").await.unwrap();
	assert!(!ContentHashGenerator::verify_content_hash(&renamed, &hash)
		.await
		.unwrap());
}

#[tokio::test]
async fn sampled_identity_is_stable_above_the_boundary_and_sensitive_to_size() {
	let root = tempfile::tempdir().unwrap();
	let path = root.path().join("large");
	let mut bytes = vec![42; MINIMUM_FILE_SIZE as usize + 1];
	tokio::fs::write(&path, &bytes).await.unwrap();
	let hash = ContentHashGenerator::generate_content_hash(&path)
		.await
		.unwrap();
	assert_eq!(hash.len(), 16);
	assert_eq!(
		ContentHashGenerator::generate_content_hash(&path)
			.await
			.unwrap(),
		hash
	);
	bytes.push(42);
	tokio::fs::write(&path, &bytes).await.unwrap();
	assert_ne!(
		ContentHashGenerator::generate_content_hash(&path)
			.await
			.unwrap(),
		hash
	);
}

#[tokio::test]
async fn sampled_identity_detects_changes_in_headers_samples_and_footers() {
	let root = tempfile::tempdir().unwrap();
	let path = root.path().join("sampled");
	let bytes = vec![42; 1024 * 1024];
	tokio::fs::write(&path, &bytes).await.unwrap();
	let original = ContentHashGenerator::generate_content_hash(&path)
		.await
		.unwrap();
	for offset in [0, HEADER_OR_FOOTER_SIZE as usize, bytes.len() - 1] {
		let mut changed = bytes.clone();
		changed[offset] = 43;
		tokio::fs::write(&path, changed).await.unwrap();
		assert_ne!(
			ContentHashGenerator::generate_content_hash(&path)
				.await
				.unwrap(),
			original,
			"offset {offset}"
		);
	}
}

#[tokio::test]
async fn integrity_hash_distinguishes_changes_outside_the_sampled_regions() {
	let root = tempfile::tempdir().unwrap();
	let path = root.path().join("unsampled");
	let mut bytes = vec![42; 1024 * 1024];
	tokio::fs::write(&path, &bytes).await.unwrap();
	let sampled = ContentHashGenerator::generate_content_hash(&path)
		.await
		.unwrap();
	let integrity = ContentHashGenerator::generate_integrity_hash(&path)
		.await
		.unwrap();
	assert_eq!(integrity, blake3::hash(&bytes).to_hex().to_string());
	bytes[40_000] = 43;
	tokio::fs::write(&path, &bytes).await.unwrap();
	assert_eq!(
		ContentHashGenerator::generate_content_hash(&path)
			.await
			.unwrap(),
		sampled
	);
	assert_ne!(
		ContentHashGenerator::generate_integrity_hash(&path)
			.await
			.unwrap(),
		integrity
	);
}

#[tokio::test]
async fn integrity_hash_reads_past_its_streaming_buffer() {
	let root = tempfile::tempdir().unwrap();
	let path = root.path().join("streamed");
	let bytes: Vec<u8> = (0..2 * 1024 * 1024 + 17).map(|i| (i % 251) as u8).collect();
	tokio::fs::write(&path, &bytes).await.unwrap();
	assert_eq!(
		ContentHashGenerator::generate_integrity_hash(&path)
			.await
			.unwrap(),
		blake3::hash(&bytes).to_hex().to_string()
	);
}

const ALL_KINDS: [ContentKind; 27] = [
	ContentKind::Unknown,
	ContentKind::Image,
	ContentKind::Video,
	ContentKind::Audio,
	ContentKind::Document,
	ContentKind::Archive,
	ContentKind::Code,
	ContentKind::Text,
	ContentKind::Database,
	ContentKind::Book,
	ContentKind::Font,
	ContentKind::Mesh,
	ContentKind::Config,
	ContentKind::Encrypted,
	ContentKind::Key,
	ContentKind::Executable,
	ContentKind::Binary,
	ContentKind::Spreadsheet,
	ContentKind::Presentation,
	ContentKind::Email,
	ContentKind::Calendar,
	ContentKind::Contact,
	ContentKind::Web,
	ContentKind::Shortcut,
	ContentKind::Package,
	ContentKind::ModelEntry,
	ContentKind::Memory,
];

#[test]
fn content_kind_ids_and_names_match_the_database_lookup_table() {
	for kind in ALL_KINDS {
		let id = kind as i32;
		assert_eq!(ContentKind::from_id(id), kind);
		assert_eq!(ContentKind::try_from(id).unwrap(), kind);
		let name = kind.to_string();
		// Names are the `content_kinds.name` values and the serde names.
		assert_eq!(
			serde_json::to_value(kind).unwrap(),
			serde_json::Value::String(name.clone())
		);
		if kind != ContentKind::Memory {
			assert_eq!(ContentKind::from(name.as_str()), kind, "{name}");
			assert_eq!(ContentKind::from(name), kind);
		}
	}
	assert_eq!(ContentKind::from_id(-1), ContentKind::Unknown);
	assert_eq!(ContentKind::from_id(999), ContentKind::Unknown);
	assert_eq!(ContentKind::from("hologram"), ContentKind::Unknown);
}

#[test]
fn database_rows_become_domain_content_identities() {
	let at = crate::timestamp::Timestamp::from_timestamp(1_750_000_000, 0).unwrap();
	let row = content_identity::Model {
		id: 4,
		uuid: Some(Uuid::from_u128(9)),
		integrity_hash: Some("full".into()),
		content_hash: "sampled".into(),
		mime_type_id: Some(3),
		kind_id: 2,
		text_content: Some("caption".into()),
		total_size: 2048,
		entry_count: 2,
		image_media_data_id: None,
		video_media_data_id: Some(1),
		audio_media_data_id: None,
		first_seen_at: at,
		last_verified_at: at,
	};
	let identity = ContentIdentity::from(row.clone());
	assert_eq!(identity.uuid, Uuid::from_u128(9));
	assert_eq!(identity.kind, ContentKind::Video);
	assert_eq!(identity.content_hash, "sampled");
	assert_eq!(identity.integrity_hash.as_deref(), Some("full"));
	assert_eq!((identity.total_size, identity.entry_count), (2048, 2));
	assert_eq!(identity.text_content.as_deref(), Some("caption"));

	// A row from before UUIDs were assigned still converts, with an unknown kind
	// when its id is not one this build knows.
	let legacy = ContentIdentity::from(content_identity::Model {
		uuid: None,
		kind_id: 77,
		..row
	});
	assert_eq!(legacy.kind, ContentKind::Unknown);
	assert_ne!(legacy.uuid, Uuid::from_u128(9));
}

#[test]
fn in_memory_hashes_depend_on_length_and_bytes() {
	let a = ContentHashGenerator::generate_from_content(b"hello");
	assert_eq!(a.len(), 16);
	assert_eq!(a, ContentHashGenerator::generate_from_content(b"hello"));
	assert_ne!(a, ContentHashGenerator::generate_from_content(b"hellp"));
	assert_ne!(a, ContentHashGenerator::generate_from_content(b"hello "));
}
