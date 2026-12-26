# WASM Extensions

Runs extensions as sandboxed WebAssembly modules, on Wasmer 7.1.0 with Cranelift. The feature `wasm` compiles it; it is
on by default and off on mobile.

An extension can register jobs, run them in the job system, and read files and folders that it was given. Nothing else
of WingDrive is reachable from a guest yet. No command, setting or screen loads an extension or grants it access: code
does both through `PluginManager`.

## Life of an extension

```rust
let plugins = core.plugin_manager.as_ref().unwrap().read().await;
plugins.load_plugin("test-extension").await?;
plugins.grant_access("test-extension", library_id, vec!["/home/sam/Receipts".into()]).await?;

library.jobs().dispatch_by_name("test-extension:counter", json!({ "target": 100 })).await?;

plugins.revoke_access("test-extension", library_id);
plugins.unload_plugin("test-extension").await?;
```

`load_plugin` reads `<data dir>/extensions/<id>/manifest.json` and the WASM file next to it, compiles the module and
calls `plugin_init`, where the extension registers its jobs. The folder and the `id` of the manifest must have the same
name. Unloading removes the job types and revokes the access. Extensions are not loaded when the daemon starts.

Every invocation gets a new instance of the module on a blocking thread, so a guest never holds an async worker and two
invocations share no memory. The host side of an invocation, with its open files, is dropped with it.

## Access

Access starts at none. A call that reads needs all of these:

1. The manifest names the call in `permissions.methods`. An entry matches the whole name, or a prefix that ends with
   `:` or `.`.
2. The manifest allows the library in `permissions.libraries`. A job of a library that it does not name does not start.
3. `grant_access` gave the extension a folder or a file of that library, and nobody revoked it.
4. The path is inside the grant after the disk resolved it. `..`, symbolic links and neighbours with the same prefix are
   judged by where they lead. The daemon's own data directory is never inside.

An invocation belongs to the library of its job, and a guest cannot name another one. Every read asks for the grant
again. After `revoke_access` returns, a running job receives nothing more, and its open handles stay dead even when the
same folder is granted again. Grants live in memory and are gone after a restart.

| Call | Name in `methods` |
| --- | --- |
| Open and read a file | `vdfs.read` |
| List a folder, at most 1000 entries | `query:files.directory_listing` |

Other operations of the Wire registry stay closed. An operation needs a rule in `scoped_payload` (`bridge.rs`) that ties
its input to the grant, and its output must not name anything outside.

## Limits

A manifest can lower a limit, never raise it. A guest that passes one is stopped, and its job fails with the reason. The
daemon and other jobs go on.

| Limit | Field in `permissions` | Default | Highest |
| --- | --- | --- | --- |
| Memory | `max_memory_mb` | 512 | 512 |
| Instructions between two host calls | `max_fuel` | 2,000,000,000 | 2,000,000,000 |
| Reading calls in a minute, for all jobs of the extension | `rate_limits.requests_per_minute` | 1000 | 60,000 |
| Bytes that one call returns | `max_response_bytes` | 1 MiB | 16 MiB |

Fixed limits: 64 open files, 600 log lines a minute (more are dropped and counted), 16 MiB for the state of a job,
1 MiB for any other argument, 10,000 table entries, 64 MiB for the module, 30 seconds for `plugin_init`.

Wasmer cannot interrupt a guest from outside, so `limits.rs` compiles a fuel counter into the module. A job gets full
fuel at every host call. A guest that ignores a pause or a cancel is not refuelled and runs out, and no host call works
for it 5 seconds after the request.

`rate_limits.concurrent_jobs` and `network_access` are read and not enforced. The job system runs one job per worker,
and a guest has no network.

## Interface

The host functions are imports of the module `wingdrive`. `crates/sdk` wraps them. Pointers and lengths are checked
against the memory of the guest, and a wrong one stops it.

| Function | Use |
| --- | --- |
| `wingdrive_log(level, ptr, len)` | Log line of the job, or of the daemon in `plugin_init` |
| `register_job(name_ptr, name_len, export_ptr, export_len, resumable) -> i32` | Only in `plugin_init` |
| `job_report_progress(fraction, ptr, len)` | Progress from 0 to 1 with a message |
| `job_checkpoint(ptr, len) -> i32` | Keeps the state, as JSON |
| `job_check_interrupt() -> i32` | 0 go on, 1 pause, 2 cancel |
| `job_add_warning(ptr, len)`, `job_increment_bytes(n)`, `job_increment_items(n)` | Log and metrics |
| `job_fail(ptr, len)` | The reason, before the job returns 2 or traps |
| `vdfs_open(ptr, len) -> i64` | Handle of a file |
| `vdfs_size(handle) -> i64` | Size when it was opened |
| `vdfs_read(handle, offset, ptr, len) -> i64` | Bytes read into the buffer, 0 at the end |
| `vdfs_close(handle) -> i64` | |
| `wingdrive_call(method_ptr, method_len, payload_ptr, payload_len) -> i64` | Size of the JSON answer |
| `take_response(ptr, len) -> i64` | Copies the answer, or the text of the last error |

Calls that answer an `i64` return a negative code for an error that the guest can handle: -1 denied, -2 not found, -3
expired handle, -4 invalid input, -5 failed.

A module exports `memory`, `wasm_alloc(size) -> ptr`, `plugin_init() -> i32` and one
`(ctx_ptr, ctx_len, state_ptr, state_len) -> i32` function per job, which returns 0 when it is done, 1 when it was
interrupted and 2 when it failed.

## Jobs

`WasmJob` runs a job export. The job collects the reports of the guest every 250 ms and stores the newest checkpoint
then, so a crash loses at most that much. A pause waits until the guest returns, and the job continues from its last
checkpoint. After a restart the job is paused. Resuming it needs the extension loaded and is refused before that,
because the job would fail and lose its state.

## Not here yet

- `ai.ocr`, `credentials.store` and `vdfs.write_sidecar`, or any other call that writes or leaves the device
- Queries, actions, agents and models of an extension. The SDK has their types so that code compiles, and most of those
  methods panic. See `crates/sdk/README.md`.
- Loading extensions at startup, installing them, and asking the user for access

## Tests

```bash
cargo test -p wing-core --lib infra::extension
cargo test -p wing-core --test wasm_extension_test --test wasm_job_execution_test --test wasm_bridge_test -- --test-threads=1
```

The tests run the committed `extensions/test-extension/test_extension.wasm`. Rebuild it with
`scripts/build-test-extension.sh` after a change to the SDK or to the extension. Guests that break the rules are
WebAssembly text in the tests.
