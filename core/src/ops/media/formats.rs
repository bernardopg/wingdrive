//! # What can be made of which file
//!
//! The only place that says which files get a thumbnail, a proxy or another derivative. Jobs, the
//! folder watcher and single requests ask here, and the interface gets the same table from
//! `media.formats`, so nothing is offered that this build then refuses.
//!
//! Two things qualify a file. FFmpeg looks into a file, so what the indexer recognized is enough
//! for it. The image decoder goes by the name, so for pictures the extension decides.
//!
//! ## Example
//! ```rust
//! use wing_core::{domain::ContentKind, ops::{media::formats, sidecar::SidecarKind}};
//!
//! let photo = formats::of(&SidecarKind::Thumb).unwrap();
//! assert!(photo.cover(Some("JPG"), ContentKind::Image, 5_000_000));
//! assert!(!photo.cover(Some("txt"), ContentKind::Text, 100));
//! ```

use std::sync::{Arc, LazyLock};

use serde::{Deserialize, Serialize};
use specta::Type;

use crate::{
	context::CoreContext,
	domain::ContentKind,
	filetype::FileTypeRegistry,
	infra::{
		api::SessionContext,
		query::{CoreQuery, QueryResult},
	},
	ops::sidecar::SidecarKind,
};

/// Encoding a larger video takes too long for a preview.
const LARGEST_PROXY_SOURCE: u64 = 5 * 1024 * 1024 * 1024;

/// The files that one kind of derivative can be made of.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct DerivativeFormats {
	/// What is made.
	pub kind: SidecarKind,
	/// Extensions in lower case. A file with one of them qualifies, whatever is in it.
	pub extensions: Vec<String>,
	/// What the indexer recognized. A file of one of these kinds qualifies, whatever its name is.
	pub content_kinds: Vec<ContentKind>,
	/// Files above this size do not qualify.
	pub max_bytes: Option<u64>,
}

impl DerivativeFormats {
	/// Whether a file qualifies.
	pub fn cover(&self, extension: Option<&str>, content: ContentKind, size: u64) -> bool {
		self.max_bytes.is_none_or(|max| size <= max)
			&& (self.content_kinds.contains(&content)
				|| extension.is_some_and(|name| self.has_extension(name)))
	}

	/// The same for a file of which only the MIME type or the extension is known.
	pub(crate) fn cover_type(&self, name: &str, size: u64) -> bool {
		let content = kind_of(name);
		if !name.contains('/') {
			return self.cover(Some(name), content, size);
		}
		let known = FileTypeRegistry::builtin().get_by_mime(name);
		self.cover(None, content, size)
			|| known.is_some_and(|known| {
				let mut extensions = known.extensions.iter();
				extensions.any(|extension| self.cover(Some(extension), content, size))
			})
	}

	fn has_extension(&self, name: &str) -> bool {
		self.extensions
			.iter()
			.any(|extension| extension.eq_ignore_ascii_case(name))
	}
}

/// What a MIME type or an extension alone says about a file. `ts` is the extension of a video and
/// of a program, so it says nothing.
pub(crate) fn kind_of(name: &str) -> ContentKind {
	let registry = FileTypeRegistry::builtin();
	if name.contains('/') {
		return match (registry.get_by_mime(name), name.split_once('/')) {
			(Some(known), _) => known.category,
			(None, Some(("video", _))) => ContentKind::Video,
			(None, Some(("audio", _))) => ContentKind::Audio,
			_ => ContentKind::Unknown,
		};
	}
	let types = registry.get_by_extension(name);
	match types.first() {
		Some(first) if types.iter().all(|other| other.category == first.category) => first.category,
		_ => ContentKind::Unknown,
	}
}

static FORMATS: LazyLock<Vec<DerivativeFormats>> = LazyLock::new(|| {
	let videos = || vec![ContentKind::Video];
	let mut formats = vec![
		DerivativeFormats {
			kind: SidecarKind::Thumb,
			extensions: wing_images::all_compatible_extensions(),
			content_kinds: if cfg!(feature = "ffmpeg") {
				videos()
			} else {
				Vec::new()
			},
			max_bytes: None,
		},
		// Runs the `ffmpeg` program, so it does not depend on the feature.
		DerivativeFormats {
			kind: SidecarKind::Proxy,
			extensions: Vec::new(),
			content_kinds: videos(),
			max_bytes: Some(LARGEST_PROXY_SOURCE),
		},
		DerivativeFormats {
			kind: SidecarKind::GaussianSplat,
			extensions: ["jpg", "jpeg", "png", "webp", "bmp", "tiff", "tif"]
				.map(String::from)
				.to_vec(),
			content_kinds: Vec::new(),
			max_bytes: None,
		},
	];
	if cfg!(feature = "ffmpeg") {
		formats.push(DerivativeFormats {
			kind: SidecarKind::Thumbstrip,
			extensions: Vec::new(),
			content_kinds: videos(),
			max_bytes: None,
		});
	}
	if cfg!(feature = "speech-to-text") {
		formats.push(DerivativeFormats {
			kind: SidecarKind::Transcript,
			extensions: Vec::new(),
			content_kinds: vec![ContentKind::Audio, ContentKind::Video],
			max_bytes: None,
		});
	}
	formats
});

/// The derivatives that this build can make, each with its files.
pub fn all() -> &'static [DerivativeFormats] {
	&FORMATS
}

/// The files that `kind` can be made of. `None` when this build does not make it at all.
pub fn of(kind: &SidecarKind) -> Option<&'static DerivativeFormats> {
	FORMATS.iter().find(|formats| formats.kind == *kind)
}

/// Whether this build makes `kind` of a file with this MIME type or extension.
pub(crate) fn cover_type(kind: &SidecarKind, name: Option<&str>, size: u64) -> bool {
	of(kind)
		.zip(name)
		.is_some_and(|(formats, name)| formats.cover_type(name, size))
}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct MediaFormatsInput {}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct MediaFormatsOutput {
	/// One entry for each kind that this daemon can make. A kind that is missing cannot be asked
	/// for, whatever the file is.
	pub derivatives: Vec<DerivativeFormats>,
}

/// Tells a client which derivatives to offer for which files.
pub struct MediaFormatsQuery;

impl CoreQuery for MediaFormatsQuery {
	type Input = MediaFormatsInput;
	type Output = MediaFormatsOutput;

	fn from_input(_input: Self::Input) -> QueryResult<Self> {
		Ok(Self)
	}

	async fn execute(
		self,
		_context: Arc<CoreContext>,
		_session: SessionContext,
	) -> QueryResult<Self::Output> {
		Ok(MediaFormatsOutput {
			derivatives: all().to_vec(),
		})
	}
}

crate::register_core_query!(MediaFormatsQuery, "media.formats");

#[cfg(test)]
mod tests {
	use super::*;

	const GIB: u64 = 1024 * 1024 * 1024;

	/// The job went by a list of its own and left out what a regeneration made.
	#[test]
	fn every_picture_that_the_decoder_reads_gets_a_thumbnail() {
		let thumbnails = of(&SidecarKind::Thumb).unwrap();
		let mut pictures = vec!["jpg", "jpeg", "png", "gif", "webp", "bmp", "tif", "tiff"];
		pictures.extend(["svg", "pdf", "ico", "tga"]);
		for name in pictures {
			assert!(
				thumbnails.cover(Some(name), ContentKind::Unknown, 1),
				"{name}"
			);
			assert!(thumbnails.cover(Some(&name.to_uppercase()), ContentKind::Image, 1));
		}
		for mime in [
			"image/jpeg",
			"image/tiff",
			"image/svg+xml",
			"application/pdf",
		] {
			assert!(thumbnails.cover_type(mime, 1), "{mime}");
		}
		let has_heif = cfg!(feature = "heif");
		for (name, mime) in [("heic", "image/heic"), ("avif", "image/avif")] {
			assert_eq!(
				thumbnails.cover(Some(name), ContentKind::Image, 1),
				has_heif,
				"{name}"
			);
			assert_eq!(thumbnails.cover_type(mime, 1), has_heif, "{mime}");
		}
		for name in ["txt", "exe", "mp3"] {
			assert!(!thumbnails.cover(Some(name), ContentKind::Unknown, 1));
		}
		assert!(!thumbnails.cover(None, ContentKind::Image, 1));
		assert!(!thumbnails.cover_type("text/plain", 1));
	}

	#[test]
	fn a_video_qualifies_by_its_content_and_by_a_type_that_means_nothing_else() {
		let proxies = of(&SidecarKind::Proxy).unwrap();
		assert!(proxies.cover(None, ContentKind::Video, 1));
		assert!(proxies.cover(Some("ts"), ContentKind::Video, 1));
		assert!(!proxies.cover(Some("ts"), ContentKind::Code, 1));
		for name in [
			"mp4",
			"MKV",
			"webm",
			"video/mp4",
			"video/mp2t",
			"video/x-new",
		] {
			assert!(proxies.cover_type(name, 1), "{name}");
		}
		for name in ["ts", "mp3", "jpg", "audio/mpeg", "image/png", ""] {
			assert!(!proxies.cover_type(name, 1), "{name}");
		}
		assert!(proxies.cover_type("mp4", 5 * GIB));
		assert!(!proxies.cover_type("mp4", 5 * GIB + 1));
	}

	/// What the table offers has to have a recipe, or `SidecarManager::begin` refuses it.
	#[test]
	fn everything_in_the_table_can_be_made() {
		for formats in all() {
			let kind = &formats.kind;
			assert!(crate::ops::sidecar::SidecarRecipe::for_kind(kind).is_some());
			assert_eq!(of(kind), Some(formats));
			for name in &formats.extensions {
				assert_eq!(name, &name.to_lowercase(), "{kind}");
			}
		}
		assert_eq!(of(&SidecarKind::Ocr), None);
		assert_eq!(of(&SidecarKind::Embeddings), None);
		assert_eq!(
			of(&SidecarKind::Transcript).is_some(),
			cfg!(feature = "speech-to-text")
		);
		assert!(of(&SidecarKind::GaussianSplat)
			.unwrap()
			.cover_type("image/png", 1));
		assert!(!of(&SidecarKind::GaussianSplat)
			.unwrap()
			.cover_type("image/gif", 1));
	}
}
