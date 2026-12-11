---
id: CORE-031
title: Cloud copies report progress inside a file
status: Done
assignee: bernardopg
parent: INTG-000
priority: Medium
milestone: M5
sprint: S07
tags: [core, cloud, jobs, google-drive, onedrive, interface]
related_tasks: [CORE-029]
last_updated: 2026-12-11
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

- [x] A 1 GiB upload and download to Drive and to OneDrive move the percentage steadily in
      `wing job list` and in the desktop job manager.
- [x] After a dropped connection the percentage continues from where it stopped and never exceeds
      100%.
- [x] Unit tests cover the counter with a fake backend that fails in the middle of a range.

## Log

- 2026-12-11: implemented.
  - `VolumeBackend` gains `write_from_file_reporting` and `read_to_file_reporting`, which pass the
    offset reached in the file to a callback (`ByteProgress`). The plain methods call them with a
    no-op. Drive reports each range Google confirmed, OneDrive each range its upload session
    confirmed, and the default ranged download each range written. A range sent again reports the
    confirmed offset, not a running sum.
  - `run_cloud_batch` sums the sources' sizes first (`tree_size`), so `total_bytes` is known, and a
    `BatchProgress` observer keeps the furthest point of the file in flight: the bar holds still
    instead of going back, and never passes the total. Updates go out at most every 250 ms with the
    transfer rate and the time left. A copy between two cloud volumes counts the download and the
    upload as one half each.
  - Tests: `the_count_holds_still_when_a_file_starts_again_and_stops_at_the_total`,
    `downloads_report_each_range_and_sizes_cover_whole_trees`; the fake Google drops the
    connection in the middle of a chunk four times and the fake Graph three times, and both check
    that progress never goes back and ends at the file's size.
  - Real checks on Linux with a debug build, an isolated `wing-server` behind a local CONNECT proxy,
    the author's accounts, one 1 GiB random file, `wing job list` read every 3 s:
    - OneDrive upload: 0, 2, 4, 7 ... 25%, then 26% for the 60 s the proxy was down, then 28, 30 ...
      100%. The log shows "OneDrive upload interrupted, asking where to resume" at
      `offset=283115520`. The web UI's Job Manager (the same component as the desktop app) showed
      "Copying 'big.bin' 8% · 0/1 files · 5.2 MB/s · 2m remaining".
    - OneDrive download: 0 to 100% in steps of 2 to 3% every 3 s; SHA-256 equal.
    - Google Drive upload: 0 to 27%, 27% while the proxy was down, resumed at `offset=293601280`,
      then 28, 32 ... 100%.
    - Google Drive download: 0 to 100% in steps of 2 to 3% every 3 s; SHA-256 equal.
    - Files deleted from both services, both accounts removed, instance deleted, no token in the log.

