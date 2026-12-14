---
id: VOL-001
title: "Separate physical media from storage intent"
status: To Do
assignee: bernardopg
parent: VOL-000
priority: High
tags: [volume, storage-tiering, classification]
whitepaper: Section 4.9
milestone: M6
sprint: S10
last_updated: 2026-12-14
---

## Outcome

Describe detected media and user-selected location policy independently. Preserve unknown values and existing library identities through migration.

## Acceptance test

- [ ] Round-trip a mixed library with two partitions and an offline USB disk. Changing intent cannot move files or change a volume fingerprint.

## Engineering notes and existing criteria

## Description

Implement the `PhysicalClass` for Volumes and `LogicalClass` for Locations. This is the foundation of the intelligent storage tiering system, allowing WingDrive to understand the physical characteristics of storage devices and the user's intent for the data stored on them.

## Implementation Steps

1.  Define the `PhysicalClass` enum (e.g., `SSD`, `HDD`, `Cloud`) for Volumes.
2.  Define the `LogicalClass` enum (e.g., `Hot`, `Warm`, `Cold`) for Locations.
3.  Implement the logic to associate a `PhysicalClass` with each `Volume`.
4.  Implement the logic to allow users to assign a `LogicalClass` to each `Location`.

## Acceptance Criteria

- [ ] The `PhysicalClass` and `LogicalClass` enums are defined.
- [ ] The system can correctly identify the `PhysicalClass` of a Volume.
- [ ] A user can assign a `LogicalClass` to a Location.
