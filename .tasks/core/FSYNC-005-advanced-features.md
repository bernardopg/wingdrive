---
id: FSYNC-005
title: "Bound scheduled sync and surface conflicts"
status: To Do
assignee: bernardopg
parent: FSYNC-000
priority: Medium
tags: [scheduler, progress, conflicts, polish]
design_doc: docs/core/file-sync.mdx
last_updated: 2026-12-14
related_tasks: [FSYNC-003, FSYNC-004]
milestone: M4
sprint: S09
whitepaper: Section 4.5
depends_on: [FSYNC-004, ACT-002]
---

## Outcome

Enable scheduling only after manual approval and recovery work. Persist per-conduit state and conflicts.

Prerequisites: [FSYNC-004](../core/FSYNC-004-service-integration.md), [ACT-002](../core/ACT-002-verified-recovery.md).

## Acceptance test

- [ ] Restart while a job runs, cross a missed interval and reconnect. At most one generation runs per conduit. Conflicting edits remain available for a user decision.

## Delivery steps

1. Store interval, next run, enabled state and last generation per conduit. Debounce watcher events and avoid retriggering on the same generation.
2. Aggregate bytes, elapsed time and terminal outcomes across jobs. Mark speed and ETA as unknown when no reliable sample exists.
3. Default to preserving conflicting content. Present both file identities and allow explicit resolution with a unique recovery name.

## Release evidence

- [ ] With a controlled clock test interval, missed schedule, burst of changes, pause and restart. A stale approval cannot authorize a new deletion.
- [ ] Compare UI progress with recorded job outcomes after partial failure and retry. Avoid double-counting transferred bytes.
- [ ] Edit both sides, cancel resolution, then restore both versions. Compare full digests and the persisted conflict queue.

[Earlier design and evidence](https://github.com/bernardopg/wingdrive/blob/68d23d9be/.tasks/core/FSYNC-005-advanced-features.md)
