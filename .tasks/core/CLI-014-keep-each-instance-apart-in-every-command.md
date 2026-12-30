---
id: CLI-014
title: "Keep each instance apart in every command"
status: Done
assignee: bernardopg
parent: CLI-000
priority: High
milestone: M3
sprint: S11
tags: [cli, server, daemon, data-loss, bug]
related_tasks: [CLI-013, CORE-034]
last_updated: 2026-12-30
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

- [x] Resolve the data folder of an instance in one function that every command uses
- [x] Show the folder and ask before `--reset` deletes it
- [x] Check the name of an instance in one place for all programs
- [x] Make a relative path absolute in the client

## Acceptance Criteria

- [x] `wing --instance a stop --reset` deletes only the data of `a`, and a test proves that the default instance is unchanged
- [x] `wing-server` refuses each name that `wing` refuses, with the same message
- [x] `wing location add photos` adds the folder below the current directory
- [x] `wing status` prints the instance and its data folder
- [x] The login service of a named instance starts that instance
- [x] Each file command accepts what `wing location list` prints, also when the library renamed the device

## Evidence (2026-12-30)

[PR #858](https://github.com/bernardopg/wingdrive/pull/858) merged as `38c61f7be`. On Linux, the cli_daemon tests reset a named instance and left the default library intact. The same operation used to delete it. The CLI and server tests cover invalid names, relative paths and status. The login tests recorded the service commands and files. The files_rpc_e2e_test suite exercised the library's device name. CLI-015 tracks the remaining installer and older client cases.
