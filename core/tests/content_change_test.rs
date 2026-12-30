//! A file whose bytes changed has no content identity until it is hashed again (INDEX-017).
//!
//! The index kept the identity of the old bytes when the watcher or a shallow scan noticed the
//! change, and nothing hashed the file again. It counted as a copy of its old content from then
//! on: the only copy of the new version was reported as redundant.

mod helpers;

use std::{
	collections::BTreeMap,
	future::Future,
	path::Path,
	time::{Duration, SystemTime},
};

use anyhow::{Context, Result};
use helpers::{IndexingHarness, IndexingHarnessBuilder, LocationHandle};
use sea_orm::{
	sea_query::Expr, ColumnTrait, ConnectionTrait, DatabaseConnection, DbBackend, EntityTrait,
	QueryFilter, Statement,
};
use uuid::Uuid;
use wing_core::{
	domain::content_identity::ContentHashGenerator,
	infra::db::entities::{content_identity, entry, location},
	library::Library,
	location::IndexMode,
	timestamp::Timestamp,
};

/// Limit for a change that has to happen.
const LIMIT: Duration = Duration::from_secs(60);

async fn eventually<F: Future<Output = Result<bool>>>(
	what: &str,
	mut check: impl FnMut() -> F,
) -> Result<()> {
	tokio::time::timeout(LIMIT, async {
		while !check().await? {
			tokio::time::sleep(Duration::from_millis(100)).await;
		}
		anyhow::Ok(())
	})
	.await
	.with_context(|| format!("timed out: {what}"))?
}

/// The content identity of every file, by its name without extension.
async fn contents(
	db: &DatabaseConnection,
) -> Result<BTreeMap<String, Option<content_identity::Model>>> {
	Ok(entry::Entity::find()
		.find_also_related(content_identity::Entity)
		.filter(entry::Column::Kind.eq(0))
		.all(db)
		.await?
		.into_iter()
		.map(|(file, content)| (file.name, content))
		.collect())
}

/// The hash that the index has for a file, next to the one of its bytes.
async fn hashes(db: &DatabaseConnection, path: &Path) -> Result<(Option<String>, Option<String>)> {
	let name = path.file_stem().unwrap().to_str().unwrap();
	let indexed = contents(db).await?.remove(name).flatten();
	let real = ContentHashGenerator::content_hash_unless_empty(path).await?;
	Ok((indexed.map(|content| content.content_hash), real))
}

/// The size and time in the index are those of the file.
async fn is_noticed(db: &DatabaseConnection, path: &Path) -> Result<bool> {
	let metadata = path.metadata()?;
	let file = entry::Entity::find()
		.filter(entry::Column::Name.eq(path.file_stem().unwrap().to_str().unwrap()))
		.one(db)
		.await?;
	Ok(file.is_some_and(|file| {
		file.size == metadata.len() as i64
			&& file.modified_at == Timestamp::from(metadata.modified().unwrap())
	}))
}

/// Every identity counts the files that have it, no more and no less.
async fn assert_counted(db: &DatabaseConnection) -> Result<()> {
	let wrong = db
		.query_all_raw(Statement::from_string(
			DbBackend::Sqlite,
			"SELECT c.content_hash || ' says ' || c.entry_count || ', has ' || COUNT(e.id)
			 FROM content_identities c LEFT JOIN entries e ON e.content_id = c.id
			 GROUP BY c.id HAVING c.entry_count <> COUNT(e.id)",
		))
		.await?;
	let wrong: Vec<String> = wrong
		.iter()
		.map(|row| row.try_get_by_index(0))
		.collect::<Result<_, _>>()?;
	assert!(wrong.is_empty(), "{wrong:?}");
	Ok(())
}

async fn set_mode(library: &Library, mode: &str) -> Result<()> {
	location::Entity::update_many()
		.col_expr(location::Column::IndexMode, Expr::value(mode.to_string()))
		.exec(library.db().conn())
		.await?;
	Ok(())
}

/// Gives a file another time, and nothing else.
fn touch(path: &Path) -> Result<()> {
	let later = SystemTime::now() + Duration::from_secs(5);
	let file = std::fs::File::options().write(true).open(path)?;
	Ok(file.set_modified(later)?)
}

async fn location<'a>(
	harness: &'a IndexingHarness,
	files: &[(&str, &str)],
) -> Result<LocationHandle<'a>> {
	let location = harness.create_test_location("root").await?;
	for (name, content) in files {
		location.write_file(name, content).await?;
	}
	location.index("Root", IndexMode::Content).await
}

/// Waits for the OS watch of the location, which starts after the first scan.
async fn watched(harness: &IndexingHarness, path: &Path) -> Result<()> {
	let watcher = harness.core.context.get_fs_watcher().await;
	let watcher = watcher.context("no watcher")?;
	eventually("the location to be watched", || async {
		Ok(watcher.watched_paths().await.iter().any(|at| at == path))
	})
	.await
}

/// The watcher sees the final paths when several renames arrive in one batch.
#[tokio::test]
async fn swapping_names_keeps_both_entries_and_rehashes_their_contents() -> Result<()> {
	let harness = IndexingHarnessBuilder::new("swapped_names").build().await?;
	let handle = location(&harness, &[("a.txt", "first"), ("b.txt", "second version")]).await?;
	watched(&harness, &handle.path).await?;
	let db = harness.library.db().conn();
	let ids = async || -> Result<BTreeMap<String, Uuid>> {
		let files = entry::Entity::find()
			.filter(entry::Column::Kind.eq(0))
			.all(db)
			.await?;
		files
			.into_iter()
			.map(|file| Ok((file.name, file.uuid.context("missing file UUID")?)))
			.collect()
	};
	let before = ids().await?;
	assert_eq!(before.len(), 2);
	let a = handle.path.join("a.txt");
	let b = handle.path.join("b.txt");
	let tmp = handle.path.join("swap.tmp");
	std::fs::rename(&a, &tmp)?;
	std::fs::rename(&b, &a)?;
	std::fs::rename(&tmp, &b)?;
	eventually("both files to have their new content", || async {
		for path in [&a, &b] {
			let (indexed, actual) = hashes(db, path).await?;
			if indexed.is_none() || indexed != actual {
				return Ok(false);
			}
		}
		Ok(true)
	})
	.await?;
	assert_eq!(ids().await?, before);
	assert_counted(db).await?;
	harness.shutdown().await
}

/// Other bytes of the same size, another size, a file that is saved by putting a new one in its
/// place, and an edit just before a rename.
#[tokio::test]
async fn an_edit_that_the_watcher_sees_is_hashed_again() -> Result<()> {
	let harness = IndexingHarnessBuilder::new("watched_edits").build().await?;
	let handle = location(
		&harness,
		&[
			("same_size.txt", "first version"),
			("twin.txt", "first version"),
			("grown.txt", "short"),
			("emptied.txt", "not empty"),
			("saved.txt", "saved once"),
			("downloaded.txt", "downloaded once"),
			("before.txt", "before its new name"),
		],
	)
	.await?;
	watched(&harness, &handle.path).await?;
	let db = harness.library.db().conn();
	let before = contents(db).await?;
	assert!(before.values().all(Option::is_some), "{before:?}");
	assert_eq!(before["same_size"], before["twin"]);
	let uuid = async |name: &str| -> Result<Option<Uuid>> {
		let file = entry::Entity::find()
			.filter(entry::Column::Name.eq(name))
			.one(db)
			.await?;
		Ok(file.and_then(|file| file.uuid))
	};
	let downloaded = uuid("downloaded").await?;
	let path = |name: &str| handle.path.join(name);

	std::fs::write(path("same_size.txt"), "other version")?;
	std::fs::write(path("grown.txt"), "much longer than before")?;
	std::fs::write(path("emptied.txt"), "")?;
	// As an editor saves: the new file is complete before it takes the name.
	std::fs::write(path("saved.txt~"), "saved twice")?;
	std::fs::rename(path("saved.txt~"), path("saved.txt"))?;
	// As a download ends: the new file was in the index for a while.
	std::fs::write(path("incoming.bin"), "downloaded twice")?;
	eventually("the unfinished file to be indexed", || async {
		is_noticed(db, &path("incoming.bin")).await
	})
	.await?;
	std::fs::rename(path("incoming.bin"), path("downloaded.txt"))?;
	let mut edited = std::fs::File::options()
		.append(true)
		.open(path("before.txt"))?;
	std::io::Write::write_all(&mut edited, b", and edited")?;
	drop(edited);
	std::fs::rename(path("before.txt"), path("after.txt"))?;

	// All of them at once, so that a failure names every file that kept its old identity.
	let names = [
		"same_size.txt",
		"grown.txt",
		"emptied.txt",
		"saved.txt",
		"downloaded.txt",
		"after.txt",
		"twin.txt",
	];
	let stale = async || -> Result<Vec<String>> {
		let mut stale = Vec::new();
		for name in names {
			if !is_noticed(db, &path(name)).await? {
				stale.push(format!("{name}: old size or time"));
			}
			let (indexed, real) = hashes(db, &path(name)).await?;
			if indexed != real {
				stale.push(format!("{name}: old content"));
			}
		}
		Ok(stale)
	};
	let hashed = eventually("every file to be hashed again", || async {
		Ok(stale().await?.is_empty())
	});
	if let Err(error) = hashed.await {
		panic!("{error}: {:?}", stale().await?);
	}
	assert_eq!(uuid("downloaded").await?, downloaded, "the same file");
	assert_eq!(
		contents(db).await?.len(),
		before.len(),
		"no file is left over"
	);
	assert_counted(db).await?;
	let twin = contents(db).await?.remove("twin").flatten();
	let twin = twin.context("no content")?;
	assert_eq!((twin.entry_count, twin.combined_size()), (1, 13));
	harness.shutdown().await
}

/// The bytes are the same, so the hash leads back to the same identity and to all that belongs
/// to it. Other permissions are no other time, and nothing is hashed.
#[tokio::test]
async fn a_touched_file_gets_its_identity_back_with_what_belongs_to_it() -> Result<()> {
	for watcher in [true, false] {
		let mut builder = IndexingHarnessBuilder::new("touched");
		if !watcher {
			builder = builder.disable_watcher();
		}
		let harness = builder.build().await?;
		let handle = location(
			&harness,
			&[("touched.txt", "same bytes"), ("private.txt", "secret")],
		)
		.await?;
		if watcher {
			watched(&harness, &handle.path).await?;
		}
		let db = harness.library.db().conn();
		db.execute_unprepared(
			"INSERT INTO tag (uuid, canonical_name, created_at, updated_at)
			 VALUES (X'01', 'holiday', '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z');
			 INSERT INTO user_metadata (uuid, entry_uuid, favorite, hidden, custom_data, created_at, updated_at)
			 SELECT X'02', uuid, 1, 0, '{}', '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z'
			 FROM entries WHERE name = 'touched';
			 INSERT INTO user_metadata_tag (uuid, user_metadata_id, tag_id, confidence, source,
			  created_at, updated_at, device_uuid, version)
			 SELECT X'03', m.id, t.id, 1.0, 'user', '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z', X'04', 1
			 FROM user_metadata m, tag t WHERE m.uuid = X'02' AND t.uuid = X'01';
			 INSERT INTO sidecar (uuid, content_uuid, kind, variant, format, rel_path, source_entry_id,
			  size, status, version, created_at, updated_at)
			 SELECT X'05', c.uuid, 'thumb', 'grid@1x', 'webp', 'a.webp', e.id, 1, 'ready', 1,
			  '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z'
			 FROM entries e JOIN content_identities c ON c.id = e.content_id WHERE e.name = 'touched';",
		)
		.await?;
		let belongings = async || -> Result<String> {
			let row = db
				.query_one_raw(Statement::from_string(
					DbBackend::Sqlite,
					"SELECT group_concat(e.name || ' ' || m.favorite || ' ' || t.canonical_name || ' '
					  || s.variant || ' ' || s.status, ', ')
					 FROM entries e JOIN content_identities c ON c.id = e.content_id
					 JOIN sidecar s ON s.content_uuid = c.uuid AND s.source_entry_id = e.id
					 JOIN user_metadata m ON m.entry_uuid = e.uuid
					 JOIN user_metadata_tag l ON l.user_metadata_id = m.id JOIN tag t ON t.id = l.tag_id",
				))
				.await?
				.context("no row")?;
			Ok(row
				.try_get_by_index::<Option<String>>(0)?
				.unwrap_or_default())
		};
		let expected = "touched 1 holiday grid@1x ready";
		assert_eq!(belongings().await?, expected);
		let before = contents(db).await?;

		let private = handle.path.join("private.txt");
		let mut permissions = private.metadata()?.permissions();
		permissions.set_readonly(true);
		std::fs::set_permissions(&private, permissions)?;
		let touched = handle.path.join("touched.txt");
		touch(&touched)?;
		// The watcher handles what happened before this file no later than the file itself.
		handle.write_file("later.txt", "later").await?;
		if !watcher {
			handle.reindex().await?;
		}
		let hashed_again = |content: &Option<content_identity::Model>| {
			let before = before["touched"].as_ref().unwrap();
			content
				.as_ref()
				.is_some_and(|content| content.last_verified_at > before.last_verified_at)
		};
		eventually("the touched file to be hashed again", || async {
			let now = contents(db).await?;
			Ok(is_noticed(db, &touched).await?
				&& hashed_again(&now["touched"])
				&& now.get("later").is_some_and(Option::is_some))
		})
		.await?;
		let after = contents(db).await?;
		let identity = |content: &Option<content_identity::Model>| {
			content
				.as_ref()
				.map(|c| (c.id, c.uuid, c.entry_count, c.total_size))
		};
		assert_eq!(identity(&after["touched"]), identity(&before["touched"]));
		assert_eq!(after["private"], before["private"], "nothing was hashed");
		assert_eq!(belongings().await?, expected, "watcher: {watcher}");
		assert_counted(db).await?;
		harness.shutdown().await?;
	}
	Ok(())
}

/// A scan in any mode drops the identity of a changed file, and one that hashes finds the new one
/// in the same pass. After a shallow scan the next content scan does, which took such a file for
/// hashed before.
#[tokio::test]
async fn a_scan_in_any_mode_drops_the_identity_of_a_changed_file() -> Result<()> {
	for mode in ["shallow", "content", "deep"] {
		let harness = IndexingHarnessBuilder::new("scanned_edits")
			.disable_watcher()
			.build()
			.await?;
		let handle = location(
			&harness,
			&[
				("changed.txt", "before"),
				("renamed.txt", "old name"),
				("same.txt", "not touched"),
				("same_size.txt", "first version"),
				("twin.txt", "first version"),
			],
		)
		.await?;
		let db = harness.library.db().conn();
		let before = contents(db).await?;
		assert!(before.values().all(Option::is_some), "{before:?}");

		let path = |name: &str| handle.path.join(name);
		handle.write_file("changed.txt", "after, longer").await?;
		handle.write_file("same_size.txt", "other version").await?;
		touch(&path("same_size.txt"))?;
		handle.write_file("renamed.txt", "old name, edited").await?;
		std::fs::rename(path("renamed.txt"), path("moved.txt"))?;
		set_mode(&harness.library, mode).await?;
		handle.reindex().await?;
		let changed = ["changed.txt", "same_size.txt", "moved.txt"];
		for name in changed {
			let (indexed, real) = hashes(db, &path(name)).await?;
			let expected = real.filter(|_| mode != "shallow");
			assert_eq!(indexed, expected, "{mode} scan, {name}");
		}
		let now = contents(db).await?;
		assert_eq!(now["same"], before["same"], "{mode} scan");
		assert_counted(db)
			.await
			.with_context(|| format!("{mode} scan"))?;

		set_mode(&harness.library, "content").await?;
		handle.reindex().await?;
		for name in changed {
			let (indexed, real) = hashes(db, &path(name)).await?;
			assert_eq!(indexed, real, "content scan after a {mode} one, {name}");
		}
		assert_counted(db).await?;
		// The identity of the old bytes stays for the file that still has them.
		let twin = contents(db).await?.remove("twin").flatten();
		assert_eq!(twin.context("no content")?.entry_count, 1);
		harness.shutdown().await?;
	}
	Ok(())
}

/// The check for changes made offline updates the files of an unchanged folder in one step, and
/// scans the folders where names changed.
#[tokio::test]
async fn an_edit_while_the_daemon_is_stopped_is_hashed_again() -> Result<()> {
	for (mode, new_name) in [
		("content", false),
		("content", true),
		("shallow", false),
		("shallow", true),
	] {
		let context = format!("{mode}, with a new file: {new_name}");
		let harness = IndexingHarnessBuilder::new("offline_edits").build().await?;
		let handle = location(
			&harness,
			&[
				("docs/changed.txt", "before"),
				("docs/same_size.txt", "first version"),
				("docs/twin.txt", "first version"),
			],
		)
		.await?;
		set_mode(&harness.library, mode).await?;
		let (id, docs) = (handle.uuid, handle.path.join("docs"));
		let manager = &harness.core.libraries;
		manager.close_library(harness.library.id()).await?;

		std::fs::write(docs.join("changed.txt"), "after, longer")?;
		std::fs::write(docs.join("same_size.txt"), "other version")?;
		touch(&docs.join("same_size.txt"))?;
		if new_name {
			std::fs::write(docs.join("new.txt"), "new")?;
		}
		let library = manager
			.open_library(harness.library.path(), harness.core.context.clone())
			.await?;
		let db = library.db().conn();
		eventually("the check to start", || async {
			Ok(wing_core::service::stale::trigger(&library, id)
				.await
				.is_ok())
		})
		.await?;
		eventually("the files to be noticed", || async {
			Ok(is_noticed(db, &docs.join("changed.txt")).await?
				&& is_noticed(db, &docs.join("same_size.txt")).await?)
		})
		.await?;
		eventually("the check to end", || async {
			use wing_core::infra::job::types::JobStatus;
			let mut active = false;
			for status in [JobStatus::Queued, JobStatus::Running] {
				active |= !library.jobs().list_jobs(Some(status)).await?.is_empty();
			}
			Ok(!active)
		})
		.await?;
		for name in ["changed.txt", "same_size.txt"] {
			let (indexed, real) = hashes(db, &docs.join(name)).await?;
			let expected = real.filter(|_| mode == "content");
			assert_eq!(indexed, expected, "{context}, {name}");
		}
		assert_counted(db).await.with_context(|| context.clone())?;
		let twin = contents(db).await?.remove("twin").flatten();
		assert_eq!(twin.context("no content")?.entry_count, 1, "{context}");
		drop(library);
		harness.shutdown().await?;
	}
	Ok(())
}
