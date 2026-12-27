---
id: VOL-002
title: "Classify volumes with confidence and overrides"
status: Done
assignee: bernardopg
parent: VOL-000
priority: Medium
tags: [volume, classification, automation]
whitepaper: Section 4.9
milestone: M6
sprint: S10
related_tasks: [VOL-007, VOL-008]
last_updated: 2026-12-27
depends_on: [VOL-001]
---

## Outcome

Combine OS metadata and optional bounded probes. Explain the signal behind every suggested class.

Prerequisites: [VOL-001](../core/VOL-001-volume-physicalclass-and-location-logicalclass.md).

## Acceptance test

- [x] Exercise SSD, USB bridge, network mount and missing metadata. An explicit override survives remount and a read-only volume gets no write benchmark.

## Engineering notes and existing criteria

## Description

Implement the logic for automatic classification of a Volume's `PhysicalClass`. This will involve running a series of benchmarks to determine the performance characteristics of the storage device.

## Implementation Steps

1.  Develop a set of benchmarks to measure read/write speed, latency, etc.
2.  Implement a `VolumeClassifier` service that can run these benchmarks on a new Volume.
3.  Based on the benchmark results, the classifier should automatically assign the correct `PhysicalClass` to the Volume.
4.  Provide a way for the user to override the automatic classification.

## Acceptance Criteria

- [x] The system can run performance benchmarks on a Volume.
- Replaced by the outcome above: metadata comes first. A measurement that the user asked for only fills a gap, and alone it never earns more than low confidence
- [x] The user can manually change the `PhysicalClass` of a Volume.

## Evidence (2026-12-26)

Merged in #834 at 82d1d9c. Checked at 49fefcc51 on Linux (Ubuntu 24.04).

Detection collects signals that a person can read, and one function turns them into a type and a confidence (`core/src/volume/medium.rs`). The choice of the user has a column of its own that detection never writes. The overview and `wing volume list` show all of it.

| Item | Proof |
|---|---|
| SSD, USB bridge, network mount, missing metadata | `volume::platform::linux::tests`, with a fake sysfs. A bridge that hides the disk, a share and a silent disk stay unknown |
| An override survives a remount and a restart, and can be removed | `cargo test -p wing-core --test volume_class_test -- --test-threads=1`, `a_chosen_class_survives_a_remount_and_a_restart_until_it_is_removed`, on a mounted ext4 image |
| A read-only volume gets no write | `a_read_only_volume_is_never_written_by_the_probe` in the same suite: the digest of the image does not change |
| A bounded measurement, only on request | `the_probe_runs_on_request_only_and_its_result_outlives_a_remount`, and `volume::speed::tests`: at most 10 MB and 30 seconds, and nothing left behind |
| The user can change the type | `overview.test.tsx`, "disk type of a volume", and `wing volume set-class` in the tests of `wing-cli` |

Fixed on the way: the speed test wrote 10 MB to every visible disk at each start and each mount, no volume was ever reported as read-only on Linux and Windows, and the speed test could measure the memory or another disk.

On the core before the change (850d9b65a) the two cases for a measurement without a request and for a read-only volume fail.

Limits: no real disk was connected in the tests. The two NVMe disks of the computer of the review report what the rule for an SSD with high confidence expects, read from sysfs and not from the app. Windows, macOS and phones were not run. The rest is in [VOL-008](VOL-008-recognize-network-shares-and-name-disks-the-same-everywhere.md).

Checked on 2026-12-27 with 3.19.0 with real disks and shares on Linux, and on Windows 11, macOS 26, Android and the iOS simulator. The table is in VOL-008. A USB hard disk stays `Unknown`, and so does the internal APFS volume of a Mac.
