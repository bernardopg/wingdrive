//! Search facets for filtering UI

use super::output::*;
use std::collections::HashMap;
use uuid::Uuid;

/// Facet builder for search results
pub struct FacetBuilder {
	file_types: HashMap<String, u64>,
	tags: HashMap<Uuid, u64>,
	locations: HashMap<Uuid, u64>,
	date_ranges: HashMap<String, u64>,
	size_ranges: HashMap<String, u64>,
}

impl FacetBuilder {
	pub fn new() -> Self {
		Self {
			file_types: HashMap::new(),
			tags: HashMap::new(),
			locations: HashMap::new(),
			date_ranges: HashMap::new(),
			size_ranges: HashMap::new(),
		}
	}

	/// Add a result to the facet counts
	pub fn add_result(&mut self, result: &FileSearchResult) {
		let file = &result.file;

		// Count file types
		if let Some(ref extension) = file.extension {
			*self.file_types.entry(extension.to_lowercase()).or_insert(0) += 1;
		}

		// Count date ranges
		let date_range = self.categorize_date(file.modified_at);
		*self.date_ranges.entry(date_range).or_insert(0) += 1;

		// Count size ranges
		let size_range = self.categorize_size(file.size);
		*self.size_ranges.entry(size_range).or_insert(0) += 1;
	}

	/// Build the final facets
	pub fn build(self) -> SearchFacets {
		SearchFacets {
			file_types: self.file_types,
			kinds: HashMap::new(),
			tags: self.tags,
			locations: self.locations,
			date_ranges: self.date_ranges,
			size_ranges: self.size_ranges,
		}
	}

	/// Categorize date into ranges
	fn categorize_date(&self, date: crate::timestamp::Timestamp) -> String {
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
	fn categorize_size(&self, size: u64) -> String {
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

impl Default for FacetBuilder {
	fn default() -> Self {
		Self::new()
	}
}

/// Generate search suggestions based on query and results
pub struct SuggestionGenerator {
	query: String,
	results: Vec<FileSearchResult>,
}

impl SuggestionGenerator {
	pub fn new(query: String, results: Vec<FileSearchResult>) -> Self {
		Self { query, results }
	}

	/// Generate suggestions based on the query and results
	pub fn generate(&self) -> Vec<String> {
		let mut suggestions = Vec::new();

		// Add file extension suggestions if query doesn't have one
		if !self.query.contains('.') {
			let extensions: Vec<&str> = self
				.results
				.iter()
				.filter_map(|r| r.file.extension.as_deref())
				.collect();

			let mut extension_counts: HashMap<&str, usize> = HashMap::new();
			for ext in extensions {
				*extension_counts.entry(ext).or_insert(0) += 1;
			}

			// Add most common extensions
			let mut sorted_extensions: Vec<_> = extension_counts.into_iter().collect();
			sorted_extensions.sort_by(|a, b| b.1.cmp(&a.1));

			for (ext, _) in sorted_extensions.into_iter().take(5) {
				suggestions.push(format!("{} .{}", self.query, ext));
			}
		}

		// Add common search patterns
		suggestions.extend([
			format!("{} recent", self.query),
			format!("{} large", self.query),
			format!("{} small", self.query),
			format!("{} today", self.query),
			format!("{} this week", self.query),
		]);

		suggestions
	}
}

#[cfg(test)]
pub(crate) mod facet_tests {
	use super::*;
	use crate::domain::{addressing::WingPath, file::File};
	use crate::ops::indexing::{database_storage::EntryMetadata, state::EntryKind};
	use ::time::Duration;

	pub(crate) fn result(name: &str, size: u64, age_days: i64) -> FileSearchResult {
		let path = std::path::PathBuf::from(format!("/search/{name}"));
		let metadata = EntryMetadata {
			path: path.clone(),
			kind: EntryKind::File,
			size,
			modified: None,
			accessed: None,
			created: None,
			inode: None,
			permissions: None,
			is_hidden: false,
		};
		let mut file = File::from_ephemeral(Uuid::new_v4(), &metadata, WingPath::local(path));
		file.size = size;
		file.modified_at =
			crate::timestamp::Timestamp::now() - Duration::days(age_days) - Duration::minutes(1);
		FileSearchResult {
			file,
			score: 1.0,
			score_breakdown: ScoreBreakdown::new(0.5, None, 0.5, 0.0, 0.0),
			highlights: Vec::new(),
			matched_content: None,
		}
	}

	#[test]
	fn facets_count_extensions_dates_and_sizes() {
		let mut builder = FacetBuilder::default();
		for result in [
			result("a.PDF", 10, 0),
			result("b.pdf", 2048, 3),
			result("c.jpg", 2 * 1024 * 1024, 10),
			result("d.jpg", 2 * 1024 * 1024 * 1024, 100),
			result("noext", 1, 400),
		] {
			builder.add_result(&result);
		}
		let facets = builder.build();
		assert_eq!(facets.file_types["pdf"], 2);
		assert_eq!(facets.file_types["jpg"], 2);
		assert_eq!(facets.file_types.len(), 2);
		for (range, count) in [
			("Today", 1),
			("This week", 1),
			("This month", 1),
			("This year", 1),
			("Older", 1),
		] {
			assert_eq!(facets.date_ranges[range], count, "{range}");
		}
		for (range, count) in [
			("< 1 KB", 2),
			("1 KB - 1 MB", 1),
			("1 MB - 1 GB", 1),
			("> 1 GB", 1),
		] {
			assert_eq!(facets.size_ranges[range], count, "{range}");
		}
		assert!(facets.tags.is_empty());
		assert!(facets.kinds.is_empty());
	}

	#[test]
	fn suggestions_offer_common_extensions_unless_the_query_has_one() {
		let results = vec![
			result("a.rs", 1, 0),
			result("b.rs", 1, 0),
			result("c.md", 1, 0),
		];
		let suggestions = SuggestionGenerator::new("main".into(), results.clone()).generate();
		assert_eq!(suggestions[0], "main .rs");
		assert!(suggestions.contains(&"main .md".to_string()));
		assert!(suggestions.contains(&"main this week".to_string()));
		assert_eq!(suggestions.len(), 7);

		let dotted = SuggestionGenerator::new("main.rs".into(), results).generate();
		assert_eq!(dotted.len(), 5);
		assert_eq!(dotted[0], "main.rs recent");
	}
}
