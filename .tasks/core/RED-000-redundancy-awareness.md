---
id: RED-000
title: "Reconcile redundancy counts with real copies"
status: To Do
assignee: bernardopg
priority: High
tags: [epic, core, interface, redundancy, deduplication, volumes, locations]
related_tasks: [CORE-003, VOL-000, SEARCH-000]
whitepaper: Section 4.2 (Content Identity)
last_updated: 2026-12-22
milestone: M6
sprint: S10
---

## Outcome

The summary query, at-risk filters and dashboard already exist. Define one count per independent physical volume and show unknown or stale identity separately.

## Acceptance test

- [ ] Compare the summary and every drill-down on duplicate paths, two partitions of one disk, a detached disk and a second verified device. Publish a 100,000-entry query plan.

## Existing implementation

Start with the [summary query](../../core/src/ops/redundancy/summary/query.rs),
[search filters](../../core/src/ops/search/input.rs) and [dashboard test](../../packages/interface/src/app.test.tsx).
The library exposes at-risk, on-volume and excluded-volume filters. A matching
content ID alone cannot establish independent physical storage or current readability.

## Remaining checks

- [ ] Compare per-volume counts, library totals and byte totals to a known manifest. Report missing hashes and offline replicas separately. Test two devices with a synchronized catalog.
- [ ] Verify volume bars, sidebar access, comparison and paginated, sortable drill-downs. Compare the underlying IDs after a rename, deletion and reconnect.
- [ ] Validate exact, minimum and maximum copy counts, selected and excluded volumes, and location comparison. Regenerate types if the filter contract changes.
- [ ] Measure latency at 100k entries and document the indexes used. Define the input for RED-001 and keep unverified copies out of the protected count.

[Earlier design and evidence](https://github.com/bernardopg/wingdrive/blob/68d23d9be/.tasks/core/RED-000-redundancy-awareness.md)

## Planning review, 2026-12-22

Raised to High because RED-001, which is High and in the same sprint, depends on it.
