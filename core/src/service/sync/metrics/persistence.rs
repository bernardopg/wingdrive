//! Persistence layer for sync metrics

use crate::service::sync::metrics::snapshot::SyncMetricsSnapshot;
use anyhow::Result;

use sea_orm::{ActiveModelTrait, ColumnTrait, DatabaseConnection, EntityTrait, QueryFilter, Set};
use serde_json;
use std::sync::Arc;
use uuid::Uuid;

/// Store a metrics snapshot in the database
pub async fn store_metrics_snapshot(
	db: &Arc<DatabaseConnection>,
	library_id: Uuid,
	snapshot: SyncMetricsSnapshot,
) -> Result<()> {
	// For now, we'll store the snapshot as JSON in a simple table
	// In the future, this could be optimized to store individual metrics
	let snapshot_json = serde_json::to_value(&snapshot)?;

	// TODO: Create a proper database table for metrics snapshots
	// For now, we'll just log that we would store it
	tracing::debug!(
		library_id = %library_id,
		timestamp = %snapshot.timestamp,
		"Would store metrics snapshot to database"
	);

	Ok(())
}

/// Retrieve metrics snapshots from the database
pub async fn get_metrics_snapshots(
	db: &Arc<DatabaseConnection>,
	library_id: Uuid,
	since: Option<crate::timestamp::Timestamp>,
	limit: Option<u32>,
) -> Result<Vec<SyncMetricsSnapshot>> {
	// TODO: Implement database retrieval
	// For now, return empty vector
	tracing::debug!(
		library_id = %library_id,
		since = ?since,
		limit = ?limit,
		"Would retrieve metrics snapshots from database"
	);

	Ok(vec![])
}

/// Clean up old metrics snapshots
pub async fn cleanup_old_metrics(
	db: &Arc<DatabaseConnection>,
	library_id: Uuid,
	older_than: crate::timestamp::Timestamp,
) -> Result<usize> {
	// TODO: Implement cleanup
	// For now, return 0
	tracing::debug!(
		library_id = %library_id,
		older_than = %older_than,
		"Would cleanup old metrics from database"
	);

	Ok(0)
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::service::sync::metrics::types::SyncMetrics;
	use sea_orm::Database;

	#[tokio::test]
	async fn persistence_stubs_accept_snapshots_and_return_nothing() {
		let db = Arc::new(Database::connect("sqlite::memory:").await.unwrap());
		let library_id = Uuid::new_v4();
		let snapshot = SyncMetricsSnapshot::from_metrics(&Arc::new(SyncMetrics::default())).await;

		store_metrics_snapshot(&db, library_id, snapshot)
			.await
			.unwrap();
		let stored = get_metrics_snapshots(
			&db,
			library_id,
			Some(crate::timestamp::Timestamp::now()),
			Some(10),
		)
		.await
		.unwrap();
		assert!(stored.is_empty());
		assert_eq!(
			cleanup_old_metrics(&db, library_id, crate::timestamp::Timestamp::now())
				.await
				.unwrap(),
			0
		);
	}
}
