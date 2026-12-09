---
id: CORE-030
title: Delete jobs that delete nothing do not report success
status: Done
assignee: bernardopg
priority: Medium
milestone: M5
sprint: S07
tags: [core, jobs, delete, cloud]
related_tasks: [INTG-022]
last_updated: 2026-12-09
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

- [x] A delete where every item fails ends as `Failed` with the first error in the job list.
- [x] A delete where some items fail says how many failed.
- [x] Test in `core/tests/` with a backend that refuses deletion.

## Log

- 2026-12-09: done. A delete job that deletes nothing fails with "Could not delete <path>: <reason>",
  or "None of the N items could be deleted. <path>: <reason>". When only some items fail, each one
  is a non-critical error of the job and the counts stay in the output.
  `core/tests/files_cloud_delete_test.rs` covers a trash request on storage without a trash, two
  missing files and a secure delete on cloud storage.
