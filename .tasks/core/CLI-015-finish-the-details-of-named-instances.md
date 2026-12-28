---
id: CLI-015
title: "Finish the details of named instances and small CLI defects"
status: To Do
assignee: bernardopg
parent: CLI-000
priority: Medium
milestone: M3
sprint: S11
tags: [cli, daemon, desktop, bug]
related_tasks: [CLI-014]
last_updated: 2026-12-28
---

## Description

Found during the work on [CLI-014](CLI-014-keep-each-instance-apart-in-every-command.md) and its review (#858). Found by reading the code. The paths are those of that pull request.

- `media.thumbnail` ignores the `paths` of its input (`core/src/ops/media/thumbnail/action.rs`).
- `wing --data-dir X stop` and `restart` without `--instance` can stop the daemon of another folder (`crates/daemon-address/src/find.rs`).
- "Start at login" of the desktop app does not write `WINGDRIVE_INSTANCE`, so a named instance starts as the default one (`apps/tauri/src-tauri/src/background.rs`).
- `wing daemon install` on macOS does not escape `&` and `<` in the LaunchAgent (`apps/cli/src/domains/daemon/mod.rs`).
- An instance name with letters outside ASCII does not make a valid systemd unit name.
- `wing status` always prints "Current Library: None".
- The address of a cloud volume is not resolved (`path_resolver.rs`).
- The old Windows task `WingDriveDaemon` stays after an update, and the uninstallers do not know named instances.

## Implementation Steps

- [ ] Confirm each item with a test or a run before the correction
- [ ] Correct the items one by one, with a test for each
- [ ] Update `docs/cli` for every command that changes

## Acceptance Criteria

- [ ] `media.thumbnail` with `paths` works on those files only, or refuses the input
- [ ] `stop` and `restart` with `--data-dir` reach only the daemon of that folder
- [ ] A named instance that starts at login opens its own data
- [ ] The LaunchAgent and the systemd unit are valid for every accepted instance name
- [ ] `wing status` shows the open library
- [ ] A command with the address of a cloud volume works or says why not
- [ ] After an update or a removal on Windows, no task of an earlier version is left
