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
		db::entities::{content_identity, entry, mime_type},
		job::{error::JobResult, handle::JobHandle, manager::JobManager},
	},
	library::Library,
	ops::{
		media::{
			proxy::{
				is_proxy_supported, ProxyJob, ProxyJobConfig, ProxyVariants, MAX_FILE_SIZE_GB,
			},
			splat::{is_splat_supported, GaussianSplatJob, GaussianSplatJobConfig},
			thumbnail::{ThumbnailJob, ThumbnailJobConfig, ThumbnailVariants},
		},
		sidecar::{SidecarFormat, SidecarKind, SidecarVariant},
	},
};

/// What can make a requested sidecar.
pub(super) enum Generator {
	/// This job, once dispatched.
	Job(GenerationJob),
	/// Nothing yet: no file on record has this content.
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

/// Finds the job for a request. Several files can share the content, so the first one
/// that the job accepts is its source.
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
	let mime = match content.mime_type_id {
		Some(id) => mime_type::Entity::find_by_id(id)
			.one(db)
			.await?
			.map(|row| row.mime_type)
			.unwrap_or_default(),
		None => String::new(),
	};
	let is_video = content.kind_id == ContentKind::Video as i32;
	let first = |accepts: &dyn Fn(&entry::Model) -> bool| {
		files
			.iter()
			.find(|file| accepts(file))
			.and_then(|file| file.uuid)
	};

	let job = match (kind, format) {
		(SidecarKind::Thumb, SidecarFormat::Webp) => ThumbnailVariants::all()
			.into_iter()
			.find(|config| config.variant == *variant)
			.zip(first(&|file| {
				ThumbnailJob::supports(file.extension.as_deref())
			}))
			.map(|(requested, file)| {
				// The default ones are wanted soon, and decoding the source is the slow part.
				let mut variants = ThumbnailVariants::defaults();
				if !variants.iter().any(|config| config.variant == *variant) {
					variants.push(requested);
				}
				GenerationJob::Thumbnail(ThumbnailJob::for_entries(
					vec![file],
					ThumbnailJobConfig::with_variants(variants),
				))
			}),
		#[cfg(feature = "ffmpeg")]
		(SidecarKind::Thumbstrip, SidecarFormat::Webp) => {
			use crate::ops::media::thumbstrip::{
				ThumbstripJob, ThumbstripJobConfig, ThumbstripVariants,
			};
			ThumbstripVariants::all()
				.into_iter()
				.find(|config| config.variant == *variant)
				.zip(first(&|_| is_video && mime.starts_with("video/")))
				.map(|(requested, file)| {
					GenerationJob::Thumbstrip(ThumbstripJob::for_entries(
						vec![file],
						ThumbstripJobConfig {
							variants: vec![requested],
							..Default::default()
						},
					))
				})
		}
		(SidecarKind::Proxy, SidecarFormat::Mp4) => ProxyVariants::all()
			.into_iter()
			.find(|config| config.variant == *variant)
			.zip(first(&|file| {
				is_video
					&& is_proxy_supported(
						file.extension.as_deref(),
						file.size as u64,
						MAX_FILE_SIZE_GB,
					)
			}))
			.map(|(requested, file)| {
				GenerationJob::Proxy(ProxyJob::for_entries(
					vec![file],
					ProxyJobConfig {
						variants: vec![requested],
						..Default::default()
					},
				))
			}),
		#[cfg(feature = "speech-to-text")]
		(SidecarKind::Transcript, SidecarFormat::Text) if variant.as_str() == "srt" => {
			use crate::ops::media::speech::{
				is_speech_supported, SpeechToTextJob, SpeechToTextJobConfig,
			};
			let context = library.core_context();
			first(&|_| is_speech_supported(&mime, context.file_type_registry())).map(|file| {
				GenerationJob::Transcript(SpeechToTextJob::new(SpeechToTextJobConfig {
					entry_uuid: Some(file),
					..Default::default()
				}))
			})
		}
		(SidecarKind::GaussianSplat, SidecarFormat::Ply) if variant.as_str() == "ply" => {
			first(&|_| is_splat_supported(&mime)).map(|file| {
				GenerationJob::Splat(GaussianSplatJob::new(GaussianSplatJobConfig {
					entry_uuid: Some(file),
					..Default::default()
				}))
			})
		}
		_ => None,
	};
	Ok(job.map_or(Generator::Unsupported, Generator::Job))
}
