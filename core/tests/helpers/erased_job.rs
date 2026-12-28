//! What `#[derive(Job)]` generates inside the core, for the job types of integration tests.

/// Expands to what `#[derive(Job)]` generates inside the core.
macro_rules! erased_job {
	($job:ty) => {
		impl wing_core::infra::job::types::ErasedJob for $job {
			fn create_executor(
				self: Box<Self>,
				state: wing_core::infra::job::executor::JobExecutorState,
			) -> Box<dyn wing_task_system::Task<wing_core::infra::job::error::JobError>> {
				Box::new(wing_core::infra::job::executor::JobExecutor::new(
					*self, state,
				))
			}

			fn serialize_state(&self) -> Result<Vec<u8>, wing_core::infra::job::error::JobError> {
				rmp_serde::to_vec(self).map_err(|e| {
					wing_core::infra::job::error::JobError::serialization(e.to_string())
				})
			}
		}

		inventory::submit! {
			wing_core::infra::job::types::JobRegistration {
				name: <$job as wing_core::infra::job::traits::Job>::NAME,
				resumable: <$job as wing_core::infra::job::traits::Job>::RESUMABLE,
				schema_fn: <$job as wing_core::infra::job::traits::Job>::schema,
				create_fn: |data| {
					let job: $job = serde_json::from_value(data)?;
					Ok(Box::new(job))
				},
				deserialize_fn: |data| {
					let job: $job = rmp_serde::from_slice(data)?;
					Ok(Box::new(job))
				},
				deserialize_dyn_fn: |data| {
					let job: $job = rmp_serde::from_slice(data)?;
					Ok(Box::new(job))
				},
			}
		}
	};
}
