---
id: CORE-034
title: "Give each daemon instance its own port"
status: Done
assignee: bernardopg
parent: CORE-000
priority: Low
milestone: M3
sprint: S11
tags: [core, daemon, cli, bug]
related_tasks: [CORE-033]
last_updated: 2026-12-28
---

## Description

The port of a named instance is the byte sum of its name modulo 1000 (`core/src/bin/daemon.rs`, with copies in `apps/cli/src/main.rs`, `apps/server/src/main.rs` and `apps/tauri/src-tauri/src/main.rs`). Names with the same letters share a port, such as `dev` and `ved`: the second daemon cannot start, and the command line talks to the first. On Linux two daemons that start at the same moment can also both bind one address, and the second one fails only after it opened its core. Found by #818.

## Implementation Steps

- [x] Keep one function for the port of an instance
- [x] Choose the port in a way that two names cannot share, and record it where the clients find it
- [x] Refuse the second daemon before it opens a library

## Acceptance Criteria

- [x] `dev` and `ved` run side by side, and each client reaches its own daemon
- [x] Existing instances keep working after the update
- [x] Of two daemons started together on one address, one runs and the other ends with a clear message before it opens a library

## Evidence (2026-12-28)

Merged in #854 at `af1e4c4f6`. The port still starts from the name. A daemon that finds it taken uses the next free one and writes it into `daemon.lock` of its data folder, where the clients read it.

| Check | Test | Result |
|---|---|---|
| `dev` and `ved` side by side | `daemon_instances_test`, `cli_daemon`, `server_process` and a test of the desktop app, with real processes | Ports 7289 and 7290, each client reaches its own daemon |
| Two daemons that start together | `one_of_two_daemons_that_start_together_ends_before_it_opens_a_library` | One runs. The other one ends with `Cannot listen on 127.0.0.1:<port>: another daemon or program uses it` |
| Update from 3.20.0 | Release binaries of 3.20.0 mixed with the new ones | An old daemon stays reachable, and the port stays the same after the update |

Limit: a client of 3.20.0 for `ved` still reaches `dev` when `dev` has the common port. The changelog says to update all programs together. Windows and macOS ran only the unit tests in CI.
