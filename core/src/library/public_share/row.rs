//! # Stored row of a public share
//!
//! Private to `library::public_share`. A row alone does not say whether a grant
//! is valid, so the compiler keeps every other module away from it.

use sea_orm::{entity::prelude::*, NotSet, Set};
use serde::{Deserialize, Serialize};

use super::{Lifecycle, Revocation};
use crate::{
	infra::{
		db::begin_write,
		sync::{ChangeType, SharedChangeEntry, Syncable},
	},
	timestamp::Timestamp,
};

#[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel, Serialize, Deserialize)]
#[sea_orm(table_name = "public_shares")]
pub struct Model {
	#[sea_orm(primary_key)]
	#[serde(default)]
	pub id: i32,
	pub uuid: Uuid,
	/// Finds the grant of a token. It opens nothing by itself.
	pub token_hash: String,
	/// The device that created the grant and holds its password key.
	pub owner_device: Uuid,
	/// JSON of `PublicShareTarget`, kept as text so that a kind from a newer
	/// version is stored and passed on instead of rejected.
	pub target: String,
	pub password_required: bool,
	pub expires_at: Option<Timestamp>,
	pub revoked_at: Option<Timestamp>,
	pub revoked_reason: Option<String>,
	pub created_at: Timestamp,
	pub updated_at: Timestamp,
	/// Whether the sync log of this device has the last local change.
	#[serde(default = "announced")]
	pub announced: bool,
}

#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}

/// A change that came from another device is already known outside this one.
fn announced() -> bool {
	true
}

impl Model {
	pub fn lifecycle(&self) -> Lifecycle {
		Lifecycle {
			expires_at: self.expires_at,
			revoked: self.revoked_at.map(|at| Revocation {
				at,
				reason: self.revoked_reason.clone().unwrap_or_default(),
			}),
		}
	}

	pub fn with(mut self, lifecycle: Lifecycle) -> Self {
		self.expires_at = lifecycle.expires_at;
		(self.revoked_at, self.revoked_reason) = match lifecycle.revoked {
			Some(revocation) => (Some(revocation.at), Some(revocation.reason)),
			None => (None, None),
		};
		self
	}

	/// Reads the row a sync change describes.
	///
	/// Rows are never deleted, because a deleted row could not refuse an older
	/// insert. A deletion from another device therefore counts as a revocation.
	pub fn from_change(entry: &SharedChangeEntry) -> Result<Self, DbErr> {
		// The parser would repeat the value it stumbled on.
		let row: Self = serde_json::from_value(entry.data.clone())
			.map_err(|_| DbErr::Custom("Unreadable public share change".into()))?;
		if entry.change_type != ChangeType::Delete {
			return Ok(row);
		}
		let ended = row
			.lifecycle()
			.join(&Lifecycle::revoked(row.updated_at, "owner"));
		Ok(row.with(ended))
	}
}

/// Stores `incoming` joined with the row that is already there.
///
/// Only the lifecycle of an existing row changes. Its token, owner and target
/// stay as they were created, so no change can widen what a link opens.
pub async fn join(db: &DatabaseConnection, incoming: Model) -> Result<Model, DbErr> {
	let txn = begin_write(db).await?;
	let row = match by_id(&txn, incoming.uuid).await? {
		Some(row) => {
			let joined = row.lifecycle().join(&incoming.lifecycle());
			if joined == row.lifecycle() {
				return Ok(row);
			}
			let announced = row.announced && incoming.announced;
			let row = row.with(joined);
			ActiveModel {
				id: Set(row.id),
				expires_at: Set(row.expires_at),
				revoked_at: Set(row.revoked_at),
				revoked_reason: Set(row.revoked_reason),
				updated_at: Set(Timestamp::now()),
				announced: Set(announced),
				..Default::default()
			}
			.update(&txn)
			.await?
		}
		None => {
			let mut row = ActiveModel::from(incoming);
			row.id = NotSet;
			row.insert(&txn).await?
		}
	};
	txn.commit().await?;
	Ok(row)
}

pub async fn by_id(db: &impl ConnectionTrait, uuid: Uuid) -> Result<Option<Model>, DbErr> {
	Entity::find().filter(Column::Uuid.eq(uuid)).one(db).await
}

pub async fn by_token(db: &DatabaseConnection, token_hash: &str) -> Result<Option<Model>, DbErr> {
	Entity::find()
		.filter(Column::TokenHash.eq(token_hash))
		.one(db)
		.await
}

pub async fn all(db: &DatabaseConnection) -> Result<Vec<Model>, DbErr> {
	Entity::find().all(db).await
}

/// Notes that the sync log has `row`, unless it changed again meanwhile.
pub async fn mark_announced(db: &DatabaseConnection, row: &Model) -> Result<(), DbErr> {
	Entity::update_many()
		.col_expr(Column::Announced, Expr::value(true))
		.filter(Column::Id.eq(row.id))
		.filter(Column::UpdatedAt.eq(row.updated_at))
		.exec(db)
		.await?;
	Ok(())
}

impl Syncable for Model {
	const SYNC_MODEL: &'static str = "public_share";

	const JOINS: bool = true;

	fn sync_id(&self) -> Uuid {
		self.uuid
	}

	fn version(&self) -> i64 {
		self.updated_at.timestamp()
	}

	fn exclude_fields() -> Option<&'static [&'static str]> {
		Some(&["id", "announced"])
	}

	async fn query_for_sync(
		_device_id: Option<Uuid>,
		since: Option<Timestamp>,
		cursor: Option<(Timestamp, Uuid)>,
		batch_size: usize,
		db: &DatabaseConnection,
	) -> Result<Vec<(Uuid, serde_json::Value, Timestamp)>, DbErr> {
		use sea_orm::{Condition, QueryOrder, QuerySelect};

		let mut query = Entity::find();
		if let Some(since) = since {
			query = query.filter(Column::UpdatedAt.gte(since));
		}
		if let Some((at, uuid)) = cursor {
			query = query.filter(
				Condition::any().add(Column::UpdatedAt.gt(at)).add(
					Condition::all()
						.add(Column::UpdatedAt.eq(at))
						.add(Column::Uuid.gt(uuid)),
				),
			);
		}
		query
			.order_by_asc(Column::UpdatedAt)
			.order_by_asc(Column::Uuid)
			.limit(batch_size as u64)
			.all(db)
			.await?
			.into_iter()
			.map(|row| {
				let data = row
					.to_sync_json()
					.map_err(|error| DbErr::Custom(error.to_string()))?;
				Ok((row.uuid, data, row.updated_at))
			})
			.collect()
	}

	async fn apply_shared_change(
		entry: SharedChangeEntry,
		db: &DatabaseConnection,
	) -> Result<(), DbErr> {
		join(db, Self::from_change(&entry)?).await?;
		Ok(())
	}
}

crate::register_syncable_shared!(Model, "public_share", "public_shares");
