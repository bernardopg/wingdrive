//! A person says that another disk took the place of the one a location was indexed from (VOL-012).

use std::os::unix::fs::MetadataExt;

use serde_json::{json, Value};
use wing_core::infra::daemon::rpc::RpcServer;

use super::*;

async fn rpc(harness: &IndexingHarness, method: &str, payload: Value) -> Result<Value> {
	let library = Some(harness.library.id());
	tokio::time::timeout(
		LIMIT,
		RpcServer::execute_json_operation(method, library, payload, &harness.core),
	)
	.await?
	.map_err(anyhow::Error::msg)
}

async fn find(harness: &IndexingHarness, location: Uuid) -> Result<Value> {
	let payload = json!({ "location_id": location });
	let found = rpc(harness, "query:locations.replaced_disk", payload).await?;
	Ok(found["replaced"].clone())
}

/// Files that are the same, and what differs, over all parts of the comparison.
async fn compare(harness: &IndexingHarness, found: &Value) -> Result<(u64, Vec<(String, String)>)> {
	let ids = ids(found);
	let (mut same, mut looked_at, mut differences) = (0, 0, Vec::new());
	let mut after = Value::Null;
	loop {
		let payload = json!({ "locations": ids, "new_disk": found["new_disk"], "after": after });
		let part = rpc(harness, "query:locations.compare_disk", payload).await?;
		same += part["same_files"].as_u64().unwrap();
		looked_at += part["entries"].as_u64().unwrap();
		for difference in part["differences"].as_array().unwrap() {
			let path = Path::new(difference["path"].as_str().unwrap());
			let name = path.file_name().unwrap().to_str().unwrap().to_string();
			differences.push((name, difference["kind"].as_str().unwrap().to_string()));
		}
		after = part["next"].clone();
		if after.is_null() {
			break;
		}
	}
	assert_eq!(looked_at, found["entry_count"].as_u64().unwrap());
	differences.sort();
	Ok((same, differences))
}

fn ids(found: &Value) -> Vec<Value> {
	let locations = found["locations"].as_array().unwrap();
	locations.iter().map(|one| one["id"].clone()).collect()
}

async fn accept(harness: &IndexingHarness, found: &Value) -> Result<Value> {
	let payload = json!({ "locations": ids(found), "new_disk": found["new_disk"] });
	let accepted = rpc(harness, "action:locations.accept_disk.input", payload).await?;
	eventually("the scans to end", || async {
		Ok(!has_active_job(&harness.library).await?)
	})
	.await?;
	Ok(accepted)
}

async fn entry_named(db: &DatabaseConnection, name: &str) -> Result<entry::Model> {
	entry::Entity::find()
		.filter(entry::Column::Name.eq(name))
		.one(db)
		.await?
		.with_context(|| format!("{name} is not indexed"))
}

/// What a person made of an entry: tags, and collections it is in.
async fn made_of(db: &DatabaseConnection, name: &str) -> Result<(i64, i64)> {
	let row = db
		.query_one_raw(Statement::from_sql_and_values(
			DbBackend::Sqlite,
			"SELECT
			  (SELECT COUNT(*) FROM user_metadata_tag t JOIN user_metadata m
			   ON m.id = t.user_metadata_id WHERE m.entry_uuid = e.uuid),
			  (SELECT COUNT(*) FROM collection_entry c WHERE c.entry_id = e.id)
			 FROM entries e WHERE e.name = ?",
			[name.into()],
		))
		.await?
		.with_context(|| format!("{name} is not indexed"))?;
	Ok((row.try_get_by_index(0)?, row.try_get_by_index(1)?))
}

/// Copies the files with their dates, as `cp -a` and rsync do.
fn copy(from: &Path, to: &Path) -> Result<()> {
	for name in ["top.txt", "album"] {
		let made = Command::new("cp")
			.arg("-a")
			.args([from.join(name), to.join(name)])
			.status()?;
		ensure!(made.success(), "cp failed");
	}
	Ok(())
}

/// Tags, collections and settings stay with the files that the new disk has, for a library of this
/// version and for one of 3.20.0. Before the confirmation nothing changes, and after it only what
/// the comparison named.
#[tokio::test]
async fn a_confirmed_disk_gets_the_locations_with_everything_a_person_made() -> Result<()> {
	if !can_mount() {
		return Ok(());
	}
	for is_old_library in [false, true] {
		let first = Disk::new()?;
		let root = first.mount_point.clone();
		write(&root, &FILES)?;
		let copies = tempfile::tempdir()?;
		copy(&root, copies.path())?;
		let harness = harness(&format!("replaced_disk_{is_old_library}")).await?;
		let outer = index(&harness, &root).await?.uuid;
		let inner = harness
			.add_and_index_location(root.join("album"), "Album", IndexMode::Shallow)
			.await?
			.uuid;
		let db = harness.library.db().conn();
		db.execute_unprepared(
			"INSERT INTO collection (id, uuid, name, created_at, updated_at)
			 VALUES (1, randomblob(16), 'Best', '2026-12-29', '2026-12-29');
			 INSERT INTO collection_entry (collection_id, entry_id, added_at, uuid, version, updated_at)
			 SELECT 1, id, '2026-12-29', randomblob(16), 1, '2026-12-29' FROM entries
			 WHERE name IN ('top', 'one', 'two');
			 UPDATE locations SET logical_class = 'cold', job_policies = '{\"indexing\":null}';",
		)
		.await?;
		let one = entry_named(db, "one").await?;
		let two = entry_named(db, "two").await?;
		tag_all(&harness, vec![one.id, two.id]).await?;
		let settings = find_location(db, outer).await?.context("no location")?;
		let old = volume_of(db, outer).await?;

		first.unmount()?;
		if is_old_library {
			age(db, &old).await?;
		}
		let second = Disk::sized(tempfile::tempdir()?, root.clone(), 32)?;
		copy(copies.path(), &root)?;
		// The copy missed a file, and the folder has its old date all the same.
		let album = root.join("album");
		let date = std::fs::metadata(&album)?.modified()?;
		std::fs::remove_file(album.join("two.txt"))?;
		std::fs::write(album.join("deep/three.txt"), "cut")?;
		// Another file has the inode that the missing one had on the first disk.
		let taken = (0..64).find_map(|number| {
			let path = album.join(format!("fresh{number}.txt"));
			std::fs::write(&path, "fresh").ok()?;
			let inode = std::fs::metadata(&path).ok()?.ino();
			(Some(inode as i64) == two.inode).then(|| format!("fresh{number}"))
		});
		let taken = taken.context("no file got the inode of the missing one")?;
		std::fs::File::open(&album)?.set_modified(date)?;
		harness.core.volumes.refresh_volumes().await?;
		let before = entries(db).await?;
		assert!(reindex(&harness.library, outer, &root).await.is_err());

		let found = find(&harness, inner).await?;
		assert_eq!(found["mount_point"], json!(root));
		assert_eq!(ids(&found), [json!(outer), json!(inner)]);
		assert_eq!(found["old"]["name"], json!(old.display_name));
		let (old_size, new_size) = (
			&found["old"]["total_capacity"],
			&found["new"]["total_capacity"],
		);
		assert!(new_size.as_u64() > old_size.as_u64(), "{found}");
		let differs = |name: &str, kind: &str| (name.to_string(), kind.to_string());
		assert_eq!(
			compare(&harness, &found).await?,
			(
				2,
				vec![
					differs("three.txt", "other_size"),
					differs("two.txt", "missing")
				]
			)
		);
		assert_kept(db, outer, &before).await?;
		assert_eq!(volume_of(db, outer).await?.uuid, old.uuid);
		assert_eq!(made_of(db, "two").await?, (1, 1));

		let accepted = accept(&harness, &found).await?;
		assert_eq!(accepted["locations"], json!([outer, inner]));
		assert_eq!(accepted["jobs"].as_array().unwrap().len(), 2);
		let new = volume_of(db, outer).await?;
		assert_eq!(json!(new.fingerprint), found["new_disk"]);
		assert_eq!(volume_of(db, inner).await?.uuid, new.uuid);
		assert_ne!(new.uuid, old.uuid);
		assert_eq!(entry_named(db, "one").await?.uuid, one.uuid);
		assert_eq!(made_of(db, "one").await?, (1, 1));
		assert_eq!(made_of(db, "top").await?, (0, 1));
		assert_eq!(entry_named(db, "three").await?.size, 3);
		assert!(
			!has_entry(db, "two").await?,
			"the new disk does not have it"
		);
		assert_eq!(made_of(db, &taken).await?, (0, 0), "tags of another file");
		let now = find_location(db, outer).await?.context("no location")?;
		assert_eq!(
			(now.name, now.logical_class, now.job_policies),
			(settings.name, settings.logical_class, settings.job_policies)
		);
		let elsewhere = "SELECT COUNT(*) FROM entries WHERE volume_id <>
			(SELECT volume_id FROM locations LIMIT 1) OR inode IS NULL";
		assert_eq!(count(db, elsewhere).await?, 0);

		// The index knows the files of the new disk, so a renamed one is still the same.
		watched(&harness, &root, true).await?;
		std::fs::rename(album.join("one.txt"), album.join("renamed.txt"))?;
		eventually("the new name to be indexed", || has_entry(db, "renamed")).await?;
		assert_eq!(entry_named(db, "renamed").await?.uuid, one.uuid);
		assert_eq!(made_of(db, "renamed").await?, (1, 1));

		// A second confirmation has nothing to do, and the first disk is another one now.
		let after = entries(db).await?;
		assert!(find(&harness, outer).await?.is_null());
		let error = accept(&harness, &found).await.unwrap_err().to_string();
		assert!(error.contains("No other disk took the place"), "{error}");
		second.unmount()?;
		first.mount()?;
		harness.core.volumes.refresh_volumes().await?;
		let error = reindex(&harness.library, outer, &root).await.unwrap_err();
		assert!(error.to_string().contains("another disk"), "{error}");
		assert_eq!(entries(db).await?, after);
		assert_eq!(volume_of(db, outer).await?.uuid, new.uuid);
		harness.shutdown().await?;
	}
	Ok(())
}

/// `/home` was a folder of the system disk and gets a disk of its own. The system disk is still
/// there, and keeps its other locations.
#[tokio::test]
async fn a_folder_that_moved_to_a_disk_of_its_own_takes_its_location_along() -> Result<()> {
	if !can_mount() {
		return Ok(());
	}
	let dir = tempfile::tempdir()?;
	let home = dir.path().canonicalize()?.join("home");
	write(&home.join("ana"), &FILES)?;
	let stays = home.with_file_name("stays");
	write(&stays, &["other.txt"])?;
	let copies = tempfile::tempdir()?;
	copy(&home.join("ana"), copies.path())?;
	let harness = harness("home_moves_out").await?;
	let ana = index(&harness, &home.join("ana")).await?.uuid;
	let other = harness
		.add_and_index_location(&stays, "Stays", IndexMode::Shallow)
		.await?
		.uuid;
	let db = harness.library.db().conn();
	let before = entries(db).await?;
	let system = volume_of(db, ana).await?;
	assert_eq!(volume_of(db, other).await?.uuid, system.uuid);

	let disk = Disk::at(tempfile::tempdir()?, home.clone())?;
	std::fs::create_dir(home.join("ana"))?;
	copy(copies.path(), &home.join("ana"))?;
	let found = find(&harness, ana).await?;
	assert_eq!(ids(&found), [json!(ana)]);
	assert_eq!(found["mount_point"], json!(home));
	assert_eq!(compare(&harness, &found).await?, (4, vec![]));
	accept(&harness, &found).await?;
	assert_kept(db, ana, &before).await?;
	assert_ne!(volume_of(db, ana).await?.uuid, system.uuid);
	assert_eq!(volume_of(db, other).await?.uuid, system.uuid);

	// From now on the files are on that disk, and the folder below it is not the location.
	disk.unmount()?;
	let error = reindex(&harness.library, ana, &home.join("ana")).await;
	let error = error.unwrap_err().to_string();
	assert!(error.contains("not mounted"), "{error}");
	assert!(find(&harness, ana).await?.is_null());
	assert_kept(db, ana, &before).await?;
	harness.shutdown().await
}

/// A confirmation is about the disk that was compared. It moves nothing to a third one, and
/// nothing that lies on its own disk.
#[tokio::test]
async fn a_confirmation_counts_for_one_disk_and_the_locations_on_it() -> Result<()> {
	if !can_mount() {
		return Ok(());
	}
	let first = Disk::new()?;
	let root = first.mount_point.clone();
	write(&root, &FILES)?;
	let harness = harness("confirmed_disk").await?;
	let id = index(&harness, &root).await?.uuid;
	let db = harness.library.db().conn();
	let healthy = json!({ "locations": [id], "new_disk": volume_of(db, id).await?.fingerprint });
	assert!(find(&harness, id).await?.is_null());
	for method in [
		"query:locations.compare_disk",
		"action:locations.accept_disk.input",
	] {
		let error = rpc(&harness, method, healthy.clone()).await.unwrap_err();
		assert!(error.to_string().contains("No other disk"), "{error}");
	}

	first.unmount()?;
	assert!(find(&harness, id).await?.is_null(), "no disk is there");
	let second = Disk::sized(tempfile::tempdir()?, root.clone(), 24)?;
	write(&root, &FILES)?;
	// More files than one part of the comparison looks at.
	db.execute_unprepared(
		"WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 5000)
		 INSERT INTO entries (id, uuid, name, kind, size, aggregate_size, child_count, file_count,
		  created_at, modified_at, parent_id, volume_id)
		 SELECT 100000 + i, randomblob(16), 'lost' || i, 0, 1, 1, 0, 0, '2026-12-29', '2026-12-29',
		  album.id, album.volume_id FROM n, entries album WHERE album.name = 'album';
		 INSERT INTO entry_closure (ancestor_id, descendant_id, depth)
		 SELECT c.ancestor_id, lost.id, c.depth + 1 FROM entries lost
		 JOIN entry_closure c ON c.descendant_id = lost.parent_id WHERE lost.id > 100000;
		 INSERT INTO entry_closure (ancestor_id, descendant_id, depth)
		 SELECT id, id, 0 FROM entries WHERE id > 100000;",
	)
	.await?;
	let before = entries(db).await?;
	let found = find(&harness, id).await?;
	let (same, differences) = compare(&harness, &found).await?;
	assert_eq!((same, differences.len()), (4, 5000));
	assert!(differences.iter().all(|(_, kind)| kind == "missing"));

	second.unmount()?;
	let third = Disk::sized(tempfile::tempdir()?, root.clone(), 32)?;
	write(&root, &FILES)?;
	let error = accept(&harness, &found).await.unwrap_err().to_string();
	assert!(error.contains("not the one that was compared"), "{error}");
	assert_kept(db, id, &before).await?;
	let record = "SELECT COUNT(*) FROM entries WHERE inode IS NULL AND id < 100000";
	assert_eq!(count(db, record).await?, 0);
	assert_ne!(
		json!(volume_of(db, id).await?.fingerprint),
		found["new_disk"]
	);
	harness.shutdown().await?;
	drop(third);
	Ok(())
}

/// A disk mounted inside the location is away while the outer one is replaced. Nobody said
/// anything about its files, so they stay in the index and are not in the comparison.
#[tokio::test]
async fn a_disk_inside_the_replaced_one_keeps_its_entries_while_it_is_away() -> Result<()> {
	if !can_mount() {
		return Ok(());
	}
	let outer = Disk::new()?;
	let root = outer.mount_point.clone();
	write(&root, &FILES)?;
	std::fs::create_dir(root.join("usb"))?;
	let inner = Disk::at(tempfile::tempdir()?, root.join("usb"))?;
	write(&inner.mount_point, &["film.txt"])?;
	let harness = harness("replaced_outer_disk").await?;
	let id = index(&harness, &root).await?.uuid;
	let db = harness.library.db().conn();
	let before = entries(db).await?;
	assert!(has_entry(db, "film").await?);

	inner.unmount()?;
	outer.unmount()?;
	let second = Disk::sized(tempfile::tempdir()?, root.clone(), 24)?;
	write(&root, &FILES)?;
	std::fs::create_dir(root.join("usb"))?;
	let found = find(&harness, id).await?;
	assert_eq!(compare(&harness, &found).await?, (4, vec![]));
	accept(&harness, &found).await?;
	assert_kept(db, id, &before).await?;
	reindex(&harness.library, id, &root).await?;
	assert_kept(db, id, &before).await?;

	inner.mount()?;
	std::fs::remove_file(inner.mount_point.join("film.txt"))?;
	reindex(&harness.library, id, &root).await?;
	assert!(!has_entry(db, "film").await?, "now its disk said so");
	harness.shutdown().await?;
	inner.unmount()?;
	drop(second);
	Ok(())
}

/// The other device reads the new volume, the location and every entry with the usual sync.
#[tokio::test]
async fn a_paired_device_learns_about_the_new_disk() -> Result<()> {
	if !can_mount() {
		return Ok(());
	}
	let first = Disk::new()?;
	let root = first.mount_point.clone();
	write(&root, &FILES)?;
	let harness = TwoDeviceHarnessBuilder::new("replaced_disk_peer")
		.await?
		.build()
		.await?;
	harness.core_alice.volumes.refresh_volumes().await?;
	let id = harness
		.add_and_index_location_alice(arg(&root), "disk")
		.await?;
	harness.wait_for_sync(LIMIT).await?;
	let alice = harness.library_alice.db().conn();
	let bob = harness.library_bob.db().conn();
	assert_eq!(entries(bob).await?, entries(alice).await?);
	let old = volume_of(alice, id).await?;

	first.unmount()?;
	let second = Disk::sized(tempfile::tempdir()?, root.clone(), 24)?;
	write(&root, &FILES)?;
	std::fs::remove_file(root.join("album/two.txt"))?;
	let library = Some(harness.library_alice.id());
	let ask = |method: &'static str, payload: Value| {
		RpcServer::execute_json_operation(method, library, payload, &harness.core_alice)
	};
	let payload = json!({ "location_id": id });
	let found = ask("query:locations.replaced_disk", payload)
		.await
		.map_err(anyhow::Error::msg)?["replaced"]
		.clone();
	let payload = json!({ "locations": ids(&found), "new_disk": found["new_disk"] });
	ask("action:locations.accept_disk.input", payload)
		.await
		.map_err(anyhow::Error::msg)?;
	eventually("the scan to end", || async {
		Ok(!has_active_job(&harness.library_alice).await?)
	})
	.await?;
	let new = volume_of(alice, id).await?;
	assert_ne!(new.uuid, old.uuid);
	eventually("the other device to hear about it", || async {
		let on_new = bob
			.query_one_raw(Statement::from_sql_and_values(
				DbBackend::Sqlite,
				"SELECT COUNT(*) FROM entries e JOIN volumes v ON v.id = e.volume_id
				 WHERE v.uuid = ? AND e.name IN ('one', 'top', 'three', 'album')",
				[new.uuid.into()],
			))
			.await?
			.context("no count")?;
		Ok(volume_of(bob, id).await?.uuid == new.uuid
			&& on_new.try_get_by_index::<i64>(0)? == 4
			&& !has_entry(bob, "two").await?)
	})
	.await?;
	assert_eq!(entries(bob).await?, entries(alice).await?);
	drop(second);
	Ok(())
}

/// The locations are on the new disk before the first scan is asked for. One that cannot start does
/// not undo that, and the answer says whose it was.
#[tokio::test]
async fn a_scan_that_does_not_start_is_no_failure_of_the_change() -> Result<()> {
	if !can_mount() {
		return Ok(());
	}
	let first = Disk::new()?;
	let root = first.mount_point.clone();
	write(&root, &FILES)?;
	let harness = harness("scan_does_not_start").await?;
	let outer = index(&harness, &root).await?.uuid;
	let inner = harness
		.add_and_index_location(root.join("album"), "Album", IndexMode::Shallow)
		.await?
		.uuid;
	let db = harness.library.db().conn();
	first.unmount()?;
	let second = Disk::sized(tempfile::tempdir()?, root.clone(), 24)?;
	write(&root, &FILES)?;
	let found = find(&harness, outer).await?;

	// The scan of the outer location starts, and the job database refuses the next one.
	let path = harness.library.path().join("jobs.db");
	let jobs = sea_orm::Database::connect(format!("sqlite://{}?mode=rw", path.display())).await?;
	let scans = count(&jobs, "SELECT COUNT(*) FROM jobs WHERE name = 'indexer'").await?;
	jobs.execute_unprepared(&format!(
		"CREATE TRIGGER one_scan BEFORE INSERT ON jobs
		 WHEN NEW.name = 'indexer' AND (SELECT COUNT(*) FROM jobs WHERE name = 'indexer') > {scans}
		 BEGIN SELECT RAISE(ABORT, 'no room for another job'); END"
	))
	.await?;
	let accepted = accept(&harness, &found).await?;
	assert_eq!(accepted["locations"], json!([outer, inner]));
	assert_eq!(accepted["jobs"].as_array().unwrap().len(), 1);
	assert_eq!(accepted["unscanned"], json!([inner]));
	for id in [outer, inner] {
		let volume = volume_of(db, id).await?;
		assert_eq!(json!(volume.fingerprint), found["new_disk"]);
	}

	// The rescan that the answer asks for works.
	jobs.execute_unprepared("DROP TRIGGER one_scan").await?;
	jobs.close().await?;
	reindex(&harness.library, inner, &root.join("album")).await?;
	harness.shutdown().await?;
	drop(second);
	Ok(())
}
