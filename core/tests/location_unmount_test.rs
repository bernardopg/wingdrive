//! A location survives when the disk under it goes away (WATCH-009).
//!
//! Each case mounts a real ext4 image on a loop device, indexes a location on it and takes the
//! disk away in a different manner. Mounting needs root, directly or through `sudo -n`. Without
//! either, the cases say so and return, except in CI, where they fail.
//!
//! ```bash
//! cargo test -p wing-core --test location_unmount_test -- --test-threads=1
//! ```

#![cfg(target_os = "linux")]

mod helpers;
#[path = "location_unmount/replaced_disk.rs"]
mod replaced_disk;

use std::{
	collections::BTreeSet,
	future::Future,
	os::unix::fs::MetadataExt,
	path::{Path, PathBuf},
	process::Command,
	time::Duration,
};

use anyhow::{ensure, Context, Result};
use helpers::{IndexingHarness, IndexingHarnessBuilder, LocationHandle, TwoDeviceHarnessBuilder};
use sea_orm::{ColumnTrait, ConnectionTrait, DatabaseConnection, DbBackend, EntityTrait};
use sea_orm::{PaginatorTrait, QueryFilter, Statement};
use uuid::Uuid;
use wing_core::{
	infra::{
		action::LibraryAction,
		db::entities::{entry, location, volume},
	},
	library::Library,
	location::IndexMode,
	ops::tags::{
		apply::{action::ApplyTagsAction, input::ApplyTagsInput},
		create::{action::CreateTagAction, input::CreateTagInput},
	},
	service::Service,
};

/// Long enough for a debounced watcher batch and several recovery passes.
const REACT: Duration = Duration::from_secs(6);
/// Limit for a change that has to happen.
const LIMIT: Duration = Duration::from_secs(90);

fn root_command(args: &[&str]) -> Result<()> {
	// SAFETY: geteuid has no preconditions.
	let mut command = if unsafe { libc::geteuid() } == 0 {
		Command::new(args[0])
	} else {
		let mut sudo = Command::new("sudo");
		sudo.arg("-n").arg(args[0]);
		sudo
	};
	let output = command.args(&args[1..]).output()?;
	ensure!(
		output.status.success(),
		"{args:?}: {}",
		String::from_utf8_lossy(&output.stderr)
	);
	Ok(())
}

/// Whether this machine can mount the disk images. CI has to.
fn can_mount() -> bool {
	if root_command(&["true"]).is_ok() {
		return true;
	}
	assert!(
		std::env::var_os("CI").is_none(),
		"CI must be able to mount loop devices"
	);
	eprintln!("SKIPPED: mounting a disk image needs root or passwordless sudo");
	false
}

/// An ext4 image that can be mounted and unmounted at one place.
struct Disk {
	image: PathBuf,
	mount_point: PathBuf,
	_dir: tempfile::TempDir,
}

impl Disk {
	fn new() -> Result<Self> {
		let dir = tempfile::tempdir()?;
		let mount_point = dir.path().canonicalize()?.join("disk");
		std::fs::create_dir(&mount_point)?;
		Self::at(dir, mount_point)
	}

	fn at(dir: tempfile::TempDir, mount_point: PathBuf) -> Result<Self> {
		Self::sized(dir, mount_point, 16)
	}

	fn sized(dir: tempfile::TempDir, mount_point: PathBuf, mebibytes: u64) -> Result<Self> {
		let image = dir.path().join("disk.img");
		std::fs::File::create(&image)?.set_len(mebibytes << 20)?;
		// SAFETY: neither call has preconditions.
		let (uid, gid) = unsafe { (libc::geteuid(), libc::getegid()) };
		let owner = format!("root_owner={uid}:{gid}");
		let made = Command::new("mkfs.ext4")
			.args(["-q", "-F", "-E", &owner])
			.arg(&image)
			.output()?;
		ensure!(made.status.success(), "mkfs.ext4 failed");
		let disk = Self {
			image,
			mount_point,
			_dir: dir,
		};
		disk.mount()?;
		Ok(disk)
	}

	fn mount(&self) -> Result<()> {
		self.mount_at(&self.mount_point)
	}

	fn mount_at(&self, path: &Path) -> Result<()> {
		root_command(&["mount", "-o", "loop", arg(&self.image), arg(path)])
	}

	/// Unmount like a file manager does: again when a reader still holds the disk.
	fn unmount(&self) -> Result<()> {
		for _ in 0..50 {
			if root_command(&["umount", arg(&self.mount_point)]).is_ok() {
				return Ok(());
			}
			std::thread::sleep(Duration::from_millis(100));
		}
		root_command(&["umount", arg(&self.mount_point)])
	}

	fn unmount_lazily(&self) -> Result<()> {
		root_command(&["umount", "-l", arg(&self.mount_point)])
	}

	/// Change the files on the disk while it is not mounted where the location expects it.
	fn edit_elsewhere(&self, edit: impl FnOnce(&Path) -> Result<()>) -> Result<()> {
		let other = tempfile::tempdir()?;
		self.mount_at(other.path())?;
		let edited = edit(other.path());
		root_command(&["umount", arg(other.path())])?;
		edited
	}
}

impl Drop for Disk {
	fn drop(&mut self) {
		while root_command(&["umount", "-l", arg(&self.mount_point)]).is_ok() {}
	}
}

fn arg(path: &Path) -> &str {
	path.to_str().expect("a UTF-8 path")
}

fn write(root: &Path, files: &[&str]) -> Result<()> {
	for file in files {
		let path = root.join(file);
		std::fs::create_dir_all(path.parent().context("no parent")?)?;
		std::fs::write(path, *file)?;
	}
	Ok(())
}

/// The files a disk holds in every case: at its top, in a folder and in a nested folder.
const FILES: [&str; 4] = [
	"top.txt",
	"album/one.txt",
	"album/two.txt",
	"album/deep/three.txt",
];

async fn harness(name: &str) -> Result<IndexingHarness> {
	IndexingHarnessBuilder::new(name)
		.enable_recovery()
		.build()
		.await
}

/// UUID, name and content of every entry in the library: what tags and peers refer to.
async fn entries(db: &DatabaseConnection) -> Result<BTreeSet<(Option<Uuid>, String)>> {
	Ok(entry::Entity::find()
		.all(db)
		.await?
		.into_iter()
		.map(|row| (row.uuid, row.name))
		.collect())
}

async fn find_location(db: &DatabaseConnection, id: Uuid) -> Result<Option<location::Model>> {
	Ok(location::Entity::find()
		.filter(location::Column::Uuid.eq(id))
		.one(db)
		.await?)
}

async fn has_entry(db: &DatabaseConnection, name: &str) -> Result<bool> {
	Ok(entry::Entity::find()
		.filter(entry::Column::Name.eq(name))
		.count(db)
		.await?
		> 0)
}

async fn eventually<F: Future<Output = Result<bool>>>(
	what: &str,
	mut check: impl FnMut() -> F,
) -> Result<()> {
	tokio::time::timeout(LIMIT, async {
		while !check().await? {
			tokio::time::sleep(Duration::from_millis(200)).await;
		}
		anyhow::Ok(())
	})
	.await
	.with_context(|| format!("timed out: {what}"))?
}

async fn tombstones(db: &DatabaseConnection) -> Result<i64> {
	let row = db
		.query_one_raw(Statement::from_string(
			DbBackend::Sqlite,
			"SELECT COUNT(*) FROM device_state_tombstones",
		))
		.await?
		.context("no count")?;
	Ok(row.try_get_by_index(0)?)
}

/// Fails unless the location, its entries and the sync log are as they were in `before`.
async fn assert_kept(
	db: &DatabaseConnection,
	id: Uuid,
	before: &BTreeSet<(Option<Uuid>, String)>,
) -> Result<()> {
	ensure!(
		find_location(db, id).await?.is_some(),
		"the location was deleted"
	);
	let now = entries(db).await?;
	let lost: Vec<_> = before.difference(&now).collect();
	ensure!(lost.is_empty(), "entries were deleted: {lost:?}");
	ensure!(
		tombstones(db).await? == 0,
		"deletions were published to peers"
	);
	Ok(())
}

async fn tag(harness: &IndexingHarness, entry_id: i32) -> Result<()> {
	tag_all(harness, vec![entry_id]).await
}

async fn tag_all(harness: &IndexingHarness, entry_ids: Vec<i32>) -> Result<()> {
	let actions = harness
		.core
		.context
		.get_action_manager()
		.await
		.context("no action manager")?;
	let tag = CreateTagAction::from_input(CreateTagInput::simple("holiday".into()))
		.map_err(anyhow::Error::msg)?;
	let id = harness.library.id();
	let tag = actions.dispatch_library(Some(id), tag).await?.tag_id;
	let apply = ApplyTagsInput::user_tags_entry(entry_ids, vec![tag]);
	let apply = ApplyTagsAction::from_input(apply).map_err(anyhow::Error::msg)?;
	actions.dispatch_library(Some(id), apply).await?;
	Ok(())
}

async fn count(db: &DatabaseConnection, query: &'static str) -> Result<i64> {
	let row = db
		.query_one_raw(Statement::from_string(DbBackend::Sqlite, query))
		.await?
		.context("no row")?;
	Ok(row.try_get_by_index(0)?)
}

async fn index<'a>(harness: &'a IndexingHarness, path: &Path) -> Result<LocationHandle<'a>> {
	let handle = harness
		.add_and_index_location(path, "Disk", IndexMode::Shallow)
		.await?;
	watched(harness, path, true).await?;
	Ok(handle)
}

/// Waits until the OS watch of `path` is registered, or gone.
async fn watched(harness: &IndexingHarness, path: &Path, expected: bool) -> Result<()> {
	let watcher = harness
		.core
		.context
		.get_fs_watcher()
		.await
		.context("no watcher")?;
	eventually("the watch to follow the disk", || async {
		Ok(watcher.watched_paths().await.iter().any(|p| p == path) == expected)
	})
	.await
}

/// The defect: `umount` deleted the location with its index, tags, class and policies.
#[tokio::test]
async fn an_unmounted_disk_keeps_its_location_and_the_location_catches_up_when_it_returns(
) -> Result<()> {
	if !can_mount() {
		return Ok(());
	}
	let disk = Disk::new()?;
	let root = disk.mount_point.clone();
	write(&root, &FILES)?;
	let harness = harness("unmount").await?;
	let handle = index(&harness, &root).await?;
	let db = harness.library.db().conn();
	let one = entry::Entity::find()
		.filter(entry::Column::Name.eq("one"))
		.one(db)
		.await?
		.context("one.txt is not indexed")?;
	tag(&harness, one.id).await?;
	db.execute_raw(Statement::from_sql_and_values(
		DbBackend::Sqlite,
		"UPDATE locations SET logical_class='cold', job_policies='{\"thumbnail\":{\"enabled\":false}}' WHERE id=?",
		[handle.db_id.into()],
	))
	.await?;
	let before = entries(db).await?;

	disk.unmount()?;
	tokio::time::sleep(REACT).await;

	assert_kept(db, handle.uuid, &before).await?;
	let kept = find_location(db, handle.uuid).await?.context("location")?;
	assert_eq!(kept.logical_class.as_deref(), Some("cold"));
	assert!(kept.job_policies.unwrap().contains("thumbnail"));
	let tags = "SELECT COUNT(*) FROM user_metadata_tag";
	assert_eq!(count(db, tags).await?, 1);
	watched(&harness, &root, false).await?;

	// Files change while the disk is with someone else.
	disk.edit_elsewhere(|path| {
		write(path, &["album/added.txt"])?;
		Ok(std::fs::remove_file(path.join("album/two.txt"))?)
	})?;
	disk.mount()?;
	eventually("the location to catch up", || async {
		Ok(has_entry(db, "added").await? && !has_entry(db, "two").await?)
	})
	.await?;
	assert_eq!(
		entry::Entity::find_by_id(one.id)
			.one(db)
			.await?
			.unwrap()
			.uuid,
		one.uuid
	);
	assert_eq!(count(db, tags).await?, 1);

	// Watching works again, for a new file and for a folder that is really deleted.
	watched(&harness, &root, true).await?;
	write(&root, &["album/live.txt"])?;
	eventually("a new file to be indexed", || has_entry(db, "live")).await?;
	std::fs::remove_dir_all(root.join("album"))?;
	eventually("the deleted folder to leave the index", || async {
		Ok(!has_entry(db, "one").await? && !has_entry(db, "three").await?)
	})
	.await?;
	assert!(has_entry(db, "top").await?);
	assert!(find_location(db, handle.uuid).await?.is_some());
	harness.shutdown().await
}

async fn reindex(library: &std::sync::Arc<Library>, id: Uuid, path: &Path) -> Result<()> {
	use wing_core::{
		domain::addressing::WingPath,
		ops::indexing::{IndexMode, IndexerJob},
	};
	let job = IndexerJob::from_location(id, WingPath::local(path), IndexMode::Shallow);
	let handle = library.jobs().dispatch(job).await?;
	tokio::time::timeout(LIMIT, handle.wait()).await??;
	Ok(())
}

async fn has_active_job(library: &Library) -> Result<bool> {
	use wing_core::infra::job::types::JobStatus;
	let mut active = false;
	for status in [JobStatus::Queued, JobStatus::Running, JobStatus::Paused] {
		active |= !library.jobs().list_jobs(Some(status)).await?.is_empty();
	}
	Ok(active)
}

async fn is_available(db: &DatabaseConnection, id: Uuid) -> Result<bool> {
	use wing_core::domain::{resource::Identifiable, Location};
	let found = Location::from_ids(db, &[id]).await?;
	Ok(found.first().context("no such location")?.is_available)
}

/// Linux gives the mount ID and the device number of a disk that left to the next one, so the two
/// had equal lines in the mount table. A scan that saw the first one start and the second one end
/// then deleted what only the first one has.
#[tokio::test]
async fn a_disk_that_takes_the_place_of_another_during_a_scan_is_noticed() -> Result<()> {
	use wing_core::ops::indexing::presence::Presence;

	if !can_mount() {
		return Ok(());
	}
	let first = Disk::new()?;
	let place = first.mount_point.clone();
	write(&place, &FILES)?;
	let second = Disk::new()?;
	second.unmount()?;
	let harness = IndexingHarnessBuilder::new("disk_swap")
		.disable_watcher()
		.build()
		.await?;
	let on_disk = harness
		.add_and_index_location(&place, "Disk", IndexMode::Shallow)
		.await?;
	let outer = place.parent().context("no parent")?.to_path_buf();
	let around = harness
		.add_and_index_location(&outer, "Outer", IndexMode::Shallow)
		.await?;
	let line = || -> Result<String> {
		let table = std::fs::read_to_string("/proc/self/mountinfo")?;
		let found = table.lines().find(|line| line.contains(arg(&place)));
		Ok(found.context("not mounted")?.to_string())
	};

	// The IDs are free for anyone, so another program can take them now and then.
	let mut equal = 0;
	for _ in 0..5 {
		let mut root = Presence::check(&harness.library, on_disk.uuid, &place).await?;
		let mut inside = Presence::check(&harness.library, around.uuid, &outer).await?;
		root.recheck().await?;
		inside.recheck().await?;
		assert!(!inside.is_away(&place));

		let before = line()?;
		first.unmount()?;
		second.mount_at(&place)?;
		equal += usize::from(line()? == before);
		assert!(root.recheck().await.is_err(), "took it for the first disk");
		inside.recheck().await?;
		assert!(inside.is_away(&place.join("top.txt")), "its files are gone");

		first.unmount()?;
		first.mount()?;
	}
	eprintln!("{equal} of 5 swaps left an equal line in the mount table");
	harness.shutdown().await
}

/// A program still uses the disk, so a lazy unmount hides it and sends the watcher nothing. The
/// folder left behind even has a file in it: a rescan must not take that for the location.
#[tokio::test]
async fn a_rescan_of_the_folder_a_busy_disk_left_behind_deletes_nothing() -> Result<()> {
	if !can_mount() {
		return Ok(());
	}
	let disk = Disk::new()?;
	write(&disk.mount_point, &FILES)?;
	let root = disk.mount_point.join("album");
	let harness = harness("lazy_unmount").await?;
	let handle = index(&harness, &root).await?;
	let db = harness.library.db().conn();
	let before = entries(db).await?;

	let busy = std::fs::File::open(root.join("one.txt"))?;
	disk.unmount_lazily()?;
	write(&root, &["stray.txt"])?;
	let rescan = reindex(&harness.library, handle.uuid, &root).await;
	assert_kept(db, handle.uuid, &before).await?;
	assert!(!has_entry(db, "stray").await?, "indexed the folder below");
	let error = rescan.expect_err("the disk is not there").to_string();
	assert!(error.contains("not available"), "{error}");
	eventually("the location to show as unavailable", || async {
		Ok(!is_available(db, handle.uuid).await?)
	})
	.await?;
	watched(&harness, &root, false).await?;

	drop(busy);
	tokio::time::sleep(REACT).await;
	assert_kept(db, handle.uuid, &before).await?;
	disk.mount()?;
	eventually("the location to be available again", || {
		is_available(db, handle.uuid)
	})
	.await?;
	watched(&harness, &root, true).await?;
	write(&root, &["live.txt"])?;
	eventually("a new file to be indexed", || has_entry(db, "live")).await?;
	assert_kept(db, handle.uuid, &before).await?;
	harness.shutdown().await
}

/// The disk left while nothing was running, and its mount point is an ordinary folder now.
#[tokio::test]
async fn a_library_that_opens_without_the_disk_keeps_the_index_until_it_returns() -> Result<()> {
	if !can_mount() {
		return Ok(());
	}
	let disk = Disk::new()?;
	let root = disk.mount_point.clone();
	write(&root, &FILES)?;
	let harness = harness("absent_at_start").await?;
	let id = index(&harness, &root).await?.uuid;
	let before = entries(harness.library.db().conn()).await?;
	let manager = &harness.core.libraries;
	manager.close_library(harness.library.id()).await?;

	disk.unmount()?;
	write(&root, &["stray.txt"])?;
	disk.edit_elsewhere(|path| write(path, &["added.txt"]))?;
	let library = manager
		.open_library(harness.library.path(), harness.core.context.clone())
		.await?;
	let db = library.db().conn();
	tokio::time::sleep(REACT).await;
	assert_kept(db, id, &before).await?;
	assert!(wing_core::service::stale::trigger(&library, id)
		.await
		.is_err());
	let rescan = reindex(&library, id, &root).await;
	assert_kept(db, id, &before).await?;
	assert!(rescan.is_err());
	assert!(!has_entry(db, "stray").await?);
	watched(&harness, &root, false).await?;

	disk.mount()?;
	eventually("the location to catch up", || has_entry(db, "added")).await?;
	watched(&harness, &root, true).await?;
	assert_kept(db, id, &before).await?;
	drop(library);
	harness.shutdown().await
}

/// The location is a folder on the system disk, with another disk mounted inside it. Its root
/// stays, so only the entries below the mount point are at stake.
#[tokio::test]
async fn a_disk_inside_a_location_keeps_its_entries_while_it_is_away() -> Result<()> {
	if !can_mount() {
		return Ok(());
	}
	let dir = tempfile::tempdir()?;
	let root = dir.path().canonicalize()?.join("location");
	write(&root, &["here.txt", "gone/a.txt"])?;
	let mount_point = root.join("disk");
	std::fs::create_dir(&mount_point)?;
	let disk = Disk::at(dir, mount_point.clone())?;
	write(&mount_point, &FILES)?;
	let harness = harness("nested_disk").await?;
	let handle = index(&harness, &root).await?;
	let db = harness.library.db().conn();
	let on_disk = "SELECT COUNT(*) FROM entry_closure c JOIN directory_paths p
		ON p.entry_id=c.ancestor_id WHERE p.path LIKE '%/location/disk'";
	let before = entries(db).await?;
	let count_before = count(db, on_disk).await?;
	assert!(count_before > FILES.len() as i64);

	disk.unmount()?;
	tokio::time::sleep(REACT).await;
	assert_kept(db, handle.uuid, &before).await?;
	reindex(&harness.library, handle.uuid, &root).await?;
	assert_kept(db, handle.uuid, &before).await?;

	// Automounters remove the mount point, too.
	std::fs::remove_dir(&mount_point)?;
	tokio::time::sleep(REACT).await;
	reindex(&harness.library, handle.uuid, &root).await?;
	assert_kept(db, handle.uuid, &before).await?;
	assert_eq!(count(db, on_disk).await?, count_before);

	// The rest of the location goes on.
	std::fs::remove_dir_all(root.join("gone"))?;
	write(&root, &["new.txt"])?;
	eventually("the location to follow the system disk", || async {
		Ok(has_entry(db, "new").await? && !has_entry(db, "gone").await?)
	})
	.await?;
	assert_eq!(count(db, on_disk).await?, count_before);

	disk.edit_elsewhere(|path| {
		write(path, &["album/added.txt"])?;
		Ok(std::fs::remove_file(path.join("album/two.txt"))?)
	})?;
	std::fs::create_dir_all(&mount_point)?;
	disk.mount()?;
	eventually("the entries of the disk to catch up", || async {
		Ok(has_entry(db, "added").await? && !has_entry(db, "two").await?)
	})
	.await?;
	write(&mount_point, &["album/live.txt"])?;
	eventually("the disk to be watched again", || has_entry(db, "live")).await?;
	harness.shutdown().await
}

/// Forgets which disks the locations were indexed from, as a library from before WATCH-009 never
/// knew. The volume row can point at the system disk, when it was resolved without the disk.
async fn forget_disks(db: &DatabaseConnection) -> Result<()> {
	db.execute_unprepared(
		"UPDATE location_watcher_state SET mounts = NULL;
		 UPDATE volumes SET mount_point = '/' WHERE id IN (SELECT volume_id FROM locations);",
	)
	.await?;
	Ok(())
}

/// INDEX-017: a disk inside a location left before any scan put it on record, so its files looked
/// deleted. The folder left behind still tells: it is not the one that was indexed. The case of an
/// ordinary folder number is a bind mount here, and every top folder of XFS and Btrfs elsewhere.
#[tokio::test]
async fn a_disk_that_was_never_on_record_keeps_its_entries_while_it_is_away() -> Result<()> {
	if !can_mount() {
		return Ok(());
	}
	for top_folder in [true, false] {
		let disk = Disk::new()?;
		write(&disk.mount_point, &FILES)?;
		let outer = tempfile::tempdir()?;
		let root = outer.path().canonicalize()?.join("location");
		write(&root, &["here.txt", "gone/a.txt"])?;
		let point = root.join("disk");
		std::fs::create_dir(&point)?;
		let shown = match top_folder {
			true => disk.mount_point.clone(),
			false => disk.mount_point.join("album"),
		};
		let mount = || root_command(&["mount", "--bind", arg(&shown), arg(&point)]);
		mount()?;
		let harness = IndexingHarnessBuilder::new("never_on_record")
			.disable_watcher()
			.build()
			.await?;
		let handle = harness
			.add_and_index_location(&root, "Disk", IndexMode::Shallow)
			.await?;
		let db = harness.library.db().conn();
		let before = entries(db).await?;
		assert!(has_entry(db, "three").await?);
		root_command(&["umount", arg(&point)])?;

		// Every disk counts its inodes from the start, so a new file on this one can have the
		// number of a file on the other. It is not that file, and tells nothing about the disk.
		tokio::time::sleep(Duration::from_millis(1100)).await;
		write(&root, &["twin.txt"])?;
		db.execute_raw(Statement::from_sql_and_values(
			DbBackend::Sqlite,
			"UPDATE entries SET inode = ? WHERE name = 'three'",
			[(root.join("twin.txt").metadata()?.ino() as i64).into()],
		))
		.await?;

		let left_behind: &[&str] = match top_folder {
			true => &["empty", "a stray file", "removed"],
			// Nothing but its emptiness tells such a folder from one that was created again.
			false => &["empty"],
		};
		for &left_behind in left_behind {
			match left_behind {
				"a stray file" => write(&point, &["stray.txt"])?,
				"removed" => std::fs::remove_dir_all(&point)?,
				_ => {}
			}
			forget_disks(db).await?;
			// Twice, because the first scan must not take the folder for the indexed one.
			for scan in 1..=2 {
				reindex(&harness.library, handle.uuid, &root).await?;
				assert_kept(db, handle.uuid, &before)
					.await
					.with_context(|| format!("top: {top_folder}, {left_behind}, scan {scan}"))?;
			}
		}

		assert!(has_entry(db, "twin").await?);

		// The rest of the location goes on, and so does the disk when it is back.
		std::fs::remove_dir_all(root.join("gone"))?;
		write(&root, &["new.txt"])?;
		reindex(&harness.library, handle.uuid, &root).await?;
		assert!(has_entry(db, "new").await? && !has_entry(db, "gone").await?);
		assert!(has_entry(db, "three").await?);
		std::fs::create_dir_all(&point)?;
		mount()?;
		std::fs::remove_file(shown.join(match top_folder {
			true => "album/two.txt",
			false => "two.txt",
		}))?;
		reindex(&harness.library, handle.uuid, &root).await?;
		let now = entries(db).await?;
		let lost: BTreeSet<_> = before.difference(&now).map(|(_, name)| name).collect();
		let expected = ["a", "gone", "two"].map(String::from);
		assert_eq!(lost, expected.iter().collect(), "top: {top_folder}");
		root_command(&["umount", arg(&point)])?;
		harness.shutdown().await?;
	}
	Ok(())
}

/// INDEX-017: a watch that starts while the disk is away saw the system disk, and put it on record
/// for a location that had none. The disk of the location was "another disk" from then on.
#[tokio::test]
async fn a_watch_that_starts_without_the_disk_puts_no_other_on_record() -> Result<()> {
	if !can_mount() {
		return Ok(());
	}
	let disk = Disk::new()?;
	let root = disk.mount_point.clone();
	write(&root, &FILES)?;
	let harness = harness("first_record").await?;
	let id = index(&harness, &root).await?.uuid;
	let db = harness.library.db().conn();
	let before = entries(db).await?;
	forget_disks(db).await?;
	let manager = &harness.core.libraries;
	manager.close_library(harness.library.id()).await?;

	disk.unmount()?;
	disk.edit_elsewhere(|path| write(path, &["added.txt"]))?;
	let library = manager
		.open_library(harness.library.path(), harness.core.context.clone())
		.await?;
	let db = library.db().conn();
	tokio::time::sleep(REACT).await;
	assert_kept(db, id, &before).await?;

	disk.mount()?;
	eventually("the location to catch up", || has_entry(db, "added")).await?;
	watched(&harness, &root, true).await?;
	assert!(is_available(db, id).await?);
	assert_kept(db, id, &before).await?;
	drop(library);
	harness.shutdown().await
}

/// A location without a record gets one as soon as its watch starts, when the folder is the one
/// that was indexed.
#[tokio::test]
async fn a_watch_that_starts_with_the_disk_puts_it_on_record() -> Result<()> {
	if !can_mount() {
		return Ok(());
	}
	let disk = Disk::new()?;
	let root = disk.mount_point.clone();
	write(&root, &FILES)?;
	// Nothing else scans the location meanwhile.
	let harness = IndexingHarnessBuilder::new("record_on_watch")
		.build()
		.await?;
	let handle = index(&harness, &root).await?;
	let db = harness.library.db().conn();
	forget_disks(db).await?;
	let context = &harness.core.context;
	let watcher = context.get_fs_watcher().await.context("no watcher")?;
	let mut watches = watcher.watched_locations().await;
	watches.retain(|location| location.id == handle.uuid);
	watcher.unwatch_location(handle.uuid).await?;
	watched(&harness, &root, false).await?;
	watcher
		.watch_location(watches.pop().context("not watched")?)
		.await?;
	let recorded = "SELECT COUNT(*) FROM location_watcher_state WHERE mounts IS NOT NULL";
	eventually("the disk to be on record", || async {
		Ok(count(db, recorded).await? == 1)
	})
	.await?;
	disk.unmount()?;
	let error = reindex(&harness.library, handle.uuid, &root)
		.await
		.unwrap_err();
	assert!(error.to_string().contains("is not mounted"), "{error}");
	harness.shutdown().await
}

/// A location on its own disk, inside a location on the system disk (INDEX-008). The outer
/// one never judges the entries of the inner one, and neither loses anything while the disk
/// is away, whatever is left of its mount point.
#[tokio::test]
async fn a_location_on_its_own_disk_inside_another_survives_an_unmount() -> Result<()> {
	if !can_mount() {
		return Ok(());
	}
	let dir = tempfile::tempdir()?;
	let root = dir.path().canonicalize()?.join("location");
	write(&root, &["here.txt", "gone/a.txt"])?;
	let mount_point = root.join("disk");
	std::fs::create_dir(&mount_point)?;
	let harness = harness("nested_location_disk").await?;
	// The outer location only knows the empty mount point.
	let outer = index(&harness, &root).await?;
	let disk = Disk::at(dir, mount_point.clone())?;
	write(&mount_point, &FILES)?;
	harness.core.volumes.refresh_volumes().await?;
	let inner = index(&harness, &mount_point).await?;
	let db = harness.library.db().conn();
	assert_eq!(count(db, DUPLICATES).await?, 0);
	let one = entry::Entity::find()
		.filter(entry::Column::Name.eq("one"))
		.one(db)
		.await?
		.context("one.txt is not indexed")?;
	tag(&harness, one.id).await?;
	let tags = "SELECT COUNT(*) FROM user_metadata_tag t
		JOIN user_metadata m ON m.id=t.user_metadata_id
		JOIN entries e ON e.uuid=m.entry_uuid WHERE e.name='one'";
	let before = entries(db).await?;
	let attached = "SELECT COUNT(*) FROM entry_closure c JOIN directory_paths p
		ON p.entry_id=c.descendant_id WHERE c.depth=1 AND p.path LIKE '%/location/disk'";

	disk.unmount()?;
	tokio::time::sleep(REACT).await;
	assert_kept(db, inner.uuid, &before).await?;
	reindex(&harness.library, outer.uuid, &root).await?;
	// A scan of the folder by the outer location is handed to the inner one, which refuses.
	let handed = reindex(&harness.library, outer.uuid, &mount_point).await;
	assert!(handed.is_err(), "scanned the empty mount point");
	assert_kept(db, inner.uuid, &before).await?;
	assert!(!is_available(db, inner.uuid).await?);
	assert!(is_available(db, outer.uuid).await?);

	// Automounters remove the mount point, too.
	std::fs::remove_dir(&mount_point)?;
	tokio::time::sleep(REACT).await;
	reindex(&harness.library, outer.uuid, &root).await?;
	assert_kept(db, inner.uuid, &before).await?;
	assert_eq!(count(db, attached).await?, 1, "the inner tree was detached");
	assert_eq!(count(db, tags).await?, 1);

	// The outer location goes on.
	std::fs::remove_dir_all(root.join("gone"))?;
	write(&root, &["new.txt"])?;
	eventually("the outer location to follow the system disk", || async {
		Ok(has_entry(db, "new").await? && !has_entry(db, "gone").await?)
	})
	.await?;

	disk.edit_elsewhere(|path| {
		write(path, &["album/added.txt"])?;
		Ok(std::fs::remove_file(path.join("album/two.txt"))?)
	})?;
	std::fs::create_dir_all(&mount_point)?;
	disk.mount()?;
	eventually("the inner location to catch up", || async {
		Ok(has_entry(db, "added").await? && !has_entry(db, "two").await?)
	})
	.await?;
	watched(&harness, &mount_point, true).await?;
	write(&mount_point, &["album/live.txt"])?;
	write(&root, &["outside.txt"])?;
	eventually("both locations to be watched", || async {
		Ok(has_entry(db, "live").await? && has_entry(db, "outside").await?)
	})
	.await?;
	assert_eq!(count(db, DUPLICATES).await?, 0);
	assert_eq!(count(db, tags).await?, 1);
	harness.shutdown().await
}

/// Folders with more than one entry.
const DUPLICATES: &str =
	"SELECT COUNT(*) FROM (SELECT path FROM directory_paths GROUP BY path HAVING COUNT(*)>1)";

/// The inner location is removed while its disk is away. Its entries stay with the outer
/// one, which must not take the empty folder for deleted files.
#[tokio::test]
async fn an_outer_location_takes_over_the_entries_of_a_disk_that_is_away() -> Result<()> {
	use wing_core::ops::locations::remove::action::{LocationRemoveAction, LocationRemoveInput};

	if !can_mount() {
		return Ok(());
	}
	let dir = tempfile::tempdir()?;
	let root = dir.path().canonicalize()?.join("location");
	write(&root, &["here.txt"])?;
	let mount_point = root.join("disk");
	std::fs::create_dir(&mount_point)?;
	let harness = harness("nested_location_handover").await?;
	let outer = index(&harness, &root).await?;
	let disk = Disk::at(dir, mount_point.clone())?;
	write(&mount_point, &FILES)?;
	harness.core.volumes.refresh_volumes().await?;
	let inner = index(&harness, &mount_point).await?;
	let db = harness.library.db().conn();
	let before = entries(db).await?;

	disk.unmount()?;
	tokio::time::sleep(REACT).await;
	let input = LocationRemoveInput {
		location_id: inner.uuid,
	};
	LocationRemoveAction::new(input)
		.execute(harness.library.clone(), harness.core.context.clone())
		.await?;
	assert!(find_location(db, inner.uuid).await?.is_none());
	tokio::time::sleep(REACT).await;
	reindex(&harness.library, outer.uuid, &root).await?;
	reindex(&harness.library, outer.uuid, &mount_point).await?;
	let kept = entries(db).await?;
	assert_eq!(kept, before, "entries of the disk were deleted");

	disk.edit_elsewhere(|path| write(path, &["album/added.txt"]))?;
	disk.mount()?;
	eventually("the outer location to catch up", || has_entry(db, "added")).await?;
	write(&mount_point, &["album/live.txt"])?;
	eventually("the disk to be watched again", || has_entry(db, "live")).await?;
	harness.shutdown().await
}

/// A disk pulled out while mounted: the mount is still there and every read fails.
#[tokio::test]
async fn a_disk_that_fails_to_read_deletes_nothing() -> Result<()> {
	if !can_mount() {
		return Ok(());
	}
	let disk = Disk::new()?;
	let root = disk.mount_point.clone();
	write(&root, &FILES)?;
	// The journal keeps fresh changes in memory, where they outlive the disk.
	disk.unmount()?;
	disk.mount()?;
	let harness = harness("dead_disk").await?;
	let handle = index(&harness, &root).await?;
	let db = harness.library.db().conn();
	let before = entries(db).await?;

	root_command(&["sync"])?;
	std::fs::File::options()
		.write(true)
		.open(&disk.image)?
		.set_len(0)?;
	root_command(&["sh", "-c", "echo 3 > /proc/sys/vm/drop_caches"])?;
	assert!(
		!matches!(
			std::fs::read_dir(&root).map(|mut dir| dir.next()),
			Ok(Some(Ok(_)))
		),
		"the disk should not answer"
	);
	let rescan = reindex(&harness.library, handle.uuid, &root).await;
	assert_kept(db, handle.uuid, &before).await?;
	assert!(rescan.is_err());
	disk.unmount_lazily()?;
	tokio::time::sleep(REACT).await;
	assert_kept(db, handle.uuid, &before).await?;
	harness.shutdown().await
}

/// A scan that finds nothing deletes the entries of the files that are gone (INDEX-015), and an
/// empty mount point has none either. With the disk on record the scan does not even start. A
/// location from before the disks were saved, or added before its disk was detected, has no
/// record, so nothing may be deleted until its own folder is there again.
#[tokio::test]
async fn an_empty_mount_point_never_empties_a_location() -> Result<()> {
	if !can_mount() {
		return Ok(());
	}
	let disk = Disk::new()?;
	let root = disk.mount_point.clone();
	write(&root, &FILES)?;
	let harness = IndexingHarnessBuilder::new("empty_mount_point")
		.disable_watcher()
		.build()
		.await?;
	let handle = harness
		.add_and_index_location(&root, "Disk", IndexMode::Shallow)
		.await?;
	let db = harness.library.db().conn();
	let before = entries(db).await?;

	disk.unmount()?;
	assert_eq!(std::fs::read_dir(&root)?.count(), 0);
	for recorded in [true, false] {
		if !recorded {
			db.execute_unprepared(
				"UPDATE location_watcher_state SET mounts = NULL;
				 UPDATE volumes SET mount_point = '/'
				 WHERE id IN (SELECT volume_id FROM locations);",
			)
			.await?;
		}
		// The check for changes made offline has rules of its own for when it starts.
		let check = wing_core::service::stale::trigger(&harness.library, handle.uuid).await;
		assert_eq!(check.is_err(), recorded, "{check:?}");
		eventually("the check to end", || async {
			Ok(!has_active_job(&harness.library).await?)
		})
		.await?;
		assert_kept(db, handle.uuid, &before).await?;
		// Twice, because the first scan must not take the empty folder for the location.
		for _ in 0..2 {
			let rescan = reindex(&harness.library, handle.uuid, &root).await;
			assert_kept(db, handle.uuid, &before).await?;
			assert!(rescan.is_err(), "recorded: {recorded}");
		}
	}

	disk.mount()?;
	reindex(&harness.library, handle.uuid, &root).await?;
	assert_kept(db, handle.uuid, &before).await?;
	// Now the files are really deleted. mkfs gave one folder to root alone.
	root_command(&["rmdir", arg(&root.join("lost+found"))])?;
	for entry in std::fs::read_dir(&root)? {
		let path = entry?.path();
		match path.is_dir() {
			true => std::fs::remove_dir_all(path)?,
			false => std::fs::remove_file(path)?,
		}
	}
	reindex(&harness.library, handle.uuid, &root).await?;
	assert_eq!(entries(db).await?.len(), 1, "only the root folder stays");
	harness.shutdown().await
}

/// Formats such as exFAT number their folders anew with each mount. The identity file that
/// WingDrive keeps on external disks still tells that the folder is the one that was indexed, for
/// the root of the location. A folder inside it could belong to another disk.
#[tokio::test]
async fn the_identity_of_a_disk_proves_that_its_empty_folder_was_emptied() -> Result<()> {
	if !can_mount() {
		return Ok(());
	}
	let disk = Disk::new()?;
	write(&disk.mount_point, &FILES)?;
	let identity = wing_core::domain::volume::WingDriveVolumeId {
		id: Uuid::new_v4(),
		created: wing_core::timestamp::Timestamp::now(),
		device_name: None,
		volume_name: "disk".into(),
		device_id: Uuid::new_v4(),
		library_id: Uuid::nil(),
	};
	std::fs::write(
		wing_core::branding::volume_id_file(&disk.mount_point),
		serde_json::to_vec(&identity)?,
	)?;
	let root = disk.mount_point.join("album");
	let harness = IndexingHarnessBuilder::new("disk_identity")
		.disable_watcher()
		.build()
		.await?;
	let handle = harness
		.add_and_index_location(&root, "Album", IndexMode::Shallow)
		.await?;
	let db = harness.library.db().conn();
	assert!(has_entry(db, "three").await?);
	db.execute_unprepared("UPDATE entries SET inode = inode + 1 WHERE kind = 1")
		.await?;

	std::fs::remove_file(root.join("deep").join("three.txt"))?;
	let error = reindex(&harness.library, handle.uuid, &root.join("deep"))
		.await
		.unwrap_err();
	assert!(error.to_string().contains("is empty"), "{error}");
	assert!(has_entry(db, "three").await?);

	std::fs::remove_dir_all(root.join("deep"))?;
	std::fs::remove_file(root.join("one.txt"))?;
	std::fs::remove_file(root.join("two.txt"))?;
	reindex(&harness.library, handle.uuid, &root).await?;
	assert_eq!(entries(db).await?.len(), 1, "only the root folder stays");
	harness.shutdown().await
}

/// Two external disks with the same name take turns at one mount point.
#[tokio::test]
async fn another_disk_at_the_same_mount_point_is_not_the_location() -> Result<()> {
	if !can_mount() {
		return Ok(());
	}
	let mount_point = PathBuf::from(format!("/media/wing-test-{}", Uuid::new_v4()));
	root_command(&["mkdir", "-p", arg(&mount_point)])?;
	let first = Disk::at(tempfile::tempdir()?, mount_point.clone())?;
	write(&mount_point, &FILES)?;
	let harness = harness("swapped_disk").await?;
	let volumes = &harness.core.volumes;
	let detected = |fingerprint: Option<String>| {
		let mount_point = mount_point.clone();
		async move {
			let found = volumes.volume_for_path(&mount_point).await;
			Ok(found.is_some_and(|volume| {
				volume.mount_point == mount_point
					&& fingerprint.as_ref() != Some(&volume.fingerprint.0)
			}))
		}
	};
	eventually("the disk to be detected", || detected(None)).await?;
	let handle = index(&harness, &mount_point).await?;
	let db = harness.library.db().conn();
	let before = entries(db).await?;
	let fingerprint = volumes
		.volume_for_path(&mount_point)
		.await
		.context("no volume")?
		.fingerprint
		.0;

	first.unmount()?;
	let second = Disk::at(tempfile::tempdir()?, mount_point.clone())?;
	write(&mount_point, &["other.txt"])?;
	eventually("the other disk to be detected", || {
		detected(Some(fingerprint.clone()))
	})
	.await?;
	let rescan = reindex(&harness.library, handle.uuid, &mount_point).await;
	assert_kept(db, handle.uuid, &before).await?;
	let error = rescan.expect_err("it is another disk").to_string();
	assert!(error.contains("another disk"), "{error}");
	assert!(!has_entry(db, "other").await?);

	second.unmount()?;
	drop(second);
	first.mount()?;
	watched(&harness, &mount_point, true).await?;
	write(&mount_point, &["live.txt"])?;
	eventually("the first disk to be watched again", || {
		has_entry(db, "live")
	})
	.await?;
	assert_kept(db, handle.uuid, &before).await?;
	let closed = harness.shutdown().await;
	first.unmount()?;
	root_command(&["rmdir", arg(&mount_point)])?;
	closed
}

/// The defect of VOL-007: an internal disk has no identity file, so another one mounted at the same
/// place counted as the first. Its index left within seconds, and the tags with it.
#[tokio::test]
async fn another_internal_disk_at_the_same_mount_point_never_takes_over() -> Result<()> {
	use wing_core::volume::types::VolumeType;

	if !can_mount() {
		return Ok(());
	}
	let first = Disk::new()?;
	let mount_point = first.mount_point.clone();
	write(&mount_point, &FILES)?;
	let harness = harness("swapped_internal_disk").await?;
	let volumes = &harness.core.volumes;
	let volume = volumes
		.volume_holding(&mount_point)
		.await
		.context("no volume")?;
	assert_eq!(volume.volume_type, VolumeType::Secondary);
	let handle = index(&harness, &mount_point).await?;
	let db = harness.library.db().conn();
	let one = entry::Entity::find()
		.filter(entry::Column::Name.eq("one"))
		.one(db)
		.await?
		.context("one.txt is not indexed")?;
	tag(&harness, one.id).await?;
	let tags = "SELECT COUNT(*) FROM user_metadata_tag t
		JOIN user_metadata m ON m.id=t.user_metadata_id
		JOIN entries e ON e.uuid=m.entry_uuid WHERE e.name='one'";
	assert_eq!(count(db, tags).await?, 1);
	let before = entries(db).await?;
	let row = volume_of(db, handle.uuid).await?;
	assert_eq!(row.fingerprint, volume.fingerprint.0);

	first.unmount()?;
	let second = Disk::at(tempfile::tempdir()?, mount_point.clone())?;
	write(&mount_point, &["other.txt"])?;
	volumes.refresh_volumes().await?;
	tokio::time::sleep(REACT).await;
	let rescan = reindex(&harness.library, handle.uuid, &mount_point).await;
	assert_kept(db, handle.uuid, &before).await?;
	assert_eq!(count(db, tags).await?, 1);
	let error = rescan.expect_err("it is another disk").to_string();
	assert!(error.contains("another disk"), "{error}");
	assert!(!has_entry(db, "other").await?);
	let there = volumes.volume_holding(&mount_point).await;
	let there = there.context("the other disk has no volume")?;
	assert_ne!(there.fingerprint, volume.fingerprint);
	assert_eq!(volume_of(db, handle.uuid).await?.uuid, row.uuid);

	// The first disk is still the same volume, and it brings its location to another folder.
	let elsewhere = tempfile::tempdir()?;
	let elsewhere = elsewhere.path().canonicalize()?;
	first.mount_at(&elsewhere)?;
	eventually("the location to follow its disk", || async {
		volumes.refresh_volumes().await?;
		Ok(volume_of(db, handle.uuid).await?.mount_point.as_deref() == elsewhere.to_str())
	})
	.await?;
	watched(&harness, &elsewhere, true).await?;
	write(&elsewhere, &["live.txt"])?;
	eventually("the first disk to be watched again", || {
		has_entry(db, "live")
	})
	.await?;
	assert_kept(db, handle.uuid, &before).await?;
	assert_eq!(count(db, tags).await?, 1);
	assert_eq!(volume_of(db, handle.uuid).await?.uuid, row.uuid);
	let closed = harness.shutdown().await;
	root_command(&["umount", "-l", arg(&elsewhere)])?;
	drop(second);
	closed
}

/// Gives a closed library the form in which 3.20.0 left it: internal disks named by their mount
/// point, and a record of the disks of a location that names only places.
async fn age(db: &DatabaseConnection, volume: &volume::Model) -> Result<()> {
	use wing_core::volume::VolumeFingerprint;

	let place = volume.mount_point.as_deref().context("no mount point")?;
	let by_place = VolumeFingerprint::from_primary_volume(place.as_ref(), volume.device_id);
	for statement in [
		"DELETE FROM seaql_migrations WHERE version='m20261229_000006_volume_identity'".to_string(),
		format!(
			"UPDATE volumes SET fingerprint='{by_place}' WHERE id={}",
			volume.id
		),
		format!(
			"UPDATE location_watcher_state
			 SET mounts='{{\"root\":{{\"point\":\"{place}\",\"id\":null}},\"nested\":[]}}'"
		),
	] {
		db.execute_unprepared(&statement).await?;
	}
	Ok(())
}

/// An update to this version finds the internal disks of the library again, with their locations
/// and tags. When another disk took the place while the update was installed, it gets nothing.
#[tokio::test]
async fn a_library_of_3_20_0_keeps_its_internal_disk_and_gives_it_to_no_other() -> Result<()> {
	if !can_mount() {
		return Ok(());
	}
	for is_swapped in [false, true] {
		let disk = Disk::new()?;
		let root = disk.mount_point.clone();
		write(&root, &FILES)?;
		let harness = harness(&format!("upgrade_{is_swapped}")).await?;
		let handle = index(&harness, &root).await?;
		let db = harness.library.db().conn();
		let one = entry::Entity::find()
			.filter(entry::Column::Name.eq("one"))
			.one(db)
			.await?
			.context("one.txt is not indexed")?;
		tag(&harness, one.id).await?;
		let before = entries(db).await?;
		let row = volume_of(db, handle.uuid).await?;
		let volumes = count(db, "SELECT COUNT(*) FROM volumes").await?;
		age(db, &row).await?;
		let id = handle.uuid;
		let manager = &harness.core.libraries;
		manager.close_library(harness.library.id()).await?;

		let mut other = None;
		if is_swapped {
			disk.unmount()?;
			// Another size, which is all that a row without a known disk can tell.
			other = Some(Disk::sized(tempfile::tempdir()?, root.clone(), 48)?);
			write(&root, &["other.txt"])?;
			harness.core.volumes.refresh_volumes().await?;
		}
		let library = manager
			.open_library(harness.library.path(), harness.core.context.clone())
			.await?;
		let db = library.db().conn();
		let there = harness.core.volumes.volume_holding(&root).await;
		let there = there.context("no volume")?;
		let updated = volume_of(db, id).await?;
		assert_eq!(updated.uuid, row.uuid);
		assert_eq!(updated.fingerprint == there.fingerprint.0, !is_swapped);
		tokio::time::sleep(REACT).await;
		let rescan = reindex(&library, id, &root).await;
		assert_kept(db, id, &before).await?;
		let tags = "SELECT COUNT(*) FROM user_metadata_tag";
		assert_eq!(count(db, tags).await?, 1);
		if is_swapped {
			let error = rescan.expect_err("it is another disk").to_string();
			assert!(error.contains("another disk"), "{error}");
			assert!(!has_entry(db, "other").await?);
		} else {
			rescan?;
			let rows = count(db, "SELECT COUNT(*) FROM volumes").await?;
			assert_eq!(rows, volumes, "the disk got a second row");
			watched(&harness, &root, true).await?;
			write(&root, &["live.txt"])?;
			eventually("a new file to be indexed", || has_entry(db, "live")).await?;
		}
		drop(library);
		harness.shutdown().await?;
		drop(other);
	}
	Ok(())
}

/// The volume that a location belongs to.
async fn volume_of(db: &DatabaseConnection, id: Uuid) -> Result<volume::Model> {
	let location = find_location(db, id).await?.context("no location")?;
	volume::Entity::find_by_id(location.volume_id.context("no volume")?)
		.one(db)
		.await?
		.context("no volume row")
}

/// Only the user removes a location. Its folder can be renamed, and come back, or be deleted.
#[tokio::test]
async fn a_renamed_or_deleted_root_folder_keeps_the_location() -> Result<()> {
	let dir = tempfile::tempdir()?;
	let root = dir.path().canonicalize()?.join("photos");
	write(&root, &FILES)?;
	let harness = harness("root_folder").await?;
	let handle = index(&harness, &root).await?;
	let db = harness.library.db().conn();
	let before = entries(db).await?;

	let renamed = root.with_file_name("photos 2026");
	std::fs::rename(&root, &renamed)?;
	tokio::time::sleep(REACT).await;
	assert_kept(db, handle.uuid, &before).await?;
	watched(&harness, &root, false).await?;
	assert!(!is_available(db, handle.uuid).await?);

	write(&renamed, &["added.txt"])?;
	std::fs::rename(&renamed, &root)?;
	eventually("the location to catch up", || has_entry(db, "added")).await?;
	assert_kept(db, handle.uuid, &before).await?;

	watched(&harness, &root, true).await?;
	std::fs::remove_dir_all(&root)?;
	tokio::time::sleep(REACT).await;
	let kept = find_location(db, handle.uuid).await?;
	let entry_id = kept.context("the location was deleted")?.entry_id;
	let root_entry = entry::Entity::find_by_id(entry_id.context("no root")?);
	assert!(root_entry.one(db).await?.is_some());
	harness.shutdown().await
}

/// The deletions went to paired devices as well.
#[tokio::test]
async fn a_paired_device_keeps_the_entries_of_an_unmounted_disk() -> Result<()> {
	if !can_mount() {
		return Ok(());
	}
	let disk = Disk::new()?;
	let root = disk.mount_point.clone();
	write(&root, &FILES)?;
	let harness = TwoDeviceHarnessBuilder::new("unmount_peer")
		.await?
		.build()
		.await?;
	harness.core_alice.services.fs_watcher.start().await?;
	harness.core_alice.volumes.refresh_volumes().await?;
	let id = harness
		.add_and_index_location_alice(arg(&root), "disk")
		.await?;
	harness.wait_for_sync(LIMIT).await?;
	let alice = harness.library_alice.db().conn();
	let bob = harness.library_bob.db().conn();
	let watcher = &harness.core_alice.services.fs_watcher;
	eventually("the watch to be registered", || async {
		Ok(watcher.watched_paths().await.contains(&root))
	})
	.await?;
	let before = entries(alice).await?;
	assert_eq!(entries(bob).await?, before);

	disk.unmount()?;
	tokio::time::sleep(REACT).await;
	assert_kept(alice, id, &before).await?;
	assert_kept(bob, id, &before).await?;

	// A deletion that did happen still reaches the peer.
	disk.mount()?;
	eventually("the disk to be watched again", || async {
		Ok(watcher.watched_paths().await.contains(&root))
	})
	.await?;
	std::fs::remove_dir_all(root.join("album"))?;
	for db in [alice, bob] {
		eventually("the deleted folder to leave both devices", || async {
			Ok(!has_entry(db, "one").await? && !has_entry(db, "album").await?)
		})
		.await?;
		assert!(has_entry(db, "top").await?);
		assert!(find_location(db, id).await?.is_some());
	}
	Ok(())
}
