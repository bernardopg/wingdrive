//! INDEX-008: locations inside other locations.
//!
//! A folder has one entry per device and locations point at it, so the order in
//! which an outer and an inner folder are added must not matter, and removing one
//! of them must leave the other with everything it had: the same entries, UUIDs,
//! tags, counts and search results, also after a restart.
//!
//! ```bash
//! cargo test -p wing-core --test nested_locations_test -- --test-threads=1
//! ```

mod helpers;

use anyhow::{ensure, Context, Result};
use helpers::{IndexingHarness, IndexingHarnessBuilder};
use sea_orm::{
	ActiveModelTrait, ColumnTrait, ConnectionTrait, DbBackend, EntityTrait, QueryFilter, Set,
	Statement,
};
use std::{
	collections::{BTreeMap, BTreeSet},
	path::{Path, PathBuf},
	time::Duration,
};
use uuid::Uuid;
use wing_core::{
	domain::{
		addressing::WingPath,
		location::{IndexMode, JobPolicies},
	},
	infra::{
		action::LibraryAction,
		api::SessionContext,
		db::entities::{directory_paths, entry, location, user_metadata},
		job::types::JobStatus,
		query::LibraryQuery,
	},
	ops::{
		files::query::file_by_path::FileByPathQuery,
		indexing::{IndexerJob, RuleToggles},
		locations::{
			add::action::{LocationAddAction, LocationAddInput},
			enable_indexing::action::{EnableIndexingAction, EnableIndexingInput},
			history::{ExclusionReview, History, ScanHistoryInput},
			remove::action::{LocationRemoveAction, LocationRemoveInput},
			rescan::action::{LocationRescanAction, LocationRescanInput},
			update::{LocationUpdateAction, LocationUpdateInput},
		},
		search::{
			input::{FileSearchInput, SearchMode, SearchScope},
			query::FileSearchQuery,
		},
		tags::{
			apply::{action::ApplyTagsAction, input::ApplyTagsInput},
			create::{action::CreateTagAction, input::CreateTagInput},
			files_by_tag::{GetFilesByTagInput, GetFilesByTagQuery},
		},
	},
	service::file_sync::endpoint::Endpoint,
};

const LIMIT: Duration = Duration::from_secs(60);

/// Every path the library knows, with its entry. Fails when a path has two.
type Tree = BTreeMap<PathBuf, entry::Model>;

struct Library {
	harness: IndexingHarness,
	docs: PathBuf,
}

impl Library {
	/// `docs` holds `a.txt`, `notes/n.txt` and `work`, which holds `b.txt`, `debug.log`
	/// and `deep/c.txt`.
	async fn new(name: &str, watcher: bool) -> Result<Self> {
		let mut builder = IndexingHarnessBuilder::new(name);
		if !watcher {
			builder = builder.disable_watcher();
		}
		Self::on(builder.build().await?).await
	}

	async fn on(harness: IndexingHarness) -> Result<Self> {
		let tree = harness.create_test_location("docs").await?;
		for (path, content) in [
			("a.txt", "outer file"),
			("notes/n.txt", "a note"),
			("work/b.txt", "inner file"),
			("work/debug.log", "a log line"),
			("work/deep/c.txt", "deep file"),
		] {
			tree.write_file(path, content).await?;
		}
		let docs = tokio::fs::canonicalize(tree.path()).await?;
		Ok(Self { harness, docs })
	}

	fn work(&self) -> PathBuf {
		self.docs.join("work")
	}

	fn db(&self) -> &sea_orm::DatabaseConnection {
		self.harness.library.db().conn()
	}

	async fn run<A: LibraryAction>(&self, action: A) -> Result<A::Output> {
		let output = action
			.execute(
				self.harness.library.clone(),
				self.harness.core.context.clone(),
			)
			.await?;
		self.settle().await?;
		Ok(output)
	}

	async fn add(&self, path: &Path, mode: IndexMode, exclude: &[&str]) -> Result<Uuid> {
		let action = LocationAddAction::new(LocationAddInput {
			path: WingPath::local(path),
			name: None,
			mode,
			job_policies: Some(serde_json::to_value(excluding(exclude))?),
		});
		Ok(self.run(action).await?.location_id)
	}

	async fn remove(&self, location: Uuid) -> Result<()> {
		let input = LocationRemoveInput {
			location_id: location,
		};
		self.run(LocationRemoveAction::new(input)).await?;
		Ok(())
	}

	async fn rescan(&self, location: Uuid) -> Result<()> {
		let input = LocationRescanInput {
			location_id: location,
			full_rescan: false,
		};
		self.run(LocationRescanAction::new(input)).await?;
		Ok(())
	}

	async fn exclude(&self, location: Uuid, patterns: &[&str]) -> Result<()> {
		let action = LocationUpdateAction::new(LocationUpdateInput {
			id: location,
			index_mode: None,
			name: None,
			job_policies: Some(excluding(patterns)),
		});
		self.run(action).await?;
		self.rescan(location).await
	}

	/// Waits until no job is left and every indexed location finished its scan.
	async fn settle(&self) -> Result<()> {
		let jobs = self.harness.library.jobs();
		let deadline = tokio::time::Instant::now() + LIMIT;
		let mut quiet = 0;
		while quiet < 3 {
			ensure!(
				tokio::time::Instant::now() < deadline,
				"jobs did not finish"
			);
			tokio::time::sleep(Duration::from_millis(100)).await;
			let mut busy = false;
			for status in [JobStatus::Queued, JobStatus::Running, JobStatus::Paused] {
				busy |= !jobs.list_jobs(Some(status)).await?.is_empty();
			}
			let failed = jobs.list_jobs(Some(JobStatus::Failed)).await?;
			ensure!(failed.is_empty(), "failed jobs: {failed:?}");
			busy |= location::Entity::find()
				.all(self.db())
				.await?
				.iter()
				.any(|location| {
					location.index_mode != "none" && location.scan_state != "completed"
				});
			quiet = if busy { 0 } else { quiet + 1 };
		}
		Ok(())
	}

	async fn tree(&self) -> Result<Tree> {
		let folders: BTreeMap<i32, String> = directory_paths::Entity::find()
			.all(self.db())
			.await?
			.into_iter()
			.map(|row| (row.entry_id, row.path))
			.collect();
		let mut tree = Tree::new();
		for entry in entry::Entity::find().all(self.db()).await? {
			let path = match (folders.get(&entry.id), entry.parent_id) {
				(Some(path), _) => PathBuf::from(path),
				(None, Some(parent)) => {
					let folder = folders.get(&parent).context("file without a folder")?;
					let name = match &entry.extension {
						Some(extension) => format!("{}.{extension}", entry.name),
						None => entry.name.clone(),
					};
					Path::new(folder).join(name)
				}
				(None, None) => anyhow::bail!("{} belongs to no folder", entry.name),
			};
			ensure!(
				!tree.contains_key(&path),
				"{} has two entries",
				path.display()
			);
			tree.insert(path, entry);
		}
		self.check_closure(&tree).await?;
		Ok(tree)
	}

	/// The closure rows are exactly the ones the parent links imply.
	async fn check_closure(&self, tree: &Tree) -> Result<()> {
		let parents: BTreeMap<i32, Option<i32>> = tree
			.values()
			.map(|entry| (entry.id, entry.parent_id))
			.collect();
		let mut expected = BTreeSet::new();
		for id in parents.keys() {
			let mut above = Some(*id);
			let mut depth = 0;
			while let Some(ancestor) = above {
				expected.insert((ancestor, *id, depth));
				above = parents.get(&ancestor).copied().flatten();
				depth += 1;
			}
		}
		let stored: BTreeSet<(i32, i32, i32)> = self
			.db()
			.query_all_raw(Statement::from_string(
				DbBackend::Sqlite,
				"SELECT ancestor_id, descendant_id, depth FROM entry_closure",
			))
			.await?
			.iter()
			.map(|row| {
				Ok((
					row.try_get_by_index(0)?,
					row.try_get_by_index(1)?,
					row.try_get_by_index(2)?,
				))
			})
			.collect::<Result<_, sea_orm::DbErr>>()?;
		ensure!(stored == expected, "closure differs from the parent links");
		Ok(())
	}

	/// The files of the tree, relative to `docs`.
	async fn files(&self) -> Result<BTreeSet<String>> {
		Ok(self
			.tree()
			.await?
			.iter()
			.filter(|(_, entry)| entry.kind == 0)
			.map(|(path, _)| self.relative(path))
			.collect())
	}

	fn relative(&self, path: &Path) -> String {
		let path = path.strip_prefix(&self.docs).unwrap_or(path);
		let parts = path
			.components()
			.map(|part| part.as_os_str().to_string_lossy());
		parts.collect::<Vec<_>>().join("/")
	}

	async fn location(&self, id: Uuid) -> Result<Option<location::Model>> {
		Ok(location::Entity::find()
			.filter(location::Column::Uuid.eq(id))
			.one(self.db())
			.await?)
	}

	async fn folder_of(&self, id: Uuid) -> Result<PathBuf> {
		let entry = self
			.location(id)
			.await?
			.context("location is gone")?
			.entry_id
			.context("location has no entry")?;
		let row = directory_paths::Entity::find_by_id(entry)
			.one(self.db())
			.await?
			.context("location has no folder")?;
		Ok(row.path.into())
	}

	fn session(&self) -> SessionContext {
		SessionContext::device_session(self.harness.device_id, "nested".into())
			.with_library(self.harness.library.id())
	}

	async fn search(&self, name: &str, scope: SearchScope) -> Result<Vec<Uuid>> {
		let mut input = FileSearchInput::simple(name.into());
		input.scope = scope;
		input.mode = SearchMode::Normal;
		let output = self.query(FileSearchQuery::new(input)).await?;
		Ok(output
			.results
			.into_iter()
			.map(|result| result.file.id)
			.collect())
	}

	async fn query<Q: LibraryQuery>(&self, query: Q) -> Result<Q::Output> {
		let context = self.harness.core.context.clone();
		Ok(query.execute(context, self.session()).await?)
	}

	async fn review(&self, location: Uuid, patterns: &[&str]) -> Result<ExclusionReview> {
		let input = ScanHistoryInput {
			location_id: location,
			before: None,
			patterns: Some(patterns.iter().map(|p| p.to_string()).collect()),
		};
		self.query(History::from_input(input)?)
			.await?
			.review
			.context("no review")
	}

	async fn tag(&self, entry: &entry::Model, name: &str) -> Result<Uuid> {
		let tag = self
			.run(
				CreateTagAction::from_input(CreateTagInput::simple(name.into()))
					.map_err(anyhow::Error::msg)?,
			)
			.await?
			.tag_id;
		self.run(
			ApplyTagsAction::from_input(ApplyTagsInput::user_tags_entry(vec![entry.id], vec![tag]))
				.map_err(anyhow::Error::msg)?,
		)
		.await?;
		Ok(tag)
	}

	/// UUIDs of the files a tag shows.
	async fn tagged(&self, tag: Uuid) -> Result<Vec<Uuid>> {
		let input = GetFilesByTagInput {
			tag_id: tag,
			include_children: false,
			min_confidence: 0.0,
		};
		let output = self.query(GetFilesByTagQuery::from_input(input)?).await?;
		Ok(output.files.into_iter().map(|file| file.id).collect())
	}

	async fn restart(self) -> Result<Self> {
		Ok(Self {
			harness: self.harness.restart().await?,
			docs: self.docs,
		})
	}

	/// Polls until `check` holds, for changes that arrive through the watcher.
	async fn eventually(&self, what: &str, check: impl AsyncFn() -> Result<bool>) -> Result<()> {
		let deadline = tokio::time::Instant::now() + LIMIT;
		loop {
			if check().await? {
				return Ok(());
			}
			ensure!(
				tokio::time::Instant::now() < deadline,
				"timed out waiting: {what}"
			);
			tokio::time::sleep(Duration::from_millis(100)).await;
		}
	}
}

/// Policies with exclusions and otherwise no filter.
fn excluding(patterns: &[&str]) -> JobPolicies {
	JobPolicies {
		indexing: Some(RuleToggles {
			exclude_globs: patterns.iter().map(|p| p.to_string()).collect(),
			..RuleToggles::complete()
		}),
		..Default::default()
	}
}

fn names(files: &[&str]) -> BTreeSet<String> {
	files.iter().map(|file| file.to_string()).collect()
}

const ALL: [&str; 5] = [
	"a.txt",
	"notes/n.txt",
	"work/b.txt",
	"work/debug.log",
	"work/deep/c.txt",
];

/// Acceptance: add parent and child in either order. Both end in one tree, the
/// first location's UUIDs and tags survive the second, and a restart changes
/// neither the counts nor what search and tags find.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn either_order_gives_every_file_one_entry() -> Result<()> {
	for outer_first in [true, false] {
		let library = Library::new(&format!("nested_order_{outer_first}"), false).await?;
		let (docs, work) = (library.docs.clone(), library.work());
		let (first, second) = match outer_first {
			true => (&docs, &work),
			false => (&work, &docs),
		};

		let one = library.add(first, IndexMode::Content, &[]).await?;
		let before = library.tree().await?;
		let tagged = before[&work.join("b.txt")].clone();
		let tag = library.tag(&tagged, "keep").await?;

		let two = library.add(second, IndexMode::Content, &[]).await?;
		let (outer, inner) = match outer_first {
			true => (one, two),
			false => (two, one),
		};
		let after = library.tree().await?;
		assert_eq!(library.files().await?, names(&ALL));
		for (path, entry) in &before {
			assert_eq!(after[path].uuid, entry.uuid, "{} changed", path.display());
		}
		assert_eq!(after[&work].parent_id, Some(after[&docs].id));

		let library = library.restart().await?;
		library.settle().await?;
		for (location, folder, files, bytes) in [(outer, &docs, 5, 45), (inner, &work, 3, 29)] {
			assert_eq!(&library.folder_of(location).await?, folder);
			let row = library.location(location).await?.unwrap();
			assert_eq!((row.total_file_count, row.total_byte_size), (files, bytes));
			let entry = &library.tree().await?[folder];
			assert_eq!(
				(entry.file_count as i64, entry.aggregate_size),
				(files, bytes)
			);
		}
		let uuid = tagged.uuid.unwrap();
		for scope in [
			SearchScope::Library,
			SearchScope::Location { location_id: outer },
			SearchScope::Location { location_id: inner },
		] {
			assert_eq!(library.search("b.txt", scope).await?, [uuid]);
		}
		assert_eq!(library.tagged(tag).await?, [uuid]);

		// The library total counts a file of both locations once.
		library.harness.library.recalculate_statistics().await?;
		library
			.eventually("the library total", async || {
				let total = library.harness.library.config().await.statistics.total_size;
				Ok(total == 45)
			})
			.await?;
		library.harness.shutdown().await?;
	}
	Ok(())
}

/// Three levels, added from the middle: the tree joins on both sides.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn three_levels_join_into_one_tree() -> Result<()> {
	let library = Library::new("nested_levels", false).await?;
	let deep = library.work().join("deep");
	let middle = library
		.add(&library.work(), IndexMode::Shallow, &[])
		.await?;
	let inner = library.add(&deep, IndexMode::Shallow, &[]).await?;
	let outer = library.add(&library.docs, IndexMode::Shallow, &[]).await?;
	assert_eq!(library.files().await?, names(&ALL));
	let file = library.tree().await?[&deep.join("c.txt")].uuid;

	library.remove(middle).await?;
	assert_eq!(library.files().await?, names(&ALL));
	library.remove(outer).await?;
	assert_eq!(library.files().await?, names(&["work/deep/c.txt"]));
	let tree = library.tree().await?;
	assert_eq!(tree[&deep.join("c.txt")].uuid, file);
	assert_eq!(tree.len(), 2, "folders of the outer location stayed");
	assert_eq!(library.folder_of(inner).await?, deep);
	library.remove(inner).await?;
	assert!(library.tree().await?.is_empty());
	library.harness.shutdown().await
}

/// Acceptance: remove each independently. The one that stays keeps its entries,
/// tags and search results across a restart, and the last one empties the library.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn removing_one_location_keeps_what_the_other_needs() -> Result<()> {
	for remove_outer in [true, false] {
		let library = Library::new(&format!("nested_remove_{remove_outer}"), false).await?;
		let outer = library.add(&library.docs, IndexMode::Content, &[]).await?;
		let inner = library
			.add(&library.work(), IndexMode::Content, &[])
			.await?;
		let before = library.tree().await?;
		let kept = before[&library.work().join("deep/c.txt")].clone();
		let tag = library.tag(&kept, "keep").await?;

		let (removed, stays) = match remove_outer {
			true => (outer, inner),
			false => (inner, outer),
		};
		library.remove(removed).await?;
		let library = library.restart().await?;
		library.settle().await?;
		assert!(library.location(removed).await?.is_none());

		let expected = match remove_outer {
			true => names(&["work/b.txt", "work/debug.log", "work/deep/c.txt"]),
			false => names(&ALL),
		};
		assert_eq!(library.files().await?, expected);
		let tree = library.tree().await?;
		for (path, entry) in &tree {
			assert_eq!(before[path].uuid, entry.uuid, "{} changed", path.display());
		}
		let uuid = kept.uuid.unwrap();
		assert_eq!(library.search("c.txt", SearchScope::Library).await?, [uuid]);
		assert_eq!(library.tagged(tag).await?, [uuid]);
		let row = library.location(stays).await?.unwrap();
		assert_eq!(row.total_file_count, expected.len() as i64);
		let hits = library.search("a.txt", SearchScope::Library).await?;
		assert_eq!(hits.len(), usize::from(!remove_outer));

		// Scanning the location that stays finds nothing to add or delete.
		library.rescan(stays).await?;
		assert_eq!(library.files().await?, expected);

		library.remove(stays).await?;
		assert!(library.tree().await?.is_empty(), "entries stayed behind");
		library.harness.shutdown().await?;
	}
	Ok(())
}

/// Acceptance: change exclusions. Each location applies its own to the files it
/// decides about, and an outer one cannot delete files of the inner one.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn exclusions_stop_at_the_inner_location() -> Result<()> {
	let library = Library::new("nested_exclusions", false).await?;
	let outer = library
		.add(&library.docs, IndexMode::Shallow, &["**/*.log"])
		.await?;
	assert!(!library.files().await?.contains("work/debug.log"));
	let inner = library
		.add(&library.work(), IndexMode::Shallow, &[])
		.await?;
	assert_eq!(library.files().await?, names(&ALL), "the inner rules apply");
	let before = library.tree().await?;

	library.exclude(outer, &["**/*.log", "**/*.txt"]).await?;
	assert_eq!(
		library.files().await?,
		names(&["work/b.txt", "work/debug.log", "work/deep/c.txt"])
	);

	// A review of new exclusions for the outer location counts only its own files.
	let review = library.review(outer, &["**/*.txt"]).await?;
	assert_eq!(review.matches, 0, "{:?}", review.examples);
	let review = library.review(inner, &["**/*.txt"]).await?;
	assert_eq!(review.matches, 2, "{:?}", review.examples);

	// The whole folder leaves the outer tree, and the inner location keeps it.
	library.exclude(outer, &["work"]).await?;
	assert_eq!(library.files().await?, names(&ALL));
	let found = library
		.query(FileByPathQuery::new(
			library.work().join("deep").join("c.txt"),
		))
		.await?;
	assert!(found.is_some(), "the outer location hides the file");
	let tree = library.tree().await?;
	assert_eq!(tree[&library.work()].parent_id, None);
	assert_eq!(tree[&library.docs].file_count, 2);
	for file in ["work/b.txt", "work/deep/c.txt"] {
		let path = library.docs.join(file);
		assert_eq!(tree[&path].uuid, before[&path].uuid);
	}
	assert_eq!(library.folder_of(inner).await?, library.work());

	// It comes back into the outer tree with the same entries.
	library
		.exclude(outer, &["**/*.log", "work/deep/secret"])
		.await?;
	let tree = library.tree().await?;
	assert_eq!(library.files().await?, names(&ALL));
	assert_eq!(
		tree[&library.work()].parent_id,
		Some(tree[&library.docs].id)
	);
	assert_eq!(tree[&library.docs].file_count, 5);

	library.exclude(inner, &["deep"]).await?;
	assert_eq!(
		library.files().await?,
		names(&["a.txt", "notes/n.txt", "work/b.txt", "work/debug.log"])
	);

	// Without the inner location, the rules of the outer one apply to the folder. They
	// stay relative to the outer root.
	let secret = library.work().join("deep/secret");
	tokio::fs::create_dir(&secret).await?;
	tokio::fs::write(secret.join("key.txt"), "secret").await?;
	library.remove(inner).await?;
	assert_eq!(
		library.files().await?,
		names(&["a.txt", "notes/n.txt", "work/b.txt", "work/deep/c.txt"])
	);
	let path = library.work().join("b.txt");
	assert_eq!(library.tree().await?[&path].uuid, before[&path].uuid);
	library.harness.shutdown().await
}

/// The innermost location decides how deep a file is analyzed, whichever location
/// found the file first.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_innermost_mode_applies() -> Result<()> {
	for (outer_first, outer_mode, inner_mode) in [
		(true, IndexMode::Shallow, IndexMode::Content),
		(false, IndexMode::Shallow, IndexMode::Content),
		(false, IndexMode::Content, IndexMode::Shallow),
	] {
		let inner_hashes = inner_mode == IndexMode::Content;
		let name = format!("nested_mode_{outer_first}_{inner_hashes}");
		let library = Library::new(&name, false).await?;
		let mut outer = Uuid::nil();
		if outer_first {
			outer = library.add(&library.docs, outer_mode.clone(), &[]).await?;
		}
		library.add(&library.work(), inner_mode, &[]).await?;
		if !outer_first {
			outer = library.add(&library.docs, outer_mode, &[]).await?;
		}
		library.rescan(outer).await?;

		let tree = library.tree().await?;
		let hashed = |file: &str| tree[&library.docs.join(file)].content_id.is_some();
		assert_eq!(hashed("work/b.txt"), inner_hashes, "{name}");
		assert_eq!(hashed("work/deep/c.txt"), inner_hashes, "{name}");
		assert_eq!(hashed("a.txt"), !inner_hashes, "{name}");
		library.harness.shutdown().await?;
	}
	Ok(())
}

/// New libraries hold the usual home folders in mode `none`. Such a location only
/// points at its folder: the outer one indexes the files in it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_location_that_does_not_index_shares_its_folder() -> Result<()> {
	let library = Library::new("nested_none", false).await?;
	let shortcut = library.add(&library.work(), IndexMode::None, &[]).await?;
	let outer = library.add(&library.docs, IndexMode::Shallow, &[]).await?;
	assert_eq!(library.files().await?, names(&ALL));
	assert_eq!(library.folder_of(shortcut).await?, library.work());

	// The folder itself can still be added for real, and then decides.
	let real = library
		.add(&library.work(), IndexMode::Content, &["*.log"])
		.await?;
	let mut without_log = names(&ALL);
	without_log.remove("work/debug.log");
	assert_eq!(library.files().await?, without_log);
	let enable = EnableIndexingAction::new(EnableIndexingInput {
		id: shortcut,
		index_mode: "deep".into(),
	});
	let refused = enable
		.validate(
			&library.harness.library,
			library.harness.core.context.clone(),
		)
		.await;
	assert!(refused.is_err(), "two locations would index one folder");
	library.remove(real).await?;
	assert_eq!(library.files().await?, names(&ALL));

	// Without the outer location nothing indexes those files any more.
	library.remove(outer).await?;
	assert_eq!(library.folder_of(shortcut).await?, library.work());
	assert_eq!(library.tree().await?.len(), 1);
	library.remove(shortcut).await?;
	assert!(library.tree().await?.is_empty());
	library.harness.shutdown().await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_folder_cannot_be_indexed_twice() -> Result<()> {
	let library = Library::new("nested_twice", false).await?;
	library.add(&library.docs, IndexMode::Shallow, &[]).await?;
	let error = library
		.add(&library.docs, IndexMode::Content, &[])
		.await
		.unwrap_err();
	assert!(error.to_string().contains("already exists"), "{error}");
	assert_eq!(library.files().await?, names(&ALL));
	library.harness.shutdown().await
}

/// A peer's folder with the same path is another folder: a location of this device
/// gets an entry of its own and never points into the peer's tree.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn folders_of_another_device_stay_apart() -> Result<()> {
	let library = Library::new("nested_devices", false).await?;
	let outer = library.add(&library.docs, IndexMode::Shallow, &[]).await?;
	let mut peer = wing_core::infra::db::entities::device::Entity::find()
		.one(library.db())
		.await?
		.context("no device")?;
	peer.id += 1000;
	peer.uuid = Uuid::new_v4();
	peer.slug = "peer".into();
	let peer_id = peer.id;
	wing_core::infra::db::entities::device::ActiveModel::from(peer)
		.reset_all()
		.insert(library.db())
		.await?;
	let mut row: location::ActiveModel = library.location(outer).await?.unwrap().into();
	row.device_id = Set(peer_id);
	row.update(library.db()).await?;
	let theirs = library.tree().await?[&library.work()].uuid;

	let mine = library
		.add(&library.work(), IndexMode::Shallow, &[])
		.await?;
	let entry = library.location(mine).await?.unwrap().entry_id.unwrap();
	let entry = entry::Entity::find_by_id(entry)
		.one(library.db())
		.await?
		.unwrap();
	assert_ne!(entry.uuid, theirs);
	assert_eq!(entry.parent_id, None);
	library.remove(mine).await?;
	assert_eq!(library.files().await?, names(&ALL), "the peer lost files");
	library.harness.shutdown().await
}

/// A library from before nesting was supported holds the inner tree twice. Both
/// copies keep working until one of the locations is removed.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn duplicate_trees_of_old_libraries_keep_working() -> Result<()> {
	let library = Library::new("nested_legacy", false).await?;
	let outer = library.add(&library.docs, IndexMode::Shallow, &[]).await?;

	// What adding the inner location used to do: a second root for the same folder.
	let old = library.location(outer).await?.unwrap();
	let folder = library.tree().await?[&library.work()].clone();
	let mut root = entry::ActiveModel::from(folder).reset_all();
	root.id = sea_orm::ActiveValue::NotSet;
	root.uuid = Set(Some(Uuid::new_v4()));
	root.parent_id = Set(None);
	let root = root.insert(library.db()).await?;
	library
		.db()
		.execute_unprepared(&format!(
			"INSERT INTO entry_closure (ancestor_id, descendant_id, depth) VALUES ({0}, {0}, 0);
			 INSERT INTO directory_paths (entry_id, path) VALUES ({0}, '{1}');",
			root.id,
			library.work().display()
		))
		.await?;
	let inner = Uuid::new_v4();
	let mut row = location::ActiveModel::from(old).reset_all();
	row.id = sea_orm::ActiveValue::NotSet;
	row.uuid = Set(inner);
	row.entry_id = Set(Some(root.id));
	row.insert(library.db()).await?;

	let library = library.restart().await?;
	library.rescan(inner).await?;
	tokio::fs::write(library.work().join("new.txt"), "later").await?;
	library.rescan(outer).await?;
	library.rescan(inner).await?;
	let copies = |name: &'static str| {
		let library = &library;
		async move {
			anyhow::Ok(
				entry::Entity::find()
					.filter(entry::Column::Name.eq(name))
					.all(library.db())
					.await?,
			)
		}
	};
	assert_eq!(copies("new").await?.len(), 2, "one copy went stale");
	assert_eq!(copies("b").await?.len(), 2);
	assert_eq!(copies("a").await?.len(), 1);

	let user_data = |entry: &entry::Model| user_metadata::ActiveModel {
		uuid: Set(Uuid::new_v4()),
		entry_uuid: Set(entry.uuid),
		notes: Set(Some("mine".into())),
		favorite: Set(false),
		hidden: Set(false),
		custom_data: Set(serde_json::json!({})),
		created_at: Set(entry.created_at),
		updated_at: Set(entry.created_at),
		..Default::default()
	};
	for copy in copies("b").await? {
		user_data(&copy).insert(library.db()).await?;
	}

	// Each location removes its own copy only, and no notes.
	library.remove(inner).await?;
	assert_eq!(
		library.files().await?.len(),
		ALL.len() + 1,
		"the outer copy is whole"
	);
	let notes = user_metadata::Entity::find().all(library.db()).await?;
	assert_eq!(notes.len(), 2);

	// From here on the library holds one tree, also after adding the folder again.
	library
		.add(&library.work(), IndexMode::Shallow, &[])
		.await?;
	assert_eq!(library.files().await?.len(), ALL.len() + 1);
	library.harness.shutdown().await
}

async fn last_event(library: &Library, location: Uuid) -> Result<Option<i64>> {
	Ok(library
		.db()
		.query_one_raw(Statement::from_sql_and_values(
			DbBackend::Sqlite,
			"SELECT s.last_event FROM location_watcher_state s
			 JOIN locations l ON l.id = s.location_id WHERE l.uuid = ?",
			[location.into()],
		))
		.await?
		.context("no watcher state")?
		.try_get_by_index(0)?)
}

/// The locations whose watcher is registered with the operating system.
async fn wait_watched(library: &Library, folders: &[PathBuf]) -> Result<()> {
	let watcher = library
		.harness
		.core
		.context
		.get_fs_watcher()
		.await
		.context("no watcher")?;
	library
		.eventually("watches registered", async || {
			let paths = watcher.watched_paths().await;
			Ok(folders.iter().all(|folder| paths.contains(folder)))
		})
		.await
}

/// An event inside the inner folder is handled by the inner location, with its
/// rules, and by no other. Removing either location leaves the other watching.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn one_location_handles_each_event() -> Result<()> {
	for remove_outer in [true, false] {
		let library = Library::new(&format!("nested_watch_{remove_outer}"), true).await?;
		let work = library.work();
		let outer = library
			.add(&library.docs, IndexMode::Shallow, &["**/*.log"])
			.await?;
		let inner = library.add(&work, IndexMode::Content, &["**/*.md"]).await?;
		wait_watched(&library, &[library.docs.clone(), work.clone()]).await?;
		tokio::time::sleep(Duration::from_secs(1)).await;
		library
			.db()
			.execute_unprepared("UPDATE location_watcher_state SET last_event = NULL")
			.await?;

		for name in ["new.md", "new.log", "new.txt"] {
			tokio::fs::write(work.join("deep").join(name), name).await?;
		}
		library
			.eventually("the inner file is hashed", async || {
				let tree = library.tree().await?;
				Ok(tree
					.get(&work.join("deep/new.txt"))
					.is_some_and(|entry| entry.content_id.is_some()))
			})
			.await?;
		library
			.eventually("the inner rules allow logs", async || {
				Ok(library.files().await?.contains("work/deep/new.log"))
			})
			.await?;
		assert!(!library.files().await?.contains("work/deep/new.md"));
		// The time and the folder totals are written after the entry.
		library
			.eventually("the inner location recorded the events", async || {
				Ok(last_event(&library, inner).await?.is_some())
			})
			.await?;
		assert_eq!(last_event(&library, outer).await?, None);
		library
			.eventually("the outer folder counts the files", async || {
				Ok(library.tree().await?[&library.docs].file_count == 7)
			})
			.await?;

		library
			.remove(if remove_outer { outer } else { inner })
			.await?;
		tokio::fs::write(work.join("deep/later.txt"), "later").await?;
		library
			.eventually("the remaining location sees the file", async || {
				Ok(library.files().await?.contains("work/deep/later.txt"))
			})
			.await?;
		library.harness.shutdown().await?;
	}
	Ok(())
}

/// Turning off the watcher of the inner location also holds inside an outer one
/// that is still watched.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_unwatched_inner_location_stays_unwatched() -> Result<()> {
	let library = Library::new("nested_unwatched", true).await?;
	let work = library.work();
	library.add(&library.docs, IndexMode::Shallow, &[]).await?;
	let inner = library.add(&work, IndexMode::Shallow, &[]).await?;
	wait_watched(&library, &[library.docs.clone(), work.clone()]).await?;
	library
		.db()
		.execute_raw(Statement::from_sql_and_values(
			DbBackend::Sqlite,
			"UPDATE location_watcher_state SET watcher_enabled = 0
			 WHERE location_id = (SELECT id FROM locations WHERE uuid = ?)",
			[inner.into()],
		))
		.await?;
	let watcher = library.harness.core.context.get_fs_watcher().await.unwrap();
	watcher.unwatch_location(inner).await?;
	tokio::time::sleep(Duration::from_secs(1)).await;

	tokio::fs::write(work.join("unseen.txt"), "x").await?;
	tokio::time::sleep(Duration::from_millis(500)).await;
	tokio::fs::write(library.docs.join("seen.txt"), "x").await?;
	library
		.eventually("the outer file", async || {
			Ok(library.files().await?.contains("seen.txt"))
		})
		.await?;
	assert!(!library.files().await?.contains("work/unseen.txt"));
	library.harness.shutdown().await
}

/// A folder sync plans from the index. While a location nested in the folder is
/// still scanned, its missing files would look deleted.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn folder_sync_waits_for_nested_scans() -> Result<()> {
	let library = Library::new("nested_sync_ready", false).await?;
	library.add(&library.docs, IndexMode::Shallow, &[]).await?;
	let inner = library
		.add(&library.work(), IndexMode::Shallow, &[])
		.await?;
	let root = library.tree().await?[&library.docs].id;
	let endpoint = Endpoint::resolve(library.db(), root).await?;
	endpoint.ensure_ready(library.db()).await?;

	let mut row: location::ActiveModel = library.location(inner).await?.unwrap().into();
	row.scan_state = Set("scanning".into());
	row.update(library.db()).await?;
	let error = endpoint.ensure_ready(library.db()).await.unwrap_err();
	assert!(error.to_string().contains("not up to date"), "{error}");
	library.harness.shutdown().await
}

/// A file moved between the outer and the inner folder is the same file.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_file_keeps_its_entry_across_the_inner_folder() -> Result<()> {
	let library = Library::new("nested_move_file", true).await?;
	let work = library.work();
	library.add(&library.docs, IndexMode::Shallow, &[]).await?;
	library.add(&work, IndexMode::Shallow, &[]).await?;
	wait_watched(&library, &[library.docs.clone(), work.clone()]).await?;
	tokio::time::sleep(Duration::from_secs(1)).await;
	let before = library.tree().await?;

	for (from, to) in [("a.txt", "work/deep/a.txt"), ("work/b.txt", "b.txt")] {
		let uuid = before[&library.docs.join(from)].uuid;
		tokio::fs::rename(library.docs.join(from), library.docs.join(to)).await?;
		library
			.eventually("the moved file", async || {
				let tree = library.tree().await?;
				Ok(!tree.contains_key(&library.docs.join(from))
					&& tree
						.get(&library.docs.join(to))
						.is_some_and(|entry| entry.uuid == uuid))
			})
			.await?;
	}
	assert_eq!(library.tree().await?.len(), before.len());
	library.harness.shutdown().await
}

/// Moving the folder of the inner location moves the location, live and offline.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn moving_the_inner_folder_moves_the_location() -> Result<()> {
	for watcher in [true, false] {
		let library = Library::new(&format!("nested_move_{watcher}"), watcher).await?;
		let work = library.work();
		let outer = library.add(&library.docs, IndexMode::Shallow, &[]).await?;
		let inner = library.add(&work, IndexMode::Shallow, &["**/*.md"]).await?;
		let before = library.tree().await?;
		if watcher {
			wait_watched(&library, &[library.docs.clone(), work.clone()]).await?;
			tokio::time::sleep(Duration::from_secs(1)).await;
		}

		let moved = library.docs.join("notes/job");
		tokio::fs::rename(&work, &moved).await?;
		if !watcher {
			library.rescan(outer).await?;
		}
		library
			.eventually("the location follows its folder", async || {
				Ok(library.folder_of(inner).await? == moved)
			})
			.await?;
		let tree = library.tree().await?;
		assert_eq!(tree.len(), before.len());
		assert_eq!(
			tree[&moved.join("deep/c.txt")].uuid,
			before[&work.join("deep/c.txt")].uuid
		);
		assert_eq!(tree[&moved].uuid, before[&work].uuid);

		// The inner rules hold at the new place.
		if watcher {
			wait_watched(&library, std::slice::from_ref(&moved)).await?;
			tokio::time::sleep(Duration::from_secs(1)).await;
		}
		tokio::fs::write(moved.join("deep/skip.md"), "skip").await?;
		tokio::fs::write(moved.join("deep/new.txt"), "new").await?;
		if !watcher {
			library.rescan(outer).await?;
			library.rescan(inner).await?;
		}
		library
			.eventually("a file at the new place", async || {
				Ok(library.files().await?.contains("notes/job/deep/new.txt"))
			})
			.await?;
		assert!(!library.files().await?.contains("notes/job/deep/skip.md"));
		library.harness.shutdown().await?;
	}
	Ok(())
}

/// Deleting the inner folder on disk takes it out of the outer tree. The location stays
/// with its index, like any location whose folder is missing, and catches up when the
/// folder is there again.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn deleting_the_inner_folder_keeps_the_location() -> Result<()> {
	let library = Library::new("nested_delete", true).await?;
	let work = library.work();
	library.add(&library.docs, IndexMode::Shallow, &[]).await?;
	let inner = library.add(&work, IndexMode::Shallow, &[]).await?;
	wait_watched(&library, &[library.docs.clone(), work.clone()]).await?;
	tokio::time::sleep(Duration::from_secs(1)).await;
	let root = library.tree().await?[&work].uuid;

	tokio::fs::remove_dir_all(&work).await?;
	library
		.eventually("the folder leaves the outer tree", async || {
			Ok(library.tree().await?[&work].parent_id.is_none())
		})
		.await?;
	assert_eq!(library.folder_of(inner).await?, work);

	tokio::fs::create_dir(&work).await?;
	tokio::fs::write(work.join("back.txt"), "back").await?;
	library
		.eventually("the folder joins again and catches up", async || {
			let tree = library.tree().await?;
			Ok(tree[&work].uuid == root
				&& tree[&work].parent_id == Some(tree[&library.docs].id)
				&& library.files().await? == names(&["a.txt", "notes/n.txt", "work/back.txt"]))
		})
		.await?;
	library.harness.shutdown().await
}

/// The recovery scan after an offline period compares the disk with the index
/// without reading unchanged folders. For the outer location it stops at the inner
/// one, whose files it can neither add nor delete.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_recovery_scan_stops_at_the_inner_location() -> Result<()> {
	use wing_core::service::stale;

	let harness = IndexingHarnessBuilder::new("nested_recovery")
		.enable_recovery()
		.disable_watcher()
		.build()
		.await?;
	let library = Library::on(harness).await?;
	let outer = library
		.add(&library.docs, IndexMode::Shallow, &["**/*.md"])
		.await?;
	let inner = library
		.add(&library.work(), IndexMode::Shallow, &[])
		.await?;
	let before = library.tree().await?;
	let recover = async |location: Uuid| -> Result<()> {
		stale::trigger(&library.harness.library, location).await?;
		library
			.eventually("the recovery scan", async || {
				let status = stale::status(&library.harness.library, location)
					.await?
					.status;
				ensure!(status.as_deref() != Some("failed"), "recovery failed");
				Ok(status.as_deref() == Some("completed"))
			})
			.await?;
		library.settle().await
	};

	// The inode of the deleted file goes to the next new one. The scan of the outer location
	// still sees the entry of the deleted file, and the two are not links to one file.
	tokio::fs::remove_file(library.work().join("deep/c.txt")).await?;
	let late = library.docs.join("notes/late.txt");
	tokio::fs::write(&late, "outer").await?;
	tokio::fs::write(library.work().join("deep/new.md"), "inner").await?;
	#[cfg(unix)]
	{
		use std::os::unix::fs::MetadataExt;
		let mut deleted: entry::ActiveModel =
			before[&library.work().join("deep/c.txt")].clone().into();
		deleted.inode = Set(Some(late.metadata()?.ino() as i64));
		deleted.update(library.db()).await?;
	}
	recover(outer).await?;
	let mut expected = names(&ALL);
	expected.insert("notes/late.txt".into());
	assert_eq!(library.files().await?, expected);
	let root = &library.tree().await?[&library.docs];
	assert_eq!(root.file_count, 6, "a deleted file counted as a hard link");

	recover(inner).await?;
	expected.remove("work/deep/c.txt");
	expected.insert("work/deep/new.md".into());
	assert_eq!(library.files().await?, expected);
	let tree = library.tree().await?;
	assert_eq!(tree[&library.work()].uuid, before[&library.work()].uuid);
	let counts = |folder: &str| tree[&library.docs.join(folder)].file_count;
	assert_eq!(
		["", "notes", "work", "work/deep"].map(counts),
		[6, 2, 3, 1],
		"files below docs, notes, work and deep"
	);
	library.harness.shutdown().await
}

/// A job queued by the outer location for a folder of the inner one runs with the
/// settings of the inner one.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_folder_scan_runs_for_the_innermost_location() -> Result<()> {
	let library = Library::new("nested_job", false).await?;
	let outer = library
		.add(&library.docs, IndexMode::Content, &["**/*.log"])
		.await?;
	library
		.add(&library.work(), IndexMode::Shallow, &[])
		.await?;
	let folder = library.work().join("deep");
	tokio::fs::write(folder.join("trace.log"), "a line").await?;

	let job = IndexerJob::from_location(outer, WingPath::local(&folder), IndexMode::Content);
	let handle = library.harness.library.jobs().dispatch(job).await?;
	tokio::time::timeout(LIMIT, handle.wait()).await??;

	let tree = library.tree().await?;
	assert!(tree[&folder.join("trace.log")].content_id.is_none());
	library.harness.shutdown().await
}

/// Both devices hold the same path. A scan of a folder this device has not indexed yet found the
/// folder of the peer by its path and stored the files there.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_scan_never_adds_files_to_the_folder_of_another_device() -> Result<()> {
	let library = Library::new("nested_peer_folder", false).await?;
	let outer = library.add(&library.docs, IndexMode::Shallow, &[]).await?;
	let mut peer = wing_core::infra::db::entities::device::Entity::find()
		.one(library.db())
		.await?
		.context("no device")?;
	peer.id += 1000;
	peer.uuid = Uuid::new_v4();
	peer.slug = "peer".into();
	let peer_id = peer.id;
	wing_core::infra::db::entities::device::ActiveModel::from(peer)
		.reset_all()
		.insert(library.db())
		.await?;
	let mut row: location::ActiveModel = library.location(outer).await?.unwrap().into();
	row.device_id = Set(peer_id);
	row.update(library.db()).await?;
	let theirs = library.tree().await?;

	let deep = library.work().join("deep");
	tokio::fs::remove_dir_all(&deep).await?;
	let mine = library
		.add(&library.work(), IndexMode::Shallow, &[])
		.await?;
	tokio::fs::create_dir(&deep).await?;
	tokio::fs::write(deep.join("late.txt"), "late").await?;
	let job = IndexerJob::from_location(mine, WingPath::local(&deep), IndexMode::Shallow);
	let handle = library.harness.library.jobs().dispatch(job).await?;
	let error = tokio::time::timeout(LIMIT, handle.wait()).await?;

	let parents = async |name: &str| -> Result<Vec<Option<i32>>> {
		Ok(entry::Entity::find()
			.filter(entry::Column::Name.eq(name))
			.all(library.db())
			.await?
			.iter()
			.map(|entry| entry.parent_id)
			.collect())
	};
	assert!(
		parents("late").await?.is_empty(),
		"stored in the folder of the peer, or in none"
	);
	let error = error.unwrap_err().to_string();
	assert!(error.contains("is not indexed yet"), "{error}");

	// The scan of the whole location gives the folder an entry of its own.
	let job = IndexerJob::from_location(mine, WingPath::local(library.work()), IndexMode::Shallow);
	let handle = library.harness.library.jobs().dispatch(job).await?;
	tokio::time::timeout(LIMIT, handle.wait()).await??;
	let parent = parents("late").await?;
	assert_eq!(parent.len(), 1);
	assert_ne!(parent[0], Some(theirs[&deep].id));
	let folder = entry::Entity::find_by_id(parent[0].context("no folder")?)
		.one(library.db())
		.await?
		.context("no folder")?;
	assert_eq!(
		folder.parent_id,
		library.location(mine).await?.unwrap().entry_id
	);
	library.harness.shutdown().await
}

/// The deletion sweep of a large location takes a while. A location added meanwhile keeps its
/// files from the next batch on: a trigger adds one while the first batch is deleted.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_location_added_during_the_sweep_keeps_its_entries() -> Result<()> {
	let library = Library::new("nested_sweep", false).await?;
	// Paths are swept in order, 256 at a time, so "work" comes in the second batch.
	let bulk = library.docs.join("bulk");
	tokio::fs::create_dir(&bulk).await?;
	for number in 0..300 {
		tokio::fs::write(bulk.join(format!("f{number:03}.txt")), "x").await?;
	}
	let outer = library.add(&library.docs, IndexMode::Shallow, &[]).await?;
	let before = library.tree().await?;
	let (folder, first) = (&before[&library.work()], &before[&bulk.join("f000.txt")]);
	let late = Uuid::new_v4();
	library
		.db()
		.execute_unprepared(&format!(
			"CREATE TRIGGER late_location AFTER DELETE ON entries WHEN old.id = {}
			 BEGIN
				INSERT INTO locations (uuid, device_id, volume_id, entry_id, name, index_mode,
					scan_state, total_file_count, total_byte_size, created_at, updated_at)
				SELECT X'{}', device_id, volume_id, {}, 'late', 'shallow', 'completed', 0, 0,
					created_at, updated_at
				FROM locations;
			 END",
			first.id,
			late.simple(),
			folder.id
		))
		.await?;

	tokio::fs::remove_dir_all(&bulk).await?;
	tokio::fs::remove_dir_all(library.work()).await?;
	library.rescan(outer).await?;

	assert!(library.location(late).await?.is_some(), "nothing was swept");
	assert_eq!(
		library.files().await?,
		names(&ALL),
		"the files of the new location were deleted"
	);
	let after = library.tree().await?;
	let kept = library.work().join("deep").join("c.txt");
	assert_eq!(after[&kept].uuid, before[&kept].uuid);
	library.harness.shutdown().await
}

/// Whether a check for missed changes is requested for a location.
async fn pending(library: &Library, location: Uuid) -> Result<bool> {
	Ok(library
		.db()
		.query_one_raw(Statement::from_sql_and_values(
			DbBackend::Sqlite,
			"SELECT s.pending FROM location_watcher_state s
			 JOIN locations l ON l.id = s.location_id WHERE l.uuid = ?",
			[location.into()],
		))
		.await?
		.context("no watcher state")?
		.try_get_by_index(0)?)
}

/// The watch of the outer location also reports changes in the folder of the inner one. When the
/// disk of the inner one is away, that is the location to check, and the outer one goes on.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_disk_that_is_away_is_reported_for_the_location_that_owns_the_paths() -> Result<()> {
	let library = Library::new("nested_away", true).await?;
	let work = library.work();
	let outer = library.add(&library.docs, IndexMode::Shallow, &[]).await?;
	let inner = library.add(&work, IndexMode::Shallow, &[]).await?;
	wait_watched(&library, &[library.docs.clone(), work.clone()]).await?;
	let watcher = library.harness.core.context.get_fs_watcher().await.unwrap();
	watcher.unwatch_location(inner).await?;
	// The index of the inner location came from a disk that is not mounted.
	library
		.db()
		.execute_raw(Statement::from_sql_and_values(
			DbBackend::Sqlite,
			"UPDATE location_watcher_state SET mounts = ?
			 WHERE location_id = (SELECT id FROM locations WHERE uuid = ?)",
			[
				serde_json::json!({
					"root": {"point": work, "id": null},
					"nested": [],
				})
				.to_string()
				.into(),
				inner.into(),
			],
		))
		.await?;
	library
		.db()
		.execute_unprepared("UPDATE location_watcher_state SET pending = 0")
		.await?;

	let mut number = 0;
	let deadline = tokio::time::Instant::now() + LIMIT;
	while !pending(&library, inner).await? {
		ensure!(
			tokio::time::Instant::now() < deadline,
			"the inner location was not reported"
		);
		tokio::fs::write(work.join(format!("unseen{number}.txt")), "x").await?;
		number += 1;
		tokio::time::sleep(Duration::from_millis(200)).await;
	}
	// The same worker handles this one, after the ones above.
	tokio::fs::write(library.docs.join("seen.txt"), "x").await?;
	library
		.eventually("the outer location goes on", async || {
			Ok(library.files().await?.contains("seen.txt"))
		})
		.await?;
	assert!(
		!pending(&library, outer).await?,
		"reported for the outer one"
	);
	let files = library.files().await?;
	assert!(
		!files.iter().any(|file| file.contains("unseen")),
		"{files:?}"
	);
	library.harness.shutdown().await
}

/// The folder of a location can change without an event for the watcher, as when a scan finds it
/// at a new path. The service that keeps the watches compares the paths and starts the watch
/// again. Both folders exist here, so that nothing else tells that the location moved.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_watch_follows_the_stored_folder_of_a_location() -> Result<()> {
	use wing_core::service::stale;

	let harness = IndexingHarnessBuilder::new("nested_rewatch")
		.enable_recovery()
		.build()
		.await?;
	let library = Library::on(harness).await?;
	let work = library.work();
	let location = library.add(&work, IndexMode::Shallow, &[]).await?;
	wait_watched(&library, std::slice::from_ref(&work)).await?;

	let moved = library.docs.join("job");
	tokio::fs::create_dir_all(moved.join("deep")).await?;
	for file in ["b.txt", "debug.log", "deep/c.txt"] {
		tokio::fs::copy(work.join(file), moved.join(file)).await?;
	}
	library
		.db()
		.execute_raw(Statement::from_sql_and_values(
			DbBackend::Sqlite,
			"UPDATE directory_paths SET path = ?2 || substr(path, length(?1) + 1)
			 WHERE substr(path, 1, length(?1)) = ?1",
			[
				work.to_string_lossy().into_owned().into(),
				moved.to_string_lossy().into_owned().into(),
			],
		))
		.await?;
	assert_eq!(library.folder_of(location).await?, moved);

	// Saving the settings of a location makes the service look at it now.
	let status = stale::status(&library.harness.library, location).await?;
	stale::update(&library.harness.library, location, status.settings).await?;
	let watcher = library.harness.core.context.get_fs_watcher().await.unwrap();
	library
		.eventually("the watch at the new path", async || {
			let paths = watcher.watched_paths().await;
			Ok(paths.contains(&moved) && !paths.contains(&work))
		})
		.await?;
	tokio::fs::write(moved.join("new.txt"), "new").await?;
	library
		.eventually("a new file at the new path", async || {
			Ok(library.files().await?.contains("job/new.txt"))
		})
		.await?;
	library.harness.shutdown().await
}
