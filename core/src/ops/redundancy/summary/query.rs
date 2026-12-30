//! Redundancy summary query implementation

use super::{
	input::RedundancySummaryInput,
	output::{LibraryRedundancyTotals, RedundancySummaryOutput, VolumeRedundancySummary},
};
use crate::{
	context::CoreContext,
	infra::query::{LibraryQuery, QueryError, QueryResult},
	ops::redundancy::copies::{CopyIndex, CopyVolume, RedundancyStatus},
};
use sea_orm::{ConnectionTrait, DbBackend, FromQueryResult, Statement};
use serde::{Deserialize, Serialize};
use specta::Type;
use std::{collections::HashMap, sync::Arc};

/// Redundancy summary query
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct RedundancySummaryQuery {
	pub input: RedundancySummaryInput,
}

/// Files and bytes of one status, on one volume or in the whole scope (`volume_id` is NULL).
#[derive(FromQueryResult)]
struct StatusRow {
	volume_id: Option<i32>,
	/// Code of the status; NULL for files whose volume is not tracked.
	status: Option<i32>,
	files: i64,
	bytes: i64,
}

/// Files and bytes for each status, in the order of [`RedundancyStatus::ALL`].
#[derive(Clone, Copy, Default)]
struct Breakdown([(i64, i64); RedundancyStatus::ALL.len()]);

impl Breakdown {
	fn add(&mut self, row: &StatusRow) {
		if let Some(slot) = row
			.status
			.and_then(|code| self.0.get_mut(usize::try_from(code).ok()?))
		{
			slot.0 += row.files;
			slot.1 += row.bytes;
		}
	}

	fn files(&self, status: RedundancyStatus) -> u32 {
		u32::try_from(self.0[status as usize].0).unwrap_or(u32::MAX)
	}

	fn bytes(&self, status: RedundancyStatus) -> i64 {
		self.0[status as usize].1
	}

	fn total_files(&self) -> u32 {
		u32::try_from(self.0.iter().map(|slot| slot.0).sum::<i64>()).unwrap_or(u32::MAX)
	}

	fn total_bytes(&self) -> i64 {
		self.0.iter().map(|slot| slot.1).sum()
	}
}

/// One statement for every number, so that a file indexed meanwhile cannot make them disagree.
///
/// Sizes come from the entries and not from `content_identities.total_size`, which keeps the size
/// of whichever copy was hashed first.
fn summary_sql(copies: &CopyIndex, scope: &str, is_library: bool) -> String {
	let without_volume = if is_library {
		format!(
			"UNION ALL SELECT NULL, NULL, COUNT(*), COALESCE(SUM(size), 0) FROM entries \
			 WHERE kind = 0 AND (volume_id IS NULL OR volume_id NOT IN ({}))",
			copies.volume_ids_sql()
		)
	} else {
		String::new()
	};
	// The unary plus keeps the planner on idx_entries_content_volume, as in CopyIndex.
	format!(
		"WITH content AS MATERIALIZED ( \
		   SELECT e.content_id AS content_id, {status} AS status {copies} \
		 ), \
		 placed AS MATERIALIZED ( \
		   SELECT here.content_id, here.volume_id, content.status, here.files, here.bytes FROM ( \
		     SELECT content_id, volume_id, COUNT(*) AS files, MAX(size) AS bytes FROM entries \
		     WHERE content_id IS NOT NULL AND volume_id IS NOT NULL \
		       AND +volume_id IN ({scope}) AND +kind = 0 GROUP BY content_id, volume_id \
		   ) here JOIN content ON content.content_id = here.content_id \
		 ), \
		 unhashed AS MATERIALIZED ( \
		   SELECT volume_id, COUNT(*) AS files, SUM(size) AS bytes FROM entries \
		   WHERE kind = 0 AND content_id IS NULL AND +volume_id IN ({scope}) GROUP BY volume_id \
		 ) \
		 SELECT volume_id, status, SUM(files) AS files, SUM(bytes) AS bytes FROM placed \
		   GROUP BY volume_id, status \
		 UNION ALL SELECT volume_id, {unhashed}, files, bytes FROM unhashed \
		 UNION ALL SELECT NULL, status, SUM(files), SUM(bytes) FROM ( \
		   SELECT status, SUM(files) AS files, MAX(bytes) AS bytes FROM placed GROUP BY content_id \
		 ) GROUP BY status \
		 UNION ALL SELECT NULL, {unhashed}, COALESCE(SUM(files), 0), COALESCE(SUM(bytes), 0) \
		   FROM unhashed \
		 {without_volume}",
		status = copies.status_sql(),
		copies = copies.copies_from_sql(),
		unhashed = RedundancyStatus::Unhashed as usize,
	)
}

/// Read the summary of a library from its database.
pub async fn summarize(
	db: &impl ConnectionTrait,
	input: &RedundancySummaryInput,
) -> QueryResult<RedundancySummaryOutput> {
	let copies = CopyIndex::load(db).await?;
	// An empty list means every volume, as a missing one does.
	let scope = input.volume_uuids.as_ref().filter(|ids| !ids.is_empty());
	let in_scope: Vec<&CopyVolume> = copies
		.volumes
		.iter()
		.filter(|volume| scope.is_none_or(|ids| ids.contains(&volume.model.uuid)))
		.collect();
	let scope_ids = in_scope
		.iter()
		.map(|volume| volume.model.id.to_string())
		.collect::<Vec<_>>()
		.join(",");

	let rows = StatusRow::find_by_statement(Statement::from_string(
		DbBackend::Sqlite,
		summary_sql(&copies, &scope_ids, scope.is_none()),
	))
	.all(db)
	.await?;

	let mut by_volume: HashMap<i32, Breakdown> = HashMap::new();
	let mut library = Breakdown::default();
	let mut files_without_volume = 0;
	for row in &rows {
		match (row.volume_id, row.status) {
			(Some(volume), _) => by_volume.entry(volume).or_default().add(row),
			(None, Some(_)) => library.add(row),
			(None, None) => files_without_volume = u32::try_from(row.files).unwrap_or(u32::MAX),
		}
	}

	use RedundancyStatus::{AtRisk, OfflineCopy, Redundant, Unhashed, UnknownDisk};
	let volumes = in_scope
		.into_iter()
		.filter(|volume| scope.is_some() || by_volume.contains_key(&volume.model.id))
		.map(|volume| {
			let numbers = by_volume.get(&volume.model.id).copied().unwrap_or_default();
			VolumeRedundancySummary {
				volume_uuid: volume.model.uuid,
				display_name: volume.model.display_name.clone(),
				is_online: volume.is_reachable,
				last_seen_at: volume.model.last_seen_at,
				physical_disk: copies.disk_name(volume),
				total_bytes: numbers.total_bytes(),
				at_risk_bytes: numbers.bytes(AtRisk),
				at_risk_file_count: numbers.files(AtRisk),
				redundant_bytes: numbers.bytes(Redundant),
				redundant_file_count: numbers.files(Redundant),
				offline_copy_bytes: numbers.bytes(OfflineCopy),
				offline_copy_file_count: numbers.files(OfflineCopy),
				unknown_disk_bytes: numbers.bytes(UnknownDisk),
				unknown_disk_file_count: numbers.files(UnknownDisk),
				unhashed_bytes: numbers.bytes(Unhashed),
				unhashed_file_count: numbers.files(Unhashed),
				total_file_count: numbers.total_files(),
			}
		})
		.collect();

	let every_byte = library.total_bytes();
	Ok(RedundancySummaryOutput {
		volumes,
		library_totals: LibraryRedundancyTotals {
			total_unique_content_bytes: every_byte - library.bytes(Unhashed),
			total_at_risk_bytes: library.bytes(AtRisk),
			total_redundant_bytes: library.bytes(Redundant),
			total_offline_copy_bytes: library.bytes(OfflineCopy),
			total_unknown_disk_bytes: library.bytes(UnknownDisk),
			total_unhashed_bytes: library.bytes(Unhashed),
			at_risk_file_count: library.files(AtRisk),
			redundant_file_count: library.files(Redundant),
			offline_copy_file_count: library.files(OfflineCopy),
			unknown_disk_file_count: library.files(UnknownDisk),
			unhashed_file_count: library.files(Unhashed),
			total_file_count: library.total_files(),
			files_without_volume,
			replication_score: if every_byte > 0 {
				library.bytes(Redundant) as f64 / every_byte as f64
			} else {
				0.0
			},
		},
	})
}

impl LibraryQuery for RedundancySummaryQuery {
	type Input = RedundancySummaryInput;
	type Output = RedundancySummaryOutput;

	fn from_input(input: Self::Input) -> QueryResult<Self> {
		Ok(Self { input })
	}

	async fn execute(
		self,
		context: Arc<CoreContext>,
		session: crate::infra::api::SessionContext,
	) -> QueryResult<Self::Output> {
		let library_id = session
			.current_library_id
			.ok_or_else(|| QueryError::Internal("No library in session".to_string()))?;

		let library = context
			.libraries()
			.await
			.get_library(library_id)
			.await
			.ok_or_else(|| QueryError::Internal("Library not found".to_string()))?;

		summarize(library.db().conn(), &self.input).await
	}
}

crate::register_library_query!(RedundancySummaryQuery, "redundancy.summary");

#[cfg(test)]
mod tests {
	use super::*;
	use crate::{
		infra::db::Database,
		ops::search::{
			input::{
				FileSearchInput, PaginationOptions, SearchFilters, SortDirection, SortField,
				SortOptions,
			},
			query::FileSearchQuery,
		},
	};
	use std::time::{Duration, Instant};
	use uuid::Uuid;

	/// A library with `entries` rows: 5% folders, 5% files without a hash, and hashed files of
	/// which half have no copy. The others are pairs of files with the same content, on volumes
	/// that give each status.
	///
	/// Volumes 1 and 2 share a disk, 3 has its own, 4 is disconnected and 5 is unknown.
	async fn library(entries: i64) -> (tempfile::TempDir, Database) {
		let dir = tempfile::tempdir().unwrap();
		let db = Database::create(&dir.path().join("library.db"))
			.await
			.unwrap();
		db.migrate().await.unwrap();
		const AT: &str = "'2026-12-26T00:00:00Z'";
		db.conn()
			.execute_unprepared(&format!(
				"INSERT INTO devices (id, uuid, name, slug, os, network_addresses, is_online, \
				   last_seen_at, capabilities, sync_enabled, created_at, updated_at) \
				 VALUES (1, x'00000000000000000000000000000001', 'studio', 'studio', 'linux', '[]', \
				   1, {AT}, '{{}}', 1, {AT}, {AT}); \
				 INSERT INTO volumes (id, uuid, device_id, fingerprint, tracked_at, last_seen_at, \
				   is_online, physical_disk) \
				 SELECT column1, randomblob(16), x'00000000000000000000000000000001', \
				   'volume-' || column1, {AT}, {AT}, column2, column3 \
				 FROM (VALUES (1, 1, 'v2:sa'), (2, 1, 'v2:sa'), (3, 1, 'v2:sb'), (4, 0, 'v2:sc'), (5, 1, NULL)); \
				 WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < {entries}) \
				 INSERT INTO content_identities (id, uuid, content_hash, kind_id, total_size, \
				   entry_count, first_seen_at, last_verified_at) \
				 SELECT i, randomblob(16), hex(randomblob(32)), 0, 1000 + i, 1, {AT}, {AT} FROM n; \
				 WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < {entries}) \
				 INSERT INTO entries (id, uuid, name, kind, extension, size, aggregate_size, \
				   child_count, file_count, created_at, modified_at, indexed_at, inode, volume_id, \
				   content_id) \
				 SELECT i, randomblob(16), 'holiday photo ' || i, i % 20 = 0, 'jpg', \
				   1000 + i - (i % 4 = 3), 0, 0, 0, {AT}, {AT}, {AT}, i, \
				   CASE WHEN i % 4 = 3 THEN 2 + i / 4 % 4 WHEN i % 4 = 2 THEN 1 \
				     ELSE 1 + i / 4 % 5 END, \
				   CASE WHEN i % 20 IN (0, 1) THEN NULL ELSE i - (i % 4 = 3) END \
				 FROM n;",
			))
			.await
			.unwrap();
		crate::device::set_current_device_id(Uuid::from_u128(1));
		(dir, db)
	}

	async fn plan(db: &Database, sql: &str) -> Vec<String> {
		db.conn()
			.query_all_raw(Statement::from_string(
				DbBackend::Sqlite,
				format!("EXPLAIN QUERY PLAN {sql}"),
			))
			.await
			.unwrap()
			.iter()
			.map(|row| row.try_get("", "detail").unwrap())
			.collect()
	}

	fn drill_down(filters: SearchFilters, offset: u32) -> FileSearchQuery {
		let mut input = FileSearchInput::fast(String::new());
		input.filters = filters;
		input.sort = SortOptions {
			field: SortField::Size,
			direction: SortDirection::Desc,
		};
		input.pagination = PaginationOptions { limit: 100, offset };
		FileSearchQuery::new(input)
	}

	/// The summary and each list of files read the copies in the order of the index that the
	/// library already has. A plan that sorts them first takes twice the time.
	#[tokio::test]
	async fn copies_are_read_from_the_existing_index() {
		let (_dir, db) = library(400).await;
		let copies = CopyIndex::load(db.conn()).await.unwrap();
		for sql in [
			summary_sql(&copies, &copies.volume_ids_sql(), true),
			format!(
				"SELECT id FROM entries WHERE {}",
				copies.status_condition_sql(&RedundancyStatus::ALL)
			),
			format!(
				"SELECT id FROM entries WHERE {}",
				copies.copies_condition_sql(Some(2), None)
			),
		] {
			let plan = plan(&db, &sql).await;
			assert!(
				plan.iter()
					.any(|step| step.contains("e USING INDEX idx_entries_content_volume")),
				"{plan:#?}"
			);
		}
	}

	/// The job that makes copies asks about one content at a time. It has to get the answer that
	/// the lists and the summary give.
	#[tokio::test]
	async fn the_status_of_some_contents_is_the_one_in_the_lists() {
		let (_dir, db) = library(400).await;
		let copies = CopyIndex::load(db.conn()).await.unwrap();
		let contents = async |condition: String| -> Vec<i32> {
			let sql = format!(
				"SELECT DISTINCT content_id FROM entries WHERE content_id IS NOT NULL \
				 AND {condition} ORDER BY content_id"
			);
			let rows = db
				.conn()
				.query_all_raw(Statement::from_string(DbBackend::Sqlite, sql));
			let rows = rows.await.unwrap();
			rows.iter()
				.map(|row| row.try_get("", "content_id").unwrap())
				.collect()
		};
		let all = contents("1".into()).await;
		let statuses = copies.statuses(db.conn(), &all).await.unwrap();
		assert_eq!(statuses.len(), all.len());
		for status in RedundancyStatus::ALL {
			let mut asked: Vec<i32> = statuses
				.iter()
				.filter(|(_, found)| **found == status)
				.map(|(content, _)| *content)
				.collect();
			asked.sort_unstable();
			let listed = contents(copies.status_condition_sql(&[status])).await;
			assert_eq!(asked, listed, "{status:?}");
			assert_eq!(asked.is_empty(), status == RedundancyStatus::Unhashed);
		}
		let unknown = copies.statuses(db.conn(), &[9_999]).await.unwrap();
		assert!(unknown.is_empty(), "nobody has this content");
	}

	/// The measurement in `docs/core/redundancy.mdx`.
	///
	/// ```bash
	/// cargo test -p wing-core --lib redundancy::summary -- --ignored --nocapture
	/// ```
	#[tokio::test]
	#[ignore = "measures 100,000 entries"]
	async fn measure_100_000_entries() {
		const RUNS: usize = 20;
		let (_dir, db) = library(100_000).await;
		let copies = CopyIndex::load(db.conn()).await.unwrap();
		let report = |name: &str, mut times: Vec<Duration>| {
			times.sort_unstable();
			let ms = |time: Duration| time.as_secs_f64() * 1e3;
			println!(
				"{name}: min {:.0} ms, median {:.0} ms, max {:.0} ms",
				ms(times[0]),
				ms(times[RUNS / 2]),
				ms(times[RUNS - 1]),
			);
		};

		let sql = summary_sql(&copies, &copies.volume_ids_sql(), true);
		println!("summary plan:\n  {}", plan(&db, &sql).await.join("\n  "));
		let mut times = Vec::new();
		let mut summary = None;
		for _ in 0..RUNS {
			let start = Instant::now();
			let result = summarize(db.conn(), &RedundancySummaryInput { volume_uuids: None })
				.await
				.unwrap();
			times.push(start.elapsed());
			summary = Some(result);
		}
		report("summary", times);
		let totals = summary.unwrap().library_totals;
		println!("{totals:?}");
		assert_eq!(totals.total_file_count, 95_000);

		let sql = format!(
			"SELECT * FROM entries WHERE {} ORDER BY size DESC, id DESC LIMIT 100",
			copies.status_condition_sql(&[RedundancyStatus::AtRisk])
		);
		println!("list plan:\n  {}", plan(&db, &sql).await.join("\n  "));
		let system = Some(vec![copies.volumes[0].model.uuid]);
		for (status, volumes, offset, files) in [
			(RedundancyStatus::AtRisk, None, 0, totals.at_risk_file_count),
			(
				RedundancyStatus::AtRisk,
				None,
				50_000,
				totals.at_risk_file_count,
			),
			(
				RedundancyStatus::Redundant,
				None,
				0,
				totals.redundant_file_count,
			),
			(
				RedundancyStatus::Unhashed,
				None,
				0,
				totals.unhashed_file_count,
			),
			(RedundancyStatus::Redundant, system, 0, 6_250),
		] {
			let name = format!(
				"{status:?}, offset {offset}{}",
				if volumes.is_some() {
					", one volume"
				} else {
					""
				}
			);
			let query = drill_down(
				SearchFilters {
					redundancy: Some(vec![status]),
					volumes,
					..Default::default()
				},
				offset,
			);
			let mut times = Vec::new();
			for _ in 0..RUNS {
				let start = Instant::now();
				let page = query
					.execute_fast_search(db.conn(), &HashMap::new())
					.await
					.unwrap();
				times.push(start.elapsed());
				assert_eq!(page.results.len(), 100, "{name}");
				assert_eq!(page.total, u64::from(files), "{name}");
			}
			report(&format!("{name} ({files} files)"), times);
		}
	}
}
