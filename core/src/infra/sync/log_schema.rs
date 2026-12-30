//! # Schema of the shared log
//!
//! `sync.db` has no migrator: [`PeerLog::open`](super::PeerLog::open) creates what is
//! missing. This module adds what a catch-up by position needs, and turns a log of
//! WingDrive 3.20 and older into one. New and old logs take the same steps, so there is
//! one way to get the current schema.
//!
//! Everything old stays where an older version looks for it. The numbering lives in
//! triggers, which also run when an older version opens the log and writes to it.

use sea_orm::{ConnectionTrait, DbBackend, DbErr, Statement};
use uuid::Uuid;

/// Runs that keep their own row in `sync_log_epochs`. A peer that was away for more of
/// them gets the full state once, which costs time but no change.
const KEPT_EPOCHS: u32 = 1000;

const TABLES: &[&str] = &[
	// One row: the last number given, the greatest number pruned, the last clock given.
	"CREATE TABLE IF NOT EXISTS sync_log_state (
		id INTEGER PRIMARY KEY CHECK (id = 1),
		last_seq INTEGER NOT NULL,
		pruned_seq INTEGER NOT NULL,
		last_clock TEXT
	)",
	// The runs of the daemon that wrote to the log, with the first number of each.
	"CREATE TABLE IF NOT EXISTS sync_log_epochs (
		first_seq INTEGER PRIMARY KEY,
		epoch TEXT NOT NULL UNIQUE
	)",
	// How far this device got in the log of each peer.
	"CREATE TABLE IF NOT EXISTS peer_log_cursors (
		device_uuid TEXT NOT NULL,
		peer_device_uuid TEXT NOT NULL,
		epoch TEXT NOT NULL,
		seq INTEGER NOT NULL,
		state_seq INTEGER NOT NULL,
		state TEXT,
		deletions_after TEXT,
		updated_at TEXT NOT NULL,
		PRIMARY KEY (device_uuid, peer_device_uuid)
	)",
	// How far each peer got in the log of this device. `up_to_hlc` is only set for a peer
	// that runs 3.20 or older and acknowledges by clock.
	"CREATE TABLE IF NOT EXISTS peer_log_receipts (
		peer_device_id TEXT PRIMARY KEY,
		seq INTEGER NOT NULL,
		up_to_hlc TEXT,
		updated_at TEXT NOT NULL
	)",
	// Models that only a newer version knows, with what the log keeps of them.
	"CREATE TABLE IF NOT EXISTS unknown_models (
		model_type TEXT PRIMARY KEY,
		entries INTEGER NOT NULL DEFAULT 0,
		bytes INTEGER NOT NULL DEFAULT 0,
		incomplete INTEGER NOT NULL DEFAULT 0
	)",
	super::waiting::TABLE,
];

const INDEXES_AND_TRIGGERS: &[&str] = &[
	"CREATE UNIQUE INDEX IF NOT EXISTS idx_shared_changes_seq ON shared_changes(seq)",
	"CREATE INDEX IF NOT EXISTS idx_shared_changes_pending
		ON shared_changes(model_type, hlc) WHERE pending = 1",
	"CREATE TRIGGER IF NOT EXISTS number_shared_change
	AFTER INSERT ON shared_changes WHEN NEW.seq IS NULL BEGIN
		UPDATE sync_log_state SET last_seq = last_seq + 1 WHERE id = 1;
		UPDATE shared_changes SET seq = (SELECT last_seq FROM sync_log_state WHERE id = 1)
		WHERE hlc = NEW.hlc;
	END",
];

/// Remembers the clock of a pruned change, and that it was a deletion. The snapshot of
/// the current state cannot say that a record is gone.
const PRUNE_TRIGGER: &str = "CREATE TRIGGER preserve_pruned_clock
	AFTER DELETE ON shared_changes BEGIN
		INSERT INTO pruned_record_clocks (record_uuid, hlc, deleted_model)
		VALUES (OLD.record_uuid, OLD.hlc,
			CASE OLD.change_type WHEN 'delete' THEN OLD.model_type END)
		ON CONFLICT(record_uuid) DO UPDATE
		SET hlc = excluded.hlc, deleted_model = excluded.deleted_model
		WHERE excluded.hlc > pruned_record_clocks.hlc;
		UPDATE sync_log_state SET pruned_seq = MAX(pruned_seq, OLD.seq) WHERE id = 1;
	END";

async fn run<C: ConnectionTrait>(conn: &C, sql: &str) -> Result<(), DbErr> {
	let statement = Statement::from_string(DbBackend::Sqlite, sql.to_owned());
	conn.execute_raw(statement).await.map(|_| ())
}

async fn has_column<C: ConnectionTrait>(
	conn: &C,
	table: &str,
	column: &str,
) -> Result<bool, DbErr> {
	let row = conn
		.query_one_raw(Statement::from_sql_and_values(
			DbBackend::Sqlite,
			"SELECT 1 FROM pragma_table_info(?) WHERE name = ?",
			[table.into(), column.into()],
		))
		.await?;
	Ok(row.is_some())
}

/// Brings the log to the current schema and starts the epoch of this run.
///
/// Call it in one write transaction, so that a log is never half upgraded.
pub(super) async fn prepare<C: ConnectionTrait>(conn: &C, device_id: Uuid) -> Result<(), DbErr> {
	for sql in TABLES {
		run(conn, sql).await?;
	}
	if !has_column(conn, "shared_changes", "seq").await? {
		number_existing_log(conn, device_id).await?;
	}
	// The table is older than the pages of the full state.
	if !has_column(conn, "peer_log_cursors", "state").await? {
		run(conn, "ALTER TABLE peer_log_cursors ADD COLUMN state TEXT").await?;
	}
	for sql in INDEXES_AND_TRIGGERS {
		run(conn, sql).await?;
	}
	start_epoch(conn).await
}

/// Numbers a log from before changes had numbers, and drops what its clocks claimed.
async fn number_existing_log<C: ConnectionTrait>(conn: &C, device_id: Uuid) -> Result<(), DbErr> {
	run(conn, "ALTER TABLE shared_changes ADD COLUMN seq INTEGER").await?;
	run(
		conn,
		"ALTER TABLE shared_changes ADD COLUMN pending INTEGER NOT NULL DEFAULT 0",
	)
	.await?;
	run(
		conn,
		"ALTER TABLE pruned_record_clocks ADD COLUMN deleted_model TEXT",
	)
	.await?;
	// Rows were only ever added at the end, so their order is the order of arrival.
	run(conn, "UPDATE shared_changes SET seq = rowid").await?;
	run(conn, "DROP TRIGGER IF EXISTS preserve_pruned_clock").await?;
	run(conn, PRUNE_TRIGGER).await?;

	conn.execute_raw(Statement::from_sql_and_values(
		DbBackend::Sqlite,
		"INSERT OR IGNORE INTO sync_log_state (id, last_seq, pruned_seq, last_clock)
		SELECT 1, COALESCE((SELECT MAX(seq) FROM shared_changes), 0), 0, (
			SELECT MAX(hlc) FROM (
				SELECT hlc FROM shared_changes UNION ALL SELECT hlc FROM pruned_record_clocks
			) WHERE substr(hlc, 35) = ?
		)",
		[device_id.to_string().into()],
	))
	.await?;
	conn.execute_raw(Statement::from_sql_and_values(
		DbBackend::Sqlite,
		"INSERT OR IGNORE INTO sync_log_epochs (first_seq, epoch) VALUES (0, ?)",
		[Uuid::new_v4().to_string().into()],
	))
	.await?;

	// Each catch-up used to ask for what is newer than the greatest clock of any peer, so
	// these values can hide changes that never came. Without them, the next catch-up with
	// each peer fetches everything once.
	run(conn, "DELETE FROM peer_received_watermarks").await?;
	// An acknowledgement did not say either that nothing before it was missing. These
	// peers hold the log until they ask again.
	conn.execute_raw(Statement::from_sql_and_values(
		DbBackend::Sqlite,
		"INSERT OR IGNORE INTO peer_log_receipts (peer_device_id, seq, up_to_hlc, updated_at)
		SELECT peer_device_id, 0, last_acked_hlc, acked_at FROM peer_acks
		WHERE peer_device_id != ?",
		[device_id.to_string().into()],
	))
	.await?;
	Ok(())
}

/// Starts a new epoch at each open.
///
/// A library folder can come back from a backup and then log other changes under the
/// numbers it gave before. The epoch tells the two apart.
async fn start_epoch<C: ConnectionTrait>(conn: &C) -> Result<(), DbErr> {
	// A run that logged nothing gave no position away, so nobody misses its epoch.
	run(
		conn,
		"DELETE FROM sync_log_epochs WHERE first_seq > (SELECT last_seq FROM sync_log_state)",
	)
	.await?;
	conn.execute_raw(Statement::from_sql_and_values(
		DbBackend::Sqlite,
		"INSERT INTO sync_log_epochs (first_seq, epoch)
		SELECT last_seq + 1, ? FROM sync_log_state",
		[Uuid::new_v4().to_string().into()],
	))
	.await?;
	conn.execute_raw(Statement::from_sql_and_values(
		DbBackend::Sqlite,
		"DELETE FROM sync_log_epochs WHERE first_seq > 0 AND first_seq < (
			SELECT first_seq FROM sync_log_epochs ORDER BY first_seq DESC LIMIT 1 OFFSET ?
		)",
		[KEPT_EPOCHS.into()],
	))
	.await?;
	Ok(())
}
