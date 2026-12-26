//! Schema-to-SQL DDL generator.

use std::collections::{HashMap, HashSet, VecDeque};
use std::fmt::Write;

use crate::schema::DataTypeSchema;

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

	let mut created_junctions: HashSet<String> = HashSet::new();
	for model_name in &sorted {
		let model = &schema.models[model_name];
		for target in &model.relations.many_to_many {
			let (a, b) = if model_name <= target {
				(model_name.as_str(), target.as_str())
			} else {
				(target.as_str(), model_name.as_str())
			};

			let junction_name = format!("{a}_{b}");
			if created_junctions.contains(&junction_name) {
				continue;
			}
			created_junctions.insert(junction_name.clone());

			let a_table = pluralize(a);
			let b_table = pluralize(b);

			let (a_col, b_col) = if a == b {
				(format!("{a}_id"), format!("related_{a}_id"))
			} else {
				(format!("{a}_id"), format!("{b}_id"))
			};

			let sql = format!(
				"CREATE TABLE IF NOT EXISTS \"{junction_name}\" (\n    \
				 \"{a_col}\" TEXT NOT NULL REFERENCES \"{a_table}\"(id),\n    \
				 \"{b_col}\" TEXT NOT NULL REFERENCES \"{b_table}\"(id),\n    \
				 PRIMARY KEY (\"{a_col}\", \"{b_col}\")\n)"
			);

			statements.push(sql);
		}
	}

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

/// The full-text index of stemmed words: `garden` finds `gardens`.
pub const STEM_INDEX: &str = "search_index";
/// The full-text index of words as written. The stemmer also stems a prefix, and `harness` is
/// stored as `har`, so a prefix such as `harn` only matches here.
pub const PREFIX_INDEX: &str = "search_prefix";

/// Finds the records that wait for screening without reading every record's text.
pub const VERDICT_INDEX: &str = "search_verdict";

/// The statements that create both full-text indexes of the primary model, their triggers and the
/// index on the screening verdict; none when the schema names no search field.
///
/// Only records screened as safe or flagged are indexed. The triggers check the verdict for
/// deletions too: telling FTS5 to delete a row it never indexed corrupts the index, and SQLite
/// then fails with "database disk image is malformed".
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
			("ai", "INSERT", insert.clone()),
			("ad", "DELETE", delete.clone()),
			("au", "UPDATE", format!("{delete} {insert}")),
		] {
			statements.push(format!(
				"CREATE TRIGGER IF NOT EXISTS {index}_{suffix} AFTER {event} ON \"{table}\" \
				 BEGIN {body} END"
			));
		}
	}
	statements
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
