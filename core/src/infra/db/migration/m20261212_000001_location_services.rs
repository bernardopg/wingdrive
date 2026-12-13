//! Local watcher sessions must survive a crash without propagating to other devices.

use sea_orm_migration::{prelude::*, sea_orm::TransactionTrait};

#[derive(DeriveMigrationName)]
pub struct Migration;

const UP: &str = "
CREATE TABLE location_watcher_state (
 location_id INTEGER PRIMARY KEY REFERENCES locations(id) ON DELETE CASCADE,
 watcher_enabled INTEGER NOT NULL DEFAULT 1,
 debounce_ms INTEGER NOT NULL DEFAULT 150,
 recovery_enabled INTEGER NOT NULL DEFAULT 1,
 interval_secs INTEGER NOT NULL DEFAULT 3600,
 offline_secs INTEGER NOT NULL DEFAULT 60,
 started INTEGER, stopped INTEGER, watch_started INTEGER, watch_stopped INTEGER, last_event INTEGER,
 watch_interrupted INTEGER NOT NULL DEFAULT 0,
 pending INTEGER NOT NULL DEFAULT 0
);
INSERT INTO location_watcher_state(location_id) SELECT id FROM locations;
CREATE TRIGGER location_services_default AFTER INSERT ON locations BEGIN
 INSERT INTO location_watcher_state(location_id,started) VALUES(NEW.id,unixepoch());
END;
CREATE TABLE stale_detection_runs (
 id INTEGER PRIMARY KEY, location_id INTEGER NOT NULL REFERENCES locations(id) ON DELETE CASCADE,
 trigger_kind TEXT NOT NULL, started INTEGER NOT NULL DEFAULT (unixepoch()), finished INTEGER,
 status TEXT NOT NULL DEFAULT 'running', scanned INTEGER NOT NULL DEFAULT 0, pruned INTEGER NOT NULL DEFAULT 0
);
CREATE TRIGGER claim_recovery AFTER INSERT ON stale_detection_runs BEGIN
 UPDATE location_watcher_state SET pending=0 WHERE location_id=NEW.location_id;
END;
CREATE UNIQUE INDEX active_recovery ON stale_detection_runs(location_id) WHERE finished IS NULL;
CREATE INDEX recovery_history ON stale_detection_runs(location_id, id DESC);";

#[async_trait::async_trait]
impl MigrationTrait for Migration {
	async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
		let tx = manager.get_connection().begin().await?;
		tx.execute_unprepared(UP).await?;
		tx.commit().await
	}
	async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
		manager.get_connection().execute_unprepared("DROP TRIGGER location_services_default; DROP TABLE stale_detection_runs; DROP TABLE location_watcher_state;").await?;
		Ok(())
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use sea_orm::{ConnectionTrait, Database};

	#[tokio::test]
	async fn recovery_backfills_claims_gaps_and_cascades_on_removal() -> Result<(), DbErr> {
		let db = Database::connect("sqlite::memory:").await?;
		db.execute_unprepared("PRAGMA foreign_keys=ON; CREATE TABLE locations(id INTEGER PRIMARY KEY); INSERT INTO locations VALUES(1);").await?;
		let manager = SchemaManager::new(&db);
		Migration.up(&manager).await?;
		db.execute_unprepared(
			"INSERT INTO locations VALUES(2);
			UPDATE location_watcher_state SET pending=1;
			INSERT INTO stale_detection_runs(location_id,trigger_kind) VALUES(1,'manual');",
		)
		.await?;
		let scalar = async |query: &'static str| {
			db.query_one_raw(sea_orm::Statement::from_string(
				sea_orm::DbBackend::Sqlite,
				query,
			))
			.await?
			.unwrap()
			.try_get_by_index::<i64>(0)
		};
		assert_eq!(
			scalar("SELECT SUM(pending) FROM location_watcher_state").await?,
			1
		);
		assert!(db
			.execute_unprepared(
				"INSERT INTO stale_detection_runs(location_id,trigger_kind) VALUES(1,'startup')"
			)
			.await
			.is_err());
		db.execute_unprepared("DELETE FROM locations WHERE id=1")
			.await?;
		assert_eq!(
			scalar("SELECT COUNT(*) FROM stale_detection_runs").await?,
			0
		);
		assert_eq!(
			scalar("SELECT COUNT(*) FROM location_watcher_state").await?,
			1
		);
		Migration.down(&manager).await?;
		Migration.up(&manager).await?;
		assert_eq!(
			scalar("SELECT COUNT(*) FROM location_watcher_state").await?,
			1
		);
		Ok(())
	}
}
