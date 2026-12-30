//! Audio media data entity

use crate::infra::sync::{ChangeType, SharedChangeEntry, Syncable};
use sea_orm::entity::prelude::*;
use sea_orm::{ActiveValue::NotSet, Set};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, DeriveEntityModel, Serialize, Deserialize)]
#[sea_orm(table_name = "audio_media_data")]
pub struct Model {
	#[sea_orm(primary_key)]
	pub id: i32,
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
	pub year: Option<i32>,
	pub track_number: Option<i32>,
	pub disc_number: Option<i32>,
	pub composer: Option<String>,
	pub publisher: Option<String>,
	pub copyright: Option<String>,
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
	const SYNC_MODEL: &'static str = "audio_media_data";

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
					sea_orm::DbErr::Custom("AudioMediaData data is not an object".to_string())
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
					duration_seconds: Set(super::sync_field(data, "duration_seconds")?),
					bit_rate: Set(super::sync_field(data, "bit_rate")?),
					sample_rate: Set(super::sync_field(data, "sample_rate")?),
					channels: Set(super::sync_field(data, "channels")?),
					codec: Set(super::sync_field(data, "codec")?),
					title: Set(super::sync_field(data, "title")?),
					artist: Set(super::sync_field(data, "artist")?),
					album: Set(super::sync_field(data, "album")?),
					album_artist: Set(super::sync_field(data, "album_artist")?),
					genre: Set(super::sync_field(data, "genre")?),
					year: Set(super::sync_field(data, "year")?),
					track_number: Set(super::sync_field(data, "track_number")?),
					disc_number: Set(super::sync_field(data, "disc_number")?),
					composer: Set(super::sync_field(data, "composer")?),
					publisher: Set(super::sync_field(data, "publisher")?),
					copyright: Set(super::sync_field(data, "copyright")?),
					created_at: Set(crate::timestamp::Timestamp::now().into()),
					updated_at: Set(crate::timestamp::Timestamp::now().into()),
				};

				Entity::insert(active)
					.on_conflict(
						sea_orm::sea_query::OnConflict::column(Column::Uuid)
							.update_columns([
								Column::DurationSeconds,
								Column::BitRate,
								Column::SampleRate,
								Column::Channels,
								Column::Codec,
								Column::Title,
								Column::Artist,
								Column::Album,
								Column::AlbumArtist,
								Column::Genre,
								Column::Year,
								Column::TrackNumber,
								Column::DiscNumber,
								Column::Composer,
								Column::Publisher,
								Column::Copyright,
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
crate::register_syncable_shared!(Model, "audio_media_data", "audio_media_data");
