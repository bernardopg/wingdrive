---
id: CORE-032
title: "Run extension jobs in the WASM guest"
status: To Do
assignee: bernardopg
parent: PLUG-000
priority: High
milestone: M9
sprint: S18
tags: [core, plugins, wasm, jobs, bug]
related_tasks: [CORE-027, PLUG-002]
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

- [ ] Call the job export with its context and state, and map its result to the job status
- [ ] Make the export of `#[job]` run the job function
- [ ] Report progress and checkpoints, and pass pause and cancel to the guest
- [ ] Make the test check the effect of the job, not only its status

## Acceptance Criteria

- [ ] The counter job of `extensions/test-extension` counts to its target and reports progress
- [ ] Cancelling the job stops the guest, and resuming continues from the checkpoint
- [ ] A guest that fails or traps gives a failed job with its error
- [ ] The daemon still answers while a job runs
