---
id: CORE-034
title: "Give each daemon instance its own port"
status: To Do
assignee: bernardopg
parent: CORE-000
priority: Low
milestone: M3
sprint: S11
tags: [core, daemon, cli, bug]
related_tasks: [CORE-033]
last_updated: 2026-12-26
---

## Description

The port of a named instance is the byte sum of its name modulo 1000 (`core/src/bin/daemon.rs`, with copies in `apps/cli/src/main.rs`, `apps/server/src/main.rs` and `apps/tauri/src-tauri/src/main.rs`). Names with the same letters share a port, such as `dev` and `ved`: the second daemon cannot start, and the command line talks to the first. On Linux two daemons that start at the same moment can also both bind one address, and the second one fails only after it opened its core. Found by #818.

## Implementation Steps

- [ ] Keep one function for the port of an instance
- [ ] Choose the port in a way that two names cannot share, and record it where the clients find it
- [ ] Refuse the second daemon before it opens a library

## Acceptance Criteria

- [ ] `dev` and `ved` run side by side, and each client reaches its own daemon
- [ ] Existing instances keep working after the update
- [ ] Of two daemons started together on one address, one runs and the other ends with a clear message before it opens a library
