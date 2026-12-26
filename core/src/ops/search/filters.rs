//! Search filter utilities

use super::input::*;
use crate::domain::ContentKind;
use crate::ops::redundancy::copies::{CopyIndex, RedundancyStatus};
use sea_orm::{sea_query::Expr, ColumnTrait, Condition};
use uuid::Uuid;

/// Filter builder for search queries
pub struct FilterBuilder {
	condition: Condition,
}

impl FilterBuilder {
	pub fn new() -> Self {
		Self {
			condition: Condition::all(),
		}
	}

	pub fn build(self) -> Condition {
		self.condition
	}

	/// Apply file type filter
	pub fn file_types(mut self, file_types: &Option<Vec<String>>) -> Self {
		if let Some(types) = file_types {
			if !types.is_empty() {
				let mut file_type_condition = Condition::any();
				for file_type in types {
					file_type_condition = file_type_condition.add(
						crate::infra::db::entities::entry::extension_eq_ignore_case(file_type),
					);
				}
				self.condition = self.condition.add(file_type_condition);
			}
		}
		self
	}

	/// Apply date range filter
	pub fn date_range(mut self, date_range: &Option<DateRangeFilter>) -> Self {
		if let Some(range) = date_range {
			let date_column = match range.field {
				DateField::CreatedAt => crate::infra::db::entities::entry::Column::CreatedAt,
				DateField::ModifiedAt => crate::infra::db::entities::entry::Column::ModifiedAt,
				DateField::AccessedAt => crate::infra::db::entities::entry::Column::AccessedAt,
				DateField::IndexedAt => crate::infra::db::entities::entry::Column::IndexedAt,
			};

			if let Some(start) = range.start {
				self.condition = self.condition.add(date_column.gte(start));
			}
			if let Some(end) = range.end {
				self.condition = self.condition.add(date_column.lte(end));
			}
		}
		self
	}

	/// Apply size range filter
	pub fn size_range(mut self, size_range: &Option<SizeRangeFilter>) -> Self {
		if let Some(range) = size_range {
			if let Some(min) = range.min {
				self.condition = self
					.condition
					.add(crate::infra::db::entities::entry::Column::Size.gte(min as i64));
			}
			if let Some(max) = range.max {
				self.condition = self
					.condition
					.add(crate::infra::db::entities::entry::Column::Size.lte(max as i64));
			}
		}
		self
	}

	/// Filter to files inside any of the given locations.
	pub fn locations(mut self, locations: &Option<Vec<uuid::Uuid>>) -> Self {
		if let Some(locs) = locations {
			if !locs.is_empty() {
				let uuid_list = locs
					.iter()
					.map(uuid_to_sqlite_blob_literal)
					.collect::<Vec<_>>()
					.join(",");
				self.condition = self.condition.add(Expr::cust(format!(
					"entries.id IN (\
					    SELECT ec.descendant_id FROM entry_closure ec \
					    INNER JOIN locations l ON ec.ancestor_id = l.entry_id \
					    WHERE ec.depth > 0 AND l.uuid IN ({})\
					)",
					uuid_list
				)));
			}
		}
		self
	}

	/// Filter by the content kind assigned during content identification.
	pub fn content_types(mut self, content_types: &Option<Vec<ContentKind>>) -> Self {
		if let Some(types) = content_types {
			if !types.is_empty() {
				self.condition = self.condition.add(content_kind_condition(types));
			}
		}
		self
	}

	pub fn favorite(mut self, favorite: &Option<bool>) -> Self {
		if let Some(favorite) = favorite {
			self.condition = self.condition.add(favorite_condition(*favorite));
		}
		self
	}

	/// Filter by redundancy status and by number of independent copies.
	///
	/// The SQL comes from the [`CopyIndex`] that the redundancy summary uses, so a drill-down
	/// lists the files that the summary counted.
	pub fn copies(mut self, filters: &SearchFilters, copies: &CopyIndex) -> Self {
		let mut conditions = Vec::new();
		match filters.at_risk {
			Some(true) => {
				conditions.push(copies.status_condition_sql(&[RedundancyStatus::AtRisk]));
			}
			Some(false) => {
				conditions.push(copies.status_condition_sql(&[RedundancyStatus::Redundant]));
			}
			None => {}
		}
		if let Some(statuses) = filters.redundancy.as_ref().filter(|s| !s.is_empty()) {
			conditions.push(copies.status_condition_sql(statuses));
		}
		if filters.min_volume_count.is_some() || filters.max_volume_count.is_some() {
			conditions.push(
				copies.copies_condition_sql(filters.min_volume_count, filters.max_volume_count),
			);
		}
		for condition in conditions {
			self.condition = self.condition.add(Expr::cust(condition));
		}
		self
	}

	/// Filter to files stored on any of the given volumes.
	pub fn volumes(mut self, volumes: &Option<Vec<Uuid>>) -> Self {
		if let Some(uuids) = volumes {
			if !uuids.is_empty() {
				self.condition = self.condition.add(Expr::cust(format!(
					"entries.volume_id IN (SELECT id FROM volumes WHERE uuid IN ({}))",
					uuids
						.iter()
						.map(uuid_to_sqlite_blob_literal)
						.collect::<Vec<_>>()
						.join(",")
				)));
			}
		}
		self
	}

	/// Filter to files whose content is present on every one of the specified volumes.
	///
	/// Comparing two volumes asks for content they share, so each volume adds its
	/// own condition. A single IN over the list would return content found on
	/// any of them.
	pub fn on_volumes(mut self, on_volumes: &Option<Vec<Uuid>>) -> Self {
		if let Some(uuids) = on_volumes {
			if !uuids.is_empty() {
				self.condition = self.condition.add(on_volumes_condition(uuids));
			}
		}
		self
	}

	/// Filter to files whose content is NOT present on the specified volumes
	pub fn not_on_volumes(mut self, not_on_volumes: &Option<Vec<Uuid>>) -> Self {
		if let Some(uuids) = not_on_volumes {
			if !uuids.is_empty() {
				let uuid_list = uuids
					.iter()
					.map(uuid_to_sqlite_blob_literal)
					.collect::<Vec<_>>()
					.join(",");
				self.condition = self.condition.add(Expr::cust(format!(
					"entries.content_id NOT IN (\
					    SELECT e2.content_id FROM entries e2 \
					    INNER JOIN volumes v ON e2.volume_id = v.id \
					    WHERE e2.content_id IS NOT NULL \
					    AND v.uuid IN ({})\
					)",
					uuid_list
				)));
			}
		}
		self
	}

	/// Apply hidden files filter
	pub fn include_hidden(mut self, include_hidden: &Option<bool>) -> Self {
		if let Some(include) = include_hidden {
			if !include {
				self.condition = self.condition.add(not_hidden_condition());
			}
		}
		self
	}
}

/// Dot-prefixed names, the rule `files.directory_listing` uses for hidden files.
pub(crate) fn not_hidden_condition() -> Condition {
	Condition::all().add(crate::infra::db::entities::entry::Column::Name.not_like(".%"))
}

pub(crate) fn content_kind_condition(content_types: &[ContentKind]) -> Condition {
	let kind_ids = content_types
		.iter()
		.map(|kind| (*kind as i32).to_string())
		.collect::<Vec<_>>()
		.join(",");

	Condition::all().add(Expr::cust(format!(
		"entries.content_id IN (SELECT id FROM content_identities WHERE kind_id IN ({}))",
		kind_ids
	)))
}

pub(crate) fn favorite_condition(favorite: bool) -> Condition {
	let operator = if favorite { "IN" } else { "NOT IN" };
	Condition::all().add(Expr::cust(format!(
		"entries.uuid {} (SELECT entry_uuid FROM user_metadata WHERE favorite = 1 AND entry_uuid IS NOT NULL)",
		operator
	)))
}

// Removed hardcoded extension mapping - now using FileTypeRegistry

/// The directory itself and a LIKE pattern for everything below it.
///
/// A bare `path%` also matched sibling folders sharing the prefix (`/loc`
/// matched `/loc2`), and `_` or `%` in a folder name acted as wildcards, so
/// the pattern ends at a path separator and escapes LIKE metacharacters.
pub(crate) fn directory_subtree_patterns(path: &str) -> (String, String) {
	let exact = if path.len() > 1 {
		path.trim_end_matches(['/', '\\']).to_string()
	} else {
		path.to_string()
	};
	let separator = if exact.contains('\\') && !exact.contains('/') {
		'\\'
	} else {
		'/'
	};
	let mut pattern = String::with_capacity(exact.len() + 2);
	for c in exact.chars() {
		if matches!(c, '%' | '_' | '\\') {
			pattern.push('\\');
		}
		pattern.push(c);
	}
	if !pattern.ends_with(separator) {
		if separator == '\\' {
			pattern.push('\\');
		}
		pattern.push(separator);
	}
	pattern.push('%');
	(exact, pattern)
}

/// `directory_paths.path` is the directory itself or lies anywhere below it.
pub(crate) fn directory_subtree_condition(path: &str) -> Condition {
	use crate::infra::db::entities::directory_paths;
	use sea_orm::sea_query::LikeExpr;

	let (exact, pattern) = directory_subtree_patterns(path);
	Condition::any()
		.add(directory_paths::Column::Path.eq(exact))
		.add(directory_paths::Column::Path.like(LikeExpr::new(pattern).escape('\\')))
}

pub(crate) fn on_volumes_condition(uuids: &[Uuid]) -> Condition {
	uuids.iter().fold(Condition::all(), |condition, uuid| {
		condition.add(Expr::cust(format!(
			"entries.content_id IN (\
			    SELECT e2.content_id FROM entries e2 \
			    INNER JOIN volumes v ON e2.volume_id = v.id \
			    WHERE e2.content_id IS NOT NULL \
			    AND v.uuid = {}\
			)",
			uuid_to_sqlite_blob_literal(uuid)
		)))
	})
}

/// Format a UUID as a SQLite BLOB literal (`X'...'`).
///
/// `volumes.uuid` is stored as a 16-byte BLOB (SeaORM default for `Uuid`
/// on SQLite), so comparing against a quoted UUID string silently returns
/// zero matches. A blob literal compares byte-for-byte.
fn uuid_to_sqlite_blob_literal(uuid: &Uuid) -> String {
	let mut out = String::with_capacity(36);
	out.push_str("X'");
	for byte in uuid.as_bytes() {
		use std::fmt::Write;
		let _ = write!(out, "{:02X}", byte);
	}
	out.push('\'');
	out
}

impl Default for FilterBuilder {
	fn default() -> Self {
		Self::new()
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::infra::db::entities::entry;
	use sea_orm::{ConnectionTrait, Database, EntityTrait, QueryFilter, QuerySelect};

	#[tokio::test]
	async fn content_kind_filter_uses_linked_identity() {
		let db = Database::connect("sqlite::memory:").await.unwrap();
		db.execute_unprepared(
			r#"
			CREATE TABLE content_identities (id INTEGER PRIMARY KEY, kind_id INTEGER NOT NULL);
			CREATE TABLE entries (id INTEGER PRIMARY KEY, content_id INTEGER, extension TEXT);
			INSERT INTO content_identities VALUES (1, 1), (2, 2);
			INSERT INTO entries VALUES (1, 1, 'txt'), (2, NULL, 'jpg'), (3, 2, 'jpg');
			"#,
		)
		.await
		.unwrap();

		let ids = entry::Entity::find()
			.select_only()
			.column(entry::Column::Id)
			.filter(content_kind_condition(&[ContentKind::Image]))
			.into_tuple::<i32>()
			.all(&db)
			.await
			.unwrap();

		assert_eq!(ids, vec![1]);
	}

	#[tokio::test]
	async fn favorite_filter_uses_persisted_metadata() {
		let db = Database::connect("sqlite::memory:").await.unwrap();
		db.execute_unprepared(
			r#"
			CREATE TABLE entries (id INTEGER PRIMARY KEY, uuid BLOB);
			CREATE TABLE user_metadata (entry_uuid BLOB, favorite INTEGER NOT NULL);
			INSERT INTO entries VALUES (1, X'00000000000000000000000000000001');
			INSERT INTO entries VALUES (2, X'00000000000000000000000000000002');
			INSERT INTO user_metadata VALUES (X'00000000000000000000000000000001', 1);
			"#,
		)
		.await
		.unwrap();

		let ids = entry::Entity::find()
			.select_only()
			.column(entry::Column::Id)
			.filter(favorite_condition(true))
			.into_tuple::<i32>()
			.all(&db)
			.await
			.unwrap();

		assert_eq!(ids, vec![1]);
	}

	#[tokio::test]
	async fn on_volumes_filter_requires_every_volume() {
		let db = Database::connect("sqlite::memory:").await.unwrap();
		db.execute_unprepared(
			r#"
			CREATE TABLE volumes (id INTEGER PRIMARY KEY, uuid BLOB);
			CREATE TABLE entries (id INTEGER PRIMARY KEY, content_id INTEGER, volume_id INTEGER);
			INSERT INTO volumes VALUES (1, X'00000000000000000000000000000001');
			INSERT INTO volumes VALUES (2, X'00000000000000000000000000000002');
			INSERT INTO volumes VALUES (3, X'00000000000000000000000000000003');
			-- content 10 on A and B, 20 on A and C, 30 only on B
			INSERT INTO entries VALUES (1, 10, 1), (2, 10, 2);
			INSERT INTO entries VALUES (3, 20, 1), (4, 20, 3);
			INSERT INTO entries VALUES (5, 30, 2);
			"#,
		)
		.await
		.unwrap();

		let a = Uuid::from_u128(1);
		let b = Uuid::from_u128(2);
		let ids = entry::Entity::find()
			.select_only()
			.column(entry::Column::Id)
			.filter(on_volumes_condition(&[a, b]))
			.into_tuple::<i32>()
			.all(&db)
			.await
			.unwrap();

		assert_eq!(ids, vec![1, 2]);

		let only_a = entry::Entity::find()
			.select_only()
			.column(entry::Column::Id)
			.filter(on_volumes_condition(&[a]))
			.into_tuple::<i32>()
			.all(&db)
			.await
			.unwrap();

		assert_eq!(only_a, vec![1, 2, 3, 4]);
	}

	#[test]
	fn subtree_pattern_stops_at_the_separator_and_escapes_wildcards() {
		assert_eq!(
			directory_subtree_patterns("/home/me/loc"),
			("/home/me/loc".to_string(), "/home/me/loc/%".to_string())
		);
		assert_eq!(
			directory_subtree_patterns("/home/me/my_docs/"),
			(
				"/home/me/my_docs".to_string(),
				"/home/me/my\\_docs/%".to_string()
			)
		);
		assert_eq!(directory_subtree_patterns("/").1, "/%");
	}

	#[tokio::test]
	async fn subtree_condition_excludes_prefix_siblings() {
		use crate::infra::db::entities::directory_paths;

		let db = Database::connect("sqlite::memory:").await.unwrap();
		db.execute_unprepared(
			r#"
			CREATE TABLE directory_paths (entry_id INTEGER PRIMARY KEY, path TEXT NOT NULL);
			INSERT INTO directory_paths VALUES
				(1, '/data/loc'), (2, '/data/loc/inner'), (3, '/data/loc2'),
				(4, '/data/my_docs'), (5, '/data/myXdocs');
			"#,
		)
		.await
		.unwrap();

		let ids = |path: &'static str| {
			let db = db.clone();
			async move {
				directory_paths::Entity::find()
					.select_only()
					.column(directory_paths::Column::EntryId)
					.filter(directory_subtree_condition(path))
					.into_tuple::<i32>()
					.all(&db)
					.await
					.unwrap()
			}
		};

		assert_eq!(ids("/data/loc").await, vec![1, 2]);
		assert_eq!(ids("/data/my_docs").await, vec![4]);
	}
}
