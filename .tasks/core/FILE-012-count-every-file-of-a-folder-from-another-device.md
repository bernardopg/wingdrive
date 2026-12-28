---
id: FILE-012
title: "Count every file of a folder that comes from another device"
status: To Do
assignee: bernardopg
parent: FILE-000
priority: Medium
milestone: M3
sprint: S11
tags: [files, copy, networking, jobs, ui, bug]
related_tasks: [FILE-010, JOB-004]
last_updated: 2026-12-27
---

## Description

Found in the review of #847 (3.20.0) by reading the code. It was not reproduced yet.

Copy a folder with 200 files from a paired device to this one. `count_total_files` in `core/src/ops/files/copy/job.rs` counts a source on another device as one file, because its content is not known before the transfer. Each file of the folder then reports that it is done (`execute_pull` in `core/src/ops/files/copy/strategy.rs`). The progress can say "200 of 1 files", and the result says that one file was copied. All files arrive.

## Implementation Steps

- [ ] Add the files of the folder to the total when the list of its content arrives
- [ ] Count the files that arrived in the result, also for a folder that failed in the middle
- [ ] Check that a resumed job does not count a file twice

## Acceptance Criteria

- [ ] While a folder of 200 files arrives, the progress never shows more files done than the total
- [ ] The result says 200 on desktop, web, the phones and the command line
- [ ] An empty folder and a folder with one unreadable file end with the right numbers
- [ ] A copy that was paused and resumed ends with the same numbers
