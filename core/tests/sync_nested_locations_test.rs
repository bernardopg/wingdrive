//! INDEX-008: nested locations on a peer.
//!
//! The owner joins the tree of an inner location to the one of an outer location
//! by changing the parent of one entry. A peer has to end with the same single
//! tree, whatever arrives first, and has to keep the inner tree when the outer
//! location goes away.
//!
//! ```bash
//! cargo test -p wing-core --test sync_nested_locations_test -- --test-threads=1
//! ```

mod helpers;

use anyhow::{ensure, Context, Result};
use helpers::{TwoDeviceHarness, TwoDeviceHarnessBuilder};
use sea_orm::{
	ColumnTrait, ConnectionTrait, DatabaseConnection, DbBackend, EntityTrait, QueryFilter,
	Statement,
};
use std::{collections::BTreeMap, path::Path};
use tokio::time::{Duration, Instant};
use uuid::Uuid;
use wing_core::{
	domain::addressing::WingPath,
	infra::{
		db::entities::location,
		sync::{registry, Syncable},
	},
	library::Library,
	location::LocationManager,
	ops::indexing::{IndexMode, IndexerJob},
	service::sync::state::StateChangeMessage,
};

const LIMIT: Duration = Duration::from_secs(60);

/// What both devices must agree on: each entry by UUID with its parent, its folder
/// path and how many entries the closure places above and below it.
type Tree = BTreeMap<Uuid, (Option<Uuid>, Option<String>, i64, i64)>;

async fn tree(db: &DatabaseConnection) -> Result<Tree> {
	db.query_all_raw(Statement::from_string(
		DbBackend::Sqlite,
		"SELECT e.uuid, p.uuid AS parent, d.path,
			(SELECT COUNT(*) FROM entry_closure c WHERE c.descendant_id = e.id) AS above,
			(SELECT COUNT(*) FROM entry_closure c WHERE c.ancestor_id = e.id) AS below
		 FROM entries e LEFT JOIN entries p ON p.id = e.parent_id
		 LEFT JOIN directory_paths d ON d.entry_id = e.id",
	))
	.await?
	.iter()
	.map(|row| {
		Ok((
			row.try_get("", "uuid")?,
			(
				row.try_get("", "parent")?,
				row.try_get("", "path")?,
				row.try_get("", "above")?,
				row.try_get("", "below")?,
			),
		))
	})
	.collect()
}

/// UUID of the entry each location points at.
async fn roots(db: &DatabaseConnection) -> Result<BTreeMap<Uuid, Option<Uuid>>> {
	use wing_core::infra::db::entities::entry;
	Ok(location::Entity::find()
		.find_also_related(entry::Entity)
		.all(db)
		.await?
		.into_iter()
		.map(|(location, entry)| (location.uuid, entry.and_then(|entry| entry.uuid)))
		.collect())
}

/// Waits until Bob holds exactly Alice's entries and locations.
async fn same_on_both(harness: &TwoDeviceHarness, step: &str) -> Result<Tree> {
	let alice = harness.library_alice.db().conn();
	let bob = harness.library_bob.db().conn();
	let deadline = Instant::now() + LIMIT;
	loop {
		let (ours, theirs) = (tree(alice).await?, tree(bob).await?);
		if ours == theirs && roots(alice).await? == roots(bob).await? {
			return Ok(ours);
		}
		ensure!(
			Instant::now() < deadline,
			"{step}: Bob differs.\nAlice: {ours:#?}\nBob: {theirs:#?}\nRoots: {:?} / {:?}",
			roots(alice).await?,
			roots(bob).await?
		);
		tokio::time::sleep(Duration::from_millis(250)).await;
	}
}

fn fixture() -> Result<tempfile::TempDir> {
	let files = tempfile::tempdir()?;
	std::fs::create_dir_all(files.path().join("work/deep"))?;
	for (path, content) in [
		("a.txt", "outer"),
		("work/b.txt", "inner"),
		("work/deep/c.txt", "deep"),
	] {
		std::fs::write(files.path().join(path), content)?;
	}
	Ok(files)
}

fn duplicated_paths(tree: &Tree) -> Vec<&String> {
	let mut seen = std::collections::BTreeSet::new();
	tree.values()
		.filter_map(|(_, path, _, _)| path.as_ref())
		.filter(|path| !seen.insert(*path))
		.collect()
}

async fn remove(library: &std::sync::Arc<Library>, location: Uuid) -> Result<()> {
	LocationManager::new(library.event_bus().as_ref().clone())
		.remove_location(library, location)
		.await?;
	Ok(())
}

async fn rescan(library: &std::sync::Arc<Library>, location: Uuid, root: &Path) -> Result<()> {
	let job = IndexerJob::from_location(location, WingPath::local(root), IndexMode::Content);
	let handle = library.jobs().dispatch(job).await?;
	tokio::time::timeout(LIMIT, handle.wait()).await??;
	Ok(())
}

async fn reconcile(harness: &TwoDeviceHarness) -> Result<()> {
	harness
		.library_bob
		.sync_service()
		.context("Bob does not sync")?
		.backfill_manager()
		.reconcile_with_peer(harness.device_alice_id)
		.await
}

#[tokio::test]
async fn a_peer_gets_one_tree_and_keeps_the_inner_part() -> Result<()> {
	let harness = TwoDeviceHarnessBuilder::new("nested_locations")
		.await?
		.build()
		.await?;
	let files = fixture()?;
	let root = files.path().to_path_buf();
	let add = async |path: &Path, name: &str| {
		harness
			.add_and_index_location_alice(path.to_str().unwrap(), name)
			.await
	};

	let inner = add(&root.join("work"), "inner").await?;
	let before = same_on_both(&harness, "inner location").await?;
	let outer = add(&root, "outer").await?;
	let joined = same_on_both(&harness, "outer location").await?;
	assert_eq!(joined.len(), 6);
	assert!(duplicated_paths(&joined).is_empty());
	for uuid in before.keys() {
		assert!(joined.contains_key(uuid), "an entry was replaced");
	}

	// The inner folder moves inside the outer one. Alice sends that one folder, and
	// Bob moves the paths below it too.
	std::fs::rename(root.join("work"), root.join("job"))?;
	rescan(&harness.library_alice, outer, &root).await?;
	let moved = same_on_both(&harness, "inner folder moved").await?;
	assert_eq!(
		moved.keys().collect::<Vec<_>>(),
		joined.keys().collect::<Vec<_>>()
	);
	// Compared as text, so each part needs the separator of the platform.
	let deep = root.join("job").join("deep").to_string_lossy().into_owned();
	assert!(moved
		.values()
		.any(|(_, path, _, _)| path.as_ref() == Some(&deep)));

	// Bob applies the removal of the outer location with the same rule.
	remove(&harness.library_alice, outer).await?;
	reconcile(&harness).await?;
	let kept = same_on_both(&harness, "outer location removed").await?;
	assert_eq!(
		kept.keys().collect::<Vec<_>>(),
		before.keys().collect::<Vec<_>>()
	);

	// Joined again and removed from the inside: the outer tree is whole on both.
	let outer = add(&root, "outer").await?;
	same_on_both(&harness, "outer location again").await?;
	remove(&harness.library_alice, inner).await?;
	reconcile(&harness).await?;
	let whole = same_on_both(&harness, "inner location removed").await?;
	assert_eq!(whole.len(), 6);

	remove(&harness.library_alice, outer).await?;
	reconcile(&harness).await?;
	assert!(same_on_both(&harness, "last location removed")
		.await?
		.is_empty());
	Ok(())
}

/// A change that comes live and a catch-up can store two entries of one tree at the same time.
/// Each copies its place in the tree from the folder above it, which must have one all the time.
#[tokio::test]
async fn entries_stored_at_the_same_time_keep_their_place_in_the_tree() -> Result<()> {
	use wing_core::infra::db::entities::entry;

	let harness = TwoDeviceHarnessBuilder::new("nested_locations_same_time")
		.await?
		.build()
		.await?;
	let files = fixture()?;
	harness
		.add_and_index_location_alice(files.path().to_str().unwrap(), "both at once")
		.await?;
	let expected = same_on_both(&harness, "location").await?;

	let alice = harness.library_alice.db().conn();
	let owner = Some(harness.device_alice_id);
	let entries = entry::Model::query_for_sync(owner, None, None, 100, alice).await?;
	let folder = |name: &str| {
		let ends = |(uuid, _, _): &&(Uuid, _, _)| {
			let path = expected[uuid].1.as_deref();
			path.is_some_and(|path| Path::new(path).ends_with(name))
		};
		entries.records.iter().find(ends).context("no such folder")
	};
	let (above, below) = (&folder("work")?.1, &folder("deep")?.1);
	let bob = harness.library_bob.db().conn();
	for round in 0..300 {
		let store = |data: &serde_json::Value| {
			registry::apply_state_change("entry", data.clone(), std::sync::Arc::new(bob.clone()))
		};
		let (above, below) = tokio::join!(store(above), store(below));
		above?;
		below?;
		assert_eq!(tree(bob).await?, expected, "round {round}");
	}
	Ok(())
}

/// Bob was offline while the inner tree joined the outer one and the inner location
/// went away. All he hears about the inner location is its removal, so he drops the
/// tree he still holds under it. The catch-up has to bring every entry of it back.
#[tokio::test]
async fn a_peer_that_missed_the_join_gets_the_inner_tree_again() -> Result<()> {
	let harness = TwoDeviceHarnessBuilder::new("nested_locations_offline")
		.await?
		.build()
		.await?;
	let files = fixture()?;
	let root = files.path().to_path_buf();
	let inner = harness
		.add_and_index_location_alice(root.join("work").to_str().unwrap(), "inner")
		.await?;
	harness
		.add_and_index_location_alice(root.to_str().unwrap(), "outer")
		.await?;
	same_on_both(&harness, "both locations").await?;
	// A full comparison would hide what the incremental catch-up below misses.
	reconcile(&harness).await?;
	let since = wing_core::timestamp::Timestamp::now();

	let bob = harness.library_bob.db().conn();
	let folder = roots(bob).await?[&inner].context("no inner root")?;
	bob.execute_raw(Statement::from_sql_and_values(
		DbBackend::Sqlite,
		"DELETE FROM entry_closure
		 WHERE ancestor_id = (SELECT parent_id FROM entries WHERE uuid = ?1)
		   AND descendant_id IN (SELECT descendant_id FROM entry_closure
			WHERE ancestor_id = (SELECT id FROM entries WHERE uuid = ?1))",
		[folder.into()],
	))
	.await?;
	bob.execute_raw(Statement::from_sql_and_values(
		DbBackend::Sqlite,
		"UPDATE entries SET parent_id = NULL WHERE uuid = ?",
		[folder.into()],
	))
	.await?;

	remove(&harness.library_alice, inner).await?;
	harness
		.library_bob
		.sync_service()
		.context("Bob does not sync")?
		.backfill_manager()
		.catch_up_from_peer(harness.device_alice_id, Some(since))
		.await?;
	let whole = same_on_both(&harness, "inner location removed").await?;
	assert_eq!(whole.len(), 6);
	Ok(())
}

/// The location rows arrive before the entries they point at, and the inner one
/// before the outer one: Bob holds them back and ends with the same tree.
#[tokio::test]
async fn locations_can_arrive_before_their_entries() -> Result<()> {
	use wing_core::infra::db::entities::entry;

	let harness = TwoDeviceHarnessBuilder::new("nested_locations_order")
		.await?
		.build()
		.await?;
	let files = fixture()?;
	let root = files.path().to_path_buf();
	let inner = harness
		.add_and_index_location_alice(root.join("work").to_str().unwrap(), "inner")
		.await?;
	harness
		.add_and_index_location_alice(root.to_str().unwrap(), "outer")
		.await?;
	let expected = same_on_both(&harness, "both locations").await?;

	// Bob forgets everything he learned about them.
	let bob = harness.library_bob.db().conn();
	for table in ["locations", "entry_closure", "directory_paths", "entries"] {
		bob.execute_unprepared(&format!("DELETE FROM {table}"))
			.await?;
	}
	let alice = harness.library_alice.db().conn();
	let owner = Some(harness.device_alice_id);
	let locations = location::Model::query_for_sync(owner, None, None, 100, alice).await?;
	let mut locations = locations.records;
	locations.sort_by_key(|(uuid, _, _)| *uuid != inner);
	let entries = entry::Model::query_for_sync(owner, None, None, 100, alice).await?;
	let mut entries = entries.records;
	// Children first, so that every entry waits for its parent too.
	entries.sort_by_key(|(uuid, _, _)| std::cmp::Reverse(expected[uuid].2));

	let sync = harness
		.library_bob
		.sync_service()
		.context("Bob does not sync")?;
	for (model, records) in [("location", locations), ("entry", entries)] {
		for (record_uuid, data, timestamp) in records {
			sync.peer_sync()
				.apply_state_change(StateChangeMessage {
					model_type: model.into(),
					record_uuid,
					device_id: harness.device_alice_id,
					data,
					timestamp,
				})
				.await?;
		}
	}
	assert_eq!(tree(bob).await?, expected);
	assert_eq!(roots(bob).await?, roots(alice).await?);
	assert_eq!(
		location::Entity::find()
			.filter(location::Column::EntryId.is_null())
			.all(bob)
			.await?
			.len(),
		0
	);
	Ok(())
}
