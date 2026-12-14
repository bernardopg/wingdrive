---
id: VOL-002
title: "Classify volumes with confidence and overrides"
status: To Do
assignee: bernardopg
parent: VOL-000
priority: Medium
tags: [volume, classification, automation]
whitepaper: Section 4.9
milestone: M6
sprint: S10
last_updated: 2026-12-14
depends_on: [VOL-001]
---

## Outcome

Combine OS metadata and optional bounded probes. Explain the signal behind every suggested class.

Prerequisites: [VOL-001](../core/VOL-001-volume-physicalclass-and-location-logicalclass.md).

## Acceptance test

- [ ] Exercise SSD, USB bridge, network mount and missing metadata. An explicit override survives remount and a read-only volume gets no write benchmark.

## Engineering notes and existing criteria

## Description

Implement the logic for automatic classification of a Volume's `PhysicalClass`. This will involve running a series of benchmarks to determine the performance characteristics of the storage device.

## Implementation Steps

1.  Develop a set of benchmarks to measure read/write speed, latency, etc.
2.  Implement a `VolumeClassifier` service that can run these benchmarks on a new Volume.
3.  Based on the benchmark results, the classifier should automatically assign the correct `PhysicalClass` to the Volume.
4.  Provide a way for the user to override the automatic classification.

## Acceptance Criteria

- [ ] The system can run performance benchmarks on a Volume.
- [ ] The system can automatically assign a `PhysicalClass` to a Volume based on the benchmark results.
- [ ] The user can manually change the `PhysicalClass` of a Volume.
