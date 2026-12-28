//! Queries for the second copies: the preview, the folders that can receive copies and the runs

use std::{collections::BTreeMap, sync::Arc};

use super::{
	input::{ProtectPreviewInput, ProtectRunsInput, ProtectTargetsInput},
	output::{
		BlockedFile, BlockedFiles, PlannedCopy, ProtectPreviewOutput, ProtectRunsOutput,
		ProtectTarget, ProtectTargetsOutput, TargetProblem,
	},
	plan::{source_disks, Plan},
	store,
	target::{locations, volume_name, volume_of, Target},
};
use crate::{
	context::CoreContext,
	infra::{
		api::SessionContext,
		fs::free_space::RESERVE_BYTES,
		query::{LibraryQuery, QueryError, QueryResult},
	},
	library::Library,
	ops::redundancy::copies::CopyIndex,
};

async fn library_of(
	context: &Arc<CoreContext>,
	session: &SessionContext,
) -> QueryResult<Arc<Library>> {
	let id = session
		.current_library_id
		.ok_or_else(|| QueryError::Internal("No library in session".to_string()))?;
	context
		.get_library(id)
		.await
		.ok_or(QueryError::LibraryNotFound(id))
}

/// Shows what a protect run would copy, and what it cannot copy and why. Writes nothing.
#[derive(Debug, Clone)]
pub struct ProtectPreviewQuery {
	pub input: ProtectPreviewInput,
}

impl LibraryQuery for ProtectPreviewQuery {
	type Input = ProtectPreviewInput;
	type Output = ProtectPreviewOutput;

	fn from_input(input: Self::Input) -> QueryResult<Self> {
		Ok(Self { input })
	}

	async fn execute(
		self,
		context: Arc<CoreContext>,
		session: SessionContext,
	) -> QueryResult<Self::Output> {
		let library = library_of(&context, &session).await?;
		let limit = self.input.limit.unwrap_or(100).min(1000) as usize;
		let folder = self.input.target;
		let plan = Plan::make(&library, &self.input.selection, &folder).await?;

		let listed = plan.files.iter().take(limit).map(|file| {
			let destination = folder.join(&file.place);
			async {
				PlannedCopy {
					file_id: file.file,
					source: file.source.clone(),
					is_name_taken: tokio::fs::symlink_metadata(&destination).await.is_ok(),
					destination,
					size: file.size,
				}
			}
		});
		let files = futures::future::join_all(listed).await;
		// In the order of the reasons, so that the answer is the same every time.
		let mut blocked: BTreeMap<u8, BlockedFiles> = BTreeMap::new();
		for entry in &plan.blocked {
			let group = blocked
				.entry(entry.problem as u8)
				.or_insert_with(|| BlockedFiles {
					problem: entry.problem,
					file_count: 0,
					total_bytes: 0,
					files: Vec::new(),
				});
			group.file_count += 1;
			group.total_bytes += entry.size;
			if group.files.len() < limit {
				group.files.push(BlockedFile {
					file_id: entry.file,
					path: entry.path.clone(),
					size: entry.size,
				});
			}
		}
		Ok(ProtectPreviewOutput {
			plan: plan.digest(&folder),
			can_start: plan.target.is_ok() && !plan.files.is_empty(),
			problem: plan.target.as_ref().err().copied(),
			target: folder,
			file_count: u32::try_from(plan.files.len()).unwrap_or(u32::MAX),
			total_bytes: plan.total_bytes,
			covered_count: plan.covered,
			left_out_count: plan.left_out,
			available_bytes: plan.available_bytes,
			reserve_bytes: RESERVE_BYTES,
			files,
			blocked: blocked.into_values().collect(),
		})
	}
}

crate::register_library_query!(ProtectPreviewQuery, "redundancy.protect_preview");

/// Lists the locations of this device as places for copies, with the reason against each one that
/// cannot be used.
#[derive(Debug, Clone)]
pub struct ProtectTargetsQuery {
	pub input: ProtectTargetsInput,
}

impl LibraryQuery for ProtectTargetsQuery {
	type Input = ProtectTargetsInput;
	type Output = ProtectTargetsOutput;

	fn from_input(input: Self::Input) -> QueryResult<Self> {
		Ok(Self { input })
	}

	async fn execute(
		self,
		context: Arc<CoreContext>,
		session: SessionContext,
	) -> QueryResult<Self::Output> {
		let library = library_of(&context, &session).await?;
		let db = library.db().conn();
		let copies = CopyIndex::load(db).await?;
		let sources = source_disks(&library, &copies, &self.input.selection).await?;
		let locations = locations(db).await?;
		let mut targets = Vec::with_capacity(locations.len());
		for location in &locations {
			let found = Target::find(&library, &copies, &locations, location.root()).await;
			let is_same_disk = |disk: &String| {
				!sources.is_empty() && sources.iter().all(|source| source.as_ref() == Some(disk))
			};
			targets.push(ProtectTarget {
				location_id: location.uuid,
				name: location.display_name(),
				path: location.root().to_path_buf(),
				volume_name: volume_of(&copies, location.volume_id)
					.and_then(|volume| volume_name(&volume.model)),
				available_bytes: found.as_ref().ok().and_then(Target::free_bytes),
				problem: match &found {
					Ok(target) if is_same_disk(&target.disk) => Some(TargetProblem::SameDisk),
					Ok(_) => None,
					Err(problem) => Some(*problem),
				},
			});
		}
		Ok(ProtectTargetsOutput { targets })
	}
}

crate::register_library_query!(ProtectTargetsQuery, "redundancy.protect_targets");

/// Lists protect runs with their progress and the files that they left at risk.
#[derive(Debug, Clone)]
pub struct ProtectRunsQuery {
	pub input: ProtectRunsInput,
}

impl LibraryQuery for ProtectRunsQuery {
	type Input = ProtectRunsInput;
	type Output = ProtectRunsOutput;

	fn from_input(input: Self::Input) -> QueryResult<Self> {
		Ok(Self { input })
	}

	async fn execute(
		self,
		context: Arc<CoreContext>,
		session: SessionContext,
	) -> QueryResult<Self::Output> {
		let library = library_of(&context, &session).await?;
		let limit = u64::from(self.input.limit.unwrap_or(10).min(100));
		Ok(ProtectRunsOutput {
			runs: store::runs(store::db(&library), self.input.run_id, limit).await?,
		})
	}
}

crate::register_library_query!(ProtectRunsQuery, "redundancy.protect_runs");
