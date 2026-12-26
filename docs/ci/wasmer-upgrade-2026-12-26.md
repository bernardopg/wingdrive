# Wasmer upgrade review, 2026-12-26

CORE-027 asks for a Wasmer release that replaces the `=7.1.0` pin in `core/Cargo.toml`. No published release qualifies,
so the pin stays. This page records the evidence and the alternatives.

## Result by release

Each release was checked with a small crate that requires `wasmer::Store: Send`, on `x86_64-unknown-linux-gnu`. The
Windows column is `cargo check --target x86_64-pc-windows-msvc` with the default Cranelift backend.

| Wasmer | Store is `Send` | Cranelift compiles for Windows |
| --- | --- | --- |
| 7.1.0 | yes | yes |
| 7.2.0 | no | not checked |
| 7.2.1 | no | yes |
| 7.3.0 | no | no |
| 7.4.2 | no | no |
| 7.5.0 | no | no, from the source |
| 7.6.0 | no | no |

The older notes said the store lost `Send` in 7.4. It happened in 7.2.0. They also said that Cranelift left Windows in
7.5. It left in 7.3.0. The source of `wasmer-compiler-cranelift` 8.0.0-alpha.4 still rejects Windows.

## The store is not `Send`

With 7.5.0, `cargo check -p wing-core --lib` fails in `core/src/infra/daemon/rpc.rs`:

```text
error: future cannot be sent between threads safely
   --> core/src/infra/daemon/rpc.rs:201:8
    = help: the trait `Send` is not implemented for `dyn FnOnce(StoreMut<'a>) -> Result<OnCalledAction, Box<_>>`
note: captured value is not `Send`
    has type `Arc<Core>` which is not `Send`
```

Wasmer 7.6.0 removes that callback ([#7151](https://github.com/wasmerio/wasmer/pull/7151)). The store still fails,
because the callback was one of several causes:

```text
error[E0277]: `NonNull<wasmer_vm::instance::Instance>` cannot be sent between threads safely
note: required because it appears within the type `VMInstance`
error[E0277]: `NonNull<VMTableDefinition>` cannot be sent between threads safely
error[E0277]: `NonNull<VMGlobalDefinition>` cannot be sent between threads safely
```

The upstream report is [wasmer-engine#239](https://github.com/wasmerio/wasmer-engine/issues/239), open on this date.

## Windows has one backend left

Upstream removed the compiler backends from Windows in [#6826](https://github.com/wasmerio/wasmer/pull/6826):

```text
error: The Cranelift compiler backend is not supported on Windows. Use the V8 backend instead.
  --> wasmer-compiler-cranelift-7.6.0/src/lib.rs:22:1
```

Singlepass has the same `compile_error!`, and the pull request drops the whole compiler backend, LLVM included. A
dedicated thread for the store would solve the `Send` problem. It does not solve this one.

## Alternatives

| Option | Verdict | Reason |
| --- | --- | --- |
| Wasmer 7.2.1, store on its own thread | rejected | Compiles for all targets, but the pin and the Dependabot exception stay. |
| Wasmer 7.6.0, store on its own thread, V8 on Windows | rejected | See below. |
| `unsafe impl Send` | rejected | Not allowed by the task. |
| Wasmtime 52.0.1 | possible follow-up | `Store` is `Send`. Checks for Windows without its default features. |
| wasmi 2.0.6 | possible follow-up | `Store` is `Send`. Checks for Windows. It is an interpreter, so guest code runs slower. |

V8 on Windows was rejected for these reasons:

- The build script downloads V8 11.9.7 without checking a hash. The Windows archive has 151,695,100 bytes. It holds a
  `v8.lib` of 1,871,746,786 bytes, and the script writes a second copy.
- The library is compiled for the static C runtime. `lld-link` refuses to link it with C++ objects that use the dynamic
  runtime: `/failifmismatch: mismatch detected for 'RuntimeLibrary'`, `MD_DynamicRelease` against `MT_StaticRelease`.
  The test used a small object with the `MD_DynamicRelease` marker, not a WingDrive build.
- It supports only x86_64 on Windows, and extensions would run on a different engine there.

Release builds of a minimal host for each runtime, stripped, on Linux:

| Runtime | Binary | Crates in `cargo tree -e normal` |
| --- | --- | --- |
| Wasmer 7.1.0 | 9,704,232 bytes | 178 |
| Wasmtime 52.0.1, features `std`, `runtime`, `cranelift`, `wat` | 11,234,344 bytes | 103 |
| wasmi 2.0.6 | 2,706,416 bytes | 17 |

The three hosts are not identical, so read the sizes as an estimate. The Wasmtime and wasmi hosts loaded
`test_extension.wasm`. The Wasmtime host also stopped an infinite guest loop from another thread with epoch
interruption, 200 ms after the start, which is when the interrupt was sent.

## Extension jobs do not run yet

CORE-032 and PLUG-002 changed this after the review: jobs run, pause and cancel, on the same pin. Wasmer 7.1.0 has no
way to interrupt a guest from another thread, so `core/src/infra/extension/limits.rs` compiles a fuel counter into the
module. The findings below are kept as they were.

The acceptance test also asks for a running extension job and its cancellation. Neither exists, with any runtime:

- `WasmJob::run` in `core/src/infra/extension/wasm_job.rs` checks that the extension is loaded and returns success. It
  never calls the export.
- `#[job]` in `crates/sdk-macros/src/job.rs` generates an export that never calls the job function. A direct call to
  `execute_test_counter` with a target of 10 returned 0 and logged "completed successfully", with no progress,
  checkpoint or interrupt call. The compiled module imports only `register_job` and `wingdrive_log`.
- `host_job_check_interrupt` always answers "not interrupted".

`core/tests/wasm_job_execution_test.rs` therefore passes without running guest code. Job execution has to be built before
any runtime can pass this part of the test.

## What to do next

1. Implement extension job execution and cancellation on the current pin, with a test that observes the guest progress.
2. Decide whether to replace Wasmer. wasmi is the smaller option and Wasmtime keeps compiled code. Both remove the
   `Send` and the Windows problems.
3. Keep the pin and the Dependabot exception until then. For a new Wasmer release, check both columns of the first table.
