//! # Records that wait for another record
//!
//! A file can arrive before the content or the folder it refers to. A change of a shared
//! record then waits in the log. A record that another device owns has no log here, and
//! neither has a row of a full state without a clock, so `sync.db` keeps those itself. The
//! catch-up can then move on: a restart does not lose what it left behind.
//!
//! Only the latest version of a record waits.

use sea_orm::QueryResult;
use uuid::Uuid;

use super::{PeerLog, PeerLogError};
use crate::timestamp::Timestamp;

/// A record that cannot be stored before another one is here
#[derive(Debug, Clone, PartialEq)]
pub struct WaitingRecord {
	pub model_type: String,
	pub record_uuid: Uuid,
	/// The record it refers to, if that is known
	pub missing: Option<Uuid>,
	pub changed_at: Timestamp,
	pub change: serde_json::Value,
}

pub(super) const TABLE: &str = "CREATE TABLE IF NOT EXISTS waiting_records (
	model_type TEXT NOT NULL,
	record_uuid TEXT NOT NULL,
	missing_uuid TEXT,
	changed_at TEXT NOT NULL,
	change TEXT NOT NULL,
	PRIMARY KEY (model_type, record_uuid)
)";

fn read<T>(value: Result<T, impl std::fmt::Display>) -> Result<T, PeerLogError> {
	value.map_err(|e| PeerLogError::ParseError(e.to_string()))
}

fn uuid(row: &QueryResult, column: &str) -> Result<Uuid, PeerLogError> {
	let text: String = read(row.try_get("", column))?;
	read(Uuid::parse_str(&text))
}

impl PeerLog {
	/// Keeps a record until it can be stored, unless a newer version of it waits already.
	pub async fn keep_waiting(&self, record: &WaitingRecord) -> Result<(), PeerLogError> {
		let change = serde_json::to_string(&record.change)
			.map_err(|e| PeerLogError::SerializationError(e.to_string()))?;
		self.run(
			"INSERT INTO waiting_records
			(model_type, record_uuid, missing_uuid, changed_at, change) VALUES (?, ?, ?, ?, ?)
			ON CONFLICT(model_type, record_uuid) DO UPDATE SET
				missing_uuid = excluded.missing_uuid, changed_at = excluded.changed_at,
				change = excluded.change
			WHERE excluded.changed_at >= waiting_records.changed_at",
			[
				record.model_type.as_str().into(),
				record.record_uuid.to_string().into(),
				record.missing.map(|uuid| uuid.to_string()).into(),
				record.changed_at.to_rfc3339().into(),
				change.into(),
			],
		)
		.await
		.map(|_| ())
	}

	/// The version of a record that waits.
	pub async fn waiting_record(
		&self,
		model_type: &str,
		record_uuid: Uuid,
	) -> Result<Option<WaitingRecord>, PeerLogError> {
		let row = self
			.one(
				"SELECT missing_uuid, changed_at, change FROM waiting_records
				WHERE model_type = ? AND record_uuid = ?",
				[model_type.into(), record_uuid.to_string().into()],
			)
			.await?;
		let Some(row) = row else { return Ok(None) };
		let missing: Option<String> = read(row.try_get("", "missing_uuid"))?;
		let changed_at: String = read(row.try_get("", "changed_at"))?;
		let change: String = read(row.try_get("", "change"))?;
		Ok(Some(WaitingRecord {
			model_type: model_type.to_string(),
			record_uuid,
			missing: missing
				.map(|uuid| read(Uuid::parse_str(&uuid)))
				.transpose()?,
			changed_at: read(Timestamp::parse_from_rfc3339(&changed_at))?,
			change: read(serde_json::from_str(&change))?,
		}))
	}

	/// The model and the UUID of each record that waits, in the order in which they came.
	pub async fn waiting_records(&self) -> Result<Vec<(String, Uuid)>, PeerLogError> {
		let rows = self
			.all(
				"SELECT model_type, record_uuid FROM waiting_records ORDER BY rowid",
				[],
			)
			.await?;
		rows.iter()
			.map(|row| {
				Ok((
					read(row.try_get("", "model_type"))?,
					uuid(row, "record_uuid")?,
				))
			})
			.collect()
	}

	/// Drops a record that waited: it is stored now, or its owner has another version or none.
	/// With `until`, a version that is newer than that stays.
	pub async fn stop_waiting(
		&self,
		record_uuid: Uuid,
		until: Option<Timestamp>,
	) -> Result<bool, PeerLogError> {
		let removed = self
			.run(
				"DELETE FROM waiting_records WHERE record_uuid = ?1
				AND (?2 IS NULL OR changed_at <= ?2)",
				[
					record_uuid.to_string().into(),
					until.map(|at| at.to_rfc3339()).into(),
				],
			)
			.await?;
		Ok(removed > 0)
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[tokio::test]
	async fn only_the_latest_version_of_a_record_waits_also_after_a_restart() {
		let dir = tempfile::tempdir().unwrap();
		let (library, device) = (Uuid::new_v4(), Uuid::new_v4());
		let log = PeerLog::open(library, device, dir.path()).await.unwrap();
		let at = |second| Timestamp::from_timestamp(second, 0).unwrap();
		let record = |second| WaitingRecord {
			model_type: "entry".into(),
			record_uuid: Uuid::from_u128(1),
			missing: Some(Uuid::from_u128(second as u128)),
			changed_at: at(second),
			change: serde_json::json!({ "size": second }),
		};
		log.keep_waiting(&record(20)).await.unwrap();
		log.keep_waiting(&record(10)).await.unwrap();
		drop(log);

		let log = PeerLog::open(library, device, dir.path()).await.unwrap();
		let uuid = Uuid::from_u128(1);
		let all = log.waiting_records().await.unwrap();
		assert_eq!(all, [("entry".to_string(), uuid)]);
		let waiting = log.waiting_record("entry", uuid).await.unwrap();
		assert_eq!(waiting, Some(record(20)));

		// An older version of the record says nothing about the one that waits.
		assert!(!log.stop_waiting(uuid, Some(at(19))).await.unwrap());
		assert!(log.stop_waiting(uuid, Some(at(20))).await.unwrap());
		assert_eq!(log.waiting_record("entry", uuid).await.unwrap(), None);

		// Without the name of the missing record it waits for the next try.
		let unknown = WaitingRecord {
			missing: None,
			..record(30)
		};
		log.keep_waiting(&unknown).await.unwrap();
		let waiting = log.waiting_record("entry", uuid).await.unwrap();
		assert_eq!(waiting, Some(unknown));
		assert!(log.stop_waiting(uuid, None).await.unwrap());
		assert!(log.waiting_records().await.unwrap().is_empty());
	}
}
