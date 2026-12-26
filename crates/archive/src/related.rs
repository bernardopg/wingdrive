//! # Related records
//!
//! `wing_archive::related` reads the records next to one record: its parents, its children and
//! the records linked with it in either direction. It never follows a second step, so a cyclic
//! thread costs the same as any other record, and a person walks further by opening a record.
//!
//! Relations never leave their source: `belongs_to` and `link` resolve ids inside one database,
//! so whoever may read the source may read every record returned here.
//!
//! The work has a bound that does not depend on how many records are related. Each group reads
//! one page through an index on the relation, counts at most [`MAX_RELATED_COUNT`] records, and
//! all groups of one answer share [`MAX_RELATED_RECORDS`].
//!
//! ## Example
//! ```rust,no_run
//! # async fn show(db: &wing_archive::db::SourceDb, id: &str) -> wing_archive::Result<()> {
//! for group in db.related(id, 10, None).await?.unwrap_or_default() {
//!     tracing::info!(label = group.label, count = group.count, "related");
//!     if let Some(cursor) = &group.next_cursor {
//!         db.related(id, 50, Some(cursor)).await?;
//!     }
//! }
//! # Ok(())
//! # }
//! ```

use sqlx::SqliteConnection;

use crate::db::{pluralize, ItemRow, SourceDb};
use crate::error::{Error, Result};
use crate::schema::{DataTypeSchema, Junction, RelationsDef};

/// Most records one group returns at a time.
pub const MAX_RELATED_LIMIT: usize = 100;
/// Most records one answer returns, over all its groups.
pub const MAX_RELATED_RECORDS: usize = 200;
/// Where counting the records of a group stops.
pub const MAX_RELATED_COUNT: usize = 1000;
/// Most relations one answer reads. A manifest declares them, so only an unusual one has more.
pub const MAX_RELATED_GROUPS: usize = 64;
/// Characters read of a related record's preview; opening the record reads all of it.
pub const RELATED_PREVIEW_CHARS: usize = 281;
const TITLE_CHARS: usize = 300;

/// How the records of a group relate to the record asked about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RelationDirection {
	/// The record belongs to them.
	Parent,
	/// They belong to the record.
	Child,
	/// The record links to them.
	LinksTo,
	/// They link to the record.
	LinkedFrom,
}

impl RelationDirection {
	fn as_str(self) -> &'static str {
		match self {
			Self::Parent => "parent",
			Self::Child => "child",
			Self::LinksTo => "links_to",
			Self::LinkedFrom => "linked_from",
		}
	}
}

/// The records of one relation, one page of them.
#[derive(Debug, Clone)]
pub struct RelatedGroup {
	/// Tells the groups of a record apart, such as `child:comment.issue_id`.
	pub key: String,
	pub direction: RelationDirection,
	/// The model of the group's records, as the manifest names it.
	pub model: String,
	/// The model's name for a person: `Pull request` for a parent, `Pull requests` for many.
	pub label: String,
	/// Records of the relation, not only those in `records`; counting stops at
	/// [`MAX_RELATED_COUNT`].
	pub count: usize,
	/// There are more than `count`.
	pub count_capped: bool,
	/// The record names a parent that was deleted. `records` is empty.
	pub parent_deleted: bool,
	pub records: Vec<ItemRow>,
	/// Reads the rest of this group; `None` when nothing is left.
	pub next_cursor: Option<String>,
}

/// One relation of a model, seen from one side.
struct Relation {
	direction: RelationDirection,
	/// The model on the other side.
	model: String,
	/// The column that names the parent, or the junction between the models.
	name: String,
	/// `FROM` and `WHERE` of the related records `t`; `?1` is the record's id.
	from: String,
	/// The table whose row order pages the group.
	order: &'static str,
}

impl Relation {
	fn key(&self) -> String {
		format!("{}:{}.{}", self.direction.as_str(), self.model, self.name)
	}

	/// Reads the related records after row `?2` in the order they arrived, at most `?3`.
	fn page_sql(&self, columns: &str) -> String {
		let Self { from, order, .. } = self;
		format!(
			"SELECT {order}.rowid AS position, {columns} {from} AND {order}.rowid > ?2 \
			 ORDER BY {order}.rowid LIMIT ?3"
		)
	}

	/// Counts the related records, up to `?2`.
	fn count_sql(&self) -> String {
		format!("SELECT COUNT(*) FROM (SELECT 1 {} LIMIT ?2)", self.from)
	}

	fn parent(own: &str, column: &str, parent: &str) -> Self {
		Self {
			direction: RelationDirection::Parent,
			model: parent.to_string(),
			name: column.to_string(),
			from: format!(
				"FROM \"{}\" o CROSS JOIN \"{}\" t ON t.id = o.\"{column}\" \
				 WHERE o.id = ?1 AND t.id <> ?1",
				pluralize(own),
				pluralize(parent)
			),
			order: "t",
		}
	}

	fn child(model: &str, column: &str) -> Self {
		Self {
			direction: RelationDirection::Child,
			model: model.to_string(),
			name: column.to_string(),
			from: format!(
				"FROM \"{}\" t WHERE t.\"{column}\" = ?1 AND t.id <> ?1",
				pluralize(model)
			),
			order: "t",
		}
	}

	fn link(
		direction: RelationDirection,
		model: &str,
		table: &str,
		own_column: &str,
		other_column: &str,
	) -> Self {
		Self {
			direction,
			model: model.to_string(),
			name: table.to_string(),
			from: format!(
				"FROM \"{table}\" j CROSS JOIN \"{}\" t ON t.id = j.\"{other_column}\" \
				 WHERE j.\"{own_column}\" = ?1 AND j.\"{other_column}\" <> ?1",
				pluralize(model)
			),
			order: "j",
		}
	}
}

/// The relations of `model`: parents, children, links from it, links to it.
fn relations_of(schema: &DataTypeSchema, model: &str) -> Vec<Relation> {
	let Some(own) = schema.models.get(model) else {
		return Vec::new();
	};
	let mut relations: Vec<Relation> = own
		.parent_columns(model)
		.iter()
		.map(|(column, parent)| Relation::parent(model, column, parent))
		.collect();
	for (child, def) in &schema.models {
		for (column, parent) in def.parent_columns(child) {
			if parent == model {
				relations.push(Relation::child(child, &column));
			}
		}
	}
	for target in &own.relations.many_to_many {
		let junction = Junction::between(model, target);
		let (own_column, other_column) = junction.sides(model);
		relations.push(Relation::link(
			RelationDirection::LinksTo,
			target,
			&junction.table,
			own_column,
			other_column,
		));
	}
	for (other, def) in &schema.models {
		let declares = |from: &RelationsDef, to: &str| from.many_to_many.iter().any(|m| m == to);
		// When both models declare it, the one table they share does not say who linked whom.
		let both = other != model && declares(&own.relations, other);
		if both || !declares(&def.relations, model) {
			continue;
		}
		let junction = Junction::between(model, other);
		let (own_column, other_column) = match junction.sides(model) {
			(from, to) if other == model => (to, from),
			sides => sides,
		};
		relations.push(Relation::link(
			RelationDirection::LinkedFrom,
			other,
			&junction.table,
			own_column,
			other_column,
		));
	}
	relations.retain(|relation| schema.models.contains_key(&relation.model));
	relations
}

/// A model's name as a person reads it: `pull_request` gives `Pull request` or `Pull requests`.
fn model_label(model: &str, plural: bool) -> String {
	let words = model.replace(['_', '-'], " ");
	let mut chars = words.trim().chars();
	let mut label: String = match chars.next() {
		Some(first) => first.to_uppercase().chain(chars).collect(),
		None => return model.to_string(),
	};
	if !plural {
		return label;
	}
	let before_y = label.chars().rev().nth(1).unwrap_or('a');
	if label.ends_with('y') && !"aeiou".contains(before_y.to_ascii_lowercase()) {
		label.pop();
		label.push_str("ies");
	} else if ["s", "x", "z", "ch", "sh"]
		.iter()
		.any(|end| label.ends_with(end))
	{
		label.push_str("es");
	} else {
		label.push('s');
	}
	label
}

impl SourceDb {
	/// The records related to the record `id`, of any model, in groups that hold at least one;
	/// `None` when the source has no such record.
	///
	/// Without a cursor the answer starts every group, with at most `limit` records each. With
	/// one from [`RelatedGroup::next_cursor`] it continues that group only. Records come in the
	/// order they arrived, so a page stays valid while a sync adds more. A record that points at
	/// itself is left out.
	pub async fn related(
		&self,
		id: &str,
		limit: usize,
		cursor: Option<&str>,
	) -> Result<Option<Vec<RelatedGroup>>> {
		let Some(model) = self.model_of(id).await? else {
			return Ok(None);
		};
		let mut relations = relations_of(self.schema(), &model);
		if relations.len() > MAX_RELATED_GROUPS {
			tracing::warn!(
				model,
				relations = relations.len(),
				"too many relations to show"
			);
			relations.truncate(MAX_RELATED_GROUPS);
		}
		let mut after = 0;
		if let Some(cursor) = cursor {
			let unknown = || Error::Other(format!("unknown cursor: {cursor}"));
			let (key, position) = cursor.rsplit_once('@').ok_or_else(unknown)?;
			after = position.parse::<i64>().map_err(|_| unknown())?;
			relations.retain(|relation| relation.key() == key);
			if relations.is_empty() {
				return Err(unknown());
			}
		}

		// One transaction, so a sync writing at the same time cannot change the counts between
		// two groups.
		let mut tx = self.pool().begin().await?;
		let mut left = MAX_RELATED_RECORDS;
		let mut groups = Vec::new();
		for relation in relations {
			let limit = limit.clamp(1, MAX_RELATED_LIMIT).min(left);
			let group = self
				.related_group(&mut tx, &model, id, &relation, limit, after)
				.await?;
			if let Some(group) = group {
				left -= group.records.len();
				groups.push(group);
			}
		}
		Ok(Some(groups))
	}

	async fn related_group(
		&self,
		conn: &mut SqliteConnection,
		own: &str,
		id: &str,
		relation: &Relation,
		limit: usize,
		after: i64,
	) -> Result<Option<RelatedGroup>> {
		let is_parent = relation.direction == RelationDirection::Parent;
		// One more than asked for tells whether anything is left.
		let columns =
			self.shown_columns(&relation.model, Some((TITLE_CHARS, RELATED_PREVIEW_CHARS)));
		let rows: Vec<PagedRow> = sqlx::query_as(sqlx::AssertSqlSafe(relation.page_sql(&columns)))
			.bind(id)
			.bind(after)
			.bind(limit as i64 + 1)
			.fetch_all(&mut *conn)
			.await?;

		let parent_deleted =
			is_parent && rows.is_empty() && self.names_parent(conn, own, id, relation).await?;
		if rows.is_empty() && !parent_deleted {
			return Ok(None);
		}
		let count = if is_parent {
			rows.len()
		} else {
			let (count,): (i64,) = sqlx::query_as(sqlx::AssertSqlSafe(relation.count_sql()))
				.bind(id)
				.bind(MAX_RELATED_COUNT as i64 + 1)
				.fetch_one(&mut *conn)
				.await?;
			count as usize
		};
		let next_cursor = (rows.len() > limit).then(|| {
			let position = match limit {
				0 => after,
				shown => rows[shown - 1].position,
			};
			format!("{}@{position}", relation.key())
		});
		Ok(Some(RelatedGroup {
			key: relation.key(),
			direction: relation.direction,
			model: relation.model.clone(),
			label: model_label(&relation.model, !is_parent),
			count: count.min(MAX_RELATED_COUNT),
			count_capped: count > MAX_RELATED_COUNT,
			parent_deleted,
			records: rows
				.into_iter()
				.take(limit)
				.map(|row| row.item.titled())
				.collect(),
			next_cursor,
		}))
	}

	/// Whether the record `id` names another record in the relation's column.
	async fn names_parent(
		&self,
		conn: &mut SqliteConnection,
		own: &str,
		id: &str,
		relation: &Relation,
	) -> Result<bool> {
		let (named,): (bool,) = sqlx::query_as(sqlx::AssertSqlSafe(format!(
			"SELECT EXISTS (SELECT 1 FROM \"{}\" WHERE id = ?1 AND \"{}\" <> ?1)",
			pluralize(own),
			relation.name
		)))
		.bind(id)
		.fetch_one(conn)
		.await?;
		Ok(named)
	}
}

#[derive(sqlx::FromRow)]
struct PagedRow {
	position: i64,
	#[sqlx(flatten)]
	item: ItemRow,
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::source::SourceManager;

	/// A person cannot tell from the answer whether SQLite read one page or the whole table, so
	/// this asks SQLite: every step is a search, and no page is sorted.
	#[tokio::test]
	async fn every_relation_is_read_through_an_index() {
		let schema = crate::schema::parser::parse(
			r#"
[data_type]
id = "mail"
name = "Mail"
[models.message]
fields.title = "string"
belongs_to = ["thread"]
many_to_many = ["message", "tag"]
self_referential = "answers"
[models.thread]
fields.title = "string"
[models.tag]
fields.name = "string"
[search]
primary_model = "message"
title = "title"
preview = "title"
search_fields = ["title"]
"#,
		)
		.unwrap();
		let dir = tempfile::tempdir().unwrap();
		let sources = SourceManager::new(dir.path().to_path_buf());
		sources.create("mail", &schema).await.unwrap();
		let db = sources.open("mail").await.unwrap();
		let mut relations = 0;
		for model in schema.models.keys() {
			for relation in relations_of(&schema, model) {
				relations += 1;
				let page = relation.page_sql(&db.shown_columns(&relation.model, None));
				for sql in [page, relation.count_sql()] {
					let plan: Vec<(i64, i64, i64, String)> =
						sqlx::query_as(sqlx::AssertSqlSafe(format!("EXPLAIN QUERY PLAN {sql}")))
							.fetch_all(db.pool())
							.await
							.unwrap();
					for (.., step) in &plan {
						let whole = step.starts_with("SCAN") && !step.contains("subquery");
						assert!(!whole && !step.contains("TEMP B-TREE"), "{sql}: {step}");
					}
				}
			}
		}
		assert_eq!(
			relations, 8,
			"message: 2 parents, 1 child, 3 links; thread and tag: 1"
		);
	}

	#[test]
	fn model_names_read_as_words() {
		for (model, one, many) in [
			("comment", "Comment", "Comments"),
			("pull_request", "Pull request", "Pull requests"),
			("reply", "Reply", "Replies"),
			("day", "Day", "Days"),
			("branch", "Branch", "Branches"),
			("_", "_", "_"),
		] {
			assert_eq!(model_label(model, false), one);
			assert_eq!(model_label(model, true), many);
		}
	}
}
