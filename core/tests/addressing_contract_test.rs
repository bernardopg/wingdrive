mod helpers;

use helpers::IndexingHarnessBuilder;
use wing_core::domain::addressing::{WingPath, WingPathBatch, WingPathParseError};

#[tokio::test]
async fn volume_resolution_distinguishes_local_remote_and_cloud_addresses() {
	use std::sync::Arc;

	use wing_core::{
		infra::event::EventBus,
		volume::{types::VolumeType, Volume, VolumeFingerprint, VolumeManager},
	};

	let device = uuid::Uuid::new_v4();
	let manager = VolumeManager::new(device, Default::default(), Arc::new(EventBus::default()));
	let dir = tempfile::tempdir().unwrap();
	let local = WingPath::physical("local".into(), dir.path());
	let remote = WingPath::physical("offline-peer".into(), dir.path());
	let cloud = WingPath::from_stored_location("peer", "s3://photos/trips/");
	let same_bucket = WingPath::from_uri("s3://photos/backup").unwrap();
	let other_bucket = WingPath::from_uri("s3://archive/trips").unwrap();
	let content = WingPath::content(uuid::Uuid::nil());
	let sidecar =
		WingPath::from_uri("sidecar://00000000-0000-0000-0000-000000000000/thumbs/grid.webp")
			.unwrap();

	assert_eq!(cloud.to_uri(), "s3://photos/trips");
	assert!(cloud.same_volume(&same_bucket, &manager).await);
	assert!(!cloud.same_volume(&other_bucket, &manager).await);
	assert!(!cloud.same_volume(&local, &manager).await);
	assert!(!local.same_volume(&remote, &manager).await);
	assert!(!local.same_volume(&local, &manager).await);
	for path in [local, remote, cloud.clone(), content, sidecar] {
		assert!(path.get_volume(&manager).await.is_none(), "{path}");
	}
	let fingerprint = VolumeFingerprint::from_network_volume("S3", "photos");
	let mut volume = Volume::new(
		device,
		fingerprint.clone(),
		"Photos".into(),
		"s3://photos".into(),
	);
	volume.volume_type = VolumeType::Cloud;
	volume.cloud_identifier = Some("photos".into());
	manager.register_cloud_volume(volume).await;
	assert_eq!(
		cloud.get_volume(&manager).await.unwrap().fingerprint,
		fingerprint
	);
	assert!(other_bucket.get_volume(&manager).await.is_none());
	manager.unregister_cloud_volume(&fingerprint).await;
	assert!(cloud.get_volume(&manager).await.is_none());
}

#[test]
fn stored_location_with_unknown_scheme_preserves_physical_path() {
	let stored = "folder://archive/subdirectory";
	let path = WingPath::from_stored_location("peer", stored);
	assert_eq!(path, WingPath::physical("peer".into(), stored));
}

#[test]
fn cloud_paths_preserve_identity_across_join_and_parent() {
	let base = WingPath::from_uri("s3://photos/2026").unwrap();
	let file = base.join("trip/image.jpg");
	assert_eq!(file.to_uri(), "s3://photos/2026/trip/image.jpg");
	assert_eq!(file.file_name().as_deref(), Some("image.jpg"));
	assert_eq!(file.parent().unwrap().to_uri(), "s3://photos/2026/trip");
	assert_eq!(file.cloud_path(), Some("2026/trip/image.jpg"));
	assert_eq!(file.cloud_identity().unwrap().1, "photos");
	assert!(file.is_cloud());
	assert!(file.as_physical().is_none());
}

#[test]
fn cloud_join_does_not_duplicate_separators() {
	let base = WingPath::from_uri("s3://photos/2026/").unwrap();
	assert_eq!(
		base.join("/image.jpg").to_uri(),
		"s3://photos/2026/image.jpg"
	);
	let root = WingPath::from_uri("s3://photos").unwrap();
	assert_eq!(root.join("image.jpg").to_uri(), "s3://photos/image.jpg");
	assert_eq!(root.join("/image.jpg").to_uri(), "s3://photos/image.jpg");
	assert_eq!(
		base.join("//image.jpg").to_uri(),
		"s3://photos/2026//image.jpg"
	);
}

#[test]
fn physical_and_cloud_file_names_borrow_their_source() {
	let physical = WingPath::new("device".into(), "/home/user/file.txt");
	assert!(matches!(
		physical.file_name(),
		Some(std::borrow::Cow::Borrowed("file.txt"))
	));
	let cloud = WingPath::from_uri("s3://photos/folder/image.jpg").unwrap();
	assert!(matches!(
		cloud.file_name(),
		Some(std::borrow::Cow::Borrowed("image.jpg"))
	));
}

#[test]
fn sidecar_uri_round_trips_and_exposes_its_parts() {
	let uri = "sidecar://550e8400-e29b-41d4-a716-446655440000/thumbs/grid@2x.webp";
	let path = WingPath::from_uri(uri).unwrap();
	assert_eq!(path.to_uri(), uri);
	assert!(path.is_sidecar());
	assert!(!path.is_content());
	assert!(
		matches!(path.file_name(), Some(std::borrow::Cow::Owned(ref name)) if name == "grid@2x.webp")
	);
	assert!(path.parent().is_none());
	let (_, _, variant, _) = path.as_sidecar().unwrap();
	assert_eq!(variant.as_str(), "grid@2x");
}

#[test]
fn parser_rejects_invalid_content_and_sidecar_uris() {
	let cases = [
		("content://invalid", WingPathParseError::InvalidContentId),
		("sidecar://invalid", WingPathParseError::InvalidSidecarPath),
		(
			"sidecar://bad/thumbs/grid.webp",
			WingPathParseError::InvalidContentId,
		),
		(
			"sidecar://550e8400-e29b-41d4-a716-446655440000/unknown/grid.webp",
			WingPathParseError::InvalidSidecarKind,
		),
		(
			"sidecar://550e8400-e29b-41d4-a716-446655440000/thumbs/grid",
			WingPathParseError::MissingExtension,
		),
		(
			"sidecar://550e8400-e29b-41d4-a716-446655440000/thumbs/grid.invalid",
			WingPathParseError::InvalidSidecarFormat,
		),
		("unknown://bucket/key", WingPathParseError::UnknownScheme),
	];
	for (uri, expected) in cases {
		assert_eq!(WingPath::from_uri(uri).unwrap_err(), expected, "{uri}");
	}
}

#[test]
fn batch_groups_physical_paths_without_including_cloud_or_content() {
	let mut batch = WingPathBatch::new(vec![
		WingPath::new("peer-a".into(), "/one"),
		WingPath::new("peer-a".into(), "/two"),
		WingPath::new("peer-b".into(), "/three"),
	]);
	batch.extend(vec![WingPath::from_uri("s3://bucket/key").unwrap()]);
	let groups = batch.by_device();
	assert_eq!(groups.len(), 2);
	assert_eq!(groups["peer-a"].len(), 2);
	assert_eq!(groups["peer-b"].len(), 1);
}

#[test]
fn deserialization_checks_cloud_service_and_content_id() {
	let cloud: WingPath =
		serde_json::from_str(r#"{"Cloud":{"service":"s3","identifier":"bucket","path":"a/b"}}"#)
			.unwrap();
	assert_eq!(cloud.to_uri(), "s3://bucket/a/b");
	let physical: WingPath =
		serde_json::from_str(r#"{"Physical":{"device_slug":"peer","path":"/a"}}"#).unwrap();
	assert_eq!(physical.device_slug(), Some("peer"));
	assert!(serde_json::from_str::<WingPath>(
		r#"{"Cloud":{"service":"unknown","identifier":"bucket","path":"a"}}"#
	)
	.is_err());
	assert!(serde_json::from_str::<WingPath>(r#"{"Content":{"content_id":"bad"}}"#).is_err());
}

fn sidecar_round_trip_cases() -> Vec<WingPath> {
	use wing_core::ops::sidecar::types::{SidecarFormat, SidecarKind};

	let id = uuid::Uuid::parse_str("550e8400-e29b-41d4-a716-446655440000").unwrap();
	let mut paths = Vec::new();
	for kind in [
		SidecarKind::Thumb,
		SidecarKind::Thumbstrip,
		SidecarKind::Proxy,
		SidecarKind::Embeddings,
		SidecarKind::Ocr,
		SidecarKind::Transcript,
		SidecarKind::GaussianSplat,
	] {
		for format in [
			SidecarFormat::Webp,
			SidecarFormat::Mp4,
			SidecarFormat::Json,
			SidecarFormat::MessagePack,
			SidecarFormat::Text,
			SidecarFormat::Ply,
		] {
			paths.push(WingPath::sidecar(id, kind.clone(), "prévia.v2@2x", format));
		}
	}
	paths
}

#[test]
fn every_sidecar_kind_and_format_round_trips_through_uri() {
	for path in sidecar_round_trip_cases() {
		let uri = path.to_uri();
		assert_eq!(WingPath::from_uri(&uri).unwrap(), path, "{uri}");
	}
}

#[test]
fn every_sidecar_kind_and_format_round_trips_through_json() {
	for path in sidecar_round_trip_cases() {
		let json = serde_json::to_value(&path).unwrap();
		assert_eq!(serde_json::from_value::<WingPath>(json).unwrap(), path);
	}
}

#[test]
fn sidecar_parser_rejects_extra_segments_and_invalid_extensions() {
	let prefix = "sidecar://550e8400-e29b-41d4-a716-446655440000";
	for (suffix, error) in [
		("", WingPathParseError::InvalidSidecarPath),
		("/thumbs", WingPathParseError::InvalidSidecarPath),
		("/thumbs/a/b.webp", WingPathParseError::InvalidSidecarPath),
		("/thumbs/", WingPathParseError::MissingExtension),
		("/thumbs/grid.", WingPathParseError::InvalidSidecarFormat),
		(
			"/thumbs/grid.WEBP",
			WingPathParseError::InvalidSidecarFormat,
		),
	] {
		assert_eq!(WingPath::from_uri(&format!("{prefix}{suffix}")), Err(error));
	}
}

#[test]
fn malformed_json_variants_are_errors_instead_of_panics() {
	use serde_json::json;

	for value in [
		json!(null),
		json!("local://peer/file"),
		json!({"Physical": {"path": "/file"}}),
		json!({"Physical": {"device_slug": 1, "path": "/file"}}),
		json!({"Cloud": {"service": "s3", "identifier": "bucket"}}),
		json!({"Sidecar": {"content_id": "bad", "kind": "thumb", "variant": "grid", "format": "webp"}}),
		json!({"Sidecar": {"content_id": uuid::Uuid::nil(), "kind": "unknown", "variant": "grid", "format": "webp"}}),
		json!({"Sidecar": {"content_id": uuid::Uuid::nil(), "kind": "thumb", "variant": "grid", "format": "unknown"}}),
		json!({"Unknown": {}}),
	] {
		assert!(
			serde_json::from_value::<WingPath>(value.clone()).is_err(),
			"{value}"
		);
	}
}

#[test]
fn mixed_batch_json_keeps_order_duplicates_and_local_filtering() {
	let local = WingPath::physical("local".into(), "café/文件.txt");
	let remote = WingPath::physical("batch-contract-peer".into(), "café/文件.txt");
	let content = WingPath::content(uuid::Uuid::nil());
	let cloud = WingPath::from_uri("s3://bucket/a%20b#c?d").unwrap();
	let batch = WingPathBatch::new(vec![local.clone(), remote, content, cloud, local.clone()]);
	let restored: WingPathBatch =
		serde_json::from_value(serde_json::to_value(&batch).unwrap()).unwrap();
	assert_eq!(restored, batch);
	assert_eq!(
		restored.local_only(),
		vec![local.path().unwrap().as_path(); 2]
	);
	assert_eq!(restored.by_device()["local"].len(), 2);
	assert_eq!(restored.by_device()["batch-contract-peer"].len(), 1);
}

#[test]
fn retargeting_physical_addresses_preserves_path_and_nonphysical_identity() {
	let device = uuid::Uuid::from_u128(42);
	let original = WingPath::physical("old-peer".into(), "folder/../café.txt");
	let retargeted = original.addressed_to(device);
	assert_eq!(retargeted.device_slug(), Some(device.to_string().as_str()));
	assert_eq!(retargeted.path(), original.path());
	for path in [
		WingPath::content(uuid::Uuid::nil()),
		WingPath::from_uri("s3://bucket/key").unwrap(),
		WingPath::from_uri("sidecar://00000000-0000-0000-0000-000000000000/ocr/default.json")
			.unwrap(),
	] {
		assert_eq!(path.addressed_to(device), path);
		assert!(!path.is_cross_device(&original));
		assert!(!original.is_cross_device(&path));
	}
}

#[cfg(unix)]
#[test]
fn physical_join_and_parent_preserve_non_utf8_bytes_without_following_links() {
	use std::os::unix::{ffi::OsStrExt, fs::symlink};

	let dir = tempfile::tempdir().unwrap();
	let link = dir.path().join("link");
	symlink("missing", &link).unwrap();
	let name = std::ffi::OsStr::from_bytes(b"caf\xff.txt");
	let base = WingPath::physical("local".into(), &link);
	let child = base.join(name);
	assert_eq!(child.path().unwrap(), &link.join(name));
	assert_eq!(child.parent(), Some(base));
	assert!(child.file_name().is_none());
	assert_eq!(
		std::fs::read_link(link).unwrap(),
		std::path::Path::new("missing")
	);
}

#[test]
fn invalid_uris_and_unicode_inputs_are_rejected_or_round_tripped() {
	let id = uuid::Uuid::parse_str("550e8400-e29b-41d4-a716-446655440000").unwrap();
	let unicode = "café/文件 名 #1.txt";
	let physical = WingPath::physical("dev-ß".into(), format!("/tmp/{unicode}"));
	assert_eq!(physical.device_slug(), Some("dev-ß"));
	assert_eq!(
		physical.path().unwrap().to_string_lossy(),
		format!("/tmp/{unicode}")
	);
	assert!(matches!(
		physical.file_name(),
		Some(std::borrow::Cow::Borrowed("文件 名 #1.txt"))
	));

	let local_uri_path = "/tmp/café/文件.txt";
	let parsed_local = WingPath::from_uri(local_uri_path).unwrap();
	assert_eq!(
		parsed_local.as_local_path().is_some(),
		parsed_local.is_local()
	);

	let local_scheme = WingPath::from_uri("local://peer/café/文件.txt").unwrap();
	assert_eq!(local_scheme.device_slug(), Some("peer"));
	assert_eq!(
		local_scheme.path().unwrap(),
		std::path::Path::new("/café/文件.txt")
	);
	assert_eq!(local_scheme.to_uri(), "local://peer//café/文件.txt");

	let content = WingPath::from_uri("content://550e8400-e29b-41d4-a716-446655440000").unwrap();
	assert_eq!(content.content_id(), Some(id));
	assert!(content.is_content());
	assert_eq!(content.file_name(), None);

	assert!(matches!(
		WingPath::from_uri("content://"),
		Err(WingPathParseError::InvalidContentId)
	));
	assert!(matches!(
		WingPath::from_uri("content://550e8400-e29b-41d4-a716-446655440000/extra"),
		Err(WingPathParseError::InvalidContentId)
	));
	assert!(matches!(
		WingPath::from_uri("zzz://bucket/key"),
		Err(WingPathParseError::UnknownScheme)
	));
	assert!(matches!(
		WingPath::from_uri("sidecar://550e8400-e29b-41d4-a716-446655440000//grid.webp"),
		Err(WingPathParseError::InvalidSidecarKind)
	));
	assert!(matches!(
		WingPath::from_uri("sidecar://550e8400-e29b-41d4-a716-446655440000/thumbs/grid.webp/extra"),
		Err(WingPathParseError::InvalidSidecarPath)
	));
	assert!(matches!(
		WingPath::from_uri("content://not-a-uuid"),
		Err(WingPathParseError::InvalidContentId)
	));
	let empty_local = WingPath::from_uri("local://").unwrap();
	assert_eq!(empty_local.device_slug(), Some(""));
	assert_eq!(empty_local.path().unwrap(), std::path::Path::new("/"));
}

#[test]
fn batch_helpers_cover_empty_cloud_and_local_filtering() {
	let mut batch = WingPathBatch::default();
	assert!(batch.local_only().is_empty());
	assert!(batch.by_device().is_empty());
	batch.extend(vec![
		WingPath::content(uuid::Uuid::nil()),
		WingPath::from_uri("s3://bucket/key").unwrap(),
	]);
	assert!(batch.local_only().is_empty());
	assert!(batch.by_device().is_empty());

	let local = WingPath::physical("local".into(), "/tmp/a.txt");
	let remote = WingPath::physical("remote".into(), "/tmp/b.txt");
	let batch = WingPathBatch::new(vec![local.clone(), remote.clone(), local.clone()]);
	assert_eq!(batch.local_only().len(), 2);
	let groups = batch.by_device();
	assert_eq!(groups.get("local").map(|v| v.len()), Some(2));
	assert_eq!(groups.get("remote").map(|v| v.len()), Some(1));
}

#[test]
fn wingpath_accessors_and_display_cover_all_variants() {
	let id = uuid::Uuid::parse_str("550e8400-e29b-41d4-a716-446655440000").unwrap();
	let physical = WingPath::physical("dev".into(), "/a/b.txt");
	assert!(physical.is_physical());
	assert_eq!(physical.path().unwrap(), std::path::Path::new("/a/b.txt"));
	assert_eq!(physical.as_physical().unwrap().0, "dev");
	assert_eq!(physical.cloud_identity(), None);
	assert_eq!(physical.cloud_path(), None);
	assert_eq!(physical.content_id(), None);
	assert_eq!(physical.as_cloud(), None);
	assert_eq!(physical.as_sidecar(), None);
	assert_eq!(physical.to_uri(), "local://dev//a/b.txt");

	let cloud = WingPath::from_uri("s3://bucket/folder/file").unwrap();
	assert!(cloud.is_cloud());
	assert_eq!(cloud.cloud_path(), Some("folder/file"));
	let (svc, ident) = cloud.cloud_identity().unwrap();
	assert_eq!(svc.scheme(), "s3");
	assert_eq!(ident, "bucket");
	assert!(cloud.as_cloud().is_some());
	assert_eq!(cloud.device_slug(), None);
	assert_eq!(cloud.path(), None);

	let content = WingPath::content(id);
	assert!(content.is_content());
	assert_eq!(content.content_id(), Some(id));
	assert_eq!(content.display(), format!("content://{id}"));

	let sidecar =
		WingPath::from_uri("sidecar://550e8400-e29b-41d4-a716-446655440000/thumbs/grid@2x.webp")
			.unwrap();
	assert!(sidecar.is_sidecar());
	assert_eq!(sidecar.content_id(), Some(id));
	assert!(sidecar.as_sidecar().is_some());
	assert_eq!(sidecar.device_slug(), None);
	assert_eq!(sidecar.path(), None);

	assert_eq!(format!("{}", physical), physical.display());
	#[allow(deprecated)]
	{
		assert_eq!(physical.device_id(), None);
		assert_eq!(physical.volume_fingerprint(), None);
	}
}

#[test]
fn parse_errors_have_stable_display() {
	let cases = [
		(
			WingPathParseError::InvalidFormat,
			"Invalid WingPath URI format",
		),
		(
			WingPathParseError::InvalidDeviceId,
			"Invalid device ID in WingPath URI",
		),
		(
			WingPathParseError::InvalidVolumeId,
			"Invalid volume ID in WingPath URI",
		),
		(
			WingPathParseError::InvalidContentId,
			"Invalid content ID in WingPath URI",
		),
		(WingPathParseError::UnknownScheme, "Unknown URI scheme"),
		(WingPathParseError::VolumeNotFound, "Cloud volume not found"),
		(
			WingPathParseError::DeviceNotFound,
			"Device not found by slug",
		),
		(
			WingPathParseError::InvalidSidecarPath,
			"Invalid sidecar path format",
		),
		(
			WingPathParseError::InvalidSidecarKind,
			"Invalid sidecar kind",
		),
		(
			WingPathParseError::InvalidSidecarFormat,
			"Invalid sidecar format",
		),
		(
			WingPathParseError::MissingExtension,
			"Missing file extension in sidecar path",
		),
	];
	for (err, msg) in cases {
		assert_eq!(err.to_string(), msg);
	}
}

#[tokio::test]
async fn from_uri_with_context_matches_from_uri() {
	let harness = IndexingHarnessBuilder::new("addr_context")
		.disable_watcher()
		.build()
		.await
		.unwrap();
	let ctx = harness.core.context.clone();
	let uri = "s3://bucket/café/文件.txt";
	let a = WingPath::from_uri(uri).unwrap();
	let b = WingPath::from_uri_with_context(uri, &ctx).await.unwrap();
	assert_eq!(a, b);
	harness.shutdown().await.unwrap();
}

#[test]
fn every_cloud_service_preserves_keys_through_uri_and_json() {
	use wing_core::volume::backend::CloudServiceType;

	for service in [
		CloudServiceType::S3,
		CloudServiceType::GoogleDrive,
		CloudServiceType::Dropbox,
		CloudServiceType::OneDrive,
		CloudServiceType::GoogleCloudStorage,
		CloudServiceType::AzureBlob,
		CloudServiceType::BackblazeB2,
		CloudServiceType::Wasabi,
		CloudServiceType::DigitalOceanSpaces,
		CloudServiceType::Other,
	] {
		let path = WingPath::cloud(service, "photos".into(), "café/文件%20#?.jpg");
		assert_eq!(WingPath::from_uri(&path.to_uri()).unwrap(), path);
		assert_eq!(
			serde_json::from_value::<WingPath>(serde_json::to_value(&path).unwrap()).unwrap(),
			path
		);
		let root = WingPath::cloud(service, "photos".into(), "");
		assert_eq!(WingPath::from_uri(&root.to_uri()).unwrap(), root);
		assert!(root.parent().is_none());
		assert_eq!(path.parent().unwrap().cloud_path(), Some("café"));
	}
}
