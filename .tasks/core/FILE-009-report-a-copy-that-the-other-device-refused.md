---
id: FILE-009
title: "Report a copy that the other device refused"
status: To Do
assignee: bernardopg
parent: FILE-000
priority: High
milestone: M3
sprint: S11
tags: [files, copy, network, bug]
related_tasks: [SEC-012, JOB-004]
last_updated: 2026-12-27
---

## Description

Found on 2026-12-27 with 3.19.0 on two computers (laptop and homelab, Linux).

- A copy or move to a paired device that answers `Destination path not allowed` ends as `100 Completed`, with no error message in `wing job list` or in the job. `FileCopyJob::run` returns `Ok` with `failed_count` set, also when every file failed (`core/src/ops/files/copy/job.rs`). Nothing is lost: a refused move keeps the source.
- A folder copied to a paired device does not arrive, and the job is `Completed` too. A copy of three single files into the same location arrived with equal checksums.
- The same happens between a computer and an Android phone, in both directions: a refused path and a folder end as `100 Completed` and nothing arrives.

## Implementation Steps

- [ ] Write a test where the other side refuses every file, and one where it refuses one of three
- [ ] End the job as failed when nothing was copied, and as completed with errors when a part was copied, with the first reason in the message
- [ ] Send the files of a folder, or refuse the folder before the job starts
- [ ] Show the count and the reason in the command line, the Job Manager and the phone

## Acceptance Criteria

- [ ] A copy that the other device refuses is never shown as completed
- [ ] A folder copied to a paired device arrives whole, or the user reads why it does not
- [ ] A partial copy names how many files failed and the reason of the first
