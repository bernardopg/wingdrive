---
id: VOL-006
assignee: bernardopg
parent: VOL-000
tags: [vdfs, vol]
title: "Preview storage tier changes without moving data"
status: To Do
milestone: M6
sprint: S10
priority: Medium
last_updated: 2026-12-14
whitepaper: Section 4.8
depends_on: [VOL-002, RED-001]
---

## Outcome

Use declared intent, verified redundancy, capacity and last access to suggest a destination. Show bytes saved, prerequisites and exclusions.

Prerequisites: [VOL-002](../core/VOL-002-automatic-volume-classification.md), [RED-001](../core/RED-001-verified-second-copy.md).

Start with [core/src/ops/volumes](../../core/src/ops/volumes), [core/tests/volume_fingerprint_stability_test.rs](../../core/tests/volume_fingerprint_stability_test.rs).

## Acceptance test

- [ ] Run twice over a fixed catalog. Exclude pinned data, last copies and unavailable media. Assert identical output and zero filesystem mutations.

## Delivery steps

1. Build fixtures for capacity pressure, pinned items, replicas and offline destinations.
2. Explain the selected tier and estimated space for each proposed move.
3. Compare filesystem manifests before and after preview. Leave unattended relocation outside this task.
