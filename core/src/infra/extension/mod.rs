//! # WASM Extensions
//!
//! Runs extensions as sandboxed WebAssembly modules. A guest reaches the rest of WingDrive
//! only through the host functions, and every call belongs to the one invocation that made
//! it. `README.md` in this folder describes the interface.
//!
//! - `manager`: loads and unloads extensions
//! - `guest`: compiles a module and runs its exports
//! - `host_functions`: the calls a guest can make
//! - `grants`: the folders that an extension may read
//! - `vdfs`: opens and reads files inside a grant
//! - `bridge`: runs operations of the Wire registry inside a grant
//! - `limits`: memory, instructions and answer size
//! - `wasm_job`: runs a job of an extension in the job system
//! - `job_control`: connects a running guest with its job
//! - `job_registry`: the job types that extensions registered
//! - `permissions`: what the manifest allows
//! - `types`: the manifest format

#[cfg(feature = "wasm")]
mod bridge;
#[cfg(feature = "wasm")]
mod grants;
#[cfg(feature = "wasm")]
mod guest;
#[cfg(feature = "wasm")]
mod host_functions;
#[cfg(feature = "wasm")]
mod job_control;
#[cfg(feature = "wasm")]
mod job_registry;
#[cfg(feature = "wasm")]
mod limits;
#[cfg(feature = "wasm")]
mod manager;
#[cfg(feature = "wasm")]
mod permissions;
#[cfg(feature = "wasm")]
mod types;
#[cfg(feature = "wasm")]
mod vdfs;
#[cfg(feature = "wasm")]
mod wasm_job;

#[cfg(feature = "wasm")]
pub use job_registry::{ExtensionJobRegistration, ExtensionJobRegistry};
#[cfg(feature = "wasm")]
pub use manager::{PluginError, PluginManager};
#[cfg(feature = "wasm")]
pub use permissions::ExtensionPermissions;
#[cfg(feature = "wasm")]
pub use types::{ExtensionManifest, PluginManifest};
#[cfg(feature = "wasm")]
pub use wasm_job::WasmJob;
