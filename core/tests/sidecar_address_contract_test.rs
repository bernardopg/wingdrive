//! Sidecar addresses, from the shared fixture that wing-server, the desktop host and
//! the TypeScript client also read, to the state a missing derivative reports.

mod helpers;

use std::{collections::HashSet, time::Duration};

use helpers::{IndexingHarness, IndexingHarnessBuilder};
use sea_orm::{ActiveModelTrait, ColumnTrait, EntityTrait, QueryFilter, Set};
use serde_json::{json, Value};
use uuid::Uuid;
use wing_core::{
	domain::addressing::{WingPath, WingPathParseError},
	infra::{
		api::{dispatcher::ApiDispatcher, permissions::AuthLevel},
		daemon::rpc::RpcServer,
		db::entities,
	},
	location::IndexMode,
	ops::{
		files::query::MediaListingQuery,
		sidecar::{SidecarFormat, SidecarKind, SidecarPathBuilder, SidecarStatus, SidecarVariant},
	},
	service::sidecar_manager::{SidecarManager, SidecarResult},
};

fn fixture() -> Value {
	serde_json::from_str(include_str!(
		"../../packages/ts-client/src/__fixtures__/sidecar-addresses.json"
	))
	.unwrap()
}

#[test]
fn shared_addresses_round_trip_through_json_uri_and_disk_layout() {
	let mut kinds = HashSet::new();
	let mut formats = HashSet::new();
	for entry in fixture()["accepted"].as_array().unwrap() {
		let path: WingPath = serde_json::from_value(entry["address"].clone()).unwrap();
		assert_eq!(serde_json::to_value(&path).unwrap(), entry["address"]);

		let uri = entry["uri"].as_str().unwrap();
		assert_eq!(path.to_uri(), uri);
		assert_eq!(WingPath::from_uri(uri).unwrap(), path);

		let (id, kind, variant, format) = path.as_sidecar().unwrap();
		let library = std::path::Path::new("library");
		assert_eq!(
			SidecarPathBuilder::new(library)
				.build(&id, kind, variant, format)
				.absolute_path,
			library.join(entry["file"].as_str().unwrap())
		);
		kinds.insert(kind.clone());
		formats.insert(format.clone());
	}
	assert_eq!((kinds.len(), formats.len()), (7, 6));
}

#[test]
fn variants_that_are_not_one_file_name_are_refused_everywhere() {
	let fixture = fixture();
	let id = "550e8400-e29b-41d4-a716-446655440000";
	for variant in fixture["rejected_variants"].as_array().unwrap() {
		let variant = variant.as_str().unwrap();
		assert!(SidecarVariant::parse(variant).is_err(), "{variant:?}");
		let json = json!({"Sidecar": {
			"content_id": id, "kind": "thumb", "variant": variant, "format": "webp",
		}});
		assert!(
			serde_json::from_value::<WingPath>(json).is_err(),
			"{variant:?}"
		);
		let expected = if variant.contains('/') {
			WingPathParseError::InvalidSidecarPath
		} else {
			WingPathParseError::InvalidSidecarVariant
		};
		assert_eq!(
			WingPath::from_uri(&format!("sidecar://{id}/thumbs/{variant}.webp")),
			Err(expected),
			"{variant:?}"
		);
	}
	assert_eq!(
		WingPathParseError::InvalidSidecarVariant.to_string(),
		"Invalid sidecar variant"
	);
	for address in fixture["rejected_addresses"].as_array().unwrap() {
		assert!(
			serde_json::from_value::<WingPath>(address.clone()).is_err(),
			"{address}"
		);
	}
	// An escaped separator is text, not a separator: it names a file in the folder.
	let escaped = WingPath::from_uri(&format!("sidecar://{id}/thumbs/a%2Fb.webp")).unwrap();
	assert_eq!(escaped.as_sidecar().unwrap().2.as_str(), "a%2Fb");
}

#[tokio::test]
async fn sidecar_reads_without_permission_or_identity_do_not_reveal_paths() -> anyhow::Result<()> {
	let harness = IndexingHarnessBuilder::new("sidecar_address_access")
		.disable_watcher()
		.build()
		.await?;
	let private = harness.temp_path().to_string_lossy().into_owned();
	let fixture = fixture();
	let path: WingPath = serde_json::from_value(fixture["accepted"][0]["address"].clone())?;
	let input = MediaListingQuery::new(path).input;
	let dispatcher = ApiDispatcher::new(harness.core.context.clone());
	let session = dispatcher
		.create_base_session()
		.map_err(anyhow::Error::msg)?
		.with_library(harness.library.id());

	let mut anonymous = session.clone();
	anonymous.auth.authentication_level = AuthLevel::None;
	let mut unprivileged = session.clone();
	unprivileged.permissions.library.can_read = false;
	let mut no_library = session.clone();
	no_library.current_library_id = None;
	for (session, status) in [(anonymous, 401), (unprivileged, 403), (no_library, 404)] {
		let error = dispatcher
			.execute_library_query::<MediaListingQuery>(input.clone(), session)
			.await
			.unwrap_err();
		assert_eq!(error.status_code(), status, "{error}");
		let reply = format!("{error} {error:?}");
		assert!(!reply.contains(&private), "{reply}");
	}

	let library = Some(harness.library.id());
	let addresses = fixture["rejected_addresses"].as_array().unwrap().iter();
	for address in addresses.chain([&fixture["accepted"][0]["address"]]) {
		let error = RpcServer::execute_json_operation(
			"query:files.media_listing",
			library,
			json!({"path": address, "sort_by": "name"}),
			&harness.core,
		)
		.await
		.unwrap_err();
		assert!(!error.contains(&private), "{error}");
	}
	harness.shutdown().await?;
	Ok(())
}

async fn index_photo(
	harness: &IndexingHarness,
) -> anyhow::Result<(std::path::PathBuf, Uuid, std::sync::Arc<SidecarManager>)> {
	let location = harness.create_test_location("photos").await?;
	let source = location.path().join("photo.png");
	image::RgbImage::from_pixel(64, 48, image::Rgb([42, 99, 160])).save(&source)?;
	location.index("Photos", IndexMode::Content).await?;
	let (_, content) = entities::entry::Entity::find()
		.filter(entities::entry::Column::Name.eq("photo"))
		.find_also_related(entities::content_identity::Entity)
		.one(harness.library.db().conn())
		.await?
		.expect("indexed photo");
	let manager = harness
		.library
		.core_context()
		.get_sidecar_manager()
		.await
		.unwrap();
	Ok((source, content.unwrap().uuid.unwrap(), manager))
}

async fn wait_until_ready(
	harness: &IndexingHarness,
	manager: &SidecarManager,
	content: &Uuid,
	variant: &SidecarVariant,
) -> anyhow::Result<()> {
	let expected = manager
		.compute_path(
			&harness.library.id(),
			content,
			&SidecarKind::Thumb,
			variant,
			&SidecarFormat::Webp,
		)
		.await?;
	tokio::time::timeout(Duration::from_secs(30), async {
		loop {
			let result = manager
				.get_or_enqueue(
					&harness.library,
					content,
					&SidecarKind::Thumb,
					variant,
					&SidecarFormat::Webp,
				)
				.await?;
			if let SidecarResult::Ready(path) = result {
				assert_eq!(path, expected.relative_path);
				assert!(expected.absolute_path.is_file());
				return Ok(());
			}
			tokio::time::sleep(Duration::from_millis(20)).await;
		}
	})
	.await?
}

/// Cancels a job while it holds the source open, then asks for the sidecar again.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_cancelled_generation_closes_its_files_and_can_be_requested_again() -> anyhow::Result<()>
{
	let harness = IndexingHarnessBuilder::new("sidecar_cancelled")
		.disable_watcher()
		.build()
		.await?;
	let (source, content, manager) = index_photo(&harness).await?;
	// Not one of the default variants, so the request itself must name it to the job.
	let variant = SidecarVariant::new("icon@1x");
	let request = || {
		manager.get_or_enqueue(
			&harness.library,
			&content,
			&SidecarKind::Thumb,
			&variant,
			&SidecarFormat::Webp,
		)
	};
	let jobs = harness.library.jobs();
	let thumbnail_jobs = || async {
		jobs.list_jobs(None)
			.await
			.unwrap()
			.into_iter()
			.filter(|job| job.name == "thumbnail_generation" && !job.status.is_terminal())
			.collect::<Vec<_>>()
	};

	// A pipe with no writer keeps the decoder waiting, like a stalled network mount.
	let photo = std::fs::read(&source)?;
	std::fs::remove_file(&source)?;
	assert!(std::process::Command::new("mkfifo")
		.arg(&source)
		.status()?
		.success());
	// Opening both ends never blocks, so a job that does not start fails the test, not hangs it.
	let writer = std::fs::OpenOptions::new()
		.read(true)
		.write(true)
		.open(&source)?;
	let held = || {
		std::fs::read_dir("/proc/self/fd")
			.unwrap()
			.flatten()
			.filter(|fd| std::fs::read_link(fd.path()).is_ok_and(|target| target == source))
			.count()
	};
	assert!(matches!(request().await?, SidecarResult::Pending));
	tokio::time::timeout(Duration::from_secs(30), async {
		while held() < 2 {
			tokio::time::sleep(Duration::from_millis(20)).await;
		}
	})
	.await
	.expect("the job never opened the source");

	// Asking again while the job lives does not start a second one.
	assert!(matches!(request().await?, SidecarResult::Pending));
	let running = thumbnail_jobs().await;
	assert_eq!(running.len(), 1);

	let cancel = jobs.cancel_job(wing_core::infra::job::types::JobId(running[0].id));
	let release = async {
		tokio::time::sleep(Duration::from_millis(100)).await;
		drop(writer);
	};
	let (cancelled, ()) = tokio::time::timeout(Duration::from_secs(30), async {
		tokio::join!(cancel, release)
	})
	.await?;
	cancelled?;
	assert_eq!(held(), 0, "the cancelled job still holds the source");
	assert!(thumbnail_jobs().await.is_empty());

	// The row is still pending, which must not mean "stuck".
	std::fs::remove_file(&source)?;
	std::fs::write(&source, photo)?;
	assert!(matches!(request().await?, SidecarResult::Pending));
	wait_until_ready(&harness, &manager, &content, &variant).await?;
	harness.shutdown().await?;
	Ok(())
}

#[tokio::test]
async fn missing_derivatives_are_generated_again_whatever_their_row_says() -> anyhow::Result<()> {
	let harness = IndexingHarnessBuilder::new("sidecar_missing")
		.disable_watcher()
		.build()
		.await?;
	let (_, content, manager) = index_photo(&harness).await?;
	let variant = SidecarVariant::new("grid@1x");
	let db = harness.library.db().conn();
	wait_until_ready(&harness, &manager, &content, &variant).await?;
	let file = manager
		.compute_path(
			&harness.library.id(),
			&content,
			&SidecarKind::Thumb,
			&variant,
			&SidecarFormat::Webp,
		)
		.await?
		.absolute_path;
	let find_row = || {
		entities::sidecar::Entity::find()
			.filter(entities::sidecar::Column::ContentUuid.eq(content))
			.filter(entities::sidecar::Column::Variant.eq(variant.as_str()))
			.one(db)
	};
	let uuid = find_row().await?.unwrap().uuid;

	for status in ["ready", "failed", "pending"] {
		let mut row: entities::sidecar::ActiveModel = find_row().await?.unwrap().into();
		row.status = Set(status.into());
		row.update(db).await?;
		tokio::fs::remove_file(&file).await?;

		let first = manager
			.get_or_enqueue(
				&harness.library,
				&content,
				&SidecarKind::Thumb,
				&variant,
				&SidecarFormat::Webp,
			)
			.await?;
		assert!(matches!(first, SidecarResult::Pending), "{status}");
		wait_until_ready(&harness, &manager, &content, &variant).await?;
		// The same row is reused, so peers keep one record per sidecar.
		let row = tokio::time::timeout(Duration::from_secs(10), async {
			loop {
				let row = find_row().await?.unwrap();
				if row.status == "ready" {
					return anyhow::Ok(row);
				}
				tokio::time::sleep(Duration::from_millis(20)).await;
			}
		})
		.await??;
		assert_eq!(row.uuid, uuid, "{status}");
	}

	// A kind without a generator says so, instead of a pending state that never ends.
	for _ in 0..2 {
		let result = manager
			.get_or_enqueue(
				&harness.library,
				&content,
				&SidecarKind::Ocr,
				&SidecarVariant::new("default"),
				&SidecarFormat::Json,
			)
			.await?;
		assert!(matches!(result, SidecarResult::Unsupported));
	}
	// Content that no entry holds has nothing to generate from.
	let orphan = Uuid::new_v4();
	let original = entities::content_identity::Entity::find()
		.filter(entities::content_identity::Column::Uuid.eq(content))
		.one(db)
		.await?
		.unwrap();
	entities::content_identity::ActiveModel {
		uuid: Set(Some(orphan)),
		content_hash: Set("orphan-content".into()),
		kind_id: Set(original.kind_id),
		total_size: Set(1),
		entry_count: Set(0),
		first_seen_at: Set(original.first_seen_at),
		last_verified_at: Set(original.last_verified_at),
		..Default::default()
	}
	.insert(db)
	.await?;
	let result = manager
		.get_or_enqueue(
			&harness.library,
			&orphan,
			&SidecarKind::Thumb,
			&variant,
			&SidecarFormat::Webp,
		)
		.await?;
	assert!(matches!(result, SidecarResult::Pending));

	// A path that leaves the content folder is refused before it is built.
	let error = manager
		.compute_path(
			&harness.library.id(),
			&content,
			&SidecarKind::Thumb,
			&SidecarVariant::new("../../library"),
			&SidecarFormat::Webp,
		)
		.await
		.unwrap_err();
	assert_eq!(error.to_string(), "Invalid sidecar variant");
	harness.shutdown().await?;
	Ok(())
}

/// Sidecar rows sync between devices, their files do not.
#[tokio::test]
async fn a_sidecar_held_by_a_peer_names_the_device_and_no_local_path() -> anyhow::Result<()> {
	let harness = IndexingHarnessBuilder::new("sidecar_remote")
		.disable_watcher()
		.build()
		.await?;
	let (_, content, manager) = index_photo(&harness).await?;
	let variant = SidecarVariant::new("detail@2x");
	let db = harness.library.db().conn();
	manager
		.record_sidecar(
			&harness.library,
			&content,
			&SidecarKind::Thumb,
			&variant,
			&SidecarFormat::Webp,
			10,
			None,
		)
		.await?;

	// The availability row written above becomes the peer's.
	let peer = Uuid::new_v4();
	let device = entities::device::Entity::find().one(db).await?.unwrap();
	let mut device: entities::device::ActiveModel = device.into();
	device.id = sea_orm::ActiveValue::NotSet;
	device.uuid = Set(peer);
	device.slug = Set("peer".into());
	device.insert(db).await?;
	let availability = entities::sidecar_availability::Entity::find()
		.filter(entities::sidecar_availability::Column::ContentUuid.eq(content))
		.filter(entities::sidecar_availability::Column::Variant.eq(variant.as_str()))
		.one(db)
		.await?
		.unwrap();
	let mut availability: entities::sidecar_availability::ActiveModel = availability.into();
	availability.device_uuid = Set(peer);
	availability.update(db).await?;

	let presence = manager
		.get_presence(
			&harness.library,
			&[content],
			&SidecarKind::Thumb,
			std::slice::from_ref(&variant),
		)
		.await?;
	let found = &presence[&content][variant.as_str()];
	assert!(!found.local);
	assert_eq!(found.path, None);
	assert_eq!(found.status, SidecarStatus::Ready);
	assert_eq!(found.devices, [peer]);
	harness.shutdown().await?;
	Ok(())
}
