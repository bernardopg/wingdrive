//! Runtime job registry for WASM extensions
//!
//! Allows extensions to register custom job types at runtime that integrate
//! with the core job system.

use crate::infra::extension::WasmJob;
use std::collections::HashMap;
use std::sync::RwLock;

/// Metadata for a registered extension job
#[derive(Debug, Clone)]
pub struct ExtensionJobRegistration {
	/// Extension ID (e.g., "finance")
	pub extension_id: String,
	/// Job name (e.g., "email_scan")
	pub job_name: String,
	/// Full qualified name (e.g., "finance:email_scan")
	pub full_name: String,
	/// WASM export function name (e.g., "execute_email_scan")
	pub export_fn: String,
	/// Whether this job supports resumption
	pub resumable: bool,
}

/// Runtime registry for extension-defined jobs
pub struct ExtensionJobRegistry {
	/// Map from full job name (e.g., "finance:email_scan") to registration
	jobs: RwLock<HashMap<String, ExtensionJobRegistration>>,
}

impl ExtensionJobRegistry {
	/// Create a new empty registry
	pub fn new() -> Self {
		Self {
			jobs: RwLock::new(HashMap::new()),
		}
	}

	/// Register a new extension job
	pub fn register(
		&self,
		extension_id: String,
		job_name: String,
		export_fn: String,
		resumable: bool,
	) -> Result<(), String> {
		let full_name = format!("{}:{}", extension_id, job_name);

		let registration = ExtensionJobRegistration {
			extension_id: extension_id.clone(),
			job_name: job_name.clone(),
			full_name: full_name.clone(),
			export_fn: export_fn.clone(),
			resumable,
		};

		let mut jobs = self.jobs.write().unwrap_or_else(|poisoned| {
			tracing::warn!("Extension job registry lock was poisoned, recovering");
			poisoned.into_inner()
		});

		// Check for duplicates
		if jobs.contains_key(&full_name) {
			return Err(format!(
				"Job '{}' is already registered by extension '{}'",
				job_name, extension_id
			));
		}

		tracing::info!("Registered extension job: {} -> {}", full_name, export_fn);

		jobs.insert(full_name, registration);
		Ok(())
	}

	/// Check if a job name is registered
	pub fn has_job(&self, full_name: &str) -> bool {
		self.jobs
			.read()
			.unwrap_or_else(|poisoned| {
				tracing::warn!("Extension job registry lock was poisoned, recovering");
				poisoned.into_inner()
			})
			.contains_key(full_name)
	}

	/// Get registration info for a job
	pub fn get_job(&self, full_name: &str) -> Option<ExtensionJobRegistration> {
		self.jobs
			.read()
			.unwrap_or_else(|poisoned| {
				tracing::warn!("Extension job registry lock was poisoned, recovering");
				poisoned.into_inner()
			})
			.get(full_name)
			.cloned()
	}

	/// Create a WasmJob instance from a registered job name
	pub fn create_wasm_job(&self, full_name: &str, state_json: String) -> Result<WasmJob, String> {
		let registration = self
			.get_job(full_name)
			.ok_or_else(|| format!("Extension job '{}' not found", full_name))?;

		Ok(WasmJob {
			extension_id: registration.extension_id,
			export_fn: registration.export_fn,
			state_json,
			resumable: registration.resumable,
		})
	}

	/// Whether the extension registered this export as a job. A stored job names its
	/// export, and an update of the extension may have removed it.
	pub fn has_export(&self, extension_id: &str, export_fn: &str) -> bool {
		self.list_jobs_for_extension(extension_id)
			.iter()
			.any(|job| job.export_fn == export_fn)
	}

	/// List all registered jobs for an extension
	pub fn list_jobs_for_extension(&self, extension_id: &str) -> Vec<ExtensionJobRegistration> {
		self.jobs
			.read()
			.unwrap_or_else(|poisoned| {
				tracing::warn!("Extension job registry lock was poisoned, recovering");
				poisoned.into_inner()
			})
			.values()
			.filter(|reg| reg.extension_id == extension_id)
			.cloned()
			.collect()
	}

	/// List all registered extension jobs
	pub fn list_all_jobs(&self) -> Vec<ExtensionJobRegistration> {
		self.jobs
			.read()
			.unwrap_or_else(|poisoned| {
				tracing::warn!("Extension job registry lock was poisoned, recovering");
				poisoned.into_inner()
			})
			.values()
			.cloned()
			.collect()
	}

	/// Unregister all jobs for an extension (called on unload)
	pub fn unregister_extension_jobs(&self, extension_id: &str) -> usize {
		let mut jobs = self.jobs.write().unwrap_or_else(|poisoned| {
			tracing::warn!("Extension job registry lock was poisoned, recovering");
			poisoned.into_inner()
		});
		let before_count = jobs.len();

		jobs.retain(|_, reg| reg.extension_id != extension_id);

		let removed = before_count - jobs.len();
		if removed > 0 {
			tracing::info!(
				"Unregistered {} job(s) for extension '{}'",
				removed,
				extension_id
			);
		}

		removed
	}
}

impl Default for ExtensionJobRegistry {
	fn default() -> Self {
		Self::new()
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn jobs_register_once_per_extension_and_unregister_together() {
		let registry = ExtensionJobRegistry::default();
		registry
			.register("finance".into(), "scan".into(), "execute_scan".into(), true)
			.unwrap();
		registry
			.register(
				"finance".into(),
				"report".into(),
				"execute_report".into(),
				false,
			)
			.unwrap();
		registry
			.register(
				"photos".into(),
				"scan".into(),
				"execute_photos".into(),
				true,
			)
			.unwrap();

		let duplicate = registry
			.register("finance".into(), "scan".into(), "other".into(), false)
			.unwrap_err();
		assert!(duplicate.contains("already registered"), "{duplicate}");

		assert!(registry.has_job("finance:scan"));
		assert!(!registry.has_job("finance:missing"));
		let scan = registry.get_job("finance:scan").unwrap();
		assert_eq!(scan.export_fn, "execute_scan");
		assert!(scan.resumable);
		assert_eq!(scan.job_name, "scan");
		assert_eq!(registry.list_jobs_for_extension("finance").len(), 2);
		assert_eq!(registry.list_all_jobs().len(), 3);

		let job = registry
			.create_wasm_job("photos:scan", "{\"count\":1}".into())
			.unwrap();
		assert_eq!(job.extension_id, "photos");
		assert_eq!(job.export_fn, "execute_photos");
		assert_eq!(job.state_json, "{\"count\":1}");
		assert!(job.resumable);
		assert!(registry.has_export("photos", "execute_photos"));
		assert!(!registry.has_export("photos", "execute_scan"));
		assert!(registry
			.create_wasm_job("photos:missing", String::new())
			.unwrap_err()
			.contains("not found"));

		assert_eq!(registry.unregister_extension_jobs("finance"), 2);
		assert_eq!(registry.unregister_extension_jobs("finance"), 0);
		assert!(!registry.has_job("finance:scan"));
		assert!(registry.has_job("photos:scan"));
	}
}
