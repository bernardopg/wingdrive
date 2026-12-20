---
id: FSYNC-008
assignee: bernardopg
parent: FSYNC-000
tags: [vdfs, fsync]
title: "Bind mirror approval to a reviewed change set"
status: In Progress
milestone: M4
sprint: S08
priority: High
last_updated: 2026-12-20
whitepaper: Section 4.4
depends_on: [FSYNC-003]
---

## Outcome

Build a read-only preview for the existing local mirror. Show relative paths, bytes, replacements, type conflicts and target-only deletions. Keep remote writes and schedules out of this slice.

Prerequisites: [FSYNC-003](../core/FSYNC-003-sync-service-core.md).

Start with [core/src/service/file_sync](../../core/src/service/file_sync), [core/tests/file_sync_mirror_e2e_test.rs](../../core/tests/file_sync_mirror_e2e_test.rs).

## Acceptance test

- [ ] Hash both trees before and after preview. Rename a target, replace the mount and change a rule between preview and commit. Each stale plan must refuse writes and request a new preview.

## Delivery steps

1. Freeze the scan generation, volume identity and rules used to calculate the plan.
2. Return typed operations with totals, conflicts and reasons for each exclusion.
3. Test staleness at the commit boundary with a controllable filesystem fixture. Do not expose permanent cleanup here.

## Evidence, 2026-12-20

The reviewed mirror compares disk contents, roots, location scans, index selection and conduit settings. The integration fixture covers stale approvals. Awaiting CI. See docs/core/file-sync.mdx and #744.
