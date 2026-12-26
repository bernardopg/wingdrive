---
id: VOL-001
title: "Separate physical media from storage intent"
status: Done
assignee: bernardopg
parent: VOL-000
priority: High
tags: [volume, storage-tiering, classification]
whitepaper: Section 4.9
milestone: M6
sprint: S10
last_updated: 2026-12-26
---

## Outcome

Describe detected media and user-selected location policy independently. Preserve unknown values and existing library identities through migration.

## Acceptance test

- [x] Round-trip a mixed library with two partitions and an offline USB disk. Changing intent cannot move files or change a volume fingerprint.

## Engineering notes and existing criteria

## Description

Implement the `PhysicalClass` for Volumes and `LogicalClass` for Locations. This is the foundation of the intelligent storage tiering system, allowing WingDrive to understand the physical characteristics of storage devices and the user's intent for the data stored on them.

## Implementation Steps

1.  Define the `PhysicalClass` enum (e.g., `SSD`, `HDD`, `Cloud`) for Volumes.
2.  Define the `LogicalClass` enum (e.g., `Hot`, `Warm`, `Cold`) for Locations.
3.  Implement the logic to associate a `PhysicalClass` with each `Volume`.
4.  Implement the logic to allow users to assign a `LogicalClass` to each `Location`.

## Acceptance Criteria

- [x] The `PhysicalClass` and `LogicalClass` enums are defined. `DiskType` already was the physical class and keeps its name.
- [x] The system can correctly identify the `PhysicalClass` of a Volume.
- [x] A user can assign a `LogicalClass` to a Location.

## Evidence (2026-12-26)

Merged in #814 at d09ca5d11. Checked at b46643c7c on Linux (Ubuntu 24.04).

| Item | Proof |
|---|---|
| Mixed library with two partitions, an unplugged USB disk and a card with an unknown medium | `cargo test -p wing-core --test storage_class_test`, with volume rows as fixtures and real folders |
| The same on mounted filesystems | Manual script with loop devices, driven by `wing` and `wing-daemon` |
| A change of intent moves no file and keeps the volume fingerprints | Both runs compare path, size, time and digest of the files, and the volume rows |
| Existing libraries keep their identities | `storage_classes_start_unset_and_keep_every_identity` in `database_migration_test` |
| Set and clear the class | CLI tests, `FileInspector.test.tsx`, and mouse and keyboard in the web client |

The new column `volumes.disk_type` keeps the last detected medium of an offline disk. `locations.logical_class` holds hot, warm or cold and syncs like the name of the location. The action `locations.set_class` sets it. Detection no longer guesses: behind USB, virtio and loop devices on Linux, and for removable volumes on Android, the medium stays unknown.

Limits: macOS, Windows, Android and iOS builds, the Tauri window and real USB hardware were not tested. A USB hard disk on Linux now shows as unknown until [VOL-002](VOL-002-automatic-volume-classification.md) has a better signal. The class of a location on a USB disk does not survive an unmount while the daemon runs, because the location itself is deleted: [WATCH-009](WATCH-009-keep-a-location-when-its-disk-is-unmounted.md).
