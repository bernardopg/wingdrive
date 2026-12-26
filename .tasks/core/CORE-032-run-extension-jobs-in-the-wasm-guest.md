---
id: CORE-032
title: "Run extension jobs in the WASM guest"
status: Done
assignee: bernardopg
parent: PLUG-000
priority: High
milestone: M9
sprint: S18
tags: [core, plugins, wasm, jobs, bug]
related_tasks: [CORE-027, PLUG-002, PLUG-004, JOB-004]
last_updated: 2026-12-26
whitepaper: Section 6.7
---

## Description

An extension job reports success without running. Found by CORE-027 and confirmed in the code on 2026-12-26:

- `WasmJob::run` (`core/src/infra/extension/wasm_job.rs`) logs "WASM export call not yet implemented" and returns `JobOutput::Success`.
- The export that `#[job]` generates (`crates/sdk-macros`) does not call the job function.
- `host_job_check_interrupt` always answers 0, so a job cannot see that it was cancelled.

`wasm_job_execution_test` passes because it checks only the final status.

## Implementation Steps

- [x] Call the job export with its context and state, and map its result to the job status
- [x] Make the export of `#[job]` run the job function
- [x] Report progress and checkpoints, and pass pause and cancel to the guest
- [x] Make the test check the effect of the job, not only its status

## Acceptance Criteria

- [x] The counter job of `extensions/test-extension` counts to its target and reports progress
- [x] Cancelling the job stops the guest, and resuming continues from the checkpoint
- [x] A guest that fails or traps gives a failed job with its error
- [x] The daemon still answers while a job runs

## Evidence (2026-12-26)

Merged in #831 at f57086a. Checked at 7b80f965f on Linux (Ubuntu 24.04).

The export of `#[job]` runs the job function. `WasmJob` calls it in a new instance on a blocking thread, collects its reports every 250 ms and passes a pause or a cancel on.

| Item | Proof |
|---|---|
| The counter counts to its target and reports progress | `cargo test -p wing-core --test wasm_job_execution_test -- --test-threads=1`, `the_counter_counts_to_its_target` |
| Cancel stops the guest, resume continues from the checkpoint | `cancelling_stops_the_guest`, `a_paused_job_continues_from_its_checkpoint`, and `a_guest_that_ignores_a_cancel_is_stopped` in `wasm_bridge_test` |
| After a restart or a crash | `a_job_continues_after_a_restart_once_its_extension_is_loaded`, `a_job_continues_from_its_last_checkpoint_after_a_crash` |
| An error, a panic and a trap fail the job with their message | `an_error_a_panic_and_a_trap_fail_the_job_with_their_message` |
| The daemon answers meanwhile | `the_daemon_answers_while_a_guest_runs`, on a runtime with one thread |

All 7 cases of `wasm_job_execution_test` fail against the core of `main` at 1cf9fe1.

Limits: only Rust code loads an extension and grants it a folder, and an extension cannot write anything: [PLUG-004](PLUG-004-let-a-person-load-an-extension-and-choose-its-folders.md). The WASM suites ran on Linux only. A crash loses the checkpoints of the last 250 ms. Defects of the job system that concern every job are in [JOB-004](JOB-004-report-a-job-from-its-first-to-its-last-moment.md).
