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

- [ ] Compare the same generation in CLI and Explorer. Reject reused approval, offline roots and overlapping folders. A verified run leaves a second preview empty.

## Delivery steps

1. Verify startup and shutdown per library. Reuse the [local mirror](../../core/src/service/file_sync) and its [integration test](../../core/tests/file_sync_mirror_e2e_test.rs).
2. Expose typed library actions for creating, editing, disabling and removing a conduit and approving a plan. Query status, aggregate progress and generation history. Regenerate client types.
3. Expose the same plan ID in the CLI and Explorer. Show direction, replacement and deletion counts, conflicts and recovery options before approval.

## Release evidence

- [ ] Create and edit a conduit, restart the daemon and verify both roots and their direction. Removing a conduit preserves both folders.
- [ ] Trigger a run, monitor lifecycle events, cancel and inspect history from both clients. A missed event is recoverable through a status query.
- [ ] Verify that copy failure prevents deletion and preserves the last known-good generation. Compare the UI counts with the final filesystem manifest.

[Earlier design and evidence](https://github.com/bernardopg/wingdrive/blob/68d23d9be/.tasks/core/FSYNC-004-service-integration.md)
