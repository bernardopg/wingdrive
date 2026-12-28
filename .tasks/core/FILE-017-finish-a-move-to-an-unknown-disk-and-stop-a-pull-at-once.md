---
id: FILE-017
title: "Finish a move to an unknown disk and stop a pull at once"
status: To Do
assignee: bernardopg
parent: FILE-000
priority: Medium
milestone: M3
sprint: S11
tags: [files, copy, volume, bug]
related_tasks: [FILE-013, FILE-016]
last_updated: 2026-12-28
---

## Description

Three older defects, found during the work on #856:

- A disk that the volume manager does not know yet counts as the volume above its mount point (`same_physical_storage` in `core/src/volume/manager.rs`). A move with the method Auto then picks a rename and fails with "Invalid cross-device link". Seen with a disk that was mounted a moment before. No file is lost.
- A copy from another device to this one checks for pause and cancel only between files (`pull_item` in `core/src/ops/files/copy/strategy.rs`). A large file has to arrive whole first. Found by reading.
- Nothing calls `cleanup_old_transfers` in `core/src/service/network/protocol/file_transfer.rs`, so the records of all transfers stay in memory until WingDrive stops. Found in #856.

## Implementation Steps

- [ ] Copy, verify and then delete when a rename answers that the disks differ
- [ ] Check for pause and cancel between the parts of a file that is pulled

## Acceptance Criteria

- [ ] A move to a disk that was mounted a moment before ends with the file there, and the source is gone only after that
- [ ] Cancel stops the pull of a large file within a few seconds, and leaves no partial file
- [ ] A paused pull goes on after resume and ends with the right content
- [ ] The record of a transfer leaves memory some time after the transfer is over, and its status stays readable until then
