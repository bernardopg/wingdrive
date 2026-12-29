//! Search result sorting utilities

use super::input::*;
use sea_orm::{ColumnTrait, Order, QueryOrder};

/// Sort builder for search queries
pub struct SortBuilder {
	order: Vec<(String, Order)>,
}

impl SortBuilder {
	pub fn new() -> Self {
		Self { order: Vec::new() }
	}

	pub fn build(self) -> Vec<(String, Order)> {
		self.order
	}

	/// Apply sorting based on sort options
	pub fn apply_sort(mut self, sort: &SortOptions) -> Self {
		let direction = match sort.direction {
			SortDirection::Asc => Order::Asc,
			SortDirection::Desc => Order::Desc,
		};

		match sort.field {
			SortField::Relevance => {
				// For relevance, we'll sort by a combination of factors
				// This is a placeholder - actual relevance scoring would be more complex
				self.order.push(("modified_at".to_string(), Order::Desc));
			}
			SortField::Name => {
				self.order.push(("name".to_string(), direction));
			}
			SortField::Size => {
				self.order.push(("size".to_string(), direction));
			}
			SortField::ModifiedAt => {
				self.order.push(("modified_at".to_string(), direction));
			}
			SortField::CreatedAt => {
				self.order.push(("created_at".to_string(), direction));
			}
			SortField::IndexedAt => {
				self.order.push(("indexed_at".to_string(), direction));
			}
			SortField::Type => {
				self.order.push(("is_folder".to_string(), Order::Desc));
				self.order.push(("extension".to_string(), direction));
				self.order.push(("name".to_string(), Order::Asc));
			}
		}

		self
	}

	/// Add secondary sort by name
	pub fn secondary_by_name(mut self) -> Self {
		self.order.push(("name".to_string(), Order::Asc));
		self
	}
}

impl Default for SortBuilder {
	fn default() -> Self {
		Self::new()
	}
}

/// Calculate relevance score for search results
pub struct RelevanceCalculator {
	query: String,
}

impl RelevanceCalculator {
	pub fn new(query: String) -> Self {
		Self { query }
	}

	/// Calculate relevance score for a filename
	pub fn calculate_filename_score(&self, filename: &str) -> f32 {
		let query_lower = self.query.to_lowercase();
		let filename_lower = filename.to_lowercase();

		// Exact match gets highest score
		if filename_lower == query_lower {
			return 1.0;
		}

		// Starts with query gets high score
		if filename_lower.starts_with(&query_lower) {
			return 0.9;
		}

		// Contains query gets medium score
		if filename_lower.contains(&query_lower) {
			return 0.7;
		}

		// Word boundary match gets lower score
		let words: Vec<&str> = filename_lower.split_whitespace().collect();
		let query_words: Vec<&str> = query_lower.split_whitespace().collect();

		let mut score = 0.0;
		for query_word in &query_words {
			for filename_word in &words {
				if filename_word.starts_with(query_word) {
					score += 0.5;
				} else if filename_word.contains(query_word) {
					score += 0.3;
				}
			}
		}

		// Normalize score
		if !query_words.is_empty() {
			score / query_words.len() as f32
		} else {
			0.0
		}
	}

	/// Calculate recency boost based on modification time
	pub fn calculate_recency_boost(&self, modified_at: crate::timestamp::Timestamp) -> f32 {
		let now = crate::timestamp::Timestamp::now();
		let diff = now - modified_at;

		// Boost decreases over time
		if diff.whole_days() < 1 {
			0.2 // Recent files get 20% boost
		} else if diff.whole_days() < 7 {
			0.1 // This week gets 10% boost
		} else if diff.whole_days() < 30 {
			0.05 // This month gets 5% boost
		} else {
			0.0 // Older files get no boost
		}
	}

	/// Calculate user preference boost (placeholder)
	pub fn calculate_user_preference_boost(&self, _entry_id: i32) -> f32 {
		// TODO: Implement based on user behavior, favorites, etc.
		0.0
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use ::time::Duration;

	#[test]
	fn sort_options_map_to_columns_and_directions() {
		let cases = [
			(SortField::Name, SortDirection::Asc, "name", Order::Asc),
			(SortField::Size, SortDirection::Desc, "size", Order::Desc),
			(
				SortField::ModifiedAt,
				SortDirection::Asc,
				"modified_at",
				Order::Asc,
			),
			(
				SortField::CreatedAt,
				SortDirection::Desc,
				"created_at",
				Order::Desc,
			),
			(
				SortField::IndexedAt,
				SortDirection::Asc,
				"indexed_at",
				Order::Asc,
			),
			// Relevance always puts the newest first.
			(
				SortField::Relevance,
				SortDirection::Asc,
				"modified_at",
				Order::Desc,
			),
		];
		for (field, direction, column, order) in cases {
			let built = SortBuilder::default()
				.apply_sort(&SortOptions { field, direction })
				.secondary_by_name()
				.build();
			assert_eq!(built.len(), 2);
			assert_eq!(built[0].0, column);
			assert_eq!(built[0].1, order);
			assert_eq!(built[1], ("name".to_string(), Order::Asc));
		}
	}

	/// Both directions keep the folders on top and the names in order.
	#[test]
	fn the_type_groups_by_extension() {
		for direction in [SortDirection::Asc, SortDirection::Desc] {
			let order = match direction {
				SortDirection::Asc => Order::Asc,
				SortDirection::Desc => Order::Desc,
			};
			let field = SortField::Type;
			let built = SortBuilder::new()
				.apply_sort(&SortOptions { field, direction })
				.build();
			assert_eq!(
				built,
				[
					("is_folder".to_string(), Order::Desc),
					("extension".to_string(), order),
					("name".to_string(), Order::Asc),
				]
			);
		}
	}

	#[test]
	fn filename_scores_rank_exact_prefix_substring_and_word_matches() {
		let calc = RelevanceCalculator::new("Report".into());
		assert_eq!(calc.calculate_filename_score("report"), 1.0);
		assert_eq!(calc.calculate_filename_score("Report 2024.pdf"), 0.9);
		assert_eq!(calc.calculate_filename_score("final-report.pdf"), 0.7);
		assert_eq!(calc.calculate_filename_score("summary.pdf"), 0.0);

		let words = RelevanceCalculator::new("tax inv".into());
		// "tax" prefixes one word and "inv" sits inside another.
		let score = words.calculate_filename_score("taxes 2024 reinvoice");
		assert!((score - 0.4).abs() < 1e-6, "{score}");
		assert_eq!(
			RelevanceCalculator::new("   ".into()).calculate_filename_score("a b"),
			0.0
		);
		assert_eq!(
			RelevanceCalculator::new("".into()).calculate_user_preference_boost(1),
			0.0
		);
	}

	#[test]
	fn recency_boost_shrinks_with_age() {
		let calc = RelevanceCalculator::new("x".into());
		let now = crate::timestamp::Timestamp::now();
		assert_eq!(calc.calculate_recency_boost(now), 0.2);
		assert_eq!(calc.calculate_recency_boost(now - Duration::days(3)), 0.1);
		assert_eq!(calc.calculate_recency_boost(now - Duration::days(20)), 0.05);
		assert_eq!(calc.calculate_recency_boost(now - Duration::days(60)), 0.0);
	}
}
