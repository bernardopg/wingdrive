---
id: RED-001
assignee: bernardopg
parent: RED-000
tags: [vdfs, red]
title: "Protect a single-copy file on another volume"
status: To Do
milestone: M6
sprint: S10
priority: High
last_updated: 2026-12-14
whitepaper: Section 4.2
depends_on: [RED-000, FSYNC-007, VOL-001]
---

## Outcome

Preview an explicit copy from the at-risk list to an independent volume. Check free space and preserve existing files.

Prerequisites: [RED-000](../core/RED-000-redundancy-awareness.md), [FSYNC-007](../core/FSYNC-007-two-host-fetch.md), [VOL-001](../core/VOL-001-volume-physicalclass-and-location-logicalclass.md).

Start with [core/src/ops/redundancy/summary](../../core/src/ops/redundancy/summary), [core/src/ops/files](../../core/src/ops/files).

## Acceptance test

- [ ] Detach during copy and inject a bad digest. Risk must remain until verification and reindex succeed. Retry must create exactly one verified additional copy.

## Delivery steps

1. Seed a single copy and two paths on the same physical disk. Choose an independent destination explicitly.
2. Copy without overwriting, verify bytes and refresh both indexes.
3. Show the resulting counts and an actionable retry if verification fails.
