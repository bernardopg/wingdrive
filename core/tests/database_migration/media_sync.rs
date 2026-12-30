use std::sync::Arc;

use serde_json::{json, Value};
use tempfile::TempDir;
use uuid::Uuid;

use wing_core::infra::{
	db::entities::{audio_media_data, image_media_data, video_media_data},
	sync::{apply_shared_change, ApplyError, ChangeType, Syncable},
};

use super::{create_library, shared_change, shared_state};

async fn assert_media_sync_round_trip<M: Syncable>(mut payload: Value, nullable_field: &str) {
	let dir = TempDir::new().unwrap();
	let db = create_library(&dir).await;
	let conn = Arc::new(db.conn().clone());
	let [older, first, second, later] = [1, 2, 3, 4].map(Uuid::from_u128);
	for uuid in [later, second, first, older] {
		payload["uuid"] = json!(uuid);
		apply_shared_change(
			shared_change::<M>(uuid, ChangeType::Insert, payload.clone()),
			conn.clone(),
		)
		.await
		.unwrap();
	}

	// Pages of any size have every row once, in the same order.
	let expected = [older, first, second, later].map(|uuid| {
		payload["uuid"] = json!(uuid);
		(uuid, payload.clone())
	});
	for limit in [1, 3, 10] {
		let state = shared_state::<M>(&conn, limit).await;
		assert_eq!(state.rows, expected);
		assert_eq!(state.left_out, []);
	}

	// An update can clear an optional field without creating a second row.
	payload["uuid"] = json!(first);
	payload.as_object_mut().unwrap().remove(nullable_field);
	apply_shared_change(
		shared_change::<M>(first, ChangeType::Update, payload.clone()),
		conn.clone(),
	)
	.await
	.unwrap();
	payload[nullable_field] = Value::Null;
	let rows = shared_state::<M>(&conn, 10).await.rows;
	assert_eq!(rows.len(), 4);
	assert_eq!(rows.iter().find(|row| row.0 == first).unwrap().1, payload);

	apply_shared_change(
		shared_change::<M>(first, ChangeType::Delete, Value::Null),
		conn.clone(),
	)
	.await
	.unwrap();
	let rows = shared_state::<M>(&conn, 10).await.rows;
	assert_eq!(
		rows.iter().map(|row| row.0).collect::<Vec<_>>(),
		[older, second, later]
	);

	for (data, message) in [
		(Value::Null, "is not an object"),
		(json!({}), "Missing uuid"),
		(json!({"uuid": "invalid"}), "Invalid uuid"),
	] {
		let result = apply_shared_change(
			shared_change::<M>(first, ChangeType::Insert, data),
			conn.clone(),
		)
		.await;
		assert!(matches!(result, Err(ApplyError::DatabaseError(error)) if error.contains(message)));
	}
	assert_eq!(shared_state::<M>(&conn, 10).await.rows, rows);
}

#[tokio::test]
async fn image_metadata_backfill_and_apply_round_trip() {
	assert_media_sync_round_trip::<image_media_data::Model>(
		json!({
			"width": 1600, "height": 1200, "blurhash": "test-image-hash",
			"date_taken": "2025-06-01T12:30:00Z", "latitude": -23.5, "longitude": -46.625,
			"camera_make": "Camera", "camera_model": "Model 1", "lens_model": "Lens 1",
			"focal_length": "35 mm", "aperture": "f/4", "shutter_speed": "1/250",
			"iso": 400, "orientation": 6, "color_space": "sRGB", "color_profile": "Display P3",
			"bit_depth": "8", "artist": "Fixture artist", "copyright": "Fixture copyright",
			"description": "Image from the test library"
		}),
		"blurhash",
	)
	.await;
}

#[tokio::test]
async fn video_metadata_backfill_and_apply_round_trip() {
	assert_media_sync_round_trip::<video_media_data::Model>(
		json!({
			"width": 1920, "height": 1080, "blurhash": "test-video-hash",
			"duration_seconds": 6.5, "bit_rate": 1_500_000, "codec": "h264",
			"pixel_format": "yuv420p", "color_space": "bt709", "color_range": "tv",
			"color_primaries": "bt709", "color_transfer": "bt709", "fps_num": 30000, "fps_den": 1001,
			"audio_codec": "aac", "audio_channels": "stereo", "audio_sample_rate": 48000,
			"audio_bit_rate": 128000, "title": "Fixture title", "artist": "Fixture artist",
			"album": "Fixture album", "creation_time": "2025-06-01T12:30:00Z",
			"date_captured": "2025-06-01T12:31:00Z"
		}),
		"audio_bit_rate",
	)
	.await;
}

#[tokio::test]
async fn audio_metadata_backfill_and_apply_round_trip() {
	assert_media_sync_round_trip::<audio_media_data::Model>(json!({
		"duration_seconds": 6.5, "bit_rate": 192000, "sample_rate": 44100,
		"channels": "stereo", "codec": "opus", "title": "Fixture track",
		"artist": "Fixture artist", "album": "Fixture album", "album_artist": "Fixture ensemble",
		"genre": "Jazz", "year": 2025, "track_number": 3, "disc_number": 2,
		"composer": "Fixture composer", "publisher": "Fixture publisher", "copyright": "Fixture copyright"
	}), "title").await;
}

async fn assert_invalid_media_field_is_rejected<M: Syncable>(field: &str) {
	let dir = TempDir::new().unwrap();
	let db = create_library(&dir).await;
	let conn = Arc::new(db.conn().clone());
	let uuid = Uuid::from_u128(5);
	let change = shared_change::<M>(
		uuid,
		ChangeType::Insert,
		json!({ "uuid": uuid, "width": 10, "height": 10, (field): [] }),
	);
	let result = apply_shared_change(change, conn.clone()).await;
	assert!(matches!(
		result,
		Err(ApplyError::DatabaseError(message)) if message.contains(field)
	));
	assert!(shared_state::<M>(&conn, 1).await.rows.is_empty());
}

#[tokio::test]
async fn image_rejects_a_non_integer_iso() {
	assert_invalid_media_field_is_rejected::<image_media_data::Model>("iso").await;
}

#[tokio::test]
async fn video_rejects_a_non_integer_frame_rate() {
	assert_invalid_media_field_is_rejected::<video_media_data::Model>("fps_num").await;
}

#[tokio::test]
async fn audio_rejects_a_non_integer_sample_rate() {
	assert_invalid_media_field_is_rejected::<audio_media_data::Model>("sample_rate").await;
}
