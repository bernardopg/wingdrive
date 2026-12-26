//! # Guest Limits
//!
//! Bounds what a guest can take from the daemon. The host cannot suspend a running guest,
//! so the limits on instructions and memory are compiled into its code: [`Limiter`] adds a
//! fuel counter to every branch and refuses to grow memory past the limit. A guest that
//! passes a limit traps, and only its own invocation ends.
//!
//! Wasmer has a metering middleware, but it charges `memory.fill` like an `add`. A loop of
//! fills over the whole memory then runs for hours on a budget meant for seconds. Here such
//! an instruction also pays for the bytes that it touches.

use std::{
	fmt,
	sync::{Arc, OnceLock},
};

use wasmer::{
	sys::{
		CompilerConfig, Cranelift, EngineBuilder, Features, FunctionMiddleware, MiddlewareError,
		MiddlewareReaderState, ModuleMiddleware,
	},
	wasmparser::{BlockType, Operator},
	AsStoreMut, Engine, ExportIndex, Global, GlobalInit, GlobalType, Instance, LocalFunctionIndex,
	ModuleInfo, Mutability, Pages, Type, Value, WASM_PAGE_SIZE,
};

use super::types::ManifestPermissions;

/// Instructions a guest may run between two host calls. It also bounds how long a guest can
/// ignore a cancel: an empty loop, which pays for every branch, takes 5 seconds for it
/// on a 4-core cloud VM.
const MAX_FUEL: u64 = 2_000_000_000;
const MAX_MEMORY_MB: usize = 512;
const MAX_RESPONSE_BYTES: usize = 16 * 1024 * 1024;
const DEFAULT_RESPONSE_BYTES: usize = 1024 * 1024;
/// Entries of a guest table. Compilers use one entry per function pointer.
const MAX_TABLE_ENTRIES: u32 = 10_000;

/// The largest module that is compiled.
pub(super) const MAX_MODULE_BYTES: u64 = 64 * 1024 * 1024;

const FUEL: &str = "wingdrive_fuel";
const STOP: &str = "wingdrive_stop";
const OUT_OF_FUEL: i32 = 1;
const OUT_OF_MEMORY: i32 = 2;

/// The limits of one extension. A manifest can lower them but never raise them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct ResourceLimits {
	pub memory_pages: u32,
	pub fuel: u64,
	/// The most bytes that one host call returns.
	pub response_bytes: usize,
}

impl ResourceLimits {
	pub(super) fn from_manifest(permissions: &ManifestPermissions) -> Self {
		let memory_mb = permissions.max_memory_mb.clamp(1, MAX_MEMORY_MB);
		Self {
			memory_pages: (memory_mb * 1024 * 1024 / WASM_PAGE_SIZE) as u32,
			fuel: permissions
				.max_fuel
				.map_or(MAX_FUEL, |fuel| fuel.clamp(1, MAX_FUEL)),
			response_bytes: permissions
				.max_response_bytes
				.unwrap_or(DEFAULT_RESPONSE_BYTES)
				.clamp(1, MAX_RESPONSE_BYTES),
		}
	}
}

/// Creates an engine that compiles the limits into one module. Only the WebAssembly features
/// that compilers use by default are on.
pub(super) fn limited_engine(limits: ResourceLimits) -> Engine {
	let mut features = Features::none();
	features
		.reference_types(true)
		.bulk_memory(true)
		.multi_value(true)
		.simd(true);
	let mut compiler = Cranelift::default();
	compiler.push_middleware(Arc::new(Limiter {
		limits,
		globals: OnceLock::new(),
	}));
	EngineBuilder::new(compiler)
		.set_features(Some(features))
		.into()
}

/// The fuel counter of a running instance.
pub(super) struct FuelGauge {
	fuel: Global,
	stop: Global,
	full: u64,
}

impl FuelGauge {
	pub(super) fn of(instance: &Instance, limits: ResourceLimits) -> Option<Self> {
		Some(Self {
			fuel: instance.exports.get_global(FUEL).ok()?.clone(),
			stop: instance.exports.get_global(STOP).ok()?.clone(),
			full: limits.fuel,
		})
	}

	pub(super) fn refill(&self, store: &mut impl AsStoreMut) {
		// The global is a mutable i64 that this module added, so setting it cannot fail.
		let _ = self.fuel.set(store, Value::I64(self.full as i64));
	}

	/// The limit that stopped the guest, if one did.
	pub(super) fn exceeded(&self, store: &mut impl AsStoreMut) -> Option<&'static str> {
		match self.stop.get(store) {
			Value::I32(OUT_OF_FUEL) => {
				Some("the guest ran out of fuel: it did not call the host in time")
			}
			Value::I32(OUT_OF_MEMORY) => Some("the guest reached its memory limit"),
			_ => None,
		}
	}
}

/// Indexes of the globals that the limiter adds to a module.
#[derive(Debug, Clone, Copy)]
struct Globals {
	fuel: u32,
	stop: u32,
	scratch: u32,
}

/// Compiles the limits into the one module that its engine compiles.
struct Limiter {
	limits: ResourceLimits,
	globals: OnceLock<Globals>,
}

impl fmt::Debug for Limiter {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		f.debug_tuple("Limiter").field(&self.limits).finish()
	}
}

fn refuse(message: impl Into<String>) -> MiddlewareError {
	MiddlewareError::new("limits", message)
}

impl ModuleMiddleware for Limiter {
	fn generate_function_middleware(&self, _: LocalFunctionIndex) -> Box<dyn FunctionMiddleware> {
		Box::new(FunctionLimiter {
			globals: *self
				.globals
				.get()
				.expect("the module is transformed before its functions"),
			unpaid: 0,
		})
	}

	fn transform_module_info(&self, module: &mut ModuleInfo) -> Result<(), MiddlewareError> {
		let limit = Pages(self.limits.memory_pages);
		for memory in module.memories.values_mut() {
			if memory.minimum > limit {
				return Err(refuse(format!(
					"the module needs {} MiB of memory and may use {} MiB",
					memory.minimum.0 / 16,
					limit.0 / 16
				)));
			}
			memory.maximum = Some(memory.maximum.map_or(limit, |maximum| maximum.min(limit)));
		}
		for table in module.tables.values_mut() {
			if table.minimum > MAX_TABLE_ENTRIES {
				return Err(refuse(format!(
					"the module has a table of {} entries and may use {MAX_TABLE_ENTRIES}",
					table.minimum
				)));
			}
			let maximum = table.maximum.unwrap_or(MAX_TABLE_ENTRIES);
			table.maximum = Some(maximum.min(MAX_TABLE_ENTRIES));
		}

		let mut add = |ty, initial| {
			module.global_initializers.push(initial);
			module.globals.push(GlobalType::new(ty, Mutability::Var))
		};
		let fuel = add(Type::I64, GlobalInit::I64Const(self.limits.fuel as i64));
		let stop = add(Type::I32, GlobalInit::I32Const(0));
		let scratch = add(Type::I32, GlobalInit::I32Const(0));
		for (name, global) in [(FUEL, fuel), (STOP, stop)] {
			module
				.exports
				.insert(name.to_string(), ExportIndex::Global(global));
		}
		self.globals
			.set(Globals {
				fuel: fuel.as_u32(),
				stop: stop.as_u32(),
				scratch: scratch.as_u32(),
			})
			.map_err(|_| refuse("an engine compiles one module"))
	}
}

#[derive(Debug)]
struct FunctionLimiter {
	globals: Globals,
	/// Instructions since the last charge.
	unpaid: u64,
}

impl FunctionLimiter {
	/// Traps when `cost`, a sequence that leaves an i64, is more than the fuel that is left,
	/// and takes it from the fuel otherwise.
	fn charge<'a>(&self, cost: &[Operator<'a>], state: &mut MiddlewareReaderState<'a>) {
		let fuel = self.globals.fuel;
		state.push_operator(Operator::GlobalGet { global_index: fuel });
		state.extend(cost);
		state.push_operator(Operator::I64LtU);
		self.trap_if_true(OUT_OF_FUEL, state);
		state.push_operator(Operator::GlobalGet { global_index: fuel });
		state.extend(cost);
		state.push_operator(Operator::I64Sub);
		state.push_operator(Operator::GlobalSet { global_index: fuel });
	}

	fn trap_if_true(&self, reason: i32, state: &mut MiddlewareReaderState<'_>) {
		state.extend([
			Operator::If {
				blockty: BlockType::Empty,
			},
			Operator::I32Const { value: reason },
			Operator::GlobalSet {
				global_index: self.globals.stop,
			},
			Operator::Unreachable,
			Operator::End,
		]);
	}
}

/// Whether control can enter or leave the straight line of code here, which is where the
/// instructions before it must be paid for.
fn ends_a_block(operator: &Operator) -> bool {
	matches!(
		operator,
		Operator::Loop { .. }
			| Operator::End
			| Operator::If { .. }
			| Operator::Else
			| Operator::Br { .. }
			| Operator::BrTable { .. }
			| Operator::BrIf { .. }
			| Operator::Call { .. }
			| Operator::CallIndirect { .. }
			| Operator::Return
	)
}

/// For an instruction that takes a length from the top of the stack, how many of its units
/// cost one unit of fuel, as a power of two.
fn length_shift(operator: &Operator) -> Option<i64> {
	match operator {
		// Copies about eight bytes in the time of one instruction.
		Operator::MemoryFill { .. } | Operator::MemoryCopy { .. } | Operator::MemoryInit { .. } => {
			Some(3)
		}
		Operator::TableFill { .. }
		| Operator::TableCopy { .. }
		| Operator::TableInit { .. }
		| Operator::TableGrow { .. } => Some(0),
		_ => None,
	}
}

impl FunctionMiddleware for FunctionLimiter {
	fn feed<'a>(
		&mut self,
		operator: Operator<'a>,
		state: &mut MiddlewareReaderState<'a>,
	) -> Result<(), MiddlewareError> {
		self.unpaid += 1;
		let scratch = self.globals.scratch;
		if let Some(shift) = length_shift(&operator) {
			state.push_operator(Operator::GlobalSet {
				global_index: scratch,
			});
			self.charge(
				&[
					Operator::GlobalGet {
						global_index: scratch,
					},
					Operator::I64ExtendI32U,
					Operator::I64Const { value: shift },
					Operator::I64ShrU,
				],
				state,
			);
			state.push_operator(Operator::GlobalGet {
				global_index: scratch,
			});
		}
		if ends_a_block(&operator) {
			let cost = [Operator::I64Const {
				value: self.unpaid as i64,
			}];
			self.charge(&cost, state);
			self.unpaid = 0;
		}
		let grows_memory = matches!(operator, Operator::MemoryGrow { .. });
		state.push_operator(operator);
		if grows_memory {
			// Growing answers -1 past the limit. Allocators turn that into a trap without a
			// reason, so the guest stops here, where the reason is known.
			state.extend([
				Operator::GlobalSet {
					global_index: scratch,
				},
				Operator::GlobalGet {
					global_index: scratch,
				},
				Operator::I32Const { value: -1 },
				Operator::I32Eq,
			]);
			self.trap_if_true(OUT_OF_MEMORY, state);
			state.push_operator(Operator::GlobalGet {
				global_index: scratch,
			});
		}
		Ok(())
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn a_manifest_lowers_limits_and_never_raises_them() {
		let limits = |permissions: serde_json::Value| {
			ResourceLimits::from_manifest(&serde_json::from_value(permissions).unwrap())
		};
		let highest = ResourceLimits {
			memory_pages: 8192,
			fuel: MAX_FUEL,
			response_bytes: DEFAULT_RESPONSE_BYTES,
		};
		assert_eq!(limits(serde_json::json!({ "methods": [] })), highest);
		assert_eq!(
			limits(serde_json::json!({
				"methods": [],
				"max_memory_mb": 100_000,
				"max_fuel": u64::MAX,
				"max_response_bytes": usize::MAX,
			})),
			ResourceLimits {
				response_bytes: MAX_RESPONSE_BYTES,
				..highest
			}
		);
		assert_eq!(
			limits(serde_json::json!({
				"methods": [],
				"max_memory_mb": 0,
				"max_fuel": 0,
				"max_response_bytes": 0,
			})),
			ResourceLimits {
				memory_pages: 16,
				fuel: 1,
				response_bytes: 1,
			}
		);
	}
}
