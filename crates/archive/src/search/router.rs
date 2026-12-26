//! Query router: fan-out search across sources.
//!
//! This is a simplified version that only uses FTS5 search.
//! Hybrid search with vector embeddings will be added when LanceDB is integrated.

use std::collections::HashMap;
use std::sync::Arc;

use crate::db::{SourceDb, TemporalFilter};
use crate::embed::EmbeddingModel;
use crate::error::Result;
use crate::registry::{Registry, SourceInfo};
use crate::search::fts::terms;
use crate::search::rank::{rank, SourceMatches};
use crate::search::{SearchFilter, SearchOutcome, SearchResult, SearchedSource};
use crate::source::SourceManager;

const DEFAULT_LIMIT: usize = 20;

/// Routes search queries across all sources.
pub struct SearchRouter {
	pub(crate) registry: Arc<Registry>,
	pub(crate) sources: Arc<SourceManager>,
	pub(crate) _embedding: Arc<EmbeddingModel>,
}

impl SearchRouter {
	pub fn new(
		registry: Arc<Registry>,
		sources: Arc<SourceManager>,
		embedding: Arc<EmbeddingModel>,
	) -> Self {
		Self {
			registry,
			sources,
			_embedding: embedding,
		}
	}

	/// Search across all (or filtered) sources using FTS5.
	///
	/// `query` is the text a person typed, not FTS5 syntax: every word must match, by its stem or
	/// as a prefix (see [`terms`]). Only records the safety screening let into the index match.
	/// Results come best match first on one scale for every source (see [`crate::search::rank`]).
	pub async fn search(&self, query: &str, filter: Option<SearchFilter>) -> Result<SearchOutcome> {
		let filter = filter.unwrap_or_default();
		let terms = terms(query);
		if terms.is_empty() {
			return Ok(SearchOutcome::default());
		}

		let mut infos = self.registry.list_sources().await?;
		infos.retain(|source| match (&filter.source_id, &filter.data_type) {
			(Some(id), _) => &source.id == id,
			(None, Some(data_type)) => &source.data_type == data_type,
			(None, None) => true,
		});
		// The order sources are ranked in breaks ties, so it must not depend on the database.
		infos.sort_by(|a, b| (&a.name, &a.id).cmp(&(&b.name, &b.id)));

		let mut sources = Vec::new();
		let mut databases = Vec::new();
		let mut matches = Vec::new();
		for source in infos {
			let found = self.match_source(&source, &terms, &filter).await;
			let failed = found.is_err();
			let (db, found, rowids, pending) = match found {
				Ok((db, found, rowids, pending)) => (Some(db), found, rowids, pending),
				Err(e) => {
					tracing::warn!(source_id = %source.id, error = %e, "source search failed");
					(None, SourceMatches::default(), Vec::new(), 0)
				}
			};
			sources.push(SearchedSource {
				source,
				matches: rowids.len(),
				pending,
				failed,
			});
			databases.push(db);
			matches.push((found, rowids));
		}

		let mut ranked = rank(&matches);
		ranked.truncate(filter.limit.unwrap_or(DEFAULT_LIMIT));

		let mut hits = Vec::new();
		for (position, db) in databases.iter().enumerate() {
			let rowids: Vec<i64> = ranked
				.iter()
				.filter(|record| record.source == position)
				.map(|record| record.rowid)
				.collect();
			let found = match db {
				Some(db) => db.hits(&rowids, &terms).await,
				None => Ok(HashMap::new()),
			};
			let found = found.unwrap_or_else(|e| {
				let searched = &mut sources[position];
				tracing::warn!(source_id = %searched.source.id, error = %e, "source hits not read");
				searched.failed = true;
				searched.matches = 0;
				HashMap::new()
			});
			hits.push(found);
		}

		let mut results: Vec<SearchResult> = Vec::new();
		for record in ranked {
			// A record deleted since it matched has nothing left to show.
			let Some(hit) = hits[record.source].remove(&record.rowid) else {
				continue;
			};
			let source = &sources[record.source].source;
			results.push(SearchResult {
				id: hit.id,
				external_id: hit.external_id,
				title: hit.title,
				preview: hit.preview.unwrap_or_default(),
				subtitle: hit.subtitle,
				snippet: hit.snippet,
				score: record.score,
				source_id: source.id.clone(),
				source_name: source.name.clone(),
				adapter_id: source.adapter_id.clone(),
				data_type: source.data_type.clone(),
				data_type_icon: None,
				date: hit.date,
				trust_tier: source.trust_tier,
				safety_verdict: hit.safety_verdict,
				safety_score: hit.safety_score,
			});
		}
		if filter.sort_by_date {
			results.sort_by(|a, b| b.date.cmp(&a.date));
		}

		Ok(SearchOutcome { results, sources })
	}

	/// The records of one source that match, and how many wait for screening.
	async fn match_source(
		&self,
		source: &SourceInfo,
		terms: &[String],
		filter: &SearchFilter,
	) -> Result<(SourceDb, SourceMatches, Vec<i64>, i64)> {
		let db = self.sources.open(&source.id).await?;
		let found = db.term_matches(terms).await?;
		let dated = if filter.date_after.is_some() || filter.date_before.is_some() {
			db.dated_within(&TemporalFilter {
				date_after: filter.date_after.as_deref(),
				date_before: filter.date_before.as_deref(),
			})
			.await?
		} else {
			None
		};
		let rowids = found.matching(dated.as_ref());
		let pending = db.pending_count().await?;
		Ok((db, found, rowids, pending))
	}
}
