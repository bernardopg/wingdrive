//! Video media data entity

use crate::infra::sync::{ChangeType, SharedChangeEntry, Syncable};
use sea_orm::entity::prelude::*;
use sea_orm::{ActiveValue::NotSet, Set};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, DeriveEntityModel, Serialize, Deserialize)]
#[sea_orm(table_name = "video_media_data")]
pub struct Model {
	#[sea_orm(primary_key)]
	pub id: i32,
	pub uuid: Uuid,
	pub width: i32,
	pub height: i32,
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
	pub created_at: crate::timestamp::Timestamp,
	pub updated_at: crate::timestamp::Timestamp,
}

#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {
	#[sea_orm(has_many = "super::content_identity::Entity")]
	ContentIdentities,
}

impl Related<super::content_identity::Entity> for Entity {
	fn to() -> RelationDef {
		Relation::ContentIdentities.def()
	}
}

impl ActiveModelBehavior for ActiveModel {}

// Syncable Implementation
impl Syncable for Model {
	const SYNC_MODEL: &'static str = "video_media_data";

	fn sync_id(&self) -> Uuid {
		self.uuid
	}

	fn version(&self) -> i64 {
		1
	}

	fn exclude_fields() -> Option<&'static [&'static str]> {
		Some(&["id", "created_at", "updated_at"])
	}

	fn sync_depends_on() -> &'static [&'static str] {
		&[]
	}

	async fn query_for_sync(
		_device_id: Option<Uuid>,
		since: Option<crate::timestamp::Timestamp>,
		cursor: Option<(crate::timestamp::Timestamp, Uuid)>,
		batch_size: usize,
		db: &DatabaseConnection,
	) -> Result<Vec<(Uuid, serde_json::Value, crate::timestamp::Timestamp)>, sea_orm::DbErr> {
		use sea_orm::{ColumnTrait, Condition, EntityTrait, QueryFilter, QueryOrder, QuerySelect};

		let mut query = Entity::find();

		if let Some(since_time) = since {
			query = query.filter(Column::UpdatedAt.gte(since_time));
		}

		if let Some((cursor_ts, cursor_uuid)) = cursor {
			query = query.filter(
				Condition::any().add(Column::UpdatedAt.gt(cursor_ts)).add(
					Condition::all()
						.add(Column::UpdatedAt.eq(cursor_ts))
						.add(Column::Uuid.gt(cursor_uuid)),
				),
			);
		}

		query = query
			.order_by_asc(Column::UpdatedAt)
			.order_by_asc(Column::Uuid);

		query = query.limit(batch_size as u64);

		let results = query.all(db).await?;

		let mut sync_results = Vec::new();
		for record in results {
			let json = match record.to_sync_json() {
				Ok(j) => j,
				Err(e) => {
					tracing::warn!(error = %e, uuid = %record.uuid, "Failed to serialize video_media_data for sync");
					continue;
				}
			};

			sync_results.push((record.uuid, json, record.updated_at));
		}

		Ok(sync_results)
	}

	fn foreign_key_mappings() -> Vec<crate::infra::sync::FKMapping> {
		vec![]
	}

	async fn apply_shared_change(
		entry: SharedChangeEntry,
		db: &DatabaseConnection,
	) -> Result<(), sea_orm::DbErr> {
		match entry.change_type {
			ChangeType::Insert | ChangeType::Update => {
				let data = entry.data.as_object().ok_or_else(|| {
					sea_orm::DbErr::Custom("VideoMediaData data is not an object".to_string())
				})?;

				let uuid: Uuid = serde_json::from_value(
					data.get("uuid")
						.ok_or_else(|| sea_orm::DbErr::Custom("Missing uuid".to_string()))?
						.clone(),
				)
				.map_err(|e| sea_orm::DbErr::Custom(format!("Invalid uuid: {}", e)))?;

				let active = ActiveModel {
					id: NotSet,
					uuid: Set(uuid),
					width: Set(serde_json::from_value(
						data.get("width")
							.cloned()
							.unwrap_or(serde_json::Value::Null),
					)
					.unwrap_or(0)),
					height: Set(serde_json::from_value(
						data.get("height")
							.cloned()
							.unwrap_or(serde_json::Value::Null),
					)
					.unwrap_or(0)),
					blurhash: Set(super::sync_field(data, "blurhash")?),
					duration_seconds: Set(super::sync_field(data, "duration_seconds")?),
					bit_rate: Set(super::sync_field(data, "bit_rate")?),
					codec: Set(super::sync_field(data, "codec")?),
					pixel_format: Set(super::sync_field(data, "pixel_format")?),
					color_space: Set(super::sync_field(data, "color_space")?),
					color_range: Set(super::sync_field(data, "color_range")?),
					color_primaries: Set(super::sync_field(data, "color_primaries")?),
					color_transfer: Set(super::sync_field(data, "color_transfer")?),
					fps_num: Set(super::sync_field(data, "fps_num")?),
					fps_den: Set(super::sync_field(data, "fps_den")?),
					audio_codec: Set(super::sync_field(data, "audio_codec")?),
					audio_channels: Set(super::sync_field(data, "audio_channels")?),
					audio_sample_rate: Set(super::sync_field(data, "audio_sample_rate")?),
					audio_bit_rate: Set(super::sync_field(data, "audio_bit_rate")?),
					title: Set(super::sync_field(data, "title")?),
					artist: Set(super::sync_field(data, "artist")?),
					album: Set(super::sync_field(data, "album")?),
					creation_time: Set(super::sync_field(data, "creation_time")?),
					date_captured: Set(super::sync_field(data, "date_captured")?),
					created_at: Set(crate::timestamp::Timestamp::now().into()),
					updated_at: Set(crate::timestamp::Timestamp::now().into()),
				};

				Entity::insert(active)
					.on_conflict(
						sea_orm::sea_query::OnConflict::column(Column::Uuid)
							.update_columns([
								Column::Width,
								Column::Height,
								Column::Blurhash,
								Column::DurationSeconds,
								Column::BitRate,
								Column::Codec,
								Column::PixelFormat,
								Column::ColorSpace,
								Column::ColorRange,
								Column::ColorPrimaries,
								Column::ColorTransfer,
								Column::FpsNum,
								Column::FpsDen,
								Column::AudioCodec,
								Column::AudioChannels,
								Column::AudioSampleRate,
								Column::AudioBitRate,
								Column::Title,
								Column::Artist,
								Column::Album,
								Column::CreationTime,
								Column::DateCaptured,
								Column::UpdatedAt,
							])
							.to_owned(),
					)
					.exec(db)
					.await?;
			}

			ChangeType::Delete => {
				Entity::delete_many()
					.filter(Column::Uuid.eq(entry.record_uuid))
					.exec(db)
					.await?;
			}
		}

		Ok(())
	}
}

// Register with sync system via inventory
crate::register_syncable_shared!(Model, "video_media_data", "video_media_data");
