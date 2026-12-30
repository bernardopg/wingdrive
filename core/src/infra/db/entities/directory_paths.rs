//! DirectoryPaths entity for caching directory paths

use sea_orm::{entity::prelude::*, sea_query::Query, ExprTrait, Order, QueryOrder, Select};

#[derive(Clone, Debug, PartialEq, DeriveEntityModel, Eq)]
#[sea_orm(table_name = "directory_paths")]
pub struct Model {
	#[sea_orm(primary_key, auto_increment = false)]
	pub entry_id: i32,
	pub path: String,
}

#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {
	#[sea_orm(
		belongs_to = "super::entry::Entity",
		from = "Column::EntryId",
		to = "super::entry::Column::Id",
		on_update = "Cascade",
		on_delete = "Cascade"
	)]
	Entry,
}

impl Related<super::entry::Entity> for Entity {
	fn to() -> RelationDef {
		Relation::Entry.def()
	}
}

impl ActiveModelBehavior for ActiveModel {}

impl Entity {
	/// The folders that have this path, of any device. A folder that a peer took out of its folder,
	/// until its owner says more about it, can still have the path of the one that is there now, so
	/// it comes last. The root of a location has no parent either, but it is in place.
	pub fn at(path: &str) -> Select<Self> {
		use super::{entry, location};

		let roots = Query::select()
			.column(location::Column::EntryId)
			.from(location::Entity)
			.and_where(location::Column::EntryId.is_not_null())
			.to_owned();
		let waits = entry::Column::ParentId
			.is_null()
			.and(Column::EntryId.not_in_subquery(roots));
		Self::find()
			.inner_join(entry::Entity)
			.filter(Column::Path.eq(path))
			.order_by(waits, Order::Asc)
	}
}
