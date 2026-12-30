//! # Accepting a disk that replaced another one
//!
//! `locations.replaced_disk` says whether another disk is mounted where the one of a location was,
//! and `locations.compare_disk` which indexed files it has. Both only read. `locations.accept_disk`
//! gives the locations to the new disk. It takes the locations and the disk that the comparison was
//! about, so nothing changes that the person did not see. The rules are in
//! [`location::replace`](crate::location::replace).

use std::{path::PathBuf, sync::Arc};

use serde::{Deserialize, Serialize};
use specta::Type;
use uuid::Uuid;

use super::rescan::action::{LocationRescanAction, LocationRescanInput};
use crate::{
	context::CoreContext,
	infra::{
		action::{error::ActionError, LibraryAction},
		api::SessionContext,
		query::{LibraryQuery, QueryError, QueryResult},
	},
	library::Library,
	location::replace::{self, Comparison, Replacement},
	volume::VolumeFingerprint,
};

async fn library_of(context: &CoreContext, session: &SessionContext) -> QueryResult<Arc<Library>> {
	let id = session
		.current_library_id
		.ok_or_else(|| QueryError::Internal("No library selected".into()))?;
	context
		.libraries()
		.await
		.get_library(id)
		.await
		.ok_or(QueryError::LibraryNotFound(id))
}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct ReplacedDiskInput {
	pub location_id: Uuid,
}

/// One of the two disks, as its owner knows it.
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct DiskSummary {
	pub name: String,
	pub total_capacity: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct ReplacedDiskLocation {
	pub id: Uuid,
	pub name: String,
	pub path: PathBuf,
}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct ReplacedDisk {
	pub mount_point: PathBuf,
	/// Disk that the locations belong to. `None` when WingDrive never knew it.
	pub old: Option<DiskSummary>,
	pub new: DiskSummary,
	/// Names the new disk for `locations.compare_disk` and `locations.accept_disk`.
	pub new_disk: VolumeFingerprint,
	/// Every location of the old disk whose folder is on the new one, outer ones first.
	pub locations: Vec<ReplacedDiskLocation>,
	/// Files and folders to compare.
	pub entry_count: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct ReplacedDiskOutput {
	/// `None` when no other disk is in the place of the one that was indexed.
	pub replaced: Option<ReplacedDisk>,
}

pub struct ReplacedDiskQuery(ReplacedDiskInput);

impl LibraryQuery for ReplacedDiskQuery {
	type Input = ReplacedDiskInput;
	type Output = ReplacedDiskOutput;

	fn from_input(input: Self::Input) -> QueryResult<Self> {
		Ok(Self(input))
	}

	async fn execute(
		self,
		context: Arc<CoreContext>,
		session: SessionContext,
	) -> QueryResult<Self::Output> {
		let library = library_of(&context, &session).await?;
		let Some(found) = replace::find(&library, self.0.location_id).await? else {
			return Ok(ReplacedDiskOutput { replaced: None });
		};
		let entry_count = replace::count_entries(&library, &found.locations).await?;
		let Replacement {
			mount_point,
			old,
			new,
			locations,
		} = found;
		let name_of = |name: Option<String>, point: Option<String>| {
			name.filter(|name| !name.is_empty())
				.or(point)
				.unwrap_or_default()
		};
		Ok(ReplacedDiskOutput {
			replaced: Some(ReplacedDisk {
				mount_point,
				old: old.map(|row| DiskSummary {
					name: name_of(row.display_name, row.mount_point),
					total_capacity: row.total_capacity.map(|size| size as u64),
				}),
				new: DiskSummary {
					name: name_of(new.display_name, Some(new.name)),
					total_capacity: Some(new.total_capacity),
				},
				new_disk: new.fingerprint,
				locations: locations
					.into_iter()
					.map(|(row, path)| ReplacedDiskLocation {
						id: row.uuid,
						name: row.name.unwrap_or_else(|| {
							let name = path.file_name().unwrap_or(path.as_os_str());
							name.to_string_lossy().into_owned()
						}),
						path,
					})
					.collect(),
				entry_count: entry_count as u64,
			}),
		})
	}
}

crate::register_library_query!(ReplacedDiskQuery, "locations.replaced_disk");

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct CompareDiskInput {
	pub locations: Vec<Uuid>,
	/// From `locations.replaced_disk`.
	pub new_disk: VolumeFingerprint,
	/// `next` of the part before. `None` starts at the beginning.
	pub after: Option<i32>,
}

pub struct CompareDiskQuery(CompareDiskInput);

impl LibraryQuery for CompareDiskQuery {
	type Input = CompareDiskInput;
	type Output = Comparison;

	fn from_input(input: Self::Input) -> QueryResult<Self> {
		Ok(Self(input))
	}

	async fn execute(
		self,
		context: Arc<CoreContext>,
		session: SessionContext,
	) -> QueryResult<Self::Output> {
		let library = library_of(&context, &session).await?;
		let CompareDiskInput {
			locations,
			new_disk,
			after,
		} = self.0;
		Ok(replace::compare(&library, &locations, &new_disk, after).await?)
	}
}

crate::register_library_query!(CompareDiskQuery, "locations.compare_disk");

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct AcceptDiskInput {
	/// Locations that go to the new disk. The others stay as they are.
	pub locations: Vec<Uuid>,
	/// Disk that was compared. The action refuses when another one is mounted by now.
	pub new_disk: VolumeFingerprint,
}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct AcceptDiskOutput {
	pub locations: Vec<Uuid>,
	/// The scans that compare the index with the new disk.
	pub jobs: Vec<Uuid>,
	/// Locations that are on the new disk, but whose scan did not start. Somebody has to rescan
	/// them: the automatic check trusts the dates of the folders, which a copy keeps.
	pub unscanned: Vec<Uuid>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AcceptDiskAction {
	input: AcceptDiskInput,
}

impl LibraryAction for AcceptDiskAction {
	type Input = AcceptDiskInput;
	type Output = AcceptDiskOutput;

	fn from_input(input: Self::Input) -> Result<Self, String> {
		Ok(Self { input })
	}

	async fn execute(
		self,
		library: Arc<Library>,
		context: Arc<CoreContext>,
	) -> Result<Self::Output, ActionError> {
		// Until the full scans run, see `replace::accept`.
		let _recovery = library.recovery.dispatch.lock().await;
		let AcceptDiskInput {
			locations,
			new_disk,
		} = self.input;
		let accepted = replace::accept(&library, &locations, &new_disk)
			.await
			.map_err(|e| ActionError::InvalidInput(e.to_string()))?;
		let mut output = AcceptDiskOutput {
			locations: accepted.iter().map(|location| location.uuid).collect(),
			jobs: Vec::new(),
			unscanned: Vec::new(),
		};
		for location in accepted.iter().filter(|row| row.index_mode != "none") {
			let scan = LocationRescanAction::new(LocationRescanInput {
				location_id: location.uuid,
				full_rescan: false,
			});
			// The locations have changed disks already, so this is no failure of the action.
			match scan.execute(library.clone(), context.clone()).await {
				Ok(started) => output.jobs.push(started.job_id),
				Err(error) => {
					tracing::warn!(%error, id = %location.uuid, "The scan of a new disk did not start");
					output.unscanned.push(location.uuid);
				}
			}
		}
		Ok(output)
	}

	fn action_kind(&self) -> &'static str {
		"locations.accept_disk"
	}
}

crate::register_library_action!(AcceptDiskAction, "locations.accept_disk");
