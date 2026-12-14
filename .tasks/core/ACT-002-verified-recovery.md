---
id: ACT-002
assignee: bernardopg
parent: ACT-000
tags: [vdfs, act]
title: "Record verified actions and recovery outcomes"
status: To Do
milestone: M4
sprint: S08
priority: Medium
last_updated: 2026-12-14
whitepaper: Section 4.4
depends_on: [FSYNC-008]
---

## Outcome

Persist operation identity, plan revision, approval, terminal state and redacted failure reason across daemon restarts.

Prerequisites: [FSYNC-008](../core/FSYNC-008-mirror-preview.md).

Start with [core/src/ops/files](../../core/src/ops/files), [core/src/service/file_sync](../../core/src/service/file_sync).

## Acceptance test

- [ ] Stop after a copy but before verification. Recovery must reconcile the destination once, report ambiguity and never repeat a destructive action.

## Delivery steps

1. Specify allowed state transitions and retention. Write the pending record before mutation.
2. Reconcile each state after forced termination. Refuse an ambiguous retry.
3. Compare persisted history to on-disk digests and check that credentials and raw content are absent.
