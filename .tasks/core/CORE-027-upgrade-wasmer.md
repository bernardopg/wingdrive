---
id: CORE-027
title: "Resolve the Wasmer upgrade constraint"
status: To Do
assignee: bernardopg
parent: PLUG-000
priority: High
milestone: M9
sprint: S18
tags: [core, plugins, wasm, dependencies, windows]
related_tasks: [PLUG-001, CORE-032]
last_updated: 2026-12-26
whitepaper: Section 6.7
---

## Outcome

Reproduce the store ownership issue before changing the pinned runtime or execution backend.

## Acceptance test

- [ ] Record compiler results on supported targets, run the fixture extension and verify cancellation. Remove the version exception only after compatibility passes.

## Engineering notes and existing criteria

## Description

`core/Cargo.toml` pins `wasmer = "=7.1.0"`. Dependabot's cargo group of 2026-11-28 (#578) moved it
to 7.5.0 and CI failed on two counts:

- Linux: `future cannot be sent between threads safely` in `core/src/infra/daemon/rpc.rs`
  (`tokio::spawn` over `Arc<Core>`). Since 7.4 Wasmer's store holds a
  `dyn FnOnce(StoreMut<'a>) -> Result<OnCalledAction, ...>` callback that is not `Send`.
- Windows: `wasmer-compiler-cranelift` 7.5.0 stops with "The Cranelift compiler backend is not
  supported on Windows. Use the V8 backend instead."

Wasmer is ignored in `.github/dependabot.yml` until this task is done.

## Implementation Steps

- [ ] Check whether a newer Wasmer restores `Send` on the store, or keep the store off the
      `Send` path (own thread or `spawn_local` for the extension runtime).
- [ ] Pick a backend that builds on Linux, Windows and macOS (Cranelift, Singlepass, LLVM or V8).
- [ ] Bump the pin, drop the Dependabot ignore and the comment above the pin.

## Acceptance Criteria

- [ ] `cargo clippy --workspace` passes on Linux and Windows CI with the new Wasmer.
- [ ] The test extension loads and runs (`extensions/test-extension`).

## Findings (2026-12-26)

Merged in #804 at 37eac8007 (documentation only). The full record is in [docs/ci/wasmer-upgrade-2026-12-26.md](../../docs/ci/wasmer-upgrade-2026-12-26.md). The task stays open and the pin stays at 7.1.0, because no published release meets the acceptance test.

- `Store` stopped being `Send` in 7.2.0, not 7.4. Reproduced with 7.5.0 and 7.6.0.
- Cranelift stopped compiling on Windows in 7.3.0, not 7.5. 7.6.0 and 8.0.0-alpha.4 still refuse it. V8 is the only backend left there, with a 152 MB download and a C runtime that conflicts with ours.
- wasmi 2.0.6 and Wasmtime 52.0.1 keep `Send` and pass `cargo check` for Windows. They are the candidates if Wasmer does not change.
- Cancellation cannot be verified on any runtime yet, because extension jobs do not run guest code. [CORE-032](CORE-032-run-extension-jobs-in-the-wasm-guest.md) comes first.
