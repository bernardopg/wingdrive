//! # Writing many records
//!
//! `wing_archive::writer` stores what an import brings without a transaction for each record. A
//! transaction ends with a flush of the disk, several of them with a rollback journal, and for a
//! large source those flushes took most of the time.
//!
//! Records wait for each other in a batch, which is committed when it is large or old enough.
//! Until then nobody else sees them, and a process that dies loses them. That is safe because the
//! cursor travels through the same batches in the order the adapter printed it: a stored cursor
//! never covers a record that was lost, so the next sync sends the lost ones again.
//!
//! The writer turns on SQLite's write-ahead log, so that searches read the source while it is
//! written. The log needs memory shared by all programs that have the database open, which a
//! network folder cannot give to two computers. There the source keeps the rollback journal.
//!
//! ## Example
//! ```rust,no_run
//! # async fn store(db: &wing_archive::db::SourceDb) -> wing_archive::Result<()> {
//! let mut writer = db.writer().await?;
//! for number in 0..10_000 {
//!     let fields = serde_json::json!({ "title": format!("Note {number}") });
//!     writer.upsert("note", &number.to_string(), &fields).await?;
//! }
//! writer.set_cursor("default", "10000").await?;
//! writer.finish().await
//! # }
//! ```

use std::time::Duration;

use sqlx::{Sqlite, SqliteConnection, SqlitePool, Transaction};
use tokio::time::Instant;

use crate::db::{ScreeningRecord, SourceDb};
use crate::error::{Error, Result};

/// Records after which a batch is committed.
const MAX_RECORDS: usize = 500;
/// Characters of the records after which a batch is committed, because it stays in memory.
const MAX_CHARS: usize = 8 * 1024 * 1024;
/// How long a record may wait for others. A slow service prints one record at a time, and each
/// should be readable soon after.
const MAX_AGE: Duration = Duration::from_millis(500);
/// Pages of 4 KiB in the write-ahead log after which the writer waits for readers to let go of
/// it, so that it starts over: 64 MiB. A reader that never does, such as a backup of the library,
/// lets the log grow; the writer waits again only each time it doubled.
const MAX_LOG_PAGES: i64 = 16 * 1024;

/// A verdict of the safety screening for one record.
pub struct Screened<'a> {
	pub id: &'a str,
	pub score: u8,
	pub verdict: &'a str,
	pub version: &'a str,
}

/// How many changes a writer stored.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Stored {
	pub upserted: u64,
	pub deleted: u64,
	pub linked: u64,
	pub unlinked: u64,
}

struct Batch {
	tx: Transaction<'static, Sqlite>,
	started: Instant,
	records: usize,
	chars: usize,
	changes: Stored,
}

/// Stores records of one source in batches, see the module docs.
///
/// Dropping a writer discards the batch it had not committed.
pub struct SourceWriter<'a> {
	db: &'a SourceDb,
	/// One connection, so that its settings hold for every batch.
	pool: SqlitePool,
	batch: Option<Batch>,
	stored: Stored,
	write_ahead: bool,
	/// Pages after which the log has to start over, see [`MAX_LOG_PAGES`].
	log_limit: i64,
}

impl<'a> SourceWriter<'a> {
	pub(crate) async fn open(db: &'a SourceDb) -> Result<Self> {
		let shared = db
			.pool()
			.connect_options()
			.get_filename()
			.parent()
			.is_some_and(crate::network_folder::is_network_folder);
		Self::with_journal(db, !shared).await
	}

	async fn with_journal(db: &'a SourceDb, write_ahead: bool) -> Result<Self> {
		// The options of the source's pool carry the password of a protected library.
		let pool = db
			.pool()
			.options()
			.clone()
			.min_connections(0)
			.max_connections(1)
			.idle_timeout(None)
			.max_lifetime(None)
			.test_before_acquire(false)
			.connect_with(db.pool().connect_options().as_ref().clone())
			.await?;
		db.opened_writer(pool.clone());
		let write_ahead = set_journal(&pool, write_ahead).await?;
		// With the log, a power cut may lose the last batches but not damage the database, and
		// their cursor is lost with them. The rollback journal needs the default for that.
		// It also has to keep a batch in memory: writing part of it to the database early locks
		// readers out until the batch ends.
		let settings = if write_ahead {
			"PRAGMA synchronous = NORMAL; PRAGMA wal_autocheckpoint = 0"
		} else {
			"PRAGMA cache_spill = OFF"
		};
		sqlx::raw_sql(settings).execute(&pool).await?;
		Ok(Self {
			db,
			pool,
			batch: None,
			stored: Stored::default(),
			write_ahead,
			log_limit: MAX_LOG_PAGES,
		})
	}

	/// The changes committed so far.
	pub fn stored(&self) -> Stored {
		self.stored
	}

	/// When [`Self::commit`] should run although no more records came.
	pub fn due(&self) -> Option<Instant> {
		self.batch.as_ref().map(|batch| batch.started + MAX_AGE)
	}

	async fn batch(&mut self) -> Result<&mut Batch> {
		if self.batch.is_none() {
			self.batch = Some(Batch {
				// A transaction that starts by reading cannot always turn into a writing one.
				tx: self.pool.begin_with("BEGIN IMMEDIATE").await?,
				started: Instant::now(),
				records: 0,
				chars: 0,
				changes: Stored::default(),
			});
		}
		self.batch
			.as_mut()
			.ok_or_else(|| Error::Other("no batch to write to".to_string()))
	}

	async fn connection(&mut self) -> Result<&mut SqliteConnection> {
		Ok(&mut *self.batch().await?.tx)
	}

	/// Counts what was written and commits a batch that is large or old enough.
	async fn wrote(
		&mut self,
		records: usize,
		chars: usize,
		change: impl FnOnce(&mut Stored),
	) -> Result<()> {
		let batch = self.batch().await?;
		batch.records += records;
		batch.chars += chars;
		change(&mut batch.changes);
		let full = batch.records >= MAX_RECORDS || batch.chars >= MAX_CHARS;
		if full || batch.started.elapsed() >= MAX_AGE {
			self.commit().await?;
		}
		Ok(())
	}

	/// Insert or update a record, see [`SourceDb::upsert`].
	pub async fn upsert(
		&mut self,
		model: &str,
		external_id: &str,
		fields: &serde_json::Value,
	) -> Result<()> {
		let db = self.db;
		let conn = self.connection().await?;
		db.write_record(conn, model, external_id, fields).await?;
		self.wrote(1, text_length(fields), |stored| stored.upserted += 1)
			.await
	}

	/// Delete a record, see [`SourceDb::delete`].
	pub async fn delete(&mut self, model: &str, external_id: &str) -> Result<()> {
		let db = self.db;
		let conn = self.connection().await?;
		db.delete_record(conn, model, external_id).await?;
		self.wrote(1, 0, |stored| stored.deleted += 1).await
	}

	/// Add a many_to_many link from the record `from` to the record `to`, each a model and an
	/// external ID.
	pub async fn link(&mut self, from: (&str, &str), to: (&str, &str)) -> Result<()> {
		let db = self.db;
		db.write_link(self.connection().await?, true, from, to)
			.await?;
		self.wrote(1, 0, |stored| stored.linked += 1).await
	}

	/// Remove the link that [`Self::link`] adds.
	pub async fn unlink(&mut self, from: (&str, &str), to: (&str, &str)) -> Result<()> {
		let db = self.db;
		db.write_link(self.connection().await?, false, from, to)
			.await?;
		self.wrote(1, 0, |stored| stored.unlinked += 1).await
	}

	/// Set a sync cursor. It becomes visible together with the records written before it.
	pub async fn set_cursor(&mut self, key: &str, value: &str) -> Result<()> {
		let db = self.db;
		db.write_cursor(self.connection().await?, key, value)
			.await?;
		self.wrote(1, value.len(), |_| {}).await
	}

	/// Records that wait for screening, without those marked in the current batch, see
	/// [`SourceDb::records_needing_screening`].
	pub async fn unscreened(&mut self, model: &str, limit: usize) -> Result<Vec<ScreeningRecord>> {
		let db = self.db;
		db.unscreened(self.connection().await?, model, limit).await
	}

	/// Store what the screening decided about records of `model`.
	pub async fn mark_screened(&mut self, model: &str, screened: &[Screened<'_>]) -> Result<()> {
		let db = self.db;
		let conn = self.connection().await?;
		for record in screened {
			let Screened {
				id,
				score,
				verdict,
				version,
			} = *record;
			db.write_verdict(conn, model, id, score, verdict, version)
				.await?;
		}
		self.wrote(screened.len(), 0, |_| {}).await
	}

	/// Marks waiting records of `model` as safe without reading them, one batch at most, and
	/// returns how many.
	pub async fn mark_unread_as_safe(&mut self, model: &str, version: &str) -> Result<u64> {
		let db = self.db;
		let conn = self.connection().await?;
		let marked = db
			.write_unread_as_safe(conn, model, version, MAX_RECORDS)
			.await?;
		self.wrote(marked as usize, 0, |_| {}).await?;
		Ok(marked)
	}

	/// Commit the current batch, so that others see its records.
	pub async fn commit(&mut self) -> Result<()> {
		let Some(batch) = self.batch.take() else {
			return Ok(());
		};
		batch.tx.commit().await?;
		self.stored.upserted += batch.changes.upserted;
		self.stored.deleted += batch.changes.deleted;
		self.stored.linked += batch.changes.linked;
		self.stored.unlinked += batch.changes.unlinked;
		if self.write_ahead {
			self.shorten_log().await?;
		}
		Ok(())
	}

	/// Moves what readers no longer need from the log into the database, so that the log starts
	/// over instead of growing for the whole import.
	async fn shorten_log(&mut self) -> Result<()> {
		let (_, pages) = self.checkpoint("PASSIVE").await?;
		if pages > self.log_limit {
			let (busy, _) = self.checkpoint("TRUNCATE").await?;
			self.log_limit = if busy { pages * 2 } else { MAX_LOG_PAGES };
		}
		Ok(())
	}

	/// Returns whether a reader or another writer was in the way, and the pages in the log.
	///
	/// `PASSIVE` waits for nobody and stops at the first page a reader still needs. `TRUNCATE`
	/// waits for readers as long as a locked database does, and empties the file.
	async fn checkpoint(&self, mode: &'static str) -> Result<(bool, i64)> {
		let (busy, pages, _): (i64, i64, i64) = sqlx::query_as(sqlx::AssertSqlSafe(format!(
			"PRAGMA wal_checkpoint({mode})"
		)))
		.fetch_one(&self.pool)
		.await?;
		Ok((busy != 0, pages))
	}

	/// Commit what is left and close. The log is emptied first, so that the database file alone
	/// holds the whole source for whoever copies it.
	pub async fn finish(mut self) -> Result<()> {
		self.commit().await?;
		if self.write_ahead {
			match self.checkpoint("TRUNCATE").await {
				Ok((false, _)) => {}
				// SQLite does it when the last connection closes.
				Ok((true, _)) => tracing::debug!("a reader kept the write-ahead log of a source"),
				Err(e) => {
					tracing::warn!(error = %e, "the write-ahead log of a source was not emptied")
				}
			}
		}
		self.pool.close().await;
		Ok(())
	}
}

/// Turns the write-ahead log on or off, and returns whether it is on.
///
/// Changing the journal needs the database for a moment without readers, and SQLite does not wait
/// for that. A source that stays busy keeps the journal it has: the import is slower, not wrong.
pub(crate) async fn set_journal(pool: &SqlitePool, write_ahead: bool) -> Result<bool> {
	let wanted = if write_ahead { "wal" } else { "delete" };
	let give_up = Instant::now() + Duration::from_secs(5);
	loop {
		let set: std::result::Result<(String,), sqlx::Error> = sqlx::query_as(sqlx::AssertSqlSafe(
			format!("PRAGMA journal_mode = {wanted}"),
		))
		.fetch_one(pool)
		.await;
		match set {
			Ok((mode,)) => return Ok(mode == "wal"),
			Err(e) if !is_busy(&e) => return Err(e.into()),
			Err(e) if Instant::now() >= give_up => {
				tracing::warn!(error = %e, wanted, "the journal of a source was not changed");
				let (mode,): (String,) = sqlx::query_as("PRAGMA journal_mode")
					.fetch_one(pool)
					.await?;
				return Ok(mode == "wal");
			}
			Err(_) => tokio::time::sleep(Duration::from_millis(20)).await,
		}
	}
}

fn is_busy(error: &sqlx::Error) -> bool {
	// SQLITE_BUSY and SQLITE_LOCKED, in the low byte of their extended codes.
	error
		.as_database_error()
		.and_then(|e| e.code())
		.and_then(|code| code.parse::<i32>().ok())
		.is_some_and(|code| matches!(code & 0xff, 5 | 6))
}

fn text_length(fields: &serde_json::Value) -> usize {
	fields.as_object().map_or(0, |fields| {
		fields
			.values()
			.filter_map(serde_json::Value::as_str)
			.map(str::len)
			.sum()
	})
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::source::SourceManager;
	use serde_json::json;

	async fn source(dir: &tempfile::TempDir) -> SourceDb {
		let schema = crate::schema::parser::parse(
			r#"
[data_type]
id = "note"
name = "Note"
[models.note]
fields.title = "string"
fields.body = "text"
[search]
primary_model = "note"
title = "title"
preview = "body"
search_fields = ["title", "body"]
"#,
		)
		.unwrap();
		let sources = SourceManager::new(dir.path().to_path_buf());
		sources.create("notes", &schema).await.unwrap();
		sources.open("notes").await.unwrap()
	}

	async fn write(writer: &mut SourceWriter<'_>, notes: std::ops::Range<usize>) {
		for note in notes {
			let fields = json!({ "title": format!("Note {note}"), "body": "word ".repeat(400) });
			writer
				.upsert("note", &note.to_string(), &fields)
				.await
				.unwrap();
		}
	}

	async fn journal(db: &SourceDb) -> String {
		// An open connection notices the new journal the next time it reads.
		let mut conn = db.pool().acquire().await.unwrap();
		let _: (i64,) = sqlx::query_as("SELECT COUNT(*) FROM notes")
			.fetch_one(&mut *conn)
			.await
			.unwrap();
		let (mode,): (String,) = sqlx::query_as("PRAGMA journal_mode")
			.fetch_one(&mut *conn)
			.await
			.unwrap();
		mode
	}

	fn log_size(dir: &tempfile::TempDir) -> u64 {
		std::fs::metadata(dir.path().join("notes").join("data.db-wal")).map_or(0, |log| log.len())
	}

	/// Others see a batch when it is committed and nothing of one that was dropped.
	#[tokio::test]
	async fn a_batch_is_stored_whole_or_not_at_all() {
		let dir = tempfile::tempdir().unwrap();
		let db = source(&dir).await;
		let mut writer = db.writer().await.unwrap();
		write(&mut writer, 0..3).await;
		assert!(writer.due().is_some());
		assert_eq!(writer.stored(), Stored::default());
		writer.commit().await.unwrap();
		assert_eq!(db.item_count().await.unwrap(), 3);
		assert_eq!(writer.stored().upserted, 3);
		assert!(writer.due().is_none());

		write(&mut writer, 3..5).await;
		writer.set_cursor("default", "5").await.unwrap();
		drop(writer);
		assert_eq!(db.item_count().await.unwrap(), 3);
		assert_eq!(db.get_cursor("default").await.unwrap(), None);
		// The transaction it left behind keeps nobody from writing.
		let mut writer = db.writer().await.unwrap();
		write(&mut writer, 3..5).await;
		writer.finish().await.unwrap();
		assert_eq!(db.item_count().await.unwrap(), 5);
	}

	/// The database file alone holds the source after an import, and the log stays short during
	/// one although somebody reads all the time.
	#[tokio::test]
	async fn the_log_starts_over_while_others_read() {
		let dir = tempfile::tempdir().unwrap();
		let db = source(&dir).await;
		let mut writer = db.writer().await.unwrap();
		assert_eq!(journal(&db).await, "wal");
		let mut largest = 0;
		for step in 0..20 {
			let read = db.pool().begin().await.unwrap();
			write(&mut writer, step * 100..(step + 1) * 100).await;
			writer.commit().await.unwrap();
			read.rollback().await.unwrap();
			largest = largest.max(log_size(&dir));
		}
		let whole = std::fs::metadata(dir.path().join("notes").join("data.db")).unwrap();
		assert!(
			largest < whole.len() / 2,
			"the log took {largest} bytes of {}",
			whole.len()
		);
		writer.finish().await.unwrap();
		assert_eq!(log_size(&dir), 0);

		let copied = tempfile::tempdir().unwrap();
		std::fs::create_dir(copied.path().join("notes")).unwrap();
		let from = dir.path().join("notes").join("data.db");
		std::fs::copy(from, copied.path().join("notes").join("data.db")).unwrap();
		let copy = SourceManager::new(copied.path().to_path_buf());
		let copy = copy.open("notes").await.unwrap();
		assert_eq!(copy.item_count().await.unwrap(), 2000);
	}

	/// A library backup reads each database with `VACUUM INTO`. In the middle of an import it
	/// gets the committed batches and a cursor that covers no more than those.
	#[tokio::test]
	async fn a_backup_during_an_import_is_consistent() {
		let dir = tempfile::tempdir().unwrap();
		let db = source(&dir).await;
		let mut writer = db.writer().await.unwrap();
		write(&mut writer, 0..40).await;
		writer.set_cursor("default", "40").await.unwrap();
		writer.commit().await.unwrap();
		write(&mut writer, 40..60).await;
		writer.set_cursor("default", "60").await.unwrap();

		let copied = tempfile::tempdir().unwrap();
		std::fs::create_dir(copied.path().join("notes")).unwrap();
		let target = copied.path().join("notes").join("data.db");
		sqlx::query("VACUUM INTO ?")
			.bind(target.to_str().unwrap())
			.execute(db.pool())
			.await
			.unwrap();
		writer.finish().await.unwrap();
		let copy = SourceManager::new(copied.path().to_path_buf());
		let copy = copy.open("notes").await.unwrap();
		assert_eq!(copy.item_count().await.unwrap(), 40);
		assert_eq!(
			copy.get_cursor("default").await.unwrap().as_deref(),
			Some("40")
		);
		// The copy takes the next import like the original.
		let mut writer = copy.writer().await.unwrap();
		write(&mut writer, 40..60).await;
		writer.finish().await.unwrap();
		assert_eq!(copy.item_count().await.unwrap(), 60);
	}

	/// A reader that never ends, such as a long backup, does not stop the import: the writer
	/// waits for it once and then lets the log grow.
	#[tokio::test]
	async fn a_reader_that_never_ends_delays_the_import_once() {
		let dir = tempfile::tempdir().unwrap();
		let db = source(&dir).await;
		let mut writer = db.writer().await.unwrap();
		write(&mut writer, 0..100).await;
		writer.commit().await.unwrap();

		let mut read = db.pool().begin().await.unwrap();
		let count = "SELECT COUNT(*) FROM notes";
		let (seen,): (i64,) = sqlx::query_as(count).fetch_one(&mut *read).await.unwrap();
		writer.log_limit = 1;
		sqlx::raw_sql("PRAGMA busy_timeout = 50")
			.execute(&writer.pool)
			.await
			.unwrap();
		write(&mut writer, 100..200).await;
		writer.commit().await.unwrap();
		let waits_again_at = writer.log_limit;
		assert!(waits_again_at > 100, "{waits_again_at} pages");
		assert_eq!(db.item_count().await.unwrap(), 200);
		// It still reads what was there when it began.
		let (still,): (i64,) = sqlx::query_as(count).fetch_one(&mut *read).await.unwrap();
		assert_eq!((seen, still), (100, 100));

		read.rollback().await.unwrap();
		write(&mut writer, 200..1000).await;
		writer.commit().await.unwrap();
		assert_eq!(writer.log_limit, MAX_LOG_PAGES, "the log started over");
		writer.finish().await.unwrap();
	}

	/// The journal of a source on a network folder, also one that a library brought there with
	/// the log turned on.
	#[tokio::test]
	async fn a_source_on_a_network_folder_keeps_the_rollback_journal() {
		let dir = tempfile::tempdir().unwrap();
		let db = source(&dir).await;
		db.writer().await.unwrap().finish().await.unwrap();
		assert_eq!(journal(&db).await, "wal");
		// The log cannot be turned off while another connection is open.
		let options = db.pool().connect_options();
		db.pool().close().await;
		let pool = SqlitePool::connect_with(options.as_ref().clone())
			.await
			.unwrap();
		let db = SourceDb::new(pool, db.schema().clone());

		let mut writer = SourceWriter::with_journal(&db, false).await.unwrap();
		assert_eq!(journal(&db).await, "delete");
		write(&mut writer, 0..1200).await;
		// Two full batches are committed, and a reader is not locked out by the third.
		assert_eq!(db.item_count().await.unwrap(), 1000);
		writer.finish().await.unwrap();
		assert_eq!(db.item_count().await.unwrap(), 1200);
		assert_eq!(log_size(&dir), 0);
	}
}
