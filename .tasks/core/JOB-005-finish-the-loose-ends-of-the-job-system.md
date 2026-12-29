---
id: JOB-005
title: "Finish the loose ends of the job system"
status: To Do
assignee: bernardopg
parent: JOB-000
priority: Medium
milestone: M3
sprint: S11
tags: [jobs, network, observability, bug]
related_tasks: [JOB-002, JOB-004]
last_updated: 2026-12-29
---

## Description

Older defects, found by reading during the work on #859 (JOB-004):

- The limit for paired devices drops progress instead of holding it back (`core/src/service/network/protocol/job_activity.rs`). A paired device can miss the last report of a job that failed or was paused.
- In the same file, the listener ends for good after one error, also when it only fell behind. Paired devices then see no job until the next start.
- `job_logging.enabled = false` is set back to `true` at each start (`core/src/lib.rs`), so the setting does nothing. Nothing reads `job_logging.log_directory`.
- Nothing calls `JobHandler::on_pause` and `on_cancel` (`core/src/infra/job/traits.rs`), but four job types implement them.
- Clients listen for `JobQueued`, and nothing sends it.
- Adding a location sends a second `JobStarted` for its indexer, with the type `Indexing` instead of `indexer` (`core/src/location/manager.rs`).
- The rows of finished jobs stay in `jobs.db` with their whole state. Nothing calls `cleanup_history`.
- The example in `crates/task-system/src/lib.rs` does not compile.

## Implementation Steps

- [ ] Show each visible defect with a test that fails on the old code
- [ ] Keep the last progress of each job and send it when the interval is over or the job stops
- [ ] Go on after a lag, and report the state of the running jobs again
- [ ] Respect the two logging settings, or take them away with a migration of the configuration
- [ ] Call the two hooks at the right moment, or take them away
- [ ] Send `JobQueued` once, and `JobStarted` once with the real type
- [ ] Delete old finished jobs after a time that the documentation names, and keep what a retry or a report still needs
- [ ] Repair the example and run the doc tests of the crate in CI

## Acceptance Criteria

- [ ] A paired device shows the same last progress and state as the device that runs the job, also after a pause and a failure
- [ ] A paired device that fell behind shows the running jobs again without a restart
- [ ] With job logging off, no log file is written after a restart
- [ ] Each job is reported as queued and started exactly once
- [ ] `jobs.db` does not grow with the number of finished jobs, and the runs of `wing redundancy runs` stay for their 30 days
