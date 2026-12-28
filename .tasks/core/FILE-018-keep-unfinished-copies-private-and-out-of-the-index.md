---
id: FILE-018
title: "Keep unfinished copies private and out of the index"
status: To Do
assignee: bernardopg
parent: FILE-000
priority: High
milestone: M3
sprint: S11
tags: [files, copy, index, volume, security, bug]
related_tasks: [RED-001, FILE-011, INDEX-017]
last_updated: 2026-12-28
---

## Description

Three older defects, found by reading during the work on #860 (RED-001):

- A scan or the watcher can index the `.wing-part-*` file of an ordinary copy before it is verified (`core/src/ops/files/copy/strategy.rs`). The indexing rules do not exclude the name (`core/src/ops/indexing/rules.rs`). The redundancy screens can then count a copy that is not finished.
- The temporary file gets the permissions of the source only at the end. While a private file is copied, other users of the computer can read what has been written.
- The kernel gives the ID of a mount that is gone to a later one (`core/src/volume/mounts.rs`). The second check of a location (`core/src/ops/indexing/presence.rs`) can then take another disk for the one that was there.

## Implementation Steps

- [ ] Show each defect with a test that fails on the old code
- [ ] Exclude the temporary files of WingDrive from every scan and from the watcher
- [ ] Create a temporary file for its owner only, and set the final permissions before the rename
- [ ] Do the same for a file that arrives from another device
- [ ] Tell a mount from a later one that has the same ID

## Acceptance Criteria

- [ ] A scan during a copy finds no temporary file, and the finished file is indexed once
- [ ] Another user cannot read a file with mode 0600 at any moment of its copy
- [ ] A disk that takes the place of another one between two checks does not pass for the first
