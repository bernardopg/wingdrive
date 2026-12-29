//! # Sidecar requests
//!
//! Finds the job that makes a requested sidecar. A request that no job can satisfy must
//! be refused here: a job for it would end without the file, and the next request would
//! start another one, forever.

use anyhow::Result;
use sea_orm::{ColumnTrait, EntityTrait, QueryFilter};
use uuid::Uuid;

use crate::{
	domain::ContentKind,
	infra::{
		db::entities::{content_identity, entry},
		job::{error::JobResult, handle::JobHandle, manager::JobManager},
	},
	library::Library,
	ops::{
		media::{
			formats,
			proxy::{ProxyJob, ProxyJobConfig, ProxyVariants},
			source,
			splat::{GaussianSplatJob, GaussianSplatJobConfig},
			thumbnail::{ThumbnailJob, ThumbnailJobConfig, ThumbnailVariants},
		},
		sidecar::{SidecarFormat, SidecarKind, SidecarVariant},
	},
};

/// What can make a requested sidecar.
pub(super) enum Generator {
	/// This job, once dispatched.
	Job(GenerationJob),
	/// Nothing yet: this device has no readable file with this content.
	NoSource,
	/// Nothing: this build has no job for it, or the content is of another type.
	Unsupported,
}

/// A job that makes one sidecar of one file.
pub(super) enum GenerationJob {
	Thumbnail(ThumbnailJob),
	#[cfg(feature = "ffmpeg")]
	Thumbstrip(crate::ops::media::thumbstrip::ThumbstripJob),
	Proxy(ProxyJob),
	#[cfg(feature = "speech-to-text")]
	Transcript(crate::ops::media::speech::SpeechToTextJob),
	Splat(GaussianSplatJob),
}

impl GenerationJob {
	pub(super) async fn dispatch(self, jobs: &JobManager) -> JobResult<JobHandle> {
		match self {
			Self::Thumbnail(job) => jobs.dispatch(job).await,
			#[cfg(feature = "ffmpeg")]
			Self::Thumbstrip(job) => jobs.dispatch(job).await,
			Self::Proxy(job) => jobs.dispatch(job).await,
			#[cfg(feature = "speech-to-text")]
			Self::Transcript(job) => jobs.dispatch(job).await,
			Self::Splat(job) => jobs.dispatch(job).await,
		}
	}
}

/// Finds the job for a request.
///
/// Several files can share the content. The source is one that this device can read now, and
/// `NoSource` means that there is none at the moment: it may be on another device or on a disk
/// that is not plugged in.
pub(super) async fn find_generator(
	library: &Library,
	content_uuid: &Uuid,
	kind: &SidecarKind,
	variant: &SidecarVariant,
	format: &SidecarFormat,
) -> Result<Generator> {
	let db = library.db().conn();
	let Some(content) = content_identity::Entity::find()
		.filter(content_identity::Column::Uuid.eq(*content_uuid))
		.one(db)
		.await?
	else {
		return Ok(Generator::NoSource);
	};
	let files = entry::Entity::find()
		.filter(entry::Column::ContentId.eq(content.id))
		.filter(entry::Column::Uuid.is_not_null())
		.all(db)
		.await?;
	if files.is_empty() {
		return Ok(Generator::NoSource);
	}
	let recognized = ContentKind::try_from(content.kind_id).unwrap_or(ContentKind::Unknown);
	let qualifies = formats::of(kind).is_some_and(|formats| {
		files
			.iter()
			.any(|file| formats.cover(file.extension.as_deref(), recognized, file.size as u64))
	});
	if !qualifies {
		return Ok(Generator::Unsupported);
	}
	let source = source::find_for(library, kind, content.id, None).await?;
	let mut file = source.and_then(|source| source.entry.uuid);
	if file.is_none() && *kind == SidecarKind::Thumb {
		// Only this job can fetch its source.
		file = source::in_cloud(library, content.id).await?;
	}

	let quality = library.config().await.settings.thumbnail_quality;
	let job = match (kind, format) {
		(SidecarKind::Thumb, SidecarFormat::Webp) => ThumbnailVariants::all()
			.into_iter()
			.find(|config| config.variant == *variant)
			.map(|requested| {
				// Whoever shows one size of a file soon needs the others.
				let mut variants = ThumbnailVariants::defaults();
				if !variants.iter().any(|config| config.variant == *variant) {
					variants.push(requested);
				}
				let variants = ThumbnailVariants::for_quality(variants, quality);
				let config = ThumbnailJobConfig::with_variants(variants);
				of_file(file, |file| {
					GenerationJob::Thumbnail(ThumbnailJob::for_entries(vec![file], config))
				})
			}),
		#[cfg(feature = "ffmpeg")]
		(SidecarKind::Thumbstrip, SidecarFormat::Webp) => {
			use crate::ops::media::thumbstrip::{
				ThumbstripJob, ThumbstripJobConfig, ThumbstripVariants,
			};
			ThumbstripVariants::all()
				.into_iter()
				.find(|config| config.variant == *variant)
				.map(|requested| {
					let config = ThumbstripJobConfig {
						variants: vec![requested],
						..Default::default()
					};
					of_file(file, |file| {
						GenerationJob::Thumbstrip(ThumbstripJob::for_entries(vec![file], config))
					})
				})
		}
		(SidecarKind::Proxy, SidecarFormat::Mp4) => ProxyVariants::all()
			.into_iter()
			.find(|config| config.variant == *variant)
			.map(|requested| {
				let config = ProxyJobConfig {
					variants: vec![requested],
					..Default::default()
				};
				of_file(file, |file| {
					GenerationJob::Proxy(ProxyJob::for_entries(vec![file], config))
				})
			}),
		#[cfg(feature = "speech-to-text")]
		(SidecarKind::Transcript, SidecarFormat::Text) if variant.as_str() == "srt" => {
			use crate::ops::media::speech::{SpeechToTextJob, SpeechToTextJobConfig};
			Some(of_file(file, |file| {
				GenerationJob::Transcript(SpeechToTextJob::new(SpeechToTextJobConfig {
					entry_uuid: Some(file),
					..Default::default()
				}))
			}))
		}
		(SidecarKind::GaussianSplat, SidecarFormat::Ply) if variant.as_str() == "ply" => {
			Some(of_file(file, |file| {
				GenerationJob::Splat(GaussianSplatJob::new(GaussianSplatJobConfig {
					entry_uuid: Some(file),
					..Default::default()
				}))
			}))
		}
		_ => None,
	};
	Ok(job.unwrap_or(Generator::Unsupported))
}

fn of_file(file: Option<Uuid>, job: impl FnOnce(Uuid) -> GenerationJob) -> Generator {
	file.map_or(Generator::NoSource, |file| Generator::Job(job(file)))
}
