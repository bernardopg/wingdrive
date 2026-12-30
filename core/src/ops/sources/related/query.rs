//! # Related source records
//!
//! `sources.related` returns what surrounds one record of a source: the issue a comment belongs
//! to, the comments of an issue, the notes a note links to and the ones that link to it. Each
//! relation is a group with its direction and one page of records, and a relation without records
//! has no group. The archive engine reads one step only and bounds every group, so a cyclic
//! thread or a record with 100,000 children costs the same as any other
//! (`wing_archive::related`).
//!
//! Relations never leave their source, so one check covers every record of the answer: the
//! session's library must hold the source. Any other id fails like one that never existed, with
//! no title, preview or count.
//!
//! ## Example
//! ```rust,no_run
//! use wing_core::infra::query::LibraryQuery;
//! use wing_core::ops::sources::{RelatedSourceItemsInput, RelatedSourceItemsQuery};
//!
//! let query = RelatedSourceItemsQuery::from_input(RelatedSourceItemsInput {
//!     source_id: "6f1c…".to_string(),
//!     item_id: "b20a…".to_string(),
//!     limit: Some(20),
//!     cursor: None,
//! })?;
//! # Ok::<(), wing_core::infra::query::QueryError>(())
//! ```

use crate::{
	context::CoreContext,
	infra::query::{LibraryQuery, QueryError, QueryResult},
	ops::sources::search::{truncate_chars, SOURCE_HIT_PREVIEW_CHARS},
};
use serde::{Deserialize, Serialize};
use specta::Type;
use std::sync::Arc;

/// Records each group returns when the input names no limit.
pub const DEFAULT_RELATED_LIMIT: u32 = 10;

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct RelatedSourceItemsInput {
	pub source_id: String,
	/// The record's id in its source, as the other `sources` queries return it.
	pub item_id: String,
	/// Most records in each group, 10 when absent, at most 100. One answer holds at most 200
	/// records over all its groups.
	pub limit: Option<u32>,
	/// A group's `next_cursor`, to read more of that group only.
	pub cursor: Option<String>,
}

/// How the records of a group relate to the record asked about.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, Type, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SourceRelationDirection {
	/// The record belongs to them, as a comment to its issue.
	Parent,
	/// They belong to the record.
	Child,
	/// The record links to them.
	LinksTo,
	/// They link to the record.
	LinkedFrom,
}

/// A related record, short enough for a row; `sources.get_item` returns it whole.
#[derive(Debug, Clone, Serialize, Deserialize, Type, PartialEq)]
pub struct RelatedSourceItem {
	pub id: String,
	/// The record's id in the service it came from.
	pub external_id: String,
	pub title: String,
	pub subtitle: Option<String>,
	/// The start of the record's text.
	pub preview: Option<String>,
	/// The record's date as the adapter stored it, if any.
	pub date: Option<String>,
	/// The safety screening found an attack in the record's text, see `SourceItem`.
	pub quarantined: bool,
}

/// The records of one relation.
#[derive(Debug, Clone, Serialize, Deserialize, Type, PartialEq)]
pub struct RelatedSourceGroup {
	/// Tells the groups of a record apart.
	pub key: String,
	pub direction: SourceRelationDirection,
	/// The model of the group's records, as the adapter's manifest names it, such as `comment`.
	pub model: String,
	/// The model's name for a person, from the manifest: `Issue` for a parent, `Comments` for many.
	pub label: String,
	/// Records of the relation, also those past the limit. Counting stops at 1,000.
	pub count: u32,
	/// There are more records than `count`.
	pub count_capped: bool,
	/// The record belongs to one that was deleted. `items` is empty.
	pub parent_deleted: bool,
	/// In the order the records arrived.
	pub items: Vec<RelatedSourceItem>,
	/// Pass it as `cursor` to read more of this group.
	pub next_cursor: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Type, PartialEq)]
pub struct RelatedSourceItemsOutput {
	/// Relations that have records: parents, children, links from the record, links to it.
	pub groups: Vec<RelatedSourceGroup>,
}

impl From<wing_archive::RelationDirection> for SourceRelationDirection {
	fn from(direction: wing_archive::RelationDirection) -> Self {
		match direction {
			wing_archive::RelationDirection::Parent => Self::Parent,
			wing_archive::RelationDirection::Child => Self::Child,
			wing_archive::RelationDirection::LinksTo => Self::LinksTo,
			wing_archive::RelationDirection::LinkedFrom => Self::LinkedFrom,
		}
	}
}

impl From<wing_archive::RelatedGroup> for RelatedSourceGroup {
	fn from(group: wing_archive::RelatedGroup) -> Self {
		Self {
			key: group.key,
			direction: group.direction.into(),
			model: group.model,
			label: group.label,
			count: group.count as u32,
			count_capped: group.count_capped,
			parent_deleted: group.parent_deleted,
			items: group
				.records
				.into_iter()
				.map(|record| RelatedSourceItem {
					quarantined: record.is_quarantined(),
					id: record.id,
					external_id: record.external_id,
					title: record.title,
					subtitle: record.subtitle.filter(|text| !text.trim().is_empty()),
					preview: record
						.preview
						.filter(|text| !text.trim().is_empty())
						.map(|text| truncate_chars(&text, SOURCE_HIT_PREVIEW_CHARS)),
					date: record.date,
				})
				.collect(),
			next_cursor: group.next_cursor,
		}
	}
}

/// Reads the records related to one record of a source.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RelatedSourceItemsQuery {
	pub input: RelatedSourceItemsInput,
}

impl LibraryQuery for RelatedSourceItemsQuery {
	type Input = RelatedSourceItemsInput;
	/// `None` when the source has no such record.
	type Output = Option<RelatedSourceItemsOutput>;

	fn from_input(input: Self::Input) -> QueryResult<Self> {
		for (field, value) in [("source_id", &input.source_id), ("item_id", &input.item_id)] {
			if value.trim().is_empty() {
				return Err(QueryError::Validation {
					field: field.to_string(),
					message: format!("{field} cannot be empty"),
				});
			}
		}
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
		if library.source_manager().is_none() {
			library
				.init_source_manager()
				.await
				.map_err(|e| QueryError::Internal(format!("Failed to init source manager: {e}")))?;
		}
		let source_manager = library
			.source_manager()
			.ok_or_else(|| QueryError::Internal("Source manager not available".to_string()))?;

		let groups = source_manager
			.related_items(
				&self.input.source_id,
				&self.input.item_id,
				self.input.limit.unwrap_or(DEFAULT_RELATED_LIMIT) as usize,
				self.input.cursor.as_deref(),
			)
			.await
			.map_err(QueryError::Internal)?;
		Ok(groups.map(|groups| RelatedSourceItemsOutput {
			groups: groups.into_iter().map(Into::into).collect(),
		}))
	}
}

crate::register_library_query!(RelatedSourceItemsQuery, "sources.related");
