//! Starts a protect run from an approved preview

use std::sync::Arc;

use serde::{Deserialize, Serialize};

use super::{
	input::ProtectInput, job::RedundancyProtectJob, output::ProtectOutput, plan::Plan, store,
};
use crate::{
	context::CoreContext,
	infra::{
		action::{error::ActionError, LibraryAction, ValidationResult},
		query::QueryError,
	},
	library::Library,
};

/// Copies files that only one disk holds to another disk, as `redundancy.protect_preview` showed.
///
/// Fails without copying anything when the plan is not the previewed one anymore, or when the
/// target has a problem. The files that the plan leaves out are not an error.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProtectAction {
	input: ProtectInput,
}

fn refused(message: impl Into<String>) -> ActionError {
	ActionError::Validation {
		field: "target".to_string(),
		message: message.into(),
	}
}

fn unplanned(error: QueryError) -> ActionError {
	match error {
		QueryError::InvalidInput(message) => refused(message),
		error => ActionError::Internal(error.to_string()),
	}
}

impl LibraryAction for ProtectAction {
	type Input = ProtectInput;
	type Output = ProtectOutput;

	fn from_input(input: Self::Input) -> Result<Self, String> {
		Ok(Self { input })
	}

	async fn validate(
		&self,
		_library: &Arc<Library>,
		_context: Arc<CoreContext>,
	) -> Result<ValidationResult, ActionError> {
		Ok(ValidationResult::Success { metadata: None })
	}

	async fn execute(
		self,
		library: Arc<Library>,
		_context: Arc<CoreContext>,
	) -> Result<Self::Output, ActionError> {
		let ProtectInput {
			selection,
			target: folder,
			plan: approved,
		} = self.input;
		let plan = Plan::make(&library, &selection, &folder)
			.await
			.map_err(unplanned)?;
		let target = match &plan.target {
			Ok(target) => target,
			Err(problem) => return Err(refused(problem.message())),
		};
		if plan.files.is_empty() {
			return Err(refused("no file can be copied to this folder"));
		}
		if plan.digest(&folder) != approved {
			return Err(ActionError::Validation {
				field: "plan".to_string(),
				message: "the files changed since the preview, so look at a new one".to_string(),
			});
		}
		let database = |error: sea_orm::DbErr| ActionError::Internal(error.to_string());
		let jobs = store::db(&library);
		let _starting = store::STARTING.lock().await;
		let run_id = store::create(jobs, &target.folder, &target.disk, &plan.files)
			.await
			.map_err(database)?;
		let job = match library
			.jobs()
			.dispatch(RedundancyProtectJob { run_id })
			.await
		{
			Ok(job) => job,
			Err(error) => {
				store::discard(jobs, run_id).await.map_err(database)?;
				return Err(ActionError::Job(error));
			}
		};
		// The job does the same when it starts. Until then a client can already ask for the run.
		store::set_job(jobs, run_id, job.id)
			.await
			.map_err(database)?;
		Ok(ProtectOutput {
			run_id,
			job_id: job.id.0,
			file_count: u32::try_from(plan.files.len()).unwrap_or(u32::MAX),
			total_bytes: plan.total_bytes,
		})
	}

	fn action_kind(&self) -> &'static str {
		"redundancy.protect"
	}
}

crate::register_library_action!(ProtectAction, "redundancy.protect");
