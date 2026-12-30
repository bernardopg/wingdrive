//! Derive macros for automatic job registration

use proc_macro::TokenStream;
use quote::quote;
use syn::{parse_macro_input, Data, DataStruct, DeriveInput};

/// Derive macro for automatic job registration
///
/// This macro generates the necessary code to automatically register a job type
/// with the job registry using the `inventory` crate.
///
/// Usage:
/// ```rust
/// use job_derive::Job;
///
/// #[derive(Job, Serialize, Deserialize)]
/// pub struct MyJob {
///     // job fields
/// }
///
/// impl JobHandler for MyJob {
///     // implementation
/// }
/// ```
#[proc_macro_derive(Job)]
pub fn derive_job(input: TokenStream) -> TokenStream {
	let input = parse_macro_input!(input as DeriveInput);
	let name = &input.ident;

	// Ensure this is a struct
	match &input.data {
		Data::Struct(DataStruct { .. }) => {}
		_ => {
			return syn::Error::new_spanned(&input.ident, "Job can only be derived for structs")
				.to_compile_error()
				.into();
		}
	};

	let expanded = quote! {
		// Auto-register the job using inventory
		inventory::submit! {
			crate::infra::job::types::JobRegistration {
				name: <#name as crate::infra::job::traits::Job>::NAME,
				resumable: <#name as crate::infra::job::traits::Job>::RESUMABLE,
				schema_fn: <#name as crate::infra::job::traits::Job>::schema,
				create_fn: |data| {
					let job: #name = serde_json::from_value(data)?;
					Ok(Box::new(job))
				},
				deserialize_fn: |data| {
					let job: #name = rmp_serde::from_slice(data)?;
					Ok(Box::new(job))
				},
				deserialize_dyn_fn: |data| {
					let job: #name = rmp_serde::from_slice(data)?;
					Ok(Box::new(job))
				},
			}
		}

		// Implement ErasedJob for the job type
		impl crate::infra::job::types::ErasedJob for #name {
			fn create_executor(
				self: Box<Self>,
				state: crate::infra::job::executor::JobExecutorState,
			) -> Box<dyn wing_task_system::Task<crate::infra::job::error::JobError>> {
				Box::new(crate::infra::job::executor::JobExecutor::new(*self, state))
			}

			fn serialize_state(&self) -> Result<Vec<u8>, crate::infra::job::error::JobError> {
				rmp_serde::to_vec(self)
					.map_err(|e| crate::infra::job::error::JobError::serialization(format!("{}", e)))
			}

			fn location_scope(&self) -> Option<uuid::Uuid> {
				<#name as crate::infra::job::traits::Job>::location_scope(self)
			}

			fn should_persist(&self) -> bool {
				<#name as crate::infra::job::traits::DynJob>::should_persist(self)
			}
		}
	};

	TokenStream::from(expanded)
}
