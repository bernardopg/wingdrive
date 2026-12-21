---
id: FSYNC-004
title: "Expose reviewed local mirrors in RPC, CLI and Explorer"
status: In Progress
assignee: bernardopg
parent: FSYNC-000
priority: High
tags: [api, integration, routes, events]
design_doc: docs/core/file-sync.mdx
last_updated: 2026-12-20
related_tasks: [FSYNC-003]
milestone: M4
sprint: S09
whitepaper: Section 4.5
depends_on: [FSYNC-009]
---

## Outcome

Reuse FileSyncService and the existing single-entry fetch command. Expose plan, confirm, cancel and generation history for two indexed local folders.

Prerequisites: [FSYNC-009](../core/FSYNC-009-recoverable-mirror.md).

## Acceptance test

- [x] Compare the same generation in CLI and Explorer. Reject reused approval, offline roots and overlapping folders. A verified run leaves a second preview empty.

## Delivery steps

1. Verify startup and shutdown per library. Reuse the [local mirror](../../core/src/service/file_sync) and its [integration test](../../core/tests/file_sync_mirror_e2e_test.rs).
2. Expose typed library actions for creating, editing, disabling and removing a conduit and approving a plan. Query status, aggregate progress and generation history. Regenerate client types.
3. Expose the same plan ID in the CLI and Explorer. Show direction, replacement and deletion counts, conflicts and recovery options before approval.

## Release evidence

- [x] Create and edit a conduit, restart the daemon and verify both roots and their direction. Removing a conduit preserves both folders.
- [x] Trigger a run, monitor lifecycle events, cancel and inspect history from both clients. A missed event is recoverable through a status query.
- [x] Verify that copy failure prevents deletion and preserves the last known-good generation. Compare the UI counts with the final filesystem manifest.

[Earlier design and evidence](https://github.com/bernardopg/wingdrive/blob/68d23d9be/.tasks/core/FSYNC-004-service-integration.md)

## Linux replay, 2026-12-20

- Seven mirror integration tests and 26 Explorer tests passed. The CLI script in `scripts/tests/manual_mirror.py` used a temporary daemon, two indexed folders, a restart, a 128 MiB cancellation and a read-only destination subfolder. A failed promotion left the extra file and committed generation intact.
- A second run paired Explorer web and the CLI on one local daemon. Both clients displayed the same plan. Explorer approved a CLI preview with cleanup. Generation 2 reported one copy, one removal and three bytes. A disk check confirmed both changes. Restore returned both originals and preserved the counters.
- Explorer cancelled a CLI run with a 256 MiB source. Both clients showed attempt 3 with zero changes and committed generation 2. The browser delivered 720 frame callbacks over 12.016 seconds, with a 33.4 ms gap. The separate capture measured 48.2 fps. This does not establish a sustained 60 fps.
