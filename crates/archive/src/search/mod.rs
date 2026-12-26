//! Unified search types and query routing.

pub mod fts;
pub mod rank;
pub mod router;
pub mod vector;

use serde::{Deserialize, Serialize};

use crate::registry::SourceInfo;
use crate::safety::TrustTier;

/// A single search result from any source.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SearchResult {
	pub id: String,
	/// The item's id in the service it came from, as the adapter stored it.
	pub external_id: String,
	pub title: String,
	pub preview: String,
	pub subtitle: Option<String>,
	pub snippet: Option<String>,
	/// Higher is a better match, on one scale for every source (see [`rank`]).
	pub score: f64,
	pub source_id: String,
	pub source_name: String,
	pub adapter_id: String,
	pub data_type: String,
	pub data_type_icon: Option<String>,
	pub date: Option<String>,
	pub trust_tier: TrustTier,
	#[serde(skip_serializing_if = "Option::is_none")]
	pub safety_verdict: Option<String>,
	#[serde(skip_serializing_if = "Option::is_none")]
	pub safety_score: Option<u8>,
}

/// The results of a search and the state of every source it asked.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SearchOutcome {
	pub results: Vec<SearchResult>,
	/// The searched sources by name, those without a match included.
	pub sources: Vec<SearchedSource>,
}

/// What a search found in one source, and how current the source is.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SearchedSource {
	pub source: SourceInfo,
	/// Records that match, including those past the search's limit.
	pub matches: usize,
	/// Records stored but not searchable yet (see [`crate::db::SourceDb::pending_count`]).
	pub pending: i64,
	/// The source's database could not be searched, so it may hold matches that are not counted.
	pub failed: bool,
}

/// Filters for search queries.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SearchFilter {
	pub source_id: Option<String>,
	pub data_type: Option<String>,
	pub limit: Option<usize>,
	pub date_after: Option<String>,
	pub date_before: Option<String>,
	#[serde(default)]
	pub sort_by_date: bool,
}
