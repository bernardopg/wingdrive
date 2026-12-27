---
id: RED-000
title: "Reconcile redundancy counts with real copies"
status: Done
assignee: bernardopg
priority: High
tags: [epic, core, interface, redundancy, deduplication, volumes, locations]
related_tasks: [CORE-003, VOL-000, SEARCH-000, VOL-007]
whitepaper: Section 4.2 (Content Identity)
last_updated: 2026-12-27
milestone: M6
sprint: S10
---

## Outcome

The summary query, at-risk filters and dashboard already exist. Define one count per independent physical volume and show unknown or stale identity separately.

## Acceptance test

- [x] Compare the summary and every drill-down on duplicate paths, two partitions of one disk, a detached disk and a second verified device. Publish a 100,000-entry query plan.

## Existing implementation

Start with the [summary query](../../core/src/ops/redundancy/summary/query.rs),
[search filters](../../core/src/ops/search/input.rs) and [dashboard test](../../packages/interface/src/app.test.tsx).
The library exposes at-risk, on-volume and excluded-volume filters. A matching
content ID alone cannot establish independent physical storage or current readability.

## Remaining checks

- [x] Compare per-volume counts, library totals and byte totals to a known manifest. Report missing hashes and offline replicas separately. Test two devices with a synchronized catalog.
- [x] Verify volume bars, sidebar access, comparison and paginated, sortable drill-downs. Compare the underlying IDs after a rename, deletion and reconnect.
- [x] Validate exact, minimum and maximum copy counts, selected and excluded volumes, and location comparison. Regenerate types if the filter contract changes.
- [x] Measure latency at 100k entries and document the indexes used. Define the input for RED-001 and keep unverified copies out of the protected count.

[Earlier design and evidence](https://github.com/bernardopg/wingdrive/blob/68d23d9be/.tasks/core/RED-000-redundancy-awareness.md)

## Planning review, 2026-12-22

Raised to High because RED-001, which is High and in the same sprint, depends on it.

## Evidence (2026-12-26)

Merged in #817 at 0e32e5594. Checked on Linux (Ubuntu 24.04).

A copy is now a known physical disk. Every file on a tracked volume has one status: redundant, offline copy, unknown disk, at risk or without a hash. Only two known disks that are connected count as redundant. One definition (`core/src/ops/redundancy/copies.rs`) serves the summary, the filters, the dashboard and the command line.

| Item | Proof |
|---|---|
| Two paths, two partitions of one disk, a detached disk: every number and every list agree | `cargo test -p wing-core --test redundancy_test`. It counts the copies a second time without the SQL under test |
| A second device with a synchronized catalog | `a_synchronized_catalog_only_counts_a_second_device_that_can_be_reached` (two cores in one process) |
| Exact, minimum and maximum counts, selected and excluded volumes, comparison | The same suite, for 0 to 4 copies and every pair of volumes |
| Bars, sidebar, comparison, paged and sorted lists | `bun test packages/interface/src/app.test.tsx`, and the web client in Chromium at 1360 and 620 px, with the keyboard |
| 100,000 entries | Summary 219 ms, lists 119 to 310 ms (medians of 20 on the cloud machine). Query plans in `docs/core/redundancy.mdx` |
| Input for RED-001 | `docs/core/redundancy.mdx`, "What a match proves" |

On the same files and disks `main` gave a replication score of 58 % and this version 0 %, because nothing there was on two connected disks that are known.

Limits: no real disk was used, only simulated layouts of sysfs. Windows, macOS, Android and iOS do not read the disk yet: [VOL-007](VOL-007-identify-physical-disks-on-every-system.md). A redundant file is not a verified copy, because nobody reads the second copy again. Tauri windows and the phone apps were not run.

Checked on 2026-12-27 with 3.19.0 on real disks: two partitions of a USB disk are one copy, two disks are two, and shares stay unknown, as `lsblk` says. On Windows 11 and macOS 26 the disk is unknown. For a paired device every copy is "Second copy offline", because the online state is not sent: [WATCH-010](WATCH-010-prove-disk-removal-on-real-hardware-and-other-systems.md).
