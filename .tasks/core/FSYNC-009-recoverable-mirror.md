---
id: FSYNC-009
assignee: bernardopg
parent: FSYNC-000
tags: [vdfs, fsync]
title: "Recover interrupted mirrors before allowing deletion"
status: In Progress
milestone: M4
sprint: S09
priority: High
last_updated: 2026-12-20
whitepaper: Section 4.4
depends_on: [FSYNC-008]
---

## Outcome

Exercise the permanent deletion boundary documented in docs/core/file-sync.mdx. Stage and verify replacements, retain recoverable versions and make deletion separately explicit.

Prerequisites: [FSYNC-008](../core/FSYNC-008-mirror-preview.md).

Start with [core/src/service/file_sync](../../core/src/service/file_sync), [core/tests/file_sync_mirror_e2e_test.rs](../../core/tests/file_sync_mirror_e2e_test.rs).

## Acceptance test

- [x] Inject full disk, changed source, wrong digest and process exit before cleanup. Keep target-only files on every failure. Restore a replacement and compare its original digest.

## Delivery steps

1. Journal the approved change set and stage writes on the destination volume.
2. Verify copied bytes before promotion. Retain overwritten versions and document retention and restore.
3. Restart at each transition. Compare pre-run and recovered manifests and report any unresolved conflict.

## Evidence, 2026-12-20

Six isolated journal tests passed on Linux, including eight process exits, simulated storage exhaustion, digest mismatch, external edits and restore. Awaiting integrated CI. See docs/core/file-sync.mdx and #744.
