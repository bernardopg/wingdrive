//! Query to get a single file by ID with all related data

use crate::infra::query::{QueryError, QueryResult};
use crate::{
	context::CoreContext,
	domain::{addressing::WingPath, File},
	infra::db::entities::{
		audio_media_data, content_identity, entry, image_media_data, sidecar, tag, user_metadata,
		user_metadata_tag, video_media_data,
	},
	infra::query::LibraryQuery,
	ops::indexing::PathResolver,
};
use sea_orm::ExprTrait;
use sea_orm::{ColumnTrait, EntityTrait, QueryFilter};
use serde::{Deserialize, Serialize};
use specta::Type;
use std::sync::Arc;
use uuid::Uuid;

/// Query to get a file by its ID with all related data
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct FileByIdQuery {
	pub file_id: Uuid,
}

impl FileByIdQuery {
	pub fn new(file_id: Uuid) -> Self {
		Self { file_id }
	}
}

impl LibraryQuery for FileByIdQuery {
	type Input = FileByIdQuery;
	type Output = Option<File>;

	fn from_input(input: Self::Input) -> QueryResult<Self> {
		Ok(input)
	}

	async fn execute(
		self,
		context: Arc<CoreContext>,
		session: crate::infra::api::SessionContext,
	) -> QueryResult<Self::Output> {
		// Check database first (primary source of truth)
		let library_id = session
			.current_library_id
			.ok_or_else(|| QueryError::Internal("No library in session".to_string()))?;
		let library = context
			.libraries()
			.await
			.get_library(library_id)
			.await
			.ok_or_else(|| QueryError::Internal("Library not found".to_string()))?;

		let db = library.db();

		// Get the entry with all related data in one query using JOINs
		let entry_with_relations = entry::Entity::find()
			.filter(entry::Column::Uuid.eq(self.file_id))
			.find_also_related(content_identity::Entity)
			.one(db.conn())
			.await?;

		// If found in database, process and return it
		if let Some(entry_with_relations) = entry_with_relations {
			let (entry_model, content_identity_model_opt) = entry_with_relations;

			// The path of this file and of the other instances of its content
			let copies = match entry_model.content_id {
				Some(content_id) => {
					entry::Entity::find()
						.filter(entry::Column::ContentId.eq(content_id))
						.filter(entry::Column::Id.ne(entry_model.id))
						.all(db.conn())
						.await?
				}
				None => Vec::new(),
			};
			let mut paths = PathResolver::wing_paths(
				db.conn(),
				library.this_device(),
				std::iter::once(&entry_model).chain(copies.iter()),
			)
			.await?;
			let wing_path = paths.remove(&entry_model.id).ok_or_else(|| {
				QueryError::Internal(format!("No stored path for entry {}", entry_model.id))
			})?;

			// Process content identity and load media data
			let (content_identity_domain, sidecars, image_media, video_media, audio_media) =
				if let Some(content_identity_model) = content_identity_model_opt {
					let content_uuid = content_identity_model.uuid;

					// Load media data in parallel using JOINs
					let (image_media_opt, video_media_opt, audio_media_opt) = tokio::join!(
						async {
							if let Some(image_id) = content_identity_model.image_media_data_id {
								image_media_data::Entity::find_by_id(image_id)
									.one(db.conn())
									.await
									.ok()
									.flatten()
									.map(Into::into)
							} else {
								None
							}
						},
						async {
							if let Some(video_id) = content_identity_model.video_media_data_id {
								video_media_data::Entity::find_by_id(video_id)
									.one(db.conn())
									.await
									.ok()
									.flatten()
									.map(Into::into)
							} else {
								None
							}
						},
						async {
							if let Some(audio_id) = content_identity_model.audio_media_data_id {
								audio_media_data::Entity::find_by_id(audio_id)
									.one(db.conn())
									.await
									.ok()
									.flatten()
									.map(Into::into)
							} else {
								None
							}
						}
					);

					// Fetch sidecars for this content UUID
					let sidecars = if let Some(uuid) = content_uuid {
						sidecar::Entity::find()
							.filter(sidecar::Column::ContentUuid.eq(uuid))
							.all(db.conn())
							.await?
							.into_iter()
							.map(|s| crate::domain::Sidecar {
								id: s.id,
								content_uuid: s.content_uuid,
								kind: s.kind,
								variant: s.variant,
								format: s.format,
								status: s.status,
								size: s.size,
								created_at: s.created_at,
								updated_at: s.updated_at,
							})
							.collect()
					} else {
						Vec::new()
					};

					// Convert content_identity to domain type
					let content_identity = crate::domain::ContentIdentity {
						uuid: content_identity_model
							.uuid
							.unwrap_or_else(|| Uuid::new_v4()),
						kind: crate::domain::ContentKind::from_id(content_identity_model.kind_id),
						content_hash: content_identity_model.content_hash,
						integrity_hash: content_identity_model.integrity_hash,
						mime_type_id: content_identity_model.mime_type_id,
						text_content: content_identity_model.text_content,
						total_size: content_identity_model.total_size,
						entry_count: content_identity_model.entry_count,
						first_seen_at: content_identity_model.first_seen_at,
						last_verified_at: content_identity_model.last_verified_at,
					};

					(
						Some(content_identity),
						sidecars,
						image_media_opt,
						video_media_opt,
						audio_media_opt,
					)
				} else {
					(None, Vec::new(), None, None, None)
				};

			// Convert to File using from_entity_model
			let mut file = File::from_entity_model(entry_model.clone(), wing_path);
			file.sidecars = sidecars;
			file.content_identity = content_identity_domain;
			file.image_media_data = image_media;
			file.video_media_data = video_media.clone();
			file.audio_media_data = audio_media;
			file.duration_seconds = video_media.as_ref().and_then(|v| v.duration_seconds);
			if let Some(ref ci) = file.content_identity {
				file.content_kind = ci.kind;
			}

			file.alternate_paths = copies
				.iter()
				.filter_map(|copy| paths.remove(&copy.id))
				.collect();

			// Load tags for this entry
			if let Some(entry_uuid) = entry_model.uuid {
				use std::collections::HashMap;

				// Load user_metadata for this entry (both entry-scoped and content-scoped)
				let mut metadata_filter = user_metadata::Column::EntryUuid.eq(entry_uuid);

				// Also check for content-scoped metadata if content identity exists
				if let Some(ref ci) = file.content_identity {
					metadata_filter =
						metadata_filter.or(user_metadata::Column::ContentIdentityUuid.eq(ci.uuid));
				}

				let metadata_records = user_metadata::Entity::find()
					.filter(metadata_filter)
					.all(db.conn())
					.await?;

				if !metadata_records.is_empty() {
					file.favorite = metadata_records.iter().any(|m| m.favorite);

					let metadata_ids: Vec<i32> = metadata_records.iter().map(|m| m.id).collect();

					// Load user_metadata_tag records
					let metadata_tags = user_metadata_tag::Entity::find()
						.filter(user_metadata_tag::Column::UserMetadataId.is_in(metadata_ids))
						.all(db.conn())
						.await?;

					if !metadata_tags.is_empty() {
						let tag_ids: Vec<i32> = metadata_tags.iter().map(|mt| mt.tag_id).collect();

						// Load tag entities
						let tag_models = tag::Entity::find()
							.filter(tag::Column::Id.is_in(tag_ids))
							.all(db.conn())
							.await?;

						// Convert to domain tags
						let mut tags = Vec::new();
						for tag_model in tag_models {
							if let Ok(domain_tag) =
								crate::ops::tags::manager::model_to_domain(tag_model)
							{
								tags.push(domain_tag);
							}
						}

						file.tags = tags;
						tracing::debug!("Loaded {} tags for entry {}", file.tags.len(), entry_uuid);
					}
				}
			}

			return Ok(Some(file));
		}

		// Fall back to ephemeral index if not found in database
		let ephemeral_cache = context.ephemeral_cache();
		let index = ephemeral_cache.get_global_index();
		let index_read = index.read().await;

		if let Some(path) = index_read.get_path_by_uuid_scoped(library_id, self.file_id) {
			if let Some(metadata) = index_read.get_entry_ref(&path) {
				let content_kind = index_read.get_content_kind(&path);
				let wing_path = WingPath::local(path.clone());

				let mut file = File::from_ephemeral(self.file_id, &metadata, wing_path);
				file.content_kind = content_kind;

				return Ok(Some(file));
			}
		}

		Ok(None)
	}
}

// Register the query
crate::register_library_query!(FileByIdQuery, "files.by_id");
