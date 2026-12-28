---
id: CLI-014
title: "Keep each instance apart in every command"
status: To Do
assignee: bernardopg
parent: CLI-000
priority: High
milestone: M3
sprint: S11
tags: [cli, server, daemon, data-loss, bug]
related_tasks: [CLI-013, CORE-034]
last_updated: 2026-12-28
---

## Description

Found during #854 and older than it:

- **Data loss.** `wing --instance NAME stop --reset` and `restart --reset` delete the data of the default instance, and not of `NAME`.
- `wing-server --instance` accepts a name that `wing` and the daemon refuse.
- `wing location add` sends a relative path as it is, so the daemon reads it from its own folder.
- On Windows, a refused connection is not told apart from other errors.
- `core.status` does not say which data folder and which instance answered.
- The login service of a named instance starts the default one.
- `wing file info` on a cloud address says that the file is not indexed.
- A running `wing-server` does not follow a named instance that comes back on another port.
- `wing file compare`, `duplicates` and `thumbnails` do not find an address with the name that the library gave this device, when another member already had its own. `wing file info` does.

Until this is released, do not use `--reset` together with `--instance`.

## Implementation Steps

- [ ] Resolve the data folder of an instance in one function that every command uses
- [ ] Show the folder and ask before `--reset` deletes it
- [ ] Check the name of an instance in one place for all programs
- [ ] Make a relative path absolute in the client

## Acceptance Criteria

- [ ] `wing --instance a stop --reset` deletes only the data of `a`, and a test proves that the default instance is unchanged
- [ ] `wing-server` refuses each name that `wing` refuses, with the same message
- [ ] `wing location add photos` adds the folder below the current directory
- [ ] `wing status` prints the instance and its data folder
- [ ] The login service of a named instance starts that instance
- [ ] Each file command accepts what `wing location list` prints, also when the library renamed the device
