---
id: FSYNC-005
title: "Bound scheduled sync and surface conflicts"
status: In Progress
assignee: bernardopg
parent: FSYNC-000
priority: Medium
tags: [scheduler, progress, conflicts, polish]
design_doc: docs/core/file-sync.mdx
last_updated: 2026-12-20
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

- [x] Restart while a job runs, cross a missed interval and reconnect. At most one generation runs per conduit. Conflicting edits remain available for a user decision.

## Delivery steps

1. Store interval, next run, enabled state and last generation per conduit. Debounce watcher events and avoid retriggering on the same generation.
2. Aggregate bytes, elapsed time and terminal outcomes across jobs. Mark speed and ETA as unknown when no reliable sample exists.
3. Default to preserving conflicting content. Present both file identities and allow explicit resolution with a unique recovery name.

## Release evidence

- [x] With a controlled clock test interval, missed schedule, burst of changes, pause and restart. A stale approval cannot authorize a new deletion.
- [x] Compare UI progress with recorded job outcomes after partial failure and retry. Avoid double-counting transferred bytes.
- [x] Edit both sides, cancel resolution, then restore both versions. Compare full digests and the persisted conflict queue.

[Earlier design and evidence](https://github.com/bernardopg/wingdrive/blob/68d23d9be/.tasks/core/FSYNC-005-advanced-features.md)

## Linux verification, 2026-12-20

Based on FSYNC-004 at 640ebd84b. Run the debug build and the two daemon
replays in [file sync](../../docs/core/file-sync.mdx). The schedule test
controls the persisted deadline in a stopped test library.

- [Scheduled mirror replay](../../scripts/tests/scheduled_mirror.py) passed. A disabled pair stayed idle. A replacement directory at the same path deferred the run. Reconnecting the original directory caught up twenty changes in one generation. Another overdue check created no generation.
- The replay compared both files by SHA-256, cancelled review, restarted and confirmed the same conflict queue. Approval retained the previous file under a unique plan ID. Restore recovered both original digests. Killing the child daemon during a 256 MiB write left one pending intent. Recovery worked once and rejected the second request.
- Explorer web and CLI agreed on 3 verified bytes before and after a failed promotion. Retrying added 9 bytes once. Ten source files written together reached the destination in a single automatic generation after 31 seconds with a 15-minute interval. Both clients showed 42 bytes in total.
- Seven Rust integration tests, 28 Explorer tests, the manual replay, typecheck and site build passed. The panel fit a 340 px column. Browser callbacks averaged 59.8 fps with a 66.7 ms gap. The recording measured 50.2 fps. This does not verify uninterrupted 60 fps or native clients.

Only local mirror approvals and recovery are covered here. The broader action
history in ACT-002 remains separate. No scheduled run can replace or remove
files. All divergent file pairs require review, even if only one side changed.
