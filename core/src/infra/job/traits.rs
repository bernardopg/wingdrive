//! Core traits for defining jobs

use super::{
	context::JobContext,
	error::JobResult,
	output::JobOutput,
	types::{ErasedJob, JobSchema},
};
use async_trait::async_trait;
use serde::{de::DeserializeOwned, Serialize};
use std::any::Any;

/// Main trait for defining a job
pub trait Job: Serialize + DeserializeOwned + Send + Sync + 'static {
	/// Job name - must be unique
	const NAME: &'static str;

	/// Whether this job can be resumed after interruption
	const RESUMABLE: bool = true;

	/// Whether a cancel drops the running job, wherever it waits, and with it the file it works on.
	///
	/// Any other job stops where it next calls `JobContext::check_interrupt`, which can be a long
	/// way off for a job that hands a whole file to an encoder. Set this when dropping the job
	/// leaves nothing half done that a user could see: child processes end, and unfinished files
	/// go away. A pause never drops a job, because its state has to be whole.
	const CANCEL_BY_DROP: bool = false;

	/// Schema version for migrations
	const VERSION: u32 = 1;

	/// Optional description
	const DESCRIPTION: Option<&'static str> = None;

	/// The location this job works on, if it works on one.
	///
	/// Removing a location cancels its live jobs, so a walk or a thumbnail
	/// batch cannot keep writing rows for a location that no longer exists.
	fn location_scope(&self) -> Option<uuid::Uuid> {
		None
	}

	/// Get the job schema
	fn schema() -> JobSchema {
		JobSchema {
			name: Self::NAME,
			resumable: Self::RESUMABLE,
			version: Self::VERSION,
			description: Self::DESCRIPTION,
		}
	}
}

/// Handler trait that defines job execution logic
#[async_trait]
pub trait JobHandler: Job {
	/// Output type for this job
	type Output: Into<JobOutput> + Send;

	/// Run the job
	async fn run(&mut self, ctx: JobContext<'_>) -> JobResult<Self::Output>;

	/// Called when job is paused (optional)
	async fn on_pause(&mut self, _ctx: &JobContext<'_>) -> JobResult {
		Ok(())
	}

	/// Called when job is resumed (optional)
	async fn on_resume(&mut self, _ctx: &JobContext<'_>) -> JobResult {
		Ok(())
	}

	/// Called when job is cancelled (optional)
	async fn on_cancel(&mut self, _ctx: &JobContext<'_>) -> JobResult {
		Ok(())
	}

	/// Check if this job is resuming from a previous state (optional)
	fn is_resuming(&self) -> bool {
		false // Default implementation for non-resumable jobs
	}
}

/// Trait for jobs that can be serialized
pub trait SerializableJob: Job {
	/// Serialize job state
	fn serialize_state(&self) -> JobResult<Vec<u8>> {
		rmp_serde::to_vec_named(self)
			.map_err(|e| super::error::JobError::serialization(format!("{}", e)))
	}

	/// Deserialize job state
	fn deserialize_state(data: &[u8]) -> JobResult<Self> {
		// Try named first (more robust to field reordering/additions), fallback to non-named for legacy
		rmp_serde::from_slice::<Self>(data)
			.map_err(|e| super::error::JobError::serialization(format!("{}", e)))
	}
}

// Blanket implementation for all Jobs
impl<T: Job> SerializableJob for T {}

/// Progress reporter trait for jobs with custom progress
pub trait ProgressReporter {
	/// Progress type for this job
	type Progress: super::progress::JobProgress;
}

/// Resource requirements for a job
pub trait ResourceRequirements {
	/// Maximum number of concurrent instances
	fn max_concurrent() -> Option<usize> {
		None
	}

	/// Required resources
	fn required_resources() -> Vec<ResourceRequirement> {
		vec![]
	}
}

/// A required resource
#[derive(Debug, Clone)]
pub enum ResourceRequirement {
	/// Named resource (e.g., "gpu")
	Named(&'static str),
	/// Disk space in bytes
	DiskSpace(u64),
	/// Memory in bytes
	Memory(u64),
}

/// Job dependencies
pub trait JobDependencies {
	/// Jobs that must complete before this one
	fn dependencies() -> &'static [&'static str] {
		&[]
	}

	/// Jobs that should run after this one
	fn run_after() -> &'static [&'static str] {
		&[]
	}
}

/// A dyn-compatible trait for dynamic job operations
/// This is separate from Job to avoid serialization trait bounds
pub trait DynJob: Send + Sync {
	/// Job name for identification
	fn job_name(&self) -> &'static str;

	/// Whether this job should be persisted to the database
	/// Returns false for ephemeral jobs that run in the background without persistence
	fn should_persist(&self) -> bool {
		true
	}

	/// A stable key naming what this job operates on, when two dispatches
	/// with the same name and key are the same work. Dispatching a job whose
	/// (name, key) is already live returns the live job's handle instead of
	/// stacking a duplicate. `None` opts out.
	fn dedup_key(&self) -> Option<String> {
		None
	}

	/// Whether this job should emit progress events (even if not persisted to database)
	/// Volume indexing jobs are ephemeral but need events for UI progress tracking
	fn should_emit_events(&self) -> bool {
		self.should_persist() // Default: emit events if persisted
	}
}
