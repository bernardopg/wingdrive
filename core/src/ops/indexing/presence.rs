//! # Presence of the disk under a location
//!
//! A missing file means nothing while its disk is away. An unmounted disk leaves an empty folder,
//! a pulled one leaves a mount that fails or reads as empty, and a share that dropped answers
//! late or never. All of them look like deleted files to a scan. [`Presence`] decides, before
//! anything leaves the index, whether the disks the index was read from are still there.

use std::{
	collections::{HashMap, HashSet},
	io,
	path::{Path, PathBuf},
	sync::LazyLock,
	time::{Duration, Instant},
};

use anyhow::{Context, Result};
use sea_orm::{ConnectionTrait, DatabaseConnection, DbBackend, FromQueryResult, Statement};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{
	domain::volume::WingDriveVolumeId,
	library::Library,
	volume::mounts::{is_system_root, Mount, MountTable},
};

use super::{change_detection::handler::is_missing, database_storage::DatabaseStorage};

/// How long the root folder may take to answer. A sleeping hard disk needs several seconds, and a
/// share whose server left can block for good.
const ANSWER_LIMIT: Duration = Duration::from_secs(30);

/// The root folder of a location cannot be trusted to show what it holds.
#[derive(Debug, thiserror::Error)]
#[error("{} is not available: {reason}. Its index was kept", .root.display())]
pub struct Unavailable {
	pub root: PathBuf,
	/// Where another disk is mounted than the one the index came from. Its owner can say that it
	/// holds the same files, see [`replace`](crate::location::replace).
	pub another_at: Option<PathBuf>,
	reason: String,
}

/// A disk an index was read from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Disk {
	point: PathBuf,
	/// From the identity file WingDrive keeps on external volumes, because two of them can take
	/// turns at one mount point.
	id: Option<Uuid>,
	/// See [`MountTable::filesystem_id`]. Internal disks have no identity file, and they can take
	/// turns too.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	filesystem: Option<String>,
}

impl Disk {
	/// The disk of a mount, with every name it has.
	fn of(table: &MountTable, mount: &Mount) -> Self {
		Self {
			point: mount.point.clone(),
			// Only local disks carry the file, and asking a share can take forever.
			id: mount
				.is_local_disk
				.then(|| volume_id(&mount.point))
				.flatten(),
			filesystem: table.filesystem_id(mount),
		}
	}

	/// Whether the disk seen at the same mount point is this one.
	fn is(&self, seen: &Disk) -> bool {
		// A snapshot of the system can be older than the identity file on it.
		let is_place = is_system_root(&self.point);
		self.point == seen.point
			&& (is_place
				|| match (&self.id, &seen.id, &self.filesystem, &seen.filesystem) {
					(Some(known), Some(seen), ..) => known == seen,
					// The identity file was added or deleted since. The filesystem stayed.
					(_, _, Some(known), Some(seen)) => known == seen,
					_ => !self.is_named(),
				})
	}

	/// Whether anything but its mount point says which disk this is.
	fn is_named(&self) -> bool {
		self.id.is_some() || self.filesystem.is_some()
	}
}

/// The disks an index was read from, saved in `location_watcher_state.mounts`.
#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
struct IndexedDisks {
	/// Holds the root folder of the location.
	root: Disk,
	/// Mounted on indexed folders inside the location.
	nested: Vec<Disk>,
}

#[derive(FromQueryResult)]
struct Expected {
	mounts: Option<String>,
	mount_point: Option<String>,
	fingerprint: Option<String>,
	inode: Option<i64>,
}

impl Expected {
	/// Whether the volume of the location was replaced at its mount point.
	///
	/// It matters only for an index that 3.20.0 or older read from an internal disk, because its
	/// record names just the place. Detection gives the row of that volume its present name when
	/// it is the disk that is mounted now, so another name means another disk.
	async fn is_replaced(&self, library: &Library, seen: &Disk) -> bool {
		let (Some(point), Some(expected)) = (&self.mount_point, &self.fingerprint) else {
			return false;
		};
		let volumes = &library.core_context().volume_manager;
		Path::new(point) == seen.point
			&& !is_system_root(&seen.point)
			&& volumes
				.volume_at(&seen.point)
				.await
				.is_some_and(|there| there.fingerprint.0 != *expected)
	}
}

/// What the mount table shows for a root folder that answered.
#[derive(Debug, Clone)]
struct Seen {
	root: (Mount, Disk),
	nested: Vec<(Mount, Disk)>,
}

/// How well the disk that is there is known to be the one the index was read from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Recorded {
	/// Nothing was saved, as before WATCH-009 and on platforms without a mount table.
	No,
	/// The same mount point.
	Place,
	/// The identity file on it.
	Identity,
}

impl Recorded {
	fn of(disk: Option<&Disk>, seen: &Disk) -> Self {
		match disk {
			// An older snapshot of the system is accepted without the file, which proves less.
			Some(disk) if disk.id.is_some() && disk.id == seen.id => Self::Identity,
			Some(_) => Self::Place,
			None => Self::No,
		}
	}
}

/// A location whose root folder is there, with the disks inside it that are not.
#[derive(Debug)]
pub struct Presence {
	location: Uuid,
	root: PathBuf,
	/// The inode of the root folder that was indexed.
	inode: Option<i64>,
	/// `None` on platforms without a mount table.
	seen: Option<Seen>,
	recorded: Recorded,
	/// Disks inside the location that are not mounted.
	missing: Vec<Disk>,
	/// Their mount points.
	away: Vec<PathBuf>,
}

impl Presence {
	/// Looks at the disks of a location now, and fails with [`Unavailable`] when the one that
	/// holds its root is not there.
	pub async fn check(library: &Library, location: Uuid, root: &Path) -> Result<Self> {
		Self::look(library, location, root, false).await
	}

	/// The same for a disk that took the place of the indexed one, whichever it is.
	///
	/// [`Presence::remember`] makes it the disk of the index, so only its owner may ask for this.
	/// The disks inside the location stay on record, and their entries with them.
	pub async fn of_another_disk(library: &Library, location: Uuid, root: &Path) -> Result<Self> {
		Self::look(library, location, root, true).await
	}

	async fn look(
		library: &Library,
		location: Uuid,
		root: &Path,
		accepts_another: bool,
	) -> Result<Self> {
		let expected = expected(library.db().conn(), location).await?;
		let seen = look(root).await?;
		let mut missing = Vec::new();
		let mut recorded = Recorded::No;
		if let Some(seen) = &seen {
			let indexed: Option<IndexedDisks> = expected
				.mounts
				.as_deref()
				.and_then(|json| serde_json::from_str(json).ok());
			let volume = expected.mount_point.as_deref().map(Path::new);
			let disk = indexed.as_ref().map(|disks| &disks.root);
			let mut reason = mismatch(root, &seen.root.1, disk, volume);
			// The address of a share can change while the server stays the same.
			let is_unnamed_disk = seen.root.0.is_local_disk && !disk.is_some_and(Disk::is_named);
			if reason.is_none()
				&& is_unnamed_disk
				&& expected.is_replaced(library, &seen.root.1).await
			{
				reason = Some(Mismatch::Another(seen.root.1.point.clone()));
			}
			if let Some(reason) = reason.filter(|_| !accepts_another) {
				return Err(Unavailable {
					root: root.to_path_buf(),
					reason: reason.to_string(),
					another_at: match reason {
						Mismatch::Another(point) => Some(point),
						Mismatch::NotMounted(_) => None,
					},
				}
				.into());
			}
			recorded = Recorded::of(disk, &seen.root.1);
			missing = indexed.map(|disks| disks.nested).unwrap_or_default();
			for disk in inner_disks(library.db().conn(), location, root).await? {
				if !missing.iter().any(|known| known.point == disk.point) {
					missing.push(disk);
				}
			}
			missing.retain(|disk| !seen.nested.iter().any(|(_, seen)| disk.is(seen)));
		}
		Ok(Self {
			location,
			root: root.to_path_buf(),
			inode: expected.inode,
			seen,
			recorded,
			away: missing.iter().map(|disk| disk.point.clone()).collect(),
			missing,
		})
	}

	/// The location this is about.
	pub fn location(&self) -> Uuid {
		self.location
	}

	/// Where the disk under the root is mounted. `None` on platforms without a mount table.
	pub fn mount_point(&self) -> Option<&Path> {
		self.seen.as_ref().map(|seen| seen.root.1.point.as_path())
	}

	/// Whether the disk under the root is on record. Without it, the root may be the folder that
	/// a missing disk left behind.
	pub fn recorded(&self) -> Recorded {
		self.recorded
	}

	/// Whether `path` can be missing only because a disk inside the location is away. That
	/// includes the folders above its mount point, which take the whole subtree with them.
	pub fn is_away(&self, path: &Path) -> bool {
		is_away(path, &self.away)
	}

	/// Mount points inside the location whose disk is away.
	pub fn away(&self) -> &[PathBuf] {
		&self.away
	}

	/// Finds disks inside the location that are away and were never on record, as when they left
	/// before the first scan that knows about disks.
	///
	/// A file system gives its top folder a number that no other folder has. An indexed folder with
	/// that number was a mount point, and one without it now has lost its disk.
	pub async fn find_unrecorded(&mut self, db: &DatabaseConnection) -> Result<()> {
		if self.seen.is_none() {
			return Ok(());
		}
		// 2 on ext4, HFS+ and APFS, 1 on FAT, exFAT and FUSE.
		let rows = db
			.query_all_raw(Statement::from_sql_and_values(
				DbBackend::Sqlite,
				"SELECT dp.path, e.inode FROM locations l
				 JOIN entry_closure c ON c.ancestor_id=l.entry_id AND c.depth>0
				 JOIN entries e ON e.id=c.descendant_id
				 JOIN directory_paths dp ON dp.entry_id=e.id
				 WHERE l.uuid=? AND e.kind=1 AND e.inode IN (1,2)",
				[self.location.into()],
			))
			.await?;
		for row in rows {
			let point = PathBuf::from(row.try_get::<String>("", "path")?);
			let indexed: i64 = row.try_get("", "inode")?;
			let is_mounted = |seen: &Seen| seen.nested.iter().any(|(_, disk)| disk.point == point);
			if is_on_away_disk(&point, &self.away)
				|| self.seen.as_ref().is_some_and(is_mounted)
				|| !self.keeps_inodes(&point)
			{
				continue;
			}
			let now = tokio::fs::symlink_metadata(&point).await;
			let has_left = match &now {
				Ok(metadata) => inode(&point, metadata) != Some(indexed),
				Err(error) => is_missing(error),
			};
			if has_left {
				self.away.push(point.clone());
				self.missing.push(Disk {
					point,
					id: None,
					filesystem: None,
				});
			}
		}
		Ok(())
	}

	/// Treats these folders as mount points whose disk is away, for this scan alone.
	pub(crate) fn keep(&mut self, folders: Vec<PathBuf>) {
		for folder in folders {
			if self.keeps_inodes(&folder) && !self.away.contains(&folder) {
				self.away.push(folder);
			}
		}
	}

	/// Whether a folder at `path` is known to be another one when its inode is another one.
	pub(crate) fn keeps_inodes(&self, path: &Path) -> bool {
		self.seen.as_ref().is_some_and(|seen| {
			let nested = seen
				.nested
				.iter()
				.filter(|(mount, _)| mount.point != path && path.starts_with(&mount.point));
			nested
				.max_by_key(|(mount, _)| mount.point.components().count())
				.unwrap_or(&seen.root)
				.0
				.keeps_inodes()
		})
	}

	/// Confirms that the same filesystem held the root since [`Presence::check`]. What a scan did
	/// not see in between is then really gone. A disk inside the location that left meanwhile
	/// joins the ones that are away.
	pub async fn recheck(&mut self) -> Result<(), Unavailable> {
		let now = look(&self.root).await?;
		self.recheck_against(now.as_ref())
	}

	fn recheck_against(&mut self, now: Option<&Seen>) -> Result<(), Unavailable> {
		let (Some(before), Some(now)) = (&mut self.seen, now) else {
			return Ok(());
		};
		let same = |(mount, disk): &(Mount, Disk), (other, seen): &(Mount, Disk)| {
			mount == other && disk.is(seen)
		};
		if !same(&before.root, &now.root) {
			return Err(Unavailable {
				root: self.root.clone(),
				another_at: None,
				reason: "its disk was disconnected meanwhile".into(),
			});
		}
		let left = |disk: &(Mount, Disk)| !now.nested.iter().any(|seen| same(disk, seen));
		for (_, disk) in before.nested.extract_if(.., |disk| left(disk)) {
			self.away.push(disk.point.clone());
			self.missing.push(disk);
		}
		Ok(())
	}

	/// [`Presence::remember`] when nothing was read from the disks just now.
	///
	/// Without a record, the root can be the folder that a missing disk left behind. The disk under
	/// it would go on record, and the right one be refused from then on. So the root must be the
	/// folder that was indexed, or the next scan makes the first record.
	pub async fn remember_unread(&self, db: &DatabaseConnection) -> Result<()> {
		if self.recorded == Recorded::No {
			let now = tokio::fs::symlink_metadata(&self.root).await?;
			let indexed = self.inode.filter(|inode| *inode != 0);
			if indexed.is_none() || inode(&self.root, &now) != indexed {
				return Ok(());
			}
		}
		self.remember(db).await
	}

	/// Saves the disks the index was read from, for [`Presence::check`] to compare with after the
	/// next restart. A disk that is away stays on the list while its folder is indexed.
	pub async fn remember<C: ConnectionTrait>(&self, db: &C) -> Result<()> {
		let Some(seen) = &self.seen else {
			return Ok(());
		};
		let mut nested: Vec<&Disk> = self.missing.iter().collect();
		for (_, disk) in &seen.nested {
			// A different disk at the point of a missing one does not take its place.
			if !self.away.contains(&disk.point) {
				nested.push(disk);
			}
		}
		// Containers can keep hundreds of mounts in folders that no rule lets into the index.
		let mut indexed = HashSet::new();
		for chunk in nested.chunks(500) {
			let rows = db
				.query_all_raw(Statement::from_sql_and_values(
					DbBackend::Sqlite,
					format!(
						"SELECT path FROM directory_paths WHERE path IN ({})",
						vec!["?"; chunk.len()].join(",")
					),
					chunk
						.iter()
						.map(|disk| disk.point.to_string_lossy().into_owned().into()),
				))
				.await?;
			for row in rows {
				indexed.insert(PathBuf::from(row.try_get_by_index::<String>(0)?));
			}
		}
		nested.retain(|disk| indexed.contains(&disk.point));
		nested.sort_by(|a, b| a.point.cmp(&b.point));
		nested.dedup_by(|a, b| a.point == b.point);
		let disks = serde_json::to_string(&IndexedDisks {
			root: seen.root.1.clone(),
			nested: nested.into_iter().cloned().collect(),
		})?;
		db.execute_raw(Statement::from_sql_and_values(
			DbBackend::Sqlite,
			"UPDATE location_watcher_state SET mounts=? WHERE mounts IS NOT ?
			 AND location_id=(SELECT id FROM locations WHERE uuid=?)",
			[disks.clone().into(), disks.into(), self.location.into()],
		))
		.await?;
		Ok(())
	}
}

fn inode(path: &Path, metadata: &std::fs::Metadata) -> Option<i64> {
	DatabaseStorage::get_inode(path, metadata).map(|inode| inode as i64)
}

/// See [`Presence::is_away`].
pub fn is_away(path: &Path, away: &[PathBuf]) -> bool {
	is_on_away_disk(path, away) || away.iter().any(|point| point.starts_with(path))
}

/// Whether `path` is on one of the disks that are away, or is its mount point.
pub fn is_on_away_disk(path: &Path, away: &[PathBuf]) -> bool {
	away.iter().any(|point| path.starts_with(point))
}

async fn expected(db: &DatabaseConnection, location: Uuid) -> Result<Expected> {
	Expected::find_by_statement(Statement::from_sql_and_values(
		DbBackend::Sqlite,
		"SELECT w.mounts, v.mount_point, v.fingerprint, e.inode FROM locations l
		 LEFT JOIN entries e ON e.id=l.entry_id
		 LEFT JOIN location_watcher_state w ON w.location_id=l.id
		 LEFT JOIN volumes v ON v.id=l.volume_id WHERE l.uuid=?",
		[location.into()],
	))
	.one(db)
	.await?
	.context("Location not found")
}

/// Disks inside `root` that the locations nested there were indexed from.
///
/// The scan of the outer location stops at a nested one, so it may never have seen its disk.
async fn inner_disks(db: &DatabaseConnection, location: Uuid, root: &Path) -> Result<Vec<Disk>> {
	let rows = db
		.query_all_raw(Statement::from_sql_and_values(
			DbBackend::Sqlite,
			"SELECT dp.path, w.mounts FROM locations l
			 JOIN location_watcher_state w ON w.location_id=l.id
			 JOIN directory_paths dp ON dp.entry_id=l.entry_id
			 WHERE w.mounts IS NOT NULL AND l.index_mode<>'none'
			 AND l.device_id=(SELECT device_id FROM locations WHERE uuid=?)",
			[location.into()],
		))
		.await?;
	let mut disks = Vec::new();
	for row in rows {
		let path: String = row.try_get("", "path")?;
		if Path::new(&path) == root || !Path::new(&path).starts_with(root) {
			continue;
		}
		let mounts: String = row.try_get("", "mounts")?;
		if let Ok(inner) = serde_json::from_str::<IndexedDisks>(&mounts) {
			disks.push(inner.root);
			disks.extend(inner.nested);
		}
	}
	// A nested folder on the disk of the outer location adds nothing.
	disks.retain(|disk| disk.point != root && disk.point.starts_with(root));
	Ok(disks)
}

/// How the disks differ from the ones an index was read from, with the mount point it is about.
#[derive(Debug, PartialEq, Eq)]
enum Mismatch {
	NotMounted(PathBuf),
	Another(PathBuf),
}

impl std::fmt::Display for Mismatch {
	fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		match self {
			Self::NotMounted(point) => write!(f, "its disk is not mounted at {}", point.display()),
			Self::Another(point) => write!(f, "another disk is mounted at {}", point.display()),
		}
	}
}

/// Why the disk that holds `root` now is not the one its index came from.
///
/// Locations indexed before their disk was saved only have the mount point of their volume. It
/// can be out of date, so it counts only when it says the disk would be mounted deeper.
fn mismatch(
	root: &Path,
	seen: &Disk,
	indexed: Option<&Disk>,
	volume: Option<&Path>,
) -> Option<Mismatch> {
	let expected = match indexed {
		Some(indexed) => (!indexed.is(seen)).then_some(indexed.point.as_path()),
		None => volume.filter(|volume| {
			root.starts_with(volume) && volume.starts_with(&seen.point) && *volume != seen.point
		}),
	}?;
	Some(if seen.point.starts_with(expected) {
		Mismatch::Another(seen.point.clone())
	} else {
		Mismatch::NotMounted(expected.to_path_buf())
	})
}

/// Reads one name of the folder, then the mount table: the folder answered while it was mounted.
fn read_root(root: &Path) -> io::Result<Option<Seen>> {
	if let Some(first) = std::fs::read_dir(root)?.next() {
		first?;
	}
	let Some(table) = MountTable::read() else {
		return Ok(None);
	};
	let real = root.canonicalize()?;
	let with_disk = |mount: &Mount| (mount.clone(), Disk::of(&table, mount));
	let mount = table
		.holder(&real)
		.ok_or_else(|| io::Error::other("nothing is mounted there"))?;
	if table.lost_its_device(mount) {
		return Err(io::Error::other("its disk was removed"));
	}
	let with_serial = |(mount, disk): (Mount, Disk)| (table.with_serial(&mount), disk);
	Ok(Some(Seen {
		// Its folder has just answered, so this asks also when it is a share.
		root: with_serial(with_disk(mount)),
		nested: table
			.below(&real)
			.filter(|mount| !table.lost_its_device(mount))
			.map(with_disk)
			.map(|seen| match seen.0.is_local_disk {
				true => with_serial(seen),
				false => seen,
			})
			.collect(),
	}))
}

fn volume_id(mount_point: &Path) -> Option<Uuid> {
	let file = std::fs::File::open(crate::branding::volume_id_file(mount_point)).ok()?;
	let marker: WingDriveVolumeId = serde_json::from_reader(io::BufReader::new(file)).ok()?;
	Some(marker.id)
}

/// [`read_root`] on a blocking thread. A root that did not answer keeps its thread, so it is not
/// asked again until that thread returns.
async fn look(root: &Path) -> Result<Option<Seen>, Unavailable> {
	static ASKED: LazyLock<parking_lot::Mutex<HashMap<PathBuf, (usize, Instant)>>> =
		LazyLock::new(Default::default);

	let unavailable = |reason: String| Unavailable {
		root: root.to_path_buf(),
		another_at: None,
		reason,
	};
	let silent = || unavailable("it does not answer".into());
	{
		let mut asked = ASKED.lock();
		let (waiting, since) = asked
			.entry(root.to_path_buf())
			.or_insert_with(|| (0, Instant::now()));
		if *waiting > 0 && since.elapsed() > ANSWER_LIMIT {
			return Err(silent());
		}
		*waiting += 1;
	}
	let path = root.to_path_buf();
	let answer = tokio::task::spawn_blocking(move || {
		let answer = read_root(&path);
		let mut asked = ASKED.lock();
		if let Some((waiting, since)) = asked.get_mut(&path) {
			*waiting -= 1;
			*since = Instant::now();
			if *waiting == 0 {
				asked.remove(&path);
			}
		}
		answer
	});
	match tokio::time::timeout(ANSWER_LIMIT, answer).await {
		Err(_) => Err(silent()),
		Ok(Err(error)) => Err(unavailable(error.to_string())),
		Ok(Ok(Err(error))) if error.kind() == io::ErrorKind::NotFound => {
			Err(unavailable("the folder is missing".into()))
		}
		Ok(Ok(answer)) => answer.map_err(|error| unavailable(error.to_string())),
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	fn disk(point: &str, id: Option<u128>) -> Disk {
		Disk {
			point: point.into(),
			id: id.map(Uuid::from_u128),
			filesystem: None,
		}
	}

	#[test]
	fn an_internal_disk_is_known_by_its_filesystem() {
		let at = |point: &str, id, filesystem: Option<&str>| Disk {
			filesystem: filesystem.map(Into::into),
			..disk(point, id)
		};
		let data = |id, filesystem| at("/mnt/data", id, filesystem);
		let first = data(None, Some("a"));
		assert!(first.is(&data(None, Some("a"))));
		// The defect of VOL-007: these two counted as one disk.
		assert!(!first.is(&data(None, Some("b"))));
		assert!(!first.is(&at("/mnt/other", None, Some("a"))));
		// The identity file came later, or somebody deleted it.
		assert!(first.is(&data(Some(1), Some("a"))));
		assert!(data(Some(1), Some("a")).is(&first));
		assert!(!data(Some(1), Some("a")).is(&data(None, Some("b"))));
		// The identity file wins: a disk image restored to another disk brings it along.
		assert!(data(Some(1), Some("a")).is(&data(Some(1), Some("b"))));
		assert!(!data(Some(1), Some("a")).is(&data(Some(2), Some("a"))));
		// Nobody says which disk is there now, which proves nothing.
		assert!(!first.is(&data(None, None)));
		assert!(data(None, None).is(&first), "an index of an older version");
	}

	/// `snapper rollback` and transactional updates start the same system from another subvolume.
	#[cfg(target_os = "linux")]
	#[test]
	fn a_rollback_of_the_system_keeps_the_locations_on_it() {
		const HOME: &str = "/wing-test/home";
		let system = tempfile::tempdir().unwrap();
		for (device, number) in [("a1", "8:1"), ("b1", "8:17")] {
			let link = system
				.path()
				.join(format!("sys/class/block/wing-test-{device}"));
			std::fs::create_dir_all(&link).unwrap();
			std::fs::write(link.join("dev"), number).unwrap();
			let record = format!("E:ID_FS_UUID=pool-{device}\n");
			crate::volume::udev::write_record(system.path(), number, &record);
		}
		// Subvolume at `/`, then device and subvolume at the home folder.
		type Mounts = [&'static str; 3];
		let disk = |root: &str, [top, device, home]: Mounts| {
			let table = MountTable::recorded(
				&format!(
					"28 1 0:50 {top} / rw - btrfs /dev/wing-test-a1 rw\n\
					 40 28 0:51 {home} {HOME} rw - btrfs /dev/wing-test-{device} rw\n"
				),
				system.path(),
			);
			Disk {
				// The root folder of the machine that runs the test can have an identity file.
				id: None,
				..Disk::of(&table, table.holder(Path::new(root)).unwrap())
			}
		};
		// What a scan says after the mounts changed.
		let reason = |root: &str, before: Mounts, after: Mounts| {
			mismatch(
				Path::new(root),
				&disk(root, after),
				Some(&disk(root, before)),
				None,
			)
			.map(|mismatch| mismatch.to_string())
		};
		let photos = "/wing-test/home/ana/photos";
		let first = ["/@/.snapshots/1/snapshot", "a1", "/@/home"];
		let rolled_back = ["/@/.snapshots/42/snapshot", "a1", "/@/home"];
		assert_eq!(reason("/data", first, rolled_back), None);
		assert_eq!(reason(photos, first, rolled_back), None);

		// Another subvolume, and another disk whose subvolume has the same name.
		let another = Some(format!("another disk is mounted at {HOME}"));
		for after in [
			[first[0], "a1", "/@/.snapshots/7/home"],
			[first[0], "b1", "/@/home"],
		] {
			assert_eq!(reason(photos, first, after), another);
			assert_eq!(reason("/data", first, after), None);
		}

		// A daemon that runs as root leaves its identity file at `/`. An older snapshot has none.
		let marked = Disk {
			id: Some(Uuid::from_u128(1)),
			..disk("/data", first)
		};
		let seen = disk("/data", rolled_back);
		assert_eq!(
			mismatch(Path::new("/data"), &seen, Some(&marked), None),
			None
		);
		assert_eq!(Recorded::of(Some(&marked), &marked), Recorded::Identity);
		assert_eq!(Recorded::of(Some(&marked), &seen), Recorded::Place);
	}

	#[test]
	fn a_record_of_an_older_version_is_still_read() {
		let old = r#"{"root":{"point":"/mnt/data","id":null},"nested":[{"point":"/mnt/data/usb","id":"00000000-0000-0000-0000-000000000001"}]}"#;
		let disks: IndexedDisks = serde_json::from_str(old).unwrap();
		assert_eq!(disks.root, disk("/mnt/data", None));
		assert_eq!(disks.nested, [disk("/mnt/data/usb", Some(1))]);
		assert_eq!(serde_json::to_string(&disks).unwrap(), old);
	}

	#[test]
	fn the_disk_of_the_index_decides_whether_a_location_is_there() {
		let check = |seen: Disk, indexed: Option<Disk>, volume: Option<&str>| {
			let root = Path::new("/mnt/usb/photos");
			mismatch(root, &seen, indexed.as_ref(), volume.map(Path::new))
				.map(|mismatch| mismatch.to_string())
		};
		let system = || disk("/", None);
		let usb = |id| disk("/mnt/usb", id);
		let missing = Some("its disk is not mounted at /mnt/usb".to_string());
		let another = Some("another disk is mounted at /mnt/usb".to_string());

		assert_eq!(check(usb(None), Some(usb(None)), None), None);
		assert_eq!(check(system(), Some(usb(None)), None), missing);
		// The saved disk wins over a volume row that was resolved while the disk was away.
		assert_eq!(check(usb(None), Some(usb(None)), Some("/")), None);
		assert_eq!(check(usb(None), Some(system()), Some("/mnt/usb")), another);

		// Two external disks with one name. One that was never seen has no identity yet.
		assert_eq!(check(usb(Some(1)), Some(usb(Some(1))), None), None);
		assert_eq!(check(usb(Some(2)), Some(usb(Some(1))), None), another);
		assert_eq!(check(usb(None), Some(usb(Some(1))), None), another);
		assert_eq!(check(usb(Some(1)), Some(usb(None)), None), None);

		// Indexed before the disk was saved: only the volume row is there.
		assert_eq!(check(system(), None, Some("/mnt/usb")), missing);
		assert_eq!(check(usb(None), None, Some("/mnt/usb")), None);
		assert_eq!(check(usb(None), None, Some("/")), None);
		assert_eq!(check(system(), None, Some("/media/other")), None);
		assert_eq!(check(system(), None, None), None);
	}

	#[test]
	fn a_disk_that_is_away_covers_its_files_and_the_folders_above_it() {
		let away = [PathBuf::from("/home/ana/nas/photos")];
		for path in [
			"/home/ana/nas/photos",
			"/home/ana/nas/photos/a.jpg",
			"/home/ana/nas",
			"/home/ana",
		] {
			assert!(is_away(Path::new(path), &away), "{path}");
		}
		assert!(is_on_away_disk(&away[0].join("a.jpg"), &away));
		assert!(!is_on_away_disk(Path::new("/home/ana/nas"), &away));
		for path in ["/home/ana/nas/other", "/home/ana/nas/photos2", "/home/bob"] {
			assert!(!is_away(Path::new(path), &away), "{path}");
		}
	}

	#[tokio::test]
	async fn a_root_answers_or_says_why_not() {
		let dir = tempfile::tempdir().unwrap();
		assert!(look(dir.path()).await.is_ok());

		let missing = dir.path().join("missing");
		let error = look(&missing).await.unwrap_err();
		assert!(error.to_string().contains("the folder is missing"));
		assert!(error.to_string().contains("index was kept"));

		let file = dir.path().join("file");
		std::fs::write(&file, "x").unwrap();
		assert!(look(&file).await.is_err());
	}

	#[test]
	fn a_changed_identity_during_a_scan_matters_only_outside_the_system_root() {
		// A temporary directory can be on either mount, depending on the host.
		let table = MountTable::recorded(
			"28 1 8:1 / / rw - ext4 /dev/sda1 rw\n\
			 40 28 8:17 / /mnt/usb rw - ext4 /dev/sdb1 rw\n",
			Path::new("/no/such/system"),
		);
		for point in ["/", "/mnt/usb"] {
			let mount = table.at(Path::new(point)).unwrap();
			let mut now = Seen {
				root: (mount.clone(), disk(point, Some(1))),
				nested: Vec::new(),
			};
			let mut presence = Presence {
				location: Uuid::nil(),
				root: mount.point.join("photos"),
				inode: None,
				seen: Some(now.clone()),
				recorded: Recorded::Identity,
				missing: Vec::new(),
				away: Vec::new(),
			};
			presence.recheck_against(Some(&now)).unwrap();
			for id in [Some(Uuid::from_u128(2)), None] {
				now.root.1.id = id;
				let result = presence.recheck_against(Some(&now));
				if point == "/" {
					result.unwrap();
				} else {
					assert!(result.unwrap_err().to_string().contains("disconnected"));
				}
			}
		}
	}

	/// A scan that starts on one filesystem and ends on another proves nothing, and a disk that
	/// left from inside the location during the scan takes its files with it.
	#[cfg(target_os = "linux")]
	#[tokio::test]
	async fn a_disk_that_left_during_a_scan_is_noticed() {
		let dir = tempfile::tempdir().unwrap();
		let root = dir.path().canonicalize().unwrap();
		let seen = look(&root).await.unwrap().unwrap();
		let nested = root.join("usb");
		let mut presence = Presence {
			location: Uuid::nil(),
			root: root.clone(),
			inode: None,
			seen: Some(seen.clone()),
			recorded: Recorded::Place,
			missing: Vec::new(),
			away: Vec::new(),
		};
		presence.recheck().await.unwrap();
		assert!(!presence.is_away(&nested));

		let left = (seen.root.0.clone(), disk(nested.to_str().unwrap(), None));
		presence.seen.as_mut().unwrap().nested.push(left);
		presence.recheck().await.unwrap();
		assert!(presence.is_away(&nested.join("photo.jpg")));
		assert_eq!(presence.away(), [nested]);

		let other = MountTable::read().unwrap();
		let other = other.holder(Path::new("/proc")).unwrap().clone();
		presence.seen.as_mut().unwrap().root.0 = other;
		let error = presence.recheck().await.unwrap_err();
		assert!(error.to_string().contains("disconnected"));
	}
}
