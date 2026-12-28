//! A disk that comes back under another folder takes its locations along.
//!
//! The path of a location includes the mount point of its disk. A desktop mounts a disk at
//! `/Volumes/NAME 1` while something else has `/Volumes/NAME`, and iOS can give an app another
//! folder with every update. The volume is still the same one, so its locations follow it.

use std::path::{Path, PathBuf};

use sea_orm::{
	ColumnTrait, ConnectionTrait, DatabaseConnection, DbBackend, DbErr, EntityTrait, QueryFilter,
	Statement, TransactionTrait,
};
use uuid::Uuid;

use super::nesting;
use crate::{
	infra::db::entities::{location, volume},
	library::Library,
	ops::indexing::path_resolver::PathResolver,
};

/// Moves the locations on `volume` from the mount point `old` to the one it has now.
pub(crate) async fn follow_volume(library: &Library, volume: &volume::Model, old: &str) {
	let Some(new) = volume.mount_point.as_deref() else {
		return;
	};
	let moved = match move_locations(library.db().conn(), volume.id, old, new).await {
		Ok(moved) => moved,
		Err(error) => {
			tracing::warn!(%error, old, new, "Could not move the locations of a volume");
			return;
		}
	};
	for id in moved {
		tracing::info!(%id, old, new, "A location followed its volume to another folder");
		// Its watch is on the old folder, and nothing told what changed in between.
		crate::service::stale::disk_left(library, id).await;
		super::emit_location_changed(library, id).await;
	}
}

async fn move_locations(
	db: &DatabaseConnection,
	volume_id: i32,
	old: &str,
	new: &str,
) -> Result<Vec<Uuid>, DbErr> {
	// The disk at `/` holds the paths of every other disk too, and never moves. A drive of
	// Windows such as `E:\` holds only its own.
	if old == new || old == "/" {
		return Ok(Vec::new());
	}
	let locations = location::Entity::find()
		.filter(location::Column::VolumeId.eq(volume_id))
		.all(db)
		.await?;
	// Read before the first one moves, because it takes the locations inside it along.
	let mut leaving = Vec::with_capacity(locations.len());
	for location in locations {
		let Some(entry_id) = location.entry_id else {
			continue;
		};
		let from = PathResolver::get_directory_path(db, entry_id).await?;
		if let Some(to) = path_after(&from, old, new) {
			if !is_same_folder(Path::new(&from), &to) {
				leaving.push((location, entry_id, from, to));
			}
		}
	}
	leaving.sort_by(|one, other| one.2.len().cmp(&other.2.len()));

	let mut moved = Vec::new();
	for (location, entry_id, from, to) in leaving {
		let is_there = to.is_dir();
		let to = to.to_string_lossy();
		let went_along = PathResolver::get_directory_path(db, entry_id).await? == to;
		if !went_along {
			if !is_there {
				continue;
			}
			if nesting::folder_entry(db, location.device_id, &to)
				.await?
				.is_some()
			{
				tracing::warn!(id = %location.uuid, %to, "The new folder of a location is already in the library");
				continue;
			}
		}
		let change = db.begin().await?;
		if !went_along {
			PathResolver::move_directory_path(&change, entry_id, &from, &to).await?;
		}
		// These name the old mount point, and the next scan saves them again.
		change
			.execute_raw(Statement::from_sql_and_values(
				DbBackend::Sqlite,
				"UPDATE location_watcher_state SET mounts = NULL WHERE location_id = ?",
				[location.id.into()],
			))
			.await?;
		// Peers keep the paths as well.
		nesting::touch_tree(&change, entry_id).await?;
		change.commit().await?;
		moved.push(location.uuid);
	}
	Ok(moved)
}

/// Where `path` is after its disk moved from the mount point `old` to `new`.
fn path_after(path: &str, old: &str, new: &str) -> Option<PathBuf> {
	let inside = Path::new(path).strip_prefix(old).ok()?;
	// Joining an empty path would add a separator.
	Some(if inside.as_os_str().is_empty() {
		PathBuf::from(new)
	} else {
		Path::new(new).join(inside)
	})
}

/// Whether the location is still where it was, because its disk is mounted in two places.
fn is_same_folder(old: &Path, new: &Path) -> bool {
	#[cfg(unix)]
	{
		use std::os::unix::fs::MetadataExt;
		let id = |path| std::fs::metadata(path).map(|data| (data.dev(), data.ino()));
		matches!((id(old), id(new)), (Ok(old), Ok(new)) if old == new)
	}
	#[cfg(not(unix))]
	{
		let _ = new;
		old.exists()
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::infra::db::Database;

	#[test]
	#[cfg(windows)]
	fn a_disk_with_another_drive_letter_takes_its_paths_along() {
		let after = |path| path_after(path, r"E:\", r"F:\");
		assert_eq!(after(r"E:\photos\2026"), Some(r"F:\photos\2026".into()));
		assert_eq!(after(r"E:\"), Some(r"F:\".into()));
		assert_eq!(after(r"C:\photos"), None);
	}

	#[tokio::test]
	async fn locations_follow_their_disk_and_the_others_stay() {
		let dir = tempfile::tempdir().unwrap();
		let mounts = dir.path().canonicalize().unwrap();
		let at = |path: &str| mounts.join(path).to_string_lossy().into_owned();
		std::fs::create_dir_all(at("Disk 1/photos/2026")).unwrap();
		// The empty folder that an unmounted disk leaves behind.
		std::fs::create_dir_all(at("Disk/photos")).unwrap();

		let database = Database::create(&dir.path().join("library.db"))
			.await
			.unwrap();
		database.migrate().await.unwrap();
		let db = database.conn();
		db.execute_unprepared(
			"INSERT INTO devices (id, uuid, name, slug, os, network_addresses, is_online, last_seen_at,
				capabilities, sync_enabled, created_at, updated_at)
			 VALUES (1, x'00000000000000000000000000000001', 'one', 'one', 'linux', '[]', 1, '2026-12-27',
				'{}', 1, '2026-12-27', '2026-12-27');
			 INSERT INTO volumes (id, uuid, device_id, fingerprint, tracked_at, last_seen_at, is_online)
			 VALUES (7, randomblob(16), x'00000000000000000000000000000001', 'a', '2026-12-27', '2026-12-27', 1),
				(8, randomblob(16), x'00000000000000000000000000000001', 'b', '2026-12-27', '2026-12-27', 1)",
		)
		.await
		.unwrap();
		// 1 holds 2, and both are on the disk. 3 is gone from the disk. 4 is on another one.
		for (id, parent, path) in [
			(1, "NULL", at("Disk/photos")),
			(2, "1", at("Disk/photos/2026")),
			(3, "NULL", at("Disk/lost")),
			(4, "NULL", at("Disk 2/photos")),
		] {
			db.execute_unprepared(&format!(
				"INSERT INTO entries (id, uuid, name, kind, size, aggregate_size, child_count,
					file_count, created_at, modified_at, parent_id)
				 VALUES ({id}, randomblob(16), 'x', 1, 0, 0, 0, 0, '2026-12-27', '2026-12-27', {parent});
				 INSERT INTO entry_closure (ancestor_id, descendant_id, depth) VALUES ({id}, {id}, 0);
				 INSERT INTO directory_paths (entry_id, path) VALUES ({id}, '{path}');"
			))
			.await
			.unwrap();
		}
		db.execute_unprepared(
			"INSERT INTO entry_closure (ancestor_id, descendant_id, depth) VALUES (1, 2, 1)",
		)
		.await
		.unwrap();
		// The one inside comes first, and both have to follow.
		for (entry, volume) in [(2, 7), (1, 7), (3, 7), (4, 8)] {
			db.execute_unprepared(&format!(
				"INSERT INTO locations (uuid, device_id, entry_id, volume_id, index_mode, scan_state,
					total_file_count, total_byte_size, created_at, updated_at)
				 VALUES (randomblob(16), 1, {entry}, {volume}, 'content', 'completed', 0, 0,
					'2026-12-27', '2026-12-27')"
			))
			.await
			.unwrap();
		}

		db.execute_unprepared("UPDATE location_watcher_state SET mounts = 'old'")
			.await
			.unwrap();

		let moved = move_locations(db, 7, &at("Disk"), &at("Disk 1"))
			.await
			.unwrap();
		assert_eq!(moved.len(), 2);
		let kept: Vec<i64> = db
			.query_all_raw(Statement::from_string(
				DbBackend::Sqlite,
				"SELECT location_id FROM location_watcher_state WHERE mounts IS NOT NULL ORDER BY 1",
			))
			.await
			.unwrap()
			.iter()
			.map(|row| row.try_get_by_index(0).unwrap())
			.collect();
		assert_eq!(kept, [3, 4]);
		let mut paths = Vec::new();
		for id in 1..=4 {
			paths.push(PathBuf::from(
				PathResolver::get_directory_path(db, id).await.unwrap(),
			));
		}
		let expected = [
			"Disk 1/photos",
			"Disk 1/photos/2026",
			"Disk/lost",
			"Disk 2/photos",
		];
		assert_eq!(paths, expected.map(|path| mounts.join(path)));

		// Nothing is left to move, and the root of the system never moves.
		assert!(move_locations(db, 7, &at("Disk"), &at("Disk 1"))
			.await
			.unwrap()
			.is_empty());
		assert!(move_locations(db, 7, "/", &at("Disk 1"))
			.await
			.unwrap()
			.is_empty());
	}
}
