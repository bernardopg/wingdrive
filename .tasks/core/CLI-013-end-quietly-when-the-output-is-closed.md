---
id: CLI-013
title: "End quietly when the output of a command is closed"
status: To Do
assignee: bernardopg
parent: CLI-000
priority: Low
milestone: M3
sprint: S11
tags: [cli, bug]
related_tasks: [CLI-012]
last_updated: 2026-12-27
---

## Description

Found on 2026-12-27 with 3.19.0:

- `wing location list | head -1` panics with `failed printing to stdout: Broken pipe` and ends with `SIGABRT`, which also writes a core dump on systems that keep them.
- `wing file info local://<device>/<path>` says that an indexed file is not indexed. The same path without the scheme works.
- A location added without `--name` is called `_mnt_wb_fat_wt`, the whole path with underscores, and not `wt`.

## Implementation Steps

- [ ] End without a message when the reader closes the pipe
- [ ] Accept the paths that `wing location list` prints
- [ ] Name a location after its folder when no name was given

## Acceptance Criteria

- [ ] `wing location list | head -1` prints one line and leaves no panic and no core dump
- [ ] `wing file info` gives the same answer for both forms of a path
- [ ] A location added without `--name` has the name of its folder
