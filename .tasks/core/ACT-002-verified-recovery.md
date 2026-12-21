---
id: ACT-002
assignee: bernardopg
parent: ACT-000
tags: [vdfs, act]
title: "Record verified actions and recovery outcomes"
status: In Progress
milestone: M4
sprint: S08
priority: Medium
last_updated: 2026-12-20
whitepaper: Section 4.4
depends_on: [FSYNC-008]
---

## Outcome

Persist operation identity, plan revision, approval, terminal state and redacted failure reason across daemon restarts.

Prerequisites: [FSYNC-008](../core/FSYNC-008-mirror-preview.md).

Start with [core/src/ops/files](../../core/src/ops/files), [core/src/service/file_sync](../../core/src/service/file_sync).

## Acceptance test

- [x] Stop after a copy but before verification. Recovery must reconcile the destination once, report ambiguity and never repeat a destructive action.

## Delivery steps

1. Specify allowed state transitions and retention. Write the pending record before mutation.
2. Reconcile each state after forced termination. Refuse an ambiguous retry.
3. Compare persisted history to on-disk digests and check that credentials and raw content are absent.

## Linux daemon replay, 2026-12-20

Run [verified_copy_recovery.py](../../scripts/tests/verified_copy_recovery.py) with the debug binaries. See [copy receipts](../../docs/core/file-copy-operations.mdx) for the state transitions and retention policy.

A 64 MiB local fetch completed normally. For three other copies the test killed the daemon after the final path appeared, checked the pending record and source SHA-256, then left the destination unchanged, replaced it with different bytes or removed it. Each case reopened twice. The operation UUID, audit row, local receipt and bytes remained stable. The test found no source name, test root or token canary in either terminal record. Only a matching destination completed the interrupted job. No retry recreated a missing file or overwrote the external edit.

```text
verified 47c4f408-bfea-44ea-ba9d-53d9040c60f3 completed
recovered 187d382d-28ed-44d7-bc63-23b00e59e02f completed
ambiguous 9655630d-24cc-4e67-b767-33cc74625985 failed
missing e21eda1b-818f-4dd5-81c9-d2374ce42b7d failed
```
