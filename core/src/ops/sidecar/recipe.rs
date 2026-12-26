//! # Sidecar recipes
//!
//! A recipe names how a derivative is made and numbers its versions. Content,
//! kind, variant and recipe together identify one derivative: the first three
//! choose its file, and the recipe tells whether the file on disk is still the
//! one this build would make. Every device records the recipe of its own copy in
//! `sidecar_availability`, because sidecar rows sync between devices and can
//! describe a file that only a peer has.
//!
//! ## Example
//! ```rust,no_run
//! use wing_core::ops::sidecar::{SidecarKind, SidecarRecipe};
//!
//! let recipe = SidecarRecipe::for_kind(&SidecarKind::Thumb).unwrap();
//! assert!(recipe.made(Some(&recipe.to_string())));
//! ```

use std::fmt;

use super::types::SidecarKind;

/// The version of every file made before devices recorded recipes.
const UNRECORDED_VERSION: u32 = 1;

/// How the files of one sidecar kind are made.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct SidecarRecipe {
	name: &'static str,
	version: u32,
}

impl SidecarRecipe {
	pub const fn new(name: &'static str, version: u32) -> Self {
		Self { name, version }
	}

	/// The recipe this build uses for a kind, or `None` when nothing makes it.
	///
	/// Raise the version when the same source and settings must give a different
	/// file, for example after a change to a size, a quality or an encoder. Files
	/// of older versions are then replaced the next time something asks for them,
	/// which costs every user the work of making them again.
	///
	/// Embeddings have no generator. OCR has a job, but it has no engine yet and
	/// keeps its text in the database, not in a sidecar.
	pub const fn for_kind(kind: &SidecarKind) -> Option<Self> {
		Some(match kind {
			SidecarKind::Thumb => Self::new("webp-thumbnail", 1),
			SidecarKind::Thumbstrip => Self::new("webp-thumbstrip", 1),
			SidecarKind::Proxy => Self::new("h264-proxy", 1),
			SidecarKind::Transcript => Self::new("whisper-srt", 1),
			SidecarKind::GaussianSplat => Self::new("sharp-ply", 1),
			SidecarKind::Embeddings | SidecarKind::Ocr => return None,
		})
	}

	/// Whether a file with this recorded recipe still counts as made.
	///
	/// A file without a record comes from a release before recipes and counts as
	/// version 1, so an upgrade makes nothing again. A newer version also counts:
	/// after a downgrade the newer files stay instead of being replaced twice.
	/// Settings the user chose, such as a thumbnail quality, are not part of the
	/// recipe, because two locations with different settings can hold the same
	/// content and would replace each other's file forever.
	pub fn made(&self, recorded: Option<&str>) -> bool {
		let Some(recorded) = recorded else {
			return self.version <= UNRECORDED_VERSION;
		};
		recorded
			.rsplit_once('@')
			.filter(|(name, _)| *name == self.name)
			.and_then(|(_, version)| version.parse::<u32>().ok())
			.is_some_and(|version| version >= self.version)
	}
}

impl fmt::Display for SidecarRecipe {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		write!(f, "{}@{}", self.name, self.version)
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::ops::media::{proxy::ProxyVariants, thumbnail::ThumbnailVariants};

	#[test]
	fn only_an_older_or_different_recipe_makes_a_file_again() {
		let second = SidecarRecipe::new("fixture", 2);
		assert_eq!(second.to_string(), "fixture@2");
		for (recorded, made) in [
			(Some("fixture@2"), true),
			(Some("fixture@3"), true),
			(Some("fixture@1"), false),
			(Some("other@2"), false),
			(Some("fixture"), false),
			(Some("fixture@new"), false),
			// Files from before recipes were recorded are version 1.
			(None, false),
		] {
			assert_eq!(second.made(recorded), made, "{recorded:?}");
		}
		assert!(SidecarRecipe::new("fixture", 1).made(None));
	}

	/// A failure here means a file changes for the same request: raise the version
	/// of the recipe in the same commit, then update the expected settings.
	#[test]
	fn the_recipe_version_covers_these_settings() {
		let version = |kind| SidecarRecipe::for_kind(&kind).unwrap().to_string();
		assert_eq!(version(SidecarKind::Thumb), "webp-thumbnail@1");
		assert_eq!(
			ThumbnailVariants::all()
				.iter()
				.map(|v| format!("{} {} {}", v.variant, v.size, v.quality))
				.collect::<Vec<_>>(),
			[
				"icon@1x 128 80",
				"icon@2x 256 80",
				"grid@1x 256 85",
				"grid@2x 512 85",
				"detail@1x 1024 90",
				"detail@2x 2048 90",
			]
		);
		assert_eq!(version(SidecarKind::Proxy), "h264-proxy@1");
		assert_eq!(
			ProxyVariants::all()
				.iter()
				.map(|v| {
					let resolution = v.resolution;
					format!(
						"{} {} {:?} {} {} {}",
						v.variant,
						resolution.height(),
						resolution.framerate(),
						resolution.crf(),
						resolution.audio_bitrate(),
						resolution.audio_sample_rate()
					)
				})
				.collect::<Vec<_>>(),
			[
				"proxy_scrub 180 Some(15) 33 32 22050",
				"proxy_ultra 240 None 30 48 22050",
				"proxy_quick 480 None 26 96 44100",
				"proxy_edit 720 None 23 128 44100",
			]
		);
	}

	#[test]
	fn kinds_without_a_generator_have_no_recipe() {
		for kind in [SidecarKind::Ocr, SidecarKind::Embeddings] {
			assert_eq!(SidecarRecipe::for_kind(&kind), None);
		}
	}
}
