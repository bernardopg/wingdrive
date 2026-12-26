---
id: PLUG-002
title: "Expose a scoped VDFS bridge to WASM"
status: Done
assignee: bernardopg
parent: PLUG-000
priority: Medium
milestone: M9
sprint: S18
tags: [plugins, wasm, api, vdfs, wire]
whitepaper: Section 6.7
related_tasks: [CORE-032, PLUG-004]
last_updated: 2026-12-26
---

## Outcome

Audit the existing SDK and host calls. Bind library, path scope and resource limits to each extension invocation.

Resume from the evidence below. This work was partially complete in S09 and is queued for review. Recheck the remaining items on the current build.

## Acceptance test

- [x] Test allowed reads, a denied sibling, an expired handle and resource exhaustion. Verify no access survives revocation.

## Engineering notes and existing criteria

## Description

Define and implement the VDFS Plugin API bridge. This will be a secure, capability-based API that exposes a subset of the VDFS functionality to the sandboxed WASM plugins.

The key architectural insight: expose ONE generic `wingdrive_call()` function that routes to the existing Wire operation registry, reusing all daemon RPC infrastructure.

## Implementation Steps

1.  Design the API, focusing on security and a minimal set of capabilities.
    - Generic host function design complete
    - Routes through RpcServer::execute_json_operation()
2.  Implement the host-side functions that will be exposed to the WASM guest modules.
    - Skeleton exists in core/src/infra/extension/host_functions.rs
    - Needs: WASM memory interaction, full Wire bridge, error handling
3.  Implement the guest-side bindings for the API.
    - wingdrive-sdk with #[extension], #[job] macros
    - Beautiful API in extensions/test-extension/
4.  Ensure that plugins can only access the data and functionality they have been granted permission for.
    - Permission system in core/src/infra/extension/permissions.rs
    - Rate limiting included

## Remaining Work

- [x] Complete host_wingdrive_call() implementation
- [x] Add WASM memory read/write helpers
- Replaced: the bridge calls the handler of an allowed operation in the library of the job, not `RpcServer::execute_json_operation()`, which trusts its caller with the whole registry
- Moved to [PLUG-004](PLUG-004-let-a-person-load-an-extension-and-choose-its-folders.md): extension-specific operations (ai.ocr, credentials.store, vdfs.write_sidecar)
- [x] End-to-end integration testing

## Acceptance Criteria

- [x] A clear API definition document is created.
- [x] A plugin can call a host function to interact with the VDFS (e.g., read a file).
- [x] The API enforces the principle of least privilege.

## Implementation Files

- core/src/infra/extension/host_functions.rs - Host function skeleton
- core/src/infra/extension/permissions.rs - Capability-based security
- core/src/infra/extension/README.md - Architecture documentation
- extensions/wingdrive-sdk/ - Guest-side SDK (referenced)

## Evidence (2026-12-26)

Merged in #831 at f57086a. Checked at 7b80f965f on Linux (Ubuntu 24.04).

Each invocation belongs to the library of its job and starts with no access. A grant names folders for one extension and one library, and the manifest only narrows it. A guest opens, reads and lists files inside the grant, and every other operation of the registry is closed until it has a rule that ties its input to the grant.

| Item | Proof |
|---|---|
| Allowed read. Denied: a sibling, `..`, a link, a neighbour with the same prefix | `cargo test -p wing-core --test wasm_bridge_test -- --test-threads=1`, `a_guest_reads_and_lists_only_what_it_was_given` |
| Expired handle | `a_handle_ends_with_its_invocation` |
| Exhaustion of memory, instructions, call rate and answer size | `a_guest_that_uses_up_a_resource_is_stopped_and_the_daemon_goes_on` |
| No access after a revocation | `nothing_is_read_after_a_revocation_even_by_a_running_job` |
| The library and the data of the daemon | `a_grant_belongs_to_one_library_and_never_covers_the_daemons_own_data` |

The build without each protection, one at a time, fails a test. The committed `test_extension.wasm` was rebuilt in the review: the same functions, in another order.

Limits: only Rust code loads an extension and grants it a folder, and an extension cannot write anything: [PLUG-004](PLUG-004-let-a-person-load-an-extension-and-choose-its-folders.md). The WASM suites ran on Linux only.
