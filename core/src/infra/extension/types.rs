//! Types for the WASM plugin system

use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use uuid::Uuid;

/// Extension manifest (manifest.json)
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExtensionManifest {
	pub id: String,
	pub name: String,
	pub version: String,
	pub description: String,
	pub author: String,
	pub homepage: Option<String>,

	/// WASM file path (relative to manifest)
	pub wasm_file: PathBuf,

	/// Permissions required by this extension
	pub permissions: ManifestPermissions,

	/// Configuration schema (JSON Schema)
	#[serde(default)]
	pub config_schema: Option<serde_json::Value>,
}

/// Permission declaration in manifest
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ManifestPermissions {
	/// Calls this extension can make, e.g. ["vdfs.read", "query:files.directory_listing"].
	/// An entry that ends with `:` or `.` names all calls that start with it.
	pub methods: Vec<String>,

	/// Libraries this extension can access
	/// "*" = all libraries, or specific UUIDs
	#[serde(default = "default_all_libraries")]
	pub libraries: Vec<String>,

	/// Rate limits
	#[serde(default)]
	pub rate_limits: RateLimits,

	/// Network access (for HTTP proxy). No host function uses the network yet.
	#[serde(default)]
	pub network_access: Vec<String>,

	/// The most memory one invocation can use. The host caps it, like the limits below.
	#[serde(default = "default_max_memory_mb")]
	pub max_memory_mb: usize,

	/// Instructions the guest may run between two host calls
	#[serde(default)]
	pub max_fuel: Option<u64>,

	/// The most bytes that one host call returns
	#[serde(default)]
	pub max_response_bytes: Option<usize>,
}

fn default_max_memory_mb() -> usize {
	512
}

fn default_all_libraries() -> Vec<String> {
	vec!["*".to_string()]
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RateLimits {
	#[serde(default = "default_requests_per_minute")]
	pub requests_per_minute: usize,

	/// Read but not enforced: the job system runs one job per worker.
	#[serde(default = "default_concurrent_jobs")]
	pub concurrent_jobs: usize,
}

fn default_requests_per_minute() -> usize {
	1000
}

fn default_concurrent_jobs() -> usize {
	10
}

impl Default for RateLimits {
	fn default() -> Self {
		Self {
			requests_per_minute: 1000,
			concurrent_jobs: 10,
		}
	}
}

impl Default for ManifestPermissions {
	fn default() -> Self {
		Self {
			methods: vec![],
			libraries: vec!["*".to_string()],
			rate_limits: RateLimits::default(),
			network_access: vec![],
			max_memory_mb: default_max_memory_mb(),
			max_fuel: None,
			max_response_bytes: None,
		}
	}
}

/// Alias for consistency with other code
pub type PluginManifest = ExtensionManifest;

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn manifests_fill_in_permission_defaults() {
		let manifest: ExtensionManifest = serde_json::from_value(serde_json::json!({
			"id": "finance",
			"name": "Finance",
			"version": "0.1.0",
			"description": "Receipts",
			"author": "WingDrive",
			"homepage": null,
			"wasm_file": "finance.wasm",
			"permissions": {"methods": ["vdfs."]}
		}))
		.unwrap();
		assert_eq!(manifest.permissions.libraries, vec!["*"]);
		assert_eq!(manifest.permissions.rate_limits.requests_per_minute, 1000);
		assert_eq!(manifest.permissions.rate_limits.concurrent_jobs, 10);
		assert!(manifest.permissions.network_access.is_empty());
		assert_eq!(manifest.permissions.max_memory_mb, 512);
		assert!(manifest.permissions.max_fuel.is_none());
		assert!(manifest.config_schema.is_none());

		let limits: RateLimits = serde_json::from_value(serde_json::json!({})).unwrap();
		assert_eq!(limits.requests_per_minute, 1000);
		assert_eq!(limits.concurrent_jobs, 10);
		let defaults = ManifestPermissions::default();
		assert_eq!(defaults.max_memory_mb, 512);
		assert_eq!(defaults.libraries, vec!["*"]);
		assert!(defaults.methods.is_empty());
	}
}
