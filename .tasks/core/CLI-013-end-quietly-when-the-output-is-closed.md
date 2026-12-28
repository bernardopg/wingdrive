---
id: CLI-013
title: "End quietly when the output of a command is closed"
status: Done
assignee: bernardopg
parent: CLI-000
priority: Low
milestone: M3
sprint: S11
tags: [cli, bug]
related_tasks: [CLI-012]
last_updated: 2026-12-28
---

## Description

Found on 2026-12-27 with 3.19.0:

- `wing location list | head -1` panics with `failed printing to stdout: Broken pipe` and ends with `SIGABRT`, which also writes a core dump on systems that keep them.
- `wing file info local://<device>/<path>` says that an indexed file is not indexed. The same path without the scheme works.
- A location added without `--name` is called `_mnt_wb_fat_wt`, the whole path with underscores, and not `wt`.

## Implementation Steps

- [x] End without a message when the reader closes the pipe
- [x] Accept the paths that `wing location list` prints
- [x] Name a location after its folder when no name was given

## Acceptance Criteria

- [x] `wing location list | head -1` prints one line and leaves no panic and no core dump
- [x] `wing file info` gives the same answer for both forms of a path
- [x] A location added without `--name` has the name of its folder

## Evidence (2026-12-28)

Merged in #854 at `af1e4c4f6`.

| Check | Test | Result |
|---|---|---|
| The reader stops after one line | `cli_process`: `a_reader_that_stops_early_gets_its_line_and_no_panic` with 5000 locations, text and JSON. Also by hand against a real daemon with `ulimit -c unlimited` | Exit code 141, no message, no core dump |
| A real write error | `a_full_disk_is_an_error_with_a_message` | Exit code 1 with the reason. Before: a panic with exit code 101 |
| Both forms of a path | `cli_daemon`: `both_forms_of_a_path_name_the_same_file` | The same JSON, also for the ID and the slug of the device |
| A location without a name | `cli_daemon`: `a_location_without_a_name_has_the_name_of_its_folder` | `wt`. The empty name was the defect. The reported `_mnt_wb_fat_wt` could not be reproduced |

Limits: a file on another device whose slug the library changed is not found by `compare`, `duplicates` and `thumbnails`. A relative path of `wing location add` is still wrong. Both are in [CLI-014](CLI-014-keep-each-instance-apart-in-every-command.md).
