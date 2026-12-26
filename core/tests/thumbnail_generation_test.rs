//! Exercises thumbnail, video proxy and Gaussian splat generation in a
//! temporary library.

mod helpers;

use std::time::Duration;

#[cfg(unix)]
use helpers::media_tools::files_below;
use helpers::{IndexingHarness, IndexingHarnessBuilder};
use sea_orm::{ColumnTrait, EntityTrait, QueryFilter};
use uuid::Uuid;
use wing_core::{
	infra::{action::LibraryAction, db::entities, job::output::JobOutput},
	location::IndexMode,
	ops::{
		indexing::{processor::ProcessorEntry, state::EntryKind},
		media::proxy::{
			action::{GenerateProxyAction, GenerateProxyInput},
			generate_proxy_for_file, ProxyJob, ProxyJobConfig, ProxyProcessor, ProxyVariants,
		},
		media::thumbnail::{
			action::{RegenerateThumbnailAction, RegenerateThumbnailInput, ThumbnailInput},
			generate_thumbnails_for_file, ThumbnailAction, ThumbnailJob, ThumbnailJobConfig,
			ThumbnailProcessor, ThumbnailVariantConfig,
		},
		sidecar::{SidecarFormat, SidecarKind, SidecarVariant},
	},
};

#[tokio::test]
async fn generates_a_webp_and_reuses_the_existing_thumbnail() -> anyhow::Result<()> {
	let harness = IndexingHarnessBuilder::new("thumbnail-job").build().await?;
	let location = harness.create_test_location("images").await?;
	let source = location.path().join("sample.png");
	image::RgbImage::from_pixel(96, 48, image::Rgb([42, 99, 160])).save(&source)?;
	location
		.index("Thumbnail fixtures", IndexMode::Content)
		.await?;

	let db = harness.library.db().conn();
	let (entry, content) = entities::entry::Entity::find()
		.filter(entities::entry::Column::Name.eq("sample"))
		.filter(entities::entry::Column::Extension.eq("png"))
		.find_also_related(entities::content_identity::Entity)
		.one(db)
		.await?
		.expect("indexed image");
	let entry_id = entry.uuid.expect("image entry UUID");
	let content_id = content
		.expect("image content identity")
		.uuid
		.expect("content UUID");
	let config =
		ThumbnailJobConfig::with_variants(vec![ThumbnailVariantConfig::new(32, "fixture@1x", 81)]);

	let manager = harness
		.library
		.core_context()
		.get_sidecar_manager()
		.await
		.unwrap();
	let kind = SidecarKind::Thumb;
	let variant = SidecarVariant::new("fixture@1x");
	let format = SidecarFormat::Webp;
	let path = manager
		.compute_path(&harness.library.id(), &content_id, &kind, &variant, &format)
		.await?;
	assert!(!path.absolute_path.exists());

	for expected in [1, 0] {
		let job = harness
			.library
			.jobs()
			.dispatch(ThumbnailJob::for_entries(vec![entry_id], config.clone()))
			.await?;
		let JobOutput::ThumbnailGeneration {
			generated_count,
			error_count,
			total_size_bytes,
			..
		} = tokio::time::timeout(Duration::from_secs(30), job.wait()).await??
		else {
			panic!("unexpected thumbnail job output");
		};
		assert_eq!(error_count, 0);
		assert_eq!(generated_count, expected);
		if expected == 1 {
			assert_eq!(
				total_size_bytes,
				tokio::fs::metadata(&path.absolute_path).await?.len()
			);
		}
		let image = image::open(&path.absolute_path)?;
		assert_eq!((image.width(), image.height()), (32, 16));
	}
	let record = entities::sidecar::Entity::find()
		.filter(entities::sidecar::Column::ContentUuid.eq(content_id))
		.filter(entities::sidecar::Column::Variant.eq(variant.as_str()))
		.one(db)
		.await?
		.expect("thumbnail sidecar row");
	assert_eq!(record.status, "ready");
	assert_eq!(record.format, "webp");
	assert_eq!(record.rel_path, path.relative_path.to_string_lossy());

	harness.shutdown().await?;
	Ok(())
}

/// An indexed file: its entry, the content UUID and its absolute path.
struct Indexed {
	entry: entities::entry::Model,
	content_uuid: Uuid,
	path: std::path::PathBuf,
}

async fn find_indexed(
	harness: &IndexingHarness,
	root: &std::path::Path,
	name: &str,
	extension: &str,
) -> anyhow::Result<Indexed> {
	let (entry, content) = entities::entry::Entity::find()
		.filter(entities::entry::Column::Name.eq(name))
		.filter(entities::entry::Column::Extension.eq(extension))
		.find_also_related(entities::content_identity::Entity)
		.one(harness.library.db().conn())
		.await?
		.expect("indexed file");
	Ok(Indexed {
		entry,
		content_uuid: content
			.expect("content identity")
			.uuid
			.expect("content UUID"),
		path: root.join(format!("{name}.{extension}")),
	})
}

async fn thumbnail_exists(
	harness: &IndexingHarness,
	content_uuid: &Uuid,
	variant: &str,
) -> anyhow::Result<bool> {
	let manager = harness
		.library
		.core_context()
		.get_sidecar_manager()
		.await
		.unwrap();
	manager
		.exists(
			&harness.library.id(),
			content_uuid,
			&SidecarKind::Thumb,
			&SidecarVariant::new(variant),
			&SidecarFormat::Webp,
		)
		.await
}

async fn regenerate(
	harness: &IndexingHarness,
	entry_uuid: Uuid,
	variants: Option<Vec<&str>>,
	force: bool,
) -> Result<(usize, Vec<String>), String> {
	RegenerateThumbnailAction::new(RegenerateThumbnailInput {
		entry_uuid,
		variants: variants.map(|names| names.into_iter().map(str::to_owned).collect()),
		force,
	})
	.execute(harness.library.clone(), harness.core.context.clone())
	.await
	.map(|output| (output.generated_count, output.variants))
	.map_err(|error| error.to_string())
}

#[tokio::test]
async fn regenerating_a_thumbnail_makes_only_the_requested_variants() -> anyhow::Result<()> {
	let harness = IndexingHarnessBuilder::new("thumbnail-regenerate")
		.build()
		.await?;
	let location = harness.create_test_location("media").await?;
	image::RgbImage::from_pixel(64, 48, image::Rgb([200, 30, 30]))
		.save(location.path().join("photo.png"))?;
	tokio::fs::write(location.path().join("notes.txt"), "not an image").await?;
	location
		.index("Regenerate fixtures", IndexMode::Content)
		.await?;
	let photo = find_indexed(&harness, location.path(), "photo", "png").await?;
	let notes = find_indexed(&harness, location.path(), "notes", "txt").await?;
	let photo_uuid = photo.entry.uuid.expect("photo entry UUID");

	// Unknown variant names are skipped; only the valid one is made.
	let (generated, variants) =
		regenerate(&harness, photo_uuid, Some(vec!["icon@1x", "bogus"]), false)
			.await
			.unwrap();
	assert_eq!(generated, 1);
	assert_eq!(variants, vec!["icon@1x".to_string()]);
	assert!(thumbnail_exists(&harness, &photo.content_uuid, "icon@1x").await?);
	assert!(!thumbnail_exists(&harness, &photo.content_uuid, "grid@1x").await?);

	// Without force an existing thumbnail is kept; with force it is made again.
	let (generated, _) = regenerate(&harness, photo_uuid, Some(vec!["icon@1x"]), false)
		.await
		.unwrap();
	assert_eq!(generated, 0);
	let (generated, _) = regenerate(&harness, photo_uuid, Some(vec!["icon@1x"]), true)
		.await
		.unwrap();
	assert_eq!(generated, 1);

	let error = regenerate(&harness, Uuid::new_v4(), None, false)
		.await
		.unwrap_err();
	assert!(error.contains("Entry not found"), "{error}");
	let error = regenerate(&harness, notes.entry.uuid.unwrap(), None, false)
		.await
		.unwrap_err();
	assert!(error.contains("does not support thumbnails"), "{error}");

	harness.shutdown().await?;
	Ok(())
}

#[tokio::test]
async fn inline_thumbnails_are_made_once_and_skip_other_files() -> anyhow::Result<()> {
	let harness = IndexingHarnessBuilder::new("thumbnail-inline")
		.build()
		.await?;
	let location = harness.create_test_location("media").await?;
	image::RgbImage::from_pixel(40, 30, image::Rgb([10, 200, 90]))
		.save(location.path().join("leaf.png"))?;
	tokio::fs::write(location.path().join("readme.txt"), "plain text").await?;
	location
		.index("Inline fixtures", IndexMode::Content)
		.await?;
	let leaf = find_indexed(&harness, location.path(), "leaf", "png").await?;
	let readme = find_indexed(&harness, location.path(), "readme", "txt").await?;
	let db = harness.library.db().conn();

	assert_eq!(
		generate_thumbnails_for_file(
			&harness.library,
			&readme.content_uuid,
			&readme.path,
			"text/plain"
		)
		.await?,
		0
	);

	// The default variants are made once.
	for expected in [3, 0] {
		let generated = generate_thumbnails_for_file(
			&harness.library,
			&leaf.content_uuid,
			&leaf.path,
			"image/png",
		)
		.await?;
		assert_eq!(generated, expected);
	}
	for variant in ["grid@1x", "grid@2x", "detail@1x"] {
		assert!(thumbnail_exists(&harness, &leaf.content_uuid, variant).await?);
	}
	let content = entities::content_identity::Entity::find()
		.filter(entities::content_identity::Column::Uuid.eq(leaf.content_uuid))
		.one(db)
		.await?
		.expect("content identity");
	// Image metadata comes from EXIF, which this generated PNG does not have, so no
	// metadata row is linked to the content.
	assert_eq!(content.image_media_data_id, None);

	harness.shutdown().await?;
	Ok(())
}

#[tokio::test]
async fn the_thumbnail_processor_filters_entries_and_reads_its_settings() -> anyhow::Result<()> {
	let harness = IndexingHarnessBuilder::new("thumbnail-processor")
		.build()
		.await?;
	let location = harness.create_test_location("media").await?;
	image::RgbImage::from_pixel(20, 20, image::Rgb([1, 2, 3]))
		.save(location.path().join("dot.png"))?;
	location
		.index("Processor fixtures", IndexMode::Content)
		.await?;
	let dot = find_indexed(&harness, location.path(), "dot", "png").await?;
	let db = harness.library.db().conn();

	let processor =
		ThumbnailProcessor::new(harness.library.clone()).with_settings(&serde_json::json!({
			"variants": ["grid@1x", "detail@2x", "icon@2x"],
			"quality": 50,
			"regenerate": true,
		}))?;
	assert_eq!(processor.name(), "thumbnail");
	assert_eq!(
		processor
			.variants
			.iter()
			.map(|v| (v.variant.as_str().to_string(), v.quality))
			.collect::<Vec<_>>(),
		vec![
			("grid@1x".to_string(), 50),
			("detail@2x".to_string(), 50),
			("icon@2x".to_string(), 50),
		]
	);
	// Settings without a known variant keep the variants already chosen.
	let processor = ThumbnailProcessor::new(harness.library.clone())
		.with_variants(vec![ThumbnailVariantConfig::new(24, "tiny@1x", 70)])
		.with_settings(&serde_json::json!({ "variants": ["unknown", 7] }))?;
	assert_eq!(processor.variants.len(), 1);
	assert_eq!(processor.variants[0].variant.as_str(), "tiny@1x");

	let image = ProcessorEntry {
		id: dot.entry.id,
		uuid: dot.entry.uuid,
		path: dot.path.clone(),
		kind: EntryKind::File,
		size: dot.entry.size as u64,
		content_id: dot.entry.content_id,
		mime_type: Some("image/png".to_string()),
	};
	assert!(processor.should_process(&image));
	for skipped in [
		ProcessorEntry {
			kind: EntryKind::Directory,
			..image.clone()
		},
		ProcessorEntry {
			content_id: None,
			..image.clone()
		},
		ProcessorEntry {
			mime_type: None,
			..image.clone()
		},
		ProcessorEntry {
			mime_type: Some("text/plain".to_string()),
			..image.clone()
		},
	] {
		assert!(!processor.should_process(&skipped));
	}

	let result = processor
		.process(
			db,
			&ProcessorEntry {
				content_id: None,
				..image.clone()
			},
		)
		.await?;
	assert!(!result.success);
	assert_eq!(result.error.as_deref(), Some("Entry has no content_id"));
	let result = processor
		.process(
			db,
			&ProcessorEntry {
				mime_type: Some("text/plain".to_string()),
				..image.clone()
			},
		)
		.await?;
	assert!(result.success);
	assert_eq!(result.artifacts_created, 0);
	assert!(processor
		.process(
			db,
			&ProcessorEntry {
				mime_type: None,
				..image.clone()
			},
		)
		.await
		.is_err());

	// The processor makes its own variant, not the defaults.
	let result = processor.process(db, &image).await?;
	assert!(result.success);
	assert_eq!(result.artifacts_created, 1);
	assert!(thumbnail_exists(&harness, &dot.content_uuid, "tiny@1x").await?);
	assert!(!thumbnail_exists(&harness, &dot.content_uuid, "grid@1x").await?);

	// The bulk action queues a thumbnail job for the library.
	let receipt = ThumbnailAction::new(ThumbnailInput {
		paths: vec![dot.path.clone()],
		size: 128,
		quality: 80,
	})
	.execute(harness.library.clone(), harness.core.context.clone())
	.await
	.map_err(|e| anyhow::anyhow!(e.to_string()))?;
	assert_eq!(receipt.job_name, "thumbnail_generation");
	if let Some(job) = harness.library.jobs().get_job(receipt.id).await {
		tokio::time::timeout(Duration::from_secs(30), job.wait()).await??;
	}

	harness.shutdown().await?;
	Ok(())
}

/// The first bytes of an MP4 file: enough for type detection, not for decoding.
const MP4_HEADER: &[u8] = b"\x00\x00\x00\x18ftypisom\x00\x00\x02\x00isomiso2\x00\x00\x00\x08mdat";

async fn generate_proxy(
	harness: &IndexingHarness,
	entry_uuid: Uuid,
	resolution: Option<&str>,
	force: bool,
) -> Result<(usize, Vec<String>), String> {
	GenerateProxyAction::new(GenerateProxyInput {
		entry_uuid,
		resolution: resolution.map(str::to_owned),
		force,
		use_hardware_accel: Some(false),
	})
	.execute(harness.library.clone(), harness.core.context.clone())
	.await
	.map(|output| (output.generated_count, output.variants))
	.map_err(|error| error.to_string())
}

#[tokio::test]
async fn proxy_requests_use_the_requested_resolution_and_skip_other_files() -> anyhow::Result<()> {
	let harness = IndexingHarnessBuilder::new("proxy-action").build().await?;
	let location = harness.create_test_location("videos").await?;
	tokio::fs::write(location.path().join("clip.mp4"), MP4_HEADER).await?;
	tokio::fs::write(location.path().join("notes.txt"), "not a video").await?;
	location.index("Proxy fixtures", IndexMode::Content).await?;
	let clip = find_indexed(&harness, location.path(), "clip", "mp4").await?;
	let notes = find_indexed(&harness, location.path(), "notes", "txt").await?;
	let clip_uuid = clip.entry.uuid.expect("clip entry UUID");
	let db = harness.library.db().conn();

	// The clip cannot be decoded, so nothing is written, but the request names
	// the variant it asked for.
	assert_eq!(
		generate_proxy(&harness, clip_uuid, Some("editing"), true).await,
		Ok((0, vec!["proxy_edit".to_string()]))
	);
	assert_eq!(
		generate_proxy(&harness, clip_uuid, None, false).await,
		Ok((0, vec!["proxy_scrub".to_string()]))
	);
	let error = generate_proxy(&harness, clip_uuid, Some("8k"), false)
		.await
		.unwrap_err();
	assert!(error.contains("Invalid settings"), "{error}");
	let error = generate_proxy(&harness, notes.entry.uuid.unwrap(), None, false)
		.await
		.unwrap_err();
	assert!(error.contains("does not support proxies"), "{error}");
	let error = generate_proxy(&harness, Uuid::new_v4(), None, false)
		.await
		.unwrap_err();
	assert!(error.contains("Entry not found"), "{error}");
	let folder = entities::entry::Entity::find()
		.filter(entities::entry::Column::Name.eq("videos"))
		.filter(entities::entry::Column::Kind.eq(1))
		.one(db)
		.await?
		.expect("location folder");
	let error = generate_proxy(&harness, folder.uuid.unwrap(), None, false)
		.await
		.unwrap_err();
	assert!(error.contains("no content identity"), "{error}");

	assert_eq!(
		generate_proxy_for_file(
			&harness.library,
			&clip.content_uuid,
			&clip.path,
			&ProxyVariants::all(),
			false,
			"ultrafast",
			true,
		)
		.await?,
		0
	);

	// The processor is off until it is enabled, and only takes videos it can size.
	let video = ProcessorEntry {
		id: clip.entry.id,
		uuid: clip.entry.uuid,
		path: clip.path.clone(),
		kind: EntryKind::File,
		size: clip.entry.size as u64,
		content_id: clip.entry.content_id,
		mime_type: Some("video/mp4".to_string()),
	};
	let disabled = ProxyProcessor::new(harness.library.clone());
	assert_eq!(disabled.name(), "proxy");
	assert!(!disabled.should_process(&video));
	let result = disabled.process(db, &video).await?;
	assert!(result.success);
	assert_eq!(result.artifacts_created, 0);

	let processor =
		ProxyProcessor::new(harness.library.clone()).with_settings(&serde_json::json!({
			"enabled": true,
			"max_file_size_gb": 1,
			"use_hardware_accel": false,
			"resolution": "quick",
		}))?;
	assert_eq!(processor.variant.variant.as_str(), "proxy_quick");
	assert!(processor.should_process(&video));
	assert!(processor.should_process(&ProcessorEntry {
		mime_type: Some("MKV".to_string()),
		..video.clone()
	}));
	for skipped in [
		ProcessorEntry {
			kind: EntryKind::Directory,
			..video.clone()
		},
		ProcessorEntry {
			content_id: None,
			..video.clone()
		},
		ProcessorEntry {
			size: 3 * 1024 * 1024 * 1024,
			..video.clone()
		},
		ProcessorEntry {
			mime_type: Some("audio/mpeg".to_string()),
			..video.clone()
		},
		ProcessorEntry {
			mime_type: None,
			..video.clone()
		},
	] {
		assert!(!processor.should_process(&skipped));
	}
	let result = processor
		.process(
			db,
			&ProcessorEntry {
				content_id: None,
				..video.clone()
			},
		)
		.await?;
	assert_eq!(result.error.as_deref(), Some("Entry has no content_id"));
	let small = ProxyProcessor::new(harness.library.clone())
		.with_enabled(true)
		.with_hardware_accel(false)
		.with_max_file_size_gb(0);
	assert!(small.should_process(&video));

	// The batch job visits every indexed video and finishes.
	let job = harness
		.library
		.jobs()
		.dispatch(ProxyJob::new(ProxyJobConfig {
			use_hardware_accel: false,
			..ProxyJobConfig::default()
		}))
		.await?;
	let JobOutput::Custom(output) =
		tokio::time::timeout(Duration::from_secs(60), job.wait()).await??
	else {
		panic!("unexpected proxy job output");
	};
	assert_eq!(output["type"], "proxy_generation");
	assert_eq!(
		output["total_processed"],
		output["success_count"].as_u64().unwrap() + output["error_count"].as_u64().unwrap()
	);
	let _ = ProxyJob::with_defaults();

	harness.shutdown().await?;
	Ok(())
}

/// A stand-in for the SHARP command line: `predict -i <image> -o <dir> [-c <model>]`
/// writes `<dir>/<stem>.ply`, and images named `broken*` fail.
#[cfg(unix)]
const FAKE_SHARP: &str = r#"#!/bin/sh
[ "$1" = "--help" ] && exit 0
input="$3"
output="$5"
name=$(basename "$input")
case "$name" in
	broken*) echo "model crashed" >&2; exit 3 ;;
	empty*) exit 0 ;;
esac
printf 'ply\nformat ascii 1.0\ncomment %s\nend_header\n' "$7" > "$output/${name%.*}.ply"
"#;

#[cfg(unix)]
#[tokio::test]
async fn gaussian_splats_are_made_once_by_the_sharp_command() -> anyhow::Result<()> {
	use std::os::unix::fs::PermissionsExt;
	use wing_core::{
		infra::job::types::JobId,
		ops::media::splat::{
			generate_splat_from_image, is_splat_supported, GaussianSplatJob,
			GaussianSplatJobConfig, GaussianSplatProcessor, GenerateSplatAction,
			GenerateSplatInput,
		},
	};

	let harness = IndexingHarnessBuilder::new("splat").build().await?;
	let location = harness.create_test_location("scenes").await?;
	image::RgbImage::from_pixel(16, 16, image::Rgb([90, 90, 200]))
		.save(location.path().join("room.png"))?;
	image::RgbImage::from_pixel(16, 16, image::Rgb([200, 90, 90]))
		.save(location.path().join("broken.png"))?;
	location.index("Splat fixtures", IndexMode::Content).await?;
	let room = find_indexed(&harness, location.path(), "room", "png").await?;
	let broken = find_indexed(&harness, location.path(), "broken", "png").await?;
	let db = harness.library.db().conn();

	// Only this test spawns `sharp`; the fake one goes first on the search path.
	let bin = tempfile::tempdir()?;
	let sharp = bin.path().join("sharp");
	std::fs::write(&sharp, FAKE_SHARP)?;
	std::fs::set_permissions(&sharp, std::fs::Permissions::from_mode(0o755))?;
	let path = std::env::var_os("PATH").unwrap_or_default();
	let mut dirs = vec![bin.path().to_path_buf()];
	dirs.extend(std::env::split_paths(&path));
	std::env::set_var("PATH", std::env::join_paths(dirs)?);

	assert!(is_splat_supported("image/png"));
	assert!(!is_splat_supported("image/gif"));
	let out = tempfile::tempdir()?;
	let ply = generate_splat_from_image(
		&room.path,
		out.path(),
		Some(std::path::Path::new("/models/sharp.pt")),
	)
	.await?;
	assert_eq!(ply, out.path().join("room.ply"));
	assert!(std::fs::read_to_string(&ply)?.contains("/models/sharp.pt"));
	let error = generate_splat_from_image(&broken.path, out.path(), None)
		.await
		.unwrap_err();
	assert!(error.to_string().contains("model crashed"), "{error}");
	let empty = location.path().join("empty.png");
	std::fs::copy(&room.path, &empty)?;
	let error = generate_splat_from_image(&empty, out.path(), None)
		.await
		.unwrap_err();
	assert!(error.to_string().contains("did not generate"), "{error}");

	let processor = GaussianSplatProcessor::new(harness.library.clone())
		.with_settings(&serde_json::json!({ "model_path": "/models/sharp.pt" }))?;
	assert_eq!(processor.name(), "gaussian_splat");
	let image = ProcessorEntry {
		id: room.entry.id,
		uuid: room.entry.uuid,
		path: room.path.clone(),
		kind: EntryKind::File,
		size: room.entry.size as u64,
		content_id: room.entry.content_id,
		mime_type: Some("image/png".to_string()),
	};
	assert!(processor.should_process(&image));
	for skipped in [
		ProcessorEntry {
			kind: EntryKind::Directory,
			..image.clone()
		},
		ProcessorEntry {
			content_id: None,
			..image.clone()
		},
		ProcessorEntry {
			mime_type: Some("video/mp4".to_string()),
			..image.clone()
		},
	] {
		assert!(!processor.should_process(&skipped));
	}
	let result = processor
		.process(
			db,
			&ProcessorEntry {
				content_id: None,
				..image.clone()
			},
		)
		.await?;
	assert_eq!(result.error.as_deref(), Some("Entry has no content_id"));

	// A failed run leaves no scratch folder behind.
	let failed = ProcessorEntry {
		id: broken.entry.id,
		uuid: broken.entry.uuid,
		path: broken.path.clone(),
		content_id: broken.entry.content_id,
		..image.clone()
	};
	assert!(processor.process(db, &failed).await.is_err());
	let scratch = harness.library.path().join("sidecars/.generating");
	assert_eq!(files_below(&[&scratch]), [] as [std::path::PathBuf; 0]);

	// The action queues a job for one image; the splat is stored as a sidecar.
	let output = GenerateSplatAction::new(GenerateSplatInput {
		entry_uuid: room.entry.uuid.unwrap(),
		model_path: None,
	})
	.execute(harness.library.clone(), harness.core.context.clone())
	.await
	.map_err(|e| anyhow::anyhow!(e.to_string()))?;
	if let Some(job) = harness
		.library
		.jobs()
		.get_job(JobId(output.job_id.parse()?))
		.await
	{
		let JobOutput::GaussianSplat {
			total_processed,
			success_count,
			error_count,
		} = tokio::time::timeout(Duration::from_secs(30), job.wait()).await??
		else {
			panic!("unexpected splat job output");
		};
		assert_eq!((total_processed, success_count, error_count), (1, 1, 0));
	}
	let manager = harness
		.library
		.core_context()
		.get_sidecar_manager()
		.await
		.unwrap();
	assert!(
		manager
			.exists(
				&harness.library.id(),
				&room.content_uuid,
				&SidecarKind::GaussianSplat,
				&SidecarVariant::new("ply"),
				&SidecarFormat::Ply,
			)
			.await?
	);
	// An existing splat is kept.
	let result = processor.process(db, &image).await?;
	assert!(result.success);
	assert_eq!(result.artifacts_created, 0);

	// The batch job visits every supported image; the broken one fails.
	let job = harness
		.library
		.jobs()
		.dispatch(GaussianSplatJob::new(GaussianSplatJobConfig::default()))
		.await?;
	let JobOutput::GaussianSplat {
		total_processed,
		success_count,
		error_count,
	} = tokio::time::timeout(Duration::from_secs(30), job.wait()).await??
	else {
		panic!("unexpected splat job output");
	};
	assert_eq!(total_processed, 2);
	assert_eq!((success_count, error_count), (1, 1));
	let _ = GaussianSplatJob::from_location(Uuid::new_v4());

	std::env::set_var("PATH", path);
	harness.shutdown().await?;
	Ok(())
}
