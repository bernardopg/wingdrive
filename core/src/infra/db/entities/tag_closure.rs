//! Tag Closure entity
//!
//! SeaORM entity for the closure table that enables efficient hierarchical queries

use sea_orm::entity::prelude::*;
use sea_orm::{NotSet, Set};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, DeriveEntityModel, Serialize, Deserialize)]
#[sea_orm(table_name = "tag_closure")]
pub struct Model {
	#[sea_orm(primary_key, auto_increment = false)]
	pub ancestor_id: i32,
	#[sea_orm(primary_key, auto_increment = false)]
	pub descendant_id: i32,
	pub depth: i32,
	pub path_strength: f32,
}

#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {
	#[sea_orm(
		belongs_to = "super::tag::Entity",
		from = "Column::AncestorId",
		to = "super::tag::Column::Id"
	)]
	Ancestor,

	#[sea_orm(
		belongs_to = "super::tag::Entity",
		from = "Column::DescendantId",
		to = "super::tag::Column::Id"
	)]
	Descendant,
}

impl Related<super::tag::Entity> for Entity {
	fn to() -> RelationDef {
		Relation::Ancestor.def()
	}
}

impl ActiveModelBehavior for ActiveModel {
	fn new() -> Self {
		Self {
			path_strength: Set(1.0),
			..ActiveModelTrait::default()
		}
	}
}

impl Model {
	/// Check if this is a self-referential relationship
	pub fn is_self_reference(&self) -> bool {
		self.ancestor_id == self.descendant_id && self.depth == 0
	}

	/// Check if this is a direct parent-child relationship
	pub fn is_direct_relationship(&self) -> bool {
		self.depth == 1
	}

	/// Get the normalized path strength (0.0-1.0)
	pub fn normalized_path_strength(&self) -> f32 {
		self.path_strength.clamp(0.0, 1.0)
	}

	/// Calculate relationship strength based on depth (closer = stronger)
	pub fn calculated_strength(&self) -> f32 {
		if self.depth == 0 {
			1.0 // Self-reference
		} else {
			(1.0 / (self.depth as f32)).min(1.0)
		}
	}
}

/// Rebuilds the closure table from the parent-child rows of `tag_relationship`.
///
/// Every place that removes a link (deleting a tag, removing a relationship, applying a
/// synced backfill) rebuilds the whole table, because a removed link can break paths
/// that run through it and a descendant may still reach the same ancestor another way.
/// Synonym and related links are not hierarchy, so they never enter the closure.
/// It takes any connection so callers can run it inside their own transaction.
pub async fn rebuild<C: sea_orm::ConnectionTrait>(db: &C) -> Result<(), DbErr> {
	use sea_orm::{DbBackend, Statement};

	let execute = |sql: &'static str| {
		db.execute_raw(Statement::from_sql_and_values(
			DbBackend::Sqlite,
			sql,
			vec![],
		))
	};

	Entity::delete_many().exec(db).await?;
	execute("INSERT INTO tag_closure (ancestor_id, descendant_id, depth, path_strength) SELECT id, id, 0, 1.0 FROM tag")
		.await?;
	execute(
		"INSERT OR IGNORE INTO tag_closure (ancestor_id, descendant_id, depth, path_strength)
		 SELECT parent_tag_id, child_tag_id, 1, strength FROM tag_relationship
		 WHERE relationship_type = 'parent_child' AND parent_tag_id != child_tag_id",
	)
	.await?;

	// Each pass extends known paths by one link. Only new pairs are inserted and there
	// are finitely many, so the loop ends even when synced links form a cycle.
	loop {
		let inserted = execute(
			"INSERT OR IGNORE INTO tag_closure (ancestor_id, descendant_id, depth, path_strength)
			 SELECT up.ancestor_id, link.descendant_id, up.depth + 1, up.path_strength * link.path_strength
			 FROM tag_closure up
			 INNER JOIN tag_closure link ON link.ancestor_id = up.descendant_id AND link.depth = 1
			 WHERE up.depth > 0 AND up.ancestor_id != link.descendant_id",
		)
		.await?
		.rows_affected();
		if inserted == 0 {
			return Ok(());
		}
	}
}
