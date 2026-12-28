---
id: FILE-013
title: "Report names that differ only in case when a folder is copied"
status: To Do
assignee: bernardopg
parent: FILE-000
priority: High
milestone: M3
sprint: S11
tags: [files, copy, networking, windows, macos, bug]
related_tasks: [FILE-010, FILE-011]
last_updated: 2026-12-27
---

## Description

Found in the review of #847 (3.20.0) by reading the code. It was not reproduced yet.

A Linux folder can hold `a.txt` and `A.txt`. Windows and macOS usually treat both names as one, and so do FAT and exFAT disks and the shared storage of Android. When such a folder is copied to one of them, the second file is written over the first. The copy ends as completed with no error, although one file is missing there. The same happens when that device pulls the folder, because the files of a folder replace what is there.

The source keeps both files. A move does not delete a source like this: `has_names_that_differ_only_in_case` in `core/src/ops/files/copy/` already protects it. A copy does not ask that function.

## Implementation Steps

- [ ] Reproduce it with a push and a pull, on a destination that ignores case (a vfat image on Linux is enough)
- [ ] Find out on the receiver whether the destination ignores case, instead of guessing from its system
- [ ] Write the second file under another name, or fail that file with both names in the message. Never write over a file of the same copy
- [ ] Check a copy on one device to a disk that ignores case, which may have the same defect

## Acceptance Criteria

- [ ] After a copy of a folder with `a.txt` and `A.txt` to such a destination, both contents are there, or the result names the file that is missing
- [ ] The same holds for a pull, for folders whose names differ only in case, and for a copy that resumes
- [ ] A destination that tells the names apart gets both files, without a warning
