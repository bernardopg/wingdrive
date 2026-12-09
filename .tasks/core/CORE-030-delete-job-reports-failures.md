---
id: CORE-030
title: Delete jobs that delete nothing do not report success
status: To Do
assignee: bernardopg
priority: Medium
milestone: M5
sprint: S07
tags: [core, jobs, delete, cloud]
related_tasks: [INTG-022]
last_updated: 2026-12-08
---

## Description

Found on 2026-12-08 while moving a OneDrive folder to the recycle bin (before PR #707): the job log
said "Delete operation completed: 0 deleted, 1 failed" and then "Job ... completed successfully".
`wing job list` showed the job as `Completed` at 100%, the folder was still there, and nothing
reached the user.

## Implementation Steps

1. Make the delete job fail when no item was deleted, and finish with a warning when only some were.
2. Carry the per-item errors to the job list, the notification and `wing job info`.

## Acceptance Criteria

- [ ] A delete where every item fails ends as `Failed` with the first error in the job list.
- [ ] A delete where some items fail says how many failed.
- [ ] Test in `core/tests/` with a backend that refuses deletion.
