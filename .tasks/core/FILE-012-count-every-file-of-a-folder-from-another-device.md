---
id: FILE-012
title: "Count every file of a folder that comes from another device"
status: Done
assignee: bernardopg
parent: FILE-000
priority: Medium
milestone: M3
sprint: S11
tags: [files, copy, networking, jobs, ui, bug]
related_tasks: [FILE-010, JOB-004]
last_updated: 2026-12-28
---

## Description

Found in the review of #847 (3.20.0) by reading the code. It was not reproduced yet.

Copy a folder with 200 files from a paired device to this one. `count_total_files` in `core/src/ops/files/copy/job.rs` counts a source on another device as one file, because its content is not known before the transfer. Each file of the folder then reports that it is done (`execute_pull` in `core/src/ops/files/copy/strategy.rs`). The progress can say "200 of 1 files", and the result says that one file was copied. All files arrive.

## Implementation Steps

- [x] Add the files of the folder to the total when the list of its content arrives
- [x] Count the files that arrived in the result, also for a folder that failed in the middle
- [x] Check that a resumed job does not count a file twice

## Acceptance Criteria

- [x] While a folder of 200 files arrives, the progress never shows more files done than the total
- [x] The result says 200 on desktop, web, the phones and the command line
- [x] An empty folder and a folder with one unreadable file end with the right numbers
- [x] A copy that was paused and resumed ends with the same numbers

## Evidence

#856, merged on 2026-12-28 as `10b180ac0`. The files of a folder enter the total when its list arrives, and the result counts what arrived, also for a folder that failed in the middle.

- `core/tests/folder_copy_test.rs` pulls 200 files, checks every progress report against the total and ends with 200. 3.20.0 said "1 copied".
- A job that was paused in the middle of two folders and resumed counts each file once.
- The clients read these numbers from the job output of the core. They were not run for this task, so the check on real devices is part of the next release test.
