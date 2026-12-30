//! Ephemeral index search implementation
//!
//! This module provides search functionality for the in-memory ephemeral index,
//! enabling search in unindexed locations and external drives.

use super::input::{SortDirection, SortField, SortOptions};
use crate::domain::{File, WingPath};
use crate::filetype::FileTypeRegistry;
use crate::infra::query::QueryError;
use crate::ops::indexing::database_storage::EntryMetadata;
use crate::ops::indexing::ephemeral::EphemeralIndexCache;
use crate::ops::indexing::state::EntryKind;
use crate::ops::search::input::{DateField, PaginationOptions, SearchFilters};
use crate::ops::search::output::{FileSearchResult, ScoreBreakdown, SearchFacets, SearchPage};
use std::cmp::Ordering;
use std::path::PathBuf;
use uuid::Uuid;

/// Most results one ephemeral page serves, whatever limit the caller asks for.
const EPHEMERAL_PAGE_CAP: usize = 200;

/// Search the ephemeral index for files matching the query
///
/// `lookup` resolves UUIDs that are neither in the index nor in the library's
/// persistent overlay — typically for indexes restored from snapshots, where
/// no reconciliation pass has run yet.
pub async fn search_ephemeral_index(
	query: &str,
	path_scope: &WingPath,
	filters: &SearchFilters,
	pagination: &PaginationOptions,
	sort: &SortOptions,
	cache: &EphemeralIndexCache,
	file_type_registry: &FileTypeRegistry,
	library_id: Uuid,
	lookup: &dyn crate::ops::indexing::ephemeral::PersistentUuidLookup,
) -> Result<SearchPage, QueryError> {
	// Get local path from WingPath
	let local_path = match path_scope {
		WingPath::Physical { path, .. } => path.clone(),
		_ => {
			return Ok(SearchPage::default()); // Only physical paths supported for ephemeral
		}
	};

	// Get ephemeral index (use get_for_search to check parent paths)
	let index_arc = cache
		.get_for_search(&local_path)
		.ok_or_else(|| QueryError::Internal("Ephemeral index not found".to_string()))?;

	// Perform name-based search with read lock
	let matching_paths = {
		let index = index_arc.read().await;

		if query.is_empty() {
			// Empty query: return all files in scope
			index.list_directory(&local_path).unwrap_or_default()
		} else {
			// Every name containing the query, as the indexed search returns:
			// stopping at exact or prefix hits hid the rest (`test` found
			// `testcase.txt` but not `my_test_data.txt`). Ranking puts exact and
			// prefix matches first.
			let query_lower = query.to_lowercase();
			let paths = if let Some(expr) = super::expression::Expression::parse(query)? {
				index
					.find_containing("")
					.into_iter()
					.filter(|path| {
						path.file_name()
							.is_some_and(|n| expr.matches(&n.to_string_lossy()))
					})
					.collect()
			} else {
				index.find_containing(&query_lower)
			};
			tracing::debug!("Total paths before scope filter: {}", paths.len());
			tracing::debug!("Scope path: {:?}", local_path);

			// Filter to only paths within scope
			let filtered: Vec<PathBuf> = paths
				.into_iter()
				.filter(|path| path.starts_with(&local_path))
				.collect();

			tracing::debug!("Paths after scope filter: {}", filtered.len());
			filtered
		}
	};

	tracing::debug!(
		"Converting {} matching paths to results",
		matching_paths.len()
	);

	// Convert to FileSearchResult with lazy UUID assignment
	// Acquire write lock once for the entire batch instead of per-entry
	let mut index = index_arc.write().await;
	let mut results = Vec::new();

	for path in matching_paths {
		if let Some(metadata) = index.get_entry_ref(&path) {
			// Apply filters
			if !passes_ephemeral_filters(&metadata, filters, file_type_registry) {
				continue;
			}

			// Get or assign UUID (lazy generation with persistent overlay/DB fallback)
			let uuid = crate::ops::indexing::ephemeral::get_or_resolve_uuid(
				&mut index, library_id, &path, lookup,
			)
			.await;

			// Build WingPath
			let wing_path = match path_scope {
				WingPath::Physical { device_slug, .. } => WingPath::Physical {
					device_slug: device_slug.clone(),
					path: path.clone(),
				},
				_ => continue,
			};

			// Get content kind
			let content_kind = index.get_content_kind(&path);

			// Convert to File
			let mut file = File::from_ephemeral(uuid, &metadata, wing_path);
			file.content_kind = content_kind;

			// Score by relevance
			let score = score_match(&file, query);

			results.push(FileSearchResult {
				file,
				score,
				score_breakdown: ScoreBreakdown::new(score, None, 0.0, 0.0, 0.0),
				highlights: Vec::new(),
				matched_content: None,
			});
		}
	}

	// Total and facets cover every filtered match; only the page is cut.
	results.sort_by(|a, b| {
		let order = match sort.field {
			SortField::Name => a.file.name.cmp(&b.file.name),
			SortField::Size => a.file.size.cmp(&b.file.size),
			SortField::CreatedAt => a.file.created_at.cmp(&b.file.created_at),
			SortField::ModifiedAt | SortField::IndexedAt => {
				a.file.modified_at.cmp(&b.file.modified_at)
			}
			SortField::Relevance => a.score.total_cmp(&b.score),
			SortField::Type => {
				return compare_types(&a.file, &b.file, &sort.direction)
					.then_with(|| a.file.id.cmp(&b.file.id))
			}
		};
		let order = if matches!(sort.direction, SortDirection::Desc) {
			order.reverse()
		} else {
			order
		};
		order.then_with(|| a.file.id.cmp(&b.file.id))
	});
	let total = results.len() as u64;
	let facets = SearchFacets::from_results(&results);
	let results = results
		.into_iter()
		.skip(pagination.offset as usize)
		.take((pagination.limit as usize).min(EPHEMERAL_PAGE_CAP))
		.collect();

	Ok(SearchPage {
		results,
		total,
		facets,
	})
}

/// The order of [`SortField::Type`], the same as `SortBuilder` gives the indexed files.
fn compare_types(a: &File, b: &File, direction: &SortDirection) -> Ordering {
	let is_file = |file: &File| file.kind != crate::domain::file::EntryKind::Directory;
	let extension = |file: &File| file.extension.as_deref().unwrap_or("").to_ascii_lowercase();
	let types = extension(a).cmp(&extension(b));
	is_file(a)
		.cmp(&is_file(b))
		.then(match direction {
			SortDirection::Asc => types,
			SortDirection::Desc => types.reverse(),
		})
		.then_with(|| a.name.cmp(&b.name))
}

/// Check if metadata passes ephemeral filters
fn passes_ephemeral_filters(
	metadata: &EntryMetadata,
	filters: &SearchFilters,
	file_type_registry: &FileTypeRegistry,
) -> bool {
	if filters.include_hidden == Some(false) && metadata.is_hidden {
		return false;
	}

	// Ignoring the filter would list these files as if the index had an answer about them.
	if filters.needs_index() {
		return false;
	}

	// As in the index, only a file has an extension and a kind of content, and an empty list is
	// no filter.
	let is_file = metadata.kind == EntryKind::File;

	// File type filter (extension)
	if let Some(types) = filters
		.file_types
		.as_ref()
		.filter(|types| !types.is_empty())
	{
		let ext = metadata
			.path
			.extension()
			.and_then(|e| e.to_str())
			.unwrap_or("");
		if !is_file
			|| !types
				.iter()
				.any(|file_type| file_type.eq_ignore_ascii_case(ext))
		{
			return false;
		}
	}

	// Size filter
	if let Some(ref range) = filters.size_range {
		let size = metadata.size;
		if let Some(min) = range.min {
			if size < min {
				return false;
			}
		}
		if let Some(max) = range.max {
			if size > max {
				return false;
			}
		}
	}

	// Date filter
	if let Some(ref range) = filters.date_range {
		let system_time_opt = match range.field {
			DateField::ModifiedAt => metadata.modified,
			DateField::CreatedAt => metadata.created,
			DateField::AccessedAt => metadata.accessed,
			DateField::IndexedAt => None,
		};
		let date = system_time_opt.map(crate::timestamp::Timestamp::from);

		// A date that is not known is in no range, as in the index.
		if let Some(start) = range.start {
			if date.is_none_or(|date| date < start) {
				return false;
			}
		}
		if let Some(end) = range.end {
			if date.is_none_or(|date| date > end) {
				return false;
			}
		}
	}

	// Content type filter (via extension using FileTypeRegistry)
	if let Some(content_types) = filters
		.content_types
		.as_ref()
		.filter(|types| !types.is_empty())
	{
		// Use FileTypeRegistry to identify content kind by extension
		let identified_kind = file_type_registry.identify_by_extension(&metadata.path);

		// Check if the identified kind matches any of the requested types
		if !is_file || !content_types.contains(&identified_kind) {
			return false;
		}
	}

	true
}

/// Score a match based on query relevance
fn score_match(file: &File, query: &str) -> f32 {
	if query.is_empty() {
		return 0.5; // Neutral score for empty queries
	}

	let name = file.name.to_lowercase();
	let query_lower = query.to_lowercase();

	// Exact match
	if name == query_lower {
		return 1.0;
	}

	// Prefix match (file starts with query)
	if name.starts_with(&query_lower) {
		return 0.9;
	}

	// Word boundary match (query matches a complete word)
	if let Some(base_name) = file.name.split('.').next() {
		if base_name.to_lowercase() == query_lower {
			return 0.85;
		}
	}

	// Contains match (query anywhere in filename)
	if name.contains(&query_lower) {
		// Score higher if query is near the beginning
		if let Some(pos) = name.find(&query_lower) {
			let pos_score = 1.0 - (pos as f32 / name.len() as f32);
			return 0.5 + (pos_score * 0.3);
		}
		return 0.5;
	}

	// Weak match (shouldn't happen with find_containing, but just in case)
	0.1
}
