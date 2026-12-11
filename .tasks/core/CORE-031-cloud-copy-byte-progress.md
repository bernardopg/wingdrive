---
id: CORE-031
title: Cloud copies report progress inside a file
status: To Do
assignee: bernardopg
parent: INTG-000
priority: Medium
milestone: M5
sprint: S07
tags: [core, cloud, jobs, google-drive, onedrive, interface]
related_tasks: [CORE-029]
last_updated: 2026-12-10
---

## Description

Found during CORE-029's real Google Drive run on 2026-12-10 with 3.14.0: a 1 GiB upload shows 0%
in `wing job list`, `wing job active` and the job manager for its whole run, then jumps to 100%.

`run_cloud_batch` in `core/src/ops/files/copy/cloud.rs` reports progress only when a file ends, and
always with `total_bytes: 0`. The backends move a file in one call (`write_from_file`,
`read_to_file`), so the job never learns how far a single file got.

## Implementation Steps

1. Sum the source sizes before the transfer starts and report them as `total_bytes`.
2. Give `write_from_file` and `read_to_file` a byte-count callback, or a shared counter, and call it
   from the Drive resumable chunks, the OneDrive upload session ranges, the 8 MiB download ranges
   and the OpenDAL writers.
3. Report progress from that counter at most a few times per second, with the transfer rate and
   the remaining time.
4. A retried range or a restarted upload must not count its bytes twice.

## Acceptance Criteria

- [ ] A 1 GiB upload and download to Drive and to OneDrive move the percentage steadily in
      `wing job list` and in the desktop job manager.
- [ ] After a dropped connection the percentage continues from where it stopped and never exceeds
      100%.
- [ ] Unit tests cover the counter with a fake backend that fails in the middle of a range.
