//! Output for file search operations

use crate::domain::{ContentKind, File};
use crate::ops::search::{FilterKind, IndexType};

use serde::{Deserialize, Serialize};
use specta::Type;
use std::collections::{HashMap, HashSet};
use uuid::Uuid;

/// Main output structure for file search operations
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct FileSearchOutput {
	/// Flat file array matching DirectoryListingOutput - primary field for explorer
	pub files: Vec<File>,
	/// Search results with scoring metadata - use for search-specific UI (scores, highlights)
	pub results: Vec<FileSearchResult>,
	pub total_found: u64,
	pub search_id: Uuid,
	pub facets: SearchFacets,
	pub suggestions: Vec<String>,
	pub pagination: PaginationInfo,
	pub execution_time_ms: u64,
	/// Which index type was used for this search
	pub index_type: IndexType,
	/// Which filters are available for this search type
	pub available_filters: HashSet<FilterKind>,
}

/// Individual search result
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct FileSearchResult {
	pub file: File,
	pub score: f32,
	pub score_breakdown: ScoreBreakdown,
	pub highlights: Vec<TextHighlight>,
	pub matched_content: Option<String>,
}

/// Detailed breakdown of how the score was calculated
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct ScoreBreakdown {
	pub temporal_score: f32,
	pub semantic_score: Option<f32>,
	pub metadata_score: f32,
	pub recency_boost: f32,
	pub user_preference_boost: f32,
	pub final_score: f32,
}

/// Text highlighting information
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct TextHighlight {
	pub field: String,
	pub text: String,
	pub start: usize,
	pub end: usize,
}

/// Search facets for filtering UI
#[derive(Debug, Clone, Serialize, Deserialize, Default, Type)]
pub struct SearchFacets {
	pub file_types: HashMap<String, u64>,
	/// Content kinds by their wire name, so a key can be sent back as a `content_types` value.
	pub kinds: HashMap<String, u64>,
	pub tags: HashMap<Uuid, u64>,
	pub locations: HashMap<Uuid, u64>,
	pub date_ranges: HashMap<String, u64>,
	pub size_ranges: HashMap<String, u64>,
}

/// One page of results with the accounting of the whole filtered match set:
/// the total before pagination and facets folded over every match.
#[derive(Debug, Default)]
pub struct SearchPage {
	pub results: Vec<FileSearchResult>,
	pub total: u64,
	pub facets: SearchFacets,
}

/// Pagination information
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct PaginationInfo {
	pub current_page: u32,
	pub total_pages: u32,
	pub has_next: bool,
	pub has_previous: bool,
	pub limit: u32,
	pub offset: u32,
}

/// Tag facet with count
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct TagFacetCount {
	pub tag_id: Uuid,
	pub tag_name: String,
	pub count: u64,
}

/// Location facet with count
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct LocationFacetCount {
	pub location_id: Uuid,
	pub location_name: String,
	pub count: u64,
}

/// Date range facet with count
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct DateRangeFacetCount {
	pub range: String,
	pub count: u64,
}

/// Size range facet with count
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct SizeRangeFacetCount {
	pub range: String,
	pub count: u64,
}

impl FileSearchOutput {
	/// Create a successful search output (defaults to persistent index)
	pub fn success(
		results: Vec<FileSearchResult>,
		total_found: u64,
		search_id: Uuid,
		execution_time_ms: u64,
	) -> Self {
		let facets = SearchFacets::from_results(&results);
		let pagination = PaginationInfo::new(0, 50, total_found);
		let files = results.iter().map(|r| r.file.clone()).collect();

		Self {
			files,
			results,
			total_found,
			search_id,
			facets,
			suggestions: Vec::new(),
			pagination,
			execution_time_ms,
			index_type: IndexType::Persistent,
			available_filters: HashSet::from([
				FilterKind::FileTypes,
				FilterKind::DateRange,
				FilterKind::SizeRange,
				FilterKind::ContentTypes,
				FilterKind::Tags,
				FilterKind::Locations,
			]),
		}
	}

	/// Create search output for ephemeral index results
	pub fn new_ephemeral(page: SearchPage, search_id: Uuid, execution_time_ms: u64) -> Self {
		let SearchPage {
			results,
			total: total_found,
			facets,
		} = page;
		let pagination = PaginationInfo::new(0, 200, total_found);
		let files = results.iter().map(|r| r.file.clone()).collect();

		Self {
			files,
			results,
			total_found,
			search_id,
			facets,
			suggestions: Vec::new(),
			pagination,
			execution_time_ms,
			index_type: IndexType::Ephemeral,
			available_filters: HashSet::from([
				FilterKind::FileTypes,
				FilterKind::DateRange,
				FilterKind::SizeRange,
				FilterKind::ContentTypes,
			]),
		}
	}

	/// Create search output for persistent index results
	pub fn new_persistent(page: SearchPage, search_id: Uuid, execution_time_ms: u64) -> Self {
		let SearchPage {
			results,
			total: total_found,
			facets,
		} = page;
		let pagination = PaginationInfo::new(0, 1000, total_found);
		let files = results.iter().map(|r| r.file.clone()).collect();

		Self {
			files,
			results,
			total_found,
			search_id,
			facets,
			suggestions: Vec::new(),
			pagination,
			execution_time_ms,
			index_type: IndexType::Persistent,
			available_filters: HashSet::from([
				FilterKind::FileTypes,
				FilterKind::DateRange,
				FilterKind::SizeRange,
				FilterKind::ContentTypes,
				FilterKind::Tags,
				FilterKind::Locations,
			]),
		}
	}

	/// Create an empty search output
	pub fn empty(query: &str) -> Self {
		Self {
			files: Vec::new(),
			results: Vec::new(),
			total_found: 0,
			search_id: Uuid::new_v4(),
			facets: SearchFacets::default(),
			suggestions: Self::generate_suggestions(query),
			pagination: PaginationInfo::new(0, 50, 0),
			execution_time_ms: 0,
			index_type: IndexType::Persistent,
			available_filters: HashSet::new(),
		}
	}

	/// Generate search suggestions based on query
	fn generate_suggestions(query: &str) -> Vec<String> {
		let mut suggestions = Vec::new();

		// Add common file extensions if query doesn't have one
		if !query.contains('.') {
			suggestions.extend([
				format!("{} .pdf", query),
				format!("{} .jpg", query),
				format!("{} .mp4", query),
				format!("{} .txt", query),
			]);
		}

		// Add common search patterns
		suggestions.extend([
			format!("{} recent", query),
			format!("{} large", query),
			format!("{} small", query),
		]);

		suggestions
	}

	/// Add highlights to results
	pub fn with_highlights(mut self, highlights: HashMap<Uuid, Vec<TextHighlight>>) -> Self {
		for result in &mut self.results {
			if let Some(result_highlights) = highlights.get(&result.file.id) {
				result.highlights = result_highlights.clone();
			}
		}
		self
	}

	/// Add matched content to results
	pub fn with_matched_content(mut self, content: HashMap<Uuid, String>) -> Self {
		for result in &mut self.results {
			if let Some(matched) = content.get(&result.file.id) {
				result.matched_content = Some(matched.clone());
			}
		}
		self
	}
}

impl SearchFacets {
	/// Generate facets from search results
	pub fn from_results(results: &[FileSearchResult]) -> Self {
		let mut facets = Self::default();
		for result in results {
			let file = &result.file;
			facets.add(
				file.extension.as_deref(),
				file.content_kind,
				file.size,
				file.modified_at,
			);
		}
		facets
	}

	/// Count one match. Callers fold every filtered match before paging, so a
	/// count describes the whole match set rather than one page.
	pub fn add(
		&mut self,
		extension: Option<&str>,
		kind: ContentKind,
		size: u64,
		modified_at: crate::timestamp::Timestamp,
	) {
		if let Some(extension) = extension {
			*self.file_types.entry(extension.to_lowercase()).or_insert(0) += 1;
		}

		let kind = serde_json::to_value(kind)
			.ok()
			.and_then(|value| value.as_str().map(str::to_owned))
			.unwrap_or_else(|| "unknown".to_string());
		*self.kinds.entry(kind).or_insert(0) += 1;

		*self
			.date_ranges
			.entry(Self::categorize_date(modified_at))
			.or_insert(0) += 1;
		*self
			.size_ranges
			.entry(Self::categorize_size(size))
			.or_insert(0) += 1;
	}

	/// Categorize date into ranges
	fn categorize_date(date: crate::timestamp::Timestamp) -> String {
		let now = crate::timestamp::Timestamp::now();
		let diff = now - date;

		if diff.whole_days() < 1 {
			"Today".to_string()
		} else if diff.whole_days() < 7 {
			"This week".to_string()
		} else if diff.whole_days() < 30 {
			"This month".to_string()
		} else if diff.whole_days() < 365 {
			"This year".to_string()
		} else {
			"Older".to_string()
		}
	}

	/// Categorize size into ranges
	fn categorize_size(size: u64) -> String {
		if size < 1024 {
			"< 1 KB".to_string()
		} else if size < 1024 * 1024 {
			"1 KB - 1 MB".to_string()
		} else if size < 1024 * 1024 * 1024 {
			"1 MB - 1 GB".to_string()
		} else {
			"> 1 GB".to_string()
		}
	}
}

impl PaginationInfo {
	/// Create pagination info
	pub fn new(offset: u32, limit: u32, total: u64) -> Self {
		let current_page = offset / limit;
		let total_pages = ((total as f64) / (limit as f64)).ceil() as u32;
		let has_next = total_pages > 0 && current_page < total_pages - 1;
		let has_previous = current_page > 0;

		Self {
			current_page,
			total_pages,
			has_next,
			has_previous,
			limit,
			offset,
		}
	}
}

impl ScoreBreakdown {
	/// Create a new score breakdown
	pub fn new(
		temporal_score: f32,
		semantic_score: Option<f32>,
		metadata_score: f32,
		recency_boost: f32,
		user_preference_boost: f32,
	) -> Self {
		let final_score = temporal_score
			+ semantic_score.unwrap_or(0.0)
			+ metadata_score
			+ recency_boost
			+ user_preference_boost;

		Self {
			temporal_score,
			semantic_score,
			metadata_score,
			recency_boost,
			user_preference_boost,
			final_score,
		}
	}
}

// ============================================================================
// File-based search output (new enhanced version)
// ============================================================================

/// Enhanced search output that returns File objects instead of Entry objects
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct EnhancedFileSearchOutput {
	pub results: Vec<EnhancedFileSearchResult>,
	pub total_found: u64,
	pub search_id: Uuid,
	pub facets: SearchFacets,
	pub suggestions: Vec<String>,
	pub pagination: PaginationInfo,
	pub execution_time_ms: u64,
	pub index_type: IndexType,
	pub available_filters: HashSet<FilterKind>,
}

/// Enhanced search result with File object
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct EnhancedFileSearchResult {
	pub file: File,
	pub score: f32,
	pub score_breakdown: ScoreBreakdown,
	pub highlights: Vec<TextHighlight>,
	pub matched_content: Option<String>,
}

impl EnhancedFileSearchOutput {
	/// Create a successful search output
	pub fn success(
		results: Vec<EnhancedFileSearchResult>,
		total_found: u64,
		search_id: Uuid,
		execution_time_ms: u64,
	) -> Self {
		Self {
			results,
			total_found,
			search_id,
			facets: SearchFacets::default(),
			suggestions: Vec::new(),
			pagination: PaginationInfo {
				current_page: 1,
				total_pages: 1,
				has_next: false,
				has_previous: false,
				limit: 50,
				offset: 0,
			},
			execution_time_ms,
			index_type: IndexType::Persistent,
			available_filters: HashSet::from([
				FilterKind::FileTypes,
				FilterKind::DateRange,
				FilterKind::SizeRange,
				FilterKind::ContentTypes,
				FilterKind::Tags,
				FilterKind::Locations,
			]),
		}
	}

	/// Convert from the legacy Entry-based output
	pub fn from_legacy_output(
		legacy_output: FileSearchOutput,
		files: Vec<File>,
	) -> Result<Self, String> {
		if legacy_output.results.len() != files.len() {
			return Err(format!(
				"Mismatch between search results ({}) and files ({})",
				legacy_output.results.len(),
				files.len()
			));
		}

		let enhanced_results = legacy_output
			.results
			.into_iter()
			.zip(files.into_iter())
			.map(|(legacy_result, file)| EnhancedFileSearchResult {
				file,
				score: legacy_result.score,
				score_breakdown: legacy_result.score_breakdown,
				highlights: legacy_result.highlights,
				matched_content: legacy_result.matched_content,
			})
			.collect();

		Ok(Self {
			results: enhanced_results,
			total_found: legacy_output.total_found,
			search_id: legacy_output.search_id,
			facets: legacy_output.facets,
			suggestions: legacy_output.suggestions,
			pagination: legacy_output.pagination,
			execution_time_ms: legacy_output.execution_time_ms,
			index_type: legacy_output.index_type,
			available_filters: legacy_output.available_filters,
		})
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::ops::search::facets::facet_tests::result;

	#[test]
	fn pagination_reports_pages_and_neighbours() {
		let first = PaginationInfo::new(0, 50, 120);
		assert_eq!(first.current_page, 0);
		assert_eq!(first.total_pages, 3);
		assert!(first.has_next);
		assert!(!first.has_previous);

		let last = PaginationInfo::new(100, 50, 120);
		assert_eq!(last.current_page, 2);
		assert!(!last.has_next);
		assert!(last.has_previous);

		let empty = PaginationInfo::new(0, 50, 0);
		assert_eq!(empty.total_pages, 0);
		assert!(!empty.has_next);
	}

	#[test]
	fn outputs_carry_results_facets_and_index_type() {
		let results = vec![result("a.pdf", 10, 0), result("b.txt", 4096, 40)];
		let id = Uuid::new_v4();

		let output = FileSearchOutput::success(results.clone(), 2, id, 7);
		assert_eq!(output.files.len(), 2);
		assert_eq!(output.total_found, 2);
		assert_eq!(output.search_id, id);
		assert_eq!(output.execution_time_ms, 7);
		assert_eq!(output.facets.file_types["pdf"], 1);
		assert_eq!(output.pagination.limit, 50);
		assert!(matches!(output.index_type, IndexType::Persistent));
		assert!(output.available_filters.contains(&FilterKind::Tags));

		let page = || SearchPage {
			results: results.clone(),
			total: 9,
			facets: SearchFacets::from_results(&results),
		};
		let ephemeral = FileSearchOutput::new_ephemeral(page(), id, 1);
		assert!(matches!(ephemeral.index_type, IndexType::Ephemeral));
		assert_eq!(ephemeral.pagination.limit, 200);
		assert_eq!(ephemeral.total_found, 9);
		let persistent = FileSearchOutput::new_persistent(page(), id, 1);
		assert_eq!(persistent.pagination.limit, 1000);
		assert_eq!(persistent.facets.size_ranges["1 KB - 1 MB"], 1);

		let empty = FileSearchOutput::empty("cat");
		assert!(empty.results.is_empty());
		assert!(empty.suggestions.contains(&"cat .pdf".to_string()));
		assert_eq!(empty.suggestions.len(), 7);
		assert_eq!(FileSearchOutput::empty("cat.jpg").suggestions.len(), 3);
	}

	#[test]
	fn highlights_and_matched_content_attach_by_file_id() {
		let results = vec![result("a.pdf", 10, 0), result("b.txt", 10, 0)];
		let first = results[0].file.id;
		let output = FileSearchOutput::success(results, 2, Uuid::new_v4(), 0)
			.with_highlights(HashMap::from([(
				first,
				vec![TextHighlight {
					field: "name".into(),
					text: "a".into(),
					start: 0,
					end: 1,
				}],
			)]))
			.with_matched_content(HashMap::from([(first, "match".to_string())]));
		assert_eq!(output.results[0].highlights.len(), 1);
		assert_eq!(output.results[0].matched_content.as_deref(), Some("match"));
		assert!(output.results[1].highlights.is_empty());
		assert_eq!(output.results[1].matched_content, None);
	}

	#[test]
	fn legacy_outputs_convert_only_with_matching_files() {
		let results = vec![result("a.pdf", 10, 0)];
		let files: Vec<_> = results.iter().map(|r| r.file.clone()).collect();
		let legacy = FileSearchOutput::success(results, 1, Uuid::new_v4(), 3);
		let enhanced = EnhancedFileSearchOutput::from_legacy_output(legacy.clone(), files).unwrap();
		assert_eq!(enhanced.results.len(), 1);
		assert_eq!(enhanced.total_found, 1);
		assert_eq!(enhanced.execution_time_ms, 3);
		assert!(EnhancedFileSearchOutput::from_legacy_output(legacy, Vec::new()).is_err());

		let direct = EnhancedFileSearchOutput::success(Vec::new(), 0, Uuid::new_v4(), 0);
		assert_eq!(direct.pagination.current_page, 1);
		assert!(direct.available_filters.contains(&FilterKind::Locations));
	}

	#[test]
	fn score_breakdown_sums_its_parts() {
		let breakdown = ScoreBreakdown::new(0.5, Some(0.25), 0.1, 0.1, 0.05);
		assert!((breakdown.final_score - 1.0).abs() < 1e-6);
		let no_semantic = ScoreBreakdown::new(0.5, None, 0.0, 0.0, 0.0);
		assert!((no_semantic.final_score - 0.5).abs() < 1e-6);
	}
}
