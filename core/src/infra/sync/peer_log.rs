//! Per-peer sync log for shared resource changes
//!
//! Each device keeps a log of the changes to shared resources that it made or received.
//! Entries are numbered in the order of arrival (see [`super::log_exchange`]) and are
//! dropped once every peer that reads the log has them.
//!
//! The log is also where a received change is safe. An entry that cannot be applied yet,
//! because a record it points to is missing or because only a newer version knows its
//! model, stays in the log as pending. It is not dropped before it is applied, so the
//! peer that sent it does not have to keep it.

use super::hlc::{HLCGenerator, HLC};
use sea_orm::{
	entity::prelude::*, ConnectionTrait, Database, DatabaseConnection, DbBackend, QueryResult,
	Statement,
};
use serde::{Deserialize, Serialize};
use std::path::Path;
use std::sync::Arc;
use uuid::Uuid;

/// Changes of unknown models that the log keeps for a newer version, over all models.
///
/// More is not lost: the model is marked as incomplete, and the first catch-up with each
/// peer after the update fetches its current state.
const UNKNOWN_LIMIT: UnknownLimit = UnknownLimit {
	entries: 50_000,
	bytes: 64 * 1024 * 1024,
};

#[derive(Clone, Copy)]
struct UnknownLimit {
	entries: i64,
	bytes: i64,
}

/// Local changes logged in one transaction
const LOCAL_BATCH: usize = 500;

/// The columns that [`read_entries`] needs
pub(super) const ENTRY_COLUMNS: &str = "hlc, model_type, record_uuid, change_type, data";

pub(super) fn read_entries(rows: &[QueryResult]) -> Result<Vec<SharedChangeEntry>, PeerLogError> {
	let text = |row: &QueryResult, column: &str| {
		row.try_get::<String>("", column)
			.map_err(|e| PeerLogError::QueryError(e.to_string()))
	};
	rows.iter()
		.map(|row| {
			Ok(SharedChangeEntry {
				hlc: HLC::from_string(&text(row, "hlc")?)
					.map_err(|e| PeerLogError::ParseError(e.to_string()))?,
				model_type: text(row, "model_type")?,
				record_uuid: Uuid::parse_str(&text(row, "record_uuid")?)
					.map_err(|e| PeerLogError::ParseError(e.to_string()))?,
				change_type: ChangeType::from_string(&text(row, "change_type")?)?,
				data: serde_json::from_str(&text(row, "data")?)
					.map_err(|e| PeerLogError::SerializationError(e.to_string()))?,
			})
		})
		.collect()
}

/// The last change of a record that this device applied
#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub struct RecordClock {
	pub hlc: HLC,
	/// The change removed the record
	pub deleted: bool,
}

/// Per-peer sync log
///
/// Manages a separate `sync.db` file per library that contains only
/// this device's changes to shared resources.
pub struct PeerLog {
	library_id: Uuid,
	device_id: Uuid,
	conn: DatabaseConnection,
}

impl PeerLog {
	/// Open or create peer sync log for a library
	pub async fn open(
		library_id: Uuid,
		device_id: Uuid,
		library_path: &Path,
	) -> Result<Self, PeerLogError> {
		Self::open_with_password(library_id, device_id, library_path, None).await
	}

	pub(crate) async fn open_with_password(
		library_id: Uuid,
		device_id: Uuid,
		library_path: &Path,
		password: Option<&crate::infra::db::cipher::LibraryPassword>,
	) -> Result<Self, PeerLogError> {
		let sync_db_path = library_path.join("sync.db");

		let database_url = format!("sqlite://{}?mode=rwc", sync_db_path.display());
		let conn = crate::infra::db::cipher::connect(&database_url, 10, password)
			.await
			.map_err(|e| PeerLogError::ConnectionError(e.to_string()))?;

		// Create tables if they don't exist
		Self::create_tables(&conn).await?;
		let upgrade = async {
			let transaction = crate::infra::db::begin_write(&conn).await?;
			super::log_schema::prepare(&transaction, device_id).await?;
			transaction.commit().await
		};
		upgrade
			.await
			.map_err(|e| PeerLogError::QueryError(e.to_string()))?;

		Ok(Self {
			library_id,
			device_id,
			conn,
		})
	}

	/// Create sync.db tables
	async fn create_tables(conn: &DatabaseConnection) -> Result<(), PeerLogError> {
		conn.execute_raw(Statement::from_string(
			DbBackend::Sqlite,
			"CREATE TABLE IF NOT EXISTS completed_initial_backfills (device_id TEXT PRIMARY KEY)"
				.to_string(),
		))
		.await
		.map_err(|error| PeerLogError::QueryError(error.to_string()))?;

		// shared_changes table
		conn.execute_raw(Statement::from_string(
			DbBackend::Sqlite,
			r#"
			CREATE TABLE IF NOT EXISTS shared_changes (
				hlc TEXT PRIMARY KEY,
				model_type TEXT NOT NULL,
				record_uuid TEXT NOT NULL,
				change_type TEXT NOT NULL,
				data TEXT NOT NULL,
				created_at TEXT NOT NULL
			)
			"#
			.to_string(),
		))
		.await
		.map_err(|e| PeerLogError::QueryError(e.to_string()))?;

		// Keep the conflict clock atomically with pruning, without retaining the payload.
		for sql in [
			"CREATE TABLE IF NOT EXISTS pruned_record_clocks (
				record_uuid TEXT PRIMARY KEY, hlc TEXT NOT NULL
			) WITHOUT ROWID",
			"CREATE TRIGGER IF NOT EXISTS preserve_pruned_clock
			AFTER DELETE ON shared_changes BEGIN
				INSERT INTO pruned_record_clocks (record_uuid, hlc)
				VALUES (OLD.record_uuid, OLD.hlc)
				ON CONFLICT(record_uuid) DO UPDATE SET hlc = excluded.hlc
				WHERE excluded.hlc > pruned_record_clocks.hlc;
			END",
		] {
			conn.execute_raw(Statement::from_string(DbBackend::Sqlite, sql.to_owned()))
				.await
				.map_err(|e| PeerLogError::QueryError(e.to_string()))?;
		}

		// Indexes for efficient queries
		conn.execute_raw(Statement::from_string(
			DbBackend::Sqlite,
			"CREATE INDEX IF NOT EXISTS idx_shared_changes_hlc ON shared_changes(hlc)".to_string(),
		))
		.await
		.map_err(|e| PeerLogError::QueryError(e.to_string()))?;

		conn.execute_raw(Statement::from_string(
			DbBackend::Sqlite,
			"CREATE INDEX IF NOT EXISTS idx_shared_changes_model ON shared_changes(model_type)"
				.to_string(),
		))
		.await
		.map_err(|e| PeerLogError::QueryError(e.to_string()))?;

		conn.execute_raw(Statement::from_string(
			DbBackend::Sqlite,
			"CREATE INDEX IF NOT EXISTS idx_shared_changes_record_hlc ON shared_changes(record_uuid, hlc DESC)".to_string(),
		))
		.await
		.map_err(|e| PeerLogError::QueryError(e.to_string()))?;

		// peer_acks table
		conn.execute_raw(Statement::from_string(
			DbBackend::Sqlite,
			r#"
			CREATE TABLE IF NOT EXISTS peer_acks (
				peer_device_id TEXT PRIMARY KEY,
				last_acked_hlc TEXT NOT NULL,
				acked_at TEXT NOT NULL
			)
			"#
			.to_string(),
		))
		.await
		.map_err(|e| PeerLogError::QueryError(e.to_string()))?;

		// device_resource_watermarks table (per-resource sync tracking)
		super::watermarks::ResourceWatermarkStore::init_table(conn)
			.await
			.map_err(|e| PeerLogError::QueryError(e.to_string()))?;

		// peer_received_watermarks table (shared resource incremental sync)
		super::peer_watermarks::PeerWatermarkStore::init_table(conn)
			.await
			.map_err(|e| PeerLogError::QueryError(e.to_string()))?;

		// backfill_checkpoints table (resumable backfill)
		super::checkpoints::BackfillCheckpointStore::init_table(conn)
			.await
			.map_err(|e| PeerLogError::QueryError(e.to_string()))?;

		// sync_event_log table (persistent event logging)
		conn.execute_raw(Statement::from_string(
			DbBackend::Sqlite,
			r#"
			CREATE TABLE IF NOT EXISTS sync_event_log (
				id INTEGER PRIMARY KEY AUTOINCREMENT,
				timestamp TEXT NOT NULL,
				device_id TEXT NOT NULL,
				event_type TEXT NOT NULL,
				category TEXT NOT NULL,
				severity TEXT NOT NULL,
				summary TEXT NOT NULL,
				details TEXT,
				correlation_id TEXT,
				peer_device_id TEXT,
				model_types TEXT,
				record_count INTEGER,
				duration_ms INTEGER
			)
			"#
			.to_string(),
		))
		.await
		.map_err(|e| PeerLogError::QueryError(e.to_string()))?;

		// Indexes for efficient event queries
		conn.execute_raw(Statement::from_string(
			DbBackend::Sqlite,
			"CREATE INDEX IF NOT EXISTS idx_sync_event_log_timestamp ON sync_event_log(timestamp)"
				.to_string(),
		))
		.await
		.map_err(|e| PeerLogError::QueryError(e.to_string()))?;

		conn.execute_raw(Statement::from_string(
			DbBackend::Sqlite,
			"CREATE INDEX IF NOT EXISTS idx_sync_event_log_device ON sync_event_log(device_id)"
				.to_string(),
		))
		.await
		.map_err(|e| PeerLogError::QueryError(e.to_string()))?;

		conn.execute_raw(Statement::from_string(
			DbBackend::Sqlite,
			"CREATE INDEX IF NOT EXISTS idx_sync_event_log_type ON sync_event_log(event_type)"
				.to_string(),
		))
		.await
		.map_err(|e| PeerLogError::QueryError(e.to_string()))?;

		conn.execute_raw(Statement::from_string(
			DbBackend::Sqlite,
			"CREATE INDEX IF NOT EXISTS idx_sync_event_log_correlation ON sync_event_log(correlation_id)"
				.to_string(),
		))
		.await
		.map_err(|e| PeerLogError::QueryError(e.to_string()))?;

		conn.execute_raw(Statement::from_string(
			DbBackend::Sqlite,
			"CREATE INDEX IF NOT EXISTS idx_sync_event_log_peer ON sync_event_log(peer_device_id)"
				.to_string(),
		))
		.await
		.map_err(|e| PeerLogError::QueryError(e.to_string()))?;

		Ok(())
	}

	/// Append a shared change entry to the log
	///
	/// A change that is already there stays once, and counts as applied from now on.
	pub async fn append(&self, entry: SharedChangeEntry) -> Result<(), PeerLogError> {
		insert(
			&self.conn,
			&entry,
			"ON CONFLICT(hlc) DO UPDATE SET pending = 0",
			false,
		)
		.await?;
		Ok(())
	}

	/// Logs a received change that is not applied yet, and returns whether it is new here.
	pub async fn append_pending(&self, entry: &SharedChangeEntry) -> Result<bool, PeerLogError> {
		let added = insert(&self.conn, entry, "ON CONFLICT(hlc) DO NOTHING", true).await?;
		Ok(added > 0)
	}

	/// Marks a pending change as done, because a newer one of its record is applied.
	pub async fn settle(&self, hlc: HLC) -> Result<(), PeerLogError> {
		self.run(
			"UPDATE shared_changes SET pending = 0 WHERE hlc = ? AND pending = 1",
			[hlc.to_string().into()],
		)
		.await
		.map(|_| ())
	}

	/// The models that have pending changes.
	pub async fn pending_models(&self) -> Result<Vec<String>, PeerLogError> {
		let rows = self
			.all(
				"SELECT DISTINCT model_type FROM shared_changes WHERE pending = 1",
				[],
			)
			.await?;
		rows.iter()
			.map(|row| {
				row.try_get("", "model_type")
					.map_err(|e| PeerLogError::QueryError(e.to_string()))
			})
			.collect()
	}

	/// Pending changes of a model after `after`, oldest first.
	pub async fn pending(
		&self,
		model_type: &str,
		after: Option<HLC>,
		limit: u32,
	) -> Result<Vec<SharedChangeEntry>, PeerLogError> {
		let rows = self
			.all(
				&format!(
					"SELECT {ENTRY_COLUMNS} FROM shared_changes
					WHERE pending = 1 AND model_type = ? AND hlc > ? ORDER BY hlc LIMIT ?"
				),
				[
					model_type.into(),
					after.unwrap_or(HLC::ZERO).to_string().into(),
					limit.into(),
				],
			)
			.await?;
		read_entries(&rows)
	}

	/// Keeps a change of a model that this version does not know, for a later version.
	///
	/// Returns false when the limit is reached. The model is then marked as incomplete.
	pub async fn keep_unknown(&self, entry: &SharedChangeEntry) -> Result<bool, PeerLogError> {
		self.keep_unknown_within(entry, UNKNOWN_LIMIT).await
	}

	async fn keep_unknown_within(
		&self,
		entry: &SharedChangeEntry,
		limit: UnknownLimit,
	) -> Result<bool, PeerLogError> {
		let query_error = |e: DbErr| PeerLogError::QueryError(e.to_string());
		let bytes = i64::try_from(entry.data.to_string().len()).unwrap_or(i64::MAX);
		let transaction = crate::infra::db::begin_write(&self.conn)
			.await
			.map_err(query_error)?;
		let used = transaction
			.query_one_raw(Statement::from_string(
				DbBackend::Sqlite,
				"SELECT COALESCE(SUM(entries), 0) AS entries, COALESCE(SUM(bytes), 0) AS bytes
				FROM unknown_models",
			))
			.await
			.map_err(query_error)?
			.ok_or_else(|| PeerLogError::QueryError("no sum of the unknown models".into()))?;
		let entries: i64 = used.try_get("", "entries").map_err(query_error)?;
		let used: i64 = used.try_get("", "bytes").map_err(query_error)?;
		let fits = entries < limit.entries && used.saturating_add(bytes) <= limit.bytes;
		let added = if fits {
			insert(&transaction, entry, "ON CONFLICT(hlc) DO NOTHING", true).await?
		} else {
			0
		};
		let added = i64::try_from(added).unwrap_or(i64::MAX);
		transaction
			.execute_raw(Statement::from_sql_and_values(
				DbBackend::Sqlite,
				"INSERT INTO unknown_models (model_type, entries, bytes, incomplete)
				VALUES (?, ?, ?, ?)
				ON CONFLICT(model_type) DO UPDATE SET
					entries = entries + excluded.entries,
					bytes = bytes + excluded.bytes,
					incomplete = MAX(incomplete, excluded.incomplete)",
				[
					entry.model_type.as_str().into(),
					added.into(),
					(added * bytes).into(),
					(!fits).into(),
				],
			))
			.await
			.map_err(query_error)?;
		transaction.commit().await.map_err(query_error)?;
		Ok(fits)
	}

	/// Records that this device skipped the state of a model it does not know.
	pub async fn mark_incomplete(&self, model_type: &str) -> Result<(), PeerLogError> {
		self.run(
			"INSERT INTO unknown_models (model_type, incomplete) VALUES (?, 1)
			ON CONFLICT(model_type) DO UPDATE SET incomplete = 1",
			[model_type.into()],
		)
		.await
		.map(|_| ())
	}

	/// The models of newer versions that this device saw.
	pub async fn unknown_models(&self) -> Result<Vec<String>, PeerLogError> {
		let rows = self
			.all("SELECT model_type FROM unknown_models", [])
			.await?;
		rows.iter()
			.map(|row| {
				row.try_get("", "model_type")
					.map_err(|e| PeerLogError::QueryError(e.to_string()))
			})
			.collect()
	}

	/// Forgets that a model was unknown, once this version knows it.
	///
	/// If something of it was skipped, this also forgets how far this device got with each
	/// peer, so that the next catch-ups fetch the full state. Returns whether that is so.
	pub async fn adopt_model(&self, model_type: &str) -> Result<bool, PeerLogError> {
		let query_error = |e: DbErr| PeerLogError::QueryError(e.to_string());
		let transaction = crate::infra::db::begin_write(&self.conn)
			.await
			.map_err(query_error)?;
		let row = transaction
			.query_one_raw(Statement::from_sql_and_values(
				DbBackend::Sqlite,
				"DELETE FROM unknown_models WHERE model_type = ? RETURNING incomplete",
				[model_type.into()],
			))
			.await
			.map_err(query_error)?;
		let incomplete = match row {
			Some(row) => row.try_get::<bool>("", "incomplete").map_err(query_error)?,
			None => false,
		};
		if incomplete {
			for sql in [
				"DELETE FROM peer_log_cursors",
				"DELETE FROM peer_received_watermarks",
			] {
				transaction
					.execute_raw(Statement::from_string(DbBackend::Sqlite, sql))
					.await
					.map_err(query_error)?;
			}
		}
		transaction.commit().await.map_err(query_error)?;
		Ok(incomplete)
	}

	/// Logs changes that this device made and gives each of them its clock.
	///
	/// A clock is greater than every one the device gave before, and it is on disk with
	/// the change, so a restart goes on from there. It is also greater than the clock of
	/// the last change of the record and than `after`, a change that this one answers.
	pub async fn append_local(
		&self,
		clock: &HLCGenerator,
		model_type: &str,
		change_type: ChangeType,
		records: Vec<(Uuid, serde_json::Value)>,
		after: Option<HLC>,
	) -> Result<Vec<SharedChangeEntry>, PeerLogError> {
		let query_error = |e: DbErr| PeerLogError::QueryError(e.to_string());
		let mut entries: Vec<SharedChangeEntry> = Vec::with_capacity(records.len());
		let mut records = records.into_iter().peekable();
		while records.peek().is_some() {
			let transaction = crate::infra::db::begin_write(&self.conn)
				.await
				.map_err(query_error)?;
			for (record_uuid, data) in records.by_ref().take(LOCAL_BATCH) {
				let last = record_clock(&transaction, record_uuid).await?;
				let entry = SharedChangeEntry {
					hlc: clock.next_after(last.map(|last| last.hlc).max(after)),
					model_type: model_type.to_string(),
					record_uuid,
					change_type,
					data,
				};
				insert(&transaction, &entry, "", false).await?;
				entries.push(entry);
			}
			transaction
				.execute_raw(Statement::from_sql_and_values(
					DbBackend::Sqlite,
					"UPDATE sync_log_state SET last_clock = ?",
					[clock.last().map(|last| last.to_string()).into()],
				))
				.await
				.map_err(query_error)?;
			transaction.commit().await.map_err(query_error)?;
		}
		Ok(entries)
	}

	/// Sets the clock to where this device was before it restarted.
	pub async fn resume_clock(&self, clock: &HLCGenerator) -> Result<(), PeerLogError> {
		let read = |row: Option<QueryResult>| -> Result<Option<HLC>, PeerLogError> {
			let text = row
				.map(|row| row.try_get::<Option<String>>("", "hlc"))
				.transpose()
				.map_err(|e| PeerLogError::QueryError(e.to_string()))?;
			text.flatten()
				.map(|text| HLC::from_string(&text))
				.transpose()
				.map_err(|e| PeerLogError::ParseError(e.to_string()))
		};
		let own = self
			.one("SELECT last_clock AS hlc FROM sync_log_state", [])
			.await?;
		if let Some(own) = read(own)? {
			clock.resume(own);
		}
		// Clocks of peers count too, as far as this device follows them.
		let horizon = format!("{:016x}", clock.horizon().saturating_add(1));
		let seen = self
			.one(
				"SELECT MAX(hlc) AS hlc FROM shared_changes WHERE hlc < ?",
				[horizon.into()],
			)
			.await?;
		if let Some(seen) = read(seen)? {
			clock.update(seen);
		}
		Ok(())
	}

	/// Get changes since a given HLC, up to an optional limit, in the order of their clocks
	///
	/// This is how a peer on 3.20 or older reads the log. It does not get pending changes:
	/// one of a model that it does not know ends its whole catch-up.
	///
	/// Passing `limit = Some(N)` pushes `LIMIT N` into SQL so the sender never
	/// materializes the whole log when only a batch is needed. `None` returns
	/// every row (used by tests and bulk maintenance paths only).
	pub async fn get_since(
		&self,
		since: Option<HLC>,
		limit: Option<usize>,
	) -> Result<Vec<SharedChangeEntry>, PeerLogError> {
		// Clamp to i64::MAX so a ludicrously large usize never wraps into a
		// negative value when SQLite binds the parameter.
		let limit = limit.map_or(-1, |limit| i64::try_from(limit).unwrap_or(i64::MAX));
		let since = since.map_or_else(String::new, |since| since.to_string());
		let rows = self
			.all(
				&format!(
					"SELECT {ENTRY_COLUMNS} FROM shared_changes
					WHERE hlc > ? AND pending = 0 ORDER BY hlc ASC LIMIT ?"
				),
				[since.into(), limit.into()],
			)
			.await?;
		read_entries(&rows)
	}

	/// Get the maximum HLC from the peer log
	///
	/// Returns the most recent HLC across all shared changes.
	/// This represents the current shared watermark for this device.
	pub async fn get_max_hlc(&self) -> Result<Option<HLC>, PeerLogError> {
		let result = self
			.conn
			.query_one_raw(Statement::from_string(
				DbBackend::Sqlite,
				"SELECT MAX(hlc) as max_hlc FROM shared_changes".to_string(),
			))
			.await
			.map_err(|e| PeerLogError::QueryError(e.to_string()))?;

		match result {
			Some(row) => {
				let hlc_str: Option<String> = row.try_get("", "max_hlc").ok();

				if let Some(hlc_s) = hlc_str {
					let hlc = HLC::from_string(&hlc_s)
						.map_err(|e| PeerLogError::ParseError(e.to_string()))?;
					Ok(Some(hlc))
				} else {
					Ok(None)
				}
			}
			None => Ok(None),
		}
	}

	/// Record the acknowledgement of a peer on 3.20 or older
	///
	/// It covers what the log holds now with a clock up to `up_to_hlc`. A change that
	/// arrives later with an older clock is not acknowledged by it. A peer that confirms
	/// positions is more exact, so its acknowledgements by clock do not count.
	pub async fn record_ack(&self, peer_id: Uuid, up_to_hlc: HLC) -> Result<(), PeerLogError> {
		self.run(
			"INSERT INTO peer_log_receipts (peer_device_id, seq, up_to_hlc, updated_at)
			SELECT ?, last_seq, ?, ? FROM sync_log_state WHERE true
			ON CONFLICT(peer_device_id) DO UPDATE SET
				seq = excluded.seq, up_to_hlc = excluded.up_to_hlc,
				updated_at = excluded.updated_at
			WHERE up_to_hlc IS NOT NULL",
			[
				peer_id.to_string().into(),
				up_to_hlc.to_string().into(),
				crate::timestamp::Timestamp::now().to_rfc3339().into(),
			],
		)
		.await
		.map(|_| ())
	}

	/// Prune the applied entries that every peer that reads this log has
	///
	/// A device that never read the log is not waited for: it starts with the full state.
	/// Our own ID is left out defensively, because it would never move.
	pub async fn prune_acked(&self) -> Result<usize, PeerLogError> {
		let pruned = self
			.run(
				"DELETE FROM shared_changes
				WHERE pending = 0
				AND seq <= (SELECT MIN(seq) FROM peer_log_receipts WHERE peer_device_id != ?1)
				AND hlc <= COALESCE(
					(SELECT MIN(up_to_hlc) FROM peer_log_receipts WHERE peer_device_id != ?1), 'g'
				)",
				[self.device_id.to_string().into()],
			)
			.await?;
		Ok(pruned as usize)
	}

	/// Count total entries in log
	pub async fn count(&self) -> Result<usize, PeerLogError> {
		let result = self
			.conn
			.query_one_raw(Statement::from_string(
				DbBackend::Sqlite,
				"SELECT COUNT(*) as count FROM shared_changes".to_string(),
			))
			.await
			.map_err(|e| PeerLogError::QueryError(e.to_string()))?;

		match result {
			Some(row) => {
				let count: i64 = row
					.try_get("", "count")
					.map_err(|e| PeerLogError::QueryError(e.to_string()))?;
				Ok(count as usize)
			}
			None => Ok(0),
		}
	}

	/// Get the latest HLC for a specific record UUID
	///
	/// Used for conflict resolution - returns the most recent HLC that was applied
	/// for this record, so we can compare incoming changes against what we've already seen.
	pub async fn get_latest_hlc_for_record(
		&self,
		record_uuid: Uuid,
	) -> Result<Option<HLC>, PeerLogError> {
		let clock = self.record_clock(record_uuid).await?;
		Ok(clock.map(|clock| clock.hlc))
	}

	/// The last change of a record that this device applied, also after it left the log
	pub async fn record_clock(
		&self,
		record_uuid: Uuid,
	) -> Result<Option<RecordClock>, PeerLogError> {
		record_clock(&self.conn, record_uuid).await
	}

	/// Check whether this device has already applied an initial snapshot.
	pub(crate) async fn has_completed_initial_backfill(&self) -> Result<bool, DbErr> {
		let row = self
			.conn
			.query_one_raw(Statement::from_sql_and_values(
				DbBackend::Sqlite,
				"SELECT 1 FROM completed_initial_backfills WHERE device_id = ?",
				[self.device_id.to_string().into()],
			))
			.await?;
		Ok(row.is_some())
	}

	/// Record the initial download even when it yielded no device-owned rows.
	pub(crate) async fn complete_initial_backfill(&self) -> Result<(), DbErr> {
		self.conn
			.execute_raw(Statement::from_sql_and_values(
				DbBackend::Sqlite,
				"INSERT OR IGNORE INTO completed_initial_backfills (device_id) VALUES (?)",
				[self.device_id.to_string().into()],
			))
			.await?;
		Ok(())
	}

	/// Get database connection (for advanced queries)
	pub fn conn(&self) -> &DatabaseConnection {
		&self.conn
	}

	pub(super) fn device_id(&self) -> Uuid {
		self.device_id
	}
}

/// Writes one entry and returns how many rows changed. The log numbers it by itself.
async fn insert<C: ConnectionTrait>(
	conn: &C,
	entry: &SharedChangeEntry,
	on_conflict: &str,
	pending: bool,
) -> Result<u64, PeerLogError> {
	let data = serde_json::to_string(&entry.data)
		.map_err(|e| PeerLogError::SerializationError(e.to_string()))?;
	let result = conn
		.execute_raw(Statement::from_sql_and_values(
			DbBackend::Sqlite,
			format!(
				"INSERT INTO shared_changes ({ENTRY_COLUMNS}, created_at, pending)
				VALUES (?, ?, ?, ?, ?, ?, ?) {on_conflict}"
			),
			[
				entry.hlc.to_string().into(),
				entry.model_type.as_str().into(),
				entry.record_uuid.to_string().into(),
				entry.change_type.to_string().into(),
				data.into(),
				crate::timestamp::Timestamp::now().to_rfc3339().into(),
				pending.into(),
			],
		))
		.await
		.map_err(|e| PeerLogError::QueryError(e.to_string()))?;
	Ok(result.rows_affected())
}

async fn record_clock<C: ConnectionTrait>(
	conn: &C,
	record_uuid: Uuid,
) -> Result<Option<RecordClock>, PeerLogError> {
	let row = conn
		.query_one_raw(Statement::from_sql_and_values(
			DbBackend::Sqlite,
			"SELECT hlc, change_type = 'delete' AS deleted FROM shared_changes
			WHERE record_uuid = ?1 AND pending = 0
			UNION ALL SELECT hlc, deleted_model IS NOT NULL FROM pruned_record_clocks
			WHERE record_uuid = ?1
			ORDER BY hlc DESC LIMIT 1",
			[record_uuid.to_string().into()],
		))
		.await
		.map_err(|e| PeerLogError::QueryError(e.to_string()))?;
	let Some(row) = row else { return Ok(None) };
	let hlc: String = row
		.try_get("", "hlc")
		.map_err(|e| PeerLogError::QueryError(e.to_string()))?;
	Ok(Some(RecordClock {
		hlc: HLC::from_string(&hlc).map_err(|e| PeerLogError::ParseError(e.to_string()))?,
		deleted: row
			.try_get("", "deleted")
			.map_err(|e| PeerLogError::QueryError(e.to_string()))?,
	}))
}

/// Entry in the shared changes log
#[derive(Debug, Clone, Serialize, Deserialize, Eq, PartialEq)]
pub struct SharedChangeEntry {
	pub hlc: HLC,
	pub model_type: String,
	pub record_uuid: Uuid,
	pub change_type: ChangeType,
	pub data: serde_json::Value,
}

/// Type of database change
#[derive(Debug, Clone, Copy, Serialize, Deserialize, Eq, PartialEq)]
pub enum ChangeType {
	Insert,
	Update,
	Delete,
}

impl ChangeType {
	pub fn to_string(&self) -> String {
		match self {
			ChangeType::Insert => "insert".to_string(),
			ChangeType::Update => "update".to_string(),
			ChangeType::Delete => "delete".to_string(),
		}
	}

	pub fn from_string(s: &str) -> Result<Self, PeerLogError> {
		match s {
			"insert" => Ok(ChangeType::Insert),
			"update" => Ok(ChangeType::Update),
			"delete" => Ok(ChangeType::Delete),
			_ => Err(PeerLogError::ParseError(format!(
				"Invalid change type: {}",
				s
			))),
		}
	}
}

/// PeerLog errors
#[derive(Debug, thiserror::Error)]
pub enum PeerLogError {
	#[error("Database connection error: {0}")]
	ConnectionError(String),

	#[error("Database query error: {0}")]
	QueryError(String),

	#[error("Serialization error: {0}")]
	SerializationError(String),

	#[error("Parse error: {0}")]
	ParseError(String),
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::infra::sync::time_source::SystemTimeSource;
	use tempfile::TempDir;

	async fn create_test_peer_log() -> (PeerLog, TempDir) {
		let temp_dir = TempDir::new().unwrap();
		let library_id = Uuid::new_v4();
		let device_id = Uuid::new_v4();

		let peer_log = PeerLog::open(library_id, device_id, temp_dir.path())
			.await
			.unwrap();

		(peer_log, temp_dir)
	}

	#[tokio::test]
	async fn initial_backfill_completion_survives_reopen_and_is_device_scoped() {
		let (log, temp) = create_test_peer_log().await;
		let (library, device) = (log.library_id, log.device_id);
		assert!(!log.has_completed_initial_backfill().await.unwrap());
		log.complete_initial_backfill().await.unwrap();
		log.complete_initial_backfill().await.unwrap();
		drop(log);
		let reopened = PeerLog::open(library, device, temp.path()).await.unwrap();
		assert!(reopened.has_completed_initial_backfill().await.unwrap());
		let other = PeerLog::open(library, Uuid::new_v4(), temp.path())
			.await
			.unwrap();
		assert!(!other.has_completed_initial_backfill().await.unwrap());
	}

	#[tokio::test]
	async fn test_append_and_retrieve() {
		let (peer_log, _temp) = create_test_peer_log().await;
		let time = SystemTimeSource;

		let entry = SharedChangeEntry {
			hlc: HLC::now(peer_log.device_id, &time),
			model_type: "tag".to_string(),
			record_uuid: Uuid::new_v4(),
			change_type: ChangeType::Insert,
			data: serde_json::json!({"name": "test"}),
		};

		peer_log.append(entry.clone()).await.unwrap();

		let entries = peer_log.get_since(None, None).await.unwrap();
		assert_eq!(entries.len(), 1);
		assert_eq!(entries[0].model_type, "tag");
	}

	#[tokio::test]
	async fn test_ack_and_prune() {
		let (peer_log, _temp) = create_test_peer_log().await;
		let time = SystemTimeSource;

		// Add 3 entries
		for i in 0..3 {
			let entry = SharedChangeEntry {
				hlc: HLC::generate(None, peer_log.device_id, &time),
				model_type: "tag".to_string(),
				record_uuid: Uuid::new_v4(),
				change_type: ChangeType::Insert,
				data: serde_json::json!({"name": format!("tag{}", i)}),
			};
			peer_log.append(entry).await.unwrap();
			tokio::time::sleep(tokio::time::Duration::from_millis(10)).await;
		}

		let entries = peer_log.get_since(None, None).await.unwrap();
		assert_eq!(entries.len(), 3);

		// Peer A acks first 2
		let peer_a = Uuid::new_v4();
		peer_log.record_ack(peer_a, entries[1].hlc).await.unwrap();

		// Peer B acks all 3
		let peer_b = Uuid::new_v4();
		peer_log.record_ack(peer_b, entries[2].hlc).await.unwrap();

		// Prune - should remove first 2 (min ack)
		let pruned = peer_log.prune_acked().await.unwrap();
		assert_eq!(pruned, 2);

		let remaining = peer_log.get_since(None, None).await.unwrap();
		assert_eq!(remaining.len(), 1);
	}

	fn unknown(model_type: &str, timestamp: u64) -> SharedChangeEntry {
		SharedChangeEntry {
			hlc: HLC {
				timestamp,
				counter: 0,
				device_id: Uuid::from_u128(7),
			},
			model_type: model_type.into(),
			record_uuid: Uuid::new_v4(),
			change_type: ChangeType::Insert,
			data: serde_json::json!({ "text": "0123456789" }),
		}
	}

	#[tokio::test]
	async fn changes_of_an_unknown_model_wait_up_to_a_limit() {
		let (log, _temp) = create_test_peer_log().await;
		let peer = Uuid::new_v4();
		let limit = UnknownLimit {
			entries: 2,
			bytes: 1_000,
		};
		let first = unknown("future", 1);
		for _ in 0..2 {
			assert!(log.keep_unknown_within(&first, limit).await.unwrap());
		}
		let position = log.position_of(first.hlc).await.unwrap().unwrap();
		log.set_cursor(peer, position).await.unwrap();

		// It is neither shown to an older peer nor pruned, and gives the record no clock.
		log.record_ack(peer, unknown("future", 9).hlc)
			.await
			.unwrap();
		assert_eq!(log.prune_acked().await.unwrap(), 0);
		assert!(log.get_since(None, None).await.unwrap().is_empty());
		assert_eq!(log.record_clock(first.record_uuid).await.unwrap(), None);
		assert_eq!(log.unknown_models().await.unwrap(), ["future"]);

		// Known now, and nothing is missing.
		assert!(!log.adopt_model("future").await.unwrap());
		assert_eq!(log.cursor(peer).await.unwrap(), Some(position));

		// The limit counts all models together, and what is over it is fetched again.
		for (model, at) in [("future", 2), ("other", 3)] {
			assert!(log
				.keep_unknown_within(&unknown(model, at), limit)
				.await
				.unwrap());
		}
		assert!(!log
			.keep_unknown_within(&unknown("third", 4), limit)
			.await
			.unwrap());
		assert_eq!(log.pending_models().await.unwrap(), ["future", "other"]);
		assert!(!log.adopt_model("other").await.unwrap());
		assert!(log.cursor(peer).await.unwrap().is_some());
		assert!(log.adopt_model("third").await.unwrap());
		assert_eq!(log.cursor(peer).await.unwrap(), None);

		// One large change can be too much too.
		let mut large = unknown("large", 5);
		large.data = serde_json::json!("x".repeat(1_000));
		assert!(!log.keep_unknown_within(&large, limit).await.unwrap());
		assert!(log.adopt_model("large").await.unwrap());
	}

	#[tokio::test]
	async fn a_waiting_change_is_done_once_it_or_a_newer_one_is_applied() {
		let (log, _temp) = create_test_peer_log().await;
		let (first, second) = (unknown("tag", 1), unknown("tag", 2));
		assert!(log.append_pending(&first).await.unwrap());
		assert!(!log.append_pending(&first).await.unwrap());
		assert!(log.append_pending(&second).await.unwrap());
		let waiting = log.pending("tag", None, 1).await.unwrap();
		assert_eq!(waiting, [first.clone()]);
		let waiting = log.pending("tag", Some(first.hlc), 10).await.unwrap();
		assert_eq!(waiting, [second.clone()]);

		log.append(first.clone()).await.unwrap();
		log.settle(second.hlc).await.unwrap();
		assert!(log.pending_models().await.unwrap().is_empty());
		// It stays applied when it arrives once more.
		assert!(!log.append_pending(&first).await.unwrap());
		assert!(log.pending_models().await.unwrap().is_empty());
		assert_eq!(log.count().await.unwrap(), 2);
	}

	/// The tables of `sync.db` as 3.20 creates them, as far as this version changes them.
	const SCHEMA_3_20: &str = "
		CREATE TABLE shared_changes (
			hlc TEXT PRIMARY KEY, model_type TEXT NOT NULL, record_uuid TEXT NOT NULL,
			change_type TEXT NOT NULL, data TEXT NOT NULL, created_at TEXT NOT NULL
		);
		CREATE TABLE pruned_record_clocks (
			record_uuid TEXT PRIMARY KEY, hlc TEXT NOT NULL
		) WITHOUT ROWID;
		CREATE TRIGGER preserve_pruned_clock AFTER DELETE ON shared_changes BEGIN
			INSERT INTO pruned_record_clocks (record_uuid, hlc)
			VALUES (OLD.record_uuid, OLD.hlc)
			ON CONFLICT(record_uuid) DO UPDATE SET hlc = excluded.hlc
			WHERE excluded.hlc > pruned_record_clocks.hlc;
		END;
		CREATE TABLE peer_acks (
			peer_device_id TEXT PRIMARY KEY, last_acked_hlc TEXT NOT NULL, acked_at TEXT NOT NULL
		);
		CREATE TABLE peer_received_watermarks (
			device_uuid TEXT NOT NULL, peer_device_uuid TEXT NOT NULL,
			max_received_hlc TEXT NOT NULL, updated_at TEXT NOT NULL,
			PRIMARY KEY (device_uuid, peer_device_uuid)
		);";

	#[tokio::test]
	async fn a_log_of_3_20_is_upgraded_once_and_keeps_its_changes() {
		use crate::{
			infra::sync::{
				log_exchange::{LogCursor, LogPage},
				time_source::FakeTimeSource,
			},
			service::network::protocol::frame::Room,
		};

		async fn read_page(log: &PeerLog, peer: Uuid) -> (LogPage, bool) {
			let start = log.start_page(peer, LogCursor::Start).await.unwrap();
			let needs_state = start.needs_state;
			let page = log.fill_page(start, 10, Room::new(1024 * 1024)).await;
			(page.unwrap(), needs_state)
		}

		let dir = TempDir::new().unwrap();
		let (device, bob, carol) = (Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4());
		let now = 1_800_000_000_000;
		let clock = |timestamp, device_id| HLC {
			timestamp,
			counter: 3,
			device_id,
		};
		// Logged in this order. Our own clock was ahead once, and that change is pruned.
		let logged = [
			clock(now, device),
			clock(now - 9, bob),
			clock(now - 5, device),
		];
		let (record, own_last) = (Uuid::new_v4(), clock(now + 60_000, device));
		{
			let url = format!("sqlite://{}?mode=rwc", dir.path().join("sync.db").display());
			let old = Database::connect(&url).await.unwrap();
			old.execute_unprepared(SCHEMA_3_20).await.unwrap();
			for hlc in logged {
				old.execute_unprepared(&format!(
					"INSERT INTO shared_changes VALUES
					('{hlc}', 'tag', '{record}', 'update', '{{}}', '2026-12-01T00:00:00Z')"
				))
				.await
				.unwrap();
			}
			old.execute_unprepared(&format!(
				"INSERT INTO pruned_record_clocks VALUES ('{record}', '{own_last}');
				INSERT INTO peer_acks VALUES ('{bob}', '{own_last}', '2026-12-01T00:00:00Z');
				INSERT INTO peer_received_watermarks VALUES
				('{device}', '{bob}', '{own_last}', '2026-12-01T00:00:00Z');"
			))
			.await
			.unwrap();
			old.close().await.unwrap();
		}

		for run in 0..2 {
			let log = PeerLog::open(Uuid::nil(), device, dir.path())
				.await
				.unwrap();
			// The old watermark can hide changes, so the first catch-up starts over.
			assert_eq!(log.cursor(bob).await.unwrap(), None);
			let watermarks = super::super::PeerWatermarkStore::new(device);
			assert_eq!(watermarks.get(log.conn(), bob).await.unwrap(), None);
			// So can the old acknowledgement of Bob.
			assert_eq!(log.prune_acked().await.unwrap(), 0);

			let (page, state) = read_page(&log, carol).await;
			let order: Vec<_> = page.entries.iter().map(|entry| entry.hlc).collect();
			assert_eq!(order, logged, "run {run}");
			assert_eq!((page.position.seq, state), (3, true));

			let generator = HLCGenerator::new(device, Arc::new(FakeTimeSource::new(now)));
			log.resume_clock(&generator).await.unwrap();
			assert!(generator.next() > own_last);
		}

		// An older version opens the log again and writes to it: the numbers go on.
		let log = PeerLog::open(Uuid::nil(), device, dir.path())
			.await
			.unwrap();
		log.conn()
			.execute_unprepared(&format!(
				"INSERT INTO shared_changes
				(hlc, model_type, record_uuid, change_type, data, created_at) VALUES
				('{}', 'tag', '{record}', 'delete', '{{}}', '2026-12-01T00:00:00Z')",
				clock(now + 90_000, device)
			))
			.await
			.unwrap();
		let (page, _) = read_page(&log, carol).await;
		assert_eq!((page.entries.len(), page.position.seq), (4, 4));
	}
}
