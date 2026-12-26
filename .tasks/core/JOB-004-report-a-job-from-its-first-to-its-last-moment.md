---
id: JOB-004
title: "Report a job from its first to its last moment"
status: To Do
assignee: bernardopg
parent: JOB-000
priority: Medium
milestone: M3
sprint: S11
tags: [jobs, logging, bug]
related_tasks: [CORE-032, JOB-002]
last_updated: 2026-12-26
---

## Description

CORE-032 found these in the job system (`core/src/infra/job`). They concern every kind of job:

- A job resumed after a restart writes no log file, because it gets `context.job_logs_dir`, which `core/src/lib.rs` leaves empty. A new job gets the folder of its library.
- The progress events of such a job have no `generic_progress`, so clients miss its phase and message.
- Progress in the first 100 ms sends no event, and the last one can be lost when the job ends right after it.
- `resume_job` right after `pause_job` fails with "task not found" until the job has stopped.
- `job_logging.max_file_size` is read and not enforced.
- The query `test.ping`, meant for extension tests, is registered in every build and nothing uses it.

## Implementation Steps

- [ ] Give a resumed job the same log folder and progress path as a new one
- [ ] Always send the first and the last progress
- [ ] Make a resume wait for a pause that is under way
- [ ] Limit the size of a job log, and remove `test.ping`

## Acceptance Criteria

- [ ] After a restart, a resumed job appends to its log and its events carry phase and message
- [ ] A job of 50 ms sends its last progress
- [ ] Pause followed at once by resume continues the job
- [ ] A job that logs without end does not pass the limit of its file
