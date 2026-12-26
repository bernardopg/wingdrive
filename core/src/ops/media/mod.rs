//! Media processing operations
//!
//! This module contains jobs for processing media files including:
//! - Thumbnail generation
//! - OCR (text extraction from images/PDFs)
//! - Speech-to-text (audio/video transcription)
//! - Gaussian splat generation (3D view synthesis from images)
//! - Video transcoding
//! - Audio metadata extraction
//! - Image optimization
//! - Blurhash generation for image placeholders

pub mod blurhash;
pub mod metadata_extractor;
pub mod ocr;
pub mod proxy;
pub mod splat;

pub mod speech;
pub mod thumbnail;
pub mod thumbstrip;

pub use metadata_extractor::{extract_image_metadata, extract_image_metadata_with_blurhash};

#[cfg(feature = "ffmpeg")]
pub use metadata_extractor::{
	extract_audio_metadata, extract_video_metadata, extract_video_metadata_with_blurhash,
};
pub use ocr::{OcrJob, OcrProcessor};
pub use proxy::{ProxyJob, ProxyProcessor};
pub use splat::{GaussianSplatJob, GaussianSplatProcessor};

#[cfg(feature = "speech-to-text")]
pub use speech::{SpeechToTextJob, SpeechToTextProcessor};
#[cfg(feature = "ffmpeg")]
pub use thumbnail::ThumbnailJob;
#[cfg(feature = "ffmpeg")]
pub use thumbstrip::{ThumbstripJob, ThumbstripProcessor};

/// Names the work of a job that makes one kind of sidecar for one file, for
/// `DynJob::dedup_key`: a request that is dispatched twice runs once.
///
/// A job for many files has no key. Two of them can cover different files, and
/// `SidecarManager::begin` already keeps them from making the same file twice.
pub(crate) fn request_key(
	kind: &crate::ops::sidecar::SidecarKind,
	entry_ids: Option<&[uuid::Uuid]>,
	settings: &dyn std::fmt::Debug,
) -> Option<String> {
	let [entry] = entry_ids? else { return None };
	let recipe = crate::ops::sidecar::SidecarRecipe::for_kind(kind)?;
	Some(format!("{entry} {recipe} {settings:?}"))
}
