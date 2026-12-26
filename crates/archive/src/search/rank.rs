//! # Ranking across sources
//!
//! Every source has its own full-text index, and FTS5 ranks a record with the statistics of the
//! index it is in: a word is rare or common compared with that source alone. Those ranks cannot
//! be compared, so a poor match of a small source could come before a better one of a large
//! source. This module scores every record with one formula, BM25, and one set of statistics:
//!
//! ```text
//! score = sum over the words of  rarity(word) * frequency(word, record)
//! ```
//!
//! `rarity` counts the records of all searched sources together, so a word weighs the same
//! wherever it is found. `frequency` is FTS5's own measure for the record: how often the word
//! appears, with less gain for each repetition, and less for a record longer than the average of
//! its source. Records with the same score keep the order of the sources, by name and then id,
//! and inside a source the order they were stored in. The same data and the same words give the
//! same order.

use std::collections::{HashMap, HashSet};

/// What one source knows about the searched words.
#[derive(Debug, Default)]
pub struct SourceMatches {
	/// Records in the source's index.
	pub indexed: usize,
	/// For each word, the records that match it and its frequency in each.
	pub terms: Vec<HashMap<i64, f64>>,
}

impl SourceMatches {
	/// The records that match every word.
	pub fn rowids(&self) -> Vec<i64> {
		let Some((first, rest)) = self.terms.split_first() else {
			return Vec::new();
		};
		first
			.keys()
			.copied()
			.filter(|rowid| rest.iter().all(|term| term.contains_key(rowid)))
			.collect()
	}

	/// Drops the records outside `kept` from the results. The word statistics stay those of the
	/// whole source, so a filter never changes how two records compare.
	pub fn matching(&self, kept: Option<&HashSet<i64>>) -> Vec<i64> {
		let mut rowids = self.rowids();
		if let Some(kept) = kept {
			rowids.retain(|rowid| kept.contains(rowid));
		}
		rowids
	}
}

/// A record in the merged order.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Ranked {
	/// Position of its source in the slice given to [`rank`].
	pub source: usize,
	pub rowid: i64,
	pub score: f64,
}

/// The factor FTS5's `bm25()` gives a word that `matching` of `indexed` records contain. Dividing
/// a rank by it leaves the frequency part, the only one that does not depend on the source.
pub(crate) fn fts5_rarity(indexed: usize, matching: usize) -> f64 {
	let (indexed, matching) = (indexed as f64, matching as f64);
	let rarity = ((indexed - matching + 0.5) / (matching + 0.5)).ln();
	// FTS5 never lets a word found in most records count against a match.
	if rarity > 0.0 {
		rarity
	} else {
		1e-6
	}
}

/// How much a word found in `matching` of `indexed` records weighs. Always positive, unlike
/// FTS5's, so a word most records contain still orders them.
fn rarity(indexed: usize, matching: usize) -> f64 {
	let (indexed, matching) = (indexed as f64, matching as f64);
	((indexed - matching + 0.5) / (matching + 0.5)).ln_1p()
}

/// The `rowids` of each source, best match first on one scale (see the module docs).
pub fn rank(sources: &[(SourceMatches, Vec<i64>)]) -> Vec<Ranked> {
	let indexed = sources.iter().map(|(source, _)| source.indexed).sum();
	let words = sources
		.iter()
		.map(|(source, _)| source.terms.len())
		.max()
		.unwrap_or(0);
	let weights: Vec<f64> = (0..words)
		.map(|word| {
			let matching = sources
				.iter()
				.filter_map(|(source, _)| source.terms.get(word))
				.map(HashMap::len)
				.sum();
			rarity(indexed, matching)
		})
		.collect();

	let mut ranked: Vec<Ranked> = Vec::new();
	for (position, (source, rowids)) in sources.iter().enumerate() {
		ranked.extend(rowids.iter().map(|&rowid| {
			Ranked {
				source: position,
				rowid,
				score: source
					.terms
					.iter()
					.zip(&weights)
					.map(|(term, weight)| weight * term.get(&rowid).copied().unwrap_or(0.0))
					.sum(),
			}
		}));
	}
	ranked.sort_by(|a, b| {
		b.score
			.total_cmp(&a.score)
			.then(a.source.cmp(&b.source))
			.then(a.rowid.cmp(&b.rowid))
	});
	ranked
}

#[cfg(test)]
mod tests {
	use super::*;

	fn source(indexed: usize, terms: &[&[(i64, f64)]]) -> (SourceMatches, Vec<i64>) {
		let matches = SourceMatches {
			indexed,
			terms: terms
				.iter()
				.map(|term| term.iter().copied().collect())
				.collect(),
		};
		let rowids = matches.rowids();
		(matches, rowids)
	}

	fn order(sources: &[(SourceMatches, Vec<i64>)]) -> Vec<(usize, i64)> {
		rank(sources).iter().map(|r| (r.source, r.rowid)).collect()
	}

	#[test]
	fn a_word_weighs_the_same_in_every_source() {
		// The word is rare in the first source and in most records of the second one. Its better
		// match, in the second, still comes first.
		let small = source(50, &[&[(1, 0.6)]]);
		let large = source(4, &[&[(1, 1.4), (2, 0.9), (3, 0.5)]]);
		assert_eq!(order(&[small, large]), [(1, 1), (1, 2), (0, 1), (1, 3)]);
	}

	#[test]
	fn a_rare_word_outweighs_a_common_one() {
		let common: Vec<(i64, f64)> = (1..=40).map(|id| (id, 1.0)).collect();
		let mut favors_common = common.clone();
		favors_common[0].1 = 1.5;
		let sources = [source(50, &[&favors_common, &[(1, 1.0), (2, 1.5)]])];
		assert_eq!(order(&sources), [(0, 2), (0, 1)]);
	}

	#[test]
	fn equal_scores_keep_a_fixed_order() {
		let sources = || {
			[
				source(3, &[&[(7, 1.0), (2, 1.0)]]),
				source(3, &[&[(1, 1.0)]]),
			]
		};
		let expected = [(0, 2), (0, 7), (1, 1)];
		for _ in 0..20 {
			assert_eq!(order(&sources()), expected);
		}
	}

	#[test]
	fn every_word_must_match_and_a_filter_only_removes_records() {
		let (matches, mut rowids) = source(9, &[&[(1, 1.0), (2, 1.0)], &[(2, 1.0), (3, 1.0)]]);
		assert_eq!(rowids, [2]);
		rowids.clear();
		assert_eq!(matches.matching(Some(&HashSet::from([1]))), rowids);
		assert_eq!(matches.matching(None), [2]);
		assert!(rank(&[]).is_empty());
		assert!(SourceMatches::default().rowids().is_empty());
	}

	#[test]
	fn rarity_is_never_negative() {
		assert!(rarity(10, 10) > 0.0);
		assert!(rarity(10, 1) > rarity(10, 9));
		assert_eq!(fts5_rarity(1, 1), 1e-6);
		assert_eq!(fts5_rarity(0, 0), 1e-6);
	}
}
