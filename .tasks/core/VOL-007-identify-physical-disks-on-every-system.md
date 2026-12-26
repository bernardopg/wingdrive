---
id: VOL-007
title: "Identify physical disks on every system"
status: To Do
assignee: bernardopg
parent: VOL-000
priority: Medium
milestone: M6
sprint: S10
tags: [volume, redundancy, windows, macos, mobile]
related_tasks: [RED-000, RED-001, VOL-002]
last_updated: 2026-12-26
---

## Description

RED-000 counts copies by physical disk and reads the disk only on Linux. On Windows, macOS, Android and iOS the disk is unknown, so copies on two volumes there are `UnknownDisk` and never count as redundant, and RED-001 cannot confirm a destination.

Two defects of the Linux code belong here (`core/src/volume/platform/linux.rs`): a whole disk whose name ends in a digit (`mmcblk0`) never counts as removable, and an internal volume is identified by its mount point, so another disk mounted there takes over its row and its indexed files until the next scan.

## Implementation Steps

- [ ] Read a stable disk identity on Windows and macOS, and store only its digest
- [ ] Compare `wing redundancy summary` with `lsblk -o NAME,PKNAME,WWN,SERIAL` on a computer with two disks and two partitions
- [ ] Fix the two Linux defects

## Acceptance Criteria

- [ ] Two partitions of one disk count as one copy on Linux, Windows and macOS, checked on real disks
- [ ] Two different disks count as two copies on the same systems
- [ ] Another disk at a mount point does not take over the volume of the first
