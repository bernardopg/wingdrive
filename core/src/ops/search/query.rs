//! File search query implementation

use super::{
	input::{FileSearchInput, SearchScope},
	output::{
		EnhancedFileSearchOutput, EnhancedFileSearchResult, FileSearchOutput, SearchFacets,
		SearchPage,
	},
};
use crate::infra::query::{QueryError, QueryResult};
use crate::{
	context::CoreContext,
	domain::{addressing::WingPath, File},
	infra::db::entities::{
		content_identity, directory_paths, entry, entry_closure, location, sidecar, tag,
		user_metadata, user_metadata_tag,
	},
	infra::query::LibraryQuery,
};

use sea_orm::{
	ColumnTrait, Condition, ConnectionTrait, DatabaseConnection, EntityTrait, JoinType,
	PaginatorTrait, QueryFilter, QueryOrder, QuerySelect, RelationTrait, Select, Statement,
};
use serde::{Deserialize, Serialize};
use specta::Type;
use std::collections::HashSet;
use std::sync::Arc;
use uuid::Uuid;

use crate::domain::addressing::join_entry_path;

/// Most FTS matches one search reads. Total and facets cover this many at most.
// shortcut: matches past the cap are unreachable; page in SQL if libraries outgrow it.
pub(super) const FTS_MATCH_CAP: u32 = 5000;

/// Entry ids start at 1, so a scope bound to this id matches no entry.
const NO_ENTRY: i32 = -1;

/// File search query
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct FileSearchQuery {
	pub input: FileSearchInput,
}

impl FileSearchQuery {
	pub fn new(input: FileSearchInput) -> Self {
		Self { input }
	}
}

impl LibraryQuery for FileSearchQuery {
	type Input = FileSearchInput;
	type Output = FileSearchOutput;

	fn from_input(input: Self::Input) -> QueryResult<Self> {
		Ok(Self { input })
	}

	async fn execute(
		self,
		context: Arc<CoreContext>,
		session: crate::infra::api::SessionContext,
	) -> QueryResult<Self::Output> {
		let library_id = session
			.current_library_id
			.ok_or_else(|| QueryError::Internal("No library in session".to_string()))?;
		let library = context
			.libraries()
			.await
			.get_library(library_id)
			.await
			.ok_or_else(|| QueryError::Internal("Library not found".to_string()))?;

		self.run_search(context, library, Uuid::new_v4(), None)
			.await
	}
}

type Preview<'a> = Option<&'a (dyn Fn(SearchPage) + Send + Sync)>;

impl FileSearchQuery {
	pub(super) async fn run_search(
		&self,
		context: Arc<CoreContext>,
		library: Arc<crate::library::Library>,
		search_id: Uuid,
		preview: Preview<'_>,
	) -> QueryResult<FileSearchOutput> {
		crate::infra::job::budget::record_foreground();
		let start_time = std::time::Instant::now();

		// Validate input
		self.input.validate().map_err(|e| {
			QueryError::Internal(format!("Invalid search input: {}", e.to_string()))
		})?;

		let db = library.db();
		// Determine which index to use (ephemeral or persistent)
		let index_type = self.determine_index_type(&context, db.conn()).await?;

		tracing::info!(
			"Search scope: {:?}, index: {:?}, mode: {:?}, limit: {}, offset: {}",
			self.input.scope,
			index_type,
			self.input.mode,
			self.input.pagination.limit,
			self.input.pagination.offset
		);

		match index_type {
			crate::ops::search::IndexType::Persistent => {
				let page = if matches!(self.input.mode, super::input::SearchMode::Semantic) {
					// A common topic can fill the cap before the first tagged result.
					let tags = self.tag_candidates(db.conn()).await?;
					let hits = super::repository::VectorRepository::search(
						&library,
						&self.input.scope,
						&self.input.query,
						&tags,
					)
					.await
					.map_err(|err| QueryError::Internal(err.to_string()))?;
					let mut hits: Vec<_> = hits
						.into_iter()
						.map(|(id, score)| (id, f64::from(score)))
						.collect();
					hits.sort_unstable_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
					hits.truncate(FTS_MATCH_CAP as usize);
					self.materialize(db.conn(), "", hits, self.input.pagination.limit)
						.await?
				} else {
					self.search_page(db.conn(), preview).await?
				};
				crate::infra::job::budget::record_search(start_time.elapsed());
				let execution_time = start_time.elapsed().as_millis() as u64;

				Ok(FileSearchOutput::new_persistent(
					page,
					search_id,
					execution_time,
				))
			}
			crate::ops::search::IndexType::Ephemeral => {
				// Use ephemeral search
				self.execute_ephemeral_search(context, &library, search_id, start_time)
					.await
			}
			crate::ops::search::IndexType::Hybrid => {
				// Future: search both and merge results
				Err(QueryError::Internal(
					"Hybrid search not yet implemented".to_string(),
				))
			}
		}
	}
}

impl FileSearchQuery {
	/// Construct full path for an entry by joining with directory_paths
	async fn construct_full_path(
		&self,
		entry_model: &entry::Model,
		db: &DatabaseConnection,
	) -> QueryResult<String> {
		// Entries store the extension apart from the name; the path on disk has both.
		let file_name = match entry_model.extension.as_deref() {
			Some(ext)
				if !ext.is_empty() && entry_model.entry_kind() != entry::EntryKind::Directory =>
			{
				format!("{}.{}", entry_model.name, ext)
			}
			_ => entry_model.name.clone(),
		};

		// If this is a root entry (no parent), return just the name
		if entry_model.parent_id.is_none() {
			return Ok(format!("/{}", file_name));
		}

		// Find the parent directory entry
		if let Some(parent_id) = entry_model.parent_id {
			// Look up the directory path in directory_paths table
			let directory_path = directory_paths::Entity::find()
				.filter(directory_paths::Column::EntryId.eq(parent_id))
				.one(db)
				.await?
				.ok_or_else(|| {
					QueryError::Internal(format!(
						"Directory path not found for parent_id: {}",
						parent_id.to_string()
					))
				})?;

			Ok(join_entry_path(&directory_path.path, &file_name))
		} else {
			// Fallback for entries without parent
			Ok(format!("/{}", file_name))
		}
	}

	/// Execute fast search using FTS5 with efficient batch joins
	pub async fn execute_fast_search(
		&self,
		db: &DatabaseConnection,
		_device_slug_map: &std::collections::HashMap<Uuid, String>,
	) -> QueryResult<SearchPage> {
		self.search_page(db, None).await
	}

	async fn search_page(
		&self,
		db: &DatabaseConnection,
		preview: Preview<'_>,
	) -> QueryResult<SearchPage> {
		// For empty queries (recents view), skip FTS and query entries directly
		if self.input.query.trim().is_empty() {
			let results = self.execute_fast_search_no_fts(db).await?;
			return Ok(SearchPage {
				total: PaginatorTrait::count(self.no_fts_query(db).await?, db).await?,
				facets: SearchFacets::from_results(&results),
				results,
			});
		}

		// Use FTS5 for high-performance text search
		let fts_query = self.build_fts5_query();
		let expression = super::expression::Expression::parse(&self.input.query)?;
		let mut fts_results = if expression.is_some() {
			Vec::new()
		} else {
			self.execute_fts5_search(db, &fts_query).await?
		};

		// Prefix matches can be displayed while SQLite scans for mid-word matches.
		if let Some(publish) = preview {
			if !fts_results.is_empty() && fts_results.len() < FTS_MATCH_CAP as usize {
				let candidates = fts_results
					.iter()
					.take((self.input.pagination.offset as usize).saturating_add(64))
					.copied()
					.collect();
				let first = self
					.materialize(
						db,
						&fts_query,
						candidates,
						self.input.pagination.limit.min(16),
					)
					.await?;
				if !first.results.is_empty() {
					publish(first);
				}
			}
		}
		self.append_substring_matches(db, &mut fts_results, expression.as_ref())
			.await?;
		self.materialize(db, &fts_query, fts_results, self.input.pagination.limit)
			.await
	}

	async fn materialize(
		&self,
		db: &DatabaseConnection,
		fts_query: &str,
		mut fts_results: Vec<(i32, f64)>,
		limit: u32,
	) -> QueryResult<SearchPage> {
		if fts_results.is_empty() {
			return Ok(SearchPage::default());
		}

		if self.input.filters.tags.is_some()
			&& !matches!(self.input.mode, super::input::SearchMode::Semantic)
		{
			let tags = self.tag_candidates(db).await?;
			fts_results.retain(|(id, _)| tags.accepts(*id));
			if fts_results.is_empty() {
				return Ok(SearchPage::default());
			}
		}

		// Structured filters run over every match before paging, and the same
		// rows feed the facets, so counts and total describe the whole match set.
		let mut facets = SearchFacets::default();
		use super::{
			input::{SearchMode, SortDirection, SortField},
			output::ScoreBreakdown,
			semantic,
		};
		let semantic_mode = matches!(self.input.mode, SearchMode::Semantic);
		let ranked = !matches!(self.input.mode, SearchMode::Fast)
			&& matches!(self.input.sort.field, SortField::Relevance);
		let context = (ranked && !semantic_mode)
			.then(|| semantic::Context::new(&self.input.query))
			.flatten();
		let relevance = super::sorting::RelevanceCalculator::new(self.input.query.clone());
		let mut scores = std::collections::HashMap::new();
		let use_vectors = !semantic_mode
			&& ranked
			&& context.is_none()
			&& std::env::var_os("WINGDRIVE_SEARCH_VECTORS").is_some();
		let mut names = Vec::new();
		let mut matching_entries = entry::Entity::find()
			.select_only()
			.column(entry::Column::Id)
			.column(entry::Column::Name)
			.column(entry::Column::Extension)
			.column(entry::Column::Size)
			.column(entry::Column::ModifiedAt)
			.column(content_identity::Column::KindId)
			.join(JoinType::LeftJoin, entry::Relation::ContentIdentity.def())
			.filter(entry::Column::Id.is_in(fts_results.iter().map(|(id, _)| *id)))
			.filter(self.structured_filters(db).await?);
		let ordered = !matches!(self.input.sort.field, SortField::Relevance);
		if ordered {
			matching_entries = self.order_entries(matching_entries);
		}
		let rows = matching_entries
			.into_tuple::<(
				i32,
				String,
				Option<String>,
				i64,
				crate::timestamp::Timestamp,
				Option<i32>,
			)>()
			.all(db)
			.await?;
		let mut positions = std::collections::HashMap::new();
		for (id, name, extension, size, modified_at, kind_id) in rows {
			if ordered {
				positions.insert(id, positions.len());
			}
			let semantic = context.as_ref().map(|model| model.similarity(&name));
			if use_vectors {
				names.push((id, name));
			}
			let metadata = if ranked && !semantic_mode {
				semantic::metadata(&self.input.mode, size, extension.as_deref())
			} else {
				0.0
			};
			scores.insert(id, (semantic, metadata, modified_at));
			facets.add(
				extension.as_deref(),
				kind_id.map_or(crate::domain::ContentKind::Unknown, |kind_id| {
					crate::domain::ContentKind::from_id(kind_id)
				}),
				size.max(0) as u64,
				modified_at,
			);
		}
		if !names.is_empty() {
			let query = self.input.query.clone();
			match tokio::task::spawn_blocking(move || super::vectors::similarities(&query, names))
				.await
			{
				Ok(similarities) => {
					for (id, similarity) in similarities {
						if let Some(score) = scores.get_mut(&id) {
							score.0 = Some(similarity);
						}
					}
				}
				Err(error) => tracing::warn!(%error, "Search vector scoring failed"),
			}
		}
		// SQLite BM25 is negative. Bound its magnitude so semantic evidence
		// can break close matches regardless of corpus size.
		let mut candidates: Vec<_> = fts_results
			.into_iter()
			.filter_map(|(id, rank)| {
				let (semantic, metadata, modified) = scores.remove(&id)?;
				if semantic_mode {
					return Some((
						id,
						ScoreBreakdown::new(0.0, Some(rank as f32), 0.0, 0.0, 0.0),
					));
				}
				let strength = (-rank).max(0.0);
				let lexical = (strength / (1.0 + strength)) as f32;
				let score = ScoreBreakdown::new(
					lexical,
					semantic,
					metadata,
					relevance.calculate_recency_boost(modified),
					relevance.calculate_user_preference_boost(id),
				);
				Some((id, score))
			})
			.collect();
		if ordered {
			candidates.sort_unstable_by_key(|(id, _)| positions[id]);
		} else if ranked {
			candidates.sort_by(|(a, left), (b, right)| {
				let order = left.final_score.total_cmp(&right.final_score);
				let order = if matches!(self.input.sort.direction, SortDirection::Asc) {
					order
				} else {
					order.reverse()
				};
				order.then_with(|| a.cmp(b))
			});
		}
		let total = candidates.len() as u64;
		let mut score_map = std::collections::HashMap::new();
		let entry_ids: Vec<_> = candidates
			.into_iter()
			.skip(self.input.pagination.offset as usize)
			.take(limit as usize)
			.enumerate()
			.map(|(position, (id, score))| {
				score_map.insert(id, (position, score));
				id
			})
			.collect();
		if entry_ids.is_empty() {
			return Ok(SearchPage {
				results: Vec::new(),
				total,
				facets,
			});
		}

		// Build single efficient query with all joins
		let entry_ids_str = entry_ids
			.iter()
			.map(|id| id.to_string())
			.collect::<Vec<_>>()
			.join(",");

		// Join directory_paths on parent_id directly - every directory has its full
		// absolute path stored, so the parent of any file gives us the containing folder path.
		let sql_query = format!(
			r#"
			SELECT
				e.id as entry_id,
				e.uuid as entry_uuid,
				e.name as entry_name,
				e.kind as entry_kind,
				e.extension as entry_extension,
				e.size as entry_size,
				e.aggregate_size as entry_aggregate_size,
				e.child_count as entry_child_count,
				e.file_count as entry_file_count,
				e.created_at as entry_created_at,
				e.modified_at as entry_modified_at,
				e.accessed_at as entry_accessed_at,
				e.content_id as entry_content_id,
				dp.path as parent_path,
				d.slug as device_slug,
				ck.name as content_kind_name,
				ci.uuid as content_identity_uuid,
				ci.content_hash as content_hash,
				ci.integrity_hash as integrity_hash,
				ci.mime_type_id as mime_type_id,
				ci.text_content as text_content,
				ci.total_size as ci_total_size,
				ci.entry_count as ci_entry_count,
				ci.first_seen_at as first_seen_at,
				ci.last_verified_at as last_verified_at
			FROM entries e
			LEFT JOIN directory_paths dp ON dp.entry_id = e.parent_id
			LEFT JOIN volumes v ON e.volume_id = v.id
			LEFT JOIN devices d ON v.device_id = d.uuid
			LEFT JOIN content_identities ci ON e.content_id = ci.id
			LEFT JOIN content_kinds ck ON ci.kind_id = ck.id
			WHERE e.id IN ({})
			"#,
			entry_ids_str
		);

		let rows = db
			.query_all_raw(Statement::from_string(
				sea_orm::DatabaseBackend::Sqlite,
				sql_query,
			))
			.await?;

		// Collect all content UUIDs for batch sidecar query
		let content_uuids: Vec<Uuid> = rows
			.iter()
			.filter_map(|row| {
				row.try_get::<Option<Uuid>>("", "content_identity_uuid")
					.ok()
					.flatten()
			})
			.collect();
		let entry_uuids: Vec<Uuid> = rows
			.iter()
			.filter_map(|row| row.try_get::<Option<Uuid>>("", "entry_uuid").ok().flatten())
			.collect();
		let favorite_entry_ids: HashSet<Uuid> = user_metadata::Entity::find()
			.filter(user_metadata::Column::EntryUuid.is_in(entry_uuids))
			.filter(user_metadata::Column::Favorite.eq(true))
			.all(db)
			.await?
			.into_iter()
			.filter_map(|metadata| metadata.entry_uuid)
			.collect();

		// Batch fetch all sidecars for these content UUIDs
		let all_sidecars = if !content_uuids.is_empty() {
			sidecar::Entity::find()
				.filter(sidecar::Column::ContentUuid.is_in(content_uuids.clone()))
				.all(db)
				.await?
		} else {
			Vec::new()
		};

		// Group sidecars by content_uuid for fast lookup
		let mut sidecars_by_content: std::collections::HashMap<
			Uuid,
			Vec<crate::domain::file::Sidecar>,
		> = std::collections::HashMap::new();
		for s in all_sidecars {
			sidecars_by_content
				.entry(s.content_uuid)
				.or_insert_with(Vec::new)
				.push(crate::domain::file::Sidecar {
					id: s.id,
					content_uuid: s.content_uuid,
					kind: s.kind,
					variant: s.variant,
					format: s.format,
					status: s.status,
					size: s.size,
					created_at: s.created_at,
					updated_at: s.updated_at,
				});
		}

		// Convert results to FileSearchResult objects
		let mut results = Vec::new();
		for row in rows {
			let entry_id: i32 = row.try_get("", "entry_id").unwrap_or(0);
			let entry_uuid: Option<Uuid> = row.try_get("", "entry_uuid").ok();
			let entry_name: String = row.try_get("", "entry_name").unwrap_or_default();
			let entry_kind: i32 = row.try_get("", "entry_kind").unwrap_or(0);
			let entry_extension: Option<String> = row.try_get("", "entry_extension").ok();
			let entry_size: i64 = row.try_get("", "entry_size").unwrap_or(0);
			let entry_aggregate_size: i64 = row.try_get("", "entry_aggregate_size").unwrap_or(0);
			let entry_child_count: i32 = row.try_get("", "entry_child_count").unwrap_or(0);
			let entry_file_count: i32 = row.try_get("", "entry_file_count").unwrap_or(0);
			let entry_created_at: crate::timestamp::Timestamp = row
				.try_get("", "entry_created_at")
				.unwrap_or_else(|_| crate::timestamp::Timestamp::now());
			let entry_modified_at: crate::timestamp::Timestamp = row
				.try_get("", "entry_modified_at")
				.unwrap_or_else(|_| crate::timestamp::Timestamp::now());
			let entry_accessed_at: Option<crate::timestamp::Timestamp> =
				row.try_get("", "entry_accessed_at").ok();

			// Get joined data
			let parent_path: Option<String> = row.try_get("", "parent_path").ok();
			let device_slug: Option<String> = row.try_get("", "device_slug").ok();
			let content_kind_name: Option<String> = row.try_get("", "content_kind_name").ok();
			let content_identity_uuid: Option<Uuid> =
				row.try_get("", "content_identity_uuid").ok().flatten();

			// Content identity fields for building ContentIdentity object
			let content_hash: Option<String> = row.try_get("", "content_hash").ok();
			let integrity_hash: Option<String> = row.try_get("", "integrity_hash").ok();
			let mime_type_id: Option<i32> = row.try_get("", "mime_type_id").ok();
			let text_content: Option<String> = row.try_get("", "text_content").ok();
			let ci_total_size: Option<i64> = row.try_get("", "ci_total_size").ok();
			let ci_entry_count: Option<i32> = row.try_get("", "ci_entry_count").ok();
			let first_seen_at: Option<crate::timestamp::Timestamp> =
				row.try_get("", "first_seen_at").ok();
			let last_verified_at: Option<crate::timestamp::Timestamp> =
				row.try_get("", "last_verified_at").ok();

			// Build full path: parent directory path + filename (with extension)
			let file_path = if let Some(dir_path) = parent_path {
				let file_name = if let Some(ext) = &entry_extension {
					format!("{}.{}", entry_name, ext)
				} else {
					entry_name.clone()
				};
				join_entry_path(&dir_path, &file_name)
			} else {
				// Entry has no parent (is a root entry) - use name directly
				format!("/{}", entry_name)
			};

			// Create WingPath with device_slug from join
			let wing_path = WingPath::Physical {
				device_slug: device_slug
					.unwrap_or_else(|| crate::device::get_current_device_slug()),
				path: file_path.into(),
			};

			// Create entity model for File conversion
			let entity_model = entry::Model {
				id: entry_id,
				uuid: entry_uuid,
				name: entry_name.clone(),
				kind: entry_kind,
				extension: entry_extension.clone(),
				metadata_id: None,
				content_id: None,
				size: entry_size,
				aggregate_size: entry_aggregate_size,
				child_count: entry_child_count,
				file_count: entry_file_count,
				created_at: entry_created_at,
				modified_at: entry_modified_at,
				accessed_at: entry_accessed_at,
				indexed_at: None,
				permissions: None,
				inode: None,
				parent_id: None,
				volume_id: None,
			};

			// Convert to File
			let mut file = File::from_entity_model(entity_model, wing_path);
			file.favorite = entry_uuid.is_some_and(|uuid| favorite_entry_ids.contains(&uuid));

			// Build and set content identity if we have the required fields
			if let (Some(ci_uuid), Some(ci_hash), Some(ci_first_seen), Some(ci_last_verified)) = (
				content_identity_uuid,
				content_hash,
				first_seen_at,
				last_verified_at,
			) {
				// Convert content_kind name to ContentKind enum
				let kind = content_kind_name
					.as_ref()
					.map(|name| crate::domain::ContentKind::from(name.as_str()))
					.unwrap_or(crate::domain::ContentKind::Unknown);

				file.content_identity = Some(crate::domain::content_identity::ContentIdentity {
					uuid: ci_uuid,
					kind,
					content_hash: ci_hash,
					integrity_hash,
					mime_type_id,
					text_content,
					total_size: ci_total_size.unwrap_or(0),
					entry_count: ci_entry_count.unwrap_or(0),
					first_seen_at: ci_first_seen,
					last_verified_at: ci_last_verified,
				});
				file.content_kind = kind;

				// Add sidecars from batch lookup
				if let Some(sidecars) = sidecars_by_content.get(&ci_uuid) {
					file.sidecars = sidecars.clone();
				}
			} else if let Some(kind_name) = content_kind_name {
				// Fallback: set content kind even without full content identity
				file.content_kind = crate::domain::ContentKind::from(kind_name.as_str());
			}

			let Some((position, score_breakdown)) = score_map.remove(&entry_id) else {
				continue;
			};
			let result = crate::ops::search::output::FileSearchResult {
				file,
				score: score_breakdown.final_score,
				score_breakdown,
				highlights: if semantic_mode {
					Vec::new()
				} else {
					self.extract_highlights(fts_query, &entry_name, &entry_extension)
				},
				matched_content: None,
			};

			results.push((position, result));
		}

		results.sort_unstable_by_key(|(position, _)| *position);
		let results = results.into_iter().map(|(_, result)| result).collect();
		Ok(SearchPage {
			results,
			total,
			facets,
		})
	}

	/// Entry-column filters shared by the FTS and empty-query paths.
	async fn structured_filters(&self, db: &DatabaseConnection) -> QueryResult<Condition> {
		let filters = &self.input.filters;
		let builder = crate::ops::search::filters::FilterBuilder::new()
			.file_types(&filters.file_types)
			.date_range(&filters.date_range)
			.size_range(&filters.size_range)
			.locations(&filters.locations)
			.content_types(&filters.content_types)
			.favorite(&filters.favorite)
			.include_hidden(&filters.include_hidden)
			.volumes(&filters.volumes)
			.on_volumes(&filters.on_volumes)
			.not_on_volumes(&filters.not_on_volumes);
		Ok(if filters.counts_copies() {
			let copies = crate::ops::redundancy::copies::CopyIndex::load(db).await?;
			builder.copies(filters, &copies).build()
		} else {
			builder.build()
		})
	}

	/// Root entry of the location a `Location` scope names, `None` for other scopes.
	///
	/// A location that is gone, or was never indexed, resolves to an id no entry
	/// has, so the scope matches nothing instead of the whole library.
	async fn location_scope_root(&self, db: &DatabaseConnection) -> QueryResult<Option<i32>> {
		let SearchScope::Location { location_id } = &self.input.scope else {
			return Ok(None);
		};
		let root = location::Entity::find()
			.filter(location::Column::Uuid.eq(*location_id))
			.one(db)
			.await?
			.and_then(|location| location.entry_id);
		Ok(Some(root.unwrap_or(NO_ENTRY)))
	}

	/// Apply scope filters to the query condition
	fn apply_scope_filter(&self, mut condition: Condition) -> Condition {
		match &self.input.scope {
			crate::ops::search::input::SearchScope::Library => {
				// No additional filtering needed for library-wide search
				condition
			}
			crate::ops::search::input::SearchScope::Location { location_id } => {
				// TODO: Add location filtering when location_id is available in entry table
				condition
			}
			crate::ops::search::input::SearchScope::Path { path } => {
				// Path-based filtering is handled in the main query with directory_paths join
				// No additional condition needed here as it's applied in the query building
				condition
			}
		}
	}

	/// Apply additional filters to the query condition
	fn apply_filters(&self, mut condition: Condition) -> Condition {
		// File type filter
		if let Some(file_types) = &self.input.filters.file_types {
			if !file_types.is_empty() {
				let mut file_type_condition = Condition::any();
				for file_type in file_types {
					file_type_condition =
						file_type_condition.add(entry::extension_eq_ignore_case(file_type));
				}
				condition = condition.add(file_type_condition);
			}
		}

		// Date range filter
		if let Some(date_range) = &self.input.filters.date_range {
			let date_column = match date_range.field {
				crate::ops::search::input::DateField::CreatedAt => entry::Column::CreatedAt,
				crate::ops::search::input::DateField::ModifiedAt => entry::Column::ModifiedAt,
				crate::ops::search::input::DateField::AccessedAt => entry::Column::AccessedAt,
				crate::ops::search::input::DateField::IndexedAt => entry::Column::IndexedAt,
			};

			if let Some(start) = date_range.start {
				condition = condition.add(date_column.gte(start));
			}
			if let Some(end) = date_range.end {
				condition = condition.add(date_column.lte(end));
			}
		}

		// Size range filter
		if let Some(size_range) = &self.input.filters.size_range {
			if let Some(min) = size_range.min {
				condition = condition.add(entry::Column::Size.gte(min as i64));
			}
			if let Some(max) = size_range.max {
				condition = condition.add(entry::Column::Size.lte(max as i64));
			}
		}

		// Content type filter uses the canonical kind assigned to content identity.
		if let Some(content_types) = &self.input.filters.content_types {
			if !content_types.is_empty() {
				condition = condition.add(crate::ops::search::filters::content_kind_condition(
					content_types,
				));
			}
		}
		if let Some(favorite) = self.input.filters.favorite {
			condition = condition.add(crate::ops::search::filters::favorite_condition(favorite));
		}

		// Location filter - join with locations table
		if let Some(locations) = &self.input.filters.locations {
			if !locations.is_empty() {
				let mut location_condition = Condition::any();
				for location_id in locations {
					// We need to join with locations table to filter by location UUID
					// This will be handled in the main query with a join
					location_condition = location_condition
						.add(crate::infra::db::entities::location::Column::Uuid.eq(*location_id));
				}
				condition = condition.add(location_condition);
			}
		}

		// Include hidden filter
		if let Some(include_hidden) = self.input.filters.include_hidden {
			if !include_hidden {
				condition = condition.add(crate::ops::search::filters::not_hidden_condition());
			}
		}

		condition
	}

	/// Get device UUID for an entry by traversing parent chain to find location root
	async fn get_device_uuid_for_entry(
		&self,
		entry_model: &entry::Model,
		db: &DatabaseConnection,
	) -> Option<Uuid> {
		use sea_orm::{sea_query::Expr, Statement};

		// Traverse parent chain to find the location root using recursive CTE
		let query = format!(
			r#"
			WITH RECURSIVE parent_chain AS (
				SELECT id, parent_id FROM entries WHERE id = {}
				UNION ALL
				SELECT e.id, e.parent_id FROM entries e
				INNER JOIN parent_chain pc ON e.id = pc.parent_id
			)
			SELECT l.device_id
			FROM parent_chain pc
			INNER JOIN locations l ON l.entry_id = pc.id
			LIMIT 1
			"#,
			entry_model.id
		);

		let result = db
			.query_one_raw(Statement::from_string(
				sea_orm::DatabaseBackend::Sqlite,
				query,
			))
			.await
			.ok()??;

		let device_db_id: i32 = result.try_get("", "device_id").ok()?;

		// Now get the device UUID from the device_id
		if let Ok(Some(device)) =
			crate::infra::db::entities::device::Entity::find_by_id(device_db_id)
				.one(db)
				.await
		{
			return Some(device.uuid);
		}

		None
	}

	/// Get location UUID for an entry
	async fn get_location_uuid_for_entry(
		&self,
		entry_model: &entry::Model,
		db: &DatabaseConnection,
	) -> Option<Uuid> {
		// Look up location by entry_id
		if let Ok(location) = crate::infra::db::entities::location::Entity::find()
			.filter(crate::infra::db::entities::location::Column::EntryId.eq(entry_model.id))
			.one(db)
			.await
		{
			location.map(|l| l.uuid)
		} else {
			None
		}
	}

	/// Get metadata UUID for an entry
	async fn get_metadata_uuid_for_entry(
		&self,
		metadata_id: i32,
		db: &DatabaseConnection,
	) -> Option<Uuid> {
		if let Ok(metadata) =
			crate::infra::db::entities::user_metadata::Entity::find_by_id(metadata_id)
				.one(db)
				.await
		{
			metadata.map(|m| m.uuid)
		} else {
			None
		}
	}

	/// Get content UUID for an entry
	async fn get_content_uuid_for_entry(
		&self,
		content_id: i32,
		db: &DatabaseConnection,
	) -> Option<Uuid> {
		if let Ok(content) =
			crate::infra::db::entities::content_identity::Entity::find_by_id(content_id)
				.one(db)
				.await
		{
			content.and_then(|c| c.uuid)
		} else {
			None
		}
	}

	/// Get parent UUID for an entry
	async fn get_parent_uuid_for_entry(
		&self,
		parent_id: i32,
		db: &DatabaseConnection,
	) -> Option<Uuid> {
		if let Ok(parent) = entry::Entity::find_by_id(parent_id).one(db).await {
			parent.and_then(|p| p.uuid)
		} else {
			None
		}
	}

	/// Get content kind for an entry by looking up content identity
	async fn get_content_kind_for_entry(
		&self,
		content_id: i32,
		db: &DatabaseConnection,
	) -> Option<crate::domain::ContentKind> {
		use sea_orm::Statement;

		let query = format!(
			r#"
			SELECT ck.name
			FROM content_identities ci
			INNER JOIN content_kinds ck ON ci.kind_id = ck.id
			WHERE ci.id = {}
			"#,
			content_id
		);

		let result = db
			.query_one_raw(Statement::from_string(
				sea_orm::DatabaseBackend::Sqlite,
				query,
			))
			.await
			.ok()??;

		let kind_name: String = result.try_get("", "name").ok()?;
		Some(crate::domain::ContentKind::from(kind_name.as_str()))
	}

	/// Convert an entry model to a FileSearchResult with device and path resolution
	async fn entry_to_search_result(
		&self,
		entry_model: entry::Model,
		db: &DatabaseConnection,
		score: f32,
	) -> QueryResult<Option<crate::ops::search::output::FileSearchResult>> {
		// Skip entries without volume_id (can't determine device slug)
		let Some(volume_id) = entry_model.volume_id else {
			return Ok(None);
		};

		// Get volume to find device info
		let Some(volume) = crate::infra::db::entities::volume::Entity::find_by_id(volume_id)
			.one(db)
			.await?
		else {
			return Ok(None);
		};

		// Get device to find slug
		let Some(device) = crate::infra::db::entities::device::Entity::find()
			.filter(crate::infra::db::entities::device::Column::Uuid.eq(volume.device_id))
			.one(db)
			.await?
		else {
			return Ok(None);
		};

		// Construct full path
		let full_path = self.construct_full_path(&entry_model, db).await?;

		// Build WingPath
		let wing_path = crate::domain::addressing::WingPath::Physical {
			device_slug: device.slug,
			path: full_path.into(),
		};

		// Use File::from_entity_model to properly construct the file
		let file = crate::domain::File::from_entity_model(entry_model, wing_path);

		Ok(Some(crate::ops::search::output::FileSearchResult {
			file,
			score,
			score_breakdown: crate::ops::search::output::ScoreBreakdown::new(
				score, None, 0.0, 0.0, 0.0,
			),
			highlights: Vec::new(),
			matched_content: None,
		}))
	}

	/// Entries matching the filters of a search without a text query.
	async fn no_fts_query(&self, db: &DatabaseConnection) -> QueryResult<Select<entry::Entity>> {
		let mut query = entry::Entity::find().filter(entry::Column::VolumeId.is_not_null());

		query = query.filter(self.structured_filters(db).await?);
		if let SearchScope::Path { path } = &self.input.scope {
			let path = path
				.path()
				.ok_or_else(|| QueryError::Internal("Unsupported folder scope".into()))?;
			query = query.filter(
				entry::Column::ParentId.in_subquery(
					sea_orm::sea_query::Query::select()
						.column(directory_paths::Column::EntryId)
						.from(directory_paths::Entity)
						.cond_where(super::filters::directory_subtree_condition(
							&path.to_string_lossy(),
						))
						.to_owned(),
				),
			);
		}

		if let Some(root) = self.location_scope_root(db).await? {
			query = query.filter(
				entry::Column::Id.in_subquery(
					sea_orm::sea_query::Query::select()
						.column(entry_closure::Column::DescendantId)
						.from(entry_closure::Entity)
						.and_where(entry_closure::Column::AncestorId.eq(root))
						.and_where(entry_closure::Column::Depth.gt(0))
						.to_owned(),
				),
			);
		}

		// Apply tag filter
		if let Some(tag_filter) = &self.input.filters.tags {
			let (include_ids, exclude_ids) = self.resolve_tag_filter(db, tag_filter).await?;
			if let Some(ids) = include_ids {
				query = query.filter(entry::Column::Id.is_in(ids));
			}
			if !exclude_ids.is_empty() {
				query = query.filter(entry::Column::Id.is_not_in(exclude_ids));
			}
		}
		Ok(query)
	}

	fn order_entries(&self, mut query: Select<entry::Entity>) -> Select<entry::Entity> {
		use crate::ops::search::sorting::SortBuilder;
		let sort_builder = SortBuilder::new().apply_sort(&self.input.sort);
		for (column, order) in sort_builder.build() {
			match column.as_str() {
				"name" => query = query.order_by(entry::Column::Name, order),
				"size" => query = query.order_by(entry::Column::Size, order),
				"modified_at" => query = query.order_by(entry::Column::ModifiedAt, order),
				"created_at" => query = query.order_by(entry::Column::CreatedAt, order),
				"indexed_at" => query = query.order_by(entry::Column::IndexedAt, order),
				_ => {}
			}
		}
		query.order_by(entry::Column::Id, sea_orm::Order::Desc)
	}

	/// Execute fast search without FTS (for empty queries like recents view)
	async fn execute_fast_search_no_fts(
		&self,
		db: &DatabaseConnection,
	) -> QueryResult<Vec<crate::ops::search::output::FileSearchResult>> {
		tracing::info!(
			"Executing fast search without FTS (empty query), sorting by {:?}",
			self.input.sort.field
		);

		let mut query = self.no_fts_query(db).await?;

		query = self.order_entries(query);

		// Apply pagination
		query = query
			.limit(self.input.pagination.limit as u64)
			.offset(self.input.pagination.offset as u64);

		// Execute query
		let entries = query.all(db).await?;

		tracing::info!("Fast search without FTS returned {} entries", entries.len());

		// Batch-hydrate content_identity + content_kind + sidecars so the
		// frontend gets real file metadata (mime, thumbs, dedup UUID) instead
		// of "Unknown" placeholders. This mirrors the FTS path's hydration.
		let content_ids: Vec<i32> = entries
			.iter()
			.filter_map(|e| e.content_id)
			.collect::<std::collections::HashSet<_>>()
			.into_iter()
			.collect();
		let entry_uuids: Vec<Uuid> = entries.iter().filter_map(|entry| entry.uuid).collect();
		let favorite_entry_ids: HashSet<Uuid> = user_metadata::Entity::find()
			.filter(user_metadata::Column::EntryUuid.is_in(entry_uuids))
			.filter(user_metadata::Column::Favorite.eq(true))
			.all(db)
			.await?
			.into_iter()
			.filter_map(|metadata| metadata.entry_uuid)
			.collect();

		let content_identities = if !content_ids.is_empty() {
			content_identity::Entity::find()
				.filter(content_identity::Column::Id.is_in(content_ids.clone()))
				.all(db)
				.await?
		} else {
			Vec::new()
		};

		// Build id -> ContentIdentity (with mapped ContentKind) lookup
		let kind_ids: Vec<i32> = content_identities
			.iter()
			.map(|ci| ci.kind_id)
			.collect::<std::collections::HashSet<_>>()
			.into_iter()
			.collect();

		let kinds_by_id: std::collections::HashMap<i32, String> = if !kind_ids.is_empty() {
			crate::infra::db::entities::content_kind::Entity::find()
				.filter(crate::infra::db::entities::content_kind::Column::Id.is_in(kind_ids))
				.all(db)
				.await?
				.into_iter()
				.map(|k| (k.id, k.name))
				.collect()
		} else {
			std::collections::HashMap::new()
		};

		// Batch sidecars by content UUID
		let content_uuids: Vec<Uuid> = content_identities.iter().filter_map(|ci| ci.uuid).collect();

		let all_sidecars = if !content_uuids.is_empty() {
			sidecar::Entity::find()
				.filter(sidecar::Column::ContentUuid.is_in(content_uuids.clone()))
				.all(db)
				.await?
		} else {
			Vec::new()
		};

		let mut sidecars_by_content: std::collections::HashMap<
			Uuid,
			Vec<crate::domain::file::Sidecar>,
		> = std::collections::HashMap::new();
		for s in all_sidecars {
			sidecars_by_content
				.entry(s.content_uuid)
				.or_insert_with(Vec::new)
				.push(crate::domain::file::Sidecar {
					id: s.id,
					content_uuid: s.content_uuid,
					kind: s.kind,
					variant: s.variant,
					format: s.format,
					status: s.status,
					size: s.size,
					created_at: s.created_at,
					updated_at: s.updated_at,
				});
		}

		// Index content identities by entry content_id for per-entry lookup
		let identities_by_content_id: std::collections::HashMap<i32, &content_identity::Model> =
			content_identities.iter().map(|ci| (ci.id, ci)).collect();

		// Convert entries to FileSearchResult, hydrating each with content_identity
		let mut results = Vec::new();
		for entry_model in entries {
			let content_id = entry_model.content_id;
			if let Some(mut result) = self.entry_to_search_result(entry_model, db, 1.0).await? {
				result.file.favorite = favorite_entry_ids.contains(&result.file.id);
				if let Some(cid) = content_id {
					if let Some(ci) = identities_by_content_id.get(&cid) {
						let kind = kinds_by_id
							.get(&ci.kind_id)
							.map(|name| crate::domain::ContentKind::from(name.as_str()))
							.unwrap_or(crate::domain::ContentKind::Unknown);

						if let Some(ci_uuid) = ci.uuid {
							result.file.content_identity =
								Some(crate::domain::content_identity::ContentIdentity {
									uuid: ci_uuid,
									kind,
									content_hash: ci.content_hash.clone(),
									integrity_hash: ci.integrity_hash.clone(),
									mime_type_id: ci.mime_type_id,
									text_content: ci.text_content.clone(),
									total_size: ci.total_size,
									entry_count: ci.entry_count,
									first_seen_at: ci.first_seen_at,
									last_verified_at: ci.last_verified_at,
								});
							if let Some(sidecars) = sidecars_by_content.get(&ci_uuid) {
								result.file.sidecars = sidecars.clone();
							}
						}
						result.file.content_kind = kind;
					}
				}
				results.push(result);
			}
		}

		Ok(results)
	}

	pub fn build_fts5_query(&self) -> String {
		let escaped_query = self
			.input
			.query
			.split_whitespace()
			.map(|term| format!(r#""{}""#, term.replace('"', "\"\"")))
			.collect::<Vec<_>>()
			.join(" ");

		// Add prefix matching for autocomplete if query is long enough
		if self.input.query.len() > 2 {
			format!("{}*", escaped_query)
		} else {
			escaped_query
		}
	}

	/// Execute FTS5 search with BM25 ranking
	async fn execute_fts5_search(
		&self,
		db: &DatabaseConnection,
		query: &str,
	) -> QueryResult<Vec<(i32, f64)>> {
		let location_root = self.location_scope_root(db).await?;
		// CROSS JOIN keeps FTS first so SQLite does not probe it once per descendant.
		let sql = match &self.input.scope {
			SearchScope::Location { .. } => {
				r#"
					SELECT e.id, bm25(search_index) AS rank
					FROM search_index
					CROSS JOIN entries e ON e.id = search_index.rowid
					CROSS JOIN entry_closure ec ON ec.descendant_id = e.id
					WHERE search_index MATCH ? AND ec.ancestor_id = ? AND ec.depth > 0
					ORDER BY rank, e.id
					LIMIT ? OFFSET ?
				"#
			}
			SearchScope::Path { path } => {
				if let Some(path_str) = path.path() {
					// FTS5 search with path filtering
					r#"
						WITH fts AS (
							SELECT rowid, bm25(search_index) AS rank
							FROM search_index
							WHERE search_index MATCH ?
							ORDER BY rank, rowid
							LIMIT 5000
						)
						SELECT e.id, fts.rank
						FROM fts
						JOIN entries e ON e.id = fts.rowid
						JOIN directory_paths dp ON dp.entry_id = e.parent_id
						WHERE (dp.path = ? OR dp.path LIKE ? ESCAPE '\')
						ORDER BY fts.rank, e.id
						LIMIT ? OFFSET ?
					"#
				} else {
					// Basic FTS5 search
					r#"
						SELECT e.id, bm25(search_index) as rank
						FROM search_index
						JOIN entries e ON e.id = search_index.rowid
						WHERE search_index MATCH ?
						ORDER BY rank, e.id
						LIMIT ? OFFSET ?
					"#
				}
			}
			_ => {
				// Basic FTS5 search
				r#"
					SELECT e.id, bm25(search_index) as rank
					FROM search_index
					JOIN entries e ON e.id = search_index.rowid
					WHERE search_index MATCH ?
					ORDER BY rank, e.id
					LIMIT ? OFFSET ?
				"#
			}
		};

		let statement = Statement::from_string(db.get_database_backend(), sql.to_string());

		let params = match &self.input.scope {
			SearchScope::Location { .. } => vec![
				query.into(),
				location_root.unwrap_or(NO_ENTRY).into(),
				FTS_MATCH_CAP.to_string().into(),
				"0".into(),
			],
			SearchScope::Path { path } if path.path().is_some() => {
				let path_str = path.path().unwrap().to_string_lossy();
				let (exact, like_pattern) =
					crate::ops::search::filters::directory_subtree_patterns(&path_str);
				vec![
					query.into(),
					exact.into(),
					like_pattern.into(),
					FTS_MATCH_CAP.to_string().into(),
					"0".into(),
				]
			}
			_ => {
				vec![query.into(), FTS_MATCH_CAP.to_string().into(), "0".into()]
			}
		};

		let results = db
			.query_all_raw(Statement::from_sql_and_values(
				db.get_database_backend(),
				&statement.sql,
				params,
			))
			.await?;

		let mut fts_results = Vec::new();
		for row in results {
			let entry_id: i32 = row.try_get("", "id")?;
			let rank: f64 = row.try_get("", "rank")?;
			fts_results.push((entry_id, rank));
		}

		Ok(fts_results)
	}

	/// Adds names that contain the query mid-word, which FTS5 cannot match.
	///
	/// The FTS index tokenizes names into words and matches word prefixes, so
	/// `ar` missed `harbor-lights.jpg`, while browsing the same folder before it
	/// was indexed (the ephemeral search) found it. These rows rank after every
	/// FTS hit: bm25 ranks are negative and lower is better, so they get 0.
	async fn append_substring_matches(
		&self,
		db: &DatabaseConnection,
		results: &mut Vec<(i32, f64)>,
		expression: Option<&super::expression::Expression>,
	) -> QueryResult<()> {
		use sea_orm::Statement;

		let query = self.input.query.trim();
		if query.is_empty() || results.len() >= FTS_MATCH_CAP as usize {
			return Ok(());
		}
		let name = "(e.name || CASE WHEN e.extension IS NULL OR e.extension = '' THEN '' ELSE '.' || e.extension END)";
		let mut params = Vec::new();
		let predicate = if let Some(expr) = expression {
			expr.predicate(name, &mut params)
		} else {
			params.push(query.to_ascii_lowercase().into());
			format!("instr(lower({name}), ?) > 0")
		};
		let (join, scope) = match &self.input.scope {
			SearchScope::Location { .. } => {
				params.push(
					self.location_scope_root(db)
						.await?
						.unwrap_or(NO_ENTRY)
						.into(),
				);
				(
					"JOIN entry_closure ec ON ec.descendant_id = e.id",
					"AND ec.ancestor_id = ? AND ec.depth > 0",
				)
			}
			SearchScope::Path { path } if path.path().is_some() => {
				let path_str = path.path().unwrap().to_string_lossy();
				let (exact, like_pattern) =
					crate::ops::search::filters::directory_subtree_patterns(&path_str);
				params.extend([sea_orm::Value::from(exact), like_pattern.into()]);
				(
					"JOIN directory_paths dp ON dp.entry_id = e.parent_id",
					"AND (dp.path = ? OR dp.path LIKE ? ESCAPE '\\')",
				)
			}
			_ => ("", ""),
		};
		params.push(((FTS_MATCH_CAP as usize - results.len()) as i64).into());
		let sql = format!("SELECT e.id FROM entries e {join} WHERE {predicate} {scope} LIMIT ?");
		let rows = db
			.query_all_raw(Statement::from_sql_and_values(
				db.get_database_backend(),
				&sql,
				params,
			))
			.await?;
		let seen: HashSet<i32> = results.iter().map(|(id, _)| *id).collect();
		for row in rows {
			let entry_id: i32 = row.try_get("", "id")?;
			if !seen.contains(&entry_id) {
				results.push((entry_id, 0.0));
			}
		}
		Ok(())
	}

	/// Check if an entry passes additional (non-text) filters
	async fn passes_additional_filters(
		&self,
		entry_model: &entry::Model,
		db: &DatabaseConnection,
	) -> QueryResult<bool> {
		// File type filter
		if let Some(file_types) = &self.input.filters.file_types {
			if !file_types.is_empty() {
				if let Some(ref extension) = entry_model.extension {
					if !file_types
						.iter()
						.any(|file_type| file_type.eq_ignore_ascii_case(extension))
					{
						return Ok(false);
					}
				} else {
					return Ok(false);
				}
			}
		}

		// Date range filter
		if let Some(date_range) = &self.input.filters.date_range {
			let date_to_check = match date_range.field {
				crate::ops::search::input::DateField::CreatedAt => Some(entry_model.created_at),
				crate::ops::search::input::DateField::ModifiedAt => Some(entry_model.modified_at),
				crate::ops::search::input::DateField::AccessedAt => entry_model.accessed_at,
				crate::ops::search::input::DateField::IndexedAt => entry_model.indexed_at,
			};

			if let Some(date) = date_to_check {
				if let Some(start) = date_range.start {
					if date < start {
						return Ok(false);
					}
				}
				if let Some(end) = date_range.end {
					if date > end {
						return Ok(false);
					}
				}
			}
		}

		// Size range filter
		if let Some(size_range) = &self.input.filters.size_range {
			if let Some(min) = size_range.min {
				if (entry_model.size as u64) < min {
					return Ok(false);
				}
			}
			if let Some(max) = size_range.max {
				if (entry_model.size as u64) > max {
					return Ok(false);
				}
			}
		}

		// Content type filter uses the canonical kind assigned to content identity.
		if let Some(content_types) = &self.input.filters.content_types {
			if !content_types.is_empty() {
				let kind = match entry_model.content_id {
					Some(content_id) => self.get_content_kind_for_entry(content_id, db).await,
					None => None,
				};
				if !kind.is_some_and(|kind| content_types.contains(&kind)) {
					return Ok(false);
				}
			}
		}

		// Location filter
		if let Some(locations) = &self.input.filters.locations {
			if !locations.is_empty() {
				// Check if entry belongs to one of the specified locations
				if let Ok(Some(location)) = crate::infra::db::entities::location::Entity::find()
					.filter(
						crate::infra::db::entities::location::Column::EntryId.eq(entry_model.id),
					)
					.one(db)
					.await
				{
					if !locations.contains(&location.uuid) {
						return Ok(false);
					}
				} else {
					return Ok(false);
				}
			}
		}

		Ok(true)
	}

	/// Extract text highlights from FTS5 results
	pub fn extract_highlights(
		&self,
		query: &str,
		name: &str,
		extension: &Option<String>,
	) -> Vec<crate::ops::search::output::TextHighlight> {
		let mut highlights = Vec::new();

		// Highlight matches in filename
		let name_lower = name.to_lowercase();
		let query_lower = query.replace('*', "").to_lowercase();

		if let Some(start) = name_lower.find(&query_lower) {
			highlights.push(crate::ops::search::output::TextHighlight {
				field: "name".to_string(),
				text: name.to_string(),
				start,
				end: start + query_lower.len(),
			});
		}

		// Highlight matches in extension
		if let Some(ref ext) = extension {
			let ext_lower = ext.to_lowercase();
			if let Some(start) = ext_lower.find(&query_lower) {
				highlights.push(crate::ops::search::output::TextHighlight {
					field: "extension".to_string(),
					text: ext.clone(),
					start,
					end: start + query_lower.len(),
				});
			}
		}

		highlights
	}

	/// Execute search and return File objects with joined data
	/// This method uses SQL joins to efficiently load all related data in one query
	pub async fn execute_with_files(
		&self,
		db: &DatabaseConnection,
	) -> QueryResult<Vec<EnhancedFileSearchResult>> {
		let entry_results = self.search_page(db, None).await?.results;

		if entry_results.is_empty() {
			return Ok(Vec::new());
		}

		// Convert to enhanced results (already have File objects)
		let enhanced_results = entry_results
			.into_iter()
			.map(|result| EnhancedFileSearchResult {
				file: result.file,
				score: result.score,
				score_breakdown: result.score_breakdown,
				highlights: result.highlights,
				matched_content: result.matched_content,
			})
			.collect();

		Ok(enhanced_results)
	}

	/// Determine which index type to use for this search
	async fn determine_index_type(
		&self,
		context: &Arc<CoreContext>,
		db: &DatabaseConnection,
	) -> QueryResult<crate::ops::search::IndexType> {
		use crate::ops::search::IndexType;

		match &self.input.scope {
			SearchScope::Path { path } => {
				// Check if location has IndexMode::None
				if let Some(should_use_ephemeral) = self.check_location_index_mode(path, db).await {
					if should_use_ephemeral {
						return Ok(IndexType::Ephemeral);
					}
				}

				// Try to find path in database
				match self.find_parent_directory(path, db).await {
					Ok(_) => Ok(IndexType::Persistent),
					Err(_) => {
						// Path not indexed - check if ephemeral cache has it
						let cache = context.ephemeral_cache();
						let local_path = match path {
							WingPath::Physical { path, .. } => path.clone(),
							_ => return Ok(IndexType::Persistent), // Default to persistent for non-physical
						};

						if cache.is_indexed(&local_path) {
							Ok(IndexType::Ephemeral)
						} else {
							// Not indexed anywhere yet - will use ephemeral
							// (directory listing would trigger indexing here)
							tracing::debug!(
								"Path not in any index, defaulting to ephemeral: {}",
								local_path.display()
							);
							Ok(IndexType::Ephemeral)
						}
					}
				}
			}
			SearchScope::Location { .. } => {
				// Locations are always persistent (by definition)
				Ok(IndexType::Persistent)
			}
			SearchScope::Library => {
				// Global search only searches persistent
				Ok(IndexType::Persistent)
			}
		}
	}

	/// Check if a location has IndexMode::None (should use ephemeral)
	async fn check_location_index_mode(
		&self,
		path: &WingPath,
		db: &DatabaseConnection,
	) -> Option<bool> {
		use crate::infra::db::entities::location;

		match path {
			WingPath::Physical {
				device_slug: _,
				path,
			} => {
				// Find the innermost location whose root contains this path. Compare
				// whole path components: `/docs` does not contain `/docs-archive`.
				let mut innermost: Option<(usize, bool)> = None;
				if let Ok(locations) = location::Entity::find().all(db).await {
					for loc in locations {
						// Get the location's root path
						if let Some(entry_id) = loc.entry_id {
							if let Ok(Some(dir_path)) =
								directory_paths::Entity::find_by_id(entry_id).one(db).await
							{
								let root = std::path::Path::new(&dir_path.path);
								if path.starts_with(root) {
									let depth = root.components().count();
									if innermost.is_none_or(|(deepest, _)| depth > deepest) {
										// Check if index_mode is "none"
										innermost = Some((depth, loc.index_mode == "none"));
									}
								}
							}
						}
					}
				}
				innermost.map(|(_, not_indexed)| not_indexed)
			}
			_ => None,
		}
	}

	/// Find parent directory entry for a given path
	async fn find_parent_directory(
		&self,
		path: &WingPath,
		db: &DatabaseConnection,
	) -> QueryResult<entry::Model> {
		match path {
			WingPath::Physical { path, .. } => {
				// Get the directory path string
				let path_str = path.to_string_lossy().to_string();

				// Look up in directory_paths table
				let dir_path = directory_paths::Entity::find()
					.filter(directory_paths::Column::Path.eq(&path_str))
					.one(db)
					.await?;

				if let Some(dir_path) = dir_path {
					// Get the entry
					let entry = entry::Entity::find_by_id(dir_path.entry_id)
						.one(db)
						.await?
						.ok_or_else(|| {
							QueryError::Internal("Entry not found for directory path".to_string())
						})?;

					Ok(entry)
				} else {
					Err(QueryError::Internal(
						"Path not found in database".to_string(),
					))
				}
			}
			_ => Err(QueryError::Internal(
				"Only physical paths supported for directory lookup".to_string(),
			)),
		}
	}

	/// Execute search using ephemeral index
	async fn execute_ephemeral_search(
		&self,
		context: Arc<CoreContext>,
		library: &crate::library::Library,
		search_id: Uuid,
		start_time: std::time::Instant,
	) -> QueryResult<FileSearchOutput> {
		let path = match &self.input.scope {
			SearchScope::Path { path } => path,
			_ => {
				return Err(QueryError::Internal(
					"Ephemeral search requires Path scope".to_string(),
				))
			}
		};

		let cache = context.ephemeral_cache();
		let lookup =
			crate::ops::indexing::ephemeral::DatabaseUuidLookup::new(library.db().conn().clone());
		let page = crate::ops::search::ephemeral_search::search_ephemeral_index(
			&self.input.query,
			path,
			&self.input.filters,
			&self.input.pagination,
			&self.input.sort,
			cache,
			context.file_type_registry(),
			library.id(),
			&lookup,
		)
		.await?;

		let execution_time = start_time.elapsed().as_millis() as u64;

		Ok(FileSearchOutput::new_ephemeral(
			page,
			search_id,
			execution_time,
		))
	}

	/// Find all entry IDs that are tagged with the given tag UUID.
	/// Handles both entry-scoped and content-scoped user_metadata.
	async fn find_entry_ids_for_tag(
		&self,
		db: &DatabaseConnection,
		tag_uuid: Uuid,
	) -> QueryResult<Vec<i32>> {
		use crate::infra::db::entities::{
			content_identity::Entity as ContentIdentity, entry::Entity as Entry,
			tag::Entity as Tag, user_metadata::Entity as UserMetadata,
			user_metadata_tag::Entity as UserMetadataTag,
		};

		// 1. Find tag by UUID
		let Some(tag_model) = Tag::find()
			.filter(tag::Column::Uuid.eq(tag_uuid))
			.one(db)
			.await?
		else {
			return Ok(vec![]);
		};

		// 2. Find all user_metadata_tag records for this tag
		let umt_records = UserMetadataTag::find()
			.filter(user_metadata_tag::Column::TagId.eq(tag_model.id))
			.all(db)
			.await?;

		if umt_records.is_empty() {
			return Ok(vec![]);
		}

		let um_ids: Vec<i32> = umt_records.iter().map(|r| r.user_metadata_id).collect();

		// 3. Fetch all user_metadata records in batch
		let um_records = UserMetadata::find()
			.filter(user_metadata::Column::Id.is_in(um_ids))
			.all(db)
			.await?;

		let entry_uuids: Vec<Uuid> = um_records.iter().filter_map(|um| um.entry_uuid).collect();
		let ci_uuids: Vec<Uuid> = um_records
			.iter()
			.filter_map(|um| um.content_identity_uuid)
			.collect();

		let mut entry_ids: HashSet<i32> = HashSet::new();

		// 4a. Entries directly linked via entry_uuid
		if !entry_uuids.is_empty() {
			let entries = Entry::find()
				.filter(entry::Column::Uuid.is_in(entry_uuids))
				.all(db)
				.await?;
			entry_ids.extend(entries.iter().map(|e| e.id));
		}

		// 4b. Entries linked via content_identity_uuid
		if !ci_uuids.is_empty() {
			let cis = ContentIdentity::find()
				.filter(content_identity::Column::Uuid.is_in(ci_uuids.into_iter().map(Some)))
				.all(db)
				.await?;
			if !cis.is_empty() {
				let ci_ids: Vec<i32> = cis.iter().map(|ci| ci.id).collect();
				let entries = Entry::find()
					.filter(entry::Column::ContentId.is_in(ci_ids.into_iter().map(Some)))
					.all(db)
					.await?;
				entry_ids.extend(entries.iter().map(|e| e.id));
			}
		}

		Ok(entry_ids.into_iter().collect())
	}

	async fn tag_candidates(&self, db: &DatabaseConnection) -> QueryResult<TagCandidates> {
		let Some(filter) = &self.input.filters.tags else {
			return Ok(TagCandidates::default());
		};
		let (include, exclude) = self.resolve_tag_filter(db, filter).await?;
		Ok(TagCandidates {
			include: include.map(|ids| ids.into_iter().collect()),
			exclude: exclude.into_iter().collect(),
		})
	}

	/// Resolve a TagFilter to (include_ids, exclude_ids) entry ID lists.
	/// include_ids = None means no include constraint.
	/// include_ids = Some(ids) means the entry must be in this set (AND logic across tags).
	async fn resolve_tag_filter(
		&self,
		db: &DatabaseConnection,
		tag_filter: &crate::ops::search::input::TagFilter,
	) -> QueryResult<(Option<Vec<i32>>, Vec<i32>)> {
		// Include: AND logic — entry must have ALL listed tags (intersection)
		let include_ids = if !tag_filter.include.is_empty() {
			let mut result_set: Option<HashSet<i32>> = None;
			for tag_uuid in &tag_filter.include {
				let ids: HashSet<i32> = self
					.find_entry_ids_for_tag(db, *tag_uuid)
					.await?
					.into_iter()
					.collect();
				result_set = Some(match result_set {
					None => ids,
					Some(existing) => existing.intersection(&ids).copied().collect(),
				});
			}
			Some(result_set.unwrap_or_default().into_iter().collect())
		} else {
			None
		};

		// Exclude: OR logic — entry must have NONE of the listed tags (union)
		let mut exclude_ids: HashSet<i32> = HashSet::new();
		for tag_uuid in &tag_filter.exclude {
			let ids = self.find_entry_ids_for_tag(db, *tag_uuid).await?;
			exclude_ids.extend(ids);
		}

		Ok((include_ids, exclude_ids.into_iter().collect()))
	}
}

crate::register_library_query!(FileSearchQuery, "search.files");

#[derive(Default)]
pub(super) struct TagCandidates {
	include: Option<HashSet<i32>>,
	exclude: HashSet<i32>,
}

impl TagCandidates {
	// Keep enough SQLite parameters free for the scope and model predicates.
	pub(super) fn selective_ids(&self) -> Option<Vec<i32>> {
		self.include
			.as_ref()
			.filter(|ids| ids.len() <= 512)
			.map(|ids| ids.difference(&self.exclude).copied().collect())
	}

	pub(super) fn accepts(&self, id: i32) -> bool {
		self.include.as_ref().is_none_or(|ids| ids.contains(&id)) && !self.exclude.contains(&id)
	}
}

#[cfg(test)]
mod candidate_tests {
	use super::*;

	#[test]
	fn selective_sql_preserves_exclusion_and_falls_back_for_large_sets() {
		let mut tags = TagCandidates::default();
		assert_eq!(tags.selective_ids(), None);
		tags.include = Some(HashSet::from([1, 2]));
		tags.exclude = HashSet::from([2]);
		assert_eq!(tags.selective_ids(), Some(vec![1]));
		tags.exclude.insert(1);
		assert_eq!(tags.selective_ids(), Some(Vec::new()));
		tags.include = Some((0..513).collect());
		assert_eq!(tags.selective_ids(), None);
		assert!(tags.accepts(512));
		assert!(!tags.accepts(2));
	}
}
