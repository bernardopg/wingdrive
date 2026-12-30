//! Media processing operations
//!
//! This module contains jobs for processing media files including:
//! - Thumbnail generation
//! - OCR (text extraction from images, without an engine so far)
//! - Speech-to-text (audio/video transcription)
//! - Gaussian splat generation (3D view synthesis from images)
//! - Video transcoding
//! - Audio metadata extraction
//! - Image optimization
//! - Blurhash generation for image placeholders

pub mod blurhash;
pub mod formats;
pub mod metadata_extractor;
pub mod ocr;
pub mod proxy;
pub(crate) mod source;
pub mod splat;

pub mod speech;
pub mod thumbnail;
pub mod thumbstrip;

pub use metadata_extractor::{extract_image_metadata, extract_image_metadata_with_blurhash};

#[cfg(feature = "ffmpeg")]
pub use metadata_extractor::{
	extract_audio_metadata, extract_video_metadata, extract_video_metadata_with_blurhash,
};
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
	config: &dyn std::fmt::Debug,
) -> Option<String> {
	let [entry] = entry_ids? else { return None };
	let recipe = crate::ops::sidecar::SidecarRecipe::for_kind(kind)?;
	Some(format!("{entry} {recipe} {config:?}"))
}

#[cfg(test)]
mod tests {
	use uuid::Uuid;

	use super::{
		proxy::{ProxyJob, ProxyJobConfig, ProxyVariants},
		splat::{GaussianSplatJob, GaussianSplatJobConfig},
		thumbnail::{ThumbnailJob, ThumbnailJobConfig},
	};
	use crate::infra::job::{registry::REGISTRY, traits::DynJob, types::ErasedJob};

	/// A job that the registry does not know is recorded as failed after a restart,
	/// whatever its `RESUMABLE` says.
	#[test]
	fn an_interrupted_job_can_be_resumed_from_its_stored_state() {
		let file = Uuid::from_u128(1);
		let location = Uuid::from_u128(2);
		let jobs: [(&str, Box<dyn ErasedJob>); 3] = [
			(
				"thumbnail_generation",
				Box::new(
					ThumbnailJob::for_entries(vec![file], ThumbnailJobConfig::default())
						.for_location(location),
				),
			),
			(
				"proxy_generation",
				Box::new(ProxyJob::for_entries(
					vec![file],
					ProxyJobConfig {
						variants: vec![ProxyVariants::quick()],
						..Default::default()
					},
				)),
			),
			(
				"gaussian_splat",
				Box::new(GaussianSplatJob::new(GaussianSplatJobConfig {
					entry_uuid: Some(file),
					..Default::default()
				})),
			),
		];
		for (name, job) in jobs {
			let state = job.serialize_state().unwrap();
			let resumed = REGISTRY.deserialize_job(name, &state).unwrap();
			assert_eq!(resumed.serialize_state().unwrap(), state, "{name}");
			// Removing the location also cancels a job that was resumed.
			assert_eq!(resumed.location_scope(), job.location_scope(), "{name}");
			let expected = (name == "thumbnail_generation").then_some(location);
			assert_eq!(resumed.location_scope(), expected, "{name}");
		}

		let mut names = vec!["thumbnail_generation", "proxy_generation"];
		names.push("gaussian_splat");
		#[cfg(feature = "ffmpeg")]
		names.push("thumbstrip_generation");
		#[cfg(feature = "speech-to-text")]
		names.push("speech_to_text");
		for name in names {
			assert_eq!(REGISTRY.resumable(name), Some(true), "{name}");
		}
	}

	#[test]
	fn proxy_jobs_stored_by_older_versions_cover_every_video() {
		let config = ProxyJobConfig::default();
		let state = super::proxy::ProxyState::new();
		let bytes = rmp_serde::to_vec(&(&config, &state)).unwrap();
		let job: ProxyJob = rmp_serde::from_slice(&bytes).unwrap();
		// Only a job for one file has a key.
		assert_eq!(job.dedup_key(), None);
	}

	/// Options that had no effect are gone, and MessagePack knows fields only by their place.
	#[test]
	fn jobs_paused_by_version_3_20_go_on() {
		let (file, other) = (Uuid::from_u128(1), Uuid::from_u128(2));
		let entries = [(5, "/videos/a.mp4", Some("mp4"))];

		let config = (ProxyVariants::all(), true, false, "veryfast");
		let state = ("Processing", entries, 1, 1, 0, 30);
		let stored = rmp_serde::to_vec(&(config, state, [file, other])).unwrap();
		let job: ProxyJob = rmp_serde::from_slice(&stored).unwrap();
		let job = serde_json::to_value(job).unwrap();
		assert_eq!(job["config"]["regenerate"], true);
		assert_eq!(job["config"]["use_hardware_accel"], false);
		assert_eq!(job["state"]["entries"][0][1], "/videos/a.mp4");
		assert_eq!(job["state"]["total_encoding_time_secs"], 30);
		assert_eq!(job["state"]["missing_count"], 0);
		assert_eq!(job["entry_ids"][1], other.to_string());

		let config = (None::<Uuid>, Some(file), Some("/models/sharp.pt"), false);
		let state = ("Processing", entries, 0, 0, 0);
		let stored = rmp_serde::to_vec(&(config, state)).unwrap();
		let job: GaussianSplatJob = rmp_serde::from_slice(&stored).unwrap();
		let job = serde_json::to_value(job).unwrap();
		assert_eq!(job["config"]["model_path"], "/models/sharp.pt");
		assert_eq!(job["state"]["entries"][0][0], 5);
		assert_eq!(job["state"]["missing_count"], 0);
	}

	#[test]
	fn only_equal_requests_for_one_file_share_a_key() {
		let (a, b) = (Uuid::from_u128(1), Uuid::from_u128(2));
		let thumbnails = |files: Vec<Uuid>, change: fn(&mut ThumbnailJobConfig)| {
			let mut config = ThumbnailJobConfig::default();
			change(&mut config);
			ThumbnailJob::for_entries(files, config).dedup_key()
		};
		let key = thumbnails(vec![a], |_| {}).unwrap();
		assert!(key.contains("webp-thumbnail@1"), "{key}");
		assert_eq!(thumbnails(vec![a], |_| {}), Some(key.clone()));
		let changes: [fn(&mut ThumbnailJobConfig); 3] = [
			|config| config.regenerate = true,
			|config| config.variants[0].quality = 10,
			|config| config.variants.truncate(1),
		];
		for change in changes {
			assert_ne!(thumbnails(vec![a], change), Some(key.clone()));
		}
		assert_ne!(thumbnails(vec![b], |_| {}), Some(key));
		assert_eq!(thumbnails(vec![a, b], |_| {}), None);

		let proxy = |variant| {
			ProxyJob::for_entries(
				vec![a],
				ProxyJobConfig {
					variants: vec![variant],
					..Default::default()
				},
			)
			.dedup_key()
			.unwrap()
		};
		assert_eq!(proxy(ProxyVariants::quick()), proxy(ProxyVariants::quick()));
		assert_ne!(
			proxy(ProxyVariants::quick()),
			proxy(ProxyVariants::editing())
		);
	}
}
