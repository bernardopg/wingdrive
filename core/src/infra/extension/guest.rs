//! # Guest Execution
//!
//! Compiles an extension once and runs each invocation of it in an instance of its own.
//! Two invocations share no guest memory, and everything the host keeps for one, such as
//! its environment, is dropped when it ends.
//!
//! Guest code is synchronous and can run for as long as it wants, so every function here
//! blocks. Call them from `tokio::task::spawn_blocking`, never from an async worker.

use std::sync::Arc;

use thiserror::Error;
use wasmer::{imports, Engine, Function, FunctionEnv, Instance, Module, RuntimeError, Store};

use super::{
	host_functions::{self as host, PluginEnv},
	limits::{limited_engine, FuelGauge, ResourceLimits},
};

/// Exit codes of a job export, see `JobResult::to_exit_code` in the SDK.
pub(super) const EXIT_COMPLETED: i32 = 0;
pub(super) const EXIT_INTERRUPTED: i32 = 1;
pub(super) const EXIT_FAILED: i32 = 2;

#[derive(Debug, Error)]
pub(super) enum GuestError {
	/// The guest code trapped, for example in a panic.
	#[error("{0}")]
	Trapped(String),
	/// The host did not start the guest or stopped it.
	#[error("{0}")]
	Stopped(String),
}

impl From<String> for GuestError {
	fn from(message: String) -> Self {
		Self::Stopped(message)
	}
}

impl From<RuntimeError> for GuestError {
	fn from(trap: RuntimeError) -> Self {
		match trap.downcast_ref::<host::HostStop>() {
			Some(stop) => Self::Stopped(stop.to_string()),
			None => Self::Trapped(format!("the guest trapped: {}", trap.message())),
		}
	}
}

/// The compiled module of an extension.
pub(super) struct Guest {
	engine: Engine,
	module: Module,
}

impl Guest {
	pub(super) fn compile(wasm: &[u8], limits: ResourceLimits) -> Result<Self, String> {
		let engine = limited_engine(limits);
		let module = Module::new(&engine, wasm).map_err(|e| e.to_string())?;
		Ok(Self { engine, module })
	}

	/// Runs `plugin_init`, in which an extension registers its jobs.
	pub(super) fn init(&self, env: PluginEnv) -> Result<(), GuestError> {
		let mut invocation = Invocation::start(self, env)?;
		let Ok(init) = invocation
			.instance
			.exports
			.get_typed_function::<(), i32>(&invocation.store, "plugin_init")
		else {
			return Err("the module has no plugin_init() -> i32 export"
				.to_string()
				.into());
		};
		let result = init.call(&mut invocation.store);
		match invocation.finish(result)? {
			0 => Ok(()),
			code => Err(format!("plugin_init returned {code}").into()),
		}
	}

	/// Runs a job export with its context and state, and returns its exit code.
	pub(super) fn run_job(
		&self,
		env: PluginEnv,
		export: &str,
		context_json: &str,
		state_json: &str,
	) -> Result<i32, GuestError> {
		let mut invocation = Invocation::start(self, env)?;
		let job = invocation
			.instance
			.exports
			.get_typed_function::<(u32, u32, u32, u32), i32>(&invocation.store, export)
			.map_err(|e| format!("cannot call {export}: {e}"))?;
		let (context_ptr, context_len) = invocation.pass(context_json)?;
		let (state_ptr, state_len) = invocation.pass(state_json)?;
		let result = job.call(
			&mut invocation.store,
			context_ptr,
			context_len,
			state_ptr,
			state_len,
		);
		invocation.finish(result)
	}
}

/// One run of the guest: a store with a fresh instance in it.
struct Invocation {
	store: Store,
	instance: Instance,
	fuel: Arc<FuelGauge>,
}

impl Invocation {
	fn start(guest: &Guest, env: PluginEnv) -> Result<Self, GuestError> {
		let limits = env.limits;
		let mut store = Store::new(guest.engine.clone());
		let env = FunctionEnv::new(&mut store, env);

		macro_rules! host_functions {
			($($name:literal => $function:path),* $(,)?) => {
				imports! {
					"wingdrive" => {
						$($name => Function::new_typed_with_env(&mut store, &env, $function),)*
					}
				}
			};
		}
		let imports = host_functions! {
			"wingdrive_call" => host::wingdrive_call,
			"wingdrive_log" => host::wingdrive_log,
			"register_job" => host::register_job,
			"job_report_progress" => host::job_report_progress,
			"job_checkpoint" => host::job_checkpoint,
			"job_check_interrupt" => host::job_check_interrupt,
			"job_add_warning" => host::job_add_warning,
			"job_increment_bytes" => host::job_increment_bytes,
			"job_increment_items" => host::job_increment_items,
			"job_fail" => host::job_fail,
			"vdfs_open" => host::vdfs_open,
			"vdfs_size" => host::vdfs_size,
			"vdfs_read" => host::vdfs_read,
			"vdfs_close" => host::vdfs_close,
			"take_response" => host::take_response,
		};

		let instance =
			Instance::new(&mut store, &guest.module, &imports).map_err(|e| e.to_string())?;
		let memory = instance
			.exports
			.get_memory("memory")
			.map_err(|_| "the module exports no memory".to_string())?;
		let fuel = Arc::new(
			FuelGauge::of(&instance, limits)
				.ok_or_else(|| "the module was compiled without limits".to_string())?,
		);
		let env = env.as_mut(&mut store);
		env.memory = Some(memory.clone());
		env.fuel = Some(fuel.clone());
		Ok(Self {
			store,
			instance,
			fuel,
		})
	}

	/// A limit that is compiled into the guest shows up as a plain trap. This names it.
	fn finish<T>(&mut self, result: Result<T, RuntimeError>) -> Result<T, GuestError> {
		result.map_err(|trap| match self.fuel.exceeded(&mut self.store) {
			Some(limit) => GuestError::Stopped(limit.into()),
			None => trap.into(),
		})
	}

	/// Copies an argument into memory that the guest reserves for it.
	fn pass(&mut self, argument: &str) -> Result<(u32, u32), GuestError> {
		if argument.is_empty() {
			return Ok((0, 0));
		}
		let len =
			i32::try_from(argument.len()).map_err(|_| "the job state is too large".to_string())?;
		let ptr = self
			.instance
			.exports
			.get_typed_function::<i32, u32>(&self.store, "wasm_alloc")
			.map_err(|e| format!("cannot call wasm_alloc: {e}"))?
			.call(&mut self.store, len)?;
		if ptr == 0 {
			return Err("the guest has no memory left for the job state"
				.to_string()
				.into());
		}
		self.instance
			.exports
			.get_memory("memory")
			.map_err(|e| e.to_string())?
			.view(&self.store)
			.write(u64::from(ptr), argument.as_bytes())
			.map_err(|_| format!("wasm_alloc returned memory outside the guest: {len} at {ptr}"))?;
		Ok((ptr, argument.len() as u32))
	}
}
