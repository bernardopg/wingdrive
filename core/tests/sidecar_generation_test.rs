//! How sidecars are made: equal requests share one run, readers only see whole files, and
//! a new recipe replaces the old file. `sidecar_kill_test` covers a killed daemon.
#![cfg(target_os = "linux")]

mod helpers;

use std::{
	ffi::OsString,
	path::PathBuf,
	sync::Arc,
	time::{Duration, Instant},
};

use anyhow::Result;
use helpers::{
	media_tools::{eventually, files_below, is_whole, partial_files, MediaTools, MP4_HEADER},
	IndexingHarness, IndexingHarnessBuilder,
};
use sea_orm::{ActiveModelTrait, ColumnTrait, EntityTrait, ModelTrait, QueryFilter, Set};
use serde_json::json;
use uuid::Uuid;
use wing_core::{
	infra::{
		action::LibraryAction,
		daemon::rpc::RpcServer,
		db::entities::{self, sidecar, sidecar_availability},
		job::{output::JobOutput, types::JobStatus},
	},
	location::IndexMode,
	ops::{
		media::{
			proxy::{
				action::{GenerateProxyAction, GenerateProxyInput},
				generate_proxy_for_file, ProxyJob, ProxyJobConfig, ProxyVariants,
			},
			splat::{GaussianSplatJob, GaussianSplatJobConfig},
			thumbnail::{
				ThumbnailJob, ThumbnailJobConfig, ThumbnailVariantConfig, ThumbnailVariants,
			},
		},
		sidecar::{SidecarFormat, SidecarKind, SidecarStatus, SidecarVariant},
	},
	service::sidecar_manager::{SidecarManager, SidecarResult},
};

/// A sidecar request: kind, variant and format.
type Request = (SidecarKind, &'static str, SidecarFormat);

const PROXY: Request = (SidecarKind::Proxy, "proxy_scrub", SidecarFormat::Mp4);
const SPLAT: Request = (SidecarKind::GaussianSplat, "ply", SidecarFormat::Ply);
const GRID: Request = (SidecarKind::Thumb, "grid@1x", SidecarFormat::Webp);

/// Tests that change the search path, or start a Core, run one at a time.
static ONE_AT_A_TIME: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

struct Fixture {
	harness: IndexingHarness,
	manager: Arc<SidecarManager>,
	tools: MediaTools,
	/// Content of each indexed file, by name.
	photo: Uuid,
	clip: Uuid,
	notes: Uuid,
	search_path: OsString,
	_turn: tokio::sync::MutexGuard<'static, ()>,
}

impl Fixture {
	async fn new(name: &str) -> Result<Self> {
		let turn = ONE_AT_A_TIME.lock().await;
		let tools = MediaTools::new()?;
		let search_path = std::env::var_os("PATH").unwrap_or_default();
		std::env::set_var("PATH", tools.search_path());

		let harness = IndexingHarnessBuilder::new(name)
			.disable_watcher()
			.build()
			.await?;
		let location = harness.create_test_location("media").await?;
		image::RgbImage::from_pixel(64, 48, image::Rgb([42, 99, 160]))
			.save(location.path().join("photo.png"))?;
		std::fs::write(location.path().join("clip.mp4"), MP4_HEADER)?;
		std::fs::write(location.path().join("notes.txt"), "plain text")?;
		location.index("Media", IndexMode::Content).await?;
		let content = async |name: &str| -> Result<Uuid> {
			let (_, content) = entities::entry::Entity::find()
				.filter(entities::entry::Column::Name.eq(name))
				.find_also_related(entities::content_identity::Entity)
				.one(harness.library.db().conn())
				.await?
				.expect("an indexed file");
			Ok(content.unwrap().uuid.unwrap())
		};
		let (photo, clip, notes) = (
			content("photo").await?,
			content("clip").await?,
			content("notes").await?,
		);
		let manager = harness
			.library
			.core_context()
			.get_sidecar_manager()
			.await
			.unwrap();
		Ok(Self {
			harness,
			manager,
			tools,
			photo,
			clip,
			notes,
			search_path,
			_turn: turn,
		})
	}

	async fn ask(&self, content: Uuid, (kind, variant, format): &Request) -> SidecarResult {
		self.manager
			.get_or_enqueue(
				&self.harness.library,
				&content,
				kind,
				&SidecarVariant::new(*variant),
				format,
			)
			.await
			.unwrap()
	}

	/// Waits for the file and for its record, which comes a moment later.
	async fn wait_until_ready(&self, content: Uuid, request: &Request) {
		eventually("the sidecar is ready", async || {
			matches!(self.ask(content, request).await, SidecarResult::Ready(_))
				&& self.status(content, request).await.as_deref() == Some("ready")
		})
		.await;
	}

	async fn file(&self, content: Uuid, (kind, variant, format): &Request) -> PathBuf {
		self.manager
			.compute_path(
				&self.harness.library.id(),
				&content,
				kind,
				&SidecarVariant::new(*variant),
				format,
			)
			.await
			.unwrap()
			.absolute_path
	}

	async fn row(&self, content: Uuid, (kind, variant, _): &Request) -> Option<sidecar::Model> {
		sidecar::Entity::find()
			.filter(sidecar::Column::ContentUuid.eq(content))
			.filter(sidecar::Column::Kind.eq(kind.as_str()))
			.filter(sidecar::Column::Variant.eq(*variant))
			.one(self.harness.library.db().conn())
			.await
			.unwrap()
	}

	async fn status(&self, content: Uuid, request: &Request) -> Option<String> {
		self.row(content, request).await.map(|row| row.status)
	}

	async fn availability(
		&self,
		content: Uuid,
		(kind, variant, _): &Request,
	) -> sidecar_availability::Model {
		sidecar_availability::Entity::find()
			.filter(sidecar_availability::Column::ContentUuid.eq(content))
			.filter(sidecar_availability::Column::Kind.eq(kind.as_str()))
			.filter(sidecar_availability::Column::Variant.eq(*variant))
			.one(self.harness.library.db().conn())
			.await
			.unwrap()
			.expect("an availability row")
	}

	/// Pretends that another build made this device's copy.
	async fn set_recipe(&self, content: Uuid, request: &Request, recipe: Option<&str>) {
		let mut row: sidecar_availability::ActiveModel =
			self.availability(content, request).await.into();
		row.recipe = Set(recipe.map(str::to_owned));
		row.update(self.harness.library.db().conn()).await.unwrap();
	}

	/// Indexes more videos, each with a content of its own.
	async fn add_videos(&self, names: &[&str]) -> Result<()> {
		let more = self.harness.create_test_location("more").await?;
		for name in names {
			let bytes = [MP4_HEADER, name.as_bytes()].concat();
			std::fs::write(more.path().join(format!("{name}.mp4")), bytes)?;
		}
		more.index("More", IndexMode::Content).await?;
		Ok(())
	}

	/// Runs a proxy job to its end, and returns its report and its log.
	async fn make_proxies(&self, config: ProxyJobConfig) -> Result<((u64, u64, u64), String)> {
		let library = &self.harness.library;
		let job = library.jobs().dispatch(ProxyJob::new(config)).await?;
		let log = library.job_logs_dir().join(format!("{}.log", job.id()));
		let counts = proxy_counts(output(job).await?);
		Ok((counts, std::fs::read_to_string(log)?))
	}

	/// How many proxies are complete.
	fn whole_proxies(&self) -> usize {
		let files = files_below(&[&self.sidecars().join("content")]);
		files.iter().filter(|path| is_whole(path)).count()
	}

	/// How many jobs of a type were ever started.
	async fn jobs(&self, name: &str) -> usize {
		let jobs = self.harness.library.jobs().list_jobs(None).await.unwrap();
		jobs.iter().filter(|job| job.name == name).count()
	}

	fn sidecars(&self) -> PathBuf {
		self.harness.library.path().join("sidecars")
	}

	/// Files in `sidecars` that are not at the path of a sidecar.
	fn scratch(&self) -> Vec<PathBuf> {
		let sidecars = self.sidecars();
		files_below(&[&sidecars])
			.into_iter()
			.filter(|path| !path.starts_with(sidecars.join("content")))
			.collect()
	}

	async fn finish(self) -> Result<()> {
		std::env::set_var("PATH", &self.search_path);
		self.harness.shutdown().await
	}
}

/// Reads the report of a proxy job: made, failed, and left out for want of a readable copy.
fn proxy_counts(output: JobOutput) -> (u64, u64, u64) {
	let JobOutput::Custom(report) = output else {
		panic!("unexpected output {output:?}");
	};
	let count = |name: &str| report[name].as_u64().unwrap();
	(
		count("success_count"),
		count("error_count"),
		count("missing_count"),
	)
}

async fn output(handle: wing_core::infra::job::handle::JobHandle) -> Result<JobOutput> {
	Ok(tokio::time::timeout(Duration::from_secs(60), handle.wait()).await??)
}

#[tokio::test]
async fn equal_requests_share_one_run_and_the_record_comes_last() -> Result<()> {
	let f = Fixture::new("sidecar_requests").await?;
	let library = &f.harness.library;
	for (content, request, program, job) in [
		(f.clip, PROXY, "ffmpeg", "proxy_generation"),
		(f.photo, SPLAT, "sharp", "gaussian_splat"),
	] {
		let path = f.file(content, &request).await;
		f.tools.hold(true);
		let (first, second) = tokio::join!(f.ask(content, &request), f.ask(content, &request));
		assert!(matches!(first, SidecarResult::Pending));
		assert!(matches!(second, SidecarResult::Pending));
		eventually("half of the file is written", async || {
			partial_files(&[&f.sidecars()]).len() == 1
		})
		.await;

		// Nobody can take the half for the sidecar.
		assert!(!path.exists());
		assert_eq!(
			f.status(content, &request).await.as_deref(),
			Some("pending")
		);
		let variant = SidecarVariant::new(request.1);
		let presence = f
			.manager
			.get_presence(
				library,
				&[content],
				&request.0,
				std::slice::from_ref(&variant),
			)
			.await?;
		let presence = &presence[&content][request.1];
		assert!(!presence.local);
		assert_eq!(presence.status, SidecarStatus::Pending);

		// Another request and a job for the whole library wait for the same run.
		assert!(matches!(
			f.ask(content, &request).await,
			SidecarResult::Pending
		));
		assert_eq!(f.jobs(job).await, 1, "{job}");
		let batch = match request.0 {
			SidecarKind::Proxy => library.jobs().dispatch(ProxyJob::with_defaults()).await?,
			_ => {
				let config = GaussianSplatJobConfig::default();
				library
					.jobs()
					.dispatch(GaussianSplatJob::new(config))
					.await?
			}
		};
		f.tools.hold(false);
		f.wait_until_ready(content, &request).await;
		output(batch).await?;

		assert_eq!(f.tools.runs(program), 1, "{program}");
		assert!(is_whole(&path));
		assert_eq!(f.status(content, &request).await.as_deref(), Some("ready"));
		let copy = f.availability(content, &request).await;
		assert!(copy.has);
		assert_eq!(copy.size, Some(std::fs::metadata(&path)?.len() as i64));
		assert!(copy.recipe.unwrap().ends_with("@1"));
		assert_eq!(f.scratch(), [] as [PathBuf; 0]);
	}
	f.finish().await
}

#[tokio::test]
async fn a_request_that_no_job_can_satisfy_is_refused_without_a_job() -> Result<()> {
	let f = Fixture::new("sidecar_unsupported").await?;
	let before = f.harness.library.jobs().list_jobs(None).await?.len();
	let transcript = (SidecarKind::Transcript, "srt", SidecarFormat::Text);
	let mut refused = vec![
		// The type of the content.
		(f.notes, GRID),
		(f.notes, PROXY),
		(f.notes, SPLAT),
		(f.notes, transcript.clone()),
		(f.photo, PROXY),
		(f.photo, transcript.clone()),
		(f.clip, SPLAT),
		// A variant or a format that its job does not make.
		(f.photo, (SidecarKind::Thumb, "poster", SidecarFormat::Webp)),
		(f.photo, (SidecarKind::Thumb, "grid@1x", SidecarFormat::Mp4)),
		(f.clip, (SidecarKind::Proxy, "proxy_8k", SidecarFormat::Mp4)),
		(
			f.photo,
			(SidecarKind::GaussianSplat, "small", SidecarFormat::Ply),
		),
		// Kinds without a generator.
		(f.photo, (SidecarKind::Ocr, "default", SidecarFormat::Json)),
		(
			f.photo,
			(
				SidecarKind::Embeddings,
				"all-MiniLM-L6-v2",
				SidecarFormat::MessagePack,
			),
		),
		(
			f.photo,
			(
				SidecarKind::Thumbstrip,
				"thumbstrip_preview",
				SidecarFormat::Webp,
			),
		),
	];
	if cfg!(not(feature = "speech-to-text")) {
		refused.push((f.clip, transcript));
	}
	for (content, request) in &refused {
		for _ in 0..2 {
			assert!(
				matches!(f.ask(*content, request).await, SidecarResult::Unsupported),
				"{request:?}"
			);
		}
		// Nothing will ever complete a row, so none is left waiting.
		assert_eq!(f.row(*content, request).await, None, "{request:?}");
	}
	let after = f.harness.library.jobs().list_jobs(None).await?.len();
	assert_eq!(after, before);
	f.finish().await
}

#[tokio::test]
async fn a_failed_generation_leaves_nothing_and_can_be_asked_for_again() -> Result<()> {
	let f = Fixture::new("sidecar_failure").await?;
	for (content, request, program) in [(f.clip, PROXY, "ffmpeg"), (f.photo, SPLAT, "sharp")] {
		f.tools.fail(true);
		assert!(matches!(
			f.ask(content, &request).await,
			SidecarResult::Pending
		));
		eventually("the failure is recorded", async || {
			f.status(content, &request).await.as_deref() == Some("failed")
		})
		.await;
		assert!(!f.file(content, &request).await.exists());
		assert_eq!(f.scratch(), [] as [PathBuf; 0]);

		f.tools.fail(false);
		f.wait_until_ready(content, &request).await;
		assert_eq!(f.tools.runs(program), 2, "{program}");
		assert_eq!(f.status(content, &request).await.as_deref(), Some("ready"));
	}

	// A picture that cannot be decoded fails the same way, for every variant of its job.
	let location = f.harness.temp_path().join("media/photo.png");
	std::fs::write(&location, "not a picture")?;
	let last = (SidecarKind::Thumb, "detail@1x", SidecarFormat::Webp);
	assert!(matches!(
		f.ask(f.photo, &last).await,
		SidecarResult::Pending
	));
	eventually("the failure is recorded", async || {
		f.status(f.photo, &last).await.as_deref() == Some("failed")
	})
	.await;
	f.finish().await
}

/// Whoever reads that a sidecar failed finds nothing left of it. The many files make the time
/// between the two long enough to look.
#[tokio::test(flavor = "multi_thread")]
async fn the_files_of_a_failed_sidecar_go_before_its_status_changes() -> Result<()> {
	let f = Fixture::new("sidecar_failure_order").await?;
	f.tools.fail(true);
	f.ask(f.photo, &SPLAT).await;
	let failed = async || f.status(f.photo, &SPLAT).await.as_deref() == Some("failed");
	eventually("the failure is recorded", failed).await;

	let mut row: sidecar::ActiveModel = f.row(f.photo, &SPLAT).await.unwrap().into();
	row.status = Set("pending".to_string());
	row.update(f.harness.library.db().conn()).await?;
	let (kind, variant, format) = SPLAT;
	let library = f.harness.library.clone();
	let draft = f
		.manager
		.begin(
			&library,
			&f.photo,
			&kind,
			&SidecarVariant::new(variant),
			&format,
			false,
		)
		.await?
		.expect("nothing made it yet");
	for file in 0..10_000 {
		std::fs::write(draft.folder().join(format!("{file}")), "")?;
	}
	let manager = f.manager.clone();
	let abandoned = tokio::spawn(async move { manager.abandon(&library, draft).await });
	eventually("the failure is recorded", failed).await;
	assert_eq!(f.scratch().len(), 0);
	abandoned.await?;
	f.finish().await
}

#[tokio::test]
async fn a_new_recipe_replaces_the_old_file_and_nothing_else() -> Result<()> {
	let f = Fixture::new("sidecar_recipe").await?;
	f.wait_until_ready(f.photo, &SPLAT).await;
	let path = f.file(f.photo, &SPLAT).await;
	let row = f.row(f.photo, &SPLAT).await.unwrap().uuid;

	// Files from before recipes were recorded are not made again: that costs the user's CPU.
	f.set_recipe(f.photo, &SPLAT, None).await;
	assert!(matches!(
		f.ask(f.photo, &SPLAT).await,
		SidecarResult::Ready(_)
	));
	assert_eq!(f.tools.runs("sharp"), 1);

	// The old file stays readable until the new one takes its place.
	f.set_recipe(f.photo, &SPLAT, Some("sharp-ply@0")).await;
	std::fs::write(&path, "made by version 0")?;
	f.tools.hold(true);
	for _ in 0..2 {
		assert!(matches!(
			f.ask(f.photo, &SPLAT).await,
			SidecarResult::Pending
		));
	}
	eventually("half of the new file is written", async || {
		partial_files(&[&f.sidecars()]).len() == 1
	})
	.await;
	assert_eq!(std::fs::read_to_string(&path)?, "made by version 0");
	f.tools.hold(false);
	f.wait_until_ready(f.photo, &SPLAT).await;
	assert!(is_whole(&path));
	assert_eq!(f.tools.runs("sharp"), 2);
	assert_eq!(f.row(f.photo, &SPLAT).await.unwrap().uuid, row);
	let recipe = f.availability(f.photo, &SPLAT).await.recipe;
	assert_eq!(recipe.as_deref(), Some("sharp-ply@1"));

	// A job for many files replaces only the outdated ones.
	f.wait_until_ready(f.photo, &GRID).await;
	let sharper = (SidecarKind::Thumb, "grid@2x", SidecarFormat::Webp);
	f.wait_until_ready(f.photo, &sharper).await;
	f.set_recipe(f.photo, &GRID, Some("webp-thumbnail@0")).await;
	for request in [&GRID, &sharper] {
		std::fs::write(f.file(f.photo, request).await, "old")?;
	}
	let config = ThumbnailJobConfig::with_variants(vec![
		ThumbnailVariants::grid_1x(),
		ThumbnailVariants::grid_2x(),
	]);
	for expected in [1, 0] {
		let job = ThumbnailJob::new(config.clone());
		let JobOutput::ThumbnailGeneration {
			generated_count, ..
		} = output(f.harness.library.jobs().dispatch(job).await?).await?
		else {
			panic!("unexpected output");
		};
		assert_eq!(generated_count, expected);
	}
	image::open(f.file(f.photo, &GRID).await)?;
	assert_eq!(std::fs::read(f.file(f.photo, &sharper).await)?, b"old");

	// No request can make this variant again, so its old file is still the answer.
	let own = ThumbnailVariantConfig::new(32, "own@1x", 80);
	let job = ThumbnailJob::new(ThumbnailJobConfig::with_variants(vec![own]));
	output(f.harness.library.jobs().dispatch(job).await?).await?;
	let own = (SidecarKind::Thumb, "own@1x", SidecarFormat::Webp);
	f.set_recipe(f.photo, &own, Some("webp-thumbnail@0")).await;
	assert!(matches!(
		f.ask(f.photo, &own).await,
		SidecarResult::Ready(_)
	));
	f.finish().await
}

#[tokio::test]
async fn one_claim_covers_everyone_who_wants_the_same_file() -> Result<()> {
	let f = Fixture::new("sidecar_claim").await?;
	let library = &f.harness.library;
	let variant = SidecarVariant::new("ply");
	let begin = async |regenerate| {
		f.manager
			.begin(library, &f.photo, &SPLAT.0, &variant, &SPLAT.2, regenerate)
			.await
			.unwrap()
	};
	let path = f.file(f.photo, &SPLAT).await;

	// What an earlier run left goes away. What this run is writing stays, although the
	// library is initialized more than once while the app starts.
	let stale = f.sidecars().join(".generating/earlier-run/draft/ply.ply");
	std::fs::create_dir_all(stale.parent().unwrap())?;
	std::fs::write(&stale, "half")?;
	let draft = begin(false).await.expect("nothing made it yet");
	std::fs::write(draft.path(), "first")?;
	f.manager.init_library(library).await?;
	assert!(!f.sidecars().join(".generating/earlier-run").exists());
	assert!(draft.path().exists());

	// A copy of a source that is not on a local disk goes to the same place.
	let copy = f.manager.scratch_file(&library.id(), Some("png")).await?;
	assert_eq!(copy.path().parent(), draft.folder().parent());
	// The image decoder goes by the extension.
	assert_eq!(copy.path().extension(), Some("png".as_ref()));
	drop(copy);
	assert_eq!(f.scratch(), [draft.path()]);

	// Whoever asks meanwhile waits and gets the result, also when it wanted a new file.
	assert!(matches!(
		f.ask(f.photo, &SPLAT).await,
		SidecarResult::Pending
	));
	assert_eq!(f.jobs("gaussian_splat").await, 0);
	let publish = async {
		tokio::time::sleep(Duration::from_millis(200)).await;
		f.manager.publish(library, draft).await
	};
	let (kept, forced, size) = tokio::join!(begin(false), begin(true), publish);
	assert!(kept.is_none() && forced.is_none());
	assert_eq!(size?, 5);
	assert_eq!(std::fs::read(&path)?, b"first");

	// A later forced request makes it again. Without a result the old file stays.
	drop(begin(true).await.expect("a forced request"));
	assert_eq!(std::fs::read(&path)?, b"first");
	assert_eq!(f.status(f.photo, &SPLAT).await.as_deref(), Some("ready"));
	assert!(begin(false).await.is_none());

	// The app can stop after the move and before the record. The file is whole, so the
	// next request records it instead of making it again.
	let row = f.row(f.photo, &SPLAT).await.unwrap();
	row.delete(library.db().conn()).await?;
	assert!(matches!(
		f.ask(f.photo, &SPLAT).await,
		SidecarResult::Ready(_)
	));
	assert_eq!(f.status(f.photo, &SPLAT).await.as_deref(), Some("ready"));
	assert_eq!(f.tools.runs("sharp"), 0);

	// A kind without a recipe has no generator, so nobody can claim it.
	let ocr = f
		.manager
		.begin(
			library,
			&f.photo,
			&SidecarKind::Ocr,
			&SidecarVariant::new("default"),
			&SidecarFormat::Json,
			false,
		)
		.await;
	assert!(ocr.is_err());
	f.finish().await
}

/// VSS-007: one file that was gone failed the whole job.
#[tokio::test]
async fn a_resumed_job_leaves_out_files_that_are_gone_and_finishes_the_others() -> Result<()> {
	let f = Fixture::new("sidecar_gone").await?;
	let library = &f.harness.library;
	let db = library.db().conn();
	f.add_videos(&["b", "c", "d"]).await?;

	let jobs = library.jobs();
	f.tools.hold(true);
	let handle = jobs.dispatch(ProxyJob::with_defaults()).await?;
	eventually("half of the file is written", async || {
		partial_files(&[&f.sidecars()]).len() == 1
	})
	.await;
	let released = async {
		eventually("the job heard of the pause", async || {
			handle.status() == JobStatus::Paused
		})
		.await;
		f.tools.hold(false);
	};
	let (paused, ()) = tokio::join!(jobs.pause_job(handle.id()), released);
	paused?;
	assert_eq!(f.tools.runs("ffmpeg"), 1);

	// Of the three that are left, one loses its row, one its bytes, and one stays.
	let mut left = Vec::new();
	for video in entities::entry::Entity::find()
		.filter(entities::entry::Column::Extension.eq("mp4"))
		.find_also_related(entities::content_identity::Entity)
		.all(db)
		.await?
	{
		let (entry, content) = (video.0, video.1.unwrap().uuid.unwrap());
		if !f.file(content, &PROXY).await.exists() {
			left.push((entry, content));
		}
	}
	assert_eq!(left.len(), 3);
	wing_core::ops::indexing::DatabaseStorage::delete_entries_by_id(&[left[0].0.id], db).await?;
	let folder = if left[1].0.name == "clip" {
		"media"
	} else {
		"more"
	};
	let path = f.harness.temp_path().join(folder);
	std::fs::remove_file(path.join(format!("{}.mp4", left[1].0.name)))?;

	jobs.resume_job(handle.id()).await?;
	assert_eq!(proxy_counts(output(handle).await?), (2, 0, 2));
	assert!(is_whole(&f.file(left[2].1, &PROXY).await));
	assert_eq!(f.tools.runs("ffmpeg"), 2);

	// A request for a file that is gone says so in its report too.
	let gone = ProxyJob::for_entries(vec![left[0].0.uuid.unwrap()], ProxyJobConfig::default());
	assert_eq!(
		proxy_counts(output(jobs.dispatch(gone).await?).await?),
		(0, 0, 1)
	);
	let gone = GaussianSplatJob::new(GaussianSplatJobConfig {
		entry_uuid: Some(Uuid::new_v4()),
		..Default::default()
	});
	assert!(matches!(
		output(jobs.dispatch(gone).await?).await?,
		JobOutput::GaussianSplat {
			success_count: 0,
			error_count: 0,
			missing_count: 1,
			..
		}
	));
	f.finish().await
}

/// VSS-007: the source was the first file with the content, wherever it was.
#[tokio::test]
async fn the_source_is_a_copy_that_this_device_can_read() -> Result<()> {
	let f = Fixture::new("sidecar_source").await?;
	let library = &f.harness.library;
	let db = library.db().conn();
	let media = f.harness.temp_path().join("media");
	let more = f.harness.create_test_location("more").await?;
	std::fs::copy(media.join("photo.png"), more.path().join("again.png"))?;
	more.index("More", IndexMode::Content).await?;
	let entry = async |name: &str| {
		entities::entry::Entity::find()
			.filter(entities::entry::Column::Name.eq(name))
			.one(db)
			.await
			.unwrap()
			.expect("an indexed file")
	};
	let (first, again) = (entry("photo").await, entry("again").await);
	assert_eq!(first.content_id, again.content_id);

	// The first one is gone, as on a disk that was unplugged.
	std::fs::rename(media.join("photo.png"), media.join("elsewhere"))?;
	assert!(matches!(
		f.ask(f.photo, &GRID).await,
		SidecarResult::Pending
	));
	f.wait_until_ready(f.photo, &GRID).await;

	// The other one belongs to another device, whose paths can look like the ones here.
	let theirs = Uuid::new_v4();
	let volume = entities::volume::Entity::find_by_id(again.volume_id.unwrap())
		.one(db)
		.await?
		.unwrap();
	let device = entities::device::Entity::find().one(db).await?.unwrap();
	let mut device: entities::device::ActiveModel = device.into();
	device.id = sea_orm::ActiveValue::NotSet;
	device.uuid = Set(theirs);
	device.slug = Set("theirs".into());
	device.insert(db).await?;
	let mut volume: entities::volume::ActiveModel = volume.into();
	volume.id = sea_orm::ActiveValue::NotSet;
	volume.uuid = Set(Uuid::new_v4());
	volume.fingerprint = Set("theirs".into());
	volume.device_id = Set(theirs);
	let volume = volume.insert(db).await?;
	let mut row: entities::entry::ActiveModel = again.clone().into();
	row.volume_id = Set(Some(volume.id));
	row.update(db).await?;

	// Without a readable copy no job starts, and a job for everything says how many it left out.
	assert!(matches!(
		f.ask(f.photo, &SPLAT).await,
		SidecarResult::Pending
	));
	assert_eq!(f.jobs("gaussian_splat").await, 0);
	let all = GaussianSplatJob::new(GaussianSplatJobConfig::default());
	assert!(matches!(
		output(library.jobs().dispatch(all).await?).await?,
		JobOutput::GaussianSplat {
			success_count: 0,
			error_count: 0,
			missing_count: 2,
			..
		}
	));
	assert_eq!(f.tools.runs("sharp"), 0);
	let error = GenerateProxyAction::new(GenerateProxyInput {
		entry_uuid: entry("clip").await.uuid.unwrap(),
		resolution: None,
		force: false,
		use_hardware_accel: Some(false),
	});
	std::fs::remove_file(media.join("clip.mp4"))?;
	let error = error
		.execute(library.clone(), f.harness.core.context.clone())
		.await
		.unwrap_err();
	assert!(error.to_string().contains("can read no copy"), "{error}");

	// With the disk back, the next request makes it.
	std::fs::rename(media.join("elsewhere"), media.join("photo.png"))?;
	assert!(matches!(
		f.ask(f.photo, &SPLAT).await,
		SidecarResult::Pending
	));
	f.wait_until_ready(f.photo, &SPLAT).await;
	f.finish().await
}

/// VSS-007: the policy of a location could ask for proxies again and nothing listened, and no
/// job existed for the button that the interface shows.
#[tokio::test]
async fn a_location_makes_its_proxies_and_makes_them_again_when_told_to() -> Result<()> {
	let f = Fixture::new("sidecar_policy").await?;
	let library = &f.harness.library;
	let location = entities::location::Entity::find()
		.one(library.db().conn())
		.await?
		.unwrap()
		.uuid;
	let call = async |method: &str, input: serde_json::Value| {
		RpcServer::execute_json_operation(method, Some(library.id()), input, &f.harness.core).await
	};
	let run = async || -> Result<(u64, u64, u64)> {
		let input = json!({ "location_id": location, "job_type": "proxy" });
		let started = call("action:locations.triggerJob.input", input)
			.await
			.map_err(|e| anyhow::anyhow!(e))?;
		let id = serde_json::from_value(started["job_id"].clone())?;
		let job = library.jobs().get_job(id).await;
		Ok(proxy_counts(output(job.expect("a live job")).await?))
	};
	let set = async |policy: serde_json::Value| {
		let input = json!({ "id": location, "name": null, "job_policies": { "proxy": policy } });
		call("action:locations.update.input", input).await.unwrap();
	};

	assert!(run().await.unwrap_err().to_string().contains("disabled"));
	set(json!({ "enabled": true })).await;
	assert_eq!(run().await?, (1, 0, 0));
	assert_eq!(run().await?, (1, 0, 0));
	assert_eq!(f.tools.runs("ffmpeg"), 1, "the proxy existed");
	set(json!({ "enabled": true, "regenerate": true })).await;
	assert_eq!(run().await?, (1, 0, 0));
	assert_eq!(f.tools.runs("ffmpeg"), 2);
	f.finish().await
}

/// VSS-007: `reprocess` had no effect. This stops at the model, which is not here, and CI builds
/// the core without it. Run it with `--features speech-to-text`.
#[cfg(feature = "speech-to-text")]
#[tokio::test]
async fn a_transcript_is_made_again_only_when_told_to() -> Result<()> {
	use wing_core::ops::{
		indexing::{processor::ProcessorEntry, state::EntryKind},
		media::speech::SpeechToTextProcessor,
	};

	let f = Fixture::new("sidecar_transcript").await?;
	let library = &f.harness.library;
	let db = library.db().conn();
	let clip = entities::entry::Entity::find()
		.filter(entities::entry::Column::Name.eq("clip"))
		.one(db)
		.await?
		.unwrap();
	let draft = f
		.manager
		.begin(
			library,
			&f.clip,
			&SidecarKind::Transcript,
			&SidecarVariant::new("srt"),
			&SidecarFormat::Text,
			false,
		)
		.await?
		.expect("nothing made it yet");
	std::fs::write(draft.path(), "1")?;
	f.manager.publish(library, draft).await?;

	let source = ProcessorEntry {
		id: clip.id,
		uuid: clip.uuid,
		path: f.harness.temp_path().join("media/clip.mp4"),
		kind: EntryKind::File,
		size: clip.size as u64,
		content_id: clip.content_id,
		mime_type: Some("video/mp4".into()),
	};
	let processor = || SpeechToTextProcessor::new(library.clone());
	assert_eq!(processor().process(db, &source).await?.artifacts_created, 0);
	let again = processor().with_regenerate(true).process(db, &source).await;
	let error = again.unwrap_err();
	assert!(error.to_string().contains("not downloaded"), "{error}");
	f.finish().await
}

#[tokio::test]
async fn a_dropped_generation_leaves_nothing_and_frees_its_claim() -> Result<()> {
	let f = Fixture::new("sidecar_dropped").await?;
	let library = f.harness.library.clone();
	let source = f.harness.temp_path().join("media/clip.mp4");
	let encode = |library: Arc<wing_core::library::Library>, clip: Uuid| {
		let source = source.clone();
		async move {
			generate_proxy_for_file(
				&library,
				&clip,
				&source,
				&ProxyVariants::defaults(),
				false,
				false,
				&|_| {},
			)
			.await
		}
	};
	f.tools.hold(true);
	let task = tokio::spawn(encode(library.clone(), f.clip));
	eventually("half of the file is written", async || {
		partial_files(&[&f.sidecars()]).len() == 1
	})
	.await;
	let path = f.file(f.clip, &PROXY).await;
	assert!(!path.exists(), "a partial proxy is visible");
	task.abort();
	assert!(task.await.unwrap_err().is_cancelled());
	assert_eq!(f.scratch(), [] as [PathBuf; 0]);
	assert!(!path.exists());
	assert_eq!(f.row(f.clip, &PROXY).await, None);

	f.tools.hold(false);
	assert_eq!(encode(library, f.clip).await?, 1);
	assert!(is_whole(&path));
	f.finish().await
}

/// VSS-008: the first encoder on the list of FFmpeg was used, and every proxy failed where its
/// hardware is missing.
#[tokio::test]
async fn proxies_are_made_where_ffmpeg_lists_hardware_that_is_not_there() -> Result<()> {
	let f = Fixture::new("sidecar_encoder_missing").await?;
	f.add_videos(&["b", "c"]).await?;
	f.tools.hardware(&["h264_nvenc", "h264_qsv"], &[]);

	let (counts, log) = f.make_proxies(ProxyJobConfig::default()).await?;
	assert_eq!(counts, (3, 0, 0));
	assert_eq!(f.whole_proxies(), 3);
	assert_eq!(f.tools.encoders(), ["libx264"; 3]);
	assert_eq!(log.matches("with libx264").count(), 3, "{log}");

	// The answer counts for every file, and for the next job.
	let again = ProxyJobConfig {
		regenerate: true,
		..Default::default()
	};
	f.make_proxies(again).await?;
	assert_eq!(f.tools.encoders().len(), 6);
	assert_eq!(f.tools.checks(), ["list", "h264_nvenc", "h264_qsv"]);
	f.finish().await
}

/// The same with the FFmpeg of this machine. Most builds list encoders of hardware that a
/// computer does not have.
#[tokio::test]
async fn a_real_ffmpeg_makes_a_proxy_with_the_default_settings() -> Result<()> {
	let f = Fixture::new("sidecar_encoder_real").await?;
	std::env::set_var("PATH", &f.search_path);
	let made = std::process::Command::new("ffmpeg")
		.args(["-loglevel", "error", "-y", "-f", "lavfi", "-i"])
		.arg("testsrc=size=320x240:rate=30:duration=2")
		.args(["-pix_fmt", "yuv420p"])
		.arg(f.harness.temp_path().join("media/clip.mp4"))
		.status();
	if !made.is_ok_and(|status| status.success()) {
		println!("skipped: this machine has no ffmpeg");
		return f.finish().await;
	}
	let (counts, log) = f.make_proxies(ProxyJobConfig::default()).await?;
	println!("{log}");
	assert_eq!(counts, (1, 0, 0));
	let proxy = std::fs::read(f.file(f.clip, &PROXY).await)?;
	assert_eq!(&proxy[4..8], b"ftyp");
	assert_eq!(log.matches("Encoding proxy_scrub with").count(), 1);
	f.finish().await
}

#[tokio::test]
async fn a_video_is_finished_in_software_when_the_hardware_fails() -> Result<()> {
	let f = Fixture::new("sidecar_encoder_lost").await?;
	f.add_videos(&["b"]).await?;
	f.tools.hardware(&["h264_nvenc", "h264_qsv"], &["h264_qsv"]);
	let again = || ProxyJobConfig {
		regenerate: true,
		..Default::default()
	};
	let check = ["list", "h264_nvenc", "h264_qsv"];

	let (counts, log) = f.make_proxies(again()).await?;
	assert_eq!(counts, (2, 0, 0));
	assert_eq!(f.whole_proxies(), 2);
	assert_eq!(f.tools.encoders(), ["h264_qsv"; 2]);
	assert_eq!(log.matches("with h264_qsv").count(), 2, "{log}");

	// A video that no encoder can read says nothing about the hardware.
	f.tools.fail(true);
	f.make_proxies(again()).await?;
	f.tools.fail(false);
	assert_eq!(
		f.tools.encoders()[2..],
		["h264_qsv", "libx264", "h264_qsv", "libx264"]
	);
	assert_eq!(f.tools.checks(), check);

	f.tools.lose_hardware();
	let (counts, log) = f.make_proxies(again()).await?;
	assert_eq!(counts, (2, 0, 0));
	assert_eq!(f.whole_proxies(), 2);
	assert_eq!(f.scratch(), [] as [PathBuf; 0]);
	assert_eq!(f.tools.encoders()[6..], ["h264_qsv", "libx264", "libx264"]);
	assert_eq!(f.tools.checks(), [check, check].concat());
	for line in [
		"with h264_qsv",
		"h264_qsv failed",
		"again with libx264",
		"with libx264",
	] {
		assert!(log.contains(line), "{line} is not in {log}");
	}
	f.finish().await
}

/// VSS-007: the cancel waited until the encoder was done with its file.
#[tokio::test]
async fn a_cancelled_proxy_job_stops_its_encoder_within_a_second() -> Result<()> {
	let f = Fixture::new("sidecar_cancelled").await?;
	let jobs = f.harness.library.jobs();
	f.tools.hold(true);
	f.tools.stubborn(true);
	let handle = jobs.dispatch(ProxyJob::with_defaults()).await?;
	eventually("half of the file is written", async || {
		partial_files(&[&f.sidecars()]).len() == 1
	})
	.await;
	assert_eq!(f.tools.stubborn_processes("ffmpeg").len(), 2);

	let began = Instant::now();
	tokio::time::timeout(Duration::from_secs(10), jobs.cancel_job(handle.id())).await??;
	eventually("the encoder and its child ended", async || {
		f.tools.stubborn_processes("ffmpeg").is_empty()
	})
	.await;
	let took = began.elapsed();
	assert!(took < Duration::from_secs(1), "it took {took:?}");
	println!("cancelled a stubborn encoder in {took:?}");

	assert_eq!(handle.status(), JobStatus::Cancelled);
	assert_eq!(f.scratch(), [] as [PathBuf; 0]);
	assert_eq!(partial_files(&[&f.sidecars()]), [] as [PathBuf; 0]);
	assert!(!f.file(f.clip, &PROXY).await.exists());
	assert_eq!(f.row(f.clip, &PROXY).await, None);

	// Nothing of the cancelled run is in the way of the next one.
	f.tools.hold(false);
	f.tools.stubborn(false);
	let output = output(jobs.dispatch(ProxyJob::with_defaults()).await?).await?;
	assert!(matches!(output, JobOutput::Custom(done) if done["success_count"] == 1));
	assert!(is_whole(&f.file(f.clip, &PROXY).await));
	f.finish().await
}

/// The same with the FFmpeg of this machine, which reads a pipe that never ends.
#[tokio::test]
async fn a_cancelled_proxy_job_stops_a_real_ffmpeg_within_a_second() -> Result<()> {
	let f = Fixture::new("sidecar_cancelled_ffmpeg").await?;
	let video = f.harness.temp_path().join("video.ts");
	std::env::set_var("PATH", &f.search_path);
	let made = std::process::Command::new("ffmpeg")
		.args(["-loglevel", "error", "-f", "lavfi", "-i"])
		.arg("testsrc=size=320x240:rate=30:duration=20")
		.args(["-pix_fmt", "yuv420p", "-f", "mpegts"])
		.arg(&video)
		.status();
	if !made.is_ok_and(|status| status.success()) {
		println!("skipped: this machine has no ffmpeg");
		return f.finish().await;
	}
	let clip = f.harness.temp_path().join("media/clip.mp4");
	std::fs::remove_file(&clip)?;
	assert!(std::process::Command::new("mkfifo")
		.arg(&clip)
		.status()?
		.success());
	let encoders = || -> Vec<u32> {
		let clip = clip.to_str().unwrap();
		std::fs::read_dir("/proc")
			.unwrap()
			.flatten()
			.filter_map(|process| process.file_name().to_str()?.parse().ok())
			.filter(|pid| {
				std::fs::read(format!("/proc/{pid}/cmdline"))
					.is_ok_and(|line| String::from_utf8_lossy(&line).contains(clip))
			})
			.collect()
	};

	let jobs = f.harness.library.jobs();
	let handle = jobs
		.dispatch(ProxyJob::new(ProxyJobConfig {
			// FFmpeg lists encoders of hardware that this machine does not have.
			use_hardware_accel: false,
			..Default::default()
		}))
		.await?;
	let (video, pipe) = (std::fs::read(video)?, clip.clone());
	// Opening the pipe waits for the encoder. Holding it open keeps the encoder waiting for more.
	let feeder = tokio::task::spawn_blocking(move || -> std::io::Result<std::fs::File> {
		use std::io::Write;
		let mut pipe = std::fs::OpenOptions::new().write(true).open(pipe)?;
		pipe.write_all(&video)?;
		Ok(pipe)
	});
	let _pipe = tokio::time::timeout(Duration::from_secs(60), feeder).await???;
	eventually("the encoder writes its file", async || {
		!f.scratch().is_empty()
	})
	.await;
	assert_eq!(encoders().len(), 1);

	let began = Instant::now();
	tokio::time::timeout(Duration::from_secs(10), jobs.cancel_job(handle.id())).await??;
	eventually("the encoder ended", async || encoders().is_empty()).await;
	let took = began.elapsed();
	assert!(took < Duration::from_secs(1), "it took {took:?}");
	println!("cancelled ffmpeg in {took:?}");
	assert_eq!(f.scratch(), [] as [PathBuf; 0]);
	assert!(!f.file(f.clip, &PROXY).await.exists());
	f.finish().await
}

/// A thumbstrip is made on a thread of the daemon, which nobody can kill. It stops at its next
/// frame. CI builds the core without FFmpeg. Run this one with `--features ffmpeg`.
#[cfg(feature = "ffmpeg")]
#[tokio::test]
async fn a_dropped_thumbstrip_stops_its_thread_within_a_second() -> Result<()> {
	use wing_core::ops::media::thumbstrip::{ThumbstripGenerator, ThumbstripVariants};

	let folder = tempfile::tempdir()?;
	let (clip, strip) = (
		folder.path().join("clip.mp4"),
		folder.path().join("strip.webp"),
	);
	let made = std::process::Command::new("ffmpeg")
		.args(["-loglevel", "error", "-f", "lavfi", "-i"])
		.arg("testsrc=size=1280x720:rate=30:duration=20")
		.args(["-pix_fmt", "yuv420p", "-preset", "ultrafast"])
		.arg(&clip)
		.status()?;
	assert!(made.success());
	let is_reading = || {
		std::fs::read_dir("/proc/self/fd")
			.unwrap()
			.flatten()
			.any(|file| std::fs::read_link(file.path()).is_ok_and(|path| path == clip))
	};

	// Far more frames than fit into a second.
	let mut variant = ThumbstripVariants::mobile();
	(variant.columns, variant.rows) = (50, 50);
	let (source, target) = (clip.clone(), strip.clone());
	let making = tokio::spawn(async move {
		ThumbstripGenerator::new(variant)
			.generate(source, target)
			.await
	});
	eventually("the thread reads the video", async || is_reading()).await;
	let began = Instant::now();
	making.abort();
	assert!(making.await.unwrap_err().is_cancelled());
	eventually("the thread is done", async || !is_reading()).await;
	let took = began.elapsed();
	assert!(took < Duration::from_secs(1), "it took {took:?}");
	println!("stopped a thumbstrip in {took:?}");
	assert!(!strip.exists());
	Ok(())
}

/// CI builds the core without FFmpeg. Run this one with `--features ffmpeg`.
#[cfg(feature = "ffmpeg")]
#[tokio::test]
async fn a_requested_thumbstrip_is_made_once() -> Result<()> {
	let f = Fixture::new("sidecar_thumbstrip").await?;
	// The indexed clip is only a header, so put a real video in its place.
	let clip = f.harness.temp_path().join("media/clip.mp4");
	let made = std::process::Command::new("ffmpeg")
		.env("PATH", &f.search_path)
		.args(["-loglevel", "error", "-y", "-f", "lavfi", "-i"])
		.arg("testsrc=size=320x240:rate=10:duration=4")
		.args(["-pix_fmt", "yuv420p"])
		.arg(&clip)
		.status()?;
	assert!(made.success());
	let strip = (
		SidecarKind::Thumbstrip,
		"thumbstrip_mobile",
		SidecarFormat::Webp,
	);
	let (first, second) = tokio::join!(f.ask(f.clip, &strip), f.ask(f.clip, &strip));
	assert!(matches!(first, SidecarResult::Pending));
	assert!(matches!(second, SidecarResult::Pending));
	f.wait_until_ready(f.clip, &strip).await;
	assert_eq!(f.jobs("thumbstrip_generation").await, 1);
	image::open(f.file(f.clip, &strip).await)?;
	assert_eq!(f.status(f.clip, &strip).await.as_deref(), Some("ready"));
	assert_eq!(f.scratch(), [] as [PathBuf; 0]);
	f.finish().await
}

#[tokio::test]
async fn a_resumed_thumbnail_job_goes_on_with_the_next_batch() -> Result<()> {
	let f = Fixture::new("sidecar_resume").await?;
	let entry = |content: Uuid, name: &str| {
		json!({
			"entry_id": Uuid::new_v4(), "content_uuid": content, "content_kind_id": 0,
			"extension": "png", "file_size": 1,
			"relative_path": f.harness.temp_path().join("media").join(name),
		})
	};
	let finished = entry(f.clip, "photo.png");
	let next = entry(f.photo, "photo.png");
	// The state that a paused job stores after one of its two batches.
	let job: ThumbnailJob = serde_json::from_value(json!({
		"entry_ids": null,
		"config": {
			"regenerate": false, "batch_size": 1, "max_concurrent": 1,
			"run_in_background": false, "variants": [ThumbnailVariants::grid_1x()],
		},
		"location_id": null,
		"state": {
			"phase": "Processing",
			"stats": {
				"discovered_count": 2, "generated_count": 1, "skipped_count": 0,
				"error_count": 0, "total_size_bytes": 0, "thumbnails_size_bytes": 0,
			},
			"pending_entries": [finished, next],
			"batches": [[finished], [next]],
			"current_batch_index": 1,
			"errors": [],
		},
	}))?;
	let JobOutput::ThumbnailGeneration {
		generated_count,
		skipped_count,
		error_count,
		..
	} = output(f.harness.library.jobs().dispatch(job).await?).await?
	else {
		panic!("unexpected output");
	};
	assert_eq!((generated_count, skipped_count, error_count), (2, 0, 0));
	assert!(f.file(f.photo, &GRID).await.exists());
	assert!(
		!f.file(f.clip, &GRID).await.exists(),
		"the finished batch ran again"
	);
	f.finish().await
}
