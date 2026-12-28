//! The folder that receives the copies, and the disks on both sides.
//!
//! The library says which physical disk a volume is on. These checks make sure that the paths are
//! really on that volume, because a second disk can be mounted inside a location and an empty
//! mount point looks like an empty disk.

use std::path::{Component, Path, PathBuf};

use sea_orm::{ConnectionTrait, DbBackend, DbErr, FromQueryResult, Statement};
use uuid::Uuid;

use super::output::TargetProblem;
use crate::{
	infra::db::entities::volume,
	library::Library,
	ops::{
		indexing::{presence::Presence, RuleToggles},
		redundancy::copies::CopyIndex,
	},
	volume::mounts::{Mount, MountTable},
};

/// A location of this device with the path of its root folder.
#[derive(Debug, Clone, FromQueryResult)]
pub(super) struct LocationRoot {
	pub uuid: Uuid,
	pub name: Option<String>,
	pub index_mode: String,
	pub job_policies: Option<String>,
	pub volume_id: Option<i32>,
	pub path: String,
}

impl LocationRoot {
	pub fn root(&self) -> &Path {
		Path::new(&self.path)
	}

	/// Name of the location, or of its folder.
	pub fn display_name(&self) -> String {
		self.name
			.clone()
			.filter(|name| !name.is_empty())
			.or_else(|| {
				let folder = self.root().file_name()?;
				Some(folder.to_string_lossy().into_owned())
			})
			.unwrap_or_else(|| self.path.clone())
	}
}

pub(super) async fn locations(db: &impl ConnectionTrait) -> Result<Vec<LocationRoot>, DbErr> {
	LocationRoot::find_by_statement(Statement::from_sql_and_values(
		DbBackend::Sqlite,
		"SELECT l.uuid, l.name, l.index_mode, l.job_policies, l.volume_id, dp.path \
		 FROM locations l JOIN directory_paths dp ON dp.entry_id = l.entry_id \
		 JOIN devices d ON d.id = l.device_id WHERE d.uuid = ? ORDER BY l.id",
		[crate::device::get_current_device_id().into()],
	))
	.all(db)
	.await
}

/// The innermost location that holds a path.
pub(super) fn location_of<'a>(
	path: &Path,
	locations: &'a [LocationRoot],
) -> Option<&'a LocationRoot> {
	locations
		.iter()
		.filter(|location| path.starts_with(location.root()))
		.max_by_key(|location| location.root().components().count())
}

/// Where a path really is, compared with the volume that the index names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Held {
	/// On that volume.
	Here,
	/// The volume is not mounted at its mount point.
	NotMounted,
	/// On another one.
	Elsewhere,
}

/// Looks up which filesystem holds an existing path.
///
/// Linux has a mount table, which also tells an unmounted disk from an empty one. Other Unix
/// systems compare the device of both paths, and the rest compares the resolved paths.
pub(super) fn held_by(path: &Path, mount_point: &Path) -> Held {
	let Ok(point) = mount_point.canonicalize() else {
		return Held::NotMounted;
	};
	let Ok(path) = path.canonicalize() else {
		return Held::Elsewhere;
	};
	#[cfg(target_os = "linux")]
	if let Some(table) = MountTable::read() {
		return match table.holder(&point) {
			Some(mount) if mount.point == point && !table.lost_its_device(mount) => {
				if table.holder(&path) == Some(mount) {
					Held::Here
				} else {
					Held::Elsewhere
				}
			}
			_ => Held::NotMounted,
		};
	}
	#[cfg(unix)]
	let is_here = {
		use std::os::unix::fs::MetadataExt;
		let device = |path: &Path| path.metadata().map(|metadata| metadata.dev()).ok();
		device(&path).is_some() && device(&path) == device(&point)
	};
	#[cfg(not(unix))]
	let is_here = path.starts_with(&point);
	if is_here {
		Held::Here
	} else {
		Held::Elsewhere
	}
}

/// The mount at a mount point, where the system has a table of them.
fn mount_at(point: &Path) -> Option<Mount> {
	let point = point.canonicalize().ok()?;
	MountTable::read()?.holder(&point).cloned()
}

/// A folder of this device that can receive copies.
#[derive(Debug, Clone)]
pub(super) struct Target {
	pub folder: PathBuf,
	/// Root folder of the location that holds it.
	pub root: PathBuf,
	pub location: Uuid,
	pub rules: RuleToggles,
	pub volume_id: i32,
	pub mount_point: PathBuf,
	/// The physical disk, which is always a known one.
	pub disk: String,
	/// The mount that was there when the target was checked. Another disk at the same place is
	/// another mount, long before the library knows its name.
	pub mount: Option<Mount>,
}

impl Target {
	/// Checks a folder that somebody chose.
	pub async fn find(
		library: &Library,
		copies: &CopyIndex,
		locations: &[LocationRoot],
		folder: &Path,
	) -> Result<Self, TargetProblem> {
		// `..` would leave the location after the check of the prefix.
		if folder.components().any(|part| part == Component::ParentDir) {
			return Err(TargetProblem::NotInLocation);
		}
		let folder: PathBuf = folder.components().collect();
		let location = location_of(&folder, locations).ok_or(TargetProblem::NotInLocation)?;
		if location.index_mode == "none" {
			return Err(TargetProblem::NotIndexed);
		}
		let volume = volume_of(copies, location.volume_id).ok_or(TargetProblem::DiskUnknown)?;
		if !volume.is_reachable {
			return Err(TargetProblem::Offline);
		}
		let disk = volume.model.physical_disk.clone();
		let mount_point = volume.model.mount_point.clone().map(PathBuf::from);
		let (Some(disk), Some(mount_point)) = (disk, mount_point) else {
			return Err(TargetProblem::DiskUnknown);
		};
		let rules =
			crate::domain::location::JobPolicies::indexing_rules(location.job_policies.as_deref());
		let mut target = Self {
			root: location.root().to_path_buf(),
			location: location.uuid,
			rules: match rules {
				Some(rules) => rules,
				None => library.config().await.settings.indexer.into(),
			},
			volume_id: volume.model.id,
			mount_point,
			disk,
			mount: None,
			folder,
		};
		if Presence::check(library, target.location, &target.root)
			.await
			.is_err()
		{
			return Err(TargetProblem::Offline);
		}
		let (folder, root, point) = (
			target.folder.clone(),
			target.root.clone(),
			target.mount_point.clone(),
		);
		target.mount = tokio::task::spawn_blocking(move || {
			let mount = mount_at(&point);
			check_folder(&folder, &root, &point).map(|()| mount)
		})
		.await
		.map_err(|_| TargetProblem::Offline)??;
		Ok(target)
	}

	/// Confirms, right before something is written, that the disk is still the approved one.
	/// The error says what happened.
	pub async fn recheck(&self, library: &Library) -> Result<(), String> {
		Presence::check(library, self.location, &self.root)
			.await
			.map_err(|error| error.to_string())?;
		let copies = CopyIndex::load(library.db().conn())
			.await
			.map_err(|error| error.to_string())?;
		let disk = volume_of(&copies, Some(self.volume_id))
			.filter(|volume| volume.is_reachable)
			.and_then(|volume| volume.model.physical_disk.as_deref());
		if disk != Some(self.disk.as_str()) {
			return Err(format!(
				"the disk at {} is not the one that was approved",
				self.mount_point.display()
			));
		}
		let (root, point) = (self.root.clone(), self.mount_point.clone());
		let now = tokio::task::spawn_blocking(move || (held_by(&root, &point), mount_at(&point)));
		match now.await {
			Ok((Held::Here, mount)) if mount == self.mount => Ok(()),
			Ok((Held::Here, _)) => Err(format!(
				"the disk at {} was disconnected meanwhile",
				self.mount_point.display()
			)),
			_ => Err(format!(
				"nothing is mounted at {}",
				self.mount_point.display()
			)),
		}
	}

	pub fn free_bytes(&self) -> Option<u64> {
		crate::infra::fs::free_space::available_bytes(&self.folder)
	}
}

pub(super) fn volume_of(
	copies: &CopyIndex,
	id: Option<i32>,
) -> Option<&crate::ops::redundancy::copies::CopyVolume> {
	copies
		.volumes
		.iter()
		.find(|volume| Some(volume.model.id) == id)
}

/// Name of a volume for people.
pub(super) fn volume_name(volume: &volume::Model) -> Option<String> {
	volume
		.display_name
		.clone()
		.or_else(|| volume.mount_point.clone())
}

/// Whether the part of a folder that exists is a real folder of its location, on its disk.
fn check_folder(folder: &Path, root: &Path, mount_point: &Path) -> Result<(), TargetProblem> {
	let existing = folder
		.ancestors()
		.find(|path| path.symlink_metadata().is_ok())
		.ok_or(TargetProblem::Offline)?;
	let (Ok(real), Ok(root)) = (existing.canonicalize(), root.canonicalize()) else {
		return Err(TargetProblem::NotAFolder);
	};
	if !real.is_dir() {
		return Err(TargetProblem::NotAFolder);
	}
	if !real.starts_with(&root) {
		return Err(TargetProblem::OtherDisk);
	}
	match held_by(&real, mount_point) {
		Held::Here => Ok(()),
		Held::NotMounted => Err(TargetProblem::Offline),
		Held::Elsewhere => Err(TargetProblem::OtherDisk),
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	fn location(id: u128, path: &str) -> LocationRoot {
		LocationRoot {
			uuid: Uuid::from_u128(id),
			name: None,
			index_mode: "content".into(),
			job_policies: None,
			volume_id: Some(1),
			path: path.into(),
		}
	}

	#[test]
	fn a_path_belongs_to_the_innermost_location() {
		let locations = [
			location(1, "/mnt/backup"),
			location(2, "/mnt/backup/photos"),
			location(3, "/mnt/backup/photos 2"),
		];
		let of = |path: &str| location_of(Path::new(path), &locations).map(|l| l.uuid.as_u128());
		assert_eq!(of("/mnt/backup/docs"), Some(1));
		assert_eq!(of("/mnt/backup/photos/2019"), Some(2));
		assert_eq!(of("/mnt/backup/photos 2"), Some(3));
		assert_eq!(of("/mnt/backup2"), None);
	}

	#[test]
	fn a_location_without_a_name_uses_the_one_of_its_folder() {
		let mut location = location(1, "/mnt/backup");
		assert_eq!(location.display_name(), "backup");
		location.name = Some(String::new());
		assert_eq!(location.display_name(), "backup");
		location.name = Some("Spare disk".into());
		assert_eq!(location.display_name(), "Spare disk");
	}

	#[test]
	fn a_folder_has_to_be_real_and_inside_its_location() {
		let dir = tempfile::tempdir().unwrap();
		let base = dir.path().canonicalize().unwrap();
		let (root, outside) = (base.join("root"), base.join("outside"));
		std::fs::create_dir(&root).unwrap();
		std::fs::create_dir(&outside).unwrap();
		std::fs::write(root.join("file"), b"file").unwrap();
		// The mount point is not checked before the folder itself.
		let check = |folder: &Path| check_folder(folder, &root, &base.join("missing"));
		assert_eq!(check(&root.join("file")), Err(TargetProblem::NotAFolder));
		assert_eq!(
			check(&root.join("file").join("below")),
			Err(TargetProblem::NotAFolder)
		);
		assert_eq!(check(&outside), Err(TargetProblem::OtherDisk));
		assert_eq!(check(&root.join("new")), Err(TargetProblem::Offline));
		#[cfg(unix)]
		{
			std::os::unix::fs::symlink(&outside, root.join("link")).unwrap();
			assert_eq!(check(&root.join("link")), Err(TargetProblem::OtherDisk));
			std::os::unix::fs::symlink("gone", root.join("dangling")).unwrap();
			assert_eq!(
				check(&root.join("dangling")),
				Err(TargetProblem::NotAFolder)
			);
		}
	}

	#[cfg(target_os = "linux")]
	#[test]
	fn only_a_mounted_volume_holds_its_files() {
		let dir = tempfile::tempdir().unwrap();
		// A folder that is no mount point is what an unmounted disk leaves behind.
		assert_eq!(held_by(dir.path(), dir.path()), Held::NotMounted);
		assert_eq!(held_by(dir.path(), Path::new("/proc")), Held::Elsewhere);
		assert_eq!(
			held_by(Path::new("/proc/self"), Path::new("/proc")),
			Held::Here
		);
		assert_eq!(
			held_by(&dir.path().join("gone"), Path::new("/proc")),
			Held::Elsewhere
		);
		assert_eq!(
			held_by(dir.path(), &dir.path().join("gone")),
			Held::NotMounted
		);
	}
}
