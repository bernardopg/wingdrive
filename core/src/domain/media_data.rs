//! Media data domain types for image, video, and audio metadata

use serde::{Deserialize, Serialize};
use specta::Type;
use uuid::Uuid;

use crate::infra::db::entities::*;

/// Image metadata extracted from EXIF
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct ImageMediaData {
	pub uuid: Uuid,
	pub width: u32,
	pub height: u32,
	pub blurhash: Option<String>,
	pub date_taken: Option<crate::timestamp::Timestamp>,
	pub latitude: Option<f64>,
	pub longitude: Option<f64>,
	pub camera_make: Option<String>,
	pub camera_model: Option<String>,
	pub lens_model: Option<String>,
	pub focal_length: Option<String>,
	pub aperture: Option<String>,
	pub shutter_speed: Option<String>,
	pub iso: Option<u32>,
	pub orientation: Option<u8>,
	pub color_space: Option<String>,
	pub color_profile: Option<String>,
	pub bit_depth: Option<String>,
	pub artist: Option<String>,
	pub copyright: Option<String>,
	pub description: Option<String>,
}

/// Video metadata extracted from FFmpeg
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct VideoMediaData {
	pub uuid: Uuid,
	pub width: u32,
	pub height: u32,
	pub blurhash: Option<String>,
	pub duration_seconds: Option<f64>,
	pub bit_rate: Option<i64>,
	pub codec: Option<String>,
	pub pixel_format: Option<String>,
	pub color_space: Option<String>,
	pub color_range: Option<String>,
	pub color_primaries: Option<String>,
	pub color_transfer: Option<String>,
	pub fps_num: Option<i32>,
	pub fps_den: Option<i32>,
	pub audio_codec: Option<String>,
	pub audio_channels: Option<String>,
	pub audio_sample_rate: Option<i32>,
	pub audio_bit_rate: Option<i32>,
	pub title: Option<String>,
	pub artist: Option<String>,
	pub album: Option<String>,
	pub creation_time: Option<crate::timestamp::Timestamp>,
	pub date_captured: Option<crate::timestamp::Timestamp>,
}

/// Audio metadata extracted from FFmpeg
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct AudioMediaData {
	pub uuid: Uuid,
	pub duration_seconds: Option<f64>,
	pub bit_rate: Option<i64>,
	pub sample_rate: Option<i32>,
	pub channels: Option<String>,
	pub codec: Option<String>,
	pub title: Option<String>,
	pub artist: Option<String>,
	pub album: Option<String>,
	pub album_artist: Option<String>,
	pub genre: Option<String>,
	pub year: Option<u32>,
	pub track_number: Option<u32>,
	pub disc_number: Option<u32>,
	pub composer: Option<String>,
	pub publisher: Option<String>,
	pub copyright: Option<String>,
}

// Convert from database entity to domain model
impl From<image_media_data::Model> for ImageMediaData {
	fn from(model: image_media_data::Model) -> Self {
		Self {
			uuid: model.uuid,
			width: model.width as u32,
			height: model.height as u32,
			blurhash: model.blurhash,
			date_taken: model.date_taken,
			latitude: model.latitude,
			longitude: model.longitude,
			camera_make: model.camera_make,
			camera_model: model.camera_model,
			lens_model: model.lens_model,
			focal_length: model.focal_length,
			aperture: model.aperture,
			shutter_speed: model.shutter_speed,
			iso: model.iso.map(|i| i as u32),
			orientation: model.orientation.map(|o| o as u8),
			color_space: model.color_space,
			color_profile: model.color_profile,
			bit_depth: model.bit_depth,
			artist: model.artist,
			copyright: model.copyright,
			description: model.description,
		}
	}
}

impl From<video_media_data::Model> for VideoMediaData {
	fn from(model: video_media_data::Model) -> Self {
		Self {
			uuid: model.uuid,
			width: model.width as u32,
			height: model.height as u32,
			blurhash: model.blurhash,
			duration_seconds: model.duration_seconds,
			bit_rate: model.bit_rate,
			codec: model.codec,
			pixel_format: model.pixel_format,
			color_space: model.color_space,
			color_range: model.color_range,
			color_primaries: model.color_primaries,
			color_transfer: model.color_transfer,
			fps_num: model.fps_num,
			fps_den: model.fps_den,
			audio_codec: model.audio_codec,
			audio_channels: model.audio_channels,
			audio_sample_rate: model.audio_sample_rate,
			audio_bit_rate: model.audio_bit_rate,
			title: model.title,
			artist: model.artist,
			album: model.album,
			creation_time: model.creation_time,
			date_captured: model.date_captured,
		}
	}
}

impl From<audio_media_data::Model> for AudioMediaData {
	fn from(model: audio_media_data::Model) -> Self {
		Self {
			uuid: model.uuid,
			duration_seconds: model.duration_seconds,
			bit_rate: model.bit_rate,
			sample_rate: model.sample_rate,
			channels: model.channels,
			codec: model.codec,
			title: model.title,
			artist: model.artist,
			album: model.album,
			album_artist: model.album_artist,
			genre: model.genre,
			year: model.year.map(|y| y as u32),
			track_number: model.track_number.map(|t| t as u32),
			disc_number: model.disc_number.map(|d| d as u32),
			composer: model.composer,
			publisher: model.publisher,
			copyright: model.copyright,
		}
	}
}

impl VideoMediaData {
	/// Calculate framerate as float from numerator/denominator
	pub fn framerate(&self) -> Option<f32> {
		match (self.fps_num, self.fps_den) {
			(Some(num), Some(den)) if den != 0 => Some(num as f32 / den as f32),
			_ => None,
		}
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	fn at(seconds: i64) -> crate::timestamp::Timestamp {
		crate::timestamp::Timestamp::from_timestamp(1_750_000_000 + seconds, 0).unwrap()
	}

	#[test]
	fn image_rows_keep_their_exif_fields() {
		let model = image_media_data::Model {
			id: 1,
			uuid: Uuid::from_u128(1),
			width: 4032,
			height: 3024,
			blurhash: Some("LEHV6nWB2yk8".into()),
			date_taken: Some(at(0)),
			latitude: Some(-19.9),
			longitude: Some(-43.9),
			camera_make: Some("Canon".into()),
			camera_model: Some("EOS R6".into()),
			lens_model: Some("RF 35mm".into()),
			focal_length: Some("35 mm".into()),
			aperture: Some("f/1.8".into()),
			shutter_speed: Some("1/250".into()),
			iso: Some(400),
			orientation: Some(6),
			color_space: Some("sRGB".into()),
			color_profile: Some("Display P3".into()),
			bit_depth: Some("8".into()),
			artist: Some("Ana".into()),
			copyright: Some("CC-BY".into()),
			description: Some("Market".into()),
			created_at: at(1),
			updated_at: at(2),
		};
		let image = ImageMediaData::from(model);
		assert_eq!((image.width, image.height), (4032, 3024));
		assert_eq!(image.iso, Some(400));
		assert_eq!(image.orientation, Some(6));
		assert_eq!(image.date_taken, Some(at(0)));
		assert_eq!(image.latitude, Some(-19.9));
		assert_eq!(image.camera_model.as_deref(), Some("EOS R6"));
		assert_eq!(image.description.as_deref(), Some("Market"));
	}

	fn video(fps_num: Option<i32>, fps_den: Option<i32>) -> VideoMediaData {
		VideoMediaData::from(video_media_data::Model {
			id: 2,
			uuid: Uuid::from_u128(2),
			width: 1920,
			height: 1080,
			blurhash: None,
			duration_seconds: Some(12.5),
			bit_rate: Some(8_000_000),
			codec: Some("h264".into()),
			pixel_format: Some("yuv420p".into()),
			color_space: Some("bt709".into()),
			color_range: Some("tv".into()),
			color_primaries: Some("bt709".into()),
			color_transfer: Some("bt709".into()),
			fps_num,
			fps_den,
			audio_codec: Some("aac".into()),
			audio_channels: Some("stereo".into()),
			audio_sample_rate: Some(48_000),
			audio_bit_rate: Some(128_000),
			title: Some("Clip".into()),
			artist: None,
			album: None,
			creation_time: Some(at(3)),
			date_captured: Some(at(4)),
			created_at: at(5),
			updated_at: at(6),
		})
	}

	#[test]
	fn video_rows_convert_and_report_their_frame_rate() {
		let clip = video(Some(30_000), Some(1001));
		assert_eq!((clip.width, clip.height), (1920, 1080));
		assert_eq!(clip.codec.as_deref(), Some("h264"));
		assert_eq!(clip.audio_sample_rate, Some(48_000));
		assert_eq!(clip.date_captured, Some(at(4)));
		let fps = clip.framerate().unwrap();
		assert!((fps - 29.97).abs() < 0.01, "{fps}");
		assert_eq!(video(Some(25), Some(0)).framerate(), None);
		assert_eq!(video(None, Some(1)).framerate(), None);
		assert_eq!(video(Some(24), None).framerate(), None);
	}

	#[test]
	fn audio_rows_keep_track_and_disc_numbers() {
		let audio = AudioMediaData::from(audio_media_data::Model {
			id: 3,
			uuid: Uuid::from_u128(3),
			duration_seconds: Some(215.0),
			bit_rate: Some(320_000),
			sample_rate: Some(44_100),
			channels: Some("2".into()),
			codec: Some("mp3".into()),
			title: Some("Song".into()),
			artist: Some("Band".into()),
			album: Some("Album".into()),
			album_artist: Some("Band".into()),
			genre: Some("Rock".into()),
			year: Some(1999),
			track_number: Some(4),
			disc_number: Some(2),
			composer: Some("Writer".into()),
			publisher: Some("Label".into()),
			copyright: Some("(c) Label".into()),
			created_at: at(0),
			updated_at: at(1),
		});
		assert_eq!(audio.year, Some(1999));
		assert_eq!((audio.track_number, audio.disc_number), (Some(4), Some(2)));
		assert_eq!(audio.genre.as_deref(), Some("Rock"));
		assert_eq!(audio.sample_rate, Some(44_100));
		assert_eq!(audio.publisher.as_deref(), Some("Label"));
	}
}
