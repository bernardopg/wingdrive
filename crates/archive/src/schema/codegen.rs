//! Schema-to-SQL DDL generator.

use std::collections::{HashMap, HashSet, VecDeque};
use std::fmt::Write;

use crate::schema::{DataTypeSchema, Junction};

fn pluralize(name: &str) -> String {
	format!("{name}s")
}

/// Topologically sort models so dependencies (belongs_to targets) come first.
fn topological_sort(schema: &DataTypeSchema) -> Vec<String> {
	let model_names: Vec<String> = schema.models.keys().cloned().collect();
	let name_set: HashSet<&str> = model_names.iter().map(|s| s.as_str()).collect();

	let mut deps: HashMap<&str, Vec<&str>> = HashMap::new();
	for (name, model) in &schema.models {
		let mut model_deps = Vec::new();
		for target in &model.relations.belongs_to {
			if name_set.contains(target.as_str()) && target != name {
				model_deps.push(target.as_str());
			}
		}
		deps.insert(name.as_str(), model_deps);
	}

	let mut in_degree: HashMap<&str, usize> = HashMap::new();
	for name in &model_names {
		in_degree.insert(name.as_str(), 0);
	}
	for name in &model_names {
		in_degree.insert(
			name.as_str(),
			deps.get(name.as_str()).map_or(0, |d| d.len()),
		);
	}

	let mut queue: VecDeque<&str> = VecDeque::new();
	for name in &model_names {
		if in_degree[name.as_str()] == 0 {
			queue.push_back(name.as_str());
		}
	}

	let mut dependents: HashMap<&str, Vec<&str>> = HashMap::new();
	for (name, dep_list) in &deps {
		for dep in dep_list {
			dependents.entry(*dep).or_default().push(name);
		}
	}

	let mut sorted = Vec::new();
	while let Some(name) = queue.pop_front() {
		sorted.push(name.to_string());
		if let Some(dependent_list) = dependents.get(name) {
			for dependent in dependent_list {
				if let Some(degree) = in_degree.get_mut(dependent) {
					*degree -= 1;
					if *degree == 0 {
						queue.push_back(dependent);
					}
				}
			}
		}
	}

	if sorted.len() != model_names.len() {
		return model_names;
	}

	sorted
}

/// Generate all SQL DDL statements from a parsed schema.
pub fn generate_ddl(schema: &DataTypeSchema) -> Vec<String> {
	let mut statements = Vec::new();

	let sorted = topological_sort(schema);
	for model_name in &sorted {
		let model = &schema.models[model_name];
		let table_name = pluralize(model_name);

		let mut sql = format!("CREATE TABLE IF NOT EXISTS \"{table_name}\" (\n");
		sql.push_str("    id TEXT PRIMARY KEY,\n");
		sql.push_str("    external_id TEXT UNIQUE,\n");

		for (field_name, field_type) in &model.fields {
			let _ = writeln!(sql, "    \"{field_name}\" {},", field_type.sql_type());
		}

		for target in &model.relations.belongs_to {
			let target_table = pluralize(target);
			let _ = writeln!(
				sql,
				"    \"{target}_id\" TEXT REFERENCES \"{target_table}\"(id),"
			);
		}

		if let Some(ref col) = model.relations.self_referential {
			let _ = writeln!(sql, "    \"{col}\" TEXT REFERENCES \"{table_name}\"(id),");
		}

		sql.push_str("    indexed_at TEXT NOT NULL DEFAULT (datetime('now')),\n");
		sql.push_str("    _embedded_at TEXT,\n");
		sql.push_str("    _safety_score INTEGER,\n");
		sql.push_str("    _safety_verdict TEXT DEFAULT 'unscreened',\n");
		sql.push_str("    _safety_version TEXT\n");
		sql.push(')');

		statements.push(sql);
	}

	let objects = relation_ddl(schema)
		.into_iter()
		.chain(screening_ddl(schema));
	statements.extend(objects.map(|object| object.sql));
	statements.extend(search_ddl(schema));

	statements.push(
		"CREATE TABLE IF NOT EXISTS _sync_state (\n    \
		 key TEXT PRIMARY KEY,\n    \
		 value TEXT NOT NULL,\n    \
		 updated_at TEXT NOT NULL DEFAULT (datetime('now'))\n)"
			.to_string(),
	);

	statements.push(
		"CREATE TABLE IF NOT EXISTS _schema (\n    \
		 id INTEGER PRIMARY KEY CHECK (id = 1),\n    \
		 data_type_id TEXT NOT NULL,\n    \
		 schema_hash TEXT NOT NULL,\n    \
		 schema_toml TEXT NOT NULL,\n    \
		 applied_at TEXT NOT NULL DEFAULT (datetime('now'))\n)"
			.to_string(),
	);

	statements
}

/// The ids of deleted records that others may still name as their parent.
pub const DELETED_PARENTS: &str = "_deleted_parents";

/// A table or index that relations or the screening need, and the statement that creates it.
pub struct SchemaObject {
	pub name: String,
	pub sql: String,
}

/// The junction tables of `many_to_many`, the index that finds the records of a parent or a link
/// without reading the whole table, and [`DELETED_PARENTS`].
pub fn relation_ddl(schema: &DataTypeSchema) -> Vec<SchemaObject> {
	let mut objects: Vec<SchemaObject> = Vec::new();
	let mut add = |name: String, sql: String| {
		if objects.iter().all(|object| object.name != name) {
			objects.push(SchemaObject { name, sql });
		}
	};
	let index = |table: &str, column: &str| {
		let name = format!("rel_{table}_{column}");
		let sql = format!("CREATE INDEX IF NOT EXISTS \"{name}\" ON \"{table}\"(\"{column}\")");
		(name, sql)
	};
	for (model, def) in &schema.models {
		for target in &def.relations.many_to_many {
			let junction = Junction::between(model, target);
			let (table, a_col, b_col) = (&junction.table, &junction.column_a, &junction.column_b);
			add(
				table.clone(),
				format!(
					"CREATE TABLE IF NOT EXISTS \"{table}\" (\n    \
					 \"{a_col}\" TEXT NOT NULL REFERENCES \"{}\"(id),\n    \
					 \"{b_col}\" TEXT NOT NULL REFERENCES \"{}\"(id),\n    \
					 PRIMARY KEY (\"{a_col}\", \"{b_col}\")\n)",
					pluralize(&junction.model_a),
					pluralize(&junction.model_b),
				),
			);
			for column in [a_col, b_col] {
				let (name, sql) = index(table, column);
				add(name, sql);
			}
		}
		for (column, _) in def.parent_columns(model) {
			let (name, sql) = index(&pluralize(model), &column);
			add(name, sql);
		}
	}
	add(
		DELETED_PARENTS.to_string(),
		format!(
			"CREATE TABLE IF NOT EXISTS {DELETED_PARENTS} (\n    \
			 model TEXT NOT NULL,\n    \
			 external_id TEXT NOT NULL,\n    \
			 id TEXT NOT NULL,\n    \
			 PRIMARY KEY (model, external_id)\n)"
		),
	);
	objects
}

/// The full-text index of stemmed words: `garden` finds `gardens`.
pub const STEM_INDEX: &str = "search_index";
/// The full-text index of words as written. The stemmer also stems a prefix, and `harness` is
/// stored as `har`, so a prefix such as `harn` only matches here.
pub const PREFIX_INDEX: &str = "search_prefix";

/// Finds the records that wait for screening without reading every record's text.
pub const VERDICT_INDEX: &str = "search_verdict";

/// What [`VERDICT_INDEX`] does, for the models that search does not index: their records are
/// screened too, because the app opens them.
pub fn screening_ddl(schema: &DataTypeSchema) -> Vec<SchemaObject> {
	schema
		.models
		.keys()
		.filter(|model| {
			**model != schema.search.primary_model || schema.search.indexed_fields().is_empty()
		})
		.map(|model| {
			let table = pluralize(model);
			let name = format!("verdict_{table}");
			let sql =
				format!("CREATE INDEX IF NOT EXISTS \"{name}\" ON \"{table}\"(_safety_verdict)");
			SchemaObject { name, sql }
		})
		.collect()
}

/// The statements that create both full-text indexes of the primary model, their triggers and the
/// index on the screening verdict; none when the schema names no search field.
///
/// Only records screened as safe or flagged are indexed. The triggers check the verdict for
/// deletions too: telling FTS5 to delete a row it never indexed corrupts the index, and SQLite
/// then fails with "database disk image is malformed".
///
/// An update runs the trigger only when it writes a column that decides what the indexes hold.
/// Without that limit, storing when a record was embedded took its words out of both indexes and
/// put them back.
pub fn search_ddl(schema: &DataTypeSchema) -> Vec<String> {
	let fields = schema.search.indexed_fields();
	if fields.is_empty() {
		return Vec::new();
	}
	let table = pluralize(&schema.search.primary_model);
	let list = |prefix: &str| {
		let fields: Vec<String> = fields.iter().map(|f| format!("{prefix}\"{f}\"")).collect();
		fields.join(", ")
	};
	let (columns, new, old) = (list(""), list("new."), list("old."));
	let screened = |row: &str| format!("WHERE {row}._safety_verdict IN ('safe', 'flagged')");

	let mut statements = vec![format!(
		"CREATE INDEX IF NOT EXISTS {VERDICT_INDEX} ON \"{table}\"(_safety_verdict)"
	)];
	for (index, tokenizer) in [
		(STEM_INDEX, "porter unicode61"),
		(PREFIX_INDEX, "unicode61"),
	] {
		let insert = format!(
			"INSERT INTO {index}(rowid, {columns}) SELECT new.rowid, {new} {};",
			screened("new")
		);
		let delete = format!(
			"INSERT INTO {index}({index}, rowid, {columns}) SELECT 'delete', old.rowid, {old} {};",
			screened("old")
		);
		statements.push(format!(
			"CREATE VIRTUAL TABLE IF NOT EXISTS {index} USING fts5({columns}, \
			 content=\"{table}\", content_rowid=rowid, tokenize='{tokenizer}')"
		));
		for (suffix, event, body) in [
			("ai", "INSERT".to_string(), insert.clone()),
			("ad", "DELETE".to_string(), delete.clone()),
			(
				"au",
				format!("{UPDATE_OF_VERDICT}, {columns}"),
				format!("{delete} {insert}"),
			),
		] {
			statements.push(format!(
				"CREATE TRIGGER IF NOT EXISTS {index}_{suffix} AFTER {event} ON \"{table}\" \
				 BEGIN {body} END"
			));
		}
	}
	statements
}

const UPDATE_OF_VERDICT: &str = "UPDATE OF _safety_verdict";

/// The form an update trigger of [`search_ddl`] had in 3.20 and earlier, which ran for every
/// column; `None` for any other statement.
pub fn unbounded_update_trigger(sql: &str) -> Option<String> {
	let (event, body) = sql.split_once(" ON \"")?;
	let (create, _) = event.split_once(UPDATE_OF_VERDICT)?;
	Some(format!("{create}UPDATE ON \"{body}"))
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::schema::parser;

	#[test]
	fn generate_simple_ddl() {
		let schema = parser::parse(
			r#"
[data_type]
id = "bookmark"
name = "Bookmark"

[models.bookmark]
fields.url = "string"
fields.title = "string"
fields.description = "text"
fields.saved_at = "datetime"

[search]
primary_model = "bookmark"
title = "title"
preview = "description"
search_fields = ["title", "description", "url"]
"#,
		)
		.unwrap();

		let ddl = generate_ddl(&schema);
		assert!(!ddl.is_empty());
		assert!(ddl[0].contains(r#"CREATE TABLE IF NOT EXISTS "bookmarks""#));
	}
}
