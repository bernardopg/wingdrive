---
id: FILE-016
title: "Keep every file of a cloud folder that is copied to a disk"
status: To Do
assignee: bernardopg
parent: FILE-000
priority: High
milestone: M3
sprint: S11
tags: [files, copy, cloud, data-loss, bug]
related_tasks: [FILE-013]
last_updated: 2026-12-28
---

## Description

Found during the review of #856 by reading `core/src/ops/files/copy/cloud.rs`. No test has shown it yet.

**Data loss.** A cloud folder can hold `a.txt` and `A.txt`. Google Drive also allows two files with exactly the same name. A copy of such a folder with Overwrite, to a disk that ignores case, writes the second file over the first one of the same copy. The job reports both as copied.

[FILE-013](FILE-013-report-names-that-differ-only-in-case-when-a-folder-is-copied.md) solves this for local disks and paired devices. The cloud copy does not use its code.

## Implementation Steps

- [ ] Prove the loss with a test, for names that differ in case and for two files of one name
- [ ] Give the second file another name, as copies between devices do
- [ ] Name the renamed files in the result of the job

## Acceptance Criteria

- [ ] A cloud folder with `a.txt` and `A.txt` arrives with both files on a disk that ignores case
- [ ] A Google Drive folder with two files of one name arrives with both
- [ ] A copy that is paused and resumed gives the same names again
