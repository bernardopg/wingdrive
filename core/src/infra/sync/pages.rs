//! # Reading a library in pages
//!
//! A peer gets the records of this library in pages. Two things made such a page say less
//! than the truth: a table was cut at a fixed number of rows, and a record that cannot be
//! sent was dropped before the page was counted, so that a full page looked like the last
//! one. Here a page is counted as it is read. What is left out has a name and a reason, and
//! the peer hears about it.
//!
//! The rows of a shared model go by UUID. A record keeps that place while it changes, and
//! every table has an index for it. The records of a device go by time, because a peer
//! usually asks for what changed since its last visit.

use std::collections::HashMap;

use sea_orm::{
	ColumnTrait, ColumnType, ConnectionTrait, DatabaseConnection, DbBackend, DbErr, EntityTrait,
	FromQueryResult, ModelTrait, QueryFilter, QueryOrder, QueryResult, QuerySelect, QueryTrait,
	Value as DbValue,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

use super::{fk_mapper::convert_fks_to_uuids_batch, Syncable};
use crate::timestamp::Timestamp;

/// A record that is in the library but cannot be sent
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct LeftOut {
	pub model_type: String,
	pub record_uuid: Uuid,
	pub reason: String,
}

impl LeftOut {
	pub(crate) fn too_large(model_type: String, record_uuid: Uuid, size: usize) -> Self {
		Self {
			model_type,
			record_uuid,
			reason: format!("{size} bytes are too many for a message"),
		}
	}
}

/// A page of the records that a device owns, in the order of their time
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SyncPage {
	pub records: Vec<(Uuid, Value, Timestamp)>,
	pub left_out: Vec<LeftOut>,
	/// Every record that was read, also those that are left out
	pub read: Vec<(Uuid, Timestamp)>,
	/// The last record that was read, if there can be more after it
	pub next: Option<(Timestamp, Uuid)>,
}

/// Rows of a shared table, in the order of their UUID
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SharedRows {
	pub rows: Vec<(Uuid, Value)>,
	pub left_out: Vec<LeftOut>,
}

/// Makes a page of what a query for at most `limit` records found.
pub(crate) async fn page_of<M: Syncable>(
	found: Vec<(Uuid, Timestamp, serde_json::Result<Value>)>,
	limit: usize,
	db: &DatabaseConnection,
) -> Result<SyncPage, DbErr> {
	let next = (found.len() >= limit)
		.then(|| found.last().map(|(uuid, at, _)| (*at, *uuid)))
		.flatten();
	let read: Vec<_> = found.iter().map(|(uuid, at, _)| (*uuid, *at)).collect();
	let times: HashMap<Uuid, Timestamp> = read.iter().copied().collect();
	let found = found
		.into_iter()
		.map(|(uuid, _, json)| (uuid, json.map_err(|e| e.to_string())))
		.collect();
	let SharedRows { rows, left_out } = for_peers::<M>(found, db).await?;
	Ok(SyncPage {
		records: rows
			.into_iter()
			.map(|(uuid, data)| (uuid, data, times[&uuid]))
			.collect(),
		left_out,
		read,
		next,
	})
}

/// Replaces the local IDs in the records by UUIDs, and sets aside those that have no
/// counterpart: a peer would take a local ID for one of its own.
async fn for_peers<M: Syncable>(
	found: Vec<(Uuid, Result<Value, String>)>,
	db: &DatabaseConnection,
) -> Result<SharedRows, DbErr> {
	let mut reasons: HashMap<usize, String> = HashMap::new();
	let mut uuids = Vec::with_capacity(found.len());
	let mut data = Vec::with_capacity(found.len());
	for (at, (uuid, json)) in found.into_iter().enumerate() {
		uuids.push(uuid);
		data.push(json.unwrap_or_else(|reason| {
			reasons.insert(at, reason);
			Value::Null
		}));
	}
	for fk in M::foreign_key_mappings() {
		// A sidecar already names its content by UUID.
		if !fk.local_field.ends_with("_id") {
			continue;
		}
		let failed = convert_fks_to_uuids_batch(&mut data, &fk, db)
			.await
			.map_err(|e| DbErr::Custom(e.to_string()))?;
		for at in failed {
			let id = &data[at][fk.local_field];
			reasons.entry(at).or_insert_with(|| {
				format!(
					"its {} {id} is not a record of {}",
					fk.local_field, fk.target_table
				)
			});
		}
	}

	let mut page = SharedRows::default();
	for (at, (record_uuid, data)) in uuids.into_iter().zip(data).enumerate() {
		match reasons.remove(&at) {
			None => page.rows.push((record_uuid, data)),
			Some(reason) => page.left_out.push(LeftOut {
				model_type: M::SYNC_MODEL.to_string(),
				record_uuid,
				reason,
			}),
		}
	}
	Ok(page)
}

type ColumnOf<M> = <<M as ModelTrait>::Entity as EntityTrait>::Column;

fn uuid_column<M: ModelTrait>() -> Result<ColumnOf<M>, DbErr> {
	"uuid"
		.parse()
		.map_err(|_| DbErr::Custom("a shared table has no UUID".into()))
}

/// The audit log keeps its UUIDs as text.
fn is_text<M: ModelTrait>(uuid: &ColumnOf<M>) -> bool {
	!matches!(uuid.def().get_column_type(), ColumnType::Uuid)
}

fn uuid_value<M: ModelTrait>(column: &ColumnOf<M>, uuid: Uuid) -> DbValue {
	if is_text::<M>(column) {
		uuid.to_string().into()
	} else {
		uuid.into()
	}
}

fn read_uuid<M: ModelTrait>(column: &ColumnOf<M>, row: &QueryResult) -> Result<Uuid, DbErr> {
	if is_text::<M>(column) {
		let text: String = row.try_get("", "uuid")?;
		Uuid::parse_str(&text).map_err(|e| DbErr::Custom(format!("'{text}' is no UUID: {e}")))
	} else {
		row.try_get("", "uuid")
	}
}

/// The UUIDs of the next records of a shared table.
///
/// Apart from the rows, because the clock of a record has to be read before the record: a
/// version that seems newer than it is would hide the next change.
pub async fn uuids_after<M: ModelTrait>(
	after: Option<Uuid>,
	limit: usize,
	db: &DatabaseConnection,
) -> Result<Vec<Uuid>, DbErr> {
	let uuid = uuid_column::<M>()?;
	let start = match after {
		Some(after) => uuid.gt(uuid_value::<M>(&uuid, after)),
		None => uuid.is_not_null(),
	};
	let query = M::Entity::find()
		.select_only()
		.column(uuid)
		.filter(start)
		.order_by_asc(uuid)
		.limit(limit as u64);
	db.query_all_raw(query.build(DbBackend::Sqlite))
		.await?
		.iter()
		.map(|row| read_uuid::<M>(&uuid, row))
		.collect()
}

/// The records of a shared table after `after` and up to `last`.
///
/// A row that cannot be read is left out, so that it does not hold up the others for ever.
/// A query that fails is an error: nobody knows what it would have found.
pub async fn rows_between<M>(
	after: Option<Uuid>,
	last: Uuid,
	db: &DatabaseConnection,
) -> Result<SharedRows, DbErr>
where
	M: ModelTrait + FromQueryResult + Syncable,
{
	let uuid = uuid_column::<M>()?;
	let mut query = M::Entity::find()
		.filter(uuid.lte(uuid_value::<M>(&uuid, last)))
		.order_by_asc(uuid);
	if let Some(after) = after {
		query = query.filter(uuid.gt(uuid_value::<M>(&uuid, after)));
	}
	let mut found = Vec::new();
	for row in db.query_all_raw(query.build(DbBackend::Sqlite)).await? {
		let json = M::from_query_result(&row, "")
			.map_err(|e| e.to_string())
			.and_then(|model| model.to_sync_json().map_err(|e| e.to_string()));
		found.push((read_uuid::<M>(&uuid, &row)?, json));
	}
	for_peers::<M>(found, db).await
}
