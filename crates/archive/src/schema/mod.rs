//! Schema engine: parse TOML data type definitions, generate SQL DDL.

pub mod codegen;
pub mod migration;
pub mod parser;

use indexmap::IndexMap;
use serde::{Deserialize, Serialize};

/// A complete data type schema parsed from TOML.
#[derive(Debug, Clone, Serialize)]
pub struct DataTypeSchema {
	pub data_type: DataTypeMeta,
	pub models: IndexMap<String, ModelDef>,
	pub search: SearchContract,
}

/// Metadata about a data type.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DataTypeMeta {
	pub id: String,
	pub name: String,
	pub icon: Option<String>,
}

/// A single model within a data type (maps to one SQLite table).
#[derive(Debug, Clone, Serialize)]
pub struct ModelDef {
	pub fields: IndexMap<String, FieldType>,
	pub relations: RelationsDef,
}

/// Supported field types that map to SQLite column types.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum FieldType {
	/// TEXT — short string
	String,
	/// TEXT — long content (signals FTS/UI treatment)
	Text,
	/// INTEGER
	Integer,
	/// REAL
	Float,
	/// INTEGER (0/1)
	Boolean,
	/// TEXT (ISO 8601)
	Datetime,
	/// TEXT (JSON blob for unstructured sub-fields)
	Json,
	/// TEXT — file path (signals availability tracking, hashing, job routing)
	Path,
}

impl FieldType {
	/// Return the SQLite column type for this field.
	pub fn sql_type(&self) -> &'static str {
		match self {
			Self::String | Self::Text | Self::Datetime | Self::Json | Self::Path => "TEXT",
			Self::Integer | Self::Boolean => "INTEGER",
			Self::Float => "REAL",
		}
	}
}

/// Relation definitions for a model.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct RelationsDef {
	#[serde(default)]
	pub belongs_to: Vec<String>,
	#[serde(default)]
	pub has_many: Vec<String>,
	#[serde(default)]
	pub many_to_many: Vec<String>,
	#[serde(default)]
	pub self_referential: Option<String>,
}

impl ModelDef {
	/// The columns of `model` that hold a parent's id, each with the parent's model.
	pub fn parent_columns(&self, model: &str) -> Vec<(String, String)> {
		let mut columns: Vec<(String, String)> = self
			.relations
			.belongs_to
			.iter()
			.map(|parent| (format!("{parent}_id"), parent.clone()))
			.collect();
		if let Some(column) = &self.relations.self_referential {
			if columns.iter().all(|(known, _)| known != column) {
				columns.push((column.clone(), model.to_string()));
			}
		}
		columns
	}
}

/// The table that holds the `many_to_many` links between two models, or inside one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Junction {
	pub table: String,
	pub model_a: String,
	pub model_b: String,
	pub column_a: String,
	pub column_b: String,
}

impl Junction {
	/// The models are sorted, so both sides that declare a relation share one table. Inside one
	/// model, column `a` holds the record that links and `b` the one it links to.
	pub fn between(one: &str, other: &str) -> Self {
		let (a, b) = if one <= other {
			(one, other)
		} else {
			(other, one)
		};
		Self {
			table: format!("{a}_{b}"),
			model_a: a.to_string(),
			model_b: b.to_string(),
			column_a: format!("{a}_id"),
			column_b: if a == b {
				format!("related_{b}_id")
			} else {
				format!("{b}_id")
			},
		}
	}

	/// The column of `model` and the one of the other model. Inside one model, the column of the
	/// record that links comes first.
	pub fn sides(&self, model: &str) -> (&str, &str) {
		if self.model_a == model {
			(&self.column_a, &self.column_b)
		} else {
			(&self.column_b, &self.column_a)
		}
	}
}

/// The fields that present a record of a model: `[search]` names those of the primary model.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ShownFields<'a> {
	pub title: Option<&'a str>,
	pub preview: Option<&'a str>,
	pub subtitle: Option<&'a str>,
	pub date: Option<&'a str>,
}

impl DataTypeSchema {
	/// The fields that show a record of `model` to a person.
	///
	/// A manifest names them for its primary model only. The other models have none, so the usual
	/// names win, then the first field of the fitting type.
	pub fn shown_fields(&self, model: &str) -> ShownFields<'_> {
		if model == self.search.primary_model {
			return ShownFields {
				title: Some(self.search.title.as_str()),
				preview: Some(self.search.preview.as_str())
					.filter(|field| !field.starts_with("_derived.")),
				subtitle: self.search.subtitle.as_deref(),
				date: self.search.date_field.as_deref(),
			};
		}
		let Some(def) = self.models.get(model) else {
			return ShownFields::default();
		};
		let pick = |names: &[&str], types: &[FieldType]| {
			let named = names
				.iter()
				.find_map(|name| def.fields.get_key_value(*name))
				.map(|(name, _)| name.as_str());
			named.or_else(|| {
				def.fields
					.iter()
					.find(|(_, field_type)| types.contains(field_type))
					.map(|(name, _)| name.as_str())
			})
		};
		ShownFields {
			title: pick(
				&["title", "name", "subject", "label", "author", "path"],
				&[FieldType::String, FieldType::Path],
			),
			preview: pick(&["body", "text", "content"], &[FieldType::Text]),
			subtitle: None,
			date: pick(
				&["date", "created", "created_at", "time"],
				&[FieldType::Datetime],
			),
		}
	}

	/// The fields of `model` whose text a list, a panel or a search can show. The safety
	/// screening reads all of them, together with the record's `external_id`, which the app shows
	/// too, so that no text reaches a person or a program unread.
	pub fn screened_fields(&self, model: &str) -> Vec<&str> {
		let shown = self.shown_fields(model);
		let mut fields = if model == self.search.primary_model {
			self.search.indexed_fields()
		} else {
			Vec::new()
		};
		for field in [shown.title, shown.preview, shown.subtitle, shown.date]
			.into_iter()
			.flatten()
		{
			if !fields.contains(&field) {
				fields.push(field);
			}
		}
		fields
	}
}

/// The search contract: defines how records surface in search results.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SearchContract {
	pub primary_model: String,
	pub title: String,
	pub preview: String,
	pub subtitle: Option<String>,
	pub search_fields: Vec<String>,
	/// Column on the primary model used for temporal filtering and date-sorting.
	pub date_field: Option<String>,
}

impl SearchContract {
	/// The search fields the full-text indexes hold; `_derived.` ones have no column.
	pub fn indexed_fields(&self) -> Vec<&str> {
		self.search_fields
			.iter()
			.filter(|field| !field.starts_with("_derived."))
			.map(String::as_str)
			.collect()
	}
}
